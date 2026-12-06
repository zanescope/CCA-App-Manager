#!/usr/bin/env node
// Generate a canonical PackManifest (schemaVersion = 1) and print its pinned SHA-256 digest
// for publishing remote i18n localization pack hot-updates.
//
// Usage:
//   node scripts/generate-i18n-pack-manifest.mjs [packsDir] [outManifestPath]
//
// SPDX-License-Identifier: AGPL-3.0-only

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";

const ALLOWED_APPS = new Set(["codex", "claude", "antigravity"]);
const ALLOWED_LOCALES = new Set(["zh-CN", "zh-TW"]);
const SAFE_FILENAME_RE = /^[A-Za-z0-9._-]+\.json$/;

const packsDir = path.resolve(process.argv[2] || "crates/foundation/i18n-pack/packs");
const outManifest = process.argv[3] ? path.resolve(process.argv[3]) : null;

const filenames = fs
  .readdirSync(packsDir)
  .filter((name) => {
    const lower = name.toLowerCase();
    if (!lower.endsWith(".json") || lower === "manifest.json") return false;
    if (outManifest && path.resolve(packsDir, name).toLowerCase() === outManifest.toLowerCase()) {
      return false;
    }
    return true;
  })
  .sort();

if (filenames.length === 0) {
  console.error(`No localization pack JSON files found in ${packsDir}`);
  process.exit(1);
}

const seenSlots = new Set();
const seenLowerNames = new Set();
const files = filenames.map((filename) => {
  if (!SAFE_FILENAME_RE.test(filename) || filename.includes("..")) {
    throw new Error(`Unsafe pack filename: ${filename}`);
  }
  const lower = filename.toLowerCase();
  if (seenLowerNames.has(lower)) {
    throw new Error(`Duplicate pack filename (case-insensitive): ${filename}`);
  }
  seenLowerNames.add(lower);

  const fullPath = path.join(packsDir, filename);
  const stat = fs.lstatSync(fullPath);
  if (stat.isSymbolicLink() || !stat.isFile()) {
    throw new Error(`Refusing symlink or non-regular file in packs directory: ${filename}`);
  }
  const raw = fs.readFileSync(fullPath);
  const parsed = JSON.parse(raw.toString("utf8"));
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error(`Invalid pack JSON in ${filename}`);
  }
  if (!ALLOWED_APPS.has(parsed.app)) {
    throw new Error(`Invalid app '${parsed.app}' in ${filename}`);
  }
  if (!ALLOWED_LOCALES.has(parsed.locale)) {
    throw new Error(`Invalid locale '${parsed.locale}' in ${filename}`);
  }
  if (typeof parsed.packVersion !== "string" || !parsed.packVersion.trim()) {
    throw new Error(`Missing or invalid packVersion in ${filename}`);
  }
  const slotKey = `${parsed.app}:${parsed.locale}`;
  if (seenSlots.has(slotKey)) {
    throw new Error(`Duplicate (app, locale) slot '${slotKey}' in ${filename}`);
  }
  seenSlots.add(slotKey);

  const sha256 = crypto.createHash("sha256").update(raw).digest("hex");
  return {
    app: parsed.app,
    locale: parsed.locale,
    filename,
    packVersion: parsed.packVersion.trim(),
    sha256,
  };
});

const manifest = {
  schemaVersion: 1,
  publishedAt: new Date().toISOString().replace(/\.\d{3}Z$/, "Z"),
  files,
};

const serialized = `${JSON.stringify(manifest, null, 2)}\n`;
const manifestSha256 = crypto.createHash("sha256").update(serialized, "utf8").digest("hex");

if (outManifest) {
  fs.mkdirSync(path.dirname(outManifest), { recursive: true });
  fs.writeFileSync(outManifest, serialized, "utf8");
}

console.log(
  JSON.stringify(
    {
      packsDir,
      outManifest,
      fileCount: files.length,
      manifestSha256,
      files: files.map((f) => ({
        app: f.app,
        locale: f.locale,
        filename: f.filename,
        packVersion: f.packVersion,
        sha256: f.sha256,
      })),
    },
    null,
    2,
  ),
);
