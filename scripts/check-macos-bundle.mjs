// Inspect an installed .app, or the manager inside a read-only release DMG.
// Never launch, modify, sign or remove quarantine from a client.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { createReadStream, lstatSync, mkdtempSync, readFileSync, rmdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";

const config = JSON.parse(readFileSync(new URL("../src-tauri/tauri.conf.json", import.meta.url)));
const products = {
  manager: config.identifier,
  codex: "com.openai.codex",
  claude: "com.anthropic.claudefordesktop",
  antigravity: "com.google.antigravity",
};

function requireCheck(valid, name) {
  if (!valid) throw new Error(name);
}

function executableName(info) {
  const executable = info.CFBundleExecutable;
  requireCheck(typeof executable === "string" && /^[^/\\\0]+$/.test(executable) &&
    ![".", ".."].includes(executable), "invalid executable");
  return executable;
}

export function inspectMetadata(info, product, expectedArch, slices) {
  const id = info.CFBundleIdentifier;
  requireCheck(Object.hasOwn(products, product) && id === products[product], "unexpected bundle identity");
  executableName(info);
  const release = info.CFBundleShortVersionString;
  const build = info.CFBundleVersion;
  requireCheck([release, build].every(v => typeof v === "string" && /^[0-9][\w.+-]{0,100}$/.test(v)), "invalid release or build");
  const arch = slices.trim().split(/\s+/);
  requireCheck(["arm64", "x86_64"].includes(expectedArch) && arch.includes(expectedArch), "architecture mismatch");
  const result = { id, release, build, arch };
  if (product === "manager") {
    requireCheck(release === config.version, "unexpected manager version");
    const schemes = (info.CFBundleURLTypes ?? []).flatMap(type => type.CFBundleURLSchemes ?? []);
    requireCheck(schemes.length === 1 && schemes[0] === "cca", "unexpected manager URL registration");
    requireCheck(typeof info.CFBundleIconFile === "string" && /^[\w .-]+$/.test(info.CFBundleIconFile), "missing icon");
    result.schemes = schemes;
  }
  return result;
}

function run(tool, args, optional = false) {
  const result = spawnSync(tool, args, { encoding: "utf8", timeout: 60_000, maxBuffer: 4 * 1024 * 1024 });
  const ok = !result.error && result.status === 0;
  if (!optional) requireCheck(ok, tool + " failed");
  return { ok, stdout: result.stdout ?? "", stderr: result.stderr ?? "" };
}

async function digest(file) {
  requireCheck(lstatSync(file).isFile(), "expected regular file");
  const hash = createHash("sha256");
  for await (const block of createReadStream(file)) hash.update(block);
  return hash.digest("hex");
}

async function inspect(app, { product, arch, distribution }) {
  const contents = join(app, "Contents");
  const plist = join(contents, "Info.plist");
  requireCheck(lstatSync(app).isDirectory() && lstatSync(plist).isFile(), "expected application bundle");
  const info = JSON.parse(run("/usr/bin/plutil", ["-convert", "json", "-o", "-", plist]).stdout);
  // Validate the executable component before passing it to any system tool.
  const executable = join(contents, "MacOS", executableName(info));
  const meta = lstatSync(executable);
  requireCheck(meta.isFile() && (meta.mode & 0o111) !== 0, "not executable");
  const result = inspectMetadata(info, product, arch, run("/usr/bin/lipo", ["-archs", executable]).stdout);
  const resources = join(contents, "Resources");
  if (product === "manager") {
    const icon = info.CFBundleIconFile.replace(/\.icns$/i, "") + ".icns";
    requireCheck(lstatSync(join(resources, icon)).isFile(), "icon not packaged");
  } else {
    result.archives = {};
    for (const file of ["app.asar", "ion-dist.asar"]) {
      const path = join(resources, file);
      if (lstatSync(path, { throwIfNoEntry: false })) result.archives[file] = await digest(path);
    }
    requireCheck(Object.keys(result.archives).length, "no client archive");
  }
  result.executableSha256 = await digest(executable);
  const signature = run("/usr/bin/codesign", ["-dv", "--verbose=4", app], true);
  result.observedTeam = /^TeamIdentifier=([A-Z0-9]{10})$/m.exec(signature.stderr)?.[1] ?? null;
  result.strictSignature = run("/usr/bin/codesign", ["--verify", "--deep", "--strict", app], true).ok;
  if (product !== "manager" || distribution) {
    result.systemAssessment = run("/usr/sbin/spctl", ["--assess", "--type", "execute", app], true).ok;
  }
  if (distribution) {
    result.stapled = run("/usr/bin/xcrun", ["stapler", "validate", app], true).ok;
  }
  console.log(JSON.stringify(result));
  if (distribution) requireCheck(result.observedTeam && result.strictSignature &&
    result.systemAssessment && result.stapled, "distribution checks failed");
}

async function main() {
  const { values, positionals } = parseArgs({ allowPositionals: true, options: {
    product: { type: "string", default: "manager" }, arch: { type: "string" },
    distribution: { type: "boolean", default: false },
  } });
  requireCheck(process.platform === "darwin" && positionals.length === 1 && values.arch &&
    (!values.distribution || values.product === "manager"), "expected macOS and one .app or manager .dmg with --arch arm64 or x86_64");
  const target = resolve(positionals[0]);
  if (target.endsWith(".app")) return inspect(target, values);
  requireCheck(target.endsWith(".dmg") && values.product === "manager", "unexpected input");
  console.log(JSON.stringify({ dmgSha256: await digest(target) }));
  const mount = mkdtempSync(join(tmpdir(), "cca-check-"));
  let attached = false;
  try {
    run("/usr/bin/hdiutil", ["attach", target, "-readonly", "-nobrowse", "-noautoopen", "-mountpoint", mount]);
    attached = true;
    await inspect(join(mount, config.productName + ".app"), values);
  } finally {
    if (attached) run("/usr/bin/hdiutil", ["detach", mount]);
    if (lstatSync(mount, { throwIfNoEntry: false })) rmdirSync(mount);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch(error => {
    console.error("macOS bundle check failed", error.code || error.message);
    process.exitCode = 1;
  });
}
