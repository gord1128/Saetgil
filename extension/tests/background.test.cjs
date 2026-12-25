const assert = require('node:assert/strict');
const nodeCrypto = require('node:crypto');
const fs = require('node:fs');
const test = require('node:test');
const vm = require('node:vm');

const script = fs.readFileSync(`${__dirname}/../background.js`, 'utf8');
const koMessages = JSON.parse(fs.readFileSync(`${__dirname}/../_locales/ko/messages.json`, 'utf8'));
function koTranslator(key, substitutions) {
  const entry = koMessages[key];
  if (!entry) return '';
  let out = entry.message;
  const subs = Array.isArray(substitutions)
    ? substitutions
    : substitutions !== undefined && substitutions !== null
      ? [substitutions]
      : [];
  if (entry.placeholders) {
    for (const [name, def] of Object.entries(entry.placeholders)) {
      const idx = Number(String(def.content).replace(/^\$/, '')) - 1;
      const val = idx >= 0 && idx < subs.length ? String(subs[idx]) : '';
      out = out.replace(new RegExp(`\\$${name}\\$`, 'gi'), val);
    }
  }
  return out;
}
const off = { enabled: false, proxy_port: 0, generation: 0 };
const on = (port) => ({ enabled: true, proxy_port: port, generation: 1 });
const pac = (data) => ({ mode: 'pac_script', pacScript: { data } });
// Real chrome.action setters return promises; for a tab that no longer exists they reject.
const CLOSED_TAB = 404;
const noTab = () => Promise.reject(new Error(`No tab with id: ${CLOSED_TAB}.`));

function boot({ value = null, levelOfControl, sessionInit = {}, statusToken = null, respond = () => null, pingReply, nmReply, setError = false, throwOnSetOnce = false, manifestVersion = '1.0.4', buildHash = null } = {}) {
  levelOfControl = levelOfControl ?? (value?.mode === 'pac_script' ? 'controlled_by_this_extension' : 'controllable_by_this_extension');
  const event = () => {
    const listeners = [];
    return {
      addListener(fn) { listeners.push(fn); },
      fire(...args) {
        const results = listeners.map((fn) => fn(...args));
        return results.length === 1 ? results[0] : Promise.all(results);
      },
    };
  };
  const messages = [];
  const sentPayloads = [];
  const timers = new Map();
  const storageData = {};
  const sessionData = { ...sessionInit };
  if (statusToken !== null && sessionData.knownStatusToken === undefined) {
    sessionData.knownStatusToken = statusToken;
  }
  let nowOffset = 0;
  const RealDate = Date;
  class MockDate extends RealDate {
    constructor(...args) {
      if (args.length === 0) super(RealDate.now() + nowOffset);
      else super(...args);
    }
    static now() {
      return RealDate.now() + nowOffset;
    }
  }
  let reloadCount = 0;
  let selfReloads = 0;
  // build.json as the folder on disk has it; an app update changes it under the running build.
  let diskBuild = buildHash;
  let nextTimer = 0;
  const native = {
    onMessage: event(), onDisconnect: event(),
    postMessage(message) {
      messages.push(message.cmd);
      sentPayloads.push(message);
      const reply = nmReply ? nmReply(message) : undefined;
      if (reply !== undefined) {
        queueMicrotask(() => native.onMessage.fire({ ...reply, id: message.id }));
      } else if (message.cmd === 'ext_ping' && pingReply !== undefined) {
        queueMicrotask(() => native.onMessage.fire({ ...pingReply, id: message.id }));
      }
    },
  };
  const runtime = {
    connectNative: () => native,
    onInstalled: event(),
    onStartup: event(),
    onMessage: event(),
    ...(manifestVersion !== null ? { getManifest: () => ({ version: manifestVersion }) } : {}),
    ...(buildHash !== null ? { getURL: (p) => `chrome-extension://test/${p}` } : {}),
    reload: () => { selfReloads++; },
  };
  const badgeHistory = [];
  const globalBadge = { text: '', color: undefined, title: '샛길' };
  const tabBadges = new Map();
  const tabBadge = (tabId) => {
    let st = tabBadges.get(tabId);
    if (!st) { st = {}; tabBadges.set(tabId, st); }
    return st;
  };
  const action = {
    setBadgeText(details) {
      if (details?.tabId === CLOSED_TAB) return noTab();
      const tabId = details?.tabId;
      badgeHistory.push({ tabId, text: details?.text });
      if (tabId === undefined) globalBadge.text = details?.text ?? '';
      else if (details?.text === null) delete tabBadge(tabId).text;
      else tabBadge(tabId).text = details?.text;
    },
    setBadgeBackgroundColor(details) {
      const tabId = details?.tabId;
      if (details?.tabId === CLOSED_TAB) return noTab();
      badgeHistory.push({ tabId, color: details?.color });
      if (tabId === undefined) globalBadge.color = details?.color;
      else if (details?.color === null) delete tabBadge(tabId).color;
      else tabBadge(tabId).color = details?.color;
    },
    setTitle(details) {
      // Chrome (and Aside) require a title: null/undefined throws in the real action API.
      if (details?.tabId === CLOSED_TAB) return noTab();
      if (details?.title == null) throw new Error('setTitle: title is required');
      const tabId = details?.tabId;
      badgeHistory.push({ tabId, title: details?.title });
      if (tabId === undefined) globalBadge.title = details?.title;
      else if (details?.title === null) delete tabBadge(tabId).title;
      else tabBadge(tabId).title = details?.title;
    },
    async getBadgeText(details) {
      const tabId = details?.tabId;
      const tab = tabId === undefined ? undefined : tabBadges.get(tabId);
      return tab?.text !== undefined ? tab.text : globalBadge.text;
    },
    async getBadgeBackgroundColor(details) {
      const tabId = details?.tabId;
      const tab = tabId === undefined ? undefined : tabBadges.get(tabId);
      return tab?.color !== undefined ? tab.color : globalBadge.color;
    },
    async getTitle(details) {
      const tabId = details?.tabId;
      const tab = tabId === undefined ? undefined : tabBadges.get(tabId);
      return tab?.title !== undefined ? tab.title : globalBadge.title;
    },
  };
  // clearTabBlocked awaits the badge getters; let its microtasks run before asserting.
  const flushBadge = async () => {
    for (let i = 0; i < 20; i++) await Promise.resolve();
  };
  const mutations = [];
  const webRequest = { onBeforeRequest: event(), onBeforeRedirect: event(), onCompleted: event(), onHeadersReceived: event(), onErrorOccurred: event() };
  const tabUpdates = [];
  // What the page in the tab says, for chrome.scripting; null rejects as on a browser error page.
  let pageText = null;
  // window.areaId of the radiko page in the tab, and the URL the tab shows.
  let radikoArea;
  let tabUrl;
  const scripting = {
    async executeScript({ target, func, world }) {
      if (world === 'MAIN') return [{ frameId: 0, result: vm.runInNewContext(`(${func})()`, { window: { areaId: radikoArea } }) }];
      if (pageText === null) throw new Error('Cannot access contents of the page');
      const scope = { location: { hostname: pageText.host }, document: { title: pageText.title ?? '', body: { innerText: pageText.text } } };
      return [{ frameId: 0, tabId: target.tabId, result: vm.runInNewContext(`(${func})()`, scope) }];
    },
  };
  const tabs = {
    onRemoved: event(),
    onUpdated: event(),
    reload: async () => { reloadCount++; },
    get: async (id) => ({ id, url: tabUrl }),
    update: async (tabId, props) => { tabUpdates.push({ tabId, ...props }); },
  };
  const context = vm.createContext({
    crypto: nodeCrypto.webcrypto,
    Date: MockDate,
    TextEncoder,
    URL,
    chrome: {
      i18n: { getMessage: koTranslator },
      runtime,
      action,
      storage: {
        local: {
          get(keys, cb) {
            const out = {};
            for (const k of keys) out[k] = storageData[k];
            cb(out);
          },
          set(obj) { Object.assign(storageData, obj); },
          remove(key) { delete storageData[key]; },
        },
        session: {
          get(keys, cb) {
            const out = {};
            for (const k of keys) out[k] = sessionData[k];
            cb(out);
          },
          set(obj) { Object.assign(sessionData, obj); },
        },
      },
      proxy: {
        onProxyError: event(),
        settings: {
          onChange: event(),
          get(_options, cb) { cb({ value, levelOfControl }); },
          clear(_options, done) { mutations.push('clear'); value = null; levelOfControl = 'controllable_by_this_extension'; done(); },
          set({ value: next }, done) {
            mutations.push(next.mode);
            if (throwOnSetOnce && next.mode === 'pac_script') {
              throwOnSetOnce = false;
              throw new Error('proxy settings API threw');
            }
            if (setError && next.mode === 'pac_script') runtime.lastError = { message: 'settings unavailable' };
            else {
              value = next;
              if (next.mode === 'pac_script') levelOfControl = 'controlled_by_this_extension';
            }
            done();
            delete runtime.lastError;
          },
        },
      },
      alarms: { create() {}, onAlarm: event() },
      tabs,
      webRequest,
      scripting,
    },
    fetch: async (url, init) => {
      if (buildHash !== null && url === 'chrome-extension://test/build.json') {
        if (diskBuild === null) return { ok: false, json: async () => null };
        return { ok: true, json: async () => ({ content_hash: diskBuild }) };
      }
      const body = await respond(url, init);
      if (body && statusToken && body.auth_proof === undefined) {
        const challenge = init?.headers?.['X-Saetgil-Challenge'];
        const auth_proof = nodeCrypto.createHash('sha256').update(`${statusToken}:${challenge}`).digest('hex');
        return { ok: true, json: async () => ({ ...body, auth_proof }) };
      }
      return { ok: body !== null, json: async () => body };
    },
    setTimeout(fn, delay) {
      timers.set(++nextTimer, { fn, delay });
      return nextTimer;
    },
    clearTimeout(id) { timers.delete(id); },
    AbortSignal,
  });
  vm.runInContext(script, context);
  return {
    sync: () => vm.runInContext('syncStatus()', context),
    state: async (body) => {
      native.onMessage.fire(body ? { event: 'state', ...body } : { event: 'offline' });
      await vm.runInContext('stateApplyChain', context);
    },
    disconnect: async () => {
      native.onDisconnect.fire();
      await vm.runInContext('lastDisconnectSync', context);
      await vm.runInContext('stateApplyChain', context);
    },
    sendNm: (payload) => vm.runInContext(`sendNmRequest(${JSON.stringify(payload)})`, context),
    fireNative: (msg) => native.onMessage.fire(msg),
    trigger451: async (tabId, url, type = 'main_frame') => {
      const requestId = `req-${Math.random()}`;
      webRequest.onHeadersReceived.fire({ requestId, tabId, type, method: 'GET', statusCode: 451, url });
      await webRequest.onCompleted.fire({ requestId, tabId, type, statusCode: 451, url });
    },
    // A main-frame GET that the site redirects (302) to `to`, then the landing page loads.
    redirectMainFrame: async (tabId, url, to) => {
      const requestId = `req-${Math.random()}`;
      webRequest.onBeforeRedirect.fire({ requestId, tabId, type: 'main_frame', method: 'GET', statusCode: 302, url, redirectUrl: to });
      await new Promise(setImmediate);
      await webRequest.onCompleted.fire({ requestId, tabId, type: 'main_frame', statusCode: 200, url: to });
      await new Promise(setImmediate);
    },
    tabUpdates,
    // A main-frame GET whose page (status and text) has loaded.
    loadPage: async (tabId, url, statusCode, text) => {
      pageText = { host: new URL(url).hostname, text };
      await webRequest.onCompleted.fire({ requestId: `req-${Math.random()}`, tabId, type: 'main_frame', method: 'GET', statusCode, url });
    },
    // The tab settles on `url`, e.g. after a script changed the fragment.
    settleTab: async (tabId, url, area) => {
      tabUrl = url;
      radikoArea = area;
      await tabs.onUpdated.fire(tabId, { status: 'complete' }, { status: 'complete', url });
    },
    moveTab: (url) => { tabUrl = url; },
    triggerXhr: async (tabId, url, statusCode, initiator) => {
      const request = { requestId: `req-${Math.random()}`, tabId, type: 'xmlhttprequest', method: 'GET', statusCode, url, initiator };
      webRequest.onHeadersReceived.fire(request);
      await webRequest.onCompleted.fire(request);
    },
    completeMainFrame: async (tabId, url, statusCode = 200) => {
      await webRequest.onCompleted.fire({ requestId: `req-${Math.random()}`, tabId, type: 'main_frame', statusCode, url });
    },
    startMainFrame: async (tabId, url) => {
      webRequest.onBeforeRequest.fire({ requestId: `req-${Math.random()}`, tabId, type: 'main_frame', method: 'GET', url });
      await flushBadge();
    },
    startSubFrame: async (tabId, url) => {
      webRequest.onBeforeRequest.fire({ requestId: `req-${Math.random()}`, tabId, type: 'sub_frame', method: 'GET', url });
      await flushBadge();
    },
    failMainFrame: async (tabId, url) => {
      await webRequest.onErrorOccurred.fire({
        requestId: `req-${Math.random()}`, tabId, type: 'main_frame', method: 'GET', url,
        error: 'net::ERR_TUNNEL_CONNECTION_FAILED',
      });
    },
    // Chromium drops a tab's badge text when the page commits; title and color survive.
    resetTabText: (tabId) => {
      const st = tabBadges.get(tabId);
      if (st) delete st.text;
    },
    fireTabUpdated: async (tabId, changeInfo) => {
      tabs.onUpdated.fire(tabId, changeInfo);
      await flushBadge();
    },
    badgeText: (tabId) => action.getBadgeText({ tabId }),
    badgeTitle: (tabId) => action.getTitle({ tabId }),
    badgeColor: (tabId) => action.getBadgeBackgroundColor({ tabId }),
    reloadCount: () => reloadCount,
    selfReloads: () => selfReloads,
    setDiskBuild: (hash) => { diskBuild = hash; },
    checkBuild: () => vm.runInContext('reloadIfNewBuild()', context),
    buildCheckSettled: () => vm.runInContext('buildCheckInFlight ?? Promise.resolve()', context),
    storageData,
    value: () => value,
    mutations,
    messages,
    sentPayloads,
    badgeHistory,
    message: (msg) => new Promise((resolve) => {
      runtime.onMessage.fire(msg, {}, resolve);
    }),
    getStatus: () => {
      let reply = null;
      runtime.onMessage.fire({ type: 'saetgil_status' }, {}, (resp) => {
        reply = resp;
      });
      return reply;
    },
    getStatusAsync: () => new Promise((resolve) => {
      runtime.onMessage.fire({ type: 'saetgil_status' }, {}, resolve);
    }),
    siteStatus: (host) => new Promise((resolve) => {
      runtime.onMessage.fire({ type: 'saetgil_site_status', host }, {}, resolve);
    }),
    fireProxyChange: (nextLevel) => {
      levelOfControl = nextLevel;
      vm.runInContext(`chrome.proxy.settings.onChange`, context).fire({ levelOfControl: nextLevel });
    },
    expireNativeRequests() {
      for (const [id, { fn, delay }] of timers) {
        if (delay !== 3000) continue;
        timers.delete(id);
        fn();
      }
    },
    allowSet: () => { setError = false; },
    // Fires the pending native reconnect timer (any timer other than the 3s RPC timeout).
    fireReconnect() {
      for (const [id, { fn, delay }] of timers) {
        if (delay === 3000) continue;
        timers.delete(id);
        fn();
        return delay;
      }
      return null;
    },
    fireTimer(delay) {
      for (const [id, t] of timers) {
        if (t.delay !== delay) continue;
        timers.delete(id);
        t.fn();
        return true;
      }
      return false;
    },
    fireProxyError: (details) => vm.runInContext('chrome.proxy.onProxyError', context).fire(details),
    advanceTime: (ms) => { nowOffset += ms; },
    settle: async () => {
      await vm.runInContext('syncInFlight ?? Promise.resolve()', context);
      await vm.runInContext('stateApplyChain', context);
    },
  };
}

test('fresh worker clears a persisted PAC when daemon is offline or disabled', async () => {
  for (const body of [null, off]) {
    const ext = boot({ value: pac('old'), statusToken: 'test-token', respond: () => body });
    await ext.sync();
    assert.equal(ext.value(), null);
    await ext.sync();
    assert.deepEqual(ext.mutations, ['clear']);
  }
});

test('daemon offline and recovery events clear and replace the PAC immediately', async () => {
  const ext = boot({ statusToken: 'test-token', respond: () => on(60501) });
  await ext.sync();
  assert.match(ext.value().pacScript.data, /:60501;/);
  await ext.state(null);
  assert.equal(ext.value(), null);
  await ext.state(on(60502));
  assert.match(ext.value().pacScript.data, /:60502;/);
  await ext.state(off);
  assert.equal(ext.value(), null);
  assert.deepEqual(ext.mutations, ['pac_script', 'clear', 'pac_script', 'clear']);
});

test('PAC sends localhost and *.localhost DIRECT but public hosts through the proxy', async () => {
  const ext = boot({ statusToken: 'test-token', respond: () => on(60501) });
  await ext.sync();
  const sandbox = vm.createContext({ isPlainHostName: (h) => !h.includes('.') });
  vm.runInContext(ext.value().pacScript.data, sandbox);
  const route = (url, host) => vm.runInContext(`FindProxyForURL(${JSON.stringify(url)}, ${JSON.stringify(host)})`, sandbox);
  assert.equal(route('http://localhost:3000/', 'localhost'), 'DIRECT');
  assert.equal(route('http://app.localhost:3000/', 'app.localhost'), 'DIRECT');
  // 0.0.0.0 reaches local services on macOS: keep it out of the proxy like other local ranges.
  assert.equal(route('http://0.0.0.0:11434/', '0.0.0.0'), 'DIRECT');
  assert.equal(route('https://notlocalhost.com/', 'notlocalhost.com'), 'PROXY 127.0.0.1:60501; DIRECT');
});

test('a fatal proxy error right after a worker restart still re-checks the daemon', async () => {
  // Fresh worker: appliedPac is unknown, but the persisted PAC is still routing traffic.
  const ext = boot({ value: pac('old'), respond: () => null });
  ext.fireProxyError({ fatal: true });
  assert.equal(ext.fireTimer(2000), true, 'proxy error must schedule a status sync');
  await ext.settle();
  assert.deepEqual(ext.mutations, ['clear']);
});

test('native host reconnects fast after an update and backs off while it keeps failing', async () => {
  const ext = boot({ respond: () => null });
  await ext.sync();
  const delays = [];
  for (let i = 0; i < 4; i++) {
    await ext.disconnect();
    delays.push(ext.fireReconnect());
  }
  assert.deepEqual(delays, [500, 2000, 5000, 5000]);

  // A live state message means the host works again: the next drop retries quickly.
  await ext.state(on(60501));
  await ext.disconnect();
  assert.equal(ext.fireReconnect(), 500);
});

test('an in-flight HTTP response cannot restore PAC after a newer offline event', async () => {
  let finish;
  const ext = boot({ statusToken: 'test-token', respond: () => new Promise((resolve) => { finish = resolve; }) });
  const pending = ext.sync();
  await ext.state(null);
  finish(on(60501));
  await pending;
  assert.equal(ext.value(), null);
});

test('failed PAC installation is cleared and retried for the same daemon state', async () => {
  const ext = boot({ value: pac('old'), statusToken: 'test-token', respond: () => on(60501), setError: true });
  await ext.sync();
  assert.equal(ext.value(), null);
  ext.allowSet();
  await ext.sync();
  assert.match(ext.value().pacScript.data, /:60501;/);
});

test('native messaging host disconnect keeps PAC when daemon /status is healthy', async () => {
  const ext = boot({ statusToken: 'test-token', respond: () => on(60501) });
  await ext.sync();
  await ext.state(on(60501));
  assert.match(ext.value().pacScript.data, /:60501;/);
  await ext.disconnect();
  assert.match(ext.value()?.pacScript.data ?? '', /:60501;/);
});

test('native messaging host disconnect clears PAC when daemon /status is unreachable', async () => {
  let healthy = true;
  const ext = boot({ statusToken: 'test-token', respond: () => (healthy ? on(60501) : null) });
  await ext.sync();
  await ext.state(on(60501));
  assert.match(ext.value().pacScript.data, /:60501;/);
  healthy = false;
  await ext.disconnect();
  assert.equal(ext.value(), null);
});

test('HTTP fallback cannot clear a working PAC after native state is available', async () => {
  const ext = boot({ pingReply: { ok: true } });
  await ext.sync();
  await ext.state(on(60501));
  await ext.sync();
  assert.match(ext.value()?.pacScript.data ?? '', /:60501;/);
});

test('daemon recovery refreshes the app heartbeat without waiting for an alarm', async () => {
  const ext = boot({ statusToken: 'test-token', respond: () => on(60501) });
  await ext.sync();
  await ext.state(on(60501));
  await ext.state(null);
  const before = ext.messages.length;
  await ext.state(on(60502));
  assert.deepEqual(ext.messages.slice(before), ['ext_ping']);
});

test('native host startup failure triggers a fresh HTTP probe without reconnecting first', async () => {
  let resolveFirstProbe;
  let probes = 0;
  const ext = boot({ statusToken: 'test-token', respond: () => {
    if (++probes === 1) return new Promise((resolve) => { resolveFirstProbe = resolve; });
    return on(60502);
  } });
  const pending = ext.sync();
  await ext.disconnect();
  resolveFirstProbe(on(60501));
  await pending;
  await new Promise(setImmediate);
  assert.match(ext.value()?.pacScript.data ?? '', /:60502;/);
});

test('an unresponsive daemon cannot keep its last native PAC installed', async () => {
  const ext = boot();
  await ext.sync();
  await ext.state(on(60501));
  assert.match(ext.value().pacScript.data, /:60501;/);
  const pending = ext.sync();
  ext.expireNativeRequests();
  await pending;
  assert.equal(ext.value(), null);
});

test('timed-out NM request late response does not resolve a subsequent request', async () => {
  const ext = boot();
  await ext.sync();
  const reqA = ext.sendNm({ cmd: 'register_451', host: 'a.example' });
  const idA = ext.sentPayloads[ext.sentPayloads.length - 1].id;
  ext.expireNativeRequests();
  assert.deepEqual(JSON.parse(JSON.stringify(await reqA)), { ok: false, error: 'nm timeout' });

  let settledB = null;
  const reqB = ext.sendNm({ cmd: 'register_451', host: 'b.example' }).then((res) => {
    settledB = res;
    return res;
  });
  const idB = ext.sentPayloads[ext.sentPayloads.length - 1].id;
  assert.notEqual(idA, idB);

  // Late response for timed-out reqA must be ignored and must not resolve reqB.
  ext.fireNative({ id: idA, ok: true, enabled: true, host: 'a.example' });
  await new Promise(setImmediate);
  assert.equal(settledB, null);

  ext.fireNative({ id: idB, ok: true, enabled: true, host: 'b.example' });
  assert.deepEqual(JSON.parse(JSON.stringify(await reqB)), { id: idB, ok: true, enabled: true, host: 'b.example' });
});

test('stateApplyChain recovers after a proxy API exception', async () => {
  const ext = boot({ statusToken: 'test-token', respond: () => on(60501), throwOnSetOnce: true });
  await assert.rejects(ext.sync(), /proxy settings API threw/);
  assert.equal(ext.value(), null);
  await ext.sync();
  assert.match(ext.value()?.pacScript.data ?? '', /:60501;/);
});

test('stale generation is ignored within same boot_id but accepted across daemon restart', async () => {
  const ext = boot();
  await ext.sync();
  await ext.state({ enabled: true, proxy_port: 60505, generation: 5, boot_id: 'boot-a' });
  assert.match(ext.value().pacScript.data, /:60505;/);

  // Older generation in the same boot_id must be ignored.
  await ext.state({ enabled: true, proxy_port: 60504, generation: 4, boot_id: 'boot-a' });
  assert.match(ext.value().pacScript.data, /:60505;/);

  // Generation 1 in a new boot_id (daemon restart) must be accepted.
  await ext.state({ enabled: true, proxy_port: 60601, generation: 1, boot_id: 'boot-b' });
  assert.match(ext.value().pacScript.data, /:60601;/);
});

test('status_token rejects spoofed /status response and accepts valid SHA-256 proof', async () => {
  const token = 'secret-token-123';
  let spoofed = true;
  const ext = boot({
    respond: async (_url, init) => {
      const challenge = init?.headers?.['X-Saetgil-Challenge'];
      if (spoofed) {
        return { enabled: true, proxy_port: 61999, generation: 9, boot_id: 'boot-x', auth_proof: 'bad-proof' };
      }
      const proof = nodeCrypto.createHash('sha256').update(`${token}:${challenge}`).digest('hex');
      return { enabled: true, proxy_port: 60777, generation: 2, boot_id: 'boot-x', auth_proof: proof };
    },
  });
  await ext.state({ enabled: true, proxy_port: 60700, generation: 1, boot_id: 'boot-x', status_token: token });
  await ext.disconnect();
  // Spoofed response must be rejected -> proxy cleared instead of routing to 61999.
  assert.equal(ext.value(), null);

  spoofed = false;
  await ext.sync();
  assert.match(ext.value()?.pacScript.data ?? '', /:60777;/);
});

test('existing user proxy settings are backed up and restored when Saetgil turns off', async () => {
  const userProxy = { mode: 'fixed_servers', rules: { singleProxy: { host: '10.0.0.2', port: 8888 } } };
  const ext = boot({ value: userProxy, statusToken: 'test-token', respond: () => on(60501) });
  await ext.sync();
  assert.match(ext.value().pacScript.data, /:60501;/);
  await ext.state(off);
  assert.deepEqual(JSON.parse(JSON.stringify(ext.value())), userProxy);
});

test('repeated 451 failures trigger host cooldown and stop re-registering', async () => {
  const ext = boot({ statusToken: 'test-token', respond: () => on(60501) });
  await ext.sync();

  const p1 = ext.trigger451(1, 'https://blocked451.example/page');
  await new Promise(setImmediate);
  const reg1 = ext.sentPayloads[ext.sentPayloads.length - 1];
  assert.equal(reg1.cmd, 'register_451');
  ext.fireNative({ id: reg1.id, ok: true, enabled: true });
  await p1;

  // Second 451 on same tab+url: the daemon has no other server -> unregister + 5-min cooldown.
  const p2 = ext.trigger451(1, 'https://blocked451.example/page');
  await new Promise(setImmediate);
  const blocked = ext.sentPayloads[ext.sentPayloads.length - 1];
  assert.equal(blocked.cmd, 'exit_blocked');
  assert.equal(blocked.host, 'blocked451.example');
  ext.fireNative({ id: blocked.id, ok: true, enabled: true, rotated: false });
  await new Promise(setImmediate);
  const unreg = ext.sentPayloads[ext.sentPayloads.length - 1];
  assert.equal(unreg.cmd, 'unregister_451');
  ext.fireNative({ id: unreg.id, ok: true, enabled: true });
  await p2;

  const before = ext.messages.length;
  await ext.trigger451(2, 'https://blocked451.example/page');
  assert.equal(ext.messages.length, before);
});

test('second 451 asks the daemon to switch servers before giving up', async () => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => {
      if (m.cmd === 'register_451') return { ok: true };
      if (m.cmd === 'exit_blocked') return { ok: true, rotated: true };
      return undefined;
    },
  });
  await ext.sync();
  await ext.trigger451(1, 'https://blocked451.example/page');
  assert.equal(ext.reloadCount(), 1);

  await ext.trigger451(1, 'https://blocked451.example/page');
  assert.equal(ext.sentPayloads[ext.sentPayloads.length - 1].cmd, 'exit_blocked');
  assert.equal(ext.reloadCount(), 2, 'reloads through the new server');
  assert.ok(!ext.messages.includes('unregister_451'));
});

test('server switches are capped at two per host', async () => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => {
      if (m.cmd === 'exit_blocked') return { ok: true, rotated: true };
      if (m.cmd === 'register_451' || m.cmd === 'unregister_451') return { ok: true };
      return undefined;
    },
  });
  await ext.sync();
  for (let i = 0; i < 4; i++) await ext.trigger451(1, 'https://blocked451.example/page');
  const count = (cmd) => ext.messages.filter((m) => m === cmd).length;
  assert.equal(count('register_451'), 1);
  assert.equal(count('exit_blocked'), 2);
  assert.equal(count('unregister_451'), 1);
  assert.equal(ext.reloadCount(), 3);

  const before = ext.messages.length;
  await ext.trigger451(2, 'https://blocked451.example/other');
  assert.equal(ext.messages.length, before, 'the host is cooling down');
});

test('xmlhttprequest 451 registers host without reloading tab', async () => {
  const ext = boot({ statusToken: 'test-token', respond: () => on(60501) });
  await ext.sync();
  const p = ext.trigger451(1, 'https://api.blocked451.example/data', 'xmlhttprequest');
  await new Promise(setImmediate);
  const reg = ext.sentPayloads[ext.sentPayloads.length - 1];
  assert.equal(reg.cmd, 'register_451');
  assert.equal(reg.host, 'api.blocked451.example');
  ext.fireNative({ id: reg.id, ok: true, enabled: true });
  await p;
  assert.equal(ext.reloadCount(), 0);
});

test('fresh worker restores status_token and boot_id from chrome.storage.session', async () => {
  const token = 'session-secret-token';
  const ext = boot({
    sessionInit: { knownStatusToken: token, lastBootId: 'boot-sess', lastStatusPort: 43127 },
    respond: async (_url, init) => {
      const challenge = init?.headers?.['X-Saetgil-Challenge'];
      const proof = nodeCrypto.createHash('sha256').update(`${token}:${challenge}`).digest('hex');
      return { enabled: true, proxy_port: 60888, generation: 3, boot_id: 'boot-sess', auth_proof: proof };
    },
  });
  await ext.sync();
  assert.match(ext.value()?.pacScript.data ?? '', /:60888;/);
});

test('proxy conflict and daemon reachability are reported in status and badge', async () => {
  const ext = boot({ statusToken: 'test-token', respond: () => on(60501) });
  await ext.sync();
  let st = ext.getStatus();
  assert.equal(st.active, true);
  assert.equal(st.daemonReachable, true);
  assert.equal(st.proxyConflict, false);
  assert.equal(ext.badgeHistory.some((b) => b.text === 'ON'), true);

  ext.fireProxyChange('controlled_by_other_extensions');
  st = ext.getStatus();
  assert.equal(st.active, false);
  assert.equal(st.proxyConflict, true);
  assert.equal(ext.badgeHistory[ext.badgeHistory.length - 2]?.text, '!');

  await ext.state(null);
  st = ext.getStatus();
  assert.equal(st.daemonReachable, false);
});

test('first status reply after a worker restart waits for the initial sync', async () => {
  // The worker boots with daemonReachable=false; the popup may ask before its first sync settles.
  const ext = boot({ statusToken: 'test-token', respond: () => on(60501) });
  const st = await ext.getStatusAsync();
  assert.equal(st.daemonReachable, true);
  assert.equal(st.active, true);
  assert.match(ext.value().pacScript.data, /:60501;/);

  // Later replies stay synchronous once a check has completed.
  assert.equal(ext.getStatus().daemonReachable, true);
});

test('refused 451 registration cools the host and skips further registration IPC', async () => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => (m.cmd === 'register_451' ? { ok: false, error: 'no external proxy' } : undefined),
  });
  await ext.sync();
  await ext.trigger451(1, 'https://refused451.example/page');
  assert.equal(ext.sentPayloads.filter((p) => p.cmd === 'register_451').length, 1);

  // Same host, different URL: the cooldown short-circuits before register_451.
  await ext.trigger451(2, 'https://refused451.example/other');
  assert.equal(ext.sentPayloads.filter((p) => p.cmd === 'register_451').length, 1);
  assert.equal(ext.sentPayloads.filter((p) => p.cmd === 'unregister_451').length, 0);
});

test('saetgil_site_status reports geo-blocked 451 hosts only', async () => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => {
      if (m.cmd === 'host_failure') return { ok: true };
      if (m.cmd === 'register_451') return { ok: false, error: 'no external proxy' };
      return undefined;
    },
  });
  await ext.sync();
  await ext.trigger451(1, 'https://geo451.example/page');

  const blocked = await ext.siteStatus('geo451.example');
  assert.equal(blocked.geo451, true);
  assert.equal(blocked.ipBlock, false);

  const normalized = await ext.siteStatus('GEO451.Example.');
  assert.equal(normalized.geo451, true);

  const other = await ext.siteStatus('elsewhere.example');
  assert.equal(other.geo451, false);
});

test('saetgil_site_status reports ip_block only from host_failure', async () => {
  const blocked = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => (m.cmd === 'host_failure' ? { ok: true, failure: { reason: 'ip_block' } } : undefined),
  });
  await blocked.sync();
  let st = await blocked.siteStatus('ipblock.example');
  assert.equal(st.ipBlock, true);

  const healthy = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => (m.cmd === 'host_failure' ? { ok: true } : undefined),
  });
  await healthy.sync();
  st = await healthy.siteStatus('healthy.example');
  assert.equal(st.ipBlock, false);

  const failing = boot({ statusToken: 'test-token', respond: () => on(60501) });
  await failing.sync();
  const pending = failing.siteStatus('error.example');
  failing.expireNativeRequests();
  st = await pending;
  assert.equal(st.ipBlock, false);
  assert.equal(st.geo451, false);
});

test('refused 451 cooldown is shared across trailing-dot and case variants', async () => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => {
      if (m.cmd === 'host_failure') return { ok: true };
      if (m.cmd === 'register_451') return { ok: false, error: 'no external proxy' };
      return undefined;
    },
  });
  await ext.sync();
  await ext.trigger451(1, 'https://host.example/page');
  assert.equal(ext.sentPayloads.filter((p) => p.cmd === 'register_451').length, 1);

  await ext.trigger451(2, 'https://HOST.Example./other');
  assert.equal(ext.sentPayloads.filter((p) => p.cmd === 'register_451').length, 1);

  const st = await ext.siteStatus('HOST.Example.');
  assert.equal(st.geo451, true);
});

test('a timed-out 451 registration sets neither cooldown nor geo state', async () => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => (m.cmd === 'host_failure' ? { ok: true } : undefined),
  });
  await ext.sync();

  const first = ext.trigger451(1, 'https://timeout451.example/page');
  ext.expireNativeRequests();
  await first;

  // No cooldown: the same host registers again on the next 451.
  const second = ext.trigger451(2, 'https://timeout451.example/other');
  await new Promise(setImmediate);
  assert.equal(ext.sentPayloads.filter((p) => p.cmd === 'register_451').length, 2);
  ext.expireNativeRequests();
  await second;

  const st = await ext.siteStatus('timeout451.example');
  assert.equal(st.geo451, false);
});

test('a later 200 main_frame clears the geo 451 mark', async () => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => {
      if (m.cmd === 'host_failure') return { ok: true };
      if (m.cmd === 'register_451') return { ok: false, error: 'no external proxy' };
      return undefined;
    },
  });
  await ext.sync();
  await ext.trigger451(1, 'https://geo-clear.example/page');
  assert.equal((await ext.siteStatus('geo-clear.example')).geo451, true);

  await ext.completeMainFrame(1, 'https://geo-clear.example/ok', 200);
  assert.equal((await ext.siteStatus('geo-clear.example')).geo451, false);
});

test('an ip_block main_frame failure badges that tab and the next navigation clears it', async () => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => (m.cmd === 'host_failure' ? { ok: true, failure: { reason: 'ip_block' } } : undefined),
  });
  await ext.sync();
  await ext.failMainFrame(7, 'https://ipblocked.example/page');

  assert.ok(ext.badgeHistory.some((b) => b.tabId === 7 && b.text === '!'));
  const title = ext.badgeHistory.find((b) => b.tabId === 7 && b.title);
  assert.equal(title.title, '샛길: 이 사이트는 IP 차단으로 연결되지 않습니다 (서버 필요)');

  // Sub-resources do not clear a marked tab.
  await ext.startSubFrame(7, 'https://ipblocked.example/style.css');
  assert.equal(ext.badgeHistory.some((b) => b.tabId === 7 && b.text === null), false);

  await ext.startMainFrame(7, 'https://ipblocked.example/next');
  assert.ok(ext.badgeHistory.some((b) => b.tabId === 7 && b.text === null));
  assert.ok(ext.badgeHistory.some((b) => b.tabId === 7 && b.title === '샛길'));
  const tabColors = ext.badgeHistory.filter((b) => b.tabId === 7 && 'color' in b);
  assert.equal(tabColors[tabColors.length - 1].color, '#007a51');
});

test('a main_frame navigation on a never-marked tab makes no tab-specific badge call', async () => {
  const ext = boot({ statusToken: 'test-token', respond: () => on(60501) });
  await ext.sync();
  await ext.startMainFrame(42, 'https://unmarked.example/page');
  assert.equal(ext.badgeHistory.some((b) => b.tabId === 42), false);
});

test('the mark is re-applied when the page commits and forgets the badge text', async () => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => (m.cmd === 'host_failure' ? { ok: true, failure: { reason: 'ip_block' } } : undefined),
  });
  await ext.sync();
  await ext.failMainFrame(11, 'https://commit.example/page');
  assert.equal(await ext.badgeText(11), '!');

  ext.resetTabText(11);
  assert.equal(await ext.badgeText(11), 'ON');

  await ext.fireTabUpdated(11, { status: 'complete' });
  assert.equal(await ext.badgeText(11), '!');
  assert.ok(ext.badgeHistory.filter((b) => b.tabId === 11 && b.text === '!').length >= 2);
});

test('a second complete does not re-apply a consumed mark', async () => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => (m.cmd === 'host_failure' ? { ok: true, failure: { reason: 'ip_block' } } : undefined),
  });
  await ext.sync();
  await ext.failMainFrame(14, 'https://once.example/page');
  ext.resetTabText(14);
  await ext.fireTabUpdated(14, { status: 'complete' });

  const marks = () => ext.badgeHistory.filter((b) => b.tabId === 14 && b.text === '!').length;
  const afterReapply = marks();
  assert.equal(afterReapply, 2);

  await ext.fireTabUpdated(14, { status: 'complete' });
  assert.equal(marks(), afterReapply);

  // A clear+navigation cancels the pending mark; the load complete must not re-mark.
  await ext.startMainFrame(14, 'https://once.example/next');
  assert.equal(await ext.badgeText(14), 'ON');
  await ext.fireTabUpdated(14, { status: 'complete' });
  assert.equal(await ext.badgeText(14), 'ON');
  assert.equal(marks(), afterReapply);
});

test('a main_frame navigation clears a mark after the browser reset the badge text', async () => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => (m.cmd === 'host_failure' ? { ok: true, failure: { reason: 'ip_block' } } : undefined),
  });
  await ext.sync();
  await ext.failMainFrame(15, 'https://textless.example/page');
  ext.resetTabText(15);
  assert.equal(await ext.badgeText(15), 'ON');
  assert.match(await ext.badgeTitle(15), /IP 차단/);

  await ext.startMainFrame(15, 'https://textless.example/next');
  assert.ok(ext.badgeHistory.some((b) => b.tabId === 15 && b.text === null));
  assert.ok(ext.badgeHistory.some((b) => b.tabId === 15 && b.title === '샛길'));
  const colors = ext.badgeHistory.filter((b) => b.tabId === 15 && 'color' in b);
  assert.equal(colors[colors.length - 1].color, '#007a51');
  assert.equal(await ext.badgeTitle(15), '샛길');
});

test('a tab whose title is the global title is not touched', async () => {
  const ext = boot({ statusToken: 'test-token', respond: () => on(60501) });
  await ext.sync();
  assert.equal(await ext.badgeTitle(13), '샛길');
  await ext.startMainFrame(13, 'https://plain.example/page');
  assert.equal(ext.badgeHistory.some((b) => b.tabId === 13), false);
});

test('a main_frame failure without ip_block leaves no tab badge', async () => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => (m.cmd === 'host_failure' ? { ok: true } : undefined),
  });
  await ext.sync();
  await ext.failMainFrame(8, 'https://healthy.example/page');
  assert.equal(ext.badgeHistory.some((b) => b.tabId === 8), false);
});

test('a refused 451 on a main_frame badges that tab with the 451 title', async () => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => {
      if (m.cmd === 'host_failure') return { ok: true };
      if (m.cmd === 'register_451') return { ok: false, error: 'no external proxy' };
      return undefined;
    },
  });
  await ext.sync();
  await ext.trigger451(3, 'https://geo-tab.example/page');

  assert.ok(ext.badgeHistory.some((b) => b.tabId === 3 && b.text === '!'));
  const title = ext.badgeHistory.find((b) => b.tabId === 3 && b.title);
  assert.equal(title.title, '샛길: 이 사이트가 한국 접속을 막고 있습니다 (서버 필요)');
});

test('saetgil_open_app forwards a settings target to the native host', { timeout: 5000 }, async () => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => (m.cmd === 'open_app' ? { ok: true } : undefined),
  });
  await ext.sync();
  const resp = await ext.message({ type: 'saetgil_open_app', target: 'settings' });
  assert.equal(resp.ok, true);
  assert.ok(ext.sentPayloads.some((p) => p.cmd === 'open_app' && p.target === 'settings'));
  const connection = await ext.message({ type: 'saetgil_open_app', target: 'connection' });
  assert.equal(connection.ok, true);
  assert.ok(ext.sentPayloads.some((p) => p.cmd === 'open_app' && p.target === 'connection'));
  const before = ext.sentPayloads.length;
  const rejected = await ext.message({ type: 'saetgil_open_app', target: 'quit' });
  assert.equal(rejected.ok, false);
  assert.equal(ext.sentPayloads.slice(before).some((p) => p.cmd === 'open_app'), false);
});

test('ext_ping includes manifest version on startup and native recovery, and register_451 omits ttl_secs', async () => {
  const ext = boot({ statusToken: 'test-token', respond: () => on(60501), manifestVersion: '1.0.4' });
  await ext.sync();
  const firstPing = ext.sentPayloads.find((p) => p.cmd === 'ext_ping');
  assert.equal(firstPing?.ext_version, '1.0.4');

  await ext.state(on(60501));
  await ext.state(null);
  const before = ext.sentPayloads.length;
  await ext.state(on(60502));
  const recoveryPing = ext.sentPayloads.slice(before).find((p) => p.cmd === 'ext_ping');
  assert.equal(recoveryPing?.ext_version, '1.0.4');

  const p = ext.trigger451(1, 'https://ttl451.example/page');
  await new Promise(setImmediate);
  const reg = ext.sentPayloads.find((m) => m.cmd === 'register_451');
  assert.equal(reg.host, 'ttl451.example');
  assert.equal('ttl_secs' in reg, false);
  ext.fireNative({ id: reg.id, ok: true, enabled: true });
  await p;
});

test('exit unavailable on register_451 badges tab without reload and retries after 60s cooldown', async () => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => {
      if (m.cmd === 'host_failure') return { ok: true };
      if (m.cmd === 'register_451') return { ok: false, error: 'exit unavailable' };
      return undefined;
    },
  });
  await ext.sync();
  await ext.trigger451(5, 'https://wgdown451.example/page');

  assert.equal(ext.reloadCount(), 0);
  assert.equal(ext.sentPayloads.filter((p) => p.cmd === 'register_451').length, 1);
  assert.ok(ext.badgeHistory.some((b) => b.tabId === 5 && b.text === '!'));
  const title = ext.badgeHistory.find((b) => b.tabId === 5 && b.title);
  assert.equal(title.title, '샛길: 이 사이트가 한국 접속을 막고 있습니다 (서버 필요)');
  assert.equal((await ext.siteStatus('wgdown451.example')).geo451, true);

  // Within 60s cooldown -> skipped
  ext.advanceTime(10_000);
  await ext.trigger451(6, 'https://wgdown451.example/other');
  assert.equal(ext.sentPayloads.filter((p) => p.cmd === 'register_451').length, 1);

  // Past 60s cooldown -> retries register_451
  ext.advanceTime(51_000);
  await ext.trigger451(6, 'https://wgdown451.example/other');
  assert.equal(ext.sentPayloads.filter((p) => p.cmd === 'register_451').length, 2);
});

test('ext_ping sends the build.json content hash instead of the manifest version', async () => {
  const ext = boot({ statusToken: 'test-token', respond: () => on(60501), manifestVersion: '1.0.6', buildHash: '3f2a9c01b7e4d561' });
  await ext.sync();
  const ping = ext.sentPayloads.find((p) => p.cmd === 'ext_ping');
  assert.equal(ping?.ext_version, '3f2a9c01b7e4d561');
});

test('a newer build on disk reloads the extension, once per build per 10 minutes', async () => {
  const ext = boot({ statusToken: 'test-token', respond: () => on(60501), buildHash: 'build-a' });
  await ext.sync();
  assert.equal(await ext.checkBuild(), false, 'the running build is the one on disk');
  assert.equal(ext.selfReloads(), 0);

  ext.setDiskBuild('build-b');
  await ext.sync();
  assert.equal(await ext.checkBuild(), false, 'the 30 s sync already reloaded');
  assert.equal(ext.selfReloads(), 1);
  assert.equal(ext.storageData.selfReload?.to, 'build-b');

  // The browser kept serving build-a: no reload loop, the app's notice takes over.
  await ext.sync();
  assert.equal(ext.selfReloads(), 1);
  ext.advanceTime(10 * 60 * 1000 + 1);
  assert.equal(await ext.checkBuild(), true, 'tried again after the window');
  assert.equal(ext.selfReloads(), 2);

  // Another update to a third build is not held back by the earlier attempt.
  ext.setDiskBuild('build-c');
  assert.equal(await ext.checkBuild(), true);
  assert.equal(ext.selfReloads(), 3);
});

test('an unreadable build.json or an extension without one never reloads', async () => {
  const ext = boot({ statusToken: 'test-token', respond: () => on(60501), buildHash: 'build-a' });
  await ext.sync();
  ext.setDiskBuild(null);
  assert.equal(await ext.checkBuild(), false);
  const repo = boot({ statusToken: 'test-token', respond: () => on(60501) });
  await repo.sync();
  assert.equal(await repo.checkBuild(), false);
  assert.equal(ext.selfReloads() + repo.selfReloads(), 0);
});

test('the native host coming back after an update checks for a new build', async () => {
  const ext = boot({ statusToken: 'test-token', respond: () => on(60501), buildHash: 'build-a' });
  await ext.sync();
  await ext.state(null);
  ext.setDiskBuild('build-b');
  await ext.state(on(60502));
  await ext.buildCheckSettled();
  assert.equal(ext.selfReloads(), 1, 'reloaded without waiting for the next sync');
});

test('marking a tab that was closed meanwhile leaves no unhandled rejection', async () => {
  const rejections = [];
  const onRejection = (reason) => rejections.push(reason);
  process.on('unhandledRejection', onRejection);
  try {
    const ext = boot({
      statusToken: 'test-token',
      respond: () => on(60501),
      nmReply: (m) => {
        if (m.cmd === 'host_failure') return { ok: true };
        if (m.cmd === 'register_451') return { ok: false, error: 'no external proxy' };
        return undefined;
      },
    });
    await ext.sync();
    await ext.trigger451(CLOSED_TAB, 'https://closed-tab.example/page');
    await ext.fireTabUpdated(CLOSED_TAB, { status: 'complete' });
    await ext.startMainFrame(CLOSED_TAB, 'https://closed-tab.example/next');
    await new Promise(setImmediate);
    assert.deepEqual(rejections, []);
  } finally {
    process.off('unhandledRejection', onRejection);
  }
});

test('cold start without knownStatusToken ignores HTTP /status and relies on native messaging', async () => {
  let fetchCalls = 0;
  const ext = boot({
    respond: () => {
      fetchCalls++;
      return { enabled: true, proxy_port: 61999, generation: 1, boot_id: 'evil' };
    },
  });
  await ext.sync();
  assert.equal(ext.value(), null);
  assert.equal(ext.getStatus().daemonReachable, false);
  assert.equal(fetchCalls, 0);

  // Receiving native state provides status_token and applies PAC.
  await ext.state({ enabled: true, proxy_port: 60501, generation: 1, boot_id: 'real', status_token: 'tok-1' });
  assert.match(ext.value()?.pacScript.data ?? '', /:60501;/);

  // Subsequent disconnect queries /status with challenge and rejects unsigned response.
  await ext.disconnect();
  assert.ok(fetchCalls > 0);
  assert.equal(ext.value(), null);
});

test('a same-site redirect to an "unavailable in your region" page goes through the server once', async () => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => {
      if (m.cmd === 'exit_blocked') return { ok: true, rotated: false };
      return m.cmd === 'register_451' || m.cmd === 'unregister_451' ? { ok: true } : undefined;
    },
  });
  await ext.sync();
  const from = 'https://www.peacocktv.com/';
  await ext.redirectMainFrame(7, from, 'https://www.peacocktv.com/unavailable');

  const registers = ext.sentPayloads.filter((p) => p.cmd === 'register_451');
  assert.deepEqual(registers.map((p) => p.host), ['www.peacocktv.com']);
  assert.deepEqual(ext.tabUpdates, [{ tabId: 7, url: from }]);

  // Still redirected through the server: give up instead of bouncing.
  await ext.redirectMainFrame(7, from, 'https://www.peacocktv.com/unavailable');
  assert.equal(ext.sentPayloads.filter((p) => p.cmd === 'register_451').length, 1);
  assert.ok(ext.sentPayloads.some((p) => p.cmd === 'unregister_451' && p.host === 'www.peacocktv.com'));
  assert.equal(ext.tabUpdates.length, 1);
});

const countOf = (ext, cmd) => ext.sentPayloads.filter((p) => p.cmd === cmd).length;
// A daemon that answers register_451 with `register` and never has a spare server.
const bootGeo = async (register) => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => {
      if (m.cmd === 'register_451') return register;
      if (m.cmd === 'exit_blocked') return { ok: true, rotated: false };
      return m.cmd === 'unregister_451' || m.cmd === 'host_failure' ? { ok: true } : undefined;
    },
  });
  await ext.sync();
  return ext;
};
const NO_SERVER = { ok: false, error: 'no external proxy' };

test('403 and 412 pages that refuse the country are reloaded through the server', async () => {
  // Wording as served to a Korean address on 2026-12-25.
  const pages = [
    ['https://www.ktv.jp/', 403, 'Access restricted This page is not available in your region.'],
    ['https://recochoku.jp/', 403, 'このサイトは日本国内からのアクセスに限定しています。'],
    ['https://manga.line.me/', 412, '本サービスは日本国内でのみご利用いただけます。'],
    ['https://www.animate-onlineshop.jp/', 403, '海外からのお買い物をご希望のお客様は、以下のリンクより'],
    ['https://pc.animelo.jp/', 403, "Request blocked. We can't connect to the server for this app or website at this time."],
  ];
  for (const [url, status, text] of pages) {
    const ext = await bootGeo({ ok: true });
    await ext.loadPage(3, url, status, text);
    assert.deepEqual(ext.sentPayloads.filter((p) => p.cmd === 'register_451').map((p) => p.host), [new URL(url).hostname]);
    assert.equal(ext.reloadCount(), 1, url);
  }
});

test('other pages are never sent through the server', async () => {
  const ext = await bootGeo({ ok: true });
  await ext.loadPage(3, 'https://news.example.com/', 200, 'This video is not available in your country');
  await ext.loadPage(3, 'https://shop.example.jp/gone', 404, '海外からのご注文はこちら');
  await ext.loadPage(3, 'https://app.example.com/', 403, 'You do not have permission to view this page.');
  await ext.loadPage(3, 'https://www.example.com/', 403, "Request blocked. We can't connect to the server for this app or website at this time.");
  await ext.loadPage(3, 'http://nas.local/', 403, 'not available in your region');
  assert.equal(countOf(ext, 'register_451'), 0);
  assert.equal(ext.reloadCount(), 0);
});

test('a page that still refuses through the server is not reloaded again', async () => {
  const ext = await bootGeo({ ok: true });
  const load = () => ext.loadPage(3, 'https://www.ktv.jp/', 403, 'not available in your region');
  await load();
  await load();
  assert.equal(countOf(ext, 'unregister_451'), 1);
  const asked = countOf(ext, 'register_451');
  await load();
  assert.equal(ext.reloadCount(), 1);
  assert.equal(countOf(ext, 'register_451'), asked, 'cooling down');
});

test('a radiko tab stuck on its abroad page starts over, but does not bounce', async () => {
  const ext = await bootGeo({ ok: true });
  const out = 'https://radiko.jp/#!/out';
  await ext.settleTab(4, 'https://radiko.jp/#!/top');
  assert.equal(countOf(ext, 'register_451'), 0);
  await ext.settleTab(4, out);
  await ext.settleTab(4, out);
  assert.deepEqual(ext.sentPayloads.filter((p) => p.cmd === 'register_451').map((p) => p.host), ['api.radiko.jp']);
  assert.deepEqual(ext.tabUpdates, [{ tabId: 4, url: 'https://radiko.jp/' }]);
  // radiko refuses the server too.
  await ext.loadPage(4, 'https://radiko.jp/', 200, '');
  await ext.settleTab(4, out);
  await ext.settleTab(4, out);
  assert.equal(ext.tabUpdates.length, 1);
});

test('a radiko tab opened at its abroad page with a Japanese area leaves it, even while cooling', async () => {
  const ext = await bootGeo({ ok: true });
  const out = 'https://radiko.jp/#!/out';
  // Two refusals in a row: given up and cooling.
  await ext.settleTab(4, out, 'OUT');
  await ext.loadPage(4, 'https://radiko.jp/', 200, '');
  await ext.settleTab(4, out, 'OUT');
  assert.equal(ext.tabUpdates.length, 1);
  await ext.settleTab(4, out, 'OUT');
  assert.equal(ext.tabUpdates.length, 1);
  await ext.settleTab(4, out, 'JP13');
  assert.equal(ext.tabUpdates.length, 2);
});

// Lets a pending server wait take its next step.
const step = async (ext) => {
  for (let i = 0; i < 5; i++) await new Promise(setImmediate);
  ext.fireTimer(5000);
  for (let i = 0; i < 5; i++) await new Promise(setImmediate);
};

test('radiko recovers by itself when the next server takes long to come up', async () => {
  const reply = { ok: true };
  const ext = await bootGeo(reply);
  const out = 'https://radiko.jp/#!/out';
  await ext.settleTab(4, out);
  await ext.loadPage(4, 'https://radiko.jp/', 200, '');
  // The switch the second refusal asks for is still running when the daemon stops waiting.
  Object.assign(reply, { ok: false, error: 'exit unavailable' });
  const settled = ext.settleTab(4, out);
  await step(ext);
  await step(ext);
  assert.equal(ext.tabUpdates.length, 1);
  Object.assign(reply, { ok: true, error: undefined });
  await step(ext);
  await settled;
  assert.equal(ext.tabUpdates.length, 2);
  assert.equal(countOf(ext, 'unregister_451'), 0);
});

test('a page refused while the server is still connecting reopens, unless the tab moved on', async () => {
  for (const moved of [false, true]) {
    const reply = { ok: false, error: 'exit unavailable' };
    const ext = await bootGeo(reply);
    const url = 'https://www.ktv.jp/';
    ext.moveTab(url);
    const settled = ext.loadPage(3, url, 403, 'not available in your region');
    await step(ext);
    assert.equal(ext.reloadCount(), 0);
    if (moved) ext.moveTab('https://example.com/');
    Object.assign(reply, { ok: true, error: undefined });
    await step(ext);
    await settled;
    assert.equal(ext.reloadCount(), moved ? 0 : 1);
  }
});

test('without a server radiko is flagged, and works once the server is on', async () => {
  const reply = { ...NO_SERVER };
  const ext = await bootGeo(reply);
  await ext.settleTab(4, 'https://radiko.jp/#!/out');
  assert.deepEqual(ext.tabUpdates, []);
  assert.equal(await ext.badgeText(4), '!');
  assert.equal((await ext.siteStatus('radiko.jp')).geo451, true);
  Object.assign(reply, { ok: true, error: undefined });
  await ext.settleTab(4, 'https://radiko.jp/#!/out');
  assert.deepEqual(ext.tabUpdates, [{ tabId: 4, url: 'https://radiko.jp/' }]);
});

test('a refused TVer player flags the page, other 403 requests do not', async () => {
  const ext = await bootGeo(NO_SERVER);
  await ext.triggerXhr(5, 'https://api.example.com/v1', 403, 'https://example.com');
  assert.equal(countOf(ext, 'register_451'), 0);
  await ext.triggerXhr(5, 'https://playback.api.streaks.jp/v1/projects/tver-cx/medias/ref:a', 403, 'https://tver.jp');
  assert.equal(await ext.badgeText(5), '!');
  assert.equal((await ext.siteStatus('tver.jp')).geo451, true);
});

test('ordinary and cross-site redirects are not treated as region blocks', async () => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => (m.cmd === 'register_451' ? { ok: true } : undefined),
  });
  await ext.sync();
  await ext.redirectMainFrame(8, 'https://example.com/', 'https://example.com/login');
  await ext.redirectMainFrame(8, 'https://www.hulu.com/', 'https://www.disneyplus.com/');
  await ext.redirectMainFrame(8, 'https://www.hulu.com/', 'https://help.otherbrand.com/unavailable');
  await ext.redirectMainFrame(8, 'https://example.com/unavailable', 'https://example.com/unavailable/kr');
  assert.equal(ext.sentPayloads.filter((p) => p.cmd === 'register_451').length, 0);
  assert.deepEqual(ext.tabUpdates, []);
});

test('a region-block redirect without a server marks the tab and does not loop', async () => {
  const ext = boot({
    statusToken: 'test-token',
    respond: () => on(60501),
    nmReply: (m) => (m.cmd === 'register_451' ? { ok: false, error: 'no external proxy' } : undefined),
  });
  await ext.sync();
  await ext.redirectMainFrame(9, 'https://www.peacocktv.com/', 'https://www.peacocktv.com/geo-blocked?country=KR');
  assert.equal(ext.sentPayloads.filter((p) => p.cmd === 'register_451').length, 1);
  assert.deepEqual(ext.tabUpdates, []);
  assert.ok(ext.badgeHistory.some((b) => b.tabId === 9 && b.text === '!'));
  // Cooling down: the next redirect does not ask again.
  await ext.redirectMainFrame(9, 'https://www.peacocktv.com/', 'https://www.peacocktv.com/geo-blocked?country=KR');
  assert.equal(ext.sentPayloads.filter((p) => p.cmd === 'register_451').length, 1);
});
