//! TCP over a userspace IP tunnel.
//!
//! A single background task (the pump) owns a smoltcp interface and a [`Link`], the
//! transport that carries the interface's IP packets: WireGuard over UDP or OpenVPN over
//! TCP. TCP connections dialled through a [`TunnelExit`] run inside smoltcp; the host never
//! installs routes or opens a utun device.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use smoltcp::iface::{Config as IfaceConfig, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp::{self, Socket as TcpSocket, SocketBuffer};
use smoltcp::time::Instant as SmolInstant;
use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr, IpEndpoint};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{mpsc, oneshot, watch};

use crate::ovpn::{OvpnInput, OvpnLink};
use crate::wg::{WgInput, WgLink};

/// How often link timers (handshake retries, keepalives, pings) and TCP retransmits run.
const TICK: Duration = Duration::from_millis(100);
/// Per-direction smoltcp TCP buffer.
const TCP_BUFFER: usize = 256 * 1024;
/// Stop pulling from a socket once this much data is queued for the reader.
const READ_HIGH_WATER: usize = 256 * 1024;
/// Resume pulling once the reader drains below this.
const READ_LOW_WATER: usize = 64 * 1024;
/// Size of one buffered read chunk handed to a [`TunnelStream`].
const READ_CHUNK: usize = 16 * 1024;
/// Largest packet buffer kept for reuse; any IPv4/IPv6 packet fits.
pub(crate) const PACKET_BUF: usize = 65536;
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
pub(crate) const POOL_CAP: usize = 128;
/// Datagrams/commands handled per wakeup before servicing the stack.
pub(crate) const BATCH: usize = 32;
/// Longest wait for a fresh handshake before a dial fails fast.
const HANDSHAKE_GATE: Duration = Duration::from_secs(5);

/// Observable state of a tunnel.
#[derive(Clone, Debug, serde::Serialize)]
pub struct TunnelStatus {
    /// `"connecting"`, `"up"` or `"error"`.
    pub state: &'static str,
    /// Seconds since the last completed handshake (WireGuard) or the last packet from the
    /// server (OpenVPN), if any.
    pub last_handshake_secs_ago: Option<u64>,
    /// Last transport or handshake failure, if any.
    pub error: Option<String>,
}

impl TunnelStatus {
    pub(crate) fn connecting() -> Self {
        TunnelStatus {
            state: "connecting",
            last_handshake_secs_ago: None,
            error: None,
        }
    }
}

pub(crate) type ConnectResult = io::Result<TunnelStream>;

pub(crate) enum Command {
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
    /// Network changed: re-establish the link's session immediately.
    InitiateHandshake,
}

struct Inner {
    /// "WireGuard" or "OpenVPN", for error messages.
    name: &'static str,
    ctl: mpsc::UnboundedSender<Command>,
    status: Arc<Mutex<TunnelStatus>>,
    /// True while the link reports it can carry traffic.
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

/// Handle to a running tunnel task.
#[derive(Clone)]
pub struct TunnelExit {
    inner: Arc<Inner>,
}

impl TunnelExit {
    /// Spawns the pump for `link` on `handle`; the tunnel's own addresses are `address_v4`
    /// and `address_v6`.
    pub(crate) fn spawn(
        link: Link,
        address_v4: Option<Ipv4Addr>,
        address_v6: Option<Ipv6Addr>,
        handle: tokio::runtime::Handle,
    ) -> TunnelExit {
        let name = link.name();
        let status = Arc::new(Mutex::new(TunnelStatus::connecting()));
        let stopped = Arc::new(AtomicBool::new(false));
        let (ctl_tx, ctl_rx) = mpsc::unbounded_channel();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (up_tx, _up_rx) = watch::channel(false);
        let pump = Pump {
            stack: Stack::new(address_v4, address_v6, link.mtu()),
            link,
            address_v4,
            address_v6,
            ctl_rx,
            shutdown_rx,
            status: status.clone(),
            stopped: stopped.clone(),
            stream_ctl: ctl_tx.clone(),
            up: up_tx.clone(),
            conns: HashMap::new(),
            next_id: 1,
            next_port: PORT_RANGE_START + (random_seed() % u64::from(PORT_COUNT)) as u16,
        };
        handle.spawn(async move { pump.run().await });
        TunnelExit {
            inner: Arc::new(Inner {
                name,
                ctl: ctl_tx,
                status,
                up: up_tx,
                has_v4: address_v4.is_some(),
                has_v6: address_v6.is_some(),
                shutdown: shutdown_tx,
                stopped,
            }),
        }
    }

    /// "WireGuard" or "OpenVPN".
    pub fn name(&self) -> &'static str {
        self.inner.name
    }

    #[cfg(test)]
    pub(crate) fn same_as(&self, other: &TunnelExit) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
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
    /// If the link is not up yet, waits up to `min(timeout, 5s)` for it before spending a
    /// TCP socket on the dial.
    pub async fn connect(&self, dst: SocketAddr, timeout: Duration) -> io::Result<TunnelStream> {
        if self.inner.stopped.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "tunnel is shut down",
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
                    // A stopped pump never comes up; it flips `up` once to wake us.
                    if self.inner.stopped.load(Ordering::Acquire) || up.changed().await.is_err() {
                        return false;
                    }
                }
            })
            .await
            .unwrap_or(false);
            if !established {
                return Err(io::Error::new(
                    io::ErrorKind::NotConnected,
                    format!("{} handshake not established", self.inner.name),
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
            .map_err(|_| io::Error::new(io::ErrorKind::NotConnected, "tunnel is shut down"))?;
        match tokio::time::timeout(timeout + Duration::from_secs(1), reply_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "tunnel stopped",
            )),
            Err(_) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{} connect timed out", self.inner.name),
            )),
        }
    }

    /// Snapshot the tunnel state.
    pub fn status(&self) -> TunnelStatus {
        match self.inner.status.lock() {
            Ok(status) => status.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    /// Ask the link to re-establish its session on the next service (network changed).
    pub fn initiate_handshake(&self) {
        if !self.inner.stopped.load(Ordering::Acquire) {
            let _ = self.inner.ctl.send(Command::InitiateHandshake);
        }
    }

    /// Stop the pump task. Subsequent connects fail.
    pub fn shutdown(&self) {
        self.inner.stopped.store(true, Ordering::Release);
        let _ = self.inner.shutdown.send(true);
        self.inner.up.send_modify(|up| *up = false);
    }
}

// ---------------------------------------------------------------------------
// smoltcp virtual device
// ---------------------------------------------------------------------------

/// A medium-IP device whose inbound queue is fed with the link's decrypted packets and
/// whose outbound queue the pump drains into the link.
#[derive(Default)]
pub(crate) struct TunDevice {
    rx: VecDeque<Vec<u8>>,
    rx_free: Vec<Vec<u8>>,
    pub(crate) tx: VecDeque<Vec<u8>>,
    pub(crate) tx_free: Vec<Vec<u8>>,
    mtu: usize,
}

impl TunDevice {
    fn recycle_tx(&mut self, buffer: Vec<u8>) {
        if buffer.capacity() <= PACKET_BUF && self.tx_free.len() < POOL_CAP {
            self.tx_free.push(buffer);
        }
    }

    pub(crate) fn push_rx(&mut self, packet: &[u8]) {
        let mut buffer = self.rx_free.pop().unwrap_or_default();
        buffer.clear();
        buffer.extend_from_slice(packet);
        self.rx.push_back(buffer);
    }
}

pub(crate) struct TunRxToken<'a> {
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
        if buffer.capacity() <= PACKET_BUF && self.free.len() < POOL_CAP {
            self.free.push(buffer);
        }
    }
}

pub(crate) struct TunTxToken<'a> {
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
        caps.max_transmission_unit = self.mtu;
        caps
    }
}

pub(crate) struct Stack {
    iface: Interface,
    pub(crate) device: TunDevice,
    pub(crate) sockets: SocketSet<'static>,
    started: Instant,
}

impl Stack {
    pub(crate) fn new(
        address_v4: Option<Ipv4Addr>,
        address_v6: Option<Ipv6Addr>,
        mtu: usize,
    ) -> Stack {
        let mut device = TunDevice {
            mtu,
            ..TunDevice::default()
        };
        let mut iface_config = IfaceConfig::new(HardwareAddress::Ip);
        iface_config.random_seed = random_seed();
        let mut iface = Interface::new(iface_config, &mut device, SmolInstant::from_micros(0));
        iface.update_ip_addrs(|addrs| {
            if let Some(v4) = address_v4 {
                let octets = v4.octets();
                let addr = IpAddress::v4(octets[0], octets[1], octets[2], octets[3]);
                let _ = addrs.push(IpCidr::new(addr, 32));
            }
            if let Some(v6) = address_v6 {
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
        if let Some(v4) = address_v4 {
            let octets = v4.octets();
            let gateway =
                smoltcp::wire::Ipv4Address::new(octets[0], octets[1], octets[2], octets[3]);
            let _ = iface.routes_mut().add_default_ipv4_route(gateway);
        }
        if let Some(v6) = address_v6 {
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

    pub(crate) fn poll(&mut self) {
        let now = self.now();
        self.iface.poll(now, &mut self.device, &mut self.sockets);
    }
}

pub(crate) fn random_seed() -> u64 {
    let clock = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    clock ^ (u64::from(std::process::id())).rotate_left(32)
}

/// Mirror the address acceptance rules smoltcp's `check_ip_addrs` enforces
/// before `Interface::update_ip_addrs`, so a config can never panic the pump.
pub(crate) fn validate_tunnel_address(ip: IpAddr) -> Result<(), String> {
    let rejected = match ip {
        IpAddr::V4(v4) => v4.is_unspecified() || v4.is_broadcast() || v4.is_multicast(),
        IpAddr::V6(v6) => v6.is_unspecified() || v6.is_multicast(),
    };
    if rejected {
        return Err("Address must be a unicast address".to_string());
    }
    Ok(())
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
    /// Set when the owning [`TunnelStream`] was dropped.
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

/// The transport under the smoltcp stack.
pub(crate) enum Link {
    Wg(Box<WgLink>),
    Ovpn(OvpnLink),
}

/// What [`Link::input`] received; handed back to [`Link::handle`].
pub(crate) enum LinkInput {
    Wg(WgInput),
    Ovpn(OvpnInput),
}

impl Link {
    fn name(&self) -> &'static str {
        match self {
            Link::Wg(_) => "WireGuard",
            Link::Ovpn(_) => "OpenVPN",
        }
    }

    fn mtu(&self) -> usize {
        match self {
            Link::Wg(_) => crate::wg::MTU,
            Link::Ovpn(_) => crate::ovpn::MTU,
        }
    }

    /// Waits for the next unit from the transport. Cancel safe: the pump races it against
    /// commands and timers, and nothing is lost when another branch wins.
    async fn input(&mut self) -> LinkInput {
        match self {
            Link::Wg(link) => LinkInput::Wg(link.input().await),
            Link::Ovpn(link) => LinkInput::Ovpn(link.input().await),
        }
    }

    /// Decrypts what [`Link::input`] returned into `device` and answers the transport.
    async fn handle(&mut self, input: LinkInput, device: &mut TunDevice) {
        match (self, input) {
            (Link::Wg(link), LinkInput::Wg(input)) => link.handle(input, device).await,
            (Link::Ovpn(link), LinkInput::Ovpn(input)) => link.handle(input, device),
            _ => unreachable!("input comes from the same link"),
        }
    }

    /// Handshake retries, keepalives and pings.
    async fn on_tick(&mut self, device: &mut TunDevice) {
        match self {
            Link::Wg(link) => link.on_tick(device).await,
            Link::Ovpn(link) => link.on_tick().await,
        }
    }

    /// Encrypts one IP packet from smoltcp and sends it.
    async fn send_ip(&mut self, packet: &[u8], device: &mut TunDevice) {
        match self {
            Link::Wg(link) => link.send_ip(packet, device).await,
            Link::Ovpn(link) => link.send_ip(packet).await,
        }
    }

    /// The network changed: start a new session now rather than waiting for timers.
    fn initiate_handshake(&mut self) {
        match self {
            Link::Wg(link) => link.initiate_handshake(),
            // An OpenVPN session lives on one TCP connection; whoever owns the tunnel
            // replaces it when it stops answering.
            Link::Ovpn(_) => {}
        }
    }

    /// Set once when the session the connections ran in is gone; they must fail.
    fn take_reset(&mut self) -> Option<&'static str> {
        match self {
            Link::Wg(link) => link.take_reset(),
            Link::Ovpn(link) => link.take_reset(),
        }
    }

    /// The current status and whether the link can carry traffic now.
    fn refresh(&mut self) -> (TunnelStatus, bool) {
        match self {
            Link::Wg(link) => link.refresh(),
            Link::Ovpn(link) => link.refresh(),
        }
    }

    /// A session that cannot come back (OpenVPN's TCP connection is gone); the pump ends.
    fn is_finished(&self) -> bool {
        match self {
            Link::Wg(_) => false,
            Link::Ovpn(link) => link.is_finished(),
        }
    }
}

struct Pump {
    link: Link,
    address_v4: Option<Ipv4Addr>,
    address_v6: Option<Ipv6Addr>,
    stack: Stack,
    ctl_rx: mpsc::UnboundedReceiver<Command>,
    shutdown_rx: watch::Receiver<bool>,
    status: Arc<Mutex<TunnelStatus>>,
    stopped: Arc<AtomicBool>,
    stream_ctl: mpsc::UnboundedSender<Command>,
    up: watch::Sender<bool>,
    conns: HashMap<u64, Conn>,
    next_id: u64,
    next_port: u16,
}

impl Pump {
    async fn run(mut self) {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Start the handshake immediately instead of waiting for traffic.
        self.service().await;
        while !self.link.is_finished() {
            tokio::select! {
                _ = self.shutdown_rx.changed() => break,
                input = self.link.input() => self.link.handle(input, &mut self.stack.device).await,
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
        // Wake dials waiting for the link to come up: it will not.
        self.up.send_modify(|up| *up = false);
    }

    /// Fails every connection if the link lost the session they ran in.
    fn apply_link_reset(&mut self) {
        let Some(message) = self.link.take_reset() else {
            return;
        };
        for (_, mut conn) in self.conns.drain() {
            self.stack.sockets.remove(conn.handle);
            if let Some(reply) = conn.reply.take() {
                let _ = reply.send(Err(io::Error::new(io::ErrorKind::ConnectionReset, message)));
            }
            conn.fail_writes(io::ErrorKind::ConnectionReset, message);
            fail_read(&conn.read, io::ErrorKind::ConnectionReset, message);
        }
    }

    fn close_all(&mut self) {
        for (_, mut conn) in self.conns.drain() {
            self.stack.sockets.remove(conn.handle);
            if let Some(reply) = conn.reply.take() {
                let _ = reply.send(Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "tunnel stopped",
                )));
            }
            conn.fail_writes(io::ErrorKind::ConnectionAborted, "tunnel stopped");
            fail_read(
                &conn.read,
                io::ErrorKind::ConnectionAborted,
                "tunnel stopped",
            );
        }
    }

    async fn service(&mut self) {
        self.apply_link_reset();
        self.link.on_tick(&mut self.stack.device).await;
        self.poll_and_flush().await;
        self.process_sockets();
        self.poll_and_flush().await;
        self.refresh_status();
    }

    async fn poll_and_flush(&mut self) {
        self.apply_link_reset();
        self.stack.poll();
        while let Some(packet) = self.stack.device.tx.pop_front() {
            self.link.send_ip(&packet, &mut self.stack.device).await;
            self.stack.device.recycle_tx(packet);
        }
        self.apply_link_reset();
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
                        "tunnel stream is closed",
                    )));
                    return;
                };
                if conn.local_shutdown || conn.dropped {
                    let _ = ack.send(Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "tunnel stream is shut down",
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
            Command::InitiateHandshake => self.link.initiate_handshake(),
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
                "tunnel connection limit ({MAX_CONNECTIONS}) reached"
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
                        "tunnel has no IPv4 address",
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
                        "tunnel has no IPv6 address",
                    )));
                    return;
                }
            },
        };
        let Some(local_port) = self.allocate_port() else {
            let _ = reply.send(Err(io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                "tunnel ephemeral port range exhausted",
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
                format!("tunnel TCP connect rejected: {err}"),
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
                    let stream = TunnelStream::new(*id, ctl.clone(), conn.read.clone());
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
                            "tunnel TCP connection refused",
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
                            "tunnel TCP connect timed out",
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
                                    "tunnel TCP connection reset",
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
                                "tunnel TCP connection reset",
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
                                    "tunnel TCP connection is closed",
                                );
                                break;
                            }
                        }
                    }
                } else {
                    conn.fail_writes(io::ErrorKind::BrokenPipe, "tunnel TCP connection is closed");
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
                            "tunnel TCP connection reset",
                        );
                    }
                }
                conn.fail_writes(io::ErrorKind::BrokenPipe, "tunnel TCP connection closed");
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
        let (next, up) = self.link.refresh();
        let mut status = match self.status.lock() {
            Ok(status) => status,
            Err(poisoned) => poisoned.into_inner(),
        };
        *status = next;
        drop(status);
        self.up.send_if_modified(|value| {
            if *value == up {
                false
            } else {
                *value = up;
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

/// A TCP stream carried inside a tunnel.
pub struct TunnelStream {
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

impl TunnelStream {
    fn new(id: u64, ctl: mpsc::UnboundedSender<Command>, read: Arc<Mutex<ReadState>>) -> Self {
        TunnelStream {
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

impl AsyncRead for TunnelStream {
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

impl AsyncWrite for TunnelStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if this.write_closed {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "tunnel stream is closed",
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
                        "tunnel stopped",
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
                "tunnel stopped",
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
                    "tunnel stopped",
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
                        "tunnel stopped",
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

impl Drop for TunnelStream {
    fn drop(&mut self) {
        let _ = self.ctl.send(Command::Close { id: self.id });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
