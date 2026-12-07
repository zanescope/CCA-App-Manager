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
//       "platform": "windows-x64",      // windows-x64 | macos-arm64 | macos-x64 | linux-x64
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

const ALLOWED_KINDS = new Set(["desktop", "cli"]);
const ALLOWED_INSTALLER_KINDS = new Set(["portable-zip", "native-installer", "cli-binary"]);
const ALLOWED_PLATFORMS = new Set(["windows-x64", "macos-arm64", "macos-x64", "linux-x64"]);
const SHA256_RE = /^[0-9a-fA-F]{64}$/;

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
const apps = config.apps.map((raw, index) => {
  if (!raw || typeof raw !== "object") {
    throw new Error(`Invalid app entry at index ${index}`);
  }
  const id = String(raw.id || "").trim();
  const version = String(raw.version || "").trim();
  const kind = String(raw.kind || "").trim();
  const platform = String(raw.platform || "").trim();
  const installerKind = String(raw.installerKind || "").trim();
  if (!id || !version) {
    throw new Error(`Entry ${index} is missing id or version.`);
  }
  if (!ALLOWED_KINDS.has(kind)) {
    throw new Error(`Entry ${id} has invalid kind '${kind}'.`);
  }
  if (!ALLOWED_PLATFORMS.has(platform)) {
    throw new Error(`Entry ${id} has unsupported platform '${platform}'.`);
  }
  if (!ALLOWED_INSTALLER_KINDS.has(installerKind)) {
    throw new Error(`Entry ${id} has invalid installerKind '${installerKind}'.`);
  }
  const slotKey = `${id}:${version}:${platform}`;
  if (seenSlots.has(slotKey)) {
    throw new Error(`Duplicate (id, version, platform) entry: ${slotKey}`);
  }
  seenSlots.add(slotKey);

  let sizeBytes = raw.sizeBytes;
  let sha256 = raw.sha256;
  if (raw.localFile) {
    const filePath = path.resolve(configDir, String(raw.localFile));
    const stat = fs.lstatSync(filePath);
    if (stat.isSymbolicLink() || !stat.isFile()) {
      throw new Error(`Refusing symlink or non-file localFile for ${id}: ${filePath}`);
    }
    const bytes = fs.readFileSync(filePath);
    sizeBytes = bytes.length;
    sha256 = crypto.createHash("sha256").update(bytes).digest("hex");
  }
  if (!Number.isSafeInteger(sizeBytes) || sizeBytes <= 0) {
    throw new Error(`Entry ${id} must have positive integer sizeBytes (or localFile).`);
  }
  if (typeof sha256 !== "string" || !SHA256_RE.test(sha256)) {
    throw new Error(`Entry ${id} must have a 64-hex sha256 (or localFile).`);
  }
  if (!Array.isArray(raw.sources) || raw.sources.length === 0) {
    throw new Error(`Entry ${id} must include at least one HTTPS source.`);
  }
  const sources = raw.sources.map((src, sIdx) => {
    const urlStr = String(src?.url || "").trim();
    const parsed = new URL(urlStr);
    if (parsed.protocol !== "https:") {
      throw new Error(`Entry ${id} source[${sIdx}] must use https://: ${urlStr}`);
    }
    const clean = {
      kind: String(src.kind || "official").trim() || "official",
      priority: Number.isInteger(src.priority) ? src.priority : sIdx + 1,
      url: urlStr,
    };
    if (src.regionHint) {
      clean.regionHint = String(src.regionHint).trim();
    }
    return clean;
  });

  const entry = {
    id,
    kind,
    platform,
    version,
    installerKind,
    sizeBytes,
    sha256: sha256.toLowerCase(),
    sources,
  };
  if (raw.releaseNotesUrl) entry.releaseNotesUrl = String(raw.releaseNotesUrl).trim();
  if (raw.systemProductId) entry.systemProductId = String(raw.systemProductId).trim();
  if (raw.binaryName) entry.binaryName = String(raw.binaryName).trim();
  return entry;
});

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
