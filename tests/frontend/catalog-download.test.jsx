import { afterEach, beforeEach, expect, test, vi } from "vitest";
import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { BusyProvider } from "../../src/shared/BusyButton";
import { FlavorProvider } from "../../src/app/FlavorContext";
import { InstallerCatalogSection } from "../../src/features/lifecycle/InstallerCatalogSection";
import {
  BUILTIN_GITHUB_MIRROR_PROXIES,
  DEFAULT_GITHUB_CATALOG_URL,
  buildDefaultDownloadSources,
  isGitHubHostedUrl,
  resolveStandaloneManifestUrl,
  validateCustomSourceInput,
} from "../../src/features/lifecycle/catalogSources";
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

test("buildDefaultDownloadSources treats flavor mirrorBaseUrls as standalone manifests without proxy concatenation", () => {
  const pin = "e".repeat(64);
  const sources = buildDefaultDownloadSources({
    schemaVersion: 2,
    flavorId: "custom-cn",
    allowCustomEndpoints: false,
    alwaysAllowOfficialSubscription: true,
    allowedEndpointHosts: [],
    defaultPresetId: null,
    presets: [],
    catalogManifestUrl: "https://dl.example.cn/catalog.json",
    catalogVerifySha256: pin,
    mirrorBaseUrls: [
      "https://dl.example.cn",
      "https://backup-mirror.example.cn",
      "https://oss-mirror.example.cn/cca/custom.json",
    ],
    branding: {
      appName: "Demo",
      subtitle: "",
      badgeText: "",
      footerText: "",
      themeAccent: null,
      logoDataUrl: null,
      supportLinks: [],
    },
    clientPortal: null,
  });

  // Deduplicates identical dl.example.cn/catalog.json and keeps independent standalone manifests
  expect(sources).toHaveLength(3);
  expect(sources[0]).toMatchObject({
    id: "flavor-official",
    manifestUrl: "https://dl.example.cn/catalog.json",
    expectedManifestSha256: pin,
    mirrorPrefix: null,
  });
  expect(sources[1]).toMatchObject({
    manifestUrl: "https://backup-mirror.example.cn/catalog.json",
    expectedManifestSha256: pin,
    mirrorPrefix: null,
  });
  expect(sources[2]).toMatchObject({
    manifestUrl: "https://oss-mirror.example.cn/cca/custom.json",
    expectedManifestSha256: pin,
    mirrorPrefix: null,
  });

  expect(resolveStandaloneManifestUrl("https://dl.example.cn")).toBe("https://dl.example.cn/catalog.json");
  expect(resolveStandaloneManifestUrl("https://dl.example.cn/sub")).toBe("https://dl.example.cn/sub/catalog.json");
  expect(isGitHubHostedUrl("https://github.com/org/repo/releases/download/v1/app.msix")).toBe(true);
  expect(isGitHubHostedUrl("https://downloads.claude.ai/releases/Claude.exe")).toBe(false);

  // Community edition ships built-in GitHub official + gh-proxy.com + ghfast.top switchable sources
  const communitySources = buildDefaultDownloadSources(null);
  expect(communitySources.map((s) => s.label)).toEqual([
    "GitHub 官方源",
    "GitHub 镜像 · gh-proxy.com",
    "GitHub 镜像 · ghfast.top",
  ]);
  expect(communitySources[0].manifestUrl).toBe(DEFAULT_GITHUB_CATALOG_URL);
  expect(communitySources[1].mirrorPrefix).toBe(BUILTIN_GITHUB_MIRROR_PROXIES[0].mirrorPrefix);
  expect(communitySources[2].mirrorPrefix).toBe(BUILTIN_GITHUB_MIRROR_PROXIES[1].mirrorPrefix);

  // Proxy prefix validation rejects non-standard explicit ports
  const badPort = validateCustomSourceInput({
    label: "自定义端口代理",
    mode: "mirror-proxy",
    url: "https://proxy.example.cn:8443/",
    sha256: "",
    baseManifestUrl: DEFAULT_GITHUB_CATALOG_URL,
  });
  expect(badPort.ok).toBe(false);
});

test("InstallerCatalogSection supports both standalone self-hosted mirrors and GitHub proxy prefixes with zero startup fetches", async () => {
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
    manifestSource: "https://dl.example.cn/catalog.json",
    publishedAt: "2026-12-08T00:00:00Z",
    manifestSha256: manifestSha,
    pinned: false,
    rawCatalog: JSON.stringify({ schemaVersion: 1, publishedAt: "2026-12-08T00:00:00Z", apps: [] }),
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
        sources: [
          {
            kind: "mirror",
            regionHint: "cn",
            priority: 1,
            host: "dl.example.cn",
            url: "https://dl.example.cn/dl/codex-desktop/1.5.0/windows-x64/codex.zip",
          },
          {
            kind: "mirror",
            regionHint: "global",
            priority: 2,
            host: "github.com",
            url: "https://github.com/example-org/cca-app-mirror/releases/download/codex-desktop-1.5.0/codex.zip",
          },
        ],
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
        sources: [
          {
            kind: "official",
            regionHint: "global",
            priority: 1,
            host: "downloads.claude.ai",
            url: "https://downloads.claude.ai/releases/Claude-Setup.exe",
          },
        ],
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
        sources: [
          {
            kind: "mirror",
            regionHint: "cn",
            priority: 1,
            host: "dl.example.cn",
            url: "https://dl.example.cn/dl/antigravity-desktop/2.38.0/windows-x64/Antigravity.exe",
          },
        ],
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
    sourceUrl: params.selectedSourceUrl,
    sizeBytes: 1024,
    sha256: params.appId === "codex-desktop" ? codexSha : claudeSha,
    resumedFromBytes: 0,
  }));
  ipc.revealDownloadedArtifact.mockResolvedValue();
  ipc.launchVerifiedInstaller.mockImplementation(async (appId, fileName, sha256) => ({
    appId,
    fileName,
    targetPath: `C:/Users/demo/Downloads/${fileName}`,
    sha256,
    launchMode: fileName.endsWith(".msix") ? "system-open" : "direct-exe",
    exitCode: fileName.endsWith(".msix") ? null : 0,
    waited: !fileName.endsWith(".msix"),
  }));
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

  // Zero network calls on mount; built-in dropdown lists GitHub official + gh-proxy.com + ghfast.top
  expect(ipc.fetchCatalogManifest).not.toHaveBeenCalled();
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
  expect(container.textContent).toContain("切换下载源");
  const selectEl = container.querySelector('[aria-label="选择下载源"]');
  expect(selectEl.textContent).toContain("GitHub 官方源");
  expect(selectEl.textContent).toContain("GitHub 镜像 · gh-proxy.com");
  expect(selectEl.textContent).toContain("GitHub 镜像 · ghfast.top");

  const setInput = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;

  // 1) Add a standalone self-hosted R2/Worker mirror (default mode: custom-manifest)
  const addBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "添加自定义源");
  await act(async () => addBtn.click());
  const addBox = container.querySelector('[aria-label="添加自定义下载源"]');
  const inputs = [...addBox.querySelectorAll("input")];
  await act(async () => {
    setInput.call(inputs[0], "自建 R2 镜像");
    inputs[0].dispatchEvent(new Event("input", { bubbles: true }));
    setInput.call(inputs[1], "https://dl.example.cn/");
    inputs[1].dispatchEvent(new Event("input", { bubbles: true }));
  });
  const saveBtn = [...addBox.querySelectorAll("button")].find((b) => b.textContent === "保存并切换至此源");
  await act(async () => saveBtn.click());
  expect(container.querySelector('[aria-label="选择下载源"]').selectedOptions[0].textContent).toBe("自建 R2 镜像");

  // Fetches https://dl.example.cn/catalog.json directly with mirrorPrefix: null
  const fetchBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "检测并拉取安装包列表");
  await act(async () => fetchBtn.click());
  expect(ipc.fetchCatalogManifest).toHaveBeenCalledWith("https://dl.example.cn/catalog.json", {
    expectedManifestSha256: null,
    mirrorPrefix: null,
  });
  expect(container.textContent).toContain("Codex Desktop");
  expect(container.textContent).toContain("Claude Desktop");
  expect(container.textContent).toContain("Antigravity Desktop");

  // Download Codex from CN mirror (priority 1) and hand off to one-click import
  const downloadBtns = [...container.querySelectorAll("button")].filter((b) => b.textContent.includes("下载安装包"));
  expect(downloadBtns).toHaveLength(3);
  await act(async () => downloadBtns[0].click());
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledWith(
    expect.objectContaining({
      appId: "codex-desktop",
      selectedSourceUrl: "https://dl.example.cn/dl/codex-desktop/1.5.0/windows-x64/codex.zip",
      mirrorPrefix: null,
      exportToDownloads: true,
    }),
  );

  const installCodexBtn = [...container.querySelectorAll("button")].find(
    (b) => b.textContent === "一键便携安装并汉化",
  );
  expect(installCodexBtn).toBeTruthy();
  await act(async () => installCodexBtn.click());
  expect(ipc.importLocalCodexArchive).toHaveBeenCalledWith(
    expect.objectContaining({
      archivePath: `C:/state/downloads/${codexSha}.verified`,
      expectedSha256: codexSha,
    }),
  );

  // 2) Add a GitHub proxy prefix source -> prefers GitHub-hosted artifact source and warns on non-GitHub hosts
  const addBtn2 = [...container.querySelectorAll("button")].find((b) => b.textContent === "添加自定义源");
  await act(async () => addBtn2.click());
  const addBox2 = container.querySelector('[aria-label="添加自定义下载源"]');
  const proxyTab = [...addBox2.querySelectorAll("button")].find((b) => b.textContent === "GitHub 代理前缀");
  await act(async () => proxyTab.click());
  const proxyInputs = [...addBox2.querySelectorAll("input")];
  await act(async () => {
    setInput.call(proxyInputs[0], "国内 GitHub 代理");
    proxyInputs[0].dispatchEvent(new Event("input", { bubbles: true }));
    setInput.call(proxyInputs[1], "https://proxy.example.cn/");
    proxyInputs[1].dispatchEvent(new Event("input", { bubbles: true }));
  });
  const saveBtn2 = [...addBox2.querySelectorAll("button")].find((b) => b.textContent === "保存并切换至此源");
  await act(async () => saveBtn2.click());

  // Non-GitHub entries (Claude downloads.claude.ai) display a clear warning under proxy prefix mode
  expect(container.textContent).toContain("当前节点非 GitHub 域名");

  // Codex has both dl.example.cn and github.com -> proxy mode automatically selects github.com!
  const downloadBtnsAfterProxy = [...container.querySelectorAll("button")].filter(
    (b) => b.textContent.includes("下载安装包") || b.textContent.includes("重新下载"),
  );
  await act(async () => downloadBtnsAfterProxy[0].click());
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenLastCalledWith(
    expect.objectContaining({
      appId: "codex-desktop",
      selectedSourceUrl: "https://github.com/example-org/cca-app-mirror/releases/download/codex-desktop-1.5.0/codex.zip",
      mirrorPrefix: "https://proxy.example.cn/",
    }),
  );

  // Download Claude native-installer -> exposes direct installer launch + auto-rescan + safe reveal IPC
  await act(async () => downloadBtnsAfterProxy[1].click());
  const scanCountBeforeLaunch = ipc.scanAllApps.mock.calls.length;
  const launchClaudeBtn = [...container.querySelectorAll("button")].find(
    (b) => b.textContent === "直接运行安装程序",
  );
  expect(launchClaudeBtn).toBeTruthy();
  await act(async () => launchClaudeBtn.click());
  expect(ipc.launchVerifiedInstaller).toHaveBeenCalledWith(
    "claude-desktop",
    "claude-desktop-1.2.0-windows-x64.exe",
    claudeSha,
  );
  expect(ipc.scanAllApps.mock.calls.length).toBeGreaterThan(scanCountBeforeLaunch);

  const revealBtns = [...container.querySelectorAll("button")].filter((b) => b.textContent === "打开所在目录");
  expect(revealBtns.length).toBeGreaterThanOrEqual(2);
  await act(async () => revealBtns[1].click());
  expect(ipc.revealDownloadedArtifact).toHaveBeenCalledWith("claude-desktop-1.2.0-windows-x64.exe", claudeSha);
});

test("InstallerCatalogSection supports Codex MSIX one-click portable install + system install and hides direct launch for other OS", async () => {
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

  const manifestSha = "1".repeat(64);
  const msixSha = "2".repeat(64);
  const dmgSha = "3".repeat(64);
  ipc.fetchCatalogManifest.mockResolvedValue({
    manifestSource: "https://raw.githubusercontent.com/zanescope/cca-app-mirror/main/catalog/catalog.json",
    publishedAt: "2026-12-08T00:00:00Z",
    manifestSha256: manifestSha,
    pinned: false,
    rawCatalog: JSON.stringify({ schemaVersion: 1, publishedAt: "2026-12-08T00:00:00Z", apps: [] }),
    apps: [
      {
        id: "codex-desktop",
        kind: "desktop",
        platform: "windows-x64",
        version: "26.1201.41126",
        installerKind: "native-installer",
        sizeBytes: 727816422,
        sha256: msixSha,
        releaseNotesUrl: null,
        binaryName: null,
        sources: [
          {
            kind: "mirror",
            regionHint: "global",
            priority: 1,
            host: "github.com",
            url: "https://github.com/zanescope/cca-app-mirror/releases/download/codex-desktop-26.1201.41126/Codex-26.1201.41126-windows-x64.msix",
          },
        ],
      },
      {
        id: "claude-desktop",
        kind: "desktop",
        platform: "macos-arm64",
        version: "18.35363.2",
        installerKind: "native-installer",
        sizeBytes: 120000000,
        sha256: dmgSha,
        releaseNotesUrl: null,
        binaryName: null,
        sources: [
          {
            kind: "mirror",
            regionHint: "global",
            priority: 1,
            host: "github.com",
            url: "https://github.com/zanescope/cca-app-mirror/releases/download/claude/Claude.dmg",
          },
        ],
      },
    ],
  });
  ipc.downloadAndStageCatalogArtifact.mockImplementation(async (params) => ({
    appId: params.appId,
    version: params.version,
    platform: params.platform,
    installerKind: "native-installer",
    verifiedPath: `C:/state/downloads/${params.platform === "windows-x64" ? msixSha : dmgSha}.verified`,
    exportedPath: `C:/Users/demo/Downloads/${params.platform === "windows-x64" ? "codex-desktop-26.1201.41126-windows-x64.msix" : "claude-desktop-18.35363.2-macos-arm64.dmg"}`,
    fileName:
      params.platform === "windows-x64"
        ? "codex-desktop-26.1201.41126-windows-x64.msix"
        : "claude-desktop-18.35363.2-macos-arm64.dmg",
    sourceUrl: params.selectedSourceUrl,
    sizeBytes: 1024,
    sha256: params.platform === "windows-x64" ? msixSha : dmgSha,
    resumedFromBytes: 0,
  }));
  ipc.importLocalCodexArchive.mockResolvedValue({
    installId: "codex-msix",
    installRoot: "C:/Apps/codex",
    detectedVersion: "26.1201.41126",
    relocalizeStatus: "applied",
    relocalizeDetail: "已导入 MSIX 并完成汉化",
  });
  ipc.launchVerifiedInstaller.mockResolvedValue({
    appId: "codex-desktop",
    fileName: "codex-desktop-26.1201.41126-windows-x64.msix",
    targetPath: "C:/Users/demo/Downloads/codex-desktop-26.1201.41126-windows-x64.msix",
    sha256: msixSha,
    launchMode: "system-open",
    exitCode: null,
    waited: false,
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

  const fetchBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "检测并拉取安装包列表");
  await act(async () => fetchBtn.click());

  const dlWinBtn = [...container.querySelectorAll("button")].find((b) => b.textContent.includes("下载安装包"));
  await act(async () => dlWinBtn.click());

  // Codex MSIX on Windows offers BOTH one-click portable install AND optional system MSIX install
  const portableBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "一键便携安装并汉化");
  const sysInstallBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "系统安装");
  expect(portableBtn).toBeTruthy();
  expect(sysInstallBtn).toBeTruthy();

  await act(async () => portableBtn.click());
  expect(ipc.importLocalCodexArchive).toHaveBeenCalledWith(
    expect.objectContaining({
      archivePath: `C:/state/downloads/${msixSha}.verified`,
      expectedSha256: msixSha,
    }),
  );

  await act(async () => sysInstallBtn.click());
  expect(ipc.launchVerifiedInstaller).toHaveBeenCalledWith(
    "codex-desktop",
    "codex-desktop-26.1201.41126-windows-x64.msix",
    msixSha,
  );

  // Switch platform to macOS on a Windows host -> direct launch button must NOT appear
  const platformSelect = container.querySelector('[aria-label="目标平台"]');
  await act(async () => {
    platformSelect.value = "macos-arm64";
    platformSelect.dispatchEvent(new Event("change", { bubbles: true }));
  });
  const dlMacBtn = [...container.querySelectorAll("button")].find((b) => b.textContent.includes("下载安装包"));
  await act(async () => dlMacBtn.click());
  expect([...container.querySelectorAll("button")].find((b) => b.textContent === "直接运行安装程序")).toBeFalsy();
  expect(container.textContent).toContain("该安装包属于其他操作系统");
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
