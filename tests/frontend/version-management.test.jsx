import { afterEach, beforeEach, expect, test, vi } from "vitest";
import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { FlavorProvider } from "../../src/app/FlavorContext";
import { AdvancedToolsPage } from "../../src/features/advanced/AdvancedToolsPage";
import {
  DEFAULT_MANAGER_UPDATE_URL,
  DEFAULT_REPO_I18N_PACKS_MANIFEST_URL,
  buildDefaultDownloadSources,
  resolveGitHubRoute,
  resolveI18nPackRoute,
  signedCatalogSource,
} from "../../src/features/lifecycle/catalogSources";
import { useManagerUpdate } from "../../src/features/updates/useManagerUpdate";
import { VersionManagementPage } from "../../src/features/updates/VersionManagementPage";
import * as ipc from "../../src/shared/ipc";

vi.mock("../../src/shared/ipc");
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

let root;
let container;
let latestManagerUpdate;

const defaultSources = buildDefaultDownloadSources(null);
const signedSource = signedCatalogSource(
  "https://raw.githubusercontent.com/zanescope/CCA-App-Manager/compatibility-feed/7/catalog.json",
  "a".repeat(64),
);
const allSources = [signedSource, ...defaultSources];

const samplePacks = [
  { app: "codex", locale: "zh-CN", packVersion: "2026.12.25", sourceKind: "builtin", entryCount: 100 },
  { app: "claude", locale: "zh-CN", packVersion: "2026.12.25", sourceKind: "builtin", entryCount: 120 },
  { app: "antigravity", locale: "zh-CN", packVersion: "2026.12.25", sourceKind: "builtin", entryCount: 90 },
];

beforeEach(() => {
  localStorage.clear();
  vi.resetAllMocks();
  container = document.createElement("div");
  root = createRoot(container);
  latestManagerUpdate = null;

  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({
    schemaVersion: 2,
    flavorId: "default",
    allowCustomEndpoints: true,
    alwaysAllowOfficialSubscription: true,
    allowedEndpointHosts: [],
    defaultPresetId: null,
    presets: [],
    branding: {
      appName: "CCA-App-Manager",
      badgeText: "",
      subtitle: "",
      footerText: "",
      supportLinks: [],
    },
  });
  ipc.getManagerVersion.mockResolvedValue({
    currentVersion: "1.0.0",
    platform: "windows-x64",
    defaultReleasePageUrl: DEFAULT_MANAGER_UPDATE_URL,
    defaultUpdateUrl: "https://api.github.com/repos/zanescope/CCA-App-Manager/releases/latest",
  });
});

afterEach(async () => {
  await act(async () => root.unmount());
});

test("resolveI18nPackRoute, resolveGitHubRoute, and signedCatalogSource use gh-proxy under autoRoute or signed-compatibility", () => {
  expect(signedSource?.mirrorPrefix).toBe("https://gh-proxy.com/");
  expect(
    signedCatalogSource("https://catalog.example.invalid/remote.json", "a".repeat(64))?.mirrorPrefix,
  ).toBeNull();
  expect(
    resolveI18nPackRoute(DEFAULT_REPO_I18N_PACKS_MANIFEST_URL, signedSource, false, {
      autoRoute: true,
      allSources,
    }),
  ).toEqual({
    mirrorPrefix: "https://gh-proxy.com/",
    routeLabel: "国内镜像 · gh-proxy.com",
  });

  // Explicit GitHub direct stays direct
  const direct = defaultSources.find((s) => s.id === "github-official");
  expect(
    resolveGitHubRoute(DEFAULT_MANAGER_UPDATE_URL, direct, false, {
      autoRoute: false,
      allSources,
    }),
  ).toEqual({
    mirrorPrefix: null,
    routeLabel: "GitHub 直连",
  });

  // Custom non-GitHub URL never gets sent through gh-proxy
  const proxy = defaultSources.find((s) => s.id === "github-mirror-gh-proxy");
  expect(
    resolveGitHubRoute("https://updates.example.com/cca/latest.json", proxy, false, {
      autoRoute: false,
      allSources,
    }),
  ).toEqual({
    mirrorPrefix: null,
    routeLabel: "直连自定义地址",
  });
});

test("VersionManagementPage unifies source/update controls in the top card, checks manager updates only, supports custom URL, and scrolls release notes internally", async () => {
  const onStatus = vi.fn();
  const selectDownloadSource = vi.fn();

  const sha = "b".repeat(64);
  ipc.checkManagerUpdate.mockResolvedValue({
    currentVersion: "1.0.0",
    latestVersion: "1.2.0",
    hasUpdate: true,
    platform: "windows-x64",
    releaseUrl: "https://github.com/zanescope/CCA-App-Manager/releases/tag/v1.2.0",
    releaseName: "v1.2.0",
    publishedAt: "2026-12-25T10:00:00Z",
    releaseNotes: "- 新增独立版本管理页面\n- 词库与管理器支持 gh-proxy 线路",
    checkedSourceUrl: "https://gh-proxy.com/https://api.github.com/repos/zanescope/CCA-App-Manager/releases/latest",
    asset: {
      fileName: "CCA-App-Manager_1.2.0_x64-setup.exe",
      downloadUrl: "https://github.com/zanescope/CCA-App-Manager/releases/download/v1.2.0/CCA-App-Manager_1.2.0_x64-setup.exe",
      sizeBytes: 25 * 1024 * 1024,
      sha256: sha,
    },
  });
  ipc.downloadManagerUpdate.mockResolvedValue({
    fileName: "CCA-App-Manager_1.2.0_x64-setup.exe",
    verifiedPath: "C:/state/downloads/verified",
    exportedPath: "C:/Users/demo/Downloads/CCA-App-Manager_1.2.0_x64-setup.exe",
    sourceUrl: "https://gh-proxy.com/https://github.com/zanescope/CCA-App-Manager/releases/download/v1.2.0/CCA-App-Manager_1.2.0_x64-setup.exe",
    sizeBytes: 25 * 1024 * 1024,
    sha256: sha,
  });
  ipc.launchManagerInstaller.mockResolvedValue("shell-open");
  ipc.openManagerReleaseUrl.mockResolvedValue(undefined);

  function Harness({ section = "updates" }) {
    const lifecycle = {
      scan: null,
      busyAction: false,
      autoRoute: true,
      activeDownloadSource: signedSource,
      allDownloadSources: allSources,
      selectDownloadSource,
      addCustomDownloadSource: vi.fn(),
      removeCustomDownloadSource: vi.fn(),
      compatibility: { report: null, pending: false, error: "", check: vi.fn(), disabled: false },
    };
    const localization = {
      activePacks: samplePacks,
      handleRefreshActivePacks: vi.fn(),
      handleSyncRemotePacks: vi.fn(),
      handleClearOverridePacks: vi.fn(),
    };
    const managerUpdate = useManagerUpdate({
      activeSource: lifecycle.activeDownloadSource,
      autoRoute: lifecycle.autoRoute,
      allSources: lifecycle.allDownloadSources,
      privacyMode: false,
      onStatus,
    });
    latestManagerUpdate = managerUpdate;
    return (
      <FlavorProvider>
        <AdvancedToolsPage
          privacy={{ hidden: false, label: "隐藏敏感信息", disabled: false, onClick: vi.fn() }}
          privacyMode={false}
          lifecycle={lifecycle}
          localization={localization}
          verification={{}}
          audit={{ auditLogs: [] }}
          managerUpdate={managerUpdate}
          section={section}
          onSectionChange={vi.fn()}
        />
      </FlavorProvider>
    );
  }

  await act(async () => root.render(<Harness />));

  // Verify streamlined layout: no redundant middle dual cards, fixed-viewport container & scrollable release notes
  expect(container.querySelector(".advanced-updates")).toBeTruthy();
  expect(container.querySelector(".version-cards-grid")).toBeNull();
  expect(container.querySelector(".version-notes-scroll")).toBeTruthy();
  expect(container.textContent).toContain("版本管理");
  expect(container.textContent).toContain("切换下载源");
  expect(container.textContent).toContain("v1.0.0");
  expect(container.textContent).toContain("国内镜像 · gh-proxy.com");
  expect(container.textContent).not.toContain("检查并更新词库");

  // 1. Check manager update -> uses gh-proxy mirror prefix
  const checkBtn = [...container.querySelectorAll("button")].find((b) => b.textContent.includes("检查更新"));
  await act(async () => checkBtn.click());
  expect(ipc.checkManagerUpdate).toHaveBeenCalledWith(
    DEFAULT_MANAGER_UPDATE_URL,
    "https://gh-proxy.com/",
  );
  expect(container.textContent).toContain("v1.2.0");
  expect(container.textContent).toContain("新增独立版本管理页面");

  // 2. Download verified installer -> uses gh-proxy mirror prefix, then launch
  const dlBtn = [...container.querySelectorAll("button")].find((b) => b.textContent.includes("下载并校验安装包"));
  await act(async () => dlBtn.click());
  expect(ipc.downloadManagerUpdate).toHaveBeenCalledWith(
    expect.objectContaining({
      fileName: "CCA-App-Manager_1.2.0_x64-setup.exe",
      expectedSha256: sha,
      mirrorPrefix: "https://gh-proxy.com/",
    }),
  );
  const launchBtn = [...container.querySelectorAll("button")].find((b) => b.textContent.includes("启动安装程序"));
  await act(async () => launchBtn.click());
  expect(ipc.launchManagerInstaller).toHaveBeenCalledWith("CCA-App-Manager_1.2.0_x64-setup.exe", sha);

  // 3. Custom non-GitHub manager update URL -> persists and checks directly without proxy
  const customUrlBtn = [...container.querySelectorAll("button")].find((b) =>
    b.textContent.includes("自定义更新地址"),
  );
  await act(async () => customUrlBtn.click());
  const urlInput = container.querySelector('input[type="url"]');
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value").set;
    setter.call(urlInput, "https://updates.example.com/cca/latest.json");
    urlInput.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(latestManagerUpdate.isCustomUrl).toBe(true);
  expect(container.textContent).toContain("线路：直连自定义地址");
  await act(async () => checkBtn.click());
  expect(ipc.checkManagerUpdate).toHaveBeenLastCalledWith(
    "https://updates.example.com/cca/latest.json",
    null,
  );

  // 4. Auto-check toggle lives in the top card and persists
  const autoSwitch = container.querySelector('.version-source-card input[role="switch"][aria-label="启动时自动检查更新"]');
  expect(autoSwitch).toBeTruthy();
  expect(autoSwitch.checked).toBe(false);
  await act(async () => autoSwitch.click());
  expect(autoSwitch.checked).toBe(true);
  expect(localStorage.getItem("cca.ui.managerAutoCheck.v1")).toBe("true");
});
