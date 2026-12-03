use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DnsVerdict {
    TailnetExcluded,
    /// The user's DNS blocklist answer (all 0.0.0.0/::, or an A-only 0.0.0.0 block), not ISP
    /// poisoning.
    UserBlocked,
    Poisoned,
    CleanPublic,
}

/// IPv4 carried inside an IPv6 address (IPv4-mapped `::ffff:a.b.c.d` or NAT64 `64:ff9b::/96`);
/// such addresses are judged by the embedded IPv4 everywhere.
fn embedded_ipv4(v6: Ipv6Addr) -> Option<Ipv4Addr> {
    if let Some(mapped) = v6.to_ipv4_mapped() {
        return Some(mapped);
    }
    let s = v6.segments();
    if s[..6] == [0x0064, 0xff9b, 0, 0, 0, 0] {
        let [_, _, _, _, _, _, _, _, _, _, _, _, a, b, c, d] = v6.octets();
        return Some(Ipv4Addr::new(a, b, c, d));
    }
    None
}

/// Tailscale CGNAT (100.64.0.0/10) and Tailscale IPv6 ULA (fd7a:115c:a1e0::/48).
/// Kept strictly separate from DNS poisoning classification.
pub fn is_tailnet_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            a == 100 && (64..=127).contains(&b)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = embedded_ipv4(v6) {
                return is_tailnet_ip(IpAddr::V4(v4));
            }
            let s = v6.segments();
            s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
        }
    }
}

pub fn is_private_or_reserved_non_tailnet_ip(ip: IpAddr) -> bool {
    if is_tailnet_ip(ip) {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            a == 0 // 0.0.0.0/8 "this network"
                || v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast()
                || (a == 192 && b == 0 && (c == 0 || c == 2)) // 192.0.0.0/24, TEST-NET-1
                || (a == 198 && (b == 18 || b == 19))
                || (a == 198 && b == 51 && c == 100)
                || (a == 203 && b == 0 && c == 113)
                || a >= 240
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = embedded_ipv4(v6) {
                return is_private_or_reserved_non_tailnet_ip(IpAddr::V4(v4));
            }
            let s = v6.segments();
            v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                || s[0] == 0x2002 // 6to4
                || (s[0] == 0x2001 && s[1] == 0x0000) // Teredo
                || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
                || (s[0] & 0xfe00) == 0xfc00 // fc00::/7 ULA (non-Tailnet)
                || (s[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
        }
    }
}

pub fn is_disallowed_public_dest_ip(ip: IpAddr) -> bool {
    is_tailnet_ip(ip) || is_private_or_reserved_non_tailnet_ip(ip)
}

pub fn ends_with_domain(host: &str, suffix: &str) -> bool {
    let h = host.trim_end_matches('.').as_bytes();
    let s = suffix.trim_start_matches('.').trim_end_matches('.').as_bytes();
    if s.is_empty() || h.len() < s.len() {
        return false;
    }
    let tail = &h[h.len() - s.len()..];
    tail.eq_ignore_ascii_case(s) && (h.len() == s.len() || h[h.len() - s.len() - 1] == b'.')
}

pub fn is_excluded_host(host: &str, split_dns_suffixes: &[String]) -> bool {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if h.is_empty() || !h.contains('.') {
        // Plain hostnames (no dot) include MagicDNS short names and local host aliases.
        return true;
    }
    if h.parse::<IpAddr>().is_ok() {
        return true;
    }
    if ends_with_domain(&h, "local")
        || ends_with_domain(&h, "localhost")
        || ends_with_domain(&h, "ts.net")
    {
        return true;
    }
    split_dns_suffixes.iter().any(|s| ends_with_domain(&h, s))
}

/// Parses `scutil --dns` output keeping ONLY Supplemental/Scoped Split DNS domains
/// (ignoring plain DHCP `search domain` on default resolvers and mDNS pseudo-domains).
pub fn parse_scutil_dns_output(output: &str) -> Vec<String> {
    let mut domains: Vec<String> = Vec::new();
    let mut block_domains: Vec<String> = Vec::new();
    let mut is_split_flag = false;
    let mut is_mdns = false;

    let flush_block = |block_domains: &mut Vec<String>,
                       is_split_flag: &mut bool,
                       is_mdns: &mut bool,
                       out: &mut Vec<String>| {
        if *is_split_flag && !*is_mdns {
            for d in block_domains.drain(..) {
                if d != "local"
                    && !d.ends_with(".in-addr.arpa")
                    && !d.ends_with(".ip6.arpa")
                    && !out.contains(&d)
                {
                    out.push(d);
                }
            }
        } else {
            block_domains.clear();
        }
        *is_split_flag = false;
        *is_mdns = false;
    };

    for raw_line in output.lines() {
        let line = raw_line.trim();
        // The "(for scoped queries)" section repeats every interface resolver with a Scoped
        // flag, including plain Wi-Fi DHCP search domains; it holds no Split DNS of its own.
        if line.starts_with("DNS configuration (for scoped queries)") {
            break;
        }
        if line.starts_with("resolver #") || line.starts_with("DNS configuration") {
            flush_block(&mut block_domains, &mut is_split_flag, &mut is_mdns, &mut domains);
            continue;
        }
        if let Some((key, val)) = line.split_once(':') {
            let k = key.trim();
            let v = val.trim();
            if k == "flags" {
                if v.contains("Supplemental") || v.contains("Scoped") {
                    is_split_flag = true;
                }
            } else if k == "options" && v.contains("mdns") {
                is_mdns = true;
            } else if k == "domain" || k.starts_with("search domain[") {
                let dom = v.trim_end_matches('.').to_ascii_lowercase();
                if !dom.is_empty() {
                    block_domains.push(dom);
                }
            }
        }
    }
    flush_block(&mut block_domains, &mut is_split_flag, &mut is_mdns, &mut domains);
    domains.sort();
    domains
}

/// Verdict on a system DNS answer. Poisoning is an answer with no usable public address, a
/// sinkhole IP, or A records that are all unusable (an A-only poisoning next to a real AAAA
/// would otherwise strand IPv4-only networks). One stray private or `::` record next to real
/// public ones of the same family (IPv6 suppression, sloppy round-robin) is filtered out by the
/// caller instead of failing over to DoH, which would return the same set and end in a 502.
pub fn classify_local_dns_poisoning(
    ips: &[IpAddr],
    sinkhole_ips: &[IpAddr],
    allow_test_loopback: bool,
) -> DnsVerdict {
    if is_user_dns_block(ips) {
        return DnsVerdict::UserBlocked;
    }
    if ips.iter().any(|ip| is_tailnet_ip(*ip)) {
        return DnsVerdict::TailnetExcluded;
    }
    if ips.iter().any(|ip| sinkhole_ips.contains(ip)) {
        return DnsVerdict::Poisoned;
    }
    let usable = |ip: &IpAddr| (allow_test_loopback && ip.is_loopback()) || !is_private_or_reserved_non_tailnet_ip(*ip);
    let has_v4 = ips.iter().any(IpAddr::is_ipv4);
    if has_v4 && !ips.iter().any(|ip| ip.is_ipv4() && usable(ip)) {
        return DnsVerdict::Poisoned;
    }
    if ips.iter().any(usable) {
        DnsVerdict::CleanPublic
    } else {
        DnsVerdict::Poisoned
    }
}

/// Ad/tracker-blocking resolvers answer blocked names with 0.0.0.0 and/or `::`; Korean ISP
/// poisoning points at a warning-page IP instead. Such an answer is respected, not bypassed.
/// A 0.0.0.0 A record next to a real AAAA is a blocklist that only filters A, so it counts too;
/// a `::` next to a real A is IPv6 suppression, not a block.
pub fn is_user_dns_block(ips: &[IpAddr]) -> bool {
    if ips.is_empty() {
        return false;
    }
    if ips.iter().all(|ip| ip.is_unspecified()) {
        return true;
    }
    // Only an A-only block: no real A record may sit next to the 0.0.0.0, nor a private one.
    let zero_a = ips.iter().any(|ip| matches!(ip, IpAddr::V4(v4) if v4.is_unspecified()));
    let real_a = ips.iter().any(|ip| matches!(ip, IpAddr::V4(v4) if !v4.is_unspecified()));
    zero_a && !real_a && !ips.iter().any(|ip| !ip.is_unspecified() && is_private_or_reserved_non_tailnet_ip(*ip))
}

#[cfg(test)]
pub fn format_ipv4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(a, b, c, d))
}

#[allow(dead_code)]
pub fn is_valid_public_v6(ip: Ipv6Addr) -> bool {
    !is_disallowed_public_dest_ip(IpAddr::V6(ip))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tailnet_and_ssrf_guards() {
        assert!(is_tailnet_ip("100.64.0.1".parse().unwrap()));
        assert!(is_tailnet_ip("100.100.100.100".parse().unwrap()));
        assert!(is_tailnet_ip("fd7a:115c:a1e0::53".parse().unwrap()));
        assert!(!is_tailnet_ip("1.1.1.1".parse().unwrap()));

        assert!(!is_private_or_reserved_non_tailnet_ip("100.100.100.100".parse().unwrap()));
        assert!(is_private_or_reserved_non_tailnet_ip("127.0.0.1".parse().unwrap()));
        assert!(is_private_or_reserved_non_tailnet_ip("10.0.0.1".parse().unwrap()));
        assert!(is_private_or_reserved_non_tailnet_ip("192.168.1.1".parse().unwrap()));
        assert!(is_private_or_reserved_non_tailnet_ip("172.16.5.4".parse().unwrap()));
        assert!(is_private_or_reserved_non_tailnet_ip("0.0.0.0".parse().unwrap()));
        assert!(is_private_or_reserved_non_tailnet_ip("169.254.1.1".parse().unwrap()));
        assert!(is_private_or_reserved_non_tailnet_ip("fc00::1".parse().unwrap()));

        assert!(is_disallowed_public_dest_ip("100.64.1.2".parse().unwrap()));
        assert!(is_disallowed_public_dest_ip("127.0.0.1".parse().unwrap()));
        assert!(is_disallowed_public_dest_ip("198.51.100.1".parse().unwrap()));
        assert!(is_disallowed_public_dest_ip("203.0.113.5".parse().unwrap()));
        assert!(is_disallowed_public_dest_ip("2002:c000:0201::1".parse().unwrap()));
        assert!(is_disallowed_public_dest_ip("2001::1".parse().unwrap()));
        assert!(is_disallowed_public_dest_ip("64:ff9b::1".parse().unwrap()));
        assert!(is_disallowed_public_dest_ip("2001:db8::1".parse().unwrap()));
        assert!(!is_disallowed_public_dest_ip("93.184.216.34".parse().unwrap()));

        // Only 192.0.0.0/24 and 192.0.2.0/24 are reserved; the rest of 192.0/16 is public
        // (e.g. WordPress.com on 192.0.78.x).
        assert!(!is_disallowed_public_dest_ip("192.0.78.9".parse().unwrap()));
        assert!(is_disallowed_public_dest_ip("192.0.0.170".parse().unwrap()));
        assert!(is_disallowed_public_dest_ip("192.0.2.1".parse().unwrap()));
        // IPv4-mapped and NAT64 addresses are judged by the embedded IPv4, Tailnet included.
        assert!(is_disallowed_public_dest_ip("64:ff9b::7f00:1".parse().unwrap()));
        assert!(!is_disallowed_public_dest_ip("64:ff9b::5db8:d822".parse().unwrap()));
        assert!(is_tailnet_ip("::ffff:100.64.0.1".parse().unwrap()));
        assert!(is_tailnet_ip("64:ff9b::6440:1".parse().unwrap()));
        assert!(is_disallowed_public_dest_ip("::ffff:100.64.0.1".parse().unwrap()));
        assert!(is_disallowed_public_dest_ip("64:ff9b::6440:1".parse().unwrap()));

        assert!(is_excluded_host("localhost", &[]));
        assert!(is_excluded_host("App.Localhost.", &[]));
        assert!(!is_excluded_host("notlocalhost.com", &[]));
    }

    #[test]
    fn test_scutil_dns_parser() {
        let sample = r#"
DNS configuration

resolver #1
  search domain[0] : tail38cc57.ts.net
  nameserver[0] : 100.100.100.100
  flags    : Supplemental, Request A records, Request AAAA records

resolver #2
  search domain[0] : isp-dhcp.example
  nameserver[0] : 168.126.63.1
  flags    : Request A records

resolver #3
  domain   : corp.internal.
  nameserver[0] : 10.10.0.2
  flags    : Scoped, Request A records

resolver #4
  domain   : local
  options  : mdns
  flags    : Scoped, Request A records

DNS configuration (for scoped queries)

resolver #1
  search domain[0] : cafe-dhcp.example
  nameserver[0] : 192.168.0.1
  if_index : 12 (en0)
  flags    : Scoped, Request A records
"#;
        let parsed = parse_scutil_dns_output(sample);
        assert_eq!(parsed, vec!["corp.internal", "tail38cc57.ts.net"]);
        assert!(is_excluded_host("app.corp.internal", &parsed));
        assert!(is_excluded_host("macbook.tail38cc57.ts.net", &parsed));
        assert!(is_excluded_host("nas", &parsed));
        assert!(!is_excluded_host("example.com", &parsed));
        assert!(!is_excluded_host("isp-dhcp.example", &parsed));
        assert!(!is_excluded_host("www.cafe-dhcp.example", &parsed), "scoped-queries section is not Split DNS");
    }

    #[test]
    fn test_poisoning_classification() {
        let sinkhole = vec![format_ipv4(121, 189, 57, 82)];
        assert_eq!(
            classify_local_dns_poisoning(&["100.64.10.1".parse().unwrap()], &sinkhole, false),
            DnsVerdict::TailnetExcluded
        );
        assert_eq!(
            classify_local_dns_poisoning(&["10.0.0.1".parse().unwrap()], &sinkhole, false),
            DnsVerdict::Poisoned
        );
        assert_eq!(
            classify_local_dns_poisoning(&["121.189.57.82".parse().unwrap()], &sinkhole, false),
            DnsVerdict::Poisoned
        );
        assert_eq!(
            classify_local_dns_poisoning(
                &["0.0.0.0".parse().unwrap(), "::".parse().unwrap()],
                &sinkhole,
                false
            ),
            DnsVerdict::UserBlocked
        );
        // A blocklist zero mixed with a real private answer is still poisoning.
        assert_eq!(
            classify_local_dns_poisoning(
                &["0.0.0.0".parse().unwrap(), "10.0.0.1".parse().unwrap()],
                &sinkhole,
                false
            ),
            DnsVerdict::Poisoned
        );
        // A-only blocklist: 0.0.0.0 next to the real AAAA is still the user's block.
        assert_eq!(
            classify_local_dns_poisoning(
                &["0.0.0.0".parse().unwrap(), "2404:6800:400a:1000::5f".parse().unwrap()],
                &sinkhole,
                false
            ),
            DnsVerdict::UserBlocked
        );
        // IPv6 suppression (`::` AAAA) or a stray private record next to a public A is usable.
        for mixed in [["::", "93.184.216.34"], ["10.0.0.1", "93.184.216.34"], ["0.0.0.0", "93.184.216.34"]] {
            let ips: Vec<IpAddr> = mixed.iter().map(|s| s.parse().unwrap()).collect();
            assert_eq!(classify_local_dns_poisoning(&ips, &sinkhole, false), DnsVerdict::CleanPublic, "{mixed:?}");
        }
        // A-only poisoning next to a real AAAA: IPv4-only networks need the DoH A records.
        let a_poisoned: Vec<IpAddr> = vec!["10.0.0.1".parse().unwrap(), "2606:4700::1".parse().unwrap()];
        assert_eq!(classify_local_dns_poisoning(&a_poisoned, &sinkhole, false), DnsVerdict::Poisoned);
        assert_eq!(
            classify_local_dns_poisoning(&["2606:4700::1".parse().unwrap()], &sinkhole, false),
            DnsVerdict::CleanPublic
        );
        // A warning-page IP among public ones is still poisoning.
        assert_eq!(
            classify_local_dns_poisoning(
                &["121.189.57.82".parse().unwrap(), "93.184.216.34".parse().unwrap()],
                &sinkhole,
                false
            ),
            DnsVerdict::Poisoned
        );
        assert_eq!(
            classify_local_dns_poisoning(&["93.184.216.34".parse().unwrap()], &sinkhole, false),
            DnsVerdict::CleanPublic
        );
        assert!(ends_with_domain("Mail.Example.COM.", ".example.com"));
        assert!(ends_with_domain("example.com", "example.com"));
        assert!(!ends_with_domain("badexample.com", "example.com"));
        assert!(!ends_with_domain("com", "example.com"));
    }
}
