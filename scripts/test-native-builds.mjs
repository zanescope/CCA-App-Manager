// SPDX-License-Identifier: AGPL-3.0-only
import assert from "node:assert/strict";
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
      assert.equal(out, resolve(root, target, "release"));
    }
  }
  assert.deepEqual(native.nativeBuilds({TARGET:"aarch64-apple-darwin"}, true), []);
  assert.ok(native.nativeBuilds({TARGET:"x86_64-pc-windows-msvc"},false).every(p=>!p.args.includes("codex-sidebar-native")));
  assert.throws(()=>native.nativeBuilds({TARGET:"i686-pc-windows-msvc"},true),/unsupported/i);
});
