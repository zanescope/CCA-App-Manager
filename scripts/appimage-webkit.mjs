// SPDX-License-Identifier: AGPL-3.0-only
import {existsSync, readFileSync, realpathSync, statSync} from "node:fs";
import {isAbsolute, join, relative, resolve, sep} from "node:path";
import {bundleOptions, requested} from "./bundle-layout.mjs";

// After a failed multi-format bundle Tauri may leave the previous format
// stamped on the input binary. Never attempt a second in-place stamp.
export function verifyLinuxBundleInput(dir) {
  const bytes = readFileSync(join(dir, "cca-app-manager"));
  const prefix = Buffer.from("__TAURI_BUNDLE_TYPE_VAR_");
  const start = bytes.indexOf(prefix);
  if (start < 0 || start !== bytes.lastIndexOf(prefix) ||
      bytes.toString("latin1", start + prefix.length, start + prefix.length + 3) !== "UNK") {
    throw new Error("Invalid Linux bundle type on input. Rebuild in a fresh CARGO_TARGET_DIR before bundling.");
  }
}

const layouts = {
  x64: ["x86_64-linux-gnu", 62, 2],
  arm64: ["aarch64-linux-gnu", 183, 2],
  ia32: ["i386-linux-gnu", 3, 1],
  arm: ["arm-linux-gnueabihf", 40, 1],
};

function member(root, path, machine, elfClass) {
  const name = join(root, path);
  const rel = relative(realpathSync(root), realpathSync(name));
  if (isAbsolute(rel) || rel === ".." || rel.startsWith(".." + sep) || !statSync(name).isFile()) {
    throw new Error("Unexpected WebKit file outside the selected build root: " + path);
  }
  const bytes = readFileSync(name);
  if (bytes.length < 52 || bytes.toString("hex",0,4) !== "7f454c46" ||
      bytes[4] !== elfClass || bytes[5] !== 1 || bytes.readUInt16LE(18) !== machine) {
    throw new Error("Incorrect WebKit ELF architecture: " + path);
  }
  return bytes;
}

// linuxdeploy relocates /usr paths in WebKitGTK. Tauri searches only the
// build host's /usr for helper programs, even when the library is in a sysroot.
export function withWebKitHelpers(argv, env, platform, arch = process.arch, host = "/") {
  if (platform !== "linux") return argv;
  const options = bundleOptions(argv, env);
  if (!options || !requested(options.args, "appimage")) return argv;
  const {args, target} = options;
  if (target && !target.includes("-linux-")) return argv;
  if (target) {
    const cpu = target.split("-")[0];
    arch = {x86_64:"x64", aarch64:"arm64", i686:"ia32", armv7:"arm", arm:"arm"}[cpu];
  }
  const layout = layouts[arch];
  if (!layout) return argv;
  const [triple, machine, elfClass] = layout;
  const dirs = ["usr/lib/" + triple, "usr/lib64", "usr/lib", "usr/libexec"];
  const soname = "libwebkit2gtk-4.1.so.0";
  const loaded = (env.LD_LIBRARY_PATH || "").split(":")
    .find(dir => isAbsolute(dir) && existsSync(join(dir, soname)));
  const libdir = loaded && resolve(loaded);
  const suffix = libdir && dirs.find(dir => libdir.endsWith("/" + dir));
  const sysroot = env.PKG_CONFIG_SYSROOT_DIR;
  const root = resolve(sysroot || (suffix && libdir.slice(0,-suffix.length)) || host);
  const lib = dirs.map(dir => dir + "/" + soname).find(path => existsSync(join(root,path)));
  if (!lib) throw new Error("Cannot find WebKitGTK 4.1 in the selected Linux build root");
  if (loaded && realpathSync(join(loaded, soname)) !== realpathSync(join(root, lib))) {
    throw new Error("LD_LIBRARY_PATH and the WebKitGTK build root select different libraries");
  }
  const bytes = member(root, lib, machine, elfClass);
  const paths = dirs.map(dir => dir + "/webkit2gtk-4.1");
  const embedded = paths.filter(path => bytes.includes(Buffer.from("/" + path + "\0")));
  const candidates = embedded.length ? embedded : paths.filter(path => existsSync(join(root,path)));
  if (candidates.length !== 1) throw new Error("Cannot identify a unique WebKitGTK helper directory");
  const files = {};
  for (const file of ["WebKitWebProcess", "WebKitNetworkProcess",
      "injected-bundle/libwebkit2gtkinjectedbundle.so", "WebKitGPUProcess"]) {
    const path = candidates[0] + "/" + file;
    const name = join(root, path);
    if (file === "WebKitGPUProcess" && !existsSync(name)) continue;
    if (!existsSync(name)) throw new Error("Missing WebKit helper: " + path);
    const data = member(root, path, machine, elfClass);
    if (process.platform === "linux" && file.endsWith("Process") && !(statSync(name).mode & 0o111)) {
      throw new Error("Non-executable WebKit helper: " + path);
    }
    const native = join(host, path);
    if (existsSync(native) && !data.equals(readFileSync(native))) {
      throw new Error("Conflicting host and sysroot WebKit helpers: " + path);
    }
    // Tauri already copies the other three files from the native filesystem.
    if (root !== resolve(host) || file === "WebKitGPUProcess") files[path] = name;
  }
  if (!Object.keys(files).length) return argv;
  const config = JSON.stringify({bundle:{linux:{appimage:{files}}}});
  return [...args, "--config", config, ...argv.slice(args.length)];
}
