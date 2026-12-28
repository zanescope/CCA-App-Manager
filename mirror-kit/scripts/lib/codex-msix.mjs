// SPDX-License-Identifier: AGPL-3.0-only
// OpenAI publishes a rolling, Store-signed offline MSIX for each Windows architecture.
// The update feed and the CDN can legitimately be on different builds.

import { closeResponse, IntegrityError, openUpstream } from "./upstream-http.mjs";

function packageMetadata(response, architecture) {
  const header = name => response.headers.get(name)?.trim();
  const packageVersion = header("x-ms-meta-package_version");
  const sizeBytes = Number(header("content-length"));
  const etag = header("etag");
  if (response.status !== 200 ||
      header("x-ms-meta-package_identity") !== "OpenAI.Codex" ||
      header("x-ms-meta-architecture") !== architecture ||
      !/^\d+(?:\.\d+){3}$/.test(packageVersion ?? "") ||
      packageVersion.split(".").some(value => Number(value) > 65535) ||
      !Number.isSafeInteger(sizeBytes) || sizeBytes <= 0 ||
      !/^"[^"]+"$/.test(etag ?? "")) {
    throw new IntegrityError(`Invalid Codex offline MSIX metadata for ${architecture} (HTTP ${response.status})`);
  }
  return { architecture, packageVersion, sizeBytes, etag };
}

export async function resolveCodexMsix(target, fetchImpl, readVersionFeed) {
  const architecture = /^windows-(x64|arm64)$/.exec(target.platform)?.[1];
  if (target.id !== "codex-desktop" || !architecture ||
      target.url !== `https://persistent.oaistatic.com/codex-app-prod/ChatGPT-${architecture}.msix`) {
    throw new Error("Expected the official Codex offline MSIX URL for the selected Windows platform.");
  }
  const { response } = await openUpstream(target.url, { fetchImpl, method: "HEAD", redirect: "error" });
  await closeResponse(response);
  const msix = packageMetadata(response, architecture);
  let version = msix.packageVersion;
  if (target.versionFeedUrl) {
    try {
      const feed = JSON.parse(await readVersionFeed(target.versionFeedUrl));
      if (feed.packageIdentity === "OpenAI.Codex" && feed.storeProductId === target.systemProductId &&
          feed.buildVersion === msix.packageVersion && /^\d+\.\d+\.\d+$/.test(feed.releaseVersion)) {
        version = feed.releaseVersion;
      }
    } catch {
      // The optional release label is unnecessary when the package version is known.
    }
  }
  return { url: target.url, version, msix, packageVersion: msix.packageVersion, packageFormat: "msix",
    ...(version !== msix.packageVersion && {appVersion:version}),
    expectedSizeBytes: msix.sizeBytes, releaseNotesUrl: target.releaseNotesUrl };
}

export function checkCodexMsixDownload(response, expected) {
  const actual = packageMetadata(response, expected.architecture);
  if (actual.etag !== expected.etag || actual.packageVersion !== expected.packageVersion ||
      actual.sizeBytes !== expected.sizeBytes) {
    // Both responses passed identity and architecture validation. A build
    // rollover between HEAD and GET only invalidates this target's probe.
    throw new Error("Codex offline MSIX changed during download. Retry the probe.");
  }
}
