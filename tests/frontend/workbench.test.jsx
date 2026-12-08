import { afterEach, beforeEach, expect, test, vi } from "vitest";
import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { BusyButton, BusyProvider } from "../../src/shared/BusyButton";
import { FlavorProvider } from "../../src/app/FlavorContext";
import { WorkbenchHeader } from "../../src/app/WorkbenchHeader";
import { OperationProgressBar } from "../../src/app/OperationProgressBar";
import { LocalizationPage, PackUpdaterCard } from "../../src/features/localization/LocalizationPage";
import { useLocalization } from "../../src/features/localization/useLocalization";
import { ClientPortalPage } from "../../src/features/connections/ClientPortalPage";
import * as ipc from "../../src/shared/ipc";

vi.mock("../../src/shared/ipc");
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
let root;
let container;
beforeEach(() => {
  vi.resetAllMocks();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

test("buttons share an in-flight key across unmount, allow unrelated actions, and release after completion", async () => {
  const task = Promise.withResolvers();
  const first = vi.fn(() => task.promise);
  const other = vi.fn(async () => {});
  const view = (tab) => <BusyProvider><div key={tab}>
    <BusyButton busyKey="install" onAction={first}>安装</BusyButton>
    <BusyButton busyKey="refresh" onAction={other}>刷新</BusyButton>
  </div></BusyProvider>;
  await act(async () => root.render(view("one")));
  await act(async () => { container.firstChild.firstChild.click(); container.firstChild.firstChild.click(); });
  await act(async () => root.render(view("two")));
  expect(container.querySelector("button").disabled).toBe(true);
  await act(async () => container.querySelectorAll("button")[1].click());
  expect(first).toHaveBeenCalledTimes(1);
  expect(other).toHaveBeenCalledTimes(1);
  await act(async () => task.resolve());
  expect(container.querySelector("button").disabled).toBe(false);
});

test("header reads the neutral default and the supplied distribution identity", async () => {
  const header = <WorkbenchHeader privacy={{ hidden: false, label: "隐私模式：已关闭", disabled: false, onClick: () => {} }}
    scanning={false} onRescan={async () => {}} />;
  await act(async () => root.render(header));
  expect(container.querySelector("h1").textContent).toContain("CCA-App-Manager");
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ branding: { appName: "Fixture Workbench" } });
  await act(async () => root.render(<FlavorProvider>{header}</FlavorProvider>));
  expect(container.querySelector("h1").textContent).toContain("Fixture Workbench");
});

function SidebarSetupFixture({ kind = "portable", privacyMode = true, onStatus, refreshAll }) {
  const scan = {
    os: "windows",
    codex: { detected: true, installKind: kind, installRoot: "D:/private-user/portable",
      asarPath: "D:/private-user/portable/resources/app.asar", notes: [] },
    claude: { detected: false, notes: [] },
    antigravity: { detected: false, notes: [] },
  };
  const actions = useLocalization({ onStatus, refreshAll });
  return <LocalizationPage scan={scan} privacyMode={privacyMode} actions={actions} handleCodexPortableClone={vi.fn()} />;
}

test("the Codex account setup only appears in opted-in editions on Windows portable copies", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  const optedIn = { flavorId: "fixture", clientPortal: { codexInProcessSidebar: true } };
  for (const [flavor, kind, visible] of [
    [{ ...optedIn, flavorId: "community" }, "portable", false],
    [{ ...optedIn, clientPortal: { codexInProcessSidebar: false } }, "portable", false],
    [optedIn, "msix-store", false],
    [optedIn, "portable", true],
  ]) {
    ipc.getBuildFlavor.mockResolvedValue(flavor);
    await act(async () => root.render(<FlavorProvider key={JSON.stringify([flavor, kind])}>
      <BusyProvider><SidebarSetupFixture kind={kind} /></BusyProvider>
    </FlavorProvider>));
    expect(container.textContent.includes("预览安装账户侧栏")).toBe(visible);
  }
});

test("Codex account setup previews, masks the target and applies only the latest approved action", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: "fixture", clientPortal: { codexInProcessSidebar: true } });
  const refreshAll = vi.fn(async () => {});
  const onStatus = vi.fn();
  const asarPath = "D:/private-user/portable/resources/app.asar";
  ipc.invokeCommand.mockImplementation(async (command, args) => {
    if (command === "preview_codex_account_sidebar") return {
      version: "26.1120.6357.0", action: args.action, installRoot: "D:/private-user/portable",
      providerOrigin: args.action === "install" ? "https://api.example.com" : null,
      confirmation: "fixture-" + args.action,
    };
    if (command !== "apply_codex_account_sidebar") throw new Error(command);
  });
  await act(async () => root.render(<FlavorProvider><BusyProvider>
    <SidebarSetupFixture onStatus={onStatus} refreshAll={refreshAll} />
  </BusyProvider></FlavorProvider>));
  const click = async (label) => {
    const button = [...container.querySelectorAll("button")].find((button) => button.textContent === label);
    expect(button).toBeDefined();
    await act(async () => button.click());
  };
  await click("预览安装账户侧栏");
  expect(container.textContent).toContain("26.1120.6357.0");
  expect(container.querySelector('[aria-label="Codex 原侧栏账户入口"]').textContent).not.toContain("private-user");
  expect(ipc.invokeCommand).toHaveBeenNthCalledWith(1, "preview_codex_account_sidebar", { asarPath, action: "install" });
  await click("取消");
  expect(ipc.invokeCommand).toHaveBeenCalledTimes(1);
  await click("预览移除账户侧栏");
  await click("确认移除");
  expect(ipc.invokeCommand).toHaveBeenLastCalledWith("apply_codex_account_sidebar", {
    asarPath, action: "remove", confirmation: "fixture-remove",
  });
  expect(refreshAll).toHaveBeenCalledWith(true);
  expect(onStatus).toHaveBeenLastCalledWith("已移除账户入口并还原 Codex 原版文件。");
});

test("a remounted workbench attaches to progress, rejects stale snapshots, and honors the commit boundary", async () => {
  const old = Promise.withResolvers();
  let changed;
  const stop = vi.fn();
  ipc.listenOperationProgress.mockImplementation(async (handler) => { changed = handler; return stop; });
  const snapshot = (phase, cancellable) => ({
    busy: true, phase, activeCount: 1, progress: {
      operationId: "download-1", operationKind: "catalog-download", phase, cancellable,
      completedBytes: 50, totalBytes: 100, revision: 2,
    },
  });
  ipc.getOperationSnapshot.mockReturnValueOnce(old.promise).mockResolvedValue(snapshot("downloading", true));
  await act(async () => root.render(<OperationProgressBar />));
  await act(async () => changed());
  expect(container.querySelector("progress").value).toBe(50);
  await act(async () => old.resolve({ busy: false, phase: "idle", activeCount: 0 }));
  expect(container.querySelector("button").textContent).toBe("取消此操作");
  ipc.cancelOperation.mockResolvedValue("past-boundary");
  ipc.getOperationSnapshot.mockResolvedValue(snapshot("committing", false));
  await act(async () => container.querySelector("button").click());
  expect(ipc.cancelOperation).toHaveBeenCalledWith("download-1");
  expect(container.textContent).toContain("提交中");
  expect(container.textContent).toContain("已越过可取消阶段");
  expect(container.querySelector("button")).toBeNull();
  await act(async () => root.render(null));
  expect(stop).toHaveBeenCalledTimes(1);
  await act(async () => root.render(<OperationProgressBar />));
  expect(container.textContent).toContain("提交中");
  ipc.getOperationSnapshot.mockResolvedValue({ busy: false, phase: "idle", activeCount: 0 });
  await act(async () => window.dispatchEvent(new Event("focus")));
  expect(container.textContent).toBe("");
});

test("Claude Store portable clone, Claude Code statusLine, and flavor-gated in-process portals follow safety rules", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  const onStatus = vi.fn();
  const refreshAll = vi.fn(async () => {});
  const cloneClaude = vi.fn(async () => {});

  function Harness({ os = "windows", claudeKind = "portable" }) {
    const scan = {
      os,
      codex: { detected: false, notes: [] },
      claude: {
        detected: true,
        installKind: claudeKind,
        installRoot: "C:/Users/secret-user/ClaudePortable",
        appAsarPath: "C:/Users/secret-user/ClaudePortable/resources/app.asar",
        frontendAsarPath: "C:/Users/secret-user/ClaudePortable/resources/ion-dist.asar",
        hasBackup: false,
        cliDetected: true,
        notes: [],
      },
      antigravity: {
        detected: true,
        installKind: "official-installer",
        installRoot: "C:/Users/secret-user/Antigravity",
        asarPath: "C:/Users/secret-user/Antigravity/resources/app.asar",
        hasBackup: false,
        cacheDirsFound: 0,
        notes: [],
      },
    };
    const actions = useLocalization({ onStatus, refreshAll });
    return (
      <LocalizationPage
        scan={scan}
        privacyMode={true}
        actions={actions}
        handleCodexPortableClone={vi.fn()}
        handleClaudePortableClone={cloneClaude}
      />
    );
  }

  // 1. Community build: zero-implant hides BOTH Claude & Antigravity in-process portal controls,
  // while still exposing official Claude Code statusLine & Windows Store portable clone!
  ipc.getBuildFlavor.mockResolvedValue({
    flavorId: "community",
    clientPortal: { clients: { codex: true, claude: true, antigravity: true } },
  });
  await act(async () => root.render(
    <FlavorProvider key="comm-store"><BusyProvider><Harness claudeKind="msix-store" /></BusyProvider></FlavorProvider>,
  ));
  expect(container.textContent).toContain("创建便携副本");
  expect(container.textContent).toContain("启用原生状态栏");
  expect(container.textContent).not.toContain("安装进程内托盘与底栏");
  expect(container.textContent).not.toContain("安装进程内底栏与网关");

  const cloneBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "创建便携副本");
  await act(async () => cloneBtn.click());
  expect(cloneClaude).toHaveBeenCalledWith("C:/Users/secret-user/ClaudePortable");

  // Direct one-click localize on Windows Store (MSIX) Claude clones into writable portable copy & localizes in one step
  ipc.prepareClaudePortableCopy.mockResolvedValue({
    sourceRoot: "C:/Users/secret-user/ClaudePortable",
    payloadRoot: "C:/Users/secret-user/.claude/portable-app/app",
    destRoot: "C:/Users/secret-user/.claude/portable-app",
    primaryAsarPath: "C:/Users/secret-user/.claude/portable-app/app/resources/app.asar",
    secondaryAsarPath: "C:/Users/secret-user/.claude/portable-app/app/resources/ion-dist.asar",
    exePath: "C:/Users/secret-user/.claude/portable-app/app/Claude.exe",
    appVersion: "18.35363.2",
    copiedFileCount: 42,
    primaryAsarSha256: "a".repeat(64),
    secondaryAsarSha256: "b".repeat(64),
    exeSha256: "c".repeat(64),
    storeProvenanceVerified: true,
  });
  ipc.localizeClaude.mockResolvedValue({
    totalStats: { replacedCount: 120, alreadyLocalizedCount: 0, skippedTrapCount: 2 },
    patchedPrimaryEntries: ["a.js"],
    patchedSecondaryEntries: ["b.js"],
  });
  const directLocalizeBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "一键汉化");
  expect(directLocalizeBtn).toBeDefined();
  await act(async () => directLocalizeBtn.click());
  expect(ipc.prepareClaudePortableCopy).toHaveBeenCalledWith("C:/Users/secret-user/ClaudePortable");
  expect(ipc.localizeClaude).toHaveBeenCalledWith("C:/Users/secret-user/.claude/portable-app/app/resources/ion-dist.asar");
  expect(refreshAll).toHaveBeenCalledWith(true);

  // Also verify Codex Windows Store (MSIX) exposes direct 一键汉化 and refreshes even if localize fails after clone
  const codexOnStatus = vi.fn();
  const codexRefresh = vi.fn(async () => {});
  function CodexMsixHarness() {
    const scan = {
      os: "windows",
      codex: {
        detected: true,
        installKind: "msix-store",
        portableRecommended: true,
        installRoot: "C:/Program Files/WindowsApps/OpenAI.Codex",
        asarPath: "C:/Program Files/WindowsApps/OpenAI.Codex/app/resources/app.asar",
        cliDetected: true,
        hasBackup: false,
        notes: [],
      },
      claude: { detected: false, notes: [] },
      antigravity: { detected: false, notes: [] },
    };
    const actions = useLocalization({ onStatus: codexOnStatus, refreshAll: codexRefresh });
    return (
      <LocalizationPage
        scan={scan}
        privacyMode={false}
        actions={actions}
        handleCodexPortableClone={vi.fn()}
      />
    );
  }
  ipc.prepareCodexPortableCopy.mockResolvedValue({
    sourceRoot: "C:/Program Files/WindowsApps/OpenAI.Codex",
    payloadRoot: "C:/Users/demo/.codex/zh-cn-patched/app",
    destRoot: "C:/Users/demo/.codex/zh-cn-patched",
    asarPath: "C:/Users/demo/.codex/zh-cn-patched/app/resources/app.asar",
    exePath: "C:/Users/demo/.codex/zh-cn-patched/app/Codex.exe",
    appVersion: "26.1201.41126",
    copiedFileCount: 64,
    asarSha256: "d".repeat(64),
    exeSha256: "e".repeat(64),
    unpackedTreeDigest: null,
  });
  ipc.localizeCodex.mockResolvedValue({
    i18nGate: { status: "patched", changedCount: 1, recognizedCount: 1, ambiguousCount: 0 },
    menuStats: { replacedCount: 25, alreadyLocalizedCount: 0, skippedTrapCount: 0 },
    localeDetail: "已写入 zh-CN",
  });
  await act(async () => root.render(
    <FlavorProvider key="codex-msix-oneclick"><BusyProvider><CodexMsixHarness /></BusyProvider></FlavorProvider>,
  ));
  const codexDirectBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "一键汉化");
  expect(codexDirectBtn).toBeDefined();
  await act(async () => codexDirectBtn.click());
  expect(ipc.prepareCodexPortableCopy).toHaveBeenCalledWith("C:/Program Files/WindowsApps/OpenAI.Codex");
  expect(ipc.localizeCodex).toHaveBeenCalledWith("C:/Users/demo/.codex/zh-cn-patched/app/resources/app.asar");
  expect(codexRefresh).toHaveBeenCalledWith(true);

  // Re-render Claude harness before continuing section 2/3 below
  await act(async () => root.render(
    <FlavorProvider key="comm-store-after-codex"><BusyProvider><Harness claudeKind="msix-store" /></BusyProvider></FlavorProvider>,
  ));

  ipc.applyClaudeCodeStatusline.mockResolvedValue({ alreadyUpToDate: false, settingsPath: "~/.claude/settings.json" });
  const slBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "启用原生状态栏");
  await act(async () => slBtn.click());
  expect(ipc.applyClaudeCodeStatusline).toHaveBeenCalledTimes(1);

  // 2. macOS custom build: MUST hide Windows-only ASAR in-process portals!
  ipc.getBuildFlavor.mockResolvedValue({
    flavorId: "locked-fixture",
    clientPortal: { clients: { codex: true, claude: true, antigravity: true } },
  });
  await act(async () => root.render(
    <FlavorProvider key="mac-custom"><BusyProvider><Harness os="macos" claudeKind="macos-app" /></BusyProvider></FlavorProvider>,
  ));
  expect(container.textContent).not.toContain("安装进程内托盘与底栏");
  expect(container.textContent).not.toContain("安装进程内底栏与网关");

  // 3. Windows custom build on portable Claude & Antigravity: requires 2-step confirmation & masks paths
  await act(async () => root.render(
    <FlavorProvider key="win-custom"><BusyProvider><Harness os="windows" claudeKind="portable" /></BusyProvider></FlavorProvider>,
  ));
  // Scheme B auto-focuses the first detected client (Claude)
  expect(container.textContent).toContain("安装进程内托盘与底栏");

  ipc.applyClaudeInProcessPortal.mockResolvedValue({
    txId: "tx-cl-1", alreadyUpToDate: false, mainProcessChunk: ".vite/build/index.chunk-X.js", touchedEntries: ["a", "b"],
  });
  const clInit = [...container.querySelectorAll("button")].find((b) => b.textContent === "安装进程内托盘与底栏");
  await act(async () => clInit.click());
  const clGroup = container.querySelector('[aria-label="Claude Desktop 进程内入口"]');
  expect(clGroup.textContent).toContain("安装路径已隐藏");
  expect(clGroup.textContent).not.toContain("secret-user");
  const clConfirm = [...clGroup.querySelectorAll("button")].find((b) => b.textContent === "确认安装");
  await act(async () => clConfirm.click());
  expect(ipc.applyClaudeInProcessPortal).toHaveBeenCalledWith("C:/Users/secret-user/ClaudePortable/resources/app.asar", true);

  // Switch single-client focus to Antigravity in Scheme B
  const agSwitch = container.querySelector('[data-client-switch="antigravity"]');
  expect(agSwitch).toBeTruthy();
  await act(async () => agSwitch.click());
  expect(container.textContent).toContain("安装进程内底栏与网关");

  ipc.applyAntigravityInProcessPortal.mockResolvedValue({
    txId: "tx-ag-1", alreadyUpToDate: false, touchedEntries: ["a", "b", "c", "d"], routeStatePath: "state/ag.json",
  });
  const agInit = [...container.querySelectorAll("button")].find((b) => b.textContent === "安装进程内底栏与网关");
  await act(async () => agInit.click());
  const agGroup = container.querySelector('[aria-label="Antigravity 进程内底栏与原生网关"]');
  expect(agGroup.textContent).not.toContain("secret-user");
  const agConfirm = [...agGroup.querySelectorAll("button")].find((b) => b.textContent === "确认安装");
  await act(async () => agConfirm.click());
  expect(ipc.applyAntigravityInProcessPortal).toHaveBeenCalledWith("C:/Users/secret-user/Antigravity/resources/app.asar", true);
});

test("ClientPortalPage offers zero-Node native MCP local deployment for Codex sidebar and respects privacy mode", async () => {
  ipc.installCodexNativeMcpPlugin.mockResolvedValue({
    pluginName: "cca-portal-0123456789abcdef01234567-sidebar",
    installDir: "C:/Users/secret-user/cca/codex-native-mcp/cca-portal-sidebar",
    marketplaceCommand: 'codex plugin marketplace add "C:/Users/secret-user/cca/codex-native-mcp/cca-portal-sidebar"',
    alreadyInstalled: false,
  });
  const portal = {
    portalId: "demo",
    displayName: "Demo Portal",
    statusEnabled: false,
    codexInProcessSidebar: false,
    clients: { codex: true, claude: false, antigravity: false },
    presentations: { codex: "sidebar", claude: null, antigravity: null },
    actions: [{ id: "switch_official", kind: "manager_deep_link", label: "切回官方" }],
    requestedHostPlacements: [],
    allowedPortalHosts: [],
  };
  await act(async () => root.render(
    <BusyProvider>
      <ClientPortalPage
        portal={portal}
        available={["codex"]}
        privacyMode={true}
        canInstallAntigravityApp={false}
        canInstallCodexNativeMcp={true}
        canConfigureCodexSidebar={false}
        onConfigureCodexSidebar={vi.fn()}
        onSwitchQueued={vi.fn()}
      />
    </BusyProvider>,
  ));
  const select = container.querySelector("#portal-presentation");
  await act(async () => {
    select.value = "sidebar";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
  const deployBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "本机免 Node 部署原生 MCP 侧栏");
  expect(deployBtn).toBeDefined();
  await act(async () => deployBtn.click());
  expect(ipc.installCodexNativeMcpPlugin).toHaveBeenCalledTimes(1);
  expect(container.textContent).toContain("已部署免 Node 原生 MCP 侧栏插件");
  expect(container.textContent).not.toContain("secret-user");
});

function PackUpdaterFixture({ privacyMode = true, onStatus, refreshAll }) {
  const actions = useLocalization({ onStatus, refreshAll });
  return <PackUpdaterCard privacyMode={privacyMode} actions={actions} />;
}

test("PackUpdaterCard keeps remote i18n pack updates strictly user-initiated and supports sync + clear", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: "community", clientPortal: null });
  const builtinSummaries = [
    { app: "codex", locale: "zh-CN", packVersion: "0.1.0", sourceKind: "builtin", entryCount: 12, sha256: "a".repeat(64) },
    { app: "claude", locale: "zh-CN", packVersion: "0.1.0", sourceKind: "builtin", entryCount: 34, sha256: "b".repeat(64) },
    { app: "antigravity", locale: "zh-CN", packVersion: "0.1.0", sourceKind: "builtin", entryCount: 56, sha256: "c".repeat(64) },
  ];
  const updatedSummaries = [
    builtinSummaries[0],
    { app: "claude", locale: "zh-CN", packVersion: "0.2.0-hotfix", sourceKind: "verified-override", entryCount: 38, sha256: "d".repeat(64) },
    builtinSummaries[2],
  ];
  ipc.getActivePackSummaries
    .mockResolvedValueOnce(builtinSummaries)
    .mockResolvedValueOnce(updatedSummaries);
  ipc.syncRemoteI18nPacks.mockResolvedValue({
    manifestSource: "https://packs.example.com/manifest.json",
    publishedAt: "2026-12-06T12:00:00Z",
    manifestSha256: "e".repeat(64),
    updatedPacks: [updatedSummaries[1]],
  });
  ipc.clearOverrideI18nPacks.mockResolvedValue({
    removedFiles: 2,
    activePacks: builtinSummaries,
  });

  const onStatus = vi.fn();
  const refreshAll = vi.fn(async () => {});
  // 1. Privacy mode ON masks and disables remote manifest URL input & sync button
  await act(async () => root.render(
    <BusyProvider>
      <FlavorProvider>
        <PackUpdaterFixture privacyMode={true} onStatus={onStatus} refreshAll={refreshAll} />
      </FlavorProvider>
    </BusyProvider>,
  ));

  // Zero network or pack queries on initial mount
  expect(ipc.getActivePackSummaries).not.toHaveBeenCalled();
  expect(ipc.syncRemoteI18nPacks).not.toHaveBeenCalled();

  const checkBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "检查词库状态");
  expect(checkBtn).toBeDefined();
  await act(async () => checkBtn.click());
  expect(ipc.getActivePackSummaries).toHaveBeenCalledTimes(1);
  expect(container.textContent).toContain("内置离线基线");

  const maskedSection = container.querySelector('[aria-label="词库版本与 SHA-256 远程热更新"]');
  expect(maskedSection.querySelector('input[type="url"]').value).toBe("https://***");
  expect(maskedSection.querySelector('input[type="url"]').disabled).toBe(true);

  // 2. Privacy mode OFF permits explicit manifest URL + SHA-256 sync and clear
  await act(async () => root.render(
    <BusyProvider>
      <FlavorProvider>
        <PackUpdaterFixture privacyMode={false} onStatus={onStatus} refreshAll={refreshAll} />
      </FlavorProvider>
    </BusyProvider>,
  ));

  const packSection = container.querySelector('[aria-label="词库版本与 SHA-256 远程热更新"]');
  const urlInput = packSection.querySelector('input[type="url"]');
  const shaInput = packSection.querySelector('input[type="text"]');
  const setInput = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
  await act(async () => {
    setInput.call(urlInput, "https://packs.example.com/manifest.json");
    urlInput.dispatchEvent(new Event("input", { bubbles: true }));
    setInput.call(shaInput, "e".repeat(64));
    shaInput.dispatchEvent(new Event("input", { bubbles: true }));
  });

  const syncBtn = [...packSection.querySelectorAll("button")].find((b) => b.textContent === "下载并核验词库");
  await act(async () => syncBtn.click());
  expect(ipc.syncRemoteI18nPacks).toHaveBeenCalledWith("https://packs.example.com/manifest.json", "e".repeat(64));
  expect(container.textContent).toContain("远程已校验覆盖");

  const clearBtn = [...packSection.querySelectorAll("button")].find((b) => b.textContent === "恢复内置离线词库");
  await act(async () => clearBtn.click());
  expect(ipc.clearOverrideI18nPacks).toHaveBeenCalledTimes(1);
  expect(container.textContent).not.toContain("远程已校验覆盖");
});

test("App defaults to Scheme B (sidebar), switches cleanly to Scheme V (vendor topbar), and toggles theme", async () => {
  window.localStorage.removeItem("cca.ui.layout");
  window.localStorage.removeItem("cca.ui.theme");
  const { default: App } = await import("../../src/app/App");
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getPrivacyMode.mockResolvedValue(false);
  ipc.setPrivacyMode.mockResolvedValue();
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: "community", allowCustomEndpoints: true, presets: [] });
  ipc.scanAllApps.mockResolvedValue({
    os: "windows",
    arch: "x86_64",
    codex: { detected: true, installKind: "msix-store", portableRecommended: true, installRoot: "C:/WindowsApps/Codex", asarPath: "C:/WindowsApps/Codex/app.asar", cliDetected: true, hasBackup: false, notes: ["检测到微软商店 (MSIX) 版 Codex：WindowsApps 受系统保护，建议采用副本模式解包至用户目录再汉化。"] },
    claude: { detected: true, installKind: "msix-store", installRoot: "C:/WindowsApps/Claude", appAsarPath: "C:/WindowsApps/Claude/app.asar", cliDetected: false, hasStaleApiKeyHelper: false, hasBackup: false, notes: ["检测到 MSIX / AppX 布局的 Claude Desktop，WindowsApps 受系统 ACL 保护，建议点击「创建便携副本」后再汉化或安装进程内入口。"] },
    antigravity: { detected: true, installKind: "windows-user", installRoot: "C:/Users/demo/Antigravity", asarPath: "C:/Users/demo/Antigravity/app.asar", cacheDirsFound: 2, hasBackup: true, notes: [] },
  });
  ipc.listManagedInstallations.mockResolvedValue([]);
  ipc.getConfigHealth.mockResolvedValue({ status: "healthy", issueCount: 0, pendingTransactionCount: 0, issues: [], pendingTransactions: [] });
  ipc.getAuditLogs.mockResolvedValue([]);
  ipc.getConnectionStatus.mockResolvedValue({ slot: "Official", hasSavedProvider: false, recoveryPending: false });
  ipc.listenOperationProgress.mockResolvedValue(() => {});
  ipc.getOperationSnapshot.mockResolvedValue({ busy: false, phase: "idle", activeCount: 0 });
  ipc.listenConnectionImport.mockResolvedValue(() => {});
  ipc.getPendingConnectionImport.mockResolvedValue(null);
  ipc.listenQuitBlocked.mockResolvedValue(() => {});
  ipc.openRepositoryUrl.mockResolvedValue();

  try {
    await act(async () => root.render(<BusyProvider><App /></BusyProvider>));
    const shell = container.querySelector(".app-shell");
    expect(shell.dataset.layout).toBe("sidebar");
    expect(container.querySelector(".sidebar")).toBeTruthy();
    expect(container.querySelector(".client-switcher-grid")).toBeTruthy();
    expect(container.querySelector("footer")).toBeNull();

    // Community sidebar brand header stays clean (no badge/truncated subtitle clutter)
    expect(container.querySelector(".sidebar .license-pill")).toBeNull();
    expect(container.querySelector(".sidebar .brand-sub")).toBeNull();
    expect(container.querySelector(".sidebar .brand-block")?.getAttribute("title")).toContain("AGPL-3.0-only");
    // Zero-count audit badge is hidden
    expect(container.querySelector(".sidebar .nav-badge")).toBeNull();

    // Codex MSIX shows exactly ONE orange callout and deduplicates the redundant grey note-box
    expect(container.querySelectorAll(".hint-callout")).toHaveLength(1);
    expect(container.querySelectorAll(".note-box")).toHaveLength(0);
    // Expanding path drawer keeps MSIX hint visible, and switching client collapses path drawer
    const pathToggle = [...container.querySelectorAll("button")].find((b) => b.textContent.includes("路径与 ASAR"));
    await act(async () => pathToggle.click());
    expect(container.querySelector(".path-drawer")).toBeTruthy();
    expect(container.querySelectorAll(".hint-callout")).toHaveLength(1);
    const claudeCard = container.querySelector('[data-client-switch="claude"]');
    await act(async () => claudeCard.click());
    expect(container.querySelector(".path-drawer")).toBeNull();
    // Claude MSIX also shows the exact same single orange callout with zero duplicate note-box
    expect(container.querySelectorAll(".hint-callout")).toHaveLength(1);
    expect(container.querySelectorAll(".note-box")).toHaveLength(0);
    expect(container.querySelector(".hint-callout").textContent).not.toContain("进程内入口");

    // Unified "应用管理" merges localization + install/update/deep-clean into 4 crisp sidebar tabs
    expect(container.querySelector('[aria-label="词库版本与 SHA-256 远程热更新"]')).toBeNull();
    expect(container.querySelector(".tabs").children).toHaveLength(4);

    // Per-client 3-segment sub-tabs (汉化与扩展 / 安装与更新 / 清痕与卸载) work without duplicate controls
    const installSubTab = container.querySelector('[data-app-subtab="install"]');
    expect(installSubTab).toBeTruthy();
    await act(async () => installSubTab.click());
    expect(container.textContent).toContain("检查更新并拉取列表");
    expect(container.textContent).not.toContain("切换下载源");

    const cleanSubTab = container.querySelector('[data-app-subtab="clean"]');
    expect(cleanSubTab).toBeTruthy();
    await act(async () => cleanSubTab.click());
    expect(container.textContent).toContain("扫描并预览清理清单");
    expect(container.querySelector('[aria-label="选择要清理的客户端"]')).toBeNull();

    const overviewSubTab = container.querySelector('[data-app-subtab="overview"]');
    await act(async () => overviewSubTab.click());

    const verifyTabBtn = [...container.querySelectorAll(".sidebar .tab")].find((b) => b.textContent.includes("模型核验"));
    await act(async () => verifyTabBtn.click());
    expect(container.textContent).toContain("L0 接口连通性与模型列表核验");
    expect(container.textContent).not.toContain("本地操作审计日志");

    const auditTabBtn = [...container.querySelectorAll(".sidebar .tab")].find((b) => b.textContent.includes("日志与词库"));
    await act(async () => auditTabBtn.click());
    expect(container.textContent).toContain("本地操作审计日志");
    expect(container.textContent).toContain("离线词库与 SHA-256 远程热更新");
    expect(container.textContent.indexOf("离线词库与 SHA-256 远程热更新")).toBeLessThan(container.textContent.indexOf("本地操作审计日志"));

    const localizeTabBtn = [...container.querySelectorAll(".sidebar .tab")].find((b) => b.textContent.includes("应用管理"));
    await act(async () => localizeTabBtn.click());

    // Layout, theme, and GitHub controls live in sidebar bottom (not topbar), with clear user-facing labels
    const sidebarBottom = container.querySelector(".sidebar-bottom");
    expect(container.querySelector('.topbar [aria-label="切换为顶栏布局"]')).toBeNull();
    expect(container.querySelector('.topbar [aria-label="切换浅色主题"]')).toBeNull();
    const githubBtn = sidebarBottom.querySelector('[aria-label="打开 GitHub 开源仓库"]');
    expect(githubBtn).toBeTruthy();
    await act(async () => githubBtn.click());
    expect(ipc.openRepositoryUrl).toHaveBeenCalledTimes(1);

    // Switch to topbar layout from sidebar bottom (no internal "方案 B/V" jargon)
    const toVendor = sidebarBottom.querySelector('[aria-label="切换为顶栏布局"]');
    expect(toVendor).toBeTruthy();
    expect(toVendor.getAttribute("title")).not.toMatch(/方案\s*[BV]/);
    await act(async () => toVendor.click());
    expect(container.querySelector(".app-shell").dataset.layout).toBe("vendor");
    expect(window.localStorage.getItem("cca.ui.layout")).toBe("vendor");
    expect(container.querySelector('[aria-label="三大客户端入口"]')).toBeTruthy();
    expect(container.querySelector("footer")).toBeNull();

    // Navigate across vendor tabs (Claude -> Antigravity -> Gemini Verify jump -> Audit+Packs)
    const claudeTab = [...container.querySelectorAll(".vendor-tab")].find((b) => b.textContent === "Claude");
    await act(async () => claudeTab.click());
    expect(container.textContent).toContain("Claude Desktop / Code");
    expect(container.textContent).toContain("接口与槽位切换");

    const agTab = [...container.querySelectorAll(".vendor-tab")].find((b) => b.textContent === "Antigravity");
    await act(async () => agTab.click());
    expect(container.textContent).toContain("Antigravity Desktop");
    expect(container.textContent).toContain("Gemini / Antigravity 协议与模型核验");
    expect(container.textContent).not.toContain("品牌标题策略");
    const jumpBtn = [...container.querySelectorAll("button")].find((b) => b.textContent.includes("前往模型核验"));
    await act(async () => jumpBtn.click());
    expect(container.textContent).toContain("L0 接口连通性与模型列表核验");
    // Jumping from Antigravity switches protocol to gemini AND updates default Base URL automatically
    const verifyInputs = [...container.querySelectorAll("input")];
    expect(verifyInputs.some((input) => input.value === "https://generativelanguage.googleapis.com")).toBe(true);

    // Topbar layout shares the same "日志与词库" page and drops duplicate status-bar link
    expect(container.querySelector(".status-bar-link")).toBeNull();
    const vendorAuditTab = [...container.querySelectorAll(".tool-tab")].find((b) => b.textContent.includes("日志与词库"));
    expect(vendorAuditTab).toBeTruthy();
    await act(async () => vendorAuditTab.click());
    expect(container.textContent).toContain("本地操作审计日志");
    expect(container.textContent).toContain("离线词库与 SHA-256 远程热更新");
    expect(container.textContent.indexOf("离线词库与 SHA-256 远程热更新")).toBeLessThan(container.textContent.indexOf("本地操作审计日志"));

    // Toggle theme to light and back, and switch back to sidebar layout
    const lightBtn = container.querySelector('[aria-label="切换浅色主题"]');
    await act(async () => lightBtn.click());
    expect(document.documentElement.dataset.theme).toBe("light");

    const toSidebar = container.querySelector('[aria-label="切换为侧栏布局"]');
    expect(toSidebar).toBeTruthy();
    expect(toSidebar.getAttribute("title")).not.toMatch(/方案\s*[BV]/);
    await act(async () => toSidebar.click());
    expect(container.querySelector(".app-shell").dataset.layout).toBe("sidebar");
    expect(window.localStorage.getItem("cca.ui.layout")).toBe("sidebar");
  } finally {
    window.localStorage.removeItem("cca.ui.layout");
    window.localStorage.removeItem("cca.ui.theme");
    document.documentElement.dataset.theme = "dark";
  }
});

test("UI/UX regressions: focusCodex does not lock navigation, tabs support WAI-ARIA + keyboard, Verification labels bind and Scheme V preserves verifier state, BusyButton renders spinner", async () => {
  const { default: App } = await import("../../src/app/App");
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getPrivacyMode.mockResolvedValue(false);
  ipc.setPrivacyMode.mockResolvedValue();
  ipc.getBuildFlavor.mockResolvedValue({
    flavorId: "fixture",
    allowCustomEndpoints: true,
    presets: [],
    clientPortal: {
      displayName: "快捷入口",
      codexInProcessSidebar: true,
      statusEnabled: false,
      clients: { codex: true, claude: false, antigravity: false },
      actions: [{ id: "switch_official", label: "切回官方", kind: "manager_deep_link" }],
    },
  });
  ipc.scanAllApps.mockResolvedValue({
    os: "windows",
    arch: "x86_64",
    codex: { detected: true, installKind: "portable", installRoot: "C:/Apps/Codex", asarPath: "C:/Apps/Codex/app.asar", cliDetected: true, hasBackup: true, notes: [] },
    claude: { detected: true, installKind: "windows-user", installRoot: "C:/Apps/Claude", appAsarPath: "C:/Apps/Claude/app.asar", cliDetected: true, hasStaleApiKeyHelper: false, hasBackup: false, notes: [] },
    antigravity: { detected: false, notes: [] },
  });
  ipc.listManagedInstallations.mockResolvedValue([]);
  ipc.getConfigHealth.mockResolvedValue({ status: "healthy", issueCount: 0, pendingTransactionCount: 0, issues: [], pendingTransactions: [] });
  ipc.getAuditLogs.mockResolvedValue([]);
  ipc.getConnectionStatus.mockResolvedValue({ slot: "Official", hasSavedProvider: false, recoveryPending: false });
  ipc.listenOperationProgress.mockResolvedValue(() => {});
  ipc.getOperationSnapshot.mockResolvedValue({ busy: false, phase: "idle", activeCount: 0 });
  ipc.listenConnectionImport.mockResolvedValue(() => {});
  ipc.getPendingConnectionImport.mockResolvedValue(null);
  ipc.listenQuitBlocked.mockResolvedValue(() => {});

  try {
    await act(async () => root.render(<BusyProvider><App /></BusyProvider>));

    // Active sidebar tab sets aria-current="page"
    const localizeNav = [...container.querySelectorAll(".sidebar .tab")].find((b) => b.textContent.includes("应用管理"));
    expect(localizeNav.getAttribute("aria-current")).toBe("page");

    // Navigate to Portal -> click "前往设置 Codex 原侧栏" (triggers focusCodex)
    const portalNav = [...container.querySelectorAll(".sidebar .tab")].find((b) => b.textContent.includes("快捷入口"));
    await act(async () => portalNav.click());
    const goSetup = [...container.querySelectorAll("button")].find((b) => b.textContent.includes("前往设置 Codex 原侧栏"));
    expect(goSetup).toBeTruthy();
    await act(async () => goSetup.click());

    // After one-shot focusCodex, user MUST still be able to switch client and sub-tabs!
    const installSubTab = container.querySelector('[data-app-subtab="install"]');
    await act(async () => installSubTab.click());
    expect(installSubTab.getAttribute("aria-selected")).toBe("true");
    expect(container.querySelector('[role="tabpanel"]')).toBeTruthy();

    const claudeCard = container.querySelector('[data-client-switch="claude"]');
    await act(async () => claudeCard.click());
    expect(claudeCard.getAttribute("aria-selected")).toBe("true");
    expect(container.textContent).toContain("Claude Desktop / Code");

    // Keyboard ArrowRight on client switcher moves focus to Antigravity
    const clientTabList = container.querySelector('[aria-label="选择客户端工作区"]');
    await act(async () => {
      clientTabList.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    expect(container.querySelector('[data-client-switch="antigravity"]').getAttribute("aria-selected")).toBe("true");

    // Switch to Vendor Topbar layout -> open Model Verification -> verify bound labels & state persistence across tab switch
    const toVendor = container.querySelector('[aria-label="切换为顶栏布局"]');
    await act(async () => toVendor.click());
    const verifyTool = [...container.querySelectorAll(".tool-tab")].find((b) => b.textContent.includes("模型核验"));
    await act(async () => verifyTool.click());
    expect(verifyTool.getAttribute("aria-current")).toBe("page");

    const protocolLabel = [...container.querySelectorAll("label")].find((l) => l.textContent.trim() === "协议类型");
    expect(protocolLabel?.getAttribute("for")).toBeTruthy();
    expect(container.querySelector(`#${CSS.escape(protocolLabel.getAttribute("for"))}`)?.tagName).toBe("SELECT");

    const modelInput = container.querySelector('input[placeholder*="gpt-5"]');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(modelInput, "persisted-model-id");
      modelInput.dispatchEvent(new Event("input", { bubbles: true }));
    });

    // Switch away to Codex and back to Verify in Scheme V -> model input stays preserved!
    const codexVendorTab = [...container.querySelectorAll(".vendor-tab")].find((b) => b.textContent.includes("Codex"));
    await act(async () => codexVendorTab.click());
    await act(async () => verifyTool.click());
    expect(container.querySelector('input[placeholder*="gpt-5"]').value).toBe("persisted-model-id");

    // Desktop shortcuts: Ctrl+5 switches to Audit in Vendor layout, ignored when focused inside an input, Ctrl+Shift+P toggles privacy
    const activeInput = container.querySelector('input[placeholder*="gpt-5"]');
    await act(async () => {
      activeInput.dispatchEvent(new KeyboardEvent("keydown", { key: "5", ctrlKey: true, bubbles: true }));
    });
    expect(verifyTool.getAttribute("aria-current")).toBe("page");

    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "5", ctrlKey: true, bubbles: true }));
    });
    expect(container.textContent).toContain("本地操作审计日志");

    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "P", ctrlKey: true, shiftKey: true, bubbles: true }));
    });
    expect(ipc.setPrivacyMode).toHaveBeenCalledWith(true);

    // BusyButton renders visual spinner while pending without altering label text
    const pendingTask = Promise.withResolvers();
    await act(async () => root.render(
      <BusyProvider>
        <BusyButton busyKey="spinner-check" className="btn" onAction={() => pendingTask.promise}>执行测试</BusyButton>
      </BusyProvider>,
    ));
    const btn = container.querySelector("button");
    expect(btn.querySelector(".btn-spinner")).toBeNull();
    await act(async () => btn.click());
    expect(btn.disabled).toBe(true);
    expect(btn.getAttribute("aria-busy")).toBe("true");
    expect(btn.querySelector(".btn-spinner")).toBeTruthy();
    expect(btn.textContent).toBe("执行测试");
    await act(async () => pendingTask.resolve());
    expect(btn.querySelector(".btn-spinner")).toBeNull();
  } finally {
    window.localStorage.removeItem("cca.ui.layout");
    window.localStorage.removeItem("cca.ui.theme");
    document.documentElement.dataset.theme = "dark";
  }
});

