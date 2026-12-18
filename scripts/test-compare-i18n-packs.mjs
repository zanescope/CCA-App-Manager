// SPDX-License-Identifier: AGPL-3.0-only
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const compare = fileURLToPath(new URL("./compare-i18n-packs.mjs", import.meta.url));

function fixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "cca-compare-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const a = path.join(root, "before");
  const b = path.join(root, "after");
  for (const dir of [a, b]) {
    fs.mkdirSync(dir);
    const files = [];
    for (const app of ["codex", "claude", "antigravity"]) {
      for (const locale of ["zh-CN", "zh-TW", "zh-HK"]) {
        const filename = `${app}.${locale}.json`;
        const id = { app, locale, packVersion: "0.4.4" };
        const bytes = JSON.stringify({
          ...id,
          entries: [{ key: "a", target: "中文" }],
          jsonCatalog: { "a/b": "甲", b: "乙" },
          dynamicPatterns: [{ key: "test", replacement: "$1" }],
          pluginMetadata: { plugin: { prompts: ["提示"] } },
          contentSkipSelectors: ["pre", "code"],
          preloadAnchors: [{ preloadEntryPath: "main.js" }],
        });
        fs.writeFileSync(path.join(dir, filename), bytes);
        files.push({ ...id, filename, sha256: createHash("sha256").update(bytes).digest("hex") });
      }
    }
    const publishedAt = dir === a ? "2026-12-17T00:00:00Z" : "2026-12-18T00:00:00Z";
    fs.writeFileSync(path.join(dir, "manifest.json"), JSON.stringify({ schemaVersion: 1, publishedAt, files }));
  }
  return { b, run(status) {
    const out = path.join(root, "report.json");
    const result = spawnSync(process.execPath, [compare, a, b, "--out", out], { encoding: "utf8" });
    assert.equal(result.status, status, result.stderr);
    assert.equal(result.stdout, fs.readFileSync(out, "utf8"));
    return JSON.parse(result.stdout);
  } };
}

test("timestamp-only changes pass, but pack bytes must match the original and manifest", t => {
  const { b, run } = fixture(t);
  const baseline = run(0);
  assert.equal(baseline.ok, true);
  assert.equal(baseline.totals.jsonCatalog, 18);
  fs.appendFileSync(path.join(b, "codex.zh-TW.json"), "\n");
  const changed = run(1).files.find(file => !file.ok);
  assert.equal(changed.changes.count, 0);
  assert.equal(changed.afterVerified, false);
});

test("the comparison covers sequence, message IDs, dynamic rules, plugins and protected fields", t => {
  const { b, run } = fixture(t);
  const file = path.join(b, "claude.zh-HK.json");
  const pack = JSON.parse(fs.readFileSync(file, "utf8"));
  pack.entries[0].target = "改";
  pack.jsonCatalog = { b: "乙", "a/b": "改" };
  pack.dynamicPatterns[0].replacement = "$2";
  pack.pluginMetadata.plugin.prompts.push("新");
  pack.contentSkipSelectors.reverse();
  delete pack.preloadAnchors[0].preloadEntryPath;
  fs.writeFileSync(file, JSON.stringify(pack));
  const changed = run(1).files.find(item => item.filename === "claude.zh-HK.json");
  assert.equal(changed.changes.count, 8);
  assert.deepEqual(changed.changes.examples[1], { path: ["jsonCatalog"], kind: "order" });
  assert.deepEqual(changed.changes.examples[2], { path: ["jsonCatalog", "a/b"], kind: "value" });
});

test("manifest order and the complete set of nine files are required", t => {
  const { b, run } = fixture(t);
  const file = path.join(b, "manifest.json");
  const manifest = JSON.parse(fs.readFileSync(file, "utf8"));
  manifest.files.reverse();
  fs.writeFileSync(file, JSON.stringify(manifest));
  assert.ok(run(1).manifest.count > 0);
  fs.unlinkSync(path.join(b, "antigravity.zh-CN.json"));
  assert.match(run(1).error, /nine/);
});
