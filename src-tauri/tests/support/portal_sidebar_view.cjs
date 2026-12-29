'use strict';
const { exportedScheme } = require('./desktop_scheme.cjs');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { runInNewContext } = require('node:vm');
const { join, dirname } = require('node:path');
const page = readFileSync(process.argv[2], 'utf8');
const source = page.match(/<script>([\s\S]*?)<\/script>/)[1];
const catalog = require(join(dirname(process.argv[2]), 'catalog.json'));
const uriFor = raw => raw.replaceAll('&amp;', '&');
const links = Array.from(page.matchAll(/<button type="button" data-url="([^"]+)"/g), match => uriFor(match[1]));
const isCodex = catalog.client === 'codex';

function mount() {
  const calls = [], timers = new Map();
  const parent = { postMessage: message => calls.push(message) };
  const status = {};
  const control = url => ({
    dataset: { url }, addEventListener(type, fn) { assert.equal(type, 'click'); this.click = fn; },
  });
  const buttons = links.map(control);
  const preview = isCodex ? control() : null;
  const savedPreview = isCodex ? control() : null;
  const document = {
    getElementById(id) { return ({ 'official-preview': preview, 'saved-provider-preview': savedPreview, status })[id]; },
    querySelectorAll: () => buttons,
  };
  let receive, time = 100;
  const window = { parent, addEventListener: (_, fn) => { receive = fn; },
    setTimeout(fn, ms) { assert.equal(ms, 15000); timers.set(1, fn); return 1; },
    clearTimeout: id => timers.delete(id),
  };
  runInNewContext(source, { window, document, performance: { now: () => time } });
  const deliver = (data, peer = parent) => receive({ source: peer, data: { jsonrpc: '2.0', ...data } });
  function init(hostCapabilities, peer) {
    deliver({ id: 1, result: { protocolVersion: '2026-01-26', hostCapabilities } }, peer);
  }
  const gesture = (detail = 1) => preview.click({ isTrusted: true, detail });
  return { calls, buttons, status, preview, savedPreview, deliver, init, gesture, timers, advance: ms => { time += ms; } };
}

const { calls, buttons, status, preview, savedPreview, deliver, init, gesture, timers, advance } = mount();
assert.deepEqual(calls.map(m => m.method), ['ui/initialize']);
assert.equal(calls[0].params.appInfo.version, catalog.version);
assert.equal(calls[0].params.protocolVersion, '2026-01-26');
const web = buttons.find(button => button.dataset.url.startsWith('https://'));
init({ serverTools: {} }, {});
web.click();
assert.equal(calls.length, 1);
assert.match(status.textContent, /预览并确认/);
if (isCodex) gesture();
assert.equal(calls.length, 1);
init({ serverTools: {} });
deliver({ method: 'ui/notifications/tool-result', params: {
  structuredContent: { url: 'https://other.invalid', action: 'switch_official' }
} });
assert.deepEqual(calls.map(m => m.method), ['ui/initialize', 'ui/notifications/initialized']);
web.click();
assert.equal(calls[2].method, 'ui/open-link');
assert.equal(calls[2].params.url, web.dataset.url);

if (isCodex) {
  // Both switch actions operate independently of the account-status UI.
  assert.match(page, /<button type="button" id="official-preview">/);
  assert.match(page, /<button type="button" id="saved-provider-preview">/);
  assert.doesNotMatch(page, /action=switch_(official|saved_provider)|id="account-status"/);
  assert.match(catalog.officialPreviewUrl, /&app=codex&action=switch_official$/);
  assert.match(catalog.savedProviderPreviewUrl, /&app=codex&action=switch_saved_provider$/);
  function lastPreview(name = 'open_codex_official_preview') {
    const { method, params, id } = calls.at(-1);
    assert.equal(method, 'tools/call');
    assert.deepEqual(JSON.parse(JSON.stringify(params)), { name, arguments: {} });
    return id;
  }
  const dispatched = { _meta: { 'cca/officialPreview': 'dispatched' } };
  preview.click({ isTrusted: false, detail: 0 });
  assert.equal(calls.length, 3);
  gesture();
  const first = lastPreview();
  savedPreview.click({ isTrusted: true, detail: 1 });
  assert.equal(calls.length, 4); // A saved-provider request cannot replace an in-flight official request.
  deliver({ id: first, result: dispatched }, {});
  gesture();
  assert.equal(calls.length, 4);
  deliver({ id: first, result: { _meta: { 'cca/statusPage': 'dispatched' } } });
  assert.match(status.textContent, /未能打开/);
  assert.equal(calls.length, 4);
  gesture();
  deliver({ id: lastPreview(), result: { isError: true, ...dispatched } });
  assert.match(status.textContent, /未能打开/);
  gesture();
  const expired = lastPreview();
  timers.get(1)();
  gesture();
  const fresh = lastPreview();
  deliver({ id: expired, result: dispatched });
  assert.match(status.textContent, /正在请求/);
  advance(15001);
  deliver({ id: fresh, result: dispatched });
  assert.match(status.textContent, /尚未收到/);
  gesture(0); // Keyboard activation.
  deliver({ id: lastPreview(), result: dispatched });
  assert.match(status.textContent, /已请求打开.*预览.*确认/);
  gesture(2); // A second pointer click may arrive after its first response.
  assert.equal(calls.filter(x => x.method === 'tools/call').length, 5);
  savedPreview.click({ isTrusted: false, detail: 0 });
  assert.equal(calls.filter(x => x.method === 'tools/call').length, 5);
  savedPreview.click({ isTrusted: true, detail: 0 }); // Keyboard activation.
  const savedId = lastPreview('open_codex_saved_provider_preview');
  deliver({ id: savedId, result: dispatched });
  assert.match(status.textContent, /未能打开.*已保存/);
  savedPreview.click({ isTrusted: true, detail: 1 });
  deliver({ id: lastPreview('open_codex_saved_provider_preview'), result: { _meta: { 'cca/savedProviderPreview': 'dispatched' } } });
  assert.match(status.textContent, /已请求打开.*已保存.*预览.*确认/);
  assert.equal(calls.filter(x => x.method === 'ui/open-link').length, 1); // HTTPS only.

  const unsupported = mount();
  unsupported.init({});
  unsupported.gesture();
  assert.equal(unsupported.calls.length, 2);
  assert.match(unsupported.status.textContent, /检查扩展和本机入口组件/);
} else {
  assert.doesNotMatch(page, /open_codex_(official|saved_provider)_preview|id="(official|saved-provider)-preview"/);
  const official = buttons.find(button => button.dataset.url.includes('action=switch_official'));
  const click = button => button.click({ isTrusted: true, detail: 1 });
  const saved = buttons.find(button => button.dataset.url.endsWith('action=switch_saved_provider'));
  click(official);
  const sent = calls.length;
  click(official);
  click(saved);
  assert.equal(calls.length, sent, 'only one local request can await a host receipt');
  assert.equal(calls.at(-1).method, 'ui/open-link');
  const scheme = exportedScheme;
  assert.equal(calls.at(-1).params.url, scheme + '://portal?flavor=North_1&portal=my-portal&app=claude&action=switch_official');
  deliver({ id: calls.at(-1).id, result: { isError: true } });
  assert.match(status.textContent, /检查扩展和本机入口组件/);
  click(saved);
  assert.equal(calls.at(-1).method, 'ui/open-link');
  assert.equal(calls.at(-1).params.url, scheme + '://portal?flavor=North_1&portal=my-portal&app=claude&action=switch_saved_provider');
  deliver({ id: calls.at(-1).id, result: { isError: true } });
  assert.match(status.textContent, /在本机预览并确认/);
  const afterFailure = calls.length;
  saved.click({ isTrusted: false, detail: 1 });
  official.click({ isTrusted: true, detail: 2 });
  assert.equal(calls.length, afterFailure);
  click(saved);
  const stale = calls.at(-1).id;
  assert.equal(timers.size, 1);
  advance(15000);
  deliver({ id: stale, result: {} });
  assert.match(status.textContent, /尚未收到/);
  click(official);
  const live = calls.at(-1).id;
  deliver({ id: stale, result: {} });
  deliver({ id: live, result: {} }, {});
  deliver({ id: live, method: 'ui/notifications/tool-result' });
  click(saved);
  assert.equal(calls.at(-1).id, live);
  deliver({ id: live, result: {} });
  assert.match(status.textContent, /已请求打开/);
  assert.equal(timers.size, 0);
  click(saved);
  const late = calls.at(-1).id;
  advance(15000);
  timers.get(1)();
  deliver({ id: late, result: {} });
  assert.match(status.textContent, /尚未收到/);
  click(official);
  assert.notEqual(calls.at(-1).id, late);
  deliver({ id: calls.at(-1).id, error: { code: -1 } });
  assert.match(status.textContent, /宿主未能打开入口/);
}

// Verify both generations against the protocol module shipped next to each view.
const { createSession } = require(join(dirname(process.argv[2]), 'catalog.cjs'));
const dispatch = createSession();
const uri = 'ui://cca-portal/catalog.html';
const modernMeta = {
  'io.modelcontextprotocol/protocolVersion': '2026-07-28',
  'io.modelcontextprotocol/clientCapabilities': {},
};
function request(method, params = {}, modern = true) {
  return dispatch({ jsonrpc: '2.0', id: 1, method, params: modern ? { ...params, _meta: modernMeta } : params });
}
const reads = [
  ['tools/list', {}], ['resources/list', {}], ['resources/read', { uri }], ['resources/templates/list', {}],
];
for (const [method, params] of [['server/discover', {}], ...reads]) {
  const { result } = request(method, params);
  assert.equal(result.ttlMs, 60000, method);
  assert.equal(result.cacheScope, 'public', method);
  assert.equal(result.resultType, 'complete', method);
}
const call = request('tools/call', { name: 'open_portal', arguments: {} }).result;
assert.ok(call.content);
assert.equal(call.ttlMs, undefined);
assert.equal(call.cacheScope, undefined);
for (const method of ['ping', 'initialize', 'logging/setLevel']) {
  assert.equal(request(method).error.code, -32601, method);
}
assert.deepEqual(request('ping', {}, false).result, {});
const legacy = request('initialize', { protocolVersion: '2025-11-25', capabilities: {}, clientInfo: { name: 'test', version: '1' } }, false);
assert.equal(legacy.result.protocolVersion, '2025-11-25');
dispatch({ jsonrpc: '2.0', method: 'notifications/initialized' });
for (const [method, params] of reads) {
  const { result } = request(method, params, false);
  assert.ok(result, method);
  for (const key of ['ttlMs', 'cacheScope', 'resultType']) assert.equal(result[key], undefined, method);
}
assert.equal(request('server/discover', {}, false).error.code, -32601);
