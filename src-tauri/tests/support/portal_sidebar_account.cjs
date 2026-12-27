'use strict';
const { exportedScheme } = require('./desktop_scheme.cjs');
const assert = require('node:assert/strict');
const { spawn, execFileSync } = require('node:child_process');
const { createHash, createHmac, randomBytes } = require('node:crypto');
const { once } = require('node:events');
const fs = require('node:fs');
const net = require('node:net');
const { join } = require('node:path');
const { createInterface } = require('node:readline');
const { runInNewContext } = require('node:vm');
const [codex, claude, home] = process.argv.slice(2);
const meta = { 'io.modelcontextprotocol/protocolVersion': '2026-07-28', 'io.modelcontextprotocol/clientCapabilities': {} };
const live = { mode: 'live', balanceCny: 73.25, lowBalance: true, hidden: false, homepageAvailable: false };
const invalid = { ...live, mode: 'invalidKey', balanceCny: null, lowBalance: false, homepageAvailable: true };
const direct = { ...invalid, mode: 'direct', homepageAvailable: false };
const key = 'cca/portalAccount';
function view() {
  const page = fs.readFileSync(join(codex, 'view.html'), 'utf8');
  assert.doesNotMatch(page, /<small>\s*[a-z][a-z0-9+.-]*:\/\//);
  const manager = page.match(/data-manager="([^"]+)"/)[1].replaceAll('&amp;', '&');
  assert.equal(manager, exportedScheme + '://portal?flavor=North_1&portal=my-portal&app=codex&action=account_status');
  assert.match(page, /<button type="button" id="account-open">在本机查看余额与密钥状态<\/button>/);
  assert.doesNotMatch(page, /data-url="[^"]*action=account_status/);
  const calls = [], elements = new Map(), events = {}, intervals = new Map();
  const timeouts = new Map();
  let time = 100, focus = false;
  let forbidAmount = 'startup';
  const parent = { postMessage: message => calls.push(message) };
  const window = { parent, focus() { focus = true; events.focus(); }, addEventListener: (type, cb) => events[type] = cb,
    setInterval: cb => { intervals.set(1, cb); return 1; }, clearInterval: id => intervals.delete(id),
    setTimeout: cb => { timeouts.set(1, cb); return 1; }, clearTimeout: id => timeouts.delete(id) };
  const document = { visibilityState: 'visible', hasFocus: () => focus, querySelectorAll: () => [],
    addEventListener: (type, cb) => events[type] = cb,
    getElementById(id) {
      if (!elements.has(id)) elements.set(id, { hidden: true, dataset: { manager }, addEventListener(type, cb) { this[type] = cb; } });
      if (id === 'account-status' && !Object.hasOwn(elements.get(id), 'textContent')) {
        let text = '';
        Object.defineProperty(elements.get(id), 'textContent', {
          get() { return text; },
          set(value) {
            // Observe each write, including an amount erased within the same message handler.
            if (forbidAmount) assert.doesNotMatch(value, /[¥￥]\s*[\d,]|余额偏低/, forbidAmount);
            text = value;
          },
        });
      }
      return elements.get(id);
    } };
  runInNewContext(page.match(/<script>([\s\S]*?)<\/script>/)[1], { window, document, performance: { now: () => time } });
  const output = elements.get('account-status'), button = elements.get('account-home'), refresh = elements.get('account-refresh');
  const deliver = (id, result, source = parent) => events.message({ source, data: { jsonrpc: '2.0', id, result } });
  const last = intent => { const call = calls.at(-1); assert.equal(call.params.arguments?.intent, intent); return call.id; };
  const reply = (id, value, session = 'manager A') => deliver(id, {
    content: [], _meta: { [key]: value, 'cca/portalSession': value && session },
  });
  const pulse = delay => { time += delay; intervals.get(1)(); return last('privacy'); };
  const initialize = { protocolVersion: '2026-01-26', hostCapabilities: { serverTools: {} } };
  const open = elements.get('account-open'), notice = elements.get('status');
  const preview = elements.get('official-preview');
  open.click(); assert.equal(calls.length, 1);
  deliver(1, initialize, {}); assert.equal(calls.length, 1);
  deliver(1, initialize); assert.equal(intervals.size, 0);
  const checkNavigation = () => {
    const req = calls.at(-1);
    assert.equal(req.method, 'tools/call');
    assert.deepEqual(JSON.parse(JSON.stringify(req.params)), { name: 'open_codex_status_page', arguments: {} });
    return req.id;
  };
  // Account navigation works even when the host ignores custom-scheme ui/open-link.
  open.click();
  const firstOpen = checkNavigation();
  preview.click({ isTrusted: true, detail: 1 }); assert.equal(checkNavigation(), firstOpen);
  open.click(); assert.equal(checkNavigation(), firstOpen);
  const sent = calls.length;
  deliver(firstOpen, { isError: true });
  assert.match(notice.textContent, /未能打开/);
  assert.equal(calls.length, sent);
  open.click();
  const timedOut = checkNavigation();
  timeouts.get(1)();
  deliver(timedOut, { _meta: { 'cca/statusPage': 'dispatched' } });
  assert.match(notice.textContent, /尚未收到/);
  open.click(); deliver(checkNavigation(), { _meta: { 'cca/statusPage': 'dispatched' } });
  assert.match(notice.textContent, /已请求打开/);
  const focusButton = elements.get('account-focus');
  assert.equal(focusButton.hidden, false); focusButton.click(); assert.equal(focusButton.hidden, true);
  reply(last('privacy'), { hidden: true }); reply(last('read'), live);
  assert.match(output.textContent, /已隐藏/);
  reply(pulse(1000), { hidden: false });
  const firstRead = last('read'), earlyHeartbeat = pulse(1000);
  reply(firstRead, live);
  reply(earlyHeartbeat, { hidden: false });
  // Neither the account response nor a heartbeat sent before it arrived can release money.
  reply(last('privacy'), { hidden: true }); reply(last('read'), { ...live, hidden: true });
  assert.match(output.textContent, /已隐藏/);
  reply(pulse(1000), { hidden: false }); reply(last('read'), live);
  forbidAmount = '';
  reply(last('privacy'), { hidden: false });
  assert.match(output.textContent, /73.25.*余额偏低/); assert.equal(button.hidden, true);
  refresh.click(); reply(last('refresh'), { ...live, balanceCny:null, balanceUsd:-2.25 });
  assert.doesNotMatch(output.textContent, /2\.25/);
  reply(last('privacy'), {hidden:false});
  assert.match(output.textContent, /USD -2\.25/);
  assert.doesNotMatch(output.textContent, /[¥￥]|偏低/);
  refresh.click(); reply(last('refresh'), invalid); assert.equal(button.hidden, false);
  button.click(); deliver(checkNavigation(), { _meta: { 'cca/statusPage': 'dispatched' } });
  reply(pulse(1000), { hidden: true }); assert.equal(button.hidden, true);
  reply(last('read'), { ...invalid, hidden: true }); assert.equal(button.hidden, false);
  button.click(); deliver(checkNavigation(), { _meta: { 'cca/statusPage': 'dispatched' } });
  refresh.click(); reply(last('refresh'), { ...live, hidden: true }); assert.match(output.textContent, /已隐藏/);
  assert.doesNotMatch(output.textContent, /73|偏低/); assert.equal(button.hidden, true);
  reply(pulse(1000), { hidden: false }); reply(last('read'), { ...direct, mode: 'official' });
  assert.match(output.textContent, /官方订阅/);
  refresh.click(); const delayed = last('refresh');
  focus = false; events.blur(); assert.equal(intervals.size, 0);
  reply(delayed, invalid); assert.equal(button.hidden, true); assert.doesNotMatch(output.textContent, /失效/);
  focus = true; events.focus(); reply(last('privacy'), { hidden: false }); reply(last('read'), live);
  reply(last('privacy'), { hidden: false });
  const stale = pulse(4000); assert.doesNotMatch(output.textContent, /73/);
  reply(stale, { hidden: false }); reply(last('read'), invalid);
  reply(pulse(1000), null); assert.equal(button.hidden, true); assert.match(output.textContent, /本机窗口/);
  reply(pulse(1000), { hidden: false }); reply(last('read'), direct);
  assert.equal(button.hidden, true); assert.match(output.textContent, /本机窗口/);
  refresh.click(); const oldRequest = last('refresh');
  reply(pulse(1000), { hidden: true }); const freshRequest = last('read');
  reply(oldRequest, live); assert.doesNotMatch(output.textContent, /73/);
  reply(freshRequest, { ...invalid, hidden: true }); assert.equal(button.hidden, false);
  // A connected bridge can still serve a different account later. Renew both
  // the privacy and status leases, even while the same panel stays focused.
  for (let i = 0; i < 20; i++) reply(pulse(1000), { hidden: true });
  assert.equal(button.hidden, true); reply(last('read'), direct);
  forbidAmount = 'disconnect and reconnect';
  reply(pulse(1000), { hidden: false }); reply(last('read'), live);
  const disconnected = last('privacy');
  reply(disconnected, null);
  reply(pulse(1000), { hidden: false });
  const staleRead = last('read');
  reply(disconnected, { hidden: false }); // Already disconnected when this old reply arrived.
  reply(pulse(1000), { hidden: true }, 'manager B');
  const maskedRead = last('read');
  reply(staleRead, live); reply(maskedRead, { ...live, hidden: true }, 'manager B');
  assert.match(output.textContent, /已隐藏/);

  // A fast manager restart need not yield a null heartbeat. Two unmasked peers still
  // cannot authorize each other's pending balance, even if the old value is valid.
  reply(pulse(1000), { hidden: false }, 'manager B');
  reply(last('read'), live, 'manager B');
  reply(last('privacy'), { hidden: false }, 'manager C');
  const cRead = last('read');
  reply(cRead, live, 'manager B'); // An account reply from a superseded pairing.
  assert.match(output.textContent, /本机窗口/);
  const expired = pulse(1000); time += 4000; // timer throttled while the reply is in flight
  const beforeExpired = calls.length;
  reply(expired, { hidden: false }, 'manager C');
  assert.equal(calls.length, beforeExpired);
  reply(pulse(1000), { hidden: false }, 'manager C');
  const confirmed = { ...live, balanceCny: 98.50, lowBalance: false };
  reply(last('read'), confirmed, 'manager C');
  const confirmation = last('privacy');
  time += 4000; reply(confirmation, { hidden: false }, 'manager C');
  assert.match(output.textContent, /本机窗口/);
  reply(pulse(1000), { hidden: false }, 'manager C'); reply(last('read'), confirmed, 'manager C');
  forbidAmount = ''; reply(last('privacy'), { hidden: false }, 'manager C');
  assert.match(output.textContent, /98.50/);
  deliver(pulse(1000), { _meta: { [key]: { hidden: false }, 'cca/portalSession': 'manager C',
    'cca/statusPageViaTool': false } });
  open.click(); assert.equal(calls.at(-1).method, 'ui/open-link');
  assert.equal(calls.at(-1).params.url, manager);
  deliver(calls.at(-1).id, {});
  document.visibilityState = 'hidden'; events.visibilitychange(); assert.equal(intervals.size, 0);
  const claudeView = fs.readFileSync(join(claude, 'view.html'), 'utf8');
  assert.match(claudeView, /app=claude&amp;action=account_status/);
  assert.doesNotMatch(claudeView, /read_account_status|account-refresh|cca\/portalAccount/);
}

async function stdio() {
  const { bridgeId } = require(join(codex, 'catalog.json'));
  const base = join(home, '.cca-app-manager'), dir = join(base, 'portal-bridge');
  fs.mkdirSync(base, { mode: 0o700 }); fs.mkdirSync(dir, { mode: 0o700 });
  const descriptor = join(dir, bridgeId + '.json');
  const instance = randomBytes(16).toString('hex');
  const record = JSON.stringify({ version: 1, instance });
  fs.writeFileSync(descriptor, record, { mode: 0o600 });
  const name = createHash('sha256').update('cca-sidebar/1:' + bridgeId + ':' + instance).digest('hex').slice(0, 32);
  const unix = process.platform !== 'win32';
  function setAcl(widen) {
    const script = [
      '$ErrorActionPreference = "Stop"',
      '$u = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value',
      '$file = $env:CCA_PORTAL_TEST_FILE',
      '$dir = [IO.Path]::GetDirectoryName($file)',
      '$base = [IO.Path]::GetDirectoryName($dir)',
      'foreach ($path in @($base, $dir, $file)) {',
      '$directory = $path -ne $file',
      '$acl = if ($directory) { [IO.Directory]::GetAccessControl($path) } else { [IO.File]::GetAccessControl($path) }',
      '$inherit = if ($directory) { "OICI" } else { "" }',
      '$sddl = "O:" + $u + "D:P(A;" + $inherit + ";GA;;;" + $u + ")"',
      'if ($env:CCA_PORTAL_TEST_WIDEN -eq "1" -and $path -eq $file) { $sddl += "(A;;GR;;;WD)" }',
      '$acl.SetSecurityDescriptorSddlForm($sddl, [Security.AccessControl.AccessControlSections]"Access, Owner")',
      'if ($directory) { [IO.Directory]::SetAccessControl($path,$acl) } else { [IO.File]::SetAccessControl($path,$acl) }',
      '}',
    ].join('\n');
    execFileSync(join(process.env.SystemRoot, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe'),
      ['-NoProfile', '-NonInteractive', '-EncodedCommand', Buffer.from(script, 'utf16le').toString('base64')],
      { windowsHide: true, env: { ...process.env, CCA_PORTAL_TEST_FILE: descriptor, CCA_PORTAL_TEST_WIDEN: widen ? '1' : '0' } });
  }
  if (!unix) setAcl(false);
  const socketDir = unix ? '/tmp/cca-acct-' + process.getuid() : null;
  if (unix) {
    // Other tests or a running manager may share the per-user directory.
    fs.mkdirSync(socketDir, { mode: 0o700, recursive: true });
    const directory = fs.lstatSync(socketDir);
    assert.ok(directory.isDirectory() && directory.uid === process.getuid() && (directory.mode & 0o777) === 0o700);
  }
  const address = unix ? join(socketDir, name + '.sock') : '\\\\.\\pipe\\cca-acct-' + name;
  let peerReply = live, tamper = false, lastMac, replay = false, oldFormat = false;
  const operations = [], seen = new Set();
  const server = net.createServer(socket => {
    createInterface({ input: socket }).once('line', line => {
      const match = /^(CCA-ACCOUNT\/1 (READ|REFRESH|PRIVACY) ([0-9a-f]{32})) ([0-9a-f]{64})$/.exec(line);
      assert.ok(match, 'request must include a pairing tag');
      const [, prefix, op, nonce, tag] = match;
      assert.ok(tag === createHmac('sha256', instance).update('request\n' + prefix).digest('hex'),
        'request tag must bind the complete command and nonce');
      assert.ok(!seen.has(nonce)); seen.add(nonce); operations.push(op);
      const json = JSON.stringify(peerReply);
      const mac = createHmac('sha256', instance).update((oldFormat ? '' : 'response\n') + nonce + '\n' + json).digest('hex');
      socket.end((replay ? lastMac : tamper ? '0'.repeat(64) : mac) + ' ' + json + '\n');
      lastMac = mac;
    });
  });
  await new Promise((resolve, reject) => server.once('error', reject).listen(address, resolve));
  if (unix) fs.chmodSync(address, 0o600);
  const receipt = join(home, 'status-page-dispatch.txt');
  const entryArgs = [join(__dirname, 'portal_status_page_tool.cjs'), codex, 'signed-pipe-stdio', receipt];
  const child = spawn(process.execPath, entryArgs, {
    env: { ...process.env, HOME: home, USERPROFILE: home }, stdio: ['pipe', 'pipe', 'pipe'] });
  const waitExit = once(child, 'exit'), pending = new Map();
  let seq = 0, stderr = '';
  child.stderr.on('data', chunk => stderr += chunk);
  createInterface({ input: child.stdout }).on('line', line => {
    const frame = JSON.parse(line); pending.get(frame.id)(frame); pending.delete(frame.id);
  });
  function rpc(method, params = {}, modern = true) {
    const id = ++seq;
    const response = new Promise(resolve => pending.set(id, resolve));
    child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id, method, params: modern ? { ...params, _meta: meta } : params }) + '\n');
    return response;
  }
  const account = args => ({ name: 'read_account_status', arguments: args });
  let verifiedSession;
  async function read(intent, modern = true) {
    const { result } = await rpc('tools/call', account({ intent }), modern);
    assert.deepEqual(result.content, []);
    for (const field of ['structuredContent', 'ttlMs', 'cacheScope']) assert.ok(!(field in result));
    const value = result._meta[key];
    const session = result._meta['cca/portalSession'];
    assert.equal(result._meta['cca/statusPageViaTool'], process.platform !== 'linux');
    if (value === null) {
      assert.equal(session, null);
    } else {
      assert.match(session, /^[0-9a-f]{64}$/);
      if (verifiedSession) assert.equal(session, verifiedSession);
      verifiedSession = session;
    }
    return value;
  }
  try {
    const listing = (await rpc('tools/list')).result.tools;
    const routes = [
      ['open_codex_official_preview', 'cca/officialPreview', 'preview\n'],
      ['open_codex_saved_provider_preview', 'cca/savedProviderPreview', 'saved-preview\n'],
    ];
    if (process.platform !== 'linux') routes.unshift(['open_codex_status_page', 'cca/statusPage', 'dispatched\n']);
    assert.deepEqual(listing.map(tool => tool.name), [
      'open_portal', 'read_account_status', ...routes.map(([name]) => name),
    ]);
    let dispatches = '';
    for (const [name, receiptKey, marker] of routes) {
      const open = () => rpc('tools/call', { name, arguments: {} });
      const start = operations.length;
      peerReply = { hidden: true };
      // An unavailable or unauthenticated balance peer cannot disclose an
      // amount. It does not prevent the user from opening the native window.
      tamper = true;
      const [opened, duplicate] = await Promise.all([open(), open()]);
      assert.equal(opened.result._meta[receiptKey], 'dispatched');
      assert.equal(opened.result.isError, undefined);
      assert.equal(duplicate.result._meta[receiptKey], 'busy');
      assert.deepEqual(operations.slice(start), []);
      assert.equal(await read('read'), null);
      tamper = false;
      dispatches += marker;
      assert.equal(fs.readFileSync(receipt, 'utf8'), dispatches);
      peerReply = live;
    }
    assert.deepEqual(listing.find(t => t.name === 'open_codex_official_preview')._meta.ui.visibility, ['app']);
    assert.deepEqual(listing[1]._meta.ui, { visibility: ['app'] });
    assert.equal(listing[1].name, 'read_account_status');
    assert.deepEqual(await read('read'), live);
    assert.equal(operations.at(-1), 'READ');
    tamper = true; assert.equal(await read('read'), null); tamper = false;
    replay = true; assert.equal(await read('read'), null); replay = false;
    oldFormat = true; assert.equal(await read('read'), null); oldFormat = false;
    peerReply = { ...live, hidden: true };
    assert.deepEqual(await read('refresh'), { ...live, hidden: true, balanceCny: null, lowBalance: false });
    assert.equal(operations.at(-1), 'REFRESH');
    peerReply = { ...live, balanceCny: null, balanceUsd: -3.75 };
    assert.deepEqual(await read('read'), { ...peerReply, lowBalance: false });
    peerReply = { ...live, balanceUsd: 21.5 };
    assert.equal(await read('read'), null);
    peerReply = { ...live, balanceCny: null, balanceUsd: 99, hidden: true };
    assert.deepEqual(await read('read'), { ...live, balanceCny: null, lowBalance: false, hidden: true });
    peerReply = { ...invalid, hidden: true };
    assert.deepEqual(await read('read'), peerReply);
    peerReply = { ...live, other: 'do-not-export' }; assert.equal(await read('read'), null);
    peerReply = { hidden: true }; assert.deepEqual(await read('privacy'), peerReply);
    assert.equal(operations.at(-1), 'PRIVACY');
    const count = operations.length;
    for (const args of [{ intent: 'read', client: 'claude' }, { intent: 'read', url: 'file:///other' }, {}, ['read']]) {
      assert.ok((await rpc('tools/call', account(args))).error);
    }
    assert.equal(operations.length, count);
    const remote = require(join(claude, 'catalog.cjs')).createSession();
    const callRemote = (method, params = {}) => remote({ jsonrpc: '2.0', id: 1, method, params: { ...params, _meta: meta } });
    assert.equal(callRemote('tools/list').result.tools.length, 1);
    assert.ok(callRemote('tools/call', account({ intent: 'read' })).error);
    assert.equal((await rpc('tools/call', account({ intent: 'read' }), false)).error.code, -32600);
    await rpc('initialize', { protocolVersion: '2025-11-25' }, false);
    child.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n');
    peerReply = invalid; assert.deepEqual(await read('read', false), invalid);
    if (unix) fs.chmodSync(descriptor, 0o644); else setAcl(true);
    const beforeWiden = operations.length;
    assert.equal(await read('read'), null);
    assert.equal(operations.length, beforeWiden);
    if (unix) fs.chmodSync(descriptor, 0o600); else setAcl(false);
    assert.deepEqual(await read('read'), invalid);
    fs.writeFileSync(descriptor, JSON.stringify({ version: 1, instance, path: address }));
    assert.equal(await read('read'), null);
    fs.unlinkSync(descriptor); assert.equal(await read('read'), null);
    assert.equal(stderr, '');
  } finally {
    child.stdin.end(); await waitExit; await new Promise(resolve => server.close(resolve));
  }
}
const deadline = setTimeout(() => { process.stderr.write('sidebar account test timed out\n'); process.exit(1); }, 40000);
Promise.resolve().then(view).then(stdio).then(() => clearTimeout(deadline)).catch(error => {
  clearTimeout(deadline); process.stderr.write(String(error.stack) + '\n'); process.exitCode = 1;
});
