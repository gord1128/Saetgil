let feedbackTimer = null;

function renderStatus(st) {
  const dot = document.getElementById("dot");
  const statusText = document.getElementById("status-text");
  const summaryCard = document.getElementById("summary-card");
  const summaryText = document.getElementById("summary-text");
  const nmText = document.getElementById("nm-text");
  const portText = document.getElementById("port-text");
  const bypassText = document.getElementById("bypass-text");

  summaryCard.className = "summary-card";

  if (!st) {
    dot.className = "dot warn";
    statusText.textContent = "응답 없음";
    summaryCard.classList.add("is-warn");
    summaryText.textContent = "확장 백그라운드 상태를 불러오지 못했습니다. 다시 동기화해 주세요.";
    return;
  }

  nmText.textContent = st.nmConnected ? "연결됨" : "HTTP 폴백";
  portText.textContent = st.statusPort ? String(st.statusPort) : "-";
  bypassText.textContent = `${st.bypassCount ?? 0}개`;

  if (st.proxyConflict) {
    dot.className = "dot warn";
    statusText.textContent = "충돌 감지";
    summaryCard.classList.add("is-warn");
    summaryText.textContent = "다른 프록시 확장과 제어권이 충돌하고 있습니다. 충돌하는 확장을 끄고 다시 동기화하세요.";
    return;
  }

  if (st.daemonReachable === false) {
    dot.className = "dot err";
    statusText.textContent = "연결 오류";
    summaryCard.classList.add("is-err");
    summaryText.textContent = "FreeDNS macOS 앱 또는 데몬이 실행 중인지 확인하세요.";
    return;
  }

  if (st.active) {
    dot.className = "dot ok";
    statusText.textContent = "연결됨";
    summaryText.textContent = "브라우저 트래픽의 DNS·SNI 우회 보호가 활성화되어 있습니다.";
  } else {
    dot.className = "dot";
    statusText.textContent = "연결 안 됨";
    summaryText.textContent = "FreeDNS 앱에서 연결을 켜면 보호가 시작됩니다.";
  }
}

function showFeedback(text, kind) {
  const feedback = document.getElementById("sync-feedback");
  if (feedbackTimer) {
    clearTimeout(feedbackTimer);
    feedbackTimer = null;
  }
  feedback.textContent = text;
  feedback.className = kind ? `feedback ${kind}` : "feedback";
  if (text && kind === "ok") {
    feedbackTimer = setTimeout(() => {
      feedback.textContent = "";
      feedback.className = "feedback";
    }, 2200);
  }
}

function loadStatus(onLoaded) {
  chrome.runtime.sendMessage({ type: "freedns_status" }, (resp) => {
    void chrome.runtime.lastError;
    renderStatus(resp);
    if (typeof onLoaded === "function") onLoaded(resp);
  });
}

function loadSiteStatus() {
  const notice = document.getElementById("site-notice");
  notice.hidden = true;
  notice.textContent = "";
  if (!chrome.tabs?.query) return;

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

    chrome.runtime.sendMessage({ type: "freedns_site_status", host: url.hostname }, (resp) => {
      void chrome.runtime.lastError;
      if (!resp) return;
      const text = resp.ipBlock
        ? "이 사이트는 IP 차단으로 연결되지 않습니다 (외부 출구 필요)"
        : resp.geo451
          ? "이 사이트가 한국 접속을 막고 있습니다 (451, 외부 출구 필요)"
          : "";
      if (!text) return;
      notice.textContent = text;
      notice.hidden = false;
    });
  });
}

document.getElementById("sync-btn").addEventListener("click", () => {
  const btn = document.getElementById("sync-btn");
  btn.disabled = true;
  btn.textContent = "동기화 중...";
  showFeedback("", "");

  chrome.runtime.sendMessage({ type: "freedns_sync" }, () => {
    void chrome.runtime.lastError;
    btn.disabled = false;
    btn.textContent = "지금 다시 동기화";
    loadStatus((st) => {
      if (!st) {
        showFeedback("상태를 확인하지 못했습니다", "warn");
      } else if (st.proxyConflict) {
        showFeedback("프록시 충돌이 남아 있습니다", "warn");
      } else if (st.daemonReachable === false) {
        showFeedback("데몬 응답 없음", "err");
      } else {
        showFeedback("동기화 완료", "ok");
      }
    });
  });
});

loadStatus(loadSiteStatus);
