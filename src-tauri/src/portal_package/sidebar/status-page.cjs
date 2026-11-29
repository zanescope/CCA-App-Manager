'use strict';
const { execFile } = require('node:child_process');
const { createHash } = require('node:crypto');
const { join } = require('node:path');
const { promisify } = require('node:util');
const execute = promisify(execFile);

const tool = {
  name: 'open_codex_status_page', title: '在本机管理器打开 Codex 状态页',
  description: '把已运行的本机管理器切到此发行版的 Codex 账户状态页。',
  inputSchema: { type: 'object', properties: {}, additionalProperties: false },
  annotations: { readOnlyHint: false, destructiveHint: false, idempotentHint: true, openWorldHint: false },
  _meta: { ui: { visibility: ['app'] } },
};

// Bind a single public, build-generated route to the installed package identity.
// The view and the tool caller never supply the URI to be dispatched.
function matchesPackage(catalog) {
  if (catalog.client !== 'codex' || typeof catalog.accountStatusUrl !== 'string') return false;
  const match = /^cca:\/\/portal\?flavor=([A-Za-z0-9_-]+)&portal=([A-Za-z0-9_-]{1,64})&app=codex&action=account_status$/.exec(catalog.accountStatusUrl);
  if (!match || match[0] !== catalog.accountStatusUrl || match[1].toLowerCase() === 'community') return false;
  const hash = createHash('sha256').update(match[1] + '\0' + match[2]).digest('hex');
  const id = 'cca-portal-' + hash.slice(0, 24);
  return catalog.bridgeId === id && catalog.name === id + '-sidebar';
}

async function openWindowsUri(url) {
  const root = process.env.SystemRoot;
  if (!root || !/^[A-Za-z]:\\/.test(root)) throw new Error('System directory unavailable');
  const program = join(root, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe');
  // Hand the URI to the standard Windows protocol handler as data. The script is constant.
  await execute(program, ['-NoLogo', '-NoProfile', '-NonInteractive', '-Command',
    'Start-Process -FilePath $env:CCA_STATUS_PAGE -ErrorAction Stop'], {
    env: { SystemRoot: root, WINDIR: root, TEMP: process.env.TEMP, TMP: process.env.TMP,
      USERPROFILE: process.env.USERPROFILE, APPDATA: process.env.APPDATA, LOCALAPPDATA: process.env.LOCALAPPDATA,
      CCA_STATUS_PAGE: url },
    windowsHide: true, timeout: 8000, maxBuffer: 8192,
  });
}

function createStatusPage(catalog, hasLiveManager, dispatch = openWindowsUri, platform = process.platform) {
  if (platform !== 'win32' || !matchesPackage(catalog)) return null;
  const { bridgeId, accountStatusUrl } = catalog;
  let busy = false;
  let lastDispatch = -Infinity;
  return {
    tool,
    async open() {
      if (busy || performance.now() - lastDispatch < 1000) return 'busy';
      busy = true;
      try {
        if (!await hasLiveManager(bridgeId)) return 'unavailable';
        await dispatch(accountStatusUrl);
        lastDispatch = performance.now();
        return 'dispatched';
      } catch { return 'unavailable'; }
      finally { busy = false; }
    },
  };
}

module.exports = { createStatusPage };
