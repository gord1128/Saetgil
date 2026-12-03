use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

const DEFAULT_TTL_SECS: u64 = 600;
const MIN_TTL_SECS: u64 = 2;
const MAX_TTL_SECS: u64 = 600;
const DEFAULT_MAX_CONNS_PER_HOST: usize = 16;

#[derive(Debug, Clone)]
struct Session451Entry {
    ttl: Duration,
    expires_at: Instant,
    active_conns: usize,
    max_conns: usize,
    recovery_logged: bool,
}

pub struct Session451Table {
    entries: Mutex<HashMap<String, Session451Entry>>,
    direct_kill: Mutex<HashMap<String, watch::Sender<u64>>>,
    exit_kill: Mutex<HashMap<String, watch::Sender<u64>>>,
    /// Wakes the reaper when the first entry is registered; it sleeps while the table is empty.
    registered: tokio::sync::Notify,
}

/// Reaper cadence while entries can expire, and the kill-channel GC period while idle.
const REAP_ACTIVE: Duration = Duration::from_millis(500);
const REAP_IDLE: Duration = Duration::from_secs(30);

pub struct ExitSlotGuard {
    table: Arc<Session451Table>,
    host: String,
}

impl Drop for ExitSlotGuard {
    fn drop(&mut self) {
        let mut map = self.table.entries.lock().unwrap();
        if let Some(entry) = map.get_mut(&self.host) {
            entry.active_conns = entry.active_conns.saturating_sub(1);
            let now = Instant::now();
            if now < entry.expires_at {
                entry.expires_at = now + entry.ttl;
            }
        }
    }
}

impl Session451Table {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            entries: Mutex::new(HashMap::new()),
            direct_kill: Mutex::new(HashMap::new()),
            exit_kill: Mutex::new(HashMap::new()),
            registered: tokio::sync::Notify::new(),
        })
    }

    fn norm(host: &str) -> String {
        host.trim().trim_end_matches('.').to_ascii_lowercase()
    }

    pub fn register(&self, host: &str, ttl_secs: Option<u64>) {
        let key = Self::norm(host);
        if key.is_empty() {
            return;
        }
        let ttl = Duration::from_secs(
            ttl_secs
                .unwrap_or(DEFAULT_TTL_SECS)
                .clamp(MIN_TTL_SECS, MAX_TTL_SECS),
        );
        {
            let mut map = self.entries.lock().unwrap();
            let active = map.get(&key).map(|e| e.active_conns).unwrap_or(0);
            map.insert(
                key.clone(),
                Session451Entry {
                    ttl,
                    expires_at: Instant::now() + ttl,
                    active_conns: active,
                    max_conns: DEFAULT_MAX_CONNS_PER_HOST,
                    recovery_logged: false,
                },
            );
        }
        self.registered.notify_one();
        // Immediately terminate all open Stage-0 direct tunnels for this host before ACK.
        Self::bump_signal(&self.direct_kill, &key);
    }

    /// Marks the active registration for `host` as having logged its recovery, returning `true`
    /// only on the first call after `register()`.
    pub fn mark_recovery_logged(&self, host: &str) -> bool {
        let key = Self::norm(host);
        let mut map = self.entries.lock().unwrap();
        let Some(entry) = map.get_mut(&key) else {
            return false;
        };
        if entry.recovery_logged {
            return false;
        }
        entry.recovery_logged = true;
        true
    }

    pub fn unregister(&self, host: &str) {
        let key = Self::norm(host);
        self.entries.lock().unwrap().remove(&key);
        Self::bump_signal(&self.exit_kill, &key);
    }

    pub fn clear_all(&self) {
        let mut entries = self.entries.lock().unwrap();
        let hosts: Vec<String> = entries.keys().cloned().collect();
        entries.clear();
        drop(entries);
        for h in hosts {
            Self::bump_signal(&self.exit_kill, &h);
        }
        let exit_hosts: Vec<String> = self.exit_kill.lock().unwrap().keys().cloned().collect();
        for h in exit_hosts {
            Self::bump_signal(&self.exit_kill, &h);
        }
    }

    pub fn is_active(&self, host: &str) -> bool {
        let key = Self::norm(host);
        let mut map = self.entries.lock().unwrap();
        if let Some(entry) = map.get(&key) {
            if Instant::now() < entry.expires_at {
                return true;
            }
            map.remove(&key);
            drop(map);
            Self::bump_signal(&self.exit_kill, &key);
        }
        false
    }

    pub fn try_acquire_exit_slot(self: &Arc<Self>, host: &str) -> Option<ExitSlotGuard> {
        let key = Self::norm(host);
        let mut map = self.entries.lock().unwrap();
        let entry = map.get_mut(&key)?;
        let now = Instant::now();
        if now >= entry.expires_at {
            map.remove(&key);
            drop(map);
            Self::bump_signal(&self.exit_kill, &key);
            return None;
        }
        if entry.active_conns >= entry.max_conns {
            return None;
        }
        entry.active_conns += 1;
        entry.expires_at = now + entry.ttl;
        Some(ExitSlotGuard {
            table: self.clone(),
            host: key,
        })
    }

    pub fn subscribe_direct_kill(&self, host: &str) -> watch::Receiver<u64> {
        Self::subscribe_signal(&self.direct_kill, &Self::norm(host))
    }

    pub fn subscribe_exit_kill(&self, host: &str) -> watch::Receiver<u64> {
        Self::subscribe_signal(&self.exit_kill, &Self::norm(host))
    }

    pub fn spawn_reaper(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let table = self.clone();
        tokio::spawn(async move {
            loop {
                // No timed wakeups for a table that is almost always empty (no Stage-2 exit).
                if table.entries.lock().unwrap().is_empty() {
                    let _ = tokio::time::timeout(REAP_IDLE, table.registered.notified()).await;
                } else {
                    tokio::time::sleep(REAP_ACTIVE).await;
                }
                table.reap_expired();
                table.prune_unused_kill_channels();
            }
        })
    }

    fn reap_expired(&self) {
        let now = Instant::now();
        let expired: Vec<String> = {
            let mut map = self.entries.lock().unwrap();
            let keys: Vec<String> = map
                .iter()
                .filter(|(_, e)| now >= e.expires_at)
                .map(|(k, _)| k.clone())
                .collect();
            for k in &keys {
                map.remove(k);
            }
            keys
        };
        for k in expired {
            Self::bump_signal(&self.exit_kill, &k);
        }
    }

    fn prune_unused_kill_channels(&self) {
        let active_keys: std::collections::HashSet<String> =
            self.entries.lock().unwrap().keys().cloned().collect();
        self.direct_kill
            .lock()
            .unwrap()
            .retain(|k, tx| tx.receiver_count() > 0 || active_keys.contains(k));
        self.exit_kill
            .lock()
            .unwrap()
            .retain(|k, tx| tx.receiver_count() > 0 || active_keys.contains(k));
    }

    fn subscribe_signal(
        map_mutex: &Mutex<HashMap<String, watch::Sender<u64>>>,
        key: &str,
    ) -> watch::Receiver<u64> {
        let mut map = map_mutex.lock().unwrap();
        map.entry(key.to_string())
            .or_insert_with(|| watch::channel(0).0)
            .subscribe()
    }

    fn bump_signal(map_mutex: &Mutex<HashMap<String, watch::Sender<u64>>>, key: &str) {
        let map = map_mutex.lock().unwrap();
        if let Some(tx) = map.get(key) {
            tx.send_modify(|v| *v += 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_451_direct_kill_and_ttl_expiry() {
        let table = Session451Table::new();
        let _reaper = table.spawn_reaper();

        let direct_rx = table.subscribe_direct_kill("legal.example");
        table.register("legal.example", Some(2));
        assert!(direct_rx.has_changed().unwrap());
        assert!(table.is_active("legal.example"));

        let exit_rx = table.subscribe_exit_kill("legal.example");
        let _slot = table.try_acquire_exit_slot("legal.example").unwrap();
        tokio::time::sleep(Duration::from_millis(2600)).await;
        // The idle reaper was woken by register() and expired the entry on its own.
        assert!(exit_rx.has_changed().unwrap());
        assert!(!table.is_active("legal.example"));
    }

    #[tokio::test]
    async fn test_prune_drops_unused_kill_channels() {
        let table = Session451Table::new();

        let direct_rx = table.subscribe_direct_kill("stale.example");
        let exit_rx = table.subscribe_exit_kill("stale.example");
        let _live = table.subscribe_direct_kill("live.example");
        table.prune_unused_kill_channels();
        assert_eq!(table.direct_kill.lock().unwrap().len(), 2);
        assert_eq!(table.exit_kill.lock().unwrap().len(), 1);

        drop(direct_rx);
        drop(exit_rx);
        table.prune_unused_kill_channels();
        assert_eq!(table.direct_kill.lock().unwrap().keys().collect::<Vec<_>>(), ["live.example"]);
        assert!(table.exit_kill.lock().unwrap().is_empty());
    }

    #[test]
    fn test_default_and_capped_ttl() {
        let table = Session451Table::new();
        table.register("default.example", None);
        table.register("capped.example", Some(9999));
        table.register("min.example", Some(0));

        let map = table.entries.lock().unwrap();
        assert_eq!(map.get("default.example").unwrap().ttl, Duration::from_secs(600));
        assert_eq!(map.get("capped.example").unwrap().ttl, Duration::from_secs(600));
        assert_eq!(map.get("min.example").unwrap().ttl, Duration::from_secs(2));
    }

    #[tokio::test]
    async fn test_sliding_ttl_renewal_on_acquire_and_drop() {
        let table = Session451Table::new();
        table.register("slide.example", Some(2));

        tokio::time::sleep(Duration::from_millis(1100)).await;
        let slot = table.try_acquire_exit_slot("slide.example").unwrap();
        // Acquire pushed expiry to ~2s from now; wait past the original 2s registration window.
        tokio::time::sleep(Duration::from_millis(1100)).await;
        assert!(table.is_active("slide.example"));

        let acquired_deadline = table.entries.lock().unwrap().get("slide.example").unwrap().expires_at;
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(slot);
        let dropped_deadline = table.entries.lock().unwrap().get("slide.example").unwrap().expires_at;
        assert!(dropped_deadline > acquired_deadline);

        // Wait past the previous acquire deadline; drop pushed it forward again.
        tokio::time::sleep(Duration::from_millis(1000)).await;
        assert!(table.is_active("slide.example"));

        // Dropping a slot after the entry has already expired must not resurrect it.
        table.register("expired.example", Some(2));
        let stale_slot = table.try_acquire_exit_slot("expired.example").unwrap();
        tokio::time::sleep(Duration::from_millis(2100)).await;
        assert!(!table.is_active("expired.example"));
        drop(stale_slot);
        assert!(!table.is_active("expired.example"));
    }

    #[test]
    fn test_mark_recovery_logged_once_per_registration() {
        let table = Session451Table::new();
        assert!(!table.mark_recovery_logged("rec.example"));

        table.register("rec.example", Some(60));
        assert!(table.mark_recovery_logged("rec.example"));
        assert!(!table.mark_recovery_logged("rec.example"));
        assert!(!table.mark_recovery_logged("REC.Example."));

        // Sliding acquire and drop preserve the logged flag for the current registration.
        let slot = table.try_acquire_exit_slot("rec.example").unwrap();
        drop(slot);
        assert!(!table.mark_recovery_logged("rec.example"));

        // A fresh registration resets the flag so recovery logs once again.
        table.register("rec.example", Some(60));
        assert!(table.mark_recovery_logged("rec.example"));
        assert!(!table.mark_recovery_logged("rec.example"));
    }
}
