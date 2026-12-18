import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { inspectMetadata } from "./check-macos-bundle.mjs";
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

const { version } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url)));
const manager = {
  CFBundleIdentifier: "org.cca-app-manager.desktop", CFBundleShortVersionString: version,
  CFBundleVersion: "123", CFBundleExecutable: "cca-app-manager", CFBundleIconFile: "icon.icns",
  CFBundleURLTypes: [{ CFBundleURLSchemes: ["cca"] }],
};

test("macOS manager must register exactly the supported protocol in either flavor", () => {
  const check = fields => inspectMetadata({ ...manager, ...fields }, "manager", "arm64", "arm64");
  assert.deepEqual(check({}).schemes, ["cca"]);
  for (const schemes of [[], ["cca-portal"], ["cca", "cca-portal"], ["cca", "cca"]]) {
    assert.throws(() => check({ CFBundleURLTypes: [{ CFBundleURLSchemes: schemes }] }));
  }
  for (const fields of [{ CFBundleExecutable: "../other" }, { CFBundleExecutable: ".." },
    { CFBundleShortVersionString: "0.0.0" }, { CFBundleIconFile: "" }, { CFBundleIdentifier: "org.example" }]) {
    assert.throws(() => check(fields));
  }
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
