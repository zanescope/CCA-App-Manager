#!/usr/bin/env node
// Official upstream installer prober + streaming SHA-256 downloader + fingerprint differ.
// Zero external npm dependencies (Node.js 20+ ESM).
//
// Supported probe strategies (configured per target in `upstream-sources.json`):
//   1. "http-redirect"       - follows official HTTPS redirect(s) (e.g., Claude Desktop latest/redirect)
//   2. "sparkle-appcast"     - parses official Sparkle XML appcast (e.g., Codex Desktop macOS DMG)
//   3. "json-feed"           - reads official JSON release feed via dot-path selectors (e.g., Codex Windows)
//   4. "electron-updater-yml"- parses official electron-updater YAML manifest (e.g., Antigravity Desktop)
//   5. "direct-url"          - fetches an explicit pinned official HTTPS installer URL (e.g., MSIX drop)
//   6. "codex-msix"          - OpenAI's signed offline package, independent of Store distribution services
//
// Usage:
//   node mirror-kit/scripts/probe-upstream.mjs \
//     --config upstream-sources.json \
//     --state state/manifest-state.json \
//     --out-dir staging/downloads \
//     [--dry-run] [--filter codex-desktop]
//
// SPDX-License-Identifier: AGPL-3.0-only

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
import { pathToFileURL } from "node:url";

import { parseSparkleAppcast } from "./lib/sparkle.mjs";
import { sanitizeObjectKey } from "./lib/catalog.mjs";
import { checkCodexMsixDownload, resolveCodexMsix } from "./lib/codex-msix.mjs";
import { isTrustedMsDeliveryHost, resolveMsStorePackageDownload } from "./lib/msstore.mjs";

const MAX_METADATA_BYTES = 2 * 1024 * 1024;
const MAX_REDIRECT_HOPS = 6;
const DEFAULT_MAX_INSTALLER_BYTES = 2 * 1024 * 1024 * 1024;

function isPrivateOrLoopbackHost(hostname) {
  const lower = hostname.toLowerCase();
  if (lower === "localhost" || lower === "::1" || lower.endsWith(".local") || lower.endsWith(".internal")) {
    return true;
  }
  const ipv4 = lower.match(/^(\d+)\.(\d+)\.(\d+)\.(\d+)$/);
  if (ipv4) {
    const [a, b] = [Number(ipv4[1]), Number(ipv4[2])];
    if (a === 10 || a === 127 || a === 0) return true;
    if (a === 169 && b === 254) return true;
    if (a === 172 && b >= 16 && b <= 31) return true;
    if (a === 192 && b === 168) return true;
    if (a === 100 && b >= 64 && b <= 127) return true;
  }
  return false;
}

export function validateUpstreamUrl(
  rawUrl,
  { allowLocalTest = false, allowTrustedDeliveryHttp = false } = {},
) {
  const parsed = new URL(String(rawUrl || "").trim());
  const isLoopback = parsed.hostname === "127.0.0.1" || parsed.hostname === "localhost";
  const allowedHttp =
    parsed.protocol === "http:" &&
    ((allowLocalTest && isLoopback) ||
      (allowTrustedDeliveryHttp && isTrustedMsDeliveryHost(parsed.hostname)));
  if (parsed.protocol !== "https:" && !allowedHttp) {
    throw new Error(`Upstream URL must use https://: ${rawUrl}`);
  }
  if (!allowLocalTest && isPrivateOrLoopbackHost(parsed.hostname)) {
    throw new Error(`Refusing private or loopback upstream host: ${parsed.hostname}`);
  }
  if (parsed.username || parsed.password) {
    throw new Error(`Refusing credentials in upstream URL: ${parsed.origin}`);
  }
  return parsed;
}

function getByDotPath(obj, dotPath) {
  if (!dotPath) return undefined;
  return String(dotPath)
    .split(".")
    .reduce((acc, seg) => (acc && typeof acc === "object" ? acc[seg] : undefined), obj);
}

function extractVersionWithRegex(sourceText, pattern) {
  if (!sourceText || !pattern) return null;
  const match = String(sourceText).match(new RegExp(pattern));
  return match ? (match[1] || match[0] || "").trim() : null;
}

function inferFilenameFromUrl(urlStr, fallbackName) {
  try {
    const parsed = new URL(urlStr);
    const seg = parsed.pathname.split("/").filter(Boolean).pop();
    if (seg && /^[A-Za-z0-9._-]+$/.test(seg)) {
      return seg;
    }
  } catch {
    // fallback below
  }
  return fallbackName;
}

function stripYamlQuotes(value) {
  const trimmed = String(value || "").trim();
  if ((trimmed.startsWith('"') && trimmed.endsWith('"')) || (trimmed.startsWith("'") && trimmed.endsWith("'"))) {
    return trimmed.slice(1, -1).trim();
  }
  return trimmed;
}

export function parseElectronUpdaterYaml(yamlText) {
  const lines = String(yamlText || "").replace(/\r\n/g, "\n").split("\n");
  let version = null;
  let topPath = null;
  let topSha512 = null;
  const files = [];
  let inFiles = false;
  let current = null;

  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;

    if (!rawLine.startsWith(" ") && !rawLine.startsWith("\t")) {
      inFiles = false;
      current = null;
      const kv = rawLine.match(/^([A-Za-z0-9_-]+):\s*(.*)$/);
      if (!kv) continue;
      const key = kv[1];
      const val = stripYamlQuotes(kv[2]);
      if (key === "version" && val) version = val;
      else if (key === "path" && val) topPath = val;
      else if (key === "sha512" && val) topSha512 = val;
      else if (key === "files") inFiles = true;
      continue;
    }

    if (inFiles) {
      const itemStart = rawLine.match(/^\s*-\s+([A-Za-z0-9_-]+):\s*(.*)$/);
      if (itemStart) {
        current = {};
        files.push(current);
        const key = itemStart[1];
        const val = stripYamlQuotes(itemStart[2]);
        if (key === "size") {
          const parsed = Number.parseInt(val, 10);
          if (Number.isSafeInteger(parsed) && parsed > 0) current.size = parsed;
        } else {
          current[key] = val;
        }
        continue;
      }
      if (current) {
        const sub = rawLine.match(/^\s+([A-Za-z0-9_-]+):\s*(.*)$/);
        if (sub) {
          const key = sub[1];
          const val = stripYamlQuotes(sub[2]);
          if (key === "size") {
            const parsed = Number.parseInt(val, 10);
            if (Number.isSafeInteger(parsed) && parsed > 0) current.size = parsed;
          } else {
            current[key] = val;
          }
        }
      }
    }
  }

  if (files.length === 0 && topPath) {
    files.push({ url: topPath, ...(topSha512 ? { sha512: topSha512 } : {}) });
  }
  return { version, files };
}

async function fetchBoundedText(urlStr, { fetchImpl = globalThis.fetch, allowLocalTest = false } = {}) {
  const valid = validateUpstreamUrl(urlStr, { allowLocalTest });
  const resp = await fetchImpl(valid.toString(), {
    method: "GET",
    redirect: "manual",
    headers: { "User-Agent": "cca-mirror-prober/1.0" },
  });
  if (!resp.ok) {
    throw new Error(`Metadata fetch failed (${resp.status}) for ${valid.origin}${valid.pathname}`);
  }
  const text = await resp.text();
  if (Buffer.byteLength(text, "utf8") > MAX_METADATA_BYTES) {
    throw new Error(`Metadata response exceeded ${MAX_METADATA_BYTES} bytes.`);
  }
  return text;
}

export async function resolveUpstreamCandidate(target, { fetchImpl = globalThis.fetch, allowLocalTest = false } = {}) {
  const strategy = target.strategy;

  if (strategy === "codex-msix") {
    return resolveCodexMsix(target, fetchImpl, url => fetchBoundedText(url, { fetchImpl, allowLocalTest }));
  }

  if (strategy === "http-redirect") {
    let current = validateUpstreamUrl(target.probeUrl, { allowLocalTest }).toString();
    let finalResp = null;
    for (let hop = 0; hop <= MAX_REDIRECT_HOPS; hop += 1) {
      // Initial redirect endpoints (such as Anthropic's latest/redirect) may reject HEAD with 405,
      // while the resolved CDN asset URL should always be probed via HEAD to avoid downloading twice.
      const method = hop === 0 ? target.probeMethod || "GET" : "HEAD";
      const resp = await fetchImpl(current, {
        method,
        redirect: "manual",
        headers: { "User-Agent": "cca-mirror-prober/1.0" },
      });
      if (resp.status >= 300 && resp.status < 400) {
        const location = resp.headers.get("location");
        await resp.body?.cancel?.().catch(() => {});
        if (!location) throw new Error(`Redirect response ${resp.status} missing Location header.`);
        current = validateUpstreamUrl(new URL(location, current).toString(), { allowLocalTest }).toString();
        continue;
      }
      if (!resp.ok) {
        await resp.body?.cancel?.().catch(() => {});
        throw new Error(`Upstream probe returned HTTP ${resp.status} for ${target.id}`);
      }
      await resp.body?.cancel?.().catch(() => {});
      finalResp = resp;
      break;
    }
    if (!finalResp) throw new Error(`Too many redirects probing ${target.id}`);

    const disposition = finalResp.headers.get("content-disposition") || "";
    const version =
      extractVersionWithRegex(current, target.versionRegex) ||
      extractVersionWithRegex(disposition, target.versionRegex) ||
      target.fallbackVersion ||
      null;
    if (!version) {
      throw new Error(`Could not extract version from resolved URL for ${target.id}: ${current}`);
    }
    const contentLength = Number.parseInt(finalResp.headers.get("content-length") || "", 10);
    return {
      url: current,
      version,
      expectedSizeBytes: Number.isSafeInteger(contentLength) && contentLength > 0 ? contentLength : null,
      expectedSha256: null,
      etag: finalResp.headers.get("etag") || null,
      releaseNotesUrl: target.releaseNotesUrl || null,
    };
  }

  if (strategy === "sparkle-appcast") {
    const xml = await fetchBoundedText(target.appcastUrl, { fetchImpl, allowLocalTest });
    const items = parseSparkleAppcast(xml);
    if (items.length === 0) {
      throw new Error(`Sparkle appcast contained zero downloadable items for ${target.id}`);
    }
    const newest = items[0];
    const validUrl = validateUpstreamUrl(newest.url, { allowLocalTest }).toString();
    if (!newest.version) {
      throw new Error(`Sparkle item missing version for ${target.id}`);
    }
    return {
      url: validUrl,
      version: newest.version,
      expectedSizeBytes: newest.length,
      expectedSha256: null,
      etag: newest.edSignature || null,
      releaseNotesUrl: newest.releaseNotesUrl || target.releaseNotesUrl || null,
    };
  }

  if (strategy === "msstore") {
    const productId = target.productId || target.systemProductId;
    const resolved = await resolveMsStorePackageDownload({
      productId,
      architecture: target.architecture || (String(target.platform || "").includes("arm64") ? "arm64" : "x64"),
      market: target.market || "US",
      languages: target.languages || "en-us",
      fetchImpl,
    });
    let version = resolved.packageVersion;
    if (target.versionFeedUrl && target.buildVersionPath && target.releaseVersionPath) {
      try {
        const feedText = await fetchBoundedText(target.versionFeedUrl, { fetchImpl, allowLocalTest });
        const feedJson = JSON.parse(feedText);
        const feedBuild = String(getByDotPath(feedJson, target.buildVersionPath) || "").trim();
        const feedRelease = String(getByDotPath(feedJson, target.releaseVersionPath) || "").trim();
        // Only adopt the marketing/app.asar releaseVersion when the feed's buildVersion matches
        // the exact Store MSIX package version — prevents mislabeling a package when feeds drift.
        if (feedBuild && feedRelease && feedBuild === resolved.packageVersion) {
          version = feedRelease;
        }
      } catch {
        // Optional feed lookup failed; fall back cleanly to authoritative Store packageVersion.
      }
    }
    return {
      url: resolved.url,
      version,
      expectedSizeBytes: resolved.sizeBytes,
      expectedSha256: resolved.expectedSha256,
      expectedSha512: null,
      expectedSha1Base64: resolved.expectedSha1Base64,
      allowTrustedDeliveryHttp: resolved.allowTrustedDeliveryHttp,
      etag: resolved.packageFullName,
      releaseNotesUrl: target.releaseNotesUrl || null,
    };
  }

  if (strategy === "json-feed") {
    const rawText = await fetchBoundedText(target.feedUrl, { fetchImpl, allowLocalTest });
    const json = JSON.parse(rawText);
    const urlValue = target.urlPath ? getByDotPath(json, target.urlPath) : target.staticUrl;
    let versionValue = getByDotPath(json, target.versionPath);
    const shaValue = target.sha256Path ? getByDotPath(json, target.sha256Path) : null;
    if (!urlValue || !versionValue) {
      throw new Error(`JSON feed missing url (${target.urlPath || "staticUrl"}) or version (${target.versionPath}) for ${target.id}`);
    }
    const validUrl = validateUpstreamUrl(String(urlValue), { allowLocalTest }).toString();
    // Guard static CDN URLs (such as OpenAI's ChatGPT-x64.msix) against lagging behind JSON feeds:
    // if Azure Blob metadata reports `x-ms-meta-package_version` and it disagrees with the feed's
    // `buildVersionPath`, refuse to stamp the newer feed version onto the stale binary.
    if (!target.urlPath && target.staticUrl) {
      try {
        const headResp = await fetchImpl(validUrl, {
          method: "HEAD",
          redirect: "manual",
          headers: { "User-Agent": "cca-mirror-prober/1.0" },
        });
        await headResp.body?.cancel?.().catch(() => {});
        const blobPkgVer = headResp.headers?.get?.("x-ms-meta-package_version")?.trim();
        const feedBuildVer = target.buildVersionPath
          ? String(getByDotPath(json, target.buildVersionPath) || "").trim()
          : "";
        if (blobPkgVer && feedBuildVer && blobPkgVer !== feedBuildVer) {
          versionValue = blobPkgVer;
        }
      } catch {
        // Ignore non-fatal HEAD probe failures when servers disallow HEAD.
      }
    }
    return {
      url: validUrl,
      version: String(versionValue).trim(),
      expectedSizeBytes: null,
      expectedSha256: typeof shaValue === "string" && /^[0-9a-fA-F]{64}$/.test(shaValue.trim()) ? shaValue.trim().toLowerCase() : null,
      expectedSha512: null,
      expectedSha1Base64: null,
      allowTrustedDeliveryHttp: false,
      etag: null,
      releaseNotesUrl: target.releaseNotesUrl || null,
    };
  }

  if (strategy === "electron-updater-yml") {
    const rawText = await fetchBoundedText(target.feedUrl, { fetchImpl, allowLocalTest });
    const parsed = parseElectronUpdaterYaml(rawText);
    if (!parsed.version || parsed.files.length === 0) {
      throw new Error(`electron-updater YAML missing version or files for ${target.id}`);
    }
    const matcher = target.fileMatchRegex ? new RegExp(target.fileMatchRegex, "i") : null;
    const chosen = matcher ? parsed.files.find((f) => f.url && matcher.test(f.url)) : parsed.files[0];
    if (!chosen || !chosen.url) {
      throw new Error(`electron-updater YAML had no matching file for ${target.id}`);
    }
    const resolvedUrl = new URL(chosen.url, target.feedUrl).toString();
    const validUrl = validateUpstreamUrl(resolvedUrl, { allowLocalTest }).toString();
    return {
      url: validUrl,
      version: parsed.version,
      expectedSizeBytes: Number.isSafeInteger(chosen.size) && chosen.size > 0 ? chosen.size : null,
      expectedSha256: null,
      expectedSha512: chosen.sha512 ? String(chosen.sha512).trim() : null,
      etag: chosen.sha512 ? String(chosen.sha512).trim() : null,
      releaseNotesUrl: target.releaseNotesUrl || null,
    };
  }

  if (strategy === "direct-url") {
    const validUrl = validateUpstreamUrl(target.url, { allowLocalTest }).toString();
    if (!target.version) {
      throw new Error(`direct-url target ${target.id} requires explicit version.`);
    }
    return {
      url: validUrl,
      version: String(target.version).trim(),
      expectedSizeBytes: target.sizeBytes || null,
      expectedSha256: target.sha256 ? String(target.sha256).trim().toLowerCase() : null,
      etag: null,
      releaseNotesUrl: target.releaseNotesUrl || null,
    };
  }

  throw new Error(`Unsupported probe strategy '${strategy}' for target ${target.id}`);
}

export async function downloadAndHashFile(
  urlStr,
  destPath,
  {
    fetchImpl = globalThis.fetch,
    allowLocalTest = false,
    allowTrustedDeliveryHttp = false,
    maxBytes = DEFAULT_MAX_INSTALLER_BYTES,
    msix,
    validate,
  } = {},
) {
  let current = validateUpstreamUrl(urlStr, { allowLocalTest, allowTrustedDeliveryHttp }).toString();
  let resp = null;
  for (let hop = 0; hop <= MAX_REDIRECT_HOPS; hop += 1) {
    const candidate = await fetchImpl(current, {
      method: "GET",
      redirect: msix ? "error" : "manual",
      headers: { "User-Agent": "cca-mirror-prober/1.0", ...(msix ? { "If-Match": msix.etag } : {}) },
    });
    if (msix) {
      try {
        checkCodexMsixDownload(candidate, msix);
      } catch (error) {
        await candidate.body?.cancel?.().catch(() => {});
        throw error;
      }
    }
    if (candidate.status >= 300 && candidate.status < 400) {
      const location = candidate.headers.get("location");
      if (!location) throw new Error(`Download redirect ${candidate.status} missing Location header.`);
      current = validateUpstreamUrl(new URL(location, current).toString(), {
        allowLocalTest,
        allowTrustedDeliveryHttp,
      }).toString();
      continue;
    }
    if (!candidate.ok || !candidate.body) {
      throw new Error(`Upstream download failed with HTTP ${candidate.status}`);
    }
    resp = candidate;
    break;
  }
  if (!resp) throw new Error("Too many redirects while downloading upstream installer.");

  fs.mkdirSync(path.dirname(destPath), { recursive: true });
  const tempPath = `${destPath}.part`;
  const hasher256 = crypto.createHash("sha256");
  const hasher512 = crypto.createHash("sha512");
  const hasher1 = crypto.createHash("sha1");
  let sizeBytes = 0;

  try {
    const nodeStream = Readable.fromWeb(resp.body);
    const out = fs.createWriteStream(tempPath);
    nodeStream.on("data", (chunk) => {
      sizeBytes += chunk.length;
      if (sizeBytes > maxBytes) {
        nodeStream.destroy(new Error(`Upstream installer exceeded maxBytes ceiling (${maxBytes}).`));
        return;
      }
      hasher256.update(chunk);
      hasher512.update(chunk);
      hasher1.update(chunk);
    });
    await pipeline(nodeStream, out);
    const downloaded = {
      finalUrl: current,
      sizeBytes,
      sha256: hasher256.digest("hex"),
      sha512Base64: hasher512.digest("base64"),
      sha1Base64: hasher1.digest("base64"),
    };
    validate?.(downloaded);
    fs.renameSync(tempPath, destPath);
    return downloaded;
  } catch (err) {
    try {
      fs.rmSync(tempPath, { force: true });
    } catch {
      // ignore cleanup errors
    }
    throw err;
  }
}

function validateDownload(downloaded, candidate, slotKey, published) {
  if (candidate.expectedSizeBytes && downloaded.sizeBytes !== candidate.expectedSizeBytes) {
    throw new Error(`Size mismatch for ${slotKey}: expected ${candidate.expectedSizeBytes}, got ${downloaded.sizeBytes}`);
  }
  for (const [algorithm, actual, expected] of [
    ["SHA-256", downloaded.sha256, candidate.expectedSha256],
    ["SHA-512", downloaded.sha512Base64, candidate.expectedSha512],
    ["SHA-1", downloaded.sha1Base64, candidate.expectedSha1Base64],
  ]) {
    if (expected && actual !== expected) {
      throw new Error(`${algorithm} mismatch for ${slotKey}: expected ${expected}, got ${actual}`);
    }
  }
  if (published && published.sha256.toLowerCase() !== downloaded.sha256) {
    throw new Error(`Refusing to overwrite published desktop installer ${slotKey} ${candidate.version} with different bytes.`);
  }
}

export function buildCanonicalArtifactNames(target, version, upstreamUrl) {
  const safeVersion = String(version).replace(/[^A-Za-z0-9._-]/g, "-");
  const fallbackExt = target.extension || ".bin";
  const rawName = target.fileNameTemplate
    ? target.fileNameTemplate
        .replace(/\{id\}/g, target.id)
        .replace(/\{version\}/g, safeVersion)
        .replace(/\{platform\}/g, target.platform)
    : inferFilenameFromUrl(upstreamUrl, `${target.id}-${safeVersion}-${target.platform}${fallbackExt}`);
  const fileName = rawName.replace(/[^A-Za-z0-9._-]/g, "-");
  const objectKey = sanitizeObjectKey(`${target.id}/${safeVersion}/${target.platform}/${fileName}`);
  const releaseTag = `${target.id}-${safeVersion}`;
  return { fileName, objectKey, releaseTag };
}

export async function runProbeCycle({
  config,
  previousState = { entries: {} },
  outDir,
  dryRun = false,
  filterId = "",
  filterPlatform = "",
  fetchImpl = globalThis.fetch,
  allowLocalTest = false,
}) {
  const nextEntries = { ...(previousState?.entries || {}) };
  const history = { ...(previousState?.history || {}) };
  const limit = config.desktopVersionLimit ?? 5;
  if (!Number.isSafeInteger(limit) || limit < 1) throw new Error("desktopVersionLimit must be a positive integer.");
  const changed = [];
  const unchanged = [];
  const skipped = [];

  for (const target of config.targets || []) {
    if (target.enabled === false) {
      skipped.push({ id: target.id, platform: target.platform, reason: "disabled" });
      continue;
    }
    if (filterId && target.id !== filterId) {
      continue;
    }
    if (filterPlatform && target.platform !== filterPlatform) {
      continue;
    }

    const slotKey = `${target.id}:${target.platform}`;
    const prev = nextEntries[slotKey];
    const snapshots = target.kind === "desktop" ? [prev, ...(history[slotKey] || [])].filter(Boolean) : [];
    const candidate = await resolveUpstreamCandidate(target, { fetchImpl, allowLocalTest });
    // Keep an established release label when the optional feed is temporarily ahead or offline.
    if (candidate.msix && candidate.version === candidate.msix.packageVersion &&
        prev?.msixPackageVersion === candidate.msix.packageVersion && prev.etag === candidate.msix.etag) {
      candidate.version = prev.version;
    }

    const alreadySynced =
      prev &&
      prev.version === candidate.version &&
      prev.upstreamUrl === candidate.url &&
      (!candidate.msix || (prev.msixPackageVersion === candidate.msix.packageVersion && prev.etag === candidate.msix.etag)) &&
      (!candidate.expectedSizeBytes || prev.sizeBytes === candidate.expectedSizeBytes) &&
      (!candidate.expectedSha256 || prev.sha256 === candidate.expectedSha256);

    if (alreadySynced) {
      unchanged.push({ slotKey, version: candidate.version, sha256: prev.sha256 });
      continue;
    }

    const { fileName, objectKey, releaseTag } = buildCanonicalArtifactNames(target, candidate.version, candidate.url);
    if (dryRun) {
      changed.push({
        slotKey,
        id: target.id,
        platform: target.platform,
        version: candidate.version,
        upstreamUrl: candidate.url,
        fileName,
        objectKey,
        releaseTag,
        dryRun: true,
      });
      continue;
    }

    const localPath = path.join(outDir, ...objectKey.split("/"));
    const published = snapshots.find(entry => entry.version === candidate.version || entry.objectKey === objectKey);
    const requireDigest = Boolean(candidate.allowTrustedDeliveryHttp);
    if (requireDigest && !candidate.expectedSha256 && !candidate.expectedSha1Base64) {
      throw new Error(`Refusing unverified HTTP delivery download without digest for ${slotKey}`);
    }
    const downloaded = await downloadAndHashFile(candidate.url, localPath, {
      fetchImpl,
      allowLocalTest,
      allowTrustedDeliveryHttp: Boolean(candidate.allowTrustedDeliveryHttp),
      maxBytes: config.maxInstallerBytes || DEFAULT_MAX_INSTALLER_BYTES,
      msix: candidate.msix,
      validate: result => validateDownload(result, candidate, slotKey, published),
    });
    // A rolling URL may lag its feed or serve one bootstrapper for multiple releases.
    // Keep the known version unless the MSIX metadata independently identifies the build.
    if (!candidate.msix && snapshots.some(entry =>
      entry.version !== candidate.version && entry.sha256.toLowerCase() === downloaded.sha256
    )) {
      skipped.push({ id: target.id, platform: target.platform, reason: "unchanged-package-different-version" });
      continue;
    }

    const stateRecord = {
      id: target.id,
      kind: target.kind,
      platform: target.platform,
      version: candidate.version,
      installerKind: target.installerKind,
      sizeBytes: downloaded.sizeBytes,
      sha256: downloaded.sha256,
      fileName,
      objectKey,
      releaseTag,
      upstreamUrl: downloaded.finalUrl,
      ...(candidate.msix ? { msixPackageVersion: candidate.msix.packageVersion, etag: candidate.msix.etag } : {}),
      ...(candidate.releaseNotesUrl ? { releaseNotesUrl: candidate.releaseNotesUrl } : {}),
      ...(target.systemProductId ? { systemProductId: target.systemProductId } : {}),
      ...(target.binaryName ? { binaryName: target.binaryName } : {}),
      ...(target.id === "claude-code-runtime" && target.claudeCodeRelease
        ? { claudeCodeRelease: target.claudeCodeRelease } : {}),
      syncedAt: new Date().toISOString().replace(/\.\d{3}Z$/, "Z"),
    };
    if (snapshots.length > 0) {
      // A rolling upstream URL can now serve a different package. Retain only immutable mirror locations.
      history[slotKey] = snapshots
        .filter(entry => entry.version !== stateRecord.version && entry.sha256.toLowerCase() !== stateRecord.sha256)
        .slice(0, limit - 1)
        .map(({ upstreamUrl, sources, ...archive }) => archive);
    }
    nextEntries[slotKey] = stateRecord;
    changed.push({ slotKey, ...stateRecord, localPath });
  }

  return {
    state: {
      schemaVersion: 1,
      updatedAt: new Date().toISOString().replace(/\.\d{3}Z$/, "Z"),
      entries: nextEntries,
      history,
    },
    changed,
    unchanged,
    skipped,
  };
}

function parseCliArgs(argv) {
  const args = {
    config: "",
    state: "",
    outDir: "staging/downloads",
    dryRun: false,
    filter: "",
    platform: "",
    allowLocalTest: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const token = argv[i];
    if (token === "--config") args.config = argv[++i];
    else if (token === "--state") args.state = argv[++i];
    else if (token === "--out-dir") args.outDir = argv[++i];
    else if (token === "--filter") args.filter = argv[++i];
    else if (token === "--platform") args.platform = argv[++i];
    else if (token === "--dry-run") args.dryRun = true;
    else if (token === "--allow-local-test") args.allowLocalTest = true;
  }
  return args;
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  const args = parseCliArgs(process.argv.slice(2));
  if (!args.config || !args.state) {
    console.error(
      "Usage: node probe-upstream.mjs --config <upstream-sources.json> --state <state.json> [--out-dir <dir>] [--platform <plat>] [--dry-run]",
    );
    process.exit(1);
  }
  const config = JSON.parse(fs.readFileSync(path.resolve(args.config), "utf8"));
  const statePath = path.resolve(args.state);
  const previousState = fs.existsSync(statePath) ? JSON.parse(fs.readFileSync(statePath, "utf8")) : { entries: {} };
  const result = await runProbeCycle({
    config,
    previousState,
    outDir: path.resolve(args.outDir),
    dryRun: args.dryRun,
    filterId: args.filter,
    filterPlatform: args.platform,
    allowLocalTest: args.allowLocalTest,
  });
  if (!args.dryRun && result.changed.length > 0) {
    fs.mkdirSync(path.dirname(statePath), { recursive: true });
    fs.writeFileSync(statePath, `${JSON.stringify(result.state, null, 2)}\n`, "utf8");
  }
  console.log(
    JSON.stringify(
      {
        changedCount: result.changed.length,
        unchangedCount: result.unchanged.length,
        skippedCount: result.skipped.length,
        changed: result.changed,
      },
      null,
      2,
    ),
  );
}
