use crate::config::ParsedExternalProxy;
use crate::tunnel::{TunnelExit, TunnelStream};
use crate::wg::WgConfig;
use crate::doh::DohClient;
use crate::guard::{is_disallowed_public_dest_ip, is_tailnet_ip};
use crate::metrics::SessionMetrics;
use crate::proxy::connect_happy_eyeballs_addrs;
use base64::Engine;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{lookup_host, TcpStream};
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;

static TLS_CONNECTOR: OnceLock<TlsConnector> = OnceLock::new();

const CIRCUIT_FAILURE_THRESHOLD: u32 = 3;
const CIRCUIT_COOLDOWN: Duration = Duration::from_secs(30);

#[derive(Default)]
struct CircuitState {
    consecutive_failures: u32,
    open_until: Option<Instant>,
}

static EXIT_CIRCUIT: OnceLock<Mutex<CircuitState>> = OnceLock::new();

fn exit_circuit() -> &'static Mutex<CircuitState> {
    EXIT_CIRCUIT.get_or_init(|| Mutex::new(CircuitState::default()))
}

pub fn reset_circuit_breaker() {
    let mut st = exit_circuit().lock().unwrap();
    st.consecutive_failures = 0;
    st.open_until = None;
}

fn is_circuit_open() -> bool {
    let mut st = exit_circuit().lock().unwrap();
    if let Some(until) = st.open_until {
        if Instant::now() < until {
            return true;
        }
        st.open_until = None;
        st.consecutive_failures = 0;
    }
    false
}

fn record_circuit_success() {
    reset_circuit_breaker();
}

fn record_circuit_failure() {
    let mut st = exit_circuit().lock().unwrap();
    st.consecutive_failures = st.consecutive_failures.saturating_add(1);
    if st.consecutive_failures >= CIRCUIT_FAILURE_THRESHOLD {
        st.open_until = Some(Instant::now() + CIRCUIT_COOLDOWN);
    }
}

/// The configured Stage-2 exit: an embedded tunnel (WireGuard or VPN Gate) when one is on,
/// else the external HTTP(S) proxy.
#[derive(Clone)]
pub enum Exit {
    Proxy(ParsedExternalProxy),
    Tunnel(TunnelExit),
}

impl Exit {
    /// Whether this exit can reach `ip`: a tunnel only has the address families its
    /// server gave it.
    pub fn accepts(&self, ip: IpAddr) -> bool {
        match self {
            Exit::Proxy(_) => true,
            Exit::Tunnel(tunnel) => tunnel.supports_ip(ip),
        }
    }
}

const WG_CONNECT_TIMEOUT: Duration = Duration::from_secs(8);

/// Owns the embedded WireGuard exit: started from `wireguard/exit.conf` next to config.json
/// while `wireguard_exit_enabled` is on, restarted only when that file's content changes.
pub struct WgSlot {
    path: PathBuf,
    state: Mutex<WgSlotState>,
}

#[derive(Default)]
struct WgSlotState {
    running: Option<(TunnelExit, u64)>,
    error: Option<String>,
}

impl WgSlot {
    pub fn for_config(config_path: &Path) -> Self {
        let dir = config_path.parent().unwrap_or(Path::new("."));
        Self { path: dir.join("wireguard").join("exit.conf"), state: Mutex::new(WgSlotState::default()) }
    }

    /// Reads and parses the config file, returning it with a fingerprint of its text.
    pub fn load(&self) -> Result<(WgConfig, u64), String> {
        use std::hash::{Hash, Hasher};
        let text = std::fs::read_to_string(&self.path)
            .map_err(|e| format!("failed to read WireGuard config ({}): {e}", self.path.display()))?;
        let cfg = WgConfig::parse(&text)?;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut h);
        Ok((cfg, h.finish()))
    }

    fn state(&self) -> std::sync::MutexGuard<'_, WgSlotState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Brings the tunnel in line with `enabled`; the error is also kept for the status line.
    /// Must run inside the tokio runtime.
    pub fn sync(&self, enabled: bool) -> Result<(), String> {
        // Read and parse outside the lock: proxied requests take it to find the exit.
        let loaded = if enabled { Some(self.load()) } else { None };
        let mut st = self.state();
        let (cfg, fingerprint) = match loaded {
            None => {
                if let Some((wg, _)) = st.running.take() {
                    wg.shutdown();
                }
                st.error = None;
                return Ok(());
            }
            Some(Ok(loaded)) => loaded,
            Some(Err(err)) => {
                if let Some((wg, _)) = st.running.take() {
                    wg.shutdown();
                }
                st.error = Some(err.clone());
                return Err(err);
            }
        };
        if st.running.as_ref().is_some_and(|(_, fp)| *fp == fingerprint) {
            return Ok(());
        }
        if let Some((wg, _)) = st.running.take() {
            wg.shutdown();
        }
        match TunnelExit::start_wg(cfg) {
            Ok(wg) => {
                st.running = Some((wg, fingerprint));
                st.error = None;
                Ok(())
            }
            Err(err) => {
                st.error = Some(err.clone());
                Err(err)
            }
        }
    }

    pub fn current(&self) -> Option<TunnelExit> {
        self.state().running.as_ref().map(|(wg, _)| wg.clone())
    }

    /// Requests an immediate handshake initiation if the WireGuard tunnel is running.
    pub fn initiate_handshake(&self) {
        if let Some(wg) = self.current() {
            wg.initiate_handshake();
        }
    }

    /// (state, seconds since the last handshake, error) for the app's status line.
    pub fn status(&self) -> (String, Option<u64>, String) {
        let st = self.state();
        match (&st.running, &st.error) {
            (Some((wg, _)), _) => {
                let s = wg.status();
                (s.state.to_string(), s.last_handshake_secs_ago, s.error.unwrap_or_default())
            }
            (None, Some(err)) => ("error".into(), None, err.clone()),
            (None, None) => ("off".into(), None, String::new()),
        }
    }
}

pub enum ExitStream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
    Tunnel(TunnelStream),
}

impl AsyncRead for ExitStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            ExitStream::Plain(s) => Pin::new(s).poll_read(cx, buf),
            ExitStream::Tls(s) => Pin::new(s).poll_read(cx, buf),
            ExitStream::Tunnel(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for ExitStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            ExitStream::Plain(s) => Pin::new(s).poll_write(cx, buf),
            ExitStream::Tls(s) => Pin::new(s).poll_write(cx, buf),
            ExitStream::Tunnel(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            ExitStream::Plain(s) => Pin::new(s).poll_flush(cx),
            ExitStream::Tls(s) => Pin::new(s).poll_flush(cx),
            ExitStream::Tunnel(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            ExitStream::Plain(s) => Pin::new(s).poll_shutdown(cx),
            ExitStream::Tls(s) => Pin::new(s).poll_shutdown(cx),
            ExitStream::Tunnel(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

pub(crate) fn tls_connector() -> &'static TlsConnector {
    TLS_CONNECTOR.get_or_init(|| {
        let mut root_store = rustls::RootCertStore::empty();
        root_store.add_trust_anchors(webpki_roots::TLS_SERVER_ROOTS.iter().map(|ta| {
            rustls::OwnedTrustAnchor::from_subject_spki_name_constraints(
                ta.subject,
                ta.spki,
                ta.name_constraints,
            )
        }));
        let config = rustls::ClientConfig::builder()
            .with_safe_defaults()
            .with_root_certificates(root_store)
            .with_no_client_auth();
        TlsConnector::from(Arc::new(config))
    })
}

async fn resolve_proxy_addrs(
    proxy: &ParsedExternalProxy,
    metrics: &SessionMetrics,
    doh: &DohClient,
    allow_test_loopback: bool,
) -> Result<Vec<SocketAddr>, String> {
    if let Ok(ip) = proxy.host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, proxy.port)]);
    }

    if proxy.is_tailnet {
        let lookup = tokio::time::timeout(Duration::from_secs(5), lookup_host((proxy.host.as_str(), proxy.port)));
        let sys_addrs: Vec<SocketAddr> = match lookup.await {
            Ok(Ok(addrs)) => addrs.collect(),
            Ok(Err(err)) => {
                metrics.exit_unreachable.fetch_add(1, Ordering::Relaxed);
                return Err(err.to_string());
            }
            Err(_) => {
                metrics.exit_unreachable.fetch_add(1, Ordering::Relaxed);
                return Err("external proxy host lookup timeout".into());
            }
        };
        if proxy.use_tls {
            // WebPKI authenticates an https proxy wherever it resolved (e.g. Tailscale Funnel).
            return Ok(sys_addrs);
        }
        // Plain-http credentials are only acceptable inside the tailnet: a ts.net name that
        // resolved anywhere else (MagicDNS down, a public resolver answering) must not get them.
        let tailnet: Vec<SocketAddr> = sys_addrs
            .into_iter()
            .filter(|a| is_tailnet_ip(a.ip()) || (allow_test_loopback && a.ip().is_loopback()))
            .collect();
        if tailnet.is_empty() {
            metrics.exit_unreachable.fetch_add(1, Ordering::Relaxed);
            return Err("tailnet proxy host did not resolve to a tailnet address".into());
        }
        return Ok(tailnet);
    }

    let usable = |ip: IpAddr| (allow_test_loopback && ip.is_loopback()) || !is_disallowed_public_dest_ip(ip);
    // The exit exists because system DNS here is not trusted: a poisoned public warning IP
    // looks usable, so ask DoH first and fall back to the system answer only without it.
    if let Ok(ips) = doh.lookup_public_ips(&proxy.host).await {
        let addrs: Vec<SocketAddr> = ips
            .into_iter()
            .filter(|ip| usable(*ip))
            .map(|ip| SocketAddr::new(ip, proxy.port))
            .collect();
        if !addrs.is_empty() {
            return Ok(addrs);
        }
    }
    let sys = tokio::time::timeout(Duration::from_secs(5), lookup_host((proxy.host.as_str(), proxy.port)))
        .await
        .map_err(|_| "external proxy host lookup timeout".to_string())?
        .map_err(|e| e.to_string())?;
    let addrs: Vec<SocketAddr> = sys.filter(|a| usable(a.ip())).collect();
    if addrs.is_empty() {
        Err("external proxy host resolved to no usable addresses".into())
    } else {
        Ok(addrs)
    }
}

async fn connect_exit_transport(
    proxy: &ParsedExternalProxy,
    metrics: &SessionMetrics,
    doh: &DohClient,
    allow_test_loopback: bool,
) -> Result<ExitStream, String> {
    if metrics.exit_node_active.load(Ordering::Relaxed) && !proxy.is_tailnet {
        metrics
            .exit_node_active_events
            .fetch_add(1, Ordering::Relaxed);
        return Err("double tunneling blocked while Tailscale Exit Node is active".into());
    }

    let addrs = resolve_proxy_addrs(proxy, metrics, doh, allow_test_loopback).await?;

    let (tcp, _) = connect_happy_eyeballs_addrs(addrs).await.map_err(|e| {
        if proxy.is_tailnet {
            metrics.exit_unreachable.fetch_add(1, Ordering::Relaxed);
        }
        e.to_string()
    })?;

    if !proxy.use_tls {
        return Ok(ExitStream::Plain(tcp));
    }

    let server_name = rustls::ServerName::try_from(proxy.host.as_str())
        .map_err(|_| "invalid TLS server name for external proxy".to_string())?;
    let tls = tokio::time::timeout(
        Duration::from_secs(8),
        tls_connector().connect(server_name, tcp),
    )
    .await
    .map_err(|_| "external proxy TLS handshake timeout".to_string())?
    .map_err(|e| format!("external proxy TLS error: {e}"))?;
    Ok(ExitStream::Tls(Box::new(tls)))
}

/// Opens a Stage-2 exit tunnel to an IP literal (no proxy-side name resolution, so no SSRF):
/// a TCP connection through the WireGuard tunnel, or a CONNECT through the HTTP(S) proxy.
pub async fn open_exit_tunnel(
    target_ip: IpAddr,
    target_port: u16,
    exit: &Exit,
    metrics: &SessionMetrics,
    doh: &DohClient,
    allow_test_loopback: bool,
) -> Result<ExitStream, String> {
    if !allow_test_loopback && is_disallowed_public_dest_ip(target_ip) {
        return Err("blocked private or Tailnet destination IP before external exit".into());
    }
    let proxy = match exit {
        // No breaker here: a refused or silent destination says nothing about the tunnel,
        // whose own health shows in its handshake state.
        Exit::Tunnel(tunnel) => {
            if metrics.exit_node_active.load(Ordering::Relaxed) {
                metrics.exit_node_active_events.fetch_add(1, Ordering::Relaxed);
                return Err("double tunneling blocked while Tailscale Exit Node is active".into());
            }
            return tunnel
                .connect(SocketAddr::new(target_ip, target_port), WG_CONNECT_TIMEOUT)
                .await
                .map(ExitStream::Tunnel)
                .map_err(|e| format!("{} exit: {e}", tunnel.name()));
        }
        Exit::Proxy(proxy) => proxy,
    };
    if is_circuit_open() {
        return Err("external proxy circuit open; cooling down".into());
    }
    match open_exit_tunnel_inner(target_ip, target_port, proxy, metrics, doh, allow_test_loopback)
        .await
    {
        Ok(stream) => {
            record_circuit_success();
            Ok(stream)
        }
        Err(err) => {
            record_circuit_failure();
            Err(err)
        }
    }
}

async fn open_exit_tunnel_inner(
    target_ip: IpAddr,
    target_port: u16,
    proxy: &ParsedExternalProxy,
    metrics: &SessionMetrics,
    doh: &DohClient,
    allow_test_loopback: bool,
) -> Result<ExitStream, String> {
    let mut stream = connect_exit_transport(proxy, metrics, doh, allow_test_loopback).await?;
    let status_line = send_connect(&mut stream, target_ip, target_port, proxy).await?;
    if !(status_line.starts_with("HTTP/1.1 200") || status_line.starts_with("HTTP/1.0 200")) {
        return Err(format!("external proxy rejected CONNECT: {status_line}"));
    }
    Ok(stream)
}

/// Sends an IP-literal CONNECT (with Basic auth when configured) and returns the status line.
async fn send_connect(
    stream: &mut ExitStream,
    target_ip: IpAddr,
    target_port: u16,
    proxy: &ParsedExternalProxy,
) -> Result<String, String> {
    let authority = match target_ip {
        IpAddr::V4(v4) => format!("{v4}:{target_port}"),
        IpAddr::V6(v6) => format!("[{v6}]:{target_port}"),
    };

    let mut req = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if !proxy.username.is_empty() || !proxy.password.is_empty() {
        let creds = format!("{}:{}", proxy.username, proxy.password);
        let encoded = base64::engine::general_purpose::STANDARD.encode(creds.as_bytes());
        req.push_str(&format!("Proxy-Authorization: Basic {encoded}\r\n"));
    }
    req.push_str("Proxy-Connection: keep-alive\r\n\r\n");

    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    stream.flush().await.map_err(|e| e.to_string())?;

    let mut resp_buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 512];
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err("external proxy CONNECT response timeout".into());
        };
        let n = tokio::time::timeout(remaining, stream.read(&mut chunk))
            .await
            .map_err(|_| "external proxy CONNECT read timeout".to_string())?
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("external proxy closed before CONNECT response".into());
        }
        resp_buf.extend_from_slice(&chunk[..n]);
        if resp_buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
        if resp_buf.len() >= 8192 {
            return Err("external proxy CONNECT header too large".into());
        }
    }

    let head = String::from_utf8_lossy(&resp_buf);
    Ok(head.lines().next().unwrap_or("").to_string())
}

/// What a CONNECT probe's status says about the proxy itself.
fn classify_probe_status(status_line: &str) -> Result<&'static str, String> {
    let code = status_line.split_whitespace().nth(1).unwrap_or("");
    match code {
        "200" => Ok("연결 성공"),
        "407" => Err("external proxy rejected CONNECT: 407 (check username/password)".into()),
        // A proxy that refuses to reach the probe target still accepted our credentials.
        "403" | "500" | "502" | "503" | "504" => Ok("인증 통과 (시험 대상 연결은 프록시가 거부)"),
        _ => Err(format!("external proxy rejected CONNECT: {status_line} (not an HTTP CONNECT proxy?)")),
    }
}

/// Probe target: a public anycast address any exit can reach without DNS.
const PROBE_TARGET: (IpAddr, u16) = (IpAddr::V4(std::net::Ipv4Addr::new(1, 1, 1, 1)), 443);

pub async fn test_external_proxy(
    proxy: &ParsedExternalProxy,
    metrics: &SessionMetrics,
    doh: &DohClient,
    allow_test_loopback: bool,
) -> Result<String, String> {
    let started = Instant::now();
    // TCP/TLS alone proves nothing about credentials or CONNECT support: send a real CONNECT.
    let mut stream = connect_exit_transport(proxy, metrics, doh, allow_test_loopback).await?;
    let status_line = send_connect(&mut stream, PROBE_TARGET.0, PROBE_TARGET.1, proxy).await?;
    let verdict = classify_probe_status(&status_line)?;
    reset_circuit_breaker();
    let ms = started.elapsed().as_millis();
    Ok(format!("{verdict} ({ms}ms)"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use tokio::net::TcpListener;

    static TEST_SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[tokio::test]
    async fn test_open_exit_tunnel_chunked_response_and_407_rejection() {
        let _guard = TEST_SERIAL.lock().await;
        reset_circuit_breaker();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            for idx in 0..2 {
                let (mut s, _) = listener.accept().await.unwrap();
                let mut req = [0u8; 1024];
                let _ = s.read(&mut req).await.unwrap();
                if idx == 0 {
                    s.write_all(b"HTTP/1.1 200 Con").await.unwrap();
                    tokio::time::sleep(Duration::from_millis(15)).await;
                    s.write_all(b"nection Established\r\nProxy-Agent: test\r\n\r\n")
                        .await
                        .unwrap();
                } else {
                    s.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
                        .await
                        .unwrap();
                }
            }
        });

        let proxy = Exit::Proxy(ParsedExternalProxy {
            use_tls: false,
            host: "127.0.0.1".into(),
            port,
            is_tailnet: false,
            username: "u".into(),
            password: "p".into(),
        });
        let metrics = SessionMetrics::default();
        let doh = DohClient::new(true, HashMap::new());
        let ok = open_exit_tunnel(
            "127.0.0.1".parse().unwrap(),
            443,
            &proxy,
            &metrics,
            &doh,
            true,
        )
        .await;
        assert!(ok.is_ok(), "chunked 200 CONNECT should succeed");

        let err = open_exit_tunnel(
            "127.0.0.1".parse().unwrap(),
            443,
            &proxy,
            &metrics,
            &doh,
            true,
        )
        .await
        .err()
        .expect("407 must be rejected");
        assert!(err.contains("407"));
        reset_circuit_breaker();
        let _ = server.await;
    }

    #[test]
    fn probe_status_separates_auth_from_target_policy() {
        assert!(classify_probe_status("HTTP/1.1 200 Connection established").is_ok());
        assert!(classify_probe_status("HTTP/1.1 502 Bad Gateway").is_ok());
        assert!(classify_probe_status("HTTP/1.0 500 Unable to connect").is_ok());
        assert!(classify_probe_status("HTTP/1.1 407 Proxy Authentication Required").unwrap_err().contains("407"));
        assert!(classify_probe_status("HTTP/1.1 405 Method Not Allowed").is_err());
        assert!(classify_probe_status("HTTP/1.1 400 Bad Request").is_err());
    }

    #[tokio::test]
    async fn test_exit_circuit_breaker_opens_and_resets() {
        let _guard = TEST_SERIAL.lock().await;
        reset_circuit_breaker();

        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_port = closed.local_addr().unwrap().port();
        drop(closed);

        let proxy = Exit::Proxy(ParsedExternalProxy {
            use_tls: false,
            host: "127.0.0.1".into(),
            port: dead_port,
            is_tailnet: false,
            username: String::new(),
            password: String::new(),
        });
        let metrics = SessionMetrics::default();
        let doh = DohClient::new(true, HashMap::new());

        for _ in 0..3 {
            let err = open_exit_tunnel(
                "127.0.0.1".parse().unwrap(),
                443,
                &proxy,
                &metrics,
                &doh,
                true,
            )
            .await
            .err()
            .unwrap();
            assert!(!err.contains("circuit open"), "should fail from connect first: {err}");
        }

        let open_err = open_exit_tunnel(
            "127.0.0.1".parse().unwrap(),
            443,
            &proxy,
            &metrics,
            &doh,
            true,
        )
        .await
        .err()
        .unwrap();
        assert!(open_err.contains("circuit open"));

        reset_circuit_breaker();
        assert!(!is_circuit_open());
    }
}
