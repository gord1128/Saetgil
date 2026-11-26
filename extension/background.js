const STATUS_PORTS = [43127, 43128, 43129];
const NM_HOST_NAME = "dev.hyeonm9.freedns";
const PRIVATE_OR_TAILNET_RE = /^(127\.|10\.|192\.168\.|169\.254\.|172\.(1[6-9]|2[0-9]|3[0-1])\.|100\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\.)/;

let lastGeneration = 0;
// undefined = unknown (including after a service-worker restart), null = cleared.
let appliedPac;
let lastStatusPort = 43127;
let lastBypassSuffixes = [];
let syncInFlight = null;
let stateApplyChain = Promise.resolve();
let nativeRevision = 0;
let nativeState;

let nmPort = null;
let nmReconnectTimer = null;
const nmWaiters = [];

const pending451 = new Map();
const retriedKeys = new Set();

function clearProxy() {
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
  if (!h || h === "localhost" || !h.includes(".")) return true;
  if (PRIVATE_OR_TAILNET_RE.test(h) || h.startsWith("[")) return true;
  if (endsWithDomain(h, "local") || endsWithDomain(h, "ts.net")) return true;
  return lastBypassSuffixes.some((s) => endsWithDomain(h, s));
}

function buildPacScript(proxyPort, statusPort, bypassSuffixes) {
  const suffixesJson = JSON.stringify(Array.isArray(bypassSuffixes) ? bypassSuffixes : []);
  return `
var BYPASS_SUFFIXES = ${suffixesJson};
var PRIVATE_OR_TAILNET_RE = /^(127\\.|10\\.|192\\.168\\.|169\\.254\\.|172\\.(1[6-9]|2[0-9]|3[0-1])\\.|100\\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\\.)/;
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
  if (h === "localhost" || isPlainHostName(h) || endsWithDomain(h, "local") || endsWithDomain(h, "ts.net")) {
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
        nativeState = msg.event === "offline" ? null : msg;
        applyState(nativeState, lastStatusPort);
        if (wasUnavailable && nativeState) sendNmRequest({ cmd: "ext_ping" });
        return;
      }
      const waiter = nmWaiters.shift();
      if (waiter) waiter.resolve(msg);
    });
    port.onDisconnect.addListener(() => {
      void chrome.runtime.lastError;
      if (nmPort !== port) return;
      nmPort = null;
      nativeRevision++;
      if (nativeState) applyState(null, lastStatusPort);
      nativeState = undefined;
      while (nmWaiters.length > 0) {
        const w = nmWaiters.shift();
        w.resolve({ ok: false, error: "nm disconnected" });
      }
      // Probe again without starting another native session or using a pre-disconnect response.
      syncHttpStatus(nativeRevision);
      if (!nmReconnectTimer) {
        nmReconnectTimer = setTimeout(() => {
          nmReconnectTimer = null;
          ensureNmPort();
        }, 5000);
      }
    });
    nmPort = port;
    return port;
  } catch {
    return null;
  }
}

function sendNmRequest(payload) {
  return new Promise((resolve) => {
    const port = ensureNmPort();
    if (!port) {
      resolve({ ok: false, error: "nm unavailable" });
      return;
    }
    const timer = setTimeout(() => {
      const idx = nmWaiters.findIndex((w) => w.resolve === wrappedResolve);
      if (idx >= 0) nmWaiters.splice(idx, 1);
      resolve({ ok: false, error: "nm timeout" });
    }, 3000);

    function wrappedResolve(msg) {
      clearTimeout(timer);
      resolve(msg);
    }

    nmWaiters.push({ resolve: wrappedResolve });
    try {
      port.postMessage(payload);
    } catch {
      const idx = nmWaiters.findIndex((w) => w.resolve === wrappedResolve);
      if (idx >= 0) nmWaiters.splice(idx, 1);
      clearTimeout(timer);
      resolve({ ok: false, error: "nm post failed" });
    }
  });
}

async function fetchStatus() {
  for (const port of STATUS_PORTS) {
    try {
      const resp = await fetch(`http://127.0.0.1:${port}/status`, {
        cache: "no-store", signal: AbortSignal.timeout(1500),
      });
      if (!resp.ok) continue;
      const body = await resp.json();
      if (typeof body.enabled === "boolean" && typeof body.proxy_port === "number") {
        return { statusPort: port, body };
      }
    } catch {
      // Try next fallback status port
    }
  }
  return null;
}

function applyState(body, statusPort) {
  stateApplyChain = stateApplyChain.then(async () => {
    if (body?.enabled && Number.isInteger(body.proxy_port) && body.proxy_port > 0 && body.proxy_port <= 65535) {
      const suffixes = Array.isArray(body.bypass_suffixes) ? body.bypass_suffixes : [];
      const data = buildPacScript(body.proxy_port, statusPort, suffixes);
      if ((appliedPac === data && lastGeneration === body.generation) || await setPac(data)) {
        appliedPac = data;
        lastGeneration = body.generation;
        lastBypassSuffixes = suffixes;
        return body;
      }
    }
    if (appliedPac !== null) {
      appliedPac = await clearProxy() ? null : undefined;
    }
    lastBypassSuffixes = [];
    return { enabled: false, proxy_port: 0 };
  });
  return stateApplyChain;
}

async function syncHttpStatus(revision) {
  const res = await fetchStatus();
  // An in-flight HTTP response cannot override a newer native event.
  if (revision !== nativeRevision) return stateApplyChain;
  if (!res) {
    return applyState(null, lastStatusPort);
  }
  lastStatusPort = res.statusPort;
  return applyState(res.body, res.statusPort);
}

async function syncStatusImpl() {
  const revision = nativeRevision;
  const ping = sendNmRequest({ cmd: "ext_ping" });
  if (nativeState === null) return applyState(null, lastStatusPort);
  if (nativeState) {
    const reply = await ping;
    if (revision !== nativeRevision) return stateApplyChain;
    if (reply?.ok) return applyState(nativeState, lastStatusPort);
    nativeState = undefined;
  }
  return syncHttpStatus(revision);
}

function syncStatus() {
  if (!syncInFlight) {
    syncInFlight = syncStatusImpl().finally(() => {
      syncInFlight = null;
    });
  }
  return syncInFlight;
}

function clearTabRetriedKeys(tabId) {
  const prefix = `${tabId}|`;
  for (const k of retriedKeys) {
    if (k.startsWith(prefix)) retriedKeys.delete(k);
  }
}

chrome.webRequest.onHeadersReceived.addListener(
  (details) => {
    if (!appliedPac || details.tabId < 0 || details.type !== "main_frame" || details.method !== "GET") {
      return;
    }
    if (details.statusCode !== 451) return;
    try {
      const u = new URL(details.url);
      if (u.protocol !== "http:" && u.protocol !== "https:") return;
      if (isLocalOrExcluded(u.hostname)) return;
      pending451.set(details.requestId, {
        tabId: details.tabId,
        url: details.url,
        host: u.hostname,
      });
    } catch {}
  },
  { urls: ["http://*/*", "https://*/*"], types: ["main_frame"] }
);

chrome.webRequest.onCompleted.addListener(
  async (details) => {
    if (details.tabId < 0 || details.type !== "main_frame") return;
    const entry = pending451.get(details.requestId);
    pending451.delete(details.requestId);

    if (!entry) {
      if (details.statusCode !== 451) {
        clearTabRetriedKeys(details.tabId);
      }
      return;
    }

    const key = `${entry.tabId}|${entry.url}`;
    if (retriedKeys.has(key)) {
      // Already retried once via external exit and still received 451 -> unregister immediately.
      retriedKeys.delete(key);
      await sendNmRequest({ cmd: "unregister_451", host: entry.host });
      return;
    }

    retriedKeys.add(key);
    const ack = await sendNmRequest({
      cmd: "register_451",
      host: entry.host,
      ttl_secs: 30,
    });
    if (ack && ack.ok) {
      chrome.tabs.reload(entry.tabId, { bypassCache: true }).catch(() => {});
    } else {
      retriedKeys.delete(key);
    }
  },
  { urls: ["http://*/*", "https://*/*"], types: ["main_frame"] }
);

chrome.webRequest.onErrorOccurred.addListener(
  async (details) => {
    if (details.type !== "main_frame") return;
    const entry = pending451.get(details.requestId);
    pending451.delete(details.requestId);
    const key = `${details.tabId}|${details.url}`;
    if (entry || retriedKeys.has(key)) {
      retriedKeys.delete(key);
      try {
        const u = new URL(details.url);
        await sendNmRequest({ cmd: "unregister_451", host: u.hostname });
      } catch {}
    }
  },
  { urls: ["http://*/*", "https://*/*"], types: ["main_frame"] }
);

chrome.tabs.onRemoved.addListener((tabId) => {
  clearTabRetriedKeys(tabId);
});

function ensureAlarm() {
  chrome.alarms.create("freedns-sync", { delayInMinutes: 0.5, periodInMinutes: 0.5 });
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
  if (alarm.name === "freedns-sync") {
    syncStatus();
  }
});

chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  if (msg && msg.type === "freedns_sync") {
    syncStatus().then(sendResponse);
    return true;
  }
});

ensureAlarm();
ensureNmPort();
syncStatus();
