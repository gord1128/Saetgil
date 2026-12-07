//! Userspace OpenVPN client for VPN Gate style servers.
//!
//! Speaks OpenVPN over TCP without a tun device or root: the control channel runs TLS
//! (rustls) with key-method 2, and the data channel uses AES-CBC with HMAC-SHA1. After the
//! handshake an [`OvpnLink`] carries the decrypted IPv4 packets for [`TunnelExit`].
//! `saetgild ovpn-probe` fetches URLs through one server to judge it.

use std::io::{self, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use aes::cipher::block_padding::Pkcs7;
use aes::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use hmac::digest::KeyInit;
use hmac::{Hmac, Mac};
use md5::Md5;
use sha1::Sha1;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

use crate::tunnel::{validate_tunnel_address, Link, TunDevice, TunnelExit, TunnelStatus, BATCH};

const P_CONTROL_HARD_RESET_CLIENT_V2: u8 = 7;
const P_CONTROL_HARD_RESET_SERVER_V2: u8 = 8;
const P_CONTROL_V1: u8 = 4;
const P_ACK_V1: u8 = 5;
const P_DATA_V1: u8 = 6;
const P_DATA_V2: u8 = 9;

/// OpenVPN keepalive payload; both ends drop it after decryption.
const PING_MAGIC: [u8; 16] = [
    0x2a, 0x18, 0x7b, 0xf3, 0x64, 0x1e, 0xb4, 0xcb, 0x07, 0xed, 0x2d, 0x0a, 0x98, 0x1f, 0xc7, 0x48,
];
/// The 1-byte "not compressed" header `comp-lzo` framing puts in front of every payload.
const LZO_NO_COMPRESS: u8 = 0xfa;
const TLS_CHUNK: usize = 1200;
/// IP MTU advertised to smoltcp.
pub(crate) const MTU: usize = 1400;
/// Decrypted packets the reader task may queue ahead of the pump.
const READER_QUEUE: usize = 256;
/// Handshake plaintext a server may send before its messages count as an attack.
const MAX_CONTROL_PLAINTEXT: usize = 64 * 1024;
const MAX_PUSH_OPTIONS: usize = 256;
/// A server that takes longer than this to take one frame is not reading: end the session
/// rather than stall the pump (and with it shutdown and status) for up to `ping-restart`.
const SEND_STALL: Duration = Duration::from_secs(10);
const HMAC_LEN: usize = 20;
const IV_LEN: usize = 16;

// ---------------------------------------------------------------------------
// Config
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DataCipher {
    Aes128Cbc,
    Aes256Cbc,
}

impl DataCipher {
    fn parse(name: &str) -> Option<DataCipher> {
        match name.to_ascii_uppercase().as_str() {
            "AES-128-CBC" => Some(DataCipher::Aes128Cbc),
            "AES-256-CBC" => Some(DataCipher::Aes256Cbc),
            _ => None,
        }
    }

    fn key_len(self) -> usize {
        match self {
            DataCipher::Aes128Cbc => 16,
            DataCipher::Aes256Cbc => 32,
        }
    }

    fn name(self) -> &'static str {
        match self {
            DataCipher::Aes128Cbc => "AES-128-CBC",
            DataCipher::Aes256Cbc => "AES-256-CBC",
        }
    }
}

/// The parts of a `.ovpn` file this client understands: one TCP `remote` given as an IP
/// literal, inline `<ca>`/`<cert>`/`<key>`, a CBC `cipher` and `auth SHA1`.
pub struct OvpnConfig {
    pub remote: SocketAddr,
    ca: Vec<rustls::Certificate>,
    cert: Vec<rustls::Certificate>,
    key: rustls::PrivateKey,
    cipher: DataCipher,
    username: String,
    password: String,
}

impl OvpnConfig {
    pub fn parse(text: &str) -> Result<OvpnConfig, String> {
        let mut remote = None;
        let mut cipher = DataCipher::Aes128Cbc;
        let mut proto_tcp = false;
        let mut wants_login = false;
        let mut blocks: Vec<(String, String)> = Vec::new();
        let mut open: Option<(String, String)> = None;
        for raw in text.lines() {
            let line = raw.trim();
            if let Some((tag, body)) = open.as_mut() {
                if line == format!("</{tag}>") {
                    blocks.push((tag.clone(), std::mem::take(body)));
                    open = None;
                } else {
                    body.push_str(line);
                    body.push('\n');
                }
                continue;
            }
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if let Some(tag) = line.strip_prefix('<').and_then(|l| l.strip_suffix('>')) {
                open = Some((tag.to_string(), String::new()));
                continue;
            }
            let mut words = line.split_whitespace();
            match words.next().unwrap_or("") {
                "proto" => proto_tcp = words.next().is_some_and(|p| p.starts_with("tcp")),
                "auth-user-pass" => wants_login = true,
                "remote" if remote.is_none() => {
                    let host = words.next().ok_or("remote has no host")?;
                    let port: u16 = words
                        .next()
                        .unwrap_or("1194")
                        .parse()
                        .map_err(|_| "remote port is not a number".to_string())?;
                    let ip: IpAddr = host
                        .parse()
                        .map_err(|_| format!("remote {host} is not an IP address"))?;
                    remote = Some(SocketAddr::new(ip, port));
                }
                "cipher" => {
                    let name = words.next().unwrap_or("");
                    cipher = DataCipher::parse(name).ok_or(format!("unsupported cipher {name}"))?;
                }
                "auth" => {
                    let name = words.next().unwrap_or("");
                    if !name.eq_ignore_ascii_case("SHA1") {
                        return Err(format!("unsupported auth {name}"));
                    }
                }
                _ => {}
            }
        }
        if !proto_tcp {
            return Err("only proto tcp is supported".to_string());
        }
        let block = |tag: &str| {
            blocks
                .iter()
                .find(|(t, _)| t == tag)
                .map(|(_, body)| body.as_str())
                .ok_or(format!("config has no <{tag}>"))
        };
        if blocks.iter().any(|(t, _)| t == "tls-auth" || t == "tls-crypt") {
            return Err("tls-auth / tls-crypt is not supported".to_string());
        }
        let certs = |pem: &str| -> Result<Vec<rustls::Certificate>, String> {
            let list = rustls_pemfile::certs(&mut BufReader::new(pem.as_bytes()))
                .map_err(|e| format!("bad certificate PEM: {e}"))?;
            if list.is_empty() {
                return Err("empty certificate block".to_string());
            }
            Ok(list.into_iter().map(rustls::Certificate).collect())
        };
        let ca = certs(block("ca")?)?;
        let cert = certs(block("cert")?)?;
        let key = parse_private_key(block("key")?)?;
        Ok(OvpnConfig {
            remote: remote.ok_or("config has no remote")?,
            ca,
            cert,
            key,
            cipher,
            // Servers that ask for a login take vpn/vpn; the rest refuse any username they
            // do not know, so send none unless the config asks for one.
            username: if wants_login { "vpn" } else { "" }.to_string(),
            password: if wants_login { "vpn" } else { "" }.to_string(),
        })
    }
}

fn parse_private_key(pem: &str) -> Result<rustls::PrivateKey, String> {
    let mut reader = BufReader::new(pem.as_bytes());
    loop {
        match rustls_pemfile::read_one(&mut reader).map_err(|e| format!("bad key PEM: {e}"))? {
            Some(rustls_pemfile::Item::RSAKey(der))
            | Some(rustls_pemfile::Item::PKCS8Key(der))
            | Some(rustls_pemfile::Item::ECKey(der)) => return Ok(rustls::PrivateKey(der)),
            Some(_) => continue,
            None => return Err("config <key> holds no private key".to_string()),
        }
    }
}

/// OpenVPN checks the server chain against `<ca>` but not the name in it.
struct ChainOnlyVerifier(rustls::client::WebPkiVerifier);

impl rustls::client::ServerCertVerifier for ChainOnlyVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::Certificate,
        intermediates: &[rustls::Certificate],
        server_name: &rustls::ServerName,
        scts: &mut dyn Iterator<Item = &[u8]>,
        ocsp_response: &[u8],
        now: SystemTime,
    ) -> Result<rustls::client::ServerCertVerified, rustls::Error> {
        match self
            .0
            .verify_server_cert(end_entity, intermediates, server_name, scts, ocsp_response, now)
        {
            Err(rustls::Error::InvalidCertificate(rustls::CertificateError::NotValidForName)) => {
                Ok(rustls::client::ServerCertVerified::assertion())
            }
            other => other,
        }
    }
}

fn control_tls_config(cfg: &OvpnConfig) -> Result<Arc<rustls::ClientConfig>, String> {
    let mut roots = rustls::RootCertStore::empty();
    for cert in &cfg.ca {
        roots.add(cert).map_err(|e| format!("bad <ca>: {e}"))?;
    }
    let verifier = Arc::new(ChainOnlyVerifier(rustls::client::WebPkiVerifier::new(roots, None)));
    let config = rustls::ClientConfig::builder()
        .with_safe_defaults()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(cfg.cert.clone(), cfg.key.clone())
        .map_err(|e| format!("bad client certificate: {e}"))?;
    Ok(Arc::new(config))
}

// ---------------------------------------------------------------------------
// Key derivation (OpenVPN PRF = TLS 1.0 PRF)
// ---------------------------------------------------------------------------

fn mac_parts<M: Mac + Clone>(base: &M, parts: &[&[u8]]) -> Vec<u8> {
    let mut mac = base.clone();
    for part in parts {
        mac.update(part);
    }
    mac.finalize().into_bytes().to_vec()
}

fn p_hash<M: Mac + KeyInit + Clone>(secret: &[u8], seed: &[u8], out: &mut [u8]) {
    let base = <M as KeyInit>::new_from_slice(secret).expect("HMAC takes keys of any length");
    let mut a = mac_parts(&base, &[seed]);
    let mut pos = 0;
    while pos < out.len() {
        let block = mac_parts(&base, &[&a, seed]);
        let n = (out.len() - pos).min(block.len());
        out[pos..pos + n].copy_from_slice(&block[..n]);
        pos += n;
        a = mac_parts(&base, &[&a]);
    }
}

fn tls1_prf(secret: &[u8], seed: &[u8], out: &mut [u8]) {
    let half = secret.len().div_ceil(2);
    let mut sha = vec![0u8; out.len()];
    p_hash::<Hmac<Md5>>(&secret[..half], seed, out);
    p_hash::<Hmac<Sha1>>(&secret[secret.len() - half..], seed, &mut sha);
    for (o, s) in out.iter_mut().zip(sha) {
        *o ^= s;
    }
}

struct KeySource {
    pre_master: [u8; 48],
    random1: [u8; 32],
    random2: [u8; 32],
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    getrandom::getrandom(&mut buf).expect("system random source");
    buf
}

/// The 256-byte OpenVPN key block: [cipher0 64][hmac0 64][cipher1 64][hmac1 64].
fn key_expansion(
    client: &KeySource,
    server_random1: &[u8],
    server_random2: &[u8],
    client_sid: &[u8; 8],
    server_sid: &[u8; 8],
) -> [u8; 256] {
    let mut master = [0u8; 48];
    let seed = [b"OpenVPN master secret".as_slice(), &client.random1, server_random1].concat();
    tls1_prf(&client.pre_master, &seed, &mut master);
    let seed = [
        b"OpenVPN key expansion".as_slice(),
        &client.random2,
        server_random2,
        client_sid,
        server_sid,
    ]
    .concat();
    let mut block = [0u8; 256];
    tls1_prf(&master, &seed, &mut block);
    block
}

// ---------------------------------------------------------------------------
// Data channel
// ---------------------------------------------------------------------------

struct SlotKeys {
    cipher: Vec<u8>,
    hmac: Vec<u8>,
}

fn slot(block: &[u8; 256], index: usize, cipher: DataCipher) -> SlotKeys {
    let base = index * 128;
    SlotKeys {
        cipher: block[base..base + cipher.key_len()].to_vec(),
        hmac: block[base + 64..base + 64 + HMAC_LEN].to_vec(),
    }
}

struct DataKeys {
    cipher: DataCipher,
    slots: [SlotKeys; 2],
    /// The client sends with slot 0 and receives with slot 1 (OpenVPN key direction
    /// "normal"); set if the server turns out to use the opposite direction.
    swapped: AtomicBool,
    comp_lzo: bool,
    peer_id: Option<u32>,
    key_id: u8,
}

impl DataKeys {
    fn send_slot(&self) -> &SlotKeys {
        &self.slots[usize::from(self.swapped.load(Ordering::Relaxed))]
    }
}

pub struct Sealer {
    keys: Arc<DataKeys>,
    packet_id: u32,
}

impl Sealer {
    fn seal(&mut self, payload: &[u8]) -> Vec<u8> {
        self.packet_id = self.packet_id.wrapping_add(1);
        let mut plain = Vec::with_capacity(payload.len() + 5);
        plain.extend_from_slice(&self.packet_id.to_be_bytes());
        if self.keys.comp_lzo {
            plain.push(LZO_NO_COMPRESS);
        }
        plain.extend_from_slice(payload);
        let keys = self.keys.send_slot();
        let iv: [u8; IV_LEN] = random_bytes();
        let ct = match self.keys.cipher {
            DataCipher::Aes128Cbc => cbc::Encryptor::<aes::Aes128>::new_from_slices(&keys.cipher, &iv)
                .expect("key and IV lengths match the cipher")
                .encrypt_padded_vec_mut::<Pkcs7>(&plain),
            DataCipher::Aes256Cbc => cbc::Encryptor::<aes::Aes256>::new_from_slices(&keys.cipher, &iv)
                .expect("key and IV lengths match the cipher")
                .encrypt_padded_vec_mut::<Pkcs7>(&plain),
        };
        let mut mac = <Hmac<Sha1> as KeyInit>::new_from_slice(&keys.hmac).expect("HMAC key");
        mac.update(&iv);
        mac.update(&ct);
        let tag = mac.finalize().into_bytes();
        let mut out = Vec::with_capacity(4 + HMAC_LEN + IV_LEN + ct.len());
        match self.keys.peer_id {
            Some(peer_id) => {
                out.push((P_DATA_V2 << 3) | self.keys.key_id);
                out.extend_from_slice(&peer_id.to_be_bytes()[1..]);
            }
            None => out.push((P_DATA_V1 << 3) | self.keys.key_id),
        }
        out.extend_from_slice(&tag);
        out.extend_from_slice(&iv);
        out.extend_from_slice(&ct);
        out
    }
}

enum Opened {
    Ip(Vec<u8>),
    Ping,
}

struct Opener {
    keys: Arc<DataKeys>,
}

impl Opener {
    fn open(&self, packet: &[u8]) -> Result<Opened, &'static str> {
        let opcode = packet.first().ok_or("empty packet")? >> 3;
        let body = match opcode {
            P_DATA_V1 => &packet[1..],
            P_DATA_V2 => packet.get(4..).ok_or("short packet")?,
            _ => return Err("not a data packet"),
        };
        if body.len() < HMAC_LEN + IV_LEN + 16 {
            return Err("short packet");
        }
        let (tag, rest) = body.split_at(HMAC_LEN);
        let (iv, ct) = rest.split_at(IV_LEN);
        let recv_index = usize::from(!self.keys.swapped.load(Ordering::Relaxed));
        let keys = if verify_hmac(&self.keys.slots[recv_index].hmac, iv, ct, tag) {
            &self.keys.slots[recv_index]
        } else if verify_hmac(&self.keys.slots[1 - recv_index].hmac, iv, ct, tag) {
            // The server encrypts with the slot we assumed was ours: flip both directions.
            self.keys.swapped.store(recv_index == 1, Ordering::Relaxed);
            &self.keys.slots[1 - recv_index]
        } else {
            return Err("HMAC mismatch");
        };
        let plain = match self.keys.cipher {
            DataCipher::Aes128Cbc => cbc::Decryptor::<aes::Aes128>::new_from_slices(&keys.cipher, iv)
                .map_err(|_| "bad key")?
                .decrypt_padded_vec_mut::<Pkcs7>(ct),
            DataCipher::Aes256Cbc => cbc::Decryptor::<aes::Aes256>::new_from_slices(&keys.cipher, iv)
                .map_err(|_| "bad key")?
                .decrypt_padded_vec_mut::<Pkcs7>(ct),
        }
        .map_err(|_| "bad padding")?;
        let mut payload = plain.get(4..).ok_or("short plaintext")?;
        if self.keys.comp_lzo {
            match payload.split_first() {
                Some((&LZO_NO_COMPRESS, rest)) => payload = rest,
                _ => return Err("compressed payload"),
            }
        }
        if payload == PING_MAGIC {
            return Ok(Opened::Ping);
        }
        Ok(Opened::Ip(payload.to_vec()))
    }
}

fn verify_hmac(key: &[u8], iv: &[u8], ct: &[u8], tag: &[u8]) -> bool {
    let mut mac = <Hmac<Sha1> as KeyInit>::new_from_slice(key).expect("HMAC key");
    mac.update(iv);
    mac.update(ct);
    mac.verify_slice(tag).is_ok()
}

// ---------------------------------------------------------------------------
// Control channel
// ---------------------------------------------------------------------------

async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, packet: &[u8]) -> io::Result<()> {
    let len = u16::try_from(packet.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "OpenVPN packet too large"))?;
    let mut framed = Vec::with_capacity(packet.len() + 2);
    framed.extend_from_slice(&len.to_be_bytes());
    framed.extend_from_slice(packet);
    w.write_all(&framed).await
}

async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<Vec<u8>> {
    let mut len = [0u8; 2];
    r.read_exact(&mut len).await?;
    let len = usize::from(u16::from_be_bytes(len));
    // No OpenVPN packet is empty; a server sending zeros would otherwise spin the reader.
    if len == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "empty OpenVPN frame"));
    }
    let mut packet = vec![0u8; len];
    r.read_exact(&mut packet).await?;
    Ok(packet)
}

struct ControlPacket {
    opcode: u8,
    session_id: [u8; 8],
    packet_id: Option<u32>,
    payload: Vec<u8>,
}

fn parse_control(packet: &[u8]) -> Result<ControlPacket, String> {
    let short = || "short control packet".to_string();
    let opcode = packet.first().ok_or_else(short)? >> 3;
    let session_id: [u8; 8] = packet.get(1..9).ok_or_else(short)?.try_into().unwrap();
    let acks = usize::from(*packet.get(9).ok_or_else(short)?);
    let mut idx = 10 + acks * 4;
    if acks > 0 {
        idx += 8;
    }
    if opcode == P_ACK_V1 {
        return Ok(ControlPacket { opcode, session_id, packet_id: None, payload: Vec::new() });
    }
    let id = packet.get(idx..idx + 4).ok_or_else(short)?;
    let packet_id = u32::from_be_bytes(id.try_into().unwrap());
    Ok(ControlPacket {
        opcode,
        session_id,
        packet_id: Some(packet_id),
        payload: packet[idx + 4..].to_vec(),
    })
}

struct Control {
    stream: TcpStream,
    local_sid: [u8; 8],
    remote_sid: [u8; 8],
    next_packet_id: u32,
    expect_packet_id: u32,
    /// The frame read so far; kept across a cancelled [`Self::next_frame`].
    inbox: Vec<u8>,
}

impl Control {
    async fn send(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let mut packet = Vec::with_capacity(payload.len() + 14);
        packet.push(opcode << 3);
        packet.extend_from_slice(&self.local_sid);
        packet.push(0); // acks travel in separate P_ACK_V1 packets
        packet.extend_from_slice(&self.next_packet_id.to_be_bytes());
        packet.extend_from_slice(payload);
        self.next_packet_id += 1;
        write_frame(&mut self.stream, &packet)
            .await
            .map_err(|e| format!("OpenVPN send: {e}"))
    }

    async fn ack(&mut self, packet_id: u32) -> Result<(), String> {
        let mut packet = Vec::with_capacity(22);
        packet.push(P_ACK_V1 << 3);
        packet.extend_from_slice(&self.local_sid);
        packet.push(1);
        packet.extend_from_slice(&packet_id.to_be_bytes());
        packet.extend_from_slice(&self.remote_sid);
        write_frame(&mut self.stream, &packet)
            .await
            .map_err(|e| format!("OpenVPN send: {e}"))
    }

    /// The next whole frame. Cancel-safe: a partly read frame stays in `inbox`, and nothing
    /// past the frame is read, so the data channel can take the stream over afterwards.
    async fn next_frame(&mut self) -> io::Result<Vec<u8>> {
        loop {
            let want = if self.inbox.len() < 2 {
                2
            } else {
                match usize::from(u16::from_be_bytes([self.inbox[0], self.inbox[1]])) {
                    0 => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "empty OpenVPN frame",
                        ))
                    }
                    len => 2 + len,
                }
            };
            if want > 2 && self.inbox.len() == want {
                let frame = self.inbox.split_off(2);
                self.inbox.clear();
                return Ok(frame);
            }
            let mut buf = [0u8; 4096];
            let room = (want - self.inbox.len()).min(buf.len());
            let n = self.stream.read(&mut buf[..room]).await?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.inbox.extend_from_slice(&buf[..n]);
        }
    }

    /// The next in-order control message from the server (acked), skipping acks and
    /// retransmissions; `None` when nothing arrived by `deadline`. Only the wait for bytes
    /// is cut short, never an ack being written.
    async fn recv(&mut self, deadline: Option<Instant>) -> Result<Option<ControlPacket>, String> {
        loop {
            let raw = match deadline {
                Some(at) => {
                    let at = tokio::time::Instant::from_std(at);
                    match tokio::time::timeout_at(at, self.next_frame()).await {
                        Ok(raw) => raw,
                        Err(_) => return Ok(None),
                    }
                }
                None => self.next_frame().await,
            }
            .map_err(|e| format!("OpenVPN receive: {e}"))?;
            let packet = parse_control(&raw)?;
            let Some(packet_id) = packet.packet_id else { continue };
            if packet.opcode == P_CONTROL_HARD_RESET_SERVER_V2 {
                self.remote_sid = packet.session_id;
            }
            self.ack(packet_id).await?;
            if packet_id < self.expect_packet_id {
                continue;
            }
            self.expect_packet_id = packet_id
                .checked_add(1)
                .ok_or("OpenVPN control packet id overflow")?;
            return Ok(Some(packet));
        }
    }

    async fn flush_tls(&mut self, tls: &mut rustls::ClientConnection) -> Result<(), String> {
        while tls.wants_write() {
            let mut out = Vec::new();
            tls.write_tls(&mut out).map_err(|e| format!("TLS write: {e}"))?;
            for chunk in out.chunks(TLS_CHUNK) {
                self.send(P_CONTROL_V1, chunk).await?;
            }
        }
        Ok(())
    }
}

fn write_string(buf: &mut Vec<u8>, s: &str) {
    let len = u16::try_from(s.len() + 1).expect("short OpenVPN string");
    buf.extend_from_slice(&len.to_be_bytes());
    buf.extend_from_slice(s.as_bytes());
    buf.push(0);
}

/// The server's randoms from its key-method 2 message and how many bytes it took.
struct ServerKeyMethod {
    random1: [u8; 32],
    random2: [u8; 32],
    len: usize,
}

/// Server half of key-method 2: zero word, method byte, random1, random2, options string.
/// None until the whole message is in.
fn parse_server_key_method(plain: &[u8]) -> Result<Option<ServerKeyMethod>, String> {
    const HEAD: usize = 4 + 1 + 64;
    if plain.len() < HEAD + 2 {
        return Ok(None);
    }
    if plain[..4] != [0, 0, 0, 0] || plain[4] & 0x0f != 2 {
        return Err("server did not answer with key-method 2".to_string());
    }
    let options_len = usize::from(u16::from_be_bytes([plain[HEAD], plain[HEAD + 1]]));
    let total = HEAD + 2 + options_len;
    if plain.len() < total {
        return Ok(None);
    }
    Ok(Some(ServerKeyMethod {
        random1: plain[5..37].try_into().unwrap(),
        random2: plain[37..69].try_into().unwrap(),
        len: total,
    }))
}

/// What the server pushed after PUSH_REQUEST.
#[derive(Debug, Clone)]
pub struct PushReply {
    pub local_ip: Ipv4Addr,
    pub peer_id: Option<u32>,
    pub comp_lzo: bool,
    /// Keepalive interval the server expects (`ping N`); VPN Gate pushes 3 s with a
    /// 10 s `ping-restart`.
    pub ping: Duration,
    /// Silence after which the session counts as dead (`ping-restart N`, else 60 s).
    pub ping_restart: Duration,
    pub options: Vec<String>,
}

fn parse_push_reply(options: &[String], cipher: DataCipher) -> Result<PushReply, String> {
    let mut local_ip = None;
    let mut peer_id = None;
    let mut comp_lzo = false;
    let mut ping = Duration::from_secs(10);
    let mut ping_restart = Duration::from_secs(60);
    for option in options {
        let mut words = option.split_whitespace();
        match words.next().unwrap_or("") {
            "ifconfig" => local_ip = words.next().and_then(|ip| ip.parse().ok()),
            "peer-id" => peer_id = words.next().and_then(|id| id.parse().ok()),
            "comp-lzo" => comp_lzo = true,
            "ping" => {
                if let Some(secs) = words.next().and_then(|s| s.parse::<u64>().ok()) {
                    ping = Duration::from_secs(secs.clamp(1, 10));
                }
            }
            "ping-restart" => {
                if let Some(secs) = words.next().and_then(|s| s.parse::<u64>().ok()) {
                    ping_restart = Duration::from_secs(secs.clamp(5, 120));
                }
            }
            "compress" => return Err("server pushed compress, which is not supported".to_string()),
            "cipher" => {
                let name = words.next().unwrap_or("");
                if DataCipher::parse(name) != Some(cipher) {
                    return Err(format!("server pushed cipher {name}"));
                }
            }
            _ => {}
        }
    }
    Ok(PushReply {
        local_ip: local_ip.ok_or("PUSH_REPLY has no ifconfig")?,
        peer_id,
        comp_lzo,
        ping,
        // A server that pings slowly must not look dead between its pings.
        ping_restart: ping_restart.max(ping * 3),
        options: options.to_vec(),
    })
}

/// An established session: the TCP halves plus the data-channel keys.
pub struct OvpnTunnel {
    pub push: PushReply,
    reader: OwnedReadHalf,
    writer: OwnedWriteHalf,
    keys: Arc<DataKeys>,
}

/// Start of the [`connect`] error when the server refused the login.
const AUTH_REFUSED: &str = "server refused the login";

pub(crate) fn is_auth_failure(err: &str) -> bool {
    err.starts_with(AUTH_REFUSED)
}

pub async fn connect(cfg: &OvpnConfig, timeout: Duration) -> Result<OvpnTunnel, String> {
    tokio::time::timeout(timeout, connect_inner(cfg))
        .await
        .map_err(|_| "OpenVPN handshake timed out".to_string())?
}

async fn connect_inner(cfg: &OvpnConfig) -> Result<OvpnTunnel, String> {
    let stream = TcpStream::connect(cfg.remote)
        .await
        .map_err(|e| format!("connect {}: {e}", cfg.remote))?;
    let _ = stream.set_nodelay(true);
    let mut ctl = Control {
        stream,
        local_sid: random_bytes(),
        remote_sid: [0; 8],
        next_packet_id: 0,
        expect_packet_id: 0,
        inbox: Vec::new(),
    };
    ctl.send(P_CONTROL_HARD_RESET_CLIENT_V2, &[]).await?;
    loop {
        if ctl.recv(None).await?.is_some_and(|p| p.opcode == P_CONTROL_HARD_RESET_SERVER_V2) {
            break;
        }
    }

    let server_name = rustls::ServerName::try_from("openvpn-server").expect("valid name");
    let mut tls = rustls::ClientConnection::new(control_tls_config(cfg)?, server_name)
        .map_err(|e| format!("TLS: {e}"))?;
    let client = KeySource {
        pre_master: random_bytes(),
        random1: random_bytes(),
        random2: random_bytes(),
    };
    let mut plain: Vec<u8> = Vec::new();
    let mut sent_key_method = false;
    let mut key_block: Option<[u8; 256]> = None;
    let mut push_options: Vec<String> = Vec::new();
    let mut push_requested_at: Option<Instant> = None;

    loop {
        if !tls.is_handshaking() && !sent_key_method {
            let mut msg = vec![0, 0, 0, 0, 2];
            msg.extend_from_slice(&client.pre_master);
            msg.extend_from_slice(&client.random1);
            msg.extend_from_slice(&client.random2);
            write_string(
                &mut msg,
                &format!(
                    "V4,dev-type tun,link-mtu 1558,tun-mtu 1500,proto TCPv4_CLIENT,cipher {},auth SHA1,keysize {},key-method 2,tls-client",
                    cfg.cipher.name(),
                    cfg.cipher.key_len() * 8
                ),
            );
            write_string(&mut msg, &cfg.username);
            write_string(&mut msg, &cfg.password);
            write_string(
                &mut msg,
                &format!(
                    "IV_VER=2.6.17\nIV_PLAT=mac\nIV_PROTO=2\nIV_TCPNL=1\nIV_CIPHERS={}\n",
                    cfg.cipher.name()
                ),
            );
            tls.writer().write_all(&msg).map_err(|e| format!("TLS: {e}"))?;
            sent_key_method = true;
        }
        if key_block.is_some()
            && push_requested_at.is_none_or(|at| at.elapsed() > Duration::from_secs(3))
        {
            tls.writer()
                .write_all(b"PUSH_REQUEST\0")
                .map_err(|e| format!("TLS: {e}"))?;
            push_requested_at = Some(Instant::now());
        }
        ctl.flush_tls(&mut tls).await?;

        let deadline = push_requested_at.map(|at| at + Duration::from_secs(3));
        let Some(packet) = ctl.recv(deadline).await? else {
            continue; // re-send PUSH_REQUEST
        };
        if packet.opcode != P_CONTROL_V1 {
            continue;
        }
        let mut input = packet.payload.as_slice();
        while !input.is_empty() {
            tls.read_tls(&mut input).map_err(|e| format!("TLS read: {e}"))?;
            tls.process_new_packets().map_err(|e| format!("TLS: {e}"))?;
        }
        let mut buf = [0u8; 4096];
        loop {
            match tls.reader().read(&mut buf) {
                Ok(0) => return Err("server closed the control channel".to_string()),
                Ok(n) if plain.len() + n > MAX_CONTROL_PLAINTEXT => {
                    return Err("OpenVPN control messages too large".to_string())
                }
                Ok(n) => plain.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(format!("TLS read: {e}")),
            }
        }

        if key_block.is_none() {
            if let Some(server) = parse_server_key_method(&plain)? {
                key_block = Some(key_expansion(
                    &client,
                    &server.random1,
                    &server.random2,
                    &ctl.local_sid,
                    &ctl.remote_sid,
                ));
                plain.drain(..server.len);
            }
        }
        if let Some(block) = key_block {
            while let Some(end) = plain.iter().position(|&b| b == 0) {
                let msg = String::from_utf8_lossy(&plain[..end]).into_owned();
                plain.drain(..=end);
                if let Some(rest) = msg.strip_prefix("PUSH_REPLY") {
                    let options: Vec<String> =
                        rest.split(',').filter(|o| !o.is_empty()).map(str::to_string).collect();
                    let more = options.iter().any(|o| o == "push-continuation 2");
                    push_options.extend(options.into_iter().filter(|o| !o.starts_with("push-continuation")));
                    if push_options.len() > MAX_PUSH_OPTIONS
                        || push_options.iter().map(String::len).sum::<usize>()
                            > MAX_CONTROL_PLAINTEXT
                    {
                        return Err("PUSH_REPLY too large".to_string());
                    }
                    if !more {
                        let push = parse_push_reply(&push_options, cfg.cipher)?;
                        let keys = Arc::new(DataKeys {
                            cipher: cfg.cipher,
                            slots: [slot(&block, 0, cfg.cipher), slot(&block, 1, cfg.cipher)],
                            swapped: AtomicBool::new(false),
                            comp_lzo: push.comp_lzo,
                            peer_id: push.peer_id,
                            key_id: 0,
                        });
                        let (reader, writer) = ctl.stream.into_split();
                        return Ok(OvpnTunnel { push, reader, writer, keys });
                    }
                } else if msg.starts_with("AUTH_FAILED") {
                    return Err(format!("{AUTH_REFUSED}: {msg}"));
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Data channel link
// ---------------------------------------------------------------------------

/// What the reader task hands the pump.
pub(crate) enum OvpnInput {
    Ip(Vec<u8>),
    Ping,
    /// The TCP connection ended; no more input follows.
    Closed(String),
}

/// The data channel of one established session: a reader task decrypting frames from the
/// TCP connection, and the writing half the pump seals packets into.
pub(crate) struct OvpnLink {
    rx: mpsc::Receiver<OvpnInput>,
    reader: tokio::task::JoinHandle<()>,
    writer: OwnedWriteHalf,
    sealer: Sealer,
    frame: Vec<u8>,
    ping_every: Duration,
    ping_restart: Duration,
    last_ping: Instant,
    last_rx: Instant,
    error: Option<String>,
    /// Set when the session is over; connections inside it must fail.
    session_reset: bool,
}

impl Drop for OvpnLink {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

impl OvpnLink {
    /// Must run inside the Tokio runtime: spawns the reader task.
    fn new(tunnel: OvpnTunnel) -> OvpnLink {
        let OvpnTunnel { push, reader, writer, keys } = tunnel;
        let (tx, rx) = mpsc::channel(READER_QUEUE);
        let opener = Opener { keys: keys.clone() };
        let now = Instant::now();
        OvpnLink {
            rx,
            reader: tokio::spawn(read_data_channel(reader, opener, tx)),
            writer,
            sealer: Sealer { keys, packet_id: 0 },
            frame: Vec::new(),
            ping_every: push.ping,
            ping_restart: push.ping_restart,
            last_ping: now,
            last_rx: now,
            error: None,
            session_reset: false,
        }
    }

    /// Cancel safe: `mpsc::Receiver::recv` loses nothing when dropped. Once the session is
    /// over it never completes, so the pump does not spin on a closed channel.
    pub(crate) async fn input(&mut self) -> OvpnInput {
        if self.error.is_some() {
            return std::future::pending().await;
        }
        match self.rx.recv().await {
            Some(input) => input,
            None => OvpnInput::Closed("OpenVPN reader stopped".to_string()),
        }
    }

    pub(crate) fn handle(&mut self, input: OvpnInput, device: &mut TunDevice) {
        self.take_input(input, device);
        for _ in 1..BATCH {
            match self.rx.try_recv() {
                Ok(input) => self.take_input(input, device),
                Err(_) => break,
            }
        }
    }

    fn take_input(&mut self, input: OvpnInput, device: &mut TunDevice) {
        match input {
            OvpnInput::Ip(packet) => {
                self.last_rx = Instant::now();
                device.push_rx(&packet);
            }
            OvpnInput::Ping => self.last_rx = Instant::now(),
            OvpnInput::Closed(reason) => self.fail(reason),
        }
    }

    pub(crate) async fn on_tick(&mut self) {
        if self.last_ping.elapsed() >= self.ping_every {
            self.last_ping = Instant::now();
            self.send(&PING_MAGIC).await;
        }
    }

    pub(crate) async fn send_ip(&mut self, packet: &[u8]) {
        self.send(packet).await;
    }

    async fn send(&mut self, payload: &[u8]) {
        if self.error.is_some() {
            return;
        }
        let sealed = self.sealer.seal(payload);
        let Ok(len) = u16::try_from(sealed.len()) else {
            return; // smoltcp never emits packets near 64 KiB at this MTU
        };
        self.frame.clear();
        self.frame.extend_from_slice(&len.to_be_bytes());
        self.frame.extend_from_slice(&sealed);
        // A server that stops reading would otherwise stall the pump.
        let stall = self.ping_restart.min(SEND_STALL);
        match tokio::time::timeout(stall, self.writer.write_all(&self.frame)).await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => self.fail(format!("OpenVPN send: {err}")),
            Err(_) => self.fail("OpenVPN send timed out".to_string()),
        }
    }

    fn fail(&mut self, reason: String) {
        if self.error.is_none() {
            self.error = Some(reason);
            self.session_reset = true;
        }
    }

    /// Once failed, a session never recovers: its owner must connect again.
    pub(crate) fn is_finished(&self) -> bool {
        self.error.is_some()
    }

    pub(crate) fn take_reset(&mut self) -> Option<&'static str> {
        std::mem::take(&mut self.session_reset).then_some("OpenVPN session ended")
    }

    pub(crate) fn refresh(&mut self) -> (TunnelStatus, bool) {
        let quiet = self.last_rx.elapsed();
        if quiet > self.ping_restart {
            self.fail("OpenVPN server stopped answering".to_string());
        }
        let up = self.error.is_none();
        let status = TunnelStatus {
            state: if up { "up" } else { "error" },
            last_handshake_secs_ago: Some(quiet.as_secs()),
            error: self.error.clone(),
        };
        (status, up)
    }
}

async fn read_data_channel(mut reader: OwnedReadHalf, opener: Opener, tx: mpsc::Sender<OvpnInput>) {
    let mut control_logged = 0u32; // opcodes already logged
    let reason = loop {
        let packet = match read_frame(&mut reader).await {
            Ok(packet) => packet,
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => {
                break "OpenVPN server closed the connection".to_string();
            }
            Err(err) => break format!("OpenVPN receive: {err}"),
        };
        let opcode = packet[0] >> 3;
        if !matches!(opcode, P_DATA_V1 | P_DATA_V2) {
            // Nothing is sent on the control channel after the handshake, so anything here
            // (a key renegotiation, say) is worth a line in the log, once per opcode.
            if control_logged & (1 << opcode) == 0 {
                control_logged |= 1 << opcode;
                log_line!("saetgild: OpenVPN control packet {opcode} after the handshake ignored");
            }
            continue;
        }
        let input = match opener.open(&packet) {
            Ok(Opened::Ip(ip)) => OvpnInput::Ip(ip),
            Ok(Opened::Ping) => OvpnInput::Ping,
            // Forged or stale packets say nothing about the session.
            Err(_) => continue,
        };
        if tx.send(input).await.is_err() {
            return;
        }
    };
    let _ = tx.send(OvpnInput::Closed(reason)).await;
}

impl TunnelExit {
    /// Runs an established OpenVPN session as a tunnel on the current Tokio runtime.
    pub fn start_ovpn(tunnel: OvpnTunnel) -> Result<TunnelExit, String> {
        let handle = tokio::runtime::Handle::try_current()
            .map_err(|_| "OpenVPN exit requires a Tokio runtime".to_string())?;
        let address = tunnel.push.local_ip;
        // A volunteer server picks this address; smoltcp panics on non-unicast ones.
        validate_tunnel_address(IpAddr::V4(address))
            .map_err(|_| format!("OpenVPN server assigned unusable address {address}"))?;
        let _guard = handle.enter();
        let link = Link::Ovpn(OvpnLink::new(tunnel));
        Ok(TunnelExit::spawn(link, Some(address), None, handle))
    }
}

// ---------------------------------------------------------------------------
// Probe
// ---------------------------------------------------------------------------

/// GET `url` (https only) through `exit` and read until the server closes; returns the
/// response head, up to 600 bytes of body and the transfer rate.
pub(crate) async fn fetch(exit: &TunnelExit, url: &str) -> Result<String, String> {
    let rest = url.strip_prefix("https://").ok_or("only https:// URLs")?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let ip = tokio::net::lookup_host((host, 443))
        .await
        .map_err(|e| format!("resolve {host}: {e}"))?
        .find_map(|a| match a.ip() {
            IpAddr::V4(v4) => Some(v4),
            IpAddr::V6(_) => None,
        })
        .ok_or(format!("{host} has no IPv4 address"))?;
    let stream = exit
        .connect(SocketAddr::new(IpAddr::V4(ip), 443), Duration::from_secs(10))
        .await
        .map_err(|e| format!("connect {host}: {e}"))?;
    let server_name = rustls::ServerName::try_from(host).map_err(|_| format!("bad host {host}"))?;
    let mut tls = crate::egress::tls_connector()
        .connect(server_name, stream)
        .await
        .map_err(|e| format!("TLS: {e}"))?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: Mozilla/5.0 (Macintosh) saetgil-probe\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    tls.write_all(request.as_bytes()).await.map_err(|e| format!("send: {e}"))?;

    let mut kept = Vec::new();
    let mut total = 0usize;
    let mut first_byte = None;
    let mut buf = vec![0u8; 64 * 1024];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    let mut closed = false;
    while let Ok(read) = tokio::time::timeout_at(deadline, tls.read(&mut buf)).await {
        match read {
            Ok(0) => {
                closed = true;
                break;
            }
            Ok(n) => {
                first_byte.get_or_insert_with(Instant::now);
                total += n;
                if kept.len() < 8192 {
                    kept.extend_from_slice(&buf[..n]);
                }
            }
            // Servers that close without close_notify still sent the whole response.
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                closed = true;
                break;
            }
            Err(e) => return Err(format!("receive: {e}")),
        }
    }
    if total == 0 {
        return Err(format!("no response from {host} within 25 s"));
    }
    let text = String::from_utf8_lossy(&kept);
    let (head, rest) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let preview: String = rest.chars().take(600).collect();
    let secs = first_byte.map_or(0.0, |t: Instant| t.elapsed().as_secs_f64()).max(0.001);
    Ok(format!(
        "{head}\n\n{preview}\n--- {total} bytes, {:.2} MB/s{}",
        total as f64 / secs / 1e6,
        if closed { "" } else { " (cut off at 25 s)" }
    ))
}

/// `saetgild ovpn-probe <config.ovpn> [https://url ...]`
pub async fn probe(config_path: &Path, urls: &[String]) -> Result<(), String> {
    let text = std::fs::read_to_string(config_path)
        .map_err(|e| format!("read {}: {e}", config_path.display()))?;
    let cfg = OvpnConfig::parse(&text)?;
    let started = Instant::now();
    let tunnel = connect(&cfg, Duration::from_secs(20)).await?;
    println!(
        "connected to {} in {} ms: tunnel ip {}, peer-id {:?}, comp-lzo {}",
        cfg.remote,
        started.elapsed().as_millis(),
        tunnel.push.local_ip,
        tunnel.push.peer_id,
        tunnel.push.comp_lzo
    );
    println!("pushed: {}", tunnel.push.options.join(","));
    let exit = TunnelExit::start_ovpn(tunnel)?;
    for url in urls {
        let started = Instant::now();
        println!("\n=== {url}");
        match fetch(&exit, url).await {
            Ok(text) => println!("{text}\n--- {} ms", started.elapsed().as_millis()),
            Err(err) => println!("error: {err}"),
        }
    }
    println!("\nstatus: {:?}", exit.status());
    exit.shutdown();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls1_prf_matches_known_vector() {
        // RFC 2246 PRF (MD5 xor SHA-1), vector from the TLS 1.0/1.1 test suites:
        // secret 48 x 0xab, label "PRF Testvector", seed 64 x 0xcd, 104 bytes.
        let secret = [0xabu8; 48];
        let seed = [b"PRF Testvector".as_slice(), &[0xcdu8; 64]].concat();
        let mut out = [0u8; 104];
        tls1_prf(&secret, &seed, &mut out);
        let expected_prefix = [0xd3, 0xd4, 0xd1, 0xe3, 0x49, 0xb5, 0xd5, 0x15];
        assert_eq!(&out[..8], &expected_prefix);
    }

    #[test]
    fn data_channel_round_trips_and_rejects_tampering() {
        let block: [u8; 256] = std::array::from_fn(|i| i as u8);
        let make = |swapped: bool| {
            Arc::new(DataKeys {
                cipher: DataCipher::Aes128Cbc,
                slots: [slot(&block, 0, DataCipher::Aes128Cbc), slot(&block, 1, DataCipher::Aes128Cbc)],
                swapped: AtomicBool::new(swapped),
                comp_lzo: true,
                peer_id: Some(7),
                key_id: 0,
            })
        };
        // The "server" sends with slot 1, which is what a client receives with.
        let mut server = Sealer { keys: make(true), packet_id: 0 };
        let client = Opener { keys: make(false) };
        let ip = vec![0x45u8; 60];
        let sealed = server.seal(&ip);
        assert_eq!(sealed[0] >> 3, P_DATA_V2);
        match client.open(&sealed) {
            Ok(Opened::Ip(got)) => assert_eq!(got, ip),
            _ => panic!("round trip failed"),
        }
        assert!(matches!(client.open(&server.seal(&PING_MAGIC)), Ok(Opened::Ping)));
        let mut tampered = server.seal(&ip);
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert!(client.open(&tampered).is_err());
    }

    #[tokio::test]
    async fn empty_frames_are_rejected() {
        let mut input: &[u8] = &[0, 0, 0, 1, 0xab];
        let err = read_frame(&mut input).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn a_receive_timeout_mid_frame_keeps_the_frame() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (mut server, _) = listener.accept().await.unwrap();
        let mut ctl = Control {
            stream: client,
            local_sid: [1; 8],
            remote_sid: [2; 8],
            next_packet_id: 0,
            expect_packet_id: 0,
            inbox: Vec::new(),
        };
        let mut packet = vec![P_CONTROL_V1 << 3];
        packet.extend_from_slice(&[2; 8]);
        packet.push(0);
        packet.extend_from_slice(&0u32.to_be_bytes());
        packet.extend_from_slice(b"hello");
        let mut framed = (packet.len() as u16).to_be_bytes().to_vec();
        framed.extend_from_slice(&packet);

        // A cut inside the length header, then inside the body.
        let wait = || Some(Instant::now() + Duration::from_millis(100));
        server.write_all(&framed[..1]).await.unwrap();
        assert!(ctl.recv(wait()).await.unwrap().is_none(), "no whole frame yet");
        server.write_all(&framed[1..7]).await.unwrap();
        assert!(ctl.recv(wait()).await.unwrap().is_none(), "half a frame is not a packet");
        // The rest arrives together with the next frame, which must stay in the stream.
        let next = [0u8, 3, 9, 9, 9];
        server.write_all(&[&framed[7..], &next[..]].concat()).await.unwrap();
        let got = ctl.recv(wait()).await.unwrap().expect("the rest completes the frame");
        assert_eq!((got.opcode, got.payload.as_slice()), (P_CONTROL_V1, &b"hello"[..]));
        assert!(ctl.inbox.is_empty());
        let mut rest = [0u8; 5];
        ctl.stream.read_exact(&mut rest).await.unwrap();
        assert_eq!(rest, next);
    }

    #[test]
    fn parses_server_key_method_and_push_reply() {
        let mut msg = vec![0, 0, 0, 0, 2];
        msg.extend_from_slice(&[1u8; 32]);
        msg.extend_from_slice(&[2u8; 32]);
        write_string(&mut msg, "V4,dev-type tun");
        assert!(parse_server_key_method(&msg[..msg.len() - 1]).unwrap().is_none());
        let server = parse_server_key_method(&msg).unwrap().unwrap();
        assert_eq!((server.random1, server.random2, server.len), ([1u8; 32], [2u8; 32], msg.len()));

        let options: Vec<String> = "route-gateway 10.211.254.254,topology subnet,ping 3,ping-restart 10,ifconfig 10.211.1.5 255.255.0.0,peer-id 3,comp-lzo no"
            .split(',')
            .map(str::to_string)
            .collect();
        let push = parse_push_reply(&options, DataCipher::Aes128Cbc).unwrap();
        assert_eq!(push.local_ip, Ipv4Addr::new(10, 211, 1, 5));
        assert_eq!(push.peer_id, Some(3));
        assert!(push.comp_lzo);
        assert_eq!((push.ping, push.ping_restart), (Duration::from_secs(3), Duration::from_secs(10)));
    }
}
