import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import frozen from "../fixtures/client_version_governance.json";
import * as ipc from "../../src/shared/ipc";
import { useLifecycle, type LifecycleController } from "../../src/features/lifecycle/useLifecycle";
import { useCatalogReplacement, type CatalogReplacement } from "../../src/features/lifecycle/useCatalogReplacement";

vi.mock("../../src/shared/ipc");
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
const appId = "codex-desktop";
const origin = "https://example.invalid";
const item = {
  id: appId, kind: "desktop", platform: "windows-x64", version: frozen.codexTarget.packageVersion,
  ...frozen.codexTarget, packageFormat: "msix", sizeBytes: 111, sha256: "c".repeat(64),
  actions: { store: true, portable: true, native: false }, installerKind: "native-installer",
  sources: [{ url: origin + "/fixture.msix", host: "example.invalid", priority: 1, kind: "mirror" }],
} as ipc.CatalogArtifactSummary;
function installed(row: Record<string, unknown>) {
  const evidence = {
    app: "codex", channel: "store", active: true, track: "system", installKind: "msix-store",
    installRoot: "C:/fixture/MSIX", instanceId: "fixture", evidence: "known", appSource: "asar", packageSource: "appx",
    ...row,
  };
  return {
    os: "windows", arch: "x86_64", clientVersions: [evidence], codexInstallOptions: [evidence],
    codexMsixAppVersion: row.appVersion, codexMsixPackageVersion: row.packageVersion, codexMsixInstallRoot: evidence.installRoot,
    codex: { ...evidence, detected: true }, claude: { detected: false }, antigravity: { detected: false },
  } as unknown as ipc.AllAppsScanReport;
}
let data: ipc.AllAppsScanReport;
let lifecycle: LifecycleController, flow: CatalogReplacement, root: ReturnType<typeof createRoot>;
const notify = vi.fn();
function Harness() {
  lifecycle = useLifecycle({
    onStatus: notify, getStatusGeneration: () => 0, clearOwnedStatus: vi.fn(), refreshAuditLogs: async () => {},
  });
  flow = useCatalogReplacement("codex", lifecycle);
  return null;
}
const download = (entry = item) => ({
  ...entry, appId, fileName: "fixture.msix", verifiedPath: "cache", exportedPath: "verified-download",
  msixPackageVersion: frozen.codexTarget.packageVersion, msixAppVersion: frozen.codexTarget.appVersion,
}) as ipc.CatalogDownloadResult;
async function load(row: Record<string, unknown>, entry = item) {
  data = installed(row);
  vi.mocked(ipc.fetchCatalogManifest).mockResolvedValue({
    publishedAt: "2026-12-28", pinned: true, manifestSource: origin, apps: [entry],
    rawCatalog: JSON.stringify({ apps: [entry] }), manifestSha256: "f".repeat(64),
  });
  await act(async () => root.render(<Harness />));
  await act(async () => { await lifecycle.handleCheckClientUpdates(); });
}
beforeEach(() => {
  vi.resetAllMocks();
  localStorage.clear();
  root = createRoot(document.createElement("div"));
  vi.mocked(ipc.scanAllApps).mockImplementation(async () => data);
  vi.mocked(ipc.listManagedInstallations).mockResolvedValue([]);
  vi.mocked(ipc.getConfigHealth).mockResolvedValue({} as ipc.ConfigHealthReport);
  vi.mocked(ipc.listCachedCatalogArtifacts).mockResolvedValue([]);
  vi.mocked(ipc.getCatalogReplacement).mockResolvedValue(null);
  vi.mocked(ipc.discardCatalogReplacement).mockResolvedValue(true);
  vi.mocked(ipc.downloadAndStageCatalogArtifact).mockResolvedValue(download());
});
afterEach(async () => {
  await act(async () => root.unmount());
  localStorage.clear();
});

test.each(frozen.codexTransitions.filter(sample => sample.decision !== "upgrade"))(
  "$decision cannot become a normal install or an automatic target", async sample => {
    await load(sample);
    const allowed = ["same", "downgrade", "package-revision"].includes(sample.decision);
    expect(flow.choices(item, "system")).toEqual(allowed ? ["store"] : []);
    expect(lifecycle.confirmCatalogTarget(item, "system")).toBe(false);
    await act(async () => lifecycle.handleOneClickInstallClient("codex"));
    expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
    expect(ipc.importLocalCodexArchive).not.toHaveBeenCalled();
  },
);

test("the actual package and application must both be newer before a normal Store update", async () => {
  await load(frozen.codexTransitions[0]);
  vi.mocked(ipc.upgradeCodexMsixStore).mockResolvedValue({ method: "mirror-msix-appx", summary: "OK" } as ipc.CodexStoreUpgradeResult);
  await act(async () => lifecycle.handleOneClickInstallClient("codex"));
  expect(ipc.upgradeCodexMsixStore).toHaveBeenCalledWith(expect.objectContaining({
    expectedInstallRoot: data.codex.installRoot, expectedSha256: item.sha256, catalogVersion: item.version,
  }));
  expect(ipc.confirmCatalogReplacement).not.toHaveBeenCalled();
});

test("a package-only label is inspection-only until the user reviews the verified application version", async () => {
  const unknown = { ...item, appVersion: undefined, packageVersion: undefined, packageFormat: undefined };
  await load(frozen.codexTransitions[0], unknown);
  vi.mocked(ipc.downloadAndStageCatalogArtifact).mockResolvedValue(download(unknown));
  expect(lifecycle.confirmCatalogTarget(unknown, "system")).toBe(false);
  await act(async () => lifecycle.handleOneClickInstallClient("codex"));
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
  const { rawCatalog, manifestSha256 } = lifecycle.fetchedCatalog!;
  await act(async () => { await lifecycle.handleDownloadCatalogArtifact({
    appId, version: unknown.version, platform: unknown.platform, catalog: rawCatalog, manifestSha256,
    selectedSourceUrl: unknown.sources[0].url,
  }); });
  expect(lifecycle.clientUpdates.byClient.codex.decision.kind).toBe("upgrade");
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
});

test("a revision-only update cannot be reinterpreted by the backend as an unapproved downgrade", async () => {
  await load(frozen.codexTransitions[1]);
  vi.mocked(ipc.previewCatalogReplacement).mockResolvedValue({
    app: "codex", track: "store", fromVersion: "3", toVersion: "2", downgrade: true,
    requiresL1: false, snapshot: null, confirmation: "stale",
  });
  await act(async () => flow.start(item, "system", "store"));
  expect(ipc.previewCatalogReplacement).toHaveBeenCalledOnce();
  expect(ipc.discardCatalogReplacement).toHaveBeenCalledWith("stale");
  expect(flow.decision).toBeUndefined();
  expect(ipc.confirmCatalogReplacement).not.toHaveBeenCalled();
});

test("an application downgrade to a higher package always requires explicit data-risk consent", async () => {
  const local = frozen.codexTransitions[4];
  await load(local);
  vi.mocked(ipc.previewCatalogReplacement).mockResolvedValue({
    app: "codex", track: "store", fromVersion: local.appVersion!, toVersion: item.appVersion!,
    downgrade: true, requiresL1: false, snapshot: { confirmation: "backup" }, confirmation: "preview",
  } as ipc.ReplacementPreview);
  await act(async () => flow.start(item, "system", "store"));
  expect(ipc.previewCatalogReplacement).toHaveBeenCalledOnce();
  await act(async () => flow.confirm(false, false));
  expect(ipc.confirmCatalogReplacement).not.toHaveBeenCalled();
  await act(async () => flow.confirm(true, false));
  expect(ipc.confirmCatalogReplacement).toHaveBeenCalledExactlyOnceWith({
    confirmation: "preview", confirmed: true, acceptDataRisk: true, confirmL1: false,
  });
});

test.each(["mismatched-package", "shell-as-application", "missing-half", "correct"])(
  "a dual-version preview validates the two identities separately (%s)", async variant => {
    const row = frozen.codexTransitions[3];
    await load(row);
    const review = {
      app: "codex", track: "store", fromVersion: row.appVersion, toVersion: item.appVersion,
      fromPackageVersion: row.packageVersion, toPackageVersion: item.packageVersion,
      downgrade: true, requiresL1: false, snapshot: { confirmation: "snapshot" }, confirmation: "dual",
    };
    if (variant === "mismatched-package") review.toPackageVersion = "26.1209.2769.0";
    if (variant === "missing-half") review.toPackageVersion = undefined;
    if (variant === "shell-as-application") {
      review.fromVersion = review.fromPackageVersion;
      review.toVersion = review.toPackageVersion;
    }
    vi.mocked(ipc.previewCatalogReplacement).mockResolvedValue(review as ipc.ReplacementPreview);
    await act(async () => flow.start(item, "system", "store"));
    expect(ipc.previewCatalogReplacement).toHaveBeenCalledOnce();
    if (variant === "correct") expect(flow.decision?.value.confirmation).toBe("dual");
    else {
      expect(ipc.discardCatalogReplacement).toHaveBeenCalledWith("dual");
      expect(flow.decision).toBeUndefined();
    }
    expect(ipc.confirmCatalogReplacement).not.toHaveBeenCalled();
  });

test("an old Claude snapshot clears only Claude version evidence and preserves unrelated roots", async () => {
  await load(frozen.codexTransitions[0]);
  const codex = data.clientVersions![0];
  data = { ...data, clientVersions: [codex, { ...codex, app: "claude" }] };
  await act(async () => lifecycle.refreshAll(true));
  const install = {
    detected: true, installKind: "official-installer", installRoot: "C:/other", appVersion: "2",
    hasBackup: false, localized: false, portalInstalled: false,
  };
  const old = {
    activeTrack: "official", status: {}, claudeSnapshot: {
      claude: install, claudeInstallOptions: [{ ...install, active: true, track: "official" }],
    },
  } as ipc.ClaudeProtocolApplyResult;
  await act(async () => { expect(lifecycle.applyClaudeSnapshot(old)).toBe(true); });
  expect(lifecycle.scan?.clientVersions).toEqual([codex]);
});

test("a Store pin keeps the wire label and cannot advance after the local app catches up", async () => {
  await load(frozen.codexTransitions[0]);
  await act(async () => { expect(lifecycle.confirmCatalogTarget(item, "system")).toBe(true); });
  expect(lifecycle.catalogTargets.codex?.version).toBe(item.version);
  data = installed(frozen.codexTransitions[1]);
  await act(async () => lifecycle.refreshAll(true));
  expect(lifecycle.catalogTargets.codex?.info?.decision.kind).toBe("package-revision");
  await act(async () => lifecycle.handleOneClickInstallClient("codex"));
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
  expect(ipc.confirmCatalogReplacement).not.toHaveBeenCalled();
});

test("a package-only target never turns a retained cache receipt into downgrade approval", async () => {
  const prior = { ...item, appVersion: undefined, packageVersion: undefined, packageFormat: undefined };
  localStorage.setItem("cca.ui.catalogTarget.v1.windows-x64.codex.system", JSON.stringify({
    id: prior.id, platform: prior.platform, version: prior.version, sha256: prior.sha256, installMode: "system",
  }));
  vi.mocked(ipc.listCachedCatalogArtifacts).mockResolvedValue([{
    sha256: prior.sha256, sizeBytes: prior.sizeBytes, codexStoreVersions: {
      cachedPackageVersion: prior.version, cachedAppVersion: frozen.codexTarget.appVersion,
      installedPackageVersion: null, installedAppVersion: null,
    },
  }]);
  const local = installed(frozen.codexTransitions[4]);
  await load(frozen.codexTransitions[4], prior);
  delete local.clientVersions;
  data = local;
  await act(async () => lifecycle.refreshAll());
  expect(lifecycle.catalogTargets.codex?.version).toBe(prior.version);
  await act(async () => lifecycle.handleOneClickInstallClient("codex"));
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
  expect(ipc.confirmCatalogReplacement).not.toHaveBeenCalled();
});

test("manual update and transfer feedback distinguish application and package identities", async () => {
  await load(frozen.codexTransitions[1]);
  await act(async () => { await lifecycle.handleCheckClientUpdates("codex"); });
  expect(notify.mock.calls.at(-1)?.[0]).toContain("修订");
  const wrong = download(item);
  wrong.msixPackageVersion = "26.1209.2999.0";
  vi.mocked(ipc.downloadAndStageCatalogArtifact).mockResolvedValue(wrong);
  const { rawCatalog, manifestSha256 } = lifecycle.fetchedCatalog!;
  await act(async () => { await lifecycle.handleDownloadCatalogArtifact({
    appId, version: item.version, platform: item.platform, catalog: rawCatalog, manifestSha256,
    selectedSourceUrl: item.sources[0].url,
  }); });
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenLastCalledWith(expect.objectContaining({ version: item.version }));
  expect(notify.mock.calls.at(-1)?.[0]).toContain("MSIX 包 v26.1209.2999.0");
  expect(lifecycle.clientUpdates.byClient.codex.status).toBe("version-mismatch");
});
