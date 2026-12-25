const STATUS_PORTS = [43127, 43128, 43129];
const NM_HOST_NAME = "dev.hyeonm9.saetgil";
const PRIVATE_OR_TAILNET_RE = /^(0\.|127\.|10\.|192\.168\.|169\.254\.|172\.(1[6-9]|2[0-9]|3[0-1])\.|100\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\.)/;

let lastGeneration = 0;
let lastBootId = null;
let knownStatusToken = null;
// undefined = unknown (including after a service-worker restart), null = cleared.
let appliedPac;
let lastStatusPort = 43127;
let lastBypassSuffixes = [];
let savedUserProxy;
let syncInFlight = null;
let lastDisconnectSync = Promise.resolve();
let stateApplyChain = Promise.resolve();
let nativeRevision = 0;
let nativeState;
let proxyConflict = false;
let daemonReachable = false;
// A worker restart starts from defaults, so status replies must wait for one real check.
let statusChecked = false;

let nmPort = null;
let nmReconnectTimer = null;
// A host that exits after an app update is back in ~0.5s; a host that keeps failing backs off.
const NM_RECONNECT_DELAYS_MS = [500, 2000, 5000];
let nmReconnectAttempt = 0;
let proxyErrorDebounce = null;
let nextNmReqId = 1;
const nmWaiters = new Map();
const NM_TIMEOUT_MS = 3000;
// The daemon waits up to 15 s for the next VPN Gate server and the native host up to 20 s;
// waiting a little longer lets the host's own timeout answer first.
const EXIT_BLOCKED_TIMEOUT_MS = 21000;

const pending451 = new Map();
const retriedKeys = new Set();
const failed451Cooldown = new Map();
const FAIL_451_COOLDOWN_MS = 5 * 60 * 1000;
const EXIT_UNAVAILABLE_451_COOLDOWN_MS = 60 * 1000;
// Server switches allowed per host before a repeated 451 gives up.
const SERVER_SWITCHES_PER_HOST = 2;
const SERVER_SWITCH_WINDOW_MS = 10 * 60 * 1000;
const serverSwitches = new Map();
// Hosts that answered 451 and whose external-exit registration was refused.
const geoBlocked451 = new Map();
const GEO_451_TTL_MS = 10 * 60 * 1000;
const GEO_451_MAX = 64;

function normalizeHost(host) {
  return String(host || "").toLowerCase().replace(/\.+$/, "");
}

// Build identity sent with ext_ping: the content hash build-app.sh writes into build.json, so the
// app flags a browser still running an older extension build but not app-only updates. Without
// build.json (an extension loaded straight from the repo), the manifest version stands in.
let extensionBuild;
let extensionBuildLoaded = false;
const extensionBuildReady = (async () => {
  try {
    const url = globalThis.chrome?.runtime?.getURL?.("build.json");
    if (!url) return;
    const resp = await fetch(url);
    if (!resp.ok) return;
    const body = await resp.json();
    if (typeof body?.content_hash === "string" && body.content_hash.length > 0) {
      extensionBuild = body.content_hash;
    }
  } catch {
    // No build.json: fall back to the manifest version.
  }
})().finally(() => {
  extensionBuildLoaded = true;
});

function extensionVersion() {
  if (extensionBuild) return extensionBuild;
  try {
    const v = globalThis.chrome?.runtime?.getManifest?.()?.version;
    return typeof v === "string" && v.length > 0 ? v : undefined;
  } catch {
    return undefined;
  }
}

// Sends right away once build.json has been read (every ping after start-up), so callers that
// expect the request in flight on return keep working; only the first ping waits for it.
function sendExtPing() {
  const send = () => {
    const version = extensionVersion();
    return sendNmRequest(version ? { cmd: "ext_ping", ext_version: version } : { cmd: "ext_ping" });
  };
  return extensionBuildLoaded ? send() : extensionBuildReady.then(send);
}

// An app update rewrites the extension folder, but the browser keeps running the build it loaded.
// Unpacked extensions read their files from disk, so build.json there shows the new build: reload
// into it. Each new build is tried at most once per SELF_RELOAD_WINDOW_MS, so a browser that keeps
// serving the old files falls back to the app's "reload needed" notice instead of looping.
const SELF_RELOAD_WINDOW_MS = 10 * 60 * 1000;
let buildCheckInFlight = null;

async function buildOnDisk() {
  const url = globalThis.chrome?.runtime?.getURL?.("build.json");
  if (!url) return undefined;
  const resp = await fetch(url, { cache: "no-store" });
  if (!resp.ok) return undefined;
  const body = await resp.json();
  return typeof body?.content_hash === "string" && body.content_hash.length > 0 ? body.content_hash : undefined;
}

function reloadIfNewBuild() {
  if (buildCheckInFlight) return buildCheckInFlight;
  buildCheckInFlight = (async () => {
    await extensionBuildReady;
    if (!extensionBuild || typeof globalThis.chrome?.runtime?.reload !== "function") return false;
    let onDisk;
    try {
      onDisk = await buildOnDisk();
    } catch {
      return false;
    }
    if (!onDisk || onDisk === extensionBuild) return false;
    const store = getStorageArea();
    if (!store) return false;
    const last = await new Promise((resolve) => store.get(["selfReload"], (res) => resolve(res?.selfReload)));
    if (last?.to === onDisk && Date.now() - last.at < SELF_RELOAD_WINDOW_MS) return false;
    // Written before reloading: the guard has to survive the reload it guards.
    await store.set({ selfReload: { to: onDisk, at: Date.now() } });
    chrome.runtime.reload();
    return true;
  })().finally(() => {
    buildCheckInFlight = null;
  });
  return buildCheckInFlight;
}

function markGeoBlocked(host) {
  const h = normalizeHost(host);
  if (!h) return;
  geoBlocked451.delete(h);
  geoBlocked451.set(h, Date.now());
  while (geoBlocked451.size > GEO_451_MAX) {
    geoBlocked451.delete(geoBlocked451.keys().next().value);
  }
}

function isGeoBlocked(host) {
  const h = normalizeHost(host);
  const at = geoBlocked451.get(h);
  if (!at) return false;
  if (Date.now() - at < GEO_451_TTL_MS) return true;
  geoBlocked451.delete(h);
  return false;
}

async function sha256Hex(text) {
  const bytes = new TextEncoder().encode(text);
  const digest = await globalThis.crypto.subtle.digest("SHA-256", bytes);
  return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
}

function randomChallenge() {
  const buf = new Uint8Array(16);
  globalThis.crypto.getRandomValues(buf);
  return Array.from(buf, (b) => b.toString(16).padStart(2, "0")).join("");
}

function getStorageArea() {
  return globalThis.chrome?.storage?.local || null;
}

function getSessionArea() {
  return globalThis.chrome?.storage?.session || null;
}

let sessionHydrated = null;
let sessionReady = false;
function restoreSessionState() {
  if (sessionReady) return null;
  if (sessionHydrated) return sessionHydrated;
  const store = getSessionArea();
  if (!store) {
    sessionReady = true;
    return null;
  }
  let syncDone = false;
  sessionHydrated = new Promise((resolve) => {
    store.get(["lastBootId", "knownStatusToken", "lastStatusPort"], (res) => {
      void chrome.runtime.lastError;
      if (!lastBootId && typeof res?.lastBootId === "string" && res.lastBootId) {
        lastBootId = res.lastBootId;
      }
      if (!knownStatusToken && typeof res?.knownStatusToken === "string" && res.knownStatusToken) {
        knownStatusToken = res.knownStatusToken;
      }
      if (typeof res?.lastStatusPort === "number" && res.lastStatusPort > 0) {
        lastStatusPort = res.lastStatusPort;
      }
      sessionReady = true;
      syncDone = true;
      resolve();
    });
  });
  return syncDone ? null : sessionHydrated;
}

function persistSessionState() {
  getSessionArea()?.set({
    lastBootId,
    knownStatusToken,
    lastStatusPort,
  });
}

function loadSavedUserProxy() {
  if (savedUserProxy !== undefined) return Promise.resolve(savedUserProxy);
  const store = getStorageArea();
  if (!store) {
    savedUserProxy = null;
    return Promise.resolve(null);
  }
  return new Promise((resolve) => {
    store.get(["savedUserProxy"], (res) => {
      void chrome.runtime.lastError;
      savedUserProxy = res && res.savedUserProxy ? res.savedUserProxy : null;
      resolve(savedUserProxy);
    });
  });
}

function updateActionBadge() {
  const action = globalThis.chrome?.action;
  if (!action || typeof action.setBadgeText !== "function") return;
  try {
    if (proxyConflict) {
      action.setBadgeText({ text: "!" });
      action.setBadgeBackgroundColor?.({ color: "#d97706" });
    } else if (appliedPac) {
      action.setBadgeText({ text: "ON" });
      action.setBadgeBackgroundColor?.({ color: "#007a51" });
    } else {
      action.setBadgeText({ text: "" });
    }
  } catch {}
}

// Tab-specific block badge; the global badge (updateActionBadge) stays untouched.
const TAB_BLOCK_TITLE_KEYS = {
  ip_block: "badgeTitleIpBlock",
  geo451: "badgeTitleGeo451",
};

function tabBlockTitle(kind) {
  const key = TAB_BLOCK_TITLE_KEYS[kind];
  if (!key) return "";
  return globalThis.chrome?.i18n?.getMessage?.(key) || key;
}

function allTabBlockTitles() {
  return Object.keys(TAB_BLOCK_TITLE_KEYS).map(tabBlockTitle).filter(Boolean);
}

// Chromium resets a tab's badge text when its page commits, and the error (or 451) page
// commits after the webRequest event that marked it: apply the mark again once it has loaded.
const pendingTabMarks = new Map();

// chrome.action setters return promises in MV3; one for a tab closed in the meantime rejects
// ("No tab with id"), which try/catch does not see.
function quietly(result) {
  if (result && typeof result.catch === "function") result.catch(() => {});
}

function applyTabMark(tabId, kind) {
  try {
    const action = globalThis.chrome?.action;
    if (!action || typeof action.setBadgeText !== "function") return;
    quietly(action.setBadgeText({ tabId, text: "!" }));
    quietly(action.setBadgeBackgroundColor?.({ tabId, color: "#d97706" }));
    quietly(action.setTitle?.({ tabId, title: tabBlockTitle(kind) }));
  } catch {}
}

function markTabBlocked(tabId, kind) {
  if (!(tabId >= 0) || !TAB_BLOCK_TITLE_KEYS[kind]) return;
  pendingTabMarks.set(tabId, kind);
  applyTabMark(tabId, kind);
}

chrome.tabs.onUpdated?.addListener((tabId, changeInfo) => {
  if (changeInfo.status !== "complete") return;
  const kind = pendingTabMarks.get(tabId);
  if (!kind) return;
  pendingTabMarks.delete(tabId);
  applyTabMark(tabId, kind);
});

// Run on every main-frame navigation. The mark is recognized by its title (text may already
// have been reset by the browser), so this also works after a service-worker restart.
async function clearTabBlocked(tabId) {
  try {
    if (!(tabId >= 0)) return;
    pendingTabMarks.delete(tabId);
    const action = globalThis.chrome?.action;
    if (!action || typeof action.getTitle !== "function") return;
    const title = await action.getTitle({ tabId });
    if (!allTabBlockTitles().includes(title)) return;
    // Null removes the tab-specific text so the global badge applies again.
    quietly(action.setBadgeText({ tabId, text: null }));
    // Title and color cannot be removed per tab (null throws), only replaced: follow the
    // global ones.
    const [globalTitle, color] = await Promise.all([
      action.getTitle({}),
      action.getBadgeBackgroundColor({}),
    ]);
    quietly(action.setTitle({ tabId, title: globalTitle }));
    quietly(action.setBadgeBackgroundColor?.({ tabId, color }));
  } catch {}
}

function backupUserProxyIfNeeded() {
  if (appliedPac) return Promise.resolve();
  if (typeof chrome.proxy?.settings?.get !== "function") return Promise.resolve();
  return new Promise((resolve) => {
    chrome.proxy.settings.get({ incognito: false }, (details) => {
      void chrome.runtime.lastError;
      const val = details?.value;
      if (
        details &&
        (details.levelOfControl === "controlled_by_other_extensions" ||
          details.levelOfControl === "not_controllable")
      ) {
        proxyConflict = true;
      } else if (details) {
        proxyConflict = false;
      }
      if (
        details &&
        details.levelOfControl !== "controlled_by_this_extension" &&
        val &&
        val.mode &&
        val.mode !== "system" &&
        val.mode !== "direct"
      ) {
        savedUserProxy = val;
        getStorageArea()?.set({ savedUserProxy: val });
      }
      resolve();
    });
  });
}

async function clearProxy() {
  const prev = await loadSavedUserProxy();
  if (prev) {
    return new Promise((resolve) => {
      chrome.proxy.settings.set({ value: prev, scope: "regular" }, () => {
        const ok = !chrome.runtime.lastError;
        if (ok) {
          savedUserProxy = null;
          getStorageArea()?.remove("savedUserProxy");
        }
        resolve(ok);
      });
    });
  }
  return new Promise((resolve) => {
    chrome.proxy.settings.clear({ scope: "regular" }, () => resolve(!chrome.runtime.lastError));
  });
}

function setPac(data) {
  return new Promise((resolve) => {
    chrome.proxy.settings.set(
      { value: { mode: "pac_script", pacScript: { data } }, scope: "regular" },
      () => resolve(!chrome.runtime.lastError)
    );
  });
}

function endsWithDomain(host, suffix) {
  if (!suffix) return false;
  const h = host.toLowerCase();
  let s = suffix.toLowerCase();
  if (s.startsWith(".")) s = s.slice(1);
  return h === s || (h.length > s.length && h.endsWith("." + s));
}

function isLocalOrExcluded(host) {
  const h = (host || "").toLowerCase();
  if (!h || !h.includes(".")) return true;
  if (PRIVATE_OR_TAILNET_RE.test(h) || h.startsWith("[")) return true;
  if (endsWithDomain(h, "local") || endsWithDomain(h, "localhost") || endsWithDomain(h, "ts.net")) return true;
  return lastBypassSuffixes.some((s) => endsWithDomain(h, s));
}

function buildPacScript(proxyPort, statusPort, bypassSuffixes) {
  const suffixesJson = JSON.stringify(Array.isArray(bypassSuffixes) ? bypassSuffixes : []);
  return `
var BYPASS_SUFFIXES = ${suffixesJson};
var PRIVATE_OR_TAILNET_RE = /^(0\\.|127\\.|10\\.|192\\.168\\.|169\\.254\\.|172\\.(1[6-9]|2[0-9]|3[0-1])\\.|100\\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\\.)/;
var IPV6_LOCAL_RE = /^\\[(::1|fd7a:115c:a1e0:|fe80:|fc|fd)/i;

function endsWithDomain(host, suffix) {
  if (!suffix) return false;
  var s = suffix.toLowerCase();
  if (s.charAt(0) === ".") s = s.slice(1);
  return host === s || (host.length > s.length && host.slice(host.length - s.length - 1) === "." + s);
}

function FindProxyForURL(url, host) {
  if (url.substring(0, 7) !== "http://" && url.substring(0, 8) !== "https://") {
    return "DIRECT";
  }
  var h = (host || "").toLowerCase();
  if (h === "127.0.0.1" && url.indexOf("127.0.0.1:${statusPort}/") !== -1) {
    return "DIRECT";
  }
  if (isPlainHostName(h) || endsWithDomain(h, "localhost") || endsWithDomain(h, "local") || endsWithDomain(h, "ts.net")) {
    return "DIRECT";
  }
  if (PRIVATE_OR_TAILNET_RE.test(h) || IPV6_LOCAL_RE.test(h)) {
    return "DIRECT";
  }
  for (var i = 0; i < BYPASS_SUFFIXES.length; i++) {
    if (endsWithDomain(h, BYPASS_SUFFIXES[i])) {
      return "DIRECT";
    }
  }
  return "PROXY 127.0.0.1:${proxyPort}; DIRECT";
}
`.trim();
}

function ensureNmPort() {
  if (nmPort) return nmPort;
  try {
    const port = chrome.runtime.connectNative(NM_HOST_NAME);
    port.onMessage.addListener((msg) => {
      if (nmPort !== port) return;
      if (msg?.event === "state" || msg?.event === "offline") {
        const wasUnavailable = !nativeState;
        nativeRevision++;
        if (msg.event === "state") nmReconnectAttempt = 0;
        if (msg.event === "state" && typeof msg.status_token === "string" && msg.status_token.length > 0) {
          knownStatusToken = msg.status_token;
          persistSessionState();
        }
        nativeState = msg.event === "offline" ? null : msg;
        daemonReachable = msg.event === "state";
        applyState(nativeState, lastStatusPort);
        if (wasUnavailable && nativeState) {
          sendExtPing();
          // The native host restarts with every app update: the first moment a new build can be on disk.
          void reloadIfNewBuild();
        }
        return;
      }
      if (msg && msg.id != null) {
        const waiter = nmWaiters.get(msg.id);
        if (waiter) {
          nmWaiters.delete(msg.id);
          waiter.resolve(msg);
        }
        return;
      }
      const firstKey = nmWaiters.keys().next().value;
      if (firstKey !== undefined) {
        const waiter = nmWaiters.get(firstKey);
        nmWaiters.delete(firstKey);
        waiter.resolve(msg);
      }
    });
    port.onDisconnect.addListener(() => {
      void chrome.runtime.lastError;
      if (nmPort !== port) return;
      nmPort = null;
      nativeRevision++;
      nativeState = undefined;
      for (const w of nmWaiters.values()) {
        w.resolve({ ok: false, error: "nm disconnected" });
      }
      nmWaiters.clear();
      // Probe again without starting another native session or using a pre-disconnect response.
      lastDisconnectSync = syncHttpStatus(nativeRevision);
      if (!nmReconnectTimer) {
        const delay = NM_RECONNECT_DELAYS_MS[Math.min(nmReconnectAttempt, NM_RECONNECT_DELAYS_MS.length - 1)];
        nmReconnectAttempt++;
        nmReconnectTimer = setTimeout(() => {
          nmReconnectTimer = null;
          ensureNmPort();
        }, delay);
      }
    });
    nmPort = port;
    return port;
  } catch {
    return null;
  }
}

function sendNmRequest(payload, timeoutMs = NM_TIMEOUT_MS) {
  return new Promise((resolve) => {
    const port = ensureNmPort();
    if (!port) {
      resolve({ ok: false, error: "nm unavailable" });
      return;
    }
    const id = nextNmReqId++;
    const timer = setTimeout(() => {
      nmWaiters.delete(id);
      resolve({ ok: false, error: "nm timeout" });
    }, timeoutMs);

    function wrappedResolve(msg) {
      clearTimeout(timer);
      resolve(msg);
    }

    nmWaiters.set(id, { resolve: wrappedResolve });
    try {
      port.postMessage({ ...payload, id });
    } catch {
      nmWaiters.delete(id);
      clearTimeout(timer);
      resolve({ ok: false, error: "nm post failed" });
    }
  });
}

async function fetchStatus() {
  const hydrate = restoreSessionState();
  if (hydrate) await hydrate;
  if (!knownStatusToken || !globalThis.crypto?.subtle) {
    return null;
  }
  // Two passes: the daemon sheds connections beyond its limit, and one dropped request
  // should not cost the PAC for a whole sync interval.
  for (const port of [...STATUS_PORTS, ...STATUS_PORTS]) {
    try {
      const challenge = randomChallenge();
      const resp = await fetch(`http://127.0.0.1:${port}/status`, {
        cache: "no-store",
        signal: AbortSignal.timeout(1500),
        headers: { "X-Saetgil-Challenge": challenge },
      });
      if (!resp.ok) continue;
      const body = await resp.json();
      if (typeof body.enabled !== "boolean" || typeof body.proxy_port !== "number") {
        continue;
      }
      const expected = await sha256Hex(`${knownStatusToken}:${challenge}`);
      if (body.auth_proof !== expected) {
        continue;
      }
      return { statusPort: port, body };
    } catch {
      // Try next fallback status port
    }
  }
  return null;
}

function applyState(body, statusPort) {
  stateApplyChain = stateApplyChain.catch(() => {}).then(async () => {
    if (body && typeof body.enabled === "boolean") {
      daemonReachable = true;
    } else if (!body) {
      daemonReachable = false;
    }
    if (body?.enabled && Number.isInteger(body.proxy_port) && body.proxy_port > 0 && body.proxy_port <= 65535) {
      const incomingBootId = typeof body.boot_id === "string" && body.boot_id.length > 0 ? body.boot_id : null;
      if (
        incomingBootId &&
        lastBootId &&
        incomingBootId === lastBootId &&
        typeof body.generation === "number" &&
        body.generation < lastGeneration
      ) {
        updateActionBadge();
        return {
          enabled: true,
          proxy_port: body.proxy_port,
          generation: lastGeneration,
          boot_id: lastBootId,
        };
      }
      const suffixes = Array.isArray(body.bypass_suffixes) ? body.bypass_suffixes : [];
      const data = buildPacScript(body.proxy_port, statusPort, suffixes);
      const unchanged =
        appliedPac === data &&
        lastGeneration === body.generation &&
        (!incomingBootId || lastBootId === incomingBootId);
      if (!unchanged && !appliedPac) {
        await backupUserProxyIfNeeded();
      }
      if (unchanged || await setPac(data)) {
        appliedPac = data;
        proxyConflict = false;
        lastGeneration = body.generation;
        if (incomingBootId && lastBootId !== incomingBootId) {
          lastBootId = incomingBootId;
          persistSessionState();
        }
        lastBypassSuffixes = suffixes;
        updateActionBadge();
        return body;
      }
    }
    if (appliedPac !== null) {
      appliedPac = await clearProxy() ? null : undefined;
    }
    lastBypassSuffixes = [];
    updateActionBadge();
    return { enabled: false, proxy_port: 0 };
  });
  return stateApplyChain;
}

async function syncHttpStatus(revision) {
  const res = await fetchStatus();
  // An in-flight HTTP response cannot override a newer native event.
  if (revision !== nativeRevision) return stateApplyChain;
  if (!res) {
    daemonReachable = false;
    return applyState(null, lastStatusPort);
  }
  daemonReachable = true;
  lastStatusPort = res.statusPort;
  persistSessionState();
  return applyState(res.body, res.statusPort);
}

async function syncStatusImpl() {
  const hydrate = restoreSessionState();
  if (hydrate) await hydrate;
  const revision = nativeRevision;
  void reloadIfNewBuild();
  const ping = sendExtPing();
  if (nativeState === null) {
    daemonReachable = false;
    return applyState(null, lastStatusPort);
  }
  if (nativeState) {
    const reply = await ping;
    if (revision !== nativeRevision) return stateApplyChain;
    if (reply?.ok) {
      daemonReachable = true;
      return applyState(nativeState, lastStatusPort);
    }
    nativeState = undefined;
  }
  return syncHttpStatus(revision);
}

function syncStatus() {
  if (!syncInFlight) {
    syncInFlight = syncStatusImpl().finally(() => {
      syncInFlight = null;
      statusChecked = true;
    });
  }
  return syncInFlight;
}

function clearTabRetriedKeys(tabId) {
  const prefix = `${tabId}|`;
  const removedHosts = new Set();
  for (const k of retriedKeys) {
    if (k.startsWith(prefix)) {
      retriedKeys.delete(k);
      try {
        removedHosts.add(new URL(k.slice(prefix.length)).hostname);
      } catch {}
    }
  }
  return removedHosts;
}

function isHostInCooling(host) {
  const h = normalizeHost(host);
  const until = failed451Cooldown.get(h);
  if (!until) return false;
  if (Date.now() < until) return true;
  failed451Cooldown.delete(h);
  return false;
}

const REQUEST_FILTER = {
  urls: ["http://*/*", "https://*/*"],
  types: ["main_frame", "sub_frame", "xmlhttprequest"],
};

// A new main-frame navigation starts clean; only failures after it re-mark the tab.
if (chrome.webRequest?.onBeforeRequest?.addListener) {
  chrome.webRequest.onBeforeRequest.addListener(
    (details) => {
      if (details.type !== "main_frame") return;
      clearTabBlocked(details.tabId);
    },
    { ...REQUEST_FILTER, types: ["main_frame"] }
  );
}

chrome.webRequest.onHeadersReceived.addListener(
  (details) => {
    if (
      !appliedPac ||
      details.tabId < 0 ||
      !["main_frame", "sub_frame", "xmlhttprequest"].includes(details.type) ||
      details.method !== "GET"
    ) {
      return;
    }
    if (details.statusCode !== 451 && details.statusCode !== 403) return;
    try {
      const u = new URL(details.url);
      if (u.protocol !== "http:" && u.protocol !== "https:") return;
      const isGeoApi = GEO_API_HOSTS.has(normalizeHost(u.hostname));
      if (details.statusCode === 403 && !isGeoApi) return;
      if (isLocalOrExcluded(u.hostname)) return;
      if (isHostInCooling(u.hostname)) return;
      pending451.set(details.requestId, {
        tabId: details.tabId,
        type: details.type,
        url: details.url,
        host: normalizeHost(u.hostname),
        page: isGeoApi && details.initiator ? new URL(details.initiator).hostname : undefined,
      });
    } catch {}
  },
  REQUEST_FILTER
);

// Players that answer 403 to other countries: the block belongs to the page that embeds them.
const GEO_API_HOSTS = new Set(["playback.api.streaks.jp"]);

// Takes one of the host's server switches, if it has one left in the window.
function takeServerSwitch(host) {
  const h = normalizeHost(host);
  const now = Date.now();
  const recent = (serverSwitches.get(h) || []).filter((at) => now - at < SERVER_SWITCH_WINDOW_MS);
  const allowed = recent.length < SERVER_SWITCHES_PER_HOST;
  if (allowed) recent.push(now);
  serverSwitches.set(h, recent);
  return allowed;
}

// Finding a VPN Gate server can outlast the daemon's own wait, and says nothing about the site.
// While the daemon reports it is still looking, asks again until a server is up; true once
// `entry.host` is registered with it and the tab is still on the refused page.
const SERVER_WAIT_STEP_MS = 5000;
const SERVER_WAIT_STEPS = 12;

async function serverCameUp(entry) {
  for (let step = 0; step <= SERVER_WAIT_STEPS; step++) {
    const ack = await sendNmRequest({ cmd: "register_451", host: entry.host });
    if (ack?.ok) {
      // Up from the start: no server was being looked for, so the refusal stands.
      if (step === 0) return false;
      const tab = await chrome.tabs.get(entry.tabId).catch(() => null);
      return tab?.url === entry.url;
    }
    if (ack?.error !== "exit unavailable") return false;
    await new Promise((resolve) => setTimeout(resolve, SERVER_WAIT_STEP_MS));
  }
  return false;
}

// Routes a geo-blocked host through the exit and lets `resume` load the page again. A block
// after that first asks the daemon for another VPN Gate server (twice per host at most), then
// gives up (cooldown + unregister), so a site that also blocks the server's country cannot
// loop. `entry.page` is set when the block was read from the page: the host the user sees, which
// is the one to flag. A refusal then sets no cooldown, as those pages ask once per load and should
// work as soon as the server is turned on.
async function retryViaExit(entry, resume) {
  const key = `${entry.tabId}|${entry.url}`;
  if (retriedKeys.has(key)) {
    if (takeServerSwitch(entry.host)) {
      const reply = await sendNmRequest(
        { cmd: "exit_blocked", host: entry.host },
        EXIT_BLOCKED_TIMEOUT_MS
      );
      if (reply && reply.ok && reply.rotated) {
        if (entry.type === "main_frame") resume();
        return;
      }
      if (entry.page && entry.type === "main_frame" && (await serverCameUp(entry))) {
        resume();
        return;
      }
    }
    retriedKeys.delete(key);
    failed451Cooldown.set(normalizeHost(entry.host), Date.now() + FAIL_451_COOLDOWN_MS);
    await sendNmRequest({ cmd: "unregister_451", host: entry.host });
    return;
  }

  retriedKeys.add(key);
  const ack = await sendNmRequest({
    cmd: "register_451",
    host: entry.host,
  });
  if (ack && ack.ok) {
    if (entry.type === "main_frame") resume();
  } else {
    retriedKeys.delete(key);
    // Only a refused external exit means this site is geo-blocking without a route.
    if (ack && (ack.error === "no external proxy" || ack.error === "exit unavailable")) {
      const cooldownMs =
        ack.error === "exit unavailable"
          ? EXIT_UNAVAILABLE_451_COOLDOWN_MS
          : FAIL_451_COOLDOWN_MS;
      if (!entry.page) failed451Cooldown.set(normalizeHost(entry.host), Date.now() + cooldownMs);
      markGeoBlocked(entry.page || entry.host);
      if (entry.type === "main_frame" || entry.page) markTabBlocked(entry.tabId, "geo451");
      if (
        entry.page &&
        entry.type === "main_frame" &&
        ack.error === "exit unavailable" &&
        (await serverCameUp(entry))
      ) {
        retriedKeys.add(key);
        resume();
      }
    }
  }
}

// Paths sites redirect to when they refuse a country ("/unavailable", "/geo-blocked", ...).
const GEO_BLOCK_PATH =
  /(^|[/_-])(unavailable|not[-_]?available|geo[-_]?(block(ed)?|restrict(ed|ion)?)|(region|country)[-_]?(block(ed)?|restrict(ed|ion)?|unavailable))([/_.?#-]|$)/i;

function siteOf(host) {
  return normalizeHost(host).replace(/^www\./, "");
}

function isSameSite(a, b) {
  const x = siteOf(a);
  const y = siteOf(b);
  return x === y || x.endsWith(`.${y}`) || y.endsWith(`.${x}`);
}

// A main-frame redirect within the same site to a "not available in your region" page.
function isGeoBlockRedirect(fromUrl, toUrl) {
  try {
    const from = new URL(fromUrl);
    const to = new URL(toUrl);
    if (!["http:", "https:"].includes(from.protocol) || !["http:", "https:"].includes(to.protocol)) return false;
    if (!isSameSite(from.hostname, to.hostname)) return false;
    return GEO_BLOCK_PATH.test(to.pathname) && !GEO_BLOCK_PATH.test(from.pathname);
  } catch {
    return false;
  }
}

// Requests whose redirect was handled here: their landing page must not clear the retry mark,
// or a site that also blocks the server's country would bounce forever.
const geoRedirectRequests = new Set();

if (chrome.webRequest?.onBeforeRedirect?.addListener) {
  chrome.webRequest.onBeforeRedirect.addListener(
    (details) => {
      if (
        !appliedPac ||
        details.tabId < 0 ||
        details.type !== "main_frame" ||
        details.method !== "GET" ||
        !isGeoBlockRedirect(details.url, details.redirectUrl)
      ) {
        return;
      }
      const host = normalizeHost(new URL(details.url).hostname);
      if (isLocalOrExcluded(host) || isHostInCooling(host)) return;
      geoRedirectRequests.add(details.requestId);
      retryViaExit(
        { tabId: details.tabId, type: details.type, url: details.url, host },
        () => chrome.tabs.update(details.tabId, { url: details.url }).catch(() => {})
      );
    },
    { ...REQUEST_FILTER, types: ["main_frame"] }
  );
}

// What pages say when they refuse a country. Only read when the page itself was refused (403, or
// 412 as LINE Manga answers): an article, or a shop's "not found" page, may use the same words.
const GEO_BLOCK_STATUSES = new Set([403, 412]);
const GEO_BLOCK_TEXT = new RegExp(
  [
    "(not |un)available in your (country|region|location|area)",
    "block access from your country",
    "(country|region) your IP address",
    "(within|outside( of)?) Japan\\b",
    "only [^.]{0,40}(from|in) Japan\\b",
    "日本国内(から|で)?のみ",
    "日本国内からのアクセス",
    "日本でのみ",
    "(海外|国外)から",
  ].join("|"),
  "i"
);
// CloudFront's generic refusal does not name the reason; on a Japanese site it is the country.
const CLOUDFRONT_REFUSAL = /Request blocked\.\s+We can't connect to the server/;

async function isGeoBlockPage(details) {
  const { statusCode, tabId } = details;
  if (!GEO_BLOCK_STATUSES.has(statusCode) || details.method !== "GET" || !appliedPac) return false;
  try {
    const host = new URL(details.url).hostname;
    if (isLocalOrExcluded(host) || isHostInCooling(host)) return false;
    const [frame] = await chrome.scripting.executeScript({
      target: { tabId },
      func: () => ({
        host: location.hostname,
        text: `${document.title}\n${(document.body?.innerText || "").slice(0, 4000)}`,
      }),
    });
    const page = frame?.result;
    // The tab may have moved on while the script waited for the page.
    if (!page || page.host !== host) return false;
    return GEO_BLOCK_TEXT.test(page.text) || (host.endsWith(".jp") && CLOUDFRONT_REFUSAL.test(page.text));
  } catch {
    return false;
  }
}

// radiko answers 200 and then sends itself to "#!/out" once its area API says "abroad". The daemon
// already routes that API through the server, but a tab that is on the page stays there, so start
// it over from the front page.
const RADIKO_OUT = /^https:\/\/radiko\.jp\/(\?[^#]*)?#!\/out\b/;
// Tabs being taken off that page. The front page loading must not clear the retry mark, or a
// server that radiko also refuses would bounce forever.
const leavingRadikoOut = new Set();

// The area radiko gave this page load: "JP13", "OUT", or nothing when the check itself failed.
async function radikoArea(tabId) {
  try {
    const [frame] = await chrome.scripting.executeScript({
      target: { tabId },
      world: "MAIN",
      func: () => window.areaId,
    });
    return String(frame?.result || "");
  } catch {
    return "";
  }
}

chrome.tabs.onUpdated?.addListener(async (tabId, _changeInfo, tab) => {
  if (!appliedPac || tab?.status !== "complete" || !RADIKO_OUT.test(tab.url || "")) return;
  const host = "api.radiko.jp";
  if (leavingRadikoOut.has(tabId) || isLocalOrExcluded(host)) return;
  leavingRadikoOut.add(tabId);
  let left = false;
  const leave = () => {
    left = true;
    chrome.tabs.update(tabId, { url: "https://radiko.jp/" }).catch(() => {});
  };
  // Opened straight at "#!/out" (a bookmark, a reload) with a Japanese area: radiko only sends
  // refused visitors there, so leaving cannot bounce, and no cooldown applies.
  if ((await radikoArea(tabId)).startsWith("JP")) {
    leave();
  } else if (!isHostInCooling(host)) {
    await retryViaExit({ tabId, type: "main_frame", url: tab.url, host, page: "radiko.jp" }, leave);
  }
  if (!left) leavingRadikoOut.delete(tabId);
});

chrome.webRequest.onCompleted.addListener(
  async (details) => {
    if (
      details.tabId < 0 ||
      !["main_frame", "sub_frame", "xmlhttprequest"].includes(details.type)
    ) {
      return;
    }
    const entry = pending451.get(details.requestId);
    pending451.delete(details.requestId);
    if (geoRedirectRequests.delete(details.requestId)) return;

    if (!entry) {
      if (details.type === "main_frame" && details.statusCode !== 451) {
        if (leavingRadikoOut.delete(details.tabId)) return;
        if (await isGeoBlockPage(details)) {
          const host = normalizeHost(new URL(details.url).hostname);
          await retryViaExit({ tabId: details.tabId, type: "main_frame", url: details.url, host, page: host }, () =>
            chrome.tabs.reload(details.tabId, { bypassCache: true }).catch(() => {})
          );
          return;
        }
        clearTabRetriedKeys(details.tabId);
        if (geoBlocked451.size > 0) {
          try {
            geoBlocked451.delete(normalizeHost(new URL(details.url).hostname));
          } catch {}
        }
      }
      return;
    }

    await retryViaExit(entry, () =>
      chrome.tabs.reload(entry.tabId, { bypassCache: true }).catch(() => {})
    );
  },
  REQUEST_FILTER
);

chrome.webRequest.onErrorOccurred.addListener(
  async (details) => {
    if (!["main_frame", "sub_frame", "xmlhttprequest"].includes(details.type)) return;
    const entry = pending451.get(details.requestId);
    pending451.delete(details.requestId);
    geoRedirectRequests.delete(details.requestId);
    const key = `${details.tabId}|${details.url}`;
    if (entry || retriedKeys.has(key)) {
      retriedKeys.delete(key);
      try {
        const u = new URL(details.url);
        await sendNmRequest({ cmd: "unregister_451", host: u.hostname });
      } catch {}
    }
    // A main-frame failure may be the proxy exit refusing the host outright.
    if (details.type === "main_frame") leavingRadikoOut.delete(details.tabId);
    if (details.type === "main_frame" && details.tabId >= 0 && appliedPac) {
      try {
        const host = normalizeHost(new URL(details.url).hostname);
        const resp = await sendNmRequest({ cmd: "host_failure", host });
        if (resp && resp.failure && resp.failure.reason === "ip_block") {
          markTabBlocked(details.tabId, "ip_block");
        }
      } catch {}
    }
  },
  REQUEST_FILTER
);

chrome.tabs.onRemoved.addListener((tabId) => {
  pendingTabMarks.delete(tabId);
  leavingRadikoOut.delete(tabId);
  const removedHosts = clearTabRetriedKeys(tabId);
  for (const host of removedHosts) {
    let stillActiveElsewhere = false;
    for (const k of retriedKeys) {
      const idx = k.indexOf("|");
      if (idx < 0) continue;
      try {
        if (new URL(k.slice(idx + 1)).hostname === host) {
          stillActiveElsewhere = true;
          break;
        }
      } catch {}
    }
    if (!stillActiveElsewhere) {
      sendNmRequest({ cmd: "unregister_451", host });
    }
  }
});

if (chrome.proxy?.onProxyError?.addListener) {
  chrome.proxy.onProxyError.addListener((details) => {
    // undefined (worker just restarted) may still hold a PAC: only a confirmed clear skips.
    if (appliedPac === null || !details?.fatal) return;
    if (proxyErrorDebounce) return;
    proxyErrorDebounce = setTimeout(() => {
      proxyErrorDebounce = null;
      syncStatus();
    }, 2000);
  });
}

if (chrome.proxy?.settings?.onChange?.addListener) {
  chrome.proxy.settings.onChange.addListener((details) => {
    if (
      details?.levelOfControl === "controlled_by_other_extensions" ||
      details?.levelOfControl === "not_controllable"
    ) {
      appliedPac = null;
      lastGeneration = 0;
      proxyConflict = true;
      updateActionBadge();
    } else if (details?.levelOfControl === "controlled_by_this_extension") {
      proxyConflict = false;
      updateActionBadge();
    }
  });
}

function ensureAlarm() {
  chrome.alarms.create("saetgil-sync", { delayInMinutes: 0.5, periodInMinutes: 0.5 });
}

chrome.runtime.onInstalled.addListener(() => {
  ensureAlarm();
  ensureNmPort();
  syncStatus();
});

chrome.runtime.onStartup.addListener(() => {
  ensureAlarm();
  ensureNmPort();
  syncStatus();
});

chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === "saetgil-sync") {
    syncStatus();
  }
});

chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  if (msg && msg.type === "saetgil_sync") {
    syncStatus().then(sendResponse, () => sendResponse(undefined));
    return true;
  }
  if (msg && msg.type === "saetgil_status") {
    const status = () => ({
      active: Boolean(appliedPac),
      statusPort: lastStatusPort,
      generation: lastGeneration,
      bootId: lastBootId,
      nmConnected: Boolean(nmPort),
      bypassCount: lastBypassSuffixes.length,
      proxyConflict,
      daemonReachable,
    });
    if (!statusChecked) {
      syncStatus().catch(() => {}).then(() => sendResponse(status()));
      return true;
    }
    sendResponse(status());
    return false;
  }
  if (msg && msg.type === "saetgil_open_app") {
    const target = msg.target;
    if (target !== "main" && target !== "settings" && target !== "connection") {
      sendResponse({ ok: false });
      return false;
    }
    // The native host runs `open saetgil://<target>`; it never reaches the daemon.
    sendNmRequest({ cmd: "open_app", target })
      .then((resp) => sendResponse({ ok: Boolean(resp && resp.ok) }))
      .catch(() => sendResponse({ ok: false }));
    return true;
  }
  if (msg && msg.type === "saetgil_site_status") {
    const host = normalizeHost(msg.host);
    const reply = (failure) => ({
      geo451: Boolean(host) && isGeoBlocked(host),
      ipBlock: Boolean(failure && failure.reason === "ip_block"),
    });
    if (!host) {
      sendResponse(reply(null));
      return false;
    }
    // Never reject the popup: any native error or timeout means "no known failure".
    sendNmRequest({ cmd: "host_failure", host })
      .then((resp) => sendResponse(reply(resp && resp.failure)))
      .catch(() => sendResponse(reply(null)));
    return true;
  }
});

ensureAlarm();
ensureNmPort();
syncStatus();
