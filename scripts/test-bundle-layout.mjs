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

test("Linux bundle preflight refuses an executable stamped by an interrupted bundle", async t => {
  const { verifyLinuxBundleInput } = await import("./appimage-webkit.mjs");
  const dir = lab(t);
  const path = join(dir, "cca-app-manager");
  for (const marker of ["APP", "RPM", "DEB", "UNK", "UNK__TAURI_BUNDLE_TYPE_VAR_APP", ""]) {
    const buffer = Buffer.from(marker ? "__TAURI_BUNDLE_TYPE_VAR_" + marker : "missing");
    writeFileSync(path, buffer);
    if (marker === "UNK") verifyLinuxBundleInput(dir);
    else assert.throws(() => verifyLinuxBundleInput(dir), /bundle type/);
    assert.deepEqual(readFileSync(path), buffer);
  }
  const env = {CARGO_TARGET_DIR: dir};
  prepareBundle(["bundle", "-t", "x86_64-unknown-linux-gnu", "-b", "deb,rpm"], env, "linux");
  assert.equal(env.CCA_LINUX_PACKAGE_DIR, join(dir, "x86_64-unknown-linux-gnu", "release"));
});

test("Tauri Linux packaging adds a complete sysroot WebKit family before signing and preserves portal flags", async t => {
  const { withWebKitHelpers } = await import("./appimage-webkit.mjs");
  const dir = lab(t);
  const env = {PKG_CONFIG_SYSROOT_DIR: dir, TAURI_SIGNING_PRIVATE_KEY: "test"};
  const args = ["build", "--config", "src-tauri/tauri.portal.conf.json", "--bundles=deb,appimage", "--", "--locked"];
  const parent = "usr/lib/x86_64-linux-gnu/webkit2gtk-4.1";
  const folder = join(dir, parent);
  const web = "WebKitWebProcess", net = "WebKitNetworkProcess", gpu = "WebKitGPUProcess";
  const injected = "injected-bundle/libwebkit2gtkinjectedbundle.so";
  mkdirSync(join(folder, "injected-bundle"), {recursive:true});
  const elf = Buffer.alloc(64);
  elf.set([127,69,76,70,2,1,1]);
  elf.writeUInt16LE(62,18);
  const link = join(folder,"..","libwebkit2gtk-4.1.so.0");
  writeFileSync(link, elf);
  for (const file of [web, injected]) writeFileSync(join(folder, file), elf, {mode:0o755});
  assert.throws(() => withWebKitHelpers(args,env,"linux","x64",join(dir,"host")), /WebKitNetworkProcess/);
  for (const file of [net,gpu]) writeFileSync(join(folder,file), elf, {mode:0o755});
  const result = withWebKitHelpers(args,env,"linux","x64",join(dir,"host"));
  assert.deepEqual(result.slice(0,4), args.slice(0,4));
  assert.equal(result[4],"--config");
  assert.deepEqual(result.slice(6),["--","--locked"]);
  const files = JSON.parse(result[5]).bundle.linux.appimage.files;
  assert.deepEqual(Object.keys(files).sort(), [web,net,injected,gpu].map(f => parent+"/"+f).sort());
  for (const [key, path] of Object.entries(files)) assert.equal(path,join(dir,key));
  for (const other of [["dev"], ["build","--no-bundle"], ["bundle","-b","deb,rpm"], ["build","-t","aarch64-apple-darwin"]]) {
    assert.deepEqual(withWebKitHelpers(other,env,"linux","x64",join(dir,"host")),other);
  }
  assert.deepEqual(withWebKitHelpers(args,env,"darwin","x64",join(dir,"host")),args);
  const wrong = Buffer.from(elf);
  wrong.writeUInt16LE(183,18);
  writeFileSync(join(folder,net),wrong);
  assert.throws(() => withWebKitHelpers(args,env,"linux","x64",join(dir,"host")),/ELF/);
});
