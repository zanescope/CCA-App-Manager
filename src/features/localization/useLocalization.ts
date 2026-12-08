import { useState } from "react";
import { formatFailureBanner } from "../../shared/errorCopy";
import {
  AsarSummary,
  PackSummary,
  applyAntigravityInProcessPortal,
  applyClaudeCodeStatusline,
  applyClaudeInProcessPortal,
  clearOverrideI18nPacks,
  createAsarBackup,
  getActivePackSummaries,
  inspectAsarSummary,
  invokeCommand,
  type CodexAccountSidebarAction,
  type CodexAccountSidebarPreview,
  launchCodexPortable,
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
  restoreAsarBackup,
  syncRemoteI18nPacks,
} from "../../shared/ipc";

interface LocalizationDependencies {
  onStatus: (message: string) => void;
  refreshAll: (manual?: boolean) => Promise<void>;
  refreshAuditLogs?: (isCurrent?: () => boolean) => Promise<void>;
}

export function useLocalization({
  onStatus: setStatusMessage,
  refreshAll,
  refreshAuditLogs,
}: LocalizationDependencies) {
  const [asarPreview, setAsarPreview] = useState<AsarSummary | null>(null);
  const [activePacks, setActivePacks] = useState<PackSummary[] | null>(null);

  async function handleInspectAsar(asarPath: string | null) {
    if (!asarPath) return;
    try {
      const summary = await inspectAsarSummary(asarPath);
      setAsarPreview(summary);
      setStatusMessage(`ASAR 检查通过：包含 ${summary.fileCount} 个内嵌文件、${summary.unpackedCount} 个外置解包文件。`);
    } catch (err) {
      setStatusMessage(formatFailureBanner("ASAR 检查失败", err));
    }
  }

  async function handleBackup(app: string, asarPath: string | null) {
    if (!asarPath) return;
    try {
      const rec = await createAsarBackup(app, asarPath);
      setStatusMessage(`已确认版本绑定备份，SHA-256: ${rec.beforeSha256?.slice(0, 16)}…`);
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("备份失败", err));
    }
  }

  async function handleRestore(app: string, asarPath: string | null) {
    if (!asarPath) return;
    try {
      const rec = await restoreAsarBackup(app, asarPath);
      setStatusMessage(`已从匹配的版本绑定备份还原：${rec.note}`);
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("还原失败", err));
    }
  }

  async function handleLocalizeCodex(asarPath: string | null) {
    if (!asarPath) return;
    try {
      const res = await localizeCodex(asarPath);
      setStatusMessage(
        `Codex 汉化完成：i18n 开关状态 ${res.i18nGate.status}，菜单文案替换 ${res.menuStats.replacedCount} 处；${res.localeDetail}`,
      );
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("Codex 汉化失败", err));
    }
  }

  async function handleOneClickLocalizeMsixCodex(sourceRoot: string | null) {
    if (!sourceRoot) return;
    try {
      setStatusMessage("正在从微软商店版创建 Codex 便携副本，请稍候…");
      const report = await prepareCodexPortableCopy(sourceRoot);
      setStatusMessage(`Codex 便携副本已就绪（v${report.appVersion}），正在自动执行汉化…`);
      try {
        const res = await localizeCodex(report.asarPath);
        setStatusMessage(
          `已自动创建 Codex 便携副本（v${report.appVersion}）并完成汉化：i18n 开关状态 ${res.i18nGate.status}，菜单文案替换 ${res.menuStats.replacedCount} 处；${res.localeDetail}`,
        );
      } catch (locErr) {
        setStatusMessage(
          formatFailureBanner(
            `已创建 Codex 便携副本（v${report.appVersion}），但自动汉化未完成，可点击「一键汉化」重试`,
            locErr,
          ),
        );
      }
      await refreshAll(true);
    } catch (err) {
      setStatusMessage(formatFailureBanner("一键创建 Codex 便携副本并汉化失败", err));
    }
  }

  async function handleLocalizeClaude(asarPath: string | null) {
    if (!asarPath) return;
    try {
      const res = await localizeClaude(asarPath);
      setStatusMessage(
        `Claude Desktop 汉化完成：共替换 ${res.totalStats.replacedCount} 处文案，跳过结构陷阱 ${res.totalStats.skippedTrapCount} 处（主包 ${res.patchedPrimaryEntries.length} 文件 / 前端包 ${res.patchedSecondaryEntries.length} 文件）。`,
      );
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("Claude 汉化失败", err));
    }
  }

  async function handleOneClickLocalizeMsixClaude(sourceRoot: string | null) {
    if (!sourceRoot) return;
    try {
      setStatusMessage("正在从微软商店版创建 Claude Desktop 便携副本，请稍候…");
      const report = await prepareClaudePortableCopy(sourceRoot);
      setStatusMessage(`Claude 便携副本已就绪（v${report.appVersion}），正在自动执行汉化…`);
      const targetAsar = report.secondaryAsarPath ?? report.primaryAsarPath;
      try {
        const res = await localizeClaude(targetAsar);
        setStatusMessage(
          `已自动创建 Claude Desktop 便携副本（v${report.appVersion}）并完成汉化：共替换 ${res.totalStats.replacedCount} 处文案，跳过结构陷阱 ${res.totalStats.skippedTrapCount} 处（主包 ${res.patchedPrimaryEntries.length} 文件 / 前端包 ${res.patchedSecondaryEntries.length} 文件）。`,
        );
      } catch (locErr) {
        setStatusMessage(
          formatFailureBanner(
            `已创建 Claude Desktop 便携副本（v${report.appVersion}），但自动汉化未完成，可点击「一键汉化」重试`,
            locErr,
          ),
        );
      }
      await refreshAll(true);
    } catch (err) {
      setStatusMessage(formatFailureBanner("一键创建 Claude 便携副本并汉化失败", err));
    }
  }

  async function handleLocalizeAntigravity(asarPath: string | null) {
    if (!asarPath) return;
    try {
      const res = await localizeAntigravity(asarPath, {
        brandTitleMode: "english",
        clearCaches: true,
      });
      setStatusMessage(
        `Antigravity 纯 ASAR 汉化完成：入口 ${res.preloadEntryPath}，已加载 ${res.entryCount} 条词库与 ${res.skipSelectorCount} 个内容区隔离选择器，清理缓存 ${res.clearedCacheDirs.length} 处。`,
      );
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("Antigravity 汉化失败", err));
    }
  }

  async function handleLaunchCodexPortable(installRoot: string | null) {
    if (!installRoot) return;
    try {
      const spec = await launchCodexPortable(installRoot);
      const cliDetail = spec.usesUserCliOverride
        ? "沿用用户显式 CODEX_CLI_PATH"
        : spec.bundledCliPath
          ? "已隔离注入随包 CLI"
          : "传统免 CLI 模式";
      setStatusMessage(`已安全启动便携版 Codex（${cliDetail}，已禁用后台自更新）。`);
      if (refreshAuditLogs) {
        await refreshAuditLogs();
      }
    } catch (err) {
      setStatusMessage(formatFailureBanner("启动便携版 Codex 失败", err));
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

  async function handleApplyClaudeCodeStatusline() {
    try {
      const res = await applyClaudeCodeStatusline();
      setStatusMessage(
        res.alreadyUpToDate
          ? "Claude Code 原生状态栏已处于最新配置。"
          : "已启用 Claude Code 原生状态栏（不改写客户端程序文件）。",
      );
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("启用 Claude Code 状态栏失败", err));
    }
  }

  async function handleRemoveClaudeCodeStatusline() {
    try {
      const res = await removeClaudeCodeStatusline();
      setStatusMessage(
        res.removed
          ? "已移除 CCA 托管的 Claude Code 原生状态栏。"
          : "未发现 CCA 托管的状态栏配置（保留用户自定义配置）。",
      );
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("移除 Claude Code 状态栏失败", err));
    }
  }

  async function handleApplyClaudeInProcessPortal(asarPath: string | null) {
    if (!asarPath) return;
    try {
      const res = await applyClaudeInProcessPortal(asarPath, true);
      setStatusMessage(
        res.alreadyUpToDate
          ? "Claude Desktop 进程内入口（托盘/菜单/底栏/同窗口切线）已是最新版本。"
          : `已安装 Claude Desktop 进程内入口并同步 Claude.exe 完整性哈希（更新 ${res.touchedEntries.length} 项）。`,
      );
      await refreshAll(true);
    } catch (err) {
      setStatusMessage(formatFailureBanner("安装 Claude 进程内入口失败", err));
    }
  }

  async function handleRemoveClaudeInProcessPortal(asarPath: string | null) {
    if (!asarPath) return;
    try {
      const res = await removeClaudeInProcessPortal(asarPath);
      setStatusMessage(
        res.alreadyClean
          ? "当前 Claude Desktop 未安装进程内入口。"
          : res.preservedLocalization
            ? "已移除 Claude Desktop 进程内入口并保留既有汉化。"
            : "已移除 Claude Desktop 进程内入口并还原原版文件。",
      );
      await refreshAll(true);
    } catch (err) {
      setStatusMessage(formatFailureBanner("移除 Claude 进程内入口失败", err));
    }
  }

  async function handleApplyAntigravityInProcessPortal(asarPath: string | null) {
    if (!asarPath) return;
    try {
      const res = await applyAntigravityInProcessPortal(asarPath, true);
      setStatusMessage(
        res.alreadyUpToDate
          ? "Antigravity 进程内固定底栏与原生网关已是最新版本。"
          : `已安装 Antigravity 进程内固定底栏与原生网关（纯 ASAR，更新 ${res.touchedEntries.length} 项）。`,
      );
      await refreshAll(true);
    } catch (err) {
      setStatusMessage(formatFailureBanner("安装 Antigravity 进程内底栏失败", err));
    }
  }

  async function handleRemoveAntigravityInProcessPortal(asarPath: string | null) {
    if (!asarPath) return;
    try {
      const res = await removeAntigravityInProcessPortal(asarPath);
      setStatusMessage(
        res.alreadyClean
          ? "当前 Antigravity 未安装进程内固定底栏。"
          : res.preservedLocalization
            ? "已移除 Antigravity 进程内固定底栏并保留既有汉化。"
            : "已移除 Antigravity 进程内固定底栏并还原原版 ASAR。",
      );
      await refreshAll(true);
    } catch (err) {
      setStatusMessage(formatFailureBanner("移除 Antigravity 进程内底栏失败", err));
    }
  }

  async function handleRecoverPending(app: string, installRoot: string, txId: string) {
    try {
      const outcome = await recoverPendingTransaction(app, installRoot, txId);
      setStatusMessage(`受控恢复完成（${outcome.txId} -> ${outcome.finalState}）：${outcome.detail}`);
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("受控恢复失败", err));
    }
  }

  async function handleResolveBlocked(installRoot: string, txId: string) {
    try {
      await resolveBlockedTransaction(installRoot, txId, "用户已在界面核查现场并确认人工处理");
      setStatusMessage(`已将阻塞事务 ${txId} 标记为人工处理完成。`);
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("标记人工处理失败", err));
    }
  }

  async function handleRefreshActivePacks() {
    try {
      const packs = await getActivePackSummaries();
      setActivePacks(packs);
    } catch (err) {
      setStatusMessage(formatFailureBanner("读取词库版本失败", err));
    }
  }

  async function handleSyncRemotePacks(manifestUrl: string, expectedManifestSha256: string) {
    try {
      const res = await syncRemoteI18nPacks(manifestUrl, expectedManifestSha256);
      setStatusMessage(
        `已核验并同步 ${res.updatedPacks.length} 份远程词库（清单发布时间 ${res.publishedAt}，SHA-256 ${res.manifestSha256.slice(0, 16)}…）。`,
      );
      try {
        const packs = await getActivePackSummaries();
        setActivePacks(packs);
      } catch {
        setActivePacks(res.updatedPacks);
      }
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("远程词库热更新失败", err));
    }
  }

  async function handleClearOverridePacks() {
    try {
      const res = await clearOverrideI18nPacks();
      setActivePacks(res.activePacks);
      setStatusMessage(
        res.removedFiles > 0
          ? `已清理 ${res.removedFiles} 个覆盖词库文件，恢复使用内置离线词库。`
          : "当前已在使用内置离线词库。",
      );
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("恢复内置离线词库失败", err));
    }
  }

  return {
    asarPreview,
    activePacks,
    handleInspectAsar,
    handleBackup,
    handleRestore,
    handleLocalizeCodex,
    handleOneClickLocalizeMsixCodex,
    handleLocalizeClaude,
    handleOneClickLocalizeMsixClaude,
    handleLocalizeAntigravity,
    handleLaunchCodexPortable,
    handlePreviewCodexAccountSidebar,
    handleApplyCodexAccountSidebar,
    handleApplyClaudeCodeStatusline,
    handleRemoveClaudeCodeStatusline,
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
