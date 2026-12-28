// Canonical CatalogManifest (schemaVersion = 1) builder and validator for CCA-App-Manager.
// Produces catalog.json, SHA256SUMS.txt, and catalog.sha256 strictly compatible with
// `crates/engines/installer/src/manifest.rs`.
//
// SPDX-License-Identifier: AGPL-3.0-only

import crypto from "node:crypto";
import { archiveEntry, DESKTOP_LIMIT, slotOf, stableHistory } from "./desktop-history.mjs";
import { validateUpstreamUrl } from "./upstream-http.mjs";

import { ALLOWED_APP_KINDS, ALLOWED_INSTALLER_KINDS, ALLOWED_PLATFORMS, SHA256_RE, catalogEntry, catalogSource, addReleaseHosts } from "./catalog-entry.mjs";
export { ALLOWED_APP_KINDS, ALLOWED_INSTALLER_KINDS, ALLOWED_PLATFORMS, SHA256_RE, catalogEntry, catalogSource };

export function normalizeBaseUrl(rawUrl) {
  const trimmed = String(rawUrl || "").trim();
  if (!trimmed) return null;
  const parsed = validateUpstreamUrl(trimmed);
  if (parsed.search || trimmed.includes("#")) {
    throw new Error("Mirror base URL must not include query or fragment.");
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
  const parsed = validateUpstreamUrl(cnS3Endpoint);
  const bucket = String(cnS3Bucket).trim();
  if (!["path", "virtual-host"].includes(cnS3AddressingStyle) ||
      !/^[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]$/.test(bucket) || bucket.includes("..") ||
      parsed.search || parsed.port || parsed.hostname.includes(":")) {
    throw new Error("Invalid CN S3 redirect configuration.");
  }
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
    if (!trimmed) continue;
    if (!/^[a-z0-9.-]+$/.test(trimmed) || trimmed.includes("..") ||
        validateUpstreamUrl("https://" + trimmed).hostname !== trimmed) {
      throw new Error("Expected an exact public redirect host");
    }
    redirectHosts.add(trimmed);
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
  const apps = [];
  const checksumRows = [];
  const records = [];
  const slots = new Map();
  const desktopHistory = [];
  for (const item of entries) {
    if (item.kind !== "desktop") {
      records.push(item);
      continue;
    }
    const key = slotOf(item);
    if (!slots.has(key)) slots.set(key, []);
    slots.get(key).push(item);
  }
  for (const [key, active] of slots) {
    const { id, platform } = active[0];
    const available = (history[key] ?? []).filter(archive => {
      if (archive.id !== id || archive.platform !== platform || archive.kind !== "desktop") {
        throw new Error("Unexpected history entry for " + key);
      }
      return (cleanWorkerBase && archive.objectKey) || ((cleanGithubRepo || cleanGitcodeRepo) && archive.fileName);
    });
    const stable = stableHistory([...active, ...available.map(archiveEntry)]);
    if (!stable.length) throw new Error("No stable desktop release for " + key);
    if (stable.length < DESKTOP_LIMIT) {
      desktopHistory.push({
        id, platform, available: stable.length, limit: DESKTOP_LIMIT,
        note: "此平台当前可用的不同稳定版本不足五个，已列出全部可用版本。",
      });
    }
    records.push(...stable);
  }
  for (const raw of records) {
    const appEntry = catalogEntry({ ...raw, sizeBytes: Number(raw.sizeBytes) }, seenSlots);
    const { id, version, platform, sha256, sources } = appEntry;
    const fileName = String(raw.fileName || "").trim();
    const objectKey = raw.objectKey ? sanitizeObjectKey(raw.objectKey) : null;
    const releaseTag = String(raw.releaseTag || `${id}-${version}`).trim();

    let nextPriority = 1;

    // Explicit custom sources provided directly on the entry take priority if caller specifies them
    if (Array.isArray(raw.sources) && raw.sources.length > 0) {
      for (const [index, src] of raw.sources.entries()) {
        const source = catalogSource(src, index, "mirror", id, redirectHosts);
        validateUpstreamUrl(source.url);
        sources.push(source);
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
        const parsed = validateUpstreamUrl(raw.upstreamUrl, { allowTrustedDeliveryHttp: true });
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

  // The stable sort retains the per-slot release order above.
  apps.sort((a, b) => a.id.localeCompare(b.id) || a.platform.localeCompare(b.platform));
  checksumRows.sort();

  const manifest = {
    schemaVersion: 1,
    publishedAt,
    ...(desktopHistory.length ? { desktopHistory } : {}),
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
