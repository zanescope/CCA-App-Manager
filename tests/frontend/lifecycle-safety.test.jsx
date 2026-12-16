import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createHash } from "node:crypto";
import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { useLifecycle } from "../../src/features/lifecycle/useLifecycle";
import { InstallerCatalogSection } from "../../src/features/lifecycle/InstallerCatalogSection";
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
const entry = (id, kind = "native-installer", platform = "windows-x64") => ({
  id: id + "-desktop",
  platform,
  installerKind: kind,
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
  ipc.launchVerifiedInstaller.mockResolvedValue({ waited: true, exitCode: 0 });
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
test("macOS native Codex ZIP should skip Windows portable archive importer", async () => {
  await prepare("macos");
  ipc.fetchCatalogManifest.mockResolvedValue(
    manifest(entry("codex", "native-installer", "macos-arm64")),
  );
  await act(async () => {
    await lifecycle.handleUpdateClient("codex");
  });
  expect(ipc.importLocalCodexArchive).not.toHaveBeenCalled();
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
  ipc.launchVerifiedInstaller.mockResolvedValue({ waited: false });
  ipc.fetchCatalogManifest.mockResolvedValue(
    { ...manifest(entry("claude", "native-installer", "macos-arm64")), pinned },
  );
  ipc.downloadAndStageCatalogArtifact.mockResolvedValue({
    appId: "claude-desktop",
    version: "2.0.0",
    platform: "macos-arm64",
    fileName: "Claude.dmg",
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
  } else {
    expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
  }
});
