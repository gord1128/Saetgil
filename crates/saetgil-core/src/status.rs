use crate::proxy::ProxyState;
use serde::Serialize;
use std::io;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{watch, Semaphore};

pub const DEFAULT_STATUS_PORTS: [u16; 3] = [43127, 43128, 43129];
pub const PINNED_EXTENSION_ORIGIN: &str = "chrome-extension://ifilhpkeceknadgajjlnfppdbjpjpdmh";
pub const PROTOCOL_VERSION: u32 = 1;

extern "C" {
    fn CC_SHA256(data: *const libc::c_void, len: u32, md: *mut u8) -> *mut u8;
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut digest = [0u8; 32];
    unsafe {
        CC_SHA256(
            data.as_ptr() as *const libc::c_void,
            data.len() as u32,
            digest.as_mut_ptr(),
        );
    }
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[derive(Serialize)]
struct StatusBody<'a> {
    protocol_version: u32,
    proxy_port: u16,
    enabled: bool,
    generation: u64,
    boot_id: &'a str,
    bypass_suffixes: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    auth_proof: Option<String>,
}

pub async fn bind_status_listener(preferred: Option<u16>) -> io::Result<(TcpListener, u16)> {
    if let Some(port) = preferred {
        let listener = TcpListener::bind(("127.0.0.1", port)).await?;
        let actual = listener.local_addr()?.port();
        return Ok((listener, actual));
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
    boot_id: String,
    status_secret: String,
    state_rx: watch::Receiver<ProxyState>,
    split_suffixes: Arc<RwLock<Vec<String>>>,
) -> tokio::task::JoinHandle<()> {
    let expected_host = format!("127.0.0.1:{bound_port}");
    let sem = Arc::new(Semaphore::new(32));
    tokio::spawn(async move {
        loop {
            // Accept errors are transient (EMFILE under load); dying here would leave the
            // extension without its fallback channel while the daemon looked healthy.
            let Ok((mut stream, _)) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            let Ok(permit) = sem.clone().try_acquire_owned() else {
                drop(stream);
                continue;
            };
            let st = *state_rx.borrow();
            let expected_host = expected_host.clone();
            let suffixes = split_suffixes.clone();
            let boot_id = boot_id.clone();
            let status_secret = status_secret.clone();
            tokio::spawn(async move {
                let _permit = permit;
                let mut buf = Vec::with_capacity(1024);
                let mut tmp = [0u8; 1024];
                // Real clients send the whole request at once; a short deadline limits how long
                // an idle local connection can hold one of the 32 slots.
                let deadline = Instant::now() + Duration::from_millis(500);
                loop {
                    let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                        return;
                    };
                    let Ok(Ok(n)) = tokio::time::timeout(rem, stream.read(&mut tmp)).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                    if buf.len() >= 4096 {
                        return;
                    }
                }
                let req = String::from_utf8_lossy(&buf);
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
                let mut challenge: Option<String> = None;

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
                                origin_ok = val == PINNED_EXTENSION_ORIGIN;
                            }
                            "sec-fetch-site" => {
                                fetch_site_ok = val.eq_ignore_ascii_case("none");
                            }
                            // Keep x-freedns-challenge temporarily so an un-reloaded pre-1.0 extension keeps authenticating.
                            "x-saetgil-challenge" | "x-freedns-challenge" if !val.is_empty() && val.len() <= 128 => {
                                challenge = Some(val.to_string());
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

                let auth_proof = challenge.map(|ch| {
                    sha256_hex(format!("{status_secret}:{ch}").as_bytes())
                });
                let bypass_list = suffixes.read().unwrap().clone();
                let payload = StatusBody {
                    protocol_version: PROTOCOL_VERSION,
                    proxy_port: if st.enabled { st.proxy_port } else { 0 },
                    enabled: st.enabled,
                    generation: st.generation,
                    boot_id: &boot_id,
                    bypass_suffixes: &bypass_list,
                    auth_proof,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::ProxyState;
    use tokio::net::TcpStream;

    #[test]
    fn test_sha256_hex_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[tokio::test]
    async fn test_status_server_origin_pinning_and_challenge_proof() {
        let (listener, port) = bind_status_listener(Some(0)).await.unwrap();
        let (_tx, rx) = watch::channel(ProxyState {
            enabled: true,
            proxy_port: 55555,
            generation: 1,
            config_revision: 0,
        });
        let suffixes = Arc::new(RwLock::new(vec!["corp.internal".into()]));
        let handle = spawn_status_server(
            listener,
            port,
            "boot-123".into(),
            "secret-xyz".into(),
            rx,
            suffixes,
        );

        let mut evil = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let req_evil = format!(
            "GET /status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\nSec-Fetch-Site: none\r\nConnection: close\r\n\r\n"
        );
        evil.write_all(req_evil.as_bytes()).await.unwrap();
        let mut resp_evil = String::new();
        evil.read_to_string(&mut resp_evil).await.unwrap();
        assert!(resp_evil.starts_with("HTTP/1.1 403"));

        let mut good = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let req_good = format!(
            "GET /status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {PINNED_EXTENSION_ORIGIN}\r\nSec-Fetch-Site: none\r\nX-Saetgil-Challenge: nonce-99\r\nConnection: close\r\n\r\n"
        );
        good.write_all(req_good.as_bytes()).await.unwrap();
        let mut resp_good = String::new();
        good.read_to_string(&mut resp_good).await.unwrap();
        assert!(resp_good.starts_with("HTTP/1.1 200"));
        let (_, body) = resp_good.split_once("\r\n\r\n").unwrap();
        let parsed: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(parsed["boot_id"], "boot-123");
        assert_eq!(parsed["auth_proof"], sha256_hex(b"secret-xyz:nonce-99"));

        handle.abort();
    }
}
