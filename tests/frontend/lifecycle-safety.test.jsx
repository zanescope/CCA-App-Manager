import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createHash } from "node:crypto";
import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { catalogInstallActions } from "../../src/features/lifecycle/clientUpdates";
import { useLifecycle } from "../../src/features/lifecycle/useLifecycle";
import { InstallerCatalogSection } from "../../src/features/lifecycle/InstallerCatalogSection";
import { detectCurrentPlatform, loadCachedCatalogManifest, loadCustomDownloadSources, LAST_FETCHED_CATALOG_STORAGE_KEY } from "../../src/features/lifecycle/catalogSources";
import * as ipc from "../../src/shared/ipc";
vi.mock("../../src/shared/ipc");
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
let lifecycle, root, notice, container;
function App() {
  lifecycle = useLifecycle({
    onStatus: notice,
    getStatusGeneration: () => 0,
    clearOwnedStatus: () => {},
    refreshAuditLogs: async () => {},
  });
  return <InstallerCatalogSection lifecycle={lifecycle} privacyMode={false} />;
}
const digest = "b".repeat(64);
const downloadOnly = { native: false, store: false, portable: false };
const nativeActions = { ...downloadOnly, native: true };
const msixActions = { native: true, store: true, portable: true };
const portableActions = { ...downloadOnly, portable: true };
const verifiedLaunch = {
  appId: "claude-desktop", status: "verified", expectedVersion: "2.0.0", observedVersion: "2.0.0.0",
  waited: true, exitCode: 0, portableSync: "notRequested", relocalization: "notRequested",
};
const entry = (id, kind = "native-installer", platform = "windows-x64") => ({
  id: id + "-desktop",
  platform,
  installerKind: kind,
  actions: platform !== "windows-x64" ? downloadOnly :
    kind === "portable-zip" ? portableActions : id === "codex" ? msixActions : nativeActions,
  version: "2.0.0",
  sha256: digest,
  sizeBytes: 12,
  kind: "desktop",
  sources: [
    {
      kind: "mirror",
      priority: 1,
      host: "example.invalid",
      url:
        "https://example.invalid/" +
        (id === "claude"
          ? "Claude.exe"
          : kind === "native-installer" && platform.startsWith("windows")
            ? "Codex.msix"
            : "Codex.zip"),
    },
  ],
});
function manifest(...apps) {
  const publishedAt = "2026-12-12T00:00:00Z";
  const rawCatalog = JSON.stringify({ schemaVersion: 1, publishedAt, apps });
  return {
    manifestSource: "https://example.invalid/catalog.json",
    manifestSha256: createHash("sha256").update(rawCatalog).digest("hex"),
    rawCatalog,
    apps,
    publishedAt,
    pinned: false,
  };
}
async function prepare(os = "windows", managed = []) {
  ipc.scanAllApps.mockResolvedValue({
    os,
    arch: os === "macos" ? "aarch64" : "x86_64",
    codex: {
      detected: true,
      installRoot: "C:/active",
      installKind: os === "macos" ? "macos-app" : "portable",
      appVersion: "1.0.0",
    },
    claude: {
      detected: true,
      installRoot: "C:/claude",
      installKind: "native",
      appVersion: "1.0.0",
    },
    antigravity: { detected: false },
  });
  ipc.listManagedInstallations.mockResolvedValue(managed);
  ipc.getConfigHealth.mockResolvedValue({});
  ipc.listCachedCatalogArtifacts.mockResolvedValue([]);
  ipc.upgradeCodexMsixStore.mockResolvedValue({ method: "already-up-to-date" });
  ipc.importLocalCodexArchive.mockResolvedValue({ relocalizeDetail: "OK" });
  ipc.downloadAndStageCatalogArtifact.mockImplementation(async (p) => ({
    ...p,
    sizeBytes: 12,
    actions: os === "macos" ? downloadOnly : p.appId === "claude-desktop" ? nativeActions :
      lifecycle.fetchedCatalog?.apps?.find((item) => item.id === p.appId)?.actions ?? msixActions,
    fileName: p.appId === "claude-desktop" ? "Claude.exe" : "Codex.zip",
    verifiedPath: "staged",
    exportedPath: "export",
    sha256: digest,
  }));
  await act(async () => {
    root.render(<App />);
  });
  expect(lifecycle.scan.os).toBe(os);
}
beforeEach(() => {
  window.localStorage.clear();
  vi.resetAllMocks();
  notice = vi.fn();
  container = document.createElement("div");
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
});
test("cancelling catalog fetch does not switch into Store deployment", async () => {
  await prepare();
  ipc.fetchCatalogManifest.mockRejectedValue({
    code: "operation_cancelled",
    message: "cancelled",
  });
  await act(async () => {
    await lifecycle.handleUpdateClient("codex");
  });
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
});
test.each(["windows", "linux", "macos"])("matches the ARM64 package on %s", (os) => {
  expect(detectCurrentPlatform({ os, arch: "aarch64" })).toBe(os + "-arm64");
});

test("invalid cached entries and damaged custom pins cannot be used", () => {
  localStorage.setItem(LAST_FETCHED_CATALOG_STORAGE_KEY, JSON.stringify({
    sourceId: "custom", manifest: manifest(null),
  }));
  expect(loadCachedCatalogManifest("custom")).toBeNull();
  localStorage.setItem("cca.ui.catalogSources.v1", JSON.stringify([{
    id: "custom", label: "Custom", manifestUrl: "https://example.invalid/catalog.json",
    expectedManifestSha256: "damaged",
  }]));
  expect(loadCustomDownloadSources()).toEqual([]);
});

test("a stale installation prompt does not close the application after a source change", async () => {
  await prepare();
  ipc.fetchCatalogManifest.mockResolvedValue(manifest(entry("claude")));
  ipc.launchVerifiedInstaller.mockRejectedValue({ code: "process_running", message: "Claude.exe" });
  await act(async () => lifecycle.handleUpdateClient("claude"));
  expect(lifecycle.runningProcessPrompt?.client).toBe("claude");
  await act(async () => lifecycle.selectDownloadSource("github-official"));
  await act(async () => lifecycle.confirmCloseAndContinue());
  expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
  expect(ipc.launchVerifiedInstaller).toHaveBeenCalledTimes(1);
});

test.each(["before", "during"])("withdrawing L4 consent %s process shutdown cancels the managed uninstall retry", async (when) => {
  const managed = { appId: "codex", installId: "portable", installRoot: "C:/active", installMethod: "portable-zip" };
  await prepare("windows", [managed]);
  ipc.previewUninstallPlan.mockImplementation(async (installId, effectiveSelection) => ({
    ...managed, installId, effectiveSelection, planDigest: "preview",
    l4ConfirmationRequired: effectiveSelection.includeL4UserData, items: [],
  }));
  ipc.executeUninstallPlan.mockRejectedValue({ code: "process_running", message: "Codex.exe" });
  await act(async () => lifecycle.handlePreviewUninstall("portable"));
  await act(async () => lifecycle.handlePreviewUninstall("portable", { ...lifecycle.uninstallSelection, includeL4UserData: true }));
  await act(async () => lifecycle.handleToggleL4Confirm(true));
  await act(async () => lifecycle.handleExecuteUninstall());
  expect(lifecycle.runningProcessPrompt?.client).toBe("codex");
  if (when === "before") {
    await act(async () => lifecycle.handleCloseUninstallPreview());
  } else {
    ipc.closeAppProcesses.mockImplementationOnce(async () => lifecycle.handleToggleL4Confirm(false));
  }
  await act(async () => lifecycle.confirmCloseAndContinue());
  expect(ipc.closeAppProcesses).toHaveBeenCalledTimes(when === "before" ? 0 : 1);
  expect(ipc.executeUninstallPlan).toHaveBeenCalledTimes(1);
  expect(lifecycle.canConfirmUninstall).toBe(false);
  expect(notice.mock.calls.at(-1)[0]).toContain("卸载");
});

test("a failed download on a previous source cannot replace a current notice", async () => {
  await prepare();
  const app = entry("claude");
  const catalog = manifest(app);
  ipc.fetchCatalogManifest.mockResolvedValue(catalog);
  await act(async () => lifecycle.handleCheckClientUpdates());
  const slow = Promise.withResolvers();
  ipc.downloadAndStageCatalogArtifact.mockReturnValueOnce(slow.promise);
  let pending;
  await act(async () => {
    pending = lifecycle.handleDownloadCatalogArtifact({
      catalog: catalog.rawCatalog, manifestSha256: catalog.manifestSha256,
      appId: app.id, version: app.version, platform: app.platform,
    });
  });
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledTimes(1);
  await act(async () => lifecycle.selectDownloadSource("github-official"));
  notice.mockClear();
  await act(async () => {
    slow.reject({ code: "network", message: "old source failed" });
    await pending;
  });
  expect(notice).not.toHaveBeenCalled();
  expect(lifecycle.busyByClient.claude).toBe(false);
});

test("Store fallback delegates the default product ID to the backend", async () => {
  await prepare();
  ipc.fetchCatalogManifest.mockRejectedValueOnce({ code: "network", message: "offline" });
  await act(async () => lifecycle.handleUpdateClient("codex"));
  expect(ipc.upgradeCodexMsixStore).toHaveBeenCalledWith(expect.objectContaining({
    storeProductId: null, archivePath: null, expectedSha256: null,
  }));
});

test("a superseded network failure cannot launch a Store fallback", async () => {
  await prepare();
  const slow = Promise.withResolvers();
  ipc.fetchCatalogManifest.mockReturnValueOnce(slow.promise)
    .mockResolvedValueOnce(manifest(entry("claude")));
  await act(async () => {
    const install = lifecycle.handleOneClickInstallClient("codex");
    await lifecycle.handleCheckClientUpdates();
    slow.reject({ code: "network", message: "offline" });
    await install;
  });
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
  expect(lifecycle.fetchedCatalog.apps[0].id).toBe("claude-desktop");
});

test("simultaneous installs share the fresh manifest even with an older cache", async () => {
  await prepare();
  ipc.fetchCatalogManifest.mockResolvedValueOnce(manifest(entry("claude")))
    .mockResolvedValue(manifest(entry("claude"), entry("codex")));
  await act(async () => lifecycle.handleCheckClientUpdates());
  ipc.launchVerifiedInstaller.mockResolvedValue({ status: "launched", waited: false });
  await act(async () => {
    await Promise.all(["codex", "claude"].map(client => lifecycle.handleOneClickInstallClient(client)));
  });
  expect(ipc.fetchCatalogManifest).toHaveBeenCalledTimes(2);
  expect(ipc.launchVerifiedInstaller).toHaveBeenCalledTimes(1);
  expect(ipc.upgradeCodexMsixStore).toHaveBeenCalledTimes(1);
});

test("a fresh catalog cancels an offline Store retry before closing Codex", async () => {
  await prepare();
  ipc.fetchCatalogManifest.mockRejectedValueOnce({ code: "network", message: "offline" })
    .mockResolvedValueOnce(manifest(entry("codex")));
  ipc.upgradeCodexMsixStore.mockRejectedValueOnce({ code: "process_running", message: "Codex.exe" });
  await act(async () => lifecycle.handleUpdateClient("codex"));
  expect(lifecycle.runningProcessPrompt?.client).toBe("codex");
  await act(async () => lifecycle.handleCheckClientUpdates());
  await act(async () => lifecycle.confirmCloseAndContinue());
  expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
  expect(ipc.upgradeCodexMsixStore).toHaveBeenCalledTimes(1);
});

test("an opaque catalog label cannot displace a versioned desktop release", async () => {
  await prepare();
  ipc.fetchCatalogManifest.mockResolvedValue(manifest(
    { ...entry("claude"), version: "latest" }, entry("claude"),
  ));
  await act(async () => lifecycle.handleCheckClientUpdates());
  expect(lifecycle.clientUpdates.byClient.claude.remoteEntry.version).toBe("2.0.0");
});

test("one-click update uses the just-verified MSIX version without downloading an older package", async () => {
  await prepare();
  ipc.scanAllApps.mockResolvedValue({
    ...lifecycle.scan, codexMsixPackageVersion: "1.0.0.0",
    codex: { ...lifecycle.scan.codex, installKind: "msix-store" },
  });
  await act(async () => lifecycle.refreshAll());
  ipc.fetchCatalogManifest.mockResolvedValue(manifest(entry("codex")));
  ipc.listCachedCatalogArtifacts.mockResolvedValue([{
    sha256: digest, sizeBytes: 12,
    codexStoreVersions: { cachedPackageVersion: "0.9.0.0", installedPackageVersion: "1.0.0.0" },
  }]);
  await act(async () => lifecycle.handleUpdateClient("codex"));
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
});

test("having a backup after restore does not imply the original client was localized", async () => {
  await prepare();
  const before = { ...lifecycle.scan.claude, hasBackup: true, localized: false };
  ipc.scanAllApps.mockResolvedValueOnce({ ...lifecycle.scan, claude: before })
    .mockResolvedValueOnce({ ...lifecycle.scan, claude: { ...before, appVersion: "2.0.0" } });
  await act(async () => lifecycle.refreshAll());
  ipc.fetchCatalogManifest.mockResolvedValue(manifest(entry("claude")));
  ipc.launchVerifiedInstaller.mockResolvedValue(verifiedLaunch);
  await act(async () => lifecycle.handleUpdateClient("claude"));
  expect(notice.mock.calls.at(-1)[0]).toContain("安装完成");
  expect(notice.mock.calls.at(-1)[0]).not.toContain("重新汉化");
});
test("cancelling catalog fetch with prior cache does not start a native installation", async () => {
  await prepare();
  ipc.fetchCatalogManifest.mockResolvedValueOnce(manifest(entry("claude")));
  await act(async () => {
    await lifecycle.handleCheckClientUpdates();
  });
  ipc.fetchCatalogManifest.mockRejectedValue({
    code: "operation_cancelled",
    message: "cancelled",
  });
  await act(async () => {
    await lifecycle.handleUpdateClient("claude");
  });
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
});
test("an exit code alone does not report a successful Claude update", async () => {
  await prepare();
  ipc.fetchCatalogManifest.mockResolvedValue(manifest(entry("claude")));
  ipc.launchVerifiedInstaller.mockResolvedValue({ ...verifiedLaunch, status: "unconfirmed", observedVersion: "1.0.0" });
  await act(async () => {
    await lifecycle.handleUpdateClient("claude");
  });
  expect(lifecycle.scan.claude.appVersion).toBe("1.0.0");
  expect(notice.mock.calls.at(-1)[0]).not.toMatch(/已更新|安装完成/);
});
test("portable update uses active installation, not first in the registry", async () => {
  await prepare(
    "windows",
    ["C:/inactive", "C:/active"].map((installRoot) => ({
      appId: "codex",
      installMethod: "portable-zip",
      installRoot,
    })),
  );
  ipc.fetchCatalogManifest.mockResolvedValue(
    manifest(entry("codex", "portable-zip")),
  );
  await act(async () => {
    await lifecycle.handleUpdateClient("codex");
  });
  expect(ipc.importLocalCodexArchive.mock.calls[0][0].destRoot).toBe(
    "C:/active",
  );
});
test.each(["codex", "antigravity"])("macOS %s ZIP offers manual installation only", async (client) => {
  await prepare("macos");
  ipc.fetchCatalogManifest.mockResolvedValue(
    manifest(entry(client, "native-installer", "macos-arm64")),
  );
  ipc.downloadAndStageCatalogArtifact.mockImplementationOnce(async (p) => ({
    ...p, fileName: client + ".ZIP", actions: downloadOnly, sizeBytes: 12,
    verifiedPath: "staged", exportedPath: "export", sha256: digest,
  }));
  await act(async () => {
    await lifecycle.handleUpdateClient(client);
  });
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalled();
  expect(notice.mock.calls.at(-1)[0]).toMatch(/访达.*应用程序.*手动安装.*重新扫描/);
  expect(ipc.importLocalCodexArchive).not.toHaveBeenCalled();
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
});
test("cancelling artifact transfer is honored", async () => {
  await prepare();
  ipc.fetchCatalogManifest.mockResolvedValue(manifest(entry("codex")));
  ipc.downloadAndStageCatalogArtifact.mockRejectedValue({
    code: "operation_cancelled",
    message: "cancelled",
  });
  await act(async () => {
    await lifecycle.handleUpdateClient("codex");
  });
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
});
test("primary MSIX portable install action must not deploy to Store", async () => {
  await prepare();
  ipc.scanAllApps.mockResolvedValue({
    ...lifecycle.scan,
    codex: { detected: false },
  });
  await act(async () => {
    await lifecycle.refreshAll();
  });
  const msix = { ...entry("codex"), systemProductId: "9PLM9XGG6VKS" };
  ipc.fetchCatalogManifest.mockResolvedValue(manifest(msix));
  ipc.downloadAndStageCatalogArtifact.mockResolvedValue({
    ...msix,
    fileName: "Codex.msix",
    appId: msix.id,
    verifiedPath: "staged",
    exportedPath: "export",
  });
  await act(async () => {
    await lifecycle.handleCheckClientUpdates();
  });
  const btn = [...container.querySelectorAll("button")].find(
    (b) => b.textContent === "下载并安装便携副本",
  );
  expect(btn).toBeTruthy();
  await act(async () => {
    btn.click();
  });
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
  expect(ipc.importLocalCodexArchive).toHaveBeenCalled();
});
test("selecting a new pinned source invalidates previous catalog actions", async () => {
  await prepare();
  ipc.fetchCatalogManifest.mockResolvedValue(manifest(entry("claude")));
  await act(async () => {
    await lifecycle.handleCheckClientUpdates();
  });
  await act(async () => {
    lifecycle.addCustomDownloadSource({
      id: "new",
      label: "B",
      kind: "custom",
      manifestUrl: "https://b.invalid/catalog.json",
      expectedManifestSha256: "c".repeat(64),
    });
  });
  expect(lifecycle.activeDownloadSource.id).toBe("new");
  const old = [...container.querySelectorAll("button")].find(
    (b) => b.textContent === "下载并更新" && !b.disabled,
  );
  if (old)
    await act(async () => {
      old.click();
    });
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
});
test("catalog must not present an older version as an update", async () => {
  await prepare();
  const older = {
    ...entry("claude"),
    version: "0.9.0",
    sha256: "d".repeat(64),
  };
  ipc.fetchCatalogManifest.mockResolvedValue(manifest(older, entry("claude")));
  await act(async () => {
    await lifecycle.handleCheckClientUpdates();
  });
  const row = [...container.querySelectorAll(".catalog-item-card")].find((r) =>
    r.textContent.includes("0.9.0"),
  );
  expect(row).toBeTruthy();
  expect(row.textContent).not.toContain("下载并更新");
});
test("local archive consent does not carry over to unrelated catalog upgrade", async () => {
  await prepare();
  await act(async () => {
    lifecycle.setAcceptUnverifiedUpgrade(true);
  });
  ipc.fetchCatalogManifest.mockResolvedValue(
    manifest(entry("codex", "portable-zip")),
  );
  await act(async () => {
    await lifecycle.handleUpdateClient("codex");
  });
  expect(
    ipc.importLocalCodexArchive.mock.calls[0][0].acceptUnverifiedUpgrade,
  ).toBe(false);
});
test("a matching native version should not start an installer", async () => {
  await prepare();
  ipc.fetchCatalogManifest.mockResolvedValue(
    manifest({ ...entry("claude"), version: "1.0.0" }),
  );
  await act(async () => {
    await lifecycle.handleUpdateClient("claude");
  });
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
});

test("a downloaded portable archive ignores the unrelated manual import form", async () => {
  await prepare();
  await act(async () => {
    lifecycle.setDestRoot("C:/manual");
    lifecycle.setAcceptUnverifiedUpgrade(true);
  });
  await act(async () => {
    await lifecycle.handleImportCodexArchive({
      archivePath: "staged",
      expectedSha256: digest,
    });
  });
  expect(ipc.importLocalCodexArchive).toHaveBeenCalledWith(
    expect.objectContaining({
      destRoot: "C:/active",
      acceptUnverifiedUpgrade: false,
    }),
  );
});
test.each([true, false])("macOS automatic launch follows the verified manifest pin (pinned=%s)", async (pinned) => {
  await prepare("macos");
  ipc.launchVerifiedInstaller.mockResolvedValue({ status: "launched", waited: false, fileName: "Claude.dmg" });
  ipc.fetchCatalogManifest.mockResolvedValue(
    { ...manifest({ ...entry("claude", "native-installer", "macos-arm64"), actions: pinned ? nativeActions : downloadOnly }), pinned },
  );
  ipc.downloadAndStageCatalogArtifact.mockResolvedValue({
    appId: "claude-desktop",
    version: "2.0.0",
    platform: "macos-arm64",
    fileName: "Claude.dmg",
    sizeBytes: 12,
    actions: pinned ? nativeActions : downloadOnly,
    verifiedPath: "staged",
    exportedPath: "export",
    sha256: digest,
  });
  await act(async () => {
    await lifecycle.handleUpdateClient("claude");
  });
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalled();
  if (pinned) {
    expect(ipc.launchVerifiedInstaller).toHaveBeenCalledWith("claude-desktop", "Claude.dmg", digest);
    expect(notice.mock.calls.at(-1)[0]).toMatch(/尚未确认安装.*应用程序.*重新扫描/);
  } else {
    expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
    expect(notice.mock.calls.at(-1)[0]).toContain("手动安装");
  }
});

test.each([
  ["completed", "completed", "未完成", "info"],
  ["failed", "notRequested", "已重新应用汉化增强", "warning"],
  ["completed", "failed", "同步完毕", "warning"],
])("native install feedback reads %s and %s independently of text", async (portableSync, relocalization, note, level) => {
  await prepare();
  ipc.fetchCatalogManifest.mockResolvedValue(manifest(entry("claude")));
  ipc.launchVerifiedInstaller.mockResolvedValue({ ...verifiedLaunch, portableSync, relocalization, portableSyncNote: note });
  await act(async () => lifecycle.handleUpdateClient("claude"));
  const [message, options] = notice.mock.calls.at(-1);
  expect(message).toContain(note);
  expect(message).toContain("v2.0.0.0");
  expect(options.level).toBe(level);
});

test("a reconciled installation reports the observed version without inventing a process exit", async () => {
  await prepare();
  ipc.fetchCatalogManifest.mockResolvedValue(manifest(entry("claude")));
  ipc.launchVerifiedInstaller.mockResolvedValue({ ...verifiedLaunch, status: "reconciled", waited: false, exitCode: null });
  await act(async () => lifecycle.handleUpdateClient("claude"));
  expect(notice.mock.calls.at(-1)[0]).toContain("已核实安装结果");
});

test.each(["up-to-date", "unknown-local-version", "ahead", "no-newer-mirror-package"])(
  "both catalog and downloaded actions respect %s",
  (status) => {
    const app = entry("codex");
    const downloaded = { actions: msixActions, exportedPath: "download" };
    expect(catalogInstallActions(app, status)).toEqual(downloadOnly);
    expect(catalogInstallActions(app, status, downloaded)).toEqual(downloadOnly);
  },
);

test("a prior download cannot enable actions denied by the current catalog", () => {
  const app = { ...entry("codex"), actions: downloadOnly };
  expect(catalogInstallActions(app, "update-available", { actions: msixActions, exportedPath: "download" })).toEqual(downloadOnly);
});

test("a different verified artifact never starts a Store or portable installation", async () => {
  await prepare();
  const app = entry("codex");
  ipc.fetchCatalogManifest.mockResolvedValue(manifest(app));
  ipc.downloadAndStageCatalogArtifact.mockResolvedValue({
    ...app, appId: app.id, sha256: "c".repeat(64), fileName: "Codex.msix", verifiedPath: "other",
  });
  await act(async () => lifecycle.handleUpdateClient("codex"));
  expect(ipc.upgradeCodexMsixStore).not.toHaveBeenCalled();
  expect(ipc.importLocalCodexArchive).not.toHaveBeenCalled();
  expect(notice.mock.calls.at(-1)[0]).toContain("与所选清单条目不一致");
});
