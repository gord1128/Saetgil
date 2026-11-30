use crate::config::ParsedExternalProxy;
use crate::doh::DohClient;
use crate::guard::is_disallowed_public_dest_ip;
use crate::metrics::SessionMetrics;
use crate::proxy::connect_happy_eyeballs_addrs;
use base64::Engine;
use std::io;
use std::net::{IpAddr, SocketAddr};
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

pub enum ExitStream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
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
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            ExitStream::Plain(s) => Pin::new(s).poll_flush(cx),
            ExitStream::Tls(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            ExitStream::Plain(s) => Pin::new(s).poll_shutdown(cx),
            ExitStream::Tls(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

fn tls_connector() -> &'static TlsConnector {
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

    let sys_addrs: Vec<SocketAddr> = match lookup_host((proxy.host.as_str(), proxy.port)).await {
        Ok(addrs) => addrs.collect(),
        Err(err) => {
            if proxy.is_tailnet {
                metrics.exit_unreachable.fetch_add(1, Ordering::Relaxed);
                return Err(err.to_string());
            }
            Vec::new()
        }
    };

    if proxy.is_tailnet {
        return Ok(sys_addrs);
    }

    let usable: Vec<SocketAddr> = sys_addrs
        .into_iter()
        .filter(|a| (allow_test_loopback && a.ip().is_loopback()) || !is_disallowed_public_dest_ip(a.ip()))
        .collect();
    if !usable.is_empty() {
        return Ok(usable);
    }

    let doh_ips = doh.lookup_public_ips(&proxy.host).await?;
    let addrs: Vec<SocketAddr> = doh_ips
        .into_iter()
        .map(|ip| SocketAddr::new(ip, proxy.port))
        .collect();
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

/// Opens a Stage-2 external exit tunnel using an IP-literal CONNECT (preventing proxy-side SSRF).
pub async fn open_exit_tunnel(
    target_ip: IpAddr,
    target_port: u16,
    proxy: &ParsedExternalProxy,
    metrics: &SessionMetrics,
    doh: &DohClient,
    allow_test_loopback: bool,
) -> Result<ExitStream, String> {
    if !allow_test_loopback && is_disallowed_public_dest_ip(target_ip) {
        return Err("blocked private or Tailnet destination IP before external exit".into());
    }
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
    let status_line = head.lines().next().unwrap_or("");
    if !(status_line.starts_with("HTTP/1.1 200") || status_line.starts_with("HTTP/1.0 200")) {
        return Err(format!("external proxy rejected CONNECT: {status_line}"));
    }

    Ok(stream)
}

pub async fn test_external_proxy(
    proxy: &ParsedExternalProxy,
    metrics: &SessionMetrics,
    doh: &DohClient,
    allow_test_loopback: bool,
) -> Result<String, String> {
    let started = Instant::now();
    let _stream = connect_exit_transport(proxy, metrics, doh, allow_test_loopback).await?;
    reset_circuit_breaker();
    let ms = started.elapsed().as_millis();
    Ok(format!("연결 성공 ({ms}ms)"))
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

        let proxy = ParsedExternalProxy {
            use_tls: false,
            host: "127.0.0.1".into(),
            port,
            is_tailnet: false,
            username: "u".into(),
            password: "p".into(),
        };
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

    #[tokio::test]
    async fn test_exit_circuit_breaker_opens_and_resets() {
        let _guard = TEST_SERIAL.lock().await;
        reset_circuit_breaker();

        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_port = closed.local_addr().unwrap().port();
        drop(closed);

        let proxy = ParsedExternalProxy {
            use_tls: false,
            host: "127.0.0.1".into(),
            port: dead_port,
            is_tailnet: false,
            username: String::new(),
            password: String::new(),
        };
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
