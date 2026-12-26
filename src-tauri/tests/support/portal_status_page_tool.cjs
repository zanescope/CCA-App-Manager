'use strict';
const { desktop, component } = require('./desktop_scheme.cjs');
const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const { createHash } = require('node:crypto');
const { appendFileSync } = require('node:fs');
const { join, resolve } = require('node:path');

const server = resolve(process.argv[2]);
const exported = require(join(server, 'catalog.json'));
const api = require(join(server, 'navigation.cjs'));
const { createNavigation } = api;
const status = { field: 'accountStatusUrl', action: 'account_status', name: 'open_codex_status_page', receipt: 'cca/statusPage' };
const official = { field: 'officialPreviewUrl', action: 'switch_official', name: 'open_codex_official_preview', receipt: 'cca/officialPreview' };
const saved = { field: 'savedProviderPreviewUrl', action: 'switch_saved_provider', name: 'open_codex_saved_provider_preview', receipt: 'cca/savedProviderPreview' };
const targets = [status, official, saved];

// Run both delivery policies on every CI host. Keep the signed pipe test on
// the actual unmodified package, including its macOS manager URLs.
function catalogFor(platform, input = exported) {
  const scheme = platform === 'darwin' ? desktop : component;
  const spec = { ...input };
  for (const { field } of targets) {
    if (!(field in spec)) continue;
    const current = spec[field].split(':', 1)[0];
    assert.ok(current === desktop || current === component);
    spec[field] = scheme + spec[field].slice(current.length);
  }
  return spec;
}
const catalog = catalogFor('win32');
assert.deepEqual(exported, catalogFor(process.platform));

function route(spec, target, dispatch, platform = 'win32') {
  return createNavigation(spec, dispatch, platform).find(r => r.tool.name === target.name);
}

async function fixedRoute(target) {
  const others = targets.filter(candidate => candidate !== target);
  const url = catalog[target.field];
  const macURL = catalogFor('darwin')[target.field];
  assert.ok(url.endsWith('&app=codex&action=' + target.action));
  for (const invalid of [
    url.replace('app=codex', 'app=claude'), ...others.map(other => url.replace(target.action, other.action)),
    url + '&extra=1', url + '\n', url.replace(component + '://', 'https://'),
    url.replace(component + '://', desktop + '://'),
    url.replace(component + '://', 'wrong-edition://'), url.replace('portal?', 'switch-mode?'),
    url.replace('portal=', 'portal=other'), url.replace('flavor=', 'flavor=x%26'),
    url.replace('flavor=', 'flavor=other'), null,
  ]) {
    assert.equal(route({ ...catalog, [target.field]: invalid }, target), undefined);
    if (invalid !== macURL) {
      assert.equal(route({ ...catalog, [target.field]: invalid }, target, null, 'darwin'), undefined);
    }
  }
  for (const change of [{ name: 'other' }, { bridgeId: 'wrong' }, { client: 'claude' }]) {
    assert.equal(route({ ...catalog, ...change }, target), undefined);
  }
  const reservedId = require('../../../compatibility/policy.json').flavorId.toUpperCase();
  const bridgeId = 'cca-portal-' + createHash('sha256').update(reservedId + '\0a').digest('hex').slice(0, 24);
  assert.equal(route({ ...catalog, bridgeId, name: bridgeId + '-sidebar',
    [target.field]: component + '://portal?flavor=' + reservedId + '&portal=a&app=codex&action=' + target.action }, target), undefined);
  assert.equal(route(catalog, target, null, 'unknown'), undefined);
  for (const change of [{ name: 'other' }, { bridgeId: 'wrong' }, { client: 'claude' }]) {
    assert.equal(route({ ...catalogFor('darwin'), ...change }, target, null, 'darwin'), undefined);
  }
  for (const [platform, spec] of [['darwin', catalog], ['darwin', catalogFor('darwin')], ['linux', catalog]]) {
    const calls = [];
    const local = route(spec, target, (...args) => calls.push(args), platform);
    if (platform === 'darwin' || target !== status) {
      assert.equal(await local.open(), 'dispatched');
      assert.deepEqual(calls, [[platform === 'darwin' ? macURL : url, platform]]);
    } else assert.equal(local, undefined);
  }

  // A partially configured portal exposes exactly the one permitted route.
  const single = { ...catalog };
  for (const other of others) delete single[other.field];
  assert.deepEqual(createNavigation(single, null, 'win32')
    .map(r => r.tool.name), [target.name]);
  let finishLaunch;
  const launched = new Promise(resolveLaunch => { finishLaunch = resolveLaunch; });
  const called = [];
  const page = route(catalog, target, async fixed => { called.push(fixed); await launched; });
  const first = page.open();
  assert.equal(await page.open(), 'busy');
  assert.deepEqual(called, [url]);
  finishLaunch();
  assert.equal(await first, 'dispatched');
  assert.equal(await page.open(), 'busy');
  assert.deepEqual(called, [url]);
  const attempted = [];
  const failure = route(catalog, target, fixed => { attempted.push(fixed); throw Error('missing handler'); });
  assert.equal(await failure.open(), 'unavailable');
  assert.equal(await failure.open(), 'unavailable');
  assert.deepEqual(attempted, [url, url]); // Old cca: handlers are never tried.
}

function instrumentedServer(target) {
  let dispatches = 0;
  api.createNavigation = spec => createNavigation(catalogFor('win32', spec), async fixed => {
    assert.equal(fixed, catalog[target.field]);
    dispatches++;
  }, 'win32');
  process.once('beforeExit', () => {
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
    { apiKey: 'fixture-key' }, { baseUrl: 'https://unconfigured.invalid' }, { model: 'fixture' },
    { action: 'confirm' }, { confirmation: 'fixture-ticket' }, false, null, [], '']
    .map(args => frame('tools/call', { name, arguments: args, _meta: meta }));
  const rejected = ['switch_official', 'switch_saved_provider', 'confirm_connection_switch', 'discard_connection_import']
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

// Account projection still uses the real authenticated pipe. Navigation records
// only the OS dispatch in the isolated fixture, independent of that pipe.
function signedPipeServer(receipt) {
  api.createNavigation = spec => createNavigation(spec, async url => {
    const marker = new Map([[exported.accountStatusUrl, 'dispatched\n'], [exported.officialPreviewUrl, 'preview\n'],
      [exported.savedProviderPreviewUrl, 'saved-preview\n']]).get(url);
    assert.ok(marker);
    appendFileSync(receipt, marker);
  });
  require(join(server, 'stdio.cjs'));
}

async function systemShellDispatch() {
  // Exercise the actual command builder. Only the OS call is replaced; the
  // test must never open a host window or inspect its installed associations.
  const childProcess = require('node:child_process');
  const oldExecFile = childProcess.execFile;
  const originalRoot = process.env.SystemRoot;
  const shellCalls = [];
  let installed = false;
  process.env.SystemRoot = 'C:\\Windows';
  childProcess.execFile = (program, args, options, callback) => {
    shellCalls.push({ program, args, options });
    callback(installed ? null : Error('No registered handler'));
  };
  const modulePath = require.resolve(join(server, 'navigation.cjs'));
  delete require.cache[modulePath];
  try {
    const macCatalog = catalogFor('darwin');
    const macRoutes = require(modulePath).createNavigation(macCatalog, undefined, 'darwin');
    for (const target of targets) {
      const page = macRoutes.find(route => route.tool.name === target.name);
      installed = false;
      assert.equal(await page.open(), 'unavailable');
      installed = true;
      assert.equal(await page.open(), 'dispatched');
      assert.equal(shellCalls.length, 2);
      for (const { program, args } of shellCalls.splice(0)) {
        assert.equal(program, '/usr/bin/open');
        assert.deepEqual(args, [macCatalog[target.field]]);
      }
    }
    const routes = require(modulePath).createNavigation(catalog, undefined, 'win32');
    for (const [index, target] of targets.entries()) {
      const page = routes.find(route => route.tool.name === target.name);
      installed = false;
      assert.equal(await page.open(), 'unavailable');
      installed = true;
      assert.equal(await page.open(), 'dispatched');
      assert.equal(shellCalls.length, (index + 1) * 2);
      for (const { program, args, options } of shellCalls.slice(-2)) {
        assert.equal(program, join(process.env.SystemRoot, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe'));
        assert.deepEqual(args.slice(0, -1), ['-NoLogo', '-NoProfile', '-NonInteractive', '-Command']);
        const script = args.at(-1);
        assert.ok(script.includes("OpenSubKey('" + component + "')"));
        assert.match(script, /GetValue\('URL Protocol'\)\) \{ exit 1 \}/);
        assert.match(script, /Start-Process -FilePath \$env:CCA_PORTAL_URI -ErrorAction Stop$/);
        assert.ok(!script.includes(catalog[target.field]));
        assert.equal(options.env.CCA_PORTAL_URI, catalog[target.field]);
        assert.equal(options.windowsHide, true);
      }
    }
  } finally {
    childProcess.execFile = oldExecFile;
    if (originalRoot === undefined) delete process.env.SystemRoot;
    else process.env.SystemRoot = originalRoot;
  }
}

async function run() {
  for (const target of targets) {
    await fixedRoute(target);
    stdio(target);
  }
  await systemShellDispatch();
}
if (process.argv[3] === 'signed-pipe-stdio') signedPipeServer(process.argv[4]);
else if (process.argv[3] === 'instrumented-stdio') instrumentedServer(targets.find(t => t.name === process.argv[4]));
else run().catch(err => { console.error(err); process.exitCode = 1; });
