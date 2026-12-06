use crate::config::AppConfig;
use crate::metrics::MetricsSnapshot;
use serde::{Deserialize, Serialize};
use std::ffi::{c_char, c_void, CStr};
use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

const SOL_LOCAL: libc::c_int = 0;
const LOCAL_PEERTOKEN: libc::c_int = 0x006;
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_CF_URL_POSIX_PATH_STYLE: isize = 0;

#[repr(C)]
#[derive(Clone, Copy)]
struct AuditToken {
    val: [u32; 8],
}

type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
type CFDataRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFURLRef = *const c_void;
type CFAllocatorRef = *const c_void;
type SecCodeRef = *const c_void;
type SecStaticCodeRef = *const c_void;
type SecRequirementRef = *const c_void;
type OSStatus = i32;

#[link(name = "bsm")]
extern "C" {
    fn audit_token_to_euid(atoken: AuditToken) -> libc::uid_t;
    fn audit_token_to_pid(atoken: AuditToken) -> libc::pid_t;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFAllocatorDefault: CFAllocatorRef;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFRelease(cf: CFTypeRef);
    fn CFDataCreate(allocator: CFAllocatorRef, bytes: *const u8, length: isize) -> CFDataRef;
    fn CFDataGetLength(the_data: CFDataRef) -> isize;
    fn CFDataGetBytePtr(the_data: CFDataRef) -> *const u8;
    fn CFDictionaryCreate(
        allocator: CFAllocatorRef,
        keys: *const *const c_void,
        values: *const *const c_void,
        num_values: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFDictionaryRef;
    fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: *const c_void) -> *const c_void;
    fn CFURLCopyFileSystemPath(an_url: CFURLRef, path_style: isize) -> CFStringRef;
    fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> u8;
}

#[link(name = "Security", kind = "framework")]
extern "C" {
    static kSecGuestAttributeAudit: CFStringRef;
    static kSecCodeInfoUnique: CFStringRef;
    fn SecCodeCopySelf(flags: u32, self_code: *mut SecCodeRef) -> OSStatus;
    fn SecCodeCopyGuestWithAttributes(
        host: SecCodeRef,
        attributes: CFDictionaryRef,
        flags: u32,
        guest: *mut SecCodeRef,
    ) -> OSStatus;
    fn SecCodeCheckValidity(
        code: SecCodeRef,
        flags: u32,
        requirement: SecRequirementRef,
    ) -> OSStatus;
    fn SecCodeCopySigningInformation(
        code: SecStaticCodeRef,
        flags: u32,
        information: *mut CFDictionaryRef,
    ) -> OSStatus;
    fn SecCodeCopyPath(static_code: SecStaticCodeRef, flags: u32, path: *mut CFURLRef) -> OSStatus;
}

struct CfGuard(CFTypeRef);
impl Drop for CfGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocketRole {
    Ui,
    Nm,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct PeerIdentity {
    pub pid: i32,
    pub euid: u32,
    pub cdhash: Vec<u8>,
    pub path: PathBuf,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct IpcRequest {
    pub cmd: String,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub ttl_secs: Option<u64>,
    #[serde(default)]
    pub ext_version: Option<String>,
    #[serde(default)]
    pub config: Option<AppConfig>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct IpcResponse {
    pub ok: bool,
    pub enabled: bool,
    pub proxy_port: u16,
    pub generation: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metrics: Option<MetricsSnapshot>,
    /// `host_failure` only: why the queried host recently failed, if it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<HostFailure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<AppConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// `exit_blocked` only: whether the daemon switched to another VPN Gate server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotated: Option<bool>,
    /// `vpngate_servers` only: the servers the user can pick, in display order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vpngate_servers: Option<Vec<crate::vpngate::VpnGateServerInfo>>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct HostFailure {
    /// Only `ip_block` so far. No timestamp: nm.sock serves every browser profile, and when a
    /// site was visited is none of the others' business.
    pub reason: String,
}

fn read_peer_audit_token(stream: &UnixStream) -> io::Result<AuditToken> {
    let mut token = AuditToken { val: [0; 8] };
    let mut len = std::mem::size_of::<AuditToken>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            SOL_LOCAL,
            LOCAL_PEERTOKEN,
            &mut token as *mut AuditToken as *mut c_void,
            &mut len,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    if len as usize != std::mem::size_of::<AuditToken>() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected LOCAL_PEERTOKEN size",
        ));
    }
    Ok(token)
}

fn extract_code_info(code: SecCodeRef) -> io::Result<(Vec<u8>, PathBuf)> {
    let validity = unsafe { SecCodeCheckValidity(code, 0, std::ptr::null()) };
    if validity != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("SecCodeCheckValidity failed: {validity}"),
        ));
    }

    let mut info_dict: CFDictionaryRef = std::ptr::null();
    let info_rc = unsafe { SecCodeCopySigningInformation(code, 0, &mut info_dict) };
    if info_rc != 0 || info_dict.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("SecCodeCopySigningInformation failed: {info_rc}"),
        ));
    }
    let _info_guard = CfGuard(info_dict);

    let cdhash_ref = unsafe { CFDictionaryGetValue(info_dict, kSecCodeInfoUnique) } as CFDataRef;
    if cdhash_ref.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "missing kSecCodeInfoUnique (unsigned binary)",
        ));
    }
    let len = unsafe { CFDataGetLength(cdhash_ref) };
    let ptr = unsafe { CFDataGetBytePtr(cdhash_ref) };
    if len <= 0 || ptr.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "empty kSecCodeInfoUnique",
        ));
    }
    let cdhash = unsafe { std::slice::from_raw_parts(ptr, len as usize) }.to_vec();

    let mut url: CFURLRef = std::ptr::null();
    let path_rc = unsafe { SecCodeCopyPath(code, 0, &mut url) };
    if path_rc != 0 || url.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("SecCodeCopyPath failed: {path_rc}"),
        ));
    }
    let _url_guard = CfGuard(url);

    let cf_path = unsafe { CFURLCopyFileSystemPath(url, K_CF_URL_POSIX_PATH_STYLE) };
    if cf_path.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "CFURLCopyFileSystemPath failed",
        ));
    }
    let _path_guard = CfGuard(cf_path);

    let mut buf = [0u8; 4096];
    let ok = unsafe {
        CFStringGetCString(
            cf_path,
            buf.as_mut_ptr() as *mut c_char,
            buf.len() as isize,
            K_CF_STRING_ENCODING_UTF8,
        )
    };
    if ok == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "CFStringGetCString failed",
        ));
    }
    let cstr = unsafe { CStr::from_ptr(buf.as_ptr() as *const c_char) };
    let path = PathBuf::from(cstr.to_string_lossy().into_owned());
    Ok((cdhash, path))
}

pub fn self_cdhash_and_app_bundle() -> io::Result<(Vec<u8>, Option<PathBuf>)> {
    let mut self_code: SecCodeRef = std::ptr::null();
    let rc = unsafe { SecCodeCopySelf(0, &mut self_code) };
    if rc != 0 || self_code.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("SecCodeCopySelf failed: {rc}"),
        ));
    }
    let _self_guard = CfGuard(self_code);
    let (cdhash, _) = extract_code_info(self_code)?;

    let exe = std::env::current_exe()?;
    let app_bundle = exe.parent().and_then(|macos_dir| {
        if macos_dir.file_name()?.to_str()? != "MacOS" {
            return None;
        }
        let contents_dir = macos_dir.parent()?;
        if contents_dir.file_name()?.to_str()? != "Contents" {
            return None;
        }
        let bundle = contents_dir.parent()?;
        if bundle.extension()?.to_str()? == "app" {
            Some(bundle.to_path_buf())
        } else {
            None
        }
    });

    Ok((cdhash, app_bundle))
}

pub fn verify_peer(
    stream: &UnixStream,
    role: SocketRole,
    self_cdhash: &[u8],
    app_bundle: Option<&Path>,
) -> io::Result<PeerIdentity> {
    let token = read_peer_audit_token(stream)?;
    let euid = unsafe { audit_token_to_euid(token) };
    let pid = unsafe { audit_token_to_pid(token) };
    let my_euid = unsafe { libc::geteuid() };
    if euid != my_euid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("peer euid {euid} != self euid {my_euid}"),
        ));
    }

    let token_data = unsafe {
        CFDataCreate(
            kCFAllocatorDefault,
            &token as *const AuditToken as *const u8,
            std::mem::size_of::<AuditToken>() as isize,
        )
    };
    if token_data.is_null() {
        return Err(io::Error::other("CFDataCreate failed"));
    }
    let _token_guard = CfGuard(token_data);

    let key = unsafe { kSecGuestAttributeAudit };
    let val = token_data;
    let attrs = unsafe {
        CFDictionaryCreate(
            kCFAllocatorDefault,
            &key,
            &val,
            1,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        )
    };
    if attrs.is_null() {
        return Err(io::Error::other("CFDictionaryCreate failed"));
    }
    let _attrs_guard = CfGuard(attrs);

    let mut guest: SecCodeRef = std::ptr::null();
    let rc = unsafe { SecCodeCopyGuestWithAttributes(std::ptr::null(), attrs, 0, &mut guest) };
    if rc != 0 || guest.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("SecCodeCopyGuestWithAttributes failed: {rc}"),
        ));
    }
    let _guest_guard = CfGuard(guest);

    let (peer_cdhash, peer_path) = extract_code_info(guest)?;
    let same_binary = peer_cdhash == self_cdhash;
    let same_app_bundle = match app_bundle {
        Some(bundle) => peer_path == bundle,
        None => false,
    };

    let allowed = match role {
        SocketRole::Nm => same_binary,
        SocketRole::Ui => same_binary || same_app_bundle,
    };

    if !allowed {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "unauthorized peer for {role:?}: pid={pid}, path={}",
                peer_path.display()
            ),
        ));
    }

    Ok(PeerIdentity {
        pid,
        euid,
        cdhash: peer_cdhash,
        path: peer_path,
    })
}

pub fn ensure_secure_run_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    // macOS sockaddr_un.sun_path is limited to 104 bytes including NUL terminator.
    let longest = dir.join("ui.sock");
    if longest.to_string_lossy().len() >= 100 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("run dir socket path too long for sun_path: {}", longest.display()),
        ));
    }
    Ok(())
}

pub fn acquire_daemon_lock(run_dir: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let lock_path = run_dir.join("daemon.lock");
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&lock_path)?;
    let _ = fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o600));
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::WouldBlock {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "another saetgild daemon is already running",
            ));
        }
        return Err(err);
    }
    Ok(file)
}

pub fn bind_secure_socket(path: &Path) -> io::Result<UnixListener> {
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

pub async fn send_ctl_command(sock_path: &Path, cmd: &str) -> io::Result<IpcResponse> {
    let req = serde_json::to_string(&IpcRequest {
        cmd: cmd.to_string(),
        host: None,
        ttl_secs: None,
        ext_version: None,
        config: None,
    })?;
    send_ctl_raw(sock_path, &req).await
}

pub async fn send_ctl_raw(sock_path: &Path, json_line: &str) -> io::Result<IpcResponse> {
    // A hung daemon must not hang `ctl` (build-app.sh polls it to decide on rollback); the
    // bound still covers the slowest command, test_proxy.
    tokio::time::timeout(std::time::Duration::from_secs(40), async {
        let mut stream = UnixStream::connect(sock_path).await?;
        stream.write_all(json_line.as_bytes()).await?;
        stream.write_all(b"\n").await?;
        stream.flush().await?;

        let mut line = String::new();
        let mut reader = BufReader::new(stream);
        reader.read_line(&mut line).await?;
        serde_json::from_str(line.trim()).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "daemon did not answer"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_local_peertoken_self_cdhash_verification() {
        let dir = std::env::temp_dir().join(format!("saetgil-ipc-test-{}", std::process::id()));
        ensure_secure_run_dir(&dir).expect("secure run dir");
        let sock = dir.join("nm.sock");
        let listener = bind_secure_socket(&sock).expect("bind socket");

        let (self_cdhash, app_bundle) = self_cdhash_and_app_bundle().expect("self code info");
        assert!(!self_cdhash.is_empty());

        let sock_clone = sock.clone();
        let client_task = tokio::spawn(async move {
            let _client = UnixStream::connect(&sock_clone).await.expect("connect");
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        });

        let (server_stream, _) = listener.accept().await.expect("accept");
        let nm_peer = verify_peer(
            &server_stream,
            SocketRole::Nm,
            &self_cdhash,
            app_bundle.as_deref(),
        )
        .expect("nm peer must verify self CDHash");
        assert_eq!(nm_peer.cdhash, self_cdhash);

        let ui_peer = verify_peer(
            &server_stream,
            SocketRole::Ui,
            &self_cdhash,
            app_bundle.as_deref(),
        )
        .expect("ui peer must verify self CDHash");
        assert_eq!(ui_peer.pid, std::process::id() as i32);

        let _ = client_task.await;
        let _ = fs::remove_dir_all(&dir);
    }
}
