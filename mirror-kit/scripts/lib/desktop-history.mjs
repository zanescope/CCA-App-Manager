// SPDX-License-Identifier: AGPL-3.0-only
import { compareVersions, isStableVersion } from "./client-version.mjs";

export const DESKTOP_LIMIT = 5;
export const slotOf = entry => entry.id + ":" + entry.platform;

// Prefer the established label of an identical binary. Codex can expose a
// four-part package number before its application release label is known.
export function stableHistory(entries, limit = DESKTOP_LIMIT) {
  const seen = new Set();
  const releases = [];
  for (const entry of entries) {
    if (!isStableVersion(entry.version)) continue;
    const digest = entry.sha256.toLowerCase();
    if (seen.has(digest)) continue;
    if (releases.some(other => other.version === entry.version)) {
      throw new Error("Conflicting bytes for a published desktop version");
    }
    seen.add(digest);
    releases.push(entry);
  }
  // Partial legacy histories may lack package metadata. Only compare package
  // numbers when all entries have them, keeping the sort transitive.
  const byPackage = releases.every(item => isStableVersion(item.msixPackageVersion));
  releases.sort((a, b) =>
    (byPackage && compareVersions(b.msixPackageVersion, a.msixPackageVersion)) ||
    compareVersions(b.version, a.version));
  const result = [];
  for (const release of releases) {
    if (result.length >= limit) break;
    if (!result.some(other => compareVersions(release.version, other.version) === 0)) result.push(release);
  }
  return result;
}

export function archiveEntry({ upstreamUrl, sources, ...archive }) {
  return archive;
}
