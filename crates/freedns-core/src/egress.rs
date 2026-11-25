use crate::config::ParsedExternalProxy;
use crate::guard::is_disallowed_public_dest_ip;
use crate::metrics::SessionMetrics;
use crate::proxy::connect_happy_eyeballs_addrs;
use base64::Engine;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{lookup_host, TcpStream};
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;

pub enum ExitStream {
    Plain(TcpStream),
    Tls(TlsStream<TcpStream>),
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

fn build_tls_connector() -> TlsConnector {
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
}

async fn connect_exit_transport(
    proxy: &ParsedExternalProxy,
    metrics: &SessionMetrics,
) -> Result<ExitStream, String> {
    if metrics.exit_node_active.load(Ordering::Relaxed) && !proxy.is_tailnet {
        metrics
            .exit_node_active_events
            .fetch_add(1, Ordering::Relaxed);
        return Err("double tunneling blocked while Tailscale Exit Node is active".into());
    }

    let addrs: Vec<SocketAddr> = match proxy.host.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, proxy.port)],
        Err(_) => lookup_host((proxy.host.as_str(), proxy.port))
            .await
            .map_err(|e| {
                if proxy.is_tailnet {
                    metrics.exit_unreachable.fetch_add(1, Ordering::Relaxed);
                }
                e.to_string()
            })?
            .collect(),
    };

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
    let connector = build_tls_connector();
    let tls = tokio::time::timeout(Duration::from_secs(8), connector.connect(server_name, tcp))
        .await
        .map_err(|_| "external proxy TLS handshake timeout".to_string())?
        .map_err(|e| format!("external proxy TLS error: {e}"))?;
    Ok(ExitStream::Tls(tls))
}

/// Opens a Stage-2 external exit tunnel using an IP-literal CONNECT (preventing proxy-side SSRF).
pub async fn open_exit_tunnel(
    target_ip: IpAddr,
    target_port: u16,
    proxy: &ParsedExternalProxy,
    metrics: &SessionMetrics,
    allow_test_loopback: bool,
) -> Result<ExitStream, String> {
    if !allow_test_loopback && is_disallowed_public_dest_ip(target_ip) {
        return Err("blocked private or Tailnet destination IP before external exit".into());
    }

    let mut stream = connect_exit_transport(proxy, metrics).await?;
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
    let mut byte = [0u8; 1];
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if Instant::now() >= deadline {
            return Err("external proxy CONNECT response timeout".into());
        }
        let n = tokio::time::timeout(Duration::from_secs(8), stream.read(&mut byte))
            .await
            .map_err(|_| "external proxy CONNECT read timeout".to_string())?
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("external proxy closed before CONNECT response".into());
        }
        resp_buf.push(byte[0]);
        if resp_buf.ends_with(b"\r\n\r\n") {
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
) -> Result<String, String> {
    let started = Instant::now();
    let _stream = connect_exit_transport(proxy, metrics).await?;
    let ms = started.elapsed().as_millis();
    Ok(format!("연결 성공 ({ms}ms)"))
}
