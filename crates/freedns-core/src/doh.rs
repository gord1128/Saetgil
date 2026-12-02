use crate::guard::is_disallowed_public_dest_ip;
use hickory_resolver::config::{NameServerConfigGroup, ResolverConfig, ResolverOpts};
use hickory_resolver::error::{ResolveError, ResolveErrorKind};
use hickory_resolver::proto::op::ResponseCode;
use hickory_resolver::TokioAsyncResolver;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const NEGATIVE_TTL: Duration = Duration::from_secs(120);
const TRANSIENT_ERROR_TTL: Duration = Duration::from_secs(30);
const POSITIVE_TTL: Duration = Duration::from_secs(60);
const MAX_POSITIVE_ENTRIES: usize = 512;
const MAX_NEGATIVE_ENTRIES: usize = 1024;
const BREAKER_THRESHOLD: u32 = 3;
const BREAKER_COOLDOWN: Duration = Duration::from_secs(30);
/// Per-upstream cap: on a timeout hickory retries AAAA after A, which would double the wait.
const UPSTREAM_DEADLINE: Duration = Duration::from_secs(5);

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

/// Consecutive transport failures of one upstream (answers, even NXDOMAIN, reset it). A tripped
/// upstream moves to the back of the order for a cooldown instead of costing every lookup its
/// timeout first; it stays reachable as a last resort.
#[derive(Default)]
struct Breaker {
    state: Mutex<(u32, Option<Instant>)>,
}

impl Breaker {
    fn is_tripped(&self) -> bool {
        self.state.lock().unwrap().1.is_some_and(|until| Instant::now() < until)
    }

    fn record(&self, transport_failure: bool) {
        let mut state = self.state.lock().unwrap();
        if !transport_failure {
            *state = (0, None);
            return;
        }
        state.0 += 1;
        if state.0 >= BREAKER_THRESHOLD {
            state.1 = Some(Instant::now() + BREAKER_COOLDOWN);
        }
    }

    fn reset(&self) {
        *self.state.lock().unwrap() = (0, None);
    }
}

struct Upstream {
    resolver: TokioAsyncResolver,
    breaker: Breaker,
    /// Asked again after an earlier upstream answered without a usable address. The IPv6 tier
    /// only exists for reachability (IPv6-only networks), so it is asked only when nothing answered.
    second_opinion: bool,
}

impl Upstream {
    /// Direct IP-literal HTTPS servers -> zero bootstrap DNS queries.
    fn https(servers: &[(IpAddr, &str)], opts: &ResolverOpts, second_opinion: bool) -> Self {
        let mut group = NameServerConfigGroup::new();
        for (ip, tls_name) in servers {
            group.merge(NameServerConfigGroup::from_ips_https(&[*ip], 443, tls_name.to_string(), true));
        }
        Self {
            resolver: TokioAsyncResolver::tokio(ResolverConfig::from_parts(None, vec![], group), opts.clone()),
            breaker: Breaker::default(),
            second_opinion,
        }
    }
}

pub struct DohClient {
    /// Tried in order (tripped ones last): 1.1.1.1+8.8.8.8, then Quad9, then the same over IPv6.
    /// IPv6 servers get their own tier: hickory queries a group two at a time, and pairing them
    /// with IPv4 servers would stall every lookup on a network that blackholes IPv6.
    upstreams: [Upstream; 3],
    allow_test_loopback: bool,
    test_doh_map: HashMap<String, Vec<IpAddr>>,
    positive_cache: Mutex<HashMap<String, (Vec<IpAddr>, Instant)>>,
}

impl DohClient {
    pub fn new(allow_test_loopback: bool, test_doh_map: HashMap<String, Vec<IpAddr>>) -> Self {
        let mut opts = ResolverOpts::default();
        opts.timeout = Duration::from_secs(4);
        opts.attempts = 1;
        let cloudflare = "cloudflare-dns.com";
        let google = "dns.google";
        let quad9 = "dns.quad9.net";
        let upstreams = [
            Upstream::https(
                &[
                    (IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), cloudflare),
                    (IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)), google),
                ],
                &opts,
                true,
            ),
            Upstream::https(&[(IpAddr::V4(Ipv4Addr::new(9, 9, 9, 9)), quad9)], &opts, true),
            Upstream::https(
                &[
                    (IpAddr::V6(Ipv6Addr::new(0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111)), cloudflare),
                    (IpAddr::V6(Ipv6Addr::new(0x2001, 0x4860, 0x4860, 0, 0, 0, 0, 0x8888)), google),
                    (IpAddr::V6(Ipv6Addr::new(0x2620, 0xfe, 0, 0, 0, 0, 0, 0xfe)), quad9),
                ],
                &opts,
                false,
            ),
        ];

        Self {
            upstreams,
            allow_test_loopback,
            test_doh_map,
            positive_cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn flush_cache(&self) {
        self.positive_cache.lock().unwrap().clear();
        for up in &self.upstreams {
            up.resolver.clear_cache();
            // A new network deserves a fresh chance at every upstream.
            up.breaker.reset();
        }
    }

    /// Ok(empty) means the last upstream asked answered without a usable address (callers cache
    /// it as negative); Err means it failed (callers retry soon).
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

        let mut order: Vec<&Upstream> = self.upstreams.iter().collect();
        order.sort_by_key(|up| up.breaker.is_tripped());
        let mut answered = false;
        let mut last_answered_empty = false;
        let mut errors: Vec<String> = Vec::new();
        for up in order {
            // Once something answered, only a healthy second-opinion upstream is worth its latency.
            if answered && (!up.second_opinion || up.breaker.is_tripped()) {
                continue;
            }
            match tokio::time::timeout(UPSTREAM_DEADLINE, up.resolver.lookup_ip(host)).await {
                Ok(Ok(lookup)) => {
                    up.breaker.record(false);
                    answered = true;
                    let ips = self.filter_ips(lookup.iter());
                    if !ips.is_empty() {
                        self.cache_positive(key, &ips);
                        return Ok(ips);
                    }
                    last_answered_empty = true;
                    errors.push(format!("lookup for {host} yielded no usable IPs"));
                }
                Ok(Err(err)) => {
                    // Any DNS response proves the server reachable; only NXDOMAIN/NOERROR is an
                    // answer about the name (hickory reports SERVFAIL/REFUSED the same way).
                    let responded = matches!(err.kind(), ResolveErrorKind::NoRecordsFound { .. });
                    up.breaker.record(!responded);
                    answered |= is_name_answer(&err);
                    last_answered_empty = false;
                    errors.push(err.to_string());
                }
                Err(_) => {
                    up.breaker.record(true);
                    last_answered_empty = false;
                    errors.push(format!("lookup for {host} timed out"));
                }
            }
        }
        if last_answered_empty {
            Ok(Vec::new())
        } else {
            Err(errors.join("; fallback: "))
        }
    }

    fn cache_positive(&self, key: String, ips: &[IpAddr]) {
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
        cache.insert(key, (ips.to_vec(), now + POSITIVE_TTL));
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

fn is_name_answer(err: &ResolveError) -> bool {
    matches!(
        err.kind(),
        ResolveErrorKind::NoRecordsFound {
            response_code: ResponseCode::NXDomain | ResponseCode::NoError,
            ..
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEAD_V4: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 1);
    const DEAD_V4_ALT: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 2);
    const LIVE_V4: Ipv4Addr = Ipv4Addr::new(1, 1, 1, 1);
    const LIVE_V4_ALT: Ipv4Addr = Ipv4Addr::new(9, 9, 9, 9);
    const LIVE_V6: Ipv6Addr = Ipv6Addr::new(0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111);

    fn unique_name(prefix: &str) -> String {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        format!("{prefix}-{nanos}.example.com")
    }

    impl DohClient {
        /// Builds a client over three custom single-server tiers, mirroring `new`'s resolver opts.
        fn with_tiers(tiers: [(IpAddr, &'static str, bool); 3]) -> Self {
            let mut opts = ResolverOpts::default();
            opts.timeout = Duration::from_secs(4);
            opts.attempts = 1;
            Self {
                upstreams: tiers.map(|(ip, tls_name, second_opinion)| {
                    Upstream::https(&[(ip, tls_name)], &opts, second_opinion)
                }),
                allow_test_loopback: false,
                test_doh_map: HashMap::new(),
                positive_cache: Mutex::new(HashMap::new()),
            }
        }
    }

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

    #[test]
    fn test_breaker_trips_after_threshold_and_resets_on_answer() {
        let b = Breaker::default();
        for _ in 0..BREAKER_THRESHOLD - 1 {
            b.record(true);
        }
        assert!(!b.is_tripped());
        b.record(true);
        assert!(b.is_tripped());
        b.record(false);
        assert!(!b.is_tripped());
        // An expired cooldown lets the next failure retrip at once (single half-open probe).
        *b.state.lock().unwrap() = (BREAKER_THRESHOLD, Some(Instant::now() - Duration::from_secs(1)));
        assert!(!b.is_tripped());
        b.record(true);
        assert!(b.is_tripped());
    }

    #[test]
    fn test_servfail_is_not_an_answer_about_the_name() {
        let no_records = |response_code| -> ResolveError {
            ResolveErrorKind::NoRecordsFound {
                query: Box::default(),
                soa: None,
                negative_ttl: None,
                response_code,
                trusted: false,
            }
            .into()
        };
        assert!(is_name_answer(&no_records(ResponseCode::NXDomain)));
        assert!(is_name_answer(&no_records(ResponseCode::NoError)));
        assert!(!is_name_answer(&no_records(ResponseCode::ServFail)));
        assert!(!is_name_answer(&no_records(ResponseCode::Refused)));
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

    #[tokio::test]
    async fn test_live_reachability_tier_not_asked_after_answer() {
        // Dead reachability tier (second_opinion == false) sits last and must never be asked once
        // a live upstream answered, even for NXDOMAIN (which is an answer about the name).
        let doh = DohClient::with_tiers([
            (IpAddr::V4(LIVE_V4), "cloudflare-dns.com", true),
            (IpAddr::V4(LIVE_V4_ALT), "dns.quad9.net", true),
            (IpAddr::V4(DEAD_V4), "cloudflare-dns.com", false),
        ]);

        let started = Instant::now();
        let err = doh
            .lookup_public_ips(&unique_name("freedns-nx"))
            .await
            .expect_err("NXDOMAIN-only lookup must not be Ok");
        let elapsed = started.elapsed();
        assert!(!err.is_empty());
        assert!(
            elapsed < Duration::from_secs(4),
            "dead reachability tier was asked: {elapsed:?}"
        );

        let started = Instant::now();
        let ips = doh.lookup_public_ips("example.com").await.expect("live example.com");
        let elapsed = started.elapsed();
        assert!(!ips.is_empty());
        assert!(elapsed < Duration::from_secs(4), "example.com too slow: {elapsed:?}");
    }

    #[tokio::test]
    async fn test_live_dead_tier_falls_through_and_trips() {
        // The leading dead tier costs one timeout, then the live one answers; a tripped tier moves
        // last and is never reached when a healthy upstream answers first.
        let doh = DohClient::with_tiers([
            (IpAddr::V4(DEAD_V4), "cloudflare-dns.com", true),
            (IpAddr::V4(LIVE_V4), "cloudflare-dns.com", true),
            (IpAddr::V4(LIVE_V4_ALT), "dns.quad9.net", false),
        ]);

        let started = Instant::now();
        let ips = doh.lookup_public_ips("example.com").await.expect("fallback past dead tier");
        let elapsed = started.elapsed();
        assert!(!ips.is_empty());
        assert!(
            elapsed >= Duration::from_secs(4),
            "dead tier did not time out: {elapsed:?}"
        );
        assert!(elapsed < Duration::from_secs(7), "fallback past dead tier too slow: {elapsed:?}");

        for _ in 0..BREAKER_THRESHOLD {
            doh.upstreams[0].breaker.record(true);
        }
        assert!(doh.upstreams[0].breaker.is_tripped());

        let started = Instant::now();
        let ips = doh.lookup_public_ips("example.org").await.expect("lookup past tripped tier");
        let elapsed = started.elapsed();
        assert!(!ips.is_empty());
        assert!(
            elapsed < Duration::from_secs(2),
            "tripped tier was still asked: {elapsed:?}"
        );
        assert!(doh.upstreams[0].breaker.is_tripped());
    }

    #[tokio::test]
    async fn test_live_all_dead_returns_err_within_deadlines() {
        // Two blackholed IPv4 tiers each get one bounded attempt; the unreachable IPv6 tier fails
        // fast here (no IPv6 route), and each dead tier records exactly one transport failure.
        let doh = DohClient::with_tiers([
            (IpAddr::V4(DEAD_V4), "cloudflare-dns.com", true),
            (IpAddr::V4(DEAD_V4_ALT), "cloudflare-dns.com", true),
            (IpAddr::V6(LIVE_V6), "cloudflare-dns.com", false),
        ]);

        let started = Instant::now();
        let err = doh
            .lookup_public_ips("example.com")
            .await
            .expect_err("all-dead lookup must be Err");
        let elapsed = started.elapsed();
        assert!(!err.is_empty());
        assert!(elapsed < Duration::from_secs(12), "deadline budget blown: {elapsed:?}");
        for idx in [0usize, 1] {
            let state = doh.upstreams[idx].breaker.state.lock().unwrap();
            assert_eq!(state.0, 1, "upstream {idx} transport failure count");
        }
    }
}
