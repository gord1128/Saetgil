use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Default)]
pub struct SessionMetrics {
    pub proxy_total_conns: AtomicU64,
    pub doh_queries: AtomicU64,
    pub doh_recover_ok: AtomicU64,
    pub doh_recover_fail: AtomicU64,
    pub local_split_ok: AtomicU64,
    pub local_split_fail: AtomicU64,
    pub stage2_ok: AtomicU64,
    pub stage2_fail: AtomicU64,
    pub http_451_ok: AtomicU64,
    pub http_451_fail: AtomicU64,
    /// Plain HTTP answered by the ISP warning redirect, sent to its https:// URL instead.
    pub http_https_upgrade: AtomicU64,
    pub econnrefused: AtomicU64,
    pub tls_rst: AtomicU64,
    pub blackhole_timeout: AtomicU64,
    pub exit_node_active_events: AtomicU64,
    pub exit_unreachable: AtomicU64,
    pub recovery_total_ms: AtomicU64,
    pub exit_node_active: AtomicBool,
    /// Unix ms of the last message from the extension (`ext_ping` and other nm.sock commands).
    pub ext_last_seen_ms: AtomicU64,
    pub ext_version: Mutex<Option<String>>,
    /// Open `subscribe` streams on nm.sock, i.e. live extension native hosts.
    pub nm_subscribers: AtomicUsize,
    /// Unix ms when the last subscribed native host went away.
    pub nm_last_drop_ms: AtomicU64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MetricsSnapshot {
    pub proxy_total_conns: u64,
    pub doh_queries: u64,
    pub doh_recover_ok: u64,
    pub doh_recover_fail: u64,
    pub local_split_ok: u64,
    pub local_split_fail: u64,
    pub stage2_ok: u64,
    pub stage2_fail: u64,
    pub http_451_ok: u64,
    pub http_451_fail: u64,
    #[serde(default)]
    pub http_https_upgrade: u64,
    pub econnrefused: u64,
    pub tls_rst: u64,
    pub blackhole_timeout: u64,
    pub exit_node_active_events: u64,
    pub exit_unreachable: u64,
    pub recovery_total_ms: u64,
    pub exit_node_active: bool,
    pub ext_connected: bool,
    #[serde(default)]
    pub ext_version: Option<String>,
    /// Embedded WireGuard exit: "off" | "connecting" | "up" | "error"; filled in by the daemon.
    #[serde(default)]
    pub wg_exit_state: String,
    #[serde(default)]
    pub wg_last_handshake_secs_ago: Option<u64>,
    #[serde(default)]
    pub wg_exit_error: String,
    /// VPN Gate: "off" | "connecting" | "up" | "error", the server's host name, whether it is
    /// a university server, and the last error; filled in by the daemon.
    #[serde(default)]
    pub vpngate_state: String,
    #[serde(default)]
    pub vpngate_server: String,
    #[serde(default)]
    pub vpngate_academic: bool,
    #[serde(default)]
    pub vpngate_error: String,
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// How long a ping alone keeps the extension counted as connected while its host reconnects.
const EXT_PING_GRACE_MS: u64 = 45_000;

/// Counts one live nm.sock subscription for as long as it is held.
pub struct NmSubscriberGuard(Arc<SessionMetrics>);

impl Drop for NmSubscriberGuard {
    fn drop(&mut self) {
        if self.0.nm_subscribers.fetch_sub(1, Ordering::Relaxed) == 1 {
            self.0.nm_last_drop_ms.store(now_unix_ms(), Ordering::Relaxed);
        }
    }
}

impl SessionMetrics {
    pub fn nm_subscriber(self: &Arc<Self>) -> NmSubscriberGuard {
        self.nm_subscribers.fetch_add(1, Ordering::Relaxed);
        NmSubscriberGuard(self.clone())
    }

    pub fn mark_ext_seen(&self) {
        self.ext_last_seen_ms.store(now_unix_ms(), Ordering::Relaxed);
    }

    pub fn mark_ext_seen_with_version(&self, version: Option<&str>) {
        self.mark_ext_seen();
        let cleaned = version
            .map(str::trim)
            .filter(|v| !v.is_empty() && v.len() <= 64)
            .map(str::to_string);
        *self.ext_version.lock().unwrap_or_else(|e| e.into_inner()) = cleaned;
    }

    pub fn reset_counters(&self) {
        self.proxy_total_conns.store(0, Ordering::Relaxed);
        self.doh_queries.store(0, Ordering::Relaxed);
        self.doh_recover_ok.store(0, Ordering::Relaxed);
        self.doh_recover_fail.store(0, Ordering::Relaxed);
        self.local_split_ok.store(0, Ordering::Relaxed);
        self.local_split_fail.store(0, Ordering::Relaxed);
        self.stage2_ok.store(0, Ordering::Relaxed);
        self.stage2_fail.store(0, Ordering::Relaxed);
        self.http_451_ok.store(0, Ordering::Relaxed);
        self.http_451_fail.store(0, Ordering::Relaxed);
        self.http_https_upgrade.store(0, Ordering::Relaxed);
        self.econnrefused.store(0, Ordering::Relaxed);
        self.tls_rst.store(0, Ordering::Relaxed);
        self.blackhole_timeout.store(0, Ordering::Relaxed);
        self.exit_node_active_events.store(0, Ordering::Relaxed);
        self.exit_unreachable.store(0, Ordering::Relaxed);
        self.recovery_total_ms.store(0, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> MetricsSnapshot {
        // A subscribed native host is the extension itself; a ping only covers the gap while a
        // host reconnects. Pings sent before the last host left do not count: when the
        // extension is removed or disabled its host exits, and it should read as gone at once.
        let last = self.ext_last_seen_ms.load(Ordering::Relaxed);
        let dropped = self.nm_last_drop_ms.load(Ordering::Relaxed);
        let ext_connected = self.nm_subscribers.load(Ordering::Relaxed) > 0
            || (last > 0 && last > dropped && now_unix_ms().saturating_sub(last) <= EXT_PING_GRACE_MS);
        let ext_version = if ext_connected {
            self.ext_version.lock().unwrap_or_else(|e| e.into_inner()).clone()
        } else {
            None
        };
        MetricsSnapshot {
            proxy_total_conns: self.proxy_total_conns.load(Ordering::Relaxed),
            doh_queries: self.doh_queries.load(Ordering::Relaxed),
            doh_recover_ok: self.doh_recover_ok.load(Ordering::Relaxed),
            doh_recover_fail: self.doh_recover_fail.load(Ordering::Relaxed),
            local_split_ok: self.local_split_ok.load(Ordering::Relaxed),
            local_split_fail: self.local_split_fail.load(Ordering::Relaxed),
            stage2_ok: self.stage2_ok.load(Ordering::Relaxed),
            stage2_fail: self.stage2_fail.load(Ordering::Relaxed),
            http_451_ok: self.http_451_ok.load(Ordering::Relaxed),
            http_451_fail: self.http_451_fail.load(Ordering::Relaxed),
            http_https_upgrade: self.http_https_upgrade.load(Ordering::Relaxed),
            econnrefused: self.econnrefused.load(Ordering::Relaxed),
            tls_rst: self.tls_rst.load(Ordering::Relaxed),
            blackhole_timeout: self.blackhole_timeout.load(Ordering::Relaxed),
            exit_node_active_events: self.exit_node_active_events.load(Ordering::Relaxed),
            exit_unreachable: self.exit_unreachable.load(Ordering::Relaxed),
            recovery_total_ms: self.recovery_total_ms.load(Ordering::Relaxed),
            exit_node_active: self.exit_node_active.load(Ordering::Relaxed),
            ext_connected,
            ext_version,
            wg_exit_state: "off".into(),
            wg_last_handshake_secs_ago: None,
            wg_exit_error: String::new(),
            vpngate_state: "off".into(),
            vpngate_server: String::new(),
            vpngate_academic: false,
            vpngate_error: String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ext_version_tracking() {
        let metrics = SessionMetrics::default();
        assert_eq!(metrics.snapshot().ext_version, None);

        metrics.mark_ext_seen_with_version(Some(" 1.0.4 "));
        let snap = metrics.snapshot();
        assert!(snap.ext_connected);
        assert_eq!(snap.ext_version.as_deref(), Some("1.0.4"));

        // Counter reset must not discard the connected extension's reported version.
        metrics.reset_counters();
        assert_eq!(metrics.snapshot().ext_version.as_deref(), Some("1.0.4"));

        // Other commands calling mark_ext_seen() preserve the previously reported version.
        metrics.mark_ext_seen();
        assert_eq!(metrics.snapshot().ext_version.as_deref(), Some("1.0.4"));

        // An ext_ping without a version clears it to None (so an un-versioned older extension is caught).
        metrics.mark_ext_seen_with_version(None);
        assert_eq!(metrics.snapshot().ext_version, None);
    }

    #[test]
    fn test_removed_extension_reads_disconnected_at_once() {
        let metrics = Arc::new(SessionMetrics::default());

        // A live host plus its regular ping.
        let host = metrics.nm_subscriber();
        metrics.mark_ext_seen_with_version(Some("1.0.5"));
        assert!(metrics.snapshot().ext_connected);

        // Removing the extension ends its host; the ping from a moment ago must not keep it connected.
        drop(host);
        let snap = metrics.snapshot();
        assert!(!snap.ext_connected);
        assert_eq!(snap.ext_version, None);

        // A ping after the host left (service worker awake, host reconnecting) still counts.
        std::thread::sleep(std::time::Duration::from_millis(2));
        metrics.mark_ext_seen();
        assert!(metrics.snapshot().ext_connected);

        // Only the last host leaving marks the drop.
        let a = metrics.nm_subscriber();
        let b = metrics.nm_subscriber();
        drop(a);
        assert!(metrics.snapshot().ext_connected);
        drop(b);
        assert!(!metrics.snapshot().ext_connected);
    }
}
