import { expect, test } from "vitest";
import { projectCatalog, selectClientCatalogEntry, visibleCatalogReleases } from "../../src/features/lifecycle/clientUpdates";
import type { CatalogArtifactSummary, FetchedCatalogManifest } from "../../src/shared/ipc";

function catalog(versions: string[], pinned: boolean): FetchedCatalogManifest {
  const apps: CatalogArtifactSummary[] = versions.map((version, i) => ({
    id: "codex-desktop", platform: "windows-x64", kind: "desktop",
    installerKind: "native-installer", version, sizeBytes: 10, sha256: String(i).repeat(64),
    actions: { portable: true, store: true, native: false },
    sources: [], releaseNotesUrl: null, binaryName: null,
  }));
  return { apps, pinned, publishedAt: "2026-12-25", manifestSource: "fixture", rawCatalog: JSON.stringify(apps), manifestSha256: "a".repeat(64) };
}

test.each([true, false])("ordered Codex MSIX and application labels keep the selected package on the same day, pinned %s", pinned => {
  const versions = ["26.1218.5800.0", "26.1218.42000", "26.1218.41000", "26.1217.9100.0", "26.1216.8900.0"];
  const raw = catalog([...versions, "26.1215.1250.0", "26.1219.1-beta.1"], pinned);
  const projected = projectCatalog(raw);
  expect(visibleCatalogReleases(projected.apps).map(row => row.version)).toEqual(versions);
  expect(selectClientCatalogEntry("codex", projected, "windows-x64", "system")?.version).toBe(versions[0]);
  expect(projected.rawCatalog).toBe(raw.rawCatalog);
  expect(projected.manifestSha256).toBe(raw.manifestSha256);
});

test("all three desktop clients use the published rows and preserve short platform histories", () => {
  const source = catalog(["2.10.0", "2.9.0", "2.8.0", "2.7.0", "2.6.0"], false);
  const clients = ["claude", "codex", "antigravity"] as const;
  const apps = clients.flatMap(client => source.apps.map(row => ({
    ...row, id: client + "-desktop", packageFormat: client === "codex" ? "msix" : "exe",
    actions: { store: client === "codex", portable: client === "codex", native: client !== "codex" },
  })));
  apps.push({ ...apps[0], platform: "windows-arm64" });
  const input = { ...source, apps, rawCatalog: JSON.stringify({ apps }) };
  const result = projectCatalog(input);
  expect(result).toBe(input);
  for (const client of clients) {
    expect(selectClientCatalogEntry(client, result, "windows-x64")?.version).toBe("2.10.0");
  }
  expect(result.apps.filter(row => row.platform === "windows-arm64")).toHaveLength(1);
});

test("ambiguous download keys cannot hide an actionable stable release", () => {
  const input = catalog(["3.0", "3.0", "2.9", "2.8", "2.7", "2.6", "2.5"], true);
  const expected = input.apps.slice(2);
  expect(projectCatalog(input).apps).toEqual(expected);
  expect(selectClientCatalogEntry("codex", input, "windows-x64")).toBe(expected[0]);
});
