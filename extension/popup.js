function t(key, substitutions) {
  return globalThis.chrome?.i18n?.getMessage?.(key, substitutions) || key;
}

function applyI18n() {
  const uiLang = globalThis.chrome?.i18n?.getUILanguage?.();
  if (uiLang) {
    document.documentElement.lang = uiLang;
  }
  for (const el of document.querySelectorAll("[data-i18n]")) {
    el.textContent = t(el.dataset.i18n);
  }
  for (const el of document.querySelectorAll("[data-i18n-title]")) {
    el.title = t(el.dataset.i18nTitle);
  }
  for (const el of document.querySelectorAll("[data-i18n-aria-label]")) {
    el.setAttribute("aria-label", t(el.dataset.i18nAriaLabel));
  }
}

const text = globalThis.SaetgilPopupText.create(t);
const hasChrome = Boolean(globalThis.chrome?.runtime?.sendMessage);
let feedbackTimer = null;

const ICONS = {
  ok: '<svg viewBox="0 0 22 22" width="20" height="20" aria-hidden="true"><circle cx="11" cy="11" r="9.25" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M6.6 11.4l2.9 2.9 5.9-6.1" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/></svg>',
  warn: '<svg viewBox="0 0 22 22" width="20" height="20" aria-hidden="true"><circle cx="11" cy="11" r="9.25" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M11 6.3v6.3" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/><circle cx="11" cy="15.9" r="1.15" fill="currentColor"/></svg>',
  off: '<svg viewBox="0 0 22 22" width="20" height="20" aria-hidden="true"><circle cx="11" cy="11" r="9.25" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M7 11h8" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/></svg>',
};

function iconFor(tone) {
  return tone === "warn" || tone === "err" ? ICONS.warn : tone === "off" ? ICONS.off : ICONS.ok;
}

function setIcon(el, tone) {
  el.className = `status-icon ${tone}`;
  el.innerHTML = iconFor(tone);
}

function renderStatus(st) {
  const block = text.connectionBlock(st);
  setIcon(document.getElementById("connection-icon"), block.tone);
  document.getElementById("connection-title").textContent = block.title;

  const rows = document.getElementById("connection-rows");
  rows.textContent = "";
  for (const [label, value] of block.rows) {
    const dt = document.createElement("dt");
    dt.textContent = label;
    const dd = document.createElement("dd");
    dd.textContent = value;
    rows.append(dt, dd);
  }
}

function renderSite(host, site, status) {
  const el = document.getElementById("site-block");
  const block = text.siteBlock(host, site, status);
  if (!block) {
    el.hidden = true;
    return;
  }
  setIcon(document.getElementById("site-icon"), block.tone);
  document.getElementById("site-title").textContent = block.title;
  document.getElementById("site-subtitle").textContent = block.subtitle;
  document.getElementById("server-btn").hidden = !block.needsServer;
  el.hidden = false;
}

function showFeedback(message, kind) {
  const feedback = document.getElementById("sync-feedback");
  if (feedbackTimer) {
    clearTimeout(feedbackTimer);
    feedbackTimer = null;
  }
  feedback.textContent = message;
  feedback.className = kind ? `feedback ${kind}` : "feedback";
  if (message && kind === "ok") {
    feedbackTimer = setTimeout(() => {
      feedback.textContent = "";
      feedback.className = "feedback";
    }, 2200);
  }
}

function loadStatus(onLoaded) {
  if (!hasChrome) return;
  chrome.runtime.sendMessage({ type: "saetgil_status" }, (resp) => {
    void chrome.runtime.lastError;
    renderStatus(resp);
    if (typeof onLoaded === "function") onLoaded(resp);
  });
}

function loadSiteStatus(status) {
  renderSite(null, null, status);
  if (!hasChrome || !chrome.tabs?.query || text.connectionBlock(status).tone !== "ok") return;

  chrome.tabs.query({ active: true, currentWindow: true }, (tabs) => {
    void chrome.runtime.lastError;
    const rawUrl = tabs?.[0]?.url;
    if (!rawUrl) return;
    let url;
    try {
      url = new URL(rawUrl);
    } catch {
      return;
    }
    if (url.protocol !== "http:" && url.protocol !== "https:") return;

    chrome.runtime.sendMessage({ type: "saetgil_site_status", host: url.hostname }, (resp) => {
      void chrome.runtime.lastError;
      if (!resp) return;
      renderSite(url.hostname, resp, status);
    });
  });
}

function openApp(target) {
  if (hasChrome) {
    chrome.runtime.sendMessage({ type: "saetgil_open_app", target }, () => {
      void chrome.runtime.lastError;
    });
  }
  window.close();
}

document.getElementById("settings-btn").addEventListener("click", () => openApp("settings"));
document.getElementById("open-btn").addEventListener("click", () => openApp("main"));
// Opens Settings › Connection: the server is chosen (and VPN Gate's notice read) in the app.
document.getElementById("server-btn").addEventListener("click", () => openApp("connection"));

document.getElementById("sync-btn").addEventListener("click", () => {
  const btn = document.getElementById("sync-btn");
  if (!hasChrome) return;
  btn.disabled = true;
  btn.textContent = t("syncing");
  showFeedback("", "");

  chrome.runtime.sendMessage({ type: "saetgil_sync" }, () => {
    void chrome.runtime.lastError;
    btn.disabled = false;
    btn.textContent = t("resync");
    loadStatus((st) => {
      loadSiteStatus(st);
      if (!st) {
        showFeedback(t("feedbackStatusFailed"), "warn");
      } else if (st.proxyConflict) {
        showFeedback(t("feedbackProxyConflict"), "warn");
      } else if (st.daemonReachable === false) {
        showFeedback(t("feedbackDaemonUnreachable"), "err");
      } else {
        showFeedback(t("feedbackSyncDone"), "ok");
      }
    });
  });
});

applyI18n();
loadStatus(loadSiteStatus);