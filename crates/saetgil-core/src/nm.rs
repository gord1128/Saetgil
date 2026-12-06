use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

/// Most requests are answered by the daemon at once.
const RPC_TIMEOUT: Duration = Duration::from_secs(3);
/// `exit_blocked` waits up to 15 s in the daemon for the next VPN Gate server.
const EXIT_BLOCKED_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Deserialize)]
struct NmIncoming {
    #[serde(default)]
    id: Option<serde_json::Value>,
    cmd: String,
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    ttl_secs: Option<u64>,
    #[serde(default)]
    ext_version: Option<String>,
    #[serde(default)]
    target: Option<String>,
}

#[derive(Debug, Serialize)]
struct NmReply<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<serde_json::Value>,
    ok: bool,
    enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<&'a str>,
}

fn read_framed_message(stdin: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut len_buf = [0u8; 4];
    match stdin.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > 1024 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid NM message length",
        ));
    }
    let mut payload = vec![0u8; len];
    stdin.read_exact(&mut payload)?;
    Ok(Some(payload))
}

fn write_framed_locked(stdout: &Arc<Mutex<io::Stdout>>, payload: &[u8]) -> io::Result<()> {
    let mut out = stdout.lock().unwrap();
    let len = (payload.len() as u32).to_le_bytes();
    out.write_all(&len)?;
    out.write_all(payload)?;
    out.flush()
}

/// URL the menu bar app registers for an extension-requested app target.
pub fn open_app_url(target: Option<&str>) -> Option<&'static str> {
    match target {
        Some("main") => Some("saetgil://main"),
        Some("settings") => Some("saetgil://settings"),
        Some("connection") => Some("saetgil://settings/connection"),
        _ => None,
    }
}

pub fn should_run_as_nm_host(args: &[String]) -> bool {
    if let Some(arg0) = std::env::args().next() {
        if Path::new(&arg0)
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.ends_with("saetgil-nm"))
        {
            return true;
        }
    }
    if let Some(first) = args.first() {
        if first == "nm" || first.starts_with("chrome-extension://") {
            return true;
        }
    }
    false
}

pub async fn run_nm_host(run_dir: &Path) -> io::Result<()> {
    let sock_path = run_dir.join("nm.sock");
    let stdout = Arc::new(Mutex::new(io::stdout()));

    // Background real-time state push subscriber over nm.sock
    let sub_sock = sock_path.clone();
    let sub_out = stdout.clone();
    let started_exe = exe_identity();
    let sub_task = tokio::spawn(async move {
        let mut reported_offline = false;
        loop {
            exit_if_replaced(started_exe);
            if let Ok(mut stream) = UnixStream::connect(&sub_sock).await {
                if stream.write_all(b"{\"cmd\":\"subscribe\"}\n").await.is_ok()
                    && stream.flush().await.is_ok()
                {
                    let mut reader = BufReader::new(stream);
                    let mut line = String::new();
                    while let Ok(n) = reader.read_line(&mut line).await {
                        if n == 0 {
                            break;
                        }
                        let trimmed = line.trim();
                        if !trimmed.is_empty() {
                            if write_framed_locked(&sub_out, trimmed.as_bytes()).is_err() {
                                return;
                            }
                            reported_offline = false;
                        }
                        line.clear();
                    }
                }
            }
            if !reported_offline {
                if write_framed_locked(&sub_out, b"{\"event\":\"offline\"}").is_err() {
                    return;
                }
                reported_offline = true;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });

    let handle = tokio::runtime::Handle::current();
    let rpc_sock = sock_path.clone();
    let rpc_out = stdout.clone();
    let res = tokio::task::spawn_blocking(move || -> io::Result<()> {
        let mut stdin = io::stdin().lock();
        while let Some(raw) = read_framed_message(&mut stdin)? {
            let Ok(req) = serde_json::from_slice::<NmIncoming>(&raw) else {
                let err = serde_json::to_vec(&NmReply {
                    id: None,
                    ok: false,
                    enabled: false,
                    error: Some("invalid json"),
                })?;
                write_framed_locked(&rpc_out, &err)?;
                continue;
            };

            let req_id = req.id;
            if req.cmd == "open_app" {
                let out = match open_app_url(req.target.as_deref()) {
                    Some(url) => {
                        let opened = std::process::Command::new("/usr/bin/open")
                            .arg(url)
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status()
                            .is_ok_and(|s| s.success());
                        NmReply {
                            id: req_id,
                            ok: opened,
                            enabled: false,
                            error: if opened { None } else { Some("open failed") },
                        }
                    }
                    None => NmReply {
                        id: req_id,
                        ok: false,
                        enabled: false,
                        error: Some("unknown target"),
                    },
                };
                let write_res = serde_json::to_vec(&out)
                    .map_err(io::Error::other)
                    .and_then(|bytes| write_framed_locked(&rpc_out, &bytes));
                if let Err(e) = write_res {
                    if e.kind() == io::ErrorKind::BrokenPipe {
                        return Ok(());
                    }
                    return Err(e);
                }
                continue;
            }
            let fwd = serde_json::json!({
                "cmd": req.cmd,
                "host": req.host,
                "ttl_secs": req.ttl_secs,
                "ext_version": req.ext_version,
            });

            exit_if_replaced(started_exe);
            if req.cmd == "exit_blocked" {
                // A server switch takes seconds: answer it off this loop so the extension's
                // other requests keep flowing in order meanwhile.
                let (sock, out, line) = (rpc_sock.clone(), rpc_out.clone(), fwd.to_string());
                handle.spawn(async move {
                    let reply = forward_to_nm_sock(&sock, &line, EXIT_BLOCKED_TIMEOUT).await;
                    let _ = write_reply(&out, req_id, reply);
                });
                continue;
            }
            let reply = handle.block_on(forward_to_nm_sock(&rpc_sock, &fwd.to_string(), RPC_TIMEOUT));
            if let Err(e) = write_reply(&rpc_out, req_id, reply) {
                if e.kind() == io::ErrorKind::BrokenPipe {
                    return Ok(());
                }
                return Err(e);
            }
        }
        Ok(())
    })
    .await
    .map_err(io::Error::other)?;

    sub_task.abort();
    res
}

/// Relays the daemon's answer (or why there is none) to the extension, tagged with `id`.
fn write_reply(
    out: &Arc<Mutex<io::Stdout>>,
    id: Option<serde_json::Value>,
    reply: io::Result<Vec<u8>>,
) -> io::Result<()> {
    match reply {
        Ok(resp_bytes) => {
            let out_bytes = if let Some(id) = id {
                match serde_json::from_slice::<serde_json::Value>(&resp_bytes) {
                    Ok(serde_json::Value::Object(mut obj)) => {
                        obj.insert("id".to_string(), id);
                        serde_json::to_vec(&obj).unwrap_or(resp_bytes)
                    }
                    _ => resp_bytes,
                }
            } else {
                resp_bytes
            };
            write_framed_locked(out, &out_bytes)
        }
        Err(e) => {
            let msg = if e.kind() == io::ErrorKind::TimedOut {
                "daemon timeout"
            } else {
                "daemon offline"
            };
            let err = serde_json::to_vec(&NmReply {
                id,
                ok: false,
                enabled: false,
                error: Some(msg),
            })?;
            write_framed_locked(out, &err)
        }
    }
}

type ExeIdentity = (u64, u64, u64, i64, i64);

/// Identity of the executable file on disk; an app update replaces the file (new inode)
/// and re-signing rewrites it (new size/mtime), so any change means the binary was swapped.
fn exe_identity() -> Option<ExeIdentity> {
    let meta = std::fs::metadata(std::env::current_exe().ok()?).ok()?;
    Some((meta.dev(), meta.ino(), meta.size(), meta.mtime(), meta.mtime_nsec()))
}

/// An app update swaps the binary while the daemon is down, and the new daemon refuses this
/// host (its running code no longer matches the file on disk). Exiting before any connection
/// to the daemon lets the extension's reconnect spawn the new binary without the daemon ever
/// seeing, and logging, the stale host. A binary that is merely missing (mid-install) keeps
/// the host alive until the new one lands.
fn exit_if_replaced(started: Option<ExeIdentity>) {
    let replaced = match (started, exe_identity()) {
        (Some(old), Some(now)) => old != now,
        (None, Some(_)) => true, // the file was swapped before we could record it
        (_, None) => false,
    };
    if replaced {
        std::process::exit(0);
    }
}

async fn forward_to_nm_sock(sock_path: &Path, line: &str, timeout: Duration) -> io::Result<Vec<u8>> {
    let fut = async move {
        let mut stream = UnixStream::connect(sock_path).await?;
        stream.write_all(line.as_bytes()).await?;
        stream.write_all(b"\n").await?;
        stream.flush().await?;

        let mut reader = BufReader::new(stream);
        let mut reply = String::new();
        let n = reader.read_line(&mut reply).await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "nm.sock closed",
            ));
        }
        Ok(reply.trim().as_bytes().to_vec())
    };
    tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "daemon timeout"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_app_url_maps_known_targets() {
        assert_eq!(open_app_url(Some("main")), Some("saetgil://main"));
        assert_eq!(open_app_url(Some("settings")), Some("saetgil://settings"));
        assert_eq!(open_app_url(Some("connection")), Some("saetgil://settings/connection"));
    }

    #[test]
    fn open_app_url_rejects_unknown_targets() {
        assert_eq!(open_app_url(None), None);
        assert_eq!(open_app_url(Some("")), None);
        assert_eq!(open_app_url(Some("quit")), None);
        assert_eq!(open_app_url(Some("main; rm")), None);
    }
}
