'use strict';
const { constants, promises: fs, readFileSync } = require('node:fs');
const { spawn } = require('node:child_process');
const { createHash, createHmac, randomBytes, timingSafeEqual } = require('node:crypto');
const { connect } = require('node:net');
const { homedir } = require('node:os');
const { join } = require('node:path');

const tool = {
  name: 'read_account_status', title: '查看本机账户状态',
  description: '向当前侧栏组件提供本机账户状态。',
  inputSchema: { type: 'object', properties: { intent: { enum: ['read', 'refresh', 'privacy'], type: 'string' } },
    required: ['intent'], additionalProperties: false },
  annotations: { readOnlyHint: true, destructiveHint: false, openWorldHint: true },
  _meta: { ui: { visibility: ['app'] } },
};
function intent(args) {
  return args && Object.keys(args).length === 1 && ['read', 'refresh', 'privacy'].includes(args.intent)
    ? args.intent : null;
}
const unix = process.platform !== 'win32';
// The worker receives only the fixed locator path, then CHECK lines. Its only
// possible replies are 0 and 1. A completed check never authorizes a later read.
let verifier, checking, checkedFile;
function checkAcl(file) {
  if (checkedFile && file !== checkedFile) return Promise.resolve(false);
  checkedFile = file;
  if (checking) return checking;
  checking = new Promise(resolve => {
    if (!verifier) {
      const root = process.env.SystemRoot;
      if (!root || !/^[A-Za-z]:\\/.test(root)) { resolve(false); return; }
      const program = join(root, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe');
      const script = readFileSync(join(__dirname, 'locator-acl.ps1'), 'utf8');
      verifier = spawn(program, ['-NoLogo', '-NoProfile', '-NonInteractive', '-Command', script], {
        windowsHide: true, env: { SystemRoot: root, WINDIR: root, TEMP: process.env.TEMP,
          TMP: process.env.TMP, CCA_PORTAL_LOCATOR: file }, stdio: ['pipe', 'pipe', 'ignore'],
      });
      // The worker sees EOF when this MCP process ends. An in-flight timeout
      // keeps the event loop alive until a caller that closed stdin gets a reply.
      verifier.unref(); verifier.stdin.unref(); verifier.stdout.unref();
      const worker = verifier;
      worker.once('exit', () => { if (verifier === worker) verifier = undefined; });
      worker.stdin.on('error', () => {});
    }
    const worker = verifier;
    let line = '';
    function finish(good) {
      clearTimeout(deadline);
      worker.stdout.off('data', data); worker.off('error', failed); worker.off('exit', failed);
      resolve(good);
    }
    function failed() {
      if (verifier === worker) verifier = undefined;
      worker.kill();
      finish(false);
    }
    function data(chunk) {
      line += chunk.toString('ascii');
      if (line === '1\n' || line === '0\n') finish(line === '1\n');
      else if (line.length > 1 || (line !== '0' && line !== '1')) failed();
    }
    const deadline = setTimeout(failed, 10000);
    worker.stdout.on('data', data); worker.once('error', failed); worker.once('exit', failed);
    worker.stdin.write('CHECK\n', error => { if (error) failed(); });
  }).finally(() => { checking = undefined; });
  return checking;
}
function owned(stat, mode) {
  return !unix || (stat.uid === process.getuid() && (stat.mode & 0o777) === mode);
}
async function privateDir(path) {
  const stat = await fs.lstat(path);
  return stat.isDirectory() && owned(stat, 0o700);
}
async function rendezvous(id) {
  if (!/^cca-portal-[a-f0-9]{24}$/.test(id)) return null;
  const base = join(homedir(), '.cca-app-manager');
  const dir = join(base, 'portal-bridge');
  if (!await privateDir(base) || !await privateDir(dir)) return null;
  const file = join(dir, id + '.json');
  const stat = await fs.lstat(file);
  if (!stat.isFile() || !owned(stat, 0o600) || stat.size > 256) return null;
  if (!unix && !await checkAcl(file)) return null;
  const handle = await fs.open(file, constants.O_RDONLY | (unix ? constants.O_NOFOLLOW : 0));
  let record;
  try {
    const current = await handle.stat();
    if (!current.isFile() || !owned(current, 0o600) || current.ino !== stat.ino || current.dev !== stat.dev) return null;
    const bytes = Buffer.alloc(257);
    const { bytesRead } = await handle.read(bytes, 0, bytes.length, 0);
    if (bytesRead > 256) return null;
    record = JSON.parse(bytes.toString('utf8', 0, bytesRead));
  } finally {
    await handle.close();
  }
  if (record?.version !== 1 || Object.keys(record).length !== 2 ||
      typeof record.instance !== 'string' || !/^[0-9a-f]{32}$/.test(record.instance)) return null;
  const name = createHash('sha256').update('cca-sidebar/1:' + id + ':' + record.instance).digest('hex').slice(0, 32);
  if (!unix) return { path: '\\\\.\\pipe\\cca-acct-' + name, instance: record.instance };
  const sockets = '/tmp/cca-acct-' + process.getuid();
  if (!await privateDir(sockets)) return null;
  const path = join(sockets, name + '.sock');
  const sock = await fs.lstat(path);
  return sock.isSocket() && owned(sock, 0o600) ? { path, instance: record.instance } : null;
}

function projection(raw, privacy) {
  if (!raw || typeof raw.hidden !== 'boolean') return null;
  if (privacy) return Object.keys(raw).length === 1 ? { hidden: raw.hidden } : null;
  const { mode, balanceCny, lowBalance, hidden, homepageAvailable } = raw;
  if (Object.keys(raw).length !== 5 || !['official', 'direct', 'live', 'invalidKey'].includes(mode) ||
      typeof lowBalance !== 'boolean' || typeof homepageAvailable !== 'boolean' ||
      (balanceCny !== null && !Number.isFinite(balanceCny))) return null;
  return {
    mode, balanceCny: !hidden && mode === 'live' ? balanceCny : null,
    lowBalance: !hidden && mode === 'live' && balanceCny !== null && lowBalance,
    hidden, homepageAvailable: mode === 'invalidKey' && homepageAvailable,
  };
}
function query(peer, operation) {
  return new Promise(resolve => {
    const nonce = randomBytes(16).toString('hex');
    const socket = connect(peer.path);
    let size = 0;
    const chunks = [];
    const finish = value => { clearTimeout(timer); socket.destroy(); resolve(value); };
    const timer = setTimeout(() => finish(null), operation === 'privacy' ? 1800 : 35000);
    socket.once('connect', () => {
      const request = 'CCA-ACCOUNT/1 ' + operation.toUpperCase() + ' ' + nonce;
      const tag = createHmac('sha256', peer.instance).update('request\n' + request).digest('hex');
      socket.write(request + ' ' + tag + '\n');
    });
    socket.on('data', chunk => {
      size += chunk.length;
      if (size > 1024) return finish(null);
      chunks.push(chunk);
    });
    socket.once('error', () => finish(null));
    socket.once('close', () => finish(null));
    socket.once('end', () => {
      try {
        const bytes = Buffer.concat(chunks);
        const mac = bytes.subarray(0, 64).toString('ascii');
        if (!/^[0-9a-f]{64}$/.test(mac) || bytes[64] !== 32 || bytes.indexOf(10) !== bytes.length - 1) return finish(null);
        const json = bytes.subarray(65, -1);
        const expected = createHmac('sha256', peer.instance).update('response\n' + nonce + '\n').update(json).digest();
        if (!timingSafeEqual(Buffer.from(mac, 'hex'), expected)) return finish(null);
        finish(projection(JSON.parse(json.toString('utf8')), operation === 'privacy'));
      } catch { finish(null); }
    });
  });
}
// Heartbeats must still clear the panel during a slow provider lookup.
const active = { status: false, privacy: false };
async function read(id, operation) {
  const slot = operation === 'privacy' ? 'privacy' : 'status';
  if (active[slot]) return null;
  active[slot] = true;
  try {
    const peer = await rendezvous(id);
    if (!peer) return null;
    const value = await query(peer, operation);
    if (!value) return null;
    // The view compares replies from the same manager without receiving its pairing secret.
    const session = createHmac('sha256', peer.instance).update('cca/sidebar-view/1').digest('hex');
    return { value, session };
  } catch { return null; }
  finally { active[slot] = false; }
}
// A click requires a fresh signed round trip, independent of the visible panel's
// periodic heartbeat. Neither request reads provider credentials.
async function hasLiveManager(id) {
  const peer = await rendezvous(id);
  if (!peer) return false;
  return (await query(peer, 'privacy')) !== null;
}
module.exports = { tool, intent, read, hasLiveManager };
