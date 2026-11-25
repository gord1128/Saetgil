use std::fs;
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub async fn run_watchdog(
    run_dir: &Path,
    interval_ms: u64,
    timeout_ms: u64,
    max_failures: u32,
) -> std::io::Result<()> {
    let pid_file = run_dir.join("daemon.pid");
    let port_file = run_dir.join("status.port");
    let mut consecutive_failures: u32 = 0;
    let mut last_pid: Option<i32> = None;

    loop {
        tokio::time::sleep(Duration::from_millis(interval_ms)).await;

        let Ok(pid_raw) = fs::read_to_string(&pid_file) else {
            consecutive_failures = 0;
            last_pid = None;
            continue;
        };
        let Ok(pid) = pid_raw.trim().parse::<i32>() else {
            continue;
        };
        if pid <= 0 {
            continue;
        }
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        if !alive {
            consecutive_failures = 0;
            last_pid = None;
            continue;
        }
        if last_pid != Some(pid) {
            consecutive_failures = 0;
            last_pid = Some(pid);
        }

        let Ok(port_raw) = fs::read_to_string(&port_file) else {
            continue;
        };
        let Ok(port) = port_raw.trim().parse::<u16>() else {
            continue;
        };

        if probe_status(port, Duration::from_millis(timeout_ms)).await {
            consecutive_failures = 0;
        } else {
            consecutive_failures += 1;
            if consecutive_failures >= max_failures {
                eprintln!(
                    "[watchdog] daemon pid={pid} missed {consecutive_failures} probes; sending SIGKILL"
                );
                unsafe { libc::kill(pid, libc::SIGKILL) };
                consecutive_failures = 0;
                last_pid = None;
            }
        }
    }
}

async fn probe_status(port: u16, timeout: Duration) -> bool {
    let fut = async move {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
        let req = format!(
            "GET /status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).await.ok()?;
        let mut buf = [0u8; 512];
        let n = stream.read(&mut buf).await.ok()?;
        if n == 0 {
            return None;
        }
        let head = std::str::from_utf8(&buf[..n]).ok()?;
        Some(head.starts_with("HTTP/1.1 200"))
    };
    matches!(tokio::time::timeout(timeout, fut).await, Ok(Some(true)))
}
