#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-only
// Compare two published snapshots without importing either compiler.
// node scripts/compare-i18n-packs.mjs BEFORE AFTER [--out report.json]

import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";

const apps = ["antigravity", "claude", "codex"];
const locales = ["zh-CN", "zh-TW", "zh-HK"];
const filenames = apps.flatMap(app => locales.map(locale => `${app}.${locale}.json`));
const sections = ["entries", "jsonCatalog", "dynamicPatterns", "pluginMetadata", "contentSkipSelectors", "preloadAnchors"];
const hash = bytes => createHash("sha256").update(bytes).digest("hex");

// Preserve order even for JSON objects. Report a bounded set of paths while
// still checking every slot and every nested field in both directions.
function differences(before, after) {
  const result = { count: 0, examples: [] };
  function record(path, kind) {
    result.count++;
    if (result.examples.length < 10) result.examples.push({ path, kind });
  }
  function visit(left, right, path) {
    if (left === right) return;
    if (!left || !right || typeof left !== "object" || typeof right !== "object" ||
        Array.isArray(left) !== Array.isArray(right)) {
      record(path, "value");
      return;
    }
    const keys = Object.keys(left);
    const other = Object.keys(right);
    if (keys.length === other.length && keys.some((k, i) => k !== other[i]) &&
        keys.every(k => Object.hasOwn(right, k))) record(path, "order");
    for (const k of keys) {
      const child = [...path, k];
      if (!Object.hasOwn(right, k)) record(child, "removed");
      else visit(left[k], right[k], child);
    }
    for (const k of other) if (!Object.hasOwn(left, k)) record([...path, k], "added");
  }
  visit(before, after, []);
  return result;
}

function snapshot(dir) {
  const manifest = JSON.parse(fs.readFileSync(path.join(dir, "manifest.json"), "utf8"));
  if (manifest.schemaVersion !== 1 || !Array.isArray(manifest.files) ||
      manifest.files.length !== filenames.length || typeof manifest.publishedAt !== "string") {
    throw new Error(`Expected a version 1 manifest with nine packs in ${dir}`);
  }
  delete manifest.publishedAt;
  const files = new Map(manifest.files.map(item => [item.filename, item]));
  const names = fs.readdirSync(dir).filter(f => f.endsWith(".json") && f !== "manifest.json");
  if (names.length !== filenames.length || filenames.some(f => !names.includes(f) || !files.has(f))) {
    throw new Error(`Expected exactly the nine client and locale pairs in ${dir}`);
  }
  return { manifest, load(filename) {
    const item = files.get(filename);
    const bytes = fs.readFileSync(path.join(dir, filename));
    const pack = JSON.parse(bytes.toString("utf8"));
    const sha256 = hash(bytes);
    const valid = item.sha256 === sha256 && item.app === pack.app && item.locale === pack.locale &&
      item.packVersion === pack.packVersion && filename === `${pack.app}.${pack.locale}.json`;
    return { sha256, valid, pack };
  } };
}

function compare(before, after) {
  const manifest = differences(before.manifest, after.manifest);
  const totals = Object.fromEntries(sections.map(name => [name, 0]));
  const files = filenames.map(filename => {
    const a = before.load(filename);
    const b = after.load(filename);
    const changes = differences(a.pack, b.pack);
    const counts = {};
    for (const name of sections) {
      counts[name] = Object.keys(a.pack[name] ?? {}).length;
      totals[name] += counts[name];
    }
    return {
      filename, counts, changes,
      beforeSha256: a.sha256, afterSha256: b.sha256,
      beforeVerified: a.valid, afterVerified: b.valid,
      ok: a.valid && b.valid && a.sha256 === b.sha256 && changes.count === 0,
    };
  });
  const ok = manifest.count === 0 && files.every(file => file.ok);
  return { ok, manifest, totals, files };
}

const [before, after, flag, out, ...extra] = process.argv.slice(2);
let report;
try {
  if (!before || !after || (flag !== undefined && (flag !== "--out" || !out)) || extra.length) {
    throw new Error("Usage: node scripts/compare-i18n-packs.mjs BEFORE AFTER [--out report.json]");
  }
  report = compare(snapshot(before), snapshot(after));
} catch (error) {
  report = { ok: false, error: error.message };
}
const json = JSON.stringify(report, null, 2) + "\n";
if (out && flag === "--out") {
  fs.mkdirSync(path.dirname(out), { recursive: true });
  fs.writeFileSync(out, json);
}
process.stdout.write(json);
if (!report.ok) process.exitCode = 1;
