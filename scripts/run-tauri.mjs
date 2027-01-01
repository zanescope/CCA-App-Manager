import cli from "@tauri-apps/cli";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { withWebKitHelpers } from "./appimage-webkit.mjs";
import { prepareBundle } from "./bundle-layout.mjs";

const args = process.argv.slice(2);
const option = args.findIndex(arg => arg === "--target" || arg === "-t");
const target = option >= 0 ? args[option + 1] : args.find(s => s.startsWith("--target="))?.slice(9);
if (target) process.env.TARGET = target;
if (process.env.CARGO_TARGET_DIR) {
  const { resolve } = await import("node:path");
  process.env.CARGO_TARGET_DIR = resolve(process.env.CARGO_TARGET_DIR);
}
if (process.platform === "linux" && (args.includes("build") || args.includes("bundle"))) {
  // Tauri preserves source modes and applies the process umask to generated package files.
  process.umask(0o022);
}

try {
  delete process.env.CCA_WINDOWS_PACKAGE_DIR;
  delete process.env.CCA_LINUX_PACKAGE_DIR;
  const builtImage = prepareBundle(args, process.env, process.platform);
  const cliArgs = withWebKitHelpers(args, process.env, process.platform);
  await cli.run(cliArgs, `npm run ${process.env.npm_lifecycle_event ?? "tauri"}`);
  const image = builtImage();
  if (image) {
    const tool = fileURLToPath(new URL("./compact-appimage.py", import.meta.url));
    const result = spawnSync("python3", [tool, image], {stdio: "inherit"});
    if (result.error?.code === "ENOENT") {
      console.warn("Python 3 不可用，保留原始 AppImage。");
    } else if (result.error || result.status !== 0) {
      throw result.error ?? new Error("AppImage 压缩验证失败，保留原始文件。");
    }
  }
} catch (error) {
  cli.logError(error.message);
  process.exitCode = 1;
}
