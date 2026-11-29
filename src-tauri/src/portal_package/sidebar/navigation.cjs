'use strict';
const { execFile } = require('node:child_process');
const { createHash } = require('node:crypto');
const { join } = require('node:path');
const { promisify } = require('node:util');
const execute = promisify(execFile);

const pages = [
  { field: 'accountStatusUrl', action: 'account_status', platforms: ['win32'],
    name: 'open_codex_status_page', title: '在本机管理器打开 Codex 状态页',
    description: '把已运行的本机管理器切到此发行版的 Codex 账户状态页。', receipt: 'cca/statusPage' },
  { field: 'officialPreviewUrl', action: 'switch_official', platforms: ['win32', 'darwin', 'linux'],
    name: 'open_codex_official_preview', title: '在本机管理器预览切回官方订阅',
    description: '在已配对的管理器中展示 Codex 官方订阅的切换请求。只有用户在管理器确认后才会切换。', receipt: 'cca/officialPreview' },
];

// The package supplies both the route and its identity. The widget cannot supply a destination.
function fixedUri(catalog, page) {
  const uri = catalog[page.field];
  if (catalog.client !== 'codex' || typeof uri !== 'string') return null;
  const match = /^cca:\/\/portal\?flavor=([A-Za-z0-9_-]+)&portal=([A-Za-z0-9_-]{1,64})&app=codex&action=([a-z_]+)$/.exec(uri);
  if (!match || match[0] !== uri || match[3] !== page.action || match[1].toLowerCase() === 'community') return null;
  const hash = createHash('sha256').update(match[1] + '\0' + match[2]).digest('hex');
  const id = 'cca-portal-' + hash.slice(0, 24);
  return catalog.bridgeId === id && catalog.name === id + '-sidebar' ? uri : null;
}

async function openSystemUri(uri, platform) {
  const options = { timeout: 8000, maxBuffer: 8192, windowsHide: true };
  if (platform === 'darwin' || platform === 'linux') {
    await execute(platform === 'darwin' ? '/usr/bin/open' : '/usr/bin/xdg-open', [uri], options);
    return;
  }
  const root = process.env.SystemRoot;
  if (!root || !/^[A-Za-z]:\\/.test(root)) throw new Error('System directory unavailable');
  const program = join(root, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe');
  // The script is constant. The fixed URI is passed separately as environment data.
  await execute(program, ['-NoLogo', '-NoProfile', '-NonInteractive', '-Command',
    'Start-Process -FilePath $env:CCA_PORTAL_URI -ErrorAction Stop'], {
    ...options,
    env: { SystemRoot: root, WINDIR: root, TEMP: process.env.TEMP, TMP: process.env.TMP,
      USERPROFILE: process.env.USERPROFILE, APPDATA: process.env.APPDATA, LOCALAPPDATA: process.env.LOCALAPPDATA,
      CCA_PORTAL_URI: uri },
  });
}

function createNavigation(catalog, hasLiveManager, dispatch = openSystemUri, platform = process.platform) {
  const { bridgeId } = catalog;
  let busy = false;
  const routes = [];
  for (const page of pages) {
    const uri = fixedUri(catalog, page);
    if (!uri || !page.platforms.includes(platform)) continue;
    let lastDispatch = -Infinity;
    routes.push({
      tool: {
        name: page.name, title: page.title, description: page.description,
        inputSchema: { type: 'object', properties: {}, additionalProperties: false },
        annotations: { readOnlyHint: false, destructiveHint: false, idempotentHint: true, openWorldHint: false },
        _meta: { ui: { visibility: ['app'] } },
      },
      receipt: page.receipt,
      async open() {
        if (busy || performance.now() - lastDispatch < 1000) return 'busy';
        busy = true;
        try {
          if (!await hasLiveManager(bridgeId)) return 'unavailable';
          await dispatch(uri, platform);
          lastDispatch = performance.now();
          return 'dispatched';
        } catch { return 'unavailable'; }
        finally { busy = false; }
      },
    });
  }
  return routes;
}
module.exports = { createNavigation };
