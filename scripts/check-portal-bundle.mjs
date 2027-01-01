import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { resolve } from 'node:path';

if (process.platform === 'linux' && process.env.TAURI_ENV_PLATFORM === 'linux' && process.umask() !== 0o022) {
  console.error('Linux 打包需要 022 权限掩码。请使用 npm run tauri:build 或 npm run tauri -- bundle。');
  process.exit(1);
}

// Tauri runs this hook before producing an installer. Relative flavor paths
// have the same base as the Rust build script, regardless of the caller's cwd.
const crate = fileURLToPath(new URL('../src-tauri/', import.meta.url));
const flavorFile = process.env.CCA_FLAVOR_CONFIG;
let flavor;
if (flavorFile) {
  try {
    flavor = JSON.parse(readFileSync(resolve(crate, flavorFile), 'utf8'));
  } catch {
    console.error('无法读取发行配置，已停止生成安装包。');
    process.exit(1);
  }
}
const portal = flavor?.clientPortal;
const switchClient = ['codex', 'claude'].some(client => portal?.clients?.[client]?.enabled === true);
const ag = portal?.clients?.antigravity;
// Match the public projection in flavor_presentation.rs. Without a visible
// website the compiler drops the IDE presentation, even for an App connector.
const website = Array.isArray(portal?.actions) && portal.actions.some(action =>
  action?.kind === 'open_url' && action.id !== 'homepage' &&
  (action.visibleWhen === undefined || action.visibleWhen === 'always'));
const ide = ag?.presentation === 'ideStatusBar' && website;
const appAccount = !switchClient && ag?.enabled === true && !ide &&
  (portal?.liveBalance?.enabled === true || portal?.keyValidation?.enabled === true);
const supported = ['windows', 'linux'].includes(process.env.TAURI_ENV_PLATFORM);
const { flavorId: defaultId } = JSON.parse(readFileSync(new URL('../compatibility/policy.json', import.meta.url), 'utf8'));
const needsProtocol = supported && Boolean(flavor && flavor.flavorId?.toLowerCase() !== defaultId.toLowerCase() &&
  portal?.enabled === true && (switchClient || appAccount));
const mode = process.argv[2];
if (mode !== (needsProtocol ? 'portal' : 'default')) {
  console.error(needsProtocol
    ? '此发行版需要本机入口协议。请在 Tauri 打包命令中添加 --config src-tauri/tauri.portal.conf.json。'
    : '当前平台或发行版使用默认打包配置。请移除 tauri.portal.conf.json。');
  process.exitCode = 1;
}

// The CLI wrapper passes the exact target output directory to beforeBundleCommand.
if (process.platform === "win32" && process.env.CCA_WINDOWS_PACKAGE_DIR && !process.exitCode) {
  const {verifyWindowsAssets} = await import("./windows-assets.mjs");
  const count = verifyWindowsAssets(process.env.CCA_WINDOWS_PACKAGE_DIR);
  console.log("Verified %d embedded Windows assets", count);
}

if (process.platform === "linux" && process.env.CCA_LINUX_PACKAGE_DIR && !process.exitCode) {
  const {verifyLinuxBundleInput} = await import("./appimage-webkit.mjs");
  verifyLinuxBundleInput(process.env.CCA_LINUX_PACKAGE_DIR);
}
