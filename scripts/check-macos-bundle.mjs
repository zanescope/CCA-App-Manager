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

// Use the same, independently supplied overlay as the Tauri build. Never take
// the expected identity from the bundle being verified.
export function managerIdentity(overlay) {
  const { identifier, productName } = overlay;
  requireCheck(typeof identifier === "string" && /^[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+$/.test(identifier),
    "invalid manager identifier");
  requireCheck(typeof productName === "string" && productName.trim().length > 0 &&
    !/[/\\:\u0000-\u001f\u007f]/.test(productName) && ![".", ".."].includes(productName),
    "invalid manager product name");
  requireCheck(overlay.version === undefined || overlay.version === config.version, "unexpected overlay version");
  return { identifier, productName };
}

function executableName(info) {
  const executable = info.CFBundleExecutable;
  requireCheck(typeof executable === "string" && /^[^/\\\0]+$/.test(executable) &&
    ![".", ".."].includes(executable), "invalid executable");
  return executable;
}

export function inspectMetadata(info, product, expectedArch, slices, identity) {
  const id = info.CFBundleIdentifier;
  const expectedId = product === "manager" && identity ? identity.identifier : products[product];
  requireCheck(Object.hasOwn(products, product) && id === expectedId, "unexpected bundle identity");
  executableName(info);
  const release = info.CFBundleShortVersionString;
  const build = info.CFBundleVersion;
  requireCheck([release, build].every(v => typeof v === "string" && /^[0-9][\w.+-]{0,100}$/.test(v)), "invalid release or build");
  const arch = slices.trim().split(/\s+/);
  requireCheck(["arm64", "x86_64"].includes(expectedArch) && arch.includes(expectedArch), "architecture mismatch");
  const result = { id, release, build, arch };
  if (product === "manager") {
    if (identity) requireCheck(info.CFBundleName === identity.productName, "unexpected manager name");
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

// Client inspection records failures so the caller can compare original and modified
// samples. A manager artifact is a build gate, even before Developer ID distribution.
export function verifyManagerSignature(result, product, distribution) {
  if (product !== "manager") return;
  requireCheck(result.strictSignature, "manager bundle failed strict signature verification");
  if (distribution) requireCheck(result.observedTeam && result.systemAssessment &&
    result.stapled, "distribution checks failed");
}

// Compare the exact normalized policy emitted by build.rs, including the inline
// logo and client-scoped presets. Never execute the reference or print its policy.
export function verifyEmbeddedFlavor(compiled, reference, candidate) {
  const policy = JSON.parse(compiled.toString("utf8"));
  requireCheck([1, 2].includes(policy?.schemaVersion) && typeof policy.flavorId === "string" &&
    policy.flavorId.length > 0 && Array.isArray(policy.presets) && policy.branding?.appName,
    "expected a complete compiled connection flavor");
  requireCheck(reference.includes(compiled), "reference build does not contain this flavor");
  requireCheck(candidate.includes(compiled), "manager build does not contain this flavor");
  return createHash("sha256").update(compiled).digest("hex");
}

// A matching UI policy does not identify the update channel. Check the separately
// pinned URL and key against both executables and a signed snapshot from that URL.
export async function verifyEmbeddedChannel(bytes, flavorId, reference, candidate, env = process.env) {
  const url = env.CCA_COMPATIBILITY_URL?.trim();
  const key = env.CCA_COMPATIBILITY_PUBLIC_KEY?.trim();
  requireCheck(url?.startsWith("https://") && /^[a-f0-9]{64}$/i.test(key ?? ""),
    "expected a pinned HTTPS compatibility URL and public key");
  const { verifyCurrentFeed } = await import("./sign-compatibility.mjs");
  const feed = verifyCurrentFeed(bytes, key, url);
  requireCheck(feed.flavorId === flavorId, "compatibility feed is for another flavor");
  for (const exe of [reference, candidate]) {
    requireCheck(exe.includes(url) && exe.includes(key), "executable compatibility channel mismatch");
  }
  return feed.revision;
}

export function verifyManagerIcon(meta, fromDmg) {
  requireCheck(meta.isFile(), "icon not packaged");
  // A DMG may be installed in /Applications by a different account.
  if (fromDmg) requireCheck((meta.mode & 0o444) === 0o444, "DMG icon not readable by all users");
}

async function inspect(app, { product, arch, distribution, identity, parity, fromDmg = false }) {
  const contents = join(app, "Contents");
  const plist = join(contents, "Info.plist");
  requireCheck(lstatSync(app).isDirectory() && lstatSync(plist).isFile(), "expected application bundle");
  const info = JSON.parse(run("/usr/bin/plutil", ["-convert", "json", "-o", "-", plist]).stdout);
  // Validate the executable component before passing it to any system tool.
  const executable = join(contents, "MacOS", executableName(info));
  const meta = lstatSync(executable);
  requireCheck(meta.isFile() && (meta.mode & 0o111) !== 0, "not executable");
  const result = inspectMetadata(info, product, arch, run("/usr/bin/lipo", ["-archs", executable]).stdout, identity);
  const resources = join(contents, "Resources");
  if (product === "manager") {
    const icon = info.CFBundleIconFile.replace(/\.icns$/i, "") + ".icns";
    verifyManagerIcon(lstatSync(join(resources, icon)), fromDmg);
    if (parity) {
      const compiled = readFileSync(parity.compiled);
      const reference = readFileSync(parity.reference);
      const candidate = readFileSync(executable);
      result.flavorSha256 = verifyEmbeddedFlavor(compiled, reference, candidate);
      if (parity.feed) {
        result.compatibilityRevision = await verifyEmbeddedChannel(
          readFileSync(parity.feed), JSON.parse(compiled).flavorId, reference, candidate);
      }
    }
  } else {
    result.archives = {};
    for (const file of ["app.asar", "ion-dist.asar", "webview.asar", "default_app.asar"]) {
      const path = join(resources, file);
      if (lstatSync(path, { throwIfNoEntry: false })) result.archives[file] = await digest(path);
    }
    requireCheck(Object.hasOwn(result.archives, "app.asar") ||
      (product === "claude" && Object.hasOwn(result.archives, "ion-dist.asar")), "no client archive");
  }
  result.executableSha256 = await digest(executable);
  const signature = run("/usr/bin/codesign", ["-dv", "--verbose=4", app], true);
  result.observedTeam = /^TeamIdentifier=([A-Z0-9]{10})$/m.exec(signature.stderr)?.[1] ?? null;
  result.signatureKind = !signature.ok ? "unavailable"
    : /^Signature=adhoc$/m.test(signature.stderr) ? "ad-hoc" : "signed";
  result.strictSignature = run("/usr/bin/codesign", ["--verify", "--deep", "--strict", app], true).ok;
  if (product !== "manager" || distribution) {
    result.systemAssessment = run("/usr/sbin/spctl", ["--assess", "--type", "execute", app], true).ok;
  }
  if (distribution) {
    result.stapled = run("/usr/bin/xcrun", ["stapler", "validate", app], true).ok;
  }
  console.log(JSON.stringify(result));
  verifyManagerSignature(result, product, distribution);
}

export function verifyUpdateDigest(actual, expected) {
  requireCheck(typeof expected === "string" && expected.length === 64 &&
    /^[0-9a-f]+$/i.test(expected) && actual === expected.toLowerCase(), "manager update digest mismatch");
  return actual;
}

async function main() {
  const { values, positionals } = parseArgs({ allowPositionals: true, options: {
    product: { type: "string", default: "manager" }, arch: { type: "string" },
    config: { type: "string" }, "update-sha256": { type: "string" },
    "compiled-flavor": { type: "string" }, "reference-exe": { type: "string" },
    "compatibility-feed": { type: "string" },
    distribution: { type: "boolean", default: false },
  } });
  requireCheck(process.platform === "darwin" && positionals.length === 1 && values.arch &&
    (!values.distribution || values.product === "manager"), "expected macOS and one .app or manager .dmg with --arch arm64 or x86_64");
  if (values.config !== undefined) {
    requireCheck(values.product === "manager", "--config is only valid for the manager");
    values.identity = managerIdentity(JSON.parse(readFileSync(values.config, "utf8")));
  }
  const compiled = values["compiled-flavor"];
  const reference = values["reference-exe"];
  const feed = values["compatibility-feed"];
  if (compiled !== undefined || reference !== undefined || feed !== undefined) {
    requireCheck(values.product === "manager" && compiled && reference &&
      lstatSync(compiled).isFile() && lstatSync(reference).isFile(),
      "manager parity needs --compiled-flavor and --reference-exe regular files");
    if (feed !== undefined) {
      const meta = lstatSync(feed);
      requireCheck(meta.isFile() && meta.size <= 256 * 1024, "invalid compatibility feed file");
    }
    values.parity = { compiled, reference, feed };
  }
  const target = resolve(positionals[0]);
  const expected = values["update-sha256"];
  if (expected !== undefined) requireCheck(target.endsWith(".dmg"), "update digest requires a DMG");
  if (target.endsWith(".app")) return inspect(target, values);
  requireCheck(target.endsWith(".dmg") && values.product === "manager", "unexpected input");
  requireCheck(lstatSync(target).isFile(), "expected a regular DMG file");
  const dmgSha256 = await digest(target);
  if (expected !== undefined) verifyUpdateDigest(dmgSha256, expected);
  console.log(JSON.stringify({ dmgSha256 }));
  const mount = mkdtempSync(join(tmpdir(), "cca-check-"));
  let attached = false;
  try {
    run("/usr/bin/hdiutil", ["attach", target, "-readonly", "-nobrowse", "-noautoopen", "-mountpoint", mount]);
    attached = true;
    verifyUpdateDigest(await digest(target), dmgSha256);
    await inspect(join(mount, (values.identity ?? config).productName + ".app"), { ...values, fromDmg: true });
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
