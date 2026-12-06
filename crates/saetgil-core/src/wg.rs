//! Embedded userspace WireGuard exit: config parsing and the boringtun [`WgLink`] that
//! carries the tunnel's IP packets for [`TunnelExit`].
//!
//! The UDP socket is deliberately *unconnected* so it survives macOS network
//! changes (Wi-Fi switches, sleep/wake): boringtun timer traffic keeps going out
//! with `send_to`, and datagrams from any source other than the configured
//! endpoint are ignored.

use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use base64::Engine as _;
use boringtun::noise::errors::WireGuardError;
use boringtun::noise::{Tunn, TunnResult};
use boringtun::x25519::{PublicKey, StaticSecret};
use tokio::net::UdpSocket;

use crate::tunnel::{
    validate_tunnel_address, Link, TunDevice, TunnelExit, TunnelStatus, BATCH, PACKET_BUF,
};

/// A handshake younger than this counts as an established tunnel.
const HANDSHAKE_FRESH: Duration = Duration::from_secs(180);
/// IP MTU advertised to smoltcp. WireGuard adds at most 32 bytes on the wire.
pub(crate) const MTU: usize = 1420;

/// Parsed WireGuard configuration for the single exit peer.
///
/// Keys are never exposed through [`fmt::Debug`].
pub struct WgConfig {
    private_key: StaticSecret,
    address_v4: Option<Ipv4Addr>,
    address_v6: Option<Ipv6Addr>,
    peer_public_key: PublicKey,
    preshared_key: Option<[u8; 32]>,
    endpoint: SocketAddr,
    persistent_keepalive: Option<u16>,
}

impl fmt::Debug for WgConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WgConfig")
            .field("private_key", &"<redacted>")
            .field("address_v4", &self.address_v4)
            .field("address_v6", &self.address_v6)
            .field("peer_public_key", &"<redacted>")
            .field(
                "preshared_key",
                &self.preshared_key.as_ref().map(|_| "<redacted>"),
            )
            .field("endpoint", &self.endpoint)
            .field("persistent_keepalive", &self.persistent_keepalive)
            .finish()
    }
}

enum Section {
    Interface,
    Peer,
}

fn parse_key(value: &str, name: &str) -> Result<[u8; 32], String> {
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
    let bytes = STANDARD
        .decode(value)
        .or_else(|_| STANDARD_NO_PAD.decode(value))
        .map_err(|_| format!("invalid {name}: expected a base64-encoded 32-byte key"))?;
    let key: [u8; 32] = bytes
        .as_slice()
        .try_into()
        .map_err(|_| format!("invalid {name}: expected a 32-byte key"))?;
    Ok(key)
}

fn parse_ip(value: &str) -> Result<IpAddr, String> {
    value
        .parse()
        .map_err(|_| "invalid Address entry: expected an IP address".to_string())
}

impl WgConfig {
    /// Parse a `wg-quick` style configuration.
    ///
    /// Errors never include key material.
    pub fn parse(text: &str) -> Result<WgConfig, String> {
        let mut section: Option<Section> = None;
        let mut private_key: Option<[u8; 32]> = None;
        let mut peer_public_key: Option<[u8; 32]> = None;
        let mut preshared_key: Option<[u8; 32]> = None;
        let mut address_v4: Option<Ipv4Addr> = None;
        let mut address_v6: Option<Ipv6Addr> = None;
        let mut endpoint: Option<SocketAddr> = None;
        let mut persistent_keepalive: Option<u16> = None;

        for (index, raw) in text.lines().enumerate() {
            let lineno = index + 1;
            let line = raw.split(['#', ';']).next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix('[') {
                let name = rest
                    .strip_suffix(']')
                    .ok_or_else(|| format!("line {lineno}: malformed section header"))?;
                section = match name.trim().to_ascii_lowercase().as_str() {
                    "interface" => Some(Section::Interface),
                    "peer" => Some(Section::Peer),
                    other => {
                        return Err(format!("line {lineno}: unsupported section [{other}]"));
                    }
                };
                continue;
            }
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| format!("line {lineno}: expected `Key = value`"))?;
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim();
            let section = section
                .as_ref()
                .ok_or_else(|| format!("line {lineno}: key outside of a section"))?;
            match (section, key.as_str()) {
                (Section::Interface, "privatekey") => {
                    private_key = Some(parse_key(value, "PrivateKey")?);
                }
                (Section::Interface, "address") => {
                    for entry in value.split(',') {
                        let entry = entry.trim();
                        if entry.is_empty() {
                            continue;
                        }
                        let (ip_text, prefix) = match entry.rsplit_once('/') {
                            Some((ip, prefix)) => (ip, Some(prefix)),
                            None => (entry, None),
                        };
                        let ip = parse_ip(ip_text)?;
                        validate_tunnel_address(ip)
                            .map_err(|reason| format!("line {lineno}: {reason}"))?;
                        let max_prefix = if ip.is_ipv4() { 32 } else { 128 };
                        let prefix = match prefix {
                            Some(prefix) => prefix
                                .parse::<u8>()
                                .map_err(|_| format!("line {lineno}: invalid Address prefix"))?,
                            None => max_prefix,
                        };
                        if prefix > max_prefix {
                            return Err(format!("line {lineno}: invalid Address prefix"));
                        }
                        match ip {
                            IpAddr::V4(v4) => {
                                if address_v4.is_none() {
                                    address_v4 = Some(v4);
                                }
                            }
                            IpAddr::V6(v6) => {
                                if address_v6.is_none() {
                                    address_v6 = Some(v6);
                                }
                            }
                        }
                    }
                }
                (Section::Interface, "dns") => {}
                (Section::Peer, "publickey") => {
                    peer_public_key = Some(parse_key(value, "PublicKey")?);
                }
                (Section::Peer, "presharedkey") => {
                    preshared_key = Some(parse_key(value, "PresharedKey")?);
                }
                (Section::Peer, "endpoint") => {
                    let endpoint_value = value.parse::<SocketAddr>().map_err(|_| {
                        "invalid Endpoint: expected an IP address with a port \
                         (hostname endpoints are not supported)"
                            .to_string()
                    })?;
                    endpoint = Some(endpoint_value);
                }
                (Section::Peer, "allowedips") => {}
                (Section::Peer, "persistentkeepalive") => {
                    let secs = value
                        .parse::<u16>()
                        .map_err(|_| "invalid PersistentKeepalive: expected seconds".to_string())?;
                    persistent_keepalive = if secs == 0 { None } else { Some(secs) };
                }
                _ => {}
            }
        }

        let private_key =
            private_key.ok_or_else(|| "missing PrivateKey in [Interface]".to_string())?;
        let peer_public_key =
            peer_public_key.ok_or_else(|| "missing PublicKey in [Peer]".to_string())?;
        let endpoint = endpoint.ok_or_else(|| "missing Endpoint in [Peer]".to_string())?;
        if address_v4.is_none() && address_v6.is_none() {
            return Err("missing Address in [Interface]".to_string());
        }

        Ok(WgConfig {
            private_key: StaticSecret::from(private_key),
            address_v4,
            address_v6,
            peer_public_key: PublicKey::from(peer_public_key),
            preshared_key,
            endpoint,
            persistent_keepalive,
        })
    }
}

impl TunnelExit {
    /// Bind a UDP socket and spawn the WireGuard tunnel on the current Tokio runtime.
    ///
    /// The socket is left unconnected so it survives host network changes; all
    /// traffic is aimed at the configured endpoint with `send_to`.
    pub fn start_wg(cfg: WgConfig) -> Result<TunnelExit, String> {
        let handle = tokio::runtime::Handle::try_current()
            .map_err(|_| "WireGuard exit requires a Tokio runtime".to_string())?;
        let bind_addr = if cfg.endpoint.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        let socket = std::net::UdpSocket::bind(bind_addr)
            .map_err(|err| format!("bind WireGuard UDP socket {bind_addr}: {err}"))?;
        socket
            .set_nonblocking(true)
            .map_err(|err| format!("configure WireGuard UDP socket: {err}"))?;
        let _guard = handle.enter();
        let udp = UdpSocket::from_std(socket)
            .map_err(|err| format!("register WireGuard UDP socket: {err}"))?;
        start_on(cfg, udp, handle)
    }
}

fn start_on(
    cfg: WgConfig,
    udp: UdpSocket,
    handle: tokio::runtime::Handle,
) -> Result<TunnelExit, String> {
    if cfg.address_v4.is_none() && cfg.address_v6.is_none() {
        return Err("WireGuard config has no tunnel Address".to_string());
    }
    for ip in [
        cfg.address_v4.map(IpAddr::V4),
        cfg.address_v6.map(IpAddr::V6),
    ]
    .into_iter()
    .flatten()
    {
        validate_tunnel_address(ip)?;
    }
    let (address_v4, address_v6) = (cfg.address_v4, cfg.address_v6);
    let link = Link::Wg(Box::new(WgLink::new(cfg, udp)));
    Ok(TunnelExit::spawn(link, address_v4, address_v6, handle))
}

struct LinkError {
    message: String,
    from_udp_send: bool,
}

/// What [`WgLink::input`] received: a datagram length and source in the link's buffer.
pub(crate) type WgInput = io::Result<(usize, SocketAddr)>;

/// boringtun over an unconnected UDP socket.
pub(crate) struct WgLink {
    tunn: Tunn,
    private_key: StaticSecret,
    peer_public_key: PublicKey,
    preshared_key: Option<[u8; 32]>,
    keepalive: Option<u16>,
    udp: UdpSocket,
    endpoint: SocketAddr,
    udp_buf: Vec<u8>,
    scratch: Vec<u8>,
    send_buf: Vec<u8>,
    error: Option<LinkError>,
    /// The session expired; connections inside it must fail.
    session_reset: bool,
    /// A handshake initiation must be emitted on the next tick.
    need_handshake: bool,
    /// The pending initiation must be sent even if one is already in flight (network changed:
    /// the old one went out on a path that may no longer exist).
    force_handshake: bool,
    /// Whether the previous status refresh saw a fresh handshake.
    handshake_was_fresh: bool,
    /// Handshake age at the previous refresh, for rekey detection.
    last_handshake_age: Option<Duration>,
}

impl WgLink {
    fn new(cfg: WgConfig, udp: UdpSocket) -> WgLink {
        let tunn = Tunn::new(
            cfg.private_key.clone(),
            cfg.peer_public_key,
            cfg.preshared_key,
            cfg.persistent_keepalive,
            1,
            None,
        );
        WgLink {
            tunn,
            private_key: cfg.private_key,
            peer_public_key: cfg.peer_public_key,
            preshared_key: cfg.preshared_key,
            keepalive: cfg.persistent_keepalive,
            udp,
            endpoint: cfg.endpoint,
            udp_buf: vec![0u8; PACKET_BUF],
            scratch: vec![0u8; PACKET_BUF],
            send_buf: vec![0u8; PACKET_BUF],
            error: None,
            session_reset: false,
            need_handshake: true,
            force_handshake: false,
            handshake_was_fresh: false,
            last_handshake_age: None,
        }
    }

    /// Cancel safe: `recv_from` only completes with a datagram in `udp_buf`.
    pub(crate) async fn input(&mut self) -> WgInput {
        self.udp.recv_from(&mut self.udp_buf).await
    }

    pub(crate) async fn handle(&mut self, input: WgInput, device: &mut TunDevice) {
        match input {
            Ok((len, source)) => {
                self.on_datagram(len, source, device).await;
                // Drain a bounded batch so a packet flood cannot starve commands or timers.
                for _ in 1..BATCH {
                    match self.udp.try_recv_from(&mut self.udp_buf) {
                        Ok((len, source)) => self.on_datagram(len, source, device).await,
                        Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                        Err(err) => {
                            self.record_error(format!("WireGuard UDP receive: {err}"));
                            break;
                        }
                    }
                }
            }
            Err(err) => self.record_error(format!("WireGuard UDP receive: {err}")),
        }
    }

    pub(crate) async fn on_tick(&mut self, device: &mut TunDevice) {
        if self.need_handshake {
            self.send_handshake_initiation(device).await;
        }
        let mut scratch = std::mem::take(&mut self.scratch);
        let result = self.tunn.update_timers(&mut scratch);
        self.handle_tunn_result(result, device).await;
        self.scratch = scratch;
        if self.need_handshake {
            self.send_handshake_initiation(device).await;
        }
    }

    async fn send_handshake_initiation(&mut self, device: &mut TunDevice) {
        self.need_handshake = false;
        let force = std::mem::take(&mut self.force_handshake);
        let mut scratch = std::mem::take(&mut self.scratch);
        let result = self.tunn.format_handshake_initiation(&mut scratch, force);
        self.handle_tunn_result(result, device).await;
        self.scratch = scratch;
    }

    pub(crate) async fn send_ip(&mut self, packet: &[u8], device: &mut TunDevice) {
        let mut out = std::mem::take(&mut self.send_buf);
        let result = self.tunn.encapsulate(packet, &mut out);
        self.handle_tunn_result(result, device).await;
        self.send_buf = out;
    }

    pub(crate) fn initiate_handshake(&mut self) {
        self.need_handshake = true;
        self.force_handshake = true;
    }

    pub(crate) fn take_reset(&mut self) -> Option<&'static str> {
        std::mem::take(&mut self.session_reset).then_some("WireGuard session expired")
    }

    pub(crate) fn refresh(&mut self) -> (TunnelStatus, bool) {
        let (age, ..) = self.tunn.stats();
        let secs = age.map(|duration| duration.as_secs());
        let fresh = secs.is_some_and(|secs| secs <= HANDSHAKE_FRESH.as_secs());
        // A completed handshake (first or rekey) clears stale transport errors.
        if fresh && !self.handshake_was_fresh {
            self.error = None;
        }
        if let (Some(age), Some(previous)) = (age, self.last_handshake_age) {
            if age < previous {
                self.error = None;
            }
        }
        self.last_handshake_age = age;
        self.handshake_was_fresh = fresh;
        let state = if self.error.is_some() {
            "error"
        } else if fresh {
            "up"
        } else {
            "connecting"
        };
        let status = TunnelStatus {
            state,
            last_handshake_secs_ago: secs,
            error: self.error.as_ref().map(|e| e.message.clone()),
        };
        (status, fresh)
    }

    fn reset_tunnel(&mut self) {
        self.tunn = Tunn::new(
            self.private_key.clone(),
            self.peer_public_key,
            self.preshared_key,
            self.keepalive,
            1,
            None,
        );
        self.need_handshake = true;
        self.handshake_was_fresh = false;
        self.last_handshake_age = None;
        self.session_reset = true;
    }

    fn record_error(&mut self, message: String) {
        self.error = Some(LinkError {
            message,
            from_udp_send: false,
        });
    }

    async fn send_udp(&mut self, packet: &[u8]) {
        match self.udp.send_to(packet, self.endpoint).await {
            Ok(_) => {
                if self.error.as_ref().is_some_and(|e| e.from_udp_send) {
                    self.error = None;
                }
            }
            Err(err) => {
                self.error = Some(LinkError {
                    message: format!("WireGuard UDP send: {err}"),
                    from_udp_send: true,
                });
            }
        }
    }

    async fn on_datagram(&mut self, len: usize, source: SocketAddr, device: &mut TunDevice) {
        if source != self.endpoint {
            return;
        }
        let mut scratch = std::mem::take(&mut self.scratch);
        let mut result =
            self.tunn
                .decapsulate(Some(source.ip()), &self.udp_buf[..len], &mut scratch);
        loop {
            match result {
                TunnResult::WriteToNetwork(packet) => {
                    self.send_udp(packet).await;
                    // boringtun may have queued further control packets.
                    result = self.tunn.decapsulate(None, &[], &mut scratch);
                }
                other => {
                    self.handle_tunn_result(other, device).await;
                    break;
                }
            }
        }
        self.scratch = scratch;
    }

    async fn handle_tunn_result(&mut self, result: TunnResult<'_>, device: &mut TunDevice) {
        match result {
            TunnResult::Done => {}
            TunnResult::Err(WireGuardError::ConnectionExpired) => {
                self.reset_tunnel();
                self.record_error("WireGuard session expired; restarting handshake".to_string());
            }
            // Routine per-packet failures (stale counters, foreign packets,
            // spoofed traffic) say nothing about tunnel health.
            TunnResult::Err(
                WireGuardError::DuplicateCounter
                | WireGuardError::InvalidCounter
                | WireGuardError::WrongIndex
                | WireGuardError::InvalidPacket
                | WireGuardError::WrongPacketType
                | WireGuardError::IncorrectPacketLength
                | WireGuardError::UnexpectedPacket
                | WireGuardError::InvalidMac
                | WireGuardError::InvalidAeadTag
                | WireGuardError::WrongKey
                | WireGuardError::InvalidTai64nTimestamp
                | WireGuardError::WrongTai64nTimestamp
                | WireGuardError::NoCurrentSession
                | WireGuardError::UnderLoad,
            ) => {}
            TunnResult::Err(err) => {
                self.record_error(format!("WireGuard: {err:?}"));
            }
            TunnResult::WriteToNetwork(packet) => {
                self.send_udp(packet).await;
            }
            TunnResult::WriteToTunnelV4(packet, _) | TunnResult::WriteToTunnelV6(packet, _) => {
                // Authenticated data proves the session is healthy.
                self.error = None;
                device.push_rx(packet);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tunnel::{Stack, POOL_CAP};
    use smoltcp::socket::tcp::{self, Socket as TcpSocket, SocketBuffer};
    use std::time::Instant;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const WG_BUF: usize = PACKET_BUF;

    const PRIVATE: &str = "yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=";
    const PEER: &str = "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=";

    fn sample_config() -> String {
        format!(
            "[Interface]\n\
             PrivateKey = {PRIVATE}\n\
             Address = 10.2.0.2/32, 2a07:b944::2:2/128\n\
             DNS = 10.2.0.1, 2a07:b944::2:1\n\
             \n\
             [Peer]\n\
             PublicKey = {PEER}\n\
             AllowedIPs = 0.0.0.0/0, ::/0\n\
             Endpoint = 149.88.103.163:51820\n\
             PersistentKeepalive = 25\n"
        )
    }

    #[test]
    fn parses_valid_config() {
        let cfg = WgConfig::parse(&sample_config()).expect("valid config");
        assert_eq!(cfg.address_v4, Some(Ipv4Addr::new(10, 2, 0, 2)));
        assert_eq!(
            cfg.address_v6,
            Some("2a07:b944::2:2".parse::<Ipv6Addr>().unwrap())
        );
        assert_eq!(
            cfg.endpoint,
            "149.88.103.163:51820".parse::<SocketAddr>().unwrap()
        );
        assert_eq!(cfg.persistent_keepalive, Some(25));
        assert!(cfg.preshared_key.is_none());
    }

    #[test]
    fn parses_ipv6_endpoint_and_comments() {
        let text = format!(
            "# leading comment\n\
             ; semicolon comment\n\
             [interface]\n\
             privatekey = {PRIVATE}\n\
             address = fd00::2/128\n\
             [peer]\n\
             publickey = {PEER}\n\
             presharedkey = {PRIVATE}\n\
             endpoint = [2a02:6ea0:d33b:6280::10]:51820 # trailing ; too\n\
             persistentkeepalive = 0\n"
        );
        let cfg = WgConfig::parse(&text).expect("valid config");
        assert!(cfg.address_v4.is_none());
        assert_eq!(cfg.address_v6, Some("fd00::2".parse::<Ipv6Addr>().unwrap()));
        assert_eq!(
            cfg.endpoint,
            "[2a02:6ea0:d33b:6280::10]:51820"
                .parse::<SocketAddr>()
                .unwrap()
        );
        assert!(cfg.preshared_key.is_some());
        assert_eq!(cfg.persistent_keepalive, None);
    }

    #[test]
    fn rejects_missing_keys() {
        let missing_private = sample_config().replace(PRIVATE, "");
        let err = WgConfig::parse(&missing_private).unwrap_err();
        assert!(err.contains("PrivateKey"), "unexpected error: {err}");

        let missing_peer = sample_config().replace(PEER, "");
        let err = WgConfig::parse(&missing_peer).unwrap_err();
        assert!(err.contains("PublicKey"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_hostname_endpoint() {
        let text = sample_config().replace("149.88.103.163:51820", "vpn.example.com:51820");
        let err = WgConfig::parse(&text).unwrap_err();
        assert!(err.contains("Endpoint"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_non_unicast_addresses() {
        for address in ["255.255.255.255/32", "0.0.0.0/0", "::", "ff02::1/128"] {
            let text = sample_config().replace("10.2.0.2/32", address);
            let err = WgConfig::parse(&text).unwrap_err();
            assert!(
                err.contains("unicast"),
                "address {address} unexpectedly accepted or wrong error: {err}"
            );
        }
    }

    #[test]
    fn errors_do_not_echo_keys() {
        let secret = "not-a-valid-secret-key";
        let text = sample_config().replace(PRIVATE, secret);
        let err = WgConfig::parse(&text).unwrap_err();
        assert!(!err.contains(secret), "error leaked key material: {err}");
    }

    #[test]
    fn debug_redacts_keys() {
        let cfg = WgConfig::parse(&sample_config()).expect("valid config");
        let debug = format!("{cfg:?}");
        assert!(debug.contains("<redacted>"));
        assert!(
            !debug.contains(PRIVATE),
            "debug leaked private key: {debug}"
        );
        assert!(!debug.contains(PEER), "debug leaked peer key: {debug}");
    }

    fn keypair(seed: u8) -> (StaticSecret, PublicKey) {
        let secret = StaticSecret::from([seed; 32]);
        let public = PublicKey::from(&secret);
        (secret, public)
    }

    fn test_config(
        secret: StaticSecret,
        peer: PublicKey,
        address: Ipv4Addr,
        endpoint: SocketAddr,
    ) -> WgConfig {
        WgConfig {
            private_key: secret,
            address_v4: Some(address),
            address_v6: None,
            peer_public_key: peer,
            preshared_key: None,
            endpoint,
            persistent_keepalive: Some(1),
        }
    }

    #[derive(Clone, Copy, PartialEq)]
    enum PeerMode {
        Echo,
        ResetAfterData,
        EchoAndClose,
    }

    /// Minimal far-side peer: its own boringtun Tunn plus a smoltcp stack with
    /// a single listening TCP socket whose behaviour is selected by `mode`.
    async fn run_peer(
        mut tunn: Tunn,
        udp: UdpSocket,
        endpoint: SocketAddr,
        mut stack: Stack,
        port: u16,
        mode: PeerMode,
    ) {
        let mut listen = TcpSocket::new(
            SocketBuffer::new(vec![0u8; 64 * 1024]),
            SocketBuffer::new(vec![0u8; 64 * 1024]),
        );
        listen.listen(port).expect("listen on tunnel address");
        let handle = stack.sockets.add(listen);

        let mut udp_buf = vec![0u8; WG_BUF];
        let mut scratch = vec![0u8; WG_BUF];
        let mut send_buf = vec![0u8; WG_BUF];
        let mut pending: Vec<u8> = Vec::new();
        let mut pending_offset = 0usize;
        let mut peer_fin = false;
        let mut reset_sent = false;
        let mut tick = tokio::time::interval(Duration::from_millis(20));

        loop {
            tokio::select! {
                result = udp.recv_from(&mut udp_buf) => {
                    if let Ok((len, source)) = result {
                        if source == endpoint {
                            let packet = &udp_buf[..len];
                            match tunn.decapsulate(Some(source.ip()), packet, &mut scratch) {
                                TunnResult::WriteToNetwork(out) => {
                                    let _ = udp.send_to(out, endpoint).await;
                                }
                                TunnResult::WriteToTunnelV4(packet, _)
                                | TunnResult::WriteToTunnelV6(packet, _) => {
                                    stack.device.push_rx(packet);
                                }
                                _ => {}
                            }
                        }
                    }
                }
                _ = tick.tick() => {
                    if let TunnResult::WriteToNetwork(out) = tunn.update_timers(&mut scratch) {
                        let _ = udp.send_to(out, endpoint).await;
                    }
                }
            }

            stack.poll();
            while let Some(packet) = stack.device.tx.pop_front() {
                if let TunnResult::WriteToNetwork(out) = tunn.encapsulate(&packet, &mut send_buf) {
                    let _ = udp.send_to(out, endpoint).await;
                }
                if stack.device.tx_free.len() < POOL_CAP {
                    stack.device.tx_free.push(packet);
                }
            }

            let socket = stack.sockets.get_mut::<TcpSocket>(handle);

            if mode == PeerMode::ResetAfterData {
                if !reset_sent {
                    let mut buffer = [0u8; 1024];
                    if matches!(socket.recv_slice(&mut buffer), Ok(len) if len > 0) {
                        socket.abort();
                        reset_sent = true;
                    }
                }
                continue;
            }

            while pending_offset < pending.len() {
                match socket.send_slice(&pending[pending_offset..]) {
                    Ok(0) | Err(_) => break,
                    Ok(sent) => pending_offset += sent,
                }
            }
            if pending_offset == pending.len() {
                pending.clear();
                pending_offset = 0;
            }

            if !peer_fin && pending.len() - pending_offset < 64 * 1024 {
                let mut buffer = [0u8; 8192];
                match socket.recv_slice(&mut buffer) {
                    Ok(0) => {}
                    Ok(len) => pending.extend_from_slice(&buffer[..len]),
                    Err(tcp::RecvError::Finished) => peer_fin = true,
                    Err(tcp::RecvError::InvalidState) => {}
                }
            }

            if mode == PeerMode::EchoAndClose && peer_fin && pending_offset == pending.len() {
                match socket.state() {
                    tcp::State::Established | tcp::State::CloseWait => socket.close(),
                    _ => {}
                }
            }
        }
    }

    async fn start_pair(mode: PeerMode) -> (TunnelExit, tokio::task::JoinHandle<()>) {
        let (server_secret, server_public) = keypair(7);
        let (client_secret, client_public) = keypair(9);
        let server_udp = UdpSocket::bind("127.0.0.1:0").await.expect("bind server");
        let client_udp = UdpSocket::bind("127.0.0.1:0").await.expect("bind client");
        let server_addr = server_udp.local_addr().expect("server addr");
        let client_addr = client_udp.local_addr().expect("client addr");
        let server_cfg = test_config(
            server_secret,
            client_public,
            Ipv4Addr::new(10, 66, 0, 2),
            client_addr,
        );
        let client_cfg = test_config(
            client_secret,
            server_public,
            Ipv4Addr::new(10, 66, 0, 1),
            server_addr,
        );
        let server_stack = Stack::new(server_cfg.address_v4, None, MTU);
        let server_tunn = Tunn::new(
            server_cfg.private_key.clone(),
            server_cfg.peer_public_key,
            None,
            Some(1),
            1,
            None,
        );
        let peer = tokio::spawn(run_peer(
            server_tunn,
            server_udp,
            client_addr,
            server_stack,
            9,
            mode,
        ));
        let exit = start_on(client_cfg, client_udp, tokio::runtime::Handle::current())
            .expect("start client exit");
        (exit, peer)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn handshake_and_echo_over_two_peers() {
        let (server_secret, server_public) = keypair(7);
        let (client_secret, client_public) = keypair(9);

        let server_udp = UdpSocket::bind("127.0.0.1:0").await.expect("bind server");
        let client_udp = UdpSocket::bind("127.0.0.1:0").await.expect("bind client");
        let server_addr = server_udp.local_addr().expect("server addr");
        let client_addr = client_udp.local_addr().expect("client addr");

        let server_cfg = test_config(
            server_secret,
            client_public,
            Ipv4Addr::new(10, 66, 0, 2),
            client_addr,
        );
        let client_cfg = test_config(
            client_secret,
            server_public,
            Ipv4Addr::new(10, 66, 0, 1),
            server_addr,
        );

        let server_stack = Stack::new(server_cfg.address_v4, None, MTU);
        let server_tunn = Tunn::new(
            server_cfg.private_key.clone(),
            server_cfg.peer_public_key,
            None,
            Some(1),
            1,
            None,
        );
        let echo = tokio::spawn(run_peer(
            server_tunn,
            server_udp,
            client_addr,
            server_stack,
            9,
            PeerMode::Echo,
        ));

        let exit = start_on(client_cfg, client_udp, tokio::runtime::Handle::current())
            .expect("start client exit");

        let mut stream = tokio::time::timeout(
            Duration::from_secs(8),
            exit.connect("10.66.0.2:9".parse().unwrap(), Duration::from_secs(5)),
        )
        .await
        .expect("connect timeout")
        .expect("connect failed");

        stream
            .write_all(b"hello wireguard")
            .await
            .expect("write payload");

        let mut echoed = vec![0u8; 15];
        tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut echoed))
            .await
            .expect("read timeout")
            .expect("read echo");
        assert_eq!(&echoed, b"hello wireguard");

        let payload: Vec<u8> = (0..128 * 1024).map(|i| (i % 251) as u8).collect();
        stream
            .write_all(&payload)
            .await
            .expect("write bulk payload");
        let mut bulk_echo = vec![0u8; payload.len()];
        tokio::time::timeout(Duration::from_secs(10), stream.read_exact(&mut bulk_echo))
            .await
            .expect("bulk read timeout")
            .expect("read bulk echo");
        assert_eq!(bulk_echo, payload, "bulk echo corrupted");

        let mut became_up = false;
        for _ in 0..100 {
            if exit.status().state == "up" {
                became_up = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(became_up, "tunnel never reported up: {:?}", exit.status());

        exit.shutdown();
        echo.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn graceful_close_delivers_all_data_and_fin() {
        let (exit, peer) = start_pair(PeerMode::EchoAndClose).await;
        assert!(exit.supports_ip(IpAddr::V4(Ipv4Addr::new(10, 66, 0, 2))));
        assert!(!exit.supports_ip(IpAddr::V6(Ipv6Addr::LOCALHOST)));

        let mut stream = tokio::time::timeout(
            Duration::from_secs(8),
            exit.connect("10.66.0.2:9".parse().unwrap(), Duration::from_secs(5)),
        )
        .await
        .expect("connect timeout")
        .expect("connect failed");

        let payload: Vec<u8> = (0..64 * 1024).map(|i| (i % 239) as u8).collect();
        stream.write_all(&payload).await.expect("write payload");
        stream.shutdown().await.expect("shutdown");
        let mut echoed = Vec::new();
        tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut echoed))
            .await
            .expect("read timeout")
            .expect("read echo");
        assert_eq!(echoed, payload, "graceful close lost or truncated data");

        drop(stream);
        exit.shutdown();
        peer.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reset_surfaces_connection_reset() {
        let (exit, peer) = start_pair(PeerMode::ResetAfterData).await;
        let mut stream = tokio::time::timeout(
            Duration::from_secs(8),
            exit.connect("10.66.0.2:9".parse().unwrap(), Duration::from_secs(5)),
        )
        .await
        .expect("connect timeout")
        .expect("connect failed");

        stream.write_all(b"x").await.expect("write byte");
        let mut byte = [0u8; 1];
        match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut byte)).await {
            Ok(Err(err)) => assert_eq!(err.kind(), io::ErrorKind::ConnectionReset),
            Ok(Ok(0)) => panic!("RST was reported as clean EOF"),
            Ok(Ok(_)) => panic!("unexpected data from reset peer"),
            Err(_) => panic!("timed out waiting for the reset"),
        }
        drop(stream);
        exit.shutdown();
        peer.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn connect_fails_fast_without_handshake() {
        let (secret, public) = keypair(3);
        let dead = UdpSocket::bind("127.0.0.1:0").await.expect("bind dead");
        let dead_addr = dead.local_addr().expect("dead addr");
        drop(dead);
        let cfg = test_config(secret, public, Ipv4Addr::new(10, 1, 0, 1), dead_addr);
        let udp = UdpSocket::bind("127.0.0.1:0").await.expect("bind client");
        let exit = start_on(cfg, udp, tokio::runtime::Handle::current()).expect("start exit");

        let started = Instant::now();
        let result = tokio::time::timeout(
            Duration::from_secs(10),
            exit.connect("10.1.0.2:80".parse().unwrap(), Duration::from_secs(1)),
        )
        .await
        .expect("outer timeout");
        let err = match result {
            Ok(_) => panic!("connect unexpectedly succeeded"),
            Err(err) => err,
        };
        assert_eq!(err.kind(), io::ErrorKind::NotConnected);
        assert!(
            err.to_string().contains("handshake not established"),
            "unexpected error: {err}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "handshake gate took {:?}",
            started.elapsed()
        );
        exit.shutdown();
    }

    #[tokio::test]
    async fn udp_send_error_clears_on_next_send_but_protocol_error_stays() {
        let (secret, public) = keypair(11);
        let peer_udp = UdpSocket::bind("127.0.0.1:0").await.expect("bind peer");
        let peer_addr = peer_udp.local_addr().expect("peer addr");
        let client_udp = UdpSocket::bind("127.0.0.1:0").await.expect("bind client");
        let cfg = test_config(secret, public, Ipv4Addr::new(10, 2, 0, 1), peer_addr);
        let mut link = WgLink::new(cfg, client_udp);

        // Oversized datagram triggers EMSGSIZE on send_to, setting a UDP-send error.
        let oversized = vec![0u8; 65536];
        link.send_udp(&oversized).await;
        let (st, _) = link.refresh();
        assert_eq!(st.state, "error");
        assert!(
            st.error.as_deref().is_some_and(|m| m.starts_with("WireGuard UDP send:")),
            "unexpected error: {:?}",
            st.error
        );

        // Next successful UDP send clears the send error.
        link.send_udp(b"ok").await;
        let (st, _) = link.refresh();
        assert_eq!(st.state, "connecting");
        assert!(st.error.is_none(), "send error should have cleared: {:?}", st.error);

        // Non-send (protocol) errors must NOT be cleared by a subsequent UDP send.
        link.record_error("WireGuard: InvalidState".to_string());
        assert_eq!(link.refresh().0.state, "error");
        link.send_udp(b"ok").await;
        let (st, _) = link.refresh();
        assert_eq!(st.state, "error");
        assert_eq!(st.error.as_deref(), Some("WireGuard: InvalidState"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn initiate_handshake_emits_initiation_datagram() {
        let (secret, public) = keypair(12);
        let peer_udp = UdpSocket::bind("127.0.0.1:0").await.expect("bind peer");
        let peer_addr = peer_udp.local_addr().expect("peer addr");
        let client_udp = UdpSocket::bind("127.0.0.1:0").await.expect("bind client");
        let cfg = test_config(secret, public, Ipv4Addr::new(10, 3, 0, 1), peer_addr);
        let exit = start_on(cfg, client_udp, tokio::runtime::Handle::current()).expect("start exit");

        let mut buf = [0u8; 256];
        // Drain the initial handshake initiation sent on startup.
        let (n1, _) = tokio::time::timeout(Duration::from_secs(2), peer_udp.recv_from(&mut buf))
            .await
            .expect("initial handshake timeout")
            .expect("recv initial handshake");
        assert_eq!(n1, 148);
        assert_eq!(buf[0], 1);

        // Request an immediate fresh handshake initiation (e.g., on network change).
        exit.initiate_handshake();
        let (n2, _) = tokio::time::timeout(Duration::from_secs(1), peer_udp.recv_from(&mut buf))
            .await
            .expect("re-handshake timeout")
            .expect("recv re-handshake");
        assert_eq!(n2, 148);
        assert_eq!(buf[0], 1);

        exit.shutdown();
    }

    /// Live check against the real access server. Ignored unless a config is
    /// supplied through `SAETGIL_WG_CONF`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore]
    async fn test_live_wg_http() {
        let path = std::env::var("SAETGIL_WG_CONF")
            .expect("SAETGIL_WG_CONF must point at a WireGuard config");
        let text = std::fs::read_to_string(&path).expect("read WireGuard config");
        let cfg = WgConfig::parse(&text).expect("parse WireGuard config");
        let exit = TunnelExit::start_wg(cfg).expect("start WireGuard exit");

        let mut stream = tokio::time::timeout(
            Duration::from_secs(25),
            exit.connect(
                "1.1.1.1:80".parse().expect("destination"),
                Duration::from_secs(20),
            ),
        )
        .await
        .expect("connect timeout")
        .expect("connect failed");

        stream
            .write_all(
                // one.one.one.one/cdn-cgi/trace now 301s HTTP to HTTPS;
                // the Cloudflare zone answers the same path in plaintext.
                b"GET /cdn-cgi/trace HTTP/1.1\r\n\
                  Host: cloudflare.com\r\n\
                  Connection: close\r\n\
                  \r\n",
            )
            .await
            .expect("write request");

        let mut response = Vec::new();
        tokio::time::timeout(Duration::from_secs(30), stream.read_to_end(&mut response))
            .await
            .expect("read timeout")
            .expect("read response");

        let mut up = false;
        for _ in 0..100 {
            if exit.status().state == "up" {
                up = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(up, "tunnel never reported up: {:?}", exit.status());

        let text = String::from_utf8_lossy(&response);
        assert!(
            text.contains("loc="),
            "response did not contain loc=: {}",
            text.chars().take(200).collect::<String>()
        );
        for line in text.lines() {
            if line.starts_with("ip=") || line.starts_with("loc=") {
                println!("{line}");
            }
        }
        exit.shutdown();
    }
}
