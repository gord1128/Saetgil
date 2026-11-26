const assert = require('node:assert/strict');
const fs = require('node:fs');
const test = require('node:test');
const vm = require('node:vm');

const script = fs.readFileSync(`${__dirname}/../background.js`, 'utf8');
const off = { enabled: false, proxy_port: 0, generation: 0 };
const on = (port) => ({ enabled: true, proxy_port: port, generation: 1 });
const pac = (data) => ({ mode: 'pac_script', pacScript: { data } });

function boot({ value = null, respond = () => null, pingReply, setError = false } = {}) {
  const event = () => ({ addListener(fn) { this.fire = fn; } });
  const messages = [];
  const timers = new Map();
  let nextTimer = 0;
  const native = {
    onMessage: event(), onDisconnect: event(),
    postMessage(message) {
      messages.push(message.cmd);
      if (message.cmd === 'ext_ping' && pingReply !== undefined) {
        queueMicrotask(() => native.onMessage.fire(pingReply));
      }
    },
  };
  const runtime = { connectNative: () => native, onInstalled: event(), onStartup: event(), onMessage: event() };
  const mutations = [];
  const context = vm.createContext({
    chrome: {
      runtime,
      proxy: { settings: {
        clear(_options, done) { mutations.push('clear'); value = null; done(); },
        set({ value: next }, done) {
          mutations.push(next.mode);
          if (setError && next.mode === 'pac_script') runtime.lastError = { message: 'settings unavailable' };
          else value = next;
          done();
          delete runtime.lastError;
        },
      } },
      alarms: { create() {}, onAlarm: event() },
      tabs: { onRemoved: event() },
      webRequest: { onCompleted: event(), onHeadersReceived: event(), onErrorOccurred: event() },
    },
    fetch: async () => { const body = await respond(); return { ok: body !== null, json: async () => body }; },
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
    disconnect: async () => { native.onDisconnect.fire(); await vm.runInContext('stateApplyChain', context); },
    value: () => value,
    mutations,
    messages,
    expireNativeRequests() {
      for (const [id, { fn, delay }] of timers) {
        if (delay !== 3000) continue;
        timers.delete(id);
        fn();
      }
    },
    allowSet: () => { setError = false; },
  };
}

test('fresh worker clears a persisted PAC when daemon is offline or disabled', async () => {
  for (const body of [null, off]) {
    const ext = boot({ value: pac('old'), respond: () => body });
    await ext.sync();
    assert.equal(ext.value(), null);
    await ext.sync();
    assert.deepEqual(ext.mutations, ['clear']);
  }
});

test('daemon offline and recovery events clear and replace the PAC immediately', async () => {
  const ext = boot({ respond: () => on(60501) });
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

test('an in-flight HTTP response cannot restore PAC after a newer offline event', async () => {
  let finish;
  const ext = boot({ respond: () => new Promise((resolve) => { finish = resolve; }) });
  const pending = ext.sync();
  await ext.state(null);
  finish(on(60501));
  await pending;
  assert.equal(ext.value(), null);
});

test('failed PAC installation is cleared and retried for the same daemon state', async () => {
  const ext = boot({ value: pac('old'), respond: () => on(60501), setError: true });
  await ext.sync();
  assert.equal(ext.value(), null);
  ext.allowSet();
  await ext.sync();
  assert.match(ext.value().pacScript.data, /:60501;/);
});

test('native messaging host disconnect clears the currently applied PAC', async () => {
  const ext = boot();
  await ext.sync();
  await ext.state(on(60501));
  assert.match(ext.value().pacScript.data, /:60501;/);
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
  const ext = boot({ respond: () => on(60501) });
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
  const ext = boot({ respond: () => {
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
