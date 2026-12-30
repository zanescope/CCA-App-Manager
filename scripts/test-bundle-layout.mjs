// SPDX-License-Identifier: AGPL-3.0-only
import { test } from "node:test";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync, readFileSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { prepareBundle } from "./bundle-layout.mjs";

function lab(t) {
  const dir = mkdtempSync(join(tmpdir(), "cca size "));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

test("MSI discovery refuses a residual private module without moving it or excluding other DLLs", t => {
  const root = lab(t);
  const triple = "aarch64-pc-windows-msvc";
  const env = { CARGO_TARGET_DIR: root };
  const here = join(root, triple, "release");
  mkdirSync(here, { recursive:true });
  writeFileSync(join(here, "WebView2Loader.dll"), "keep");
  const args = ["build","--target",triple,"--bundles","nsis,msi","--ci","--","--locked"];
  assert.doesNotThrow(() => prepareBundle(args, env, "win32"));
  const privateFile = join(here,"codex_sidebar_native.dll");
  writeFileSync(privateFile, "artifact");
  assert.throws(() => prepareBundle(args, env, "win32"), /codex_sidebar_native/);
  assert.throws(() => prepareBundle(["bundle","--target="+triple], env, "win32"), /codex_sidebar_native/);
  for (const flags of [["--no-bundle"], ["--debug"], ["-b","nsis"], ["--bundles=nsis"]]) {
    assert.doesNotThrow(() => prepareBundle(["build","--target",triple,...flags],env,"win32"));
  }
  assert.doesNotThrow(() => prepareBundle(["build"], env, "win32"));
  assert.equal(readFileSync(privateFile,"utf8"), "artifact");
});

test("only a fresh, unambiguous Linux AppImage from this invocation is eligible", t => {
  const root=lab(t);
  const triple="x86_64-unknown-linux-gnu";
  const env = { CARGO_TARGET_DIR:root };
  const dir = join(root, triple,"release","bundle","appimage");
  const image = join(dir,"candidate.AppImage");
  const plan = () => prepareBundle(["bundle","-b","deb","appimage","--target="+triple],env,"linux");
  const fresh = plan();
  mkdirSync(dir,{recursive:true});
  writeFileSync(image,"first");
  assert.equal(fresh(),image);
  assert.equal(plan()(),undefined);
  const changed=plan();
  writeFileSync(image,"different");
  assert.equal(changed(),image);
  const two=plan();
  writeFileSync(image,"first");
  writeFileSync(join(dir,"other.AppImage"),"unrelated");
  assert.throws(two,/multiple/i);
  if (process.platform !== "win32") {
    const another=plan();
    symlinkSync(image,join(dir,"link.AppImage"));
    assert.equal(another(),undefined);
  }
});

test("skip non-package commands, other targets, update artifacts and signing requests", t => {
  const root=lab(t);
  const env={ CARGO_TARGET_DIR:root };
  const checks=[
    ...[["dev"],["build","--no-bundle"],["bundle","--bundles","deb,rpm"],
        ["bundle","--target","aarch64-apple-darwin"],["build","--debug"]]
       .map(args=>prepareBundle(args,env,"linux")),
    ...["LDAI_SIGN","SIGN","TAURI_SIGNING_PRIVATE_KEY","LDAI_UPDATE_INFORMATION","UPDATE_INFORMATION"]
       .map(key=>prepareBundle(["build"],{...env,[key]:"yes"},"linux"))
  ];
  const signed=prepareBundle(["bundle"],env,"linux");
  const dir=join(root,"release","bundle","appimage");
  mkdirSync(dir,{recursive:true});
  const file=join(dir,"signed.AppImage");
  writeFileSync(file,"app");
  for(const check of checks) assert.equal(check(),undefined);
  writeFileSync(file+".sig","sig");
  assert.equal(signed(),undefined);
});

if (process.platform === "linux") {
  test("AppImage metadata and the archive publication checks reject unsafe candidates", () => {
    const file = fileURLToPath(new URL("./test-compact-appimage.py", import.meta.url));
    execFileSync("python3", ["-B", file], {stdio:"pipe"});
  });
}

test("Windows bundle preflight detects stale, empty or mismatched compressed assets", async t => {
  const {verifyWindowsAssets} = await import("./windows-assets.mjs");
  const {brotliCompressSync} = await import("node:zlib");
  const dir = lab(t);
  const exe = join(dir, "cca-app-manager.exe");
  mkdirSync(join(dir, "assets"));
  const sources = new Map([
    ["index.html", '<!doctype html>\n<html><script crossorigin src="/assets/main.js"></script></html>'],
    ["portal-runtime.html", "<html><body>Portal</body></html>"],
    ["assets/main.js", 'console.log("fixture")'],
    ["assets/index.css", "body{color:red}"],
  ]);
  for (const [name, content] of sources) writeFileSync(join(dir,name),content);
  function build(invalid) {
    const bytes = [];
    for (const [name, content] of sources) {
      const mapped = content.replace("<!doctype html>\n","<!DOCTYPE html>").replace("crossorigin ", 'crossorigin="" ');
      const payload = brotliCompressSync(mapped);
      bytes.push(Buffer.from("/"+name), invalid === name ? Buffer.alloc(payload.length) : payload);
    }
    writeFileSync(exe, Buffer.concat(bytes));
  }
  build();
  assert.equal(verifyWindowsAssets(dir,dir),4);
  for (const name of sources.keys()) {
    build(name);
    const before = readFileSync(exe);
    assert.throws(() => verifyWindowsAssets(dir,dir), /asset/);
    assert.deepEqual(readFileSync(exe),before);
  }
  build();
  writeFileSync(join(dir,"assets/main.js"), "different");
  assert.throws(() => verifyWindowsAssets(dir,dir), /asset/);
});
