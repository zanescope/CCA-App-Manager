import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { verifyUpdateDigest, inspectMetadata, managerIdentity, verifyEmbeddedChannel, verifyEmbeddedFlavor, verifyManagerIcon, verifyManagerSignature } from "./check-macos-bundle.mjs";
import { measurements } from "./measure-localization-macos.mjs";

test("profile output must bind every measured phase to the same input", () => {
  const log = ["cold", "warm"].map(phase =>
    'SOURCE codex zh-CN app abc\nPLAN codex zh-CN app {"item":"def"}\nMEASURE ' +
    phase + ' {"client":"codex","elapsedMs":3,"cpuMs":1,"peakBytes":10}').join("\n");
  const parse = value => measurements(value, "codex", ["cold", "warm"], { "codex/app": "abc" });
  assert.equal(parse(log)[0].planSha256, parse(log)[1].planSha256);
  for (const changed of [log.replace("abc", "zzz"), log.replace("warm", "cold"),
    log.replace("PLAN", "SKIP"), "", log.replace("peakBytes", "invalid")]) {
    assert.throws(() => parse(changed));
  }
});

test("a supplied update digest must match the local DMG before mounting", () => {
  const expected = "01ab".repeat(16);
  assert.equal(verifyUpdateDigest(expected, expected.toUpperCase()), expected);
  for (const mismatch of ["", "ab".repeat(32), expected + "0", expected + "\n"]) {
    assert.throws(() => verifyUpdateDigest(expected, mismatch), /digest/);
  }
});

const { version } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url)));
const config = JSON.parse(readFileSync(new URL("../src-tauri/tauri.conf.json", import.meta.url)));
const [primary] = config.plugins["deep-link"].desktop.schemes;
const component = primary + "-portal";
const manager = {
  CFBundleIdentifier: config.identifier, CFBundleShortVersionString: version,
  CFBundleVersion: "123", CFBundleExecutable: "cca-app-manager", CFBundleIconFile: "icon.icns",
  CFBundleURLTypes: [{ CFBundleURLSchemes: [primary] }],
};

test("macOS manager must register exactly the supported protocol in either flavor", () => {
  const check = fields => inspectMetadata({ ...manager, ...fields }, "manager", "arm64", "arm64");
  assert.deepEqual(check({}).schemes, [primary]);
  const foreign = primary === "cca" ? "other-edition" : "cca";
  for (const schemes of [[], [component], [primary, component], [primary, primary], [foreign]]) {
    assert.throws(() => check({ CFBundleURLTypes: [{ CFBundleURLSchemes: schemes }] }));
  }
  for (const fields of [{ CFBundleExecutable: "../other" }, { CFBundleExecutable: ".." },
    { CFBundleShortVersionString: "0.0.0" }, { CFBundleIconFile: "" }, { CFBundleIdentifier: "org.example" }]) {
    assert.throws(() => check(fields));
  }
});

test("a configured manager must match the supplied Tauri identity and repository version", () => {
  const overlay = { identifier: "com.example.workbench", productName: "测试 工作台" };
  const expected = managerIdentity(overlay);
  const info = { ...manager, CFBundleIdentifier: overlay.identifier, CFBundleName: overlay.productName };
  const check = fields => inspectMetadata({ ...info, ...fields }, "manager", "arm64", "arm64", expected);
  assert.equal(check({}).id, overlay.identifier);
  assert.throws(() => inspectMetadata(info, "manager", "arm64", "arm64"));
  assert.throws(() => check({ CFBundleIdentifier: manager.CFBundleIdentifier }));
  assert.throws(() => check({ CFBundleName: "Another" }));
  assert.throws(() => check({ CFBundleShortVersionString: "9.9.9" }));
  for (const productName of ["", "..", "../Other", "A/B", "x\\y", "a\nb"]) {
    assert.throws(() => managerIdentity({ ...overlay, productName }));
  }
  for (const identifier of ["", "../unsafe", " "]) {
    assert.throws(() => managerIdentity({ ...overlay, identifier }));
  }
  assert.throws(() => managerIdentity({ ...overlay, version: "9.9.9" }));
});

test("macOS inspection separates the build number, release, architectures and product identity", () => {
  const check = (id, arch, slices) => inspectMetadata(
    { ...manager, CFBundleIdentifier: id }, "codex", arch, slices);
  const result = check("com.openai.codex", "arm64", "x86_64 arm64\n");
  assert.equal(result.build, "123");
  assert.equal(result.release, version);
  assert.deepEqual(result.arch, ["x86_64", "arm64"]);
  assert.throws(() => check("com.openai.chat", "arm64", "arm64"));
  assert.throws(() => check("com.openai.codex", "x86_64", "arm64"));
  assert.throws(() => inspectMetadata({ ...manager, CFBundleIdentifier: "com.google.antigravity-ide" },
    "antigravity", "x86_64", "x86_64"));
});

test("manager DMG icons remain readable across accounts without imposing a mode on private copies", () => {
  const icon = mode => ({ isFile: () => true, mode });
  verifyManagerIcon(icon(0o100644), true);
  verifyManagerIcon(icon(0o100600), false);
  for (const mode of [0o600, 0o640, 0o604]) {
    assert.throws(() => verifyManagerIcon(icon(mode), true), /readable by all users/);
  }
  assert.throws(() => verifyManagerIcon({ isFile: () => false, mode: 0o644 }, true), /not packaged/);
});

test("manager verification rejects linker-only bundles without requiring a Developer ID in 1.x", () => {
  const local = { observedTeam: null, strictSignature: true };
  const broken = { ...local, strictSignature: false };
  assert.throws(() => verifyManagerSignature(broken, "manager", false), /strict signature/);
  verifyManagerSignature(local, "manager", false);
  verifyManagerSignature(broken, "codex", false);
  assert.throws(() => verifyManagerSignature(local, "manager", true), /distribution/);
  const signed = { ...local, observedTeam: "TESTTEAM01", systemAssessment: true, stapled: true };
  verifyManagerSignature(signed, "manager", true);
  for (const field of Object.keys(signed)) {
    assert.throws(() => verifyManagerSignature({ ...signed, [field]: false }, "manager", true));
  }
});

for (const schemaVersion of [1, 2]) test("manager parity checks the full compiled policy in both executables, schema " + schemaVersion, () => {
  const policy = {
    schemaVersion, flavorId: "example", branding: { appName: "Example", logoDataUrl: "icon-A" },
    presets: [{ clients: ["codex"], model: "example-model" }],
  };
  const encode = value => Buffer.from(JSON.stringify(value));
  const compiled = encode(policy);
  const exe = value => Buffer.concat([Buffer.from([0, 255]), encode(value), Buffer.from([0])]);
  const reference = exe(policy);
  assert.match(verifyEmbeddedFlavor(compiled, reference, exe(policy)), /^[a-f0-9]{64}$/);
  for (const unsupported of [0,3]) {
    const unsupportedPolicy = encode({...policy, schemaVersion: unsupported});
    assert.throws(() => verifyEmbeddedFlavor(unsupportedPolicy, unsupportedPolicy, unsupportedPolicy), /complete compiled/);
  }
  for (const stale of [
    {...policy, schemaVersion: schemaVersion === 1 ? 2 : 1},
    { ...policy, presets: [{ ...policy.presets[0], clients: [] }] },
    { ...policy, branding: { ...policy.branding, logoDataUrl: "icon-B" } },
  ]) {
    assert.throws(() => verifyEmbeddedFlavor(compiled, reference, exe(stale)), /manager build/);
    assert.throws(() => verifyEmbeddedFlavor(compiled, exe(stale), reference), /reference build/);
  }
  assert.throws(() => verifyEmbeddedFlavor(encode({}), reference, reference), /complete compiled/);
});

test("a manager and its reference must accept the same current signed channel", async () => {
  const { generateKeyPairSync, sign } = await import("node:crypto");
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const key = Buffer.from(publicKey.export({ format: "jwk" }).x, "base64url").toString("hex");
  const url = "https://example.org/channel/compatibility.json";
  const env = { CCA_COMPATIBILITY_URL: url, CCA_COMPATIBILITY_PUBLIC_KEY: key };
  function snapshot(expiry) {
    const payload = JSON.stringify({ schemaVersion: 1, flavorId: "test", revision: 3,
      rules: [], expiresAt: new Date(expiry).toISOString() });
    const signature = sign(null, Buffer.from("CCA compatibility feed v1\n" + payload), privateKey);
    return Buffer.from(JSON.stringify({ payload, signature: signature.toString("hex") }));
  }
  const feed = snapshot(Date.now() + 3600000);
  const exe = Buffer.from(url + "\0" + key);
  const stale = Buffer.from(url + "\0" + "0".repeat(64));
  assert.equal(await verifyEmbeddedChannel(feed, "test", exe, exe, env), 3);
  for (const [reference, candidate] of [[exe, stale], [stale, exe], [stale, stale], [exe, Buffer.from(key)]]) {
    await assert.rejects(verifyEmbeddedChannel(feed, "test", reference, candidate, env), /channel mismatch/);
  }
  await assert.rejects(verifyEmbeddedChannel(feed, "other", exe, exe, env), /another flavor/);
  await assert.rejects(verifyEmbeddedChannel(snapshot(0), "test", exe, exe, env), /future expiresAt/);
  await assert.rejects(verifyEmbeddedChannel(feed, "test", stale, stale,
    { ...env, CCA_COMPATIBILITY_PUBLIC_KEY: "0".repeat(64) }), /Invalid feed signature/);
});

test("macOS acceptance launcher binds a real private temp profile before requesting a launch",
  { skip: process.platform !== "darwin" }, async t => {
    const { chmodSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } = await import("node:fs");
    const { execFileSync, spawnSync } = await import("node:child_process");
    const { fileURLToPath } = await import("node:url");
    const tag = "CCA-0123456789AB";
    const root = mkdtempSync("/private/tmp/cca-" + tag.slice(4) + "-aa");
    t.after(() => rmSync(root, { recursive: true, force: true }));
    const home = root + "/profile";
    const env = {
      PATH: "/usr/bin:/bin", HOME: home, CFFIXED_USER_HOME: home, TMPDIR: root + "/",
      CODEX_HOME: home + "/.codex", CLAUDE_CONFIG_DIR: home + "/.claude",
    };
    for (const dir of [home, env.CODEX_HOME, env.CLAUDE_CONFIG_DIR]) mkdirSync(dir, { mode: 0o700 });
    const source = fileURLToPath(new URL("../tests/macos-acceptance/", import.meta.url));
    const bin = root + "/watch";
    // This build has no usable account or application. No test invokes Launch Services.
    writeFileSync(root + "/Kit.swift", `
import Foundation
enum TestKit {
    static let path = "/unused", uid = uid_t.max, prefix = "CCA", parent = "/unused"
    static let app = "Unused.app", executable = "unused", id = "invalid.unused"
    static let link = URL(string: "unused://example")!
    static let activate = false
}`);
    const arch = process.arch === "arm64" ? "arm64" : "x86_64";
    execFileSync("/usr/bin/swiftc", [
      "-target", arch + "-apple-macos13.0", "-module-cache-path", root + "/modules",
      source + "LaunchProfile.swift", root + "/Kit.swift", source + "main.swift", "-o", bin,
    ], { env, cwd: root, timeout: 120000 });
    function check(args, expected, overrides = {}) {
      const result = spawnSync(bin, args, { cwd: root, env: { ...env, ...overrides }, encoding: "utf8", timeout: 5000 });
      assert.equal(result.status, expected.error ? 64 : 0, result.stderr);
      assert.deepEqual(JSON.parse(result.stdout), expected);
    }
    const args = ["check-profile", tag];
    const blocked = { error: "PROFILE" };
    check(args, { profile: true });
    check(["probe"], { error: "ACCOUNT" });
    check(["check-profile", tag + "\n"], blocked);
    check(["check-profile", "CCA-0123456789AC"], blocked);
    for (const key of ["HOME", "CFFIXED_USER_HOME", "TMPDIR", "CODEX_HOME", "CLAUDE_CONFIG_DIR"]) {
      check(args, blocked, { [key]: root });
    }
    chmodSync(home, 0o755);
    check(args, blocked);
    chmodSync(home, 0o700);
    check(args, { profile: true });
    rmSync(env.CODEX_HOME, { recursive: true });
    symlinkSync(env.CLAUDE_CONFIG_DIR, env.CODEX_HOME);
    check(args, blocked);
  });

for (const [suite, title] of [
  ["test_launch_binding.py", "macOS acceptance binds only finished launches and refuses subsequent replacements"],
  ["test_service_probe.py", "macOS Services match their host and require a visible menu before removal"],
]) {
  test(title, { skip: process.platform !== "darwin" }, async () => {
    const { spawnSync } = await import("node:child_process");
    const { fileURLToPath } = await import("node:url");
    const source = fileURLToPath(new URL("../tests/macos-acceptance/", import.meta.url));
    // Isolated Python excludes the working directory. Only load the selected fixture.
    const result = spawnSync("/usr/bin/python3", [
      "-IB", "-m", "unittest", "discover", "-s", source, "-p", suite,
    ], { cwd: source, timeout: 15000, env: { PATH: "/usr/bin:/bin" }, encoding: "utf8" });
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stderr, /Ran [1-9]\d* tests? /);
  });
}
