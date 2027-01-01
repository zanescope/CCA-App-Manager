// SPDX-License-Identifier: AGPL-3.0-only
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { resolve } from "node:path";
import * as native from "./prepare-codex-sidebar.mjs";

test("Windows payloads follow the Cargo target and use disjoint MSVC output roots", () => {
  for (const arch of ["x86_64", "aarch64"]) {
    const root = resolve("target", "custom with spaces");
    const plan = native.nativeBuilds({ TARGET: arch + "-pc-windows-msvc", CARGO_TARGET_DIR: root }, true);
    assert.deepEqual(plan.map(item => item.target), ["x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc"]);
    for (const { target, args, out } of plan) {
      assert.equal(args[args.indexOf("--target") + 1], target);
      assert.equal(args[args.indexOf("--target-dir") + 1], root);
      assert.ok(args.includes("--locked") && args.includes("codex-launcher") && args.includes("codex-sidebar-native"));
      assert.equal(out, resolve(root, target, "cca-native"));
      assert.notEqual(out, resolve(root, target, "release"));
    }
  }
  assert.deepEqual(native.nativeBuilds({TARGET:"aarch64-apple-darwin"}, true), []);
  assert.ok(native.nativeBuilds({TARGET:"x86_64-pc-windows-msvc"},false).every(p=>!p.args.includes("codex-sidebar-native")));
  assert.throws(()=>native.nativeBuilds({TARGET:"i686-pc-windows-msvc"},true),/unsupported/i);
});

test("native files are built outside every Tauri directory scanned for MSI resources", () => {
  const root = resolve("target", "path with spaces");
  for (const portal of [false, true]) {
    for (const {target, args, out} of native.nativeBuilds({CARGO_TARGET_DIR:root}, portal)) {
      assert.equal(out, resolve(root, target, "cca-native"));
      assert.ok(!args.includes("--release"));
      assert.equal(args[args.indexOf("--profile") + 1], "cca-native");
    }
  }
});

test("WiX retains the locked upstream template except for cabinet compression and the exact import cleanup hook", () => {
  const read = file => readFileSync(new URL("../" + file, import.meta.url), "utf8").replaceAll("\r\n", "\n");
  const config = JSON.parse(read("src-tauri/tauri.windows.conf.json"));
  const template = read("src-tauri/" + config.bundle.windows.wix.template);
  assert.equal(JSON.parse(read("package-lock.json")).packages["node_modules/@tauri-apps/cli"].version, "2.12.6");
  assert.equal(template.match(/ CompressionLevel="high"/g)?.length, 1);
  const cleanup = `        <!-- Only withdraw this installed copy's per-user CC Switch candidate. -->
        <CustomAction Id="WithdrawImportRegistration" FileKey="Path"
                      ExeCommand="--cca-withdraw-import-registration"
                      Execute="immediate" Return="ignore" />
        <InstallExecuteSequence>
          <Custom Action="WithdrawImportRegistration" Before="RemoveFiles">Installed AND REMOVE="ALL" AND NOT UPGRADINGPRODUCTCODE</Custom>
        </InstallExecuteSequence>

`;
  assert.equal(template.split(cleanup).length, 2);
  const upstream = template.replace(' CompressionLevel="high"', '').replace(cleanup, '');
  const hooks = read("src-tauri/" + config.bundle.windows.nsis.installerHooks);
  assert.ok(hooks.includes("!macro NSIS_HOOK_PREUNINSTALL"));
  assert.ok(hooks.includes("$UpdateMode <> 1"));
  assert.ok(hooks.includes("--cca-withdraw-import-registration"));
  assert.ok(!hooks.includes("UserChoice"));
  assert.equal(createHash("sha256").update(upstream).digest("hex"),
    "8010caf841880a79bdc0734c7e788e00df6e07e277ac5da3b02575230ea8636d");
});
