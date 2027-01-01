// SPDX-License-Identifier: AGPL-3.0-only
import {existsSync, lstatSync, readdirSync} from "node:fs";
import {join, resolve} from "node:path";
import {fileURLToPath} from "node:url";

const workspace = fileURLToPath(new URL("../", import.meta.url));
const skip = () => undefined;

function images(dir) {
  const found = new Map();
  if (!existsSync(dir)) return found;
  for (const file of readdirSync(dir)) {
    if (!file.endsWith(".AppImage")) continue;
    const path = join(dir, file);
    const s = lstatSync(path, {bigint:true});
    if (s.isFile()) found.set(path, [s.dev,s.ino,s.size,s.mtimeNs,s.ctimeNs].join("/"));
  }
  return found;
}

export function requested(args, type) {
  const selection = [];
  for (let i = 0; i < args.length; i++) {
    if (args[i].startsWith("--bundles=")) selection.push(args[i].slice(10));
    if (["-b","--bundles"].includes(args[i])) {
      while (args[i+1] && !args[i+1].startsWith("-")) selection.push(args[++i]);
    }
  }
  return selection.length === 0 || selection.flatMap(x => x.split(",")).includes(type);
}

export function bundleOptions(argv, env) {
  const args = argv.includes("--") ? argv.slice(0, argv.indexOf("--")) : argv;
  if (!["build","bundle"].includes(args[0]) ||
      args.some(arg => ["--no-bundle","-d","--debug","-h","--help"].includes(arg))) return undefined;
  const pos = args.findIndex(arg => arg === "--target" || arg === "-t");
  const target = (pos >= 0 ? args[pos+1] : args.find(s => s.startsWith("--target="))?.slice(9))
    || env.CARGO_BUILD_TARGET || "";
  if (target && !/^[a-zA-Z0-9_-]+$/.test(target)) return undefined;
  return {args, target};
}

export function prepareBundle(argv, env, platform) {
  const options = bundleOptions(argv, env);
  if (!options) return skip;
  const {args, target} = options;
  const release = resolve(workspace, env.CARGO_TARGET_DIR || "target", target, "release");
  if (platform === "win32" && (!target || target.includes("-windows-"))) {
    env.CCA_WINDOWS_PACKAGE_DIR = release;
  }
  if (platform === "win32" && requested(args, "msi") && (!target || target.includes("-windows-"))) {
    // WiX automatically includes adjacent DLLs. Do not ship an earlier build's
    // private policy or remove a user's artifact to make the check pass.
    const stale = join(release, "codex_sidebar_native.dll");
    if (lstatSync(stale, {throwIfNoEntry:false})) {
      throw new Error("MSI 目录仍有 codex_sidebar_native.dll。请另存该旧构建产物，或改用新的 CARGO_TARGET_DIR 并重新构建。");
    }
  }
  if (platform === "linux" && (!target || target.includes("-linux-"))) {
    env.CCA_LINUX_PACKAGE_DIR = release;
  }
  if (platform !== "linux" || !requested(args, "appimage") ||
      (target && !target.startsWith("x86_64-unknown-linux-")) ||
      ["TAURI_SIGNING_PRIVATE_KEY","SIGN","LDAI_SIGN","LDAI_SIGN_KEY","UPDATE_INFORMATION",
       "LDAI_UPDATE_INFORMATION","LDAI_GUESS_UPDATE_INFORMATION","UPD_INFO","LDAI_UPD_INFO"]
        .some(key => env[key] !== undefined)) return skip;
  const dir = join(release,"bundle","appimage");
  const before = images(dir);
  return () => {
    const changed = [...images(dir)].filter(([p,id]) => before.get(p) !== id);
    if (changed.length > 1) throw new Error("Multiple new AppImages, cannot identify one build");
    if (changed.length === 0) return undefined;
    const [[file]] = changed;
    if ([".sig",".zsync",".tar.gz",".tar.gz.sig"].some(s => existsSync(file+s))) return undefined;
    return file;
  };
}
