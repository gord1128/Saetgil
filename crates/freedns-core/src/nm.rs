use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

#[derive(Debug, Deserialize)]
struct NmIncoming {
    #[serde(default)]
    id: Option<serde_json::Value>,
    cmd: String,
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    ttl_secs: Option<u64>,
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

pub fn should_run_as_nm_host(args: &[String]) -> bool {
    if let Some(arg0) = std::env::args().next() {
        if Path::new(&arg0)
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.ends_with("freedns-nm"))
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
    let sub_task = tokio::spawn(async move {
        let mut reported_offline = false;
        loop {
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
            let fwd = serde_json::json!({
                "cmd": req.cmd,
                "host": req.host,
                "ttl_secs": req.ttl_secs,
            });

            let reply = handle.block_on(forward_to_nm_sock(&rpc_sock, &fwd.to_string()));
            let write_res = match reply {
                Ok(resp_bytes) => {
                    let out_bytes = if let Some(id) = req_id {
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
                    write_framed_locked(&rpc_out, &out_bytes)
                }
                Err(e) => {
                    let msg = if e.kind() == io::ErrorKind::TimedOut {
                        "daemon timeout"
                    } else {
                        "daemon offline"
                    };
                    let err = serde_json::to_vec(&NmReply {
                        id: req_id,
                        ok: false,
                        enabled: false,
                        error: Some(msg),
                    })?;
                    write_framed_locked(&rpc_out, &err)
                }
            };
            if let Err(e) = write_res {
                if e.kind() == io::ErrorKind::BrokenPipe {
                    return Ok(());
                }
                return Err(e);
            }
        }
        Ok(())
    })
    .await
    .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;

    sub_task.abort();
    res
}

async fn forward_to_nm_sock(sock_path: &Path, line: &str) -> io::Result<Vec<u8>> {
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
    tokio::time::timeout(Duration::from_secs(3), fut)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "daemon timeout"))?
}
