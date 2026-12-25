use crate::config::AppConfig;
use crate::doh::{DohClient, NegativeDnsCache};
use crate::egress::{open_exit_tunnel, Exit, ExitStream, WgSlot};
use crate::guard::{
    classify_local_dns_poisoning, is_disallowed_public_dest_ip, is_excluded_host,
    is_private_or_reserved_non_tailnet_ip, DnsVerdict,
};
use crate::metrics::SessionMetrics;
use crate::recovery_log::RecoveryLog;
use crate::session451::Session451Table;
use crate::tls::{parse_client_hello, split_client_hello_records, MAX_CLIENT_HELLO_TEE};
use crate::vpngate::VpnGateSlot;
use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{lookup_host, TcpListener, TcpStream};
use tokio::sync::{watch, Semaphore};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProxyState {
    pub enabled: bool,
    pub proxy_port: u16,
    pub generation: u64,
    pub config_revision: u64,
}

pub struct ProxyConfig {
    pub doh: Arc<DohClient>,
    pub negative_cache: Arc<NegativeDnsCache>,
    pub session451: Arc<Session451Table>,
    pub metrics: Arc<SessionMetrics>,
    pub split_suffixes: Arc<RwLock<Vec<String>>>,
    pub app_config: Arc<RwLock<AppConfig>>,
    pub cli_sinkhole_ips: Vec<IpAddr>,
    pub test_resolve: HashMap<String, Vec<IpAddr>>,
    pub allow_test_loopback: bool,
    pub known_split_hosts: Arc<SplitHostCache>,
    /// Hosts whose TCP connect recently timed out (IP block); the extension shows it per site.
    pub ip_blocked_hosts: Arc<HostMemory>,
    /// Hosts whose Stage-2 fallback after a connect timeout recently failed; skip retrying
    /// Stage-2 briefly so origin outages do not stall every connection for 15s+.
    pub stage2_fail_hosts: Arc<HostMemory>,
    pub recovery_log: Option<RecoveryLog>,
    pub wg_exit: Arc<WgSlot>,
    pub vpngate: Arc<VpnGateSlot>,
}

impl ProxyConfig {
    fn auto_recover(&self) -> bool {
        self.app_config.read().unwrap().auto_recover
    }

    fn record_recovery(&self, host: &str, trigger: &str, result: &str, started: Instant) {
        let Some(log) = &self.recovery_log else {
            return;
        };
        if self.app_config.read().unwrap().recovery_log_enabled {
            log.record(host, trigger, result, started.elapsed());
        }
    }

    fn sinkhole_ips(&self) -> Vec<IpAddr> {
        let mut out = self.cli_sinkhole_ips.clone();
        for &ip in &self.app_config.read().unwrap().sinkhole_ips {
            if !out.contains(&ip) {
                out.push(ip);
            }
        }
        out
    }

    /// The Stage-2 exit, if any: the WireGuard tunnel while it runs, else the VPN Gate
    /// server while one is connected, else the external proxy. While VPN Gate is chosen but
    /// still connecting there is none: the proxy is not a silent substitute.
    pub fn exit(&self) -> Option<Exit> {
        if let Some(wg) = self.wg_exit.current() {
            return Some(Exit::Tunnel(wg));
        }
        if let Some(tunnel) = self.vpngate.current() {
            return Some(Exit::Tunnel(tunnel));
        }
        if self.vpngate.is_on() {
            return None;
        }
        self.app_config
            .read()
            .unwrap()
            .parse_external_proxy(self.allow_test_loopback)
            .ok()
            .flatten()
            .map(Exit::Proxy)
    }

    /// Destinations a proxied request may reach: anything except private/reserved space
    /// (Tailnet stays allowed; loopback only in test mode).
    fn is_allowed_dest(&self, ip: IpAddr) -> bool {
        (self.allow_test_loopback && ip.is_loopback()) || !is_private_or_reserved_non_tailnet_ip(ip)
    }
}

/// Japan-only services whose page answers 200 while one host behind it refuses other countries,
/// so no status code gives the block away. Only that deciding host goes through the exit: the
/// media hosts accept what it hands out from any address and stay direct.
/// Listed only after checking both sides: refused from Korea, accepted through VPN Gate.
const GEO_GATE_HOSTS: [&str; 3] = [
    "api.radiko.jp",           // radiko: area check and auth token
    "playback.api.streaks.jp", // TVer, Locipo: 403 GEO_RESTRICTED
    "www.telasa.jp",           // TELASA: 403 without a word about the country
];

fn is_geo_gate(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    GEO_GATE_HOSTS.iter().any(|h| h.eq_ignore_ascii_case(host))
}

const KNOWN_SPLIT_TTL: Duration = Duration::from_secs(6 * 60 * 60);
const BLACKHOLE_SPLIT_TTL: Duration = Duration::from_secs(20 * 60);
const PROVISIONAL_SPLIT_TTL: Duration = Duration::from_secs(30);
const MAX_KNOWN_SPLIT_HOSTS: usize = 512;
const MAX_PROMOTED_ZONES: usize = 64;
const ZONE_PROMOTE_THRESHOLD: usize = 2;
const IP_BLOCK_TTL: Duration = Duration::from_secs(10 * 60);
const MAX_IP_BLOCKED_HOSTS: usize = 64;
const STAGE2_FAIL_SKIP_TTL: Duration = Duration::from_secs(30);
const MAX_STAGE2_FAIL_HOSTS: usize = 64;

/// Multi-part country-code second-level labels where a registrable zone takes three labels
/// (e.g. `example.co.kr` rather than `co.kr`).
const MULTI_PART_CC_SLDS: &[&str] = &[
    "co", "or", "go", "ac", "ne", "re", "pe", "hs", "ms", "es", "sc", "kg",
    "com", "net", "org", "edu", "gov", "mil", "nom", "gen", "biz", "info",
    "web", "ltd", "plc", "me", "tv", "nic",
];

/// Shared hosting, CDN, and major multi-tenant domains that must never be zone-promoted.
const SHARED_HOSTING_SUFFIXES: &[&str] = &[
    "googleapis.com",
    "googleusercontent.com",
    "gstatic.com",
    "cloudfront.net",
    "amazonaws.com",
    "akamaized.net",
    "fastly.net",
    "azurewebsites.net",
    "azureedge.net",
    "herokuapp.com",
    "github.io",
    "pages.dev",
    "workers.dev",
    "netlify.app",
    "vercel.app",
    "appspot.com",
    "firebaseapp.com",
    "daumcdn.net",
    "naver.net",
    "kakao.com",
    "cloudflare.com",
    "cloudflare.net",
];

fn normalize_host_key(host: &str) -> String {
    host.trim_end_matches('.').to_ascii_lowercase()
}

fn is_multi_part_cc_sld(sld: &str, tld: &str) -> bool {
    tld.len() == 2 && MULTI_PART_CC_SLDS.contains(&sld)
}

/// Returns the registrable zone eligible for subdomain split promotion, or `None` for IP
/// literals, single labels, bare multi-part ccSLDs, and shared hosting/CDN domains.
pub(crate) fn promotable_zone(host: &str) -> Option<String> {
    let key = normalize_host_key(host);
    if key.is_empty() || key.parse::<IpAddr>().is_ok() {
        return None;
    }
    let labels: Vec<&str> = key.split('.').collect();
    if labels.len() < 2 || labels.iter().any(|l| l.is_empty()) {
        return None;
    }
    let candidate = if labels.len() == 2 {
        if is_multi_part_cc_sld(labels[0], labels[1]) {
            return None;
        }
        key
    } else {
        let len = labels.len();
        if is_multi_part_cc_sld(labels[len - 2], labels[len - 1]) {
            format!("{}.{}.{}", labels[len - 3], labels[len - 2], labels[len - 1])
        } else {
            format!("{}.{}", labels[len - 2], labels[len - 1])
        }
    };
    if SHARED_HOSTING_SUFFIXES.contains(&candidate.as_str()) {
        return None;
    }
    Some(candidate)
}

fn is_active_at(expires_at: SystemTime, ttl: Duration, now: SystemTime) -> bool {
    expires_at
        .duration_since(now)
        .is_ok_and(|rem| rem > Duration::ZERO && rem <= ttl)
}

#[derive(Clone, Copy)]
struct SplitHostEntry {
    expires_at: SystemTime,
    ttl: Duration,
    provisional: bool,
}

#[derive(Default)]
struct SplitHostState {
    hosts: HashMap<String, SplitHostEntry>,
    zone_hosts: HashMap<String, HashMap<String, SystemTime>>,
    promoted_zones: HashMap<String, SystemTime>,
}

/// Hosts and safe registrable zones whose TLS handshake needed a split ClientHello.
/// Uses wall-clock expiry with backward-jump protection so entries expire cleanly across
/// sleep and never lock permanently after clock steps.
pub struct SplitHostCache {
    state: Mutex<SplitHostState>,
    cap_hosts: usize,
    cap_zones: usize,
}

impl Default for SplitHostCache {
    fn default() -> Self {
        Self::new()
    }
}

impl SplitHostCache {
    pub fn new() -> Self {
        Self::with_caps(MAX_KNOWN_SPLIT_HOSTS, MAX_PROMOTED_ZONES)
    }

    fn with_caps(cap_hosts: usize, cap_zones: usize) -> Self {
        Self {
            state: Mutex::new(SplitHostState::default()),
            cap_hosts,
            cap_zones,
        }
    }

    pub fn contains(&self, host: &str) -> bool {
        self.contains_at(host, SystemTime::now())
    }

    fn contains_at(&self, host: &str, now: SystemTime) -> bool {
        let key = normalize_host_key(host);
        let mut st = self.state.lock().unwrap();
        if let Some(entry) = st.hosts.get(&key).copied() {
            if is_active_at(entry.expires_at, entry.ttl, now) {
                return true;
            }
            st.hosts.remove(&key);
        }
        if let Some(zone) = promotable_zone(&key) {
            if let Some(expires_at) = st.promoted_zones.get(&zone).copied() {
                if is_active_at(expires_at, KNOWN_SPLIT_TTL, now) {
                    return true;
                }
                st.promoted_zones.remove(&zone);
            }
        }
        false
    }

    /// Temporarily marks `host` while an RST split recovery is in flight so sibling
    /// connections opened in parallel avoid eating the same RST. Never overwrites a
    /// confirmed entry.
    pub fn insert_provisional(&self, host: &str) {
        self.insert_provisional_at(host, SystemTime::now());
    }

    fn insert_provisional_at(&self, host: &str, now: SystemTime) {
        let key = normalize_host_key(host);
        let mut st = self.state.lock().unwrap();
        if let Some(existing) = st.hosts.get(&key).copied() {
            if !existing.provisional && is_active_at(existing.expires_at, existing.ttl, now) {
                return;
            }
        }
        Self::evict_host_if_full(&mut st.hosts, &key, self.cap_hosts, now);
        st.hosts.insert(
            key,
            SplitHostEntry {
                expires_at: now + PROVISIONAL_SPLIT_TTL,
                ttl: PROVISIONAL_SPLIT_TTL,
                provisional: true,
            },
        );
    }

    /// Removes a provisional entry when the in-flight split attempt fails.
    pub fn clear_provisional(&self, host: &str) {
        let key = normalize_host_key(host);
        let mut st = self.state.lock().unwrap();
        if st.hosts.get(&key).is_some_and(|e| e.provisional) {
            st.hosts.remove(&key);
        }
    }

    /// Records a host confirmed by an RST split recovery (6h TTL) and promotes its safe
    /// registrable zone once two distinct hosts in that zone have needed RST splitting.
    pub fn insert_rst(&self, host: &str) {
        self.insert_rst_at(host, SystemTime::now());
    }

    fn insert_rst_at(&self, host: &str, now: SystemTime) {
        let key = normalize_host_key(host);
        let mut st = self.state.lock().unwrap();
        Self::insert_rst_locked(&mut st, &key, self.cap_hosts, self.cap_zones, now);
    }

    fn insert_rst_locked(
        st: &mut SplitHostState,
        key: &str,
        cap_hosts: usize,
        cap_zones: usize,
        now: SystemTime,
    ) {
        Self::evict_host_if_full(&mut st.hosts, key, cap_hosts, now);
        st.hosts.insert(
            key.to_string(),
            SplitHostEntry {
                expires_at: now + KNOWN_SPLIT_TTL,
                ttl: KNOWN_SPLIT_TTL,
                provisional: false,
            },
        );
        if let Some(zone) = promotable_zone(key) {
            let distinct = {
                let members = st.zone_hosts.entry(zone.clone()).or_default();
                members.retain(|_, exp| is_active_at(*exp, KNOWN_SPLIT_TTL, now));
                members.insert(key.to_string(), now + KNOWN_SPLIT_TTL);
                members.len()
            };
            if distinct >= ZONE_PROMOTE_THRESHOLD {
                Self::evict_zone_if_full(&mut st.promoted_zones, &zone, cap_zones, now);
                st.promoted_zones.insert(zone, now + KNOWN_SPLIT_TTL);
            }
        }
    }

    /// Records a host that won a blackhole split race (20m TTL). Never promotes a zone
    /// and never shortens a longer confirmed RST entry.
    pub fn insert_blackhole(&self, host: &str) {
        self.insert_blackhole_at(host, SystemTime::now());
    }

    fn insert_blackhole_at(&self, host: &str, now: SystemTime) {
        let key = normalize_host_key(host);
        let expires_at = now + BLACKHOLE_SPLIT_TTL;
        let mut st = self.state.lock().unwrap();
        if let Some(existing) = st.hosts.get(&key).copied() {
            if !existing.provisional
                && is_active_at(existing.expires_at, existing.ttl, now)
                && existing.expires_at >= expires_at
            {
                return;
            }
        }
        Self::evict_host_if_full(&mut st.hosts, &key, self.cap_hosts, now);
        st.hosts.insert(
            key,
            SplitHostEntry {
                expires_at,
                ttl: BLACKHOLE_SPLIT_TTL,
                provisional: false,
            },
        );
    }

    /// Called when an up-front split ClientHello succeeded. Promotes a provisional entry
    /// to a confirmed RST entry, or slides the existing host/zone expiry forward.
    pub fn refresh_confirmed(&self, host: &str) {
        self.refresh_confirmed_at(host, SystemTime::now());
    }

    fn refresh_confirmed_at(&self, host: &str, now: SystemTime) {
        let key = normalize_host_key(host);
        let mut st = self.state.lock().unwrap();
        if let Some(entry) = st.hosts.get(&key).copied() {
            if is_active_at(entry.expires_at, entry.ttl, now) {
                if entry.provisional {
                    Self::insert_rst_locked(&mut st, &key, self.cap_hosts, self.cap_zones, now);
                } else {
                    st.hosts.insert(
                        key,
                        SplitHostEntry {
                            expires_at: now + entry.ttl,
                            ttl: entry.ttl,
                            provisional: false,
                        },
                    );
                }
                return;
            }
            st.hosts.remove(&key);
        }
        if let Some(zone) = promotable_zone(&key) {
            if let Some(expires_at) = st.promoted_zones.get(&zone).copied() {
                if is_active_at(expires_at, KNOWN_SPLIT_TTL, now) {
                    st.promoted_zones.insert(zone, now + KNOWN_SPLIT_TTL);
                } else {
                    st.promoted_zones.remove(&zone);
                }
            }
        }
    }

    /// Forgets `host` and clears any promoted zone it belongs to so a bad promotion
    /// recovers immediately on the next failure.
    pub fn remove(&self, host: &str) {
        let key = normalize_host_key(host);
        let mut st = self.state.lock().unwrap();
        st.hosts.remove(&key);
        if let Some(zone) = promotable_zone(&key) {
            st.promoted_zones.remove(&zone);
            if let Some(members) = st.zone_hosts.get_mut(&zone) {
                members.remove(&key);
                if members.is_empty() {
                    st.zone_hosts.remove(&zone);
                }
            }
        }
    }

    pub fn clear(&self) {
        let mut st = self.state.lock().unwrap();
        st.hosts.clear();
        st.zone_hosts.clear();
        st.promoted_zones.clear();
    }

    fn evict_host_if_full(
        hosts: &mut HashMap<String, SplitHostEntry>,
        key: &str,
        cap: usize,
        now: SystemTime,
    ) {
        if hosts.contains_key(key) || hosts.len() < cap {
            return;
        }
        hosts.retain(|_, e| is_active_at(e.expires_at, e.ttl, now));
        if hosts.len() >= cap {
            if let Some(oldest) = hosts
                .iter()
                .min_by_key(|(_, e)| e.expires_at)
                .map(|(k, _)| k.clone())
            {
                hosts.remove(&oldest);
            }
        }
    }

    fn evict_zone_if_full(
        zones: &mut HashMap<String, SystemTime>,
        zone: &str,
        cap: usize,
        now: SystemTime,
    ) {
        if zones.contains_key(zone) || zones.len() < cap {
            return;
        }
        zones.retain(|_, exp| is_active_at(*exp, KNOWN_SPLIT_TTL, now));
        if zones.len() >= cap {
            if let Some(oldest) = zones
                .iter()
                .min_by_key(|(_, exp)| **exp)
                .map(|(k, _)| k.clone())
            {
                zones.remove(&oldest);
            }
        }
    }
}

/// Hosts remembered for a while, keyed case-insensitively without a trailing dot; the oldest
/// entry is evicted at capacity.
pub struct HostMemory {
    entries: Mutex<HashMap<String, Instant>>,
    ttl: Duration,
    cap: usize,
}

impl HostMemory {
    pub fn ip_blocked() -> Self {
        Self::new(IP_BLOCK_TTL, MAX_IP_BLOCKED_HOSTS)
    }

    pub fn stage2_fail() -> Self {
        Self::new(STAGE2_FAIL_SKIP_TTL, MAX_STAGE2_FAIL_HOSTS)
    }

    fn new(ttl: Duration, cap: usize) -> Self {
        Self { entries: Mutex::new(HashMap::new()), ttl, cap }
    }

    fn key(host: &str) -> String {
        normalize_host_key(host)
    }

    pub fn contains(&self, host: &str) -> bool {
        self.age(host).is_some()
    }

    /// Time since the host was last inserted, if that is within the TTL.
    pub fn age(&self, host: &str) -> Option<Duration> {
        let key = Self::key(host);
        let mut map = self.entries.lock().unwrap();
        match map.get(&key).map(Instant::elapsed) {
            Some(age) if age < self.ttl => Some(age),
            Some(_) => {
                map.remove(&key);
                None
            }
            None => None,
        }
    }

    pub fn insert(&self, host: &str) {
        let key = Self::key(host);
        let mut map = self.entries.lock().unwrap();
        if !map.contains_key(&key) && map.len() >= self.cap {
            if let Some(oldest) = map.iter().min_by_key(|(_, at)| **at).map(|(k, _)| k.clone()) {
                map.remove(&oldest);
            }
        }
        map.insert(key, Instant::now());
    }

    pub fn remove(&self, host: &str) {
        self.entries.lock().unwrap().remove(&Self::key(host));
    }

    pub fn clear(&self) {
        self.entries.lock().unwrap().clear();
    }
}

const HAPPY_EYEBALLS_DELAY: Duration = Duration::from_millis(250);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const SPLIT_PACING: Duration = Duration::from_millis(2);
const SPLIT_RESPONSE_TIMEOUT: Duration = Duration::from_secs(5);
/// A ClientHello that gets no reply at all within this window is treated as blackholed.
const FIRST_BYTE_TIMEOUT: Duration = Duration::from_secs(4);
/// How long to wait for the rest of a ClientHello once its first bytes arrived.
const CLIENT_HELLO_BUFFER_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_HEADER_BYTES: usize = 32 * 1024;
const COPY_BUF_SIZE: usize = 64 * 1024;
/// How long a plain GET/HEAD waits for its response head before relaying it as it comes.
const HTTP_HEAD_PEEK_TIMEOUT: Duration = Duration::from_secs(10);
/// Where Korean ISPs send plain HTTP for a blocked host instead of the origin, as observed:
/// KCSC (`warning.or.kr`), KCOPA copyright blocks (both spellings) and GRAC game-rating
/// blocks. Subdomains count too.
const WARNING_REDIRECT_HOSTS: [&str; 4] =
    ["warning.or.kr", "warninge.kcopa.or.kr", "warning.kcopa.or.kr", "gracwarning.or.kr"];

pub async fn bind_ephemeral_listener() -> io::Result<(TcpListener, u16)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    Ok((listener, port))
}

pub fn spawn_accept_loop(
    listener: TcpListener,
    my_generation: u64,
    mut state_rx: watch::Receiver<ProxyState>,
    config: Arc<ProxyConfig>,
) -> tokio::task::JoinHandle<()> {
    let conn_sem = Arc::new(Semaphore::new(1024));
    tokio::spawn(async move {
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, _)) => {
                            let Ok(permit) = conn_sem.clone().try_acquire_owned() else {
                                drop(stream);
                                continue;
                            };
                            let _ = stream.set_nodelay(true);
                            config.metrics.proxy_total_conns.fetch_add(1, Ordering::Relaxed);
                            let rx = state_rx.clone();
                            let cfg = config.clone();
                            tokio::spawn(async move {
                                let _permit = permit;
                                let _ = handle_connection(stream, my_generation, rx, cfg).await;
                            });
                        }
                        Err(err) => {
                            log_line!("[proxy] accept error: {err}");
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                    }
                }
                changed = state_rx.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let st = *state_rx.borrow();
                    if !st.enabled || st.generation != my_generation {
                        break;
                    }
                }
            }
        }
        drop(listener);
    })
}

async fn wait_for_kill(state_rx: &mut watch::Receiver<ProxyState>, my_generation: u64) {
    loop {
        let st = *state_rx.borrow();
        if !st.enabled || st.generation != my_generation {
            return;
        }
        if state_rx.changed().await.is_err() {
            return;
        }
    }
}

async fn wait_for_kill_or_host(
    state_rx: &mut watch::Receiver<ProxyState>,
    my_generation: u64,
    host_rx: &mut watch::Receiver<u64>,
) {
    tokio::select! {
        _ = wait_for_kill(state_rx, my_generation) => {}
        _ = host_rx.changed() => {}
    }
}

async fn handle_connection(
    client: TcpStream,
    my_generation: u64,
    mut state_rx: watch::Receiver<ProxyState>,
    config: Arc<ProxyConfig>,
) -> io::Result<()> {
    tokio::select! {
        res = handle_inner(client, my_generation, state_rx.clone(), config) => res,
        _ = wait_for_kill(&mut state_rx, my_generation) => Ok(()),
    }
}

async fn handle_inner(
    mut client: TcpStream,
    my_generation: u64,
    mut state_rx: watch::Receiver<ProxyState>,
    config: Arc<ProxyConfig>,
) -> io::Result<()> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end = match tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let n = client.read(&mut tmp).await?;
            if n == 0 {
                return Ok::<Option<usize>, io::Error>(None);
            }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = find_header_end(&buf) {
                return Ok(Some(pos));
            }
            if buf.len() >= MAX_HEADER_BYTES {
                let _ = client
                    .write_all(
                        b"HTTP/1.1 431 Request Header Fields Too Large\r\nConnection: close\r\n\r\n",
                    )
                    .await;
                return Ok(None);
            }
        }
    })
    .await
    {
        Ok(Ok(Some(pos))) => pos,
        Ok(Ok(None)) | Ok(Err(_)) | Err(_) => return Ok(()),
    };

    let header_bytes = &buf[..header_end];
    let leftover = buf[header_end + 4..].to_vec();
    let header_str = std::str::from_utf8(header_bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "non-utf8 request headers"))?;
    let mut lines = header_str.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let version = parts.next().unwrap_or("HTTP/1.1");

    if method.eq_ignore_ascii_case("CONNECT") {
        let Ok((host, port)) = split_host_port(target, 443) else {
            let _ = client
                .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        };
        return handle_connect(client, host, port, leftover, my_generation, state_rx, config).await;
    }

    let Ok((host, port, origin_path)) = parse_http_proxy_target(target) else {
        let _ = client
            .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    };
    if forbidden_ip_literal(&host, &config) {
        let _ = client
            .write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    }
    let excluded = {
        let suffixes = config.split_suffixes.read().unwrap();
        is_excluded_host(&host, &suffixes)
    };

    let mut out = Vec::with_capacity(header_bytes.len() + 64);
    out.extend_from_slice(format!("{method} {origin_path} {version}\r\n").as_bytes());
    let mut has_host = false;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if let Some((name, _)) = line.split_once(':') {
            let lower = name.trim().to_ascii_lowercase();
            if lower == "proxy-connection"
                || lower == "connection"
                || lower == "proxy-authorization"
            {
                continue;
            }
            if lower == "host" {
                has_host = true;
            }
        }
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    if !has_host {
        if (port == 80 || port == 443) && !host.contains(':') {
            out.extend_from_slice(format!("Host: {host}\r\n").as_bytes());
        } else {
            out.extend_from_slice(format!("Host: {host}:{port}\r\n").as_bytes());
        }
    }
    out.extend_from_slice(b"Connection: close\r\n\r\n");
    // The ISP filter answers plain HTTP for a blocked host with its warning redirect, and no Host
    // trick gets past it reliably. HTTPS to the same host does (SNI split), so a body-less request
    // that gets the warning is sent to its https:// URL instead.
    let https_upgrade = !excluded
        && config.auto_recover()
        && (method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD"))
        && host.parse::<IpAddr>().is_err();

    // If host is in active 451 session table and external proxy is configured, tunnel plain HTTP via Stage-2 exit.
    if !excluded && config.session451.is_active(&host) {
        let started = Instant::now();
        if let Some(ext_proxy) = config.exit() {
            if let Some(_slot) = config.session451.try_acquire_exit_slot(&host) {
                if let Some(target_ip) = resolve_verified_public_ip(&host, port, &config, &ext_proxy).await {
                    match open_exit_tunnel(
                        target_ip,
                        port,
                        &ext_proxy,
                        &config.metrics,
                        &config.doh,
                        config.allow_test_loopback,
                    )
                    .await
                    {
                        Ok(mut exit_stream) => {
                            let mut exit_kill = config.session451.subscribe_exit_kill(&host);
                            exit_stream.write_all(&out).await?;
                            if !leftover.is_empty() {
                                exit_stream.write_all(&leftover).await?;
                            }
                            config.metrics.http_451_ok.fetch_add(1, Ordering::Relaxed);
                            if config.session451.mark_recovery_logged(&host) {
                                config.record_recovery(&host, "http_451", "stage2", started);
                            }
                            tokio::select! {
                                _ = tokio::io::copy_bidirectional_with_sizes(&mut client, &mut exit_stream, COPY_BUF_SIZE, COPY_BUF_SIZE) => {}
                                _ = wait_for_kill_or_host(&mut state_rx, my_generation, &mut exit_kill) => {}
                            }
                            return Ok(());
                        }
                        Err(err) => {
                            config.metrics.http_451_fail.fetch_add(1, Ordering::Relaxed);
                            config.record_recovery(&host, "http_451", "fail", started);
                            // Keep visited hosts and target IPs out of world-readable daemon.log.
                            log_line!("saetgild: HTTP 451 exit failed: {err}");
                        }
                    }
                } else {
                    config.record_recovery(&host, "http_451", "fail", started);
                }
            }
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        } else {
            config.record_recovery(&host, "http_451", "fail", started);
        }
    }

    let mut addrs = match resolve_system_addrs(&host, port, &config).await {
        Ok(a) => a,
        Err(_) => {
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        }
    };
    // Same destination policy for every host (blocks loopback/LAN/link-local even on excluded
    // hosts such as localhost or *.local); poisoning gets one DoH retry when recovery is on, and
    // the user's own 0.0.0.0 blocklist answer is respected.
    if !excluded {
        let sys_ips: Vec<IpAddr> = addrs.iter().map(|a| a.ip()).collect();
        // Sinkhole IPs only mean something to recovery; with it off, match CONNECT and use them.
        let sinkholes = if config.auto_recover() { config.sinkhole_ips() } else { Vec::new() };
        match classify_local_dns_poisoning(&sys_ips, &sinkholes, config.allow_test_loopback) {
            DnsVerdict::UserBlocked => {
                let _ = client
                    .write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n")
                    .await;
                return Ok(());
            }
            DnsVerdict::Poisoned => {
                let t0 = Instant::now();
                let recovered = if config.auto_recover() {
                    query_doh_new_addrs(&host, port, &sys_ips, &config).await
                } else {
                    None
                };
                let Some(doh_addrs) = recovered else {
                    config.record_recovery(&host, "http_private", "blocked", t0);
                    let _ = client
                        .write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n")
                        .await;
                    return Ok(());
                };
                config.record_recovery(&host, "http_private", "doh", t0);
                addrs = doh_addrs;
            }
            DnsVerdict::CleanPublic | DnsVerdict::TailnetExcluded => {
                addrs.retain(|a| config.is_allowed_dest(a.ip()));
            }
        }
    } else {
        addrs.retain(|a| config.is_allowed_dest(a.ip()));
    }
    if addrs.is_empty() {
        let _ = client
            .write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    }

    let mut upstream = match connect_happy_eyeballs_addrs_detailed(addrs).await {
        Ok((s, _)) => s,
        Err(failure) => {
            // Stage-2 fallback when the connect failure looks like blocking (refused or silently
            // dropped); offline or unroutable errors would fail through the exit too.
            if !excluded && config.auto_recover() && failure != ConnectFailure::Other {
                if let Some(ext_proxy) = config.exit() {
                    if let Some(target_ip) = resolve_verified_public_ip(&host, port, &config, &ext_proxy).await {
                        if let Ok(mut exit_stream) = open_exit_tunnel(
                            target_ip,
                            port,
                            &ext_proxy,
                            &config.metrics,
                            &config.doh,
                            config.allow_test_loopback,
                        )
                        .await
                        {
                            exit_stream.write_all(&out).await?;
                            if !leftover.is_empty() {
                                exit_stream.write_all(&leftover).await?;
                            }
                            config.metrics.stage2_ok.fetch_add(1, Ordering::Relaxed);
                            let _ = tokio::io::copy_bidirectional_with_sizes(
                                &mut client,
                                &mut exit_stream,
                                COPY_BUF_SIZE,
                                COPY_BUF_SIZE,
                            )
                            .await;
                            return Ok(());
                        }
                        config.metrics.stage2_fail.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        }
    };

    upstream.write_all(&out).await?;
    if !leftover.is_empty() {
        upstream.write_all(&leftover).await?;
    }

    if https_upgrade {
        let head = read_response_head(&mut upstream).await;
        if is_warning_redirect(&head) {
            config.metrics.http_https_upgrade.fetch_add(1, Ordering::Relaxed);
            config.record_recovery(&host, "http_warning", "https_upgrade", Instant::now());
            // No port: whatever plain-HTTP port was filtered, the site's HTTPS is on 443.
            let _ = client
                .write_all(
                    format!(
                        "HTTP/1.1 307 Temporary Redirect\r\nLocation: https://{host}{origin_path}\r\nCache-Control: no-store\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .as_bytes(),
                )
                .await;
            return Ok(());
        }
        client.write_all(&head).await?;
    }

    let _ = tokio::io::copy_bidirectional_with_sizes(
        &mut client,
        &mut upstream,
        COPY_BUF_SIZE,
        COPY_BUF_SIZE,
    )
    .await;
    Ok(())
}

/// Reads until the response head is complete (or EOF, a size cap, or a timeout) and returns
/// every byte read, so the caller can forward it unchanged.
async fn read_response_head(upstream: &mut TcpStream) -> Vec<u8> {
    let mut buf = Vec::with_capacity(4096);
    let _ = tokio::time::timeout(HTTP_HEAD_PEEK_TIMEOUT, async {
        let mut tmp = [0u8; 4096];
        while find_header_end(&buf).is_none() && buf.len() < MAX_HEADER_BYTES {
            match upstream.read(&mut tmp).await {
                Ok(0) | Err(_) => break,
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
            }
        }
    })
    .await;
    buf
}

/// A redirect to an ISP warning page (`WARNING_REDIRECT_HOSTS`) instead of the origin.
fn is_warning_redirect(resp: &[u8]) -> bool {
    let Some(end) = find_header_end(resp) else {
        return false;
    };
    let Ok(head) = std::str::from_utf8(&resp[..end]) else {
        return false;
    };
    let mut lines = head.split("\r\n");
    let mut status = lines.next().unwrap_or("").split_whitespace();
    if !status.next().is_some_and(|v| v.starts_with("HTTP/"))
        || !matches!(status.next(), Some("301" | "302" | "303" | "307" | "308"))
    {
        return false;
    }
    lines
        .filter_map(|l| l.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("location"))
        .is_some_and(|(_, value)| {
            let value = value.trim().to_ascii_lowercase();
            let Some(rest) = value.strip_prefix("http://").or_else(|| value.strip_prefix("https://")) else {
                return false;
            };
            let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
            let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
            let host = host.split(':').next().unwrap_or("").trim_end_matches('.');
            WARNING_REDIRECT_HOSTS
                .iter()
                .any(|w| host == *w || host.strip_suffix(w).is_some_and(|p| p.ends_with('.')))
        })
}

async fn handle_connect(
    mut client: TcpStream,
    host: String,
    port: u16,
    leftover: Vec<u8>,
    my_generation: u64,
    mut state_rx: watch::Receiver<ProxyState>,
    config: Arc<ProxyConfig>,
) -> io::Result<()> {
    if forbidden_ip_literal(&host, &config) {
        let _ = client
            .write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    }
    let excluded = {
        let suffixes = config.split_suffixes.read().unwrap();
        is_excluded_host(&host, &suffixes)
    };

    // Active HTTP 451 session -> Stage-2 external exit directly (with exit_kill watch)
    if !excluded && config.session451.is_active(&host) {
        let started = Instant::now();
        if let Some(ext_proxy) = config.exit() {
            if let Some(_slot) = config.session451.try_acquire_exit_slot(&host) {
                if let Some(target_ip) = resolve_verified_public_ip(&host, port, &config, &ext_proxy).await {
                    match open_exit_tunnel(
                        target_ip,
                        port,
                        &ext_proxy,
                        &config.metrics,
                        &config.doh,
                        config.allow_test_loopback,
                    )
                    .await
                    {
                        Ok(mut exit_stream) => {
                            let mut exit_kill = config.session451.subscribe_exit_kill(&host);
                            client
                                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                                .await?;
                            if !leftover.is_empty() {
                                exit_stream.write_all(&leftover).await?;
                            }
                            config.metrics.http_451_ok.fetch_add(1, Ordering::Relaxed);
                            if config.session451.mark_recovery_logged(&host) {
                                config.record_recovery(&host, "http_451", "stage2", started);
                            }
                            tokio::select! {
                                _ = tokio::io::copy_bidirectional_with_sizes(&mut client, &mut exit_stream, COPY_BUF_SIZE, COPY_BUF_SIZE) => {}
                                _ = wait_for_kill_or_host(&mut state_rx, my_generation, &mut exit_kill) => {}
                            }
                            return Ok(());
                        }
                        Err(err) => {
                            config.metrics.http_451_fail.fetch_add(1, Ordering::Relaxed);
                            config.record_recovery(&host, "http_451", "fail", started);
                            // Keep visited hosts and target IPs out of world-readable daemon.log.
                            log_line!("saetgild: HTTP 451 exit failed: {err}");
                        }
                    }
                } else {
                    config.record_recovery(&host, "http_451", "fail", started);
                }
            }
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        } else {
            config.record_recovery(&host, "http_451", "fail", started);
        }
    }

    let sys_addrs = match resolve_system_addrs(&host, port, &config).await {
        Ok(a) if !a.is_empty() => a,
        _ => {
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        }
    };
    let sys_ips: Vec<IpAddr> = sys_addrs.iter().map(|a| a.ip()).collect();

    let verdict = if excluded {
        DnsVerdict::TailnetExcluded
    } else {
        let sinkholes = config.sinkhole_ips();
        classify_local_dns_poisoning(&sys_ips, &sinkholes, config.allow_test_loopback)
    };
    if verdict == DnsVerdict::UserBlocked {
        // Honour the user's DNS blocklist instead of "recovering" around it.
        let _ = client
            .write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    }

    // Pure Stage-0 path for excluded hosts (Tailnet / Split DNS / LAN / IP literals)
    if excluded || verdict == DnsVerdict::TailnetExcluded {
        // Every host—including excluded ones—must satisfy is_allowed_dest so the proxy never
        // pivots to loopback, LAN, or link-local destinations.
        let direct_addrs: Vec<SocketAddr> = sys_addrs
            .into_iter()
            .filter(|a| config.is_allowed_dest(a.ip()))
            .collect();
        if direct_addrs.is_empty() {
            let _ = client
                .write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        }
        let mut upstream = match connect_happy_eyeballs_addrs(direct_addrs).await {
            Ok((s, _)) => s,
            Err(_) => {
                let _ = client
                    .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                    .await;
                return Ok(());
            }
        };
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
        if !leftover.is_empty() {
            upstream.write_all(&leftover).await?;
        }
        let _ = tokio::io::copy_bidirectional_with_sizes(
            &mut client,
            &mut upstream,
            COPY_BUF_SIZE,
            COPY_BUF_SIZE,
        )
        .await;
        return Ok(());
    }

    if !config.auto_recover() {
        // Without recovery the system answer is used as is, but never a private address.
        let public: Vec<SocketAddr> = sys_addrs
            .into_iter()
            .filter(|a| config.is_allowed_dest(a.ip()))
            .collect();
        if public.is_empty() {
            let _ = client
                .write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        }
        let mut direct_kill = config.session451.subscribe_direct_kill(&host);
        let Ok((mut upstream, _)) = connect_happy_eyeballs_addrs(public).await else {
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            return Ok(());
        };
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
        if !leftover.is_empty() {
            upstream.write_all(&leftover).await?;
        }
        tokio::select! {
            _ = tokio::io::copy_bidirectional_with_sizes(&mut client, &mut upstream, COPY_BUF_SIZE, COPY_BUF_SIZE) => {}
            _ = wait_for_kill_or_host(&mut state_rx, my_generation, &mut direct_kill) => {}
        }
        return Ok(());
    }

    // Rule 1 & Rule 2: Poisoned system DNS -> DoH recovery immediately
    if verdict == DnsVerdict::Poisoned {
        let t0 = Instant::now();
        if let Some(doh_addrs) = query_doh_new_addrs(&host, port, &sys_ips, &config).await {
            if let Ok((upstream, connected_addr)) = connect_happy_eyeballs_addrs(doh_addrs).await {
                config.metrics.doh_recover_ok.fetch_add(1, Ordering::Relaxed);
                config
                    .metrics
                    .recovery_total_ms
                    .fetch_add(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
                config.record_recovery(&host, "dns_poison", "doh", t0);
                return start_tunnel_with_tee(
                    client,
                    upstream,
                    leftover,
                    host,
                    connected_addr,
                    my_generation,
                    state_rx,
                    config,
                    true,
                )
                .await;
            }
        }
        config.metrics.doh_recover_fail.fetch_add(1, Ordering::Relaxed);
        config.record_recovery(&host, "dns_poison", "fail", t0);
        let _ = client
            .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    }

    // CleanPublic: Stage-0 Happy Eyeballs direct connect, minus stray private/`::` records.
    let sys_addrs: Vec<SocketAddr> = sys_addrs
        .into_iter()
        .filter(|a| config.is_allowed_dest(a.ip()))
        .collect();
    // A host whose IP timed out and then worked through the exit moments ago would only time
    // out again: go to the exit directly instead of paying the connect timeout every request.
    // Web ports share the bare host (what the extension asks about); other ports are kept apart
    // so a firewalled side port never sends the site's web traffic to the exit.
    let block_key = if port == 443 || port == 80 { host.clone() } else { format!("{host}:{port}") };
    let mut exit_tried = false;
    let ip_blocked = config.ip_blocked_hosts.contains(&block_key);
    if ip_blocked || is_geo_gate(&host) {
        // A geo gate still answers directly, so a tunnel that is down is not worth waiting for.
        let usable = |exit: &Exit| ip_blocked || !matches!(exit, Exit::Tunnel(t) if t.status().state != "up");
        if let Some(exit) = config.exit().filter(usable) {
            if let Some(target) = sys_addrs.iter().map(|a| a.ip()).find(|ip| exit.accepts(*ip)) {
                exit_tried = true;
                let t0 = Instant::now();
                if let Some(exit_stream) = open_stage2(target, port, &exit, &config).await {
                    let trigger = if ip_blocked { "known_ip_block" } else { "geo_gate" };
                    config.record_recovery(&host, trigger, "stage2", t0);
                    return relay_exit(client, exit_stream, &leftover).await;
                }
            }
        }
    }
    let connect_started = Instant::now();
    let connect_res = connect_happy_eyeballs_addrs_detailed(sys_addrs.clone()).await;
    match connect_res {
        Ok((upstream, connected_addr)) => {
            config.ip_blocked_hosts.remove(&block_key);
            config.stage2_fail_hosts.remove(&block_key);
            start_tunnel_with_tee(
                client,
                upstream,
                leftover,
                host,
                connected_addr,
                my_generation,
                state_rx,
                config,
                false,
            )
            .await
        }
        Err(failure) => {
            // Rule 3: All candidates exhausted with ECONNREFUSED (excluding timeouts)
            if failure == ConnectFailure::AllRefused {
                config.metrics.econnrefused.fetch_add(1, Ordering::Relaxed);
                let t0 = Instant::now();
                let mut doh_ip = None;
                if let Some(doh_addrs) = query_doh_new_addrs(&host, port, &sys_ips, &config).await {
                    doh_ip = doh_addrs.first().map(|a| a.ip());
                    if let Ok((upstream, connected_addr)) =
                        connect_happy_eyeballs_addrs(doh_addrs).await
                    {
                        config.metrics.doh_recover_ok.fetch_add(1, Ordering::Relaxed);
                        config
                            .metrics
                            .recovery_total_ms
                            .fetch_add(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
                        config.record_recovery(&host, "refused", "doh", t0);
                        return start_tunnel_with_tee(
                            client,
                            upstream,
                            leftover,
                            host,
                            connected_addr,
                            my_generation,
                            state_rx,
                            config,
                            true,
                        )
                        .await;
                    }
                    config.metrics.doh_recover_fail.fetch_add(1, Ordering::Relaxed);
                }

                // Stage-2 fallback on ECONNREFUSED when configured: target the DoH address, since
                // the system answer is the one that just refused.
                if let Some(exit) = config.exit() {
                    let target_ip = match doh_ip.filter(|ip| exit.accepts(*ip)) {
                        Some(ip) => Some(ip),
                        None => resolve_verified_public_ip(&host, port, &config, &exit).await,
                    };
                    if let Some(target_ip) = target_ip {
                        if let Some(exit_stream) = open_stage2(target_ip, port, &exit, &config).await {
                            config.record_recovery(&host, "refused", "stage2", t0);
                            return relay_exit(client, exit_stream, &leftover).await;
                        }
                    }
                }
                config.record_recovery(&host, "refused", "fail", t0);
            } else if failure == ConnectFailure::TimedOut {
                // Silently dropped SYNs: the IP itself is blocked, which only an exit gets
                // around; it connects to the same address from abroad. With an exit the host is
                // remembered only once that worked, so a transient outage never pins a healthy
                // site to the exit.
                match config.exit() {
                    Some(exit) if !exit_tried && !config.stage2_fail_hosts.contains(&block_key) => {
                        let target = sys_addrs.iter().map(|a| a.ip()).find(|ip| exit.accepts(*ip));
                        if let Some(target) = target {
                            if let Some(exit_stream) = open_stage2(target, port, &exit, &config).await {
                                // Remembered as soon as the exit answers: the browser opens its
                                // next connections while this one is still in use.
                                config.stage2_fail_hosts.remove(&block_key);
                                config.ip_blocked_hosts.insert(&block_key);
                                config.record_recovery(&host, "connect_fail", "stage2", connect_started);
                                return relay_exit(client, exit_stream, &leftover).await;
                            }
                            config.stage2_fail_hosts.insert(&block_key);
                        }
                    }
                    // The exit already failed for this request (or is cooling down): no retry.
                    Some(_) => {}
                    // Without an exit it is remembered for the extension's notice.
                    None => config.ip_blocked_hosts.insert(&block_key),
                }
                config.record_recovery(&host, "connect_fail", "fail", connect_started);
            }
            // Anything else (offline, or no route: e.g. an IPv6-only probe host such as
            // brunhild.challenges.cloudflare.com on a network without IPv6) says nothing about
            // blocking and nothing was recovered, so it is not a line in the recovery log.
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                .await;
            Ok(())
        }
    }
}

/// Opens a Stage-2 exit tunnel to `target_ip:port`, counting the outcome in stage2_ok/_fail.
async fn open_stage2(target_ip: IpAddr, port: u16, exit: &Exit, config: &ProxyConfig) -> Option<ExitStream> {
    match open_exit_tunnel(target_ip, port, exit, &config.metrics, &config.doh, config.allow_test_loopback).await {
        Ok(stream) => {
            config.metrics.stage2_ok.fetch_add(1, Ordering::Relaxed);
            Some(stream)
        }
        Err(_) => {
            config.metrics.stage2_fail.fetch_add(1, Ordering::Relaxed);
            None
        }
    }
}

/// Answers the CONNECT and relays it through an open exit tunnel.
async fn relay_exit(mut client: TcpStream, mut exit_stream: ExitStream, leftover: &[u8]) -> io::Result<()> {
    client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").await?;
    if !leftover.is_empty() {
        exit_stream.write_all(leftover).await?;
    }
    let _ = tokio::io::copy_bidirectional_with_sizes(&mut client, &mut exit_stream, COPY_BUF_SIZE, COPY_BUF_SIZE).await;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn start_tunnel_with_tee(
    mut client: TcpStream,
    mut upstream: TcpStream,
    leftover: Vec<u8>,
    host: String,
    connected_addr: SocketAddr,
    my_generation: u64,
    mut state_rx: watch::Receiver<ProxyState>,
    config: Arc<ProxyConfig>,
    already_recovered_via_doh: bool,
) -> io::Result<()> {
    let mut direct_kill = config.session451.subscribe_direct_kill(&host);
    client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await?;

    let mut tee_buf = Vec::with_capacity(2048);
    let mut sent_split = false;
    let mut write_failed = false;
    if config.known_split_hosts.contains(&host) {
        let Some(hello) = buffer_client_hello(
            &mut client,
            &mut upstream,
            leftover,
            &mut state_rx,
            my_generation,
            &mut direct_kill,
        )
        .await
        else {
            return Ok(());
        };
        if hello.upstream_closed {
            // The preconnected socket went stale while the browser sat idle: reconnect once.
            match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(connected_addr)).await {
                Ok(Ok(fresh)) => {
                    let _ = fresh.set_nodelay(true);
                    upstream = fresh;
                }
                _ => write_failed = true,
            }
        }
        if !write_failed {
            let split = if hello.server_first {
                None
            } else {
                split_client_hello_records(&hello.bytes)
            };
            let write_res = match split {
                Some((rec1, rec2)) => {
                    sent_split = true;
                    write_split_records(&mut upstream, &rec1, &rec2).await
                }
                None => upstream.write_all(&hello.bytes).await,
            };
            write_failed = write_res.is_err();
        }
        tee_buf = hello.bytes;
    } else if !leftover.is_empty() {
        upstream.write_all(&leftover).await?;
        let take = leftover.len().min(MAX_CLIENT_HELLO_TEE);
        tee_buf.extend_from_slice(&leftover[..take]);
    }

    // The blackhole timer only runs once a complete ClientHello went upstream, so idle
    // preconnected sockets are never torn down. It is skipped when a timeout could only
    // kill a slow but working connection: 0-RTT (never recovered) or no recovery step left.
    let can_escalate =
        !sent_split || !already_recovered_via_doh || config.exit().is_some();
    // A hello already sent split has no race left to run, so it gets the whole race window
    // before the connection is given up on.
    let no_reply_window =
        if sent_split { FIRST_BYTE_TIMEOUT + SPLIT_RESPONSE_TIMEOUT } else { FIRST_BYTE_TIMEOUT };
    let mut hello_seen = false;
    let mut first_byte_deadline = None;
    if let Some((info, _)) = parse_client_hello(&tee_buf) {
        hello_seen = true;
        if can_escalate && !info.has_early_data {
            first_byte_deadline = Some(tokio::time::Instant::now() + no_reply_window);
        }
    }
    let mut cbuf = [0u8; 4096];
    let mut ubuf = [0u8; 8192];
    let mut split_raced = false;

    let blackholed = if write_failed {
        false
    } else {
        loop {
            tokio::select! {
                _ = wait_for_kill_or_host(&mut state_rx, my_generation, &mut direct_kill) => {
                    return Ok(());
                }
                c_res = client.read(&mut cbuf) => {
                    match c_res {
                        Ok(0) | Err(_) => return Ok(()),
                        Ok(n) => {
                            if tee_buf.len() < MAX_CLIENT_HELLO_TEE {
                                let rem = MAX_CLIENT_HELLO_TEE - tee_buf.len();
                                tee_buf.extend_from_slice(&cbuf[..n.min(rem)]);
                                if !hello_seen {
                                    if let Some((info, _)) = parse_client_hello(&tee_buf) {
                                        hello_seen = true;
                                        if can_escalate && !info.has_early_data {
                                            first_byte_deadline =
                                                Some(tokio::time::Instant::now() + no_reply_window);
                                        }
                                    }
                                }
                            }
                            if upstream.write_all(&cbuf[..n]).await.is_err() {
                                break false;
                            }
                        }
                    }
                }
                u_res = upstream.read(&mut ubuf) => {
                    match u_res {
                        Ok(n) if n > 0 => {
                            if sent_split {
                                config.metrics.local_split_ok.fetch_add(1, Ordering::Relaxed);
                                config.known_split_hosts.refresh_confirmed(&host);
                            }
                            drop(tee_buf);
                            return relay_after_first_bytes(
                                client,
                                upstream,
                                &ubuf[..n],
                                &mut state_rx,
                                my_generation,
                                &mut direct_kill,
                            )
                            .await;
                        }
                        Ok(_) | Err(_) => break false,
                    }
                }
                _ = tokio::time::sleep_until(first_byte_deadline.unwrap_or_else(tokio::time::Instant::now)),
                    if first_byte_deadline.is_some() => {
                    config.metrics.blackhole_timeout.fetch_add(1, Ordering::Relaxed);
                    if sent_split {
                        break true;
                    }
                    let t0 = Instant::now();
                    match race_split_hello(&mut client, &mut upstream, &mut tee_buf, connected_addr, &mut ubuf).await {
                        BlackholeRace::Origin(n) => {
                            // Only slow: the server answered the unsplit hello itself.
                            config.record_recovery(&host, "blackhole", "origin", t0);
                            drop(tee_buf);
                            return relay_after_first_bytes(
                                client,
                                upstream,
                                &ubuf[..n],
                                &mut state_rx,
                                my_generation,
                                &mut direct_kill,
                            )
                            .await;
                        }
                        BlackholeRace::Split(split_stream, first) => {
                            drop(upstream);
                            config.metrics.local_split_ok.fetch_add(1, Ordering::Relaxed);
                            config
                                .metrics
                                .recovery_total_ms
                                .fetch_add(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
                            config.known_split_hosts.insert_blackhole(&host);
                            config.record_recovery(&host, "blackhole", "split", t0);
                            drop(tee_buf);
                            return relay_after_first_bytes(
                                client,
                                split_stream,
                                &first,
                                &mut state_rx,
                                my_generation,
                                &mut direct_kill,
                            )
                            .await;
                        }
                        BlackholeRace::ClientGone => return Ok(()),
                        BlackholeRace::Neither => {
                            config.metrics.local_split_fail.fetch_add(1, Ordering::Relaxed);
                            split_raced = true;
                            break true;
                        }
                    }
                }
            }
        }
    };

    drop(upstream);
    if sent_split {
        // The remembered split stopped working for this host: forget it and escalate.
        config.known_split_hosts.remove(&host);
        config.metrics.local_split_fail.fetch_add(1, Ordering::Relaxed);
    }
    let trigger = match (sent_split, blackholed) {
        (true, true) => "known_split_blackhole",
        (true, false) => "known_split_rst",
        (false, true) => "blackhole",
        (false, false) => "rst",
    };
    try_recover_after_rst(
        client,
        tee_buf,
        host,
        connected_addr,
        my_generation,
        state_rx,
        config,
        already_recovered_via_doh,
        sent_split || split_raced,
        trigger,
    )
    .await
}

struct BufferedHello {
    bytes: Vec<u8>,
    /// The server spoke first: not a TLS client-first stream, so relay it unchanged.
    server_first: bool,
    /// The upstream closed while waiting (stale preconnect); the caller reconnects once.
    upstream_closed: bool,
}

/// Reads until a complete ClientHello is buffered (or the stream is clearly not TLS,
/// the tee cap is hit, or the client stalls mid-hello). `None` means the client went away.
/// The upstream is watched without consuming it; once it closes it is not polled again, so
/// a peer that resets every connection cannot cause a reconnect spin while the client idles.
async fn buffer_client_hello(
    client: &mut TcpStream,
    upstream: &mut TcpStream,
    leftover: Vec<u8>,
    state_rx: &mut watch::Receiver<ProxyState>,
    my_generation: u64,
    kill_rx: &mut watch::Receiver<u64>,
) -> Option<BufferedHello> {
    let mut buf = leftover;
    let mut tmp = [0u8; 4096];
    let mut peek_buf = [0u8; 1];
    let mut upstream_closed = false;
    let mut deadline =
        (!buf.is_empty()).then(|| tokio::time::Instant::now() + CLIENT_HELLO_BUFFER_TIMEOUT);
    loop {
        if !buf.is_empty()
            && (buf[0] != 0x16
                || buf.len() >= MAX_CLIENT_HELLO_TEE
                || parse_client_hello(&buf).is_some())
        {
            break;
        }
        tokio::select! {
            _ = wait_for_kill_or_host(state_rx, my_generation, kill_rx) => return None,
            res = client.read(&mut tmp) => match res {
                Ok(0) | Err(_) => return None,
                Ok(n) => {
                    buf.extend_from_slice(&tmp[..n]);
                    deadline.get_or_insert_with(|| tokio::time::Instant::now() + CLIENT_HELLO_BUFFER_TIMEOUT);
                }
            },
            res = upstream.peek(&mut peek_buf), if !upstream_closed => match res {
                Ok(n) if n > 0 => {
                    return Some(BufferedHello { bytes: buf, server_first: true, upstream_closed: false });
                }
                _ => upstream_closed = true,
            },
            _ = tokio::time::sleep_until(deadline.unwrap_or_else(tokio::time::Instant::now)),
                if deadline.is_some() => break,
        }
    }
    Some(BufferedHello {
        bytes: buf,
        server_first: false,
        upstream_closed,
    })
}

async fn write_split_records<S: AsyncWrite + Unpin>(
    stream: &mut S,
    rec1: &[u8],
    rec2: &[u8],
) -> io::Result<()> {
    stream.write_all(rec1).await?;
    stream.flush().await?;
    tokio::time::sleep(SPLIT_PACING).await;
    stream.write_all(rec2).await?;
    stream.flush().await
}

/// Sends `payload` on `stream` and waits for the first response bytes.
async fn probe_first_bytes<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    payload: &[u8],
    buf: &mut [u8],
) -> Option<usize> {
    stream.write_all(payload).await.ok()?;
    stream.flush().await.ok()?;
    read_first_bytes(stream, buf).await
}

/// Like `probe_first_bytes`, but sends the ClientHello split across two TLS records when it can.
async fn probe_first_bytes_split<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    hello: &[u8],
    buf: &mut [u8],
) -> Option<usize> {
    let Some((rec1, rec2)) = split_client_hello_records(hello) else {
        return probe_first_bytes(stream, hello, buf).await;
    };
    write_split_records(stream, &rec1, &rec2).await.ok()?;
    read_first_bytes(stream, buf).await
}

async fn read_first_bytes<S: AsyncRead + Unpin>(stream: &mut S, buf: &mut [u8]) -> Option<usize> {
    match tokio::time::timeout(SPLIT_RESPONSE_TIMEOUT, stream.read(buf)).await {
        Ok(Ok(n)) if n > 0 => Some(n),
        _ => None,
    }
}

async fn relay_after_first_bytes<S: AsyncRead + AsyncWrite + Unpin>(
    mut client: TcpStream,
    mut upstream: S,
    first: &[u8],
    state_rx: &mut watch::Receiver<ProxyState>,
    my_generation: u64,
    kill_rx: &mut watch::Receiver<u64>,
) -> io::Result<()> {
    client.write_all(first).await?;
    client.flush().await?;
    tokio::select! {
        _ = tokio::io::copy_bidirectional_with_sizes(&mut client, &mut upstream, COPY_BUF_SIZE, COPY_BUF_SIZE) => {}
        _ = wait_for_kill_or_host(state_rx, my_generation, kill_rx) => {}
    }
    Ok(())
}

enum BlackholeRace {
    /// The original connection answered: the server was only slow.
    Origin(usize),
    /// The split hello on a fresh connection answered first; holds its first bytes.
    Split(TcpStream, Vec<u8>),
    Neither,
    ClientGone,
}

/// A complete ClientHello got no reply within FIRST_BYTE_TIMEOUT. Rather than dropping that
/// connection (a slow server would then fail outright), keep it and race it against the same
/// hello sent split on a fresh connection to the same IP, for up to SPLIT_RESPONSE_TIMEOUT.
/// A non-0-RTT hello is safe to send twice: the loser is closed before any app data.
///
/// Client bytes arriving meanwhile are only buffered, never written, so no write can stall the
/// race; the winner gets them before relaying. On `Neither` they are appended to `hello` (the
/// tee), which the recovery ladder resends whole.
async fn race_split_hello(
    client: &mut TcpStream,
    upstream: &mut TcpStream,
    hello: &mut Vec<u8>,
    addr: SocketAddr,
    ubuf: &mut [u8],
) -> BlackholeRace {
    let deadline = tokio::time::Instant::now() + SPLIT_RESPONSE_TIMEOUT;
    let records = split_client_hello_records(hello);
    let split = async move {
        let (rec1, rec2) = records?;
        let mut stream = TcpStream::connect(addr).await.ok()?;
        let _ = stream.set_nodelay(true);
        write_split_records(&mut stream, &rec1, &rec2).await.ok()?;
        let mut first = vec![0u8; 8192];
        let n = stream.read(&mut first).await.ok()?;
        (n > 0).then(|| {
            first.truncate(n);
            (stream, first)
        })
    };
    tokio::pin!(split);
    let mut split_done = false;
    let mut origin_alive = true;
    let mut pending = Vec::new();
    let mut cbuf = [0u8; 4096];
    let outcome = loop {
        if split_done && !origin_alive {
            break BlackholeRace::Neither;
        }
        tokio::select! {
            res = &mut split, if !split_done => match res {
                Some((mut stream, first)) => {
                    if pending.is_empty() || stream.write_all(&pending).await.is_ok() {
                        return BlackholeRace::Split(stream, first);
                    }
                    split_done = true;
                }
                None => split_done = true,
            },
            res = upstream.read(ubuf), if origin_alive => match res {
                Ok(n) if n > 0 => {
                    if pending.is_empty() || upstream.write_all(&pending).await.is_ok() {
                        return BlackholeRace::Origin(n);
                    }
                    origin_alive = false;
                }
                _ => origin_alive = false,
            },
            res = client.read(&mut cbuf), if pending.len() < MAX_CLIENT_HELLO_TEE => match res {
                Ok(0) | Err(_) => return BlackholeRace::ClientGone,
                Ok(n) => pending.extend_from_slice(&cbuf[..n]),
            },
            _ = tokio::time::sleep_until(deadline) => break BlackholeRace::Neither,
        }
    };
    hello.extend_from_slice(&pending);
    outcome
}

/// Recovery ladder after a TLS handshake was reset or blackholed:
/// split ClientHello on the same IP (no DNS needed) -> DoH-resolved new IP -> Stage-2 exit.
#[allow(clippy::too_many_arguments)]
async fn try_recover_after_rst(
    client: TcpStream,
    tee_buf: Vec<u8>,
    host: String,
    connected_addr: SocketAddr,
    my_generation: u64,
    mut state_rx: watch::Receiver<ProxyState>,
    config: Arc<ProxyConfig>,
    already_recovered_via_doh: bool,
    split_already_tried: bool,
    // `rst`/`blackhole`, prefixed `known_split_` when the hello had been sent split up front.
    trigger: &'static str,
) -> io::Result<()> {
    let Some((info, _)) = parse_client_hello(&tee_buf) else {
        return Ok(());
    };
    if info.has_early_data {
        return Ok(());
    }

    // A blackhole was already counted by the caller; count resets separately.
    if !trigger.ends_with("blackhole") {
        config.metrics.tls_rst.fetch_add(1, Ordering::Relaxed);
    }
    if config.metrics.exit_node_active.load(Ordering::Relaxed) {
        config
            .metrics
            .exit_node_active_events
            .fetch_add(1, Ordering::Relaxed);
    }

    let t0 = Instant::now();
    let mut ubuf = [0u8; 8192];

    // 1. Split ClientHello on the same IP: defeats SNI DPI without any DNS round trip.
    if !split_already_tried {
        if let Some((rec1, rec2)) = split_client_hello_records(&tee_buf) {
            let provisional = !trigger.ends_with("blackhole");
            if provisional {
                config.known_split_hosts.insert_provisional(&host);
            }
            if let Ok(Ok(mut split_stream)) =
                tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(connected_addr)).await
            {
                let _ = split_stream.set_nodelay(true);
                if write_split_records(&mut split_stream, &rec1, &rec2).await.is_ok() {
                    if let Ok(Ok(n)) =
                        tokio::time::timeout(SPLIT_RESPONSE_TIMEOUT, split_stream.read(&mut ubuf)).await
                    {
                        if n > 0 {
                            config.metrics.local_split_ok.fetch_add(1, Ordering::Relaxed);
                            config
                                .metrics
                                .recovery_total_ms
                                .fetch_add(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
                            config.known_split_hosts.insert_rst(&host);
                            config.record_recovery(&host, trigger, "split", t0);
                            let mut direct_kill = config.session451.subscribe_direct_kill(&host);
                            return relay_after_first_bytes(
                                client,
                                split_stream,
                                &ubuf[..n],
                                &mut state_rx,
                                my_generation,
                                &mut direct_kill,
                            )
                            .await;
                        }
                    }
                }
            }
            if provisional {
                config.known_split_hosts.clear_provisional(&host);
            }
            config.metrics.local_split_fail.fetch_add(1, Ordering::Relaxed);
        }
    }

    // 2. The IP itself may be blocked (or was an ISP warning server): retry on a DoH-resolved
    //    address. Korean blocking often pairs DNS answers with SNI DPI, so send the split form.
    let mut doh_ip = None;
    if !already_recovered_via_doh {
        let prev_ips = vec![connected_addr.ip()];
        if let Some(new_addrs) =
            query_doh_new_addrs(&host, connected_addr.port(), &prev_ips, &config).await
        {
            doh_ip = new_addrs.first().map(|a| a.ip());
            if let Ok((mut upstream2, connected2)) = connect_happy_eyeballs_addrs(new_addrs).await {
                doh_ip = Some(connected2.ip());
                if let Some(n) = probe_first_bytes_split(&mut upstream2, &tee_buf, &mut ubuf).await {
                    config.metrics.doh_recover_ok.fetch_add(1, Ordering::Relaxed);
                    config
                        .metrics
                        .recovery_total_ms
                        .fetch_add(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
                    config.record_recovery(&host, trigger, "doh", t0);
                    let mut direct_kill = config.session451.subscribe_direct_kill(&host);
                    return relay_after_first_bytes(
                        client,
                        upstream2,
                        &ubuf[..n],
                        &mut state_rx,
                        my_generation,
                        &mut direct_kill,
                    )
                    .await;
                }
            }
            config.metrics.doh_recover_fail.fetch_add(1, Ordering::Relaxed);
        }
    }

    // 3. Stage-2 external exit, when configured. Prefer the DoH address: the original one may
    //    be the ISP's warning server.
    if let Some(ext_proxy) = config.exit() {
        let preferred = doh_ip.unwrap_or(connected_addr.ip());
        let target = if ext_proxy.accepts(preferred) {
            preferred
        } else {
            resolve_verified_public_ip(&host, connected_addr.port(), &config, &ext_proxy)
                .await
                .unwrap_or(preferred)
        };
        match open_exit_tunnel(
            target,
            connected_addr.port(),
            &ext_proxy,
            &config.metrics,
            &config.doh,
            config.allow_test_loopback,
        )
        .await
        {
            Ok(mut exit_stream) => {
                if let Some(n) = probe_first_bytes(&mut exit_stream, &tee_buf, &mut ubuf).await {
                    config.metrics.stage2_ok.fetch_add(1, Ordering::Relaxed);
                    config
                        .metrics
                        .recovery_total_ms
                        .fetch_add(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
                    config.record_recovery(&host, trigger, "stage2", t0);
                    let mut exit_kill = config.session451.subscribe_exit_kill(&host);
                    return relay_after_first_bytes(
                        client,
                        exit_stream,
                        &ubuf[..n],
                        &mut state_rx,
                        my_generation,
                        &mut exit_kill,
                    )
                    .await;
                }
                config.metrics.stage2_fail.fetch_add(1, Ordering::Relaxed);
            }
            Err(_) => {
                config.metrics.stage2_fail.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    config.record_recovery(&host, trigger, "fail", t0);
    Ok(())
}

/// Stage-2 target for a host. The exit is used because the direct route failed or is blocked,
/// so the DoH answer wins: system DNS may hold a public ISP warning IP that looks clean. A clean,
/// non-sinkhole system answer is the fallback when DoH is unavailable for this host.
async fn resolve_verified_public_ip(host: &str, port: u16, config: &ProxyConfig, exit: &Exit) -> Option<IpAddr> {
    let acceptable = |ip: IpAddr| {
        ((config.allow_test_loopback && ip.is_loopback()) || !is_disallowed_public_dest_ip(ip)) && exit.accepts(ip)
    };
    if !config.negative_cache.is_negative(host) {
        match config.doh.lookup_public_ips(host).await {
            Ok(ips) => {
                if let Some(ip) = ips.into_iter().find(|ip| acceptable(*ip)) {
                    return Some(ip);
                }
            }
            Err(_) => config.negative_cache.mark_transient_error(host),
        }
    }
    let sinkholes = config.sinkhole_ips();
    resolve_system_addrs(host, port, config)
        .await
        .ok()?
        .into_iter()
        .map(|a| a.ip())
        .find(|ip| acceptable(*ip) && !sinkholes.contains(ip))
}

async fn query_doh_new_addrs(
    host: &str,
    port: u16,
    prev_ips: &[IpAddr],
    config: &ProxyConfig,
) -> Option<Vec<SocketAddr>> {
    if config.negative_cache.is_negative(host) {
        return None;
    }
    config.metrics.doh_queries.fetch_add(1, Ordering::Relaxed);
    let Ok(ips) = config.doh.lookup_public_ips(host).await else {
        config.negative_cache.mark_transient_error(host);
        return None;
    };

    let mut diff: Vec<SocketAddr> = Vec::new();
    for ip in ips {
        if !prev_ips.contains(&ip) {
            diff.push(SocketAddr::new(ip, port));
        }
    }
    if diff.is_empty() {
        config.negative_cache.mark_negative(host);
        None
    } else {
        Some(diff)
    }
}

/// IP literals skip the DNS checks, not the destination policy: a page must not reach
/// loopback/LAN (e.g. `0.0.0.0`, `[::ffff:127.0.0.1]`) through the proxy. Tailnet stays allowed.
fn forbidden_ip_literal(host: &str, config: &ProxyConfig) -> bool {
    host.parse::<IpAddr>().is_ok_and(|ip| !config.is_allowed_dest(ip))
}

async fn resolve_system_addrs(
    host: &str,
    port: u16,
    config: &ProxyConfig,
) -> io::Result<Vec<SocketAddr>> {
    let key = host.trim_end_matches('.').to_ascii_lowercase();
    if let Some(ips) = config.test_resolve.get(&key) {
        return Ok(ips.iter().map(|ip| SocketAddr::new(*ip, port)).collect());
    }
    let resolved: Vec<SocketAddr> = lookup_host((host, port)).await?.collect();
    Ok(resolved)
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn split_host_port(authority: &str, default_port: u16) -> io::Result<(String, u16)> {
    let authority = authority.trim();
    if authority.starts_with('[') {
        let end = authority
            .find(']')
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid IPv6 authority"))?;
        let host = &authority[1..end];
        let rest = &authority[end + 1..];
        let port = if let Some(p) = rest.strip_prefix(':') {
            p.parse::<u16>()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid port"))?
        } else {
            default_port
        };
        return Ok((host.to_string(), port));
    }

    if let Some((h, p)) = authority.rsplit_once(':') {
        if !h.contains(':') {
            let port = p
                .parse::<u16>()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid port"))?
                ;
            return Ok((h.to_string(), port));
        }
    }
    Ok((authority.to_string(), default_port))
}

/// Proxies only receive absolute-form targets. Origin-form (`GET / HTTP/1.1` with a Host
/// header) is a direct request to the proxy port itself and would loop back into it.
fn parse_http_proxy_target(target: &str) -> io::Result<(String, u16, String)> {
    let Some(rest) = target.strip_prefix("http://") else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsupported proxy request target",
        ));
    };
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = split_host_port(authority, 80)?;
    Ok((host, port, path.to_string()))
}

/// RFC 8305 interleaving that keeps the resolver's preferred family first (getaddrinfo already
/// sorted by RFC 6724, so a broken IPv6 route leads with IPv4 and costs no 250 ms stall).
fn interleave_v6_v4(addrs: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let v6_first = addrs.first().is_some_and(SocketAddr::is_ipv6);
    let (v6, v4): (Vec<_>, Vec<_>) = addrs.into_iter().partition(|a| a.is_ipv6());
    let (first, second) = if v6_first { (v6, v4) } else { (v4, v6) };
    let mut ordered = Vec::with_capacity(first.len() + second.len());
    for i in 0..first.len().max(second.len()) {
        if let Some(&a) = first.get(i) {
            ordered.push(a);
        }
        if let Some(&a) = second.get(i) {
            ordered.push(a);
        }
    }
    ordered
}

pub async fn connect_happy_eyeballs_addrs(
    addrs: Vec<SocketAddr>,
) -> io::Result<(TcpStream, SocketAddr)> {
    connect_happy_eyeballs_addrs_detailed(addrs)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::ConnectionRefused, "all addresses failed"))
}

fn spawn_connect_attempt(
    addr: SocketAddr,
    tx: tokio::sync::mpsc::Sender<Result<(TcpStream, SocketAddr), io::ErrorKind>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let res = match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => Ok((stream, addr)),
            Ok(Err(e)) => Err(e.kind()),
            Err(_) => Err(io::ErrorKind::TimedOut),
        };
        let _ = tx.send(res).await;
    })
}

/// Why every candidate address failed to connect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConnectFailure {
    /// Every answering attempt was refused (Rule 3: DoH, then Stage-2).
    AllRefused,
    /// Attempts only timed out: SYNs silently dropped, i.e. the IP is blocked.
    TimedOut,
    /// Anything else, e.g. no route or a mix of failures.
    Other,
}

async fn connect_happy_eyeballs_addrs_detailed(
    addrs: Vec<SocketAddr>,
) -> Result<(TcpStream, SocketAddr), ConnectFailure> {
    if addrs.is_empty() {
        return Err(ConnectFailure::Other);
    }
    if let [addr] = addrs[..] {
        // One candidate: no racing, so no task or channel.
        return match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => {
                let _ = stream.set_nodelay(true);
                Ok((stream, addr))
            }
            Ok(Err(e)) => Err(match e.kind() {
                io::ErrorKind::ConnectionRefused => ConnectFailure::AllRefused,
                io::ErrorKind::TimedOut => ConnectFailure::TimedOut,
                _ => ConnectFailure::Other,
            }),
            Err(_) => Err(ConnectFailure::TimedOut),
        };
    }
    let candidates = interleave_v6_v4(addrs);
    let (tx, mut rx) =
        tokio::sync::mpsc::channel::<Result<(TcpStream, SocketAddr), io::ErrorKind>>(candidates.len());
    let mut handles = Vec::with_capacity(candidates.len());

    handles.push(spawn_connect_attempt(candidates[0], tx.clone()));
    let mut next_idx = 1usize;
    let mut in_flight = 1usize;
    let mut next_attempt_at = tokio::time::Instant::now() + HAPPY_EYEBALLS_DELAY;

    // Unroutable families are ignored; the rest decide the verdict.
    let mut saw_refused = false;
    let mut saw_timeout = false;
    let mut saw_other_error = false;

    while in_flight > 0 || next_idx < candidates.len() {
        tokio::select! {
            Some(res) = rx.recv(), if in_flight > 0 => {
                in_flight -= 1;
                match res {
                    Ok((stream, addr)) => {
                        let _ = stream.set_nodelay(true);
                        for h in handles {
                            h.abort();
                        }
                        return Ok((stream, addr));
                    }
                    Err(kind) => {
                        match kind {
                            io::ErrorKind::ConnectionRefused => saw_refused = true,
                            io::ErrorKind::TimedOut => saw_timeout = true,
                            // An address family this network cannot route (IPv6 on an IPv4-only
                            // Wi-Fi) says nothing about blocking; keep Rule 3 for the rest.
                            io::ErrorKind::NetworkUnreachable
                            | io::ErrorKind::HostUnreachable
                            | io::ErrorKind::AddrNotAvailable => {}
                            _ => saw_other_error = true,
                        }
                        // RFC 8305 §5: immediately advance to the next candidate on failure.
                        if next_idx < candidates.len() {
                            handles.push(spawn_connect_attempt(candidates[next_idx], tx.clone()));
                            next_idx += 1;
                            in_flight += 1;
                            next_attempt_at = tokio::time::Instant::now() + HAPPY_EYEBALLS_DELAY;
                        }
                    }
                }
            }
            _ = tokio::time::sleep_until(next_attempt_at), if next_idx < candidates.len() => {
                handles.push(spawn_connect_attempt(candidates[next_idx], tx.clone()));
                next_idx += 1;
                in_flight += 1;
                next_attempt_at = tokio::time::Instant::now() + HAPPY_EYEBALLS_DELAY;
            }
        }
    }
    Err(match (saw_refused, saw_timeout, saw_other_error) {
        (true, false, false) => ConnectFailure::AllRefused,
        (false, true, false) => ConnectFailure::TimedOut,
        _ => ConnectFailure::Other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_happy_eyeballs_advances_immediately_on_fast_failure() {
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_addr = closed.local_addr().unwrap();
        drop(closed);

        let live = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let live_addr = live.local_addr().unwrap();

        let started = Instant::now();
        let (stream, connected) = connect_happy_eyeballs_addrs(vec![closed_addr, live_addr])
            .await
            .unwrap();
        let elapsed = started.elapsed();
        drop(stream);

        assert_eq!(connected, live_addr);
        assert!(
            elapsed < Duration::from_millis(100),
            "expected immediate fallback without 250ms delay, took {elapsed:?}"
        );
    }

    #[test]
    fn test_proxy_target_requires_absolute_form() {
        let (host, port, path) = parse_http_proxy_target("http://Example.com:8080/a?b").unwrap();
        assert_eq!((host.as_str(), port, path.as_str()), ("Example.com", 8080, "/a?b"));
        assert!(parse_http_proxy_target("/").is_err());
        assert!(parse_http_proxy_target("").is_err());
    }

    #[test]
    fn test_warning_redirect_detection() {
        let resp = |s: &str| format!("{s}\r\n\r\n").into_bytes();
        assert!(is_warning_redirect(&resp("HTTP/1.0 302 Redirect\r\nLocation: http://warning.or.kr")));
        assert!(is_warning_redirect(&resp("HTTP/1.1 301 Moved\r\nlocation: HTTP://Warning.or.kr/i4.html")));
        assert!(is_warning_redirect(&resp("HTTP/1.1 307 X\r\nLocation: https://www.warning.or.kr:80/?a")));
        assert!(is_warning_redirect(&resp("HTTP/1.1 302 Found\r\nLocation: http://warninge.kcopa.or.kr/")));
        assert!(is_warning_redirect(&resp("HTTP/1.1 302 Found\r\nLocation: http://warning.kcopa.or.kr/")));
        assert!(is_warning_redirect(&resp("HTTP/1.1 302 Found\r\nLocation: http://gracwarning.or.kr/")));
        // Look-alikes, other statuses and incomplete heads are the origin's business.
        assert!(!is_warning_redirect(&resp("HTTP/1.1 302 Found\r\nLocation: http://notwarning.or.kr/")));
        assert!(!is_warning_redirect(&resp("HTTP/1.1 302 Found\r\nLocation: http://warning.or.kr.evil.com/")));
        assert!(!is_warning_redirect(&resp("HTTP/1.1 302 Found\r\nLocation: http://www.kcopa.or.kr/")));
        assert!(!is_warning_redirect(&resp("HTTP/1.1 302 Found\r\nLocation: /warning.or.kr")));
        assert!(!is_warning_redirect(&resp("HTTP/1.1 200 OK\r\nLocation: http://warning.or.kr/")));
        assert!(!is_warning_redirect(b"HTTP/1.0 302 Redirect\r\nLocation: http://warning.or.kr\r\n"));
    }

    #[test]
    fn test_host_memory_normalizes_and_evicts_oldest() {
        let hosts = HostMemory::new(Duration::from_secs(60), 4);
        hosts.insert("Blocked.Example.");
        assert!(hosts.contains("blocked.example"));
        hosts.remove("BLOCKED.example");
        assert!(!hosts.contains("blocked.example"));

        hosts.insert("h0.example");
        std::thread::sleep(Duration::from_millis(2));
        for i in 1..4 {
            hosts.insert(&format!("h{i}.example"));
        }
        hosts.insert("newest.example");
        assert!(!hosts.contains("h0.example"), "oldest entry must be evicted at capacity");
        assert!(hosts.contains("h1.example") && hosts.contains("newest.example"));
        hosts.clear();
        assert!(!hosts.contains("newest.example"));
    }

    #[test]
    fn test_split_host_cache_ttls_provisional_and_eviction() {
        let now = SystemTime::now();
        let cache = SplitHostCache::with_caps(3, 2);

        // Provisional lasts 30s and clears cleanly on failure.
        cache.insert_provisional_at("race.example", now);
        assert!(cache.contains_at("race.example", now));
        assert!(!cache.contains_at("race.example", now + PROVISIONAL_SPLIT_TTL));
        cache.clear_provisional("race.example");
        assert!(!cache.contains_at("race.example", now));

        // Confirmed RST entry lasts 6h, is never downgraded by provisional or blackhole,
        // and clear_provisional never removes it.
        cache.insert_rst_at("rst.example", now);
        cache.insert_provisional_at("rst.example", now + Duration::from_secs(1));
        cache.clear_provisional("rst.example");
        assert!(cache.contains_at("rst.example", now + BLACKHOLE_SPLIT_TTL));
        cache.insert_blackhole_at("rst.example", now + Duration::from_secs(1));
        assert!(cache.contains_at("rst.example", now + KNOWN_SPLIT_TTL - Duration::from_secs(1)));
        assert!(!cache.contains_at("rst.example", now + KNOWN_SPLIT_TTL));

        // Backward clock jump treats entries as expired instead of pinning them forever.
        assert!(!cache.contains_at("rst.example", now - Duration::from_secs(3600)));

        // Refreshing a provisional entry promotes it to confirmed (6h).
        cache.insert_provisional_at("promo.example", now);
        cache.refresh_confirmed_at("promo.example", now + Duration::from_secs(1));
        assert!(cache.contains_at("promo.example", now + KNOWN_SPLIT_TTL));

        // Blackhole lasts 20m and never promotes a zone.
        cache.insert_blackhole_at("a.slow.example", now);
        cache.insert_blackhole_at("b.slow.example", now);
        assert!(cache.contains_at("a.slow.example", now + BLACKHOLE_SPLIT_TTL - Duration::from_secs(1)));
        assert!(!cache.contains_at("a.slow.example", now + BLACKHOLE_SPLIT_TTL));
        assert!(!cache.contains_at("c.slow.example", now));

        // Capacity eviction drops the earliest expiring entry first.
        let ev = SplitHostCache::with_caps(2, 2);
        ev.insert_blackhole_at("soon.example", now);
        ev.insert_rst_at("later.example", now);
        ev.insert_rst_at("new.example", now);
        assert!(!ev.contains_at("soon.example", now));
        assert!(ev.contains_at("later.example", now) && ev.contains_at("new.example", now));
    }

    #[test]
    fn test_split_host_cache_promotes_safe_zones_only() {
        let now = SystemTime::now();
        let cache = SplitHostCache::new();

        // Standard registrable zone promotion.
        cache.insert_rst_at("www.tokyomotion.net", now);
        assert!(!cache.contains_at("www33.tokyomotion.net", now));
        cache.insert_rst_at("www49.tokyomotion.net", now);
        assert!(cache.contains_at("www33.tokyomotion.net", now));

        // Apex + subdomain promotes the same zone.
        cache.insert_rst_at("hitomi.la", now);
        cache.insert_rst_at("tagindex.hitomi.la", now);
        assert!(cache.contains_at("master.hitomi.la", now));

        // Failing on a promoted subdomain clears the zone promotion.
        cache.remove("www33.tokyomotion.net");
        assert!(!cache.contains_at("www40.tokyomotion.net", now));

        // Multi-part ccSLD: bare `co.kr` is never promoted; `site.co.kr` is.
        assert_eq!(promotable_zone("co.kr"), None);
        cache.insert_rst_at("a.co.kr", now);
        cache.insert_rst_at("b.co.kr", now);
        assert!(!cache.contains_at("c.co.kr", now));
        cache.insert_rst_at("a.site.co.kr", now);
        cache.insert_rst_at("b.site.co.kr", now);
        assert!(cache.contains_at("c.site.co.kr", now));

        // Shared hosting, CDNs, and IP literals never promote.
        cache.insert_rst_at("a.cloudfront.net", now);
        cache.insert_rst_at("b.cloudfront.net", now);
        assert!(!cache.contains_at("c.cloudfront.net", now));
        cache.insert_rst_at("t1.daumcdn.net", now);
        cache.insert_rst_at("t2.daumcdn.net", now);
        assert!(!cache.contains_at("t3.daumcdn.net", now));
        assert_eq!(promotable_zone("1.2.3.4"), None);
        assert_eq!(promotable_zone("localhost"), None);
    }

    #[tokio::test]
    async fn test_http_451_failure_writes_recovery_log() {
        let dir = std::env::temp_dir().join(format!("saetgil-proxy-451-fail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let log_path = dir.join("recovery.log");
        let session451 = Session451Table::new();
        session451.register("geo.example", Some(60));
        let metrics = Arc::new(SessionMetrics::default());

        let mut test_resolve = HashMap::new();
        test_resolve.insert("geo.example".to_string(), vec![IpAddr::from([127, 0, 0, 1])]);

        let (state_tx, state_rx) = watch::channel(ProxyState {
            enabled: true,
            proxy_port: 0,
            generation: 1,
            config_revision: 0,
        });
        // An idle WireGuard tunnel has no handshake, so open_exit_tunnel fails quickly.
        let vpngate = Arc::new(VpnGateSlot::for_config(&dir.join("config.json")));
        crate::vpngate::tests::connect_for_test(&vpngate, crate::vpngate::tests::idle_tunnel());

        let cfg = Arc::new(ProxyConfig {
            doh: Arc::new(DohClient::new(true, HashMap::new())),
            negative_cache: Arc::new(NegativeDnsCache::new()),
            session451,
            metrics: metrics.clone(),
            split_suffixes: Arc::new(RwLock::new(Vec::new())),
            app_config: Arc::new(RwLock::new(AppConfig::default())),
            cli_sinkhole_ips: Vec::new(),
            test_resolve,
            allow_test_loopback: true,
            known_split_hosts: Arc::new(SplitHostCache::new()),
            ip_blocked_hosts: Arc::new(HostMemory::ip_blocked()),
            stage2_fail_hosts: Arc::new(HostMemory::stage2_fail()),
            recovery_log: Some(RecoveryLog::new(log_path.clone())),
            wg_exit: Arc::new(WgSlot::for_config(&dir.join("config.json"))),
            vpngate,
        });

        let (listener, proxy_port) = bind_ephemeral_listener().await.unwrap();
        let task = spawn_accept_loop(listener, 1, state_rx, cfg);
        let mut s = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
        s.write_all(b"CONNECT geo.example:443 HTTP/1.1\r\nHost: geo.example:443\r\n\r\n")
            .await
            .unwrap();
        let mut buf = [0u8; 256];
        let n = s.read(&mut buf).await.unwrap();
        let resp = String::from_utf8_lossy(&buf[..n]);
        assert!(resp.starts_with("HTTP/1.1 502"), "got {resp:?}");
        assert_eq!(metrics.http_451_fail.load(Ordering::Relaxed), 1);
        let text = std::fs::read_to_string(&log_path).unwrap();
        assert!(
            text.contains("host=geo.example trigger=http_451 result=fail"),
            "unexpected recovery log: {text:?}"
        );
        task.abort();
        drop(state_tx);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn geo_gate_hosts_use_the_exit_and_fall_back_to_direct() {
        // Stands in for both the CONNECT proxy and the origin, and names the role it played.
        async fn serve(listener: TcpListener, name: &'static [u8], is_proxy: bool) {
            while let Ok((mut s, _)) = listener.accept().await {
                let mut buf = [0u8; 512];
                if is_proxy {
                    let _ = s.read(&mut buf).await;
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await;
                }
                let _ = s.read(&mut buf).await;
                let _ = s.write_all(name).await;
            }
        }
        let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin_port = origin.local_addr().unwrap().port();
        let exit = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let exit_port = exit.local_addr().unwrap().port();
        let origin_task = tokio::spawn(serve(origin, b"direct", false));
        let exit_task = tokio::spawn(serve(exit, b"exit", true));

        let dir = std::env::temp_dir().join(format!("saetgil-proxy-geo-gate-{}", std::process::id()));
        let loopback = vec![IpAddr::from([127, 0, 0, 1])];
        let app_config = Arc::new(RwLock::new(AppConfig {
            external_proxy_enabled: true,
            external_proxy_url: format!("http://127.0.0.1:{exit_port}"),
            ..AppConfig::default()
        }));
        let cfg = Arc::new(ProxyConfig {
            doh: Arc::new(DohClient::new(true, HashMap::new())),
            negative_cache: Arc::new(NegativeDnsCache::new()),
            session451: Session451Table::new(),
            metrics: Arc::new(SessionMetrics::default()),
            split_suffixes: Arc::new(RwLock::new(Vec::new())),
            app_config: app_config.clone(),
            cli_sinkhole_ips: Vec::new(),
            test_resolve: HashMap::from([
                ("api.radiko.jp".to_string(), loopback.clone()),
                ("radiko.jp".to_string(), loopback),
            ]),
            allow_test_loopback: true,
            known_split_hosts: Arc::new(SplitHostCache::new()),
            ip_blocked_hosts: Arc::new(HostMemory::ip_blocked()),
            stage2_fail_hosts: Arc::new(HostMemory::stage2_fail()),
            recovery_log: None,
            wg_exit: Arc::new(WgSlot::for_config(&dir.join("config.json"))),
            vpngate: Arc::new(VpnGateSlot::for_config(&dir.join("config.json"))),
        });
        let (_state_tx, state_rx) = watch::channel(ProxyState {
            enabled: true,
            proxy_port: 0,
            generation: 1,
            config_revision: 0,
        });
        let (listener, proxy_port) = bind_ephemeral_listener().await.unwrap();
        let task = spawn_accept_loop(listener, 1, state_rx, cfg);
        let route = |host: &'static str| async move {
            let mut s = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
            s.write_all(format!("CONNECT {host}:{origin_port} HTTP/1.1\r\n\r\nhi").as_bytes()).await.unwrap();
            let mut got = Vec::new();
            tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut got)).await.unwrap().unwrap();
            String::from_utf8(got).unwrap().rsplit("\r\n").next().unwrap().to_string()
        };

        assert_eq!(route("api.radiko.jp").await, "exit");
        assert_eq!(route("API.radiko.jp").await, "exit");
        assert_eq!(route("radiko.jp").await, "direct", "only the deciding host leaves through the exit");

        app_config.write().unwrap().external_proxy_enabled = false;
        assert_eq!(route("api.radiko.jp").await, "direct", "no exit: as before");

        // An exit that refuses connections must not take the site down with it.
        exit_task.abort();
        let _ = exit_task.await;
        app_config.write().unwrap().external_proxy_enabled = true;
        assert_eq!(route("api.radiko.jp").await, "direct");

        task.abort();
        origin_task.abort();
        crate::egress::reset_circuit_breaker();
    }

    #[test]
    fn test_host_memory_age_and_expiry() {
        let hosts = HostMemory::new(Duration::from_millis(50), 4);
        assert!(hosts.age("ip.example").is_none());
        hosts.insert("IP.example.");
        assert!(hosts.age("ip.example").is_some_and(|a| a < Duration::from_millis(50)));
        std::thread::sleep(Duration::from_millis(60));
        assert!(hosts.age("ip.example").is_none(), "expired entries must not be reported");
    }

    #[tokio::test]
    async fn test_excluded_hosts_cannot_reach_loopback_or_private_destinations() {
        let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_port = target.local_addr().unwrap().port();
        let _accept_task = tokio::spawn(async move {
            while let Ok((mut s, _)) = target.accept().await {
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").await;
            }
        });

        let mut test_resolve = HashMap::new();
        test_resolve.insert("localhost".to_string(), vec![IpAddr::from([127, 0, 0, 1])]);
        test_resolve.insert("nas.local".to_string(), vec![IpAddr::from([192, 168, 1, 10])]);
        test_resolve.insert("link.local".to_string(), vec![IpAddr::from([169, 254, 1, 1])]);
        test_resolve.insert("app.corp.internal".to_string(), vec![IpAddr::from([10, 0, 0, 5])]);

        let make_proxy = |allow_test_loopback: bool| {
            let (state_tx, state_rx) = watch::channel(ProxyState {
                enabled: true,
                proxy_port: 0,
                generation: 1,
                config_revision: 0,
            });
            let cfg_dir = std::env::temp_dir().join(format!(
                "saetgil-proxy-sec-{}-{}",
                std::process::id(),
                allow_test_loopback
            ));
            let cfg = Arc::new(ProxyConfig {
                doh: Arc::new(DohClient::new(allow_test_loopback, HashMap::new())),
                negative_cache: Arc::new(NegativeDnsCache::new()),
                session451: Session451Table::new(),
                metrics: Arc::new(SessionMetrics::default()),
                split_suffixes: Arc::new(RwLock::new(vec!["corp.internal".to_string()])),
                app_config: Arc::new(RwLock::new(AppConfig::default())),
                cli_sinkhole_ips: Vec::new(),
                test_resolve: test_resolve.clone(),
                allow_test_loopback,
                known_split_hosts: Arc::new(SplitHostCache::new()),
                ip_blocked_hosts: Arc::new(HostMemory::ip_blocked()),
                stage2_fail_hosts: Arc::new(HostMemory::stage2_fail()),
                recovery_log: None,
                wg_exit: Arc::new(WgSlot::for_config(&cfg_dir.join("config.json"))),
                vpngate: Arc::new(VpnGateSlot::for_config(&cfg_dir.join("config.json"))),
            });
            (state_tx, state_rx, cfg)
        };

        let send_req = |port: u16, req: String| async move {
            let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            s.write_all(req.as_bytes()).await.unwrap();
            let mut buf = [0u8; 512];
            let n = s.read(&mut buf).await.unwrap();
            String::from_utf8_lossy(&buf[..n]).to_string()
        };

        // Hardened mode: allow_test_loopback = false -> every excluded private/loopback host gets 403.
        let (listener, proxy_port) = bind_ephemeral_listener().await.unwrap();
        let (_tx, rx, cfg) = make_proxy(false);
        let task = spawn_accept_loop(listener, 1, rx, cfg);
        for req in [
            format!("CONNECT localhost:{target_port} HTTP/1.1\r\nHost: localhost:{target_port}\r\n\r\n"),
            format!("GET http://localhost:{target_port}/ HTTP/1.1\r\nHost: localhost:{target_port}\r\n\r\n"),
            "CONNECT nas.local:80 HTTP/1.1\r\nHost: nas.local:80\r\n\r\n".to_string(),
            "CONNECT link.local:80 HTTP/1.1\r\nHost: link.local:80\r\n\r\n".to_string(),
            "CONNECT app.corp.internal:80 HTTP/1.1\r\nHost: app.corp.internal:80\r\n\r\n".to_string(),
            "GET http://nas.local/ HTTP/1.1\r\nHost: nas.local\r\n\r\n".to_string(),
        ] {
            let resp = send_req(proxy_port, req.clone()).await;
            assert!(
                resp.starts_with("HTTP/1.1 403"),
                "expected 403 for {req:?}, got {resp:?}"
            );
        }
        task.abort();

        // Bench/test mode: allow_test_loopback = true still permits loopback for tests.
        let (listener_lb, proxy_port_lb) = bind_ephemeral_listener().await.unwrap();
        let (_tx_lb, rx_lb, cfg_lb) = make_proxy(true);
        let task_lb = spawn_accept_loop(listener_lb, 1, rx_lb, cfg_lb);
        let resp_lb = send_req(
            proxy_port_lb,
            format!("CONNECT localhost:{target_port} HTTP/1.1\r\nHost: localhost:{target_port}\r\n\r\n"),
        )
        .await;
        assert!(
            resp_lb.starts_with("HTTP/1.1 200"),
            "expected 200 when allow_test_loopback=true, got {resp_lb:?}"
        );
        task_lb.abort();
    }

    #[tokio::test]
    async fn test_recovery_log_follows_config_switch() {
        let dir = std::env::temp_dir().join(format!("saetgil-proxy-reclog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("recovery.log");
        let cfg = ProxyConfig {
            doh: Arc::new(DohClient::new(true, HashMap::new())),
            negative_cache: Arc::new(NegativeDnsCache::new()),
            session451: Session451Table::new(),
            metrics: Arc::new(SessionMetrics::default()),
            split_suffixes: Arc::new(RwLock::new(Vec::new())),
            app_config: Arc::new(RwLock::new(AppConfig {
                recovery_log_enabled: false,
                ..AppConfig::default()
            })),
            cli_sinkhole_ips: Vec::new(),
            test_resolve: HashMap::new(),
            allow_test_loopback: true,
            known_split_hosts: Arc::new(SplitHostCache::new()),
            ip_blocked_hosts: Arc::new(HostMemory::ip_blocked()),
            stage2_fail_hosts: Arc::new(HostMemory::stage2_fail()),
            recovery_log: Some(RecoveryLog::new(path.clone())),
            wg_exit: Arc::new(WgSlot::for_config(&dir.join("config.json"))),
            vpngate: Arc::new(VpnGateSlot::for_config(&dir.join("config.json"))),
        };

        cfg.record_recovery("off.example", "rst", "split", Instant::now());
        assert!(!path.exists(), "nothing is written while the log is off");

        cfg.app_config.write().unwrap().recovery_log_enabled = true;
        cfg.record_recovery("on.example", "rst", "split", Instant::now());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("host=on.example") && !text.contains("off.example"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn exit_prefers_wireguard_then_vpngate_then_proxy() {
        let dir = std::env::temp_dir().join(format!("saetgil-proxy-exit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("wireguard")).unwrap();
        std::fs::write(
            dir.join("wireguard/exit.conf"),
            "[Interface]\nPrivateKey = yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=\nAddress = 10.2.0.2/32\n[Peer]\nPublicKey = xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=\nEndpoint = 127.0.0.1:1\n",
        )
        .unwrap();
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let list_url = format!("http://{}/", closed.local_addr().unwrap());
        drop(closed);
        let cfg = ProxyConfig {
            doh: Arc::new(DohClient::new(true, HashMap::new())),
            negative_cache: Arc::new(NegativeDnsCache::new()),
            session451: Session451Table::new(),
            metrics: Arc::new(SessionMetrics::default()),
            split_suffixes: Arc::new(RwLock::new(Vec::new())),
            app_config: Arc::new(RwLock::new(AppConfig {
                external_proxy_enabled: true,
                external_proxy_url: "http://127.0.0.1:8080".into(),
                ..AppConfig::default()
            })),
            cli_sinkhole_ips: Vec::new(),
            test_resolve: HashMap::new(),
            allow_test_loopback: true,
            known_split_hosts: Arc::new(SplitHostCache::new()),
            ip_blocked_hosts: Arc::new(HostMemory::ip_blocked()),
            stage2_fail_hosts: Arc::new(HostMemory::stage2_fail()),
            recovery_log: None,
            wg_exit: Arc::new(WgSlot::for_config(&dir.join("config.json"))),
            vpngate: Arc::new(VpnGateSlot::with_list_url(&dir.join("config.json"), &list_url)),
        };
        let tunnel = |exit: Option<Exit>| match exit {
            Some(Exit::Tunnel(tunnel)) => Some(tunnel),
            _ => None,
        };
        let vpngate_tunnel = crate::vpngate::tests::idle_tunnel();
        cfg.vpngate.sync(true);
        crate::vpngate::tests::connect_for_test(&cfg.vpngate, vpngate_tunnel.clone());
        cfg.wg_exit.sync(true).unwrap();
        let wg = cfg.wg_exit.current().unwrap();
        assert!(tunnel(cfg.exit()).is_some_and(|t| t.same_as(&wg)), "WireGuard first");

        cfg.wg_exit.sync(false).unwrap();
        assert!(tunnel(cfg.exit()).is_some_and(|t| t.same_as(&vpngate_tunnel)), "then VPN Gate");

        assert!(cfg.vpngate.rotate(crate::vpngate::FailureKind::Blocked).is_some());
        assert!(cfg.exit().is_none(), "VPN Gate connecting: no fallback to the proxy");

        cfg.vpngate.sync(false);
        assert!(matches!(cfg.exit(), Some(Exit::Proxy(_))), "proxy last");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
