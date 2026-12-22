/// One line for the launchd log (stderr), local time first so the log reads as a timeline.
/// Defined before the modules so every one of them can use it.
macro_rules! log_line {
    ($($arg:tt)*) => {
        eprintln!("{} {}", $crate::log_time(), format_args!($($arg)*))
    };
}

mod config;
mod doh;
mod egress;
mod guard;
mod ipc;
mod metrics;
mod netwatch;
mod nm;
mod ovpn;
mod proxy;
mod recovery_log;
mod session451;
mod status;
mod tls;
mod tunnel;
mod vpngate;
mod watchdog;
mod wg;

use crate::config::{default_config_path, load_config, save_config};
use crate::doh::{DohClient, NegativeDnsCache};
use crate::egress::{test_external_proxy, Exit, WgSlot};
use crate::ipc::{
    acquire_daemon_lock, bind_secure_socket, ensure_secure_run_dir, self_cdhash_and_app_bundle,
    send_ctl_command, send_ctl_raw, verify_peer, HostFailure, IpcRequest, IpcResponse, SocketRole,
};
use crate::metrics::SessionMetrics;
use crate::netwatch::{refresh_network_state, spawn_netwatch};
use crate::nm::{run_nm_host, should_run_as_nm_host};
use crate::proxy::{
    bind_ephemeral_listener, spawn_accept_loop, HostMemory, ProxyConfig, ProxyState,
    SplitHostCache,
};
use crate::recovery_log::RecoveryLog;
use crate::session451::Session451Table;
use crate::status::{bind_status_listener, spawn_status_server, PROTOCOL_VERSION};
use crate::vpngate::{FailureKind, VpnGateSlot};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::net::IpAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::sync::{watch, Mutex};

const USAGE: &str = "usage: saetgild <daemon|watchdog|ctl|nm> [options]\n       saetgild ovpn-probe <config.ovpn> [https://url ...]";

/// Serializes read-modify-write of config.json between set_config and enable/disable.
static CONFIG_WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// Serializes "read the saved exit settings, then start/stop the exits" between concurrent
/// set_config requests, so the last one to sync acts on the latest saved settings.
static EXIT_SYNC_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Local wall-clock time as `2026-12-07 10:01:02`, for [`log_line!`].
fn log_time() -> String {
    // SAFETY: `time` with a null pointer only returns the time; `localtime_r` writes into
    // the zeroed `tm` we own.
    let tm = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        tm
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

/// Longest `exit_blocked` wait for the next VPN Gate server.
const EXIT_BLOCKED_WAIT: std::time::Duration = std::time::Duration::from_secs(15);

fn default_run_dir() -> PathBuf {
    let home = std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into());
    PathBuf::from(home)
        .join("Library")
        .join("Application Support")
        .join("Saetgil")
        .join("run")
}

struct DaemonController {
    state_tx: watch::Sender<ProxyState>,
    listener_task: Option<tokio::task::JoinHandle<()>>,
    proxy_config: Arc<ProxyConfig>,
    config_path: PathBuf,
    cli_split_suffixes: Arc<Vec<String>>,
    extra_split_suffixes: Arc<RwLock<Vec<String>>>,
    split_suffixes: Arc<RwLock<Vec<String>>>,
}

impl DaemonController {
    fn save_enabled_preference(&self, enabled: bool) -> io::Result<()> {
        let _write = CONFIG_WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let next = {
            let cfg = self.proxy_config.app_config.read().unwrap();
            if cfg.enabled_on_startup == enabled {
                return Ok(());
            }
            let mut next = cfg.clone();
            next.enabled_on_startup = enabled;
            next
        };
        save_config(&self.config_path, &next)?;
        self.proxy_config
            .app_config
            .write()
            .unwrap()
            .enabled_on_startup = enabled;
        Ok(())
    }

    async fn enable(&mut self) -> io::Result<ProxyState> {
        let cur = *self.state_tx.borrow();
        if cur.enabled {
            return Ok(cur);
        }
        let (listener, port) = bind_ephemeral_listener().await?;
        if let Some(h) = self.listener_task.take() {
            h.abort();
        }
        let next = ProxyState {
            enabled: true,
            proxy_port: port,
            generation: cur.generation + 1,
            config_revision: cur.config_revision,
        };
        let _ = self.state_tx.send(next);
        self.listener_task = Some(spawn_accept_loop(
            listener,
            next.generation,
            self.state_tx.subscribe(),
            self.proxy_config.clone(),
        ));
        Ok(next)
    }

    fn disable(&mut self) -> ProxyState {
        let cur = *self.state_tx.borrow();
        if !cur.enabled {
            return cur;
        }
        let next = ProxyState {
            enabled: false,
            proxy_port: 0,
            generation: cur.generation + 1,
            config_revision: cur.config_revision,
        };
        let _ = self.state_tx.send(next);
        if let Some(h) = self.listener_task.take() {
            h.abort();
        }
        next
    }

    fn status(&self) -> ProxyState {
        *self.state_tx.borrow()
    }

    fn quit(&mut self) -> ProxyState {
        let st = self.disable();
        self.proxy_config.session451.clear_all();
        st
    }
}

async fn read_bounded_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    out: &mut String,
    max_bytes: usize,
) -> io::Result<usize> {
    out.clear();
    let mut raw = Vec::new();
    loop {
        let buf = reader.fill_buf().await?;
        if buf.is_empty() {
            break;
        }
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if raw.len() + take > max_bytes {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ipc request line too large",
                ));
            }
            raw.extend_from_slice(&buf[..take]);
            reader.consume(take);
            break;
        }
        if raw.len() + buf.len() > max_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ipc request line too large",
            ));
        }
        let len = buf.len();
        raw.extend_from_slice(buf);
        reader.consume(len);
    }
    *out = String::from_utf8(raw)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "non-utf8 ipc request"))?;
    Ok(out.len())
}

#[allow(clippy::too_many_arguments)]
fn spawn_ipc_listener(
    listener: UnixListener,
    role: SocketRole,
    self_cdhash: Vec<u8>,
    app_bundle: Option<PathBuf>,
    ctrl: Arc<Mutex<DaemonController>>,
    metrics: Arc<SessionMetrics>,
    state_rx: watch::Receiver<ProxyState>,
    split_suffixes: Arc<RwLock<Vec<String>>>,
    boot_id: String,
    status_secret: String,
    quit_tx: watch::Sender<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let self_cdhash = self_cdhash.clone();
            let app_bundle = app_bundle.clone();
            let ctrl = ctrl.clone();
            let metrics = metrics.clone();
            let mut sub_rx = state_rx.clone();
            let sub_suffixes = split_suffixes.clone();
            let boot_id = boot_id.clone();
            let status_secret = status_secret.clone();
            let quit_tx = quit_tx.clone();
            tokio::spawn(async move {
                if let Err(err) = verify_peer(&stream, role, &self_cdhash, app_bundle.as_deref()) {
                    log_line!("[ipc:{role:?}] rejected peer: {err}");
                    return;
                }
                let (read_half, mut write_half) = stream.into_split();
                let mut reader = BufReader::new(read_half);
                let mut line = String::new();
                while let Ok(n) = read_bounded_line(&mut reader, &mut line, 64 * 1024).await {
                    if n == 0 {
                        break;
                    }
                    let trimmed = line.trim();
                    if role == SocketRole::Nm {
                        if let Ok(req) = serde_json::from_str::<IpcRequest>(trimmed) {
                            if req.cmd == "subscribe" {
                                // Held while the extension's native host stays subscribed, so
                                // ext_connected flips as soon as the host comes or goes.
                                let _subscriber = metrics.nm_subscriber();
                                let mut probe = [0u8; 64];
                                loop {
                                    let st = *sub_rx.borrow_and_update();
                                    let suffixes = sub_suffixes.read().unwrap().clone();
                                    let ev = serde_json::json!({
                                        "event": "state",
                                        "protocol_version": PROTOCOL_VERSION,
                                        "enabled": st.enabled,
                                        "proxy_port": if st.enabled { st.proxy_port } else { 0 },
                                        "generation": st.generation,
                                        "config_revision": st.config_revision,
                                        "boot_id": boot_id,
                                        "status_token": status_secret,
                                        "bypass_suffixes": suffixes,
                                    });
                                    let line_out = format!("{ev}\n");
                                    if write_half.write_all(line_out.as_bytes()).await.is_err()
                                        || write_half.flush().await.is_err()
                                    {
                                        return;
                                    }
                                    // The host never writes after `subscribe`; EOF means it exited.
                                    let closed = loop {
                                        tokio::select! {
                                            changed = sub_rx.changed() => break changed.is_err(),
                                            read = reader.read(&mut probe) => {
                                                if matches!(read, Ok(0) | Err(_)) {
                                                    break true;
                                                }
                                            }
                                        }
                                    };
                                    if closed {
                                        return;
                                    }
                                }
                            }
                        }
                    }

                    let (resp, should_quit) = handle_ipc_line(trimmed, role, &ctrl, &metrics).await;
                    if let Ok(json) = serde_json::to_string(&resp) {
                        let _ = write_half.write_all(json.as_bytes()).await;
                        let _ = write_half.write_all(b"\n").await;
                        let _ = write_half.flush().await;
                    }
                    if should_quit {
                        let _ = quit_tx.send(true);
                        break;
                    }
                    line.clear();
                }
            });
        }
    })
}

fn simple_resp(st: ProxyState, ok: bool, error: Option<String>) -> IpcResponse {
    IpcResponse {
        ok,
        enabled: st.enabled,
        proxy_port: st.proxy_port,
        generation: st.generation,
        metrics: None,
        failure: None,
        config: None,
        message: None,
        error,
        rotated: None,
        vpngate_servers: None,
    }
}

async fn handle_ipc_line(
    raw: &str,
    role: SocketRole,
    ctrl: &Arc<Mutex<DaemonController>>,
    metrics: &Arc<SessionMetrics>,
) -> (IpcResponse, bool) {
    let Ok(req) = serde_json::from_str::<IpcRequest>(raw) else {
        let st = ctrl.lock().await.status();
        return (simple_resp(st, false, Some("invalid json request".into())), false);
    };

    if role == SocketRole::Nm {
        let allowed = matches!(
            req.cmd.as_str(),
            "status"
                | "ext_ping"
                | "register_451"
                | "unregister_451"
                | "subscribe"
                | "host_failure"
                | "exit_blocked"
        );
        if !allowed {
            let st = ctrl.lock().await.status();
            return (
                simple_resp(st, false, Some("command not permitted on nm.sock".into())),
                false,
            );
        }
    }

    match req.cmd.as_str() {
        "status" => {
            let st = ctrl.lock().await.status();
            (simple_resp(st, true, None), false)
        }
        "ext_ping" => {
            metrics.mark_ext_seen_with_version(req.ext_version.as_deref());
            let st = ctrl.lock().await.status();
            (simple_resp(st, true, None), false)
        }
        "register_451" => {
            metrics.mark_ext_seen();
            let guard = ctrl.lock().await;
            let st = guard.status();
            let Some(host) = req.host.as_deref() else {
                return (simple_resp(st, false, Some("missing host".into())), false);
            };
            // Without a Stage-2 exit (or with a tunnel that is not up) there is nothing to
            // retry through: refuse, so no direct tunnel is killed and the extension does not
            // reload the tab for nothing. VPN Gate still looking for a server is "unavailable"
            // (retry soon), not "no external proxy".
            match guard.proxy_config.exit() {
                None if guard.proxy_config.vpngate.is_on() => {
                    return (simple_resp(st, false, Some("exit unavailable".into())), false);
                }
                None => {
                    return (simple_resp(st, false, Some("no external proxy".into())), false);
                }
                Some(Exit::Tunnel(wg)) if wg.status().state != "up" => {
                    return (simple_resp(st, false, Some("exit unavailable".into())), false);
                }
                Some(Exit::Tunnel(_) | Exit::Proxy(_)) => {}
            }
            guard.proxy_config.session451.register(host, req.ttl_secs);
            (simple_resp(st, true, None), false)
        }
        "unregister_451" => {
            metrics.mark_ext_seen();
            let guard = ctrl.lock().await;
            let st = guard.status();
            let Some(host) = req.host.as_deref() else {
                return (simple_resp(st, false, Some("missing host".into())), false);
            };
            guard.proxy_config.session451.unregister(host);
            (simple_resp(st, true, None), false)
        }
        "exit_blocked" => {
            // The site still answered 451 through the server: try the next VPN Gate server
            // and answer once it is up, so the extension reloads through it. Only the slot is
            // held while waiting, never the controller.
            metrics.mark_ext_seen();
            let (st, vpngate) = {
                let guard = ctrl.lock().await;
                (guard.status(), guard.proxy_config.vpngate.clone())
            };
            let rotated = match vpngate.rotate(FailureKind::Blocked) {
                Some(ups) => vpngate.wait_until_up_after(ups, EXIT_BLOCKED_WAIT).await,
                None => false,
            };
            let mut r = simple_resp(st, true, None);
            r.rotated = Some(rotated);
            (r, false)
        }
        "host_failure" => {
            let guard = ctrl.lock().await;
            let mut r = simple_resp(guard.status(), true, None);
            // An IP-blocked host goes through a working exit, so there is nothing to tell the
            // user about; a tunnel that is not up does not count.
            let no_exit = match guard.proxy_config.exit() {
                None => true,
                Some(Exit::Tunnel(wg)) => wg.status().state != "up",
                Some(Exit::Proxy(_)) => false,
            };
            r.failure = req.host.as_deref().filter(|_| no_exit).and_then(|host| {
                guard.proxy_config.ip_blocked_hosts.contains(host).then(|| HostFailure { reason: "ip_block".into() })
            });
            (r, false)
        }
        "metrics" => {
            let guard = ctrl.lock().await;
            let mut r = simple_resp(guard.status(), true, None);
            let mut snap = metrics.snapshot();
            (snap.wg_exit_state, snap.wg_last_handshake_secs_ago, snap.wg_exit_error) =
                guard.proxy_config.wg_exit.status();
            let vpngate = guard.proxy_config.vpngate.status();
            snap.vpngate_state = vpngate.state.into();
            snap.vpngate_server = vpngate.server;
            snap.vpngate_academic = vpngate.academic;
            snap.vpngate_error = vpngate.error;
            r.metrics = Some(snap);
            (r, false)
        }
        "vpngate_servers" => {
            let guard = ctrl.lock().await;
            let mut r = simple_resp(guard.status(), true, None);
            r.vpngate_servers = Some(guard.proxy_config.vpngate.servers());
            (r, false)
        }
        "vpngate_retry" => {
            let guard = ctrl.lock().await;
            let started = guard.proxy_config.vpngate.retry_pick();
            (simple_resp(guard.status(), started, None), false)
        }
        "get_config" => {
            let guard = ctrl.lock().await;
            let st = guard.status();
            let cfg = guard.proxy_config.app_config.read().unwrap().clone();
            let mut r = simple_resp(st, true, None);
            r.config = Some(cfg);
            (r, false)
        }
        "set_config" => {
            let (
                st,
                mut new_cfg,
                config_path,
                app_config,
                cli_split_suffixes,
                extra_split_suffixes,
                split_suffixes,
                doh,
                negative_cache,
                session451,
                known_split_hosts,
                ip_blocked_hosts,
                stage2_fail_hosts,
                wg_exit,
                vpngate,
                state_tx,
                allow_lb,
            ) = {
                let guard = ctrl.lock().await;
                let st = guard.status();
                let Some(new_cfg) = req.config else {
                    return (simple_resp(st, false, Some("missing config".into())), false);
                };
                (
                    st,
                    new_cfg,
                    guard.config_path.clone(),
                    guard.proxy_config.app_config.clone(),
                    guard.cli_split_suffixes.clone(),
                    guard.extra_split_suffixes.clone(),
                    guard.split_suffixes.clone(),
                    guard.proxy_config.doh.clone(),
                    guard.proxy_config.negative_cache.clone(),
                    guard.proxy_config.session451.clone(),
                    guard.proxy_config.known_split_hosts.clone(),
                    guard.proxy_config.ip_blocked_hosts.clone(),
                    guard.proxy_config.stage2_fail_hosts.clone(),
                    guard.proxy_config.wg_exit.clone(),
                    guard.proxy_config.vpngate.clone(),
                    guard.state_tx.clone(),
                    guard.proxy_config.allow_test_loopback,
                )
            };
            if let Err(err) = new_cfg.parse_external_proxy(allow_lb) {
                return (simple_resp(st, false, Some(err)), false);
            }
            if new_cfg.wireguard_exit_enabled {
                if let Err(err) = wg_exit.load() {
                    return (simple_resp(st, false, Some(err)), false);
                }
            }
            let app_config_now = app_config.clone();
            let metrics_c = metrics.clone();
            let state_tx_c = state_tx.clone();
            let blocking = tokio::task::spawn_blocking(move || -> Result<crate::config::AppConfig, String> {
                {
                    // Only enable/disable own the startup preference; read it under the same lock
                    // they write it with, so a concurrent toggle is never overwritten.
                    let _write = CONFIG_WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                    new_cfg.enabled_on_startup = app_config.read().unwrap().enabled_on_startup;
                    save_config(&config_path, &new_cfg).map_err(|e| e.to_string())?;
                    *app_config.write().unwrap() = new_cfg.clone();
                }
                *extra_split_suffixes.write().unwrap() = new_cfg.extra_split_suffixes.clone();
                refresh_network_state(
                    &split_suffixes,
                    &cli_split_suffixes,
                    &extra_split_suffixes,
                    &doh,
                    &negative_cache,
                    &session451,
                    &known_split_hosts,
                    &[&ip_blocked_hosts, &stage2_fail_hosts],
                    &metrics_c,
                    &state_tx_c,
                    true,
                );
                Ok(new_cfg)
            })
            .await;
            let cur_st = *state_tx.borrow();
            let resp = match blocking {
                Ok(Ok(saved_cfg)) => {
                    // The latest saved value, not this request's: concurrent saves may have
                    // landed in between. Read and apply it under one lock so an older read
                    // can never be applied after a newer one.
                    let _sync = EXIT_SYNC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                    let (wg_enabled, vpngate_enabled, vpngate_server, vpngate_academic_only) = {
                        let cfg = app_config_now.read().unwrap();
                        (
                            cfg.wireguard_exit_enabled,
                            cfg.vpngate_exit_enabled,
                            cfg.vpngate_server.clone(),
                            cfg.vpngate_academic_only,
                        )
                    };
                    let mut r = simple_resp(cur_st, true, None);
                    if let Err(err) = wg_exit.sync(wg_enabled) {
                        r.message = Some(format!("settings saved, but failed to start WireGuard exit: {err}"));
                    }
                    vpngate.prefer(&vpngate_server);
                    vpngate.set_academic_only(vpngate_academic_only);
                    vpngate.sync(vpngate_enabled && !wg_enabled);
                    r.config = Some(saved_cfg);
                    r
                }
                Ok(Err(err)) => simple_resp(cur_st, false, Some(err)),
                Err(err) => simple_resp(cur_st, false, Some(err.to_string())),
            };
            (resp, false)
        }
        "test_proxy" => {
            let (st, parsed, doh, allow_lb) = {
                let guard = ctrl.lock().await;
                let st = guard.status();
                let allow_lb = guard.proxy_config.allow_test_loopback;
                let doh = guard.proxy_config.doh.clone();
                let parsed = if let Some(draft_cfg) = req.config.as_ref() {
                    draft_cfg.parse_external_proxy(allow_lb)
                } else {
                    guard
                        .proxy_config
                        .app_config
                        .read()
                        .unwrap()
                        .parse_external_proxy(allow_lb)
                };
                (st, parsed, doh, allow_lb)
            };
            let resp = match parsed {
                Ok(Some(proxy)) => match test_external_proxy(&proxy, metrics, &doh, allow_lb).await {
                    Ok(msg) => {
                        let mut r = simple_resp(st, true, None);
                        r.message = Some(msg);
                        r
                    }
                    Err(err) => simple_resp(st, false, Some(err)),
                },
                Ok(None) => simple_resp(st, false, Some("외부 프록시가 설정되지 않았습니다".into())),
                Err(err) => simple_resp(st, false, Some(err)),
            };
            (resp, false)
        }
        "reset_session" => {
            let guard = ctrl.lock().await;
            let st = guard.status();
            guard.proxy_config.doh.flush_cache();
            guard.proxy_config.negative_cache.flush_all();
            guard.proxy_config.session451.clear_all();
            guard.proxy_config.known_split_hosts.clear();
            guard.proxy_config.ip_blocked_hosts.clear();
            guard.proxy_config.stage2_fail_hosts.clear();
            crate::egress::reset_circuit_breaker();
            metrics.reset_counters();
            (simple_resp(st, true, None), false)
        }
        "clear_recovery_log" => {
            let guard = ctrl.lock().await;
            let st = guard.status();
            let cleared = match &guard.proxy_config.recovery_log {
                Some(log) => log.clear(),
                None => Ok(()),
            };
            match cleared {
                Ok(()) => (simple_resp(st, true, None), false),
                Err(err) => (simple_resp(st, false, Some(err.to_string())), false),
            }
        }
        "enable" => {
            let mut guard = ctrl.lock().await;
            let resp = match guard.enable().await {
                Ok(st) => {
                    if let Err(e) = guard.save_enabled_preference(true) {
                        simple_resp(
                            st,
                            false,
                            Some(format!(
                                "proxy enabled, but failed to save settings (may turn off after restart): {e}"
                            )),
                        )
                    } else {
                        simple_resp(st, true, None)
                    }
                }
                Err(e) => simple_resp(guard.status(), false, Some(e.to_string())),
            };
            (resp, false)
        }
        "disable" => {
            let mut guard = ctrl.lock().await;
            let st = guard.disable();
            if let Err(e) = guard.save_enabled_preference(false) {
                return (
                    simple_resp(
                        st,
                        false,
                        Some(format!(
                            "proxy disabled, but failed to save settings (may turn back on after restart): {e}"
                        )),
                    ),
                    false,
                );
            }
            (simple_resp(st, true, None), false)
        }
        "quit" => {
            let mut guard = ctrl.lock().await;
            (simple_resp(guard.quit(), true, None), true)
        }
        other => {
            let st = ctrl.lock().await.status();
            (simple_resp(st, false, Some(format!("unknown cmd: {other}"))), false)
        }
    }
}

fn generate_random_hex_16() -> String {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        if f.read_exact(&mut bytes).is_ok() {
            let mut out = String::with_capacity(32);
            for b in bytes {
                use std::fmt::Write;
                let _ = write!(out, "{b:02x}");
            }
            return out;
        }
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:016x}{:016x}", nanos as u64, std::process::id() as u64)
}

fn write_runtime_file(path: &Path, content: &str) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(content.as_bytes())?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

struct DaemonOptions {
    run_dir: PathBuf,
    config_path: PathBuf,
    preferred_status_port: Option<u16>,
    start_disabled: bool,
    sinkhole_ips: Vec<IpAddr>,
    extra_split_suffixes: Vec<String>,
    test_resolve: HashMap<String, Vec<IpAddr>>,
    test_doh_resolve: HashMap<String, Vec<IpAddr>>,
    allow_test_loopback: bool,
}

async fn run_daemon(opts: DaemonOptions) -> io::Result<()> {
    ensure_secure_run_dir(&opts.run_dir)?;
    let mut lock_attempts = 0;
    let _daemon_lock = loop {
        match acquire_daemon_lock(&opts.run_dir) {
            Ok(lock) => break lock,
            // A daemon that was just asked to quit releases the lock only after its sockets
            // are gone, so a successor started in that window waits briefly instead of losing.
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists && lock_attempts < 10 => {
                lock_attempts += 1;
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            // Another daemon owns the run dir. Exit 0 so launchd (KeepAlive SuccessfulExit=false)
            // does not respawn us every 10s while the app-started daemon keeps running.
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                log_line!("saetgild: {err}; exiting");
                return Ok(());
            }
            Err(err) => return Err(err),
        }
    };
    let (self_cdhash, app_bundle) = self_cdhash_and_app_bundle()?;

    let cfg = load_config(&opts.config_path);
    let start_enabled = cfg.enabled_on_startup && !opts.start_disabled;
    let wg_exit = Arc::new(WgSlot::for_config(&opts.config_path));
    if let Err(err) = wg_exit.sync(cfg.wireguard_exit_enabled) {
        log_line!("saetgild: WireGuard exit not started: {err}");
    }
    let vpngate = Arc::new(VpnGateSlot::for_config(&opts.config_path));
    vpngate.prefer(&cfg.vpngate_server);
    vpngate.set_academic_only(cfg.vpngate_academic_only);
    vpngate.sync(cfg.vpngate_exit_enabled && !cfg.wireguard_exit_enabled);
    let cli_split_suffixes = Arc::new(opts.extra_split_suffixes);
    let extra_split_suffixes = Arc::new(RwLock::new(cfg.extra_split_suffixes.clone()));
    let app_config = Arc::new(RwLock::new(cfg));

    let boot_id = generate_random_hex_16();
    let status_secret = generate_random_hex_16();

    let (status_listener, status_port) = bind_status_listener(opts.preferred_status_port).await?;
    let ui_sock_path = opts.run_dir.join("ui.sock");
    let nm_sock_path = opts.run_dir.join("nm.sock");
    let pid_file = opts.run_dir.join("daemon.pid");
    let port_file = opts.run_dir.join("status.port");

    let ui_listener = bind_secure_socket(&ui_sock_path)?;
    let nm_listener = bind_secure_socket(&nm_sock_path)?;

    let (state_tx, state_rx) = watch::channel(ProxyState {
        enabled: false,
        proxy_port: 0,
        generation: 0,
        config_revision: 0,
    });
    let (quit_tx, mut quit_rx) = watch::channel(false);

    let split_suffixes = Arc::new(RwLock::new(Vec::new()));
    let negative_cache = Arc::new(NegativeDnsCache::new());
    let session451 = Session451Table::new();
    let _reaper = session451.spawn_reaper();
    let metrics = Arc::new(SessionMetrics::default());
    let doh = Arc::new(DohClient::new(opts.allow_test_loopback, opts.test_doh_resolve));
    let known_split_hosts = Arc::new(SplitHostCache::new());
    let ip_blocked_hosts = Arc::new(HostMemory::ip_blocked());
    let stage2_fail_hosts = Arc::new(HostMemory::stage2_fail());

    spawn_netwatch(
        split_suffixes.clone(),
        cli_split_suffixes.clone(),
        extra_split_suffixes.clone(),
        doh.clone(),
        negative_cache.clone(),
        session451.clone(),
        known_split_hosts.clone(),
        ip_blocked_hosts.clone(),
        stage2_fail_hosts.clone(),
        metrics.clone(),
        state_tx.clone(),
        wg_exit.clone(),
        vpngate.clone(),
    );

    let proxy_config = Arc::new(ProxyConfig {
        doh,
        negative_cache,
        session451: session451.clone(),
        metrics: metrics.clone(),
        split_suffixes: split_suffixes.clone(),
        app_config,
        cli_sinkhole_ips: opts.sinkhole_ips,
        test_resolve: opts.test_resolve,
        allow_test_loopback: opts.allow_test_loopback,
        known_split_hosts,
        ip_blocked_hosts,
        stage2_fail_hosts,
        // Only the real daemon logs; scratch run dirs (tests, bench) stay out of the user's log.
        recovery_log: (opts.run_dir == default_run_dir())
            .then(|| RecoveryLog::new(RecoveryLog::default_path())),
        wg_exit,
        vpngate,
    });

    let mut controller = DaemonController {
        state_tx,
        listener_task: None,
        proxy_config,
        config_path: opts.config_path,
        cli_split_suffixes,
        extra_split_suffixes,
        split_suffixes: split_suffixes.clone(),
    };
    if start_enabled {
        controller.enable().await?;
    }
    let st = controller.status();
    let ctrl = Arc::new(Mutex::new(controller));

    write_runtime_file(&pid_file, &std::process::id().to_string())?;
    write_runtime_file(&port_file, &status_port.to_string())?;

    let status_task = spawn_status_server(
        status_listener,
        status_port,
        boot_id.clone(),
        status_secret.clone(),
        state_rx.clone(),
        split_suffixes.clone(),
    );
    let ui_task = spawn_ipc_listener(
        ui_listener,
        SocketRole::Ui,
        self_cdhash.clone(),
        app_bundle.clone(),
        ctrl.clone(),
        metrics.clone(),
        state_rx.clone(),
        split_suffixes.clone(),
        boot_id.clone(),
        status_secret.clone(),
        quit_tx.clone(),
    );
    let nm_task = spawn_ipc_listener(
        nm_listener,
        SocketRole::Nm,
        self_cdhash,
        app_bundle,
        ctrl.clone(),
        metrics,
        state_rx,
        split_suffixes,
        boot_id,
        status_secret,
        quit_tx,
    );

    println!(
        "{} saetgild ready: pid={} status_port={} proxy_port={} enabled={}",
        log_time(),
        std::process::id(),
        status_port,
        st.proxy_port,
        st.enabled
    );

    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = sigterm.recv() => {}
        _ = async {
            while !*quit_rx.borrow() {
                if quit_rx.changed().await.is_err() {
                    break;
                }
            }
        } => {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    {
        let mut guard = ctrl.lock().await;
        guard.disable();
        // Close the server's TCP connection and stop a list download now, not at exit.
        guard.proxy_config.vpngate.sync(false);
    }
    session451.clear_all();
    status_task.abort();
    ui_task.abort();
    nm_task.abort();
    let _ = fs::remove_file(&ui_sock_path);
    let _ = fs::remove_file(&nm_sock_path);
    let _ = fs::remove_file(&pid_file);
    let _ = fs::remove_file(&port_file);
    Ok(())
}

fn parse_host_ip_map(
    spec: &str,
    out: &mut HashMap<String, Vec<IpAddr>>,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some((host, ips_str)) = spec.split_once('=') {
        let mut parsed = Vec::new();
        for tok in ips_str.split(',') {
            let t = tok.trim();
            if !t.is_empty() {
                parsed.push(t.parse::<IpAddr>()?);
            }
        }
        if !parsed.is_empty() {
            out.insert(host.trim().trim_end_matches('.').to_ascii_lowercase(), parsed);
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut run_dir = default_run_dir();
    let mut config_path = default_config_path();

    let is_nm = should_run_as_nm_host(&args);
    let sub = if is_nm {
        "nm"
    } else {
        args.first().map(String::as_str).unwrap_or("daemon")
    };

    let mut i = if is_nm && args.first().is_some_and(|s| s == "nm") {
        1
    } else if is_nm {
        0
    } else {
        1
    };
    let mut status_port: Option<u16> = None;
    let mut start_disabled = false;
    let mut sinkhole_ips: Vec<IpAddr> = Vec::new();
    let mut extra_split_suffixes: Vec<String> = Vec::new();
    let mut test_resolve: HashMap<String, Vec<IpAddr>> = HashMap::new();
    let mut test_doh_resolve: HashMap<String, Vec<IpAddr>> = HashMap::new();
    let mut allow_test_loopback = false;
    let mut interval_ms = 2000u64;
    let mut timeout_ms = 2000u64;
    let mut max_failures = 2u32;
    let mut kickstart_label: Option<String> = None;
    let mut ctl_json: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();

    while i < args.len() {
        match args[i].as_str() {
            "--json" if i + 1 < args.len() => {
                ctl_json = Some(args[i + 1].clone());
                i += 2;
            }
            "--run-dir" if i + 1 < args.len() => {
                run_dir = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--config" if i + 1 < args.len() => {
                config_path = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--status-port" if i + 1 < args.len() => {
                status_port = Some(args[i + 1].parse()?);
                i += 2;
            }
            "--start-disabled" => {
                start_disabled = true;
                i += 1;
            }
            "--sinkhole-ip" if i + 1 < args.len() => {
                sinkhole_ips.push(args[i + 1].parse()?);
                i += 2;
            }
            "--split-dns" if i + 1 < args.len() => {
                extra_split_suffixes.push(args[i + 1].clone());
                i += 2;
            }
            "--test-resolve" if i + 1 < args.len() => {
                parse_host_ip_map(&args[i + 1], &mut test_resolve)?;
                i += 2;
            }
            "--test-doh-resolve" if i + 1 < args.len() => {
                parse_host_ip_map(&args[i + 1], &mut test_doh_resolve)?;
                i += 2;
            }
            "--test-allow-loopback-dest" => {
                allow_test_loopback = true;
                i += 1;
            }
            "--interval-ms" if i + 1 < args.len() => {
                interval_ms = args[i + 1].parse()?;
                i += 2;
            }
            "--timeout-ms" if i + 1 < args.len() => {
                timeout_ms = args[i + 1].parse()?;
                i += 2;
            }
            "--max-failures" if i + 1 < args.len() => {
                max_failures = args[i + 1].parse()?;
                i += 2;
            }
            "--kickstart-label" if i + 1 < args.len() => {
                kickstart_label = Some(args[i + 1].clone());
                i += 2;
            }
            val => {
                positional.push(val.to_string());
                i += 1;
            }
        }
    }

    if !is_nm && (matches!(sub, "-h" | "--help") || positional.iter().any(|a| a == "-h" || a == "--help")) {
        println!("{USAGE}");
        return Ok(());
    }
    // Unknown flags used to be swallowed, so `saetgild daemon --help` started a daemon.
    if matches!(sub, "daemon" | "watchdog") {
        if let Some(arg) = positional.first() {
            eprintln!("saetgild {sub}: unexpected argument {arg:?}\n{USAGE}");
            std::process::exit(2);
        }
    }

    match sub {
        "nm" => run_nm_host(&run_dir).await?,
        "daemon" => {
            run_daemon(DaemonOptions {
                run_dir,
                config_path,
                preferred_status_port: status_port,
                start_disabled,
                sinkhole_ips,
                extra_split_suffixes,
                test_resolve,
                test_doh_resolve,
                allow_test_loopback,
            })
            .await?
        }
        "watchdog" => {
            watchdog::run_watchdog(
                &run_dir,
                interval_ms,
                timeout_ms,
                max_failures,
                kickstart_label.as_deref(),
            )
            .await?
        }
        "ovpn-probe" => {
            let Some(config) = positional.first() else {
                eprintln!("{USAGE}");
                std::process::exit(2);
            };
            let mut urls: Vec<String> = positional[1..].to_vec();
            if urls.is_empty() {
                urls.push("https://www.cloudflare.com/cdn-cgi/trace".to_string());
            }
            if let Err(err) = ovpn::probe(Path::new(config), &urls).await {
                eprintln!("ovpn-probe: {err}");
                std::process::exit(1);
            }
        }
        "ctl" => {
            let resp = if let Some(raw_json) = ctl_json {
                send_ctl_raw(&run_dir.join("ui.sock"), &raw_json).await?
            } else {
                let cmd = positional.first().map(String::as_str).unwrap_or("status");
                send_ctl_command(&run_dir.join("ui.sock"), cmd).await?
            };
            println!("{}", serde_json::to_string(&resp)?);
            if !resp.ok {
                std::process::exit(1);
            }
        }
        other => {
            eprintln!("{USAGE}");
            eprintln!("unknown subcommand: {other}");
            std::process::exit(2);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;

    fn make_test_controller(dir: &Path, cfg: AppConfig) -> (Arc<Mutex<DaemonController>>, Arc<SessionMetrics>) {
        let cfg_path = dir.join("config.json");
        let wg_exit = Arc::new(WgSlot::for_config(&cfg_path));
        // Port 1 is closed: a slot switched on never reaches the real list.
        let vpngate = Arc::new(VpnGateSlot::with_list_url(&cfg_path, "http://127.0.0.1:1/"));
        let metrics = Arc::new(SessionMetrics::default());
        let (state_tx, _state_rx) = watch::channel(ProxyState {
            enabled: true,
            proxy_port: 54321,
            generation: 1,
            config_revision: 0,
        });
        let proxy_config = Arc::new(ProxyConfig {
            doh: Arc::new(DohClient::new(true, HashMap::new())),
            negative_cache: Arc::new(NegativeDnsCache::new()),
            session451: Session451Table::new(),
            metrics: metrics.clone(),
            split_suffixes: Arc::new(RwLock::new(Vec::new())),
            app_config: Arc::new(RwLock::new(cfg)),
            cli_sinkhole_ips: Vec::new(),
            test_resolve: HashMap::new(),
            allow_test_loopback: true,
            known_split_hosts: Arc::new(SplitHostCache::new()),
            ip_blocked_hosts: Arc::new(HostMemory::ip_blocked()),
            stage2_fail_hosts: Arc::new(HostMemory::stage2_fail()),
            recovery_log: None,
            wg_exit,
            vpngate,
        });
        let ctrl = Arc::new(Mutex::new(DaemonController {
            state_tx,
            listener_task: None,
            proxy_config,
            config_path: cfg_path,
            cli_split_suffixes: Arc::new(Vec::new()),
            extra_split_suffixes: Arc::new(RwLock::new(Vec::new())),
            split_suffixes: Arc::new(RwLock::new(Vec::new())),
        }));
        (ctrl, metrics)
    }

    #[tokio::test]
    async fn test_handle_ipc_ext_ping_records_ext_version() {
        let dir = std::env::temp_dir().join(format!("saetgil-main-ipc-ver-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (ctrl, metrics) = make_test_controller(&dir, AppConfig::default());

        let (resp, quit) = handle_ipc_line(
            r#"{"cmd":"ext_ping","ext_version":"1.0.4"}"#,
            SocketRole::Nm,
            &ctrl,
            &metrics,
        )
        .await;
        assert!(resp.ok && !quit);

        let (mresp, _) = handle_ipc_line(r#"{"cmd":"metrics"}"#, SocketRole::Ui, &ctrl, &metrics).await;
        assert!(mresp.ok);
        assert_eq!(mresp.metrics.unwrap().ext_version.as_deref(), Some("1.0.4"));

        let (resp2, _) = handle_ipc_line(r#"{"cmd":"ext_ping"}"#, SocketRole::Nm, &ctrl, &metrics).await;
        assert!(resp2.ok);
        let (mresp2, _) = handle_ipc_line(r#"{"cmd":"metrics"}"#, SocketRole::Ui, &ctrl, &metrics).await;
        assert_eq!(mresp2.metrics.unwrap().ext_version, None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_handle_ipc_register_451_refuses_when_wg_not_up() {
        let dir = std::env::temp_dir().join(format!("saetgil-main-ipc-451-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("wireguard")).unwrap();

        // 1. No exit configured -> "no external proxy"
        let (ctrl, metrics) = make_test_controller(&dir, AppConfig::default());
        let (resp, _) = handle_ipc_line(
            r#"{"cmd":"register_451","host":"blocked451.example"}"#,
            SocketRole::Nm,
            &ctrl,
            &metrics,
        )
        .await;
        assert!(!resp.ok);
        assert_eq!(resp.error.as_deref(), Some("no external proxy"));

        // 2. WireGuard exit starting ("connecting", not "up") -> "exit unavailable"
        let conf = "[Interface]\nPrivateKey = yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=\nAddress = 10.2.0.2/32\n[Peer]\nPublicKey = xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=\nEndpoint = 127.0.0.1:1\n";
        fs::write(dir.join("wireguard/exit.conf"), conf).unwrap();
        {
            let guard = ctrl.lock().await;
            guard.proxy_config.wg_exit.sync(true).unwrap();
        }
        let (resp_wg, _) = handle_ipc_line(
            r#"{"cmd":"register_451","host":"blocked451.example"}"#,
            SocketRole::Nm,
            &ctrl,
            &metrics,
        )
        .await;
        assert!(!resp_wg.ok);
        assert_eq!(resp_wg.error.as_deref(), Some("exit unavailable"));
        {
            let guard = ctrl.lock().await;
            assert!(!guard.proxy_config.session451.is_active("blocked451.example"));
            guard.proxy_config.wg_exit.sync(false).unwrap();
        }

        // 3. External HTTP proxy exit configured -> accepted
        let cfg = AppConfig {
            external_proxy_enabled: true,
            external_proxy_url: "http://127.0.0.1:8080".into(),
            ..Default::default()
        };
        cfg.parse_external_proxy(true).unwrap();
        let (ctrl_proxy, metrics_proxy) = make_test_controller(&dir, cfg);
        let (resp_ok, _) = handle_ipc_line(
            r#"{"cmd":"register_451","host":"blocked451.example"}"#,
            SocketRole::Nm,
            &ctrl_proxy,
            &metrics_proxy,
        )
        .await;
        assert!(resp_ok.ok);
        assert!(ctrl_proxy.lock().await.proxy_config.session451.is_active("blocked451.example"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn exit_blocked_rotates_only_for_vpngate() {
        let dir = std::env::temp_dir().join(format!("saetgil-exit-blocked-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (ctrl, metrics) = make_test_controller(&dir, AppConfig::default());
        let blocked = r#"{"cmd":"exit_blocked","host":"blocked451.example"}"#;

        // No VPN Gate server in use: nothing to switch.
        let (resp, _) = handle_ipc_line(blocked, SocketRole::Nm, &ctrl, &metrics).await;
        assert!(resp.ok, "nm.sock may send exit_blocked");
        assert_eq!(resp.rotated, Some(false));

        // VPN Gate chosen but still looking for a server: a 451 is "exit unavailable".
        let vpngate = ctrl.lock().await.proxy_config.vpngate.clone();
        vpngate.sync(true);
        let (resp, _) = handle_ipc_line(
            r#"{"cmd":"register_451","host":"blocked451.example"}"#,
            SocketRole::Nm,
            &ctrl,
            &metrics,
        )
        .await;
        assert_eq!(resp.error.as_deref(), Some("exit unavailable"));
        let (resp, _) = handle_ipc_line(blocked, SocketRole::Nm, &ctrl, &metrics).await;
        assert_eq!(resp.rotated, Some(false));
        vpngate.sync(false);
        let _ = fs::remove_dir_all(&dir);
    }
}
