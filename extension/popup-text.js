// Pure presentation helpers for the popup. Kept free of DOM and chrome.* so they run in tests.
globalThis.SaetgilPopupText = (() => {
  const defaultTranslator = (key, substitutions) => {
    const msg = globalThis.chrome?.i18n?.getMessage?.(key, substitutions);
    return msg || key;
  };

  function create(translate = defaultTranslator) {
    const t = typeof translate === "function" ? translate : defaultTranslator;

    const connectionRows = (st) => {
      const count = (st && st.bypassCount) ?? 0;
      const excludedKey = count === 1 ? "excludedDomainsOne" : "excludedDomainsOther";
      return [
        [t("rowConnection"), st && st.nmConnected ? t("transportNativeHost") : t("transportHttpFallback")],
        [t("rowPort"), st && st.statusPort ? String(st.statusPort) : "-"],
        [t("rowExcluded"), t(excludedKey, [String(count)])],
      ];
    };

    function connectionBlock(st) {
      if (!st) {
        return { tone: "err", title: t("statusUnreachable"), rows: [] };
      }
      const rows = connectionRows(st);
      if (st.proxyConflict) {
        return { tone: "warn", title: t("statusProxyConflict"), rows };
      }
      if (st.daemonReachable === false) {
        return { tone: "err", title: t("statusUnreachable"), rows };
      }
      if (!st.active) {
        return { tone: "off", title: t("statusDisconnected"), rows };
      }
      return { tone: "ok", title: t("statusConnected"), rows };
    }

    // The site check only means something while the bypass is running; otherwise an unreachable
    // daemon answers "no known failure" and the block would claim a site is fine.
    function siteBlock(host, site, status) {
      if (!host || connectionBlock(status).tone !== "ok") return null;
      const subtitle = t("siteNeedsServer", [host]);
      if (site && site.ipBlock) {
        return { tone: "warn", title: t("siteIpBlock"), subtitle, needsServer: true };
      }
      if (site && site.geo451) {
        return { tone: "warn", title: t("siteGeo451"), subtitle, needsServer: true };
      }
      return { tone: "ok", title: t("siteOk"), subtitle: host, needsServer: false };
    }

    return Object.freeze({ connectionBlock, siteBlock });
  }

  const defaults = create(defaultTranslator);
  return Object.freeze({
    create,
    connectionBlock: defaults.connectionBlock,
    siteBlock: defaults.siteBlock,
  });
})();
