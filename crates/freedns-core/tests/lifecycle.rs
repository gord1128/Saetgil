use serde_json::Value;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_freednsd");
const TIMEOUT: Duration = Duration::from_secs(8);
static SERIAL: Mutex<()> = Mutex::new(());
static SCRATCH_SEQ: AtomicU64 = AtomicU64::new(0);

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let base = std::env::temp_dir();
        let seq = SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("fd{}-{seq}", std::process::id()));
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

#[test]
fn native_host_exits_after_its_binary_is_replaced() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let home = Scratch::new();
    let mut d = home.daemon(&[]);
    // A private copy stands in for the installed binary that an app update swaps out.
    let exe = home.0.join("freednsd-copy");
    fs::copy(BIN, &exe).unwrap();
    let mut nm = Process(
        Command::new(&exe)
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
            if tx.send(serde_json::from_slice::<Value>(&bytes).unwrap()).is_err() {
                break;
            }
        }
    });
    let first = rx.recv_timeout(TIMEOUT).expect("native message deadline");
    assert_eq!(first["enabled"], true);

    // Mid-install the binary is briefly missing: the host must keep retrying, not exit.
    fs::remove_file(&exe).unwrap();
    d.0.kill().unwrap();
    d.0.wait().unwrap();
    assert_eq!(rx.recv_timeout(TIMEOUT).expect("offline event")["event"], "offline");
    std::thread::sleep(Duration::from_secs(3));
    assert!(nm.0.try_wait().unwrap().is_none(), "host exited while the binary was missing");

    // Once the new binary lands at the same path, the stale host exits for the extension to respawn.
    fs::copy(BIN, &exe).unwrap();
    nm.wait_success();
}

#[test]
fn daemon_help_prints_usage_instead_of_starting() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let home = Scratch::new();
    let mut p = Process(
        Command::new(BIN)
            .arg("daemon")
            .arg("--run-dir")
            .arg(home.run_dir())
            .arg("--help")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    p.wait_success();
    assert!(!home.run_dir().join("ui.sock").exists(), "--help must not start a daemon");

    let bad = Command::new(BIN)
        .arg("daemon")
        .arg("--run-dir")
        .arg(home.run_dir())
        .arg("--no-such-flag")
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2), "unknown daemon flags are rejected");
}

#[test]
fn register_451_is_refused_without_an_external_proxy() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let home = Scratch::new();
    let _d = home.daemon(&[]);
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
            if tx.send(serde_json::from_slice::<Value>(&bytes).unwrap()).is_err() {
                break;
            }
        }
    });
    let request = br#"{"id":7,"cmd":"register_451","host":"blocked.example","ttl_secs":30}"#;
    let stdin = nm.0.stdin.as_mut().unwrap();
    stdin.write_all(&(request.len() as u32).to_le_bytes()).unwrap();
    stdin.write_all(request).unwrap();
    stdin.flush().unwrap();
    let reply = loop {
        let msg = rx.recv_timeout(TIMEOUT).expect("register_451 reply deadline");
        if msg["id"] == 7 {
            break msg;
        }
    };
    assert_eq!(reply["ok"], false, "{reply}");
}

#[test]
fn ext_connected_follows_the_native_host_subscription() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let home = Scratch::new();
    let _d = home.daemon(&[]);
    let ext_connected = || home.ctl("metrics")["metrics"]["ext_connected"].as_bool().unwrap();
    let wait_for = |want: bool| {
        let start = Instant::now();
        while ext_connected() != want {
            assert!(start.elapsed() < TIMEOUT, "ext_connected never became {want}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    assert!(!ext_connected());

    // No ext_ping is ever sent: the subscription alone marks the extension connected.
    let nm = Process(
        Command::new(BIN)
            .arg("nm")
            .arg("--run-dir")
            .arg(home.run_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait_for(true);
    drop(nm);
    wait_for(false);
}

#[test]
fn proxy_refuses_loopback_and_lan_ip_literals() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let home = Scratch::new();
    let _d = home.daemon(&[]);
    let proxy_port = home.ctl("status")["proxy_port"].as_u64().unwrap() as u16;
    let first_line = |request: String| {
        let mut s = TcpStream::connect(("127.0.0.1", proxy_port)).unwrap();
        s.set_read_timeout(Some(TIMEOUT)).unwrap();
        s.write_all(request.as_bytes()).unwrap();
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).unwrap();
        line
    };
    for target in ["0.0.0.0:9", "127.0.0.1:9", "[::ffff:127.0.0.1]:9", "[::1]:9", "192.168.1.1:9"] {
        let line = first_line(format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n"));
        assert!(line.starts_with("HTTP/1.1 403"), "CONNECT {target}: {line:?}");
    }
    let line = first_line("GET http://0.0.0.0:9/ HTTP/1.1\r\nHost: 0.0.0.0:9\r\n\r\n".into());
    assert!(line.starts_with("HTTP/1.1 403"), "GET 0.0.0.0: {line:?}");
}

#[test]
fn split_dns_update_preserves_live_proxy_listener() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let home = Scratch::new();
    let _d = home.daemon(&[]);

    let st1 = home.ctl("status");
    assert_eq!(st1["enabled"], true);
    let port1 = st1["proxy_port"].as_u64().unwrap() as u16;
    assert!(port1 > 0);
    assert!(TcpStream::connect(("127.0.0.1", port1)).is_ok());

    let updated = home.ctl_args(&[
        "--json",
        r#"{"cmd":"set_config","config":{"extra_split_suffixes":["corp.internal"]}}"#,
    ]);
    assert_eq!(updated["ok"], true);
    assert_eq!(updated["enabled"], true);

    let st2 = home.ctl("status");
    assert_eq!(st2["enabled"], true);
    assert_eq!(st2["proxy_port"].as_u64().unwrap() as u16, port1);
    assert!(
        TcpStream::connect(("127.0.0.1", port1)).is_ok(),
        "proxy listener died after split DNS config update"
    );
}

#[test]
fn disable_closes_proxy_even_when_config_save_fails() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let home = Scratch::new();
    let cfg_dir = home.0.join("cfg");
    fs::create_dir(&cfg_dir).unwrap();
    let cfg_path = cfg_dir.join("nested").join("config.json");
    let _d = home.daemon(&["--config", cfg_path.to_str().unwrap()]);

    let st1 = home.ctl("status");
    let port1 = st1["proxy_port"].as_u64().unwrap() as u16;
    assert!(TcpStream::connect(("127.0.0.1", port1)).is_ok());

    struct RestorePerm(PathBuf);
    impl Drop for RestorePerm {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
        }
    }
    let _restore = RestorePerm(cfg_dir.clone());
    fs::set_permissions(&cfg_dir, fs::Permissions::from_mode(0o500)).unwrap();

    let out = Command::new(BIN)
        .arg("ctl")
        .arg("disable")
        .arg("--run-dir")
        .arg(home.run_dir())
        .output()
        .unwrap();
    assert!(!out.status.success(), "ctl disable should fail when config save fails");

    let resp: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(resp["ok"], false);
    assert_eq!(resp["enabled"], false);
    assert_eq!(resp["proxy_port"], 0);
    assert!(!resp["error"].as_str().unwrap_or("").is_empty());

    let err = TcpStream::connect(("127.0.0.1", port1)).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::ConnectionRefused);
}

#[test]
fn second_daemon_cannot_steal_sockets_of_running_daemon() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let home = Scratch::new();
    let _d1 = home.daemon(&[]);

    let second = Command::new(BIN)
        .arg("daemon")
        .arg("--run-dir")
        .arg(home.run_dir())
        .arg("--config")
        .arg(home.0.join("config2.json"))
        .args(["--status-port", "0"])
        .output()
        .unwrap();
    // Losing the lock exits 0 so launchd's KeepAlive{SuccessfulExit=false} does not respawn it.
    assert!(second.status.success(), "second daemon must exit cleanly without the lock");
    assert!(
        String::from_utf8_lossy(&second.stderr).contains("already running"),
        "second daemon must report the lock conflict"
    );

    let st = home.ctl("status");
    assert_eq!(st["ok"], true);
    assert_eq!(st["enabled"], true);
}

#[test]
fn corrupt_config_backs_up_and_starts_disabled() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let home = Scratch::new();
    let cfg_path = home.0.join("config.json");
    fs::write(&cfg_path, "{corrupt json").unwrap();

    let _d = home.daemon(&[]);
    let st = home.ctl("status");
    assert_eq!(st["enabled"], false);
    assert!(cfg_path.with_extension("json.corrupt").exists());
}

#[test]
fn test_proxy_with_inline_config_does_not_overwrite_saved_config() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let home = Scratch::new();
    let _d = home.daemon(&[]);

    let saved = home.ctl_args(&[
        "--json",
        r#"{"cmd":"set_config","config":{"external_proxy_enabled":true,"external_proxy_url":"https://saved-proxy.example:8443","external_proxy_username":"saved-user"}}"#,
    ]);
    assert_eq!(saved["ok"], true);

    let run_raw = |json: &str| -> (bool, Value) {
        let out = Command::new(BIN)
            .arg("ctl")
            .args(["--json", json])
            .arg("--run-dir")
            .arg(home.run_dir())
            .output()
            .unwrap();
        let val: Value = serde_json::from_slice(&out.stdout).unwrap();
        (out.status.success(), val)
    };

    let (ok_status, tp) = run_raw(
        r#"{"cmd":"test_proxy","config":{"external_proxy_enabled":true,"external_proxy_url":"http://public-plain.example:8080","external_proxy_username":"draft-user"}}"#,
    );
    assert!(!ok_status);
    assert_eq!(tp["ok"], false);
    assert!(
        tp["error"]
            .as_str()
            .unwrap_or("")
            .contains("public external proxy requires https://"),
        "expected validation error for inline draft config, got: {tp:?}"
    );

    let after = home.ctl("get_config");
    assert_eq!(after["ok"], true);
    assert_eq!(
        after["config"]["external_proxy_url"],
        "https://saved-proxy.example:8443"
    );
    assert_eq!(after["config"]["external_proxy_username"], "saved-user");

    let (ok_empty, tp_empty) = run_raw(
        r#"{"cmd":"test_proxy","config":{"external_proxy_enabled":true,"external_proxy_url":""}}"#,
    );
    assert!(!ok_empty);
    assert_eq!(tp_empty["ok"], false);
    assert_eq!(
        home.ctl("get_config")["config"]["external_proxy_url"],
        "https://saved-proxy.example:8443"
    );
}
