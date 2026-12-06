//! VPN Gate (University of Tsukuba) servers: the public server list, which servers to try,
//! and in what order. Academic servers (the university's own block) go first; volunteer
//! home-line servers are the fallback.
#![allow(dead_code)] // Removed once the daemon slot (Task 3) uses this module.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::time::{Duration, Instant};

use base64::Engine;

use crate::ovpn::OvpnConfig;

pub const VPNGATE_COUNTRY: &str = "JP";

/// `219.100.36.0/22`, whois `SoftEther-CIDR-BLK-JP`: the university's own servers.
const ACADEMIC_NET: u32 = u32::from_be_bytes([219, 100, 36, 0]);
const ACADEMIC_MASK: u32 = !0 << (32 - 22);

const SHORT_COOLDOWN: Duration = Duration::from_secs(30 * 60);
const BLOCKED_COOLDOWN: Duration = Duration::from_secs(6 * 60 * 60);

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
        servers.push(server);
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
    resting: HashMap<Ipv4Addr, Instant>,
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
        self.resting.insert(ip, now + rest);
        if kind == FailureKind::Blocked && is_academic(ip) {
            self.academic_demoted_until = Some(now + BLOCKED_COOLDOWN);
        }
    }

    pub fn note_success(&mut self, ip: Ipv4Addr) {
        self.resting.remove(&ip);
    }

    fn is_resting(&self, ip: Ipv4Addr, now: Instant) -> bool {
        self.resting.get(&ip).is_some_and(|until| now < *until)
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
}
