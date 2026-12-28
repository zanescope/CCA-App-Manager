// SPDX-License-Identifier: AGPL-3.0-only
import { compareVersions, isStableVersion, parseVersion } from "./client-version.mjs";

export const DESKTOP_LIMIT = 5;
export const slotOf = entry => entry.id + ":" + entry.platform;
const revision = entry => entry.packageVersion ?? entry.msixPackageVersion;
const sameApp = (a, b) => a.appVersion && b.appVersion && compareVersions(a.appVersion, b.appVersion) === 0;

// Prefer the established label of an identical binary. Codex can expose a
// four-part package number before its application release label is known.
export function stableHistory(entries, limit = DESKTOP_LIMIT) {
  const seen = new Set();
  const releases = [];
  // Prefer proven application evidence over a package-only alias of the
  // exact same bytes. Keep the established order within each group.
  const ordered = [...entries.filter(item => item.appVersion), ...entries.filter(item => !item.appVersion)];
  for (const entry of ordered) {
    if (!isStableVersion(entry.version) ||
        (entry.appVersion !== undefined && !isStableVersion(entry.appVersion)) ||
        (entry.packageVersion !== undefined && !isStableVersion(entry.packageVersion))) continue;
    const digest = entry.sha256.toLowerCase();
    if (seen.has(digest)) continue;
    if (releases.some(other => other.version === entry.version &&
        !(sameApp(other,entry) && other.packageVersion && entry.packageVersion &&
          compareVersions(other.packageVersion,entry.packageVersion) !== 0))) {
      throw new Error("Conflicting bytes for a published desktop version");
    }
    seen.add(digest);
    releases.push(entry);
  }
  // Never compare a package-only row to a known application. An unknown
  // release occupies a spare slot only after all proven app releases.
  const known = releases.filter(item => item.appVersion);
  const unknown = releases.filter(item => !item.appVersion);
  const byPackage = unknown.every(item => isStableVersion(revision(item)));
  const days = new Map(), schemes = new Map();
  if (!byPackage) {
    for (const item of unknown) {
      if (item.id !== "codex-desktop" || !item.platform.startsWith("windows-") ||
          (item.installerKind !== "native-installer" && !item.systemProductId)) continue;
      const { nums } = parseVersion(item.version);
      if (nums.length !== 3 && nums.length !== 4) continue;
      const day = nums[0] + "." + nums[1];
      if (!schemes.has(day)) schemes.set(day, new Set());
      schemes.get(day).add(nums.length);
      days.set(item, day);
    }
  }
  unknown.sort((a, b) => {
    if (byPackage) return compareVersions(revision(b), revision(a)) || compareVersions(b.version, a.version);
    const day = days.get(a);
    if (day && day === days.get(b) && schemes.get(day).size > 1) return 0;
    return compareVersions(b.version, a.version);
  });
  known.sort((a,b) => compareVersions(b.appVersion, a.appVersion) ||
    Number(isStableVersion(revision(b))) - Number(isStableVersion(revision(a))) ||
    compareVersions(revision(b), revision(a)) || 0);
  const result = [];
  for (const release of [...known, ...unknown]) {
    if (result.length >= limit) break;
    if (!result.some(other => sameApp(release, other) ||
        compareVersions(release.version, other.version) === 0)) result.push(release);
  }
  return result;
}

export function archiveEntry({ upstreamUrl, sources, ...archive }) {
  return archive;
}
