import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { flavorId as defaultFlavorId } from "../../compatibility/policy.json";
import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { BusyProvider } from "../../src/shared/BusyButton";
import { FlavorProvider } from "../../src/app/FlavorContext";
import { InstallerCatalogSection } from "../../src/features/lifecycle/InstallerCatalogSection";
import { LocalizationPage } from "../../src/features/localization/LocalizationPage";
import { WorkbenchHeader } from "../../src/app/WorkbenchHeader";
import { RunningProcessDialog } from "../../src/features/localization/RunningProcessDialog";
import { SidebarAppManagementPage } from "../../src/features/localization/SidebarAppManagementPage";
import {
  BUILTIN_GITHUB_MIRROR_PROXIES,
  DEFAULT_GITHUB_CATALOG_URL,
  LAST_FETCHED_CATALOG_STORAGE_KEY,
  buildDefaultDownloadSources,
  isGitHubHostedUrl,
  resolveStandaloneManifestUrl,
  resolveI18nPackRoute,
  validateCustomSourceInput,
} from "../../src/features/lifecycle/catalogSources";
import {
  compareVersions, evaluateAllClientUpdates, hasNoClientUpdate, normalizePathForCompare,
  selectClientCatalogEntry, selectPreferredSourceUrl,
} from "../../src/features/lifecycle/clientUpdates";
import { useLifecycle } from "../../src/features/lifecycle/useLifecycle";
import versionCases from "../fixtures/client_versions.json";
import * as ipc from "../../src/shared/ipc";

vi.mock("../../src/shared/ipc");
test.each(versionCases)("client version order for %s and %s", (a, b, order) => {
  expect(compareVersions(a, b)).toBe(order);
  expect(compareVersions(b, a)).toBe(order ? -order : order);
});
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

let root;
let container;

beforeEach(() => {
  vi.resetAllMocks();
  window.localStorage.removeItem("cca.ui.catalogSources.v1");
  window.localStorage.removeItem("cca.ui.selectedCatalogSource.v1");
  window.localStorage.removeItem(LAST_FETCHED_CATALOG_STORAGE_KEY);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  window.localStorage.removeItem("cca.ui.catalogSources.v1");
  window.localStorage.removeItem("cca.ui.selectedCatalogSource.v1");
  window.localStorage.removeItem(LAST_FETCHED_CATALOG_STORAGE_KEY);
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

const DOWNLOAD_ONLY = { native: false, portable: false, store: false };
const PORTABLE = { ...DOWNLOAD_ONLY, portable: true };
const NATIVE = { ...DOWNLOAD_ONLY, native: true };
const MSIX = { native: false, portable: true, store: true };

test("catalog keeps source order on priority ties and prefers a numbered release over opaque labels", () => {
  const first = "https://first.example/file";
  const second = "https://second.example/file";
  const git = "https://github.com/example/releases/file";
  const sources = [first, second, git].map((url) => ({ url, priority: 1 }));
  expect(selectPreferredSourceUrl({ sources })).toBe(first);
  expect(selectPreferredSourceUrl({ sources }, "https://proxy.example/")).toBe(git);
  expect(selectPreferredSourceUrl({ sources }, "https://proxy.example/", second)).toBe(second);
  expect(selectPreferredSourceUrl({ sources: [] })).toBeNull();

  const apps = ["latest", "1.0", "2.0", "2.0.0", "1.9"].map((version) => ({
    id: "codex-desktop", kind: "desktop", platform: "windows-x64", version,
  }));
  expect(selectClientCatalogEntry("codex", { apps }, "windows-x64")).toBe(apps[2]);
  expect(normalizePathForCompare(String.raw`\\?\UNC\Share\Apps\Codex`))
    .toBe(normalizePathForCompare("//share/apps/codex/"));
});

test("pack route masks custom names and never proxies a third-party manifest", () => {
  const source = { kind: "custom", label: "私有源代号", mirrorPrefix: "https://proxy.example/" };
  const github = "https://raw.githubusercontent.com/org/project/main/manifest.json";
  const custom = "https://private.example/manifest.json";
  expect(resolveI18nPackRoute(github, source, false)).toEqual({
    mirrorPrefix: source.mirrorPrefix, routeLabel: source.label,
  });
  expect(resolveI18nPackRoute(github, source, true)).toEqual({
    mirrorPrefix: source.mirrorPrefix, routeLabel: "自定义源",
  });
  expect(resolveI18nPackRoute(custom, source, true)).toEqual({
    mirrorPrefix: null, routeLabel: "直连自定义地址",
  });
});

test("buildDefaultDownloadSources treats flavor mirrorBaseUrls as standalone manifests without proxy concatenation", () => {
  const pin = "e".repeat(64);
  const sources = buildDefaultDownloadSources({
    schemaVersion: 1,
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

  // By default, prioritize domestic GitHub mirror before direct GitHub
  const defaultSources = buildDefaultDownloadSources(null);
  expect(defaultSources.map((s) => s.label)).toEqual([
    "国内镜像 · gh-proxy.com",
    "GitHub 直连",
  ]);
  expect(defaultSources[0].mirrorPrefix).toBe(BUILTIN_GITHUB_MIRROR_PROXIES[0].mirrorPrefix);
  expect(defaultSources[1].manifestUrl).toBe(DEFAULT_GITHUB_CATALOG_URL);
  expect(defaultSources[1].mirrorPrefix).toBeNull();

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
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, allowCustomEndpoints: true, presets: [] });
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
        actions: PORTABLE,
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
        actions: NATIVE,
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
        actions: NATIVE,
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
    actions: params.appId === "codex-desktop" ? PORTABLE : NATIVE,
    installerKind: params.appId === "codex-desktop" ? "portable-zip" : "native-installer",
    verifiedPath: `C:/state/downloads/${params.appId === "codex-desktop" ? codexSha : claudeSha}.verified`,
    exportedPath: `C:/Users/demo/Downloads/${params.appId}-${params.version}-windows-x64.${params.appId === "codex-desktop" ? "zip" : "exe"}`,
    fileName: `${params.appId}-${params.version}-windows-x64.${params.appId === "codex-desktop" ? "zip" : "exe"}`,
    sourceUrl: params.selectedSourceUrl,
    sizeBytes: sampleManifest.apps.find((entry) => entry.id === params.appId).sizeBytes,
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
    status: fileName.endsWith(".msix") ? "launched" : "verified",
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

  // Zero network calls on mount; built-in dropdown lists domestic mirrors first then GitHub direct
  expect(ipc.fetchCatalogManifest).not.toHaveBeenCalled();
  expect(ipc.downloadAndStageCatalogArtifact).not.toHaveBeenCalled();
  expect(container.textContent).toContain("下载源设置");
  const selectEl = container.querySelector('[aria-label="选择下载源"]');
  expect(selectEl).toBeTruthy();
  await act(async () => selectEl.click());
  const sourceMenu = selectEl.closest(".custom-select")?.querySelector('[role="listbox"]');
  expect(sourceMenu.textContent).toContain("国内镜像 · gh-proxy.com");
  expect(sourceMenu.textContent).not.toContain("ghfast.top");
  expect(sourceMenu.textContent).toContain("GitHub 直连");
  await act(async () => selectEl.click());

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
  expect(container.querySelector('[aria-label="选择下载源"]').textContent.trim()).toBe("自建 R2 镜像");

  // Fetches https://dl.example.cn/catalog.json directly with mirrorPrefix: null
  const fetchBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "检查更新并拉取列表");
  await act(async () => fetchBtn.click());
  expect(ipc.fetchCatalogManifest).toHaveBeenCalledWith("https://dl.example.cn/catalog.json", {
    expectedManifestSha256: null,
    mirrorPrefix: null,
  });
  expect(container.textContent).toContain("Codex Desktop");
  expect(container.textContent).toContain("Claude Desktop");
  expect(container.textContent).toContain("Antigravity Desktop");

  // Download Codex (2nd card: Claude -> Codex -> Antigravity) from CN mirror (priority 1) via "仅下载" and hand off to one-click import
  const downloadBtns = [...container.querySelectorAll("button")].filter(
    (b) => b.textContent.includes("仅下载") || b.textContent.includes("下载安装包"),
  );
  expect(downloadBtns).toHaveLength(3);
  await act(async () => downloadBtns[1].click());
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledWith(
    expect.objectContaining({
      appId: "codex-desktop",
      selectedSourceUrl: "https://dl.example.cn/dl/codex-desktop/1.5.0/windows-x64/codex.zip",
      mirrorPrefix: null,
      exportToDownloads: true,
    }),
  );

  const installCodexBtn = [...container.querySelectorAll("button")].find(
    (b) => b.textContent === "安装便携副本",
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

  expect(container.querySelector(".catalog-item-card")).toBeNull();
  await act(async () => [...container.querySelectorAll("button")].find((b) => b.textContent === "检查更新并拉取列表").click());
  // Non-GitHub entries (Claude downloads.claude.ai) display a clear warning under proxy prefix mode
  expect(container.textContent).toContain("当前节点非 GitHub 域名");

  // Codex has both dl.example.cn and github.com -> proxy mode automatically selects github.com!
  const downloadBtnsAfterProxy = [...container.querySelectorAll("button")].filter(
    (b) =>
      b.textContent.includes("仅下载") ||
      b.textContent.includes("下载安装包") ||
      b.textContent.includes("重新下载"),
  );
  await act(async () => downloadBtnsAfterProxy[1].click());
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenLastCalledWith(
    expect.objectContaining({
      appId: "codex-desktop",
      selectedSourceUrl: "https://github.com/example-org/cca-app-mirror/releases/download/codex-desktop-1.5.0/codex.zip",
      mirrorPrefix: "https://proxy.example.cn/",
    }),
  );

  // Download Claude native-installer (1st card) -> exposes direct installer launch + auto-rescan + safe reveal IPC
  await act(async () => downloadBtnsAfterProxy[0].click());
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
  await act(async () => revealBtns[0].click());
  expect(ipc.revealDownloadedArtifact).toHaveBeenCalledWith("claude-desktop-1.2.0-windows-x64.exe", claudeSha);
});

test("InstallerCatalogSection defaults to offline MSIX, supports portable opt-in and hides direct launch for other OS", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, allowCustomEndpoints: true, presets: [] });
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
  const msixPackageVersion = "26.1201.5006.0";
  const msixFileName = `codex-desktop-${msixPackageVersion}-windows-x64.msix`;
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
        actions: MSIX,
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
        actions: DOWNLOAD_ONLY,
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
    msixPackageVersion: params.platform === "windows-x64" ? msixPackageVersion : undefined,
    platform: params.platform,
    actions: params.platform === "windows-x64" ? MSIX : DOWNLOAD_ONLY,
    installerKind: "native-installer",
    verifiedPath: `C:/state/downloads/${params.platform === "windows-x64" ? msixSha : dmgSha}.verified`,
    exportedPath: `C:/Users/demo/Downloads/${params.platform === "windows-x64" ? msixFileName : "claude-desktop-18.35363.2-macos-arm64.dmg"}`,
    fileName:
      params.platform === "windows-x64"
        ? msixFileName
        : "claude-desktop-18.35363.2-macos-arm64.dmg",
    sourceUrl: params.selectedSourceUrl,
    sizeBytes: params.platform === "windows-x64" ? 727816422 : 120000000,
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
  ipc.upgradeCodexMsixStore.mockResolvedValue({ method: "mirror-msix-appx", summary: "已安装" });

  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <CatalogHarness privacyMode={false} />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );

  const fetchBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "检查更新并拉取列表");
  await act(async () => fetchBtn.click());

  const dlWinBtn = [...container.querySelectorAll("button")].find(
    (b) => b.textContent.includes("仅下载") || b.textContent.includes("下载安装包"),
  );
  await act(async () => dlWinBtn.click());
  expect(container.textContent).toContain(`v${msixPackageVersion}`);
  expect(container.textContent).not.toContain("v26.1201.41126");

  const chooseVersion = () => container.querySelector('[aria-label="选择 Codex Desktop 安装版本"]');
  const button = label => [...container.querySelectorAll(".installer-version-dialog button")].find(b =>
    b.textContent === label || b.getAttribute("aria-label") === label);
  await act(async () => chooseVersion().click());
  expect(button("官方离线安装").getAttribute("aria-pressed")).toBe("true");
  expect(button("便携安装").getAttribute("aria-pressed")).toBe("false");
  await act(async () => button("安装已下载版本").click());
  expect(ipc.upgradeCodexMsixStore).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
    archivePath: `C:/state/downloads/${msixSha}.verified`,
    expectedSha256: msixSha,
    catalogVersion: "26.1201.41126",
    openStoreOnFallback: false,
    syncPortableIfPresent: false,
  }));
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();
  expect(ipc.importLocalCodexArchive).not.toHaveBeenCalled();
  expect(container.querySelector(".installer-version-dialog")).toBeNull();
  await act(async () => chooseVersion().click());
  await act(async () => button("便携安装").click());
  expect(button("便携安装").getAttribute("aria-pressed")).toBe("true");
  await act(async () => button("安装便携副本").click());
  expect(ipc.importLocalCodexArchive).toHaveBeenCalledWith(
    expect.objectContaining({
      archivePath: `C:/state/downloads/${msixSha}.verified`,
      expectedSha256: msixSha,
      catalogVersion: "26.1201.41126",
      destRoot: undefined,
    }),
  );
  expect(ipc.upgradeCodexMsixStore).toHaveBeenCalledTimes(1);

  // Switch platform to macOS on a Windows host -> direct launch button must NOT appear
  const platformSelect = container.querySelector('[aria-label="目标平台"]');
  await act(async () => platformSelect.click());
  const macOpt = [...platformSelect.closest(".custom-select").querySelectorAll('[role="option"]')].find(
    (o) => o.dataset.value === "macos-arm64",
  );
  await act(async () => macOpt.click());
  const dlMacBtn = [...container.querySelectorAll("button")].find((b) => b.textContent.includes("下载安装包"));
  await act(async () => dlMacBtn.click());
  expect([...container.querySelectorAll("button")].find((b) => b.textContent === "直接运行安装程序")).toBeFalsy();
  expect(container.textContent).toContain("该安装包属于其他操作系统");
});

test("InstallerCatalogSection keeps built-in source fetch unlocked in privacy mode while locking custom source editing and masking custom URLs", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, allowCustomEndpoints: true, presets: [] });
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
  window.localStorage.setItem(
    "cca.ui.catalogSources.v1",
    JSON.stringify([
      {
        id: "custom-secret-1",
        label: "内网私有源",
        kind: "custom",
        manifestUrl: "https://secret-internal.corp.example/catalog.json",
        expectedManifestSha256: null,
        mirrorPrefix: null,
      },
    ]),
  );
  window.localStorage.setItem("cca.ui.selectedCatalogSource.v1", "custom-secret-1");
  const onStatus = vi.fn();

  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <CatalogHarness privacyMode={true} onStatus={onStatus} />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );

  // Built-in source selector & fetch button stay unlocked so fresh installs (default privacyMode=true) can download/install!
  expect(container.querySelector('[aria-label="选择下载源"]').disabled).toBe(false);
  const fetchBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "检查更新并拉取列表");
  expect(fetchBtn.disabled).toBe(false);
  // Adding or deleting custom sources stays locked in privacy mode, and custom private URLs stay masked!
  const addCustomBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "添加自定义源");
  expect(addCustomBtn.disabled).toBe(true);
  expect(container.innerHTML).not.toContain("secret-internal.corp.example");
  expect(container.innerHTML).not.toContain("内网私有源");
  const host = "secret-internal.corp.example";
  const sources = [2, 1].map((priority) => ({
    priority, host, kind: "mirror", url: `https://${host}/dl/${priority}`,
  }));
  ipc.fetchCatalogManifest.mockResolvedValue({
    manifestSource: `https://${host}/catalog.json`, manifestSha256: "e".repeat(64),
    rawCatalog: "{}", apps: [{
      id: "codex-cli", kind: "cli", version: "1.0", platform: "windows-x64", sizeBytes: 10,
      actions: DOWNLOAD_ONLY, installerKind: "cli-binary", sha256: "b".repeat(64), sources,
    }],
  });
  await act(async () => fetchBtn.click());
  expect(ipc.fetchCatalogManifest).toHaveBeenCalled();
  expect(JSON.stringify(onStatus.mock.calls)).not.toContain("内网私有源");
  const nodes = container.querySelector('[aria-label="选择 Codex CLI 节点"]');
  await act(async () => nodes.click());
  expect(container.innerHTML).not.toContain(host);
  const options = nodes.closest(".custom-select").querySelectorAll('[role="option"]');
  expect(options[0].getAttribute("aria-selected")).toBe("true");
  await act(async () => options[1].click());
  ipc.downloadAndStageCatalogArtifact.mockResolvedValue({ appId: "codex-cli", fileName: "codex.exe" });
  const download = [...container.querySelectorAll("button")].find((b) => b.textContent.trim() === "下载安装包");
  await act(async () => download.click());
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledWith(expect.objectContaining({
    selectedSourceUrl: sources[0].url,
  }));
});

test("compareVersions and client update check drive one-click update across LocalizationPage and InstallerCatalogSection", async () => {
  expect(compareVersions("18.35363.2", "18.35363.2.0")).toBe(0);
  expect(compareVersions("v26.1201.41126", "26.1205.100")).toBe(-1);
  expect(compareVersions("2.38.0", "2.0.6")).toBe(1);
  expect(compareVersions("2.38.0-beta.1", "2.38.0")).toBe(-1);
  expect(compareVersions("not-a-ver", "2.38.0")).toBeNull();

  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.reconcileClientCompatibility.mockResolvedValue({
    configured: false, syncEnabled: false, autoRestore: true, changed: false, revision: 0,
    clients: [{ app: "codex", version: "26.1201.10000", localization: "installed", plugin: "unsupported", matchKind: "dynamic" }],
  });
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, allowCustomEndpoints: true, presets: [] });
  ipc.scanAllApps.mockResolvedValue({
    os: "windows",
    arch: "x86_64",
    codex: {
      detected: true,
      installKind: "portable",
      installRoot: "C:/Apps/codex",
      asarPath: "C:/Apps/codex/app/resources/app.asar",
      exePath: "C:/Apps/codex/app/ChatGPT.exe",
      appVersion: "26.1201.10000",
      cliDetected: true,
      hasBackup: true,
      portableRecommended: false,
      notes: [],
    },
    claude: {
      detected: true,
      installKind: "official-installer",
      installRoot: "C:/Apps/Claude",
      appAsarPath: "C:/Apps/Claude/resources/app.asar",
      frontendAsarPath: null,
      exePath: "C:/Apps/Claude/Claude.exe",
      appVersion: "18.35363.2",
      cliDetected: true,
      settingsPath: null,
      hasStaleApiKeyHelper: false,
      hasBackup: true,
      notes: [],
    },
    antigravity: {
      detected: true,
      installKind: "windows-user",
      installRoot: "C:/Programs/Antigravity",
      asarPath: "C:/Programs/Antigravity/resources/app.asar",
      appVersion: "2.37.0",
      cacheDirsFound: 1,
      hasBackup: true,
      notes: [],
    },
  });
  ipc.listManagedInstallations.mockResolvedValue([
    {
      installId: "codex-managed-1",
      appId: "codex",
      kind: "desktop",
      scope: "user",
      installMethod: "portable-zip",
      version: "26.1201.10000",
      artifactSha256: "a".repeat(64),
      installRoot: "C:/Apps/codex",
      ownedShortcuts: [],
      ownedPathEntries: [],
      provenance: { userSuppliedLocal: { source_path: "C:/dl/codex.msix", manifest_sha256: "a".repeat(64) } },
      installedAt: "2026-12-01T00:00:00Z",
      updatedAt: "2026-12-01T00:00:00Z",
    },
  ]);
  ipc.getConfigHealth.mockResolvedValue({
    status: "healthy",
    issueCount: 0,
    pendingTransactionCount: 0,
    issues: [],
    pendingTransactions: [],
  });

  const manifestSha = "9".repeat(64);
  const codexSha = "8".repeat(64);
  const claudeSha = "7".repeat(64);
  const agSha = "6".repeat(64);
  const manifest = {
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
        actions: MSIX,
        installerKind: "native-installer",
        sizeBytes: 727816422,
        sha256: codexSha,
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
        platform: "windows-x64",
        version: "18.35363.2",
        actions: NATIVE,
        installerKind: "native-installer",
        sizeBytes: 289163936,
        sha256: claudeSha,
        releaseNotesUrl: null,
        binaryName: null,
        sources: [
          {
            kind: "mirror",
            regionHint: "global",
            priority: 1,
            host: "github.com",
            url: "https://github.com/zanescope/cca-app-mirror/releases/download/claude-desktop-18.35363.2/Claude-18.35363.2-windows-x64.exe",
          },
        ],
      },
      {
        id: "antigravity-desktop",
        kind: "desktop",
        platform: "windows-x64",
        version: "2.38.0",
        actions: NATIVE,
        installerKind: "native-installer",
        sizeBytes: 173276120,
        sha256: agSha,
        releaseNotesUrl: null,
        binaryName: null,
        sources: [
          {
            kind: "mirror",
            regionHint: "global",
            priority: 1,
            host: "github.com",
            url: "https://github.com/zanescope/cca-app-mirror/releases/download/antigravity-desktop-2.38.0/Antigravity-2.38.0-windows-x64.exe",
          },
        ],
      },
    ],
  };
  ipc.fetchCatalogManifest.mockResolvedValue(manifest);
  ipc.downloadAndStageCatalogArtifact.mockImplementation(async (params) => ({
    appId: params.appId,
    version: params.version,
    platform: params.platform,
    actions: params.appId === "codex-desktop" ? MSIX : NATIVE,
    installerKind: "native-installer",
    verifiedPath: `C:/state/downloads/${params.appId === "codex-desktop" ? codexSha : agSha}.verified`,
    exportedPath: `C:/Users/demo/Downloads/${params.appId}-${params.version}-windows-x64.${params.appId === "codex-desktop" ? "msix" : "exe"}`,
    fileName: `${params.appId}-${params.version}-windows-x64.${params.appId === "codex-desktop" ? "msix" : "exe"}`,
    sourceUrl: params.selectedSourceUrl,
    sizeBytes: params.appId === "codex-desktop" ? 727816422 : 173276120,
    sha256: params.appId === "codex-desktop" ? codexSha : agSha,
    resumedFromBytes: 0,
  }));
  ipc.upgradeCodexMsixStore.mockResolvedValue({
    method: "mirror-msix-appx",
    beforeVersion: "26.1101.0",
    afterVersion: "26.1201.41126",
    beforePackageVersion: "26.1101.0.0",
    afterPackageVersion: "26.1201.5006.0",
    storeInstallRoot: "C:/Program Files/WindowsApps/OpenAI.Codex_26.1201.5006.0_x64__2p2nqsd0c76g0",
    mirrorSkippedReason: null,
    portableSynced: false,
    portableInstallRoot: null,
    relocalizeStatus: null,
    summary: "已离线安装 Codex v26.1201.41126，原有便携副本已保留。",
  });
  ipc.launchVerifiedInstaller.mockResolvedValue({
    appId: "antigravity-desktop",
    fileName: "antigravity-desktop-2.38.0-windows-x64.exe",
    targetPath: "C:/Users/demo/Downloads/antigravity-desktop-2.38.0-windows-x64.exe",
    sha256: agSha,
    launchMode: "direct-exe",
    exitCode: 0,
    waited: true, status: "verified", expectedVersion: "2.38.0", observedVersion: "2.38.0",
  });

  const noopActions = {
    asarPreview: null,
    activePacks: null,
    handleInspectAsar: vi.fn(),
    handleBackup: vi.fn(),
    handleRestore: vi.fn(),
    handleLocalizeCodex: vi.fn(),
    handleLocalizeClaude: vi.fn(),
    handleLocalizeAntigravity: vi.fn(),
    handleLaunchCodexPortable: vi.fn(),
    handleRefreshActivePacks: vi.fn(),
    handleSyncRemotePacks: vi.fn(),
    handleClearOverridePacks: vi.fn(),
    handleApplyClaudeCodeStatusline: vi.fn(),
    handleRemoveClaudeCodeStatusline: vi.fn(),
    handleApplyClaudeInProcessPortal: vi.fn(),
    handleRemoveClaudeInProcessPortal: vi.fn(),
    handleApplyAntigravityInProcessPortal: vi.fn(),
    handleRemoveAntigravityInProcessPortal: vi.fn(),
    handleRecoverPending: vi.fn(),
    handleResolveBlocked: vi.fn(),
  };

  function UpdateHarness() {
    const lifecycle = useLifecycle({
      onStatus: vi.fn(),
      getStatusGeneration: () => 0,
      clearOwnedStatus: () => {},
      refreshAuditLogs: async () => {},
    });
    return (
      <>
        <LocalizationPage
          scan={lifecycle.scan}
          privacyMode={false}
          actions={noopActions}
          lifecycle={lifecycle}
          handleCodexPortableClone={lifecycle.handleCodexPortableClone}
          handleClaudePortableClone={lifecycle.handleClaudePortableClone}
        />
        <InstallerCatalogSection privacyMode={false} lifecycle={lifecycle} />
      </>
    );
  }

  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <UpdateHarness />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );

  // Default focused client (Claude) shows local version right away
  expect(container.textContent).toContain("v18.35363.2");

  // Trigger check update from Step 1 — defaults to domestic mirror gh-proxy.com
  const checkBtn = [...container.querySelectorAll("button")].find((b) => b.textContent.trim() === "检查更新");
  expect(checkBtn).toBeTruthy();
  await act(async () => checkBtn.click());
  expect(ipc.fetchCatalogManifest).toHaveBeenCalledWith(DEFAULT_GITHUB_CATALOG_URL, {
    expectedManifestSha256: null,
    mirrorPrefix: "https://gh-proxy.com/",
  });

  // Claude is up-to-date
  expect(container.querySelector(".step-summary").textContent).toContain("暂无更新");
  const claudeCard = [...container.querySelectorAll(".catalog-item-card")].find(
    (card) => card.textContent.includes("Claude Desktop"),
  );
  expect(claudeCard.textContent).toContain("当前版本已安装");
  expect(claudeCard.textContent).not.toContain("下载并更新");

  // The Store package version is only available after the verified MSIX is inspected.
  const codexTab = container.querySelector('[data-client-switch="codex"]');
  await act(async () => codexTab.click());
  expect(container.textContent).toContain("MSIX 版本待校验");
  expect(container.textContent).not.toContain("v26.1201.41126 可用");

  // Only the portable copy exists. The default system action is a first install.
  const codexInstallBtn = [...container.querySelectorAll("button")].find((b) =>
    b.textContent.trim() === "一键下载并安装",
  );
  expect(codexInstallBtn).toBeTruthy();
  expect(codexInstallBtn.textContent).not.toContain("26.1201.41126");
  await act(async () => codexInstallBtn.click());
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledWith(
    expect.objectContaining({
      appId: "codex-desktop",
      version: "26.1201.41126",
      mirrorPrefix: "https://gh-proxy.com/",
      exportToDownloads: true,
    }),
  );
  expect(ipc.upgradeCodexMsixStore).toHaveBeenCalledWith(
    expect.objectContaining({
      archivePath: `C:/state/downloads/${codexSha}.verified`,
      expectedSha256: codexSha,
      catalogVersion: "26.1201.41126",
      syncPortableIfPresent: false,
      autoRelocalize: false,
      openStoreOnFallback: false,
    }),
  );

  // Switch to Antigravity tab and click one-click update -> downloads verified .exe and launches official installer!
  const agTab = container.querySelector('[data-client-switch="antigravity"]');
  await act(async () => agTab.click());
  const agUpdateBtn = [...container.querySelectorAll("button")].find((b) =>
    b.textContent.trim() === "一键更新",
  );
  expect(agUpdateBtn).toBeTruthy();
  expect(agUpdateBtn.textContent).not.toContain("2.38.0");
  await act(async () => agUpdateBtn.click());
  expect(ipc.launchVerifiedInstaller).toHaveBeenCalledWith(
    "antigravity-desktop",
    "antigravity-desktop-2.38.0-windows-x64.exe",
    agSha,
  );

  // Sanity-check pure evaluator summary directly
  const summary = evaluateAllClientUpdates(
    {
      os: "windows",
      arch: "x86_64",
      codex: { detected: true, appVersion: "26.1201.41126", hasBackup: false },
      claude: { detected: true, appVersion: "18.35363.2", hasBackup: false },
      antigravity: { detected: true, appVersion: "2.39.0", hasBackup: false },
    },
    manifest,
    "windows-x64",
  );
  expect(summary.availableCount).toBe(0);
  expect(summary.byClient.codex.status).toBe("up-to-date");
  expect(summary.byClient.claude.status).toBe("up-to-date");
  expect(summary.byClient.antigravity.status).toBe("ahead");
  expect(Object.values(summary.byClient).every((item) => hasNoClientUpdate(item.status))).toBe(true);
  expect(hasNoClientUpdate("unchecked")).toBe(false);
  expect(hasNoClientUpdate("not-installed")).toBe(false);
});

test("Step 1 downloads in privacy mode and leaves an unpinned macOS installer for manual review", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, allowCustomEndpoints: true, presets: [] });
  ipc.scanAllApps.mockResolvedValue({
    os: "macos",
    arch: "aarch64",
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
  const claudeSha = "7".repeat(64);
  ipc.fetchCatalogManifest.mockResolvedValue({
    manifestSource: DEFAULT_GITHUB_CATALOG_URL,
    publishedAt: "2026-12-08T00:00:00Z",
    manifestSha256: "9".repeat(64),
    pinned: false,
    rawCatalog: "{}",
    apps: [
      {
        id: "claude-desktop",
        kind: "desktop",
        platform: "macos-arm64",
        version: "1.2.3",
        actions: DOWNLOAD_ONLY,
        installerKind: "native-installer",
        sizeBytes: 100 * 1024 * 1024,
        sha256: claudeSha,
        releaseNotesUrl: null,
        binaryName: null,
        sources: [
          {
            kind: "mirror",
            regionHint: "global",
            priority: 1,
            host: "github.com",
            url: "https://github.com/zanescope/cca-app-mirror/releases/download/claude-desktop-1.2.3/Claude-1.2.3-macos-arm64.dmg",
          },
        ],
      },
    ],
  });
  ipc.downloadAndStageCatalogArtifact.mockResolvedValue({
    appId: "claude-desktop",
    version: "1.2.3",
    platform: "macos-arm64",
    actions: DOWNLOAD_ONLY,
    installerKind: "native-installer",
    verifiedPath: `/tmp/downloads/${claudeSha}.verified`,
    exportedPath: "/Users/demo/Downloads/Claude-1.2.3-macos-arm64.dmg",
    fileName: "Claude-1.2.3-macos-arm64.dmg",
    sourceUrl: "https://github.com/zanescope/cca-app-mirror/releases/download/claude-desktop-1.2.3/Claude-1.2.3-macos-arm64.dmg",
    sizeBytes: 1024,
    sha256: claudeSha,
    resumedFromBytes: 0,
  });
  ipc.launchVerifiedInstaller.mockResolvedValue({
    appId: "claude-desktop",
    fileName: "Claude-1.2.3-macos-arm64.dmg",
    targetPath: "/Users/demo/Downloads/Claude-1.2.3-macos-arm64.dmg",
    sha256: claudeSha,
    launchMode: "system-open",
    exitCode: null,
    waited: false, status: "launched",
  });

  const noopActions = {
    asarPreview: null,
    activePacks: null,
    handleInspectAsar: vi.fn(),
    handleBackup: vi.fn(),
    handleRestore: vi.fn(),
    handleLocalizeCodex: vi.fn(),
    handleLocalizeClaude: vi.fn(),
    handleLocalizeAntigravity: vi.fn(),
    handleLaunchCodexPortable: vi.fn(),
    handleRefreshActivePacks: vi.fn(),
    handleSyncRemotePacks: vi.fn(),
    handleClearOverridePacks: vi.fn(),
    handleApplyClaudeCodeStatusline: vi.fn(),
    handleRemoveClaudeCodeStatusline: vi.fn(),
    handleApplyClaudeInProcessPortal: vi.fn(),
    handleRemoveClaudeInProcessPortal: vi.fn(),
    handleApplyAntigravityInProcessPortal: vi.fn(),
    handleRemoveAntigravityInProcessPortal: vi.fn(),
    handleRecoverPending: vi.fn(),
    handleResolveBlocked: vi.fn(),
  };

  function FreshInstallHarness() {
    const lifecycle = useLifecycle({
      onStatus: vi.fn(),
      getStatusGeneration: () => 0,
      clearOwnedStatus: () => {},
      refreshAuditLogs: async () => {},
    });
    return (
      <>
        <WorkbenchHeader
          scanning={Boolean(lifecycle.scanning)}
          onRescan={async () => {}}
        />
        <LocalizationPage
          scan={lifecycle.scan}
          privacyMode={true}
          actions={noopActions}
          lifecycle={lifecycle}
        />
      </>
    );
  }

  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <FreshInstallHarness />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );

  const installBtn = [...container.querySelectorAll("button")].find((b) =>
    b.textContent.includes("一键下载并安装"),
  );
  expect(installBtn).toBeTruthy();
  expect(installBtn.disabled).toBe(false);
  await act(async () => installBtn.click());
  expect(ipc.fetchCatalogManifest).toHaveBeenCalledWith(DEFAULT_GITHUB_CATALOG_URL, {
    expectedManifestSha256: null,
    mirrorPrefix: "https://gh-proxy.com/",
  });
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledWith(
    expect.objectContaining({
      appId: "claude-desktop",
      platform: "macos-arm64",
      exportToDownloads: true,
    }),
  );
  expect(ipc.launchVerifiedInstaller).not.toHaveBeenCalled();

  // Route switcher sits in the right action group after 打开应用 (pure text, no icon) and switches cleanly
  const actionGroup = container.querySelector(".client-well-wrap .client-action-group");
  expect(actionGroup).toBeTruthy();
  const groupButtons = [...actionGroup.querySelectorAll("button")];
  expect(groupButtons.map((b) => b.textContent?.trim())).toEqual(["打开应用", "切换线路"]);
  expect(groupButtons.every((b) => b.querySelector("svg") === null)).toBe(true);

  const switchBtn = actionGroup.querySelector('button[aria-label="切换下载线路"]');
  expect(switchBtn).toBeTruthy();
  await act(async () => switchBtn.click());
  expect(container.querySelector(".source-picker-popover")).toBeNull();
  const routeMenu = container.querySelector('[role="menu"][aria-label="切换下载线路"]');
  expect(routeMenu).toBeTruthy();
  const routeItems = [...routeMenu.querySelectorAll('[role="menuitemradio"]')];
  expect(routeItems.map((el) => el.textContent?.trim())).toEqual([
    "自动选择 · 失败时切换",
    "国内镜像 · gh-proxy.com",
    "GitHub 直连",
  ]);
  expect(routeItems[0].getAttribute("aria-checked")).toBe("true");
  await act(async () => routeItems[2].click());
  expect(container.querySelector('[role="menu"][aria-label="切换下载线路"]')).toBeNull();
  expect(switchBtn.getAttribute("title")).toBe("切换下载线路（当前：GitHub 直连）");
});

test("Codex one-click update opens RunningProcessDialog on process_running, closes Codex, and retries install without re-downloading", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, allowCustomEndpoints: true, presets: [] });
  ipc.scanAllApps.mockResolvedValue({
    os: "windows",
    arch: "x86_64",
    codex: {
      detected: true,
      installKind: "portable",
      installRoot: "C:/Apps/codex",
      asarPath: "C:/Apps/codex/resources/app.asar",
      appVersion: "26.1201.41126",
      hasBackup: false,
      localized: false,
      cliDetected: false,
      portableRecommended: false,
      notes: [],
    },
    claude: { detected: false, cliDetected: false, hasStaleApiKeyHelper: false, hasBackup: false, notes: [] },
    antigravity: { detected: false, cacheDirsFound: 0, hasBackup: false, notes: [] },
  });
  ipc.listManagedInstallations.mockResolvedValue([
    {
      installId: "codex-1",
      appId: "codex",
      installMethod: "portable-zip",
      installRoot: "C:/Apps/codex",
    },
  ]);
  ipc.getConfigHealth.mockResolvedValue({ status: "healthy", issues: [], pendingTransactions: [], blockedTransactions: [] });

  const codexSha = "a".repeat(64);
  const manifestSha = "b".repeat(64);
  ipc.fetchCatalogManifest.mockResolvedValue({
    manifestSource: DEFAULT_GITHUB_CATALOG_URL,
    publishedAt: "2026-12-11T00:00:00Z",
    manifestSha256: manifestSha,
    pinned: false,
    rawCatalog: "{}",
    apps: [
      {
        id: "codex-desktop",
        kind: "desktop",
        platform: "windows-x64",
        version: "26.1209.21055",
        actions: PORTABLE,
        installerKind: "portable-zip",
        sizeBytes: 1024,
        sha256: codexSha,
        releaseNotesUrl: null,
        binaryName: null,
        sources: [{ kind: "mirror", regionHint: "global", priority: 1, host: "github.com", url: "https://github.com/zanescope/cca-app-mirror/releases/download/v1/Codex.msix" }],
      },
    ],
  });
  ipc.downloadAndStageCatalogArtifact.mockResolvedValue({
    appId: "codex-desktop",
    version: "26.1209.21055",
    platform: "windows-x64",
    actions: PORTABLE,
    installerKind: "portable-zip",
    verifiedPath: `C:/state/downloads/${codexSha}.verified`,
    exportedPath: "C:/Downloads/Codex.msix",
    fileName: "Codex.msix",
    sourceUrl: "https://github.com/zanescope/cca-app-mirror/releases/download/v1/Codex.msix",
    sizeBytes: 1024,
    sha256: codexSha,
    resumedFromBytes: 0,
  });
  ipc.importLocalCodexArchive
    .mockRejectedValueOnce({
      code: "process_running",
      message: "检测到目标进程正在运行（Codex.exe），当前均为后台无窗口进程（可能驻留在系统托盘或后台服务），请先完全退出应用后再执行操作。",
    })
    .mockResolvedValueOnce({
      relocalizeDetail: "已更新 Codex 到 v26.1209.21055 并完成汉化。",
    });
  ipc.closeAppProcesses.mockResolvedValue({
    app: "codex",
    closedProcesses: ["Codex.exe"],
    remainingProcesses: [],
    alreadyStopped: false,
    usedForce: false,
    guidance: "",
  });

  const statuses = [];
  function UpdateProcessHarness() {
    const lifecycle = useLifecycle({
      onStatus: (msg) => statuses.push(msg),
      getStatusGeneration: () => 0,
      clearOwnedStatus: () => {},
      refreshAuditLogs: async () => {},
    });
    return (
      <>
        <LocalizationPage
          scan={lifecycle.scan}
          privacyMode={false}
          actions={{}}
          lifecycle={lifecycle}
          selectedClient="codex"
        />
        <RunningProcessDialog
          prompt={lifecycle.runningProcessPrompt}
          onConfirm={lifecycle.confirmCloseAndContinue}
          onCancel={lifecycle.dismissRunningProcessPrompt}
        />
      </>
    );
  }

  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <UpdateProcessHarness />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );

  // Trigger check updates first so Codex shows 一键更新
  const checkBtn = [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === "检查更新");
  await act(async () => checkBtn.click());
  const updateBtn = [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === "一键更新");
  expect(updateBtn).toBeTruthy();
  await act(async () => updateBtn.click());

  // ProcessRunning MUST open the confirmation modal instead of showing a failure toast!
  expect(statuses.some((m) => m.includes("下载并安装失败"))).toBe(false);
  const dialog = container.querySelector('[role="alertdialog"]');
  expect(dialog).toBeTruthy();
  expect(dialog.textContent).toContain("Codex 仍有后台进程运行");
  expect(dialog.textContent).toContain("Codex.exe");
  const confirmBtn = [...dialog.querySelectorAll("button")].find((b) => b.textContent?.trim() === "关闭并继续更新");
  expect(confirmBtn).toBeTruthy();

  await act(async () => confirmBtn.click());

  // Closes Codex, retries importLocalCodexArchive directly without re-downloading, and reports success!
  expect(ipc.closeAppProcesses).toHaveBeenCalledWith("codex", "C:/Apps/codex");
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledTimes(1);
  expect(ipc.importLocalCodexArchive).toHaveBeenCalledTimes(2);
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
  expect(statuses[statuses.length - 1]).toContain("已更新 Codex 到 v26.1209.21055");
});

test.each([
  { scenario: "a portable update", installerKind: "portable-zip", cachedPackageVersion: null },
  { scenario: "the installed Store package with a newer directory label", installerKind: "native-installer", cachedPackageVersion: "26.1209.2770.0" },
  { scenario: "a genuinely newer Store package", installerKind: "native-installer", cachedPackageVersion: "26.1209.4107.0" },
  {
    scenario: "a new artifact digest with the same directory label",
    installerKind: "native-installer",
    cachedPackageVersion: "26.1209.2770.0",
    hasNewDigest: true,
  },
])("reopening checks $scenario without startup network calls", async ({ installerKind, cachedPackageVersion, hasNewDigest }) => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, allowCustomEndpoints: true, presets: [] });
  const codexSha = "c".repeat(64);
  const manifestSha = "d".repeat(64);
  const isStore = installerKind === "native-installer";
  const catalogVersion = isStore ? "26.1209.32027" : "26.1209.21055";
  const savedManifest = {
    manifestSource: DEFAULT_GITHUB_CATALOG_URL,
    publishedAt: "2026-12-11T00:00:00Z",
    manifestSha256: manifestSha,
    pinned: false,
    rawCatalog: "{}",
    apps: [
      {
        id: "codex-desktop",
        kind: "desktop",
        platform: "windows-x64",
        version: catalogVersion,
        actions: isStore ? MSIX : PORTABLE,
        installerKind,
        sizeBytes: 727000000,
        sha256: codexSha,
        releaseNotesUrl: null,
        binaryName: null,
        sources: [{ kind: "mirror", regionHint: "global", priority: 1, host: "github.com", url: "https://github.com/zanescope/cca-app-mirror/releases/download/v1/Codex.msix" }],
      },
    ],
  };
  window.localStorage.setItem(
    LAST_FETCHED_CATALOG_STORAGE_KEY,
    JSON.stringify({ sourceId: "github-mirror-gh-proxy", manifest: savedManifest }),
  );
  ipc.scanAllApps.mockResolvedValue({
    os: "windows",
    arch: "x86_64",
    codexMsixPackageVersion: isStore ? "26.1209.2770.0" : undefined,
    codex: {
      detected: true,
      installKind: isStore ? "msix-store" : "portable",
      installRoot: "C:/Apps/codex",
      asarPath: "C:/Apps/codex/resources/app.asar",
      appVersion: isStore ? "26.1209.22210" : "26.1201.41126",
      hasBackup: false,
      localized: false,
      cliDetected: false,
      portableRecommended: false,
      notes: [],
    },
    claude: { detected: false, cliDetected: false, hasStaleApiKeyHelper: false, hasBackup: false, notes: [] },
    antigravity: { detected: false, cacheDirsFound: 0, hasBackup: false, notes: [] },
  });
  ipc.listManagedInstallations.mockResolvedValue([]);
  ipc.getConfigHealth.mockResolvedValue({ status: "healthy", issues: [], pendingTransactions: [], blockedTransactions: [] });
  ipc.listCachedCatalogArtifacts.mockResolvedValue([
    {
      sha256: hasNewDigest ? "9".repeat(64) : codexSha,
      sizeBytes: 727000000,
      ...(cachedPackageVersion && {
        codexStoreVersions: {
          cachedPackageVersion,
          installedPackageVersion: "26.1209.2770.0",
          installedAppVersion: "26.1209.22210",
        },
      }),
    },
  ]);

  function RestartHarness({ sidebar = false }) {
    const lifecycle = useLifecycle({
      onStatus: () => {},
      getStatusGeneration: () => 0,
      clearOwnedStatus: () => {},
      refreshAuditLogs: async () => {},
    });
    if (sidebar) {
      return (
        <SidebarAppManagementPage
          scan={lifecycle.scan}
          privacyMode={false}
          actions={{}}
          lifecycle={lifecycle}
          selectedClient="codex"
          handleCodexPortableClone={lifecycle.handleCodexPortableClone}
        />
      );
    }
    return (
      <LocalizationPage
        scan={lifecycle.scan}
        privacyMode={false}
        actions={{}}
        lifecycle={lifecycle}
        selectedClient="codex"
      />
    );
  }

  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <RestartHarness />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );

  expect(ipc.fetchCatalogManifest).not.toHaveBeenCalled();
  expect(ipc.listCachedCatalogArtifacts).toHaveBeenCalledWith(isStore ? codexSha : undefined);
  const updateBtn = [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === "一键更新");
  if (isStore) expect(container.textContent).not.toContain("v26.1209.32027");
  if (cachedPackageVersion === "26.1209.2770.0" && !hasNewDigest) {
    expect(container.textContent).toContain("已安装 v26.1209.2770.0 · 暂无更新");
    expect(updateBtn).toBeUndefined();

    await act(async () => root.render(
      <FlavorProvider><BusyProvider><RestartHarness sidebar /></BusyProvider></FlavorProvider>,
    ));
    expect(container.querySelector('[data-client-switch="codex"] .switcher-meta').textContent).toContain("暂无更新");
    const heroLabels = [...container.querySelectorAll(".client-hero-row .status-badge")]
      .map((badge) => badge.textContent.trim());
    expect(heroLabels).toContain("暂无更新");
  } else {
    expect(container.textContent).toContain(
      hasNewDigest ? "MSIX 版本待校验" : `v${cachedPackageVersion ?? catalogVersion} 已下载`,
    );
    expect(updateBtn).toBeTruthy();
    expect(updateBtn.getAttribute("title")).toContain(hasNewDigest ? "刷新安装包清单" : "本地已缓存");
  }
});

test("Windows Codex one-click update refreshes the catalog and deploys only the chosen verified offline MSIX", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, allowCustomEndpoints: true, presets: [] });
  const events = [];
  let scanCount = 0;
  ipc.scanAllApps.mockImplementation(async () => {
    scanCount += 1;
    events.push(`scan:${scanCount}`);
    const upgraded = scanCount >= 2;
    return {
      os: "windows",
      arch: "x86_64",
      codexMsixPackageVersion: upgraded ? "26.1209.2433.0" : "26.1201.5006.0",
      codex: {
        detected: true,
        installKind: "msix-store",
        installRoot: upgraded
          ? "C:/Program Files/WindowsApps/OpenAI.Codex_26.1209.2433.0_x64__2p2nqsd0c76g0"
          : "C:/Program Files/WindowsApps/OpenAI.Codex_26.1201.5006.0_x64__2p2nqsd0c76g0",
        asarPath: upgraded
          ? "C:/Program Files/WindowsApps/OpenAI.Codex_26.1209.2433.0_x64__2p2nqsd0c76g0/app/resources/app.asar"
          : "C:/Program Files/WindowsApps/OpenAI.Codex_26.1201.5006.0_x64__2p2nqsd0c76g0/app/resources/app.asar",
        appVersion: upgraded ? "26.1209.21633" : "26.1201.41126",
        hasBackup: false,
        localized: false,
        cliDetected: false,
        portableRecommended: true,
        notes: [],
      },
      claude: { detected: false, cliDetected: false, hasStaleApiKeyHelper: false, hasBackup: false, notes: [] },
      antigravity: { detected: false, cacheDirsFound: 0, hasBackup: false, notes: [] },
    };
  });
  ipc.listManagedInstallations.mockResolvedValue([]);
  ipc.listCachedCatalogArtifacts.mockResolvedValue([]);
  ipc.getConfigHealth.mockResolvedValue({ status: "healthy", issues: [], pendingTransactions: [], blockedTransactions: [] });

  const codexSha = "e".repeat(64);
  const manifestSha = "f".repeat(64);
  const initialManifest = {
    manifestSource: DEFAULT_GITHUB_CATALOG_URL,
    publishedAt: "2026-12-11T00:00:00Z",
    manifestSha256: manifestSha,
    pinned: false,
    rawCatalog: "{}",
    apps: [
      {
        id: "codex-desktop",
        kind: "desktop",
        platform: "windows-x64",
        version: "26.1209.21633",
        actions: MSIX,
        installerKind: "native-installer",
        systemProductId: "9PLM9XGG6VKS",
        sizeBytes: 727000000,
        sha256: codexSha,
        releaseNotesUrl: null,
        binaryName: null,
        sources: [{ kind: "mirror", regionHint: "global", priority: 1, host: "github.com", url: "https://github.com/zanescope/cca-app-mirror/releases/download/v1/Codex.msix" }],
      },
    ],
  };
  const latestApps = [{ ...initialManifest.apps[0], sha256: "a".repeat(64) }];
  const latestManifest = {
    ...initialManifest,
    manifestSha256: "b".repeat(64),
    rawCatalog: JSON.stringify({ apps: latestApps }),
    apps: latestApps,
  };
  ipc.fetchCatalogManifest.mockResolvedValueOnce(initialManifest).mockResolvedValueOnce(latestManifest);
  ipc.downloadAndStageCatalogArtifact.mockResolvedValueOnce({
    ...latestApps[0], appId: "codex-desktop", verifiedPath: "C:/state/codex.verified",
    fileName: "Codex.msix", msixPackageVersion: "26.1209.2433.0",
  });
  ipc.upgradeCodexMsixStore.mockResolvedValueOnce({
    method: "mirror-msix-appx",
    beforeVersion: "26.1201.41126",
    afterVersion: "26.1209.21633",
    beforePackageVersion: "26.1201.5006.0",
    afterPackageVersion: "26.1209.2433.0",
    storeInstallRoot: "C:/Program Files/WindowsApps/OpenAI.Codex_26.1209.2433.0_x64__2p2nqsd0c76g0",
    mirrorSkippedReason: null,
    portableSynced: false,
    portableInstallRoot: null,
    relocalizeStatus: null,
    summary: "已通过官方离线包升级 Codex（v26.1201.5006.0 → v26.1209.2433.0）。",
  });

  const notices = [];
  function StoreUpgradeHarness() {
    const lifecycle = useLifecycle({
      onStatus: (msg, opts) => {
        events.push(`notice:${msg}`);
        notices.push({ msg, opts });
      },
      getStatusGeneration: () => 0,
      clearOwnedStatus: () => {},
      refreshAuditLogs: async () => {},
    });
    return (
      <LocalizationPage
        scan={lifecycle.scan}
        privacyMode={false}
        actions={{ handleLaunchApp: vi.fn() }}
        lifecycle={lifecycle}
        selectedClient="codex"
      />
    );
  }

  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <StoreUpgradeHarness />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );

  const checkBtn = [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === "检查更新");
  await act(async () => checkBtn.click());
  const updateBtn = [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === "一键更新");
  expect(updateBtn).toBeTruthy();
  await act(async () => updateBtn.click());

  expect(ipc.fetchCatalogManifest).toHaveBeenCalledTimes(2);
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledWith(
    expect.objectContaining({
      catalog: latestManifest.rawCatalog,
      manifestSha256: latestManifest.manifestSha256,
    }),
  );
  expect(ipc.upgradeCodexMsixStore).toHaveBeenCalledWith(
    expect.objectContaining({
      archivePath: "C:/state/codex.verified",
      expectedSha256: latestApps[0].sha256,
      storeProductId: "9PLM9XGG6VKS",
      catalogVersion: "26.1209.21633",
      syncPortableIfPresent: false,
      openStoreOnFallback: false,
    }),
  );
  // Rescan MUST occur BEFORE publishing the completion notice!
  const scan2Idx = events.indexOf("scan:2");
  const doneNoticeIdx = events.findIndex((e) => e.includes("已通过官方离线包升级"));
  expect(scan2Idx).toBeGreaterThan(-1);
  expect(doneNoticeIdx).toBeGreaterThan(scan2Idx);
  // Completion notice MUST be persistent (never auto-dismiss in 5s)
  const finalNotice = notices[notices.length - 1];
  expect(finalNotice.opts?.persist).toBe(true);
  expect(finalNotice.opts?.level).toBe("info");
  expect(container.textContent).toContain("v26.1209.2433.0");
  expect(container.textContent).not.toContain("v26.1209.21633");
  expect([...container.querySelectorAll("button")].some((b) => b.textContent?.trim() === "打开应用")).toBe(true);
});

test("evaluateAllClientUpdates breaks infinite update loops when managed SHA-256 or confirmed Store SHA matches", () => {
  const sha = "1".repeat(64);
  const manifest = {
    manifestSource: DEFAULT_GITHUB_CATALOG_URL,
    publishedAt: "2026-12-11T00:00:00Z",
    manifestSha256: "2".repeat(64),
    pinned: false,
    rawCatalog: "{}",
    apps: [
      {
        id: "codex-desktop",
        kind: "desktop",
        platform: "windows-x64",
        version: "26.1209.21055",
        actions: PORTABLE,
        installerKind: "portable-zip",
        sizeBytes: 727000000,
        sha256: sha,
        releaseNotesUrl: null,
        binaryName: null,
        sources: [],
      },
    ],
  };
  const scan = {
    os: "windows",
    arch: "x86_64",
    codex: {
      detected: true,
      installKind: "portable",
      installRoot: "C:\\Apps\\codex",
      appVersion: "26.1201.41126",
      hasBackup: false,
    },
    claude: { detected: false, hasBackup: false },
    antigravity: { detected: false, hasBackup: false },
  };

  // Without managed SHA match, version mismatch reports update-available
  const before = evaluateAllClientUpdates(scan, manifest, "windows-x64");
  expect(before.byClient.codex.status).toBe("update-available");

  // With matching managed artifactSha256 on the active installRoot, breaks infinite loop
  const after = evaluateAllClientUpdates(scan, manifest, "windows-x64", {
    managedInstalls: [
      {
        installId: "codex-1",
        appId: "codex",
        installMethod: "portable-zip",
        artifactSha256: sha,
        installRoot: "\\\\?\\C:\\Apps\\codex",
      },
    ],
  });
  expect(after.byClient.codex.status).toBe("up-to-date");
  expect(after.byClient.codex.versionNote).toContain("26.1209.21055");
  expect(after.availableCount).toBe(0);

  const linux = { ...scan, os: "linux", codex: { ...scan.codex, installRoot: "/opt/Codex" } };
  const linuxCatalog = { ...manifest, apps: [{ ...manifest.apps[0], platform: "linux-x64" }] };
  const otherRoot = evaluateAllClientUpdates(linux, linuxCatalog, "linux-x64", {
    managedInstalls: [{ appId: "codex", installMethod: "portable-zip", artifactSha256: sha, installRoot: "/opt/codex" }],
  });
  expect(otherRoot.byClient.codex.status).toBe("update-available");

  // Even when an older localStorage cache omits systemProductId, Windows Codex native-installer
  // remains a fresh official deployment, independent of the existing portable copy.
  const storeManifestWithoutId = {
    ...manifest,
    apps: [{ ...manifest.apps[0], actions: MSIX, installerKind: "native-installer" }],
  };
  const storeEval = evaluateAllClientUpdates(scan, storeManifestWithoutId, "windows-x64", {
    managedInstalls: [
      {
        installId: "codex-1",
        appId: "codex",
        installMethod: "portable-zip",
        artifactSha256: sha,
        installRoot: "\\\\?\\C:\\Apps\\codex",
      },
    ],
  });
  expect(storeEval.byClient.codex.status).toBe("not-installed");

  const msix = {
    ...manifest,
    apps: [{ ...storeManifestWithoutId.apps[0], version: "26.1215.22330", systemProductId: "store" }],
  };
  const record = {
    appId: "codex", installRoot: scan.codex.installRoot, version: "26.1212.42035",
    artifactSha256: sha, installMethod: "portable-zip",
  };
  const portable = { ...scan, codex: { ...scan.codex, appVersion: record.version } };
  const evaluate = (fields, snapshot = portable) => evaluateAllClientUpdates(snapshot, msix, "windows-x64", {
    installModes: { codex: "portable" }, managedInstalls: [{ ...record, ...fields }],
  }).byClient.codex;
  expect(evaluate({}).status).toBe("up-to-date");
  expect(evaluate({}).versionNote).toContain("便携副本");
  expect(evaluate({ version: "26.1209.22210" }).status).toBe("update-available");
  expect(evaluate({ installRoot: "D:/Other" }).status).toBe("update-available");
  expect(evaluate({ artifactSha256: "a".repeat(64) }).status).toBe("update-available");
  // Legacy Store clones use an ASAR receipt. Even a matching value cannot
  // prove that the MSIX in the catalog is already installed.
  const localSource = source_path => ({ provenance: { userSuppliedLocal: { source_path, manifest_sha256: sha } } });
  expect(evaluate(localSource(record.installRoot)).status).toBe("update-available");
  const directory = "D:/portable/Codex.zip";
  expect(evaluate({ ...localSource(directory), installRoot: directory },
    { ...portable, codex: { ...portable.codex, installRoot: directory } }).status).toBe("update-available");
  expect(evaluate(localSource("D:/downloads/Codex.msix")).status).toBe("up-to-date");
  expect(evaluate({}, { ...portable, codexMsixPackageVersion: "26.1209.4107.0" }).status).toBe("up-to-date");
});

test("updating Antigravity keeps Codex buttons enabled, completes both concurrently, and preserves scoped notices", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, allowCustomEndpoints: true, presets: [] });
  ipc.listManagedInstallations.mockResolvedValue([]);
  ipc.listCachedCatalogArtifacts.mockResolvedValue([]);
  ipc.getConfigHealth.mockResolvedValue({
    status: "healthy",
    issueCount: 0,
    pendingTransactionCount: 0,
    issues: [],
    pendingTransactions: [],
  });

  const scan = {
    os: "windows",
    arch: "x86_64",
    codex: {
      detected: true,
      installKind: "msix-store",
      installRoot: "C:/Program Files/WindowsApps/OpenAI.Codex_26.1201.5006.0",
      appVersion: "26.1201.41126",
      cliDetected: true,
      hasBackup: false,
      notes: [],
    },
    claude: { detected: false, cliDetected: false, hasStaleApiKeyHelper: false, hasBackup: false, notes: [] },
    antigravity: {
      detected: true,
      installKind: "official-installer",
      installRoot: "C:/Users/demo/AppData/Local/Programs/Antigravity",
      appVersion: "2.38.0",
      cacheDirsFound: 0,
      hasBackup: false,
      notes: [],
    },
  };
  let agUpdated = false;
  let codexUpdated = false;
  ipc.scanAllApps.mockImplementation(async () => ({
    ...scan,
    codex: {
      ...scan.codex,
      appVersion: codexUpdated ? "26.1209.21055" : "26.1201.41126",
    },
    antigravity: {
      ...scan.antigravity,
      appVersion: agUpdated ? "2.39.0" : "2.38.0",
    },
  }));

  const agSha = "a".repeat(64);
  const codexSha = "b".repeat(64);
  const manifestRaw = JSON.stringify({ schemaVersion: 1, publishedAt: "2026-12-13T00:00:00Z", apps: [] });
  const manifest = {
    manifestSource: DEFAULT_GITHUB_CATALOG_URL,
    publishedAt: "2026-12-13T00:00:00Z",
    manifestSha256: "f".repeat(64),
    pinned: false,
    rawCatalog: manifestRaw,
    apps: [
      {
        id: "antigravity-desktop",
        kind: "desktop",
        platform: "windows-x64",
        version: "2.39.0",
        actions: NATIVE,
        installerKind: "native-installer",
        sizeBytes: 180 * 1024 * 1024,
        sha256: agSha,
        releaseNotesUrl: null,
        binaryName: null,
        sources: [
          {
            kind: "mirror",
            regionHint: "global",
            priority: 1,
            host: "github.com",
            url: "https://github.com/example/releases/download/ag/Antigravity-Setup.exe",
          },
        ],
      },
      {
        id: "codex-desktop",
        kind: "desktop",
        platform: "windows-x64",
        version: "26.1209.21055",
        actions: MSIX,
        installerKind: "native-installer",
        systemProductId: "9PLM9XGG6VKS",
        sizeBytes: 700 * 1024 * 1024,
        sha256: codexSha,
        releaseNotesUrl: null,
        binaryName: null,
        sources: [
          {
            kind: "mirror",
            regionHint: "global",
            priority: 1,
            host: "github.com",
            url: "https://github.com/example/releases/download/codex/Codex.msix",
          },
        ],
      },
    ],
  };
  ipc.fetchCatalogManifest.mockResolvedValue(manifest);

  const agDownload = Promise.withResolvers();
  const codexDownload = Promise.withResolvers();
  ipc.downloadAndStageCatalogArtifact.mockImplementation(async (params) => {
    if (params.appId === "antigravity-desktop") {
      return agDownload.promise;
    }
    return codexDownload.promise;
  });
  ipc.launchVerifiedInstaller.mockImplementation(async (appId, fileName, sha256) => {
    agUpdated = true;
    return {
      appId,
      fileName,
      targetPath: `C:/Users/demo/Downloads/${fileName}`,
      sha256,
      launchMode: "direct-exe",
      exitCode: 0,
      waited: true, status: "verified", expectedVersion: "2.38.0", observedVersion: "2.38.0",
    };
  });
  ipc.upgradeCodexMsixStore.mockImplementation(async () => {
    codexUpdated = true;
    return {
      method: "mirror-msix-appx",
      beforePackageVersion: "26.1201.5006.0",
      afterPackageVersion: "26.1209.2433.0",
      storeInstallRoot: "C:/Program Files/WindowsApps/OpenAI.Codex_26.1209.2433.0",
      mirrorSkippedReason: null,
      portableSynced: false,
      portableInstallRoot: null,
      relocalizeStatus: null,
      summary: "已通过官方离线包升级 Codex。",
    };
  });

  const notices = [];
  let latestLifecycle;
  let switchClient;
  function ParallelHarness() {
    const [client, setClient] = React.useState("antigravity");
    switchClient = setClient;
    const lifecycle = useLifecycle({
      onStatus: (msg, opts) => notices.push({ msg, opts }),
      getStatusGeneration: () => 0,
      clearOwnedStatus: () => {},
      refreshAuditLogs: async () => {},
    });
    latestLifecycle = lifecycle;
    return (
      <LocalizationPage
        scan={lifecycle.scan}
        privacyMode={false}
        actions={{ handleLaunchApp: vi.fn() }}
        lifecycle={lifecycle}
        selectedClient={client}
        onSelectClient={setClient}
      />
    );
  }

  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <ParallelHarness />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );

  // Check updates once so both clients show 一键更新
  await act(async () => {
    await latestLifecycle.handleCheckClientUpdates();
  });

  // Start Antigravity update (held in-flight during download)
  const agUpdateBtn = [...container.querySelectorAll("button")].find(
    (b) => b.textContent?.trim() === "一键更新",
  );
  expect(agUpdateBtn).toBeTruthy();
  await act(async () => {
    agUpdateBtn.click();
    await Promise.resolve();
    await Promise.resolve();
  });
  expect(latestLifecycle.busyByClient.antigravity).toBe(true);
  expect(latestLifecycle.busyByClient.codex).toBe(false);

  // Switch to Codex tab while Antigravity is still downloading — Codex's 一键更新 MUST be enabled!
  await act(async () => switchClient("codex"));
  const codexUpdateBtn = [...container.querySelectorAll("button")].find(
    (b) => b.textContent?.trim() === "一键更新",
  );
  expect(codexUpdateBtn).toBeTruthy();
  expect(codexUpdateBtn.disabled).toBe(false);

  // Start Codex update concurrently while Antigravity is still downloading
  await act(async () => {
    codexUpdateBtn.click();
    await Promise.resolve();
    await Promise.resolve();
  });
  expect(latestLifecycle.busyByClient.antigravity).toBe(true);
  expect(latestLifecycle.busyByClient.codex).toBe(true);
  expect(ipc.downloadAndStageCatalogArtifact).toHaveBeenCalledTimes(2);

  // Resolve Codex first, then Antigravity — neither should cancel or overwrite the other's completion!
  await act(async () => {
    codexDownload.resolve({
      appId: "codex-desktop",
      version: "26.1209.21055",
      platform: "windows-x64",
      actions: MSIX,
      installerKind: "native-installer",
      verifiedPath: "C:/state/downloads/codex.verified",
      exportedPath: "C:/Users/demo/Downloads/Codex.msix",
      fileName: "Codex.msix",
      sourceUrl: "https://github.com/example/releases/download/codex/Codex.msix",
      sizeBytes: 700 * 1024 * 1024,
      sha256: codexSha,
      resumedFromBytes: 0,
    });
    await Promise.resolve();
  });
  expect(ipc.upgradeCodexMsixStore).toHaveBeenCalledTimes(1);
  expect(latestLifecycle.busyByClient.codex).toBe(false);
  expect(latestLifecycle.busyByClient.antigravity).toBe(true);

  await act(async () => {
    agDownload.resolve({
      appId: "antigravity-desktop",
      version: "2.39.0",
      platform: "windows-x64",
      actions: NATIVE,
      installerKind: "native-installer",
      verifiedPath: "C:/state/downloads/ag.verified",
      exportedPath: "C:/Users/demo/Downloads/Antigravity-Setup.exe",
      fileName: "Antigravity-Setup.exe",
      sourceUrl: "https://github.com/example/releases/download/ag/Antigravity-Setup.exe",
      sizeBytes: 180 * 1024 * 1024,
      sha256: agSha,
      resumedFromBytes: 0,
    });
    await Promise.resolve();
  });
  expect(ipc.launchVerifiedInstaller).toHaveBeenCalledWith(
    "antigravity-desktop",
    "Antigravity-Setup.exe",
    agSha,
  );
  expect(latestLifecycle.busyByClient.antigravity).toBe(false);
  expect(latestLifecycle.busyAction).toBe(false);

  // Scoped notices keep Codex and Antigravity completion messages in separate slots
  expect(notices.some((n) => n.opts?.scope === "codex" && n.msg.includes("升级 Codex"))).toBe(true);
  expect(
    notices.some((n) => n.opts?.scope === "antigravity" && n.msg.includes("antigravity-desktop")),
  ).toBe(true);
});

test("concurrent process_running failures queue running-process dialogs instead of dropping the second client", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, allowCustomEndpoints: true, presets: [] });
  ipc.listManagedInstallations.mockResolvedValue([]);
  ipc.listCachedCatalogArtifacts.mockResolvedValue([]);
  ipc.getConfigHealth.mockResolvedValue({
    status: "healthy",
    issueCount: 0,
    pendingTransactionCount: 0,
    issues: [],
    pendingTransactions: [],
  });
  ipc.scanAllApps.mockResolvedValue({
    os: "windows",
    arch: "x86_64",
    codex: { detected: true, installKind: "msix-store", installRoot: "C:/Codex", appVersion: "1.0.0", notes: [] },
    claude: { detected: false, notes: [] },
    antigravity: { detected: true, installKind: "official-installer", installRoot: "C:/AG", appVersion: "1.0.0", notes: [] },
  });

  const agSha = "a".repeat(64);
  const codexSha = "b".repeat(64);
  const manifest = {
    manifestSource: DEFAULT_GITHUB_CATALOG_URL,
    publishedAt: "2026-12-13T00:00:00Z",
    manifestSha256: "e".repeat(64),
    pinned: false,
    rawCatalog: JSON.stringify({ schemaVersion: 1, publishedAt: "2026-12-13T00:00:00Z", apps: [] }),
    apps: [
      {
        id: "antigravity-desktop",
        kind: "desktop",
        platform: "windows-x64",
        version: "2.0.0",
        actions: NATIVE,
        installerKind: "native-installer",
        sizeBytes: 100,
        sha256: agSha,
        sources: [{ kind: "mirror", priority: 1, host: "github.com", url: "https://github.com/o/r/releases/download/v2/AG.exe" }],
      },
      {
        id: "codex-desktop",
        kind: "desktop",
        platform: "windows-x64",
        version: "2.0.0",
        actions: MSIX,
        installerKind: "native-installer",
        systemProductId: "9PLM9XGG6VKS",
        sizeBytes: 100,
        sha256: codexSha,
        sources: [{ kind: "mirror", priority: 1, host: "github.com", url: "https://github.com/o/r/releases/download/v2/Codex.msix" }],
      },
    ],
  };
  ipc.fetchCatalogManifest.mockResolvedValue(manifest);
  ipc.downloadAndStageCatalogArtifact.mockImplementation(async (params) => ({
    appId: params.appId,
    version: params.version,
    platform: params.platform,
    actions: params.appId === "codex-desktop" ? MSIX : NATIVE,
    installerKind: "native-installer",
    verifiedPath: `C:/state/${params.appId}.verified`,
    exportedPath: `C:/Downloads/${params.appId === "antigravity-desktop" ? "AG.exe" : "Codex.msix"}`,
    fileName: params.appId === "antigravity-desktop" ? "AG.exe" : "Codex.msix",
    sourceUrl: params.selectedSourceUrl,
    sizeBytes: 100,
    sha256: params.appId === "antigravity-desktop" ? agSha : codexSha,
    resumedFromBytes: 0,
  }));
  ipc.launchVerifiedInstaller.mockRejectedValueOnce({
    code: "process_running",
    message: "检测到目标进程正在运行（Antigravity.exe）",
  });
  ipc.upgradeCodexMsixStore.mockRejectedValueOnce({
    code: "process_running",
    message: "检测到目标进程正在运行（Codex.exe）",
  });

  let latestLifecycle;
  function QueueHarness() {
    const lifecycle = useLifecycle({
      onStatus: vi.fn(),
      getStatusGeneration: () => 0,
      clearOwnedStatus: () => {},
      refreshAuditLogs: async () => {},
    });
    latestLifecycle = lifecycle;
    return (
      <RunningProcessDialog
        prompt={lifecycle.runningProcessPrompt}
        onConfirm={lifecycle.confirmCloseAndContinue}
        onCancel={lifecycle.dismissRunningProcessPrompt}
      />
    );
  }

  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <QueueHarness />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );

  await act(async () => {
    await Promise.all([
      latestLifecycle.handleOneClickInstallClient("antigravity"),
      latestLifecycle.handleOneClickInstallClient("codex"),
    ]);
  });

  expect(latestLifecycle.runningProcessPrompt?.client).toBe("antigravity");
  expect(container.textContent).toContain("Antigravity 正在运行");

  await act(async () => {
    latestLifecycle.dismissRunningProcessPrompt();
  });

  expect(latestLifecycle.runningProcessPrompt?.client).toBe("codex");
  expect(container.textContent).toContain("Codex 正在运行");

  await act(async () => {
    latestLifecycle.dismissRunningProcessPrompt();
  });
  expect(latestLifecycle.runningProcessPrompt).toBeNull();
});

test("confirmCloseAndContinue in useLifecycle dismisses dialog immediately and scopes busy state to target client", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, allowCustomEndpoints: true, presets: [] });
  ipc.listManagedInstallations.mockResolvedValue([]);
  ipc.listCachedCatalogArtifacts.mockResolvedValue([]);
  ipc.getConfigHealth.mockResolvedValue({
    status: "healthy",
    issueCount: 0,
    pendingTransactionCount: 0,
    issues: [],
    pendingTransactions: [],
  });
  ipc.scanAllApps.mockResolvedValue({
    os: "windows",
    arch: "x86_64",
    codex: { detected: true, installKind: "msix-store", installRoot: "C:/Codex", appVersion: "1.0.0", notes: [] },
    claude: { detected: true, installKind: "official-installer", installRoot: "C:/Claude", appVersion: "1.0.0", notes: [] },
    antigravity: { detected: true, installKind: "official-installer", installRoot: "C:/AG", appVersion: "1.0.0", notes: [] },
  });

  const agSha = "c".repeat(64);
  const manifest = {
    manifestSource: DEFAULT_GITHUB_CATALOG_URL,
    publishedAt: "2026-12-13T00:00:00Z",
    manifestSha256: "d".repeat(64),
    pinned: false,
    rawCatalog: JSON.stringify({ schemaVersion: 1, publishedAt: "2026-12-13T00:00:00Z", apps: [] }),
    apps: [
      {
        id: "antigravity-desktop",
        kind: "desktop",
        platform: "windows-x64",
        version: "2.0.0",
        actions: NATIVE,
        installerKind: "native-installer",
        sizeBytes: 100,
        sha256: agSha,
        sources: [{ kind: "mirror", priority: 1, host: "github.com", url: "https://github.com/o/r/releases/download/v2/AG.exe" }],
      },
    ],
  };
  ipc.fetchCatalogManifest.mockResolvedValue(manifest);
  ipc.downloadAndStageCatalogArtifact.mockResolvedValue({
    appId: "antigravity-desktop",
    version: "2.0.0",
    platform: "windows-x64",
    actions: NATIVE,
    installerKind: "native-installer",
    verifiedPath: "C:/state/ag.verified",
    exportedPath: "C:/Downloads/AG.exe",
    fileName: "AG.exe",
    sourceUrl: "https://github.com/o/r/releases/download/v2/AG.exe",
    sizeBytes: 100,
    sha256: agSha,
    resumedFromBytes: 0,
  });
  ipc.launchVerifiedInstaller
    .mockRejectedValueOnce({
      code: "process_running",
      message: "检测到目标进程正在运行（Antigravity.exe）",
    })
    .mockResolvedValueOnce({
      appId: "antigravity-desktop",
      fileName: "AG.exe",
      waited: false, status: "launched",
      exitCode: null,
      portableSyncNote: null,
    });

  let resolveClose;
  const closePromise = new Promise((resolve) => {
    resolveClose = resolve;
  });
  ipc.closeAppProcesses.mockReturnValueOnce(closePromise);

  let latestLifecycle;
  function NonBlockingLifecycleHarness() {
    const lifecycle = useLifecycle({
      onStatus: vi.fn(),
      getStatusGeneration: () => 0,
      clearOwnedStatus: () => {},
      refreshAuditLogs: async () => {},
    });
    latestLifecycle = lifecycle;
    return (
      <RunningProcessDialog
        prompt={lifecycle.runningProcessPrompt}
        onConfirm={lifecycle.confirmCloseAndContinue}
        onCancel={lifecycle.dismissRunningProcessPrompt}
      />
    );
  }

  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <NonBlockingLifecycleHarness />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );

  await act(async () => {
    await latestLifecycle.handleOneClickInstallClient("antigravity");
  });
  expect(latestLifecycle.runningProcessPrompt?.client).toBe("antigravity");

  let confirmPromise;
  await act(async () => {
    confirmPromise = latestLifecycle.confirmCloseAndContinue();
    await Promise.resolve();
  });

  // Dialog MUST dismiss immediately while closeAppProcesses is still pending,
  // and ONLY Antigravity should be busy (Claude & Codex stay free).
  expect(latestLifecycle.runningProcessPrompt).toBeNull();
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
  expect(latestLifecycle.busyByClient.antigravity).toBe(true);
  expect(latestLifecycle.busyByClient.claude).toBe(false);
  expect(latestLifecycle.busyByClient.codex).toBe(false);

  await act(async () => {
    resolveClose({
      app: "antigravity",
      closedProcesses: ["Antigravity.exe"],
      remainingProcesses: [],
      alreadyStopped: false,
      usedForce: false,
      guidance: "已关闭",
    });
    await confirmPromise;
  });

  expect(ipc.launchVerifiedInstaller).toHaveBeenCalledTimes(2);
  expect(latestLifecycle.busyByClient.antigravity).toBe(false);
});
