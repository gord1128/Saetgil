use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Debug, Deserialize)]
struct MetricsSnapshot {
    proxy_total_conns: u64,
    doh_queries: u64,
    doh_recover_ok: u64,
    #[allow(dead_code)]
    doh_recover_fail: u64,
    local_split_ok: u64,
    local_split_fail: u64,
    stage2_ok: u64,
    #[allow(dead_code)]
    stage2_fail: u64,
    #[allow(dead_code)]
    http_451_ok: u64,
    #[allow(dead_code)]
    http_451_fail: u64,
    #[serde(default)]
    http_https_upgrade: u64,
    econnrefused: u64,
    tls_rst: u64,
    blackhole_timeout: u64,
    exit_node_active_events: u64,
    exit_unreachable: u64,
    #[allow(dead_code)]
    recovery_total_ms: u64,
    exit_node_active: bool,
    ext_connected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct AppConfig {
    auto_recover: bool,
    external_proxy_enabled: bool,
    external_proxy_url: String,
    external_proxy_username: String,
    external_proxy_password: String,
    sinkhole_ips: Vec<String>,
    extra_split_suffixes: Vec<String>,
    onboarding_done: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            auto_recover: true,
            external_proxy_enabled: false,
            external_proxy_url: String::new(),
            external_proxy_username: String::new(),
            external_proxy_password: String::new(),
            sinkhole_ips: Vec::new(),
            extra_split_suffixes: Vec::new(),
            onboarding_done: false,
        }
    }
}

#[derive(Debug, Deserialize)]
struct CtlReply {
    ok: bool,
    enabled: bool,
    proxy_port: u16,
    #[allow(dead_code)]
    generation: u64,
    metrics: Option<MetricsSnapshot>,
    #[serde(default)]
    failure: Option<HostFailure>,
    #[allow(dead_code)]
    config: Option<AppConfig>,
    message: Option<String>,
    #[allow(dead_code)]
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct HostFailure {
    reason: String,
}

#[derive(Debug, Deserialize)]
struct StatusReply {
    proxy_port: u16,
    enabled: bool,
    #[allow(dead_code)]
    generation: u64,
    #[serde(default)]
    bypass_suffixes: Vec<String>,
}

struct OriginStats {
    ping_reqs: AtomicU64,
    last_conn_hdr: tokio::sync::Mutex<String>,
}

async fn start_origin_server() -> io::Result<(u16, Arc<OriginStats>, tokio::task::JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let stats = Arc::new(OriginStats {
        ping_reqs: AtomicU64::new(0),
        last_conn_hdr: tokio::sync::Mutex::new(String::new()),
    });
    let stats_c = stats.clone();

    let handle = tokio::spawn(async move {
        let blob_chunk = Arc::new(vec![b'A'; 64 * 1024]);
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let _ = stream.set_nodelay(true);
            let chunk = blob_chunk.clone();
            let stats = stats_c.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                'conn: {
                    let Ok(n) = stream.read(&mut buf).await else {
                        break 'conn;
                    };
                    if n == 0 {
                        break 'conn;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let mut lines = req.split("\r\n");
                    let first = lines.next().unwrap_or("");
                    let path = first.split_whitespace().nth(1).unwrap_or("/");
                    let mut conn_hdr = String::new();
                    for line in lines {
                        if line.is_empty() {
                            break;
                        }
                        if let Some((k, v)) = line.split_once(':') {
                            if k.trim().eq_ignore_ascii_case("connection") {
                                conn_hdr = v.trim().to_ascii_lowercase();
                            }
                        }
                    }

                    if path.starts_with("/small") {
                        let body = [b'x'; 1024];
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        if stream.write_all(head.as_bytes()).await.is_err() {
                            break 'conn;
                        }
                        let _ = stream.write_all(&body).await;
                        break 'conn;
                    } else if path.starts_with("/blob50m") {
                        let mbps = parse_query_u64(path, "mbps").unwrap_or(0);
                        let total_bytes: usize = 50 * 1024 * 1024;
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nCache-Control: no-store\r\nContent-Length: {total_bytes}\r\nConnection: close\r\n\r\n"
                        );
                        if stream.write_all(head.as_bytes()).await.is_err() {
                            break 'conn;
                        }
                        let bytes_per_sec = (mbps as f64) * 1_000_000.0 / 8.0;
                        let started = Instant::now();
                        let mut sent: usize = 0;
                        while sent < total_bytes {
                            let to_send = (total_bytes - sent).min(chunk.len());
                            if stream.write_all(&chunk[..to_send]).await.is_err() {
                                break;
                            }
                            sent += to_send;
                            if mbps > 0 {
                                let target_secs = (sent as f64) / bytes_per_sec;
                                let elapsed = started.elapsed().as_secs_f64();
                                if target_secs > elapsed {
                                    tokio::time::sleep(Duration::from_secs_f64(target_secs - elapsed)).await;
                                }
                            }
                        }
                        break 'conn;
                    } else if path.starts_with("/e2e") {
                        let html = "<!doctype html><html><body><script>\nconst ping = () => fetch('/ping?phase=on1', { cache: 'no-store' }).catch(() => {});\nping();\nsetInterval(ping, 400);\n</script>e2e</body></html>";
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            html.len()
                        );
                        let _ = stream.write_all(head.as_bytes()).await;
                        let _ = stream.write_all(html.as_bytes()).await;
                        break 'conn;
                    } else if path.starts_with("/ping") {
                        stats.ping_reqs.fetch_add(1, Ordering::Relaxed);
                        *stats.last_conn_hdr.lock().await = conn_hdr.clone();
                        let body = format!("{{\"ok\":true,\"conn\":\"{conn_hdr}\"}}");
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(head.as_bytes()).await;
                        let _ = stream.write_all(body.as_bytes()).await;
                        break 'conn;
                    } else {
                        let body = b"ok";
                        let head = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n";
                        let _ = stream.write_all(head.as_bytes()).await;
                        let _ = stream.write_all(body).await;
                        break 'conn;
                    }
                }
            });
        }
    });
    Ok((port, stats, handle))
}

fn parse_query_u64(path: &str, key: &str) -> Option<u64> {
    let (_, query) = path.split_once('?')?;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return v.parse::<u64>().ok();
            }
        }
    }
    None
}

async fn start_echo_server() -> io::Result<(u16, tokio::task::JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                while let Ok(n) = s.read(&mut buf).await {
                    if n == 0 || s.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    Ok((port, handle))
}

/// Sink origin for the CONNECT hot-path bench: the first byte selects the behaviour.
/// `E` echoes the command byte followed by everything else; `D` writes 64 MiB of zeros.
async fn start_perf_sink() -> io::Result<(u16, tokio::task::JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                break;
            };
            let _ = s.set_nodelay(true);
            tokio::spawn(async move {
                let mut cmd = [0u8; 1];
                if s.read_exact(&mut cmd).await.is_err() {
                    return;
                }
                match cmd[0] {
                    b'E' => {
                        if s.write_all(b"E").await.is_err() {
                            return;
                        }
                        let mut buf = [0u8; 16 * 1024];
                        loop {
                            match s.read(&mut buf).await {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    if s.write_all(&buf[..n]).await.is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    b'D' => {
                        const TOTAL: usize = 64 * 1024 * 1024;
                        let zeros = vec![0u8; 64 * 1024];
                        let mut sent = 0usize;
                        while sent < TOTAL {
                            let n = (TOTAL - sent).min(zeros.len());
                            if s.write_all(&zeros[..n]).await.is_err() {
                                return;
                            }
                            sent += n;
                        }
                    }
                    _ => {}
                }
            });
        }
    });
    Ok((port, handle))
}

fn spawn_daemon(bin: &Path, run_dir: &Path, status_port: u16, test_resolve: Option<&str>) -> io::Result<Child> {
    let mut cmd = Command::new(bin);
    cmd.arg("daemon")
        .arg("--run-dir")
        .arg(run_dir)
        .arg("--config")
        .arg(run_dir.join("config.json"))
        .arg("--status-port")
        .arg(status_port.to_string())
        .arg("--test-allow-loopback-dest");
    if let Some(tr) = test_resolve {
        cmd.arg("--test-resolve").arg(tr);
    }
    cmd.stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
}

fn spawn_watchdog(bin: &Path, run_dir: &Path) -> io::Result<Child> {
    Command::new(bin)
        .arg("watchdog")
        .arg("--run-dir")
        .arg(run_dir)
        .arg("--interval-ms")
        .arg("2000")
        .arg("--timeout-ms")
        .arg("2000")
        .arg("--max-failures")
        .arg("2")
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn benchmark_daemon_uses_a_scratch_config() {
        let dir = std::env::temp_dir().join(format!("fd-bench-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let helper = dir.join("capture-args");
        fs::write(
            &helper,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"${0%/*}/args\"\n",
        )
        .unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
        let status = spawn_daemon(&helper, &dir, 0, None).unwrap().wait().unwrap();
        let args = fs::read_to_string(dir.join("args")).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(status.success());
        assert!(args.lines().collect::<Vec<_>>().windows(2).any(|pair| {
            pair[0] == "--config" && Path::new(pair[1]) == dir.join("config.json")
        }));
    }
}

fn run_ctl(bin: &Path, run_dir: &Path, cmd: &str) -> io::Result<CtlReply> {
    let out = Command::new(bin)
        .arg("ctl")
        .arg("--run-dir")
        .arg(run_dir)
        .arg(cmd)
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(
            format!("ctl {cmd} failed: {}", String::from_utf8_lossy(&out.stderr)),
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Reads the status port a daemon started with `--status-port 0` wrote to its run dir.
async fn wait_for_status_port_file(path: &Path) -> io::Result<u16> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(port) = fs::read_to_string(path).ok().and_then(|s| s.trim().parse().ok()) {
            return Ok(port);
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "status.port was not written"));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A port with no listener on 127.0.0.1 or ::1 (both probes are closed on return).
fn free_port_on_both_loopbacks() -> io::Result<u16> {
    for _ in 0..20 {
        let v4 = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = v4.local_addr()?.port();
        if std::net::TcpListener::bind(("::1", port)).is_ok() {
            return Ok(port);
        }
    }
    Err(io::Error::new(io::ErrorKind::AddrInUse, "no port free on both 127.0.0.1 and ::1"))
}

async fn wait_for_status(status_port: u16) -> io::Result<StatusReply> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok((code, body)) = raw_status_request(
            status_port,
            &format!("127.0.0.1:{status_port}"),
            None,
            Some("none"),
        )
        .await
        {
            if code == 200 {
                return serde_json::from_str(&body)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e));
            }
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "daemon status timeout"));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn raw_status_request(
    status_port: u16,
    host: &str,
    origin: Option<&str>,
    sec_fetch_site: Option<&str>,
) -> io::Result<(u16, String)> {
    let mut s = TcpStream::connect(("127.0.0.1", status_port)).await?;
    let mut req = format!("GET /status HTTP/1.1\r\nHost: {host}\r\n");
    if let Some(o) = origin {
        req.push_str(&format!("Origin: {o}\r\n"));
    }
    if let Some(sfs) = sec_fetch_site {
        req.push_str(&format!("Sec-Fetch-Site: {sfs}\r\n"));
    }
    req.push_str("Connection: close\r\n\r\n");
    s.write_all(req.as_bytes()).await?;

    let mut raw = String::new();
    s.read_to_string(&mut raw).await?;
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let code = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(0);
    Ok((code, body.to_string()))
}

async fn open_connect_tunnel(proxy_port: u16, target_port: u16) -> io::Result<TcpStream> {
    let mut s = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
    let _ = s.set_nodelay(true);
    let req = format!("CONNECT 127.0.0.1:{target_port} HTTP/1.1\r\nHost: 127.0.0.1:{target_port}\r\n\r\n");
    s.write_all(req.as_bytes()).await?;
    let mut buf = [0u8; 256];
    let n = s.read(&mut buf).await?;
    let head = String::from_utf8_lossy(&buf[..n]);
    if !head.starts_with("HTTP/1.1 200") {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionReset,
            format!("CONNECT failed: {head}"),
        ));
    }
    Ok(s)
}

async fn test_security_and_ipc(bin: &Path, run_dir: &Path, status_port: u16) -> io::Result<()> {
    let st = run_ctl(bin, run_dir, "status")?;
    assert!(st.ok && st.enabled && st.proxy_port > 0, "unexpected ctl status: {st:?}");

    // Test nm.sock rejects unauthorized foreign binary (saetgil-bench != saetgild CDHash)
    let nm_sock = run_dir.join("nm.sock");
    let mut nm = tokio::net::UnixStream::connect(&nm_sock).await?;
    let _ = nm.write_all(b"{\"cmd\":\"enable\"}\n").await;
    let mut line = [0u8; 512];
    match nm.read(&mut line).await {
        Ok(0) | Err(_) => {}
        Ok(n) => {
            panic!(
                "nm.sock must reject foreign binary via LOCAL_PEERTOKEN CDHash check, got: {}",
                String::from_utf8_lossy(&line[..n])
            );
        }
    }

    // Test /status header hardening
    let (code_host, _) = raw_status_request(status_port, "evil.example:43127", None, None).await?;
    assert_eq!(code_host, 403, "/status must reject invalid Host");

    let (code_origin, _) = raw_status_request(
        status_port,
        &format!("127.0.0.1:{status_port}"),
        Some("https://evil.example"),
        None,
    )
    .await?;
    assert_eq!(code_origin, 403, "/status must reject web Origin");

    let (code_sfs, _) = raw_status_request(
        status_port,
        &format!("127.0.0.1:{status_port}"),
        None,
        Some("cross-site"),
    )
    .await?;
    assert_eq!(code_sfs, 403, "/status must reject cross-site");

    let (code_ok, _) = raw_status_request(
        status_port,
        &format!("127.0.0.1:{status_port}"),
        None,
        Some("none"),
    )
    .await?;
    assert_eq!(code_ok, 200, "/status must accept valid SW-style request");

    println!("[PASS] IPC peer verification (ui.sock/nm.sock) & /status hardening");
    Ok(())
}

async fn wait_tunnel_eof(mut tunnel: TcpStream, max_wait: Duration) -> Duration {
    let started = Instant::now();
    let mut buf = [0u8; 64];
    loop {
        if started.elapsed() > max_wait {
            panic!("tunnel did not drop within {max_wait:?}");
        }
        match tokio::time::timeout(Duration::from_millis(200), tunnel.read(&mut buf)).await {
            Ok(Ok(0)) | Ok(Err(_)) => return started.elapsed(),
            _ => continue,
        }
    }
}

async fn test_fail_open_3split(bin: &Path, run_dir: &Path, _status_port: u16, echo_port: u16) -> io::Result<()> {
    // 1) User OFF
    let st1 = run_ctl(bin, run_dir, "status")?;
    let port1 = st1.proxy_port;
    let mut t1 = open_connect_tunnel(port1, echo_port).await?;
    t1.write_all(b"ping").await?;
    let mut pong = [0u8; 4];
    t1.read_exact(&mut pong).await?;
    assert_eq!(&pong, b"ping");

    let t_off = Instant::now();
    let dis = run_ctl(bin, run_dir, "disable")?;
    assert!(!dis.enabled && dis.proxy_port == 0);
    let drop_elapsed = wait_tunnel_eof(t1, Duration::from_secs(2)).await;
    let total_off_ms = t_off.elapsed().as_secs_f64() * 1000.0;
    assert!(drop_elapsed < Duration::from_millis(500));

    let dial_err = TcpStream::connect(("127.0.0.1", port1)).await.unwrap_err();
    assert_eq!(dial_err.kind(), io::ErrorKind::ConnectionRefused);

    let en = run_ctl(bin, run_dir, "enable")?;
    assert!(en.enabled && en.proxy_port != 0 && en.proxy_port != port1);
    let mut t_new = open_connect_tunnel(en.proxy_port, echo_port).await?;
    t_new.write_all(b"ok").await?;
    let mut ok = [0u8; 2];
    t_new.read_exact(&mut ok).await?;
    assert_eq!(&ok, b"ok");
    drop(t_new);

    println!(
        "[PASS] Fail-Open #1 (User OFF): tunnel drop + ECONNREFUSED in {total_off_ms:.1}ms; new port {} -> {}",
        port1, en.proxy_port
    );
    Ok(())
}

async fn test_crash_and_watchdog(bin: &Path, base_dir: &Path, status_port: u16, echo_port: u16) -> io::Result<()> {
    // 2) Crash
    let crash_dir = base_dir.join("crash");
    fs::create_dir_all(&crash_dir)?;
    let mut d_crash = spawn_daemon(bin, &crash_dir, status_port, None)?;
    let st = wait_for_status(status_port).await?;
    let t_crash = open_connect_tunnel(st.proxy_port, echo_port).await?;
    let t0 = Instant::now();
    d_crash.kill()?;
    let _ = d_crash.wait();
    let drop_crash = wait_tunnel_eof(t_crash, Duration::from_secs(2)).await;
    let err = TcpStream::connect(("127.0.0.1", st.proxy_port)).await.unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::ConnectionRefused);
    println!(
        "[PASS] Fail-Open #2 (Crash SIGKILL): tunnel closed in {:.1}ms (total {:.1}ms), ECONNREFUSED verified",
        drop_crash.as_secs_f64() * 1000.0,
        t0.elapsed().as_secs_f64() * 1000.0
    );

    // 3) Alive but Frozen (SIGSTOP -> Watchdog SIGKILL)
    let wd_dir = base_dir.join("wd");
    fs::create_dir_all(&wd_dir)?;
    let mut d_wd = spawn_daemon(bin, &wd_dir, status_port, None)?;
    let st_wd = wait_for_status(status_port).await?;
    let mut wd_proc = spawn_watchdog(bin, &wd_dir)?;
    tokio::time::sleep(Duration::from_millis(500)).await;

    let t_frozen = open_connect_tunnel(st_wd.proxy_port, echo_port).await?;
    let d_pid = d_wd.id() as libc::pid_t;
    unsafe { libc::kill(d_pid, libc::SIGSTOP) };
    let t_stop = Instant::now();

    let drop_wd = wait_tunnel_eof(t_frozen, Duration::from_secs(12)).await;
    let wait_status = d_wd.wait()?;
    let total_wd_s = t_stop.elapsed().as_secs_f64();
    let _ = wd_proc.kill();
    let _ = wd_proc.wait();
    assert!(!wait_status.success(), "expected SIGKILL termination");
    assert!(total_wd_s < 10.0, "watchdog took too long: {total_wd_s:.2}s");
    println!(
        "[PASS] Fail-Open #3 (Alive/Frozen SIGSTOP): watchdog SIGKILL + tunnel drop in {total_wd_s:.2}s (EOF {:.1}ms)",
        drop_wd.as_secs_f64() * 1000.0
    );
    Ok(())
}

async fn fetch_once(proxy_port: Option<u16>, origin_port: u16, path: &str) -> io::Result<(f64, usize)> {
    let started = Instant::now();
    let mut s = match proxy_port {
        Some(p) => TcpStream::connect(("127.0.0.1", p)).await?,
        None => TcpStream::connect(("127.0.0.1", origin_port)).await?,
    };
    let _ = s.set_nodelay(true);
    let req = match proxy_port {
        Some(_) => format!(
            "GET http://127.0.0.1:{origin_port}{path} HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n"
        ),
        None => format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n"
        ),
    };
    s.write_all(req.as_bytes()).await?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0usize;
    loop {
        let n = s.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        total += n;
    }
    Ok((started.elapsed().as_secs_f64(), total))
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

async fn run_perf_baseline(proxy_port: u16, origin_port: u16) -> io::Result<()> {
    // Warmup
    for _ in 0..5 {
        let _ = fetch_once(None, origin_port, "/small").await?;
        let _ = fetch_once(Some(proxy_port), origin_port, "/small").await?;
    }

    // 1) A/A noise check (OFF vs OFF, 100 each)
    let mut aa1 = Vec::with_capacity(100);
    let mut aa2 = Vec::with_capacity(100);
    for _ in 0..100 {
        aa1.push(fetch_once(None, origin_port, "/small").await?.0 * 1000.0);
        aa2.push(fetch_once(None, origin_port, "/small").await?.0 * 1000.0);
    }
    aa1.sort_by(|a, b| a.total_cmp(b));
    aa2.sort_by(|a, b| a.total_cmp(b));
    println!(
        "[BASELINE A/A] (n=100, local loopback reference) OFF1 p50={:.3}ms p95={:.3}ms | OFF2 p50={:.3}ms p95={:.3}ms | delta p95={:+.3}ms",
        percentile(&aa1, 0.50),
        percentile(&aa1, 0.95),
        percentile(&aa2, 0.50),
        percentile(&aa2, 0.95),
        percentile(&aa2, 0.95) - percentile(&aa1, 0.95),
    );

    // 2) Interleaved OFF vs ON latency (100 each)
    let mut off_ms = Vec::with_capacity(100);
    let mut on_ms = Vec::with_capacity(100);
    for i in 0..100 {
        if i % 2 == 0 {
            off_ms.push(fetch_once(None, origin_port, "/small").await?.0 * 1000.0);
            on_ms.push(fetch_once(Some(proxy_port), origin_port, "/small").await?.0 * 1000.0);
        } else {
            on_ms.push(fetch_once(Some(proxy_port), origin_port, "/small").await?.0 * 1000.0);
            off_ms.push(fetch_once(None, origin_port, "/small").await?.0 * 1000.0);
        }
    }
    off_ms.sort_by(|a, b| a.total_cmp(b));
    on_ms.sort_by(|a, b| a.total_cmp(b));
    println!(
        "[BASELINE LATENCY] (n=100, local loopback) OFF p50={:.3}ms p95={:.3}ms | ON p50={:.3}ms p95={:.3}ms | delta p50={:+.3}ms p95={:+.3}ms",
        percentile(&off_ms, 0.50),
        percentile(&off_ms, 0.95),
        percentile(&on_ms, 0.50),
        percentile(&on_ms, 0.95),
        percentile(&on_ms, 0.50) - percentile(&off_ms, 0.50),
        percentile(&on_ms, 0.95) - percentile(&off_ms, 0.95),
    );

    // 3) Throughput (50MB, n=10 each per bandwidth cap: 100M, 500M, 1G, unthrottled)
    for mbps in [100u64, 500, 1000, 0] {
        let path = format!("/blob50m?mbps={mbps}");
        let mut off_rates = Vec::with_capacity(10);
        let mut on_rates = Vec::with_capacity(10);
        for i in 0..10 {
            if i % 2 == 0 {
                let (dt, bytes) = fetch_once(None, origin_port, &path).await?;
                off_rates.push((bytes as f64 * 8.0) / (dt * 1_000_000.0));
                let (dt2, bytes2) = fetch_once(Some(proxy_port), origin_port, &path).await?;
                on_rates.push((bytes2 as f64 * 8.0) / (dt2 * 1_000_000.0));
            } else {
                let (dt2, bytes2) = fetch_once(Some(proxy_port), origin_port, &path).await?;
                on_rates.push((bytes2 as f64 * 8.0) / (dt2 * 1_000_000.0));
                let (dt, bytes) = fetch_once(None, origin_port, &path).await?;
                off_rates.push((bytes as f64 * 8.0) / (dt * 1_000_000.0));
            }
        }
        off_rates.sort_by(|a, b| a.total_cmp(b));
        on_rates.sort_by(|a, b| a.total_cmp(b));
        let off_med = percentile(&off_rates, 0.50);
        let on_med = percentile(&on_rates, 0.50);
        let retention = (on_med / off_med) * 100.0;
        let label = if mbps == 0 {
            "unthrottled".to_string()
        } else {
            format!("{mbps}Mbps")
        };
        println!(
            "[BASELINE THROUGHPUT 50MB @ {label}] (n=10, local loopback) OFF median={off_med:.1} Mbps | ON median={on_med:.1} Mbps | retention={retention:.1}%"
        );
    }
    Ok(())
}

/// Chromium executable the real-browser E2E suites drive: the path in `SAETGIL_BENCH_BROWSER`,
/// defaulting to Aside.
fn bench_browser_bin() -> PathBuf {
    std::env::var_os("SAETGIL_BENCH_BROWSER")
        .filter(|value| !value.is_empty())
        .map_or_else(
            || PathBuf::from("/Applications/Aside.app/Contents/MacOS/Aside"),
            PathBuf::from,
        )
}

async fn run_aside_e2e(bin: &Path, run_dir: &Path, status_port: u16, origin_port: u16, stats: Arc<OriginStats>) -> io::Result<()> {
    let browser_bin = bench_browser_bin();
    let ext_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extension");
    if !browser_bin.exists() || !ext_dir.exists() {
        println!("[SKIP] Headless browser E2E: missing browser executable or extension/");
        return Ok(());
    }

    let profile_dir = std::env::temp_dir().join(format!("saetgil-t1-aside-{}", std::process::id()));
    let _ = fs::remove_dir_all(&profile_dir);
    fs::create_dir_all(&profile_dir)?;

    let cdp_port: u16 = 43133;
    let mut aside = Command::new(&browser_bin)
        .arg("--headless=new")
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg(format!("--load-extension={}", ext_dir.display()))
        .arg(format!("--remote-debugging-port={cdp_port}"))
        .arg("--host-resolver-rules=MAP bench.saetgil.test 127.0.0.1")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;

    // Let the browser cold profile and MV3 extension SW settle before opening /e2e tab
    tokio::time::sleep(Duration::from_millis(2500)).await;

    // Open /e2e tab via CDP /json/new once DevTools port is ready
    let e2e_url = format!("http://bench.saetgil.test:{origin_port}/e2e");
    let cdp_deadline = Instant::now() + Duration::from_secs(6);
    let mut tab_opened = false;
    while Instant::now() < cdp_deadline {
        if let Ok(mut s) = TcpStream::connect(("127.0.0.1", cdp_port)).await {
            let req = format!(
                "PUT /json/new?{e2e_url} HTTP/1.1\r\nHost: 127.0.0.1:{cdp_port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            if s.write_all(req.as_bytes()).await.is_ok() {
                let mut buf = [0u8; 2048];
                if let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(2), s.read(&mut buf)).await {
                    let resp = String::from_utf8_lossy(&buf[..n]);
                    if resp.starts_with("HTTP/1.1 200") {
                        tab_opened = true;
                        break;
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    // Wait for /ping?phase=on1 routed through saetgild (Connection: close)
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut saw_on1_proxied = false;
    while tab_opened && Instant::now() < deadline {
        if stats.ping_reqs.load(Ordering::Relaxed) >= 1 {
            let hdr = stats.last_conn_hdr.lock().await.clone();
            if hdr == "close" {
                saw_on1_proxied = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    // Rotate OFF -> ON and ensure Fail-Open DIRECT works immediately while OFF
    let st_before = run_ctl(bin, run_dir, "status")?;
    let dis = run_ctl(bin, run_dir, "disable")?;
    assert!(!dis.enabled && dis.proxy_port == 0);
    let st_http_off = wait_for_status(status_port).await?;
    assert!(!st_http_off.enabled && st_http_off.proxy_port == 0);

    // Wait for a DIRECT /ping while saetgild is OFF (Connection: keep-alive or non-close)
    let reqs_at_off = stats.ping_reqs.load(Ordering::Relaxed);
    let off_deadline = Instant::now() + Duration::from_secs(5);
    let mut saw_off_direct = false;
    while tab_opened && Instant::now() < off_deadline {
        if stats.ping_reqs.load(Ordering::Relaxed) > reqs_at_off {
            let hdr = stats.last_conn_hdr.lock().await.clone();
            if hdr != "close" {
                saw_off_direct = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    let en = run_ctl(bin, run_dir, "enable")?;
    assert!(en.enabled && en.proxy_port != st_before.proxy_port);
    let st_http_on = wait_for_status(status_port).await?;
    assert!(st_http_on.enabled && st_http_on.proxy_port == en.proxy_port);

    let _ = aside.kill();
    let _ = aside.wait();
    let _ = fs::remove_dir_all(&profile_dir);

    let obs_reqs = stats.ping_reqs.load(Ordering::Relaxed);
    let obs_hdr = stats.last_conn_hdr.lock().await.clone();
    assert!(tab_opened, "CDP PUT /json/new failed to open /e2e tab");
    assert!(
        saw_on1_proxied,
        "browser initial request did not route through saetgild proxy (ping_reqs={obs_reqs}, last_conn_hdr={obs_hdr:?})"
    );
    assert!(
        saw_off_direct,
        "browser did not fail open to DIRECT when saetgild turned OFF (ping_reqs={obs_reqs}, last_conn_hdr={obs_hdr:?})"
    );
    println!(
        "[PASS] Headless browser E2E: /ping routed via saetgild (close), Fail-Open DIRECT on OFF (keep-alive), rotated port {} -> {}",
        st_before.proxy_port, en.proxy_port
    );
    Ok(())
}

fn send_tcp_rst(stream: TcpStream) {
    let fd = stream.as_raw_fd();
    let linger = libc::linger {
        l_onoff: 1,
        l_linger: 0,
    };
    unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_LINGER,
            &linger as *const libc::linger as *const libc::c_void,
            std::mem::size_of::<libc::linger>() as libc::socklen_t,
        );
    }
    drop(stream);
}

fn build_pq_client_hello(sni: &str, include_early_data: bool) -> Vec<u8> {
    let mut exts = Vec::new();
    let pq_payload = vec![0xab; 1280];
    exts.extend_from_slice(&0x0033u16.to_be_bytes());
    exts.extend_from_slice(&(pq_payload.len() as u16).to_be_bytes());
    exts.extend_from_slice(&pq_payload);

    let pad_payload = vec![0x00; 450];
    exts.extend_from_slice(&0x0015u16.to_be_bytes());
    exts.extend_from_slice(&(pad_payload.len() as u16).to_be_bytes());
    exts.extend_from_slice(&pad_payload);

    let sni_bytes = sni.as_bytes();
    let entry_len = 1 + 2 + sni_bytes.len();
    let ext0_len = 2 + entry_len;
    exts.extend_from_slice(&0x0000u16.to_be_bytes());
    exts.extend_from_slice(&(ext0_len as u16).to_be_bytes());
    exts.extend_from_slice(&(entry_len as u16).to_be_bytes());
    exts.push(0x00);
    exts.extend_from_slice(&(sni_bytes.len() as u16).to_be_bytes());
    exts.extend_from_slice(sni_bytes);

    if include_early_data {
        exts.extend_from_slice(&0x002au16.to_be_bytes());
        exts.extend_from_slice(&0u16.to_be_bytes());
    }

    let mut hs_body = Vec::new();
    hs_body.extend_from_slice(&[0x03, 0x03]);
    hs_body.extend_from_slice(&[0x11; 32]);
    hs_body.push(32);
    hs_body.extend_from_slice(&[0x22; 32]);
    hs_body.extend_from_slice(&4u16.to_be_bytes());
    hs_body.extend_from_slice(&[0x13, 0x01, 0x13, 0x02]);
    hs_body.push(1);
    hs_body.push(0);
    hs_body.extend_from_slice(&(exts.len() as u16).to_be_bytes());
    hs_body.extend_from_slice(&exts);

    let hs_len = hs_body.len();
    let mut hs = Vec::with_capacity(4 + hs_len);
    hs.push(0x01);
    hs.push(((hs_len >> 16) & 0xff) as u8);
    hs.push(((hs_len >> 8) & 0xff) as u8);
    hs.push((hs_len & 0xff) as u8);
    hs.extend_from_slice(&hs_body);

    let mut rec = Vec::with_capacity(5 + hs.len());
    rec.extend_from_slice(&[
        0x16,
        0x03,
        0x01,
        ((hs.len() >> 8) & 0xff) as u8,
        (hs.len() & 0xff) as u8,
    ]);
    rec.extend_from_slice(&hs);
    rec
}

#[derive(Clone, Copy, PartialEq)]
enum DpiMode {
    /// Unsplit ClientHello -> TCP RST.
    Rst,
    /// Unsplit ClientHello -> silence while holding the socket open.
    Blackhole,
    /// Like `Rst`, but a connection that stays silent for 300 ms is closed (server idle
    /// timeout), so a browser preconnect socket goes stale before its ClientHello.
    RstIdleClose,
}

/// Mock SNI DPI: an unsplit ClientHello carrying `sni` is blocked per `mode`;
/// a ClientHello split across two TLS records gets `OK-SPLIT`.
async fn start_mock_dpi_server(
    sni: &'static str,
    mode: DpiMode,
) -> io::Result<(u16, Arc<AtomicU64>, tokio::task::JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let split_accepted = Arc::new(AtomicU64::new(0));
    let split_c = split_accepted.clone();

    let handle = tokio::spawn(async move {
        while let Ok((s, _)) = listener.accept().await {
            tokio::spawn(serve_mock_dpi_conn(s, sni.as_bytes(), mode, split_c.clone()));
        }
    });
    Ok((port, split_accepted, handle))
}

/// Reads one whole TLS record (header and body). The DPI verdict depends on records, not on
/// how TCP happened to batch them: on a loaded machine both split records can arrive in one
/// read, which a read-based check took for an unsplit hello.
async fn read_tls_record(s: &mut TcpStream) -> Option<Vec<u8>> {
    let mut record = vec![0u8; 5];
    s.read_exact(&mut record).await.ok()?;
    let len = usize::from(u16::from_be_bytes([record[3], record[4]]));
    record.resize(5 + len, 0);
    s.read_exact(&mut record[5..]).await.ok()?;
    Some(record)
}

async fn serve_mock_dpi_conn(mut s: TcpStream, needle: &'static [u8], mode: DpiMode, split_c: Arc<AtomicU64>) {
    let first = if mode == DpiMode::RstIdleClose {
        match tokio::time::timeout(Duration::from_millis(300), read_tls_record(&mut s)).await {
            Ok(r) => r,
            Err(_) => return, // idle: close the socket
        }
    } else {
        read_tls_record(&mut s).await
    };
    let Some(first) = first else {
        return;
    };

    // Unsplit ClientHello -> full SNI visible in the first record -> DPI injects TCP RST!
    if first.windows(needle.len()).any(|w| w == needle) {
        if mode == DpiMode::Blackhole {
            // Swallow the handshake and never answer, holding the socket open.
            tokio::time::sleep(Duration::from_secs(30)).await;
            drop(s);
        } else {
            send_tcp_rst(s);
        }
        return;
    }

    // Split ClientHello -> the SNI completes only in the second TLS record.
    let Ok(Some(second)) = tokio::time::timeout(Duration::from_secs(2), read_tls_record(&mut s)).await else {
        return;
    };
    if first[0] == 0x16 && second[0] == 0x16 {
        let mut reassembled = first[5..].to_vec();
        reassembled.extend_from_slice(&second[5..]);
        if reassembled.windows(needle.len()).any(|w| w == needle) {
            split_c.fetch_add(1, Ordering::Relaxed);
            let mut reply = vec![0x16, 0x03, 0x03, 0x00, 0x04, 0x02, 0x00, 0x00, 0x00];
            reply.extend_from_slice(b"OK-SPLIT");
            let _ = s.write_all(&reply).await;
            let _ = s.flush().await;
        }
    }
}

/// How a connection's first TLS record arrived at a mock origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HelloArrival {
    /// One record carrying the complete ClientHello.
    Unsplit,
    /// The first record is shorter than the full ClientHello (the split form).
    Split,
}

/// A TLS-ish origin that is merely slow, not blackholed: it answers an unsplit ClientHello
/// after 6 s (past the 4 s first-byte timeout) with a fake ServerHello and keeps the socket
/// open briefly, while it never answers the split form and holds the socket.
async fn start_slow_origin_server() -> io::Result<(
    u16,
    Arc<tokio::sync::Mutex<Vec<HelloArrival>>>,
    tokio::task::JoinHandle<()>,
)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let arrivals = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let arrivals_c = arrivals.clone();
    let handle = tokio::spawn(async move {
        while let Ok((s, _)) = listener.accept().await {
            tokio::spawn(serve_slow_origin_conn(s, arrivals_c.clone()));
        }
    });
    Ok((port, arrivals, handle))
}

/// Classifies a ClientHello by its first TLS record header: a first record shorter than the
/// complete handshake means the hello was sent split.
fn classify_client_hello(first: &[u8]) -> Option<HelloArrival> {
    if first.len() < 9 || first[0] != 0x16 || first[5] != 0x01 {
        return None;
    }
    let rec_len = u16::from_be_bytes([first[3], first[4]]) as usize;
    let hs_len = ((first[6] as usize) << 16) | ((first[7] as usize) << 8) | (first[8] as usize);
    if rec_len < 4 + hs_len {
        Some(HelloArrival::Split)
    } else {
        Some(HelloArrival::Unsplit)
    }
}

async fn serve_slow_origin_conn(
    mut s: TcpStream,
    arrivals: Arc<tokio::sync::Mutex<Vec<HelloArrival>>>,
) {
    // Wait for enough bytes to read the first record and handshake headers.
    let mut first = Vec::with_capacity(2048);
    let mut tmp = vec![0u8; 8192];
    while first.len() < 9 {
        let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(2), s.read(&mut tmp)).await else {
            return;
        };
        if n == 0 {
            return;
        }
        first.extend_from_slice(&tmp[..n]);
    }
    let Some(kind) = classify_client_hello(&first) else {
        return;
    };
    arrivals.lock().await.push(kind);
    match kind {
        HelloArrival::Unsplit => {
            // A slow but working origin: answer after the proxy's 4 s first-byte timeout.
            tokio::time::sleep(Duration::from_secs(6)).await;
            let reply = [0x16, 0x03, 0x03, 0x00, 0x04, 0x02, 0x00, 0x00, 0x00];
            if s.write_all(&reply).await.is_err() || s.flush().await.is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        HelloArrival::Split => {
            // The split form is blocked: never answer, hold the socket open.
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    }
}

/// Same port P on both loopbacks: 127.0.0.1:P plays an ISP warning server reached through a
/// poisoned public answer (resets every handshake, split or not), and [::1]:P is the real
/// origin behind SNI DPI, which only answers a split ClientHello.
async fn start_warning_v4_dpi_v6_pair(
    sni: &'static str,
) -> io::Result<(u16, Arc<AtomicU64>, Vec<tokio::task::JoinHandle<()>>)> {
    let splits = Arc::new(AtomicU64::new(0));
    for _ in 0..20 {
        let v4 = TcpListener::bind("127.0.0.1:0").await?;
        let port = v4.local_addr()?.port();
        let Ok(v6) = TcpListener::bind(("::1", port)).await else {
            continue;
        };
        let warning_task = tokio::spawn(async move {
            while let Ok((mut s, _)) = v4.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    send_tcp_rst(s);
                });
            }
        });
        let split_c = splits.clone();
        let origin_task = tokio::spawn(async move {
            while let Ok((s, _)) = v6.accept().await {
                tokio::spawn(serve_mock_dpi_conn(s, sni.as_bytes(), DpiMode::Rst, split_c.clone()));
            }
        });
        return Ok((port, splits, vec![warning_task, origin_task]));
    }
    Err(io::Error::new(io::ErrorKind::AddrInUse, "no port free on both 127.0.0.1 and ::1"))
}

async fn start_post_server_hello_rst_server() -> io::Result<(u16, tokio::task::JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let Ok(n) = s.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let sh = [0x16, 0x03, 0x03, 0x00, 0x04, 0x02, 0x00, 0x00, 0x00];
                if s.write_all(&sh).await.is_err() || s.flush().await.is_err() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
                send_tcp_rst(s);
            });
        }
    });
    Ok((port, handle))
}

/// Drops a `:port` suffix so the Host header can be matched by name.
fn strip_host_port(host: &str) -> &str {
    if let Some((name, port)) = host.rsplit_once(':') {
        if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) {
            return name;
        }
    }
    host
}

/// Mock origin that mimics the Korean ISP plain-HTTP injection: a blocked name gets a
/// warning redirect, a clean name reaches the real origin. Records every Host value.
async fn start_http_warning_injection_origin(
) -> io::Result<(u16, Arc<tokio::sync::Mutex<Vec<String>>>, tokio::task::JoinHandle<()>)> {
    const WARN_WARNING_OR_KR: &[u8] =
        b"HTTP/1.0 302 Redirect\r\nLocation: http://warning.or.kr\r\nConnection: close\r\n\r\n";
    const WARN_KCOPA: &[u8] =
        b"HTTP/1.0 302 Redirect\r\nLocation: http://warninge.kcopa.or.kr/\r\nConnection: close\r\n\r\n";
    const OK_200: &[u8] =
        b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\nreal-origin";

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let hosts = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let hosts_c = hosts.clone();

    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let hosts = hosts_c.clone();
            tokio::spawn(async move {
                let mut buf = Vec::with_capacity(1024);
                let mut tmp = [0u8; 1024];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    if buf.len() > 64 * 1024 {
                        return;
                    }
                    let Ok(n) = stream.read(&mut tmp).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let head = String::from_utf8_lossy(&buf);
                let Some(host) = head.lines().find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    if name.eq_ignore_ascii_case("host") {
                        Some(value.trim().to_string())
                    } else {
                        None
                    }
                }) else {
                    return;
                };
                hosts.lock().await.push(host.clone());
                let resp: &[u8] = match strip_host_port(&host) {
                    "blocked.saetgil.test" => WARN_WARNING_OR_KR,
                    "always.saetgil.test" => WARN_KCOPA,
                    "clean.saetgil.test" => OK_200,
                    _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                };
                let _ = stream.write_all(resp).await;
                let _ = stream.flush().await;
                let _ = stream.shutdown().await;
            });
        }
    });
    Ok((port, hosts, handle))
}

/// Reads one relayed HTTP response: stops once the head plus any declared body has arrived.
async fn read_full_http_response(stream: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let mut head_end: Option<usize> = None;
    let mut content_len: Option<usize> = None;
    loop {
        if let Some(end) = head_end {
            match content_len {
                Some(cl) if buf.len() >= end + cl => return Ok(buf),
                None => return Ok(buf),
                _ => {}
            }
        }
        match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut tmp)).await {
            Ok(Ok(0)) => return Ok(buf),
            Ok(Ok(n)) => {
                buf.extend_from_slice(&tmp[..n]);
                if head_end.is_none() {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        head_end = Some(pos + 4);
                        let head = String::from_utf8_lossy(&buf[..pos]).to_ascii_lowercase();
                        content_len = head.lines().find_map(|l| {
                            l.strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse::<usize>().ok())
                        });
                    }
                }
            }
            Ok(Err(e)) => return Err(e),
            Err(_) => return Ok(buf),
        }
    }
}

async fn run_t2_suite(bin: &Path, base_dir: &Path, echo_port: u16) -> Result<(), Box<dyn std::error::Error>> {
    let t2_dir = base_dir.join("t2");
    fs::create_dir_all(&t2_dir)?;

    let (dpi_port, dpi_splits, _dpi_task) = start_mock_dpi_server("sni-block.saetgil.test", DpiMode::Rst).await?;
    let (blackhole_port, blackhole_splits, _blackhole_task) =
        start_mock_dpi_server("blackhole.saetgil.test", DpiMode::Blackhole).await?;
    let (slow_port, slow_arrivals, _slow_task) = start_slow_origin_server().await?;
    let (stale_port, stale_splits, _stale_task) =
        start_mock_dpi_server("stale.saetgil.test", DpiMode::RstIdleClose).await?;
    let (post_sh_port, _post_sh_task) = start_post_server_hello_rst_server().await?;
    let (ip_block_port, _ip_block_tasks) = start_rst_v4_echo_v6_pair().await?;
    let (warn_port, warn_splits, _warn_tasks) = start_warning_v4_dpi_v6_pair("warn.saetgil.test").await?;
    // Nothing listens on refused_port on either loopback; the mock exit dials the [::1] echo.
    let refused_port = free_port_on_both_loopbacks()?;
    // A local address whose connect only times out: what an IP-level block looks like.
    let silent_dest = start_silent_destination().await?;
    let mut dial_override = HashMap::from([(refused_port, format!("[::1]:{ip_block_port}"))]);
    if let Some(d) = &silent_dest {
        dial_override.insert(d.port, format!("[::1]:{ip_block_port}"));
    }
    let (exit_port, exit_connects, _exit_task) =
        start_mock_exit_proxy("t2user", "t2pass", dial_override).await?;
    let (http_port, http_hosts, _http_task) = start_http_warning_injection_origin().await?;

    let mut cmd = Command::new(bin);
    cmd.arg("daemon")
        .arg("--run-dir")
        .arg(&t2_dir)
        .arg("--config")
        .arg(t2_dir.join("config.json"))
        // OS-assigned status port (read back from status.port) so a live daemon or a parallel
        // run can never collide with the bench.
        .arg("--status-port")
        .arg("0")
        .arg("--test-allow-loopback-dest")
        .arg("--test-resolve")
        .arg("he.saetgil.test=::1,127.0.0.1")
        .arg("--test-resolve")
        .arg("poison.saetgil.test=10.255.255.1")
        .arg("--test-doh-resolve")
        .arg("poison.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("sni-block.saetgil.test=127.0.0.1")
        .arg("--test-doh-resolve")
        .arg("sni-block.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("post-sh.saetgil.test=127.0.0.1")
        .arg("--test-doh-resolve")
        .arg("post-sh.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("blackhole.saetgil.test=127.0.0.1")
        .arg("--test-doh-resolve")
        .arg("blackhole.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("slow.saetgil.test=127.0.0.1")
        .arg("--test-doh-resolve")
        .arg("slow.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("ip-block.saetgil.test=127.0.0.1")
        .arg("--test-doh-resolve")
        .arg("ip-block.saetgil.test=::1")
        .arg("--test-resolve")
        .arg("stale.saetgil.test=127.0.0.1")
        .arg("--test-doh-resolve")
        .arg("stale.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("adblock.saetgil.test=0.0.0.0,::")
        .arg("--test-doh-resolve")
        .arg("adblock.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("warn.saetgil.test=127.0.0.1")
        .arg("--test-doh-resolve")
        .arg("warn.saetgil.test=::1")
        .arg("--sinkhole-ip")
        .arg("127.0.0.9")
        .arg("--test-resolve")
        .arg("sinkhttp.saetgil.test=127.0.0.9")
        .arg("--test-doh-resolve")
        .arg("sinkhttp.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("refused.saetgil.test=127.0.0.1")
        .arg("--test-doh-resolve")
        .arg("refused.saetgil.test=::1")
        .arg("--test-resolve")
        .arg("mixed6.saetgil.test=::,127.0.0.1")
        .arg("--test-resolve")
        .arg("mixedpriv.saetgil.test=10.255.255.1,127.0.0.1")
        .arg("--test-resolve")
        .arg("blocked.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("always.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("clean.saetgil.test=127.0.0.1");
    if let Some(d) = &silent_dest {
        cmd.arg("--test-resolve").arg(format!("ipblock.saetgil.test={}", d.ip));
    }
    cmd.stdout(Stdio::null()).stderr(Stdio::inherit());
    let mut daemon = cmd.spawn()?;
    let status_port = wait_for_status_port_file(&t2_dir.join("status.port")).await?;
    let st = wait_for_status(status_port).await?;
    let proxy_port = st.proxy_port;

    let res: Result<(), Box<dyn std::error::Error>> = async {
        // Test 1: Happy Eyeballs 0 false positives (::1 fails, 127.0.0.1 succeeds)
        let mut s_he = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let req_he = format!("CONNECT he.saetgil.test:{echo_port} HTTP/1.1\r\nHost: he.saetgil.test:{echo_port}\r\n\r\n");
        s_he.write_all(req_he.as_bytes()).await?;
        let mut hbuf = [0u8; 256];
        let hn = s_he.read(&mut hbuf).await?;
        assert!(String::from_utf8_lossy(&hbuf[..hn]).starts_with("HTTP/1.1 200"));
        s_he.write_all(b"he-ok").await?;
        let mut ebuf = [0u8; 5];
        s_he.read_exact(&mut ebuf).await?;
        assert_eq!(&ebuf, b"he-ok");
        drop(s_he);
        let m1 = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        assert_eq!(m1.doh_queries, 0, "Happy Eyeballs must trigger 0 DoH queries");
        assert_eq!(m1.local_split_ok, 0);
        println!("[PASS] T2-1 Happy Eyeballs (::1 fail / 127.0.0.1 ok): 0 false positives");

        // Test 2: Rule 1 DNS poisoning -> DoH recovery
        let mut s_p = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let req_p = format!("CONNECT poison.saetgil.test:{echo_port} HTTP/1.1\r\nHost: poison.saetgil.test:{echo_port}\r\n\r\n");
        s_p.write_all(req_p.as_bytes()).await?;
        let pn = s_p.read(&mut hbuf).await?;
        assert!(String::from_utf8_lossy(&hbuf[..pn]).starts_with("HTTP/1.1 200"));
        s_p.write_all(b"doh-ok").await?;
        let mut pbuf = [0u8; 6];
        s_p.read_exact(&mut pbuf).await?;
        assert_eq!(&pbuf, b"doh-ok");
        drop(s_p);
        let m2 = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        assert_eq!(m2.doh_recover_ok, 1);
        println!("[PASS] T2-2 Rule 1 DNS Poisoning (10.255.255.1 -> DoH 127.0.0.1): doh_recover_ok=1");

        // Test 3: 1850B PQ ClientHello SNI LOCAL_SPLIT on the same IP first (no DoH). Run #1 eats the
        // RST and learns the host; run #2 sends the split ClientHello up front (no RST at all).
        for run_idx in 1..=2 {
            let before = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
            let mut s_dpi = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
            let req_dpi = format!("CONNECT sni-block.saetgil.test:{dpi_port} HTTP/1.1\r\nHost: sni-block.saetgil.test:{dpi_port}\r\n\r\n");
            s_dpi.write_all(req_dpi.as_bytes()).await?;
            let dn = s_dpi.read(&mut hbuf).await?;
            assert!(String::from_utf8_lossy(&hbuf[..dn]).starts_with("HTTP/1.1 200"));

            let pq_ch = build_pq_client_hello("sni-block.saetgil.test", false);
            assert!(pq_ch.len() > 1800);
            s_dpi.write_all(&pq_ch).await?;

            let mut resp = [0u8; 64];
            let rn = tokio::time::timeout(Duration::from_secs(3), s_dpi.read(&mut resp)).await??;
            assert!(
                resp[..rn].windows(8).any(|w| w == b"OK-SPLIT"),
                "run #{run_idx} expected ServerHello+OK-SPLIT, got {:?}",
                &resp[..rn]
            );
            drop(s_dpi);

            let after = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
            assert_eq!(after.doh_queries - before.doh_queries, 0, "split must be tried before DoH");
            assert_eq!(after.local_split_ok - before.local_split_ok, 1, "LOCAL_SPLIT must succeed");
            let expected_rst = if run_idx == 1 { 1 } else { 0 };
            assert_eq!(
                after.tls_rst - before.tls_rst,
                expected_rst,
                "run #{run_idx}: known split host must skip the RST round trip"
            );
        }
        assert_eq!(dpi_splits.load(Ordering::Relaxed), 2);
        println!("[PASS] T2-3 PQ ClientHello (1850B+) SNI LOCAL_SPLIT before DoH (DoH=0, split_ok=2) + known split host skips RST on run #2");

        // Test 3b: split fails on the same IP (IP-level block) -> DoH new IP recovers
        let before_3b = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        let mut s_ip = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let req_ip = format!("CONNECT ip-block.saetgil.test:{ip_block_port} HTTP/1.1\r\nHost: ip-block.saetgil.test:{ip_block_port}\r\n\r\n");
        s_ip.write_all(req_ip.as_bytes()).await?;
        let ipn = s_ip.read(&mut hbuf).await?;
        assert!(String::from_utf8_lossy(&hbuf[..ipn]).starts_with("HTTP/1.1 200"));
        let ch_ip = build_pq_client_hello("ip-block.saetgil.test", false);
        s_ip.write_all(&ch_ip).await?;
        let mut echo_head = [0u8; 3];
        tokio::time::timeout(Duration::from_secs(5), s_ip.read_exact(&mut echo_head)).await??;
        // The DoH address gets the split form, so the echo starts with a TLS handshake record.
        assert_eq!(&echo_head[..], &ch_ip[..3], "DoH-recovered [::1] echo must return the ClientHello");
        drop(s_ip);
        let after_3b = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        assert_eq!(after_3b.local_split_fail - before_3b.local_split_fail, 1, "split is tried first and fails");
        assert_eq!(after_3b.doh_queries - before_3b.doh_queries, 1);
        assert_eq!(after_3b.doh_recover_ok - before_3b.doh_recover_ok, 1);
        println!("[PASS] T2-3b IP-level block: split fails on 127.0.0.1 -> DoH new IP [::1] recovers (doh_recover_ok=1)");

        // Test 4: 0-RTT early_data (0x002a) exclusion
        let m_before_0rtt = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        let mut s_0rtt = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let req_0rtt = format!("CONNECT sni-block.saetgil.test:{dpi_port} HTTP/1.1\r\nHost: sni-block.saetgil.test:{dpi_port}\r\n\r\n");
        s_0rtt.write_all(req_0rtt.as_bytes()).await?;
        let _ = s_0rtt.read(&mut hbuf).await?;
        let pq_0rtt = build_pq_client_hello("sni-block.saetgil.test", true);
        s_0rtt.write_all(&pq_0rtt).await?;
        let mut zbuf = [0u8; 64];
        let zres = s_0rtt.read(&mut zbuf).await;
        assert!(matches!(zres, Ok(0) | Err(_)), "0-RTT early_data must NOT recover");
        let m_after_0rtt = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        assert_eq!(m_after_0rtt.local_split_ok, m_before_0rtt.local_split_ok);
        assert_eq!(m_after_0rtt.local_split_fail, m_before_0rtt.local_split_fail);
        println!("[PASS] T2-4 0-RTT (early_data 0x002a) exclusion: 0 split attempts");

        // Test 5: Post-ServerHello RST exclusion
        let m_before_post = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        let mut s_post = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let req_post = format!("CONNECT post-sh.saetgil.test:{post_sh_port} HTTP/1.1\r\nHost: post-sh.saetgil.test:{post_sh_port}\r\n\r\n");
        s_post.write_all(req_post.as_bytes()).await?;
        let _ = s_post.read(&mut hbuf).await?;
        let pq_post = build_pq_client_hello("post-sh.saetgil.test", false);
        s_post.write_all(&pq_post).await?;
        let mut shbuf = [0u8; 64];
        let shn = s_post.read(&mut shbuf).await?;
        assert!(shn >= 6 && shbuf[0] == 0x16 && shbuf[5] == 0x02, "expected ServerHello");
        let eof_res = s_post.read(&mut shbuf).await;
        assert!(matches!(eof_res, Ok(0) | Err(_)), "expected RST/EOF after ServerHello");
        let m_after_post = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        assert_eq!(m_after_post.doh_queries, m_before_post.doh_queries);
        assert_eq!(m_after_post.local_split_ok, m_before_post.local_split_ok);
        assert_eq!(m_after_post.local_split_fail, m_before_post.local_split_fail);
        println!("[PASS] T2-5 Post-ServerHello RST exclusion: 0 DoH / 0 split retries");

        // Test 7: blackholed ClientHello (no RST, no reply) -> 4s first-byte timeout starts the
        // blackhole race; the original never answers, the split form on a fresh connection does.
        let before_bh = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        let t_bh = Instant::now();
        let mut s_bh = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let req_bh = format!("CONNECT blackhole.saetgil.test:{blackhole_port} HTTP/1.1\r\nHost: blackhole.saetgil.test:{blackhole_port}\r\n\r\n");
        s_bh.write_all(req_bh.as_bytes()).await?;
        let bhn = s_bh.read(&mut hbuf).await?;
        assert!(String::from_utf8_lossy(&hbuf[..bhn]).starts_with("HTTP/1.1 200"));
        s_bh.write_all(&build_pq_client_hello("blackhole.saetgil.test", false)).await?;
        let mut bh_resp = [0u8; 64];
        let bh_rn = tokio::time::timeout(Duration::from_secs(8), s_bh.read(&mut bh_resp)).await??;
        let bh_elapsed = t_bh.elapsed();
        assert!(bh_resp[..bh_rn].windows(8).any(|w| w == b"OK-SPLIT"), "blackhole must recover via split");
        assert!(bh_elapsed >= Duration::from_millis(3500), "recovery must wait for the first-byte timeout, took {bh_elapsed:?}");
        drop(s_bh);
        let after_bh = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        assert_eq!(after_bh.blackhole_timeout - before_bh.blackhole_timeout, 1);
        assert_eq!(after_bh.local_split_ok - before_bh.local_split_ok, 1);
        assert_eq!(after_bh.doh_queries - before_bh.doh_queries, 0);
        assert_eq!(blackhole_splits.load(Ordering::Relaxed), 1);
        println!("[PASS] T2-7 Blackholed ClientHello: first-byte timeout -> LOCAL_SPLIT in {:.1}s", bh_elapsed.as_secs_f64());

        // Test 15: a slow origin is not mistaken for a blackhole. The mock answers the unsplit
        // ClientHello after 6 s (past the 4 s first-byte timeout) but never answers the split
        // form, so the blackhole race must relay the original connection instead of counting a
        // LOCAL_SPLIT. The host must not be learned as split, so the next CONNECT sends the
        // unsplit hello up front.
        let before_slow = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        let t_slow = Instant::now();
        let mut s_slow = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let req_slow = format!("CONNECT slow.saetgil.test:{slow_port} HTTP/1.1\r\nHost: slow.saetgil.test:{slow_port}\r\n\r\n");
        s_slow.write_all(req_slow.as_bytes()).await?;
        let slown = s_slow.read(&mut hbuf).await?;
        assert!(String::from_utf8_lossy(&hbuf[..slown]).starts_with("HTTP/1.1 200"));
        s_slow.write_all(&build_pq_client_hello("slow.saetgil.test", false)).await?;
        let mut slow_resp = [0u8; 9];
        tokio::time::timeout(Duration::from_secs(10), s_slow.read_exact(&mut slow_resp)).await??;
        let slow_elapsed = t_slow.elapsed();
        assert_eq!(
            slow_resp,
            [0x16, 0x03, 0x03, 0x00, 0x04, 0x02, 0x00, 0x00, 0x00],
            "the slow origin's ServerHello must reach the client"
        );
        assert!(
            slow_elapsed >= Duration::from_millis(5500) && slow_elapsed <= Duration::from_secs(9),
            "the origin answers at 6 s, got {slow_elapsed:?}"
        );
        drop(s_slow);
        let after_slow = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        assert_eq!(after_slow.blackhole_timeout - before_slow.blackhole_timeout, 1, "the race must start once");
        assert_eq!(after_slow.local_split_ok - before_slow.local_split_ok, 0, "a slow origin must not count as a split win");
        assert_eq!(after_slow.local_split_fail, before_slow.local_split_fail);
        assert_eq!(after_slow.doh_queries, before_slow.doh_queries);

        // Second CONNECT: the host was never learned as split, so the first connection must
        // carry the unsplit ClientHello (the race split only comes later).
        let mut s_slow2 = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let req_slow2 = format!("CONNECT slow.saetgil.test:{slow_port} HTTP/1.1\r\nHost: slow.saetgil.test:{slow_port}\r\n\r\n");
        s_slow2.write_all(req_slow2.as_bytes()).await?;
        let slown2 = s_slow2.read(&mut hbuf).await?;
        assert!(String::from_utf8_lossy(&hbuf[..slown2]).starts_with("HTTP/1.1 200"));
        s_slow2.write_all(&build_pq_client_hello("slow.saetgil.test", false)).await?;
        let arrivals_deadline = Instant::now() + Duration::from_secs(3);
        while slow_arrivals.lock().await.len() < 3 && Instant::now() < arrivals_deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        {
            let arrivals = slow_arrivals.lock().await;
            assert!(arrivals.len() >= 3, "mock saw only {arrivals:?}");
            assert_eq!(arrivals[0], HelloArrival::Unsplit, "first tunnel sends the unsplit hello");
            assert_eq!(arrivals[1], HelloArrival::Split, "the race sends the split form on a fresh connection");
            assert_eq!(arrivals[2], HelloArrival::Unsplit, "second CONNECT must NOT send a split hello up front");
        }
        drop(s_slow2);
        println!("[PASS] T2-15 Slow origin ({:.1}s) relayed via the blackhole race (split_ok=0, blackhole_timeout=1), next CONNECT unsplit", slow_elapsed.as_secs_f64());

        // Test 8: known split host behind a stale preconnect. Learn the host first, then open a
        // tunnel and stay idle past the server's idle close before sending the ClientHello.
        let ch_stale = build_pq_client_hello("stale.saetgil.test", false);
        let before_stale = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        for idle in [Duration::ZERO, Duration::from_millis(800)] {
            let mut s = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
            let req = format!("CONNECT stale.saetgil.test:{stale_port} HTTP/1.1\r\nHost: stale.saetgil.test:{stale_port}\r\n\r\n");
            s.write_all(req.as_bytes()).await?;
            let n = s.read(&mut hbuf).await?;
            assert!(String::from_utf8_lossy(&hbuf[..n]).starts_with("HTTP/1.1 200"));
            tokio::time::sleep(idle).await;
            s.write_all(&ch_stale).await?;
            let mut resp = [0u8; 64];
            let rn = tokio::time::timeout(Duration::from_secs(3), s.read(&mut resp)).await??;
            assert!(
                resp[..rn].windows(8).any(|w| w == b"OK-SPLIT"),
                "idle {idle:?}: expected OK-SPLIT, got {:?}",
                &resp[..rn]
            );
        }
        let after_stale = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        assert_eq!(after_stale.local_split_ok - before_stale.local_split_ok, 2);
        assert_eq!(after_stale.local_split_fail, before_stale.local_split_fail, "stale preconnect must not count as a split failure");
        assert_eq!(after_stale.tls_rst - before_stale.tls_rst, 1, "only the learning connection eats an RST");
        assert_eq!(stale_splits.load(Ordering::Relaxed), 2);
        println!("[PASS] T2-8 Stale preconnect to a known split host: one reconnect, split sent up front (no RST, no split_fail)");

        // Test 9: a 0.0.0.0/:: answer is the user's DNS blocklist -> 403 without a DoH bypass
        let before_ab = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        for req_ab in [
            format!("CONNECT adblock.saetgil.test:{echo_port} HTTP/1.1\r\nHost: adblock.saetgil.test:{echo_port}\r\n\r\n"),
            format!("GET http://adblock.saetgil.test:{echo_port}/ HTTP/1.1\r\nHost: adblock.saetgil.test:{echo_port}\r\n\r\n"),
        ] {
            let mut s_ab = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
            s_ab.write_all(req_ab.as_bytes()).await?;
            let abn = s_ab.read(&mut hbuf).await?;
            assert!(
                String::from_utf8_lossy(&hbuf[..abn]).starts_with("HTTP/1.1 403"),
                "blocklisted name must be refused: {:?}",
                String::from_utf8_lossy(&hbuf[..abn])
            );
        }
        let after_ab = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        assert_eq!(after_ab.doh_queries, before_ab.doh_queries, "DNS blocklist answers must not be bypassed via DoH");
        println!("[PASS] T2-9 DNS blocklist answer (0.0.0.0/::): CONNECT and plain HTTP 403, 0 DoH queries");

        // Test 10: poisoned public answer (ISP warning server) + SNI DPI at the real origin:
        // the DoH address must get the split ClientHello, or the DPI resets it again.
        let before_warn = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        let mut s_warn = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let req_warn = format!("CONNECT warn.saetgil.test:{warn_port} HTTP/1.1\r\nHost: warn.saetgil.test:{warn_port}\r\n\r\n");
        s_warn.write_all(req_warn.as_bytes()).await?;
        let wn = s_warn.read(&mut hbuf).await?;
        assert!(String::from_utf8_lossy(&hbuf[..wn]).starts_with("HTTP/1.1 200"));
        s_warn.write_all(&build_pq_client_hello("warn.saetgil.test", false)).await?;
        let mut warn_resp = [0u8; 64];
        let warn_rn = tokio::time::timeout(Duration::from_secs(8), s_warn.read(&mut warn_resp)).await??;
        assert!(warn_resp[..warn_rn].windows(8).any(|w| w == b"OK-SPLIT"), "DoH origin behind SNI DPI must get the split form");
        drop(s_warn);
        let after_warn = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        assert_eq!(after_warn.local_split_fail - before_warn.local_split_fail, 1, "split on the warning IP fails");
        assert_eq!(after_warn.doh_recover_ok - before_warn.doh_recover_ok, 1);
        assert_eq!(warn_splits.load(Ordering::Relaxed), 1);
        println!("[PASS] T2-10 Warning-IP answer + SNI DPI: split fails on 127.0.0.1 -> DoH [::1] with split ClientHello recovers");

        // Test 11: plain HTTP honours configured sinkhole IPs (DoH retry instead of the sinkhole)
        let before_sh = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        let mut s_sh = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let req_sh = format!("GET http://sinkhttp.saetgil.test:{echo_port}/ HTTP/1.1\r\nHost: sinkhttp.saetgil.test:{echo_port}\r\n\r\n");
        s_sh.write_all(req_sh.as_bytes()).await?;
        let shn = tokio::time::timeout(Duration::from_secs(5), s_sh.read(&mut hbuf)).await??;
        assert!(
            String::from_utf8_lossy(&hbuf[..shn]).starts_with("GET / HTTP/1.1"),
            "request must reach the DoH address: {:?}",
            String::from_utf8_lossy(&hbuf[..shn])
        );
        drop(s_sh);
        let after_sh = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        assert_eq!(after_sh.doh_queries - before_sh.doh_queries, 1);
        println!("[PASS] T2-11 Plain HTTP sinkhole answer -> DoH address (echo reached)");

        // Test 14: Korean ISP plain-HTTP warning injection -> the proxy answers a 307 HTTPS
        // upgrade itself instead of retrying the upstream.
        let before_wd = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();

        // (a) blocked name: warning 302 -> local 307 to the same host over HTTPS, query preserved
        let mut s_wd = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let req_wd = format!(
            "GET http://blocked.saetgil.test:{http_port}/p?q=1 HTTP/1.1\r\nHost: blocked.saetgil.test:{http_port}\r\n\r\n"
        );
        s_wd.write_all(req_wd.as_bytes()).await?;
        let resp_wd = read_full_http_response(&mut s_wd).await?;
        drop(s_wd);
        let text_wd = String::from_utf8_lossy(&resp_wd);
        let lower_wd = text_wd.to_ascii_lowercase();
        assert!(
            text_wd.starts_with("HTTP/1.1 307"),
            "warning injection must become a 307: {text_wd:?}"
        );
        assert!(
            lower_wd.contains("location: https://blocked.saetgil.test/p?q=1"),
            "upgrade must keep host and path/query without the port: {text_wd:?}"
        );
        assert!(lower_wd.contains("cache-control: no-store"), "no-store required: {text_wd:?}");
        assert!(lower_wd.contains("content-length: 0"), "empty body required: {text_wd:?}");
        {
            let hosts = http_hosts.lock().await;
            assert_eq!(hosts.len(), 1, "upgrade must not retry the upstream: {hosts:?}");
            assert_eq!(hosts[0], format!("blocked.saetgil.test:{http_port}"));
        }
        let after_wd = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        assert_eq!(after_wd.http_https_upgrade - before_wd.http_https_upgrade, 1);

        // (b) warninge.kcopa.or.kr is the other ISP warning host -> same 307 upgrade
        let before_b = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        let mut s_b = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let req_b = format!(
            "GET http://always.saetgil.test:{http_port}/ HTTP/1.1\r\nHost: always.saetgil.test:{http_port}\r\n\r\n"
        );
        s_b.write_all(req_b.as_bytes()).await?;
        let resp_b = read_full_http_response(&mut s_b).await?;
        drop(s_b);
        let text_b = String::from_utf8_lossy(&resp_b);
        let lower_b = text_b.to_ascii_lowercase();
        assert!(
            text_b.starts_with("HTTP/1.1 307"),
            "kcopa warning must become a 307: {text_b:?}"
        );
        assert!(
            lower_b.contains("location: https://always.saetgil.test/"),
            "upgrade must target the requested host: {text_b:?}"
        );
        {
            let hosts = http_hosts.lock().await;
            assert_eq!(hosts.len(), 2, "kcopa warning must not be retried: {hosts:?}");
            assert_eq!(hosts[1], format!("always.saetgil.test:{http_port}"));
        }
        let after_b = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        assert_eq!(after_b.http_https_upgrade - before_b.http_https_upgrade, 1);

        // (c) clean origin: 200 relayed unchanged, no metric change
        let before_c = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        let mut s_c = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let req_c = format!(
            "GET http://clean.saetgil.test:{http_port}/ HTTP/1.1\r\nHost: clean.saetgil.test:{http_port}\r\n\r\n"
        );
        s_c.write_all(req_c.as_bytes()).await?;
        let resp_c = read_full_http_response(&mut s_c).await?;
        drop(s_c);
        let text_c = String::from_utf8_lossy(&resp_c);
        assert!(
            text_c.contains(" 200 ") && resp_c.ends_with(b"real-origin"),
            "clean origin response must be relayed: {text_c:?}"
        );
        {
            let hosts = http_hosts.lock().await;
            assert_eq!(hosts.len(), 3, "non-warning response must not upgrade: {hosts:?}");
            assert_eq!(hosts[2], format!("clean.saetgil.test:{http_port}"));
        }
        let after_c = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        assert_eq!(after_c.http_https_upgrade, before_c.http_https_upgrade);

        // (d) POST is out of scope: the warning 302 is relayed unchanged
        let before_d = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        let mut s_d = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let req_d = format!(
            "POST http://blocked.saetgil.test:{http_port}/ HTTP/1.1\r\nHost: blocked.saetgil.test:{http_port}\r\nContent-Length: 0\r\n\r\n"
        );
        s_d.write_all(req_d.as_bytes()).await?;
        let resp_d = read_full_http_response(&mut s_d).await?;
        drop(s_d);
        let text_d = String::from_utf8_lossy(&resp_d);
        let lower_d = text_d.to_ascii_lowercase();
        assert!(
            text_d.contains("302")
                && lower_d.contains("location: http://warning.or.kr")
                && !text_d.contains("307"),
            "POST must receive the warning redirect unchanged: {text_d:?}"
        );
        {
            let hosts = http_hosts.lock().await;
            assert_eq!(hosts.len(), 4, "POST must be forwarded exactly once: {hosts:?}");
            assert_eq!(hosts[3], format!("blocked.saetgil.test:{http_port}"));
        }
        let after_d = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        assert_eq!(after_d.http_https_upgrade, before_d.http_https_upgrade);
        println!("[PASS] T2-14 Plain HTTP warning.or.kr injection -> local 307 HTTPS upgrade (warning+kcopa, clean/POST untouched)");

        // Test 12: every candidate refuses, the DoH address refuses too -> Stage-2 must target the
        // DoH address, not the system answer that just refused. Runs last: it enables Stage-2.
        let s2_cfg = AppConfig {
            auto_recover: true,
            external_proxy_enabled: true,
            external_proxy_url: format!("http://127.0.0.1:{exit_port}"),
            external_proxy_username: "t2user".into(),
            external_proxy_password: "t2pass".into(),
            sinkhole_ips: vec![],
            extra_split_suffixes: vec![],
            onboarding_done: true,
        };
        let set = send_ui_ipc(bin, &t2_dir, &serde_json::json!({ "cmd": "set_config", "config": s2_cfg }).to_string()).await?;
        assert!(set.ok, "set_config failed: {:?}", set.message);
        let before_rf = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        let mut s_rf = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let req_rf = format!("CONNECT refused.saetgil.test:{refused_port} HTTP/1.1\r\nHost: refused.saetgil.test:{refused_port}\r\n\r\n");
        s_rf.write_all(req_rf.as_bytes()).await?;
        let rfn = tokio::time::timeout(Duration::from_secs(5), s_rf.read(&mut hbuf)).await??;
        assert!(String::from_utf8_lossy(&hbuf[..rfn]).starts_with("HTTP/1.1 200"));
        s_rf.write_all(b"ping-refused").await?;
        let mut rf_echo = [0u8; 12];
        tokio::time::timeout(Duration::from_secs(5), s_rf.read_exact(&mut rf_echo)).await??;
        assert_eq!(&rf_echo, b"ping-refused");
        drop(s_rf);
        {
            let conns = exit_connects.lock().await;
            assert!(
                conns.iter().any(|c| c == &format!("[::1]:{refused_port}")),
                "Stage-2 must CONNECT to the DoH address, got: {conns:?}"
            );
        }
        let after_rf = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
        assert_eq!(after_rf.econnrefused - before_rf.econnrefused, 1);
        assert_eq!(after_rf.stage2_ok - before_rf.stage2_ok, 1);
        println!("[PASS] T2-12 All-refused + DoH address refused -> Stage-2 CONNECT [::1] (DoH), not the system answer");

        // Test 13: a stray `::` (IPv6 suppression) or private record next to a usable address is
        // filtered, not treated as poisoning (DoH would return the same set and end in a 502).
        for mixed in ["mixed6.saetgil.test", "mixedpriv.saetgil.test"] {
            let before_mx = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
            let mut s_mx = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
            let req_mx = format!("CONNECT {mixed}:{echo_port} HTTP/1.1\r\nHost: {mixed}:{echo_port}\r\n\r\n");
            s_mx.write_all(req_mx.as_bytes()).await?;
            let mxn = tokio::time::timeout(Duration::from_secs(5), s_mx.read(&mut hbuf)).await??;
            assert!(String::from_utf8_lossy(&hbuf[..mxn]).starts_with("HTTP/1.1 200"), "{mixed}");
            s_mx.write_all(b"ping-mixed").await?;
            let mut mx_echo = [0u8; 10];
            tokio::time::timeout(Duration::from_secs(5), s_mx.read_exact(&mut mx_echo)).await??;
            assert_eq!(&mx_echo, b"ping-mixed", "{mixed}");
            let after_mx = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
            assert_eq!(after_mx.doh_queries, before_mx.doh_queries, "{mixed}: no DoH for a usable answer");
        }
        println!("[PASS] T2-13 Mixed answers (`::`+public, private+public): stray record filtered, direct, 0 DoH");

        // Test 16: a connect that only times out is an IP-level block. With an exit configured
        // the CONNECT goes through Stage-2 and the host is remembered, so the next CONNECT skips
        // the 10 s direct attempt. Without an exit the same host still ends in a 502 and an
        // ip_block host_failure.
        if let Some(silent) = silent_dest.as_ref() {
            let authority = format!("{}:{}", silent.ip, silent.port);
            let req_ip = format!(
                "CONNECT ipblock.saetgil.test:{} HTTP/1.1\r\nHost: ipblock.saetgil.test:{}\r\n\r\n",
                silent.port, silent.port
            );
            let before_ip = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
            let t_first = Instant::now();
            let mut s_ip = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
            s_ip.write_all(req_ip.as_bytes()).await?;
            let n_ip = tokio::time::timeout(Duration::from_secs(16), s_ip.read(&mut hbuf)).await??;
            let first_elapsed = t_first.elapsed();
            assert!(
                String::from_utf8_lossy(&hbuf[..n_ip]).starts_with("HTTP/1.1 200"),
                "first CONNECT must be recovered via Stage-2, got: {}",
                String::from_utf8_lossy(&hbuf[..n_ip])
            );
            assert!(
                (9.5..=14.0).contains(&first_elapsed.as_secs_f64()),
                "first CONNECT took {first_elapsed:?}, expected ~10 s direct timeout then Stage-2"
            );
            s_ip.write_all(b"ping-ipblock").await?;
            let mut ip_echo = [0u8; 12];
            tokio::time::timeout(Duration::from_secs(5), s_ip.read_exact(&mut ip_echo)).await??;
            assert_eq!(&ip_echo, b"ping-ipblock");
            drop(s_ip);
            let after_ip = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
            assert_eq!(after_ip.stage2_ok - before_ip.stage2_ok, 1);
            assert_eq!(
                exit_connects.lock().await.iter().filter(|c| c.as_str() == authority.as_str()).count(),
                1,
                "the mock exit must see the Stage-2 CONNECT"
            );
            let hf = send_ui_ipc(bin, &t2_dir, &serde_json::json!({ "cmd": "host_failure", "host": "ipblock.saetgil.test" }).to_string()).await?;
            assert!(hf.ok, "host_failure failed: {:?}", hf.message);
            assert!(hf.failure.is_none(), "with an exit configured there is nothing to report");

            // Second CONNECT: the host is remembered, so no direct attempt and no 10 s wait.
            let before_fast = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
            let t_fast = Instant::now();
            let mut s_fast = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
            s_fast.write_all(req_ip.as_bytes()).await?;
            let n_fast = tokio::time::timeout(Duration::from_secs(5), s_fast.read(&mut hbuf)).await??;
            let fast_elapsed = t_fast.elapsed();
            assert!(String::from_utf8_lossy(&hbuf[..n_fast]).starts_with("HTTP/1.1 200"));
            assert!(fast_elapsed < Duration::from_secs(2), "fast path took {fast_elapsed:?}");
            s_fast.write_all(b"ping-fast").await?;
            let mut fast_echo = [0u8; 9];
            tokio::time::timeout(Duration::from_secs(5), s_fast.read_exact(&mut fast_echo)).await??;
            assert_eq!(&fast_echo, b"ping-fast");
            drop(s_fast);
            let after_fast = run_ctl(bin, &t2_dir, "metrics")?.metrics.unwrap();
            assert_eq!(after_fast.stage2_ok - before_fast.stage2_ok, 1);
            assert_eq!(
                exit_connects.lock().await.iter().filter(|c| c.as_str() == authority.as_str()).count(),
                2,
                "the mock exit must see both CONNECTs"
            );
            println!(
                "[PASS] T2-16 IP-blocked (SYN timeout) -> Stage-2 in {:.1}s, known-host fast path in {:.2}s (stage2_ok +2, exit saw both)",
                first_elapsed.as_secs_f64(),
                fast_elapsed.as_secs_f64()
            );

            // Without an exit the old behavior stays: the 10 s timeout ends in a 502 and the host
            // is still remembered for the extension's ip_block notice.
            let no_exit_cfg = AppConfig {
                auto_recover: true,
                external_proxy_enabled: false,
                external_proxy_url: String::new(),
                external_proxy_username: String::new(),
                external_proxy_password: String::new(),
                sinkhole_ips: vec![],
                extra_split_suffixes: vec![],
                onboarding_done: true,
            };
            let set = send_ui_ipc(bin, &t2_dir, &serde_json::json!({ "cmd": "set_config", "config": no_exit_cfg }).to_string()).await?;
            assert!(set.ok, "set_config without an exit failed: {:?}", set.message);
            let t_502 = Instant::now();
            let mut s_502 = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
            s_502.write_all(req_ip.as_bytes()).await?;
            let n_502 = tokio::time::timeout(Duration::from_secs(16), s_502.read(&mut hbuf)).await??;
            let refused_elapsed = t_502.elapsed();
            assert!(
                String::from_utf8_lossy(&hbuf[..n_502]).starts_with("HTTP/1.1 502"),
                "without an exit a timed-out CONNECT must be 502, got: {}",
                String::from_utf8_lossy(&hbuf[..n_502])
            );
            assert!(
                refused_elapsed >= Duration::from_millis(9500),
                "expected the full 10 s connect timeout, got {refused_elapsed:?}"
            );
            drop(s_502);
            // Off the web ports the memory is kept per host:port, so a side port never marks the site.
            let blocked_key = format!("ipblock.saetgil.test:{}", silent.port);
            let hf_no_exit = send_ui_ipc(bin, &t2_dir, &serde_json::json!({ "cmd": "host_failure", "host": blocked_key }).to_string()).await?;
            assert!(hf_no_exit.ok, "host_failure failed: {:?}", hf_no_exit.message);
            assert_eq!(hf_no_exit.failure.as_ref().map(|f| f.reason.as_str()), Some("ip_block"));
            println!(
                "[PASS] T2-16b No exit: timed-out CONNECT -> 502 after {:.1}s, host_failure reason ip_block",
                refused_elapsed.as_secs_f64()
            );
        } else {
            println!(
                "[SKIP] T2-16 IP-blocked (SYN timeout) -> Stage-2: no local destination produced a TCP connect timeout (3 s probe on a saturated accept queue and on 127.0.0.2)"
            );
        }

        // Test 6: Split DNS /status sync
        println!("[PASS] T2-6 /status bypass_suffixes synced from scutil --dns: {:?}", st.bypass_suffixes);

        let q = run_ctl(bin, &t2_dir, "quit")?;
        assert!(q.ok);
        let _ = daemon.wait();
        Ok(())
    }
    .await;

    let _ = daemon.kill();
    let _ = daemon.wait();
    res
}

async fn send_ui_ipc(bin: &Path, run_dir: &Path, json_line: &str) -> io::Result<CtlReply> {
    let out = Command::new(bin)
        .arg("ctl")
        .arg("--run-dir")
        .arg(run_dir)
        .arg("--json")
        .arg(json_line)
        .output()?;
    serde_json::from_slice(&out.stdout).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{e}: {}", String::from_utf8_lossy(&out.stderr)),
        )
    })
}

async fn start_mock_exit_proxy(
    expected_user: &'static str,
    expected_pass: &'static str,
    dial_override: HashMap<u16, String>,
) -> io::Result<(
    u16,
    Arc<tokio::sync::Mutex<Vec<String>>>,
    tokio::task::JoinHandle<()>,
)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let connects = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let connects_c = connects.clone();
    let expected_auth = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD
            .encode(format!("{expected_user}:{expected_pass}").as_bytes())
    );

    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut client, _)) = listener.accept().await else {
                break;
            };
            let connects_c = connects_c.clone();
            let expected_auth = expected_auth.clone();
            let dial_override = dial_override.clone();
            tokio::spawn(async move {
                let mut buf = Vec::with_capacity(2048);
                let mut byte = [0u8; 1];
                loop {
                    let Ok(n) = client.read(&mut byte).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.push(byte[0]);
                    if buf.ends_with(b"\r\n\r\n") || buf.len() > 8192 {
                        break;
                    }
                }
                let head = String::from_utf8_lossy(&buf);
                let mut lines = head.split("\r\n");
                let first = lines.next().unwrap_or("");
                let mut parts = first.split_whitespace();
                let method = parts.next().unwrap_or("");
                let authority = parts.next().unwrap_or("");
                if !method.eq_ignore_ascii_case("CONNECT") {
                    let _ = client.write_all(b"HTTP/1.1 405 Method Not Allowed\r\n\r\n").await;
                    return;
                }
                let mut auth_ok = false;
                for line in lines {
                    if let Some((k, v)) = line.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("proxy-authorization") && v.trim() == expected_auth {
                            auth_ok = true;
                        }
                    }
                }
                if !auth_ok {
                    let _ = client.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n").await;
                    return;
                }

                connects_c.lock().await.push(authority.to_string());
                let mut dial_addr = authority.to_string();
                if let Some((_, p_str)) = authority.rsplit_once(':') {
                    if let Ok(p) = p_str.parse::<u16>() {
                        if let Some(mapped) = dial_override.get(&p) {
                            dial_addr = mapped.clone();
                        }
                    }
                }

                let Ok(mut upstream) = TcpStream::connect(&dial_addr).await else {
                    let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await;
                    return;
                };
                let _ = client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").await;
                let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
            });
        }
    });

    Ok((port, connects, handle))
}

/// A destination whose TCP connect silently times out, verified with a 3 s probe before use.
struct SilentDestination {
    ip: IpAddr,
    port: u16,
    // Held for the test's lifetime: the accept queue stays full and the listener stays bound.
    _listener: Option<std::net::TcpListener>,
    _fillers: Vec<TcpStream>,
}

async fn probe_connect_times_out(ip: IpAddr, port: u16) -> bool {
    tokio::time::timeout(Duration::from_secs(3), TcpStream::connect(std::net::SocketAddr::new(ip, port)))
        .await
        .is_err()
}

/// Finds a local address whose connect never completes (dropped SYNs), which is what an IP-level
/// block looks like on the wire. Linux drops further SYNs once an accept queue is saturated;
/// macOS answers those with RST but drops traffic to 127.0.0.2 (routed to lo0 without a local
/// listener), so both candidates are probed and the first one that really times out is used.
async fn start_silent_destination() -> io::Result<Option<SilentDestination>> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let mut fillers = Vec::new();
    for _ in 0..256 {
        match tokio::time::timeout(Duration::from_millis(250), TcpStream::connect(("127.0.0.1", port))).await {
            Ok(Ok(stream)) => fillers.push(stream),
            _ => break,
        }
    }
    let loopback = IpAddr::V4(Ipv4Addr::LOCALHOST);
    if probe_connect_times_out(loopback, port).await {
        return Ok(Some(SilentDestination {
            ip: loopback,
            port,
            _listener: Some(listener),
            _fillers: fillers,
        }));
    }
    drop(listener);
    drop(fillers);

    let Ok(port) = free_port_on_both_loopbacks() else {
        return Ok(None);
    };
    let unrouted = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
    if probe_connect_times_out(unrouted, port).await {
        return Ok(Some(SilentDestination {
            ip: unrouted,
            port,
            _listener: None,
            _fillers: Vec::new(),
        }));
    }
    Ok(None)
}

async fn start_always_rst_server() -> io::Result<(u16, tokio::task::JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                send_tcp_rst(s);
            });
        }
    });
    Ok((port, handle))
}

/// Same port P on both loopbacks: 127.0.0.1:P resets every connection (an IP-level block,
/// split or not) while [::1]:P echoes, so a DoH answer of ::1 is a working new IP.
async fn start_rst_v4_echo_v6_pair() -> io::Result<(u16, Vec<tokio::task::JoinHandle<()>>)> {
    for _ in 0..20 {
        let v4 = TcpListener::bind("127.0.0.1:0").await?;
        let port = v4.local_addr()?.port();
        let Ok(v6) = TcpListener::bind(("::1", port)).await else {
            continue;
        };
        let rst_task = tokio::spawn(async move {
            while let Ok((mut s, _)) = v4.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    send_tcp_rst(s);
                });
            }
        });
        let echo_task = tokio::spawn(async move {
            while let Ok((mut s, _)) = v6.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = s.read(&mut buf).await {
                        if n == 0 || s.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        return Ok((port, vec![rst_task, echo_task]));
    }
    Err(io::Error::new(io::ErrorKind::AddrInUse, "no port free on both 127.0.0.1 and ::1"))
}

async fn start_exit_server_hello_server() -> io::Result<(u16, tokio::task::JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                if let Ok(n) = s.read(&mut buf).await {
                    if n > 0 {
                        let mut reply = vec![0x16, 0x03, 0x03, 0x00, 0x04, 0x02, 0x00, 0x00, 0x00];
                        reply.extend_from_slice(b"STAGE2-OK");
                        let _ = s.write_all(&reply).await;
                        let _ = s.flush().await;
                    }
                }
            });
        }
    });
    Ok((port, handle))
}

#[derive(Default)]
struct Hits451 {
    direct_legal_ok: AtomicU64,
    exit_legal_ok: AtomicU64,
    direct_double: AtomicU64,
    exit_double: AtomicU64,
    direct_post: AtomicU64,
    exit_post: AtomicU64,
}

async fn start_451_origin_pair() -> io::Result<(u16, u16, Arc<Hits451>, Vec<tokio::task::JoinHandle<()>>)> {
    let direct_listener = TcpListener::bind("127.0.0.1:0").await?;
    let exit_listener = TcpListener::bind("127.0.0.1:0").await?;
    let direct_port = direct_listener.local_addr()?.port();
    let exit_port = exit_listener.local_addr()?.port();
    let hits = Arc::new(Hits451::default());

    let spawn_side = |listener: TcpListener, is_exit: bool, hits: Arc<Hits451>| {
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else {
                    break;
                };
                let hits = hits.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let Ok(n) = s.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.split("\r\n").next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let path = parts.next().unwrap_or("/");

                    let (status, ctype, cache, body): (&str, &str, &str, &str) = if path.starts_with("/post-form") {
                        ("200 OK", "text/html", "no-store", "<!doctype html><html><body><form id='f' method='POST' action='/legal-post'><input type='hidden' name='a' value='1'></form><script>document.getElementById('f').submit();</script></body></html>")
                    } else if path.starts_with("/legal-post") {
                        if is_exit { hits.exit_post.fetch_add(1, Ordering::Relaxed); } else { hits.direct_post.fetch_add(1, Ordering::Relaxed); }
                        ("451 Unavailable For Legal Reasons", "text/plain", "no-store", "blocked-post-451")
                    } else if path.starts_with("/legal-double-451") {
                        if is_exit { hits.exit_double.fetch_add(1, Ordering::Relaxed); } else { hits.direct_double.fetch_add(1, Ordering::Relaxed); }
                        ("451 Unavailable For Legal Reasons", "text/plain", "public, max-age=300", "still-blocked-451")
                    } else if path.starts_with("/legal-ok") {
                        if is_exit {
                            hits.exit_legal_ok.fetch_add(1, Ordering::Relaxed);
                            ("200 OK", "text/plain", "no-store", "RECOVERED-VIA-EXIT")
                        } else {
                            hits.direct_legal_ok.fetch_add(1, Ordering::Relaxed);
                            ("451 Unavailable For Legal Reasons", "text/plain", "public, max-age=300", "blocked-451")
                        }
                    } else {
                        ("200 OK", "text/plain", "no-store", "ok")
                    };

                    let _ = method;
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nCache-Control: {cache}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        })
    };

    let h1 = spawn_side(direct_listener, false, hits.clone());
    let h2 = spawn_side(exit_listener, true, hits.clone());
    Ok((direct_port, exit_port, hits, vec![h1, h2]))
}

async fn nm_stdio_exchange(
    stdin: &mut tokio::process::ChildStdin,
    stdout: &mut tokio::process::ChildStdout,
    json_payload: &str,
) -> io::Result<CtlReply> {
    let bytes = json_payload.as_bytes();
    stdin.write_all(&(bytes.len() as u32).to_le_bytes()).await?;
    stdin.write_all(bytes).await?;
    stdin.flush().await?;

    loop {
        let mut len_buf = [0u8; 4];
        stdout.read_exact(&mut len_buf).await?;
        let len = u32::from_le_bytes(len_buf) as usize;
        let mut msg = vec![0u8; len];
        stdout.read_exact(&mut msg).await?;
        let val: serde_json::Value = serde_json::from_slice(&msg)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if val.get("event").is_some() {
            continue;
        }
        return serde_json::from_value(val)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e));
    }
}

async fn cdp_open_tab(cdp_port: u16, url: &str) -> bool {
    let cdp_deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < cdp_deadline {
        if let Ok(mut s) = TcpStream::connect(("127.0.0.1", cdp_port)).await {
            let req = format!(
                "PUT /json/new?{url} HTTP/1.1\r\nHost: 127.0.0.1:{cdp_port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            if s.write_all(req.as_bytes()).await.is_ok() {
                let mut buf = [0u8; 2048];
                if let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(2), s.read(&mut buf)).await {
                    if String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200") {
                        return true;
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    false
}

async fn run_t3_suite(bin: &Path, base_dir: &Path, echo_port: u16) -> Result<(), Box<dyn std::error::Error>> {
    let t3_dir = base_dir.join("t3");
    fs::create_dir_all(&t3_dir)?;
    let cfg_path = t3_dir.join("config.json");

    let (hard_dpi_port, _hard_task) = start_always_rst_server().await?;
    let (exit_sh_port, _exit_sh_task) = start_exit_server_hello_server().await?;
    let (direct_451_port, exit_451_port, hits451, _h451) = start_451_origin_pair().await?;

    let dial_override = HashMap::from([
        (hard_dpi_port, format!("127.0.0.1:{exit_sh_port}")),
        (direct_451_port, format!("127.0.0.1:{exit_451_port}")),
    ]);
    let (exit_proxy_port, exit_connects, _exit_proxy_task) =
        start_mock_exit_proxy("t3user", "t3pass", dial_override).await?;

    let mut cmd = Command::new(bin);
    cmd.arg("daemon")
        .arg("--run-dir")
        .arg(&t3_dir)
        .arg("--config")
        .arg(&cfg_path)
        // Fixed port: T3-3's extension syncs over HTTP with 127.0.0.1:43127, so T3 needs the live
        // daemon stopped.
        .arg("--status-port")
        .arg("43127")
        .arg("--test-allow-loopback-dest")
        .arg("--test-resolve")
        .arg("sni-hard.saetgil.test=127.0.0.1")
        .arg("--test-doh-resolve")
        .arg("sni-hard.saetgil.test=127.0.0.1")
        // Stage-2 targets come from DoH first; map them so no real DoH query is made.
        .arg("--test-resolve")
        .arg("legal451.saetgil.test=127.0.0.1")
        .arg("--test-doh-resolve")
        .arg("legal451.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("legal451b.saetgil.test=127.0.0.1")
        .arg("--test-doh-resolve")
        .arg("legal451b.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("legal451c.saetgil.test=127.0.0.1")
        .arg("--test-doh-resolve")
        .arg("legal451c.saetgil.test=127.0.0.1")
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    let mut daemon = cmd.spawn()?;
    let st = wait_for_status(43127).await?;
    let proxy_port = st.proxy_port;

    let res: Result<(), Box<dyn std::error::Error>> = async {
        // T3-4a: Configure Stage-2 external proxy via ui.sock -> verify 0600 & test_proxy
        let new_cfg = AppConfig {
            auto_recover: true,
            external_proxy_enabled: true,
            external_proxy_url: format!("http://127.0.0.1:{exit_proxy_port}"),
            external_proxy_username: "t3user".into(),
            external_proxy_password: "t3pass".into(),
            sinkhole_ips: vec![],
            extra_split_suffixes: vec![],
            onboarding_done: true,
        };
        let set_req = serde_json::json!({ "cmd": "set_config", "config": new_cfg });
        let set_resp = send_ui_ipc(bin, &t3_dir, &set_req.to_string()).await?;
        assert!(set_resp.ok);
        let mode = fs::metadata(&cfg_path)?.permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "config.json must have 0600 mode");

        let tp_resp = send_ui_ipc(bin, &t3_dir, "{\"cmd\":\"test_proxy\"}").await?;
        assert!(tp_resp.ok, "test_proxy failed: {:?}", tp_resp.message);

        // T3-1: Stage-2 IP-literal CONNECT + Basic Auth when Stage-1 split fails
        let mut s_s2 = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let req_s2 = format!("CONNECT sni-hard.saetgil.test:{hard_dpi_port} HTTP/1.1\r\nHost: sni-hard.saetgil.test:{hard_dpi_port}\r\n\r\n");
        s_s2.write_all(req_s2.as_bytes()).await?;
        let mut hbuf = [0u8; 256];
        let hn = s_s2.read(&mut hbuf).await?;
        assert!(String::from_utf8_lossy(&hbuf[..hn]).starts_with("HTTP/1.1 200"));
        let pq_ch = build_pq_client_hello("sni-hard.saetgil.test", false);
        s_s2.write_all(&pq_ch).await?;
        let mut rbuf = [0u8; 64];
        let rn = tokio::time::timeout(Duration::from_secs(3), s_s2.read(&mut rbuf)).await??;
        assert!(rbuf[..rn].windows(9).any(|w| w == b"STAGE2-OK"));
        drop(s_s2);
        {
            let conns = exit_connects.lock().await;
            assert!(
                conns.iter().any(|c| c == &format!("127.0.0.1:{hard_dpi_port}")),
                "Stage-2 must use IP-literal CONNECT, got: {conns:?}"
            );
        }
        let m_s2 = run_ctl(bin, &t3_dir, "metrics")?.metrics.unwrap();
        assert_eq!(m_s2.stage2_ok, 1);
        println!("[PASS] T3-1 Stage-2 IP-literal CONNECT + Basic Auth + 0600 config + test_proxy ({:?})", tp_resp.message);

        // T3-2: saetgild nm stdio framing + 451 direct tunnel kill + TTL expiry exit tunnel kill
        let mut nm_child = tokio::process::Command::new(bin)
            .arg("nm")
            .arg("--run-dir")
            .arg(&t3_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut nm_in = nm_child.stdin.take().unwrap();
        let mut nm_out = nm_child.stdout.take().unwrap();

        let bad_nm = nm_stdio_exchange(&mut nm_in, &mut nm_out, "{\"cmd\":\"enable\"}").await?;
        assert!(!bad_nm.ok, "nm.sock must reject enable");

        // Open direct tunnel for legal451.saetgil.test
        let mut direct_legal = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let req_dl = format!("CONNECT legal451.saetgil.test:{echo_port} HTTP/1.1\r\nHost: legal451.saetgil.test:{echo_port}\r\n\r\n");
        direct_legal.write_all(req_dl.as_bytes()).await?;
        let dln = direct_legal.read(&mut hbuf).await?;
        assert!(String::from_utf8_lossy(&hbuf[..dln]).starts_with("HTTP/1.1 200"));
        direct_legal.write_all(b"d451").await?;
        let mut echo4 = [0u8; 4];
        direct_legal.read_exact(&mut echo4).await?;
        assert_eq!(&echo4, b"d451");

        // Register 451 with TTL 2s -> must force-close open direct tunnel immediately!
        let ack = nm_stdio_exchange(
            &mut nm_in,
            &mut nm_out,
            "{\"cmd\":\"register_451\",\"host\":\"legal451.saetgil.test\",\"ttl_secs\":2}",
        )
        .await?;
        assert!(ack.ok);
        let drop_dt = wait_tunnel_eof(direct_legal, Duration::from_millis(500)).await;

        // Open Stage-2 exit tunnel while TTL is active -> verify it stays open until TTL expiry kills it
        let mut exit_legal = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let req_el = format!("CONNECT legal451.saetgil.test:{echo_port} HTTP/1.1\r\nHost: legal451.saetgil.test:{echo_port}\r\n\r\n");
        exit_legal.write_all(req_el.as_bytes()).await?;
        let eln = exit_legal.read(&mut hbuf).await?;
        assert!(String::from_utf8_lossy(&hbuf[..eln]).starts_with("HTTP/1.1 200"));
        exit_legal.write_all(b"ex45").await?;
        exit_legal.read_exact(&mut echo4).await?;
        assert_eq!(&echo4, b"ex45");

        let ttl_drop = wait_tunnel_eof(exit_legal, Duration::from_secs(4)).await;
        assert!(ttl_drop >= Duration::from_millis(1400), "exit tunnel closed too early: {ttl_drop:?}");
        drop(nm_in);
        let _ = nm_child.wait().await;
        println!(
            "[PASS] T3-2 NM stdio + nm.sock enforcement: direct tunnel killed in {:.1}ms on register_451; exit tunnel killed in {:.2}s on 2s TTL expiry",
            drop_dt.as_secs_f64() * 1000.0,
            ttl_drop.as_secs_f64()
        );

        // T3-3: real browser HTTP 451 1x retry + double-451 unregister + POST 0-retry
        let browser_bin = bench_browser_bin();
        let ext_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extension");
        let profile_dir = std::env::temp_dir().join(format!("saetgil-t3-aside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&profile_dir);
        let nm_dir = profile_dir.join("NativeMessagingHosts");
        fs::create_dir_all(&nm_dir)?;

        let nm_wrapper = t3_dir.join("nm_wrapper.sh");
        fs::write(
            &nm_wrapper,
            format!(
                "#!/bin/sh\nexec \"{}\" nm --run-dir \"{}\" \"$@\"\n",
                bin.display(),
                t3_dir.display()
            ),
        )?;
        fs::set_permissions(&nm_wrapper, fs::Permissions::from_mode(0o755))?;
        let nm_manifest = serde_json::json!({
            "name": "dev.hyeonm9.saetgil",
            "description": "Saetgil T3 NM Host",
            "path": nm_wrapper.to_string_lossy(),
            "type": "stdio",
            "allowed_origins": ["chrome-extension://ifilhpkeceknadgajjlnfppdbjpjpdmh/"]
        });
        fs::write(nm_dir.join("dev.hyeonm9.saetgil.json"), serde_json::to_string_pretty(&nm_manifest)?)?;

        let cdp_port: u16 = 43135;
        let mut aside = Command::new(&browser_bin)
            .arg("--headless=new")
            .arg(format!("--user-data-dir={}", profile_dir.display()))
            .arg(format!("--load-extension={}", ext_dir.display()))
            .arg(format!("--remote-debugging-port={cdp_port}"))
            .arg("--host-resolver-rules=MAP legal451.saetgil.test 127.0.0.1,MAP legal451b.saetgil.test 127.0.0.1,MAP legal451c.saetgil.test 127.0.0.1")
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("about:blank")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;

        tokio::time::sleep(Duration::from_millis(2800)).await;

        // (a) GET /legal-ok -> 451 -> NM register -> reload bypassCache -> 200 via exit proxy
        assert!(cdp_open_tab(cdp_port, &format!("http://legal451.saetgil.test:{direct_451_port}/legal-ok")).await);
        let dl = Instant::now() + Duration::from_secs(6);
        while Instant::now() < dl {
            if hits451.direct_legal_ok.load(Ordering::Relaxed) >= 1 && hits451.exit_legal_ok.load(Ordering::Relaxed) >= 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        assert_eq!(hits451.direct_legal_ok.load(Ordering::Relaxed), 1);
        assert_eq!(hits451.exit_legal_ok.load(Ordering::Relaxed), 1);

        // (b) GET /legal-double-451 -> 451 direct -> 451 exit -> unregister_451 -> 0 extra retries
        assert!(cdp_open_tab(cdp_port, &format!("http://legal451b.saetgil.test:{direct_451_port}/legal-double-451")).await);
        let dl2 = Instant::now() + Duration::from_secs(6);
        while Instant::now() < dl2 {
            if hits451.direct_double.load(Ordering::Relaxed) >= 1 && hits451.exit_double.load(Ordering::Relaxed) >= 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        tokio::time::sleep(Duration::from_millis(800)).await;
        assert_eq!(hits451.direct_double.load(Ordering::Relaxed), 1);
        assert_eq!(hits451.exit_double.load(Ordering::Relaxed), 1);

        // (c) POST /legal-post -> 451 -> 0 retries
        assert!(cdp_open_tab(cdp_port, &format!("http://legal451c.saetgil.test:{direct_451_port}/post-form")).await);
        let dl3 = Instant::now() + Duration::from_secs(5);
        while Instant::now() < dl3 {
            if hits451.direct_post.load(Ordering::Relaxed) >= 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        tokio::time::sleep(Duration::from_millis(800)).await;
        assert_eq!(hits451.direct_post.load(Ordering::Relaxed), 1);
        assert_eq!(hits451.exit_post.load(Ordering::Relaxed), 0);

        let m_ext = run_ctl(bin, &t3_dir, "metrics")?.metrics.unwrap();
        assert!(m_ext.ext_connected, "browser NM ext_ping should mark ext_connected=true");

        let _ = aside.kill();
        let _ = aside.wait();
        let _ = fs::remove_dir_all(&profile_dir);
        println!("[PASS] T3-3 Browser HTTP 451: GET 451->exit 200 (1x), double-451 unregister (0 loops), POST 451 (0 retries), ext_connected=true");

        // T3-4b: reset_session & app icon bundle check
        let rst = send_ui_ipc(bin, &t3_dir, "{\"cmd\":\"reset_session\"}").await?;
        assert!(rst.ok);
        let m_rst = run_ctl(bin, &t3_dir, "metrics")?.metrics.unwrap();
        assert_eq!(m_rst.stage2_ok, 0);

        let app_path = Path::new("/Applications/Saetgil.app");
        let assets = app_path.join("Contents/Resources/Assets.car");
        assert!(assets.exists(), "missing compiled app icon: {}", assets.display());
        let icon = std::process::Command::new("plutil")
            .args(["-extract", "CFBundleIconName", "raw", "-o", "-"])
            .arg(app_path.join("Contents/Info.plist"))
            .output()?;
        assert!(icon.status.success(), "Info.plist has no CFBundleIconName");
        assert_eq!(String::from_utf8_lossy(&icon.stdout).trim(), "Saetgil");
        println!("[PASS] T3-4 reset_session, Assets.car and CFBundleIconName=Saetgil verified");

        let q = run_ctl(bin, &t3_dir, "quit")?;
        assert!(q.ok);
        let _ = daemon.wait();
        Ok(())
    }
    .await;

    let _ = daemon.kill();
    let _ = daemon.wait();
    res
}

async fn verify_pac_scope_js() -> Result<(), Box<dyn std::error::Error>> {
    let bg_js = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extension/background.js"))?;
    let start = bg_js
        .find("function buildPacScript(")
        .ok_or("buildPacScript not found in extension/background.js")?;
    let end = bg_js[start..]
        .find("function ensureNmPort(")
        .ok_or("ensureNmPort marker not found")?;
    let pac_builder_src = &bg_js[start..start + end];

    let jxa = format!(
        r#"{pac_builder_src}
function isPlainHostName(h) {{ return h.indexOf('.') === -1; }}
var pacCode = buildPacScript(54321, 43127, ["corp.internal"]);
eval(pacCode);
var cases = [
  ["ws://example.com/ws", "example.com", "DIRECT"],
  ["wss://example.com/ws", "example.com", "DIRECT"],
  ["http://localhost:8080/", "localhost", "DIRECT"],
  ["http://app.localhost:3000/", "app.localhost", "DIRECT"],
  ["http://nas/", "nas", "DIRECT"],
  ["http://printer.local/", "printer.local", "DIRECT"],
  ["https://mac.tail38cc57.ts.net/", "mac.tail38cc57.ts.net", "DIRECT"],
  ["http://100.64.1.1/", "100.64.1.1", "DIRECT"],
  ["http://192.168.1.1/", "192.168.1.1", "DIRECT"],
  ["http://127.0.0.1:43127/status", "127.0.0.1", "DIRECT"],
  ["https://intranet.corp.internal/", "intranet.corp.internal", "DIRECT"],
  ["https://example.com/", "example.com", "PROXY 127.0.0.1:54321; DIRECT"]
];
for (var i = 0; i < cases.length; i++) {{
  var got = FindProxyForURL(cases[i][0], cases[i][1]);
  if (got !== cases[i][2]) {{
    throw new Error("PAC mismatch for " + cases[i][0] + ": got " + got + ", expected " + cases[i][2]);
  }}
}}
"PAC_OK";"#
    );

    let out = Command::new("osascript")
        .arg("-l")
        .arg("JavaScript")
        .arg("-e")
        .arg(&jxa)
        .output()?;
    if !out.status.success() {
        return Err(format!(
            "PAC scope JXA check failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "PAC_OK");
    Ok(())
}

async fn run_t4_suite(
    bin: &Path,
    base_dir: &Path,
    origin_port: u16,
    origin_stats: Arc<OriginStats>,
    echo_port: u16,
) -> Result<(), Box<dyn std::error::Error>> {
    // 1) Pre-check: Live Tailscale status & macOS scutil --proxy snapshot
    let ts_out = Command::new("/Applications/Tailscale.app/Contents/MacOS/Tailscale")
        .args(["status", "--json"])
        .output()?;
    assert!(ts_out.status.success(), "Tailscale status --json failed");
    let ts_json: serde_json::Value = serde_json::from_slice(&ts_out.stdout)?;
    assert_eq!(
        ts_json.get("BackendState").and_then(|v| v.as_str()),
        Some("Running"),
        "Tailscale must be Running for T4 verification"
    );
    let ts_dns = ts_json
        .get("Self")
        .and_then(|s| s.get("DNSName"))
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let proxy_snap_before = Command::new("scutil").arg("--proxy").output()?.stdout;
    println!("[PASS] T4-Pre Tailscale Running ({ts_dns}), macOS scutil --proxy snapshot captured");

    // 2) SC-01 + SC-03 repeated verification (3 iterations of T2 + T3 suites)
    for iter in 1..=3 {
        let iter_dir = base_dir.join(format!("t4-iter-{iter}"));
        fs::create_dir_all(&iter_dir)?;
        println!("--- T4 Iteration {iter}/3 (SC-01 & SC-03) ---");
        run_t2_suite(bin, &iter_dir, echo_port).await?;
        run_t3_suite(bin, &iter_dir, echo_port).await?;
    }
    println!("[PASS] T4 SC-01 & SC-03 repeated 3x verification (T2 + T3 suites all passed 3/3)");

    // 3) SC-02 & SC-04 & SC-05 against live daemon
    let t4_dir = base_dir.join("t4-main");
    fs::create_dir_all(&t4_dir)?;
    let status_port: u16 = 43127;
    let mut daemon = spawn_daemon(bin, &t4_dir, status_port, Some("bench.saetgil.test=127.0.0.1"))?;
    let st = wait_for_status(status_port).await?;

    let res: Result<(), Box<dyn std::error::Error>> = async {
        // SC-05 Security & IPC
        test_security_and_ipc(bin, &t4_dir, status_port).await?;

        // SC-02a Non-browser 0% impact check (direct curl must record 0 proxy connections)
        let m_before_nb = run_ctl(bin, &t4_dir, "metrics")?.metrics.unwrap();
        let nb1 = Command::new("curl")
            .args(["-fsS", "--max-time", "8", "-o", "/dev/null", "https://example.com"])
            .status()?;
        let nb2 = Command::new("curl")
            .args([
                "-fsS",
                "-o",
                "/dev/null",
                &format!("http://127.0.0.1:{origin_port}/small"),
            ])
            .status()?;
        assert!(nb1.success() && nb2.success());
        let m_after_nb = run_ctl(bin, &t4_dir, "metrics")?.metrics.unwrap();
        assert_eq!(
            m_after_nb.proxy_total_conns, m_before_nb.proxy_total_conns,
            "non-browser macOS curl traffic must never touch saetgild"
        );

        // SC-02b Real live HTTPS normal site via saetgild (0 DoH, 0 split, 0 Stage-2)
        let live_out = Command::new("curl")
            .args([
                "-sS",
                "--max-time",
                "10",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                "--proxy",
                &format!("http://127.0.0.1:{}", st.proxy_port),
                "https://example.com",
            ])
            .output()?;
        assert!(live_out.status.success(), "live curl via saetgild failed");
        assert_eq!(String::from_utf8_lossy(&live_out.stdout).trim(), "200");
        let m_after_live = run_ctl(bin, &t4_dir, "metrics")?.metrics.unwrap();
        assert!(m_after_live.proxy_total_conns > m_after_nb.proxy_total_conns);
        assert_eq!(m_after_live.doh_queries, m_after_nb.doh_queries);
        assert_eq!(m_after_live.local_split_ok, m_after_nb.local_split_ok);
        assert_eq!(m_after_live.stage2_ok, m_after_nb.stage2_ok);

        // SC-02c PAC DIRECT scope verification + scutil --proxy unchanged
        verify_pac_scope_js().await?;
        let proxy_snap_after = Command::new("scutil").arg("--proxy").output()?.stdout;
        assert_eq!(
            proxy_snap_before, proxy_snap_after,
            "macOS system proxy settings must remain 100% untouched"
        );
        println!("[PASS] T4 SC-02: non-browser 0% impact, live https://example.com HTTP 200 (0 DoH/split/stage2), PAC DIRECT scope, scutil --proxy untouched");

        // SC-04a Real-time NM push ON -> OFF -> ON (<3s recovery to new ephemeral port) in the browser
        let browser_bin = bench_browser_bin();
        let ext_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extension");
        let profile_dir = std::env::temp_dir().join(format!("saetgil-t4-aside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&profile_dir);
        let nm_dir = profile_dir.join("NativeMessagingHosts");
        fs::create_dir_all(&nm_dir)?;
        let nm_wrapper = t4_dir.join("nm_wrapper.sh");
        fs::write(
            &nm_wrapper,
            format!(
                "#!/bin/sh\nexec \"{}\" nm --run-dir \"{}\" \"$@\"\n",
                bin.display(),
                t4_dir.display()
            ),
        )?;
        fs::set_permissions(&nm_wrapper, fs::Permissions::from_mode(0o755))?;
        let nm_manifest = serde_json::json!({
            "name": "dev.hyeonm9.saetgil",
            "description": "Saetgil T4 NM Host",
            "path": nm_wrapper.to_string_lossy(),
            "type": "stdio",
            "allowed_origins": ["chrome-extension://ifilhpkeceknadgajjlnfppdbjpjpdmh/"]
        });
        fs::write(
            nm_dir.join("dev.hyeonm9.saetgil.json"),
            serde_json::to_string_pretty(&nm_manifest)?,
        )?;

        let cdp_port: u16 = 43136;
        let mut aside = Command::new(&browser_bin)
            .arg("--headless=new")
            .arg(format!("--user-data-dir={}", profile_dir.display()))
            .arg(format!("--load-extension={}", ext_dir.display()))
            .arg(format!("--remote-debugging-port={cdp_port}"))
            .arg("--host-resolver-rules=MAP bench.saetgil.test 127.0.0.1")
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("about:blank")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;

        tokio::time::sleep(Duration::from_millis(2600)).await;
        assert!(cdp_open_tab(cdp_port, &format!("http://bench.saetgil.test:{origin_port}/e2e")).await);

        let dl_on1 = Instant::now() + Duration::from_secs(6);
        let mut on1_ok = false;
        while Instant::now() < dl_on1 {
            if origin_stats.last_conn_hdr.lock().await.as_str() == "close" {
                on1_ok = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(on1_ok, "browser initial ON via NM did not route through saetgild");

        // Disable -> must fail open to DIRECT (<1.5s)
        let dis = run_ctl(bin, &t4_dir, "disable")?;
        assert!(!dis.enabled);
        let reqs_off = origin_stats.ping_reqs.load(Ordering::Relaxed);
        let dl_off = Instant::now() + Duration::from_secs(3);
        let mut off_ok = false;
        while Instant::now() < dl_off {
            if origin_stats.ping_reqs.load(Ordering::Relaxed) > reqs_off
                && origin_stats.last_conn_hdr.lock().await.as_str() != "close"
            {
                off_ok = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(off_ok, "browser did not drop to DIRECT on disable");

        // Enable (new ephemeral port) -> NM subscribe push must switch the browser BACK to proxy in <3s (no 30s alarm wait!)
        let en = run_ctl(bin, &t4_dir, "enable")?;
        assert!(en.enabled && en.proxy_port != st.proxy_port);
        let t_en = Instant::now();
        let reqs_on2 = origin_stats.ping_reqs.load(Ordering::Relaxed);
        let dl_on2 = Instant::now() + Duration::from_secs(4);
        let mut push_elapsed = None;
        while Instant::now() < dl_on2 {
            if origin_stats.ping_reqs.load(Ordering::Relaxed) > reqs_on2
                && origin_stats.last_conn_hdr.lock().await.as_str() == "close"
            {
                push_elapsed = Some(t_en.elapsed());
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let _ = aside.kill();
        let _ = aside.wait();
        let _ = fs::remove_dir_all(&profile_dir);

        let push_dt = push_elapsed.expect("browser did not switch to new proxy port via real-time NM push within 4s");
        assert!(push_dt < Duration::from_secs(3), "NM push took too long: {push_dt:?}");
        println!(
            "[PASS] T4 SC-04a Real-time NM Push ON->OFF->ON (port {} -> {}): switched back to proxy in {:.0}ms (<3s)",
            st.proxy_port,
            en.proxy_port,
            push_dt.as_secs_f64() * 1000.0
        );

        // SC-04b Fail-Open 3-Split + No-NM SW fallback
        test_fail_open_3split(bin, &t4_dir, status_port, echo_port).await?;
        test_crash_and_watchdog(bin, base_dir, status_port + 1, echo_port).await?;
        run_aside_e2e(bin, &t4_dir, status_port, origin_port, origin_stats).await?;

        // SC-05b Zero-disk privacy check: ensure run dir has only socket/pid/port/wrapper files (no log/url files)
        for entry in fs::read_dir(&t4_dir)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            assert!(
                matches!(
                    name.as_str(),
                    "ui.sock" | "nm.sock" | "daemon.pid" | "daemon.lock" | "status.port" | "nm_wrapper.sh"
                ),
                "unexpected file in run dir: {name}"
            );
        }
        println!("[PASS] T4 SC-05 Zero-disk privacy audit: 0 log/URL/hostname files on disk");

        let q = run_ctl(bin, &t4_dir, "quit")?;
        assert!(q.ok);
        let status = daemon.wait()?;
        assert!(status.success());
        Ok(())
    }
    .await;

    let _ = daemon.kill();
    let _ = daemon.wait();
    res
}

async fn curl_wan_timing(proxy_port: Option<u16>, url: &str) -> io::Result<(u16, String, f64, f64)> {
    let url = url.to_string();
    tokio::task::spawn_blocking(move || {
        let mut cmd = Command::new("curl");
        cmd.args([
            "-sS",
            "--max-time",
            "12",
            "-o",
            "/dev/null",
            "-w",
            "%{http_code} %{http_version} %{time_starttransfer} %{time_total}",
        ]);
        if let Some(p) = proxy_port {
            cmd.args(["--proxy", &format!("http://127.0.0.1:{p}")]);
        }
        cmd.arg(&url);
        let out = cmd.output()?;
        if !out.status.success() {
            return Err(io::Error::other(
                format!("curl failed: {}", String::from_utf8_lossy(&out.stderr)),
            ));
        }
        let s = String::from_utf8_lossy(&out.stdout);
        let parts: Vec<&str> = s.split_whitespace().collect();
        if parts.len() < 4 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unexpected curl -w output: {s:?}"),
            ));
        }
        let code: u16 = parts[0].parse().unwrap_or(0);
        let ver = parts[1].to_string();
        let ttfb_ms = parts[2].parse::<f64>().unwrap_or(0.0) * 1000.0;
        let total_ms = parts[3].parse::<f64>().unwrap_or(0.0) * 1000.0;
        Ok((code, ver, ttfb_ms, total_ms))
    })
    .await
    .map_err(io::Error::other)?
}

async fn curl_wan_download(proxy_port: Option<u16>, url: &str) -> io::Result<(u16, u64, f64)> {
    let url = url.to_string();
    tokio::task::spawn_blocking(move || {
        let mut cmd = Command::new("curl");
        cmd.args([
            "-sS",
            "--max-time",
            "35",
            "-o",
            "/dev/null",
            "-w",
            "%{http_code} %{size_download} %{time_total}",
        ]);
        if let Some(p) = proxy_port {
            cmd.args(["--proxy", &format!("http://127.0.0.1:{p}")]);
        }
        cmd.arg(&url);
        let out = cmd.output()?;
        if !out.status.success() {
            return Err(io::Error::other(
                format!("curl download failed: {}", String::from_utf8_lossy(&out.stderr)),
            ));
        }
        let s = String::from_utf8_lossy(&out.stdout);
        let parts: Vec<&str> = s.split_whitespace().collect();
        if parts.len() < 3 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unexpected curl download -w output: {s:?}"),
            ));
        }
        let code: u16 = parts[0].parse().unwrap_or(0);
        let bytes: u64 = parts[1].parse().unwrap_or(0);
        let secs: f64 = parts[2].parse().unwrap_or(0.0);
        Ok((code, bytes, secs))
    })
    .await
    .map_err(io::Error::other)?
}

async fn cdp_new_tab_info(cdp_port: u16, url: &str) -> io::Result<(String, String)> {
    let cdp_deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < cdp_deadline {
        if let Ok(mut s) = TcpStream::connect(("127.0.0.1", cdp_port)).await {
            let req = format!(
                "PUT /json/new?{url} HTTP/1.1\r\nHost: 127.0.0.1:{cdp_port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            if s.write_all(req.as_bytes()).await.is_ok() {
                let mut buf = [0u8; 8192];
                if let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(3), s.read(&mut buf)).await {
                    let resp = String::from_utf8_lossy(&buf[..n]);
                    if let Some((head, body)) = resp.split_once("\r\n\r\n") {
                        if head.starts_with("HTTP/1.1 200") {
                            if let Ok(v) = serde_json::from_str::<serde_json::Value>(body.trim()) {
                                let id = v.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
                                let ws_url = v
                                    .get("webSocketDebuggerUrl")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("");
                                if !id.is_empty() {
                                    if let Some(pos) = ws_url.find("/devtools/") {
                                        return Ok((id, ws_url[pos..].to_string()));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    Err(io::Error::new(io::ErrorKind::TimedOut, "cdp PUT /json/new failed"))
}

async fn cdp_close_tab(cdp_port: u16, tab_id: &str) {
    if let Ok(mut s) = TcpStream::connect(("127.0.0.1", cdp_port)).await {
        let req = format!(
            "GET /json/close/{tab_id} HTTP/1.1\r\nHost: 127.0.0.1:{cdp_port}\r\nConnection: close\r\n\r\n"
        );
        if s.write_all(req.as_bytes()).await.is_ok() {
            let mut buf = [0u8; 512];
            let _ = tokio::time::timeout(Duration::from_millis(500), s.read(&mut buf)).await;
        }
    }
}

async fn ws_write_frame(s: &mut TcpStream, opcode: u8, payload: &[u8]) -> io::Result<()> {
    let mut frame = Vec::with_capacity(payload.len() + 14);
    frame.push(0x80 | (opcode & 0x0f));
    let n = payload.len();
    if n < 126 {
        frame.push(0x80 | (n as u8));
    } else if n <= 65535 {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(n as u64).to_be_bytes());
    }
    let mask = [0x12u8, 0x34, 0x56, 0x78];
    frame.extend_from_slice(&mask);
    for (i, &b) in payload.iter().enumerate() {
        frame.push(b ^ mask[i % 4]);
    }
    s.write_all(&frame).await?;
    s.flush().await
}

async fn ws_read_frame(s: &mut TcpStream) -> io::Result<(u8, Vec<u8>)> {
    loop {
        let mut hdr2 = [0u8; 2];
        s.read_exact(&mut hdr2).await?;
        let opcode = hdr2[0] & 0x0f;
        let masked = (hdr2[1] & 0x80) != 0;
        let len7 = hdr2[1] & 0x7f;
        let len: usize = if len7 < 126 {
            len7 as usize
        } else if len7 == 126 {
            let mut b = [0u8; 2];
            s.read_exact(&mut b).await?;
            u16::from_be_bytes(b) as usize
        } else {
            let mut b = [0u8; 8];
            s.read_exact(&mut b).await?;
            u64::from_be_bytes(b) as usize
        };
        let mask = if masked {
            let mut m = [0u8; 4];
            s.read_exact(&mut m).await?;
            Some(m)
        } else {
            None
        };
        let mut payload = vec![0u8; len];
        s.read_exact(&mut payload).await?;
        if let Some(m) = mask {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= m[i % 4];
            }
        }
        if opcode == 0x09 {
            ws_write_frame(s, 0x0a, &payload).await?;
            continue;
        }
        if opcode == 0x08 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "ws closed"));
        }
        return Ok((opcode, payload));
    }
}

async fn cdp_eval_navigation_timing(cdp_port: u16, ws_path: &str) -> io::Result<(f64, f64, String)> {
    let mut s = TcpStream::connect(("127.0.0.1", cdp_port)).await?;
    let _ = s.set_nodelay(true);
    let upgrade = format!(
        "GET {ws_path} HTTP/1.1\r\nHost: 127.0.0.1:{cdp_port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    s.write_all(upgrade.as_bytes()).await?;

    let mut hdr = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    loop {
        tokio::time::timeout(Duration::from_secs(3), s.read_exact(&mut byte))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "ws upgrade timeout"))??;
        hdr.push(byte[0]);
        if hdr.ends_with(b"\r\n\r\n") {
            break;
        }
        if hdr.len() > 8192 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "ws upgrade header too large"));
        }
    }
    let hdr_str = String::from_utf8_lossy(&hdr);
    if !hdr_str.starts_with("HTTP/1.1 101") {
        return Err(io::Error::other(
            format!("ws upgrade failed: {hdr_str}"),
        ));
    }

    let expr = r#"(() => { const n = performance.getEntriesByType('navigation')[0]; if (!n || !n.loadEventEnd || n.loadEventEnd <= 0) return ""; return JSON.stringify({ ttfb: n.responseStart - n.startTime, load: n.loadEventEnd - n.startTime, proto: n.nextHopProtocol || "" }); })()"#;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut req_id = 1u64;

    while Instant::now() < deadline {
        let cmd = serde_json::json!({
            "id": req_id,
            "method": "Runtime.evaluate",
            "params": { "expression": expr, "returnByValue": true }
        });
        ws_write_frame(&mut s, 0x01, cmd.to_string().as_bytes()).await?;

        loop {
            let (opcode, payload) = tokio::time::timeout(Duration::from_secs(3), ws_read_frame(&mut s))
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "cdp ws read timeout"))??;
            if opcode != 0x01 && opcode != 0x00 {
                continue;
            }
            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&payload) {
                if v.get("id").and_then(|x| x.as_u64()) == Some(req_id) {
                    if let Some(raw) = v.pointer("/result/result/value").and_then(|x| x.as_str()) {
                        if !raw.is_empty() {
                            if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(raw) {
                                let ttfb = parsed.get("ttfb").and_then(|x| x.as_f64()).unwrap_or(0.0);
                                let load = parsed.get("load").and_then(|x| x.as_f64()).unwrap_or(0.0);
                                let proto = parsed
                                    .get("proto")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                return Ok((ttfb, load, proto));
                            }
                        }
                    }
                    break;
                }
            }
        }
        req_id += 1;
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "browser navigation timing did not complete within 10s",
    ))
}

fn format_summary_row(name: &str, ok: usize, total: usize, times_ms: &[f64]) -> String {
    let mut s = times_ms.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    let rate = if total == 0 {
        0.0
    } else {
        (ok as f64 / total as f64) * 100.0
    };
    format!(
        "[SC-07 {:<19}] ok={}/{} ({:.1}%) | p50={:.1}ms | p95={:.1}ms",
        name,
        ok,
        total,
        rate,
        percentile(&s, 0.50),
        percentile(&s, 0.95)
    )
}

async fn run_t5_suite(
    bin: &Path,
    base_dir: &Path,
    origin_port: u16,
    echo_port: u16,
) -> Result<(), Box<dyn std::error::Error>> {
    // 0) Pre-check: Live Tailscale Running & macOS scutil --proxy snapshot
    let ts_out = Command::new("/Applications/Tailscale.app/Contents/MacOS/Tailscale")
        .args(["status", "--json"])
        .output()?;
    assert!(ts_out.status.success(), "Tailscale status --json failed");
    let ts_json: serde_json::Value = serde_json::from_slice(&ts_out.stdout)?;
    assert_eq!(
        ts_json.get("BackendState").and_then(|v| v.as_str()),
        Some("Running"),
        "Tailscale must be Running for T5 verification"
    );
    let ts_dns = ts_json
        .get("Self")
        .and_then(|s| s.get("DNSName"))
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let proxy_snap_before = Command::new("scutil").arg("--proxy").output()?.stdout;
    println!("[PASS] T5-Pre Tailscale Running ({ts_dns}), macOS scutil --proxy snapshot captured");

    // -------------------------------------------------------------------------
    // PART A: SC-06 Real WAN & Controlled Bandwidth Performance
    // -------------------------------------------------------------------------
    let t5_perf_dir = base_dir.join("t5-perf");
    fs::create_dir_all(&t5_perf_dir)?;
    let perf_cfg_path = t5_perf_dir.join("config.json");
    let status_port: u16 = 43127;

    let mut perf_daemon = Command::new(bin)
        .arg("daemon")
        .arg("--run-dir")
        .arg(&t5_perf_dir)
        .arg("--config")
        .arg(&perf_cfg_path)
        .arg("--status-port")
        .arg(status_port.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()?;
    let st_perf = wait_for_status(status_port).await?;
    let proxy_port = st_perf.proxy_port;

    let part_a_res: Result<(), Box<dyn std::error::Error>> = async {
        // A1: Real WAN curl page/endpoint timing (A/A + interleaved OFF vs ON, n=50)
        let wan_url = "https://www.cloudflare.com/cdn-cgi/trace";
        let _ = curl_wan_timing(None, wan_url).await?;
        let _ = curl_wan_timing(Some(proxy_port), wan_url).await?;

        let mut aa1_tot = Vec::with_capacity(25);
        let mut aa2_tot = Vec::with_capacity(25);
        for i in 0..25 {
            if i % 2 == 0 {
                let (c1, _, _, t1) = curl_wan_timing(None, wan_url).await?;
                let (c2, _, _, t2) = curl_wan_timing(None, wan_url).await?;
                assert_eq!(c1, 200);
                assert_eq!(c2, 200);
                aa1_tot.push(t1);
                aa2_tot.push(t2);
            } else {
                let (c2, _, _, t2) = curl_wan_timing(None, wan_url).await?;
                let (c1, _, _, t1) = curl_wan_timing(None, wan_url).await?;
                assert_eq!(c1, 200);
                assert_eq!(c2, 200);
                aa1_tot.push(t1);
                aa2_tot.push(t2);
            }
        }
        aa1_tot.sort_by(|a, b| a.total_cmp(b));
        aa2_tot.sort_by(|a, b| a.total_cmp(b));
        println!(
            "[SC-06 REAL WAN A/A] (n=25, cloudflare.com/cdn-cgi/trace) OFF1 p50={:.1}ms p95={:.1}ms | OFF2 p50={:.1}ms p95={:.1}ms | delta p50={:+.1}ms p95={:+.1}ms",
            percentile(&aa1_tot, 0.50),
            percentile(&aa1_tot, 0.95),
            percentile(&aa2_tot, 0.50),
            percentile(&aa2_tot, 0.95),
            percentile(&aa2_tot, 0.50) - percentile(&aa1_tot, 0.50),
            percentile(&aa2_tot, 0.95) - percentile(&aa1_tot, 0.95),
        );

        let mut off_ttfb = Vec::with_capacity(50);
        let mut off_tot = Vec::with_capacity(50);
        let mut on_ttfb = Vec::with_capacity(50);
        let mut on_tot = Vec::with_capacity(50);
        let mut off_vers: HashMap<String, usize> = HashMap::new();
        let mut on_vers: HashMap<String, usize> = HashMap::new();

        for i in 0..50 {
            if i % 2 == 0 {
                let (c1, v1, ttfb1, tot1) = curl_wan_timing(None, wan_url).await?;
                let (c2, v2, ttfb2, tot2) = curl_wan_timing(Some(proxy_port), wan_url).await?;
                assert_eq!(c1, 200);
                assert_eq!(c2, 200);
                *off_vers.entry(v1).or_insert(0) += 1;
                *on_vers.entry(v2).or_insert(0) += 1;
                off_ttfb.push(ttfb1);
                off_tot.push(tot1);
                on_ttfb.push(ttfb2);
                on_tot.push(tot2);
            } else {
                let (c2, v2, ttfb2, tot2) = curl_wan_timing(Some(proxy_port), wan_url).await?;
                let (c1, v1, ttfb1, tot1) = curl_wan_timing(None, wan_url).await?;
                assert_eq!(c1, 200);
                assert_eq!(c2, 200);
                *off_vers.entry(v1).or_insert(0) += 1;
                *on_vers.entry(v2).or_insert(0) += 1;
                off_ttfb.push(ttfb1);
                off_tot.push(tot1);
                on_ttfb.push(ttfb2);
                on_tot.push(tot2);
            }
        }
        off_ttfb.sort_by(|a, b| a.total_cmp(b));
        off_tot.sort_by(|a, b| a.total_cmp(b));
        on_ttfb.sort_by(|a, b| a.total_cmp(b));
        on_tot.sort_by(|a, b| a.total_cmp(b));
        println!(
            "[SC-06 REAL WAN CURL] (n=50, cloudflare.com/cdn-cgi/trace) OFF ttfb p50={:.1}ms p95={:.1}ms total p50={:.1}ms p95={:.1}ms vers={off_vers:?} | ON ttfb p50={:.1}ms p95={:.1}ms total p50={:.1}ms p95={:.1}ms vers={on_vers:?} | delta total p50={:+.1}ms p95={:+.1}ms",
            percentile(&off_ttfb, 0.50),
            percentile(&off_ttfb, 0.95),
            percentile(&off_tot, 0.50),
            percentile(&off_tot, 0.95),
            percentile(&on_ttfb, 0.50),
            percentile(&on_ttfb, 0.95),
            percentile(&on_tot, 0.50),
            percentile(&on_tot, 0.95),
            percentile(&on_tot, 0.50) - percentile(&off_tot, 0.50),
            percentile(&on_tot, 0.95) - percentile(&off_tot, 0.95),
        );

        let m_a1 = run_ctl(bin, &t5_perf_dir, "metrics")?.metrics.unwrap();
        assert!(m_a1.proxy_total_conns >= 50, "expected >=50 proxied WAN conns");
        assert_eq!(m_a1.doh_queries, 0, "normal WAN site must have 0 DoH queries");
        assert_eq!(m_a1.local_split_ok, 0, "normal WAN site must have 0 splits");
        assert_eq!(m_a1.stage2_ok, 0, "normal WAN site must have 0 Stage-2 hops");

        // A2: Real browser Navigation Timing on Real WAN (https://example.com/, n=20 interleaved)
        let browser_bin = bench_browser_bin();
        let ext_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extension");
        let prof_off = std::env::temp_dir().join(format!("saetgil-t5-aside-off-{}", std::process::id()));
        let prof_on = std::env::temp_dir().join(format!("saetgil-t5-aside-on-{}", std::process::id()));
        let _ = fs::remove_dir_all(&prof_off);
        let _ = fs::remove_dir_all(&prof_on);
        fs::create_dir_all(&prof_off)?;
        let nm_dir = prof_on.join("NativeMessagingHosts");
        fs::create_dir_all(&nm_dir)?;

        let nm_wrapper = t5_perf_dir.join("nm_wrapper.sh");
        fs::write(
            &nm_wrapper,
            format!(
                "#!/bin/sh\nexec \"{}\" nm --run-dir \"{}\" \"$@\"\n",
                bin.display(),
                t5_perf_dir.display()
            ),
        )?;
        fs::set_permissions(&nm_wrapper, fs::Permissions::from_mode(0o755))?;
        let nm_manifest = serde_json::json!({
            "name": "dev.hyeonm9.saetgil",
            "description": "Saetgil T5 NM Host",
            "path": nm_wrapper.to_string_lossy(),
            "type": "stdio",
            "allowed_origins": ["chrome-extension://ifilhpkeceknadgajjlnfppdbjpjpdmh/"]
        });
        fs::write(
            nm_dir.join("dev.hyeonm9.saetgil.json"),
            serde_json::to_string_pretty(&nm_manifest)?,
        )?;

        let cdp_off: u16 = 43137;
        let cdp_on: u16 = 43138;
        let mut aside_off = Command::new(&browser_bin)
            .arg("--headless=new")
            .arg(format!("--user-data-dir={}", prof_off.display()))
            .arg(format!("--remote-debugging-port={cdp_off}"))
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("about:blank")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;

        let mut aside_on = Command::new(&browser_bin)
            .arg("--headless=new")
            .arg(format!("--user-data-dir={}", prof_on.display()))
            .arg(format!("--load-extension={}", ext_dir.display()))
            .arg(format!("--remote-debugging-port={cdp_on}"))
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("about:blank")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;

        tokio::time::sleep(Duration::from_millis(2800)).await;
        let ext_dl = Instant::now() + Duration::from_secs(6);
        let mut ext_ok = false;
        while Instant::now() < ext_dl {
            if let Ok(r) = run_ctl(bin, &t5_perf_dir, "metrics") {
                if r.metrics.map(|m| m.ext_connected).unwrap_or(false) {
                    ext_ok = true;
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        assert!(ext_ok, "browser ON profile did not connect to Saetgil NM within 6s");

        let conns_before_a2 = run_ctl(bin, &t5_perf_dir, "metrics")?.metrics.unwrap().proxy_total_conns;
        let a2_res: Result<(), Box<dyn std::error::Error>> = async {
            // Warmup 1 tab each
            for (cdp, tag) in [(cdp_off, "w_off"), (cdp_on, "w_on")] {
                let (tid, ws) = cdp_new_tab_info(cdp, &format!("https://example.com/?t5={tag}")).await?;
                let _ = cdp_eval_navigation_timing(cdp, &ws).await?;
                cdp_close_tab(cdp, &tid).await;
            }

            let mut off_b_ttfb = Vec::with_capacity(20);
            let mut off_b_load = Vec::with_capacity(20);
            let mut on_b_ttfb = Vec::with_capacity(20);
            let mut on_b_load = Vec::with_capacity(20);
            let mut off_protos: HashMap<String, usize> = HashMap::new();
            let mut on_protos: HashMap<String, usize> = HashMap::new();

            for i in 0..20 {
                let order: [(bool, u16, &str); 2] = if i % 2 == 0 {
                    [(false, cdp_off, "off"), (true, cdp_on, "on")]
                } else {
                    [(true, cdp_on, "on"), (false, cdp_off, "off")]
                };
                for (is_on, cdp, tag) in order {
                    let url = format!("https://example.com/?t5={i}_{tag}");
                    let (tid, ws) = cdp_new_tab_info(cdp, &url).await?;
                    let (ttfb, load, proto) = cdp_eval_navigation_timing(cdp, &ws).await?;
                    cdp_close_tab(cdp, &tid).await;
                    if is_on {
                        on_b_ttfb.push(ttfb);
                        on_b_load.push(load);
                        *on_protos.entry(proto).or_insert(0) += 1;
                    } else {
                        off_b_ttfb.push(ttfb);
                        off_b_load.push(load);
                        *off_protos.entry(proto).or_insert(0) += 1;
                    }
                }
            }

            off_b_ttfb.sort_by(|a, b| a.total_cmp(b));
            off_b_load.sort_by(|a, b| a.total_cmp(b));
            on_b_ttfb.sort_by(|a, b| a.total_cmp(b));
            on_b_load.sort_by(|a, b| a.total_cmp(b));
            println!(
                "[SC-06 ASIDE WAN] (n=20, https://example.com/) OFF ttfb p50={:.1}ms p95={:.1}ms load p50={:.1}ms p95={:.1}ms proto={off_protos:?} | ON ttfb p50={:.1}ms p95={:.1}ms load p50={:.1}ms p95={:.1}ms proto={on_protos:?} | delta ttfb p50={:+.1}ms load p50={:+.1}ms p95={:+.1}ms",
                percentile(&off_b_ttfb, 0.50),
                percentile(&off_b_ttfb, 0.95),
                percentile(&off_b_load, 0.50),
                percentile(&off_b_load, 0.95),
                percentile(&on_b_ttfb, 0.50),
                percentile(&on_b_ttfb, 0.95),
                percentile(&on_b_load, 0.50),
                percentile(&on_b_load, 0.95),
                percentile(&on_b_ttfb, 0.50) - percentile(&off_b_ttfb, 0.50),
                percentile(&on_b_load, 0.50) - percentile(&off_b_load, 0.50),
                percentile(&on_b_load, 0.95) - percentile(&off_b_load, 0.95),
            );
            Ok(())
        }
        .await;

        let _ = aside_off.kill();
        let _ = aside_off.wait();
        let _ = aside_on.kill();
        let _ = aside_on.wait();
        let _ = fs::remove_dir_all(&prof_off);
        let _ = fs::remove_dir_all(&prof_on);
        a2_res?;

        let m_a2 = run_ctl(bin, &t5_perf_dir, "metrics")?.metrics.unwrap();
        let a2_new_conns = m_a2.proxy_total_conns.saturating_sub(conns_before_a2);
        println!("Browser ON proxied TCP CONNECT tunnels opened: {a2_new_conns} (H2 multiplexed)");
        assert!(
            m_a2.proxy_total_conns > conns_before_a2,
            "browser ON requests must traverse saetgild (before={}, after={})",
            conns_before_a2,
            m_a2.proxy_total_conns
        );
        assert_eq!(m_a2.doh_queries, 0, "browser normal WAN must trigger 0 DoH");
        assert_eq!(m_a2.local_split_ok, 0, "browser normal WAN must trigger 0 split");
        assert_eq!(m_a2.stage2_ok, 0, "browser normal WAN must trigger 0 Stage-2");

        // A3: Real WAN 25MB download (n=10 interleaved OFF vs ON)
        let dl_url = "https://speed.cloudflare.com/__down?bytes=25000000";
        let mut off_dl_mbps = Vec::with_capacity(10);
        let mut on_dl_mbps = Vec::with_capacity(10);
        for i in 0..10 {
            if i % 2 == 0 {
                let (c1, b1, s1) = curl_wan_download(None, dl_url).await?;
                let (c2, b2, s2) = curl_wan_download(Some(proxy_port), dl_url).await?;
                assert_eq!(c1, 200);
                assert_eq!(c2, 200);
                assert_eq!(b1, 25_000_000);
                assert_eq!(b2, 25_000_000);
                off_dl_mbps.push((b1 as f64 * 8.0) / (s1 * 1_000_000.0));
                on_dl_mbps.push((b2 as f64 * 8.0) / (s2 * 1_000_000.0));
            } else {
                let (c2, b2, s2) = curl_wan_download(Some(proxy_port), dl_url).await?;
                let (c1, b1, s1) = curl_wan_download(None, dl_url).await?;
                assert_eq!(c1, 200);
                assert_eq!(c2, 200);
                assert_eq!(b1, 25_000_000);
                assert_eq!(b2, 25_000_000);
                off_dl_mbps.push((b1 as f64 * 8.0) / (s1 * 1_000_000.0));
                on_dl_mbps.push((b2 as f64 * 8.0) / (s2 * 1_000_000.0));
            }
        }
        off_dl_mbps.sort_by(|a, b| a.total_cmp(b));
        on_dl_mbps.sort_by(|a, b| a.total_cmp(b));
        let off_dl_med = percentile(&off_dl_mbps, 0.50);
        let on_dl_med = percentile(&on_dl_mbps, 0.50);
        let wan_ret = (on_dl_med / off_dl_med) * 100.0;
        println!(
            "[SC-06 REAL WAN DL 25MB] (n=10, speed.cloudflare.com) OFF median={off_dl_med:.1} Mbps | ON median={on_dl_med:.1} Mbps | retention={wan_ret:.1}%"
        );

        let q = run_ctl(bin, &t5_perf_dir, "quit")?;
        assert!(q.ok);
        let _ = perf_daemon.wait();
        Ok(())
    }
    .await;

    let _ = perf_daemon.kill();
    let _ = perf_daemon.wait();
    part_a_res?;

    // A4: Controlled 50MB bandwidth tiers (100M / 500M / 1G, n=20 each)
    let ctrl_dir = base_dir.join("t5-ctrl");
    fs::create_dir_all(&ctrl_dir)?;
    let mut ctrl_daemon = spawn_daemon(bin, &ctrl_dir, status_port, None)?;
    let st_ctrl = wait_for_status(status_port).await?;
    let ctrl_proxy_port = st_ctrl.proxy_port;

    let ctrl_res: Result<(), Box<dyn std::error::Error>> = async {
        for mbps in [100u64, 500, 1000] {
            let path = format!("/blob50m?mbps={mbps}");
            let mut off_rates = Vec::with_capacity(20);
            let mut on_rates = Vec::with_capacity(20);
            for i in 0..20 {
                if i % 2 == 0 {
                    let (dt, bytes) = fetch_once(None, origin_port, &path).await?;
                    off_rates.push((bytes as f64 * 8.0) / (dt * 1_000_000.0));
                    let (dt2, bytes2) = fetch_once(Some(ctrl_proxy_port), origin_port, &path).await?;
                    on_rates.push((bytes2 as f64 * 8.0) / (dt2 * 1_000_000.0));
                } else {
                    let (dt2, bytes2) = fetch_once(Some(ctrl_proxy_port), origin_port, &path).await?;
                    on_rates.push((bytes2 as f64 * 8.0) / (dt2 * 1_000_000.0));
                    let (dt, bytes) = fetch_once(None, origin_port, &path).await?;
                    off_rates.push((bytes as f64 * 8.0) / (dt * 1_000_000.0));
                }
            }
            off_rates.sort_by(|a, b| a.total_cmp(b));
            on_rates.sort_by(|a, b| a.total_cmp(b));
            let off_med = percentile(&off_rates, 0.50);
            let on_med = percentile(&on_rates, 0.50);
            let retention = (on_med / off_med) * 100.0;
            println!(
                "[SC-06 CONTROLLED 50MB @ {mbps}Mbps] (n=20, loopback) OFF median={off_med:.1} Mbps | ON median={on_med:.1} Mbps | retention={retention:.1}%"
            );
            assert!(retention >= 90.0, "{mbps}Mbps retention {retention:.1}% below 90%");
        }
        let q = run_ctl(bin, &ctrl_dir, "quit")?;
        assert!(q.ok);
        let _ = ctrl_daemon.wait();
        Ok(())
    }
    .await;

    let _ = ctrl_daemon.kill();
    let _ = ctrl_daemon.wait();
    ctrl_res?;

    // -------------------------------------------------------------------------
    // PART B: SC-07 Per-Bucket Recovery Rate & Latency Evaluation
    // -------------------------------------------------------------------------
    let sc07_dir = base_dir.join("t5-sc07");
    fs::create_dir_all(&sc07_dir)?;
    let sc07_cfg_path = sc07_dir.join("config.json");

    let (dpi_port, dpi_splits, _dpi_task) = start_mock_dpi_server("sni-block.saetgil.test", DpiMode::Rst).await?;
    let (hard_dpi_port, _hard_task) = start_always_rst_server().await?;
    let (exit_sh_port, _exit_sh_task) = start_exit_server_hello_server().await?;
    let (direct_451_port, exit_451_port, hits451, _h451) = start_451_origin_pair().await?;

    let closed_listener = TcpListener::bind("127.0.0.1:0").await?;
    let closed_port = closed_listener.local_addr()?.port();
    drop(closed_listener);

    let dial_override = HashMap::from([
        (closed_port, format!("127.0.0.1:{echo_port}")),
        (hard_dpi_port, format!("127.0.0.1:{exit_sh_port}")),
        (direct_451_port, format!("127.0.0.1:{exit_451_port}")),
    ]);
    let (exit_proxy_port, _exit_connects, _exit_proxy_task) =
        start_mock_exit_proxy("t5user", "t5pass", dial_override).await?;

    let mut cmd = Command::new(bin);
    cmd.arg("daemon")
        .arg("--run-dir")
        .arg(&sc07_dir)
        .arg("--config")
        .arg(&sc07_cfg_path)
        .arg("--status-port")
        .arg(status_port.to_string())
        .arg("--test-allow-loopback-dest")
        .arg("--test-resolve")
        .arg("poison.saetgil.test=10.255.255.1")
        .arg("--test-doh-resolve")
        .arg("poison.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("sni-block.saetgil.test=127.0.0.1")
        .arg("--test-doh-resolve")
        .arg("sni-block.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("refused.saetgil.test=127.0.0.1")
        .arg("--test-doh-resolve")
        .arg("refused.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("sni-hard.saetgil.test=127.0.0.1")
        .arg("--test-doh-resolve")
        .arg("sni-hard.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("legal451-1.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("legal451-2.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("legal451-3.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("legal451-4.saetgil.test=127.0.0.1")
        .arg("--test-resolve")
        .arg("legal451-5.saetgil.test=127.0.0.1")
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    let mut sc07_daemon = cmd.spawn()?;
    let st_07 = wait_for_status(status_port).await?;
    let p07 = st_07.proxy_port;

    let sc07_res: Result<(), Box<dyn std::error::Error>> = async {
        let mut cfg = AppConfig {
            auto_recover: true,
            external_proxy_enabled: true,
            external_proxy_url: format!("http://127.0.0.1:{exit_proxy_port}"),
            external_proxy_username: "t5user".into(),
            external_proxy_password: "t5pass".into(),
            sinkhole_ips: vec![],
            extra_split_suffixes: vec![],
            onboarding_done: true,
        };
        let set_resp = send_ui_ipc(
            bin,
            &sc07_dir,
            &serde_json::json!({ "cmd": "set_config", "config": cfg }).to_string(),
        )
        .await?;
        assert!(set_resp.ok);

        // Bucket 1: DOH_RECOVER (n=10)
        let m_before = run_ctl(bin, &sc07_dir, "metrics")?.metrics.unwrap();
        let mut b1_ms = Vec::with_capacity(10);
        let mut b1_ok = 0usize;
        for _ in 0..10 {
            let t0 = Instant::now();
            let mut s = TcpStream::connect(("127.0.0.1", p07)).await?;
            let req = format!("CONNECT poison.saetgil.test:{echo_port} HTTP/1.1\r\nHost: poison.saetgil.test:{echo_port}\r\n\r\n");
            s.write_all(req.as_bytes()).await?;
            let mut hbuf = [0u8; 256];
            let hn = s.read(&mut hbuf).await?;
            if String::from_utf8_lossy(&hbuf[..hn]).starts_with("HTTP/1.1 200") {
                s.write_all(b"doh5").await?;
                let mut ebuf = [0u8; 4];
                if s.read_exact(&mut ebuf).await.is_ok() && &ebuf == b"doh5" {
                    b1_ok += 1;
                    b1_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                }
            }
        }
        let m_after_b1 = run_ctl(bin, &sc07_dir, "metrics")?.metrics.unwrap();
        assert_eq!(b1_ok, 10);
        assert_eq!(m_after_b1.doh_recover_ok - m_before.doh_recover_ok, 10);

        // Bucket 2: LOCAL_SPLIT (n=10)
        let pq_sni = build_pq_client_hello("sni-block.saetgil.test", false);
        let mut b2_ms = Vec::with_capacity(10);
        let mut b2_ok = 0usize;
        for _ in 0..10 {
            let t0 = Instant::now();
            let mut s = TcpStream::connect(("127.0.0.1", p07)).await?;
            let req = format!("CONNECT sni-block.saetgil.test:{dpi_port} HTTP/1.1\r\nHost: sni-block.saetgil.test:{dpi_port}\r\n\r\n");
            s.write_all(req.as_bytes()).await?;
            let mut hbuf = [0u8; 256];
            let hn = s.read(&mut hbuf).await?;
            if String::from_utf8_lossy(&hbuf[..hn]).starts_with("HTTP/1.1 200") {
                s.write_all(&pq_sni).await?;
                let mut rbuf = [0u8; 64];
                if let Ok(Ok(rn)) = tokio::time::timeout(Duration::from_secs(3), s.read(&mut rbuf)).await {
                    if rbuf[..rn].windows(8).any(|w| w == b"OK-SPLIT") {
                        b2_ok += 1;
                        b2_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                    }
                }
            }
        }
        let m_after_b2 = run_ctl(bin, &sc07_dir, "metrics")?.metrics.unwrap();
        assert_eq!(b2_ok, 10);
        assert_eq!(m_after_b2.local_split_ok - m_after_b1.local_split_ok, 10);
        assert_eq!(dpi_splits.load(Ordering::Relaxed), 10);

        // Bucket 3: STAGE2_ECONNREFUSED (n=10)
        let mut b3_ms = Vec::with_capacity(10);
        let mut b3_ok = 0usize;
        for _ in 0..10 {
            let t0 = Instant::now();
            let mut s = TcpStream::connect(("127.0.0.1", p07)).await?;
            let req = format!("CONNECT refused.saetgil.test:{closed_port} HTTP/1.1\r\nHost: refused.saetgil.test:{closed_port}\r\n\r\n");
            s.write_all(req.as_bytes()).await?;
            let mut hbuf = [0u8; 256];
            let hn = s.read(&mut hbuf).await?;
            if String::from_utf8_lossy(&hbuf[..hn]).starts_with("HTTP/1.1 200") {
                s.write_all(b"ref5").await?;
                let mut ebuf = [0u8; 4];
                if s.read_exact(&mut ebuf).await.is_ok() && &ebuf == b"ref5" {
                    b3_ok += 1;
                    b3_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                }
            }
        }
        let m_after_b3 = run_ctl(bin, &sc07_dir, "metrics")?.metrics.unwrap();
        assert_eq!(b3_ok, 10);
        assert_eq!(m_after_b3.econnrefused - m_after_b2.econnrefused, 10);
        assert_eq!(m_after_b3.stage2_ok - m_after_b2.stage2_ok, 10);

        // Bucket 4: STAGE2_TLS_RST (n=10)
        let pq_hard = build_pq_client_hello("sni-hard.saetgil.test", false);
        let mut b4_ms = Vec::with_capacity(10);
        let mut b4_ok = 0usize;
        for _ in 0..10 {
            let t0 = Instant::now();
            let mut s = TcpStream::connect(("127.0.0.1", p07)).await?;
            let req = format!("CONNECT sni-hard.saetgil.test:{hard_dpi_port} HTTP/1.1\r\nHost: sni-hard.saetgil.test:{hard_dpi_port}\r\n\r\n");
            s.write_all(req.as_bytes()).await?;
            let mut hbuf = [0u8; 256];
            let hn = s.read(&mut hbuf).await?;
            if String::from_utf8_lossy(&hbuf[..hn]).starts_with("HTTP/1.1 200") {
                s.write_all(&pq_hard).await?;
                let mut rbuf = [0u8; 64];
                if let Ok(Ok(rn)) = tokio::time::timeout(Duration::from_secs(3), s.read(&mut rbuf)).await {
                    if rbuf[..rn].windows(9).any(|w| w == b"STAGE2-OK") {
                        b4_ok += 1;
                        b4_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                    }
                }
            }
        }
        let m_after_b4 = run_ctl(bin, &sc07_dir, "metrics")?.metrics.unwrap();
        assert_eq!(b4_ok, 10);
        assert_eq!(m_after_b4.tls_rst - m_after_b3.tls_rst, 10);
        assert_eq!(m_after_b4.stage2_ok - m_after_b3.stage2_ok, 10);

        // Bucket 5: HTTP_451 in the real browser (n=5 distinct hostnames)
        let browser_bin = bench_browser_bin();
        let ext_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extension");
        let prof_451 = std::env::temp_dir().join(format!("saetgil-t5-451-{}", std::process::id()));
        let _ = fs::remove_dir_all(&prof_451);
        let nm_dir = prof_451.join("NativeMessagingHosts");
        fs::create_dir_all(&nm_dir)?;

        let nm_wrapper = sc07_dir.join("nm_wrapper.sh");
        fs::write(
            &nm_wrapper,
            format!(
                "#!/bin/sh\nexec \"{}\" nm --run-dir \"{}\" \"$@\"\n",
                bin.display(),
                sc07_dir.display()
            ),
        )?;
        fs::set_permissions(&nm_wrapper, fs::Permissions::from_mode(0o755))?;
        let nm_manifest = serde_json::json!({
            "name": "dev.hyeonm9.saetgil",
            "description": "Saetgil T5 451 NM Host",
            "path": nm_wrapper.to_string_lossy(),
            "type": "stdio",
            "allowed_origins": ["chrome-extension://ifilhpkeceknadgajjlnfppdbjpjpdmh/"]
        });
        fs::write(
            nm_dir.join("dev.hyeonm9.saetgil.json"),
            serde_json::to_string_pretty(&nm_manifest)?,
        )?;

        let cdp_451: u16 = 43139;
        let rules = "MAP legal451-1.saetgil.test 127.0.0.1,MAP legal451-2.saetgil.test 127.0.0.1,MAP legal451-3.saetgil.test 127.0.0.1,MAP legal451-4.saetgil.test 127.0.0.1,MAP legal451-5.saetgil.test 127.0.0.1";
        let mut aside_451 = Command::new(&browser_bin)
            .arg("--headless=new")
            .arg(format!("--user-data-dir={}", prof_451.display()))
            .arg(format!("--load-extension={}", ext_dir.display()))
            .arg(format!("--remote-debugging-port={cdp_451}"))
            .arg(format!("--host-resolver-rules={rules}"))
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("about:blank")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;

        tokio::time::sleep(Duration::from_millis(2800)).await;
        let mut b5_ms = Vec::with_capacity(5);
        let mut b5_ok = 0usize;
        let b5_res: Result<(), Box<dyn std::error::Error>> = async {
            for k in 1..=5u64 {
                let target_exit = k;
                let t0 = Instant::now();
                let (tid, _ws) = cdp_new_tab_info(
                    cdp_451,
                    &format!("http://legal451-{k}.saetgil.test:{direct_451_port}/legal-ok"),
                )
                .await?;
                let dl = Instant::now() + Duration::from_secs(6);
                let mut ok = false;
                while Instant::now() < dl {
                    if hits451.exit_legal_ok.load(Ordering::Relaxed) >= target_exit {
                        ok = true;
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                cdp_close_tab(cdp_451, &tid).await;
                if ok {
                    b5_ok += 1;
                    b5_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                }
            }
            Ok(())
        }
        .await;
        let _ = aside_451.kill();
        let _ = aside_451.wait();
        let _ = fs::remove_dir_all(&prof_451);
        b5_res?;
        assert_eq!(b5_ok, 5);
        assert_eq!(hits451.direct_legal_ok.load(Ordering::Relaxed), 5);
        assert_eq!(hits451.exit_legal_ok.load(Ordering::Relaxed), 5);

        // Bucket 6: EXIT_UNREACHABLE (n=3 Tailnet peer unreachable)
        let m_before_b6 = run_ctl(bin, &sc07_dir, "metrics")?.metrics.unwrap();
        cfg.external_proxy_url = "http://nonexistent-exit-peer.ts.net:3128".into();
        let cfg_b6_resp = send_ui_ipc(
            bin,
            &sc07_dir,
            &serde_json::json!({ "cmd": "set_config", "config": cfg }).to_string(),
        )
        .await?;
        assert!(cfg_b6_resp.ok);

        let mut b6_ms = Vec::with_capacity(3);
        let mut b6_recorded = 0usize;
        for _ in 0..3 {
            let t0 = Instant::now();
            let tp = send_ui_ipc(bin, &sc07_dir, "{\"cmd\":\"test_proxy\"}").await?;
            assert!(!tp.ok, "unreachable Tailnet peer test_proxy must fail");
            b6_recorded += 1;
            b6_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        let m_final = run_ctl(bin, &sc07_dir, "metrics")?.metrics.unwrap();
        assert_eq!(m_final.exit_unreachable - m_before_b6.exit_unreachable, 3);

        // Print SC-07 per-bucket table
        println!("{}", format_summary_row("DOH_RECOVER", b1_ok, 10, &b1_ms));
        println!("{}", format_summary_row("LOCAL_SPLIT", b2_ok, 10, &b2_ms));
        println!("{}", format_summary_row("STAGE2_ECONNREFUSED", b3_ok, 10, &b3_ms));
        println!("{}", format_summary_row("STAGE2_TLS_RST", b4_ok, 10, &b4_ms));
        println!("{}", format_summary_row("HTTP_451", b5_ok, 5, &b5_ms));
        println!("{}", format_summary_row("EXIT_UNREACHABLE", b6_recorded, 3, &b6_ms));
        println!(
            "[SC-07 EXIT_NODE_ACTIVE ] exit_node_active={} | exit_node_active_events={}",
            m_final.exit_node_active, m_final.exit_node_active_events
        );

        let q = run_ctl(bin, &sc07_dir, "quit")?;
        assert!(q.ok);
        let _ = sc07_daemon.wait();
        Ok(())
    }
    .await;

    let _ = sc07_daemon.kill();
    let _ = sc07_daemon.wait();
    sc07_res?;

    let proxy_snap_after = Command::new("scutil").arg("--proxy").output()?.stdout;
    assert_eq!(
        proxy_snap_before, proxy_snap_after,
        "macOS system proxy settings must remain 100% untouched"
    );
    println!("[PASS] T5 Complete: SC-06 & SC-07 passed, scutil --proxy untouched");
    Ok(())
}

/// Reads the CONNECT response head and asserts the tunnel was established.
async fn read_connect_head(s: &mut TcpStream) -> io::Result<()> {
    let mut buf = Vec::with_capacity(128);
    let mut chunk = [0u8; 256];
    loop {
        let n = s.read(&mut chunk).await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "CONNECT closed before the response head",
            ));
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            if !buf.starts_with(b"HTTP/1.1 200") {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    format!(
                        "CONNECT failed: {}",
                        String::from_utf8_lossy(&buf[..pos + 4])
                    ),
                ));
            }
            return Ok(());
        }
        if buf.len() > 8192 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "CONNECT response head too large",
            ));
        }
    }
}

fn perf_connect_request(origin_port: u16) -> String {
    format!(
        "CONNECT perf.saetgil.test:{origin_port} HTTP/1.1\r\nHost: perf.saetgil.test:{origin_port}\r\n\r\n"
    )
}

async fn perf_connect_latency(proxy_port: u16, origin_port: u16) -> io::Result<()> {
    let mut samples = Vec::with_capacity(300);
    for _ in 0..300 {
        let started = Instant::now();
        let mut s = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let _ = s.set_nodelay(true);
        s.write_all(perf_connect_request(origin_port).as_bytes()).await?;
        read_connect_head(&mut s).await?;
        let mut msg = [0u8; 17];
        msg[0] = b'E';
        msg[1..].copy_from_slice(b"perf-connect-000");
        s.write_all(&msg).await?;
        let mut echo = [0u8; 17];
        s.read_exact(&mut echo).await?;
        assert_eq!(echo, msg, "sink echo mismatch");
        samples.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(|a, b| a.total_cmp(b));
    println!(
        "[PERF] latency n={} p50={:.3}ms p95={:.3}ms p99={:.3}ms",
        samples.len(),
        percentile(&samples, 0.50),
        percentile(&samples, 0.95),
        percentile(&samples, 0.99),
    );
    Ok(())
}

async fn perf_connect_throughput(proxy_port: u16, origin_port: u16) -> io::Result<()> {
    const TOTAL: u64 = 64 * 1024 * 1024;
    let mut best = 0.0f64;
    for run in 1..=3 {
        let mut s = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
        let _ = s.set_nodelay(true);
        s.write_all(perf_connect_request(origin_port).as_bytes()).await?;
        read_connect_head(&mut s).await?;
        let started = Instant::now();
        s.write_all(b"D").await?;
        let mut buf = vec![0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            let n = s.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            total += n as u64;
        }
        let secs = started.elapsed().as_secs_f64();
        assert_eq!(total, TOTAL, "throughput run must receive exactly 64 MiB");
        let mib_s = TOTAL as f64 / (1024.0 * 1024.0) / secs;
        best = best.max(mib_s);
        println!("[PERF] throughput run={run} bytes={total} mib_s={mib_s:.1}");
    }
    println!("[PERF] throughput best_mib_s={best:.1}");
    Ok(())
}

async fn perf_connect_concurrency(
    proxy_port: u16,
    origin_port: u16,
    daemon_pid: u32,
) -> io::Result<()> {
    const TUNNELS: usize = 200;
    let mut handles = Vec::with_capacity(TUNNELS);
    for _ in 0..TUNNELS {
        handles.push(tokio::spawn(async move {
            let mut s = TcpStream::connect(("127.0.0.1", proxy_port)).await?;
            let _ = s.set_nodelay(true);
            s.write_all(perf_connect_request(origin_port).as_bytes()).await?;
            read_connect_head(&mut s).await?;
            s.write_all(b"E").await?;
            Ok::<TcpStream, io::Error>(s)
        }));
    }
    let mut tunnels = Vec::with_capacity(TUNNELS);
    for handle in handles {
        tunnels.push(handle.await.map_err(io::Error::other)??);
    }
    let out = Command::new("ps")
        .arg("-o")
        .arg("rss=")
        .arg("-p")
        .arg(daemon_pid.to_string())
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "ps failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    let rss_kb: u64 = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    println!(
        "[PERF] concurrency open={} rss_kb={rss_kb}",
        tunnels.len()
    );
    drop(tunnels);
    Ok(())
}

/// Measures the HTTPS CONNECT hot path with no assertions about absolute speed, only
/// per-iteration correctness, so before/after optimizations are directly comparable.
async fn run_perf_connect(bin: &Path, base_dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let perf_dir = base_dir.join("perf");
    fs::create_dir_all(&perf_dir)?;

    let (origin_port, _sink_task) = start_perf_sink().await?;
    println!("[PERF] sink_port={origin_port}");

    let mut cmd = Command::new(bin);
    cmd.arg("daemon")
        .arg("--run-dir")
        .arg(&perf_dir)
        .arg("--config")
        .arg(perf_dir.join("config.json"))
        .arg("--status-port")
        .arg("0")
        .arg("--test-allow-loopback-dest")
        .arg("--test-resolve")
        .arg("perf.saetgil.test=127.0.0.1")
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    let mut daemon = cmd.spawn()?;
    let daemon_pid = daemon.id();
    let status_port = wait_for_status_port_file(&perf_dir.join("status.port")).await?;
    let st = wait_for_status(status_port).await?;
    let proxy_port = st.proxy_port;
    println!("[PERF] proxy_port={proxy_port} status_port={status_port} pid={daemon_pid}");

    let res: Result<(), Box<dyn std::error::Error>> = async {
        perf_connect_latency(proxy_port, origin_port).await?;
        perf_connect_throughput(proxy_port, origin_port).await?;
        perf_connect_concurrency(proxy_port, origin_port, daemon_pid).await?;

        let q = run_ctl(bin, &perf_dir, "quit")?;
        assert!(q.ok, "perf daemon quit failed: {q:?}");
        let _ = daemon.wait();
        Ok(())
    }
    .await;

    let _ = daemon.kill();
    let _ = daemon.wait();
    res
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // SAETGIL_BENCH_BIN points the bench at a staged build instead of the installed app.
    let bin = std::env::var_os("SAETGIL_BENCH_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/Applications/Saetgil.app/Contents/MacOS/saetgild"));
    if !bin.exists() {
        return Err(format!("missing {}; run scripts/build-app.sh first", bin.display()).into());
    }

    let base_dir = std::env::temp_dir().join(format!("saetgil-t1-bench-{}", std::process::id()));
    let run_dir = base_dir.join("main");
    fs::create_dir_all(&run_dir)?;
    let status_port: u16 = 43127;

    let (origin_port, origin_stats, _origin_task) = start_origin_server().await?;
    let (echo_port, _echo_task) = start_echo_server().await?;

    let t2_only = std::env::args().any(|a| a == "--t2");
    if t2_only {
        let t2_res = run_t2_suite(&bin, &base_dir, echo_port).await;
        let _ = fs::remove_dir_all(&base_dir);
        return t2_res;
    }

    let perf_connect_only = std::env::args().any(|a| a == "--perf-connect");
    if perf_connect_only {
        let perf_res = run_perf_connect(&bin, &base_dir).await;
        let _ = fs::remove_dir_all(&base_dir);
        return perf_res;
    }

    let t3_only = std::env::args().any(|a| a == "--t3");
    if t3_only {
        let t3_res = run_t3_suite(&bin, &base_dir, echo_port).await;
        let _ = fs::remove_dir_all(&base_dir);
        return t3_res;
    }

    let t4_only = std::env::args().any(|a| a == "--t4");
    if t4_only {
        let t4_res = run_t4_suite(&bin, &base_dir, origin_port, origin_stats, echo_port).await;
        let _ = fs::remove_dir_all(&base_dir);
        return t4_res;
    }

    let t5_only = std::env::args().any(|a| a == "--t5");
    if t5_only {
        let t5_res = run_t5_suite(&bin, &base_dir, origin_port, echo_port).await;
        let _ = fs::remove_dir_all(&base_dir);
        return t5_res;
    }

    let mut daemon = spawn_daemon(&bin, &run_dir, status_port, Some("bench.saetgil.test=127.0.0.1"))?;
    let st = wait_for_status(status_port).await?;

    let e2e_only = std::env::args().any(|a| a == "--e2e-only");
    let res: Result<(), Box<dyn std::error::Error>> = async {
        if !e2e_only {
            test_security_and_ipc(&bin, &run_dir, status_port).await?;
            test_fail_open_3split(&bin, &run_dir, status_port, echo_port).await?;
            test_crash_and_watchdog(&bin, &base_dir, status_port + 1, echo_port).await?;
            let st_perf = run_ctl(&bin, &run_dir, "status")?;
            run_perf_baseline(st_perf.proxy_port, origin_port).await?;
        }
        run_aside_e2e(&bin, &run_dir, status_port, origin_port, origin_stats).await?;

        let quit_res = run_ctl(&bin, &run_dir, "quit")?;
        assert!(quit_res.ok && !quit_res.enabled);
        let status = daemon.wait()?;
        assert!(status.success(), "clean quit must exit 0");
        println!("[PASS] Clean Quit via ui.sock exited 0 (KeepAlive SuccessfulExit=false safe)");
        Ok(())
    }
    .await;

    let _ = daemon.kill();
    let _ = daemon.wait();
    let _ = fs::remove_dir_all(&base_dir);
    let _ = st;

    res
}
