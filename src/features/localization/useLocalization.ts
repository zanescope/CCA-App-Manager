import { useState } from "react";
import { formatFailureBanner } from "../../shared/errorCopy";
import {
  AsarSummary,
  BrandTitleMode,
  createAsarBackup,
  inspectAsarSummary,
  launchCodexPortable,
  localizeAntigravity,
  localizeClaude,
  localizeCodex,
  recoverPendingTransaction,
  resolveBlockedTransaction,
  restoreAsarBackup,
} from "../../shared/ipc";

interface LocalizationDependencies {
  onStatus: (message: string) => void;
  refreshAll: () => Promise<void>;
}

export function useLocalization({ onStatus: setStatusMessage, refreshAll }: LocalizationDependencies) {
  const [asarPreview, setAsarPreview] = useState<AsarSummary | null>(null);
  const [antigravityBrandMode, setAntigravityBrandMode] = useState<BrandTitleMode>("english");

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

  async function handleLocalizeAntigravity(asarPath: string | null) {
    if (!asarPath) return;
    try {
      const res = await localizeAntigravity(asarPath, {
        brandTitleMode: antigravityBrandMode,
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
    } catch (err) {
      setStatusMessage(formatFailureBanner("启动便携版 Codex 失败", err));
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

  return {
    asarPreview,
    antigravityBrandMode,
    setAntigravityBrandMode,
    handleInspectAsar,
    handleBackup,
    handleRestore,
    handleLocalizeCodex,
    handleLocalizeClaude,
    handleLocalizeAntigravity,
    handleLaunchCodexPortable,
    handleRecoverPending,
    handleResolveBlocked,
  };
}

export type LocalizationController = ReturnType<typeof useLocalization>;
