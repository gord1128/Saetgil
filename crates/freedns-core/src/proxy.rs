use crate::config::{AppConfig, ParsedExternalProxy};
use crate::doh::{DohClient, NegativeDnsCache};
use crate::egress::open_exit_tunnel;
use crate::guard::{
    classify_local_dns_poisoning, is_disallowed_public_dest_ip, is_excluded_host, DnsVerdict,
};
use crate::metrics::SessionMetrics;
use crate::session451::Session451Table;
use crate::tls::{parse_client_hello, split_client_hello_records, MAX_CLIENT_HELLO_TEE};
use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::Ordering;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{lookup_host, TcpListener, TcpStream};
use tokio::sync::{watch, Semaphore};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProxyState {
    pub enabled: bool,
    pub proxy_port: u16,
    pub generation: u64,
    pub config_revision: u64,
}

pub struct ProxyConfig {
    pub doh: Arc<DohClient>,
    pub negative_cache: Arc<NegativeDnsCache>,
    pub session451: Arc<Session451Table>,
    pub metrics: Arc<SessionMetrics>,
    pub split_suffixes: Arc<RwLock<Vec<String>>>,
    pub app_config: Arc<RwLock<AppConfig>>,
    pub cli_sinkhole_ips: Vec<IpAddr>,
    pub test_resolve: HashMap<String, Vec<IpAddr>>,
    pub allow_test_loopback: bool,
}

impl ProxyConfig {
    fn auto_recover(&self) -> bool {
        self.app_config.read().unwrap().auto_recover
    }

    fn sinkhole_ips(&self) -> Vec<IpAddr> {
        let mut out = self.cli_sinkhole_ips.clone();
        for &ip in &self.app_config.read().unwrap().sinkhole_ips {
            if !out.contains(&ip) {
                out.push(ip);
            }
        }
        out
    }

    fn parsed_external_proxy(&self) -> Option<ParsedExternalProxy> {
        self.app_config
            .read()
            .unwrap()
            .parse_external_proxy(self.allow_test_loopback)
            .ok()
            .flatten()
    }
}

const HAPPY_EYEBALLS_DELAY: Duration = Duration::from_millis(250);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const SPLIT_PACING: Duration = Duration::from_millis(2);
const SPLIT_RESPONSE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_HEADER_BYTES: usize = 32 * 1024;
const COPY_BUF_SIZE: usize = 64 * 1024;

pub async fn bind_ephemeral_listener() -> io::Result<(TcpListener, u16)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    Ok((listener, port))
}

pub fn spawn_accept_loop(
    listener: TcpListener,
    my_generation: u64,
    mut state_rx: watch::Receiver<ProxyState>,
    config: Arc<ProxyConfig>,
) -> tokio::task::JoinHandle<()> {
    let conn_sem = Arc::new(Semaphore::new(1024));
    tokio::spawn(async move {
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, _)) => {
                            let Ok(permit) = conn_sem.clone().try_acquire_owned() else {
                                drop(stream);
                                continue;
                            };
                            let _ = stream.set_nodelay(true);
                            config.metrics.proxy_total_conns.fetch_add(1, Ordering::Relaxed);
                            let rx = state_rx.clone();
                            let cfg = config.clone();
                            tokio::spawn(async move {
                                let _permit = permit;
                                let _ = handle_connection(stream, my_generation, rx, cfg).await;
                            });
                        }
                        Err(err) => {
                            eprintln!("[proxy] accept error: {err}");
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                    }
                }
                changed = state_rx.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let st = *state_rx.borrow();
                    if !st.enabled || st.generation != my_generation {
                        break;
                    }
                }
            }
        }
        drop(listener);
    })
}

async fn wait_for_kill(state_rx: &mut watch::Receiver<ProxyState>, my_generation: u64) {
    loop {
        let st = *state_rx.borrow();
        if !st.enabled || st.generation != my_generation {
            return;
        }
        if state_rx.changed().await.is_err() {
            return;
        }
    }
}

async fn wait_for_kill_or_host(
    state_rx: &mut watch::Receiver<ProxyState>,
    my_generation: u64,
    host_rx: &mut watch::Receiver<u64>,
) {
    tokio::select! {
        _ = wait_for_kill(state_rx, my_generation) => {}
        _ = host_rx.changed() => {}
    }
}

async fn handle_connection(
    client: TcpStream,
    my_generation: u64,
    mut state_rx: watch::Receiver<ProxyState>,
    config: Arc<ProxyConfig>,
) -> io::Result<()> {
    tokio::select! {
        res = handle_inner(client, my_generation, state_rx.clone(), config) => res,
        _ = wait_for_kill(&mut state_rx, my_generation) => Ok(()),
    }
}

async fn handle_inner(
    mut client: TcpStream,
    my_generation: u64,
    mut state_rx: watch::Receiver<ProxyState>,
    config: Arc<ProxyConfig>,
) -> io::Result<()> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end = match tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let n = client.read(&mut tmp).await?;
            if n == 0 {
                return Ok::<Option<usize>, io::Error>(None);
            }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = find_header_end(&buf) {
                return Ok(Some(pos));
            }
            if buf.len() >= MAX_HEADER_BYTES {
                let _ = client
                    .write_all(
                        b"HTTP/1.1 431 Request Header Fields Too Large\r\nConnection: close\r\n\r\n",
                    )
                    .await;
                return Ok(None);
            }
        }
    })
    .await
    {
        Ok(Ok(Some(pos))) => pos,
        Ok(Ok(None)) | Ok(Err(_)) | Err(_) => return Ok(()),
    };

    let header_bytes = &buf[..header_end];
    let leftover = buf[header_end + 4..].to_vec();
    let header_str = std::str::from_utf8(header_bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "non-utf8 request headers"))?;
    let mut lines = header_str.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let version = parts.next().unwrap_or("HTTP/1.1");

    if method.eq_ignore_ascii_case("CONNECT") {
        let Ok((host, port)) = split_host_port(target, 443) else {
            let _ = client
                .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        };
        return handle_connect(client, host, port, leftover, my_generation, state_rx, config).await;
    }

    let Ok((host, port, origin_path)) = parse_http_proxy_target(target, lines.clone()) else {
        let _ = client
            .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    };
    let excluded = {
        let suffixes = config.split_suffixes.read().unwrap();
        is_excluded_host(&host, &suffixes)
    };

    let mut out = Vec::with_capacity(header_bytes.len() + 64);
    out.extend_from_slice(format!("{method} {origin_path} {version}\r\n").as_bytes());
    let mut has_host = false;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if let Some((name, _)) = line.split_once(':') {
            let lower = name.trim().to_ascii_lowercase();
            if lower == "proxy-connection"
                || lower == "connection"
                || lower == "proxy-authorization"
            {
                continue;
            }
            if lower == "host" {
                has_host = true;
            }
        }
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    if !has_host {
        if (port == 80 || port == 443) && !host.contains(':') {
            out.extend_from_slice(format!("Host: {host}\r\n").as_bytes());
        } else {
            out.extend_from_slice(format!("Host: {host}:{port}\r\n").as_bytes());
        }
    }
    out.extend_from_slice(b"Connection: close\r\n\r\n");

    // If host is in active 451 session table and external proxy is configured, tunnel plain HTTP via Stage-2 exit.
    if !excluded && config.session451.is_active(&host) {
        if let Some(ext_proxy) = config.parsed_external_proxy() {
            if let Some(_slot) = config.session451.try_acquire_exit_slot(&host) {
                if let Some(target_ip) = resolve_verified_public_ip(&host, port, &config).await {
                    match open_exit_tunnel(
                        target_ip,
                        port,
                        &ext_proxy,
                        &config.metrics,
                        &config.doh,
                        config.allow_test_loopback,
                    )
                    .await
                    {
                        Ok(mut exit_stream) => {
                            let mut exit_kill = config.session451.subscribe_exit_kill(&host);
                            exit_stream.write_all(&out).await?;
                            if !leftover.is_empty() {
                                exit_stream.write_all(&leftover).await?;
                            }
                            config.metrics.http_451_ok.fetch_add(1, Ordering::Relaxed);
                            tokio::select! {
                                _ = tokio::io::copy_bidirectional_with_sizes(&mut client, &mut exit_stream, COPY_BUF_SIZE, COPY_BUF_SIZE) => {}
                                _ = wait_for_kill_or_host(&mut state_rx, my_generation, &mut exit_kill) => {}
                            }
                            return Ok(());
                        }
                        Err(_) => {
                            config.metrics.http_451_fail.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
            }
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        }
    }

    let addrs = match resolve_system_addrs(&host, port, &config).await {
        Ok(a) => a,
        Err(_) => {
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        }
    };

    let mut upstream = match connect_happy_eyeballs_addrs(addrs).await {
        Ok((s, _)) => s,
        Err(_) => {
            // Stage-2 fallback on pre-connection failure for plain HTTP if enabled
            if !excluded && config.auto_recover() {
                if let Some(ext_proxy) = config.parsed_external_proxy() {
                    if let Some(target_ip) = resolve_verified_public_ip(&host, port, &config).await {
                        if let Ok(mut exit_stream) = open_exit_tunnel(
                            target_ip,
                            port,
                            &ext_proxy,
                            &config.metrics,
                            &config.doh,
                            config.allow_test_loopback,
                        )
                        .await
                        {
                            exit_stream.write_all(&out).await?;
                            if !leftover.is_empty() {
                                exit_stream.write_all(&leftover).await?;
                            }
                            config.metrics.stage2_ok.fetch_add(1, Ordering::Relaxed);
                            let _ = tokio::io::copy_bidirectional_with_sizes(
                                &mut client,
                                &mut exit_stream,
                                COPY_BUF_SIZE,
                                COPY_BUF_SIZE,
                            )
                            .await;
                            return Ok(());
                        }
                        config.metrics.stage2_fail.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        }
    };

    upstream.write_all(&out).await?;
    if !leftover.is_empty() {
        upstream.write_all(&leftover).await?;
    }

    let _ = tokio::io::copy_bidirectional_with_sizes(
        &mut client,
        &mut upstream,
        COPY_BUF_SIZE,
        COPY_BUF_SIZE,
    )
    .await;
    Ok(())
}

async fn handle_connect(
    mut client: TcpStream,
    host: String,
    port: u16,
    leftover: Vec<u8>,
    my_generation: u64,
    mut state_rx: watch::Receiver<ProxyState>,
    config: Arc<ProxyConfig>,
) -> io::Result<()> {
    let excluded = {
        let suffixes = config.split_suffixes.read().unwrap();
        is_excluded_host(&host, &suffixes)
    };

    // Active HTTP 451 session -> Stage-2 external exit directly (with exit_kill watch)
    if !excluded && config.session451.is_active(&host) {
        if let Some(ext_proxy) = config.parsed_external_proxy() {
            if let Some(_slot) = config.session451.try_acquire_exit_slot(&host) {
                if let Some(target_ip) = resolve_verified_public_ip(&host, port, &config).await {
                    match open_exit_tunnel(
                        target_ip,
                        port,
                        &ext_proxy,
                        &config.metrics,
                        &config.doh,
                        config.allow_test_loopback,
                    )
                    .await
                    {
                        Ok(mut exit_stream) => {
                            let mut exit_kill = config.session451.subscribe_exit_kill(&host);
                            client
                                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                                .await?;
                            if !leftover.is_empty() {
                                exit_stream.write_all(&leftover).await?;
                            }
                            config.metrics.http_451_ok.fetch_add(1, Ordering::Relaxed);
                            tokio::select! {
                                _ = tokio::io::copy_bidirectional_with_sizes(&mut client, &mut exit_stream, COPY_BUF_SIZE, COPY_BUF_SIZE) => {}
                                _ = wait_for_kill_or_host(&mut state_rx, my_generation, &mut exit_kill) => {}
                            }
                            return Ok(());
                        }
                        Err(_) => {
                            config.metrics.http_451_fail.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
            }
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        }
    }

    let sys_addrs = match resolve_system_addrs(&host, port, &config).await {
        Ok(a) if !a.is_empty() => a,
        _ => {
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        }
    };
    let sys_ips: Vec<IpAddr> = sys_addrs.iter().map(|a| a.ip()).collect();

    let verdict = if excluded {
        DnsVerdict::TailnetExcluded
    } else {
        let sinkholes = config.sinkhole_ips();
        classify_local_dns_poisoning(&sys_ips, &sinkholes, config.allow_test_loopback)
    };

    // Pure Stage-0 path for excluded hosts (Tailnet / Split DNS / LAN / IP literals)
    if excluded || verdict == DnsVerdict::TailnetExcluded {
        let mut upstream = match connect_happy_eyeballs_addrs(sys_addrs).await {
            Ok((s, _)) => s,
            Err(_) => {
                let _ = client
                    .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                    .await;
                return Ok(());
            }
        };
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
        if !leftover.is_empty() {
            upstream.write_all(&leftover).await?;
        }
        let _ = tokio::io::copy_bidirectional_with_sizes(
            &mut client,
            &mut upstream,
            COPY_BUF_SIZE,
            COPY_BUF_SIZE,
        )
        .await;
        return Ok(());
    }

    if !config.auto_recover() {
        let mut direct_kill = config.session451.subscribe_direct_kill(&host);
        let Ok((mut upstream, _)) = connect_happy_eyeballs_addrs(sys_addrs).await else {
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        };
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
        if !leftover.is_empty() {
            upstream.write_all(&leftover).await?;
        }
        tokio::select! {
            _ = tokio::io::copy_bidirectional_with_sizes(&mut client, &mut upstream, COPY_BUF_SIZE, COPY_BUF_SIZE) => {}
            _ = wait_for_kill_or_host(&mut state_rx, my_generation, &mut direct_kill) => {}
        }
        return Ok(());
    }

    // Rule 1 & Rule 2: Poisoned system DNS -> DoH recovery immediately
    if verdict == DnsVerdict::Poisoned {
        let t0 = Instant::now();
        if let Some(doh_addrs) = query_doh_new_addrs(&host, port, &sys_ips, &config).await {
            if let Ok((upstream, connected_addr)) = connect_happy_eyeballs_addrs(doh_addrs).await {
                config.metrics.doh_recover_ok.fetch_add(1, Ordering::Relaxed);
                config
                    .metrics
                    .recovery_total_ms
                    .fetch_add(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
                return start_tunnel_with_tee(
                    client,
                    upstream,
                    leftover,
                    host,
                    connected_addr,
                    my_generation,
                    state_rx,
                    config,
                    true,
                )
                .await;
            }
        }
        config.metrics.doh_recover_fail.fetch_add(1, Ordering::Relaxed);
        let _ = client
            .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    }

    // CleanPublic: Stage-0 Happy Eyeballs direct connect
    let connect_res = connect_happy_eyeballs_addrs_detailed(sys_addrs).await;
    match connect_res {
        Ok((upstream, connected_addr)) => {
            start_tunnel_with_tee(
                client,
                upstream,
                leftover,
                host,
                connected_addr,
                my_generation,
                state_rx,
                config,
                false,
            )
            .await
        }
        Err(all_refused_no_timeout) => {
            // Rule 3: All candidates exhausted with ECONNREFUSED (excluding timeouts)
            if all_refused_no_timeout {
                config.metrics.econnrefused.fetch_add(1, Ordering::Relaxed);
                let t0 = Instant::now();
                if let Some(doh_addrs) = query_doh_new_addrs(&host, port, &sys_ips, &config).await {
                    if let Ok((upstream, connected_addr)) =
                        connect_happy_eyeballs_addrs(doh_addrs).await
                    {
                        config.metrics.doh_recover_ok.fetch_add(1, Ordering::Relaxed);
                        config
                            .metrics
                            .recovery_total_ms
                            .fetch_add(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
                        return start_tunnel_with_tee(
                            client,
                            upstream,
                            leftover,
                            host,
                            connected_addr,
                            my_generation,
                            state_rx,
                            config,
                            true,
                        )
                        .await;
                    }
                    config.metrics.doh_recover_fail.fetch_add(1, Ordering::Relaxed);
                }

                // Stage-2 fallback on ECONNREFUSED when configured
                if let Some(ext_proxy) = config.parsed_external_proxy() {
                    if let Some(target_ip) = resolve_verified_public_ip(&host, port, &config).await
                    {
                        if let Ok(mut exit_stream) = open_exit_tunnel(
                            target_ip,
                            port,
                            &ext_proxy,
                            &config.metrics,
                            &config.doh,
                            config.allow_test_loopback,
                        )
                        .await
                        {
                            config.metrics.stage2_ok.fetch_add(1, Ordering::Relaxed);
                            client
                                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                                .await?;
                            if !leftover.is_empty() {
                                exit_stream.write_all(&leftover).await?;
                            }
                            let _ = tokio::io::copy_bidirectional_with_sizes(
                                &mut client,
                                &mut exit_stream,
                                COPY_BUF_SIZE,
                                COPY_BUF_SIZE,
                            )
                            .await;
                            return Ok(());
                        }
                        config.metrics.stage2_fail.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            Ok(())
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn start_tunnel_with_tee(
    mut client: TcpStream,
    mut upstream: TcpStream,
    leftover: Vec<u8>,
    host: String,
    connected_addr: SocketAddr,
    my_generation: u64,
    mut state_rx: watch::Receiver<ProxyState>,
    config: Arc<ProxyConfig>,
    already_recovered_via_doh: bool,
) -> io::Result<()> {
    let mut direct_kill = config.session451.subscribe_direct_kill(&host);
    client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await?;

    let mut tee_buf = Vec::with_capacity(2048);
    if !leftover.is_empty() {
        upstream.write_all(&leftover).await?;
        let take = leftover.len().min(MAX_CLIENT_HELLO_TEE);
        tee_buf.extend_from_slice(&leftover[..take]);
    }

    let mut cbuf = [0u8; 4096];
    let mut ubuf = [0u8; 8192];

    loop {
        tokio::select! {
            _ = wait_for_kill_or_host(&mut state_rx, my_generation, &mut direct_kill) => {
                return Ok(());
            }
            c_res = client.read(&mut cbuf) => {
                match c_res {
                    Ok(0) | Err(_) => return Ok(()),
                    Ok(n) => {
                        if tee_buf.len() < MAX_CLIENT_HELLO_TEE {
                            let rem = MAX_CLIENT_HELLO_TEE - tee_buf.len();
                            tee_buf.extend_from_slice(&cbuf[..n.min(rem)]);
                        }
                        if upstream.write_all(&cbuf[..n]).await.is_err() {
                            return try_recover_after_rst(
                                client,
                                tee_buf,
                                host,
                                connected_addr,
                                my_generation,
                                state_rx,
                                config,
                                already_recovered_via_doh,
                            ).await;
                        }
                    }
                }
            }
            u_res = upstream.read(&mut ubuf) => {
                match u_res {
                    Ok(n) if n > 0 => {
                        drop(tee_buf);
                        client.write_all(&ubuf[..n]).await?;
                        client.flush().await?;
                        tokio::select! {
                            _ = tokio::io::copy_bidirectional_with_sizes(&mut client, &mut upstream, COPY_BUF_SIZE, COPY_BUF_SIZE) => {}
                            _ = wait_for_kill_or_host(&mut state_rx, my_generation, &mut direct_kill) => {}
                        }
                        return Ok(());
                    }
                    Ok(_) | Err(_) => {
                        return try_recover_after_rst(
                            client,
                            tee_buf,
                            host,
                            connected_addr,
                            my_generation,
                            state_rx,
                            config,
                            already_recovered_via_doh,
                        ).await;
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn try_recover_after_rst(
    mut client: TcpStream,
    tee_buf: Vec<u8>,
    host: String,
    connected_addr: SocketAddr,
    my_generation: u64,
    mut state_rx: watch::Receiver<ProxyState>,
    config: Arc<ProxyConfig>,
    already_recovered_via_doh: bool,
) -> io::Result<()> {
    let Some((info, _)) = parse_client_hello(&tee_buf) else {
        return Ok(());
    };
    if info.has_early_data {
        return Ok(());
    }

    config.metrics.tls_rst.fetch_add(1, Ordering::Relaxed);
    if config.metrics.exit_node_active.load(Ordering::Relaxed) {
        config
            .metrics
            .exit_node_active_events
            .fetch_add(1, Ordering::Relaxed);
    }

    let t0 = Instant::now();

    // Layer-independent Rule 3 DoH check
    if !already_recovered_via_doh {
        let prev_ips = vec![connected_addr.ip()];
        if let Some(new_addrs) =
            query_doh_new_addrs(&host, connected_addr.port(), &prev_ips, &config).await
        {
            if let Ok((mut upstream2, _)) = connect_happy_eyeballs_addrs(new_addrs).await {
                if upstream2.write_all(&tee_buf).await.is_ok() {
                    let mut ubuf = [0u8; 8192];
                    if let Ok(Ok(n)) =
                        tokio::time::timeout(SPLIT_RESPONSE_TIMEOUT, upstream2.read(&mut ubuf)).await
                    {
                        if n > 0 {
                            config.metrics.doh_recover_ok.fetch_add(1, Ordering::Relaxed);
                            config
                                .metrics
                                .recovery_total_ms
                                .fetch_add(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
                            let mut direct_kill = config.session451.subscribe_direct_kill(&host);
                            client.write_all(&ubuf[..n]).await?;
                            client.flush().await?;
                            tokio::select! {
                                _ = tokio::io::copy_bidirectional_with_sizes(
                                    &mut client,
                                    &mut upstream2,
                                    COPY_BUF_SIZE,
                                    COPY_BUF_SIZE,
                                ) => {}
                                _ = wait_for_kill_or_host(&mut state_rx, my_generation, &mut direct_kill) => {}
                            }
                            return Ok(());
                        }
                    }
                }
            }
            config.metrics.doh_recover_fail.fetch_add(1, Ordering::Relaxed);
        }
    }

    // 1x no-reload LOCAL_SPLIT on the same target IP
    let mut split_failed = false;
    if let Some((rec1, rec2)) = split_client_hello_records(&tee_buf) {
        if let Ok(Ok(mut split_stream)) =
            tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(connected_addr)).await
        {
            let _ = split_stream.set_nodelay(true);
            if split_stream.write_all(&rec1).await.is_ok()
                && split_stream.flush().await.is_ok()
            {
                tokio::time::sleep(SPLIT_PACING).await;
                if split_stream.write_all(&rec2).await.is_ok()
                    && split_stream.flush().await.is_ok()
                {
                    let mut ubuf = [0u8; 8192];
                    if let Ok(Ok(n)) =
                        tokio::time::timeout(SPLIT_RESPONSE_TIMEOUT, split_stream.read(&mut ubuf))
                            .await
                    {
                        if n > 0 {
                            config.metrics.local_split_ok.fetch_add(1, Ordering::Relaxed);
                            config
                                .metrics
                                .recovery_total_ms
                                .fetch_add(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
                            let mut direct_kill = config.session451.subscribe_direct_kill(&host);
                            client.write_all(&ubuf[..n]).await?;
                            client.flush().await?;
                            tokio::select! {
                                _ = tokio::io::copy_bidirectional_with_sizes(
                                    &mut client,
                                    &mut split_stream,
                                    COPY_BUF_SIZE,
                                    COPY_BUF_SIZE,
                                ) => {}
                                _ = wait_for_kill_or_host(&mut state_rx, my_generation, &mut direct_kill) => {}
                            }
                            return Ok(());
                        }
                    }
                }
            }
        }
        split_failed = true;
        config.metrics.local_split_fail.fetch_add(1, Ordering::Relaxed);
    }

    // Stage-2 fallback if LOCAL_SPLIT failed and external proxy is configured
    if split_failed {
        if let Some(ext_proxy) = config.parsed_external_proxy() {
            match open_exit_tunnel(
                connected_addr.ip(),
                connected_addr.port(),
                &ext_proxy,
                &config.metrics,
                &config.doh,
                config.allow_test_loopback,
            )
            .await
            {
                Ok(mut exit_stream) => {
                    if exit_stream.write_all(&tee_buf).await.is_ok()
                        && exit_stream.flush().await.is_ok()
                    {
                        let mut ubuf = [0u8; 8192];
                        if let Ok(Ok(n)) =
                            tokio::time::timeout(SPLIT_RESPONSE_TIMEOUT, exit_stream.read(&mut ubuf))
                                .await
                        {
                            if n > 0 {
                                config.metrics.stage2_ok.fetch_add(1, Ordering::Relaxed);
                                config
                                    .metrics
                                    .recovery_total_ms
                                    .fetch_add(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
                                let mut exit_kill = config.session451.subscribe_exit_kill(&host);
                                client.write_all(&ubuf[..n]).await?;
                                client.flush().await?;
                                tokio::select! {
                                    _ = tokio::io::copy_bidirectional_with_sizes(
                                        &mut client,
                                        &mut exit_stream,
                                        COPY_BUF_SIZE,
                                        COPY_BUF_SIZE,
                                    ) => {}
                                    _ = wait_for_kill_or_host(&mut state_rx, my_generation, &mut exit_kill) => {}
                                }
                                return Ok(());
                            }
                        }
                    }
                    config.metrics.stage2_fail.fetch_add(1, Ordering::Relaxed);
                }
                Err(_) => {
                    config.metrics.stage2_fail.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }
    Ok(())
}

async fn resolve_verified_public_ip(host: &str, port: u16, config: &ProxyConfig) -> Option<IpAddr> {
    if let Ok(addrs) = resolve_system_addrs(host, port, config).await {
        for addr in addrs {
            let ip = addr.ip();
            if (config.allow_test_loopback && ip.is_loopback()) || !is_disallowed_public_dest_ip(ip) {
                return Some(ip);
            }
        }
    }
    if let Ok(ips) = config.doh.lookup_public_ips(host).await {
        for ip in ips {
            if (config.allow_test_loopback && ip.is_loopback()) || !is_disallowed_public_dest_ip(ip) {
                return Some(ip);
            }
        }
    }
    None
}

async fn query_doh_new_addrs(
    host: &str,
    port: u16,
    prev_ips: &[IpAddr],
    config: &ProxyConfig,
) -> Option<Vec<SocketAddr>> {
    if config.negative_cache.is_negative(host) {
        return None;
    }
    config.metrics.doh_queries.fetch_add(1, Ordering::Relaxed);
    let Ok(ips) = config.doh.lookup_public_ips(host).await else {
        config.negative_cache.mark_transient_error(host);
        return None;
    };

    let mut diff: Vec<SocketAddr> = Vec::new();
    for ip in ips {
        if !prev_ips.contains(&ip) {
            diff.push(SocketAddr::new(ip, port));
        }
    }
    if diff.is_empty() {
        config.negative_cache.mark_negative(host);
        None
    } else {
        Some(diff)
    }
}

async fn resolve_system_addrs(
    host: &str,
    port: u16,
    config: &ProxyConfig,
) -> io::Result<Vec<SocketAddr>> {
    let key = host.trim_end_matches('.').to_ascii_lowercase();
    if let Some(ips) = config.test_resolve.get(&key) {
        return Ok(ips.iter().map(|ip| SocketAddr::new(*ip, port)).collect());
    }
    let resolved: Vec<SocketAddr> = lookup_host((host, port)).await?.collect();
    Ok(resolved)
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn split_host_port(authority: &str, default_port: u16) -> io::Result<(String, u16)> {
    let authority = authority.trim();
    if authority.starts_with('[') {
        let end = authority
            .find(']')
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid IPv6 authority"))?;
        let host = &authority[1..end];
        let rest = &authority[end + 1..];
        let port = if let Some(p) = rest.strip_prefix(':') {
            p.parse::<u16>()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid port"))?
        } else {
            default_port
        };
        return Ok((host.to_string(), port));
    }

    if let Some((h, p)) = authority.rsplit_once(':') {
        if !h.contains(':') {
            let port = p
                .parse::<u16>()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid port"))?
                ;
            return Ok((h.to_string(), port));
        }
    }
    Ok((authority.to_string(), default_port))
}

fn parse_http_proxy_target<'a, I>(target: &str, headers: I) -> io::Result<(String, u16, String)>
where
    I: IntoIterator<Item = &'a str>,
{
    if let Some(rest) = target.strip_prefix("http://") {
        let (authority, path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, "/"),
        };
        let (host, port) = split_host_port(authority, 80)?;
        return Ok((host, port, path.to_string()));
    }

    for line in headers {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("host") {
                let (host, port) = split_host_port(v.trim(), 80)?;
                let path = if target.is_empty() { "/" } else { target };
                return Ok((host, port, path.to_string()));
            }
        }
    }

    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "unsupported proxy request target",
    ))
}

fn interleave_v6_v4(addrs: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let (v6, v4): (Vec<_>, Vec<_>) = addrs.into_iter().partition(|a| a.is_ipv6());
    let mut ordered = Vec::with_capacity(v6.len() + v4.len());
    let max_len = v6.len().max(v4.len());
    for i in 0..max_len {
        if let Some(&a) = v6.get(i) {
            ordered.push(a);
        }
        if let Some(&a) = v4.get(i) {
            ordered.push(a);
        }
    }
    ordered
}

pub async fn connect_happy_eyeballs_addrs(
    addrs: Vec<SocketAddr>,
) -> io::Result<(TcpStream, SocketAddr)> {
    connect_happy_eyeballs_addrs_detailed(addrs)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::ConnectionRefused, "all addresses failed"))
}

fn spawn_connect_attempt(
    addr: SocketAddr,
    tx: tokio::sync::mpsc::Sender<Result<(TcpStream, SocketAddr), io::ErrorKind>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let res = match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => Ok((stream, addr)),
            Ok(Err(e)) => Err(e.kind()),
            Err(_) => Err(io::ErrorKind::TimedOut),
        };
        let _ = tx.send(res).await;
    })
}

async fn connect_happy_eyeballs_addrs_detailed(
    addrs: Vec<SocketAddr>,
) -> Result<(TcpStream, SocketAddr), bool> {
    if addrs.is_empty() {
        return Err(false);
    }
    let candidates = interleave_v6_v4(addrs);
    let (tx, mut rx) =
        tokio::sync::mpsc::channel::<Result<(TcpStream, SocketAddr), io::ErrorKind>>(candidates.len());
    let mut handles = Vec::with_capacity(candidates.len());

    handles.push(spawn_connect_attempt(candidates[0], tx.clone()));
    let mut next_idx = 1usize;
    let mut in_flight = 1usize;
    let mut next_attempt_at = tokio::time::Instant::now() + HAPPY_EYEBALLS_DELAY;

    let mut all_refused_no_timeout = true;
    let mut saw_error = false;

    while in_flight > 0 || next_idx < candidates.len() {
        tokio::select! {
            Some(res) = rx.recv(), if in_flight > 0 => {
                in_flight -= 1;
                match res {
                    Ok((stream, addr)) => {
                        let _ = stream.set_nodelay(true);
                        for h in handles {
                            h.abort();
                        }
                        return Ok((stream, addr));
                    }
                    Err(kind) => {
                        saw_error = true;
                        if kind != io::ErrorKind::ConnectionRefused {
                            all_refused_no_timeout = false;
                        }
                        // RFC 8305 §5: immediately advance to the next candidate on failure.
                        if next_idx < candidates.len() {
                            handles.push(spawn_connect_attempt(candidates[next_idx], tx.clone()));
                            next_idx += 1;
                            in_flight += 1;
                            next_attempt_at = tokio::time::Instant::now() + HAPPY_EYEBALLS_DELAY;
                        }
                    }
                }
            }
            _ = tokio::time::sleep_until(next_attempt_at), if next_idx < candidates.len() => {
                handles.push(spawn_connect_attempt(candidates[next_idx], tx.clone()));
                next_idx += 1;
                in_flight += 1;
                next_attempt_at = tokio::time::Instant::now() + HAPPY_EYEBALLS_DELAY;
            }
        }
    }
    Err(saw_error && all_refused_no_timeout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_happy_eyeballs_advances_immediately_on_fast_failure() {
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_addr = closed.local_addr().unwrap();
        drop(closed);

        let live = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let live_addr = live.local_addr().unwrap();

        let started = Instant::now();
        let (stream, connected) = connect_happy_eyeballs_addrs(vec![closed_addr, live_addr])
            .await
            .unwrap();
        let elapsed = started.elapsed();
        drop(stream);

        assert_eq!(connected, live_addr);
        assert!(
            elapsed < Duration::from_millis(100),
            "expected immediate fallback without 250ms delay, took {elapsed:?}"
        );
    }
}
