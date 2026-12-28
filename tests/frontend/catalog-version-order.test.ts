import { expect, test } from "vitest";
import { stableHistory } from "../../mirror-kit/scripts/lib/desktop-history.mjs";
import {
  compareCatalogReleases, projectCatalog, selectClientCatalogEntry, visibleCatalogReleases,
} from "../../src/features/lifecycle/clientUpdates";
import type { CatalogArtifactSummary, FetchedCatalogManifest } from "../../src/shared/ipc";

function row(version: string, digit: string, appVersion?: string, packageVersion?: string): CatalogArtifactSummary {
  return {
    id: "codex-desktop", platform: "windows-x64", kind: "desktop", version,
    appVersion, packageVersion, installerKind: "native-installer", sha256: digit.repeat(64), sizeBytes: 10,
    actions: { native: false, portable: true, store: true }, binaryName: null, releaseNotesUrl: null, sources: [],
  };
}

function manifest(apps: CatalogArtifactSummary[]): FetchedCatalogManifest {
  return { apps, publishedAt: "2026-12-28", manifestSource: "fixture", rawCatalog: JSON.stringify(apps),
    manifestSha256: "a".repeat(64), pinned: true };
}

test("multiple package revisions occupy one application slot and the newest one wins", () => {
  const latest = row("26.1218.2800.0", "a", "26.1218.42000", "26.1218.2800.0");
  const older = row("26.1218.2799.0", "b", "26.1218.42000", "26.1218.2799.0");
  const history = [17, 16, 15, 14, 13].map((d, i) => row("26.12" + d + ".1200.0", String(i),
    "26.12" + d + ".41000", "26.12" + d + ".1200.0"));
  const entries = [older, ...history, latest];
  const source = manifest(entries);
  const result = projectCatalog(source);
  expect(result.apps).toEqual([latest, ...history.slice(0, 4)]);
  expect(result.apps).toEqual(stableHistory(entries));
  expect(result.rawCatalog).toBe(source.rawCatalog);
  expect(result.manifestSha256).toBe(source.manifestSha256);
  expect(selectClientCatalogEntry("codex", source, "windows-x64")).toBe(latest);
});

test("an entire mixed day keeps the publisher order, even with a larger counter on a later row", () => {
  const entries = [
    row("26.1218.31111", "a"),
    row("26.1218.1234.0", "b"),
    row("26.1218.44444", "c"),
    row("26.1218.7777.0", "d"),
    row("26.1216.7777.0", "e"),
  ];
  const before = [...entries];
  expect(compareCatalogReleases(entries[0], entries[1])).toBe(0);
  expect(compareCatalogReleases(entries[1], entries[2])).toBe(0);
  expect(compareCatalogReleases(entries[0], entries[2])).toBe(0);
  expect(visibleCatalogReleases([...entries].sort(compareCatalogReleases))).toEqual(stableHistory(entries));
  expect(selectClientCatalogEntry("codex", manifest(entries), "windows-x64", "system")).toBe(entries[0]);
  expect(entries).toEqual(before);
});

test("known application ranks fill known slots without promoting an unknown app by package revision", () => {
  const newer = row("26.1218.1000.0", "a", "26.1218.42000", "26.1218.1000.0");
  const packageOnly = row("26.1218.9000.0", "b", undefined, "26.1218.9000.0");
  const older = row("26.1218.8000.0", "c", "26.1218.40000", "26.1218.8000.0");
  const entries = [older, packageOnly, newer];
  expect(visibleCatalogReleases(entries)).toEqual(stableHistory(entries));
  expect(selectClientCatalogEntry("codex", manifest(entries), "windows-x64", "system")).toBe(newer);
  expect(selectClientCatalogEntry("codex", manifest([packageOnly]), "windows-x64", "system")).toBe(packageOnly);
});

test("a homogeneous day still compares its counters and filters unstable labels before the cap", () => {
  const entries = [row("26.1218.11111", "1"), row("26.1218.22222", "2"),
    row("26.1219.100.0-rc.1", "3", "26.1219.20000", "26.1219.100.0")];
  expect(visibleCatalogReleases(entries)).toEqual([entries[1], entries[0]]);
  expect(selectClientCatalogEntry("codex", manifest(entries), "windows-x64", "portable")).toBe(entries[1]);
});

test("known applications keep priority over package-only rows when the two version orders diverge", () => {
  const recent = row("26.1218.2000.0", "a", "26.1218.50000", "26.1218.2000.0");
  const unknown = row("26.1218.3000.0", "b", undefined, "26.1218.3000.0");
  const previous = row("26.1218.5000.0", "c", "26.1218.40000", "26.1218.5000.0");
  const raw = manifest([recent, unknown, previous]);
  expect(projectCatalog(raw).apps).toEqual([recent, previous, unknown]);
  expect(visibleCatalogReleases(projectCatalog(raw).apps)).toEqual([recent, previous, unknown]);
  expect(selectClientCatalogEntry("codex", raw, "windows-x64", "system")).toBe(recent);
});
