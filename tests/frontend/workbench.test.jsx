import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { flavorId as defaultFlavorId } from "../../compatibility/policy.json";
import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { BusyButton, BusyProvider } from "../../src/shared/BusyButton";
import { FlavorProvider } from "../../src/app/FlavorContext";
import { WorkbenchHeader } from "../../src/app/WorkbenchHeader";
import { OperationProgressBar } from "../../src/app/OperationProgressBar";
import { ProcessCloseSource } from "../../src/app/ProcessCloseController";
import { UnverifiedVersionDialog } from "../../src/features/localization/UnverifiedVersionDialog";
import { LocalizationPage, PackUpdaterCard } from "../../src/features/localization/LocalizationPage";
import { DEFAULT_REPO_I18N_PACKS_MANIFEST_URL } from "../../src/features/lifecycle/catalogSources";
import {
  isBackupPending,
  installedClientVersion,
  formatClientInstallKind,
  formatClientInstallKindTooltip,
} from "../../src/features/localization/clientMetadata";
import { SidebarAppManagementPage } from "../../src/features/localization/SidebarAppManagementPage";
import { DeepCleanSection } from "../../src/features/lifecycle/DeepCleanSection";
import {
  applyDeepCleanPreviewResult,
  beginDeepCleanPreview,
  createInitialDeepCleanState,
} from "../../src/features/lifecycle/deepCleanState";
import { ClientPathInspector } from "../../src/features/localization/ClientPathInspector";
import { useLocalization } from "../../src/features/localization/useLocalization";
import { useLocalizationRecovery } from "../../src/features/localization/useLocalizationRecovery";
import { ClientPortalPage } from "../../src/features/connections/ClientPortalPage";
import * as ipc from "../../src/shared/ipc";

vi.mock("../../src/shared/ipc");
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
let root;
let container;

test("completed clients stop showing pending while another backup is checked", () => {
  const scan = { codex: { detected: true }, claude: { detected: true }, backupCheckPending: true };
  expect(isBackupPending("codex", scan)).toBe(true);
  const partial = { ...scan, pendingBackups: ["claude"] };
  expect(isBackupPending("codex", partial)).toBe(false);
  expect(isBackupPending("claude", partial)).toBe(true);
  expect(isBackupPending("claude", { ...partial, backupCheckPending: false })).toBe(false);
});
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

function SidebarSetupFixture({ kind = "portable", portalInstalled = false, privacyMode = true, onStatus, refreshAll }) {
  const scan = {
    os: "windows",
    codex: { detected: true, installKind: kind, installRoot: "D:/private-user/portable",
      asarPath: "D:/private-user/portable/resources/app.asar", portalInstalled, notes: [] },
    claude: { detected: false, notes: [] },
    antigravity: { detected: false, notes: [] },
  };
  const actions = useLocalization({ onStatus, refreshAll });
  return <LocalizationPage scan={scan} privacyMode={privacyMode} actions={actions} handleCodexPortableClone={vi.fn()} />;
}

test("the Codex config plugin option only activates in opted-in editions on Windows portable copies", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  const optedIn = { flavorId: "fixture", clientPortal: {
    codexInProcessSidebar: true, clients: { codex: true }, presentations: { codex: "sidebar" },
  } };
  for (const [flavor, kind, shown, enabled] of [
    [{ ...optedIn, flavorId: defaultFlavorId }, "portable", false, false],
    [{ ...optedIn, flavorId: defaultFlavorId.toUpperCase() }, "portable", false, false],
    [{ ...optedIn, flavorId: "" }, "portable", false, false],
    [{ ...optedIn, clientPortal: { codexInProcessSidebar: false } }, "portable", false, false],
    [{ ...optedIn, clientPortal: { ...optedIn.clientPortal, clients: { codex: false } } }, "portable", false, false],
    [{ ...optedIn, clientPortal: { ...optedIn.clientPortal, presentations: { codex: null } } }, "portable", false, false],
    [optedIn, "msix-store", true, false],
    [optedIn, "portable", true, true],
  ]) {
    ipc.getBuildFlavor.mockResolvedValue(flavor);
    await act(async () => root.render(<FlavorProvider key={JSON.stringify([flavor, kind])}>
      <BusyProvider><SidebarSetupFixture kind={kind} /></BusyProvider>
    </FlavorProvider>));
    expect(container.querySelector("#connection-install-plugin")).toBeNull();
    const badge = container.querySelector(".connection-plugin-badge");
    expect(Boolean(badge)).toBe(shown);
    if (shown) {
      expect(badge.textContent).toBe("配置插件未安装");
      const trigger = container.querySelector('[aria-label="更多配置操作"][aria-haspopup="menu"]');
      if (!trigger.disabled) await act(async () => trigger.click());
      const install = [...container.querySelectorAll('[role="menuitem"]')].find(item => item.textContent === "插件安装");
      expect(Boolean(install && !install.disabled)).toBe(enabled);
    }
  }
});

test("Codex config plugin installs and removes via preview + apply confirmation tokens", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: "fixture", clientPortal: {
    codexInProcessSidebar: true, clients: { codex: true }, presentations: { codex: "sidebar" },
  } });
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
  await act(async () => container.querySelector('[aria-label="更多配置操作"][aria-haspopup="menu"]').click());
  await click("插件安装");
  expect(ipc.invokeCommand).toHaveBeenNthCalledWith(1, "preview_codex_account_sidebar", { asarPath, action: "install" });
  expect(ipc.invokeCommand).toHaveBeenNthCalledWith(2, "apply_codex_account_sidebar", {
    asarPath, action: "install", confirmation: "fixture-install",
  });
  expect(refreshAll).toHaveBeenCalledWith(true);
  expect(onStatus).toHaveBeenLastCalledWith("已安装 Codex 配置插件。");

  await act(async () => root.render(<FlavorProvider><BusyProvider>
    <SidebarSetupFixture portalInstalled onStatus={onStatus} refreshAll={refreshAll} />
  </BusyProvider></FlavorProvider>));
  expect(container.textContent).toContain("已安装");
  await act(async () => container.querySelector('[aria-label="更多配置操作"][aria-haspopup="menu"]').click());
  await click("插件更新");
  expect(onStatus).toHaveBeenLastCalledWith("已更新 Codex 配置插件。");
  expect(ipc.invokeCommand).toHaveBeenLastCalledWith("apply_codex_account_sidebar", { asarPath, action: "install", confirmation: "fixture-install" });
  await act(async () => container.querySelector('[aria-label="更多配置操作"][aria-haspopup="menu"]').click());
  await click("插件卸载");
  expect(ipc.invokeCommand).toHaveBeenLastCalledWith("apply_codex_account_sidebar", {
    asarPath, action: "remove", confirmation: "fixture-remove",
  });
  expect(onStatus).toHaveBeenLastCalledWith("已移除 Codex 配置插件。");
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

test.each(["claude", "codex", "antigravity"])("progress controls pause and resume only the selected %s transfer at the displayed offset", async client => {
  ipc.listenOperationProgress.mockResolvedValue(() => {});
  const op = { operationId: "download-" + client, operationKind: "catalog-download:" + client, phase: "downloading",
    cancellable: true, completedBytes: 800, totalBytes: 1000, revision: 4, downloadState: "receiving" };
  ipc.getOperationSnapshot.mockImplementation(async () => ({busy: true, phase: "downloading", progress: { ...op }}));
  ipc.controlCatalogDownload.mockImplementation(async (id, action, revision) => {
    expect(id).toBe(op.operationId);
    expect(revision).toBe(op.revision);
    op.revision++;
    op.downloadState = action === "pause" ? "paused" : "continued";
    return true;
  });
  await act(async () => root.render(<BusyProvider><OperationProgressBar /></BusyProvider>));
  const button = text => [...container.querySelectorAll("button")].find(b => b.textContent === text);
  expect(container.querySelector("progress").value).toBe(80);
  await act(async () => button("暂停下载").click());
  expect(container.textContent).toContain("已暂停 80%");
  expect(button("暂停下载")).toBeUndefined();
  await act(async () => button("继续下载").click());
  expect(container.textContent).toContain("正在续传 80%");
  expect(ipc.controlCatalogDownload.mock.calls).toEqual([[op.operationId, "pause", 4], [op.operationId, "resume", 5]]);
  expect(ipc.cancelOperation).not.toHaveBeenCalled();
});

test.each([
  ["confirm-switch", "尝试其他线路", "try-others"],
  ["confirm-restart", "保留进度并停止", "keep"],
  ["confirm-restart", "从头重新下载", "restart"],
  ["retry", "继续下载", "resume"],
])("a transfer waiting on %s sends %s only after explicit input", async (downloadState, text, action) => {
  ipc.listenOperationProgress.mockResolvedValue(() => {});
  const op = { operationId: "protected", operationKind: "catalog-download:codex", phase: "downloading",
    cancellable: true, completedBytes: 800, totalBytes: 1000, revision: 15, downloadState };
  ipc.getOperationSnapshot.mockResolvedValue({busy: true, phase: "downloading", operations: [op]});
  ipc.controlCatalogDownload.mockResolvedValue(true);
  await act(async () => root.render(<BusyProvider><OperationProgressBar /></BusyProvider>));
  expect(container.textContent).toContain("80%");
  expect(container.textContent.includes("从头重新下载")).toBe(downloadState === "confirm-restart");
  expect(container.textContent).not.toContain("取消并清除");
  expect(ipc.controlCatalogDownload).not.toHaveBeenCalled();
  await act(async () => [...container.querySelectorAll("button")].find(b => b.textContent === text).click());
  expect(ipc.controlCatalogDownload).toHaveBeenCalledWith("protected", action, 15);
  expect(ipc.cancelOperation).not.toHaveBeenCalled();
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

// Mount the same prompts as App when a test runs just one layout.
function StandaloneClientPage({ Page = LocalizationPage, ...props }) {
  const { actions, scan } = props;
  const prompt = actions.unverifiedVersionPrompt;
  return <>
    <Page {...props} />
    <ProcessCloseSource prompt={actions.runningProcessPrompt}
      onConfirm={actions.confirmCloseAndContinue} onCancel={actions.dismissRunningProcessPrompt} />
    <UnverifiedVersionDialog prompt={prompt}
      detectedVersion={prompt ? installedClientVersion(prompt.client, scan) : null}
      onConfirm={actions.confirmAcceptUnverifiedVersion} onCancel={actions.dismissUnverifiedVersionPrompt} />
  </>;
}

test.each([
  ["audit-clear", "清空审计日志"],
  ["claude-session-repair", "修复 Claude 会话"],
  ["downgrade-prepare", "准备版本回退"],
  ["create-downgrade-snapshot", "创建回退快照"],
  ["restore-downgrade-snapshot", "还原回退快照"],
  ["delete-downgrade-snapshot", "删除回退快照"],
  ["macos-install-confirm", "确认 macOS 安装结果"],
  ["codex-publish-recovery", "恢复 Codex 安装"],
  ["claude-publish-recovery", "恢复 Claude 安装"],
  ["antigravity-publish-recovery", "恢复 Antigravity 安装"],
  ["codex-provenance-backfill", "补录 Codex 安装来源"],
  ["codex-shared-wal-recovery", "恢复 Codex 共享配置"],
  ["uninstall-marker-finalize", "完成卸载登记"],
  ["install-wal-finalize", "完成安装事务"],
  ["codex-install-wal-finalize", "完成 Codex 安装事务"],
  ["claude-install-wal-finalize", "完成 Claude 安装事务"],
  ["antigravity-install-wal-finalize", "完成 Antigravity 安装事务"],
  ["portable-install-wal-finalize", "完成便携版安装事务"],
  ["claude-portable-wal-finalize", "完成 Claude 便携版安装事务"],
  ["uninstall-install-wal-finalize", "核对卸载前的安装事务"],
  ["codex-shared-wal-finalize", "完成 Codex 共享配置事务"],
  ["安装 Antigravity App 插件", "安装 Antigravity App 插件"],
])("operation progress describes %s while queued", async (operationKind, label) => {
  ipc.listenOperationProgress.mockResolvedValue(vi.fn());
  ipc.getOperationSnapshot.mockResolvedValue({
    busy:true, phase:"queued", activeCount:1, operations:[{
      operationId:"pending", operationKind, phase:"queued", revision:1,
      cancellable:false, completedBytes:null, totalBytes:null,
    }],
  });
  await act(async () => root.render(<BusyProvider><OperationProgressBar /></BusyProvider>));
  expect(container.textContent).toContain(label + " · 排队中");
});

test("queued operations can be cancelled individually and start in place when the previous operation ends", async () => {
  let changed;
  ipc.listenOperationProgress.mockImplementation(async (handler) => { changed = handler; return vi.fn(); });
  const plugin = {
    operationId: "plugin", operationKind: "claude-claude-portal-install", phase: "applying",
    cancellable: true, completedBytes: null, totalBytes: null, revision: 1,
  };
  const localize = { ...plugin, operationId: "localize", operationKind: "claude-localize", phase: "queued" };
  const backup = { ...localize, operationId: "backup", operationKind: "claude-backup" };
  const snapshot = (...operations) => ({
    busy: true, phase: operations[0].phase, activeCount: operations.length, operations,
  });
  ipc.getOperationSnapshot.mockResolvedValue(snapshot(plugin, localize, backup));
  await act(async () => root.render(<BusyProvider><OperationProgressBar /></BusyProvider>));

  const queued = [...container.querySelectorAll(".op-progress-toast")].filter((card) => card.textContent.includes("排队中"));
  expect(queued).toHaveLength(2);
  expect(queued[0].textContent).toContain("汉化 Claude · 排队中");
  expect(queued[0].textContent).toContain("自动执行");
  expect(queued[0].querySelector("progress")).toBeNull();
  expect(queued[1].querySelector("button").textContent).toBe("取消排队");

  ipc.cancelOperation.mockResolvedValue("accepted");
  ipc.getOperationSnapshot.mockResolvedValue(snapshot(plugin, localize));
  await act(async () => queued[1].querySelector("button").click());
  expect(ipc.cancelOperation).toHaveBeenCalledTimes(1);
  expect(ipc.cancelOperation).toHaveBeenCalledWith("backup");
  expect(container.textContent).not.toContain("备份 Claude");
  expect(queued[0].querySelector("button").disabled).toBe(false);

  ipc.getOperationSnapshot.mockResolvedValue(snapshot({ ...localize, phase: "preparing", revision: 2 }));
  await act(async () => changed());
  expect(container.querySelector(".op-progress-toast")).toBe(queued[0]);
  expect(queued[0].textContent).toContain("汉化 Claude · 准备中");
  expect(queued[0].textContent).not.toContain("自动执行");
  expect(queued[0].querySelector("progress")).not.toBeNull();
  expect(queued[0].querySelector("button").textContent).toBe("取消此操作");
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

  // 1. The default build hides both Claude & Antigravity in-process portal controls,
  // exposes official Claude Code statusLine, and keeps MSIX portable cloning transparent behind 一键汉化!
  ipc.getBuildFlavor.mockResolvedValue({
    flavorId: defaultFlavorId,
    clientPortal: { clients: { codex: true, claude: true, antigravity: true } },
  });
  await act(async () => root.render(
    <FlavorProvider key="default-store"><BusyProvider><Harness claudeKind="msix-store" /></BusyProvider></FlavorProvider>,
  ));
  expect(container.textContent).toContain("启用原生状态栏");
  expect(container.querySelector(".connection-plugin-badge")).toBeNull();
  expect(container.textContent).not.toContain("安装配置插件");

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
  expect(ipc.localizeClaude).toHaveBeenCalledWith("C:/Users/secret-user/.claude/portable-app/app/resources/ion-dist.asar", { locale: "zh-CN" });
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
  expect(ipc.localizeCodex).toHaveBeenCalledWith("C:/Users/demo/.codex/zh-cn-patched/app/resources/app.asar", { locale: "zh-CN" });
  expect(codexRefresh).toHaveBeenCalledWith(true);

  // Re-render Claude harness before continuing section 2/3 below
  await act(async () => root.render(
    <FlavorProvider key="default-store-after-codex"><BusyProvider><Harness claudeKind="msix-store" /></BusyProvider></FlavorProvider>,
  ));

  ipc.applyClaudeCodeStatusline.mockResolvedValue({ alreadyUpToDate: false, settingsPath: "~/.claude/settings.json" });
  const slBtn = [...container.querySelectorAll("button")].find((b) => b.textContent === "启用原生状态栏");
  await act(async () => slBtn.click());
  expect(ipc.applyClaudeCodeStatusline).toHaveBeenCalledTimes(1);

  // 2. macOS custom build: MUST hide Windows-only ASAR in-process config plugins!
  ipc.getBuildFlavor.mockResolvedValue({
    flavorId: "locked-fixture",
    clientPortal: { clients: { codex: true, claude: true, antigravity: true } },
  });
  await act(async () => root.render(
    <FlavorProvider key="mac-custom"><BusyProvider><Harness os="macos" claudeKind="macos-app" /></BusyProvider></FlavorProvider>,
  ));
  expect(container.querySelector(".connection-plugin-badge")).toBeNull();

  // 3. Windows custom build on portable Claude & Antigravity: unified 安装配置插件 inside Step 3
  await act(async () => root.render(
    <FlavorProvider key="win-custom"><BusyProvider><Harness os="windows" claudeKind="portable" /></BusyProvider></FlavorProvider>,
  ));
  // Auto-focuses the first detected client (Claude) and shows default-checked 安装配置插件 + 插件安装
  expect(container.querySelector(".connection-plugin-badge")?.textContent).toBe("配置插件未安装");

  ipc.applyClaudeInProcessPortal.mockResolvedValue({
    txId: "tx-cl-1", alreadyUpToDate: false, mainProcessChunk: ".vite/build/index.chunk-X.js", touchedEntries: ["a", "b"],
  });
  await act(async () => container.querySelector('[aria-label="更多配置操作"][aria-haspopup="menu"]').click());
  const clInstall = [...container.querySelectorAll("button")].find((b) => b.textContent === "插件安装");
  expect(clInstall).toBeTruthy();
  await act(async () => clInstall.click());
  expect(ipc.applyClaudeInProcessPortal).toHaveBeenCalledExactlyOnceWith("C:/Users/secret-user/ClaudePortable/resources/app.asar");

  // Switch single-client focus to Antigravity
  const agSwitch = container.querySelector('[data-client-switch="antigravity"]');
  expect(agSwitch).toBeTruthy();
  await act(async () => agSwitch.click());
  expect(container.querySelector(".connection-plugin-badge")?.textContent).toBe("配置插件未安装");

  ipc.applyAntigravityInProcessPortal.mockResolvedValue({
    txId: "tx-ag-1", alreadyUpToDate: false, touchedEntries: ["a", "b", "c", "d"], routeStatePath: "state/ag.json",
  });
  await act(async () => container.querySelector('[aria-label="更多配置操作"][aria-haspopup="menu"]').click());
  const agInstall = [...container.querySelectorAll("button")].find((b) => b.textContent === "插件安装");
  expect(agInstall).toBeTruthy();
  await act(async () => agInstall.click());
  expect(ipc.applyAntigravityInProcessPortal).toHaveBeenCalledExactlyOnceWith("C:/Users/secret-user/Antigravity/resources/app.asar");
});

test("macOS Portal describes manager previews without Windows injection prompts", async () => {
  const portal = {
    displayName: "Fixture Portal", portalId: "fixture", clients: { codex: true },
    presentations: { codex: "sidebar" }, codexInProcessSidebar: true,
    actions: [{ id: "switch_official", kind: "manager_deep_link", label: "切回官方" }],
    requestedHostPlacements: ["codexNativeMenu"], allowedPortalHosts: [],
  };
  await act(async () => root.render(
    <BusyProvider>
      <ClientPortalPage
        portal={portal} available={["codex"]} privacyMode={false}
        scan={{ os: "macos", codex: { detected: true, appVersion: "26.1" } }}
        canInstallAntigravityApp={false} canInstallCodexNativeMcp={true}
        canConfigureCodexSidebar={false} onConfigureCodexSidebar={vi.fn()} onSwitchQueued={vi.fn()}
      />
    </BusyProvider>,
  ));
  expect(container.textContent).toContain("管理器主窗口");
  expect(container.textContent).toContain("可导出 macOS 服务");
  expect(container.textContent).not.toContain("未装配置插件");
  expect(container.textContent).not.toContain("Windows 便携副本");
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

test("PackUpdaterCard groups regions only within the same app, version and source", async () => {
  const base = { app: "codex", locale: "zh-CN", packVersion: "1.0", sourceKind: "builtin", entryCount: 12 };
  const activePacks = [
    base,
    { ...base, app: "claude" },
    { ...base, locale: "zh-TW", entryCount: 15 },
    { ...base, app: "claude", locale: "zh-TW", sourceKind: "verified-override" },
    { ...base, locale: "zh-HK", packVersion: "2.0" },
    { ...base, app: "claude", locale: "zh-HK", sourceKind: "verified-override" },
  ];
  await act(async () => root.render(
    <BusyProvider>
      <PackUpdaterCard privacyMode={false} actions={{ activePacks }} defaultExpanded />
    </BusyProvider>,
  ));
  expect(container.textContent).toContain("1 个应用已启用远程词库");
  const tiles = [...container.querySelectorAll(".pack-status-tile")];
  expect(tiles.map(tile => tile.querySelector("strong").textContent)).toEqual(["Codex", "Claude", "Claude", "Codex"]);
  expect(tiles.map(tile => tile.querySelector(".inline-tip").textContent)).toEqual([
    "v1.0 · 简中 12 条、台繁 15 条",
    "v1.0 · 简中 12 条",
    "v1.0 · 台繁、港繁各 12 条",
    "v2.0 · 港繁 12 条",
  ]);
  expect(tiles[1].textContent).toContain("内置词库");
  expect(tiles[2].textContent).toContain("远程已校验覆盖");
});

test("PackUpdaterCard distinguishes the signed channel from removable manual overrides", async () => {
  const activePacks = [
    { app: "claude", locale: "zh-CN", packVersion: "2", sourceKind: "signed-channel", entryCount: 73 },
  ];
  await act(async () => root.render(
    <BusyProvider>
      <PackUpdaterCard privacyMode={false} actions={{ activePacks }} defaultExpanded />
    </BusyProvider>,
  ));
  expect(container.textContent).toContain("签名渠道词库");
  expect(container.textContent).not.toContain("内置词库");
  expect([...container.querySelectorAll("button")].find(b => b.textContent === "清除手动覆盖").disabled).toBe(true);
});

test("StrictMode keeps manual pack reads live and ignores older, slower results", async () => {
  const onStatus = vi.fn();
  let actions;
  function Harness() {
    actions = useLocalization({ onStatus, refreshAll: vi.fn(), compatibilityRevision: 1 });
    return null;
  }
  await act(async () => root.render(<React.StrictMode><Harness /></React.StrictMode>));
  expect(ipc.getActivePackSummaries).not.toHaveBeenCalled();
  const packs = [{ app: "claude", locale: "zh-TW", packVersion: "2" }];
  const slow = Promise.withResolvers();
  ipc.getActivePackSummaries
    .mockReturnValueOnce(slow.promise)
    .mockResolvedValueOnce(packs)
    .mockRejectedValueOnce(new Error("read failed"));
  const first = actions.handleRefreshActivePacks();
  await act(async () => actions.handleRefreshActivePacks());
  await act(async () => {
    slow.resolve([]);
    await first;
  });
  expect(actions.activePacks).toEqual(packs);
  await act(async () => actions.selectPackLocale("claude", "zh-TW"));
  expect(actions.packLocales.claude).toBe("zh-TW");
  await act(async () => actions.handleRefreshActivePacks());
  expect(onStatus).toHaveBeenCalledWith(expect.stringContaining("读取词库版本失败"));
});

test("PackUpdaterCard keeps manual i18n overrides user-initiated and supports sync + clear", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, clientPortal: null });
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

  const clearBtn = [...packSection.querySelectorAll("button")].find((b) => b.textContent === "清除手动覆盖");
  expect(clearBtn.title).toContain("签名渠道词库");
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
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, allowCustomEndpoints: true, presets: [] });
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

    // Default header stays clean
    expect(container.querySelector(".floating-dock .license-pill")).toBeNull();
    expect(container.querySelector(".floating-dock .brand-sub")).toBeNull();
    expect(container.querySelector(".floating-dock .brand-block")?.getAttribute("title")).toContain("AGPL-3.0-only");
    expect(container.querySelector(".floating-dock .nav-badge")).toBeNull();

    // Zero AI-slop callouts or note-box elements
    expect(container.querySelectorAll(".hint-callout")).toHaveLength(0);
    expect(container.querySelectorAll(".note-box")).toHaveLength(0);

    // 3-step homepage with top recessed Claude / Codex / Antigravity well + Claude Desktop label
    expect(container.querySelector(".client-well")).toBeTruthy();
    expect(container.querySelector('[aria-label="第 1 步：安装客户端"]')).toBeTruthy();
    expect(container.querySelector('[aria-label="第 2 步：汉化增强"]')).toBeTruthy();
    expect(container.querySelector('[aria-label="第 3 步：配置接口"]')).toBeTruthy();
    expect(container.textContent).toContain("Claude Desktop");
    expect(container.textContent).not.toContain("Claude 桌面端");
    expect(container.textContent).not.toContain("品牌标题策略");

    // Claude Desktop is placed first and selected by default before Claude Code, with companion sync enabled
    const claudeSubTabs = [...container.querySelectorAll('[aria-label="选择 Claude 客户端"] [role="tab"]')];
    expect(claudeSubTabs.map((t) => t.textContent?.trim())).toEqual(["Claude Desktop", "Claude Code"]);
    expect(claudeSubTabs[0].getAttribute("aria-selected")).toBe("true");
    expect(container.querySelector("#connection-sync-companion")?.checked).toBe(true);

    // Step 3 defaults directly to provider API form on official slot (no redundant 官方订阅 dropdown)
    expect(container.querySelector("#connection-mode")).toBeNull();
    expect(container.querySelector("#connection-url")).toBeTruthy();
    expect(container.querySelector("#connection-api-key")).toBeTruthy();
    expect([...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === "无损还原")).toBeUndefined();
    expect([...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === "应用配置")?.disabled).toBe(true);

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

    // The cleanup target can differ from the client selected on the start page.
    const cleanupTabs = () => container.querySelectorAll('[aria-label="选择要清理的客户端"] [role="tab"]');
    await act(async () => cleanupTabs()[1].click());
    await act(async () => container.querySelector('[aria-label="切换为侧栏布局"]').click());
    expect(container.querySelector('[data-app-subtab="clean"]').getAttribute("aria-selected")).toBe("true");
    expect(container.querySelector('[data-client-switch="codex"]').getAttribute("aria-selected")).toBe("true");
    await act(async () => container.querySelector('[aria-label="切换为悬浮顶栏布局"]').click());
    expect(cleanupTabs()[1].getAttribute("aria-selected")).toBe("true");

    // Advanced tools houses verify / catalog / packs+paths / compatibility / audit+privacy.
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

    const compatibilitySeg = packsSeg.nextElementSibling;
    expect(compatibilitySeg.textContent).toBe("版本兼容性");
    const updatesSeg = compatibilitySeg.nextElementSibling;
    expect(updatesSeg.textContent).toBe("版本管理");
    expect(updatesSeg.nextElementSibling).toBe(auditSeg);
    await act(async () => compatibilitySeg.click());
    expect(container.querySelectorAll('[aria-label="客户端兼容性"] li')).toHaveLength(3);
    await act(async () => updatesSeg.click());
    expect(container.textContent).toContain("切换下载源");
    expect(container.textContent).toContain("启动时自动检查更新");
    expect(container.textContent).toContain("软件更新说明");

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
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, allowCustomEndpoints: true, presets: [] });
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
    branding: {
      appName: "Fixture Workbench",
      subtitle: "",
      badgeText: "",
      footerText: "Fixture Footer",
      themeAccent: null,
      logoDataUrl: null,
      supportLinks: [],
    },
    clientPortal: {
      displayName: "快捷入口",
      codexInProcessSidebar: true,
      presentations: { codex: "sidebar" },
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

    // Navigate to 高级工具 -> Portal subtab -> click "前往设置 Codex 原侧栏" (triggers focusCodex)
    const advOpen = [...container.querySelectorAll(".floating-dock .nav-item")].find((b) => b.textContent.includes("高级工具"));
    await act(async () => advOpen.click());
    const portalSubTab = [...container.querySelectorAll('[aria-label="高级工具分类"] button')].find((b) => b.textContent.includes("快捷入口"));
    expect(portalSubTab).toBeTruthy();
    await act(async () => portalSubTab.click());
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
    claudeCard.focus();
    await act(async () => {
      clientTabList.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    expect(container.querySelector('[data-client-switch="codex"]').getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(container.querySelector('[data-client-switch="codex"]'));
    await act(async () => {
      clientTabList.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    expect(container.querySelector('[data-client-switch="antigravity"]').getAttribute("aria-selected")).toBe("true");

    // Open 高级工具 -> 模型核验: verify bound labels to custom combobox Select & verifier state persistence across tab switch
    const advNav = [...container.querySelectorAll(".floating-dock .nav-item")].find((b) => b.textContent.includes("高级工具"));
    await act(async () => advNav.click());
    const verifySubTab = [...container.querySelectorAll('[aria-label="高级工具分类"] button')].find((b) => b.textContent.includes("模型核验"));
    if (verifySubTab) await act(async () => verifySubTab.click());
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
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, allowCustomEndpoints: true, presets: [] });
  ipc.scanAllApps.mockResolvedValue({
    os: "windows",
    arch: "x86_64",
    codexMsixPackageVersion: "26.1201.4107.0",
    claudeInstallOptions: [
      { track: "official", label: "官网安装版", installKind: "official-installer", active: true },
      { track: "store", label: "微软商店版", installKind: "portable", active: false },
    ],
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
  ipc.getActivePackSummaries.mockResolvedValue([
    {
      app: "codex",
      locale: "zh-CN",
      packVersion: "0.4.0-builtin",
      entryCount: 420,
      sourceKind: "builtin",
      sha256: "a".repeat(64),
    },
  ]);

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

    // Default sidebar stays minimal and exposes 4 primary tabs + sticky topbar
    expect(container.querySelector(".sidebar .license-pill")).toBeNull();
    expect(container.querySelector(".sidebar .brand-sub")).toBeNull();
    expect(container.querySelector(".sidebar .brand-block")?.getAttribute("title")).toContain("AGPL-3.0-only");
    expect(container.querySelector(".sidebar-tabs").children).toHaveLength(4);
    expect(container.querySelector(".sidebar-topbar .topbar-title").textContent).toBe("应用管理");

    // App Management: top bar exposes mirror Select, client update check, and 更新词库 dialog; single-line hero row
    const updateBar = container.querySelector('[aria-label="版本与词库更新"]');
    expect(updateBar).toBeTruthy();
    expect(updateBar.querySelector('[aria-label="快速切换更新源"]')?.getAttribute("role")).toBe("combobox");
    const topPackBtn = [...updateBar.querySelectorAll("button")].find((b) => b.textContent.trim() === "更新词库");
    expect(topPackBtn).toBeTruthy();
    const switcherList = container.querySelector('[aria-label="选择客户端工作区"]');
    expect(switcherList).toBeTruthy();
    expect(container.querySelector('[data-client-switch="claude"]').getAttribute("aria-selected")).toBe("true");
    const tracks = container.querySelector('.app-subtab-bar [aria-label="选择 Claude 版本"]');
    expect([...tracks.querySelectorAll("button")].map(button => button.textContent)).toEqual(["官网安装版", "微软商店版"]);
    expect(tracks.querySelector('[aria-pressed="true"]').textContent).toBe("官网安装版");
    expect(container.querySelector(".claude-track-floating-anchor")).toBeNull();
    await act(async () => {
      switcherList.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    expect(container.querySelector('[data-client-switch="codex"]').getAttribute("aria-selected")).toBe("true");
    expect(container.querySelector('[aria-label="选择 Claude 版本"]')).toBeNull();
    const heroTitleRow = container.querySelector(".client-hero-title-row");
    expect(heroTitleRow).toBeTruthy();
    expect(heroTitleRow.textContent).toContain("v26.1201.4107.0");
    expect(heroTitleRow.textContent).not.toContain("应用内");
    expect(heroTitleRow.querySelector(".mono")?.getAttribute("title")).toContain("26.1201.41126");

    // Top bar 更新词库 opens PackUpdaterDialog directly inside 应用管理
    await act(async () => topPackBtn.click());
    const packDialog = container.querySelector('[role="dialog"].pack-updater-dialog');
    expect(packDialog).toBeTruthy();
    expect(packDialog.textContent).toContain("更新中文词库");
    await act(async () => packDialog.querySelector('[aria-label="关闭对话框"]').click());
    expect(container.querySelector('[role="dialog"].pack-updater-dialog')).toBeNull();

    // Expandable Path & ASAR drawer + hero overflow menu with pure-text buttons
    const heroActions = container.querySelector(".client-hero-actions");
    expect(heroActions).toBeTruthy();
    const heroTextBtns = [...heroActions.querySelectorAll("button:not(.step-more-btn)")];
    expect(heroTextBtns.every((b) => b.querySelector("svg") === null)).toBe(true);
    const heroMoreBtn = heroActions.querySelector('button[aria-label="更多客户端操作"]');
    expect(heroMoreBtn).toBeTruthy();
    await act(async () => heroMoreBtn.click());
    const heroMenu = container.querySelector('[role="menu"][aria-label="更多客户端操作"]');
    expect(heroMenu).toBeTruthy();
    const reinstall = [...heroMenu.querySelectorAll('[role="menuitem"]')].find((item) => item.textContent.includes("重新安装"));
    expect(reinstall?.getAttribute("aria-haspopup")).toBe("dialog");
    await act(async () => reinstall.click());
    const versionDialog = container.querySelector('[role="dialog"].installer-version-dialog');
    expect(versionDialog).toBeTruthy();
    expect(container.querySelector('[data-app-subtab="overview"]').getAttribute("aria-selected")).toBe("true");
    await act(async () => versionDialog.querySelector('[aria-label="关闭对话框"]').click());
    expect(container.querySelector('[role="dialog"].installer-version-dialog')).toBeNull();
    expect(container.querySelector('[data-app-subtab="overview"]').getAttribute("aria-selected")).toBe("true");
    expect(container.querySelector('[data-client-switch="codex"]').getAttribute("aria-selected")).toBe("true");

    const pathToggle = [...container.querySelectorAll("button")].find((b) => b.textContent.includes("路径与 ASAR"));
    expect(pathToggle).toBeTruthy();
    await act(async () => pathToggle.click());
    expect(container.textContent).toContain("检查 ASAR 信息");

    // Embedded PackUpdaterCard lives directly inside 应用管理 (汉化与扩展)
    expect(container.querySelector('[aria-label="词库版本与远程更新"]')).toBeTruthy();

    // Per-client sub-tabs: 汉化与扩展 -> 安装与更新 -> 版本兼容性 -> 清理与卸载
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
    expect(container.querySelector('[data-app-subtab="compatibility"]').getAttribute("aria-selected")).toBe("true");
    expect(container.querySelectorAll('[aria-label="客户端兼容性"] li')).toHaveLength(3);
    await act(async () => {
      subTabList.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    expect(container.querySelector('[data-app-subtab="clean"]').getAttribute("aria-selected")).toBe("true");
    expect(container.textContent).toContain("仅清缓存");

    // 4th sidebar tab is 操作日志 and focuses solely on AuditLogPanel (PackUpdaterCard moved to 应用管理)
    const auditNav = [...container.querySelectorAll(".sidebar-tab")].find((b) => b.textContent.includes("操作日志"));
    expect(auditNav).toBeTruthy();
    await act(async () => auditNav.click());
    expect(container.querySelector(".sidebar-topbar .topbar-title").textContent).toBe("操作日志");
    expect(container.querySelector('[aria-label="词库版本与远程更新"]')).toBeNull();
    const auditHeading = [...container.querySelectorAll("h2, h3")].find((el) => el.textContent.includes("操作审计日志"));
    expect(auditHeading).toBeTruthy();

    // The sidebar has its own connection panel. Install and localization belong to app management.
    const connectNav = [...container.querySelectorAll(".sidebar-tab")].find((b) => b.textContent.includes("接口配置"));
    await act(async () => connectNav.click());
    expect(container.querySelector(".sidebar-connections .connection-layout")).toBeTruthy();
    expect(container.querySelector(".client-action-group, .step-stack, .step-index, .claude-track-floating-anchor")).toBeNull();
    expect(container.querySelector(".sidebar-topbar").textContent).not.toContain("安装客户端");
    expect(container.querySelector(".sidebar-topbar .topbar-title").textContent).toBe("接口配置与切换");
    expect(container.querySelector('[role="tablist"][aria-label="选择客户端"]')).toBeTruthy();
    expect(container.querySelector("#connection-client")).toBeNull();
    expect(container.querySelector("select")).toBeNull();
    expect(container.querySelector(".sidebar .brand-footer")).toBeNull();
    expect(container.querySelector(".sidebar-meta")?.textContent?.trim()).toBe("● 无数据上报");

    const clientTab = id => container.querySelector(`.sidebar-connections [data-client-switch="${id}"]`);
    await act(async () => clientTab("claude").click());
    await act(async () => {
      clientTab("claude").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    expect(clientTab("codex").getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(clientTab("codex"));
    expect(container.querySelector('[aria-label="选择 Claude 客户端"]')).toBeNull();
    expect(container.querySelector(".step-stack, .claude-track-floating-anchor")).toBeNull();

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
    branding: {
      appName: "Fixture Workbench",
      subtitle: "",
      badgeText: "",
      footerText: "Fixture Footer",
      themeAccent: null,
      logoDataUrl: null,
      supportLinks: [],
    },
    clientPortal: {
      displayName: "快捷入口",
      codexInProcessSidebar: true,
      presentations: { codex: "sidebar" },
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
    expect(container.querySelector(".sidebar .brand-footer")).toBeNull();
    expect(container.querySelector(".main-column > .brand-footer")?.textContent).toContain("Fixture Footer");
    expect(container.querySelector(".sidebar-tabs").children).toHaveLength(5);
    expect(container.querySelector('[data-client-switch="codex"]').textContent).toContain("便携副本");
    expect(
      formatClientInstallKind("codex", {
        os: "windows",
        arch: "x86_64",
        codexMsixPackageVersion: "26.1209.4107.0",
        codex: { detected: true, installKind: "portable", notes: [] },
        claude: { detected: false, notes: [] },
        antigravity: { detected: false, notes: [] },
      }),
    ).toBe("便携副本");
    expect(
      formatClientInstallKindTooltip("codex", {
        os: "windows",
        arch: "x86_64",
        codexMsixPackageVersion: "26.1209.4107.0",
        codex: { detected: true, installKind: "portable", notes: [] },
        claude: { detected: false, notes: [] },
        antigravity: { detected: false, notes: [] },
      }),
    ).toContain("26.1209.4107.0");
    expect(
      formatClientInstallKind("codex", {
        os: "windows",
        arch: "x86_64",
        codexMsixPackageVersion: "26.1209.4107.0",
        codex: { detected: true, installKind: "msix-store", notes: [] },
        claude: { detected: false, notes: [] },
        antigravity: { detected: false, notes: [] },
      }),
    ).toBe("官方 MSIX");

    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "6", ctrlKey: true, bubbles: true }));
    });
    expect(container.querySelector(".sidebar-topbar .topbar-title").textContent).toBe("版本管理");
    // Ctrl+5 jumps to Portal tab
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "5", ctrlKey: true, bubbles: true }));
    });
    expect(container.querySelector(".sidebar-topbar .topbar-title").textContent).toBe("快捷入口");

    // The portal lives under advanced tools in the dock. Follow the selected section in both directions.
    const switchLayout = async (label) => {
      await act(async () => container.querySelector(`[aria-label="${label}"]`).click());
    };
    await switchLayout("切换为悬浮顶栏布局");
    const activeSection = () => container.querySelector('[aria-label="高级工具分类"] [aria-selected="true"]');
    expect(activeSection().textContent).toBe("快捷入口");
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "6", metaKey: true, bubbles: true }));
    });
    expect(activeSection().textContent).toBe("版本管理");
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "4", ctrlKey: true, bubbles: true }));
    });
    expect(activeSection().textContent).toBe("快捷入口");
    await act(async () => {
      activeSection().dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true }));
    });
    expect(activeSection().textContent).toBe("日志与隐私");
    expect(document.activeElement).toBe(activeSection());
    await switchLayout("切换为侧栏布局");
    expect(container.querySelector(".sidebar-topbar .topbar-title").textContent).toBe("操作日志");
    await switchLayout("切换为悬浮顶栏布局");
    expect(activeSection().textContent).toBe("日志与隐私");
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "4", ctrlKey: true }));
    });
    expect(activeSection().textContent).toBe("快捷入口");
    await switchLayout("切换为侧栏布局");
    expect(container.querySelector(".sidebar-topbar .topbar-title").textContent).toBe("快捷入口");

    // Click "前往设置 Codex 原侧栏" -> switches to 接口配置 where 安装配置插件 lives without locking navigation
    const goSetup = [...container.querySelectorAll("button")].find((b) =>
      b.textContent.includes("前往设置 Codex 原侧栏"),
    );
    expect(goSetup).toBeTruthy();
    await act(async () => goSetup.click());
    expect(container.querySelector(".sidebar-topbar .topbar-title").textContent).toBe("接口配置与切换");
    expect(container.querySelector(".connection-plugin-badge")).toBeTruthy();

    expect(container.querySelector(".connection-status-actions .step-more-btn")?.title).toBe("更多配置操作");
    // User can immediately switch back to 应用管理 & select Claude without being locked
    const localizeNav = [...container.querySelectorAll(".sidebar-tab")].find((b) =>
      b.textContent.includes("应用管理"),
    );
    await act(async () => localizeNav.click());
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

test.each([
  ["dock", LocalizationPage],
  ["sidebar", SidebarAppManagementPage],
])("%s keeps policy checks on the home page without showing the compatibility panel", async (layout, Page) => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, clientPortal: null });
  const scan = {
    os: "windows", arch: "x86_64",
    codex: { detected: true, installKind: "portable", installRoot: "C:/Codex", asarPath: "C:/Codex/app.asar", notes: [] },
    claude: { detected: false, notes: [] },
    antigravity: { detected: true, installKind: "windows-user", installRoot: "C:/Ag", asarPath: "C:/Ag/app.asar", notes: [] },
  };
  const report = {
    autoRestore: false, configured: true, syncEnabled: false,
    clients: [
      { app: "codex", matchKind: "blocked", localization: "blocked", plugin: "blocked", message: "需要更新管理器" },
      { app: "antigravity", matchKind: "verified", localization: "available", plugin: "unsupported" },
    ],
  };
  function Harness({ client }) {
    const actions = useLocalization({ onStatus: vi.fn(), refreshAll: vi.fn() });
    return <Page scan={scan} privacyMode={false} actions={actions} selectedClient={client}
      lifecycle={{ compatibility: { report, check: vi.fn() } }} />;
  }
  const view = client => <FlavorProvider><BusyProvider><Harness client={client} /></BusyProvider></FlavorProvider>;
  const action = () => [...container.querySelectorAll("button")].find(b => b.textContent.trim() === "一键汉化");
  await act(async () => root.render(view("codex")));
  expect(container.querySelector('[aria-label="客户端兼容性"]')).toBeNull();
  expect(action().title).toContain("当前版本汉化受限");
  expect(action().disabled).toBe(true);
  await act(async () => root.render(view("antigravity")));
  expect(container.querySelector('[aria-label="客户端兼容性"]')).toBeNull();
  expect(container.textContent).not.toContain("当前版本汉化受限");
  expect(action().disabled).toBe(false);
  if (layout === "sidebar") {
    await act(async () => container.querySelector('[data-app-subtab="compatibility"]').click());
    const panel = container.querySelector('[aria-label="客户端兼容性"]');
    expect(panel.textContent).toContain("需要更新管理器");
    expect(panel.textContent).toContain("已验证版本");
    expect([...panel.querySelectorAll("input")].map(input => input.checked)).toEqual([false, false]);
  }
  expect(ipc.syncRemoteI18nPacks).not.toHaveBeenCalled();
  expect(ipc.fetchCatalogManifest).not.toHaveBeenCalled();
  expect(ipc.reconcileClientCompatibility).not.toHaveBeenCalled();
});

test("one-click localization prompts to close running app and auto-continues after confirmation", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, clientPortal: null });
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
      <StandaloneClientPage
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
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, clientPortal: null });
  const onStatus = vi.fn();
  const refreshAll = vi.fn(async () => {});

  const clearCloseFailure = vi.fn();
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
    const actions = useLocalization({ onStatus, refreshAll, clearCloseFailure });
    return (
      <StandaloneClientPage Page={SidebarAppManagementPage}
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
  const failedMessage = onStatus.mock.lastCall[0];
  expect(clearCloseFailure).not.toHaveBeenCalled();
  ipc.localizeClaude.mockResolvedValueOnce({totalStats: {replacedCount: 4}});
  await act(async () => findButton("一键汉化").click());
  expect(clearCloseFailure).toHaveBeenCalledWith("claude", failedMessage);
  expect(onStatus).toHaveBeenLastCalledWith(expect.stringContaining("Claude 汉化完成"));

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

test("concurrent process and version prompts are answered individually in arrival order", async () => {
  let actions;
  function Harness() {
    actions = useLocalization({ onStatus: vi.fn(), refreshAll: vi.fn() });
    return null;
  }
  await act(async () => root.render(<Harness />));
  ipc.localizeCodex.mockRejectedValueOnce({
    code: "precondition_failed", message: "baseline state 'UnverifiedVersionChange' refuses operation",
  });
  ipc.localizeClaude.mockRejectedValueOnce({ code: "process_running", message: "Claude.exe" });
  await act(async () => {
    await actions.handleLocalizeCodex("codex.asar");
    await actions.handleLocalizeClaude("claude.asar");
  });
  expect(actions.unverifiedVersionPrompt?.client).toBe("codex");
  expect(actions.runningProcessPrompt).toBeNull();
  await act(async () => actions.dismissUnverifiedVersionPrompt());
  expect(actions.unverifiedVersionPrompt).toBeNull();
  expect(actions.runningProcessPrompt?.client).toBe("claude");
  expect(ipc.acceptUnverifiedVersion).not.toHaveBeenCalled();
  expect(ipc.closeAppProcesses).not.toHaveBeenCalled();
});

test("a process restarting after baseline acceptance retries only localization", async () => {
  let actions;
  const refreshAll = vi.fn();
  const refreshAuditLogs = vi.fn();
  function Harness() {
    actions = useLocalization({ onStatus: vi.fn(), refreshAll, refreshAuditLogs });
    return null;
  }
  await act(async () => root.render(<BusyProvider><Harness /></BusyProvider>));
  const running = { code: "process_running", message: "Claude.exe" };
  ipc.localizeClaude
    .mockRejectedValueOnce({
      code: "precondition_failed", message: "baseline state 'UnverifiedVersionChange' refuses operation",
    })
    .mockRejectedValueOnce(running)
    .mockResolvedValueOnce({ totalStats: { replacedCount: 42 } });
  ipc.acceptUnverifiedVersion.mockRejectedValueOnce(running).mockResolvedValueOnce({});
  await act(async () => actions.handleLocalizeClaude("claude.asar", "C:/Claude"));
  await act(async () => actions.confirmAcceptUnverifiedVersion());
  expect(actions.runningProcessPrompt?.client).toBe("claude");
  await act(async () => actions.confirmCloseAndContinue());
  expect(actions.runningProcessPrompt?.client).toBe("claude");
  await act(async () => actions.confirmCloseAndContinue());
  expect(actions.runningProcessPrompt).toBeNull();
  expect(ipc.acceptUnverifiedVersion).toHaveBeenCalledTimes(2);
  expect(ipc.localizeClaude).toHaveBeenCalledTimes(3);
  expect(refreshAuditLogs).toHaveBeenCalledTimes(3);
  expect(refreshAll).toHaveBeenCalledTimes(1);
});

test("a new version arriving while processes close cannot reuse the prior baseline confirmation", async () => {
  const onStatus = vi.fn();
  const closing = Promise.withResolvers();
  let actions;
  function Harness({ version }) {
    const scan = { os: "windows", codex: {
      detected: true, installKind: "portable", installRoot: "D:/copy", asarPath: "D:/copy/app.asar", appVersion: version,
    } };
    actions = useLocalization({ scan, onStatus, refreshAll: vi.fn() });
    return null;
  }
  ipc.createAsarBackup.mockRejectedValueOnce({
    code: "precondition_failed", message: "baseline state 'UnverifiedVersionChange' refuses operation",
  });
  ipc.acceptUnverifiedVersion.mockRejectedValueOnce({ code: "process_running", message: "Codex.exe" });
  ipc.closeAppProcesses.mockReturnValueOnce(closing.promise);
  await act(async () => root.render(<Harness version="26.1201.55" />));
  await act(async () => actions.handleBackup("codex", "D:/copy/app.asar", "D:/copy"));
  await act(async () => actions.confirmAcceptUnverifiedVersion());
  expect(actions.runningProcessPrompt?.client).toBe("codex");
  let retry;
  await act(async () => { retry = actions.confirmCloseAndContinue(); });
  expect(ipc.closeAppProcesses).toHaveBeenCalledOnce();
  await act(async () => root.render(<Harness version="26.1215.99" />));
  await act(async () => { closing.resolve({}); await retry; });
  expect(ipc.acceptUnverifiedVersion).toHaveBeenCalledOnce();
  expect(ipc.createAsarBackup).toHaveBeenCalledOnce();
  expect(onStatus.mock.lastCall[0]).toContain("请重新核对");
});

test.each([
  ["acceptance", true], ["process", true], ["restore", true],
  ["acceptance", false], ["process", false], ["restore", false],
])("ASAR retry after %s rechecks the selected installation (changed %s)", async (step, changed) => {
  const onStatus = vi.fn();
  const waiting = Promise.withResolvers();
  const refreshAll = vi.fn();
  let actions;
  function Harness({ version, hasBackup }) {
    const scan = { os: "windows", codex: {
      detected: true, installKind: "portable", installRoot: "D:/copy", asarPath: "D:/copy/app.asar",
      appVersion: version, hasBackup,
    } };
    actions = useLocalization({ scan, onStatus, refreshAll });
    return null;
  }
  const accepting = step === "acceptance";
  const operation = step === "restore" ? ipc.restoreCodexLocalization : ipc.createAsarBackup;
  operation.mockRejectedValueOnce(accepting
    ? { code: "precondition_failed", message: "baseline state 'UnverifiedVersionChange' refuses operation" }
    : { code: "process_running", message: "Codex.exe" }).mockResolvedValue({});
  const reply = accepting ? ipc.acceptUnverifiedVersion : ipc.closeAppProcesses;
  reply.mockReturnValueOnce(waiting.promise);
  await act(async () => root.render(<Harness version="26.1201.55" hasBackup={false} />));
  const run = step === "restore" ? actions.handleRestore : actions.handleBackup;
  await act(async () => run("codex", "D:/copy/app.asar", "D:/copy"));
  let retry;
  await act(async () => {
    retry = accepting ? actions.confirmAcceptUnverifiedVersion() : actions.confirmCloseAndContinue();
  });
  expect(reply).toHaveBeenCalledOnce();
  await act(async () => root.render(<Harness version={changed ? "26.1215.99" : "26.1201.55"} hasBackup />));
  await act(async () => { waiting.resolve({}); await retry; });
  expect(operation).toHaveBeenCalledTimes(changed ? 1 : 2);
  expect(refreshAll).toHaveBeenCalledTimes(changed ? 0 : 1);
  if (changed) expect(onStatus.mock.lastCall[0]).toContain("请重新核对");
});

test("a process retry without an ASAR target keeps its own confirmation scope", async () => {
  const execute = vi.fn().mockRejectedValueOnce({ code: "process_running", message: "Codex.exe" })
    .mockResolvedValue(undefined);
  ipc.closeAppProcesses.mockResolvedValue({});
  let recovery;
  function Harness({ version }) {
    const scan = { os: "windows", codex: { detected: true, installRoot: "D:/copy", appVersion: version } };
    recovery = useLocalizationRecovery({ scan, setStatusMessage: vi.fn() });
    return null;
  }
  await act(async () => root.render(<Harness version="26.1201.55" />));
  await act(async () => {
    await recovery.runRecoverableAction({
      client: "codex", installRoot: "D:/copy", busyKey: "codex:CodexPortableClone",
      failurePrefix: "创建副本失败", allowUnverifiedPrompt: false,
    }, execute);
  });
  await act(async () => root.render(<Harness version="26.1215.99" />));
  expect(recovery.runningProcessPrompt?.installRoot).toBe("D:/copy");
  await act(async () => recovery.confirmCloseAndContinue());
  expect(ipc.closeAppProcesses).toHaveBeenCalledExactlyOnceWith("codex", "D:/copy");
  expect(execute).toHaveBeenCalledTimes(2);
});

test("a failed MSIX recovery still refreshes the already created portable copy", async () => {
  let actions;
  const refreshAll = vi.fn();
  function Harness() {
    actions = useLocalization({ onStatus: vi.fn(), refreshAll });
    return null;
  }
  await act(async () => root.render(<Harness />));
  ipc.prepareCodexPortableCopy.mockResolvedValueOnce({ asarPath: "codex.asar", destRoot: "portable" });
  ipc.localizeCodex.mockRejectedValueOnce({ code: "process_running", message: "Codex.exe" });
  ipc.closeAppProcesses.mockRejectedValueOnce({ code: "permission", message: "blocked" });
  await act(async () => actions.handleOneClickLocalizeMsixCodex("store"));
  expect(refreshAll).not.toHaveBeenCalled();
  await act(async () => actions.confirmCloseAndContinue());
  expect(ipc.localizeCodex).toHaveBeenCalledTimes(1);
  expect(refreshAll).toHaveBeenCalledWith(true);
});

test.each([
  ["skipped-user-modified", "patched", "保留当前选择"],
  ["disabled", "patched", "未写入语言设置"],
  ["applied", "missing", "未检测到可调整的语言开关"],
  ["already-applied", "already-enabled", "无需重复替换"],
])("Codex localization reports %s / %s accurately for either install path", async (localeStatus, status, text) => {
  const onStatus = vi.fn();
  let actions;
  function Harness() {
    actions = useLocalization({ onStatus, refreshAll: vi.fn(async () => {}) });
    return null;
  }
  ipc.localizeCodex.mockResolvedValue({
    localeStatus, i18nGate: { status }, menuStats: { replacedCount: 0 },
  });
  ipc.prepareCodexPortableCopy.mockResolvedValue({
    asarPath: "portable/app.asar", destRoot: "portable", appVersion: "26.1212.42035",
  });
  await act(async () => root.render(<BusyProvider><Harness /></BusyProvider>));
  for (const run of [
    () => actions.handleLocalizeCodex("portable/app.asar", "portable"),
    () => actions.handleOneClickLocalizeMsixCodex("store"),
  ]) {
    await act(async () => run());
    const [message, options] = onStatus.mock.lastCall;
    expect(message).toContain(text);
    expect(message).not.toMatch(/汉化完成|替换 0/);
    if (status !== "already-enabled") expect(options).toMatchObject({ level: "warning", persist: true });
  }
});

test.each([
  ["skipped-user-modified", "patched", "保留当前选择"],
  ["disabled", "patched", "未写入语言设置"],
  ["applied", "missing", "未检测到可调整的语言开关"],
  ["already-applied", "missing", "未检测到可调整的语言开关"],
])("Codex macOS keeps the manifest notice with %s / %s", async (localeStatus, status, text) => {
  const onStatus = vi.fn();
  let actions;
  function Harness() {
    actions = useLocalization({ onStatus, refreshAll: vi.fn(async () => {}) });
    return null;
  }
  ipc.localizeCodex.mockResolvedValue({
    localeStatus, i18nGate: { status }, menuStats: { replacedCount: 0, alreadyLocalizedCount: 278 },
  });
  await act(async () => root.render(<BusyProvider><Harness /></BusyProvider>));
  for (const name of ["Codex", "ChatGPT"]) {
    const app = `/Applications/${name}.app`;
    await act(async () => actions.handleLocalizeCodex(`${app}/Contents/Resources/app.asar`, app));
    const [message, options] = onStatus.mock.lastCall;
    expect(message).toContain(text);
    expect(message.match(/macOS 保留应用包内置插件清单原文。/g)).toHaveLength(1);
    expect(message).not.toMatch(/汉化完成|替换 0/);
    expect(options).toMatchObject({ level: "warning", persist: true });
  }
  await act(async () => actions.handleLocalizeCodex("C:/Codex/resources/app.asar", "C:/Codex"));
  expect(onStatus.mock.lastCall[0]).not.toContain("macOS");
});

test("Codex localization reports sealed plugin manifests only for macOS applications", async () => {
  const onStatus = vi.fn();
  const refreshAll = vi.fn(async () => {});
  let actions;
  function Harness() {
    actions = useLocalization({ onStatus, refreshAll });
    return null;
  }
  ipc.localizeCodex.mockResolvedValue({ menuStats: { replacedCount: 42 } });
  await act(async () => root.render(<BusyProvider><Harness /></BusyProvider>));
  const done = "Codex 汉化完成（替换 42 处菜单文案）。";
  for (const name of ["Codex", "ChatGPT"]) {
    const app = `/Applications/${name}.app`;
    await act(async () => actions.handleLocalizeCodex(`${app}/Contents/Resources/app.asar`, app));
    expect(onStatus).toHaveBeenLastCalledWith(done + "macOS 保留应用包内置插件清单原文。");
  }
  await act(async () => actions.handleLocalizeCodex("C:/Codex/resources/app.asar", "C:/Codex"));
  expect(onStatus).toHaveBeenLastCalledWith(done);
});

test("background-only process hint, restore prompt, Deep Clean close-and-rescan, and error toast close action work end-to-end", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, clientPortal: null });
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
      <StandaloneClientPage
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

test.each([
  ["dock", true], ["sidebar", true], ["dock", false], ["sidebar", false],
])("%s retires baseline consent after a rescan (changed copy %s) and allows a fresh preview", async (layout, changedCopy) => {
  const { default: App } = await import("../../src/app/App");
  window.localStorage.setItem("cca.ui.layout", layout);
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, clientPortal: null, allowCustomEndpoints: true, presets: [] });
  ipc.getPrivacyMode.mockResolvedValue(false);
  const scan = (installRoot, appVersion, installKind) => ({
    os: "windows", arch: "x86_64", claude: { detected: false, notes: [] }, codex: { detected: false, notes: [] },
    antigravity: { detected: true, installRoot, appVersion, installKind, asarPath: installRoot + "/resources/app.asar",
      cacheDirsFound: 0, hasBackup: false, notes: [] },
  });
  const first = scan("D:/user", "2.40.0", "windows-user");
  const next = changedCopy ? scan("D:/system", "2.42.0", "windows-system") : scan("D:/user", "2.42.0", "windows-user");
  const refresh = Promise.withResolvers();
  ipc.scanAllApps.mockResolvedValueOnce(first).mockReturnValueOnce(refresh.promise).mockResolvedValue(next);
  ipc.listManagedInstallations.mockResolvedValue([]);
  ipc.getConfigHealth.mockResolvedValue({ status:"ok", issues:[], pendingTransactions:[] });
  ipc.getAuditLogs.mockResolvedValue([]);
  ipc.getConnectionStatus.mockResolvedValue({ slot: "Official", hasSavedProvider: false, recoveryPending: false });
  ipc.listConnectionProfiles.mockResolvedValue([]);
  ipc.listenOperationProgress.mockResolvedValue(vi.fn());
  ipc.getOperationSnapshot.mockResolvedValue({ busy: false, phase: "idle", activeCount: 0 });
  ipc.listenConnectionImport.mockResolvedValue(vi.fn());
  ipc.getPendingConnectionImport.mockResolvedValue(null);
  ipc.listenQuitBlocked.mockResolvedValue(vi.fn());
  const blocked = Promise.withResolvers();
  const error = { code: "precondition_failed", message: "baseline state 'UnverifiedVersionChange' refuses operation" };
  ipc.localizeAntigravity.mockReturnValueOnce(blocked.promise).mockRejectedValueOnce(error)
    .mockResolvedValue({ entryCount: 12, clearedCacheDirs: [] });
  ipc.acceptUnverifiedVersion.mockResolvedValue({ app: "antigravity", appVersion: next.antigravity.appVersion });
  const click = async label => {
    const button = [...container.querySelectorAll("button")].find(
      b => b.textContent.trim() === label || b.getAttribute("aria-label") === label,
    );
    expect(button?.disabled).toBe(false);
    await act(async () => button.click());
  };
  const dialog = () => container.querySelector('[role="alertdialog"]');
  try {
    await act(async () => root.render(<BusyProvider><App /></BusyProvider>));
    expect(container.querySelector(".app-shell").dataset.layout).toBe(layout);
    if (layout === "dock") await click("Antigravity");
    await click("一键汉化");
    expect(ipc.localizeAntigravity.mock.calls[0][0]).toBe(first.antigravity.asarPath);
    await click(layout === "dock" ? "重新扫描" : "重新扫描本机");
    if (changedCopy) await act(async () => refresh.resolve(next));
    await act(async () => blocked.reject(error));
    if (!changedCopy) {
      expect(dialog().textContent).toContain(first.antigravity.appVersion);
      await act(async () => refresh.resolve(next));
    }
    expect(dialog()).toBeNull();
    expect(ipc.acceptUnverifiedVersion).not.toHaveBeenCalled();
    expect(container.textContent).toContain("请重新");
    await click("一键汉化");
    expect(dialog().textContent).toContain(next.antigravity.appVersion);
    await click("接纳新版本并继续汉化");
    expect(ipc.acceptUnverifiedVersion).toHaveBeenCalledExactlyOnceWith("antigravity", next.antigravity.asarPath);
    expect(ipc.localizeAntigravity.mock.lastCall[0]).toBe(next.antigravity.asarPath);
  } finally {
    window.localStorage.removeItem("cca.ui.layout");
  }
});

test("unverified version change opens confirmation dialog, accepts baseline, and auto-continues localization", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, clientPortal: null });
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
      <StandaloneClientPage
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
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, clientPortal: null });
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
    { app: "antigravity", locale: "zh-HK", packVersion: "2026.12.13", sourceKind: "builtin", entryCount: 9733 },
  ]);
  await act(async () => moreItems[1].click());
  const packDialog = container.querySelector('[role="dialog"]');
  expect(packDialog).toBeTruthy();
  expect(packDialog.textContent).toContain("更新中文词库");
  expect(packDialog.querySelector(".pack-dialog-summary").textContent)
    .toBe("v2026.12.13 · 简中、港繁各 9733 条 · 内置离线");
  const language = packDialog.querySelector('select[aria-label="下次汉化语言"]');
  expect(language.value).toBe("zh-CN");
  await act(async () => {
    language.value = "zh-HK";
    language.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(step2.textContent).toContain("下次使用 zh-HK");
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
      { app: "antigravity", locale: "zh-HK", packVersion: "0.4.1-remote", sourceKind: "verified-override", entryCount: 9750 },
    ],
  });
  ipc.getActivePackSummaries.mockResolvedValueOnce([
    { app: "antigravity", locale: "zh-CN", packVersion: "0.4.1-remote", sourceKind: "verified-override", entryCount: 9750 },
    { app: "antigravity", locale: "zh-HK", packVersion: "0.4.1-remote", sourceKind: "verified-override", entryCount: 9750 },
  ]);
  const syncDialogBtn = [...packDialog.querySelectorAll("button")].find((b) => b.textContent?.trim() === "下载并核验词库");
  expect(syncDialogBtn.disabled).toBe(false);
  await act(async () => syncDialogBtn.click());
  expect(onStatus).toHaveBeenCalledWith("已同步 1 个应用的中文词库。");
  expect(ipc.syncRemoteI18nPacks).toHaveBeenCalledWith(
    DEFAULT_REPO_I18N_PACKS_MANIFEST_URL,
    null,
    "https://gh-proxy.com/",
  );
  expect(packDialog.querySelector(".pack-dialog-summary").textContent)
    .toBe("v0.4.1-remote · 简中、港繁各 9750 条 · 远程已校验覆盖");
  expect(language.value).toBe("zh-HK");

  await act(async () => [...packDialog.querySelectorAll("button")].find((b) => b.textContent?.trim() === "关闭").click());
  expect(container.querySelector('[role="dialog"]')).toBeNull();

  ipc.localizeAntigravity.mockResolvedValueOnce({ entryCount: 9750, clearedCacheDirs: [] });
  await act(async () => buttonEls[1].click());
  await act(async () => step2.querySelector('[role="menuitem"]').click());
  expect(ipc.localizeAntigravity).toHaveBeenCalledWith(asarPath, expect.objectContaining({ locale: "zh-HK" }));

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

test("Unified 3-client 便携副本 labels, 2-channel Claude switcher, symmetrical 打开商店原版, and dismissible protocol notice", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, clientPortal: null });
  ipc.configureClaudeProtocolHandler.mockResolvedValue({
    activeTrack: "store",
    displayName: "Claude Desktop（便携副本）",
    targetExe: "C:/Users/demo/.claude/portable-app/app/Claude.exe",
    win32Registered: true,
    requiresSystemDefaultSelection: true,
    openedSystemSettings: true,
    status: {
      registeredCommandExe: "C:/Users/demo/.claude/portable-app/app/Claude.exe",
      msixProtocolPresent: true,
      matchesActiveExe: true,
      win32ProgIdRegistered: true,
      userChoiceProgid: null,
    },
    guidance: "已切换至「Claude Desktop（便携副本）」并同步快捷方式与协议注册。",
  });
  ipc.syncClientProtocolHandler.mockResolvedValue({
    activeTrack: "store",
    displayName: "Codex Desktop（便携副本）",
    targetExe: "C:/Users/demo/AppData/Local/CCA-App-Manager/Apps/codex/LaunchCodex.exe",
    win32Registered: true,
    requiresSystemDefaultSelection: true,
    openedSystemSettings: true,
    status: {
      registeredCommandExe: "C:/Users/demo/AppData/Local/CCA-App-Manager/Apps/codex/LaunchCodex.exe",
      msixProtocolPresent: true,
      matchesActiveExe: true,
      win32ProgIdRegistered: true,
      userChoiceProgid: null,
    },
    guidance: "已打开系统默认应用：请搜索「codex」并选择「Codex Desktop（便携副本）」确认一次。",
  });

  // 1. Store-backed Claude portable copy displays unified 便携副本 label (parity with Codex).
  const storePortableScan = {
    os: "windows",
    arch: "x86_64",
    codex: {
      detected: true,
      installKind: "portable",
      installRoot: "C:/Users/demo/AppData/Local/CCA-App-Manager/Apps/codex",
      asarPath: "C:/Users/demo/AppData/Local/CCA-App-Manager/Apps/codex/app/resources/app.asar",
      exePath: "C:/Users/demo/AppData/Local/CCA-App-Manager/Apps/codex/app/ChatGPT.exe",
      appVersion: "26.1209.5187",
      hasBackup: true,
      localized: true,
      portalInstalled: false,
      cliDetected: true,
      portableRecommended: false,
      notes: [],
    },
    codexMsixPackageVersion: "26.1209.5187.0",
    codexMsixInstallRoot: "C:/Program Files/WindowsApps/OpenAI.Codex_26.1209.5187.0_x64__2p2nqsd0c76g0",
    codexProtocolStatus: {
      scheme: "codex",
      ccaProgid: "CCA.CodexDesktop",
      registeredCommandExe: "C:/Users/demo/AppData/Local/CCA-App-Manager/Apps/codex/LaunchCodex.exe",
      msixProtocolPresent: true,
      matchesActiveExe: true,
      win32ProgidRegistered: true,
      userChoiceProgid: null,
    },
    claude: {
      detected: true,
      installKind: "portable",
      installRoot: "C:/Users/demo/.claude/portable-app",
      appAsarPath: "C:/Users/demo/.claude/portable-app/app/resources/app.asar",
      exePath: "C:/Users/demo/.claude/portable-app/app/Claude.exe",
      appVersion: "19.9903.1",
      hasBackup: true,
      localized: true,
      portalInstalled: false,
      cliDetected: false,
      hasStaleApiKeyHelper: false,
      notes: [],
    },
    claudeMsixPackageVersion: "19.9903.1",
    claudeMsixInstallRoot: "C:/Program Files/WindowsApps/Claude_19.9903.1.0_x64__pzs8sxrjxfjjc",
    claudeInstallOptions: [
      {
        track: "store",
        installKind: "portable",
        label: "微软商店版",
        installRoot: "C:/Users/demo/.claude/portable-app",
        exePath: "C:/Users/demo/.claude/portable-app/app/Claude.exe",
        appVersion: "19.9903.1",
        active: true,
      },
    ],
    claudeProtocolStatus: {
      registeredCommandExe: "C:/Users/demo/.claude/portable-app/app/Claude.exe",
      msixProtocolPresent: true,
      matchesActiveExe: true,
      win32ProgidRegistered: true,
      userChoiceProgid: "CCA.ClaudeDesktop",
    },
    antigravity: { detected: false, notes: [] },
  };
  expect(formatClientInstallKind("claude", storePortableScan)).toBe("便携副本");
  expect(formatClientInstallKindTooltip("claude", storePortableScan)).toContain("19.9903.1");

  const onStatus = vi.fn();
  const refreshAll = vi.fn(async () => {});
  const minimalLifecycle = {
    activeDownloadSource: { id: "official", label: "官方直连", kind: "direct" },
    allDownloadSources: [],
    clientUpdates: null,
    busyAction: false,
    busyByClient: {},
    handleCheckClientUpdates: vi.fn(async () => {}),
    handleOneClickInstallClient: vi.fn(async () => {}),
  };
  function ClaudeTrackHarness({ scan }) {
    const actions = useLocalization({ onStatus, refreshAll });
    return (
      <LocalizationPage
        scan={scan}
        privacyMode={false}
        actions={actions}
        lifecycle={minimalLifecycle}
      />
    );
  }

  // Single-channel Store Claude (backed by portable copy) + confirmed UserChoice hides notice completely (parity with Codex).
  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <ClaudeTrackHarness scan={storePortableScan} />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );
  expect(container.querySelector('[aria-label="Claude 版本选择与登录回调设置"]')).toBeNull();

  // Step 1 "..." menu offers symmetrical 打开商店原版 escape hatch when on Store-backed portable copy.
  ipc.launchDesktopApp.mockResolvedValueOnce({
    app: "claude",
    installRoot: "C:/Program Files/WindowsApps/Claude_19.9903.1.0_x64__pzs8sxrjxfjjc",
    launchedPath: "shell:AppsFolder\\Claude_pzs8sxrjxfjjc!Claude",
  });
  const moreBtn = container.querySelector('[aria-label="更多安装操作"]');
  expect(moreBtn).toBeTruthy();
  await act(async () => moreBtn.click());
  const openStoreItem = [...container.querySelectorAll('[role="menuitem"]')].find(
    (b) => b.textContent?.trim() === "打开商店原版",
  );
  expect(openStoreItem).toBeTruthy();
  await act(async () => openStoreItem.click());
  expect(ipc.launchDesktopApp).toHaveBeenLastCalledWith(
    "claude",
    "C:/Program Files/WindowsApps/Claude_19.9903.1.0_x64__pzs8sxrjxfjjc",
  );

  // Switch to Codex tab -> unified dismissible codex:// one-time Default Apps floating capsule appears (zero layout shift inside .step-stack).
  const codexTab = container.querySelector('[data-client-switch="codex"]');
  await act(async () => codexTab.click());
  const codexNotice = container.querySelector('[aria-label="codex 协议回调设置"]');
  expect(codexNotice).toBeTruthy();
  expect(codexNotice.classList.contains("claude-track-floating")).toBe(true);
  expect(container.querySelector(".step-stack")?.contains(codexNotice)).toBe(false);
  expect(codexNotice.textContent).toContain("确认 codex:// 回调");
  const confirmCodexBtn = [...codexNotice.querySelectorAll("button")].find((b) =>
    b.textContent.includes("确认 codex:// 回调"),
  );
  expect(confirmCodexBtn).toBeTruthy();
  await act(async () => confirmCodexBtn.click());
  expect(ipc.syncClientProtocolHandler).toHaveBeenLastCalledWith("codex", null, true);

  // Dismiss button cleanly hides the notice for the current session.
  const dismissBtn = codexNotice.querySelector('[aria-label="暂时收起回调提示"]');
  expect(dismissBtn).toBeTruthy();
  await act(async () => dismissBtn.click());
  expect(container.querySelector('[aria-label="codex 协议回调设置"]')).toBeNull();

  // Switch back to Claude with dual channels (官网安装版 + 微软商店版 backed by portable copy) -> floating bottom-right capsule with strictly 2 pills!
  const claudeTab = container.querySelector('[data-client-switch="claude"]');
  await act(async () => claudeTab.click());
  const dualChannelScan = {
    ...storePortableScan,
    claude: {
      ...storePortableScan.claude,
      installKind: "official-installer",
      installRoot: "C:/Users/demo/AppData/Local/AnthropicClaude/app-19.9903.1",
      exePath: "C:/Users/demo/AppData/Local/AnthropicClaude/app-19.9903.1/claude.exe",
    },
    claudeInstallOptions: [
      {
        track: "official",
        installKind: "official-installer",
        label: "官网安装版",
        installRoot: "C:/Users/demo/AppData/Local/AnthropicClaude/app-19.9903.1",
        exePath: "C:/Users/demo/AppData/Local/AnthropicClaude/app-19.9903.1/claude.exe",
        appVersion: "19.9903.1",
        active: true,
      },
      {
        track: "store",
        installKind: "portable",
        label: "微软商店版",
        installRoot: "C:/Users/demo/.claude/portable-app",
        exePath: "C:/Users/demo/.claude/portable-app/app/Claude.exe",
        appVersion: "19.9903.1",
        active: false,
      },
    ],
    claudeProtocolStatus: {
      registeredCommandExe: "C:/Users/demo/AppData/Local/AnthropicClaude/app-19.9903.1/claude.exe",
      msixProtocolPresent: true,
      matchesActiveExe: true,
      win32ProgidRegistered: false,
      userChoiceProgid: null,
    },
  };
  await act(async () =>
    root.render(
      <FlavorProvider>
        <BusyProvider>
          <ClaudeTrackHarness scan={dualChannelScan} />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );
  const notice = container.querySelector('[aria-label="Claude 版本选择与登录回调设置"]');
  expect(notice).toBeTruthy();
  expect(notice.classList.contains("claude-track-floating")).toBe(true);
  expect(container.querySelector(".step-stack")?.contains(notice)).toBe(false);
  expect(notice.textContent).not.toContain("微软商店副本");
  const channelPills = [...notice.querySelectorAll('[role="group"] button')];
  expect(channelPills.map((b) => b.textContent?.trim())).toEqual(["官网安装版", "微软商店版"]);

  await act(async () => channelPills[1].click());
  expect(ipc.configureClaudeProtocolHandler).toHaveBeenLastCalledWith("store", false);
  expect(refreshAll).toHaveBeenCalledWith(false);

  const confirmClaudeBtn = [...notice.querySelectorAll("button")].find((b) =>
    b.textContent.includes("确认 claude:// 回调"),
  );
  expect(confirmClaudeBtn).toBeTruthy();
  await act(async () => confirmClaudeBtn.click());
  expect(ipc.configureClaudeProtocolHandler).toHaveBeenLastCalledWith("official", true);
});

function makeDeferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

test("confirming RunningProcessDialog and UnverifiedVersionDialog closes modal immediately so other clients can run in parallel", async () => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, clientPortal: null });
  const onStatus = vi.fn();
  const refreshAll = vi.fn(async () => {});
  const refreshAuditLogs = vi.fn(async () => {});
  const agRoot = "C:/Users/demo/AppData/Local/Programs/Antigravity";
  const agAsar = `${agRoot}/resources/app.asar`;
  const claudeRoot = "C:/Users/demo/AppData/Local/AnthropicClaude/app-1.0.0";
  const claudeAsar = `${claudeRoot}/resources/app.asar`;

  const scan = {
    os: "windows",
    arch: "x86_64",
    codex: { detected: false, notes: [] },
    claude: {
      detected: true,
      installKind: "official-installer",
      installRoot: claudeRoot,
      appAsarPath: claudeAsar,
      appVersion: "1.0.0",
      hasBackup: false,
      localized: false,
      notes: [],
    },
    antigravity: {
      detected: true,
      installKind: "windows-user",
      installRoot: agRoot,
      asarPath: agAsar,
      appVersion: "2.40.0",
      hasBackup: false,
      localized: false,
      cacheDirsFound: 0,
      notes: [],
    },
  };

  function Harness() {
    const actions = useLocalization({ onStatus, refreshAll, refreshAuditLogs });
    const [selected, setSelected] = React.useState("antigravity");
    return (
      <StandaloneClientPage
        scan={scan}
        privacyMode={false}
        actions={actions}
        selectedClient={selected}
        onSelectClient={setSelected}
      />
    );
  }

  const closeDeferred = makeDeferred();
  const acceptDeferred = makeDeferred();
  ipc.localizeAntigravity
    .mockRejectedValueOnce({
      code: "process_running",
      message: "检测到目标进程正在运行（Antigravity.exe、language_server.exe），请先退出应用。",
    })
    .mockRejectedValueOnce({
      code: "precondition_failed",
      message: "baseline state 'UnverifiedVersionChange' refuses operation: 未通过官方验签",
    })
    .mockResolvedValueOnce({
      entryCount: 5300,
      clearedCacheDirs: [],
      skippedCacheDirs: [],
    });
  ipc.closeAppProcesses.mockReturnValueOnce(closeDeferred.promise);
  ipc.acceptUnverifiedVersion.mockReturnValueOnce(acceptDeferred.promise);
  ipc.localizeClaude.mockResolvedValueOnce({
    totalStats: { replacedCount: 42 },
  });

  await act(async () =>
    root.render(
      <FlavorProvider key="non-blocking-modals">
        <BusyProvider>
          <Harness />
        </BusyProvider>
      </FlavorProvider>,
    ),
  );

  const findButton = (label) =>
    [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === label);

  // Trigger Antigravity localization -> hits process_running -> RunningProcessDialog opens.
  await act(async () => findButton("一键汉化").click());
  expect(container.querySelector('[role="alertdialog"]')?.textContent).toContain("Antigravity 正在运行");

  // Confirm close while closeAppProcesses is still pending:
  // Modal MUST disappear immediately so the user can switch to Claude and work in parallel!
  await act(async () => {
    findButton("关闭并继续汉化").click();
  });
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
  expect(findButton("一键汉化")?.disabled).toBe(true);

  // Switch to Claude tab and localize Claude while Antigravity is still closing!
  const claudeTab = [...container.querySelectorAll('[role="tab"]')].find((b) =>
    b.textContent?.includes("Claude"),
  );
  await act(async () => claudeTab.click());
  await act(async () => findButton("一键汉化").click());
  expect(ipc.localizeClaude).toHaveBeenCalledWith(claudeAsar, { locale: "zh-CN" });

  // Resolve Antigravity close -> retry hits UnverifiedVersionChange -> dialog opens.
  await act(async () => {
    closeDeferred.resolve({
      app: "antigravity",
      closedProcesses: ["Antigravity.exe", "language_server.exe"],
      remainingProcesses: [],
      alreadyStopped: false,
      usedForce: false,
      guidance: "已关闭",
    });
    await Promise.resolve();
  });
  expect(container.querySelector('[role="alertdialog"]')?.textContent).toContain("检测到 Antigravity 已更新");

  // Confirm accept baseline while acceptUnverifiedVersion is still pending:
  // Modal MUST also dismiss immediately instead of blocking the workbench!
  await act(async () => {
    findButton("接纳新版本并继续汉化").click();
  });
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();

  await act(async () => {
    acceptDeferred.resolve({
      app: "antigravity",
      appVersion: "2.40.0",
      backupId: "bak-2",
      baselineProvenance: "RecordedLocalInitialBaseline",
      fileCount: 1,
    });
    await Promise.resolve();
  });
  expect(ipc.localizeAntigravity).toHaveBeenCalledTimes(3);
  expect(onStatus).toHaveBeenCalledWith("Antigravity 汉化完成（加载 5300 条词库，清理 0 处缓存）。");
});

test.each(["switch client", "dismiss preview"])("DeepCleanSection discards a pending rescan after %s", async (change) => {
  const closeDeferred = makeDeferred();
  ipc.closeAppProcesses.mockReturnValueOnce(closeDeferred.promise);
  const handlePreviewDeepClean = vi.fn(async () => {});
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
    planDigest: "digest-ag-nonblocking",
  });

  function DcHarness() {
    const [activeApp, setActiveApp] = React.useState("antigravity");
    const [plan, setPlan] = React.useState(loadedDc.plan);
    const dcLifecycle = {
      scan: {
        os: "windows",
        arch: "x86_64",
        codex: { detected: false, notes: [] },
        claude: { detected: true, installRoot: "C:/Claude", notes: [] },
        antigravity: {
          detected: true,
          installRoot: "C:/Users/demo/AppData/Local/Programs/Antigravity",
          notes: [],
        },
      },
      busyAction: false,
      busyByClient: { claude: false, codex: false, antigravity: false },
      deepCleanApp: activeApp,
      deepCleanSelection: loadedDc.selection,
      deepCleanPlan: plan,
      deepCleanPreviewError: null,
      deepCleanPreviewLoading: false,
      canConfirmDeepClean: false,
      lastDeepCleanReport: null,
      handleSelectDeepCleanApp: setActiveApp,
      handleUpdateDeepCleanSelection: vi.fn(),
      handleCloseDeepCleanPreview: () => setPlan(null),
      handlePreviewDeepClean,
      handleExecuteDeepClean: vi.fn(async () => {}),
    };
    return (
      <BusyProvider>
        <DeepCleanSection privacyMode={false} lifecycle={dcLifecycle} />
      </BusyProvider>
    );
  }

  await act(async () => root.render(<DcHarness />));

  const findButton = (label) =>
    [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === label);

  await act(async () => findButton("关闭 Antigravity 并重新扫描").click());
  expect(container.querySelector('[role="alertdialog"]')?.textContent).toContain("Antigravity 正在运行");

  await act(async () => {
    findButton("关闭并重新扫描").click();
  });

  // Modal closes immediately; Antigravity close button reflects in-flight status;
  // switching to Claude tab remains enabled and works immediately.
  expect(container.querySelector('[role="alertdialog"]')).toBeNull();
  expect(findButton("正在关闭 Antigravity…")?.disabled).toBe(true);

  if (change === "switch client") {
    const claudeTab = [...container.querySelectorAll('[role="tab"]')].find((b) =>
      b.textContent?.includes("Claude"),
    );
    expect(claudeTab?.disabled).toBe(false);
    await act(async () => claudeTab.click());
  } else {
    await act(async () => findButton("收起清单").click());
  }

  // Finishing the old shutdown must not bring back a dismissed plan or switch clients.
  await act(async () => {
    closeDeferred.resolve({
      app: "antigravity",
      closedProcesses: ["Antigravity.exe"],
      remainingProcesses: [],
      alreadyStopped: false,
      usedForce: false,
      guidance: "已关闭",
    });
    await Promise.resolve();
  });
  expect(handlePreviewDeepClean).not.toHaveBeenCalled();
});

test.each([
  ["dock", LocalizationPage],
  ["sidebar", SidebarAppManagementPage],
])("%s offers read-only Chinese help on restricted Mac apps without sending the search", async (_, Page) => {
  ipc.isTauriRuntime.mockReturnValue(true);
  ipc.getBuildFlavor.mockResolvedValue({ flavorId: defaultFlavorId, clientPortal: null });
  const scan = {
    os: "macos", arch: "aarch64", codex: { detected: false, notes: [] },
    claude: { detected: true, installKind: "macos-app", installRoot: "/fixture/Claude.app", appAsarPath: "app.asar", notes: [] },
    antigravity: { detected: true, installKind: "macos-app", installRoot: "/fixture/Antigravity.app", asarPath: "app.asar", notes: [] },
  };
  const report = { clients: ["claude", "antigravity"].map(app =>
    ({ app, matchKind: "blocked", localization: "blocked", plugin: "unsupported" })) };
  function Harness({ client }) {
    const actions = useLocalization({ onStatus: vi.fn(), refreshAll: vi.fn() });
    return <Page scan={scan} privacyMode={false} actions={actions} selectedClient={client}
      lifecycle={{ compatibility: { report, check: vi.fn() } }} />;
  }
  const view = client => <div className="app-shell"><FlavorProvider><BusyProvider><Harness client={client} /></BusyProvider></FlavorProvider></div>;
  const button = text => [...container.querySelectorAll("button")].find(b => b.textContent.trim() === text);
  const modal = () => document.body.querySelector("dialog.language-reference");
  const lookup = text => act(async () => {
    const el = modal().querySelector("input");
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(el, text);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
  ipc.getLocalizationTerms.mockResolvedValue([
    {source:"Open Settings",target:"打开设置"}, {source:"Settings",target:"设置"},
    {source:"Preview",target:"预览"},
  ]);
  await act(async () => root.render(view("claude")));
  expect(ipc.getLocalizationTerms).not.toHaveBeenCalled();
  expect(button("一键汉化")).toBeUndefined();
  button("中文对照").focus();
  await act(async () => button("中文对照").click());
  expect(modal().open).toBe(true);
  expect(container.querySelector(".app-shell").contains(modal())).toBe(true);
  expect(document.activeElement).toBe(modal().querySelector("input"));
  await act(async () => modal().querySelector("input").dispatchEvent(new KeyboardEvent("keydown", {
    key:"Tab", bubbles:true, cancelable:true,
  })));
  expect(document.activeElement).toBe(modal().querySelector("button"));
  await lookup("  SETtings ");
  expect(modal().querySelector("dd").textContent).toBe("设置");
  await lookup("预览");
  expect(modal().querySelector("dt").textContent).toBe("Preview");
  await lookup("unmatched local term");
  expect(modal().textContent).toContain("未找到");
  expect(ipc.getLocalizationTerms.mock.calls).toEqual([["claude", "zh-CN"]]);
  const escape = isComposing => act(async () => {
    modal().querySelector("input").dispatchEvent(new KeyboardEvent("keydown", {
      key: "Escape", bubbles: true, cancelable: true, isComposing,
    }));
  });
  await escape(true);
  expect(modal().open).toBe(true);
  await escape(false);
  expect(modal()).toBeNull();
  expect(document.activeElement).toBe(button("中文对照"));
  await act(async () => button("中文对照").click());
  expect(modal().querySelector("input").value).toBe("");
  await act(async () => modal().querySelector("button").click());
  expect(modal()).toBeNull();
  await act(async () => root.render(view("antigravity")));
  ipc.getLocalizationTerms.mockRejectedValueOnce(new Error("private exception"));
  await act(async () => button("中文设置").click());
  expect(modal().textContent).toContain("Appearance → Language");
  expect(modal().textContent).toContain("加载失败");
  expect(modal().textContent).not.toContain("private exception");
  expect(modal().querySelector("input").value).toBe("");
  await act(async () => modal().dispatchEvent(new Event("cancel", { cancelable:true })));
  expect(modal()).toBeNull();
  expect(ipc.localizeClaude).not.toHaveBeenCalled();
  expect(ipc.localizeAntigravity).not.toHaveBeenCalled();
  expect(ipc.syncRemoteI18nPacks).not.toHaveBeenCalled();
  scan.os = "windows";
  await act(async () => root.render(view("claude")));
  expect(button("中文对照")).toBeUndefined();
  expect(button("一键汉化").disabled).toBe(true);
});

test("Claude reports partial translations for missing Ion catalogs in both localization paths", async () => {
  let actions;
  const onStatus = vi.fn();
  const refreshAll = vi.fn();
  function Harness() {
    actions = useLocalization({ onStatus, refreshAll });
    return null;
  }
  await act(async () => root.render(<BusyProvider><Harness /></BusyProvider>));
  const stats = { replacedCount: 7, skippedTrapCount: 23, alreadyLocalizedCount: 0 };
  ipc.localizeClaude.mockResolvedValueOnce({
    totalStats: stats, ionCatalogUnavailable: true, skippedMessageCount: 2,
  });
  await act(async () => actions.handleLocalizeClaude("app.asar", "C:/Claude"));
  const [regular, regularOptions] = onStatus.mock.lastCall;
  expect(regular).toContain("部分汉化");
  expect(regular).toContain("主词库");
  expect(regular).toContain("替换 7 处");
  expect(regular).toContain("2 条消息");
  expect(regular).not.toContain("汉化完成");
  expect(regularOptions).toMatchObject({ level: "warning", persist: true });
  expect(refreshAll).toHaveBeenCalledTimes(1);

  ipc.prepareClaudePortableCopy.mockResolvedValueOnce({
    primaryAsarPath: "portable/app.asar", secondaryAsarPath: "portable/ion-dist.asar",
    appVersion: "2.13.7", destRoot: "C:/ClaudePortable",
  });
  ipc.localizeClaude.mockResolvedValueOnce({
    totalStats: { ...stats, replacedCount: 0 }, ionCatalogUnavailable: true,
  });
  await act(async () => actions.handleOneClickLocalizeMsixClaude("C:/ClaudeStore"));
  const [portable, portableOptions] = onStatus.mock.lastCall;
  expect(portable).toContain("部分汉化");
  expect(portable).toContain("v2.13.7");
  expect(portable).toContain("主词库");
  expect(portable).not.toContain("汉化完成");
  expect(portableOptions).toMatchObject({ level: "warning", persist: true });
  expect(ipc.localizeClaude).toHaveBeenLastCalledWith("portable/ion-dist.asar", { locale: "zh-CN" });
  expect(refreshAll).toHaveBeenLastCalledWith(true);
});

test("Claude reports skipped message arguments separately and ignores normal structural skips", async () => {
  let actions;
  const onStatus = vi.fn();
  function Harness() {
    actions = useLocalization({ onStatus, refreshAll: vi.fn() });
    return null;
  }
  await act(async () => root.render(<BusyProvider><Harness /></BusyProvider>));
  const stats = { replacedCount: 8, skippedTrapCount: 14, alreadyLocalizedCount: 1 };
  ipc.localizeClaude.mockResolvedValueOnce({ totalStats: stats });
  await act(async () => actions.handleLocalizeClaude("app.asar"));
  expect(onStatus).toHaveBeenLastCalledWith("Claude 汉化完成（替换 8 处文案）。");
  ipc.localizeClaude.mockResolvedValueOnce({ totalStats: stats, skippedMessageCount: 3 });
  await act(async () => actions.handleLocalizeClaude("app.asar"));
  const [message, options] = onStatus.mock.lastCall;
  expect(message).toContain("3 条消息");
  expect(message).toContain("保留原文");
  expect(message).not.toContain("部分汉化");
  expect(message).not.toContain("主词库");
  expect(options).toMatchObject({ level: "warning", persist: true });
});

test.each([
  ["manager-update-launch", "finishing", "启动管理器安装程序"],
  ["connection-import", "committing", "导入接口配置"],
  ["connection-delete", "committing", "删除接口配置"],
  ["connection-draft-retirement", "committing", "核对门户草稿"],
])("progress names %s while application exit is blocked", async (operationKind, phase, expected) => {
  vi.useFakeTimers();
  try {
    ipc.listenOperationProgress.mockResolvedValue(vi.fn());
    ipc.getOperationSnapshot.mockResolvedValue({ busy: true, phase, activeCount: 1, operationKind });
    await act(async () => root.render(<OperationProgressBar />));
    await act(async () => { vi.advanceTimersByTime(500); });
    expect(container.textContent).toContain(expected);
    expect(container.querySelector("button")).toBeNull();
  } finally { vi.useRealTimers(); }
});
