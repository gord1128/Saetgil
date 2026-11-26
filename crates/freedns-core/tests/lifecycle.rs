use serde_json::Value;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_freednsd");
const TIMEOUT: Duration = Duration::from_secs(8);
static SERIAL: Mutex<()> = Mutex::new(());

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let base = std::env::temp_dir();
        let dir = base.join(format!("fd{}", std::process::id()));
        // Socket paths must fit sockaddr_un on macOS.
        assert!(dir.join("run/ui.sock").as_os_str().len() < 104);
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn run_dir(&self) -> PathBuf {
        self.0.join("run")
    }
    fn ctl(&self, cmd: &str) -> Value {
        self.ctl_args(&[cmd])
    }
    fn ctl_args(&self, args: &[&str]) -> Value {
        let out = Command::new(BIN)
            .arg("ctl")
            .args(args)
            .arg("--run-dir")
            .arg(self.run_dir())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "ctl {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn daemon(&self, extra: &[&str]) -> Process {
        let mut p = Process(
            Command::new(BIN)
                .arg("daemon")
                .arg("--run-dir")
                .arg(self.run_dir())
                .arg("--config")
                .arg(self.0.join("config.json"))
                .args(["--status-port", "0"])
                .args(extra)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut stdout = BufReader::new(p.0.stdout.take().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            if stdout.read_line(&mut line).is_ok() {
                let _ = tx.send(line);
            }
        });
        let line = rx.recv_timeout(TIMEOUT).expect("daemon readiness deadline");
        assert!(line.starts_with("freednsd ready:"), "{line:?}");
        p
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Process(Child);
impl Process {
    fn wait_success(&mut self) {
        let start = Instant::now();
        loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                assert!(status.success());
                return;
            }
            assert!(start.elapsed() < TIMEOUT, "process did not exit");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn restart_restores_user_toggle_not_transient_shutdown() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let home = Scratch::new();
    let mut d = home.daemon(&[]);
    assert_eq!(home.ctl("status")["enabled"], true);
    assert_eq!(home.ctl("disable")["enabled"], false);
    let saved = home.ctl_args(&[
        "--json",
        r#"{"cmd":"set_config","config":{"onboarding_done":true}}"#,
    ]);
    assert_eq!(saved["config"]["onboarding_done"], true);
    assert_eq!(saved["config"]["enabled_on_startup"], false);
    home.ctl("quit");
    d.wait_success();
    let mut d = home.daemon(&[]);
    assert_eq!(
        home.ctl("status")["enabled"],
        false,
        "restart ignored explicit disable"
    );
    assert_eq!(home.ctl("enable")["enabled"], true);
    home.ctl("quit");
    d.wait_success();
    let mut d = home.daemon(&["--start-disabled"]);
    assert_eq!(home.ctl("status")["enabled"], false);
    home.ctl("quit");
    d.wait_success();
    let _d = home.daemon(&[]);
    assert_eq!(
        home.ctl("status")["enabled"],
        true,
        "transient shutdown/override changed the preference"
    );
}

#[test]
fn native_host_reports_daemon_loss_and_reconnects() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let home = Scratch::new();
    let mut d = home.daemon(&[]);
    let mut nm = Process(
        Command::new(BIN)
            .arg("nm")
            .arg("--run-dir")
            .arg(home.run_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut stream = nm.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut size = [0; 4];
        while stream.read_exact(&mut size).is_ok() {
            let mut bytes = vec![0; u32::from_le_bytes(size) as usize];
            if stream.read_exact(&mut bytes).is_err() {
                break;
            }
            if tx
                .send(serde_json::from_slice::<Value>(&bytes).unwrap())
                .is_err()
            {
                break;
            }
        }
    });
    let event = || rx.recv_timeout(TIMEOUT).expect("native message deadline");
    assert_eq!(event()["enabled"], true);
    d.0.kill().unwrap();
    d.0.wait().unwrap();
    assert_eq!(event()["event"], "offline");
    let _d = home.daemon(&[]);
    let state = event();
    assert_eq!(state["event"], "state");
    assert_eq!(state["enabled"], true);
}
