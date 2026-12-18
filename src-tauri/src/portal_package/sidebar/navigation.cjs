'use strict';
const { execFile } = require('node:child_process');
const { createHash } = require('node:crypto');
const { join } = require('node:path');
const { promisify } = require('node:util');
const execute = promisify(execFile);
// Filled by the exporter from the embedded policy, independently of the catalog.
const reservedId = __DEFAULT_FLAVOR_ID__;

const pages = [
  { field: 'accountStatusUrl', action: 'account_status', platforms: ['win32', 'darwin'],
    name: 'open_codex_status_page', title: '打开 Codex 本机状态页',
    description: '按需打开此发行版的 Codex 账户状态窗口。', receipt: 'cca/statusPage' },
  { field: 'officialPreviewUrl', action: 'switch_official', platforms: ['win32', 'darwin', 'linux'],
    name: 'open_codex_official_preview', title: '在本机预览切回官方订阅',
    description: '打开 Codex 官方订阅的本机预览窗口，供用户核对变更并确认。', receipt: 'cca/officialPreview' },
  { field: 'savedProviderPreviewUrl', action: 'switch_saved_provider', platforms: ['win32', 'darwin', 'linux'],
    name: 'open_codex_saved_provider_preview', title: '在本机预览已保存的 API 线路',
    description: '打开切至已保存 Codex API 线路的本机预览窗口，供用户核对变更并确认。', receipt: 'cca/savedProviderPreview' },
];

// The package supplies both the route and its identity. The widget cannot supply a destination.
function fixedUri(catalog, page, platform) {
  const uri = catalog[page.field];
  if (catalog.client !== 'codex' || typeof uri !== 'string') return null;
  const prefix = platform === 'darwin' ? 'cca://portal?' : 'cca-portal://portal?';
  // macOS also handles older component catalogues via the manager.
  const input = uri.startsWith(prefix) ? prefix : 'cca-portal://portal?';
  if (!uri.startsWith(input)) return null;
  const query = uri.slice(input.length);
  const match = /^flavor=([A-Za-z0-9_-]{1,64})&portal=([A-Za-z0-9_-]{1,64})&app=codex&action=([a-z_]+)$/.exec(query);
  if (!match || match[0] !== query || match[3] !== page.action || match[1].toLowerCase() === reservedId) return null;
  const hash = createHash('sha256').update(match[1] + '\0' + match[2]).digest('hex');
  const id = 'cca-portal-' + hash.slice(0, 24);
  return catalog.bridgeId === id && catalog.name === id + '-sidebar' ? prefix + query : null;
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
  // An older installation only owns cca:. Check the new scheme before asking
  // Shell to open it, so Windows does not offer its "find an app" dialog.
  const script = [
    "$key = [Microsoft.Win32.Registry]::ClassesRoot.OpenSubKey('cca-portal')",
    "if ($null -eq $key -or $null -eq $key.GetValue('URL Protocol')) { exit 1 }",
    "$key.Close()",
    "Start-Process -FilePath $env:CCA_PORTAL_URI -ErrorAction Stop",
  ].join('\n');
  await execute(program, ['-NoLogo', '-NoProfile', '-NonInteractive', '-Command',
    script], {
    ...options,
    env: { SystemRoot: root, WINDIR: root, TEMP: process.env.TEMP, TMP: process.env.TMP,
      USERPROFILE: process.env.USERPROFILE, APPDATA: process.env.APPDATA, LOCALAPPDATA: process.env.LOCALAPPDATA,
      CCA_PORTAL_URI: uri },
  });
}

function createNavigation(catalog, dispatch = openSystemUri, platform = process.platform) {
  let busy = false;
  const routes = [];
  for (const page of pages) {
    const uri = fixedUri(catalog, page, platform);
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
