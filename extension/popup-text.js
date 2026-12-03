// Pure presentation helpers for the popup. Kept free of DOM and chrome.* so they run in tests.
globalThis.SaetgilPopupText = (() => {
  const CONNECTION_ROWS = (st) => [
    ["연결", st && st.nmConnected ? "네이티브 호스트" : "HTTP 폴백"],
    ["포트", st && st.statusPort ? String(st.statusPort) : "-"],
    ["제외", `도메인 ${(st && st.bypassCount) ?? 0}개`],
  ];

  function connectionBlock(st) {
    if (!st) {
      return { tone: "err", title: "응답 없음", rows: [] };
    }
    const rows = CONNECTION_ROWS(st);
    if (st.proxyConflict) {
      return { tone: "warn", title: "다른 프록시 확장과 충돌", rows };
    }
    if (st.daemonReachable === false) {
      return { tone: "err", title: "응답 없음", rows };
    }
    if (!st.active) {
      return { tone: "off", title: "연결 해제됨", rows };
    }
    return { tone: "ok", title: "샛길 연결됨", rows };
  }

  // The site check only means something while the bypass is running; otherwise an unreachable
  // daemon answers "no known failure" and the block would claim a site is fine.
  function siteBlock(host, site, status) {
    if (!host || connectionBlock(status).tone !== "ok") return null;
    const subtitle = `${host} · 서버 경유 필요`;
    if (site && site.ipBlock) {
      return { tone: "warn", title: "이 사이트: IP 차단", subtitle };
    }
    if (site && site.geo451) {
      return { tone: "warn", title: "이 사이트: 접속 제한(451)", subtitle };
    }
    return { tone: "ok", title: "이 사이트: 정상", subtitle: host };
  }

  return Object.freeze({ connectionBlock, siteBlock });
})();