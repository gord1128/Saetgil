use crate::proxy::ProxyState;
use serde::Serialize;
use std::io;
use std::sync::{Arc, RwLock};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::watch;

pub const DEFAULT_STATUS_PORTS: [u16; 3] = [43127, 43128, 43129];

#[derive(Serialize)]
struct StatusBody<'a> {
    proxy_port: u16,
    enabled: bool,
    generation: u64,
    bypass_suffixes: &'a [String],
}

pub async fn bind_status_listener(preferred: Option<u16>) -> io::Result<(TcpListener, u16)> {
    if let Some(port) = preferred {
        let listener = TcpListener::bind(("127.0.0.1", port)).await?;
        return Ok((listener, port));
    }
    let mut last_err = None;
    for port in DEFAULT_STATUS_PORTS {
        match TcpListener::bind(("127.0.0.1", port)).await {
            Ok(l) => return Ok((l, port)),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::new(io::ErrorKind::AddrInUse, "status ports busy")))
}

pub fn spawn_status_server(
    listener: TcpListener,
    bound_port: u16,
    state_rx: watch::Receiver<ProxyState>,
    split_suffixes: Arc<RwLock<Vec<String>>>,
) -> tokio::task::JoinHandle<()> {
    let expected_host = format!("127.0.0.1:{bound_port}");
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let st = *state_rx.borrow();
            let expected_host = expected_host.clone();
            let suffixes = split_suffixes.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let Ok(n) = stream.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                let mut lines = req.split("\r\n");
                let req_line = lines.next().unwrap_or("");
                let mut parts = req_line.split_whitespace();
                let method = parts.next().unwrap_or("");
                let path = parts.next().unwrap_or("");

                if method != "GET" || path != "/status" {
                    let _ = write_resp(
                        &mut stream,
                        "404 Not Found",
                        "application/json",
                        b"{\"error\":\"not found\"}",
                    )
                    .await;
                    return;
                }

                let mut host_ok = false;
                let mut origin_ok = true;
                let mut fetch_site_ok = true;

                for line in lines {
                    if line.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':') {
                        let key = k.trim().to_ascii_lowercase();
                        let val = v.trim();
                        match key.as_str() {
                            "host" => host_ok = val == expected_host,
                            "origin" => {
                                origin_ok =
                                    val.starts_with("chrome-extension://") && !val.contains(' ');
                            }
                            "sec-fetch-site" => {
                                fetch_site_ok = val.eq_ignore_ascii_case("none");
                            }
                            _ => {}
                        }
                    }
                }

                if !host_ok || !origin_ok || !fetch_site_ok {
                    let _ = write_resp(
                        &mut stream,
                        "403 Forbidden",
                        "application/json",
                        b"{\"error\":\"forbidden\"}",
                    )
                    .await;
                    return;
                }

                let bypass_list = suffixes.read().unwrap().clone();
                let payload = StatusBody {
                    proxy_port: if st.enabled { st.proxy_port } else { 0 },
                    enabled: st.enabled,
                    generation: st.generation,
                    bypass_suffixes: &bypass_list,
                };
                if let Ok(json) = serde_json::to_vec(&payload) {
                    let _ = write_resp(&mut stream, "200 OK", "application/json", &json).await;
                }
            });
        }
    })
}

async fn write_resp(
    stream: &mut tokio::net::TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await
}
