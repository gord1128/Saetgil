use crate::ipc::send_ctl_command;
use std::ffi::CStr;
use std::fs;
use std::path::Path;
use std::time::Duration;

extern "C" {
    fn proc_pidpath(pid: libc::c_int, buffer: *mut libc::c_void, buffersize: u32) -> libc::c_int;
}

fn is_saetgild_process(pid: i32) -> bool {
    let mut buf = [0u8; 4096];
    let len = unsafe { proc_pidpath(pid, buf.as_mut_ptr() as *mut libc::c_void, buf.len() as u32) };
    if len <= 0 {
        return false;
    }
    let slice = &buf[..(len as usize).min(buf.len() - 1)];
    if let Ok(path_str) = std::str::from_utf8(slice) {
        return Path::new(path_str)
            .file_name()
            .and_then(|s| s.to_str())
            == Some("saetgild");
    }
    let cstr = unsafe { CStr::from_ptr(buf.as_ptr() as *const libc::c_char) };
    Path::new(&cstr.to_string_lossy().into_owned())
        .file_name()
        .and_then(|s| s.to_str())
        == Some("saetgild")
}

pub async fn run_watchdog(
    run_dir: &Path,
    interval_ms: u64,
    timeout_ms: u64,
    max_failures: u32,
    kickstart_label: Option<&str>,
) -> std::io::Result<()> {
    let pid_file = run_dir.join("daemon.pid");
    // The owner-only ui.sock, not the loopback /status port: any local user can hold the status
    // server's connection slots, and a starved probe would get a healthy daemon SIGKILLed.
    let ui_sock = run_dir.join("ui.sock");
    let mut consecutive_failures: u32 = 0;
    let mut last_pid: Option<i32> = None;

    loop {
        // Timed around the sleep alone, so a slow probe never looks like a system sleep.
        let before_sleep = std::time::SystemTime::now();
        tokio::time::sleep(Duration::from_millis(interval_ms)).await;
        // The monotonic clock stops while the Mac sleeps, the wall clock does not. A tick that
        // took far longer in wall time means we just woke: give the daemon a fresh start
        // instead of killing it for probes it could not answer while everything was asleep.
        let wall_gap = std::time::SystemTime::now()
            .duration_since(before_sleep)
            .unwrap_or_default();
        if woke_from_sleep(wall_gap, interval_ms) {
            consecutive_failures = 0;
            continue;
        }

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
        let alive = unsafe { libc::kill(pid, 0) } == 0 && is_saetgild_process(pid);
        if !alive {
            consecutive_failures = 0;
            last_pid = None;
            continue;
        }
        if last_pid != Some(pid) {
            consecutive_failures = 0;
            last_pid = Some(pid);
        }

        if probe_daemon(&ui_sock, Duration::from_millis(timeout_ms)).await {
            consecutive_failures = 0;
        } else {
            consecutive_failures += 1;
            if consecutive_failures >= max_failures {
                if is_saetgild_process(pid) {
                    eprintln!(
                        "[watchdog] daemon pid={pid} missed {consecutive_failures} probes; sending SIGKILL"
                    );
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                    if let Some(label) = kickstart_label {
                        kickstart_launchd_job(label).await;
                    }
                }
                consecutive_failures = 0;
                last_pid = None;
            }
        }
    }
}

/// The killed daemon may not be the launchd-managed one (an app-spawned daemon made the
/// launchd instance exit 0 on the lock), in which case launchd would never restart it.
/// `kickstart` without `-k` is a no-op for a job that is already running or restarting.
async fn kickstart_launchd_job(label: &str) {
    let target = format!("gui/{}/{label}", unsafe { libc::getuid() });
    let res = tokio::task::spawn_blocking(move || {
        std::process::Command::new("/bin/launchctl")
            .args(["kickstart", &target])
            .status()
    })
    .await;
    if !matches!(res, Ok(Ok(status)) if status.success()) {
        eprintln!("[watchdog] launchctl kickstart {label} failed: {res:?}");
    }
}

fn woke_from_sleep(wall_gap: Duration, interval_ms: u64) -> bool {
    wall_gap > Duration::from_millis(interval_ms.saturating_mul(3).max(5_000))
}

async fn probe_daemon(ui_sock: &Path, timeout: Duration) -> bool {
    match tokio::time::timeout(timeout, send_ctl_command(ui_sock, "status")).await {
        Ok(Ok(resp)) => resp.ok,
        // Closed without a reply line: peer verification turned us away (a watchdog still on an
        // older binary), which a hung daemon could not have done. Not a reason to kill it.
        Ok(Err(err)) => err.kind() == std::io::ErrorKind::InvalidData,
        Err(_) => false,
    }
}

#[cfg(test)]
mod sleep_tests {
    use super::*;

    #[test]
    fn only_a_long_wall_clock_gap_counts_as_sleep() {
        assert!(!woke_from_sleep(Duration::from_millis(2_100), 2_000));
        assert!(!woke_from_sleep(Duration::from_millis(4_900), 2_000));
        assert!(woke_from_sleep(Duration::from_secs(60), 2_000));
        assert!(woke_from_sleep(Duration::from_secs(31), 10_000));
    }
}
