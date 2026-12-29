import { afterEach, beforeEach, expect, test, vi } from "vitest";
import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { FlavorProvider } from "../../src/app/FlavorContext";
import { ToastStack } from "../../src/app/ToastStack";
import { useWorkbench } from "../../src/app/useWorkbench";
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
import { downloadWithRoutes } from "../../src/features/lifecycle/downloadWithRoutes";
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

async function renderUpdates(options = {}) {
  const onStatus = vi.fn();
  function Harness() {
    latestManagerUpdate = useManagerUpdate({
      activeSource: signedSource, autoRoute: true, allSources, privacyMode: false, onStatus, ...options,
    });
    return <FlavorProvider><VersionManagementPage privacyMode={options.privacyMode ?? false}
      lifecycle={{ allDownloadSources: allSources, activeDownloadSource: signedSource }}
      managerUpdate={latestManagerUpdate} /></FlavorProvider>;
  }
  await act(async () => root.render(<Harness />));
  return onStatus;
}

const release = {
  currentVersion: "1.0.0", latestVersion: "1.2.0", hasUpdate: true, platform: "linux-x64",
  asset: { fileName: "CCA-App-Manager_x64.AppImage", downloadUrl: "https://example.org/app.AppImage",
    sizeBytes: 64, sha256: "a".repeat(64) },
};

test("release page IPC leaves an absent address to the native channel policy", async () => {
  const { openManagerReleaseUrl } = await import("../../src/shared/ipc/runtime");
  const invoke = vi.fn().mockResolvedValue(null);
  vi.stubGlobal("__TAURI_INTERNALS__", { invoke });
  try {
    await openManagerReleaseUrl();
    await openManagerReleaseUrl(null);
    await openManagerReleaseUrl("");
    await openManagerReleaseUrl("https://updates.example/releases");
    expect(invoke.mock.calls.map(call => call.slice(0, 2))).toEqual([
      ["open_manager_release_url", { url: null }],
      ["open_manager_release_url", { url: null }],
      ["open_manager_release_url", { url: "" }],
      ["open_manager_release_url", { url: "https://updates.example/releases" }],
    ]);
  } finally {
    vi.unstubAllGlobals();
  }
});

test("unconfigured custom flavor cannot silently check or open the upstream channel", async () => {
  localStorage.setItem("cca.ui.managerAutoCheck.v1", "true");
  localStorage.setItem("cca.ui.managerUpdateUrl.v1", "https://example.org/another-channel.json");
  ipc.getManagerVersion.mockResolvedValue({
    currentVersion: "2.2.0", platform: "windows-x64", flavorId: "custom",
    defaultReleasePageUrl: "", defaultUpdateUrl: "",
  });
  await renderUpdates();
  expect(ipc.checkManagerUpdate).not.toHaveBeenCalled();
  expect(latestManagerUpdate.effectiveUpdateUrl).toBe("");
  await act(async () => latestManagerUpdate.openReleasePage());
  expect(ipc.openManagerReleaseUrl).not.toHaveBeenCalled();
});

test("a delayed dedicated channel honors the stored opt-in exactly once", async () => {
  localStorage.setItem("cca.ui.managerAutoCheck.v1.custom", "true");
  ipc.getManagerVersion.mockResolvedValue({
    currentVersion: "2.2.0", platform: "windows-x64", flavorId: "custom",
    defaultReleasePageUrl: "", defaultUpdateUrl: "",
  });
  ipc.checkManagerUpdate.mockResolvedValue(release);
  const onStatus = vi.fn();
  function Harness({ channel }) {
    latestManagerUpdate = useManagerUpdate({ compatibilityManagerUrl: channel, privacyMode: false, onStatus });
    return null;
  }
  await act(async () => root.render(<Harness />));
  expect(ipc.checkManagerUpdate).not.toHaveBeenCalled();
  const channel = "https://updates.example.org/dedicated.json";
  await act(async () => root.render(<Harness channel={channel} />));
  await act(async () => root.render(<Harness channel={channel} />));
  expect(ipc.checkManagerUpdate).toHaveBeenCalledExactlyOnceWith(channel, null);
});

test("update privacy masks release details and installer names before and after download", async () => {
  const report = {
    ...release, releaseName:"更新 https://private-name.example/releases",
    releaseNotes:"说明 /Users/private-notes/build/details",
    asset: { ...release.asset, fileName:"private-asset.AppImage" },
  };
  ipc.checkManagerUpdate.mockResolvedValue(report);
  ipc.downloadManagerUpdate.mockResolvedValue({ ...report.asset, fileName:"private-file.AppImage" });
  await renderUpdates({ privacyMode:true });
  await act(async () => latestManagerUpdate.checkForUpdate());
  expect(container.textContent).toContain("说明");
  expect(container.textContent).toContain("1.2.0");
  expect(container.innerHTML).not.toMatch(/private-asset|private-name|private-notes/);
  await act(async () => latestManagerUpdate.downloadUpdate());
  expect(container.textContent).toContain("已校验");
  expect(container.innerHTML).not.toMatch(/private-file|private-asset|private-name|private-notes/);
});

test.each(["download", "launch"])("the persistent %s notice follows privacy even across late replies", async step => {
  const asset = { ...release.asset, fileName: "private-fixture_x64-setup.exe" };
  const result = Promise.withResolvers();
  ipc.isTauriRuntime.mockReturnValue(false);
  ipc.listenQuitBlocked.mockResolvedValue(vi.fn());
  ipc.listenOperationProgress.mockResolvedValue(vi.fn());
  ipc.getOperationSnapshot.mockResolvedValue({ busy: false, operations: [] });
  ipc.scanAllApps.mockResolvedValue(null);
  ipc.listManagedInstallations.mockResolvedValue([]);
  ipc.getAuditLogs.mockResolvedValue([]);
  ipc.checkManagerUpdate.mockResolvedValue({ ...release, platform: "windows-x64", asset });
  ipc.downloadManagerUpdate.mockResolvedValue(asset);
  (step === "launch" ? ipc.launchManagerInstaller : ipc.downloadManagerUpdate).mockReturnValueOnce(result.promise);
  function Harness({ privacy }) {
    const vm = useWorkbench(privacy);
    latestManagerUpdate = vm.managerUpdate;
    return <FlavorProvider>
      <ToastStack notifications={vm.notifications} privacyMode={privacy} extraSecrets={[]}
        onDismiss={vm.dismissNotice} onRequestCloseClient={vi.fn()} />
    </FlavorProvider>;
  }
  const render = privacy => act(async () => root.render(<Harness privacy={privacy} />));
  await render(false);
  await act(async () => latestManagerUpdate.checkForUpdate());
  if (step === "launch") await act(async () => latestManagerUpdate.downloadUpdate());
  let pending;
  await act(async () => {
    pending = step === "launch" ? latestManagerUpdate.launchDownloadedInstaller() : latestManagerUpdate.downloadUpdate();
  });
  await render(true);
  await act(async () => { result.resolve(step === "launch" ? "shell-open" : asset); await pending; });
  expect(container.textContent).toContain(step === "launch" ? "已启动" : "已下载");
  expect(container.innerHTML).not.toContain(asset.fileName);
  await render(false);
  expect(container.textContent).toContain(asset.fileName);
  await render(true);
  expect(container.innerHTML).not.toContain(asset.fileName);
});

test.each(["openReleasePage", "revealDownloadedInstaller"])("a late %s failure cannot replace a new channel's result", async action => {
  const pending = Promise.withResolvers();
  const releaseUrl = "https://updates.example.org/releases";
  ipc.checkManagerUpdate.mockResolvedValue({ ...release, releaseUrl });
  ipc.downloadManagerUpdate.mockResolvedValue(release.asset);
  ipc.openManagerReleaseUrl.mockReturnValue(pending.promise);
  ipc.revealDownloadedArtifact.mockReturnValue(pending.promise);
  const notice = await renderUpdates();
  await act(async () => latestManagerUpdate.checkForUpdate());
  if (action === "revealDownloadedInstaller") await act(async () => latestManagerUpdate.downloadUpdate());
  let completion;
  await act(async () => { completion = latestManagerUpdate[action](); });
  if (action === "openReleasePage") expect(ipc.openManagerReleaseUrl).toHaveBeenCalledWith(releaseUrl);
  else expect(ipc.revealDownloadedArtifact).toHaveBeenCalledWith(release.asset.fileName, release.asset.sha256);
  await act(async () => latestManagerUpdate.setCustomUpdateUrl("https://updates.example.org/new.json"));
  ipc.checkManagerUpdate.mockResolvedValue({ ...release, latestVersion: "1.3.0" });
  await act(async () => latestManagerUpdate.checkForUpdate());
  expect(notice.mock.lastCall[0]).toContain("1.3.0");
  await act(async () => { pending.reject(new Error("previous channel")); await completion; });
  expect(notice.mock.lastCall[0]).toContain("1.3.0");
});

test("an expired execution ticket removes the stale launch action", async () => {
  const result = { ...release, platform: "windows-x64", asset: { ...release.asset, fileName: "setup.exe" } };
  ipc.checkManagerUpdate.mockResolvedValue(result);
  ipc.downloadManagerUpdate.mockResolvedValue(result.asset);
  ipc.launchManagerInstaller.mockRejectedValue({ code: "precondition_failed", message: "管理器更新信息已变更或过期，请重新检查并校验安装包。" });
  await renderUpdates();
  await act(async () => latestManagerUpdate.checkForUpdate());
  await act(async () => latestManagerUpdate.downloadUpdate());
  expect(container.textContent).toContain("启动安装程序");
  await act(async () => latestManagerUpdate.launchDownloadedInstaller());
  expect(latestManagerUpdate.downloaded).toBeNull();
  expect(latestManagerUpdate.report).toBeNull();
  expect(container.textContent).not.toContain("启动安装程序");
});

test("version checks use the metadata URL, support deleting the entire input, and invalidate stale assets", async () => {
  ipc.checkManagerUpdate.mockResolvedValue(release);
  ipc.downloadManagerUpdate.mockResolvedValue(release.asset);
  await renderUpdates();
  expect(latestManagerUpdate.defaultUpdateUrl).toBe("https://api.github.com/repos/zanescope/CCA-App-Manager/releases/latest");
  await act(async () => latestManagerUpdate.checkForUpdate());
  await act(async () => latestManagerUpdate.downloadUpdate());
  expect(latestManagerUpdate.downloaded).toBeTruthy();
  expect(container.textContent).not.toContain("启动安装程序");
  expect(container.textContent).toContain("打开所在目录");
  ipc.checkManagerUpdate.mockResolvedValue({ ...release, asset: undefined });
  await act(async () => latestManagerUpdate.checkForUpdate());
  expect(latestManagerUpdate.downloaded).toBeNull();
  await act(async () => [...container.querySelectorAll("button")].find(b => b.textContent.includes("自定义更新地址")).click());
  await act(async () => latestManagerUpdate.setCustomUpdateUrl("https://example.org/sample"));
  expect(latestManagerUpdate.report).toBeNull();
  await act(async () => latestManagerUpdate.setCustomUpdateUrl(""));
  expect(container.querySelector('input[type="url"]').value).toBe("");
});

test("a late download cannot restore a previous channel, cancellation and audit refresh have separate outcomes", async () => {
  const deferred = Promise.withResolvers();
  ipc.checkManagerUpdate.mockResolvedValue(release);
  ipc.downloadManagerUpdate.mockReturnValueOnce(deferred.promise);
  const onStatus = await renderUpdates({ refreshAuditLogs: vi.fn().mockRejectedValue(new Error("audit failed")) });
  await act(async () => latestManagerUpdate.checkForUpdate());
  let pending;
  await act(async () => { pending = latestManagerUpdate.downloadUpdate(); });
  await act(async () => latestManagerUpdate.setCustomUpdateUrl("https://example.org/other"));
  await act(async () => { deferred.resolve(release.asset); await pending; });
  expect(latestManagerUpdate.downloaded).toBeNull();
  await act(async () => latestManagerUpdate.checkForUpdate());
  ipc.downloadManagerUpdate.mockRejectedValueOnce({ code: "operation_cancelled", message: "操作已取消。" });
  await act(async () => latestManagerUpdate.downloadUpdate());
  expect(onStatus.mock.calls.some(([, options]) => options.level === "error")).toBe(false);
  ipc.downloadManagerUpdate.mockResolvedValue(release.asset);
  await act(async () => { expect(await latestManagerUpdate.downloadUpdate()).toEqual(release.asset); });
  expect(onStatus.mock.calls.some(([message]) => message.includes("下载管理器安装包失败"))).toBe(false);
  expect(onStatus.mock.calls.some(([message]) => message.includes("审计"))).toBe(true);
});

test("resume mirrors include custom and configured routes without duplicates", async () => {
  ipc.downloadAndStageCatalogArtifact.mockResolvedValue({});
  await downloadWithRoutes({ sources: [] }, {}, false, [
    { kind: "custom", mirrorPrefix: "https://mirror.example.org/custom/" },
    { kind: "flavor", mirrorPrefix: "https://mirror.example.org/custom/" },
    { kind: "builtin", mirrorPrefix: "https://other.example.org/" },
  ], () => true, vi.fn());
  expect(ipc.downloadAndStageCatalogArtifact.mock.calls[0][0].resumeMirrors)
    .toEqual(["https://mirror.example.org/custom/", "https://other.example.org/"]);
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
    checkedSourceUrl: "https://api.github.com/repos/zanescope/CCA-App-Manager/releases/latest",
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

  // The IPC sends the direct metadata URL and a separate asset mirror.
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

test.each([true, false])("an unconfirmed opener timeout asks users to check the installer before retry, privacy = %s", async privacyMode => {
  const result = { ...release, platform: "linux-x64", asset: { ...release.asset, fileName: "fixture.deb" } };
  ipc.checkManagerUpdate.mockResolvedValue(result);
  ipc.downloadManagerUpdate.mockResolvedValue(result.asset);
  ipc.launchManagerInstaller.mockRejectedValue({ code: "timeout", message: "private-fixture-path" });
  const status = await renderUpdates({ privacyMode });
  await act(async () => latestManagerUpdate.checkForUpdate());
  await act(async () => latestManagerUpdate.downloadUpdate());
  await act(async () => latestManagerUpdate.launchDownloadedInstaller());
  expect(status.mock.lastCall[0]).toContain("请先检查系统安装窗口");
  expect(status.mock.lastCall[0]).not.toContain("private-fixture-path");
  expect(latestManagerUpdate.downloaded).toBeNull();
  expect(latestManagerUpdate.report).toBeNull();
  expect(ipc.launchManagerInstaller).toHaveBeenCalledOnce();
});
