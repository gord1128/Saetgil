function renderStatus(st) {
  const dot = document.getElementById("dot");
  const statusText = document.getElementById("status-text");
  const nmText = document.getElementById("nm-text");
  const portText = document.getElementById("port-text");
  const bypassText = document.getElementById("bypass-text");

  if (!st) {
    dot.className = "dot warn";
    statusText.textContent = "응답 없음";
    return;
  }
  dot.className = st.active ? "dot ok" : "dot";
  statusText.textContent = st.active ? "보호 중" : "비활성";
  nmText.textContent = st.nmConnected ? "연결됨" : "HTTP 폴백";
  portText.textContent = st.statusPort ? String(st.statusPort) : "-";
  bypassText.textContent = `${st.bypassCount ?? 0}개`;
}

function loadStatus() {
  chrome.runtime.sendMessage({ type: "freedns_status" }, (resp) => {
    void chrome.runtime.lastError;
    renderStatus(resp);
  });
}

document.getElementById("sync-btn").addEventListener("click", () => {
  const btn = document.getElementById("sync-btn");
  btn.disabled = true;
  chrome.runtime.sendMessage({ type: "freedns_sync" }, () => {
    void chrome.runtime.lastError;
    btn.disabled = false;
    loadStatus();
  });
});

loadStatus();
