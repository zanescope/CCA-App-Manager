import { afterEach, beforeEach, expect, test, vi } from "vitest";
import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { BusyProvider } from "../../src/shared/BusyButton";
import { FlavorProvider } from "../../src/app/FlavorContext";
import { InstallerCatalogSection } from "../../src/features/lifecycle/InstallerCatalogSection";
import { useLifecycle } from "../../src/features/lifecycle/useLifecycle";
import * as ipc from "../../src/shared/ipc";

vi.mock("../../src/shared/ipc");
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

let root;
let container;

beforeEach(() => {
  vi.resetAllMocks();
  window.localStorage.removeItem("cca.ui.catalogSources.v1");
  window.localStorage.removeItem("cca.ui.selectedCatalogSource.v1");
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  window.localStorage.removeItem("cca.ui.catalogSources.v1");
  window.localStorage.removeItem("cca.ui.selectedCatalogSource.v1");
});

function CatalogHarness({ privacyMode = false, onStatus = vi.fn() }) {
  const lifecycle = useLifecycle({
    onStatus,
    getStatusGeneration: () => 0,
    clearOwnedStatus: () => {},
    refreshAuditLogs: async () => {},
  });
  return <InstallerCatalogSection privacyMode={privacyMode} lifecycle={lifecycle} />;
}

test("InstallerCatalogSection makes zero startup network calls, lets users add & switch a CN mirror source, fetches catalog, downloads Codex/Claude/Antigravity, and hands off safely", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: "community", allowCustomEndpoints: true, presets: [] });
  ipc.scanAllApps.mockResolvedValue({
    os: "windows",
    arch: "x86_64",
    codex: { detected: false, cliDetected: false, hasBackup: false, notes: [] },
    claude: { detected: false, cliDetected: false, hasStaleApiKeyHelper: false, hasBackup: false, notes: [] },
    antigravity: { detected: false, cacheDirsFound: 0, hasBackup: false, notes: [] },
  });
  ipc.listManagedInstallations.mockResolvedValue([]);
  ipc.getConfigHealth.mockResolvedValue({
    status: "healthy",
    issueCount: 0,
    pendingTransactionCount: 0,
    issues: [],
    pendingTransactions: [],
  });

  const manifestSha = "a".repeat(64);
  const codexSha = "b".repeat(64);
  const claudeSha = "c".repeat(64);
  const agSha = "d".repeat(64);
  const sampleManifest = {
    manifestSource: "https://mirror.example.cn/https://raw.githubusercontent.com/zanescope/CCA-App-Manager/main/catalog/catalog.json",
    publishedAt: "2026-12-07T00:00:00Z",
    manifestSha256: manifestSha,
    pinned: false,
    rawCatalog: JSON.stringify({ schemaVersion: 1, publishedAt: "2026-12-07T00:00:00Z", apps: [] }),
    apps: [
      {
        id: "codex-desktop",
        kind: "desktop",
        platform: "windows-x64",
        version: "1.5.0",
        installerKind: "portable-zip",
        sizeBytes: 120 * 1024 * 1024,
        sha256: codexSha,
        releaseNotesUrl: null,
        binaryName: null,
        sources: [{ kind: "official", regionHint: "global", priority: 1, host: "example.invalid", url: "https://example.invalid/codex.zip" }],
      },
      {
        id: "claude-desktop",
        kind: "desktop",
        platform: "windows-x64",
        version: "1.2.0",
        installerKind: "native-installer",
        sizeBytes: 110 * 1024 * 1024,
        sha256: claudeSha,
        releaseNotesUrl: null,
        binaryName: null,
        sources: [{ kind: "official", regionHint: "global", priority: 1, host: "example.invalid", url: "https://example.invalid/Claude-Setup.exe" }],
      },
      {
        id: "antigravity-desktop",
        kind: "desktop",
        platform: "windows-x64",
        version: "2.38.0",
        installerKind: "native-installer",
        sizeBytes: 180 * 1024 * 1024,
        sha256: agSha,
        releaseNotesUrl: null,
        binaryName: null,
        sources: [{ kind: "official", regionHint: "global", priority: 1, host: "example.invalid", url: "https://example.invalid/Antigravity.exe" }],
      },
    ],
  };

  ipc.fetchCatalogManifest.mockResolvedValue(sampleManifest);
  ipc.downloadAndStageCatalogArtifact.mockImplementation(async (params) => ({
    appId: params.appId,
    version: params.version,
    platform: params.platform,
    installerKind: params.appId === "codex-desktop" ? "portable-zip" : "native-installer",
    verifiedPath: `C:/state/downloads/${params.appId === "codex-desktop" ? codexSha : claudeSha}.verified`,
    exportedPath: `C:/Users/demo/Downloads/${params.appId}-${params.version}-windows-x64.${params.appId === "codex-desktop" ? "zip" : "exe"}`,
    fileName: `${params.appId}-${params.version}-windows-x64.${params.appId === "codex-desktop" ? "zip" : "exe"}`,
    sourceUrl: "https://mirror.example.cn/https://example.invalid/pkg",
    sizeBytes: 1024,
    sha256: params.appId === "codex-desktop" ? codexSha : claudeSha,
    resumedFromBytes: 0,
  }));
  ipc.revealDownloadedArtifact.mockResolvedValue();
  ipc.importLocalCodexArchive.mockResolvedValue({
    installId: "codex-1",
    installRoot: "C:/Apps/codex",
    detectedVersion: "1.5.0",
    relocalizeStatus: "applied",
    relocalizeDetail: "已导入并完成汉化",
  });

  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <CatalogHarness privacyMode={false} />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );

  // Zero network calls on mount
  expect(ipc.fetchCatalogManifest).not.toHaveBeenCalled();
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
  expect(container.textContent).toContain("切换下载源");
  expect(container.querySelector('[aria-label="选择下载源"]').textContent).toContain("GitHub 官方源");

  // Add a custom CN mirror proxy source
  const addBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "添加自定义源");
  await act(async () => addBtn.click());
  const addBox = container.querySelector('[aria-label="添加自定义下载源"]');
  const inputs = [...addBox.querySelectorAll("input")];
  const setInput = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
  await act(async () => {
    setInput.call(inputs[0], "国内加速代理");
    inputs[0].dispatchEvent(new Event("input", { bubbles: true }));
    setInput.call(inputs[1], "https://mirror.example.cn/");
    inputs[1].dispatchEvent(new Event("input", { bubbles: true }));
  });
  const saveBtn = [...addBox.querySelectorAll("button")].find((b) => b.textContent === "保存并切换至此源");
  await act(async () => saveBtn.click());
  expect(container.querySelector('[aria-label="选择下载源"]').selectedOptions[0].textContent).toBe("国内加速代理");

  // Explicitly fetch manifest through the chosen CN mirror proxy
  const fetchBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "检测并拉取安装包列表");
  await act(async () => fetchBtn.click());
  expect(ipc.fetchCatalogManifest).toHaveBeenCalledWith(
    "https://raw.githubusercontent.com/zanescope/CCA-App-Manager/main/catalog/catalog.json",
    { expectedManifestSha256: null, mirrorPrefix: "https://mirror.example.cn/" },
  );
  expect(container.textContent).toContain("Codex Desktop");
  expect(container.textContent).toContain("Claude Desktop");
  expect(container.textContent).toContain("Antigravity Desktop");

  // Download Codex portable-zip -> exposes one-click "一键导入并汉化" AND "打开所在目录"
  const downloadBtns = [...container.querySelectorAll("button")].filter((b) => b.textContent.includes("下载安装包"));
  expect(downloadBtns).toHaveLength(3);
  await act(async () => downloadBtns[0].click());
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledWith(
    expect.objectContaining({
      appId: "codex-desktop",
      version: "1.5.0",
      platform: "windows-x64",
      mirrorPrefix: "https://mirror.example.cn/",
      exportToDownloads: true,
    }),
  );

  const installCodexBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "一键导入并汉化");
  expect(installCodexBtn).toBeTruthy();
  await act(async () => installCodexBtn.click());
  expect(ipc.importLocalCodexArchive).toHaveBeenCalledWith(
    expect.objectContaining({
      archivePath: `C:/state/downloads/${codexSha}.verified`,
      expectedSha256: codexSha,
    }),
  );

  // Download Claude native-installer -> exposes "打开所在目录" and safe reveal IPC
  await act(async () => downloadBtns[1].click());
  const revealBtns = [...container.querySelectorAll("button")].filter((b) => b.textContent === "打开所在目录");
  expect(revealBtns.length).toBeGreaterThanOrEqual(2);
  await act(async () => revealBtns[1].click());
  expect(ipc.revealDownloadedArtifact).toHaveBeenCalledWith("claude-desktop-1.2.0-windows-x64.exe", claudeSha);
});

test("InstallerCatalogSection respects privacy mode by disabling network fetch and custom source editing", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: "community", allowCustomEndpoints: true, presets: [] });
  ipc.scanAllApps.mockResolvedValue({
    os: "windows",
    arch: "x86_64",
    codex: { detected: false, cliDetected: false, hasBackup: false, notes: [] },
    claude: { detected: false, cliDetected: false, hasStaleApiKeyHelper: false, hasBackup: false, notes: [] },
    antigravity: { detected: false, cacheDirsFound: 0, hasBackup: false, notes: [] },
  });
  ipc.listManagedInstallations.mockResolvedValue([]);
  ipc.getConfigHealth.mockResolvedValue({
    status: "healthy",
    issueCount: 0,
    pendingTransactionCount: 0,
    issues: [],
    pendingTransactions: [],
  });

  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <CatalogHarness privacyMode={true} />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );

  expect(container.textContent).toContain("隐私模式已开启");
  expect(container.querySelector('[aria-label="选择下载源"]').disabled).toBe(true);
  const fetchBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "检测并拉取安装包列表");
  expect(fetchBtn.disabled).toBe(true);
});
