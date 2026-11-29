'use strict';
const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const { createHash } = require('node:crypto');
const { join, resolve } = require('node:path');

const server = resolve(process.argv[2]);
const catalog = require(join(server, 'catalog.json'));
const { createStatusPage } = require(join(server, 'status-page.cjs'));
const name = 'open_codex_status_page';

async function fixedRoute() {
  const create = (spec, check, open, platform = 'win32') => createStatusPage(spec, check, open, platform);
  const url = catalog.accountStatusUrl;
  assert.match(url, /^cca:\/\/portal\?flavor=[A-Za-z0-9_-]+&portal=[A-Za-z0-9_-]+&app=codex&action=account_status$/);
  for (const other of [url.replace('app=codex','app=claude'), url.replace('account_status','switch_official'),
    url + '&extra=1', url + '\n', url.replace('cca://', 'https://'), url.replace('portal=', 'portal=other'),
    url.replace('flavor=', 'flavor=x%26'), url.replace('flavor=', 'flavor=other')]) {
    assert.equal(create({ ...catalog, accountStatusUrl: other }), null);
  }
  for (const spec of [{ ...catalog, name: 'other' }, { ...catalog, bridgeId: 'wrong' },
    { ...catalog, client: 'claude' }, { ...catalog, accountStatusUrl: null }]) assert.equal(create(spec), null);
  assert.equal(create(catalog, null, null, 'linux'), null);
  assert.equal(create(catalog, null, null, 'darwin'), null);
  const portal = 'a';
  const communityId = 'cca-portal-' + createHash('sha256').update('Community\0' + portal).digest('hex').slice(0,24);
  assert.equal(create({ ...catalog, bridgeId: communityId, name: communityId + '-sidebar',
    accountStatusUrl: 'cca://portal?flavor=Community&portal=a&app=codex&action=account_status' }), null);

  let finishPairing;
  const authenticated = new Promise(resolvePairing => { finishPairing = resolvePairing; });
  const called = [];
  const page = create(catalog, async id => { called.push(id); await authenticated; return true; },
    async fixed => { called.push(fixed); });
  const first = page.open();
  assert.equal(await page.open(), 'busy');
  assert.deepEqual(called, [catalog.bridgeId]);
  finishPairing();
  assert.equal(await first, 'dispatched');
  assert.equal(await page.open(), 'busy'); // duplicate click before the OS gets focus
  assert.deepEqual(called, [catalog.bridgeId, url]);

  for (const check of [async () => false, async () => {throw Error('private filesystem message');}]) {
    let dispatchCount = 0;
    assert.equal(await create(catalog, check, () => { dispatchCount++; }).open(), 'unavailable');
    assert.equal(dispatchCount, 0);
  }
  let paired = 0;
  const failure = create(catalog, () => { paired++; return true; }, () => { throw Error('private shell error'); });
  assert.equal(await failure.open(), 'unavailable');
  assert.equal(await failure.open(), 'unavailable');
  assert.equal(paired, 2);
}

// Drive the exported plugin's real stdio entrypoint without touching an OS association.
function instrumentedServer() {
  const api = require(join(server, 'status-page.cjs'));
  let checks = 0, dispatches = 0;
  api.createStatusPage = spec => createStatusPage(spec, async id => {
    assert.equal(id, catalog.bridgeId);
    checks++;
    return true;
  }, async url => {
    assert.equal(url, catalog.accountStatusUrl);
    dispatches++;
  }, 'win32');
  process.once('beforeExit', () => {
    assert.equal(checks, 1);
    assert.equal(dispatches, 1);
  });
  require(join(server, 'stdio.cjs'));
}

function stdio() {
  const meta = {'io.modelcontextprotocol/protocolVersion':'2026-07-28','io.modelcontextprotocol/clientCapabilities':{}};
  const requests = [];
  const frame = (method, params) => {
    const id = requests.length + 1;
    requests.push({jsonrpc:'2.0',id,method,params});
    return id;
  };
  const preinit = frame('tools/call',{name,arguments:{}});
  const list = frame('tools/list',{_meta:meta});
  const invalid = [{url:catalog.accountStatusUrl}, {command:'open'}, {client:'claude'}, {intent:'refresh'},
    false, null, [], ''].map(args=>frame('tools/call',{name,arguments:args,_meta:meta}));
  const first = frame('tools/call',{name,_meta:meta});
  const second = frame('tools/call',{name,arguments:{},_meta:meta});
  const proc = spawnSync(process.execPath, [__filename, server, 'instrumented-stdio'], {windowsHide:true, encoding:'utf8',
    input:requests.map(value=>JSON.stringify(value)).join('\n')+'\n',timeout:10000});
  assert.equal(proc.status,0,proc.stderr);
  const responses = new Map(proc.stdout.trim().split('\n').map(line=>{const m=JSON.parse(line);return [m.id,m];}));
  assert.equal(responses.size,requests.length);
  assert.equal(responses.get(preinit).error.code,-32600);
  const descriptor=responses.get(list).result.tools.find(t=>t.name===name);
  assert.deepEqual(descriptor._meta.ui.visibility,['app']);
  assert.equal(descriptor.annotations.readOnlyHint,false);
  assert.equal(descriptor.inputSchema.additionalProperties,false);
  for(const id of invalid) assert.equal(responses.get(id).error.code,-32602);
  for(const id of [first,second]) {
    const result=responses.get(id).result;
    assert.deepEqual(result.content,[]);
    assert.equal(result.resultType,'complete');
    assert.ok(!('ttlMs' in result));
  }
  assert.equal(responses.get(first).result._meta['cca/statusPage'],'dispatched');
  assert.equal(responses.get(second).result._meta['cca/statusPage'],'busy');
  assert.equal(responses.get(second).result.isError,true);
}

// Used by the live signed-pipe regression. Keep the production pairing client;
// replace only the final Windows operation with a receipt in the test's tempdir.
function signedPipeServer(receipt) {
  const api = require(join(server, 'status-page.cjs'));
  api.createStatusPage = (spec, hasLiveManager) => createStatusPage(spec, hasLiveManager, async url => {
    assert.equal(url, catalog.accountStatusUrl);
    require('node:fs').appendFileSync(receipt, 'dispatched\n');
  });
  require(join(server, 'stdio.cjs'));
}

if (process.argv[3] === 'signed-pipe-stdio') signedPipeServer(process.argv[4]);
else if (process.argv[3] === 'instrumented-stdio') instrumentedServer();
else fixedRoute().then(stdio).catch(err => { console.error(err); process.exitCode = 1; });
