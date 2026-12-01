use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
    pub econnrefused: AtomicU64,
    pub tls_rst: AtomicU64,
    pub blackhole_timeout: AtomicU64,
    pub exit_node_active_events: AtomicU64,
    pub exit_unreachable: AtomicU64,
    pub recovery_total_ms: AtomicU64,
    pub exit_node_active: AtomicBool,
    pub ext_last_seen_unix: AtomicU64,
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
    pub econnrefused: u64,
    pub tls_rst: u64,
    pub blackhole_timeout: u64,
    pub exit_node_active_events: u64,
    pub exit_unreachable: u64,
    pub recovery_total_ms: u64,
    pub exit_node_active: bool,
    pub ext_connected: bool,
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl SessionMetrics {
    pub fn mark_ext_seen(&self) {
        self.ext_last_seen_unix
            .store(now_unix_secs(), Ordering::Relaxed);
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
        self.econnrefused.store(0, Ordering::Relaxed);
        self.tls_rst.store(0, Ordering::Relaxed);
        self.blackhole_timeout.store(0, Ordering::Relaxed);
        self.exit_node_active_events.store(0, Ordering::Relaxed);
        self.exit_unreachable.store(0, Ordering::Relaxed);
        self.recovery_total_ms.store(0, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> MetricsSnapshot {
        let last = self.ext_last_seen_unix.load(Ordering::Relaxed);
        let ext_connected = last > 0 && now_unix_secs().saturating_sub(last) <= 45;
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
            econnrefused: self.econnrefused.load(Ordering::Relaxed),
            tls_rst: self.tls_rst.load(Ordering::Relaxed),
            blackhole_timeout: self.blackhole_timeout.load(Ordering::Relaxed),
            exit_node_active_events: self.exit_node_active_events.load(Ordering::Relaxed),
            exit_unreachable: self.exit_unreachable.load(Ordering::Relaxed),
            recovery_total_ms: self.recovery_total_ms.load(Ordering::Relaxed),
            exit_node_active: self.exit_node_active.load(Ordering::Relaxed),
            ext_connected,
        }
    }
}
