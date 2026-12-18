import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const workspace = fileURLToPath(new URL('../', import.meta.url));
if (process.platform === 'win32' && process.arch === 'x64') {
  const launcherResult = spawnSync(
    'cargo',
    ['build', '--locked', '--release', '-p', 'codex-launcher', '--target-dir', resolve(workspace, 'target')],
    { cwd: workspace, stdio: 'inherit', windowsHide: true },
  );
  if (launcherResult.status !== 0) process.exit(launcherResult.status ?? 1);
}

const flavorFile = process.env.CCA_FLAVOR_CONFIG;
if (process.platform === 'win32' && process.arch === 'x64' && flavorFile) {
  const flavor = JSON.parse(readFileSync(resolve(workspace, 'src-tauri', flavorFile), 'utf8'));
  if (flavor.clientPortal?.enabled === true && flavor.clientPortal.codexInProcessSidebar === true) {
    const result = spawnSync('cargo', ['build', '--locked', '--release', '-p', 'codex-sidebar-native',
      '--target-dir', resolve(workspace, 'target')], { cwd: workspace, stdio: 'inherit', windowsHide: true });
    if (result.status !== 0) process.exit(result.status ?? 1);
  }
}
