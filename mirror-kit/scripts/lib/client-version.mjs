// SPDX-License-Identifier: AGPL-3.0-only
export function parseVersion(raw) {
  if (typeof raw !== "string" || !raw) return null;
  const match = /^[vV]?(\d+(?:\.\d+)*)(?:-([a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*))?(?:\+[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*)?$/.exec(raw.trim());
  if (!match) return null;
  const [, core, prerelease = null] = match;
  const nums = core.split(".").map((seg) => Number.parseInt(seg, 10));
  if (nums.some((n) => !Number.isSafeInteger(n))) return null;
  return { nums, prerelease };
}

/**
 * Compare two numeric version strings (ignoring leading `v`, `+build` metadata, and trailing `.0`
 * padding such as MSIX 4-part `18.35363.2.0` vs 3-part `18.35363.2`).
 * Returns `-1` when `local < remote`, `0` when equal, `1` when `local > remote`, or `null` if unparseable.
 */
export function compareVersions(local, remote) {
  const a = parseVersion(local);
  const b = parseVersion(remote);
  return a && b ? compareParsedVersions(a, b) : null;
}

export function compareParsedVersions(a, b) {
  const maxLen = Math.max(a.nums.length, b.nums.length);
  for (let i = 0; i < maxLen; i += 1) {
    const na = a.nums[i] ?? 0;
    const nb = b.nums[i] ?? 0;
    if (na < nb) return -1;
    if (na > nb) return 1;
  }
  if (a.prerelease === b.prerelease) return 0;
  if (a.prerelease === null) return 1;
  if (b.prerelease === null) return -1;
  const aParts = a.prerelease.split(".");
  const bParts = b.prerelease.split(".");
  const pLen = Math.max(aParts.length, bParts.length);
  for (let i = 0; i < pLen; i += 1) {
    const sa = aParts[i];
    const sb = bParts[i];
    if (sa === undefined) return -1;
    if (sb === undefined) return 1;
    const aNum = /^\d+$/.test(sa);
    const bNum = /^\d+$/.test(sb);
    if (aNum !== bNum) return aNum ? -1 : 1;
    if (aNum) {
      const x = sa.replace(/^0+/, "");
      const y = sb.replace(/^0+/, "");
      if (x.length !== y.length) return x.length < y.length ? -1 : 1;
      if (x !== y) return x < y ? -1 : 1;
    } else if (sa !== sb) {
      return sa < sb ? -1 : 1;
    }
  }
  return 0;
}

export function isStableVersion(raw) {
  return parseVersion(raw)?.prerelease === null;
}
