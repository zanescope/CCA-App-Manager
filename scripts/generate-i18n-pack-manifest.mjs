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

const packsDir = path.resolve(process.argv[2] || "crates/foundation/i18n-pack/packs");
const outManifest = process.argv[3] ? path.resolve(process.argv[3]) : null;

const filenames = fs
  .readdirSync(packsDir)
  .filter((name) => name.endsWith(".json") && name !== "manifest.json")
  .sort();

if (filenames.length === 0) {
  console.error(`No localization pack JSON files found in ${packsDir}`);
  process.exit(1);
}

const files = filenames.map((filename) => {
  const fullPath = path.join(packsDir, filename);
  const raw = fs.readFileSync(fullPath);
  const parsed = JSON.parse(raw.toString("utf8"));
  if (!parsed || typeof parsed !== "object") {
    throw new Error(`Invalid pack JSON in ${filename}`);
  }
  const sha256 = crypto.createHash("sha256").update(raw).digest("hex");
  return {
    app: parsed.app,
    locale: parsed.locale,
    filename,
    packVersion: parsed.packVersion,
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
