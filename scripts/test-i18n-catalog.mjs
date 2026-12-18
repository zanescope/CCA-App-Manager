// SPDX-License-Identifier: AGPL-3.0-only
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { apps, locales, catalogDir, compileCatalog } from "./i18n-catalog.mjs";

const script = name => fileURLToPath(new URL("./" + name + ".mjs", import.meta.url));
const json = file => JSON.parse(fs.readFileSync(file, "utf8"));
function scratch(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-catalog-"));
  t.after(() => fs.rmSync(dir, {recursive:true, force:true}));
  return dir;
}
function fixture(t) {
  const dir = scratch(t);
  fs.mkdirSync(path.join(dir, "codex"));
  const index = json(path.join(catalogDir, "index.json"));
  index.clients.codex.sections.push("dynamicPatterns");
  const writeIndex = () => fs.writeFileSync(path.join(dir, "index.json"), JSON.stringify(index));
  writeIndex();
  const translations = value => Object.fromEntries(locales.map(locale => [locale, value]));
  const rows = {
    entries: {key: "test", scope: "ui", source: "Sign in", ...translations("登入")},
    dynamicPatterns: {key: "remaining", scope: "ui", pattern: "^(\\d+) left$", ...translations("剩餘 $1")},
    pluginMetadata: {id: "browser", ...translations({displayName:"瀏覽器", defaultPrompt:["開啟"]})},
    jsonCatalog: {id: "label", ...translations("<link>帳戶 {name}</link>")},
  };
  function save(section, row) {
    fs.writeFileSync(path.join(dir, "codex", section + ".jsonl"),
      (typeof row === "string" ? row : JSON.stringify(row)) + "\n");
  }
  for (const [key, row] of Object.entries(rows)) save(key, row);
  return {rows, save, index, writeIndex, compile: () => compileCatalog(dir, ["codex"]).packs};
}

test("one catalog version governs all outputs and cannot be overridden per client", t => {
  const {index, writeIndex, compile} = fixture(t);
  index.packVersion = "1.2.3";
  writeIndex();
  assert.deepEqual(compile().map(pack => pack.packVersion), locales.map(() => index.packVersion));
  index.clients.codex.packVersion = "1.0.0";
  writeIndex();
  assert.throws(compile, /unknown field packVersion/);
  delete index.clients.codex.packVersion;
  delete index.packVersion;
  writeIndex();
  assert.throws(compile, /missing packVersion/);
});

test("each region can change independently, even when translations used to coincide", t => {
  const {rows, save, compile} = fixture(t);
  const original = compile();
  for (const [index, locale] of locales.entries()) {
    const target = ["登录", "登入帳戶", "登入賬戶"][index];
    save("entries", {...rows.entries, [locale]:target});
    const changed = compile();
    assert.equal(changed[index].entries[0].target, target);
    changed[index].entries[0].target = original[index].entries[0].target;
    assert.deepEqual(changed, original);
  }
});

test("reject missing regions, duplicate records, unsafe edits and broken placeholders", t => {
  const {rows, save, compile} = fixture(t);
  const line = JSON.stringify(rows.entries);
  for (const [section, bad, reason] of [
    ["entries", {...rows.entries, "zh-HK":undefined}, /missing zh-HK/],
    ["entries", {...rows.entries, "zh-TW":" "}, /invalid text/],
    ["entries", line + "\n" + line, /duplicate record/],
    ["entries", line.slice(0, -1) + ',"zh-\\u0048K":"登入"}', /Duplicate catalog key/],
    ["entries", {...rows.entries, "zh-HK":"資料資料夾"}, /repeated Chinese/],
    ["entries", {...rows.entries, "zh-HK":"CCA_I18N_END"}, /invalid text/],
    ["entries", {...rows.entries, target:"unexpected"}, /unknown field/],
    ["entries", {...rows.entries, source:"Sign in as {name}"}, /source placeholder/],
    ["jsonCatalog", {...rows.jsonCatalog, source:"<url>Account {name}</url>"}, /tag mismatch/],
    ["dynamicPatterns", {...rows.dynamicPatterns, pattern:"^(\\d+) of (\\d+) left$"}, /invalid capture/],
    ["dynamicPatterns", {...rows.dynamicPatterns, "zh-HK":"餘下 $2"}, /incompatible/],
    ["dynamicPatterns", {...rows.dynamicPatterns, pattern:"("}, /regular expression/],
    ["jsonCatalog", {...rows.jsonCatalog, "zh-CN":"<link>账户 {user}</link>"}, /incompatible/],
    ["jsonCatalog", {...rows.jsonCatalog, "zh-HK":"帳戶 {name}"}, /incompatible/],
    ["pluginMetadata", {...rows.pluginMetadata, "zh-TW":{displayName:"瀏覽器", defaultPrompt:[]}}, /prompt count/],
  ]) {
    save(section, bad);
    assert.throws(compile, reason);
    save(section, rows[section]);
  }
});

test("compiling one client produces only its three exact offline files and a matching manifest", t => {
  for (const app of apps) {
    const out = scratch(t);
    const result = spawnSync(process.execPath, [script("compile-i18n-packs"), "--out", out, "--app", app], {encoding:"utf8"});
    assert.equal(result.status, 0, result.stderr);
    const builtin = path.join(catalogDir, "../packs");
    const manifest = json(path.join(builtin, "manifest.json"));
    assert.deepEqual(json(path.join(out, "manifest.json")), {...manifest, files:manifest.files.filter(f => f.app === app)});
    assert.equal(fs.readdirSync(out).length, 4);
    for (const locale of locales) {
      const name = app + "." + locale + ".json";
      assert.deepEqual(fs.readFileSync(path.join(out, name)), fs.readFileSync(path.join(builtin, name)));
    }
  }
});

test("remote publication still supports new upstream phrases, HK edits and version pins", t => {
  const dir = scratch(t);
  const catalog = path.join(dir, "extra.json");
  const hk = path.join(dir,"edits.json");
  const out = path.join(dir,"packs");
  fs.mkdirSync(path.join(dir,"dicts_tw"));
  fs.writeFileSync(catalog, JSON.stringify({addedLabel:"使用軟體", IPkeafbTLM:"舊譯"}));
  fs.writeFileSync(hk, JSON.stringify({claude:{jsonCatalog:{IPkeafbTLM:"自訂電郵"}}}));
  fs.writeFileSync(path.join(dir,"dicts_tw","common.json"), JSON.stringify({"Extra software item":"軟體"}));
  const run = spawnSync(process.execPath, [script("build-remote-i18n-packs"), "--out", out, "--version", "9.9.9",
    "--claude-frontend-tw", catalog, "--hk-overrides", hk, "--ag-qqx-dir", dir], {encoding:"utf8"});
  assert.equal(run.status, 0, run.stderr);
  const files = json(path.join(out, "manifest.json")).files;
  assert.equal(files.length, 9);
  assert.ok(files.every(f => f.packVersion === "9.9.9"));
  const get = (app, locale) => json(path.join(out, app + "." + locale + ".json"));
  assert.equal(get("claude", "zh-CN").jsonCatalog.addedLabel, undefined);
  assert.equal(get("claude", "zh-TW").jsonCatalog.addedLabel, "使用軟體");
  assert.equal(get("claude", "zh-HK").jsonCatalog.addedLabel, "使用軟件");
  assert.equal(get("claude", "zh-TW").jsonCatalog.IPkeafbTLM, "新增電子郵件");
  assert.equal(get("claude", "zh-HK").jsonCatalog.IPkeafbTLM, "自訂電郵");
  for (const [locale, text] of [["zh-TW","軟體"], ["zh-HK","軟件"]]) {
    const last = get("antigravity", locale).entries.at(-1);
    assert.equal(last.source, "Extra software item");
    assert.equal(last.target, text);
  }
});
