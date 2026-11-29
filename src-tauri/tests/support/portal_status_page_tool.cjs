'use strict';
const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const { createHash } = require('node:crypto');
const { appendFileSync } = require('node:fs');
const { join, resolve } = require('node:path');

const server = resolve(process.argv[2]);
const catalog = require(join(server, 'catalog.json'));
const api = require(join(server, 'navigation.cjs'));
const { createNavigation } = api;
const status = { field: 'accountStatusUrl', action: 'account_status', name: 'open_codex_status_page', receipt: 'cca/statusPage' };
const official = { field: 'officialPreviewUrl', action: 'switch_official', name: 'open_codex_official_preview', receipt: 'cca/officialPreview' };

function route(spec, target, check, dispatch, platform = 'win32') {
  return createNavigation(spec, check, dispatch, platform).find(r => r.tool.name === target.name);
}

async function fixedRoute(target) {
  const other = target === status ? official : status;
  const url = catalog[target.field];
  assert.ok(url.endsWith('&app=codex&action=' + target.action));
  for (const invalid of [
    url.replace('app=codex', 'app=claude'), url.replace(target.action, other.action),
    url + '&extra=1', url + '\n', url.replace('cca://', 'https://'),
    url.replace('portal=', 'portal=other'), url.replace('flavor=', 'flavor=x%26'),
    url.replace('flavor=', 'flavor=other'), null,
  ]) {
    assert.equal(route({ ...catalog, [target.field]: invalid }, target), undefined);
  }
  for (const change of [{ name: 'other' }, { bridgeId: 'wrong' }, { client: 'claude' }]) {
    assert.equal(route({ ...catalog, ...change }, target), undefined);
  }
  const bridgeId = 'cca-portal-' + createHash('sha256').update('Community\0a').digest('hex').slice(0, 24);
  assert.equal(route({ ...catalog, bridgeId, name: bridgeId + '-sidebar',
    [target.field]: 'cca://portal?flavor=Community&portal=a&app=codex&action=' + target.action }, target), undefined);
  assert.equal(route(catalog, target, null, null, 'unknown'), undefined);
  for (const platform of ['darwin', 'linux']) {
    const calls = [];
    const local = route(catalog, target, async () => true, (...args) => calls.push(args), platform);
    if (target === official) {
      assert.equal(await local.open(), 'dispatched');
      assert.deepEqual(calls, [[url, platform]]);
    } else assert.equal(local, undefined);
  }

  // A partially configured portal exposes exactly the one permitted route.
  assert.deepEqual(createNavigation({ ...catalog, [other.field]: null }, null, null, 'win32')
    .map(r => r.tool.name), [target.name]);
  let finishPairing;
  const authenticated = new Promise(resolvePairing => { finishPairing = resolvePairing; });
  const called = [];
  const page = route(catalog, target, async id => { called.push(id); await authenticated; return true; },
    async fixed => { called.push(fixed); });
  const first = page.open();
  assert.equal(await page.open(), 'busy');
  assert.deepEqual(called, [catalog.bridgeId]);
  finishPairing();
  assert.equal(await first, 'dispatched');
  assert.equal(await page.open(), 'busy');
  assert.deepEqual(called, [catalog.bridgeId, url]);
  for (const check of [async () => false, async () => { throw Error('private filesystem message'); }]) {
    let dispatchCount = 0;
    assert.equal(await route(catalog, target, check, () => { dispatchCount++; }).open(), 'unavailable');
    assert.equal(dispatchCount, 0);
  }
  let paired = 0;
  const failure = route(catalog, target, () => { paired++; return true; }, () => { throw Error('private shell error'); });
  assert.equal(await failure.open(), 'unavailable');
  assert.equal(await failure.open(), 'unavailable');
  assert.equal(paired, 2);
}

function instrumentedServer(target) {
  let checks = 0, dispatches = 0;
  api.createNavigation = spec => createNavigation(spec, async id => {
    assert.equal(id, catalog.bridgeId);
    checks++;
    return true;
  }, async fixed => {
    assert.equal(fixed, catalog[target.field]);
    dispatches++;
  }, 'win32');
  process.once('beforeExit', () => {
    assert.equal(checks, 1);
    assert.equal(dispatches, 1);
  });
  require(join(server, 'stdio.cjs'));
}

function stdio(target) {
  const name = target.name;
  const meta = { 'io.modelcontextprotocol/protocolVersion': '2026-07-28', 'io.modelcontextprotocol/clientCapabilities': {} };
  const requests = [];
  const frame = (method, params) => {
    const id = requests.length + 1;
    requests.push({ jsonrpc: '2.0', id, method, params });
    return id;
  };
  const preinit = frame('tools/call', { name, arguments: {} });
  const list = frame('tools/list', { _meta: meta });
  const invalid = [{ url: catalog[target.field] }, { command: 'open' }, { client: 'claude' }, { intent: 'refresh' },
    { action: 'confirm' }, { confirmation: 'fixture-ticket' }, false, null, [], '']
    .map(args => frame('tools/call', { name, arguments: args, _meta: meta }));
  const rejected = ['switch_official', 'confirm_connection_switch', 'discard_connection_import']
    .map(name => frame('tools/call', { name, arguments: {}, _meta: meta }));
  const first = frame('tools/call', { name, _meta: meta });
  const second = frame('tools/call', { name, arguments: {}, _meta: meta });
  const proc = spawnSync(process.execPath, [__filename, server, 'instrumented-stdio', name], {
    windowsHide: true, encoding: 'utf8', input: requests.map(value => JSON.stringify(value)).join('\n') + '\n', timeout: 10000,
  });
  assert.equal(proc.status, 0, proc.stderr);
  const responses = new Map(proc.stdout.trim().split('\n').map(line => { const m = JSON.parse(line); return [m.id, m]; }));
  assert.equal(responses.size, requests.length);
  assert.equal(responses.get(preinit).error.code, -32600);
  const descriptor = responses.get(list).result.tools.find(t => t.name === name);
  assert.deepEqual(descriptor._meta.ui.visibility, ['app']);
  assert.deepEqual(descriptor.inputSchema, { type: 'object', properties: {}, additionalProperties: false });
  assert.equal(descriptor.annotations.readOnlyHint, false);
  for (const id of [...invalid, ...rejected]) assert.equal(responses.get(id).error.code, -32602);
  for (const id of [first, second]) {
    const result = responses.get(id).result;
    assert.deepEqual(result.content, []);
    assert.equal(result.resultType, 'complete');
    assert.ok(!('ttlMs' in result));
  }
  assert.equal(responses.get(first).result._meta[target.receipt], 'dispatched');
  assert.equal(responses.get(second).result._meta[target.receipt], 'busy');
  assert.equal(responses.get(second).result.isError, true);
}

// Pair over the production authenticated pipe. Only the final OS operation is replaced.
function signedPipeServer(receipt) {
  api.createNavigation = (spec, hasLiveManager) => createNavigation(spec, hasLiveManager, async url => {
    assert.ok(url === catalog.accountStatusUrl || url === catalog.officialPreviewUrl);
    appendFileSync(receipt, url === catalog.accountStatusUrl ? 'dispatched\n' : 'preview\n');
  }, 'win32');
  require(join(server, 'stdio.cjs'));
}

async function run() {
  for (const target of [status, official]) {
    await fixedRoute(target);
    stdio(target);
  }
}
if (process.argv[3] === 'signed-pipe-stdio') signedPipeServer(process.argv[4]);
else if (process.argv[3] === 'instrumented-stdio') instrumentedServer(process.argv[4] === official.name ? official : status);
else run().catch(err => { console.error(err); process.exitCode = 1; });
