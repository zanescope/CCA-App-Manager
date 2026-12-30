// SPDX-License-Identifier: AGPL-3.0-only
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const workspace = fileURLToPath(new URL("../", import.meta.url));
const hosts = ["x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc"];

export function nativeBuilds(env, portal) {
  const requested = env.TARGET || env.TAURI_ENV_TARGET_TRIPLE || env.CARGO_BUILD_TARGET;
  if (requested && !requested.includes("-windows-")) return [];
  if (requested && !hosts.includes(requested)) throw new Error("Unsupported Windows build target");
  const root = resolve(workspace, env.CARGO_TARGET_DIR || "target");
  return hosts.map(target => ({
    target, out: resolve(root, target, "cca-native"),
    args: ["build", "--locked", "--profile", "cca-native", "--target", target, "--target-dir", root,
      "-p", "codex-launcher", ...(portal ? ["-p", "codex-sidebar-native"] : [])],
  }));
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const env = process.env;
  const target = env.TARGET || env.TAURI_ENV_TARGET_TRIPLE || env.CARGO_BUILD_TARGET;
  if (target || process.platform === "win32") {
    const config = env.CCA_FLAVOR_CONFIG;
    const portal = config && JSON.parse(readFileSync(resolve(workspace, "src-tauri", config), "utf8")).clientPortal?.enabled === true;
    for (const { args } of nativeBuilds(env, portal)) {
      const result = spawnSync("cargo", args, { cwd: workspace, stdio: "inherit", windowsHide: true });
      if (result.error) throw result.error;
      if (result.status !== 0) process.exit(result.status ?? 1);
    }
  }
}
