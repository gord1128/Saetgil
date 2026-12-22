use crate::doh::{DohClient, NegativeDnsCache};
use crate::egress::WgSlot;
use crate::guard::parse_scutil_dns_output;
use crate::metrics::SessionMetrics;
use crate::proxy::{HostMemory, ProxyState, SplitHostCache};
use crate::session451::Session451Table;
use crate::vpngate::VpnGateSlot;
use std::ffi::{c_char, c_void, CString};
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

type CFTypeRef = *const c_void;
type CFAllocatorRef = *const c_void;
type CFStringRef = *const c_void;
type CFArrayRef = *const c_void;
type CFRunLoopRef = *const c_void;
type CFRunLoopSourceRef = *const c_void;
type SCDynamicStoreRef = *const c_void;

#[repr(C)]
struct SCDynamicStoreContext {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
}

type SCDynamicStoreCallBack = extern "C" fn(SCDynamicStoreRef, CFArrayRef, *mut c_void);

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFAllocatorDefault: CFAllocatorRef;
    static kCFTypeArrayCallBacks: c_void;
    static kCFRunLoopCommonModes: CFStringRef;
    fn CFRelease(cf: CFTypeRef);
    fn CFStringCreateWithCString(
        alloc: CFAllocatorRef,
        c_str: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFArrayCreate(
        allocator: CFAllocatorRef,
        values: *const *const c_void,
        num_values: isize,
        callbacks: *const c_void,
    ) -> CFArrayRef;
    fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    fn CFRunLoopAddSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
    fn CFRunLoopRun();
}

#[link(name = "SystemConfiguration", kind = "framework")]
extern "C" {
    fn SCDynamicStoreCreate(
        allocator: CFAllocatorRef,
        name: CFStringRef,
        callout: SCDynamicStoreCallBack,
        context: *mut SCDynamicStoreContext,
    ) -> SCDynamicStoreRef;
    fn SCDynamicStoreSetNotificationKeys(
        store: SCDynamicStoreRef,
        keys: CFArrayRef,
        patterns: CFArrayRef,
    ) -> u8;
    fn SCDynamicStoreCreateRunLoopSource(
        allocator: CFAllocatorRef,
        store: SCDynamicStoreRef,
        order: isize,
    ) -> CFRunLoopSourceRef;
}

extern "C" fn on_network_change(
    _store: SCDynamicStoreRef,
    _changed_keys: CFArrayRef,
    info: *mut c_void,
) {
    if !info.is_null() {
        let tx = unsafe { &*(info as *const mpsc::UnboundedSender<()>) };
        let _ = tx.send(());
    }
}

pub fn read_split_dns_suffixes() -> Vec<String> {
    let Ok(out) = Command::new("scutil").arg("--dns").output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    parse_scutil_dns_output(&String::from_utf8_lossy(&out.stdout))
}

const TAILSCALE_CLI_TIMEOUT: Duration = Duration::from_secs(2);

/// Runs a CLI and returns its stdout if it exits successfully within `timeout`;
/// a hung CLI is killed so it can never stall startup or network refresh.
fn run_with_timeout(bin: &str, args: &[&str], timeout: Duration) -> Option<Vec<u8>> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    // Drain concurrently: `status --json` can exceed the pipe buffer.
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + timeout;
    let exited_ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let out = reader.join().ok()?;
    exited_ok.then_some(out)
}

pub fn detect_tailscale_exit_node() -> bool {
    let candidates = [
        "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
        "tailscale",
    ];
    for bin in candidates {
        let Some(stdout) = run_with_timeout(bin, &["status", "--json"], TAILSCALE_CLI_TIMEOUT)
        else {
            continue;
        };
        if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&stdout) {
            if let Some(exit_status) = val.get("ExitNodeStatus") {
                if !exit_status.is_null() {
                    return exit_status
                        .get("Online")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true);
                }
            }
            return false;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_netwatch(
    split_suffixes: Arc<RwLock<Vec<String>>>,
    cli_split_suffixes: Arc<Vec<String>>,
    extra_suffixes: Arc<RwLock<Vec<String>>>,
    doh: Arc<DohClient>,
    negative_cache: Arc<NegativeDnsCache>,
    session451: Arc<Session451Table>,
    known_split_hosts: Arc<SplitHostCache>,
    ip_blocked_hosts: Arc<HostMemory>,
    stage2_fail_hosts: Arc<HostMemory>,
    metrics: Arc<SessionMetrics>,
    state_tx: watch::Sender<ProxyState>,
    wg_exit: Arc<WgSlot>,
    vpngate: Arc<VpnGateSlot>,
) {
    refresh_network_state(
        &split_suffixes,
        &cli_split_suffixes,
        &extra_suffixes,
        &doh,
        &negative_cache,
        &session451,
        &known_split_hosts,
        &[&ip_blocked_hosts, &stage2_fail_hosts],
        &metrics,
        &state_tx,
        false,
    );

    let (tx, mut rx) = mpsc::unbounded_channel::<()>();
    std::thread::Builder::new()
        .name("saetgil-scdynamicstore".into())
        .spawn(move || unsafe {
            let tx_box = Box::into_raw(Box::new(tx));
            let name_c = CString::new("dev.hyeonm9.saetgil.netwatch").unwrap();
            let name_cf = CFStringCreateWithCString(
                kCFAllocatorDefault,
                name_c.as_ptr(),
                K_CF_STRING_ENCODING_UTF8,
            );
            let mut ctx = SCDynamicStoreContext {
                version: 0,
                info: tx_box as *mut c_void,
                retain: std::ptr::null(),
                release: std::ptr::null(),
                copy_description: std::ptr::null(),
            };
            let store = SCDynamicStoreCreate(kCFAllocatorDefault, name_cf, on_network_change, &mut ctx);
            if !name_cf.is_null() {
                CFRelease(name_cf);
            }
            if store.is_null() {
                drop(Box::from_raw(tx_box));
                return;
            }

            let key_strs = [
                "State:/Network/Global/IPv4",
                "State:/Network/Global/IPv6",
                "State:/Network/Global/DNS",
            ];
            let mut cf_keys = Vec::with_capacity(key_strs.len());
            for k in key_strs {
                let cs = CString::new(k).unwrap();
                cf_keys.push(CFStringCreateWithCString(
                    kCFAllocatorDefault,
                    cs.as_ptr(),
                    K_CF_STRING_ENCODING_UTF8,
                ));
            }
            let arr = CFArrayCreate(
                kCFAllocatorDefault,
                cf_keys.as_ptr(),
                cf_keys.len() as isize,
                &kCFTypeArrayCallBacks,
            );
            let _ = SCDynamicStoreSetNotificationKeys(store, arr, std::ptr::null());
            if !arr.is_null() {
                CFRelease(arr);
            }
            for k in cf_keys {
                if !k.is_null() {
                    CFRelease(k);
                }
            }

            let source = SCDynamicStoreCreateRunLoopSource(kCFAllocatorDefault, store, 0);
            if !source.is_null() {
                CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
                CFRelease(source);
                CFRunLoopRun();
            }
            CFRelease(store);
        })
        .ok();

    tokio::spawn(async move {
        while rx.recv().await.is_some() {
            // Debounce burst route/DNS events within 500ms
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            while rx.try_recv().is_ok() {}
            let split_suffixes = split_suffixes.clone();
            let cli_split_suffixes = cli_split_suffixes.clone();
            let extra_suffixes = extra_suffixes.clone();
            let doh = doh.clone();
            let negative_cache = negative_cache.clone();
            let session451 = session451.clone();
            let known_split_hosts = known_split_hosts.clone();
            let ip_blocked_hosts = ip_blocked_hosts.clone();
            let stage2_fail_hosts = stage2_fail_hosts.clone();
            let metrics = metrics.clone();
            let state_tx = state_tx.clone();
            let wg_exit = wg_exit.clone();
            let _ = tokio::task::spawn_blocking(move || {
                refresh_network_state(
                    &split_suffixes,
                    &cli_split_suffixes,
                    &extra_suffixes,
                    &doh,
                    &negative_cache,
                    &session451,
                    &known_split_hosts,
                    &[&ip_blocked_hosts, &stage2_fail_hosts],
                    &metrics,
                    &state_tx,
                    true,
                );
            })
            .await;
            wg_exit.initiate_handshake();
            vpngate.network_changed();
        }
    });
}

#[allow(clippy::too_many_arguments)]
pub fn refresh_network_state(
    split_suffixes: &Arc<RwLock<Vec<String>>>,
    cli_split_suffixes: &[String],
    extra_suffixes: &Arc<RwLock<Vec<String>>>,
    doh: &DohClient,
    negative_cache: &Arc<NegativeDnsCache>,
    session451: &Arc<Session451Table>,
    // Per-network host memories (known split hosts, IP-blocked hosts, Stage-2 skip cache):
    // stale after a change.
    known_split_hosts: &SplitHostCache,
    host_memories: &[&HostMemory],
    metrics: &Arc<SessionMetrics>,
    state_tx: &watch::Sender<ProxyState>,
    bump_gen_on_change: bool,
) {
    let mut merged = read_split_dns_suffixes();
    for s in cli_split_suffixes
        .iter()
        .chain(extra_suffixes.read().unwrap().iter())
    {
        // `*.corp.internal` (as configs saved before the app normalized input may hold) and
        // `.corp.internal` both mean the suffix itself.
        let norm = s.trim_start_matches(['*', '.']).trim_end_matches('.').to_ascii_lowercase();
        if !norm.is_empty() && !merged.contains(&norm) {
            merged.push(norm);
        }
    }
    merged.sort();

    let changed = {
        let mut guard = split_suffixes.write().unwrap();
        if *guard != merged {
            *guard = merged;
            true
        } else {
            false
        }
    };

    let exit_active = detect_tailscale_exit_node();
    metrics.exit_node_active.store(exit_active, Ordering::Relaxed);
    doh.flush_cache();
    negative_cache.flush_all();
    known_split_hosts.clear();
    for memory in host_memories {
        memory.clear();
    }
    // Exit failures on the previous network say nothing about this one.
    crate::egress::reset_circuit_breaker();
    if bump_gen_on_change {
        session451.clear_all();
    }

    if bump_gen_on_change && changed {
        state_tx.send_modify(|st| st.config_revision += 1);
    }
}
