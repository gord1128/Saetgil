//! Embedded userspace WireGuard exit.
//!
//! A single background task owns a boringtun [`Tunn`], an unconnected UDP
//! socket aimed at the configured endpoint, and a smoltcp interface. TCP
//! connections dialled through this module are carried inside the tunnel; the
//! host never installs routes or opens a utun device.
//!
//! The UDP socket is deliberately *unconnected* so it survives macOS network
//! changes (Wi-Fi switches, sleep/wake): boringtun timer traffic keeps going out
//! with `send_to`, and datagrams from any source other than the configured
//! endpoint are ignored.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use base64::Engine as _;
use boringtun::noise::errors::WireGuardError;
use boringtun::noise::{Tunn, TunnResult};
use boringtun::x25519::{PublicKey, StaticSecret};
use smoltcp::iface::{Config as IfaceConfig, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp::{self, Socket as TcpSocket, SocketBuffer};
use smoltcp::time::Instant as SmolInstant;
use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr, IpEndpoint};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, oneshot, watch};

/// How often tunnel timers (handshake retries, keepalives, retransmits) run.
const TICK: Duration = Duration::from_millis(100);
/// A handshake younger than this counts as an established tunnel.
const HANDSHAKE_FRESH: Duration = Duration::from_secs(180);
/// IP MTU advertised to smoltcp. WireGuard adds at most 32 bytes on the wire.
const MTU: usize = 1420;
/// Per-direction smoltcp TCP buffer.
const TCP_BUFFER: usize = 256 * 1024;
/// Stop pulling from a socket once this much data is queued for the reader.
const READ_HIGH_WATER: usize = 256 * 1024;
/// Resume pulling once the reader drains below this.
const READ_LOW_WATER: usize = 64 * 1024;
/// Size of one buffered read chunk handed to a [`WgStream`].
const READ_CHUNK: usize = 16 * 1024;
/// Large enough for any IPv4/IPv6 packet plus WireGuard framing.
const WG_BUF: usize = 65536;
/// Per-call write chunk admitted into the tunnel at once.
const WRITE_CHUNK: usize = 16 * 1024;
/// Maximum number of simultaneously dialled TCP connections.
const MAX_CONNECTIONS: usize = 256;
/// First ephemeral local port used for tunnel connections.
const PORT_RANGE_START: u16 = 49152;
/// Number of ports in the ephemeral range (49152..=65535).
const PORT_COUNT: u32 = 16384;
/// Upper bound on idle socket close before forcing an abort.
const LINGER: Duration = Duration::from_secs(2);
/// Abort a connection that stops making progress for this long.
const TCP_TIMEOUT: smoltcp::time::Duration = smoltcp::time::Duration::from_secs(60);
/// Keepalive probe interval for tunnel TCP sockets.
const TCP_KEEPALIVE: smoltcp::time::Duration = smoltcp::time::Duration::from_secs(30);
/// Maximum number of recycled packet buffers kept per direction.
const POOL_CAP: usize = 128;
/// Datagrams/commands handled per wakeup before servicing the stack.
const BATCH: usize = 32;
/// Longest wait for a fresh handshake before a dial fails fast.
const HANDSHAKE_GATE: Duration = Duration::from_secs(5);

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

/// Mirror the address acceptance rules smoltcp's `check_ip_addrs` enforces
/// before `Interface::update_ip_addrs`, so a config can never panic the pump.
fn validate_tunnel_address(ip: IpAddr) -> Result<(), String> {
    let rejected = match ip {
        IpAddr::V4(v4) => v4.is_unspecified() || v4.is_broadcast() || v4.is_multicast(),
        IpAddr::V6(v6) => v6.is_unspecified() || v6.is_multicast(),
    };
    if rejected {
        return Err("Address must be a unicast address".to_string());
    }
    Ok(())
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

/// Observable state of the WireGuard exit.
#[derive(Clone, Debug, serde::Serialize)]
pub struct WgStatus {
    /// `"connecting"`, `"up"` or `"error"`.
    pub state: &'static str,
    /// Seconds since the last completed handshake, if any.
    pub last_handshake_secs_ago: Option<u64>,
    /// Last transport or handshake failure, if any.
    pub error: Option<String>,
}

impl WgStatus {
    fn connecting() -> Self {
        WgStatus {
            state: "connecting",
            last_handshake_secs_ago: None,
            error: None,
        }
    }
}

type ConnectResult = io::Result<WgStream>;

enum Command {
    Connect {
        dst: SocketAddr,
        timeout: Duration,
        reply: oneshot::Sender<ConnectResult>,
    },
    Write {
        id: u64,
        data: Vec<u8>,
        ack: oneshot::Sender<io::Result<()>>,
    },
    Shutdown {
        id: u64,
    },
    Close {
        id: u64,
    },
    /// The reader drained its queue; wake the pump to pull more from smoltcp.
    ReadWake,
    /// Network changed: emit a fresh handshake initiation immediately.
    InitiateHandshake,
}

struct Inner {
    ctl: mpsc::UnboundedSender<Command>,
    status: Arc<Mutex<WgStatus>>,
    /// True while the last handshake is younger than [`HANDSHAKE_FRESH`].
    up: watch::Sender<bool>,
    has_v4: bool,
    has_v6: bool,
    shutdown: watch::Sender<bool>,
    stopped: Arc<AtomicBool>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        let _ = self.shutdown.send(true);
    }
}

/// Handle to the running exit task.
#[derive(Clone)]
pub struct WgExit {
    inner: Arc<Inner>,
}

impl WgExit {
    /// Bind a UDP socket and spawn the tunnel pump on the current Tokio runtime.
    ///
    /// The socket is left unconnected so it survives host network changes; all
    /// traffic is aimed at the configured endpoint with `send_to`.
    pub fn start(cfg: WgConfig) -> Result<WgExit, String> {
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

    /// Whether the configured tunnel has an Address of `ip`'s family.
    pub fn supports_ip(&self, ip: IpAddr) -> bool {
        match ip {
            IpAddr::V4(_) => self.inner.has_v4,
            IpAddr::V6(_) => self.inner.has_v6,
        }
    }

    /// Open a TCP stream to `dst` through the tunnel.
    ///
    /// If the tunnel has no fresh handshake yet, waits up to
    /// `min(timeout, 5s)` for one before spending a TCP socket on the dial.
    pub async fn connect(&self, dst: SocketAddr, timeout: Duration) -> io::Result<WgStream> {
        if self.inner.stopped.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "WireGuard exit is shut down",
            ));
        }
        if !*self.inner.up.borrow() {
            let mut up = self.inner.up.subscribe();
            let wait = timeout.min(HANDSHAKE_GATE);
            let established = tokio::time::timeout(wait, async {
                loop {
                    if *up.borrow_and_update() {
                        return true;
                    }
                    if up.changed().await.is_err() {
                        return false;
                    }
                }
            })
            .await
            .unwrap_or(false);
            if !established {
                return Err(io::Error::new(
                    io::ErrorKind::NotConnected,
                    "WireGuard handshake not established",
                ));
            }
        }
        let (reply_tx, reply_rx) = oneshot::channel();
        self.inner
            .ctl
            .send(Command::Connect {
                dst,
                timeout,
                reply: reply_tx,
            })
            .map_err(|_| {
                io::Error::new(io::ErrorKind::NotConnected, "WireGuard exit is shut down")
            })?;
        match tokio::time::timeout(timeout + Duration::from_secs(1), reply_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "WireGuard exit stopped",
            )),
            Err(_) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "WireGuard connect timed out",
            )),
        }
    }

    /// Snapshot the tunnel state.
    pub fn status(&self) -> WgStatus {
        match self.inner.status.lock() {
            Ok(status) => status.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Ask the pump to emit a fresh handshake initiation on the next service.
    pub fn initiate_handshake(&self) {
        if !self.inner.stopped.load(Ordering::Acquire) {
            let _ = self.inner.ctl.send(Command::InitiateHandshake);
        }
    }

    /// Stop the pump task. Subsequent connects fail.
    pub fn shutdown(&self) {
        self.inner.stopped.store(true, Ordering::Release);
        let _ = self.inner.shutdown.send(true);
    }
}

fn start_on(
    cfg: WgConfig,
    udp: UdpSocket,
    handle: tokio::runtime::Handle,
) -> Result<WgExit, String> {
    let status = Arc::new(Mutex::new(WgStatus::connecting()));
    let stopped = Arc::new(AtomicBool::new(false));
    let has_v4 = cfg.address_v4.is_some();
    let has_v6 = cfg.address_v6.is_some();
    let (ctl_tx, ctl_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (up_tx, _up_rx) = watch::channel(false);
    let pump = Pump::new(
        cfg,
        udp,
        ctl_rx,
        shutdown_rx,
        status.clone(),
        stopped.clone(),
        ctl_tx.clone(),
        up_tx.clone(),
    )?;
    handle.spawn(async move { pump.run().await });
    Ok(WgExit {
        inner: Arc::new(Inner {
            ctl: ctl_tx,
            status,
            up: up_tx,
            has_v4,
            has_v6,
            shutdown: shutdown_tx,
            stopped,
        }),
    })
}

// ---------------------------------------------------------------------------
// smoltcp virtual device
// ---------------------------------------------------------------------------

/// A medium-IP device whose inbound queue is fed from decapsulated WireGuard
/// payloads and whose outbound queue is drained into boringtun.
#[derive(Default)]
struct TunDevice {
    rx: VecDeque<Vec<u8>>,
    rx_free: Vec<Vec<u8>>,
    tx: VecDeque<Vec<u8>>,
    tx_free: Vec<Vec<u8>>,
}

impl TunDevice {
    fn recycle_tx(&mut self, buffer: Vec<u8>) {
        if buffer.capacity() <= WG_BUF && self.tx_free.len() < POOL_CAP {
            self.tx_free.push(buffer);
        }
    }

    fn push_rx(&mut self, packet: &[u8]) {
        let mut buffer = self.rx_free.pop().unwrap_or_default();
        buffer.clear();
        buffer.extend_from_slice(packet);
        self.rx.push_back(buffer);
    }
}

struct TunRxToken<'a> {
    buffer: Vec<u8>,
    free: &'a mut Vec<Vec<u8>>,
}

impl RxToken for TunRxToken<'_> {
    fn consume<R, F>(self, f: F) -> R
    where
        F: FnOnce(&[u8]) -> R,
    {
        f(&self.buffer)
    }
}

impl Drop for TunRxToken<'_> {
    fn drop(&mut self) {
        let buffer = std::mem::take(&mut self.buffer);
        if buffer.capacity() <= WG_BUF && self.free.len() < POOL_CAP {
            self.free.push(buffer);
        }
    }
}

struct TunTxToken<'a> {
    buffer: Vec<u8>,
    out: &'a mut VecDeque<Vec<u8>>,
}

impl TxToken for TunTxToken<'_> {
    fn consume<R, F>(mut self, len: usize, f: F) -> R
    where
        F: FnOnce(&mut [u8]) -> R,
    {
        self.buffer.clear();
        self.buffer.resize(len, 0);
        let result = f(&mut self.buffer);
        self.out.push_back(self.buffer);
        result
    }
}

impl Device for TunDevice {
    type RxToken<'a> = TunRxToken<'a>;
    type TxToken<'a> = TunTxToken<'a>;

    fn receive(
        &mut self,
        _timestamp: SmolInstant,
    ) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
        let packet = self.rx.pop_front()?;
        let buffer = self.tx_free.pop().unwrap_or_default();
        Some((
            TunRxToken {
                buffer: packet,
                free: &mut self.rx_free,
            },
            TunTxToken {
                buffer,
                out: &mut self.tx,
            },
        ))
    }

    fn transmit(&mut self, _timestamp: SmolInstant) -> Option<Self::TxToken<'_>> {
        let buffer = self.tx_free.pop().unwrap_or_default();
        Some(TunTxToken {
            buffer,
            out: &mut self.tx,
        })
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ip;
        caps.max_transmission_unit = MTU;
        caps
    }
}

struct Stack {
    iface: Interface,
    device: TunDevice,
    sockets: SocketSet<'static>,
    started: Instant,
}

impl Stack {
    fn new(cfg: &WgConfig) -> Stack {
        let mut device = TunDevice::default();
        let mut iface_config = IfaceConfig::new(HardwareAddress::Ip);
        iface_config.random_seed = random_seed();
        let mut iface = Interface::new(iface_config, &mut device, SmolInstant::from_micros(0));
        iface.update_ip_addrs(|addrs| {
            if let Some(v4) = cfg.address_v4 {
                let octets = v4.octets();
                let addr = IpAddress::v4(octets[0], octets[1], octets[2], octets[3]);
                let _ = addrs.push(IpCidr::new(addr, 32));
            }
            if let Some(v6) = cfg.address_v6 {
                let segments = v6.segments();
                let addr = IpAddress::v6(
                    segments[0],
                    segments[1],
                    segments[2],
                    segments[3],
                    segments[4],
                    segments[5],
                    segments[6],
                    segments[7],
                );
                let _ = addrs.push(IpCidr::new(addr, 128));
            }
        });
        // This is a point-to-point medium: a default route via our own tunnel
        // address makes smoltcp emit every destination over the device.
        if let Some(v4) = cfg.address_v4 {
            let octets = v4.octets();
            let gateway =
                smoltcp::wire::Ipv4Address::new(octets[0], octets[1], octets[2], octets[3]);
            let _ = iface.routes_mut().add_default_ipv4_route(gateway);
        }
        if let Some(v6) = cfg.address_v6 {
            let segments = v6.segments();
            let gateway = smoltcp::wire::Ipv6Address::new(
                segments[0],
                segments[1],
                segments[2],
                segments[3],
                segments[4],
                segments[5],
                segments[6],
                segments[7],
            );
            let _ = iface.routes_mut().add_default_ipv6_route(gateway);
        }
        Stack {
            iface,
            device,
            sockets: SocketSet::new(Vec::new()),
            started: Instant::now(),
        }
    }

    fn now(&self) -> SmolInstant {
        let micros = self.started.elapsed().as_micros().min(i64::MAX as u128) as i64;
        SmolInstant::from_micros(micros)
    }

    fn poll(&mut self) {
        let now = self.now();
        self.iface.poll(now, &mut self.device, &mut self.sockets);
    }
}

fn random_seed() -> u64 {
    let clock = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    clock ^ (u64::from(std::process::id())).rotate_left(32)
}

// ---------------------------------------------------------------------------
// Shared read queue
// ---------------------------------------------------------------------------

struct ReadState {
    chunks: VecDeque<Vec<u8>>,
    bytes: usize,
    eof: bool,
    /// Set by the pump when it stopped at the high-water mark; cleared when the
    /// reader crosses below the low-water mark and asks for more.
    paused: bool,
    error: Option<(io::ErrorKind, String)>,
    waker: Option<Waker>,
}

fn lock_read(read: &Mutex<ReadState>) -> std::sync::MutexGuard<'_, ReadState> {
    read.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn mark_read_eof(read: &Mutex<ReadState>) {
    let mut state = lock_read(read);
    state.eof = true;
    if let Some(waker) = state.waker.take() {
        waker.wake();
    }
}

fn fail_read(read: &Mutex<ReadState>, kind: io::ErrorKind, message: impl Into<String>) {
    let mut state = lock_read(read);
    state.error = Some((kind, message.into()));
    state.eof = true;
    if let Some(waker) = state.waker.take() {
        waker.wake();
    }
}

// ---------------------------------------------------------------------------
// Pump
// ---------------------------------------------------------------------------

struct WriteItem {
    data: Vec<u8>,
    offset: usize,
    ack: Option<oneshot::Sender<io::Result<()>>>,
}

struct Conn {
    handle: SocketHandle,
    local_port: u16,
    read: Arc<Mutex<ReadState>>,
    writes: VecDeque<WriteItem>,
    reply: Option<oneshot::Sender<ConnectResult>>,
    established: bool,
    deadline: Instant,
    local_shutdown: bool,
    /// The receive half is finished (clean FIN or fatal reset); stop reading.
    remote_eof: bool,
    /// Set when the owning [`WgStream`] was dropped.
    dropped: bool,
    /// Deadline for a graceful close before forcing an abort.
    linger: Option<Instant>,
    /// `socket.close()` has already been issued.
    close_sent: bool,
}

impl Conn {
    fn fail_writes(&mut self, kind: io::ErrorKind, message: &str) {
        for item in self.writes.drain(..) {
            if let Some(ack) = item.ack {
                let _ = ack.send(Err(io::Error::new(kind, message.to_string())));
            }
        }
    }
}

struct PumpError {
    message: String,
    from_udp_send: bool,
}

struct Pump {
    tunn: Tunn,
    private_key: StaticSecret,
    peer_public_key: PublicKey,
    preshared_key: Option<[u8; 32]>,
    keepalive: Option<u16>,
    udp: UdpSocket,
    endpoint: SocketAddr,
    address_v4: Option<Ipv4Addr>,
    address_v6: Option<Ipv6Addr>,
    stack: Stack,
    ctl_rx: mpsc::UnboundedReceiver<Command>,
    shutdown_rx: watch::Receiver<bool>,
    status: Arc<Mutex<WgStatus>>,
    stopped: Arc<AtomicBool>,
    stream_ctl: mpsc::UnboundedSender<Command>,
    up: watch::Sender<bool>,
    conns: HashMap<u64, Conn>,
    next_id: u64,
    next_port: u16,
    udp_buf: Vec<u8>,
    scratch: Vec<u8>,
    send_buf: Vec<u8>,
    error: Option<PumpError>,
    /// A handshake initiation must be emitted on the next service.
    need_handshake: bool,
    /// The pending initiation must be sent even if one is already in flight (network changed:
    /// the old one went out on a path that may no longer exist).
    force_handshake: bool,
    /// Whether the previous status refresh saw a fresh handshake.
    handshake_was_fresh: bool,
    /// Handshake age at the previous refresh, for rekey detection.
    last_handshake_age: Option<Duration>,
}

impl Pump {
    #[allow(clippy::too_many_arguments)]
    fn new(
        cfg: WgConfig,
        udp: UdpSocket,
        ctl_rx: mpsc::UnboundedReceiver<Command>,
        shutdown_rx: watch::Receiver<bool>,
        status: Arc<Mutex<WgStatus>>,
        stopped: Arc<AtomicBool>,
        stream_ctl: mpsc::UnboundedSender<Command>,
        up: watch::Sender<bool>,
    ) -> Result<Pump, String> {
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
        let stack = Stack::new(&cfg);
        let tunn = Tunn::new(
            cfg.private_key.clone(),
            cfg.peer_public_key,
            cfg.preshared_key,
            cfg.persistent_keepalive,
            1,
            None,
        );
        Ok(Pump {
            tunn,
            private_key: cfg.private_key,
            peer_public_key: cfg.peer_public_key,
            preshared_key: cfg.preshared_key,
            keepalive: cfg.persistent_keepalive,
            udp,
            endpoint: cfg.endpoint,
            address_v4: cfg.address_v4,
            address_v6: cfg.address_v6,
            stack,
            ctl_rx,
            shutdown_rx,
            status,
            stopped,
            stream_ctl,
            up,
            conns: HashMap::new(),
            next_id: 1,
            next_port: PORT_RANGE_START + (random_seed() % u64::from(PORT_COUNT)) as u16,
            udp_buf: vec![0u8; WG_BUF],
            scratch: vec![0u8; WG_BUF],
            send_buf: vec![0u8; WG_BUF],
            error: None,
            need_handshake: true,
            force_handshake: false,
            handshake_was_fresh: false,
            last_handshake_age: None,
        })
    }

    async fn run(mut self) {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Initiate the handshake immediately instead of waiting for traffic.
        self.service().await;
        loop {
            tokio::select! {
                _ = self.shutdown_rx.changed() => break,
                result = self.udp.recv_from(&mut self.udp_buf) => {
                    match result {
                        Ok((len, source)) => {
                            self.on_datagram(len, source).await;
                            // Drain a bounded batch so a packet flood cannot
                            // starve commands or timers.
                            for _ in 1..BATCH {
                                match self.udp.try_recv_from(&mut self.udp_buf) {
                                    Ok((len, source)) => self.on_datagram(len, source).await,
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
                command = self.ctl_rx.recv() => {
                    let Some(command) = command else { break };
                    self.handle_command(command);
                    for _ in 1..BATCH {
                        match self.ctl_rx.try_recv() {
                            Ok(command) => self.handle_command(command),
                            Err(_) => break,
                        }
                    }
                }
                _ = tick.tick() => {}
            }
            self.service().await;
        }
        self.close_all();
        self.stopped.store(true, Ordering::Release);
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
        for (_, mut conn) in self.conns.drain() {
            self.stack.sockets.remove(conn.handle);
            if let Some(reply) = conn.reply.take() {
                let _ = reply.send(Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    "WireGuard session expired",
                )));
            }
            conn.fail_writes(io::ErrorKind::ConnectionReset, "WireGuard session expired");
            fail_read(
                &conn.read,
                io::ErrorKind::ConnectionReset,
                "WireGuard session expired",
            );
        }
    }

    fn close_all(&mut self) {
        for (_, mut conn) in self.conns.drain() {
            self.stack.sockets.remove(conn.handle);
            if let Some(reply) = conn.reply.take() {
                let _ = reply.send(Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "WireGuard exit stopped",
                )));
            }
            conn.fail_writes(io::ErrorKind::ConnectionAborted, "WireGuard exit stopped");
            fail_read(
                &conn.read,
                io::ErrorKind::ConnectionAborted,
                "WireGuard exit stopped",
            );
        }
    }

    fn record_error(&mut self, message: String) {
        self.error = Some(PumpError {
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
                self.error = Some(PumpError {
                    message: format!("WireGuard UDP send: {err}"),
                    from_udp_send: true,
                });
            }
        }
    }

    async fn service(&mut self) {
        self.pump_timers().await;
        self.poll_and_flush().await;
        self.process_sockets();
        self.poll_and_flush().await;
        self.refresh_status();
    }

    async fn pump_timers(&mut self) {
        if self.need_handshake {
            self.need_handshake = false;
            let force = std::mem::take(&mut self.force_handshake);
            let mut scratch = std::mem::take(&mut self.scratch);
            let result = self.tunn.format_handshake_initiation(&mut scratch, force);
            self.handle_tunn_result(result).await;
            self.scratch = scratch;
        }
        let mut scratch = std::mem::take(&mut self.scratch);
        let result = self.tunn.update_timers(&mut scratch);
        self.handle_tunn_result(result).await;
        self.scratch = scratch;
        if self.need_handshake {
            self.need_handshake = false;
            let force = std::mem::take(&mut self.force_handshake);
            let mut scratch = std::mem::take(&mut self.scratch);
            let result = self.tunn.format_handshake_initiation(&mut scratch, force);
            self.handle_tunn_result(result).await;
            self.scratch = scratch;
        }
    }

    async fn on_datagram(&mut self, len: usize, source: SocketAddr) {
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
                    self.handle_tunn_result(other).await;
                    break;
                }
            }
        }
        self.scratch = scratch;
    }

    async fn handle_tunn_result(&mut self, result: TunnResult<'_>) {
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
                self.stack.device.push_rx(packet);
            }
        }
    }

    async fn poll_and_flush(&mut self) {
        self.stack.poll();
        while let Some(packet) = self.stack.device.tx.pop_front() {
            let mut out = std::mem::take(&mut self.send_buf);
            let result = self.tunn.encapsulate(&packet, &mut out);
            self.handle_tunn_result(result).await;
            self.send_buf = out;
            self.stack.device.recycle_tx(packet);
        }
    }

    fn handle_command(&mut self, command: Command) {
        match command {
            Command::Connect {
                dst,
                timeout,
                reply,
            } => self.start_connect(dst, timeout, reply),
            Command::Write { id, data, ack } => {
                let Some(conn) = self.conns.get_mut(&id) else {
                    let _ = ack.send(Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "WireGuard stream is closed",
                    )));
                    return;
                };
                if conn.local_shutdown || conn.dropped {
                    let _ = ack.send(Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "WireGuard stream is shut down",
                    )));
                    return;
                }
                conn.writes.push_back(WriteItem {
                    data,
                    offset: 0,
                    ack: Some(ack),
                });
            }
            Command::Shutdown { id } => {
                if let Some(conn) = self.conns.get_mut(&id) {
                    conn.local_shutdown = true;
                }
            }
            Command::Close { id } => {
                if let Some(conn) = self.conns.get_mut(&id) {
                    conn.dropped = true;
                    let socket = self.stack.sockets.get_mut::<TcpSocket>(conn.handle);
                    let state = socket.state();
                    let terminal = matches!(state, tcp::State::Closed | tcp::State::TimeWait);
                    let has_unsent = socket.send_queue() > 0 || !conn.writes.is_empty();
                    if terminal {
                        // Already torn down: drain and remove without an RST.
                    } else if conn.local_shutdown
                        || conn.close_sent
                        || has_unsent
                        || matches!(
                            state,
                            tcp::State::FinWait1
                                | tcp::State::FinWait2
                                | tcp::State::Closing
                                | tcp::State::LastAck
                        )
                    {
                        // Graceful: FIN after queued data, bounded linger.
                        conn.linger = Some(Instant::now() + LINGER);
                    } else {
                        // Dropped mid-stream without a shutdown: abort and
                        // queue the RST before the socket state is discarded.
                        socket.abort();
                        self.stack.poll();
                        conn.linger = Some(Instant::now());
                    }
                }
            }
            Command::ReadWake => {}
            Command::InitiateHandshake => {
                self.need_handshake = true;
                self.force_handshake = true;
            }
        }
    }

    fn allocate_port(&mut self) -> Option<u16> {
        let conns = &self.conns;
        let port = pick_free_port(self.next_port, |port| {
            conns.values().any(|conn| conn.local_port == port)
        })?;
        self.next_port = port;
        Some(port)
    }

    fn start_connect(
        &mut self,
        dst: SocketAddr,
        timeout: Duration,
        reply: oneshot::Sender<ConnectResult>,
    ) {
        if self.conns.len() >= MAX_CONNECTIONS {
            let _ = reply.send(Err(io::Error::other(format!(
                "WireGuard connection limit ({MAX_CONNECTIONS}) reached"
            ))));
            return;
        }
        let local_ip = match dst {
            SocketAddr::V4(_) => match self.address_v4 {
                Some(addr) => IpAddress::v4(
                    addr.octets()[0],
                    addr.octets()[1],
                    addr.octets()[2],
                    addr.octets()[3],
                ),
                None => {
                    let _ = reply.send(Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "WireGuard config has no IPv4 tunnel Address",
                    )));
                    return;
                }
            },
            SocketAddr::V6(_) => match self.address_v6 {
                Some(addr) => {
                    let s = addr.segments();
                    IpAddress::v6(s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7])
                }
                None => {
                    let _ = reply.send(Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "WireGuard config has no IPv6 tunnel Address",
                    )));
                    return;
                }
            },
        };
        let Some(local_port) = self.allocate_port() else {
            let _ = reply.send(Err(io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                "WireGuard ephemeral port range exhausted",
            )));
            return;
        };
        let mut socket = TcpSocket::new(
            SocketBuffer::new(vec![0u8; TCP_BUFFER]),
            SocketBuffer::new(vec![0u8; TCP_BUFFER]),
        );
        socket.set_timeout(Some(TCP_TIMEOUT));
        socket.set_keep_alive(Some(TCP_KEEPALIVE));
        if let Err(err) = socket.connect(
            self.stack.iface.context(),
            IpEndpoint::from(dst),
            (local_ip, local_port),
        ) {
            let _ = reply.send(Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("WireGuard TCP connect rejected: {err}"),
            )));
            return;
        }
        let handle = self.stack.sockets.add(socket);
        let id = self.next_id;
        self.next_id += 1;
        self.conns.insert(
            id,
            Conn {
                handle,
                local_port,
                read: Arc::new(Mutex::new(ReadState {
                    chunks: VecDeque::new(),
                    bytes: 0,
                    eof: false,
                    paused: false,
                    error: None,
                    waker: None,
                })),
                writes: VecDeque::new(),
                reply: Some(reply),
                established: false,
                deadline: Instant::now() + timeout,
                local_shutdown: false,
                remote_eof: false,
                dropped: false,
                linger: None,
                close_sent: false,
            },
        );
    }

    fn process_sockets(&mut self) {
        let conns = &mut self.conns;
        let sockets = &mut self.stack.sockets;
        let ctl = self.stream_ctl.clone();
        let now = Instant::now();
        let mut remove = Vec::new();
        let mut need_poll = false;

        for (id, conn) in conns.iter_mut() {
            let socket = sockets.get_mut::<TcpSocket>(conn.handle);
            let state = socket.state();

            // ---- connection setup ----
            if conn.reply.is_some() {
                if handshake_complete(state) {
                    let reply = conn.reply.take().expect("checked above");
                    let stream = WgStream::new(*id, ctl.clone(), conn.read.clone());
                    if reply.send(Ok(stream)).is_err() {
                        socket.abort();
                        need_poll = true;
                        remove.push(*id);
                        continue;
                    }
                    conn.established = true;
                } else if matches!(state, tcp::State::Closed | tcp::State::TimeWait) {
                    if let Some(reply) = conn.reply.take() {
                        let _ = reply.send(Err(io::Error::new(
                            io::ErrorKind::ConnectionRefused,
                            "WireGuard TCP connection refused",
                        )));
                    }
                    socket.abort();
                    need_poll = true;
                    remove.push(*id);
                    continue;
                } else if now >= conn.deadline {
                    if let Some(reply) = conn.reply.take() {
                        let _ = reply.send(Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "WireGuard TCP connect timed out",
                        )));
                    }
                    socket.abort();
                    need_poll = true;
                    remove.push(*id);
                    continue;
                } else {
                    continue;
                }
            }

            if !conn.established {
                continue;
            }

            // ---- receive: drain even after Closed while data remains ----
            if !conn.remote_eof || socket.can_recv() {
                loop {
                    let (queued, paused) = {
                        let read = lock_read(&conn.read);
                        (read.bytes, read.paused)
                    };
                    if !conn.dropped && queued >= READ_HIGH_WATER {
                        if !paused {
                            lock_read(&conn.read).paused = true;
                        }
                        break;
                    }
                    if !socket.can_recv() {
                        // No buffered data: a zero-length receive classifies
                        // FIN/RST without allocating a chunk.
                        match socket.recv_slice(&mut []) {
                            Ok(_) => break,
                            Err(tcp::RecvError::Finished) => {
                                conn.remote_eof = true;
                                mark_read_eof(&conn.read);
                                break;
                            }
                            Err(tcp::RecvError::InvalidState) => {
                                conn.remote_eof = true;
                                fail_read(
                                    &conn.read,
                                    io::ErrorKind::ConnectionReset,
                                    "WireGuard TCP connection reset",
                                );
                                break;
                            }
                        }
                    }
                    let cap = if conn.dropped {
                        READ_CHUNK
                    } else {
                        (READ_HIGH_WATER - queued).min(READ_CHUNK)
                    };
                    let mut chunk = vec![0u8; cap];
                    match socket.recv_slice(&mut chunk) {
                        Ok(0) => break,
                        Ok(len) => {
                            if !conn.dropped {
                                chunk.truncate(len);
                                let mut read = lock_read(&conn.read);
                                read.bytes += len;
                                read.chunks.push_back(chunk);
                                if let Some(waker) = read.waker.take() {
                                    waker.wake();
                                }
                            }
                            // A dropped stream discards unread bytes.
                        }
                        Err(tcp::RecvError::Finished) => {
                            conn.remote_eof = true;
                            mark_read_eof(&conn.read);
                            break;
                        }
                        Err(tcp::RecvError::InvalidState) => {
                            conn.remote_eof = true;
                            fail_read(
                                &conn.read,
                                io::ErrorKind::ConnectionReset,
                                "WireGuard TCP connection reset",
                            );
                            break;
                        }
                    }
                }
            }

            // ---- transmit queued app data ----
            if !conn.writes.is_empty() {
                if socket.may_send() {
                    while let Some(item) = conn.writes.front_mut() {
                        if item.offset >= item.data.len() {
                            let item = conn.writes.pop_front().expect("front exists");
                            if let Some(ack) = item.ack {
                                let _ = ack.send(Ok(()));
                            }
                            continue;
                        }
                        match socket.send_slice(&item.data[item.offset..]) {
                            Ok(0) => break,
                            Ok(len) => {
                                item.offset += len;
                                if item.offset >= item.data.len() {
                                    let item = conn.writes.pop_front().expect("front exists");
                                    if let Some(ack) = item.ack {
                                        let _ = ack.send(Ok(()));
                                    }
                                }
                            }
                            Err(tcp::SendError::InvalidState) => {
                                conn.fail_writes(
                                    io::ErrorKind::BrokenPipe,
                                    "WireGuard TCP connection is closed",
                                );
                                break;
                            }
                        }
                    }
                } else {
                    conn.fail_writes(
                        io::ErrorKind::BrokenPipe,
                        "WireGuard TCP connection is closed",
                    );
                }
            }

            // ---- initiate FIN once the app side is done ----
            if conn.writes.is_empty() && !conn.close_sent && (conn.local_shutdown || conn.dropped) {
                match socket.state() {
                    tcp::State::Established | tcp::State::CloseWait => socket.close(),
                    _ => {}
                }
                conn.close_sent = true;
            }

            // ---- terminal states / linger ----
            let state = socket.state();
            if matches!(state, tcp::State::Closed | tcp::State::TimeWait) {
                if socket.can_recv() {
                    // Keep the socket until its receive buffer reaches the reader.
                    continue;
                }
                if !conn.remote_eof {
                    conn.remote_eof = true;
                    if state == tcp::State::TimeWait || conn.dropped {
                        mark_read_eof(&conn.read);
                    } else {
                        fail_read(
                            &conn.read,
                            io::ErrorKind::ConnectionReset,
                            "WireGuard TCP connection reset",
                        );
                    }
                }
                conn.fail_writes(io::ErrorKind::BrokenPipe, "WireGuard TCP connection closed");
                remove.push(*id);
                continue;
            }

            if let Some(deadline) = conn.linger {
                if now >= deadline {
                    socket.abort();
                    need_poll = true;
                    remove.push(*id);
                }
            }
        }

        // Queue any reset (and FIN) packets before discarding socket state.
        if need_poll {
            self.stack.poll();
        }
        for id in remove {
            if let Some(conn) = self.conns.remove(&id) {
                self.stack.sockets.remove(conn.handle);
            }
        }
    }

    fn refresh_status(&mut self) {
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
        let next = WgStatus {
            state,
            last_handshake_secs_ago: secs,
            error: self.error.as_ref().map(|e| e.message.clone()),
        };
        let mut status = match self.status.lock() {
            Ok(status) => status,
            Err(poisoned) => poisoned.into_inner(),
        };
        *status = next;
        drop(status);
        self.up.send_if_modified(|value| {
            if *value == fresh {
                false
            } else {
                *value = fresh;
                true
            }
        });
    }
}

fn handshake_complete(state: tcp::State) -> bool {
    matches!(
        state,
        tcp::State::Established
            | tcp::State::CloseWait
            | tcp::State::FinWait1
            | tcp::State::FinWait2
            | tcp::State::Closing
            | tcp::State::LastAck
            | tcp::State::TimeWait
    )
}

/// Find a free port in one bounded pass over the ephemeral range.
fn pick_free_port(start: u16, used: impl Fn(u16) -> bool) -> Option<u16> {
    let offset = u32::from(start.saturating_sub(PORT_RANGE_START)) % PORT_COUNT;
    for step in 0..PORT_COUNT {
        let port = (u32::from(PORT_RANGE_START) + (offset + step) % PORT_COUNT) as u16;
        if !used(port) {
            return Some(port);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Stream
// ---------------------------------------------------------------------------

/// A TCP stream carried inside the WireGuard tunnel.
pub struct WgStream {
    id: u64,
    ctl: mpsc::UnboundedSender<Command>,
    read: Arc<Mutex<ReadState>>,
    read_chunk: Option<Vec<u8>>,
    read_offset: usize,
    write_pending: Option<oneshot::Receiver<io::Result<()>>>,
    /// Bytes of the current pending write already queued to the pump.
    write_inflight: usize,
    write_closed: bool,
    shutdown_sent: bool,
}

impl WgStream {
    fn new(id: u64, ctl: mpsc::UnboundedSender<Command>, read: Arc<Mutex<ReadState>>) -> Self {
        WgStream {
            id,
            ctl,
            read,
            read_chunk: None,
            read_offset: 0,
            write_pending: None,
            write_inflight: 0,
            write_closed: false,
            shutdown_sent: false,
        }
    }
}

impl AsyncRead for WgStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        loop {
            if buf.remaining() == 0 {
                return Poll::Ready(Ok(()));
            }
            if let Some(chunk) = &this.read_chunk {
                let len = (chunk.len() - this.read_offset).min(buf.remaining());
                buf.put_slice(&chunk[this.read_offset..this.read_offset + len]);
                this.read_offset += len;
                if this.read_offset == chunk.len() {
                    this.read_chunk = None;
                    this.read_offset = 0;
                }
                return Poll::Ready(Ok(()));
            }
            {
                let mut state = lock_read(&this.read);
                if let Some(chunk) = state.chunks.pop_front() {
                    state.bytes -= chunk.len();
                    if state.paused && state.bytes <= READ_LOW_WATER {
                        state.paused = false;
                        let _ = this.ctl.send(Command::ReadWake);
                    }
                    this.read_chunk = Some(chunk);
                } else if let Some((kind, message)) = state.error.take() {
                    return Poll::Ready(Err(io::Error::new(kind, message)));
                } else if state.eof {
                    return Poll::Ready(Ok(()));
                } else {
                    state.waker = Some(cx.waker().clone());
                    return Poll::Pending;
                }
            }
        }
    }
}

impl AsyncWrite for WgStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if this.write_closed {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "WireGuard stream is closed",
            )));
        }
        if let Some(receiver) = &mut this.write_pending {
            match Pin::new(receiver).poll(cx) {
                Poll::Ready(Ok(Ok(()))) => {
                    this.write_pending = None;
                    let len = this.write_inflight;
                    this.write_inflight = 0;
                    return Poll::Ready(Ok(len));
                }
                Poll::Ready(Ok(Err(err))) => {
                    this.write_pending = None;
                    this.write_inflight = 0;
                    this.write_closed = true;
                    return Poll::Ready(Err(err));
                }
                Poll::Ready(Err(_)) => {
                    this.write_pending = None;
                    this.write_inflight = 0;
                    this.write_closed = true;
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::NotConnected,
                        "WireGuard exit stopped",
                    )));
                }
                Poll::Pending => return Poll::Pending,
            }
        }
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        // Bound the amount queued per call and wait for the pump to admit it,
        // so write errors surface on this call rather than the next one.
        let take = buf.len().min(WRITE_CHUNK);
        let (ack_tx, mut ack_rx) = oneshot::channel();
        if this
            .ctl
            .send(Command::Write {
                id: this.id,
                data: buf[..take].to_vec(),
                ack: ack_tx,
            })
            .is_err()
        {
            this.write_closed = true;
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "WireGuard exit stopped",
            )));
        }
        match Pin::new(&mut ack_rx).poll(cx) {
            Poll::Ready(Ok(Ok(()))) => Poll::Ready(Ok(take)),
            Poll::Ready(Ok(Err(err))) => {
                this.write_closed = true;
                Poll::Ready(Err(err))
            }
            Poll::Ready(Err(_)) => {
                this.write_closed = true;
                Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::NotConnected,
                    "WireGuard exit stopped",
                )))
            }
            Poll::Pending => {
                this.write_pending = Some(ack_rx);
                this.write_inflight = take;
                Poll::Pending
            }
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if let Some(receiver) = &mut this.write_pending {
            match Pin::new(receiver).poll(cx) {
                Poll::Ready(Ok(Ok(()))) => {
                    this.write_pending = None;
                    this.write_inflight = 0;
                }
                Poll::Ready(Ok(Err(err))) => {
                    this.write_pending = None;
                    this.write_inflight = 0;
                    this.write_closed = true;
                    return Poll::Ready(Err(err));
                }
                Poll::Ready(Err(_)) => {
                    this.write_pending = None;
                    this.write_inflight = 0;
                    this.write_closed = true;
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::NotConnected,
                        "WireGuard exit stopped",
                    )));
                }
                Poll::Pending => return Poll::Pending,
            }
        }
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.shutdown_sent {
            return Poll::Ready(Ok(()));
        }
        match self.as_mut().poll_flush(cx) {
            Poll::Ready(Ok(())) => {}
            other => return other,
        }
        let this = self.get_mut();
        // The FIN is queued after all admitted data; no further writes.
        this.write_closed = true;
        this.shutdown_sent = true;
        let _ = this.ctl.send(Command::Shutdown { id: this.id });
        Poll::Ready(Ok(()))
    }
}

impl Drop for WgStream {
    fn drop(&mut self) {
        let _ = self.ctl.send(Command::Close { id: self.id });
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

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
    fn port_allocator_is_bounded_and_wraps() {
        assert_eq!(pick_free_port(PORT_RANGE_START, |_| true), None);
        assert_eq!(
            pick_free_port(PORT_RANGE_START, |port| port != PORT_RANGE_START + 1),
            Some(PORT_RANGE_START + 1)
        );
        let last = PORT_RANGE_START + (PORT_COUNT as u16 - 1);
        assert_eq!(
            pick_free_port(last, |port| port != PORT_RANGE_START),
            Some(PORT_RANGE_START)
        );
        assert_eq!(pick_free_port(last, |_| true), None);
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

    async fn start_pair(mode: PeerMode) -> (WgExit, tokio::task::JoinHandle<()>) {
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
        let server_stack = Stack::new(&server_cfg);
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

        let server_stack = Stack::new(&server_cfg);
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
        let status = Arc::new(Mutex::new(WgStatus::connecting()));
        let stopped = Arc::new(AtomicBool::new(false));
        let (ctl_tx, ctl_rx) = mpsc::unbounded_channel();
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let (up_tx, _up_rx) = watch::channel(false);
        let mut pump = Pump::new(
            cfg,
            client_udp,
            ctl_rx,
            shutdown_rx,
            status.clone(),
            stopped,
            ctl_tx,
            up_tx,
        )
        .expect("build pump");

        // Oversized datagram triggers EMSGSIZE on send_to, setting a UDP-send error.
        let oversized = vec![0u8; 65536];
        pump.send_udp(&oversized).await;
        pump.refresh_status();
        {
            let st = status.lock().unwrap();
            assert_eq!(st.state, "error");
            assert!(
                st.error.as_deref().is_some_and(|m| m.starts_with("WireGuard UDP send:")),
                "unexpected error: {:?}",
                st.error
            );
        }

        // Next successful UDP send clears the send error.
        pump.send_udp(b"ok").await;
        pump.refresh_status();
        {
            let st = status.lock().unwrap();
            assert_eq!(st.state, "connecting");
            assert!(st.error.is_none(), "send error should have cleared: {:?}", st.error);
        }

        // Non-send (protocol) errors must NOT be cleared by a subsequent UDP send.
        pump.record_error("WireGuard: InvalidState".to_string());
        pump.refresh_status();
        assert_eq!(status.lock().unwrap().state, "error");
        pump.send_udp(b"ok").await;
        pump.refresh_status();
        {
            let st = status.lock().unwrap();
            assert_eq!(st.state, "error");
            assert_eq!(st.error.as_deref(), Some("WireGuard: InvalidState"));
        }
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
        let exit = WgExit::start(cfg).expect("start WireGuard exit");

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
