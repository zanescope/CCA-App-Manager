import { useState } from "react";
import {
  AsarSummary,
  createAsarBackup,
  inspectAsarSummary,
  localizeCodex,
  restoreAsarBackup,
} from "../../shared/ipc";

interface LocalizationDependencies {
  onStatus: (message: string) => void;
  refreshAll: () => Promise<void>;
}

export function useLocalization({ onStatus: setStatusMessage, refreshAll }: LocalizationDependencies) {
  const [asarPreview, setAsarPreview] = useState<AsarSummary | null>(null);

  async function handleInspectAsar(asarPath: string | null) {
    if (!asarPath) return;
    try {
      const summary = await inspectAsarSummary(asarPath);
      setAsarPreview(summary);
      setStatusMessage(`ASAR 检查通过：包含 ${summary.fileCount} 个内嵌文件、${summary.unpackedCount} 个外置解包文件。`);
    } catch (err) {
      setStatusMessage(`ASAR 检查失败：${String(err)}`);
    }
  }

  async function handleBackup(app: string, asarPath: string | null) {
    if (!asarPath) return;
    try {
      const rec = await createAsarBackup(app, asarPath);
      setStatusMessage(`已确认版本绑定备份，SHA-256: ${rec.beforeSha256?.slice(0, 16)}…`);
      await refreshAll();
    } catch (err) {
      setStatusMessage(`备份失败：${String(err)}`);
    }
  }

  async function handleRestore(app: string, asarPath: string | null) {
    if (!asarPath) return;
    try {
      const rec = await restoreAsarBackup(app, asarPath);
      setStatusMessage(`已从匹配的版本绑定备份还原：${rec.note}`);
      await refreshAll();
    } catch (err) {
      setStatusMessage(`还原失败：${String(err)}`);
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
      setStatusMessage(`Codex 汉化失败：${String(err)}`);
    }
  }

  return { asarPreview, handleInspectAsar, handleBackup, handleRestore, handleLocalizeCodex };
}

export type LocalizationController = ReturnType<typeof useLocalization>;
