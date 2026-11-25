use crate::guard::is_disallowed_public_dest_ip;
use hickory_resolver::config::{NameServerConfigGroup, ResolverConfig, ResolverOpts};
use hickory_resolver::TokioAsyncResolver;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const NEGATIVE_TTL: Duration = Duration::from_secs(300);

pub struct NegativeDnsCache {
    entries: Mutex<HashMap<String, Instant>>,
}

impl NegativeDnsCache {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
        }
    }

    pub fn is_negative(&self, host: &str) -> bool {
        let key = host.to_ascii_lowercase();
        let mut map = self.entries.lock().unwrap();
        if let Some(&exp) = map.get(&key) {
            if Instant::now() < exp {
                return true;
            }
            map.remove(&key);
        }
        false
    }

    pub fn mark_negative(&self, host: &str) {
        let key = host.to_ascii_lowercase();
        let mut map = self.entries.lock().unwrap();
        map.insert(key, Instant::now() + NEGATIVE_TTL);
    }

    pub fn flush_all(&self) {
        self.entries.lock().unwrap().clear();
    }
}

pub struct DohClient {
    resolver: TokioAsyncResolver,
    allow_test_loopback: bool,
    test_doh_map: HashMap<String, Vec<IpAddr>>,
}

impl DohClient {
    pub fn new(allow_test_loopback: bool, test_doh_map: HashMap<String, Vec<IpAddr>>) -> Self {
        // Direct IP-literal HTTPS DoH servers (1.1.1.1 & 8.8.8.8) -> zero bootstrap DNS queries.
        let mut ns = NameServerConfigGroup::from_ips_https(
            &[IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))],
            443,
            "cloudflare-dns.com".to_string(),
            true,
        );
        let google = NameServerConfigGroup::from_ips_https(
            &[IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8))],
            443,
            "dns.google".to_string(),
            true,
        );
        ns.merge(google);

        let cfg = ResolverConfig::from_parts(None, vec![], ns);
        let mut opts = ResolverOpts::default();
        opts.timeout = Duration::from_secs(4);
        opts.attempts = 1;
        let resolver = TokioAsyncResolver::tokio(cfg, opts);

        Self {
            resolver,
            allow_test_loopback,
            test_doh_map,
        }
    }

    pub async fn lookup_public_ips(&self, host: &str) -> Result<Vec<IpAddr>, String> {
        let key = host.trim_end_matches('.').to_ascii_lowercase();
        if let Some(ips) = self.test_doh_map.get(&key) {
            return Ok(self.filter_ips(ips.iter().copied()));
        }

        let lookup = self
            .resolver
            .lookup_ip(host)
            .await
            .map_err(|e| e.to_string())?;
        Ok(self.filter_ips(lookup.iter()))
    }

    fn filter_ips<I: Iterator<Item = IpAddr>>(&self, ips: I) -> Vec<IpAddr> {
        ips.filter(|&ip| {
            if self.allow_test_loopback && ip.is_loopback() {
                return true;
            }
            !is_disallowed_public_dest_ip(ip)
        })
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_negative_cache_ttl_and_flush() {
        let cache = NegativeDnsCache::new();
        assert!(!cache.is_negative("blocked.example"));
        cache.mark_negative("blocked.example");
        assert!(cache.is_negative("BLOCKED.EXAMPLE"));
        cache.flush_all();
        assert!(!cache.is_negative("blocked.example"));
    }

    #[tokio::test]
    async fn test_live_ip_literal_doh_lookup() {
        let doh = DohClient::new(false, HashMap::new());
        let ips = doh.lookup_public_ips("example.com").await.expect("live DoH lookup");
        assert!(!ips.is_empty(), "example.com should resolve to public IP(s)");
        assert!(ips.iter().all(|ip| !is_disallowed_public_dest_ip(*ip)));
    }
}
