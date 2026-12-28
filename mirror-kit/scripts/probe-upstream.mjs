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
import { packageFormatOf, packageMetadata } from "./lib/catalog-entry.mjs";
import { checkCodexMsixDownload, resolveCodexMsix } from "./lib/codex-msix.mjs";
import { resolveMsStorePackageDownload } from "./lib/msstore.mjs";
import { archiveEntry, DESKTOP_LIMIT, slotOf, stableHistory } from "./lib/desktop-history.mjs";
import { compareVersions, isStableVersion } from "./lib/client-version.mjs";
import { checkContentLength, closeResponse, fetchMetadata, IntegrityError, openUpstream, validateUpstreamUrl } from "./lib/upstream-http.mjs";
export { validateUpstreamUrl };

const DEFAULT_MAX_INSTALLER_BYTES = 2 * 1024 ** 3;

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

async function fetchBoundedText(url, options) {
  return (await fetchMetadata(url, options)).text;
}

async function sparkleCandidates(target, options) {
  const feed = await fetchMetadata(target.appcastUrl, options);
  const items = parseSparkleAppcast(feed.text);
  const releases = [];
  for (const item of items) {
    if (releases.some(other => compareVersions(other.version, item.version) === 0)) continue;
    const url = validateUpstreamUrl(new URL(item.url, feed.url), options).href;
    releases.push({
      url, version: item.version, expectedSizeBytes: item.length, expectedSha256: null,
      ...(item.shortVersion && {appVersion:item.version}),
      ...(isStableVersion(item.buildVersion) && {packageVersion:item.buildVersion.trim()}),
      etag: item.edSignature, releaseNotesUrl: item.releaseNotesUrl || target.releaseNotesUrl || null,
    });
    // Bound even a feed consisting entirely of duplicate binaries.
    if (releases.length === DESKTOP_LIMIT * 4) break;
  }
  if (!releases.length) throw new Error("Sparkle appcast contained zero stable full installers for " + target.id);
  return releases;
}

export async function resolveUpstreamCandidate(target, { fetchImpl, allowLocalTest = false } = {}) {
  const strategy = target.strategy;

  if (strategy === "codex-msix") {
    return resolveCodexMsix(target, fetchImpl, url => fetchBoundedText(url, { fetchImpl, allowLocalTest }));
  }

  if (strategy === "http-redirect") {
    // Some initial redirect endpoints reject HEAD. Subsequent probes must
    // still use HEAD so the installer body is downloaded only once.
    const method = target.probeMethod || "GET";
    if (!["GET", "HEAD"].includes(method)) throw new Error("Invalid upstream probe method");
    const { url: current, response: finalResp } = await openUpstream(target.probeUrl, {
      fetchImpl, allowLocalTest, method, headAfterRedirect: true,
    });
    await closeResponse(finalResp);

    const disposition = finalResp.headers.get("content-disposition") || "";
    const version =
      extractVersionWithRegex(current, target.versionRegex) ||
      extractVersionWithRegex(disposition, target.versionRegex) ||
      target.fallbackVersion ||
      null;
    if (!version) {
      throw new Error("Could not extract version from resolved URL for " + target.id);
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
    return (await sparkleCandidates(target, { fetchImpl, allowLocalTest }))[0];
  }

  if (strategy === "msstore") {
    const productId = target.productId || target.systemProductId;
    const architecture = /^windows-(x64|arm64)$/.exec(target.platform)?.[1];
    if (!architecture || (target.architecture && target.architecture.toLowerCase() !== architecture)) {
      throw new IntegrityError("Microsoft Store architecture does not match target platform");
    }
    const resolved = await resolveMsStorePackageDownload({
      productId, architecture,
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
        const codex = target.id === "codex-desktop";
        if (feedBuild === resolved.packageVersion && isStableVersion(feedRelease) &&
            (!codex || (/^\d+\.\d+\.\d+$/.test(feedRelease) &&
              (!feedJson.packageIdentity || feedJson.packageIdentity === "OpenAI.Codex") &&
              (!feedJson.storeProductId || feedJson.storeProductId === productId)))) {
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
      deliveryOnly: true,
      msixPackageVersion: resolved.packageVersion,
      packageVersion:resolved.packageVersion,
      storePackageFullName: resolved.packageFullName,
      packageFormat:packageFormatOf(resolved.fileName),
      ...(version !== resolved.packageVersion && {appVersion:version}),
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
        const { response: headResp } = await openUpstream(validUrl, { fetchImpl, allowLocalTest, method: "HEAD" });
        await closeResponse(headResp);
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
    const { text, url } = await fetchMetadata(target.feedUrl, { fetchImpl, allowLocalTest });
    const parsed = parseElectronUpdaterYaml(text);
    if (!parsed.version || parsed.files.length === 0) {
      throw new Error(`electron-updater YAML missing version or files for ${target.id}`);
    }
    const matcher = target.fileMatchRegex ? new RegExp(target.fileMatchRegex, "i") : null;
    const chosen = matcher ? parsed.files.find((f) => f.url && matcher.test(f.url)) : parsed.files[0];
    if (!chosen || !chosen.url) {
      throw new Error(`electron-updater YAML had no matching file for ${target.id}`);
    }
    const resolvedUrl = new URL(chosen.url, url).toString();
    const validUrl = validateUpstreamUrl(resolvedUrl, { allowLocalTest }).toString();
    return {
      url: validUrl,
      version: parsed.version,
      ...(target.kind==="desktop" && {appVersion:parsed.version}),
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

export async function downloadAndHashFile(url, destPath, {
  fetchImpl, allowLocalTest = false, allowTrustedDeliveryHttp = false, deliveryOnly = false,
  maxBytes = DEFAULT_MAX_INSTALLER_BYTES, msix, validate,
} = {}) {
  if (!Number.isSafeInteger(maxBytes) || maxBytes < 1 || maxBytes > DEFAULT_MAX_INSTALLER_BYTES) {
    throw new Error("Invalid maxBytes ceiling");
  }
  const signal = AbortSignal.timeout(15 * 60_000);
  const { response, url: finalUrl } = await openUpstream(url, {
    fetchImpl, allowLocalTest, allowTrustedDeliveryHttp, signal,
    deliveryOnly: deliveryOnly || allowTrustedDeliveryHttp,
    redirect: msix ? "error" : "manual",
    headers: msix ? { "If-Match": msix.etag } : {},
  });
  const tempPath = destPath + "." + crypto.randomUUID() + ".part";
  const hasher256 = crypto.createHash("sha256");
  const hasher512 = crypto.createHash("sha512");
  const hasher1 = crypto.createHash("sha1");
  let sizeBytes = 0;
  try {
    if (msix) checkCodexMsixDownload(response, msix);
    checkContentLength(response, maxBytes);
    if (!response.body) throw new Error("Missing upstream installer body");
    fs.mkdirSync(path.dirname(destPath), { recursive: true });
    await pipeline(Readable.fromWeb(response.body), async function* (source) {
      for await (const chunk of source) {
        sizeBytes += chunk.byteLength;
        if (sizeBytes > maxBytes) throw new Error("Upstream installer exceeded maxBytes ceiling");
        hasher256.update(chunk);
        hasher512.update(chunk);
        hasher1.update(chunk);
        yield chunk;
      }
    }, fs.createWriteStream(tempPath, { flags: "wx" }), { signal });
    const declared = response.headers.get("content-length");
    if (!sizeBytes || (declared !== null && Number(declared) !== sizeBytes)) {
      // A broken transport has no complete artifact to authenticate.
      throw new Error("Truncated or empty upstream installer");
    }
    const downloaded = {
      finalUrl, sizeBytes, sha256: hasher256.digest("hex"),
      sha512Base64: hasher512.digest("base64"), sha1Base64: hasher1.digest("base64"),
    };
    await validate?.(downloaded);
    fs.renameSync(tempPath, destPath);
    return downloaded;
  } finally {
    await closeResponse(response);
    fs.rmSync(tempPath, { force: true });
  }
}

function validateDownload(downloaded, candidate, slotKey, published) {
  if (candidate.expectedSizeBytes && downloaded.sizeBytes !== candidate.expectedSizeBytes) {
    throw new IntegrityError(`Size mismatch for ${slotKey}: expected ${candidate.expectedSizeBytes}, got ${downloaded.sizeBytes}`);
  }
  for (const [algorithm, actual, expected] of [
    ["SHA-256", downloaded.sha256, candidate.expectedSha256],
    ["SHA-512", downloaded.sha512Base64, candidate.expectedSha512],
    ["SHA-1", downloaded.sha1Base64, candidate.expectedSha1Base64],
  ]) {
    if (expected && actual !== expected) {
      throw new IntegrityError(`${algorithm} mismatch for ${slotKey}: expected ${expected}, got ${actual}`);
    }
  }
  if (published && published.sha256.toLowerCase() !== downloaded.sha256) {
    throw new IntegrityError(`Refusing to overwrite published desktop installer ${slotKey} ${candidate.version} with different bytes.`);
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

function sameDelivery(entry, candidate) {
  if (!entry || !candidate.packageVersion ||
      (entry.packageVersion ?? entry.msixPackageVersion) !== candidate.packageVersion ||
      entry.sizeBytes !== candidate.expectedSizeBytes) return false;
  if (candidate.msix) return entry.etag === candidate.msix.etag;
  if (!candidate.storePackageFullName || entry.storePackageFullName !== candidate.storePackageFullName) return false;
  return candidate.expectedSha256 ? entry.sha256 === candidate.expectedSha256 :
    !!candidate.expectedSha1Base64 && entry.storeSha1Base64 === candidate.expectedSha1Base64;
}

function matchesCandidate(entry, candidate, appcast) {
  return entry.version === candidate.version &&
    (!candidate.appVersion || entry.appVersion === candidate.appVersion) &&
    (!candidate.packageVersion || entry.packageVersion === candidate.packageVersion) &&
    (appcast ? (!candidate.etag || entry.sparkleSignature === candidate.etag) :
      candidate.msix || candidate.storePackageFullName ? sameDelivery(entry,candidate) :
        entry.upstreamUrl === candidate.url) &&
    (!candidate.expectedSizeBytes || entry.sizeBytes === candidate.expectedSizeBytes) &&
    (!candidate.expectedSha256 || entry.sha256 === candidate.expectedSha256);
}

// A legacy object without both version identities cannot authorize a
// rewrite. A proven revision may supersede its label under a different
// immutable key and attachment name, leaving the original object intact.
function replacesLegacyLabel(entry, revision) {
  return entry.version === revision.version && revision.version === revision.appVersion &&
    revision.packageVersion && revision.packageVersion !== revision.version &&
    (!entry.appVersion || !entry.packageVersion) &&
    (entry.packageVersion ?? entry.msixPackageVersion) !== revision.packageVersion &&
    entry.objectKey && entry.fileName &&
    entry.objectKey !== revision.objectKey && entry.fileName !== revision.fileName;
}

async function syncCandidate(target, candidate, snapshots, { dryRun, outDir, maxBytes, fetchImpl, allowLocalTest }) {
  const slotKey = slotOf(target);
  let { fileName, objectKey, releaseTag } = buildCanonicalArtifactNames(target, candidate.version, candidate.url);
  let evidence;
  try {
    evidence = packageMetadata({
      ...target, version:candidate.version, fileName, objectKey,
      appVersion:candidate.appVersion, packageVersion:candidate.packageVersion,
      packageFormat:candidate.packageFormat,
    });
  } catch {
    throw new IntegrityError("Inconsistent package evidence for " + slotKey);
  }
  // Rebuilt packages may share an application label. Do not overwrite
  // the old immutable mirror object when publishing a distinct revision.
  if (evidence.packageVersion && evidence.appVersion && evidence.packageVersion !== candidate.version) {
    const suffix = "-pkg-" + evidence.packageVersion.replace(/[^A-Za-z0-9._-]/g, "-");
    fileName = fileName.replace(/(?=\.[^.]+$|$)/, suffix);
    objectKey = sanitizeObjectKey(objectKey.slice(0,objectKey.lastIndexOf("/")+1) + fileName);
  }
  const fields = {
    id: target.id, kind: target.kind, platform: target.platform, version: candidate.version,
    installerKind: target.installerKind, fileName, objectKey, releaseTag, ...evidence,
  };
  if (dryRun) return { ...fields, upstreamUrl: candidate.url, dryRun: true };
  const localPath = path.join(outDir, ...objectKey.split("/"));
  const published = snapshots.find(entry => {
    const previous = entry.packageVersion ?? entry.msixPackageVersion;
    if (entry.objectKey === objectKey || (entry.fileName === fileName && entry.releaseTag === releaseTag)) return true;
    return entry.version === candidate.version && !replacesLegacyLabel(entry, fields) &&
      (!previous || !evidence.packageVersion || previous === evidence.packageVersion);
  });
  if (candidate.allowTrustedDeliveryHttp && !candidate.expectedSha256 && !candidate.expectedSha1Base64) {
    throw new IntegrityError("Refusing unverified HTTP delivery download without digest for " + slotKey);
  }
  const downloaded = await downloadAndHashFile(candidate.url, localPath, {
    fetchImpl, allowLocalTest, maxBytes, msix: candidate.msix,
    allowTrustedDeliveryHttp: candidate.allowTrustedDeliveryHttp, deliveryOnly: candidate.deliveryOnly,
    validate: result => validateDownload(result, candidate, slotKey, published),
  });
  return {
    ...fields, localPath, sizeBytes: downloaded.sizeBytes, sha256: downloaded.sha256,
    upstreamUrl: downloaded.finalUrl,
    ...(candidate.msix ? { msixPackageVersion: candidate.msix.packageVersion, etag: candidate.msix.etag } : {}),
    ...(candidate.msixPackageVersion ? { msixPackageVersion: candidate.msixPackageVersion } : {}),
    ...(candidate.storePackageFullName && {storePackageFullName: candidate.storePackageFullName,
      storeSha1Base64: downloaded.sha1Base64}),
    ...(target.strategy === "sparkle-appcast" && candidate.etag ? { sparkleSignature: candidate.etag } : {}),
    ...(candidate.releaseNotesUrl ? { releaseNotesUrl: candidate.releaseNotesUrl } : {}),
    ...(target.systemProductId ? { systemProductId: target.systemProductId } : {}),
    ...(target.binaryName ? { binaryName: target.binaryName } : {}),
    ...(target.id === "claude-code-runtime" && target.claudeCodeRelease
      ? { claudeCodeRelease: target.claudeCodeRelease } : {}),
    syncedAt: new Date().toISOString().replace(/\.\d{3}Z$/, "Z"),
  };
}

export async function runProbeCycle({
  config, previousState = { entries: {} }, outDir, dryRun = false, filterId = "", filterPlatform = "",
  fetchImpl, allowLocalTest = false,
}) {
  const entries = { ...(previousState?.entries || {}) };
  const history = { ...(previousState?.history || {}) };
  const limit = config.desktopVersionLimit ?? DESKTOP_LIMIT;
  const maxBytes = config.maxInstallerBytes ?? DEFAULT_MAX_INSTALLER_BYTES;
  if (!Number.isSafeInteger(limit) || limit < 1 || limit > DESKTOP_LIMIT) {
    throw new Error("desktopVersionLimit must be an integer between 1 and 5.");
  }
  const changed = [];
  const unchanged = [];
  const skipped = [];
  const failed = [];
  const failures = [];
  const options = { dryRun, outDir, maxBytes, fetchImpl, allowLocalTest };
  for (const target of config.targets || []) {
    const { id, platform } = target;
    if (target.enabled === false) {
      skipped.push({ id, platform, reason: "disabled" });
      continue;
    }
    if ((filterId && id !== filterId) || (filterPlatform && platform !== filterPlatform)) continue;
    const slotKey = slotOf(target);
    const prev = entries[slotKey];
    const desktop = target.kind === "desktop";
    const appcast = desktop && target.strategy === "sparkle-appcast";
    const snapshots = desktop ? [prev, ...(history[slotKey] ?? [])].filter(Boolean) : [];
    const updates = [];
    try {
      const candidates = appcast ? await sparkleCandidates(target, options) : [await resolveUpstreamCandidate(target, options)];
      for (const candidate of candidates) {
        if (desktop && !isStableVersion(candidate.version)) {
          skipped.push({ id, platform, reason: "not-stable" });
          continue;
        }
        if (appcast) {
          const best = stableHistory([...updates, ...snapshots], limit);
          if (best.length === limit && compareVersions(candidate.version, best.at(-1).version) < 0) break;
        }
        // A temporary feed outage must not relabel a previously identified package.
        const store = candidate.msix || candidate.storePackageFullName;
        const retained = store && snapshots.find(item => sameDelivery(item,candidate));
        if (retained && candidate.version === candidate.packageVersion) {
          candidate.version = retained.version;
          if (retained.appVersion) candidate.appVersion=retained.appVersion;
          else if (candidate.version!==candidate.packageVersion) {
            // The legacy receipt pins the same package and ETag, but has
            // no separate application label. Wait for renewed feed evidence.
            unchanged.push({slotKey, version:retained.version, sha256:retained.sha256});
            continue;
          }
        }
        // A known newer build of this exact application already occupies
        // its history slot. Do not redownload a displaced CDN revision.
        if (candidate.packageVersion && snapshots.some(item =>
          (candidate.appVersion ? compareVersions(item.appVersion,candidate.appVersion) === 0 :
            store && item === prev) &&
          compareVersions(item.packageVersion ?? item.msixPackageVersion,candidate.packageVersion) === 1)) {
          skipped.push({id, platform, reason:"superseded-package-revision"});
          continue;
        }
        const known = (appcast || store ? snapshots : [prev]).find(item => item && matchesCandidate(item, candidate, appcast));
        if (known) {
          unchanged.push({ slotKey, version: known.version, sha256: known.sha256 });
          continue;
        }
        let update;
        try {
          update = await syncCandidate(target, candidate, snapshots, options);
        } catch (error) {
          // A revoked old URL must not invalidate the newest package. Never
          // downgrade the active slot on a failed probe of the newest item.
          if (!appcast || candidate === candidates[0] || ![404, 410].includes(error.status)) throw error;
          failed.push({ slotKey, version: candidate.version, reason: "archive-unavailable" });
          continue;
        }
        if (dryRun) {
          changed.push({ slotKey, ...update });
          if (appcast && changed.filter(item => item.slotKey === slotKey).length === limit) break;
          continue;
        }
        // A bootstrapper may carry different labels. Only a verified MSIX
        // package number can independently attest a change in release label.
        if (!store && [...updates, ...snapshots].some(item =>
          item.version !== candidate.version && item.sha256.toLowerCase() === update.sha256)) {
          skipped.push({ id, platform, reason: "unchanged-package-different-version" });
          continue;
        }
        updates.push(update);
      }
      if (!updates.length) continue;
      const records = updates.map(({ localPath, ...record }) => record);
      // A cached single-release feed can lag behind an earlier refresh.
      // Rank it alongside authenticated history, just like an appcast.
      // New records go first to retain a verified MSIX label correction.
      const historyRows = snapshots.filter(entry => !records.some(item => replacesLegacyLabel(entry, item)));
      const ranked = desktop ? stableHistory([...records, ...historyRows], limit) : records;
      // The operator may explicitly reselect a pinned direct URL that is
      // already inside this window. Keep that artifact out of its own history.
      if (desktop && target.strategy === "direct-url" && target.sha256 &&
          ranked.includes(records[0]) && snapshots.some(entry => entry.version === records[0].version &&
            entry.sha256.toLowerCase() === records[0].sha256)) {
        ranked.unshift(...ranked.splice(ranked.indexOf(records[0]), 1));
      }
      const current = ranked[0];
      if (desktop && (snapshots.length || ranked.length > 1)) {
        history[slotKey] = ranked.slice(1).map(archiveEntry);
      }
      entries[slotKey] = current;
      for (const [index, item] of updates.entries()) {
        if (ranked.includes(records[index])) changed.push({ slotKey, ...item });
        else skipped.push({ id, platform, reason: "outside-version-window" });
      }
    } catch (error) {
      failures.push(error);
      failed.push({ slotKey, reason: error instanceof IntegrityError ? "integrity" : "upstream-unavailable" });
    }
  }

  // Report transient per-target failures without discarding independent
  // successes. Broken package identity or immutable history still fails CI.
  const integrity = failures.find(error => error instanceof IntegrityError);
  if (integrity) throw integrity;
  if (failures.length && !changed.length && !unchanged.length) throw failures[0];
  return {
    state: {
      schemaVersion: 1, updatedAt: new Date().toISOString().replace(/\.\d{3}Z$/, "Z"), entries, history,
    },
    changed, unchanged, skipped, failed,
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
        failedCount: result.failed.length,
        failed: result.failed,
        changed: result.changed,
      },
      null,
      2,
    ),
  );
}
