use crate::guard::is_disallowed_public_dest_ip;
use hickory_resolver::config::{NameServerConfigGroup, ResolverConfig, ResolverOpts};
use hickory_resolver::TokioAsyncResolver;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const NEGATIVE_TTL: Duration = Duration::from_secs(120);
const TRANSIENT_ERROR_TTL: Duration = Duration::from_secs(30);
const POSITIVE_TTL: Duration = Duration::from_secs(60);
const MAX_POSITIVE_ENTRIES: usize = 512;
const MAX_NEGATIVE_ENTRIES: usize = 1024;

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
        self.insert_ttl(host, NEGATIVE_TTL);
    }

    pub fn mark_transient_error(&self, host: &str) {
        self.insert_ttl(host, TRANSIENT_ERROR_TTL);
    }

    fn insert_ttl(&self, host: &str, ttl: Duration) {
        let key = host.to_ascii_lowercase();
        let mut map = self.entries.lock().unwrap();
        if map.len() >= MAX_NEGATIVE_ENTRIES {
            let now = Instant::now();
            map.retain(|_, exp| *exp > now);
            if map.len() >= MAX_NEGATIVE_ENTRIES {
                if let Some(evict_key) = map.keys().next().cloned() {
                    map.remove(&evict_key);
                }
            }
        }
        map.insert(key, Instant::now() + ttl);
    }

    pub fn flush_all(&self) {
        self.entries.lock().unwrap().clear();
    }
}

pub struct DohClient {
    resolver: TokioAsyncResolver,
    secondary_resolver: TokioAsyncResolver,
    allow_test_loopback: bool,
    test_doh_map: HashMap<String, Vec<IpAddr>>,
    positive_cache: Mutex<HashMap<String, (Vec<IpAddr>, Instant)>>,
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
        let resolver = TokioAsyncResolver::tokio(cfg, opts.clone());

        let quad9_ns = NameServerConfigGroup::from_ips_https(
            &[IpAddr::V4(Ipv4Addr::new(9, 9, 9, 9))],
            443,
            "dns.quad9.net".to_string(),
            true,
        );
        let secondary_resolver =
            TokioAsyncResolver::tokio(ResolverConfig::from_parts(None, vec![], quad9_ns), opts);

        Self {
            resolver,
            secondary_resolver,
            allow_test_loopback,
            test_doh_map,
            positive_cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn flush_cache(&self) {
        self.positive_cache.lock().unwrap().clear();
        self.resolver.clear_cache();
        self.secondary_resolver.clear_cache();
    }

    pub async fn lookup_public_ips(&self, host: &str) -> Result<Vec<IpAddr>, String> {
        let key = host.trim_end_matches('.').to_ascii_lowercase();
        if let Some(ips) = self.test_doh_map.get(&key) {
            return Ok(self.filter_ips(ips.iter().copied()));
        }

        {
            let now = Instant::now();
            let mut cache = self.positive_cache.lock().unwrap();
            if let Some((ips, exp)) = cache.get(&key) {
                if now < *exp {
                    return Ok(ips.clone());
                }
                cache.remove(&key);
            }
        }

        let ips = match self.resolver.lookup_ip(host).await {
            Ok(lookup) => {
                let primary = self.filter_ips(lookup.iter());
                if !primary.is_empty() {
                    primary
                } else {
                    match self.secondary_resolver.lookup_ip(host).await {
                        Ok(sec) => self.filter_ips(sec.iter()),
                        // Primary answered but every address was filtered out, and the
                        // secondary failed: this is not a definitive negative, so surface
                        // an error and let callers use the short transient TTL.
                        Err(sec_err) => {
                            return Err(format!(
                                "primary lookup for {host} yielded no usable IPs; fallback: {sec_err}"
                            ))
                        }
                    }
                }
            }
            Err(primary_err) => {
                let sec = self
                    .secondary_resolver
                    .lookup_ip(host)
                    .await
                    .map_err(|sec_err| format!("{primary_err}; fallback: {sec_err}"))?;
                self.filter_ips(sec.iter())
            }
        };
        if !ips.is_empty() {
            let now = Instant::now();
            let mut cache = self.positive_cache.lock().unwrap();
            if cache.len() >= MAX_POSITIVE_ENTRIES {
                cache.retain(|_, (_, exp)| *exp > now);
                if cache.len() >= MAX_POSITIVE_ENTRIES {
                    if let Some(evict_key) = cache.keys().next().cloned() {
                        cache.remove(&evict_key);
                    }
                }
            }
            cache.insert(key, (ips.clone(), now + POSITIVE_TTL));
        }
        Ok(ips)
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
        cache.mark_transient_error("transient.example");
        assert!(cache.is_negative("transient.example"));
        cache.flush_all();
        assert!(!cache.is_negative("blocked.example"));
        assert!(!cache.is_negative("transient.example"));
    }

    #[test]
    fn test_negative_cache_cap_drops_expired_then_evicts() {
        let cache = NegativeDnsCache::new();
        cache
            .entries
            .lock()
            .unwrap()
            .insert("expired.example".to_string(), Instant::now() - Duration::from_secs(1));
        for i in 0..MAX_NEGATIVE_ENTRIES + 8 {
            cache.mark_negative(&format!("h{i}.example"));
        }
        let map = cache.entries.lock().unwrap();
        assert!(map.len() <= MAX_NEGATIVE_ENTRIES);
        assert!(!map.contains_key("expired.example"));
        assert!(map.contains_key(&format!("h{}.example", MAX_NEGATIVE_ENTRIES + 7)));
    }

    #[tokio::test]
    async fn test_positive_cache_hit_and_flush() {
        let doh = DohClient::new(false, HashMap::new());
        {
            let mut cache = doh.positive_cache.lock().unwrap();
            cache.insert(
                "cached.example".to_string(),
                (vec!["93.184.216.34".parse().unwrap()], Instant::now() + POSITIVE_TTL),
            );
        }
        let ips = doh.lookup_public_ips("CACHED.EXAMPLE.").await.unwrap();
        assert_eq!(ips, vec!["93.184.216.34".parse::<IpAddr>().unwrap()]);
        doh.flush_cache();
        assert!(doh.positive_cache.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn test_live_ip_literal_doh_lookup() {
        let doh = DohClient::new(false, HashMap::new());
        let ips = doh.lookup_public_ips("example.com").await.expect("live DoH lookup");
        assert!(!ips.is_empty(), "example.com should resolve to public IP(s)");
        assert!(ips.iter().all(|ip| !is_disallowed_public_dest_ip(*ip)));
    }
}
