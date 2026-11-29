'use strict';
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { runInNewContext } = require('node:vm');
const page = readFileSync(process.argv[2], 'utf8');
const source = page.match(/<script>([\s\S]*?)<\/script>/)[1];
const url = page.match(/data-url="(cca:[^"]+)"/)[1].replaceAll('&amp;', '&');
const calls = [];
const status = {};
let click;
let receive;
const parent = { postMessage: message => calls.push(message) };
const button = { dataset: { url }, addEventListener: (_, fn) => { click = fn; } };
const window = { parent, addEventListener: (_, fn) => { receive = fn; } };
const document = { getElementById: () => status, querySelectorAll: () => [button] };
runInNewContext(source, { window, document });
assert.deepEqual(calls.map(m => m.method), ['ui/initialize']);
const initialized = { jsonrpc: '2.0', id: 1, result: { protocolVersion: '2026-01-26' } };
receive({ source: {}, data: initialized });
click();
assert.equal(calls.length, 1);
assert.match(status.textContent, /预览并确认/);
receive({ source: parent, data: initialized });
receive({ source: parent, data: { jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: {
  structuredContent: { url: 'https://other.invalid' }
} } });
assert.deepEqual(calls.map(m => m.method), ['ui/initialize', 'ui/notifications/initialized']);
click();
assert.equal(calls[2].method, 'ui/open-link');
assert.equal(calls[2].params.url, url);
assert.match(url, /^cca:\/\/portal\?flavor=North_1&portal=my-portal&app=(codex|claude)&action=switch_official$/);
receive({ source: parent, data: { jsonrpc: '2.0', id: calls[2].id, result: { isError: true } } });
assert.match(status.textContent, /接口配置/);

// Verify both generations against the protocol module shipped next to each view.
const { join, dirname } = require('node:path');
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
