import { useCallback, useEffect, useRef, useState } from "react";
import { useOptionalBusyStore } from "../../shared/BusyButton";
import {
  extractRunningProcessNames,
  formatFailureBanner,
  isBackgroundOnlyProcessError,
  isSignatureFailedError,
  isUnverifiedVersionChangeError,
  resolveFailure,
} from "../../shared/errorCopy";
import {
  AsarSummary,
  PackSummary,
  acceptUnverifiedVersion,
  applyAntigravityInProcessPortal,
  applyClaudeCodeStatusline,
  applyClaudeInProcessPortal,
  clearOverrideI18nPacks,
  closeAppProcesses,
  type ClaudeInstallTrack,
  type ClaudeProtocolApplyResult,
  type PackLocale,
  configureClaudeProtocolHandler,
  syncClientProtocolHandler,
  createAsarBackup,
  getActivePackSummaries,
  inspectAsarSummary,
  invokeCommand,
  type CodexAccountSidebarAction,
  type CodexAccountSidebarPreview,
  launchCodexPortable,
  launchDesktopApp,
  localizeAntigravity,
  localizeClaude,
  localizeCodex,
  prepareClaudePortableCopy,
  prepareCodexPortableCopy,
  recoverPendingTransaction,
  removeAntigravityInProcessPortal,
  removeClaudeCodeStatusline,
  removeClaudeInProcessPortal,
  resolveBlockedTransaction,
  restoreAntigravityLocalization,
  restoreClaudeLocalization,
  restoreCodexLocalization,
  syncRemoteI18nPacks,
} from "../../shared/ipc";
import { CLIENT_DISPLAY_NAMES, type ClientKey } from "./clientMetadata";
import type { RunningProcessPrompt } from "./RunningProcessDialog";
import type { UnverifiedVersionPrompt } from "./UnverifiedVersionDialog";

interface InternalRunningProcessPrompt extends RunningProcessPrompt {
  asarPath: string | null;
  busyKey: string;
  failurePrefix: string;
  retry: () => Promise<void>;
  onCancel?: () => Promise<void> | void;
}

interface InternalUnverifiedVersionPrompt extends UnverifiedVersionPrompt {
  asarPath: string;
  installRoot: string | null;
  busyKey: string;
  failurePrefix: string;
  retry: () => Promise<void>;
  onCancel?: () => Promise<void> | void;
}

interface LocalizationDependencies {
  compatibilityRevision?: number;
  onStatus: (message: string) => void;
  clearCloseFailure?: (client: ClientKey, message: string) => void;
  refreshAll: (manual?: boolean) => Promise<void>;
  applyClaudeSnapshot?: (result: ClaudeProtocolApplyResult) => boolean;
  refreshAuditLogs?: (isCurrent?: () => boolean) => Promise<void>;
}

export function useLocalization({
  compatibilityRevision,
  onStatus: setStatusMessage,
  clearCloseFailure,
  refreshAll,
  applyClaudeSnapshot,
  refreshAuditLogs,
}: LocalizationDependencies) {
  const busyStore = useOptionalBusyStore();
  const closeFailures = useRef<Partial<Record<ClientKey, string>>>({});
  function startRetry(client: ClientKey) {
    const message = closeFailures.current[client];
    if (message) {
      clearCloseFailure?.(client, message);
      delete closeFailures.current[client];
    }
  }
  const [asarPreview, setAsarPreview] = useState<AsarSummary | null>(null);
  const packRead = useRef(0);
  const [activePacks, setActivePacks] = useState<PackSummary[] | null>(null);
  const [packLocales, setPackLocales] = useState<Record<ClientKey, PackLocale>>({
    codex: "zh-CN", claude: "zh-CN", antigravity: "zh-CN",
  });
  function selectPackLocale(client: ClientKey, locale: PackLocale) {
    if (activePacks?.some((pack) => pack.app === client && pack.locale === locale)) {
      setPackLocales((previous) => ({ ...previous, [client]: locale }));
    }
  }
  const [processPromptQueue, setProcessPromptQueue] =
    useState<InternalRunningProcessPrompt[]>([]);
  const processPromptQueueRef = useRef<InternalRunningProcessPrompt[]>([]);
  const runningProcessPrompt = processPromptQueue[0] ?? null;
  const [unverifiedPromptQueue, setUnverifiedPromptQueue] =
    useState<InternalUnverifiedVersionPrompt[]>([]);
  const unverifiedPromptQueueRef = useRef<InternalUnverifiedVersionPrompt[]>([]);
  const unverifiedVersionPrompt = unverifiedPromptQueue[0] ?? null;

  function commitProcessPromptQueue(next: InternalRunningProcessPrompt[]) {
    processPromptQueueRef.current = next;
    setProcessPromptQueue(next);
  }

  function enqueueProcessPrompt(nextPrompt: InternalRunningProcessPrompt) {
    const existing = processPromptQueueRef.current;
    const existingIdx = existing.findIndex(
      (item) => item.client === nextPrompt.client && !item.closing,
    );
    const nextQueue =
      existingIdx >= 0
        ? existing.map((item, idx) => (idx === existingIdx ? nextPrompt : item))
        : [...existing, nextPrompt];
    commitProcessPromptQueue(nextQueue);
  }

  function commitUnverifiedPromptQueue(next: InternalUnverifiedVersionPrompt[]) {
    unverifiedPromptQueueRef.current = next;
    setUnverifiedPromptQueue(next);
  }

  function enqueueUnverifiedPrompt(nextPrompt: InternalUnverifiedVersionPrompt) {
    const existing = unverifiedPromptQueueRef.current;
    const existingIdx = existing.findIndex(
      (item) => item.client === nextPrompt.client && !item.accepting,
    );
    const nextQueue =
      existingIdx >= 0
        ? existing.map((item, idx) => (idx === existingIdx ? nextPrompt : item))
        : [...existing, nextPrompt];
    commitUnverifiedPromptQueue(nextQueue);
  }

  function maybePromptProcessClose(
    err: unknown,
    params: {
      client: ClientKey;
      asarPath?: string | null;
      installRoot: string | null;
      busyKey: string;
      failurePrefix: string;
      actionLabel?: string;
      retry: () => Promise<void>;
      onCancel?: () => Promise<void> | void;
    },
  ): boolean {
    if (resolveFailure(err).code !== "process_running") {
      return false;
    }
    enqueueProcessPrompt({
      client: params.client,
      clientName: CLIENT_DISPLAY_NAMES[params.client],
      asarPath: params.asarPath ?? null,
      installRoot: params.installRoot,
      processes: extractRunningProcessNames(err),
      backgroundOnly: isBackgroundOnlyProcessError(err),
      mode: "continue",
      actionLabel: params.actionLabel ?? "汉化",
      closing: false,
      busyKey: params.busyKey,
      failurePrefix: params.failurePrefix,
      retry: params.retry,
      onCancel: params.onCancel,
    });
    return true;
  }

  function maybePromptUnverifiedVersion(
    err: unknown,
    params: {
      client: ClientKey;
      asarPath: string | null;
      installRoot: string | null;
      busyKey: string;
      failurePrefix: string;
      actionLabel?: string;
      retry: () => Promise<void>;
      onCancel?: () => Promise<void> | void;
    },
  ): boolean {
    if (!params.asarPath || !isUnverifiedVersionChangeError(err)) {
      return false;
    }
    enqueueUnverifiedPrompt({
      client: params.client,
      clientName: CLIENT_DISPLAY_NAMES[params.client],
      asarPath: params.asarPath,
      installRoot: params.installRoot,
      actionLabel: params.actionLabel ?? "汉化",
      signatureFailed: isSignatureFailedError(err),
      accepting: false,
      busyKey: params.busyKey,
      failurePrefix: params.failurePrefix,
      retry: params.retry,
      onCancel: params.onCancel,
    });
    return true;
  }

  function maybePromptActionRecovery(
    err: unknown,
    params: {
      client: ClientKey;
      asarPath?: string | null;
      installRoot: string | null;
      busyKey: string;
      failurePrefix: string;
      actionLabel?: string;
      retry: () => Promise<void>;
      onCancel?: () => Promise<void> | void;
    },
  ): boolean {
    return (
      maybePromptProcessClose(err, params) ||
      maybePromptUnverifiedVersion(err, {
        ...params,
        asarPath: params.asarPath ?? null,
      })
    );
  }

  const dismissRunningProcessPrompt = useCallback(() => {
    const [current, ...rest] = processPromptQueueRef.current;
    if (!current || current.closing) return;
    commitProcessPromptQueue(rest);
    void current.onCancel?.();
  }, []);

  const dismissUnverifiedVersionPrompt = useCallback(() => {
    const [current, ...rest] = unverifiedPromptQueueRef.current;
    if (!current || current.accepting) return;
    commitUnverifiedPromptQueue(rest);
    void current.onCancel?.();
  }, []);

  const confirmCloseAndContinue = useCallback(async () => {
    const current = processPromptQueueRef.current[0];
    if (!current || current.closing) return;
    // Dismiss the confirmation dialog immediately so the user can keep working
    // on other clients/tabs while process shutdown and retry run in the background.
    commitProcessPromptQueue(
      processPromptQueueRef.current.filter((item) => item !== current),
    );
    const runCloseAndRetry = async () => {
      try {
        await closeAppProcesses(current.client, current.installRoot);
        if (refreshAuditLogs) {
          void refreshAuditLogs();
        }
      } catch (closeErr) {
        const message = formatFailureBanner(`关闭 ${current.clientName} 失败`, closeErr);
        closeFailures.current[current.client] = message;
        setStatusMessage(message);
        return;
      }

      try {
        await current.retry();
      } catch (retryErr) {
        if (
          current.asarPath &&
          isUnverifiedVersionChangeError(retryErr)
        ) {
          enqueueUnverifiedPrompt({
            client: current.client,
            clientName: current.clientName,
            asarPath: current.asarPath,
            installRoot: current.installRoot,
            actionLabel: current.actionLabel ?? "汉化",
            signatureFailed: isSignatureFailedError(retryErr),
            accepting: false,
            busyKey: current.busyKey,
            failurePrefix: current.failurePrefix,
            retry: current.retry,
            onCancel: current.onCancel,
          });
          return;
        }
        setStatusMessage(formatFailureBanner(current.failurePrefix, retryErr));
      }
    };
    if (busyStore) {
      await busyStore.run(current.busyKey, runCloseAndRetry);
    } else {
      await runCloseAndRetry();
    }
  }, [busyStore, refreshAuditLogs, setStatusMessage]);

  const confirmAcceptUnverifiedVersion = useCallback(async () => {
    const current = unverifiedPromptQueueRef.current[0];
    if (!current || current.accepting) return;
    // Dismiss immediately so baseline recording + retry run without blocking other workflows.
    commitUnverifiedPromptQueue(
      unverifiedPromptQueueRef.current.filter((item) => item !== current),
    );
    const runAcceptAndRetry = async () => {
      try {
        await acceptUnverifiedVersion(current.client, current.asarPath);
        if (refreshAuditLogs) {
          void refreshAuditLogs();
        }
      } catch (acceptErr) {
        if (resolveFailure(acceptErr).code === "process_running") {
          enqueueProcessPrompt({
            client: current.client,
            clientName: current.clientName,
            asarPath: current.asarPath,
            installRoot: current.installRoot,
            processes: extractRunningProcessNames(acceptErr),
            backgroundOnly: isBackgroundOnlyProcessError(acceptErr),
            mode: "continue",
            actionLabel: current.actionLabel,
            closing: false,
            busyKey: current.busyKey,
            failurePrefix: current.failurePrefix,
            retry: async () => {
              await acceptUnverifiedVersion(current.client, current.asarPath);
              await current.retry();
            },
            onCancel: current.onCancel,
          });
          return;
        }
        setStatusMessage(formatFailureBanner(`接纳 ${current.clientName} 新版本失败`, acceptErr));
        return;
      }

      try {
        await current.retry();
      } catch (retryErr) {
        if (resolveFailure(retryErr).code === "process_running") {
          enqueueProcessPrompt({
            client: current.client,
            clientName: current.clientName,
            asarPath: current.asarPath,
            installRoot: current.installRoot,
            processes: extractRunningProcessNames(retryErr),
            backgroundOnly: isBackgroundOnlyProcessError(retryErr),
            mode: "continue",
            actionLabel: current.actionLabel,
            closing: false,
            busyKey: current.busyKey,
            failurePrefix: current.failurePrefix,
            retry: current.retry,
            onCancel: current.onCancel,
          });
          return;
        }
        setStatusMessage(formatFailureBanner(current.failurePrefix, retryErr));
      }
    };
    if (busyStore) {
      await busyStore.run(current.busyKey, runAcceptAndRetry);
    } else {
      await runAcceptAndRetry();
    }
  }, [busyStore, refreshAuditLogs, setStatusMessage]);

  async function handleInspectAsar(asarPath: string | null) {
    if (!asarPath) return;
    try {
      const summary = await inspectAsarSummary(asarPath);
      setAsarPreview(summary);
      setStatusMessage(`已读取资源包信息（共 ${summary.fileCount} 个内嵌文件）。`);
    } catch (err) {
      setStatusMessage(formatFailureBanner("ASAR 检查失败", err));
    }
  }

  async function handleBackup(app: ClientKey, asarPath: string | null, installRoot?: string | null) {
    startRetry(app);
    if (!asarPath) return;
    const execute = async () => {
      await createAsarBackup(app, asarPath);
      setStatusMessage("原版备份已创建。");
      await refreshAll();
    };
    try {
      await execute();
    } catch (err) {
      if (
        maybePromptActionRecovery(err, {
          client: app,
          asarPath,
          installRoot: installRoot ?? null,
          busyKey: `${app}:Backup`,
          failurePrefix: "备份失败",
          actionLabel: "备份",
          retry: execute,
        })
      ) {
        return;
      }
      setStatusMessage(formatFailureBanner("备份失败", err));
    }
  }

  async function handleRestore(app: ClientKey, asarPath: string | null, installRoot?: string | null) {
    startRetry(app);
    if (!asarPath) return;
    const execute = async () => {
      if (app === "codex") {
        const res = await restoreCodexLocalization(asarPath);
        setStatusMessage(`Codex 已还原为原版界面（${res.localeDetail}）。`);
      } else if (app === "claude") {
        await restoreClaudeLocalization(asarPath);
        setStatusMessage("Claude 已还原为原版界面。");
      } else {
        await restoreAntigravityLocalization(asarPath, true);
        setStatusMessage("Antigravity 已还原为原版界面并清理旧缓存。");
      }
      await refreshAll();
    };
    try {
      await execute();
    } catch (err) {
      if (
        maybePromptProcessClose(err, {
          client: app,
          installRoot: installRoot ?? null,
          busyKey: `${app}:Restore`,
          failurePrefix: "还原失败",
          actionLabel: "还原",
          retry: execute,
        })
      ) {
        return;
      }
      setStatusMessage(formatFailureBanner("还原失败", err));
    }
  }

  async function handleLocalizeCodex(asarPath: string | null, installRoot?: string | null) {
    if (!asarPath) return;
    startRetry("codex");
    const execute = async () => {
      const res = await localizeCodex(asarPath, { locale: packLocales.codex });
      const sealedBundle = /\.app\/Contents\//i.test(asarPath);
      setStatusMessage(
        `Codex 汉化完成（替换 ${res.menuStats.replacedCount} 处菜单文案）。` +
          (sealedBundle ? "macOS 保留应用包内置插件清单原文。" : ""),
      );
      await refreshAll();
    };
    try {
      await execute();
    } catch (err) {
      if (
        maybePromptActionRecovery(err, {
          client: "codex",
          asarPath,
          installRoot: installRoot ?? null,
          busyKey: "codex:LocalizeCodex",
          failurePrefix: "Codex 汉化失败",
          retry: execute,
        })
      ) {
        return;
      }
      setStatusMessage(formatFailureBanner("Codex 汉化失败", err));
    }
  }

  async function handleOneClickLocalizeMsixCodex(sourceRoot: string | null) {
    startRetry("codex");
    if (!sourceRoot) return;
    const executeFull = async () => {
      setStatusMessage("正在准备 Codex 汉化环境，请稍候…");
      const report = await prepareCodexPortableCopy(sourceRoot);
      const executeLocalizeOnly = async () => {
        await localizeCodex(report.asarPath, { locale: packLocales.codex });
        setStatusMessage(`Codex 汉化完成（v${report.appVersion}）。`);
        await refreshAll(true);
      };
      try {
        await executeLocalizeOnly();
      } catch (locErr) {
        if (
          maybePromptActionRecovery(locErr, {
            client: "codex",
            asarPath: report.asarPath,
            installRoot: report.destRoot,
            busyKey: "codex:CodexPortableClone",
            failurePrefix: "环境已就绪，请重试一键汉化",
            retry: executeLocalizeOnly,
            onCancel: () => refreshAll(true),
          })
        ) {
          return;
        }
        setStatusMessage(formatFailureBanner("环境已就绪，请重试一键汉化", locErr));
        await refreshAll(true);
      }
    };
    try {
      await executeFull();
    } catch (err) {
      if (
        maybePromptProcessClose(err, {
          client: "codex",
          installRoot: sourceRoot,
          busyKey: "codex:CodexPortableClone",
          failurePrefix: "Codex 汉化失败",
          retry: executeFull,
        })
      ) {
        return;
      }
      setStatusMessage(formatFailureBanner("Codex 汉化失败", err));
    }
  }

  async function handleLocalizeClaude(asarPath: string | null, installRoot?: string | null) {
    if (!asarPath) return;
    startRetry("claude");
    const execute = async () => {
      const res = await localizeClaude(asarPath, { locale: packLocales.claude });
      setStatusMessage(`Claude 汉化完成（替换 ${res.totalStats.replacedCount} 处文案）。`);
      await refreshAll();
    };
    try {
      await execute();
    } catch (err) {
      if (
        maybePromptActionRecovery(err, {
          client: "claude",
          asarPath,
          installRoot: installRoot ?? null,
          busyKey: "claude:LocalizeClaude",
          failurePrefix: "Claude 汉化失败",
          retry: execute,
        })
      ) {
        return;
      }
      setStatusMessage(formatFailureBanner("Claude 汉化失败", err));
    }
  }

  async function handleOneClickLocalizeMsixClaude(sourceRoot: string | null) {
    startRetry("claude");
    if (!sourceRoot) return;
    const executeFull = async () => {
      setStatusMessage("正在准备 Claude 汉化环境，请稍候…");
      const report = await prepareClaudePortableCopy(sourceRoot);
      const targetAsar = report.secondaryAsarPath ?? report.primaryAsarPath;
      const executeLocalizeOnly = async () => {
        const res = await localizeClaude(targetAsar, { locale: packLocales.claude });
        setStatusMessage(`Claude 汉化完成（v${report.appVersion}，替换 ${res.totalStats.replacedCount} 处文案）。`);
        await refreshAll(true);
      };
      try {
        await executeLocalizeOnly();
      } catch (locErr) {
        if (
          maybePromptActionRecovery(locErr, {
            client: "claude",
            asarPath: targetAsar,
            installRoot: report.destRoot,
            busyKey: "claude:ClaudePortableClone",
            failurePrefix: "环境已就绪，请重试一键汉化",
            retry: executeLocalizeOnly,
            onCancel: () => refreshAll(true),
          })
        ) {
          return;
        }
        setStatusMessage(formatFailureBanner("环境已就绪，请重试一键汉化", locErr));
        await refreshAll(true);
      }
    };
    try {
      await executeFull();
    } catch (err) {
      if (
        maybePromptProcessClose(err, {
          client: "claude",
          installRoot: sourceRoot,
          busyKey: "claude:ClaudePortableClone",
          failurePrefix: "Claude 汉化失败",
          retry: executeFull,
        })
      ) {
        return;
      }
      setStatusMessage(formatFailureBanner("Claude 汉化失败", err));
    }
  }

  async function handleLocalizeAntigravity(asarPath: string | null, installRoot?: string | null) {
    if (!asarPath) return;
    startRetry("antigravity");
    const execute = async () => {
      const res = await localizeAntigravity(asarPath, {
        locale: packLocales.antigravity,
        brandTitleMode: "english",
        clearCaches: true,
      });
      setStatusMessage(`Antigravity 汉化完成（加载 ${res.entryCount} 条词库，清理 ${res.clearedCacheDirs.length} 处缓存）。`);
      await refreshAll();
    };
    try {
      await execute();
    } catch (err) {
      if (
        maybePromptActionRecovery(err, {
          client: "antigravity",
          asarPath,
          installRoot: installRoot ?? null,
          busyKey: "antigravity:LocalizeAntigravity",
          failurePrefix: "Antigravity 汉化失败",
          retry: execute,
        })
      ) {
        return;
      }
      setStatusMessage(formatFailureBanner("Antigravity 汉化失败", err));
    }
  }

  async function handleLaunchCodexPortable(installRoot: string | null) {
    if (!installRoot) return;
    try {
      await launchCodexPortable(installRoot);
      setStatusMessage("已启动 Codex。");
      if (refreshAuditLogs) {
        await refreshAuditLogs();
      }
    } catch (err) {
      setStatusMessage(formatFailureBanner("启动 Codex 失败", err));
    }
  }

  async function handleLaunchApp(client: ClientKey, installRoot: string | null) {
    if (!installRoot) return;
    const name = CLIENT_DISPLAY_NAMES[client];
    try {
      await launchDesktopApp(client, installRoot);
      setStatusMessage(`已打开 ${name}。`);
      if (refreshAuditLogs) {
        await refreshAuditLogs();
      }
    } catch (err) {
      setStatusMessage(formatFailureBanner(`打开 ${name} 失败`, err));
    }
  }

  async function handlePreviewCodexAccountSidebar(asarPath: string, action: CodexAccountSidebarAction) {
    try {
      return await invokeCommand("preview_codex_account_sidebar", { asarPath, action });
    } catch (err) {
      setStatusMessage(formatFailureBanner("账户侧栏预览失败", err));
      return null;
    }
  }

  async function handleApplyCodexAccountSidebar(asarPath: string, preview: CodexAccountSidebarPreview) {
    const { action, confirmation } = preview;
    try {
      await invokeCommand("apply_codex_account_sidebar", { asarPath, action, confirmation });
    } catch (err) {
      setStatusMessage(formatFailureBanner("账户侧栏操作失败", err));
      return;
    }
    setStatusMessage(action === "install" ? "已安装 Codex 原侧栏账户入口。" : "已移除账户入口并还原 Codex 原版文件。");
    await refreshAll(true);
  }

  async function handleInstallCodexAccountSidebar(
    asarPath: string | null,
    installRoot?: string | null,
    update = false,
  ): Promise<boolean> {
    if (!asarPath) return false;
    const action = update ? "更新" : "安装";
    const execute = async () => {
      const preview = await invokeCommand("preview_codex_account_sidebar", {
        asarPath,
        action: "install",
      });
      await invokeCommand("apply_codex_account_sidebar", {
        asarPath,
        action: "install",
        confirmation: preview.confirmation,
      });
      setStatusMessage(`已${action} Codex 配置插件。`);
      await refreshAll(true);
    };
    try {
      await execute();
      return true;
    } catch (err) {
      if (
        maybePromptProcessClose(err, {
          client: "codex",
          installRoot: installRoot ?? null,
          busyKey: "codex:AccountSidebar",
          failurePrefix: `${action} Codex 配置插件失败`,
          actionLabel: `${action}配置插件`,
          retry: execute,
        })
      ) {
        return false;
      }
      setStatusMessage(formatFailureBanner(`${action} Codex 配置插件失败`, err));
      return false;
    }
  }

  async function handleRemoveCodexAccountSidebar(
    asarPath: string | null,
    installRoot?: string | null,
  ): Promise<boolean> {
    if (!asarPath) return false;
    const execute = async () => {
      const preview = await invokeCommand("preview_codex_account_sidebar", {
        asarPath,
        action: "remove",
      });
      await invokeCommand("apply_codex_account_sidebar", {
        asarPath,
        action: "remove",
        confirmation: preview.confirmation,
      });
      setStatusMessage("已移除 Codex 配置插件。");
      await refreshAll(true);
    };
    try {
      await execute();
      return true;
    } catch (err) {
      if (
        maybePromptProcessClose(err, {
          client: "codex",
          installRoot: installRoot ?? null,
          busyKey: "codex:AccountSidebar",
          failurePrefix: "移除 Codex 配置插件失败",
          actionLabel: "移除配置插件",
          retry: execute,
        })
      ) {
        return false;
      }
      setStatusMessage(formatFailureBanner("移除 Codex 配置插件失败", err));
      return false;
    }
  }

  async function handleApplyClaudeCodeStatusline() {
    try {
      const res = await applyClaudeCodeStatusline();
      setStatusMessage(
        res.alreadyUpToDate ? "Claude Code 状态栏已是最新。" : "已启用 Claude Code 状态栏。",
      );
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("启用状态栏失败", err));
    }
  }

  async function handleRemoveClaudeCodeStatusline() {
    try {
      const res = await removeClaudeCodeStatusline();
      setStatusMessage(res.removed ? "已移除 Claude Code 状态栏。" : "未检测到托管的状态栏配置。");
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("移除状态栏失败", err));
    }
  }

  async function handleConfigureClaudeProtocol(
    targetTrack?: ClaudeInstallTrack | null,
    openSystemSettings = false,
  ) {
    try {
      const res = await configureClaudeProtocolHandler(targetTrack ?? null, openSystemSettings);
      setStatusMessage(res.guidance);
      if (!applyClaudeSnapshot?.(res)) await refreshAll(false);
    } catch (err) {
      setStatusMessage(formatFailureBanner("调整 Claude 版本或登录回调失败", err));
    }
  }

  async function handleSyncClientProtocol(
    app: "claude" | "codex" | "antigravity",
    targetTrack?: ClaudeInstallTrack | null,
    openSystemSettings = false,
  ) {
    if (app === "claude") {
      await handleConfigureClaudeProtocol(targetTrack, openSystemSettings);
      return;
    }
    try {
      const res = await syncClientProtocolHandler(app, targetTrack ?? null, openSystemSettings);
      setStatusMessage(res.guidance);
      await refreshAll(false);
    } catch (err) {
      setStatusMessage(formatFailureBanner("同步协议回调失败", err));
    }
  }

  async function handleApplyClaudeInProcessPortal(
    asarPath: string | null,
    installRoot?: string | null,
    update = false,
  ): Promise<boolean> {
    if (!asarPath) return false;
    const action = update ? "更新" : "安装";
    const execute = async () => {
      const res = await applyClaudeInProcessPortal(asarPath, true);
      setStatusMessage(
        res.alreadyUpToDate
          ? "Claude Desktop 配置插件已是最新。"
          : `已${action} Claude Desktop 配置插件（更新 ${res.touchedEntries.length} 项）。`,
      );
      await refreshAll(true);
    };
    try {
      await execute();
      return true;
    } catch (err) {
      if (
        maybePromptActionRecovery(err, {
          client: "claude",
          asarPath,
          installRoot: installRoot ?? null,
          busyKey: "claude:InProcessPortal",
          failurePrefix: `${action} Claude Desktop 配置插件失败`,
          actionLabel: `${action}配置插件`,
          retry: execute,
        })
      ) {
        return false;
      }
      setStatusMessage(formatFailureBanner(`${action} Claude Desktop 配置插件失败`, err));
      return false;
    }
  }

  async function handleRemoveClaudeInProcessPortal(
    asarPath: string | null,
    installRoot?: string | null,
  ): Promise<boolean> {
    if (!asarPath) return false;
    const execute = async () => {
      const res = await removeClaudeInProcessPortal(asarPath);
      setStatusMessage(
        res.alreadyClean
          ? "当前未安装配置插件。"
          : res.preservedLocalization
            ? "已移除 Claude Desktop 配置插件并保留汉化。"
            : "已移除 Claude Desktop 配置插件并还原原版文件。",
      );
      await refreshAll(true);
    };
    try {
      await execute();
      return true;
    } catch (err) {
      if (
        maybePromptProcessClose(err, {
          client: "claude",
          installRoot: installRoot ?? null,
          busyKey: "claude:InProcessPortal",
          failurePrefix: "移除 Claude Desktop 配置插件失败",
          actionLabel: "移除配置插件",
          retry: execute,
        })
      ) {
        return false;
      }
      setStatusMessage(formatFailureBanner("移除 Claude Desktop 配置插件失败", err));
      return false;
    }
  }

  async function handleApplyAntigravityInProcessPortal(
    asarPath: string | null,
    installRoot?: string | null,
    update = false,
  ): Promise<boolean> {
    if (!asarPath) return false;
    const action = update ? "更新" : "安装";
    const execute = async () => {
      const res = await applyAntigravityInProcessPortal(asarPath, true);
      setStatusMessage(
        res.alreadyUpToDate
          ? "Antigravity 配置插件已是最新。"
          : `已${action} Antigravity 配置插件（更新 ${res.touchedEntries.length} 项）。`,
      );
      await refreshAll(true);
    };
    try {
      await execute();
      return true;
    } catch (err) {
      if (
        maybePromptActionRecovery(err, {
          client: "antigravity",
          asarPath,
          installRoot: installRoot ?? null,
          busyKey: "antigravity:InProcessPortal",
          failurePrefix: `${action} Antigravity 配置插件失败`,
          actionLabel: `${action}配置插件`,
          retry: execute,
        })
      ) {
        return false;
      }
      setStatusMessage(formatFailureBanner(`${action} Antigravity 配置插件失败`, err));
      return false;
    }
  }

  async function handleRemoveAntigravityInProcessPortal(
    asarPath: string | null,
    installRoot?: string | null,
  ): Promise<boolean> {
    if (!asarPath) return false;
    const execute = async () => {
      const res = await removeAntigravityInProcessPortal(asarPath);
      setStatusMessage(
        res.alreadyClean
          ? "当前未安装配置插件。"
          : res.preservedLocalization
            ? "已移除 Antigravity 配置插件并保留汉化。"
            : "已移除 Antigravity 配置插件并还原原版文件。",
      );
      await refreshAll(true);
    };
    try {
      await execute();
      return true;
    } catch (err) {
      if (
        maybePromptProcessClose(err, {
          client: "antigravity",
          installRoot: installRoot ?? null,
          busyKey: "antigravity:InProcessPortal",
          failurePrefix: "移除 Antigravity 配置插件失败",
          actionLabel: "移除配置插件",
          retry: execute,
        })
      ) {
        return false;
      }
      setStatusMessage(formatFailureBanner("移除 Antigravity 配置插件失败", err));
      return false;
    }
  }

  async function handleRecoverPending(app: string, installRoot: string, txId: string) {
    try {
      const outcome = await recoverPendingTransaction(app, installRoot, txId);
      setStatusMessage(`恢复完成（${outcome.txId} -> ${outcome.finalState}）：${outcome.detail}`);
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("恢复失败", err));
    }
  }

  async function handleResolveBlocked(installRoot: string, txId: string) {
    try {
      await resolveBlockedTransaction(installRoot, txId, "用户已在界面核查现场并确认人工处理");
      setStatusMessage(`已将事务 ${txId} 标记为人工处理完成。`);
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("标记人工处理失败", err));
    }
  }

  // Keep an already opened pack view current without querying unused packs
  // or producing toasts when a background refresh fails.
  useEffect(() => {
    if (compatibilityRevision !== undefined && packRead.current > 0) void handleRefreshActivePacks(true);
  }, [compatibilityRevision]);

  async function handleRefreshActivePacks(silent = false) {
    const id = ++packRead.current;
    try {
      const packs = await getActivePackSummaries();
      if (id === packRead.current) setActivePacks(packs);
    } catch (err) {
      if (!silent && id === packRead.current) setStatusMessage(formatFailureBanner("读取词库版本失败", err));
    }
  }

  async function handleSyncRemotePacks(
    manifestUrl: string,
    expectedManifestSha256?: string | null,
    mirrorPrefix?: string | null,
  ) {
    try {
      const trimmedSha = expectedManifestSha256?.trim() || null;
      const trimmedMirror = mirrorPrefix?.trim() || null;
      const res = trimmedMirror
        ? await syncRemoteI18nPacks(manifestUrl, trimmedSha, trimmedMirror)
        : await syncRemoteI18nPacks(manifestUrl, trimmedSha);
      const appCount = new Set(res.updatedPacks.map(pack => pack.app)).size;
      setStatusMessage(`已同步 ${appCount} 个应用的中文词库。`);
      // A downloaded pack can be older than the built-in one. Only report the effective set.
      setActivePacks(null);
      await handleRefreshActivePacks();
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("远程词库同步失败", err));
    }
  }

  async function handleClearOverridePacks() {
    try {
      const res = await clearOverrideI18nPacks();
      packRead.current++;
      setActivePacks(res.activePacks);
      setStatusMessage(
        res.removedFiles > 0
          ? `已移除 ${res.removedFiles} 份手动覆盖文件，优先使用有效的签名渠道词库，否则使用内置词库。`
          : "当前没有手动覆盖的词库。",
      );
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("清除手动词库覆盖失败", err));
    }
  }

  const publicPrompt: RunningProcessPrompt | null = runningProcessPrompt
    ? {
        client: runningProcessPrompt.client,
        clientName: runningProcessPrompt.clientName,
        installRoot: runningProcessPrompt.installRoot,
        processes: runningProcessPrompt.processes,
        backgroundOnly: runningProcessPrompt.backgroundOnly,
        mode: runningProcessPrompt.mode,
        actionLabel: runningProcessPrompt.actionLabel,
        closing: runningProcessPrompt.closing,
      }
    : null;

  const publicUnverifiedPrompt: UnverifiedVersionPrompt | null = unverifiedVersionPrompt
    ? {
        client: unverifiedVersionPrompt.client,
        clientName: unverifiedVersionPrompt.clientName,
        actionLabel: unverifiedVersionPrompt.actionLabel,
        signatureFailed: unverifiedVersionPrompt.signatureFailed,
        accepting: unverifiedVersionPrompt.accepting,
        detectedVersion: unverifiedVersionPrompt.detectedVersion,
      }
    : null;

  return {
    asarPreview,
    activePacks,
    packLocales,
    selectPackLocale,
    runningProcessPrompt: publicPrompt,
    confirmCloseAndContinue,
    dismissRunningProcessPrompt,
    unverifiedVersionPrompt: publicUnverifiedPrompt,
    confirmAcceptUnverifiedVersion,
    dismissUnverifiedVersionPrompt,
    handleInspectAsar,
    handleBackup,
    handleRestore,
    handleLocalizeCodex,
    handleOneClickLocalizeMsixCodex,
    handleLocalizeClaude,
    handleOneClickLocalizeMsixClaude,
    handleLocalizeAntigravity,
    handleLaunchCodexPortable,
    handleLaunchApp,
    handlePreviewCodexAccountSidebar,
    handleApplyCodexAccountSidebar,
    handleInstallCodexAccountSidebar,
    handleRemoveCodexAccountSidebar,
    handleApplyClaudeCodeStatusline,
    handleRemoveClaudeCodeStatusline,
    handleConfigureClaudeProtocol,
    handleSyncClientProtocol,
    handleApplyClaudeInProcessPortal,
    handleRemoveClaudeInProcessPortal,
    handleApplyAntigravityInProcessPortal,
    handleRemoveAntigravityInProcessPortal,
    handleRefreshActivePacks,
    handleSyncRemotePacks,
    handleClearOverridePacks,
    handleRecoverPending,
    handleResolveBlocked,
  };
}

export type LocalizationController = ReturnType<typeof useLocalization>;
