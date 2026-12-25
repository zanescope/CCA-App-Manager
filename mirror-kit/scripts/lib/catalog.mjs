// Canonical CatalogManifest (schemaVersion = 1) builder and validator for CCA-App-Manager.
// Produces catalog.json, SHA256SUMS.txt, and catalog.sha256 strictly compatible with
// `crates/engines/installer/src/manifest.rs`.
//
// SPDX-License-Identifier: AGPL-3.0-only

import crypto from "node:crypto";

import { ALLOWED_APP_KINDS, ALLOWED_INSTALLER_KINDS, ALLOWED_PLATFORMS, SHA256_RE, catalogEntry, catalogSource, addReleaseHosts } from "./catalog-entry.mjs";
export { ALLOWED_APP_KINDS, ALLOWED_INSTALLER_KINDS, ALLOWED_PLATFORMS, SHA256_RE, catalogEntry, catalogSource };

export function normalizeBaseUrl(rawUrl) {
  const trimmed = String(rawUrl || "").trim();
  if (!trimmed) return null;
  const parsed = new URL(trimmed);
  if (parsed.protocol !== "https:") {
    throw new Error(`Mirror base URL must use https://: ${trimmed}`);
  }
  if (parsed.username || parsed.password || parsed.search || parsed.hash) {
    throw new Error(`Mirror base URL must not include credentials, query, or fragment: ${trimmed}`);
  }
  return parsed.toString().replace(/\/+$/, "");
}

export function sanitizeObjectKey(rawKey) {
  const cleaned = String(rawKey || "")
    .trim()
    .replace(/^\/+/, "");
  if (!cleaned || cleaned.includes("..") || cleaned.includes("\\") || !/^[A-Za-z0-9._/-]+$/.test(cleaned)) {
    throw new Error(`Unsafe mirror object key: ${rawKey}`);
  }
  if (cleaned.split("/").some((seg) => !seg || seg === "." || seg === "..")) {
    throw new Error(`Invalid path segment in mirror object key: ${rawKey}`);
  }
  return cleaned;
}

export function extractHost(rawUrl) {
  const parsed = new URL(rawUrl);
  return parsed.hostname.toLowerCase();
}

export function computeCnS3RedirectHost({ cnS3Endpoint, cnS3Bucket, cnS3AddressingStyle = "virtual-host" }) {
  if (!cnS3Endpoint || !cnS3Bucket) return null;
  const parsed = new URL(String(cnS3Endpoint).trim());
  if (parsed.protocol !== "https:") {
    throw new Error(`CN S3 endpoint must use https://: ${cnS3Endpoint}`);
  }
  const bucket = String(cnS3Bucket).trim();
  return cnS3AddressingStyle === "path" ? parsed.hostname.toLowerCase() : `${bucket}.${parsed.hostname.toLowerCase()}`;
}

/**
 * Build a validated CCA-App-Manager CatalogManifest (v1), canonical SHA256SUMS.txt,
 * and pinned catalog SHA-256 digest from synced mirror state entries.
 */
export function buildCatalogArtifacts({
  entries,
  history = {},
  workerBaseUrl = "",
  githubRepo = "",
  gitcodeRepo = "",
  includeOfficialFallback = false,
  cnS3Endpoint = "",
  cnS3Bucket = "",
  cnS3AddressingStyle = "virtual-host",
  extraAllowedRedirectHosts = [],
  publishedAt = new Date().toISOString().replace(/\.\d{3}Z$/, "Z"),
}) {
  if (!Array.isArray(entries) || entries.length === 0) {
    throw new Error("Cannot build catalog.json with zero artifact entries.");
  }
  const cleanWorkerBase = normalizeBaseUrl(workerBaseUrl);
  const cleanGithubRepo = String(githubRepo || "").trim().replace(/^\/+|\/+$/g, "");
  if (cleanGithubRepo && !/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(cleanGithubRepo)) {
    throw new Error(`Invalid GitHub repository slug (expected owner/repo): ${cleanGithubRepo}`);
  }
  const cleanGitcodeRepo = String(gitcodeRepo || "").trim().replace(/^\/+|\/+$/g, "");
  if (cleanGitcodeRepo && !/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(cleanGitcodeRepo)) {
    throw new Error(`Invalid GitCode repository slug (expected owner/repo): ${cleanGitcodeRepo}`);
  }

  const redirectHosts = new Set();
  for (const h of extraAllowedRedirectHosts) {
    const trimmed = String(h || "").trim().toLowerCase();
    if (trimmed) redirectHosts.add(trimmed);
  }
  const cnRedirectHost = computeCnS3RedirectHost({
    cnS3Endpoint,
    cnS3Bucket,
    cnS3AddressingStyle,
  });
  if (cnRedirectHost && cleanWorkerBase) {
    redirectHosts.add(cnRedirectHost);
  }

  const seenSlots = new Set();
  const seenDesktopPackages = new Set();
  const apps = [];
  const checksumRows = [];

  const records = entries.flatMap(current => {
    if (current.kind !== "desktop") return [current];
    const archives = history[`${current.id}:${current.platform}`] ?? [];
    const available = archives.filter(archive => {
      if (archive.id !== current.id || archive.platform !== current.platform || archive.kind !== current.kind) {
        throw new Error(`Unexpected history entry for ${current.id}:${current.platform}`);
      }
      return (cleanWorkerBase && archive.objectKey) || ((cleanGithubRepo || cleanGitcodeRepo) && archive.fileName);
    });
    // Never attach a rolling /latest or temporary upstream URL to a historical version.
    return [current, ...available.map(({ sources, upstreamUrl, ...archive }) => archive)];
  });
  for (const raw of records) {
    const appEntry = catalogEntry({ ...raw, sizeBytes: Number(raw.sizeBytes) }, seenSlots);
    const { id, version, platform, sha256, sources } = appEntry;
    if (appEntry.kind === "desktop") {
      // An older record may name this very MSIX by package version instead of release version.
      const key = `${id}:${platform}:${sha256}`;
      if (seenDesktopPackages.has(key)) continue;
      seenDesktopPackages.add(key);
    }
    const fileName = String(raw.fileName || "").trim();
    const objectKey = raw.objectKey ? sanitizeObjectKey(raw.objectKey) : null;
    const releaseTag = String(raw.releaseTag || `${id}-${version}`).trim();

    let nextPriority = 1;

    // Explicit custom sources provided directly on the entry take priority if caller specifies them
    if (Array.isArray(raw.sources) && raw.sources.length > 0) {
      for (const [index, src] of raw.sources.entries()) {
        sources.push(catalogSource(src, index, "mirror", id, redirectHosts));
      }
    } else {
      // Track 2: Self-hosted Cloudflare Worker geo-routed mirror (CN -> OSS/COS 302, global -> R2)
      if (cleanWorkerBase && objectKey) {
        sources.push({
          kind: "mirror",
          regionHint: "cn",
          priority: nextPriority++,
          url: `${cleanWorkerBase}/dl/${objectKey}`,
        });
      }
      // Optional China GitCode Release mirror (best for small/medium packages within GitCode's file-size limits)
      if (cleanGitcodeRepo && fileName) {
        sources.push({
          kind: "mirror",
          regionHint: "cn",
          priority: nextPriority++,
          url: `https://api.gitcode.com/api/v5/repos/${cleanGitcodeRepo}/releases/${encodeURIComponent(releaseTag)}/attach_files/${encodeURIComponent(fileName)}/download`,
        });
        addReleaseHosts(redirectHosts, "api.gitcode.com");
      }
      // Track 1: Public GitHub Mirror Releases (works direct globally AND with GitHub proxy prefixes)
      if (cleanGithubRepo && fileName) {
        sources.push({
          kind: "mirror",
          regionHint: "global",
          priority: nextPriority++,
          url: `https://github.com/${cleanGithubRepo}/releases/download/${encodeURIComponent(releaseTag)}/${encodeURIComponent(fileName)}`,
        });
        addReleaseHosts(redirectHosts, "github.com");
      }
      // Optional direct official upstream fallback URL
      if (includeOfficialFallback && raw.upstreamUrl) {
        const parsed = new URL(String(raw.upstreamUrl).trim());
        if (parsed.protocol === "https:") {
          sources.push({
            kind: "official",
            regionHint: "global",
            priority: nextPriority++,
            url: parsed.toString(),
          });
        }
      }
    }

    if (sources.length === 0) {
      throw new Error(
        `Entry ${id}:${version}:${platform} produced zero download sources (configure workerBaseUrl+objectKey, githubRepo+fileName, or explicit sources).`,
      );
    }

    apps.push(appEntry);

    checksumRows.push(`${sha256}  ${objectKey || fileName || `${id}-${version}-${platform}`}`);
  }

  // Keep the active release first, then the snapshots in reverse sync order. Codex package
  // and app versions use different build numbering, so a lexical version sort is incorrect.
  apps.sort((a, b) => a.id.localeCompare(b.id) || a.platform.localeCompare(b.platform));
  checksumRows.sort();

  const manifest = {
    schemaVersion: 1,
    publishedAt,
    ...(redirectHosts.size > 0 ? { allowedRedirectHosts: [...redirectHosts].sort() } : {}),
    apps,
  };

  const catalogJson = `${JSON.stringify(manifest, null, 2)}\n`;
  const catalogSha256 = crypto.createHash("sha256").update(catalogJson, "utf8").digest("hex");
  const sha256SumsText = `${checksumRows.join("\n")}\n`;

  return {
    manifest,
    catalogJson,
    catalogSha256,
    sha256SumsText,
  };
}
