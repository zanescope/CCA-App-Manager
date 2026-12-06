import cli from "@tauri-apps/cli";

const args = process.argv.slice(2);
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
