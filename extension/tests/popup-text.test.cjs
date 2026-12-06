const assert = require('node:assert/strict');
const fs = require('node:fs');
const test = require('node:test');
const vm = require('node:vm');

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

const script = fs.readFileSync(`${__dirname}/../popup-text.js`, 'utf8');
const context = vm.createContext({});
vm.runInContext(script, context);
const { connectionBlock, siteBlock } = context.SaetgilPopupText.create(koTranslator);

// Objects created inside the VM use another realm's prototypes.
const plain = (value) => JSON.parse(JSON.stringify(value));

const base = {
  active: true,
  daemonReachable: true,
  proxyConflict: false,
  nmConnected: true,
  statusPort: 43127,
  bypassCount: 3,
};

test('a healthy connection shows the native host, port, and bypass count', () => {
  assert.deepEqual(plain(connectionBlock(base)), {
    tone: 'ok',
    title: '샛길 연결됨',
    rows: [
      ['연결', '네이티브 호스트'],
      ['포트', '43127'],
      ['제외', '도메인 3개'],
    ],
  });
});

test('missing native host falls back to HTTP and a zero port shows a dash', () => {
  const block = plain(connectionBlock({ ...base, nmConnected: false, statusPort: 0 }));
  assert.equal(block.tone, 'ok');
  assert.deepEqual(block.rows, [
    ['연결', 'HTTP 폴백'],
    ['포트', '-'],
    ['제외', '도메인 3개'],
  ]);
});

test('proxy conflict is a warning with its own title', () => {
  const block = plain(connectionBlock({ ...base, proxyConflict: true }));
  assert.equal(block.tone, 'warn');
  assert.equal(block.title, '다른 프록시 확장과 충돌');
});

test('an unreachable daemon is an error', () => {
  const block = plain(connectionBlock({ ...base, daemonReachable: false }));
  assert.equal(block.tone, 'err');
  assert.equal(block.title, '응답 없음');
});

test('a disconnected extension is off, not an error', () => {
  const block = plain(connectionBlock({ ...base, active: false }));
  assert.equal(block.tone, 'off');
  assert.equal(block.title, '연결 해제됨');
});

test('a missing status reply is an error', () => {
  const block = plain(connectionBlock(null));
  assert.equal(block.tone, 'err');
  assert.equal(block.title, '응답 없음');
});

test('an IP-blocked site warns with the host and offers to turn on a server', () => {
  assert.deepEqual(plain(siteBlock('libgen.is', { ipBlock: true, geo451: false }, base)), {
    tone: 'warn',
    title: '이 사이트: IP 차단',
    subtitle: 'libgen.is · 서버 경유 필요',
    needsServer: true,
  });
});

test('a 451 site warns with its own title and the same offer', () => {
  assert.deepEqual(plain(siteBlock('libgen.is', { ipBlock: false, geo451: true }, base)), {
    tone: 'warn',
    title: '이 사이트: 접속 제한',
    subtitle: 'libgen.is · 서버 경유 필요',
    needsServer: true,
  });
});

test('a healthy site shows the host, no warning and no server offer', () => {
  assert.deepEqual(plain(siteBlock('example.com', { ipBlock: false, geo451: false }, base)), {
    tone: 'ok',
    title: '이 사이트: 정상',
    subtitle: 'example.com',
    needsServer: false,
  });
});

test('a tab without a site hides the site block', () => {
  assert.equal(siteBlock('', { ipBlock: true, geo451: false }, base), null);
  assert.equal(siteBlock(null, null, base), null);
});

test('the site block hides whenever 샛길 itself is not working', () => {
  const site = { ipBlock: false, geo451: false };
  assert.equal(siteBlock('example.com', site, { ...base, active: false }), null);
  assert.equal(siteBlock('example.com', site, { ...base, daemonReachable: false }), null);
  assert.equal(siteBlock('example.com', site, { ...base, proxyConflict: true }), null);
  assert.equal(siteBlock('example.com', site, undefined), null);
});