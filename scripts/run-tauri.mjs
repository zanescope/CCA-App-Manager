import cli from "@tauri-apps/cli";

const args = process.argv.slice(2);
const option = args.indexOf("--target");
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
  await cli.run(args, `npm run ${process.env.npm_lifecycle_event ?? "tauri"}`);
} catch (error) {
  cli.logError(error.message);
  process.exitCode = 1;
}
