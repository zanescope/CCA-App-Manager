#!/usr/bin/env node
// Generate a canonical CatalogManifest (schemaVersion = 1) for Codex, Claude, and Antigravity
// installers and print its pinned 64-hex SHA-256 digest.
//
// Usage:
//   node scripts/generate-catalog-manifest.mjs <configJsonPath> [outManifestPath]
//
// Input config JSON shape:
// {
//   "allowedRedirectHosts": ["objects.githubusercontent.com", "release-assets.githubusercontent.com"],
//   "apps": [
//     {
//       "id": "codex-desktop",          // codex-desktop | claude-desktop | antigravity-desktop | codex-cli | claude-code
//       "kind": "desktop",              // desktop | cli
//       "platform": "windows-x64",      // windows-x64 | windows-arm64 | macos-arm64 | macos-x64 | linux-x64 | linux-arm64
//       "version": "1.2.0",
//       "installerKind": "portable-zip",// portable-zip | native-installer | cli-binary
//       "localFile": "./downloads/Codex-1.2.0-win-x64.zip", // optional: auto-computes sizeBytes & sha256
//       "sizeBytes": 125829120,         // required if localFile is omitted
//       "sha256": "...",                // required if localFile is omitted
//       "sources": [
//         { "kind": "official", "regionHint": "global", "priority": 1, "url": "https://..." },
//         { "kind": "mirror",   "regionHint": "cn",     "priority": 2, "url": "https://..." }
//       ]
//     }
//   ]
// }
//
// SPDX-License-Identifier: AGPL-3.0-only

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";

import { catalogEntry, catalogSource } from "../mirror-kit/scripts/lib/catalog.mjs";
import { measureArtifact } from "../mirror-kit/scripts/lib/artifact.mjs";

const configPathArg = process.argv[2];
const outManifestArg = process.argv[3];

if (!configPathArg) {
  console.error("Usage: node scripts/generate-catalog-manifest.mjs <configJsonPath> [outManifestPath]");
  process.exit(1);
}

const configPath = path.resolve(configPathArg);
const configDir = path.dirname(configPath);
const outManifest = outManifestArg ? path.resolve(outManifestArg) : null;
const config = JSON.parse(fs.readFileSync(configPath, "utf8"));

if (!config || typeof config !== "object" || !Array.isArray(config.apps) || config.apps.length === 0) {
  throw new Error("Config must contain a non-empty apps array.");
}

const seenSlots = new Set();
const apps = [];
for (const [index, raw] of config.apps.entries()) {
  if (!raw || typeof raw !== "object") throw new Error(`Invalid app entry at index ${index}`);
  if (!Array.isArray(raw.sources) || !raw.sources.length) {
    throw new Error(`Entry ${index} must include at least one HTTPS source.`);
  }
  const input = raw.localFile
    ? { ...raw, ...await measureArtifact(path.resolve(configDir, String(raw.localFile))) }
    : raw;
  const entry = catalogEntry(input, seenSlots);
  entry.sources = raw.sources.map((src, i) => catalogSource(src, i, "official", entry.id));
  apps.push(entry);
}

const manifest = {
  schemaVersion: 1,
  publishedAt: new Date().toISOString().replace(/\.\d{3}Z$/, "Z"),
  apps,
};
if (Array.isArray(config.allowedRedirectHosts) && config.allowedRedirectHosts.length > 0) {
  manifest.allowedRedirectHosts = config.allowedRedirectHosts.map((h) => String(h).trim()).filter(Boolean);
}

const serialized = `${JSON.stringify(manifest, null, 2)}\n`;
const manifestSha256 = crypto.createHash("sha256").update(serialized, "utf8").digest("hex");

if (outManifest) {
  fs.mkdirSync(path.dirname(outManifest), { recursive: true });
  fs.writeFileSync(outManifest, serialized, "utf8");
}

console.log(
  JSON.stringify(
    {
      configPath,
      outManifest,
      appCount: apps.length,
      manifestSha256,
    },
    null,
    2,
  ),
);
