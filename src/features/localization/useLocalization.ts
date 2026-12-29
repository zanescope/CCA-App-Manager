import { useState } from "react";
import type { StatusNoticeOptions } from "../../app/useWorkbench";
import { formatFailureBanner } from "../../shared/errorCopy";
import {
  AsarSummary,
  type AllAppsScanReport,
  applyAntigravityInProcessPortal,
  applyClaudeCodeStatusline,
  applyClaudeInProcessPortal,
  type ClaudeInstallTrack,
  type ClaudeLocalizeResult,
  type ClientInstallTrack,
  type ClaudeProtocolApplyResult,
  configureClaudeProtocolHandler,
  confirmMacosInstallation,
  createAsarBackup,
  inspectAsarSummary,
  invokeCommand,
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
  resolveCodexLocaleConflict,
  restoreAntigravityLocalization,
  restoreClaudeLocalization,
  restoreCodexLocalization,
  syncClientProtocolHandler,
} from "../../shared/ipc";
import { CLIENT_DISPLAY_NAMES, codexLanguageWarning, type ClientKey } from "./clientMetadata";
import { useI18nPacks } from "./useI18nPacks";
import { useLocalizationRecovery } from "./useLocalizationRecovery";

interface LocalizationDependencies {
  scan?: AllAppsScanReport | null;
  compatibilityRevision?: number;
  onStatus: (message: string, options?: StatusNoticeOptions) => void;
  clearCloseFailure?: (client: ClientKey, message: string) => void;
  refreshAll: (manual?: boolean) => Promise<void>;
  applyClaudeSnapshot?: (result: ClaudeProtocolApplyResult) => boolean;
  refreshAuditLogs?: (isCurrent?: () => boolean) => Promise<void>;
}

export function useLocalization({
  scan,
  compatibilityRevision,
  onStatus: setStatusMessage,
  clearCloseFailure,
  refreshAll,
  applyClaudeSnapshot,
  refreshAuditLogs,
}: LocalizationDependencies) {
  const [asarPreview, setAsarPreview] = useState<AsarSummary | null>(null);
  const recovery = useLocalizationRecovery({
    scan,
    setStatusMessage,
    clearCloseFailure,
    refreshAuditLogs,
  });
  const packs = useI18nPacks({
    compatibilityRevision,
    setStatusMessage,
    refreshAll,
  });
  const { packLocales } = packs;
  const { runRecoverableAction } = recovery;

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
    if (!asarPath) {
      recovery.startRetry(app);
      return;
    }
    await runRecoverableAction(
      {
        client: app,
        asarPath,
        installRoot: installRoot ?? null,
        busyKey: `${app}:Backup`,
        failurePrefix: "备份失败",
        actionLabel: "备份",
        allowProcessReview: true,
      },
      async processReview => {
        await createAsarBackup(app, asarPath, ...(processReview ? [processReview] : []));
        setStatusMessage("原版备份已创建。");
        await refreshAll();
      },
    );
  }

  async function handleRestore(app: ClientKey, asarPath: string | null, installRoot?: string | null) {
    if (!asarPath) {
      recovery.startRetry(app);
      return;
    }
    await runRecoverableAction(
      {
        client: app,
        asarPath,
        installRoot: installRoot ?? null,
        busyKey: `${app}:Restore`,
        failurePrefix: "还原失败",
        actionLabel: "还原",
        allowUnverifiedPrompt: false,
        allowProcessReview: app === "antigravity",
      },
      async processReview => {
        if (app === "codex") {
          const res = await restoreCodexLocalization(asarPath);
          setStatusMessage(`Codex 已还原为原版界面（${res.localeDetail}）。`);
        } else if (app === "claude") {
          await restoreClaudeLocalization(asarPath);
          setStatusMessage("Claude 已还原为原版界面。");
        } else {
          await restoreAntigravityLocalization(asarPath, true, ...(processReview ? [processReview] : []));
          setStatusMessage("Antigravity 已还原为原版界面并清理旧缓存。");
        }
        await refreshAll();
      },
    );
  }

  async function handleDisableLanguage(app: ClientKey, asarPath: string | null, installRoot: string | null) {
    if (!asarPath) return;
    await runRecoverableAction({
      client: app, installRoot, asarPath, busyKey: `${app}:Restore`,
      failurePrefix: "关闭汉化失败", actionLabel: "关闭汉化", allowUnverifiedPrompt: false,
      allowProcessReview: true,
    }, async processReview => {
      await invokeCommand("disable_client_language", { app, asarPath, ...(processReview && { processReview }) });
      setStatusMessage(`${CLIENT_DISPLAY_NAMES[app]} 已关闭汉化，配置插件已保留。`);
      await refreshAll();
    });
  }

  async function chooseReplacementPack(directory: string | null) {
    if (directory !== null && !directory.trim()) return;
    const prompt = recovery.takeMissingPackPrompt();
    if (!prompt) return;
    const { client, asarPath } = prompt;
    const options = {
      locale: prompt.preferredLocale ?? packLocales[client],
      ...(directory ? { overridePackDir: directory.trim() } : {}),
    };
    await runRecoverableAction({
      ...prompt, busyKey: `${client}:Localize${CLIENT_DISPLAY_NAMES[client]}`,
      actionLabel: "重新汉化", failurePrefix: "应用词库失败",
      allowProcessReview: client === "antigravity",
    }, async processReview => {
      const success = `${CLIENT_DISPLAY_NAMES[client]} 已应用所选词库，请再次执行原操作。`;
      if (client === "claude") {
        reportClaudeLanguage(await localizeClaude(asarPath, options), undefined, success);
      } else {
        if (client === "codex") await localizeCodex(asarPath, options);
        else await localizeAntigravity(asarPath, { ...options, brandTitleMode: "english", clearCaches: true,
          ...(processReview && { processReview }) });
        setStatusMessage(success);
      }
      await refreshAll(true);
    });
  }

  async function applyCodexLanguage(asarPath: string, portableVersion?: string) {
    const locale = packLocales.codex;
    const res = await localizeCodex(asarPath, { locale });
    const manifestNotice = /\.app\/Contents\//i.test(asarPath) ? "macOS 保留应用包内置插件清单原文。" : "";
    const warning = codexLanguageWarning(res);
    if (warning) {
      const guidance = `请在 Codex 设置中选择 ${locale}，然后完全退出并重新打开。`;
      const messages = {
        modified: `Codex 的语言设置已被手动修改，已保留当前选择。${guidance}`,
        disabled: `Codex 未写入语言设置。${guidance}`,
        unverified: `Codex 已设置 ${locale}，未检测到可调整的语言开关。请从管理器打开 Codex 核对界面语言。`,
      };
      setStatusMessage(messages[warning] + manifestNotice, { level: "warning", persist: true });
      return;
    }
    const count = res.menuStats.replacedCount;
    const message = count === 0
      ? `Codex 已设置 ${locale}，无需重复替换菜单文案。请重新打开 Codex 核对界面语言。`
      : portableVersion
        ? `Codex 汉化完成（v${portableVersion}）。`
        : `Codex 汉化完成（替换 ${count} 处菜单文案）。`;
    setStatusMessage(message + manifestNotice);
  }

  async function handleLocalizeCodex(asarPath: string | null, installRoot?: string | null) {
    if (!asarPath) return;
    await runRecoverableAction(
      {
        client: "codex",
        asarPath,
        installRoot: installRoot ?? null,
        busyKey: "codex:LocalizeCodex",
        failurePrefix: "Codex 汉化失败",
      },
      async () => {
        await applyCodexLanguage(asarPath);
        await refreshAll();
      },
    );
  }

  async function handleOneClickLocalizeMsixCodex(sourceRoot: string | null) {
    if (!sourceRoot) {
      recovery.startRetry("codex");
      return;
    }
    await runRecoverableAction(
      {
        client: "codex",
        installRoot: sourceRoot,
        busyKey: "codex:CodexPortableClone",
        failurePrefix: "Codex 汉化失败",
        allowUnverifiedPrompt: false,
      },
      async () => {
        setStatusMessage("正在准备 Codex 汉化环境，请稍候…");
        const report = await prepareCodexPortableCopy(sourceRoot);
        const executeLocalizeOnly = async () => {
          await applyCodexLanguage(report.asarPath, report.appVersion);
          await refreshAll(true);
        };
        await runRecoverableAction(
          {
            client: "codex",
            asarPath: report.asarPath,
            installRoot: report.destRoot,
            busyKey: "codex:CodexPortableClone",
            failurePrefix: "环境已就绪，请重试一键汉化",
            onAbort: () => refreshAll(true),
          },
          executeLocalizeOnly,
        );
      },
    );
  }

  function reportClaudeLanguage(result: ClaudeLocalizeResult, portableVersion?: string, packApplied?: string) {
    const version = portableVersion ? `v${portableVersion}，` : "";
    const skipped = result.skippedMessageCount ?? 0;
    if (!result.ionCatalogUnavailable && !skipped) {
      setStatusMessage(packApplied ?? `Claude 汉化完成（${version}替换 ${result.totalStats.replacedCount} 处文案）。`);
      return;
    }
    const outcome = result.ionCatalogUnavailable ? "仅完成部分汉化" : "已应用汉化";
    const reason = result.ionCatalogUnavailable ? "未能加载前端主词库，部分界面可能仍显示英文。" : "";
    const mismatches = skipped ? `${skipped} 条消息参数不匹配，已保留原文。` : "";
    setStatusMessage(
      `Claude ${outcome}（${version}替换 ${result.totalStats.replacedCount} 处文案）。${reason}${mismatches}${packApplied ? "请再次执行原操作。" : ""}`,
      { level: "warning", persist: true },
    );
  }

  async function handleLocalizeClaude(asarPath: string | null, installRoot?: string | null) {
    if (!asarPath) return;
    await runRecoverableAction(
      {
        client: "claude",
        asarPath,
        installRoot: installRoot ?? null,
        busyKey: "claude:LocalizeClaude",
        failurePrefix: "Claude 汉化失败",
      },
      async () => {
        const res = await localizeClaude(asarPath, { locale: packLocales.claude });
        reportClaudeLanguage(res);
        await refreshAll();
      },
    );
  }

  async function handleOneClickLocalizeMsixClaude(sourceRoot: string | null) {
    if (!sourceRoot) {
      recovery.startRetry("claude");
      return;
    }
    await runRecoverableAction(
      {
        client: "claude",
        installRoot: sourceRoot,
        busyKey: "claude:ClaudePortableClone",
        failurePrefix: "Claude 汉化失败",
        allowUnverifiedPrompt: false,
      },
      async () => {
        setStatusMessage("正在准备 Claude 汉化环境，请稍候…");
        const report = await prepareClaudePortableCopy(sourceRoot);
        const targetAsar = report.secondaryAsarPath ?? report.primaryAsarPath;
        const executeLocalizeOnly = async () => {
          const res = await localizeClaude(targetAsar, { locale: packLocales.claude });
          const legacyRelease = /^\d+\.\d+\.\d+$/.test(report.appVersion) ? report.appVersion : undefined;
          reportClaudeLanguage(res, report.applicationVersion ?? legacyRelease);
          await refreshAll(true);
        };
        await runRecoverableAction(
          {
            client: "claude",
            asarPath: targetAsar,
            installRoot: report.destRoot,
            busyKey: "claude:ClaudePortableClone",
            failurePrefix: "环境已就绪，请重试一键汉化",
            onAbort: () => refreshAll(true),
          },
          executeLocalizeOnly,
        );
      },
    );
  }

  async function handleLocalizeAntigravity(asarPath: string | null, installRoot?: string | null) {
    if (!asarPath) return;
    await runRecoverableAction(
      {
        client: "antigravity",
        asarPath,
        installRoot: installRoot ?? null,
        busyKey: "antigravity:LocalizeAntigravity",
        failurePrefix: "Antigravity 汉化失败",
        allowProcessReview: true,
      },
      async processReview => {
        const res = await localizeAntigravity(asarPath, {
          locale: packLocales.antigravity,
          brandTitleMode: "english",
          clearCaches: true,
          ...(processReview && { processReview }),
        });
        setStatusMessage(`Antigravity 汉化完成（加载 ${res.entryCount} 条词库，清理 ${res.clearedCacheDirs.length} 处缓存）。`);
        await refreshAll();
      },
    );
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
      const report = await launchDesktopApp(client, installRoot);
      setStatusMessage(report?.launchedPath?.startsWith("shell:AppsFolder")
        ? `已请求 Windows 打开 ${name}。` : `已打开 ${name}。`);
      if (refreshAuditLogs) {
        await refreshAuditLogs();
      }
    } catch (err) {
      setStatusMessage(formatFailureBanner(`打开 ${name} 失败`, err));
    }
  }

  async function handleInstallCodexAccountSidebar(
    asarPath: string | null,
    installRoot?: string | null,
    update = false,
  ): Promise<boolean> {
    if (!asarPath) return false;
    const action = update ? "更新" : "安装";
    return runRecoverableAction(
      {
        client: "codex",
        asarPath,
        installRoot: installRoot ?? null,
        busyKey: "codex:AccountSidebar",
        failurePrefix: `${action} Codex 配置插件失败`,
        actionLabel: `${action}配置插件`,
      },
      async () => {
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
      },
    );
  }

  async function handleRemoveCodexAccountSidebar(
    asarPath: string | null,
    installRoot?: string | null,
  ): Promise<boolean> {
    if (!asarPath) return false;
    return runRecoverableAction(
      {
        client: "codex",
        asarPath,
        installRoot: installRoot ?? null,
        busyKey: "codex:AccountSidebar",
        failurePrefix: "移除 Codex 配置插件失败",
        actionLabel: "移除配置插件",
        allowUnverifiedPrompt: false,
      },
      async () => {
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
      },
    );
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

  async function handleConfirmMacosInstallation(app: ClientKey, track: string) {
    try {
      const version = await confirmMacosInstallation(app, track);
      setStatusMessage("已确认安装 " + CLIENT_DISPLAY_NAMES[app] + " v" + version + "。");
    } catch (err) {
      setStatusMessage(formatFailureBanner("核对安装失败", err));
    }
    await refreshAll(false);
  }

  async function handleSyncClientProtocol(
    app: "claude" | "codex" | "antigravity",
    targetTrack?: ClientInstallTrack | null,
    openSystemSettings = false,
  ) {
    if (app === "claude" && !targetTrack?.startsWith("macos-")) {
      if (targetTrack && !["official", "store", "msix", "portable"].includes(targetTrack)) return;
      await handleConfigureClaudeProtocol(targetTrack as ClaudeInstallTrack | null, openSystemSettings);
      return;
    }
    try {
      const res = await syncClientProtocolHandler(app, targetTrack ?? null, openSystemSettings);
      setStatusMessage(res.guidance);
      await refreshAll(false);
    } catch (err) {
      setStatusMessage(formatFailureBanner(targetTrack ? "切换安装版本失败" : "同步协议回调失败", err));
      if (targetTrack) await refreshAll(false);
    }
  }

  async function handleApplyClaudeInProcessPortal(
    asarPath: string | null,
    installRoot?: string | null,
    update = false,
  ): Promise<boolean> {
    if (!asarPath) return false;
    const action = update ? "更新" : "安装";
    return runRecoverableAction(
      {
        client: "claude",
        asarPath,
        installRoot: installRoot ?? null,
        busyKey: "claude:InProcessPortal",
        failurePrefix: `${action} Claude Desktop 配置插件失败`,
        actionLabel: `${action}配置插件`,
      },
      async () => {
        const res = await applyClaudeInProcessPortal(asarPath);
        setStatusMessage(
          res.alreadyUpToDate
            ? "Claude Desktop 配置插件已是最新。"
            : `已${action} Claude Desktop 配置插件（更新 ${res.touchedEntries.length} 项）。`,
        );
        await refreshAll(true);
      },
    );
  }

  async function handleRemoveClaudeInProcessPortal(
    asarPath: string | null,
    installRoot?: string | null,
  ): Promise<boolean> {
    if (!asarPath) return false;
    return runRecoverableAction(
      {
        client: "claude",
        asarPath,
        installRoot: installRoot ?? null,
        busyKey: "claude:InProcessPortal",
        failurePrefix: "移除 Claude Desktop 配置插件失败",
        actionLabel: "移除配置插件",
        allowUnverifiedPrompt: false,
      },
      async () => {
        const res = await removeClaudeInProcessPortal(asarPath);
        setStatusMessage(
          res.alreadyClean
            ? "当前未安装配置插件。"
            : res.preservedLocalization
              ? "已移除 Claude Desktop 配置插件并保留汉化。"
              : "已移除 Claude Desktop 配置插件并还原原版文件。",
        );
        await refreshAll(true);
      },
    );
  }

  async function handleApplyAntigravityInProcessPortal(
    asarPath: string | null,
    installRoot?: string | null,
    update = false,
  ): Promise<boolean> {
    if (!asarPath) return false;
    const action = update ? "更新" : "安装";
    return runRecoverableAction(
      {
        client: "antigravity",
        asarPath,
        installRoot: installRoot ?? null,
        busyKey: "antigravity:InProcessPortal",
        failurePrefix: `${action} Antigravity 配置插件失败`,
        actionLabel: `${action}配置插件`,
      },
      async () => {
        const res = await applyAntigravityInProcessPortal(asarPath);
        setStatusMessage(
          res.alreadyUpToDate
            ? "Antigravity 配置插件已是最新。"
            : `已${action} Antigravity 配置插件（更新 ${res.touchedEntries.length} 项）。`,
        );
        await refreshAll(true);
      },
    );
  }

  async function handleRemoveAntigravityInProcessPortal(
    asarPath: string | null,
    installRoot?: string | null,
  ): Promise<boolean> {
    if (!asarPath) return false;
    return runRecoverableAction(
      {
        client: "antigravity",
        asarPath,
        installRoot: installRoot ?? null,
        busyKey: "antigravity:InProcessPortal",
        failurePrefix: "移除 Antigravity 配置插件失败",
        actionLabel: "移除配置插件",
        allowUnverifiedPrompt: false,
      },
      async () => {
        const res = await removeAntigravityInProcessPortal(asarPath);
        setStatusMessage(
          res.alreadyClean
            ? "当前未安装配置插件。"
            : res.preservedLocalization
              ? "已移除 Antigravity 配置插件并保留汉化。"
              : "已移除 Antigravity 配置插件并还原原版文件。",
        );
        await refreshAll(true);
      },
    );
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

  async function handleLocaleConflict(installRoot: string) {
    try {
      await resolveCodexLocaleConflict(installRoot, "用户已核对并确认保留当前语言设置");
    } catch (err) {
      setStatusMessage(formatFailureBanner("语言冲突处理失败", err));
      return;
    }
    setStatusMessage("已保留当前语言设置并清除旧还原记录。");
    await refreshAll(true);
  }

  return {
    handleLocaleConflict,
    asarPreview,
    activePacks: packs.activePacks,
    packLocales: packs.packLocales,
    selectPackLocale: packs.selectPackLocale,
    runningProcessPrompt: recovery.runningProcessPrompt,
    confirmCloseAndContinue: recovery.confirmCloseAndContinue,
    dismissRunningProcessPrompt: recovery.dismissRunningProcessPrompt,
    unverifiedVersionPrompt: recovery.unverifiedVersionPrompt,
    confirmAcceptUnverifiedVersion: recovery.confirmAcceptUnverifiedVersion,
    dismissUnverifiedVersionPrompt: recovery.dismissUnverifiedVersionPrompt,
    handleInspectAsar,
    handleBackup,
    handleDisableLanguage,
    missingPackPrompt: recovery.missingPackPrompt,
    requestReplacementPack: recovery.requestReplacementPack,
    dismissMissingPackPrompt: recovery.dismissMissingPackPrompt,
    chooseReplacementPack,
    handleRestore,
    handleLocalizeCodex,
    handleOneClickLocalizeMsixCodex,
    handleLocalizeClaude,
    handleOneClickLocalizeMsixClaude,
    handleLocalizeAntigravity,
    handleLaunchCodexPortable,
    handleLaunchApp,
    handleInstallCodexAccountSidebar,
    handleRemoveCodexAccountSidebar,
    handleApplyClaudeCodeStatusline,
    handleRemoveClaudeCodeStatusline,
    handleConfigureClaudeProtocol,
    handleSyncClientProtocol,
    handleConfirmMacosInstallation,
    handleApplyClaudeInProcessPortal,
    handleRemoveClaudeInProcessPortal,
    handleApplyAntigravityInProcessPortal,
    handleRemoveAntigravityInProcessPortal,
    handleRefreshActivePacks: packs.handleRefreshActivePacks,
    handleSyncRemotePacks: packs.handleSyncRemotePacks,
    handleClearOverridePacks: packs.handleClearOverridePacks,
    handleRecoverPending,
    handleResolveBlocked,
  };
}

export type LocalizationController = ReturnType<typeof useLocalization>;
