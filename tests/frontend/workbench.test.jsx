import { afterEach, beforeEach, expect, test, vi } from "vitest";
import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { BusyButton, BusyProvider } from "../../src/shared/BusyButton";
import { FlavorProvider } from "../../src/app/FlavorContext";
import { WorkbenchHeader } from "../../src/app/WorkbenchHeader";
import { OperationProgressBar } from "../../src/app/OperationProgressBar";
import { LocalizationPage, PackUpdaterCard } from "../../src/features/localization/LocalizationPage";
import { DEFAULT_REPO_I18N_PACKS_MANIFEST_URL } from "../../src/features/lifecycle/catalogSources";
import { SidebarAppManagementPage } from "../../src/features/localization/SidebarAppManagementPage";
import { DeepCleanSection } from "../../src/features/lifecycle/DeepCleanSection";
import {
  applyDeepCleanPreviewResult,
  beginDeepCleanPreview,
  createInitialDeepCleanState,
} from "../../src/features/lifecycle/deepCleanState";
import { ClientPathInspector } from "../../src/features/localization/ClientPathInspector";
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

test("OperationProgressBar renders multiple concurrent operations and cancels them independently", async () => {
  ipc.listenOperationProgress.mockResolvedValue(vi.fn());
  const dualSnapshot = {
    busy: true,
    phase: "downloading",
    activeCount: 2,
    operationKind: "catalog-download:antigravity",
    progress: {
      operationId: "op-ag",
      operationKind: "catalog-download:antigravity",
      phase: "downloading",
      cancellable: true,
      completedBytes: 40,
      totalBytes: 100,
      revision: 3,
    },
    operations: [
      {
        operationId: "op-ag",
        operationKind: "catalog-download:antigravity",
        phase: "downloading",
        cancellable: true,
        completedBytes: 40,
        totalBytes: 100,
        revision: 3,
      },
      {
        operationId: "op-codex",
        operationKind: "catalog-download:codex",
        phase: "downloading",
        cancellable: true,
        completedBytes: 20,
        totalBytes: 100,
        revision: 2,
      },
    ],
  };
  ipc.getOperationSnapshot.mockResolvedValue(dualSnapshot);
  await act(async () => root.render(<BusyProvider><OperationProgressBar /></BusyProvider>));

  const cards = [...container.querySelectorAll(".op-progress-toast")];
  expect(cards).toHaveLength(2);
  expect(cards[0].textContent).toContain("下载 Antigravity");
  expect(cards[0].textContent).toContain("40%");
  expect(cards[1].textContent).toContain("下载 Codex");
  expect(cards[1].textContent).toContain("20%");

  ipc.cancelOperation.mockResolvedValue("accepted");
  await act(async () => cards[0].querySelector("button").click());
  expect(ipc.cancelOperation).toHaveBeenCalledTimes(1);
  expect(ipc.cancelOperation).toHaveBeenCalledWith("op-ag");

  const updatedCards = [...container.querySelectorAll(".op-progress-toast")];
  expect(updatedCards[0].querySelector("button").textContent).toBe("已请求取消");
  expect(updatedCards[0].querySelector("button").disabled).toBe(true);
  expect(updatedCards[1].querySelector("button").textContent).toBe("取消此操作");
  expect(updatedCards[1].querySelector("button").disabled).toBe(false);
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
  // exposes official Claude Code statusLine, and keeps MSIX portable cloning transparent behind 一键汉化!
  ipc.getBuildFlavor.mockResolvedValue({
    flavorId: "community",
    clientPortal: { clients: { codex: true, claude: true, antigravity: true } },
  });
  await act(async () => root.render(
    <FlavorProvider key="comm-store"><BusyProvider><Harness claudeKind="msix-store" /></BusyProvider></FlavorProvider>,
  ));
  expect(container.textContent).toContain("启用原生状态栏");
  expect(container.textContent).not.toContain("安装进程内托盘与底栏");
  expect(container.textContent).not.toContain("安装进程内底栏与网关");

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

  // Manual portable copy creation & path inspection live in ClientPathInspector (高级工具)
  function PathInspectorHarness() {
    const scan = {
      os: "windows",
      codex: { detected: false, notes: [] },
      claude: {
        detected: true,
        installKind: "msix-store",
        installRoot: "C:/Users/secret-user/ClaudePortable",
        appAsarPath: "C:/Users/secret-user/ClaudePortable/resources/app.asar",
        frontendAsarPath: "C:/Users/secret-user/ClaudePortable/resources/ion-dist.asar",
        hasBackup: false,
        cliDetected: true,
        notes: [],
      },
      antigravity: { detected: false, notes: [] },
    };
    const actions = useLocalization({ onStatus, refreshAll });
    return (
      <ClientPathInspector
        scan={scan}
        privacyMode={true}
        actions={actions}
        onClaudePortableClone={cloneClaude}
      />
    );
  }
  await act(async () => root.render(
    <FlavorProvider key="path-inspector"><BusyProvider><PathInspectorHarness /></BusyProvider></FlavorProvider>,
  ));
  expect(container.textContent).not.toContain("secret-user");
  const cloneBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "创建便携副本");
  expect(cloneBtn).toBeDefined();
  await act(async () => cloneBtn.click());
  expect(cloneClaude).toHaveBeenCalledWith("C:/Users/secret-user/ClaudePortable");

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
  const clGroup = container.querySelector('[aria-label="Claude 桌面端进程内入口"]');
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
  await act(async () => select.click());
  const sidebarOption = [...select.closest(".custom-select").querySelectorAll('[role="option"]')].find(
    (o) => o.dataset.value === "sidebar",
  );
  await act(async () => sidebarOption.click());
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
  expect(container.textContent).toContain("内置词库");

  const maskedSection = container.querySelector('[aria-label="词库版本与远程更新"]');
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

  const packSection = container.querySelector('[aria-label="词库版本与远程更新"]');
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

test("App renders floating monochrome dock without sidebar in default light mode, switches cleanly across 3-step home / clean / advanced tools, uses zero native selects, and toggles dark theme", async () => {
  window.localStorage.removeItem("cca.ui.theme");
  const { default: App } = await import("../../src/app/App");
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getPrivacyMode.mockResolvedValue(false);
  ipc.setPrivacyMode.mockResolvedValue();
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: "community", allowCustomEndpoints: true, presets: [] });
  ipc.scanAllApps.mockResolvedValue({
    os: "windows",
    arch: "x86_64",
    codex: { detected: true, installKind: "msix-store", portableRecommended: true, installRoot: "C:/WindowsApps/Codex", asarPath: "C:/WindowsApps/Codex/app.asar", cliDetected: true, hasBackup: false, notes: [] },
    claude: { detected: true, installKind: "msix-store", installRoot: "C:/WindowsApps/Claude", appAsarPath: "C:/WindowsApps/Claude/app.asar", cliDetected: true, hasStaleApiKeyHelper: false, hasBackup: false, notes: [] },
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
    // Floating top dock layout (no left sidebar), default light mode (warm paper), zero native <select>
    expect(container.querySelector(".sidebar")).toBeNull();
    expect(container.querySelector(".floating-dock")).toBeTruthy();
    expect(container.querySelector("select")).toBeNull();
    expect(container.querySelector('[aria-label="切换为顶栏布局"]')).toBeNull();
    expect(document.documentElement.dataset.theme).toBe("light");
    expect(document.documentElement.classList.contains("dark")).toBe(false);
    expect(container.querySelector("footer")).toBeNull();

    // Community header stays clean
    expect(container.querySelector(".floating-dock .license-pill")).toBeNull();
    expect(container.querySelector(".floating-dock .brand-sub")).toBeNull();
    expect(container.querySelector(".floating-dock .brand-block")?.getAttribute("title")).toContain("AGPL-3.0-only");
    expect(container.querySelector(".floating-dock .nav-badge")).toBeNull();

    // Zero AI-slop callouts or note-box elements
    expect(container.querySelectorAll(".hint-callout")).toHaveLength(0);
    expect(container.querySelectorAll(".note-box")).toHaveLength(0);

    // 3-step homepage with top recessed Claude / Codex / Antigravity well + localized Claude 桌面端 label
    expect(container.querySelector(".client-well")).toBeTruthy();
    expect(container.querySelector('[aria-label="第 1 步：安装客户端"]')).toBeTruthy();
    expect(container.querySelector('[aria-label="第 2 步：汉化增强"]')).toBeTruthy();
    expect(container.querySelector('[aria-label="第 3 步：配置接口"]')).toBeTruthy();
    expect(container.textContent).toContain("Claude 桌面端");
    expect(container.textContent).not.toContain("Claude Desktop");
    expect(container.textContent).not.toContain("品牌标题策略");

    // Claude Desktop is placed first and selected by default before Claude Code, with companion sync enabled
    const claudeSubTabs = [...container.querySelectorAll('[aria-label="选择 Claude 客户端"] [role="tab"]')];
    expect(claudeSubTabs.map((t) => t.textContent?.trim())).toEqual(["Claude 桌面端", "Claude Code"]);
    expect(claudeSubTabs[0].getAttribute("aria-selected")).toBe("true");
    expect(container.querySelector("#connection-sync-companion")?.checked).toBe(true);

    // Step 3 defaults directly to provider API form on official slot (no redundant 官方订阅 dropdown)
    expect(container.querySelector("#connection-mode")).toBeNull();
    expect(container.querySelector("#connection-url")).toBeTruthy();
    expect(container.querySelector("#connection-api-key")).toBeTruthy();
    expect([...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === "切回官方默认")).toBeUndefined();

    // Switching to Antigravity shows native ~/.gemini/config/config.json gateway form with protocol selector
    const agTab = container.querySelector('[data-client-switch="antigravity"]');
    await act(async () => agTab.click());
    expect(container.querySelector("#connection-protocol")).toBeTruthy();
    expect(container.querySelector("#connection-url")).toBeTruthy();
    expect(container.querySelector("#connection-model")).toBeTruthy();
    expect(container.querySelector("#connection-api-key")).toBeTruthy();
    expect(container.querySelector("#connection-sonnetModel")).toBeNull();

    // Floating dock navigation holds 开始使用 + 清理与卸载 + 高级工具
    expect(container.querySelector(".tabs").children).toHaveLength(3);
    const cleanNav = [...container.querySelectorAll(".floating-dock .nav-item")].find((b) => b.textContent.includes("清理与卸载"));
    await act(async () => cleanNav.click());
    expect(container.textContent).toContain("仅清缓存");
    expect(container.textContent).toContain("彻底卸载");

    // Advanced tools houses verify / catalog / packs+paths / audit+privacy with zero native <select>
    const advNav = [...container.querySelectorAll(".floating-dock .nav-item")].find((b) => b.textContent.includes("高级工具"));
    expect(advNav).toBeTruthy();
    await act(async () => advNav.click());
    expect(container.textContent).toContain("模型核验");
    expect(container.querySelector("select")).toBeNull();

    const auditSeg = [...container.querySelectorAll('[aria-label="高级工具分类"] button')].find((b) => b.textContent.includes("日志与隐私"));
    await act(async () => auditSeg.click());
    expect(container.textContent).toContain("操作审计日志");

    const packsSeg = [...container.querySelectorAll('[aria-label="高级工具分类"] button')].find((b) => b.textContent.includes("词库与路径"));
    await act(async () => packsSeg.click());
    expect(container.textContent).toContain("中文词库更新");
    expect(container.textContent).toContain("安装路径与 ASAR 详情");

    // Floating dock utility bar: GitHub repo + Dark/Light theme toggle
    const utilityBar = container.querySelector(".floating-utility-bar");
    const githubBtn = utilityBar.querySelector('[aria-label="打开 GitHub 开源仓库"]');
    expect(githubBtn).toBeTruthy();
    await act(async () => githubBtn.click());
    expect(ipc.openRepositoryUrl).toHaveBeenCalledTimes(1);

    const darkBtn = utilityBar.querySelector('[aria-label="切换深色主题"]');
    expect(darkBtn).toBeTruthy();
    await act(async () => darkBtn.click());
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(document.documentElement.classList.contains("dark")).toBe(true);
    expect(window.localStorage.getItem("cca.ui.theme")).toBe("dark");
  } finally {
    window.localStorage.removeItem("cca.ui.theme");
    document.documentElement.dataset.theme = "light";
    document.documentElement.classList.remove("dark");
  }
});

test("Claude step 3 hides the sub-client switcher and companion sync checkbox when Claude Code CLI is not installed", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: "community", allowCustomEndpoints: true, presets: [] });
  ipc.getConnectionStatus.mockResolvedValue({ slot: "Official", hasSavedProvider: false, recoveryPending: false });
  const scan = {
    os: "windows",
    arch: "x86_64",
    codex: { detected: false, notes: [] },
    claude: {
      detected: true,
      installKind: "msix-store",
      installRoot: "C:/WindowsApps/Claude",
      appAsarPath: "C:/WindowsApps/Claude/app.asar",
      cliDetected: false,
      hasStaleApiKeyHelper: false,
      hasBackup: false,
      notes: [],
    },
    antigravity: { detected: false, notes: [] },
  };
  function DesktopOnlyHarness() {
    const actions = useLocalization({ onStatus: vi.fn(), refreshAll: vi.fn(async () => {}) });
    return <LocalizationPage scan={scan} privacyMode={false} actions={actions} selectedClient="claude" />;
  }
  await act(async () =>
    root.render(
      <FlavorProvider key="claude-desktop-only">
        <BusyProvider>
          <DesktopOnlyHarness />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );
  expect(container.querySelector('[aria-label="选择 Claude 客户端"]')).toBeNull();
  expect(container.querySelector("#connection-sync-companion")).toBeNull();
  expect(ipc.getConnectionStatus).toHaveBeenCalledWith("claude-desktop");
});

test("UI/UX regressions: focusCodex does not lock navigation, tabs support WAI-ARIA + keyboard, Verification labels bind to custom Select, shortcuts respect inputs, BusyButton renders spinner", async () => {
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

    // Active floating dock tab sets aria-current="page"
    const startNav = [...container.querySelectorAll(".floating-dock .nav-item")].find((b) => b.textContent.includes("开始使用"));
    expect(startNav.getAttribute("aria-current")).toBe("page");

    // Navigate to Portal -> click "前往设置 Codex 原侧栏" (triggers focusCodex)
    const portalNav = [...container.querySelectorAll(".floating-dock .nav-item")].find((b) => b.textContent.includes("快捷入口"));
    await act(async () => portalNav.click());
    const goSetup = [...container.querySelectorAll("button")].find((b) => b.textContent.includes("前往设置 Codex 原侧栏"));
    expect(goSetup).toBeTruthy();
    await act(async () => goSetup.click());

    // After one-shot focusCodex, user MUST still be able to switch clients!
    const claudeCard = container.querySelector('[data-client-switch="claude"]');
    await act(async () => claudeCard.click());
    expect(claudeCard.getAttribute("aria-selected")).toBe("true");
    expect(container.querySelector('[role="tabpanel"]')).toBeTruthy();

    // Keyboard ArrowRight on client well moves from Claude -> Codex -> Antigravity
    const clientTabList = container.querySelector('[aria-label="选择客户端"]');
    await act(async () => {
      clientTabList.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    expect(container.querySelector('[data-client-switch="codex"]').getAttribute("aria-selected")).toBe("true");
    await act(async () => {
      clientTabList.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    expect(container.querySelector('[data-client-switch="antigravity"]').getAttribute("aria-selected")).toBe("true");

    // Open 高级工具 -> 模型核验: verify bound labels to custom combobox Select & verifier state persistence across tab switch
    const advNav = [...container.querySelectorAll(".floating-dock .nav-item")].find((b) => b.textContent.includes("高级工具"));
    await act(async () => advNav.click());
    expect(advNav.getAttribute("aria-current")).toBe("page");

    const protocolLabel = [...container.querySelectorAll("label")].find((l) => l.textContent.trim() === "协议类型");
    expect(protocolLabel?.getAttribute("for")).toBeTruthy();
    const protocolTrigger = container.querySelector(`#${CSS.escape(protocolLabel.getAttribute("for"))}`);
    expect(protocolTrigger?.getAttribute("role")).toBe("combobox");
    // Keyboard navigation on custom Select (ArrowDown -> ArrowDown -> Enter selects Anthropic)
    await act(async () => {
      protocolTrigger.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
    });
    expect(protocolTrigger.getAttribute("aria-expanded")).toBe("true");
    await act(async () => {
      protocolTrigger.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
      protocolTrigger.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(protocolTrigger.dataset.value).toBe("anthropic");
    // Switch back to openai for gpt-6 model input check below
    await act(async () => protocolTrigger.click());
    await act(async () => {
      const openaiOpt = [...protocolTrigger.closest(".custom-select").querySelectorAll('[role="option"]')].find(
        (o) => o.dataset.value === "openai",
      );
      openaiOpt.click();
    });

    const modelInput = container.querySelector('input[placeholder*="gpt-6"]');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(modelInput, "persisted-model-id");
      modelInput.dispatchEvent(new Event("input", { bubbles: true }));
    });

    // Switch away to 开始使用 and back to 高级工具 -> model input stays preserved!
    await act(async () => startNav.click());
    await act(async () => advNav.click());
    expect(container.querySelector('input[placeholder*="gpt-6"]').value).toBe("persisted-model-id");

    // Desktop shortcuts: Ctrl+2 ignored while typing in input; outside input switches to 清理与卸载; Ctrl+Shift+P toggles privacy
    const activeInput = container.querySelector('input[placeholder*="gpt-6"]');
    await act(async () => {
      activeInput.dispatchEvent(new KeyboardEvent("keydown", { key: "2", ctrlKey: true, bubbles: true }));
    });
    expect(advNav.getAttribute("aria-current")).toBe("page");

    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "2", ctrlKey: true, bubbles: true }));
    });
    expect(container.textContent).toContain("仅清缓存");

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
    window.localStorage.removeItem("cca.ui.theme");
    window.localStorage.removeItem("cca.ui.layout");
    document.documentElement.dataset.theme = "light";
    document.documentElement.dataset.layout = "dock";
    document.documentElement.classList.remove("dark");
  }
});

test("App switches to Sidebar layout as second style with full legacy IA, zero native selects, keep-alive verification, shortcuts, and seamless switch back to Floating Dock", async () => {
  window.localStorage.removeItem("cca.ui.theme");
  window.localStorage.removeItem("cca.ui.layout");
  const { default: App } = await import("../../src/app/App");
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getPrivacyMode.mockResolvedValue(false);
  ipc.setPrivacyMode.mockResolvedValue();
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: "community", allowCustomEndpoints: true, presets: [] });
  ipc.scanAllApps.mockResolvedValue({
    os: "windows",
    arch: "x86_64",
    codex: {
      detected: true,
      installKind: "msix-store",
      portableRecommended: true,
      installRoot: "C:/WindowsApps/Codex",
      asarPath: "C:/WindowsApps/Codex/app.asar",
      appVersion: "26.1201.41126",
      cliDetected: true,
      hasBackup: false,
      notes: [],
    },
    claude: {
      detected: true,
      installKind: "windows-user",
      installRoot: "C:/Users/demo/Claude",
      appAsarPath: "C:/Users/demo/Claude/app.asar",
      appVersion: "1.2.3",
      cliDetected: true,
      hasStaleApiKeyHelper: false,
      hasBackup: true,
      notes: [],
    },
    antigravity: {
      detected: true,
      installKind: "windows-user",
      installRoot: "C:/Users/demo/Antigravity",
      asarPath: "C:/Users/demo/Antigravity/app.asar",
      cacheDirsFound: 2,
      hasBackup: true,
      notes: [],
    },
  });
  ipc.listManagedInstallations.mockResolvedValue([]);
  ipc.getConfigHealth.mockResolvedValue({
    status: "healthy",
    issueCount: 0,
    pendingTransactionCount: 0,
    issues: [],
    pendingTransactions: [],
  });
  ipc.getAuditLogs.mockResolvedValue([
    {
      timestamp: "2026-12-09T10:00:00Z",
      action: "localize_claude",
      targetPath: "C:/Users/demo/Claude/app.asar",
      beforeSha256: "a".repeat(64),
      afterSha256: "b".repeat(64),
      note: "ok",
    },
  ]);
  ipc.getConnectionStatus.mockResolvedValue({
    slot: "Official",
    hasSavedProvider: false,
    recoveryPending: false,
  });
  ipc.listenOperationProgress.mockResolvedValue(() => {});
  ipc.getOperationSnapshot.mockResolvedValue({ busy: false, phase: "idle", activeCount: 0 });
  ipc.listenConnectionImport.mockResolvedValue(() => {});
  ipc.getPendingConnectionImport.mockResolvedValue(null);
  ipc.listenQuitBlocked.mockResolvedValue(() => {});
  ipc.openRepositoryUrl.mockResolvedValue();

  try {
    await act(async () => root.render(<BusyProvider><App /></BusyProvider>));

    // Starts in default Floating Dock layout with layout switch button in utility bar
    expect(container.querySelector(".app-shell").dataset.layout).toBe("dock");
    expect(container.querySelector(".floating-dock")).toBeTruthy();
    expect(container.querySelector(".sidebar")).toBeNull();
    const toSidebarBtn = container.querySelector('.floating-utility-bar [aria-label="切换为侧栏布局"]');
    expect(toSidebarBtn).toBeTruthy();

    // Switch to Style 2: Sidebar layout
    await act(async () => toSidebarBtn.click());
    expect(window.localStorage.getItem("cca.ui.layout")).toBe("sidebar");
    expect(container.querySelector(".app-shell").dataset.layout).toBe("sidebar");
    expect(container.querySelector(".sidebar")).toBeTruthy();
    expect(container.querySelector(".floating-dock")).toBeNull();
    expect(container.querySelector("select")).toBeNull();
    expect(container.querySelectorAll(".hint-callout")).toHaveLength(0);
    expect(container.querySelectorAll(".note-box")).toHaveLength(0);

    // Community sidebar stays minimal and exposes 4 primary tabs + sticky topbar
    expect(container.querySelector(".sidebar .license-pill")).toBeNull();
    expect(container.querySelector(".sidebar .brand-sub")).toBeNull();
    expect(container.querySelector(".sidebar .brand-block")?.getAttribute("title")).toContain("AGPL-3.0-only");
    expect(container.querySelector(".sidebar-tabs").children).toHaveLength(4);
    expect(container.querySelector(".sidebar-topbar .topbar-title").textContent).toBe("应用管理");

    // App Management: custom Select update bar, 3-client switcher cards + keyboard nav, expandable path drawer, 3 sub-tabs
    expect(container.querySelector('[aria-label="快速切换更新源"]')?.getAttribute("role")).toBe("combobox");
    const switcherList = container.querySelector('[aria-label="选择客户端工作区"]');
    expect(switcherList).toBeTruthy();
    expect(container.querySelector('[data-client-switch="claude"]').getAttribute("aria-selected")).toBe("true");
    await act(async () => {
      switcherList.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    expect(container.querySelector('[data-client-switch="codex"]').getAttribute("aria-selected")).toBe("true");

    // Expandable Path & ASAR drawer + hero overflow menu (更新词库) with pure-text buttons
    const heroActions = container.querySelector(".client-hero-actions");
    expect(heroActions).toBeTruthy();
    const heroTextBtns = [...heroActions.querySelectorAll("button:not(.step-more-btn)")];
    expect(heroTextBtns.every((b) => b.querySelector("svg") === null)).toBe(true);
    const heroMoreBtn = heroActions.querySelector('button[aria-label="更多客户端操作"]');
    expect(heroMoreBtn).toBeTruthy();
    await act(async () => heroMoreBtn.click());
    const heroMenu = container.querySelector('[role="menu"][aria-label="更多客户端操作"]');
    expect(heroMenu).toBeTruthy();
    expect(heroMenu.textContent).toContain("更新词库");
    await act(async () => heroMoreBtn.click());

    const pathToggle = [...container.querySelectorAll("button")].find((b) => b.textContent.includes("路径与 ASAR"));
    expect(pathToggle).toBeTruthy();
    await act(async () => pathToggle.click());
    expect(container.textContent).toContain("检查 ASAR 信息");

    // Per-client sub-tabs: 汉化与扩展 -> 安装与更新 -> 清理与卸载
    const subTabList = container.querySelector('[aria-label="当前客户端管理分区"]');
    expect(subTabList).toBeTruthy();
    await act(async () => {
      subTabList.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    expect(container.querySelector('[data-app-subtab="install"]').getAttribute("aria-selected")).toBe("true");
    expect(container.textContent).toContain("安装包列表");
    expect(container.querySelector("select")).toBeNull();

    await act(async () => {
      subTabList.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    expect(container.querySelector('[data-app-subtab="clean"]').getAttribute("aria-selected")).toBe("true");
    expect(container.textContent).toContain("仅清缓存");

    // Switch back to overview and jump to 日志与词库 via quick strip; PackUpdaterCard sits above AuditLogPanel
    await act(async () => container.querySelector('[data-app-subtab="overview"]').click());
    const openAuditBtn = [...container.querySelectorAll("button")].find((b) => b.textContent.includes("管理离线与远程词库"));
    expect(openAuditBtn).toBeTruthy();
    await act(async () => openAuditBtn.click());
    expect(container.querySelector(".sidebar-topbar .topbar-title").textContent).toBe("操作日志与词库管理");
    const packEl = container.querySelector('[aria-label="词库版本与远程更新"]');
    const auditHeading = [...container.querySelectorAll("h2, h3")].find((el) => el.textContent.includes("操作审计日志"));
    expect(packEl).toBeTruthy();
    expect(auditHeading).toBeTruthy();
    expect(Boolean(packEl.compareDocumentPosition(auditHeading) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);

    // 接口配置 uses custom Select (zero native selects)
    const connectNav = [...container.querySelectorAll(".sidebar-tab")].find((b) => b.textContent.includes("接口配置"));
    await act(async () => connectNav.click());
    expect(container.querySelector(".sidebar-topbar .topbar-title").textContent).toBe("接口配置与切换");
    expect(container.querySelector("#connection-client")?.getAttribute("role")).toBe("combobox");
    expect(container.querySelector("select")).toBeNull();

    // 模型核验 keeps state alive across sidebar tab switches and shortcuts ignore focused inputs
    const verifyNav = [...container.querySelectorAll(".sidebar-tab")].find((b) => b.textContent.includes("模型核验"));
    await act(async () => verifyNav.click());
    expect(container.querySelector(".sidebar-topbar .topbar-title").textContent).toBe("模型与协议核验");
    expect(container.querySelector("select")).toBeNull();
    const modelInput = container.querySelector('input[placeholder*="gpt-6"]');
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(modelInput, "sidebar-persisted-model");
      modelInput.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      modelInput.dispatchEvent(new KeyboardEvent("keydown", { key: "1", ctrlKey: true, bubbles: true }));
    });
    expect(verifyNav.getAttribute("aria-current")).toBe("page");

    // Outside input: Ctrl+2 switches to 接口配置, Ctrl+3 returns to 模型核验 with state preserved
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "2", ctrlKey: true, bubbles: true }));
    });
    expect(connectNav.getAttribute("aria-current")).toBe("page");
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "3", ctrlKey: true, bubbles: true }));
    });
    expect(container.querySelector('input[placeholder*="gpt-6"]').value).toBe("sidebar-persisted-model");

    // Ctrl+1 -> 应用管理, Ctrl+Shift+P -> toggles privacy
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "1", ctrlKey: true, bubbles: true }));
    });
    expect(container.querySelector(".sidebar-topbar .topbar-title").textContent).toBe("应用管理");
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "P", ctrlKey: true, shiftKey: true, bubbles: true }));
    });
    expect(ipc.setPrivacyMode).toHaveBeenCalledWith(true);

    // Sidebar bottom utility bar: GitHub, Theme toggle, and switch back to Floating Dock
    const sidebarUtil = container.querySelector(".sidebar-utility-bar");
    await act(async () => sidebarUtil.querySelector('[aria-label="打开 GitHub 开源仓库"]').click());
    expect(ipc.openRepositoryUrl).toHaveBeenCalledTimes(1);

    await act(async () => sidebarUtil.querySelector('[aria-label="切换深色主题"]').click());
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(document.documentElement.classList.contains("dark")).toBe(true);

    const toDockBtn = sidebarUtil.querySelector('[aria-label="切换为悬浮顶栏布局"]');
    expect(toDockBtn).toBeTruthy();
    await act(async () => toDockBtn.click());
    expect(window.localStorage.getItem("cca.ui.layout")).toBe("dock");
    expect(container.querySelector(".floating-dock")).toBeTruthy();
    expect(container.querySelector(".sidebar")).toBeNull();
  } finally {
    window.localStorage.removeItem("cca.ui.theme");
    window.localStorage.removeItem("cca.ui.layout");
    document.documentElement.dataset.theme = "light";
    document.documentElement.dataset.layout = "dock";
    document.documentElement.classList.remove("dark");
  }
});

test("Sidebar layout boots from persisted preference, supports portal Ctrl+5 shortcut, and focusCodex never locks client switching", async () => {
  window.localStorage.setItem("cca.ui.layout", "sidebar");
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
    codex: {
      detected: true,
      installKind: "portable",
      installRoot: "C:/Apps/Codex",
      asarPath: "C:/Apps/Codex/app.asar",
      cliDetected: true,
      hasBackup: true,
      notes: [],
    },
    claude: {
      detected: true,
      installKind: "windows-user",
      installRoot: "C:/Apps/Claude",
      appAsarPath: "C:/Apps/Claude/app.asar",
      cliDetected: true,
      hasStaleApiKeyHelper: false,
      hasBackup: false,
      notes: [],
    },
    antigravity: { detected: false, notes: [] },
  });
  ipc.listManagedInstallations.mockResolvedValue([]);
  ipc.getConfigHealth.mockResolvedValue({
    status: "healthy",
    issueCount: 0,
    pendingTransactionCount: 0,
    issues: [],
    pendingTransactions: [],
  });
  ipc.getAuditLogs.mockResolvedValue([]);
  ipc.getConnectionStatus.mockResolvedValue({
    slot: "Official",
    hasSavedProvider: false,
    recoveryPending: false,
  });
  ipc.listenOperationProgress.mockResolvedValue(() => {});
  ipc.getOperationSnapshot.mockResolvedValue({ busy: false, phase: "idle", activeCount: 0 });
  ipc.listenConnectionImport.mockResolvedValue(() => {});
  ipc.getPendingConnectionImport.mockResolvedValue(null);
  ipc.listenQuitBlocked.mockResolvedValue(() => {});

  try {
    await act(async () => root.render(<BusyProvider><App /></BusyProvider>));
    expect(container.querySelector(".sidebar")).toBeTruthy();
    expect(container.querySelector(".sidebar-tabs").children).toHaveLength(5);

    // Ctrl+5 jumps to Portal tab
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "5", ctrlKey: true, bubbles: true }));
    });
    expect(container.querySelector(".sidebar-topbar .topbar-title").textContent).toBe("快捷入口");

    // Click "前往设置 Codex 原侧栏" -> focuses Codex in 应用管理 without locking navigation
    const goSetup = [...container.querySelectorAll("button")].find((b) =>
      b.textContent.includes("前往设置 Codex 原侧栏"),
    );
    expect(goSetup).toBeTruthy();
    await act(async () => goSetup.click());
    expect(container.querySelector('[data-client-switch="codex"]').getAttribute("aria-selected")).toBe("true");
    expect(container.textContent).toContain("预览安装账户侧栏");

    // User can immediately switch back to Claude without being locked
    const claudeCard = container.querySelector('[data-client-switch="claude"]');
    await act(async () => claudeCard.click());
    expect(claudeCard.getAttribute("aria-selected")).toBe("true");
  } finally {
    window.localStorage.removeItem("cca.ui.layout");
    window.localStorage.removeItem("cca.ui.theme");
    document.documentElement.dataset.layout = "dock";
    document.documentElement.dataset.theme = "light";
    document.documentElement.classList.remove("dark");
  }
});

test("one-click localization prompts to close running app and auto-continues after confirmation", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: "community", clientPortal: null });
  const onStatus = vi.fn();
  const refreshAll = vi.fn(async () => {});
  const refreshAuditLogs = vi.fn(async () => {});

  function AgDockHarness() {
    const scan = {
      os: "windows",
      arch: "x86_64",
      codex: { detected: false, notes: [] },
      claude: { detected: false, notes: [] },
      antigravity: {
        detected: true,
        installKind: "windows-user",
        installRoot: "C:/Users/demo/AppData/Local/Programs/Antigravity",
        asarPath: "C:/Users/demo/AppData/Local/Programs/Antigravity/resources/app.asar",
        appVersion: "2.39.0",
        hasBackup: false,
        cacheDirsFound: 2,
        notes: [],
      },
    };
    const actions = useLocalization({ onStatus, refreshAll, refreshAuditLogs });
    return (
      <LocalizationPage
        scan={scan}
        privacyMode={false}
        actions={actions}
        selectedClient="antigravity"
      />
    );
  }

  const runningErr = {
    code: "process_running",
    message:
      "检测到目标进程正在运行（Antigravity.exe），为防止文件锁冲突与补丁损坏，请先完全退出应用后再执行操作。",
  };

  ipc.localizeAntigravity
    .mockRejectedValueOnce(runningErr)
    .mockRejectedValueOnce(runningErr)
    .mockResolvedValueOnce({
      entryCount: 5300,
      clearedCacheDirs: ["Cache", "Code Cache"],
      skippedCacheDirs: [],
    });
  ipc.closeAppProcesses.mockResolvedValue({
    app: "antigravity",
    closedProcesses: ["Antigravity.exe"],
    remainingProcesses: [],
    alreadyStopped: false,
    usedForce: true,
    guidance: "已关闭目标应用进程（Antigravity.exe）。",
  });

  await act(async () => root.render(
    <FlavorProvider key="ag-running-prompt">
      <BusyProvider><AgDockHarness /></BusyProvider>
    </FlavorProvider>,
  ));

  const findButton = (label) =>
    [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === label);

  // 1. Clicking 一键汉化 while Antigravity is running opens the modal instead of flashing an error banner.
  await act(async () => findButton("一键汉化").click());
  const dialog1 = container.querySelector('[role="alertdialog"]');
  expect(dialog1).toBeTruthy();
  expect(dialog1.textContent).toContain("Antigravity 正在运行");
  expect(dialog1.textContent).toContain("Antigravity.exe");
  expect(dialog1.textContent).toContain("后台驻留");
  expect(onStatus).not.toHaveBeenCalled();

  // 2. Clicking 取消 dismisses cleanly without closing any process.
  await act(async () => findButton("取消").click());
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
  expect(ipc.closeAppProcesses).not.toHaveBeenCalled();

  // 3. Clicking 一键汉化 again and confirming 关闭并继续汉化 closes the app and retries automatically.
  await act(async () => findButton("一键汉化").click());
  expect(container.querySelector('[role="alertdialog"]')).toBeTruthy();
  await act(async () => findButton("关闭并继续汉化").click());

  expect(ipc.closeAppProcesses).toHaveBeenCalledWith(
    "antigravity",
    "C:/Users/demo/AppData/Local/Programs/Antigravity",
  );
  expect(ipc.localizeAntigravity).toHaveBeenCalledTimes(3);
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
  expect(refreshAll).toHaveBeenCalledTimes(1);
  expect(refreshAuditLogs).toHaveBeenCalledTimes(1);
  expect(onStatus).toHaveBeenLastCalledWith("Antigravity 汉化完成（加载 5300 条词库，清理 2 处缓存）。");
});

test("running-app prompt also works in sidebar layout, handles close failures, and skips re-cloning MSIX on step-2 retry", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: "community", clientPortal: null });
  const onStatus = vi.fn();
  const refreshAll = vi.fn(async () => {});

  function SidebarHarness({ client = "claude" }) {
    const scan = {
      os: "windows",
      arch: "x86_64",
      codex: {
        detected: true,
        installKind: "msix-store",
        installRoot: "C:/Program Files/WindowsApps/OpenAI.Codex",
        asarPath: "C:/Program Files/WindowsApps/OpenAI.Codex/app/resources/app.asar",
        portableRecommended: true,
        hasBackup: false,
        notes: [],
      },
      claude: {
        detected: true,
        installKind: "portable",
        installRoot: "C:/Users/demo/ClaudePortable",
        appAsarPath: "C:/Users/demo/ClaudePortable/app/resources/app.asar",
        frontendAsarPath: "C:/Users/demo/ClaudePortable/app/resources/ion-dist.asar",
        hasBackup: false,
        cliDetected: false,
        notes: [],
      },
      antigravity: { detected: false, notes: [] },
    };
    const actions = useLocalization({ onStatus, refreshAll });
    return (
      <SidebarAppManagementPage
        scan={scan}
        privacyMode={false}
        actions={actions}
        selectedClient={client}
        handleCodexPortableClone={vi.fn()}
      />
    );
  }

  const findButton = (label) =>
    [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === label);

  // Case A: Sidebar Claude close failure reports structured permission error and does NOT retry localize.
  ipc.localizeClaude.mockRejectedValueOnce({
    code: "process_running",
    message: "检测到目标进程正在运行（Claude.exe、cowork-svc.exe），请先完全退出。",
  });
  ipc.closeAppProcesses.mockRejectedValueOnce({
    code: "permission",
    message: "未能关闭目标进程（Claude.exe）：权限不足，请手动退出后重试。",
  });

  await act(async () => root.render(
    <FlavorProvider key="sb-claude-fail">
      <BusyProvider><SidebarHarness client="claude" /></BusyProvider>
    </FlavorProvider>,
  ));

  await act(async () => findButton("一键汉化").click());
  const claudeDialog = container.querySelector('[role="alertdialog"]');
  expect(claudeDialog).toBeTruthy();
  expect(claudeDialog.textContent).toContain("Claude.exe、cowork-svc.exe");
  await act(async () => findButton("关闭并继续汉化").click());

  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
  expect(ipc.closeAppProcesses).toHaveBeenCalledWith("claude", "C:/Users/demo/ClaudePortable");
  expect(ipc.localizeClaude).toHaveBeenCalledTimes(1);
  expect(onStatus).toHaveBeenLastCalledWith(expect.stringContaining("关闭 Claude 失败"));

  // Case B: Codex MSIX step 1 succeeds, step 2 hits process_running -> retry only re-runs localizeCodex (no re-clone).
  ipc.prepareCodexPortableCopy.mockResolvedValueOnce({
    sourceRoot: "C:/Program Files/WindowsApps/OpenAI.Codex",
    destRoot: "C:/Users/demo/AppData/Local/CCA-App-Manager/CodexPortable",
    asarPath: "C:/Users/demo/AppData/Local/CCA-App-Manager/CodexPortable/app/resources/app.asar",
    appVersion: "26.1120.0",
  });
  ipc.localizeCodex
    .mockRejectedValueOnce({
      code: "process_running",
      message: "检测到目标进程正在运行（ChatGPT.exe），请先完全退出。",
    })
    .mockResolvedValueOnce({ menuStats: { replacedCount: 42 } });
  ipc.closeAppProcesses.mockResolvedValueOnce({
    app: "codex",
    closedProcesses: ["ChatGPT.exe"],
    remainingProcesses: [],
    alreadyStopped: false,
    usedForce: false,
    guidance: "已关闭目标应用进程（ChatGPT.exe）。",
  });

  await act(async () => root.render(
    <FlavorProvider key="sb-codex-msix">
      <BusyProvider><SidebarHarness client="codex" /></BusyProvider>
    </FlavorProvider>,
  ));

  await act(async () => findButton("一键汉化").click());
  const codexDialog = container.querySelector('[role="alertdialog"]');
  expect(codexDialog).toBeTruthy();
  expect(codexDialog.textContent).toContain("Codex 正在运行");
  expect(codexDialog.textContent).toContain("ChatGPT.exe");
  await act(async () => findButton("关闭并继续汉化").click());

  expect(ipc.prepareCodexPortableCopy).toHaveBeenCalledTimes(1);
  expect(ipc.closeAppProcesses).toHaveBeenCalledWith(
    "codex",
    "C:/Users/demo/AppData/Local/CCA-App-Manager/CodexPortable",
  );
  expect(ipc.localizeCodex).toHaveBeenCalledTimes(2);
  expect(onStatus).toHaveBeenLastCalledWith("Codex 汉化完成（v26.1120.0）。");
});

test("background-only process hint, restore prompt, Deep Clean close-and-rescan, and error toast close action work end-to-end", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: "community", clientPortal: null });
  const onStatus = vi.fn();
  const refreshAll = vi.fn(async () => {});

  // 1. Background-only restore prompt in LocalizationPage
  function AgRestoreHarness() {
    const scan = {
      os: "windows",
      arch: "x86_64",
      codex: { detected: false, notes: [] },
      claude: { detected: false, notes: [] },
      antigravity: {
        detected: true,
        installKind: "windows-user",
        installRoot: "C:/Users/demo/AppData/Local/Programs/Antigravity",
        asarPath: "C:/Users/demo/AppData/Local/Programs/Antigravity/resources/app.asar",
        appVersion: "2.39.0",
        hasBackup: true,
        cacheDirsFound: 1,
        notes: [],
      },
    };
    const actions = useLocalization({ onStatus, refreshAll });
    return (
      <LocalizationPage
        scan={scan}
        privacyMode={false}
        actions={actions}
        selectedClient="antigravity"
      />
    );
  }

  ipc.restoreAntigravityLocalization
    .mockRejectedValueOnce({
      code: "process_running",
      message:
        "检测到目标进程正在运行（Antigravity.exe），当前均为后台无窗口进程（可能驻留在系统托盘或后台服务），为防止文件锁冲突与补丁损坏，请先完全退出应用后再执行操作。",
    })
    .mockResolvedValueOnce({ clearedCacheDirs: [], skippedCacheDirs: [] });
  ipc.closeAppProcesses.mockResolvedValue({
    app: "antigravity",
    closedProcesses: ["Antigravity.exe"],
    remainingProcesses: [],
    alreadyStopped: false,
    usedForce: true,
    guidance: "已关闭目标应用进程（Antigravity.exe）。",
  });

  await act(async () => root.render(
    <FlavorProvider key="ag-bg-restore">
      <BusyProvider><AgRestoreHarness /></BusyProvider>
    </FlavorProvider>,
  ));

  const findButton = (label) =>
    [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === label);

  await act(async () => findButton("一键还原").click());
  const bgDialog = container.querySelector('[role="alertdialog"]');
  expect(bgDialog).toBeTruthy();
  expect(bgDialog.textContent).toContain("Antigravity 仍有后台进程运行");
  expect(bgDialog.textContent).toContain("后台无窗口进程");
  expect(findButton("关闭并继续还原")).toBeTruthy();
  await act(async () => findButton("关闭并继续还原").click());
  expect(ipc.closeAppProcesses).toHaveBeenCalledWith(
    "antigravity",
    "C:/Users/demo/AppData/Local/Programs/Antigravity",
  );
  expect(ipc.restoreAntigravityLocalization).toHaveBeenCalledTimes(2);
  expect(onStatus).toHaveBeenLastCalledWith("Antigravity 已还原为原版界面并清理旧缓存。");

  // 2. DeepCleanSection running-process banner offers 关闭并重新扫描 with confirmation dialog
  const initDc = createInitialDeepCleanState("antigravity", "clean-traces-only");
  const reqDc = beginDeepCleanPreview(initDc, "antigravity");
  const loadedDc = applyDeepCleanPreviewResult(reqDc.state, reqDc.requestSeq, {
    app: "antigravity",
    mode: "clean-traces-only",
    effectiveSelection: reqDc.effectiveSelection,
    installedDetected: true,
    runningProcesses: ["Antigravity.exe"],
    items: [],
    protectedItems: [],
    advisories: [],
    totalDiscoveredBytes: 0,
    totalRemoveBytes: 0,
    removeItemCount: 0,
    l4ConfirmationRequired: false,
    planDigest: "digest-ag-1",
  });
  const handlePreviewDeepClean = vi.fn(async () => {});
  const dcLifecycle = {
    scan: {
      os: "windows",
      arch: "x86_64",
      codex: { detected: false, notes: [] },
      claude: { detected: false, notes: [] },
      antigravity: {
        detected: true,
        installRoot: "C:/Users/demo/AppData/Local/Programs/Antigravity",
        notes: [],
      },
    },
    busyAction: false,
    deepCleanApp: loadedDc.selectedApp,
    deepCleanSelection: loadedDc.selection,
    deepCleanPlan: loadedDc.plan,
    deepCleanPreviewError: null,
    deepCleanPreviewLoading: false,
    canConfirmDeepClean: false,
    lastDeepCleanReport: null,
    handleSelectDeepCleanApp: vi.fn(),
    handleSelectDeepCleanMode: vi.fn(),
    handleUpdateDeepCleanSelection: vi.fn(),
    handleCloseDeepCleanPreview: vi.fn(),
    handlePreviewDeepClean,
    handleExecuteDeepClean: vi.fn(async () => {}),
  };

  await act(async () => root.render(
    <BusyProvider>
      <DeepCleanSection privacyMode={false} lifecycle={dcLifecycle} />
    </BusyProvider>,
  ));

  expect(findButton("关闭 Antigravity 并重新扫描")).toBeTruthy();
  await act(async () => findButton("关闭 Antigravity 并重新扫描").click());
  const dcDialog = container.querySelector('[role="alertdialog"]');
  expect(dcDialog).toBeTruthy();
  expect(dcDialog.textContent).toContain("Antigravity 正在运行");
  await act(async () => findButton("关闭并重新扫描").click());
  expect(handlePreviewDeepClean).toHaveBeenCalledWith("antigravity", loadedDc.selection);

  // 3. App error toast renders fallback 关闭 Antigravity button on generic process_running failure
  const { default: App } = await import("../../src/app/App");
  window.localStorage.removeItem("cca.ui.layout");
  window.localStorage.removeItem("cca.ui.theme");
  ipc.getPrivacyMode.mockResolvedValue(false);
  ipc.scanAllApps.mockResolvedValue({
    scannedAt: "2026-12-10T12:00:00Z",
    os: "windows",
    arch: "x86_64",
    codex: { detected: false, notes: [] },
    claude: { detected: false, notes: [] },
    antigravity: {
      detected: true,
      installKind: "windows-user",
      installRoot: "C:/Users/demo/AppData/Local/Programs/Antigravity",
      asarPath: "C:/Users/demo/AppData/Local/Programs/Antigravity/resources/app.asar",
      appVersion: "2.39.0",
      hasBackup: false,
      cacheDirsFound: 0,
      notes: [],
    },
  });
  ipc.listManagedInstallations.mockResolvedValue([]);
  ipc.getConfigHealth.mockResolvedValue({
    checkedAt: "2026-12-10T12:00:00Z",
    status: "warning",
    issueCount: 1,
    pendingTransactionCount: 1,
    issues: [],
    pendingTransactions: [
      {
        app: "antigravity",
        installRoot: "C:/Users/demo/AppData/Local/Programs/Antigravity",
        txId: "tx-pending-1",
        action: "localize",
        state: "committing",
        blockedExternalChange: false,
        updatedAt: "2026-12-10T11:59:00Z",
        note: "pending",
      },
    ],
  });
  ipc.getAuditLogs.mockResolvedValue([]);
  ipc.getConnectionStatus.mockResolvedValue({
    slot: "Official",
    hasSavedProvider: false,
    recoveryPending: false,
  });
  ipc.listenOperationProgress.mockResolvedValue(() => {});
  ipc.getOperationSnapshot.mockResolvedValue({ busy: false, phase: "idle", activeCount: 0 });
  ipc.listenConnectionImport.mockResolvedValue(() => {});
  ipc.getPendingConnectionImport.mockResolvedValue(null);
  ipc.listenQuitBlocked.mockResolvedValue(() => {});
  ipc.recoverPendingTransaction.mockRejectedValueOnce({
    code: "process_running",
    message:
      "检测到目标进程正在运行（Antigravity.exe），当前均为后台无窗口进程（可能驻留在系统托盘或后台服务），为防止文件锁冲突与补丁损坏，请先完全退出应用后再执行操作。",
  });

  await act(async () => root.render(<BusyProvider><App /></BusyProvider>));
  const recoverBtn = [...container.querySelectorAll("button")].find((b) =>
    b.textContent?.includes("继续完成恢复"),
  );
  expect(recoverBtn).toBeTruthy();
  await act(async () => recoverBtn.click());

  // Error toast appears with fallback 关闭 Antigravity button
  const toastCloseBtn = findButton("关闭 Antigravity");
  expect(toastCloseBtn).toBeTruthy();
  await act(async () => toastCloseBtn.click());

  const toastDialog = container.querySelector('[role="alertdialog"]');
  expect(toastDialog).toBeTruthy();
  expect(toastDialog.textContent).toContain("Antigravity 仍有后台进程运行");
  await act(async () => findButton("立即关闭 Antigravity").click());

  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
  expect(container.textContent).toContain("已关闭 Antigravity，现在可以重试刚才的操作。");
});

test("unverified version change opens confirmation dialog, accepts baseline, and auto-continues localization", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: "community", clientPortal: null });
  const onStatus = vi.fn();
  const refreshAll = vi.fn(async () => {});
  const refreshAuditLogs = vi.fn(async () => {});

  const asarPath = "C:/Users/demo/AppData/Local/Programs/Antigravity/resources/app.asar";
  const installRoot = "C:/Users/demo/AppData/Local/Programs/Antigravity";

  function AgUnverifiedHarness() {
    const scan = {
      os: "windows",
      arch: "x86_64",
      codex: { detected: false, notes: [] },
      claude: { detected: false, notes: [] },
      antigravity: {
        detected: true,
        installKind: "windows-user",
        installRoot,
        asarPath,
        appVersion: "2.40.0",
        hasBackup: false,
        cacheDirsFound: 1,
        notes: [],
      },
    };
    const actions = useLocalization({ onStatus, refreshAll, refreshAuditLogs });
    return (
      <LocalizationPage
        scan={scan}
        privacyMode={false}
        actions={actions}
        selectedClient="antigravity"
      />
    );
  }

  const runningErr = {
    code: "process_running",
    message:
      "检测到目标进程正在运行（Antigravity.exe），为防止文件锁冲突与补丁损坏，请先完全退出应用后再执行操作。",
  };
  const unverifiedUnsignedErr = {
    code: "precondition_failed",
    message:
      "baseline state 'UnverifiedVersionChange' refuses operation: 检测到新版本且内部结构自洽，但未通过官方来源验签；已保留旧基线并默认阻断自动升级，仅在显式接纳后可建档为本机基线。",
  };
  const unverifiedSigErr = {
    code: "signature_failed",
    message:
      "baseline state 'UnverifiedVersionChange' refuses operation: 检测到新版本且内部结构自洽，但未通过官方来源验签；已保留旧基线并默认阻断自动升级，仅在显式接纳后可建档为本机基线。",
  };

  ipc.localizeAntigravity
    .mockRejectedValueOnce(unverifiedUnsignedErr)
    .mockRejectedValueOnce(runningErr)
    .mockRejectedValueOnce(unverifiedSigErr)
    .mockResolvedValueOnce({
      entryCount: 5300,
      clearedCacheDirs: ["Cache"],
      skippedCacheDirs: [],
    });
  ipc.closeAppProcesses.mockResolvedValue({
    app: "antigravity",
    closedProcesses: ["Antigravity.exe"],
    remainingProcesses: [],
    alreadyStopped: false,
    usedForce: false,
    guidance: "已关闭目标应用进程（Antigravity.exe）。",
  });
  ipc.acceptUnverifiedVersion.mockResolvedValue({
    app: "antigravity",
    appVersion: "2.40.0",
    backupId: "bak-local-1",
    baselineProvenance: "RecordedLocalInitialBaseline",
    fileCount: 1,
  });

  await act(async () => root.render(
    <FlavorProvider key="ag-unverified-prompt">
      <BusyProvider><AgUnverifiedHarness /></BusyProvider>
    </FlavorProvider>,
  ));

  const findButton = (label) =>
    [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === label);

  // 1. Direct UnverifiedVersionChange opens dialog; Cancel leaves baseline untouched.
  await act(async () => findButton("一键汉化").click());
  const dialog1 = container.querySelector('[role="alertdialog"]');
  expect(dialog1).toBeTruthy();
  expect(dialog1.textContent).toContain("检测到 Antigravity 已更新 v2.40.0");
  expect(dialog1.textContent).toContain("旧版本备份将完整归档保留");
  await act(async () => findButton("取消").click());
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
  expect(ipc.acceptUnverifiedVersion).not.toHaveBeenCalled();

  // 2. Chained recovery: running process -> user closes app -> retry hits signature_failed UnverifiedVersionChange -> dialog -> accept -> succeeds!
  await act(async () => findButton("一键汉化").click());
  expect(container.querySelector('[role="alertdialog"]')?.textContent).toContain("Antigravity 正在运行");
  await act(async () => findButton("关闭并继续汉化").click());

  const dialog2 = container.querySelector('[role="alertdialog"]');
  expect(dialog2).toBeTruthy();
  expect(dialog2.textContent).toContain("官方代码签名核验未通过");
  await act(async () => findButton("接纳新版本并继续汉化").click());

  expect(ipc.acceptUnverifiedVersion).toHaveBeenCalledWith("antigravity", asarPath);
  expect(ipc.localizeAntigravity).toHaveBeenCalledTimes(4);
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
  expect(refreshAll).toHaveBeenCalledTimes(1);
  expect(onStatus).toHaveBeenLastCalledWith("Antigravity 汉化完成（加载 5300 条词库，清理 1 处缓存）。");
});

test("completed localization card shows launch button before relocalize and invokes launchDesktopApp", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: "community", clientPortal: null });
  const onStatus = vi.fn();
  const refreshAll = vi.fn(async () => {});
  const refreshAuditLogs = vi.fn(async () => {});
  const installRoot = "C:/Users/demo/AppData/Local/Programs/Antigravity";
  const asarPath = `${installRoot}/resources/app.asar`;

  ipc.launchDesktopApp.mockResolvedValue({
    app: "antigravity",
    installRoot,
    launchedPath: `${installRoot}/Antigravity.exe`,
  });

  function AgDoneHarness() {
    const scan = {
      os: "windows",
      arch: "x86_64",
      codex: { detected: false, notes: [] },
      claude: { detected: false, notes: [] },
      antigravity: {
        detected: true,
        installKind: "windows-user",
        installRoot,
        asarPath,
        appVersion: "2.39.0",
        hasBackup: true,
        cacheDirsFound: 1,
        notes: [],
      },
    };
    const actions = useLocalization({ onStatus, refreshAll, refreshAuditLogs });
    const mockLifecycle = {
      activeDownloadSource: {
        id: "github-mirror-gh-proxy",
        label: "国内镜像 · gh-proxy.com",
        kind: "builtin",
        manifestUrl: "https://raw.githubusercontent.com/zanescope/cca-app-mirror/main/catalog/catalog.json",
        expectedManifestSha256: null,
        mirrorPrefix: "https://gh-proxy.com/",
      },
      allDownloadSources: [
        {
          id: "github-mirror-gh-proxy",
          label: "国内镜像 · gh-proxy.com",
          kind: "builtin",
          manifestUrl: "https://raw.githubusercontent.com/zanescope/cca-app-mirror/main/catalog/catalog.json",
          expectedManifestSha256: null,
          mirrorPrefix: "https://gh-proxy.com/",
        },
        {
          id: "github-official",
          label: "GitHub 直连",
          kind: "builtin",
          manifestUrl: "https://raw.githubusercontent.com/zanescope/cca-app-mirror/main/catalog/catalog.json",
          expectedManifestSha256: null,
          mirrorPrefix: null,
        },
      ],
      selectDownloadSource: vi.fn(),
      busyAction: false,
      busyByClient: {},
      clientUpdates: null,
      cachedUpdatesByClient: {},
      handleCheckClientUpdates: vi.fn(),
      handleOneClickInstallClient: vi.fn(),
    };
    return (
      <LocalizationPage
        scan={scan}
        privacyMode={false}
        actions={actions}
        lifecycle={mockLifecycle}
        selectedClient="antigravity"
      />
    );
  }

  await act(async () => root.render(
    <FlavorProvider key="ag-launch-done">
      <BusyProvider><AgDoneHarness /></BusyProvider>
    </FlavorProvider>,
  ));

  // 打开应用 + 切换线路 are grouped on the right of the client switcher with pure text (no icons).
  const actionGroup = container.querySelector(".client-well-wrap .client-action-group");
  expect(actionGroup).toBeTruthy();
  const launchBtn = actionGroup.querySelector("button.client-launch-btn");
  expect(launchBtn).toBeTruthy();
  expect(launchBtn.textContent?.trim()).toBe("打开应用");
  expect(launchBtn.querySelector("svg")).toBeNull();
  expect(launchBtn.disabled).toBe(false);
  const routeBtn = actionGroup.querySelector("button.client-route-btn");
  expect(routeBtn).toBeTruthy();
  expect(routeBtn.textContent?.trim()).toBe("切换线路");
  expect(routeBtn.querySelector("svg")).toBeNull();

  const step2 = container.querySelector('[aria-label="第 2 步：汉化增强"]');
  expect(step2).toBeTruthy();
  const buttonEls = [...step2.querySelectorAll("button")];
  expect(buttonEls.map((b) => b.getAttribute("aria-label") || b.textContent?.trim())).toEqual([
    "一键还原",
    "更多汉化操作",
  ]);
  expect(buttonEls.every((b) => b.classList.contains("step-inline-btn"))).toBe(true);

  // Clicking ··· exposes 重新汉化 and 更新词库 inside the overflow menu.
  await act(async () => buttonEls[1].click());
  const moreMenu = step2.querySelector('[role="menu"][aria-label="更多汉化操作"]');
  expect(moreMenu).toBeTruthy();
  const moreItems = [...moreMenu.querySelectorAll('[role="menuitem"]')];
  expect(moreItems.map((m) => m.textContent?.trim())).toEqual(["重新汉化", "更新词库"]);

  // Clicking 更新词库 opens PackUpdaterDialog pre-filled with this repo's remote URL and active route mirror.
  ipc.getActivePackSummaries.mockResolvedValueOnce([
    { app: "antigravity", locale: "zh-CN", packVersion: "2026.12.13", sourceKind: "builtin", entryCount: 9733 },
  ]);
  await act(async () => moreItems[1].click());
  const packDialog = container.querySelector('[role="dialog"]');
  expect(packDialog).toBeTruthy();
  expect(packDialog.textContent).toContain("更新中文词库");
  expect(packDialog.textContent).toContain("9733");
  expect(packDialog.textContent).toContain("当前线路：国内镜像 · gh-proxy.com");
  const urlInput = packDialog.querySelector('input[type="url"]');
  expect(urlInput.value).toBe(DEFAULT_REPO_I18N_PACKS_MANIFEST_URL);

  // Sync button works in 1 click without requiring a manual SHA-256 and routes through active mirrorPrefix!
  ipc.syncRemoteI18nPacks.mockResolvedValueOnce({
    manifestSource: `https://gh-proxy.com/${DEFAULT_REPO_I18N_PACKS_MANIFEST_URL}`,
    publishedAt: "2026-12-13T15:00:00Z",
    manifestSha256: "f".repeat(64),
    updatedPacks: [
      { app: "antigravity", locale: "zh-CN", packVersion: "0.4.1-remote", sourceKind: "verified-override", entryCount: 9750 },
    ],
  });
  ipc.getActivePackSummaries.mockResolvedValueOnce([
    { app: "antigravity", locale: "zh-CN", packVersion: "0.4.1-remote", sourceKind: "verified-override", entryCount: 9750 },
  ]);
  const syncDialogBtn = [...packDialog.querySelectorAll("button")].find((b) => b.textContent?.trim() === "下载并核验词库");
  expect(syncDialogBtn.disabled).toBe(false);
  await act(async () => syncDialogBtn.click());
  expect(ipc.syncRemoteI18nPacks).toHaveBeenCalledWith(
    DEFAULT_REPO_I18N_PACKS_MANIFEST_URL,
    null,
    "https://gh-proxy.com/",
  );

  await act(async () => [...packDialog.querySelectorAll("button")].find((b) => b.textContent?.trim() === "关闭").click());
  expect(container.querySelector('[role="dialog"]')).toBeNull();

  await act(async () => launchBtn.click());
  expect(ipc.launchDesktopApp).toHaveBeenCalledWith("antigravity", installRoot);
  expect(refreshAuditLogs).toHaveBeenCalledTimes(1);
  expect(onStatus).toHaveBeenLastCalledWith("已打开 Antigravity。");

  // After 一键还原, backup baseline remains on disk (hasBackup: true) while localized flips to false:
  // Step 2 MUST leave done state and show 一键汉化 + ··· (containing 更新词库).
  function AgRestoredHarness() {
    const scan = {
      os: "windows",
      arch: "x86_64",
      codex: { detected: false, notes: [] },
      claude: { detected: false, notes: [] },
      antigravity: {
        detected: true,
        installKind: "windows-user",
        installRoot,
        asarPath,
        appVersion: "2.39.0",
        hasBackup: true,
        localized: false,
        cacheDirsFound: 0,
        notes: [],
      },
    };
    const actions = useLocalization({ onStatus, refreshAll, refreshAuditLogs });
    return (
      <LocalizationPage
        scan={scan}
        privacyMode={false}
        actions={actions}
        selectedClient="antigravity"
      />
    );
  }

  await act(async () => root.render(
    <FlavorProvider key="ag-restored-clean">
      <BusyProvider><AgRestoredHarness /></BusyProvider>
    </FlavorProvider>,
  ));

  const restoredStep2 = container.querySelector('[aria-label="第 2 步：汉化增强"]');
  expect(restoredStep2).toBeTruthy();
  expect(restoredStep2.classList.contains("step-card--done")).toBe(false);
  expect(restoredStep2.textContent).toContain("当前为原版，已保留备份");
  const restoredButtons = [...restoredStep2.querySelectorAll("button")];
  expect(restoredButtons.map((b) => b.getAttribute("aria-label") || b.textContent?.trim())).toEqual([
    "一键汉化",
    "更多汉化操作",
  ]);
  expect(restoredButtons[0].classList.contains("btn-primary")).toBe(true);
  await act(async () => restoredButtons[1].click());
  const restoredMenu = restoredStep2.querySelector('[role="menu"][aria-label="更多汉化操作"]');
  expect(restoredMenu).toBeTruthy();
  expect([...restoredMenu.querySelectorAll('[role="menuitem"]')].map((m) => m.textContent?.trim())).toEqual(["更新词库"]);
});

test("fast catalog-fetch suppresses instant flicker and only appears as a floating toast when slow", async () => {
  vi.useFakeTimers();
  try {
    let changed;
    ipc.listenOperationProgress.mockImplementation(async (handler) => {
      changed = handler;
      return vi.fn();
    });
    ipc.getOperationSnapshot.mockResolvedValue({
      busy: true,
      phase: "downloading",
      activeCount: 1,
      operationKind: "catalog-fetch",
      progress: {
        operationId: "fetch-1",
        operationKind: "catalog-fetch",
        phase: "downloading",
        cancellable: true,
        revision: 1,
      },
    });

    await act(async () => root.render(<OperationProgressBar />));
    // Fast metadata fetch stays hidden immediately so checking updates never flashes a banner.
    expect(container.querySelector('[aria-label="操作进度"]')).toBeNull();

    // Still hidden before the 1200ms threshold.
    await act(async () => {
      vi.advanceTimersByTime(900);
    });
    expect(container.querySelector('[aria-label="操作进度"]')).toBeNull();

    // Once genuinely slow, renders as a floating toast card with cancel action.
    await act(async () => {
      vi.advanceTimersByTime(400);
    });
    const card = container.querySelector('[aria-label="操作进度"]');
    expect(card).toBeTruthy();
    expect(card.classList.contains("toast-item")).toBe(true);
    expect(card.textContent).toContain("获取安装包信息 · 下载中");
    expect(card.querySelector("button")?.textContent).toBe("取消此操作");

    // Disappears cleanly when idle.
    ipc.getOperationSnapshot.mockResolvedValue({ busy: false, phase: "idle", activeCount: 0 });
    await act(async () => changed());
    expect(container.querySelector('[aria-label="操作进度"]')).toBeNull();
  } finally {
    vi.useRealTimers();
  }
});

