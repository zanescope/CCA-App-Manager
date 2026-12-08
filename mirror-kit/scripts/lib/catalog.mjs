// Canonical CatalogManifest (schemaVersion = 1) builder and validator for CCA-App-Manager.
// Produces catalog.json, SHA256SUMS.txt, and catalog.sha256 strictly compatible with
// `crates/engines/installer/src/manifest.rs`.
//
// SPDX-License-Identifier: AGPL-3.0-only

import crypto from "node:crypto";

export const ALLOWED_APP_KINDS = new Set(["desktop", "cli"]);
export const ALLOWED_INSTALLER_KINDS = new Set(["portable-zip", "native-installer", "cli-binary"]);
export const ALLOWED_PLATFORMS = new Set(["windows-x64", "macos-arm64", "macos-x64", "linux-x64"]);
export const SHA256_RE = /^[0-9a-fA-F]{64}$/;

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
  const apps = [];
  const checksumRows = [];

  for (const raw of entries) {
    const id = String(raw.id || "").trim();
    const version = String(raw.version || "").trim();
    const kind = String(raw.kind || "").trim();
    const platform = String(raw.platform || "").trim();
    const installerKind = String(raw.installerKind || "").trim();
    const sizeBytes = Number(raw.sizeBytes);
    const sha256 = String(raw.sha256 || "").trim().toLowerCase();
    const fileName = String(raw.fileName || "").trim();
    const objectKey = raw.objectKey ? sanitizeObjectKey(raw.objectKey) : null;
    const releaseTag = String(raw.releaseTag || `${id}-${version}`).trim();

    if (!id || !version) throw new Error("Artifact entry missing id or version.");
    if (!ALLOWED_APP_KINDS.has(kind)) throw new Error(`Invalid app kind for ${id}: ${kind}`);
    if (!ALLOWED_PLATFORMS.has(platform)) throw new Error(`Unsupported platform for ${id}: ${platform}`);
    if (!ALLOWED_INSTALLER_KINDS.has(installerKind)) {
      throw new Error(`Invalid installerKind for ${id}: ${installerKind}`);
    }
    if (!Number.isSafeInteger(sizeBytes) || sizeBytes <= 0) {
      throw new Error(`Invalid sizeBytes for ${id}: ${raw.sizeBytes}`);
    }
    if (!SHA256_RE.test(sha256)) {
      throw new Error(`Invalid 64-hex sha256 for ${id}: ${raw.sha256}`);
    }
    const slotKey = `${id}:${version}:${platform}`;
    if (seenSlots.has(slotKey)) {
      throw new Error(`Duplicate catalog slot: ${slotKey}`);
    }
    seenSlots.add(slotKey);

    const sources = [];
    let nextPriority = 1;

    // Explicit custom sources provided directly on the entry take priority if caller specifies them
    if (Array.isArray(raw.sources) && raw.sources.length > 0) {
      for (const src of raw.sources) {
        const parsed = new URL(String(src.url || "").trim());
        if (parsed.protocol !== "https:") {
          throw new Error(`Source URL for ${id} must use https://: ${src.url}`);
        }
        const entrySrc = {
          kind: String(src.kind || "mirror").trim() || "mirror",
          priority: Number.isInteger(src.priority) ? src.priority : nextPriority++,
          url: parsed.toString(),
        };
        if (src.regionHint) entrySrc.regionHint = String(src.regionHint).trim();
        sources.push(entrySrc);
        const hostLower = parsed.hostname.toLowerCase();
        if (hostLower === "github.com") {
          redirectHosts.add("objects.githubusercontent.com");
          redirectHosts.add("release-assets.githubusercontent.com");
        } else if (hostLower === "gitcode.com" || hostLower === "api.gitcode.com") {
          redirectHosts.add("api.gitcode.com");
          redirectHosts.add("gitcode.com");
          redirectHosts.add("file-cdn.gitcode.com");
        }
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
        redirectHosts.add("api.gitcode.com");
        redirectHosts.add("gitcode.com");
        redirectHosts.add("file-cdn.gitcode.com");
      }
      // Track 1: Public GitHub Mirror Releases (works direct globally AND with GitHub proxy prefixes)
      if (cleanGithubRepo && fileName) {
        sources.push({
          kind: "mirror",
          regionHint: "global",
          priority: nextPriority++,
          url: `https://github.com/${cleanGithubRepo}/releases/download/${encodeURIComponent(releaseTag)}/${encodeURIComponent(fileName)}`,
        });
        redirectHosts.add("objects.githubusercontent.com");
        redirectHosts.add("release-assets.githubusercontent.com");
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
        `Entry ${slotKey} produced zero download sources (configure workerBaseUrl+objectKey, githubRepo+fileName, or explicit sources).`,
      );
    }

    const appEntry = {
      id,
      kind,
      platform,
      version,
      installerKind,
      sizeBytes,
      sha256,
      sources,
    };
    if (raw.releaseNotesUrl) appEntry.releaseNotesUrl = String(raw.releaseNotesUrl).trim();
    if (raw.systemProductId) appEntry.systemProductId = String(raw.systemProductId).trim();
    if (raw.binaryName) appEntry.binaryName = String(raw.binaryName).trim();
    apps.push(appEntry);

    checksumRows.push(`${sha256}  ${objectKey || fileName || `${id}-${version}-${platform}`}`);
  }

  apps.sort((a, b) => a.id.localeCompare(b.id) || a.platform.localeCompare(b.platform) || a.version.localeCompare(b.version));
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
