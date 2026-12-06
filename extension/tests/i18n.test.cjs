const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');
const vm = require('node:vm');

const extDir = path.resolve(__dirname, '..');
const koPath = path.join(extDir, '_locales/ko/messages.json');
const enPath = path.join(extDir, '_locales/en/messages.json');
const hangulRe = /[\uAC00-\uD7A3\u3130-\u318F]/;

function loadMessages(filePath) {
  return JSON.parse(fs.readFileSync(filePath, 'utf8'));
}

function makeTranslator(messages) {
  return (key, substitutions) => {
    const entry = messages[key];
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
    for (let i = 0; i < subs.length; i++) {
      out = out.replace(new RegExp(`\\$${i + 1}`, 'g'), String(subs[i]));
    }
    return out;
  };
}

test('ko and en messages.json exist with identical keys, valid placeholders, and no Hangul in en', () => {
  const ko = loadMessages(koPath);
  const en = loadMessages(enPath);

  const koKeys = Object.keys(ko).sort();
  const enKeys = Object.keys(en).sort();
  assert.deepEqual(enKeys, koKeys);
  assert.ok(koKeys.length > 0);

  for (const key of koKeys) {
    assert.equal(typeof ko[key].message, 'string');
    assert.ok(ko[key].message.trim().length > 0, `ko.${key} must be non-empty`);
    assert.equal(typeof en[key].message, 'string');
    assert.ok(en[key].message.trim().length > 0, `en.${key} must be non-empty`);
    assert.equal(hangulRe.test(en[key].message), false, `en.${key} must not contain Hangul`);

    const koPh = Object.keys(ko[key].placeholders || {}).sort();
    const enPh = Object.keys(en[key].placeholders || {}).sort();
    assert.deepEqual(enPh, koPh, `placeholder mismatch for ${key}`);
  }
});

test('manifest, popup, and background reference only existing keys and contain no hardcoded Hangul', () => {
  const ko = loadMessages(koPath);
  const en = loadMessages(enPath);
  const manifestRaw = fs.readFileSync(path.join(extDir, 'manifest.json'), 'utf8');
  const manifest = JSON.parse(manifestRaw);

  assert.equal(manifest.default_locale, 'en');
  assert.equal(hangulRe.test(manifestRaw), false, 'manifest.json must not contain Hangul');

  const referenced = new Set();
  for (const m of manifestRaw.matchAll(/__MSG_([A-Za-z0-9_]+)__/g)) {
    referenced.add(m[1]);
  }

  const popupHtml = fs.readFileSync(path.join(extDir, 'popup.html'), 'utf8');
  assert.equal(hangulRe.test(popupHtml), false, 'popup.html must not contain Hangul');
  for (const m of popupHtml.matchAll(/data-i18n(?:-[a-z-]+)?="([A-Za-z0-9_]+)"/g)) {
    referenced.add(m[1]);
  }

  for (const file of ['popup.js', 'popup-text.js', 'background.js']) {
    const src = fs.readFileSync(path.join(extDir, file), 'utf8');
    assert.equal(hangulRe.test(src), false, `${file} must not contain Hangul`);
    for (const m of src.matchAll(/\b(?:t|getMessage)\(\s*["']([A-Za-z0-9_]+)["']/g)) {
      referenced.add(m[1]);
    }
  }

  assert.ok(referenced.size > 0);
  for (const key of referenced) {
    assert.ok(Object.hasOwn(ko, key), `Missing ko key: ${key}`);
    assert.ok(Object.hasOwn(en, key), `Missing en key: ${key}`);
  }
});

test('SaetgilPopupText renders English copy with singular/plural excluded counts', () => {
  const en = loadMessages(enPath);
  const enTranslator = makeTranslator(en);
  const script = fs.readFileSync(path.join(extDir, 'popup-text.js'), 'utf8');
  const context = vm.createContext({});
  vm.runInContext(script, context);
  const { connectionBlock, siteBlock } = context.SaetgilPopupText.create(enTranslator);

  const plain = (value) => JSON.parse(JSON.stringify(value));
  const base = {
    active: true,
    daemonReachable: true,
    proxyConflict: false,
    nmConnected: true,
    statusPort: 43127,
    bypassCount: 3,
  };

  assert.deepEqual(plain(connectionBlock(base)), {
    tone: 'ok',
    title: 'Saetgil Connected',
    rows: [
      ['Connection', 'Native Host'],
      ['Port', '43127'],
      ['Excluded', '3 domains'],
    ],
  });

  const single = plain(connectionBlock({ ...base, bypassCount: 1 }));
  assert.deepEqual(single.rows[2], ['Excluded', '1 domain']);

  const zero = plain(connectionBlock({ ...base, bypassCount: 0 }));
  assert.deepEqual(zero.rows[2], ['Excluded', '0 domains']);

  const site = plain(siteBlock('libgen.is', { ipBlock: true, geo451: false }, base));
  assert.deepEqual(site, {
    tone: 'warn',
    title: 'This Site: IP Blocked',
    subtitle: 'libgen.is · Server required',
    needsServer: true,
  });

  assert.equal(hangulRe.test(JSON.stringify({ single, zero, site })), false);
});
