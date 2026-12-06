//! VPN Gate (University of Tsukuba) servers: the public server list, which servers to try
//! and in what order, and the slot that keeps one of them connected. Academic servers (the
//! university's own block) go first; volunteer home-line servers are the fallback.

use std::collections::HashMap;
use std::future::Future;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use base64::Engine;
use tokio::sync::{mpsc, watch};

use crate::ovpn::{self, OvpnConfig};
use crate::tunnel::TunnelExit;

pub const VPNGATE_COUNTRY: &str = "JP";
pub const LIST_URL: &str = "https://www.vpngate.net/api/iphone/";
/// Status errors the app translates; keep in sync with `DaemonClient.localizeDaemonError`.
pub const LIST_UNAVAILABLE: &str = "VPN Gate server list unavailable";
pub const NO_SERVER: &str = "no VPN Gate server available";

/// `219.100.36.0/22`, whois `SoftEther-CIDR-BLK-JP`: the university's own servers.
const ACADEMIC_NET: u32 = u32::from_be_bytes([219, 100, 36, 0]);
const ACADEMIC_MASK: u32 = !0 << (32 - 22);

const SHORT_COOLDOWN: Duration = Duration::from_secs(30 * 60);
const BLOCKED_COOLDOWN: Duration = Duration::from_secs(6 * 60 * 60);
/// A cached list younger than this is used without asking VPN Gate again.
const LIST_MAX_AGE: Duration = Duration::from_secs(6 * 60 * 60);
const LIST_TIMEOUT: Duration = Duration::from_secs(20);
const LIST_MAX_BYTES: usize = 16 << 20;
/// Wait after a round where nothing worked.
const RETRY_AFTER: Duration = Duration::from_secs(60);
/// Servers tried per round, so a dead network reports an error in about a minute and a half.
const TRIES_PER_ROUND: usize = 8;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// A server that connects but carries nothing is caught by dialling this through it.
const HEALTH_TARGET: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), 443);
const HEALTH_TIMEOUT: Duration = Duration::from_secs(5);
const MONITOR_EVERY: Duration = Duration::from_secs(1);
/// A session that lasted this long was a good server; losing it is not the server's fault.
const STABLE_SESSION: Duration = Duration::from_secs(10 * 60);
/// Switch requests arriving this soon after a switch settled were sent before it and share it.
const JOIN_GRACE: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VpnGateServer {
    pub host_name: String,
    pub ip: Ipv4Addr,
    pub port: u16,
    pub score: u64,
    pub academic: bool,
    pub config_text: String,
}

pub fn is_academic(ip: Ipv4Addr) -> bool {
    u32::from(ip) & ACADEMIC_MASK == ACADEMIC_NET
}

/// Parses the `api/iphone` CSV. Rows that are not Japanese, not TCP, or whose config this
/// client cannot use are skipped one by one; the rest of the list still counts.
pub fn parse_server_list(csv: &str) -> Vec<VpnGateServer> {
    let mut lines = csv.lines().map(str::trim).filter(|l| !l.is_empty());
    let Some(header) = lines.find(|l| l.starts_with("#HostName")) else {
        return Vec::new();
    };
    let columns: Vec<&str> = header.trim_start_matches('#').split(',').collect();
    let index = |name: &str| columns.iter().position(|c| *c == name);
    let (Some(host_i), Some(score_i), Some(country_i)) =
        (index("HostName"), index("Score"), index("CountryShort"))
    else {
        return Vec::new();
    };
    if columns.last() != Some(&"OpenVPN_ConfigData_Base64") {
        return Vec::new();
    }
    // Free-text columns such as Operator may hold commas, so only the columns before the
    // first of them are read from the front, and the config is always the last field.
    let front = host_i.max(score_i).max(country_i);
    let mut servers = Vec::new();
    for row in lines {
        if row.starts_with('*') {
            continue;
        }
        let fields: Vec<&str> = row.split(',').collect();
        if fields.len() < columns.len() || fields.len() <= front {
            continue;
        }
        if fields[country_i] != VPNGATE_COUNTRY {
            continue;
        }
        let Ok(score) = fields[score_i].parse::<u64>() else {
            continue;
        };
        let Some(server) = decode_server(fields[host_i], score, fields[fields.len() - 1]) else {
            continue;
        };
        // A server listed twice keeps its best score.
        match servers
            .iter_mut()
            .find(|s: &&mut VpnGateServer| s.ip == server.ip)
        {
            Some(known) if known.score >= server.score => {}
            Some(known) => *known = server,
            None => servers.push(server),
        }
    }
    servers
}

fn decode_server(host_name: &str, score: u64, config_b64: &str) -> Option<VpnGateServer> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(config_b64)
        .ok()?;
    let config_text = String::from_utf8(bytes).ok()?;
    let config = OvpnConfig::parse(&config_text).ok()?;
    let IpAddr::V4(ip) = config.remote.ip() else {
        return None;
    };
    // Anyone can list a server: never let an entry aim the daemon at this Mac, the LAN or
    // the tailnet.
    if crate::guard::is_disallowed_public_dest_ip(IpAddr::V4(ip)) || config.remote.port() == 0 {
        return None;
    }
    Some(VpnGateServer {
        host_name: host_name.to_string(),
        ip,
        port: config.remote.port(),
        score,
        academic: is_academic(ip),
        config_text,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    AuthFailed,
    Unreachable,
    NoTraffic,
    /// The site still refused us through this server.
    Blocked,
}

/// Which servers are resting after a failure, and until when.
#[derive(Default)]
pub struct FailureBook {
    resting: HashMap<Ipv4Addr, (Instant, FailureKind)>,
    /// A site refused an academic server: it may block the whole university range, so
    /// home-line servers go first until then.
    academic_demoted_until: Option<Instant>,
}

impl FailureBook {
    pub fn note_failure(&mut self, ip: Ipv4Addr, kind: FailureKind, now: Instant) {
        let rest = match kind {
            FailureKind::Blocked => BLOCKED_COOLDOWN,
            FailureKind::AuthFailed | FailureKind::Unreachable | FailureKind::NoTraffic => {
                SHORT_COOLDOWN
            }
        };
        let until = now + rest;
        // A short failure never cuts a longer rest short.
        if self
            .resting
            .get(&ip)
            .is_none_or(|(known, _)| *known < until)
        {
            self.resting.insert(ip, (until, kind));
        }
        if kind == FailureKind::Blocked && is_academic(ip) {
            self.academic_demoted_until = Some(now + BLOCKED_COOLDOWN);
        }
    }

    /// Clears the server's own rest; a demoted academic tier stays demoted.
    pub fn note_success(&mut self, ip: Ipv4Addr) {
        self.resting.remove(&ip);
    }

    /// A new network may reach servers the old one could not.
    fn forget_network_failures(&mut self) {
        self.resting.retain(|_, (_, kind)| {
            !matches!(kind, FailureKind::Unreachable | FailureKind::NoTraffic)
        });
    }

    fn is_resting(&self, ip: Ipv4Addr, now: Instant) -> bool {
        self.resting.get(&ip).is_some_and(|(until, _)| now < *until)
    }

    fn academic_demoted(&self, now: Instant) -> bool {
        self.academic_demoted_until.is_some_and(|until| now < until)
    }
}

/// Servers to try, best first: resting ones dropped; academic before home-line (unless a
/// site blocked an academic server lately); within a tier the last good server, then score.
pub fn rank(
    servers: &[VpnGateServer],
    book: &FailureBook,
    last_good: Option<Ipv4Addr>,
    now: Instant,
) -> Vec<VpnGateServer> {
    let academic_first = !book.academic_demoted(now);
    let mut ranked: Vec<VpnGateServer> = servers
        .iter()
        .filter(|s| !book.is_resting(s.ip, now))
        .cloned()
        .collect();
    ranked.sort_by_key(|s| {
        (
            s.academic != academic_first,
            Some(s.ip) != last_good,
            std::cmp::Reverse(s.score),
        )
    });
    ranked
}

/// Tries `candidates` in order until one connects; every failure goes into `book`.
pub async fn connect_first<T, F, Fut>(
    candidates: Vec<VpnGateServer>,
    book: &mut FailureBook,
    mut connect: F,
) -> Result<(VpnGateServer, T), String>
where
    F: FnMut(VpnGateServer) -> Fut,
    Fut: Future<Output = Result<T, FailureKind>>,
{
    for server in candidates {
        match connect(server.clone()).await {
            Ok(value) => return Ok((server, value)),
            Err(kind) => book.note_failure(server.ip, kind, Instant::now()),
        }
    }
    Err(NO_SERVER.to_string())
}

/// Handshake, start the tunnel, then prove it carries traffic. Each outcome goes to the
/// daemon log, so a slow or failing round can be read back.
async fn try_server(server: VpnGateServer) -> Result<TunnelExit, FailureKind> {
    let result = connect_and_check(&server).await;
    match &result {
        Ok(_) => eprintln!(
            "saetgild: VPN Gate {} ({}) connected",
            server.host_name, server.ip
        ),
        Err((kind, reason)) => eprintln!(
            "saetgild: VPN Gate {} ({}) failed, {kind:?}: {reason}",
            server.host_name, server.ip
        ),
    }
    result.map_err(|(kind, _)| kind)
}

async fn connect_and_check(server: &VpnGateServer) -> Result<TunnelExit, (FailureKind, String)> {
    let unreachable = |err: String| (FailureKind::Unreachable, err);
    let config = OvpnConfig::parse(&server.config_text).map_err(unreachable)?;
    let tunnel = ovpn::connect(&config, HANDSHAKE_TIMEOUT)
        .await
        .map_err(|err| {
            let kind = if ovpn::is_auth_failure(&err) {
                FailureKind::AuthFailed
            } else {
                FailureKind::Unreachable
            };
            (kind, err)
        })?;
    let exit = TunnelExit::start_ovpn(tunnel).map_err(unreachable)?;
    match exit.connect(HEALTH_TARGET, HEALTH_TIMEOUT).await {
        Ok(_) => Ok(exit),
        Err(err) => {
            exit.shutdown();
            Err((FailureKind::NoTraffic, err.to_string()))
        }
    }
}

// ---------------------------------------------------------------------------
// Server list download and cache
// ---------------------------------------------------------------------------

/// The list from a fresh cache, else from VPN Gate (cached on success), else from a stale
/// cache. `None` when no usable list exists anywhere.
async fn load_servers(cache_path: &Path, url: &str) -> Option<Vec<VpnGateServer>> {
    let cached = || {
        let text = std::fs::read_to_string(cache_path).ok()?;
        Some(parse_server_list(&text)).filter(|list| !list.is_empty())
    };
    let fresh = std::fs::metadata(cache_path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age < LIST_MAX_AGE);
    if fresh {
        if let Some(list) = cached() {
            return Some(list);
        }
    }
    if let Ok(text) = fetch_list(url).await {
        let list = parse_server_list(&text);
        if !list.is_empty() {
            if let Err(err) = write_cache(cache_path, &text) {
                eprintln!("saetgild: VPN Gate list cache not saved: {err}");
            }
            return Some(list);
        }
    }
    cached()
}

fn write_cache(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    let result = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut file| {
            // `mode` only applies to a new file; a leftover one keeps its own.
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            file.write_all(text.as_bytes())
        })
        .and_then(|()| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Downloads the list with the system `curl`: www.vpngate.net only offers TLS 1.2 CBC
/// suites, which rustls does not implement, and macOS curl does. `-q` keeps `~/.curlrc` out;
/// curl is killed if the download is cancelled. Tests also allow `http://`.
async fn fetch_list(url: &str) -> Result<String, String> {
    let protocols = if cfg!(test) { "=https,http" } else { "=https" };
    let output = tokio::process::Command::new("/usr/bin/curl")
        .args(["-q", "--silent", "--show-error", "--fail", "--globoff"])
        .args([
            "--proto",
            protocols,
            "--connect-timeout",
            "10",
            "--max-time",
        ])
        .arg(LIST_TIMEOUT.as_secs().to_string())
        .arg("--max-filesize")
        .arg(LIST_MAX_BYTES.to_string())
        .args(["--header", "Accept-Encoding: identity", "--", url])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("curl: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "curl: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout).map_err(|_| "server list is not UTF-8".to_string())
}

// ---------------------------------------------------------------------------
// Slot
// ---------------------------------------------------------------------------

/// What the app shows for VPN Gate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VpnGateStatus {
    /// `"off"`, `"connecting"`, `"up"` or `"error"`.
    pub state: &'static str,
    /// Host name of the server in use, if any.
    pub server: String,
    pub academic: bool,
    pub error: String,
}

impl VpnGateStatus {
    fn with_state(state: &'static str) -> Self {
        VpnGateStatus {
            state,
            server: String::new(),
            academic: false,
            error: String::new(),
        }
    }

    fn error(message: &str) -> Self {
        VpnGateStatus {
            error: message.to_string(),
            ..Self::with_state("error")
        }
    }
}

enum Command {
    /// A site still refused server `ip`; `rotate` already dropped it.
    Rotate {
        ip: Ipv4Addr,
        kind: FailureKind,
    },
    NetworkChanged,
}

struct Manager {
    task: tokio::task::JoinHandle<()>,
    commands: mpsc::UnboundedSender<Command>,
}

/// A server switch `rotate` started: the up count it waits to pass, and when it settled.
#[derive(Clone, Copy)]
struct Switch {
    ups: u64,
    settled_at: Option<Instant>,
}

struct SlotState {
    /// Bumped on every start and stop; a manager only commits under its own generation.
    generation: u64,
    manager: Option<Manager>,
    running: Option<(TunnelExit, VpnGateServer)>,
    status: VpnGateStatus,
    /// Servers that came up so far.
    ups: u64,
    switch: Option<Switch>,
}

impl SlotState {
    /// The switch in progress, if any, has an outcome now (a server or an error).
    fn settle_switch(&mut self) {
        if let Some(switch) = self.switch.as_mut() {
            switch.settled_at.get_or_insert_with(Instant::now);
        }
    }
}

struct Shared {
    state: Mutex<SlotState>,
    /// `(ups, state)` after every change, for [`VpnGateSlot::wait_until_up_after`].
    progress: watch::Sender<(u64, &'static str)>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, SlotState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn publish(&self, st: &SlotState) {
        self.progress.send_replace((st.ups, st.status.state));
    }

    /// Runs `f` only if the slot still belongs to `generation`.
    fn commit(&self, generation: u64, f: impl FnOnce(&mut SlotState)) -> bool {
        let mut st = self.lock();
        if st.generation != generation {
            return false;
        }
        f(&mut st);
        self.publish(&st);
        true
    }
}

/// Keeps one VPN Gate server connected while `vpngate_exit_enabled` is on.
pub struct VpnGateSlot {
    cache_path: PathBuf,
    list_url: String,
    shared: Arc<Shared>,
}

impl Drop for VpnGateSlot {
    fn drop(&mut self) {
        self.sync(false);
    }
}

impl VpnGateSlot {
    pub fn for_config(config_path: &Path) -> Self {
        Self::with_list_url(config_path, LIST_URL)
    }

    pub(crate) fn with_list_url(config_path: &Path, list_url: &str) -> Self {
        let dir = config_path.parent().unwrap_or(Path::new("."));
        VpnGateSlot {
            cache_path: dir.join("vpngate").join("servers.csv"),
            list_url: list_url.to_string(),
            shared: Arc::new(Shared {
                state: Mutex::new(SlotState {
                    generation: 0,
                    manager: None,
                    running: None,
                    status: VpnGateStatus::with_state("off"),
                    ups: 0,
                    switch: None,
                }),
                progress: watch::channel((0, "off")).0,
            }),
        }
    }

    /// Starts or stops the slot; repeated calls with the same value do nothing.
    /// Must run inside the Tokio runtime.
    pub fn sync(&self, enabled: bool) {
        let mut st = self.shared.lock();
        if enabled == st.manager.is_some() {
            return;
        }
        st.generation += 1;
        st.switch = None;
        if let Some((tunnel, _)) = st.running.take() {
            tunnel.shutdown();
        }
        if let Some(manager) = st.manager.take() {
            manager.task.abort();
        }
        if !enabled {
            st.status = VpnGateStatus::with_state("off");
            self.shared.publish(&st);
            return;
        }
        st.status = VpnGateStatus::with_state("connecting");
        self.shared.publish(&st);
        let (commands, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(manage(
            self.shared.clone(),
            st.generation,
            self.cache_path.clone(),
            self.list_url.clone(),
            rx,
        ));
        st.manager = Some(Manager { task, commands });
    }

    /// Whether VPN Gate is the chosen server, connected or not.
    pub fn is_on(&self) -> bool {
        self.shared.lock().manager.is_some()
    }

    /// The tunnel through the current server, while there is one.
    pub fn current(&self) -> Option<TunnelExit> {
        self.shared
            .lock()
            .running
            .as_ref()
            .map(|(tunnel, _)| tunnel.clone())
    }

    pub fn status(&self) -> VpnGateStatus {
        self.shared.lock().status.clone()
    }

    /// The network changed: reconnect, current server first.
    pub fn network_changed(&self) {
        if let Some(manager) = &self.shared.lock().manager {
            let _ = manager.commands.send(Command::NetworkChanged);
        }
    }

    /// Drops the current server because a site still refused it, and starts connecting to
    /// the next. Returns the up count [`Self::wait_until_up_after`] waits past, or `None`
    /// when no VPN Gate server is in use. Requests made while a switch is under way, or
    /// within a few seconds after it settled (sent before it), share that switch.
    pub fn rotate(&self, kind: FailureKind) -> Option<u64> {
        let mut st = self.shared.lock();
        if let Some(switch) = st.switch {
            if switch.settled_at.is_none_or(|at| at.elapsed() < JOIN_GRACE) {
                return Some(switch.ups);
            }
        }
        let (tunnel, server) = st.running.take()?;
        tunnel.shutdown();
        let ups = st.ups;
        st.switch = Some(Switch {
            ups,
            settled_at: None,
        });
        st.status = VpnGateStatus::with_state("connecting");
        if let Some(manager) = &st.manager {
            let _ = manager.commands.send(Command::Rotate {
                ip: server.ip,
                kind,
            });
        }
        self.shared.publish(&st);
        Some(ups)
    }

    /// Waits until a server comes up after `ups` (from [`Self::rotate`]); false as soon as
    /// the slot reports an error or is switched off.
    pub async fn wait_until_up_after(&self, ups: u64, timeout: Duration) -> bool {
        let mut rx = self.shared.progress.subscribe();
        tokio::time::timeout(timeout, async {
            loop {
                let (now_ups, state) = *rx.borrow_and_update();
                if now_ups > ups {
                    return true;
                }
                if matches!(state, "error" | "off") || rx.changed().await.is_err() {
                    return false;
                }
            }
        })
        .await
        .unwrap_or(false)
    }
}

/// What ended a wait: time ran out, a command came, or the slot was dropped.
enum Wake {
    Timeout,
    Command(Command),
    Closed,
}

async fn next_command(commands: &mut mpsc::UnboundedReceiver<Command>, wait: Duration) -> Wake {
    match tokio::time::timeout(wait, commands.recv()).await {
        Err(_) => Wake::Timeout,
        Ok(Some(command)) => Wake::Command(command),
        Ok(None) => Wake::Closed,
    }
}

/// A site refused `ip` even through the tunnel: rest it and stop preferring it.
fn note_refused(
    book: &mut FailureBook,
    last_good: &mut Option<Ipv4Addr>,
    ip: Ipv4Addr,
    kind: FailureKind,
) {
    book.note_failure(ip, kind, Instant::now());
    if *last_good == Some(ip) {
        *last_good = None;
    }
}

/// Connects, watches the server, and replaces it when it fails, until aborted.
async fn manage(
    shared: Arc<Shared>,
    generation: u64,
    cache_path: PathBuf,
    list_url: String,
    mut commands: mpsc::UnboundedReceiver<Command>,
) {
    let mut book = FailureBook::default();
    let mut last_good: Option<Ipv4Addr> = None;
    loop {
        if !shared.commit(generation, |st| {
            st.status = VpnGateStatus::with_state("connecting")
        }) {
            return;
        }
        // Every wait below also takes commands: a refused server is noted wherever the
        // request lands, and a network change restarts the round on the new network.
        let step = tokio::select! {
            servers = load_servers(&cache_path, &list_url) => Ok(servers),
            command = commands.recv() => Err(command),
        };
        let servers = match step {
            Ok(Some(servers)) => servers,
            Ok(None) => {
                let committed = shared.commit(generation, |st| {
                    st.status = VpnGateStatus::error(LIST_UNAVAILABLE);
                    st.settle_switch();
                });
                if !committed {
                    return;
                }
                match next_command(&mut commands, RETRY_AFTER).await {
                    Wake::Closed => return,
                    Wake::Command(Command::NetworkChanged) => book.forget_network_failures(),
                    Wake::Command(Command::Rotate { ip, kind }) => {
                        note_refused(&mut book, &mut last_good, ip, kind)
                    }
                    Wake::Timeout => {}
                }
                continue;
            }
            Err(None) => return,
            Err(Some(Command::NetworkChanged)) => {
                book.forget_network_failures();
                continue;
            }
            Err(Some(Command::Rotate { ip, kind })) => {
                note_refused(&mut book, &mut last_good, ip, kind);
                continue;
            }
        };
        let candidates: Vec<VpnGateServer> = rank(&servers, &book, last_good, Instant::now())
            .into_iter()
            .take(TRIES_PER_ROUND)
            .collect();
        let step = tokio::select! {
            result = connect_first(candidates, &mut book, try_server) => Ok(result),
            command = commands.recv() => Err(command),
        };
        let attempt = match step {
            Ok(attempt) => attempt,
            Err(None) => return,
            // The network changed mid-round: start over on the new one.
            Err(Some(Command::NetworkChanged)) => {
                book.forget_network_failures();
                continue;
            }
            Err(Some(Command::Rotate { ip, kind })) => {
                note_refused(&mut book, &mut last_good, ip, kind);
                continue;
            }
        };
        let (server, tunnel) = match attempt {
            Ok(found) => found,
            Err(message) => {
                let committed = shared.commit(generation, |st| {
                    st.status = VpnGateStatus::error(&message);
                    st.settle_switch();
                });
                if !committed {
                    return;
                }
                match next_command(&mut commands, RETRY_AFTER).await {
                    Wake::Closed => return,
                    Wake::Command(Command::NetworkChanged) => book.forget_network_failures(),
                    Wake::Command(Command::Rotate { ip, kind }) => {
                        note_refused(&mut book, &mut last_good, ip, kind)
                    }
                    Wake::Timeout => {}
                }
                continue;
            }
        };
        book.note_success(server.ip);
        last_good = Some(server.ip);
        let committed = shared.commit(generation, |st| {
            st.status = VpnGateStatus {
                state: "up",
                server: server.host_name.clone(),
                academic: server.academic,
                error: String::new(),
            };
            st.running = Some((tunnel.clone(), server.clone()));
            st.ups += 1;
            st.settle_switch();
        });
        if !committed {
            tunnel.shutdown();
            return;
        }
        let connected_at = Instant::now();
        loop {
            match next_command(&mut commands, MONITOR_EVERY).await {
                Wake::Closed => {
                    tunnel.shutdown();
                    return;
                }
                Wake::Timeout => {
                    if tunnel.status().state == "up" {
                        continue;
                    }
                    if connected_at.elapsed() < STABLE_SESSION {
                        book.note_failure(server.ip, FailureKind::NoTraffic, Instant::now());
                    }
                }
                // Same server first: the old path is gone, not the server.
                Wake::Command(Command::NetworkChanged) => book.forget_network_failures(),
                Wake::Command(Command::Rotate { ip, kind }) => {
                    note_refused(&mut book, &mut last_good, ip, kind);
                }
            }
            break;
        }
        tunnel.shutdown();
        let still_ours = shared.commit(generation, |st| {
            if st.running.as_ref().is_some_and(|(_, s)| s.ip == server.ip) {
                st.running = None;
            }
        });
        if !still_ours {
            return;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const HEADER: &str = "#HostName,IP,Score,Ping,Speed,CountryLong,CountryShort,NumVpnSessions,Uptime,TotalUsers,TotalTraffic,LogType,Operator,Message,OpenVPN_ConfigData_Base64";

    pub(crate) fn config(ip: &str, proto: &str) -> String {
        format!(
            "client\ndev tun\nproto {proto}\nremote {ip} 443\ncipher AES-128-CBC\nauth SHA1\n\
             <ca>\n-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n</ca>\n\
             <cert>\n-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n</cert>\n\
             <key>\n-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n</key>\n"
        )
    }

    pub(crate) fn row(host: &str, ip: &str, score: u64, country: &str, config_b64: &str) -> String {
        format!(
            "{host},{ip},{score},10,1000000,Japan,{country},5,1000,100,1000,2weeks,\
             Daiyuu Nobori, Japan. Academic Use Only.,Welcome, everyone,{config_b64}"
        )
    }

    pub(crate) fn csv(rows: &[String]) -> String {
        format!("*vpn_servers\r\n{HEADER}\r\n{}\r\n*\r\n", rows.join("\r\n"))
    }

    fn b64(text: &str) -> String {
        base64::engine::general_purpose::STANDARD.encode(text)
    }

    pub(crate) fn server(host: &str, ip: [u8; 4], score: u64) -> VpnGateServer {
        let ip = Ipv4Addr::from(ip);
        VpnGateServer {
            host_name: host.to_string(),
            ip,
            port: 443,
            score,
            academic: is_academic(ip),
            config_text: config(&ip.to_string(), "tcp"),
        }
    }

    fn hosts(list: &[VpnGateServer]) -> Vec<&str> {
        list.iter().map(|s| s.host_name.as_str()).collect()
    }

    #[test]
    fn parse_skips_udp_bad_base64_and_non_jp() {
        let text = csv(&[
            row(
                "uni",
                "219.100.37.10",
                100,
                "JP",
                &b64(&config("219.100.37.10", "tcp")),
            ),
            row(
                "home",
                "126.1.2.3",
                900,
                "JP",
                &b64(&config("126.1.2.3", "tcp-client")),
            ),
            row(
                "udp",
                "126.1.2.4",
                900,
                "JP",
                &b64(&config("126.1.2.4", "udp")),
            ),
            row(
                "korea",
                "1.2.3.4",
                900,
                "KR",
                &b64(&config("1.2.3.4", "tcp")),
            ),
            row("broken", "126.1.2.5", 900, "JP", "@@not base64@@"),
            "truncated,row".to_string(),
        ]);
        let servers = parse_server_list(&text);
        assert_eq!(hosts(&servers), ["uni", "home"]);
        assert!(servers[0].academic);
        assert!(!servers[1].academic);
        assert_eq!(servers[1].ip, Ipv4Addr::new(126, 1, 2, 3));
        assert_eq!((servers[1].port, servers[1].score), (443, 900));
    }

    #[test]
    fn academic_range_is_219_100_36_slash_22() {
        assert!(is_academic(Ipv4Addr::new(219, 100, 36, 0)));
        assert!(is_academic(Ipv4Addr::new(219, 100, 39, 255)));
        assert!(!is_academic(Ipv4Addr::new(219, 100, 40, 1)));
        assert!(!is_academic(Ipv4Addr::new(219, 100, 35, 255)));
    }

    #[test]
    fn rank_puts_academic_first_then_score() {
        let list = [
            server("home", [126, 0, 0, 1], 900),
            server("uni", [219, 100, 37, 1], 10),
        ];
        let ranked = rank(&list, &FailureBook::default(), None, Instant::now());
        assert_eq!(hosts(&ranked), ["uni", "home"]);
    }

    #[test]
    fn rank_skips_cooldown_and_prefers_last_good() {
        let now = Instant::now();
        let a = server("a", [219, 100, 37, 1], 5);
        let b = server("b", [219, 100, 37, 2], 50);
        let c = server("c", [219, 100, 37, 3], 500);
        let home = server("home", [126, 0, 0, 1], 900);
        let list = [home, b, c.clone(), a.clone()];
        let mut book = FailureBook::default();
        book.note_failure(c.ip, FailureKind::AuthFailed, now - Duration::from_secs(60));
        assert_eq!(
            hosts(&rank(&list, &book, Some(a.ip), now)),
            ["a", "b", "home"]
        );
        let later = now + Duration::from_secs(31 * 60);
        assert_eq!(
            hosts(&rank(&list, &book, Some(a.ip), later)),
            ["a", "c", "b", "home"]
        );
        book.note_failure(a.ip, FailureKind::NoTraffic, later);
        book.note_success(a.ip);
        assert_eq!(hosts(&rank(&list, &book, Some(a.ip), later))[0], "a");
    }

    #[test]
    fn blocked_on_academic_demotes_whole_academic_tier() {
        let now = Instant::now();
        let a = server("a", [219, 100, 37, 1], 50);
        let b = server("b", [219, 100, 37, 2], 40);
        let home = server("home", [126, 0, 0, 1], 10);
        let list = [a.clone(), b, home];
        let mut book = FailureBook::default();
        book.note_failure(a.ip, FailureKind::Blocked, now);
        assert_eq!(hosts(&rank(&list, &book, None, now)), ["home", "b"]);
        let later = now + Duration::from_secs(6 * 60 * 60 + 60);
        assert_eq!(hosts(&rank(&list, &book, None, later)), ["a", "b", "home"]);
    }

    #[test]
    fn blocked_on_home_line_does_not_demote_academic() {
        let now = Instant::now();
        let home = server("home", [126, 0, 0, 1], 900);
        let list = [home.clone(), server("uni", [219, 100, 37, 1], 1)];
        let mut book = FailureBook::default();
        book.note_failure(home.ip, FailureKind::Blocked, now);
        assert_eq!(hosts(&rank(&list, &book, None, now)), ["uni"]);
    }

    #[test]
    fn servers_aimed_at_this_mac_or_the_lan_are_skipped() {
        let text = csv(&[
            row(
                "lan",
                "192.168.1.5",
                900,
                "JP",
                &b64(&config("192.168.1.5", "tcp")),
            ),
            row(
                "loop",
                "127.0.0.1",
                900,
                "JP",
                &b64(&config("127.0.0.1", "tcp")),
            ),
            row(
                "cgnat",
                "100.64.0.9",
                900,
                "JP",
                &b64(&config("100.64.0.9", "tcp")),
            ),
            row(
                "ok",
                "126.1.2.3",
                10,
                "JP",
                &b64(&config("126.1.2.3", "tcp")),
            ),
        ]);
        assert_eq!(hosts(&parse_server_list(&text)), ["ok"]);
    }

    #[test]
    fn duplicate_rows_keep_the_best_score() {
        let text = csv(&[
            row(
                "low",
                "126.1.2.3",
                10,
                "JP",
                &b64(&config("126.1.2.3", "tcp")),
            ),
            row(
                "high",
                "126.1.2.3",
                90,
                "JP",
                &b64(&config("126.1.2.3", "tcp")),
            ),
            row(
                "lower",
                "126.1.2.3",
                50,
                "JP",
                &b64(&config("126.1.2.3", "tcp")),
            ),
        ]);
        assert_eq!(hosts(&parse_server_list(&text)), ["high"]);
    }

    #[test]
    fn short_failure_does_not_shorten_a_block() {
        let now = Instant::now();
        let a = server("a", [126, 0, 0, 1], 5);
        let mut book = FailureBook::default();
        book.note_failure(a.ip, FailureKind::Blocked, now);
        book.note_failure(a.ip, FailureKind::Unreachable, now);
        let after_short_rest = now + SHORT_COOLDOWN + Duration::from_secs(60);
        assert!(rank(&[a], &book, None, after_short_rest).is_empty());
    }

    #[test]
    fn network_change_forgets_only_network_failures() {
        let now = Instant::now();
        let list = [
            server("auth", [126, 0, 0, 1], 1),
            server("gone", [126, 0, 0, 2], 2),
            server("silent", [126, 0, 0, 3], 3),
            server("blocked", [126, 0, 0, 4], 4),
        ];
        let mut book = FailureBook::default();
        book.note_failure(list[0].ip, FailureKind::AuthFailed, now);
        book.note_failure(list[1].ip, FailureKind::Unreachable, now);
        book.note_failure(list[2].ip, FailureKind::NoTraffic, now);
        book.note_failure(list[3].ip, FailureKind::Blocked, now);
        book.forget_network_failures();
        assert_eq!(hosts(&rank(&list, &book, None, now)), ["silent", "gone"]);
    }

    #[tokio::test]
    async fn connect_first_records_failures_and_returns_first_success() {
        let list = vec![
            server("a", [219, 100, 37, 1], 3),
            server("b", [219, 100, 37, 2], 2),
            server("c", [219, 100, 37, 3], 1),
        ];
        let mut book = FailureBook::default();
        let mut answers = vec![
            Err(FailureKind::AuthFailed),
            Err(FailureKind::Unreachable),
            Ok(7),
        ]
        .into_iter();
        let (found, value) = connect_first(list.clone(), &mut book, |_| {
            let answer = answers.next().unwrap();
            async move { answer }
        })
        .await
        .unwrap();
        assert_eq!((found.host_name.as_str(), value), ("c", 7));
        assert_eq!(hosts(&rank(&list, &book, None, Instant::now())), ["c"]);
    }

    #[tokio::test]
    async fn connect_first_all_fail_reports_no_server() {
        let list = vec![
            server("a", [219, 100, 37, 1], 3),
            server("b", [126, 0, 0, 1], 2),
        ];
        let mut book = FailureBook::default();
        let result = connect_first(list, &mut book, |_| async {
            Err::<(), _>(FailureKind::NoTraffic)
        })
        .await;
        assert_eq!(result.unwrap_err(), NO_SERVER);
    }

    #[tokio::test]
    async fn fetch_list_reports_a_closed_port() {
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api/iphone/", closed.local_addr().unwrap());
        drop(closed);
        assert!(fetch_list(&url).await.unwrap_err().starts_with("curl: "));
    }

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("saetgil-{name}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn slot_without_list_or_cache_reports_error() {
        let dir = temp_dir("vg-offline");
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api/iphone/", closed.local_addr().unwrap());
        drop(closed);
        let slot = VpnGateSlot::with_list_url(&dir.join("config.json"), &url);
        slot.sync(true);
        slot.sync(true); // repeated sync keeps the one manager
        let deadline = Instant::now() + Duration::from_secs(2);
        while slot.status().state != "error" && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(slot.status(), VpnGateStatus::error(LIST_UNAVAILABLE));
        assert!(slot.current().is_none());
        slot.sync(false);
        assert_eq!(slot.status().state, "off");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn slot_uses_a_fresh_cache_without_downloading() {
        let dir = temp_dir("vg-cache");
        let text = csv(&[row(
            "uni",
            "219.100.37.10",
            100,
            "JP",
            &b64(&config("219.100.37.10", "tcp")),
        )]);
        write_cache(&dir.join("vpngate/servers.csv"), &text).unwrap();
        let mode = std::fs::metadata(dir.join("vpngate/servers.csv"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let list = load_servers(&dir.join("vpngate/servers.csv"), "http://127.0.0.1:1/").await;
        assert_eq!(hosts(&list.unwrap()), ["uni"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A tunnel that never comes up, standing in for a connected server.
    pub(crate) fn idle_tunnel() -> TunnelExit {
        let conf = "[Interface]\nPrivateKey = yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=\nAddress = 10.2.0.2/32\n[Peer]\nPublicKey = xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=\nEndpoint = 127.0.0.1:1\n";
        TunnelExit::start_wg(crate::wg::WgConfig::parse(conf).unwrap()).unwrap()
    }

    pub(crate) fn connect_for_test(slot: &VpnGateSlot, tunnel: TunnelExit) {
        slot.shared.lock().running = Some((tunnel, server("uni", [219, 100, 37, 1], 1)));
    }

    /// What `manage` commits when a server comes up (or a round fails), for slot tests.
    fn settle_for_test(slot: &VpnGateSlot, status: VpnGateStatus) {
        let mut st = slot.shared.lock();
        if status.state == "up" {
            st.ups += 1;
        }
        st.status = status;
        st.settle_switch();
        slot.shared.publish(&st);
    }

    #[tokio::test]
    async fn concurrent_switch_requests_share_one_switch() {
        let dir = temp_dir("vg-rotate");
        let slot = VpnGateSlot::for_config(&dir.join("config.json"));
        assert_eq!(slot.rotate(FailureKind::Blocked), None, "nothing connected");
        connect_for_test(&slot, idle_tunnel());
        assert_eq!(slot.rotate(FailureKind::Blocked), Some(0));
        assert!(slot.current().is_none(), "the refused server is dropped");
        assert_eq!(slot.status().state, "connecting");
        assert!(!slot.wait_until_up_after(0, Duration::from_millis(50)).await);

        // Another tab's request while the switch runs joins it and drops nothing more.
        connect_for_test(&slot, idle_tunnel());
        assert_eq!(slot.rotate(FailureKind::Blocked), Some(0));
        assert!(slot.current().is_some());

        settle_for_test(&slot, VpnGateStatus::with_state("up"));
        assert!(slot.wait_until_up_after(0, Duration::from_millis(50)).await);
        // A request sent before the new server came up still joins the finished switch.
        assert_eq!(slot.rotate(FailureKind::Blocked), Some(0));
        assert!(slot.wait_until_up_after(0, Duration::from_millis(50)).await);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_block_on_the_new_server_starts_another_switch() {
        let dir = temp_dir("vg-rotate-again");
        let slot = VpnGateSlot::for_config(&dir.join("config.json"));
        connect_for_test(&slot, idle_tunnel());
        assert_eq!(slot.rotate(FailureKind::Blocked), Some(0));
        connect_for_test(&slot, idle_tunnel());
        settle_for_test(&slot, VpnGateStatus::with_state("up"));
        slot.shared.lock().switch.as_mut().unwrap().settled_at =
            Some(Instant::now() - JOIN_GRACE - Duration::from_secs(1));

        assert_eq!(
            slot.rotate(FailureKind::Blocked),
            Some(1),
            "the new server is dropped too"
        );
        assert!(slot.current().is_none());
        // The switch fails: waiters hear it at once instead of timing out.
        settle_for_test(&slot, VpnGateStatus::error(NO_SERVER));
        let started = Instant::now();
        assert!(!slot.wait_until_up_after(1, Duration::from_secs(5)).await);
        assert!(started.elapsed() < Duration::from_secs(1));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Live check against the real list and servers; skipped in CI with the other
    /// `test_live_` tests.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore]
    async fn test_live_vpngate_tunnel_fetches_cloudflare_trace() {
        let text = fetch_list(LIST_URL).await.expect("download server list");
        let servers = parse_server_list(&text);
        let mut book = FailureBook::default();
        let candidates: Vec<_> = rank(&servers, &book, None, Instant::now())
            .into_iter()
            .take(5)
            .collect();
        let (server, exit) = connect_first(candidates, &mut book, try_server)
            .await
            .expect("one of the first five servers connects");
        let trace = ovpn::fetch(&exit, "https://www.cloudflare.com/cdn-cgi/trace")
            .await
            .expect("trace through the server");
        println!("{} ({}): {trace}", server.host_name, server.ip);
        assert!(trace.contains("loc=JP"), "{trace}");
        exit.shutdown();
    }
}
