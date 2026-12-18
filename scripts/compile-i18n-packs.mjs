#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-only
// node scripts/compile-i18n-packs.mjs [--check] [--app codex] [--out directory]
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { apps, catalogDir, compileCatalog } from "./i18n-catalog.mjs";

// Keep existing offline bytes stable: compact one rule per line, indent metadata.
function serialize(pack) {
  const parts = Object.entries(pack).map(([key, value]) => {
    const formatted = ["entries", "dynamicPatterns"].includes(key)
      ? "[\n" + value.map(item => "    " + JSON.stringify(item)).join(",\n") + "\n  ]"
      : JSON.stringify(value, null, 2).replaceAll("\n", "\n  ");
    return "  " + JSON.stringify(key) + ": " + formatted;
  });
  return "{\n" + parts.join(",\n") + "\n}\n";
}

let check = false, app, out;
for (let i = 2; i < process.argv.length; i++) {
  const flag = process.argv[i], arg = process.argv[i + 1];
  if (flag === "--check") check = true;
  else if (flag === "--app" && apps.includes(arg)) app = process.argv[++i];
  else if (flag === "--out" && arg && !arg.startsWith("--")) out = path.resolve(process.argv[++i]);
  else throw new Error("Unknown or invalid argument " + flag);
}

const builtin = path.resolve(catalogDir, "../packs");
out ??= app ? path.resolve("target/i18n-packs", app) : builtin;
if (app && path.relative(builtin, out) === "") {
  throw new Error("Use a separate --out directory for a single client to keep the full manifest intact.");
}

const { packs, publishedAt } = compileCatalog(catalogDir, app ? [app] : apps);
const outputs = new Map();
const files = packs.map(pack => {
  const { app, locale, packVersion } = pack;
  const filename = app + "." + locale + ".json";
  const body = serialize(pack);
  outputs.set(filename, body);
  return { app, locale, filename, packVersion, sha256: createHash("sha256").update(body).digest("hex") };
}).sort((a, b) => a.filename < b.filename ? -1 : 1);

outputs.set("manifest.json", JSON.stringify({ schemaVersion: 1, publishedAt, files }, null, 2) + "\n");
if (!check) fs.mkdirSync(out, {recursive: true});
const stale = fs.readdirSync(out).filter(file => file.endsWith(".json") && !outputs.has(file));
if (stale.length) throw new Error("Unexpected files in pack directory: " + stale.join(", "));
for (const [filename, body] of outputs) {
  const target = path.join(out, filename);
  if (fs.existsSync(target) && fs.readFileSync(target, "utf8") === body) continue;
  if (check) stale.push(filename);
  else fs.writeFileSync(target, body);
}
if (stale.length) throw new Error("Run npm run i18n:build to refresh: " + stale.join(", "));
console.log((check ? "Verified " : "Compiled ") + files.length + " packs and manifest in " + out);
