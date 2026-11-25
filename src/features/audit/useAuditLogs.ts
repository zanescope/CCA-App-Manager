import { useState } from "react";
import { formatFailureBanner } from "../../shared/errorCopy";
import { maskSensitiveJson } from "../../shared/privacy";
import {
  AuditRecord,
  collectDiagnostics,
  exportAuditLogs,
  getAuditLogs,
} from "../../shared/ipc";

interface AuditDependencies {
  onStatus: (message: string) => void;
}

async function copyTextSafe(text: string): Promise<boolean> {
  try {
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Fallback to on-screen preview box when clipboard access is unavailable.
  }
  return false;
}

export function useAuditLogs({ onStatus: setStatusMessage }: AuditDependencies) {
  const [auditLogs, setAuditLogs] = useState<AuditRecord[]>([]);
  const [exportPreview, setExportPreview] = useState<{ label: string; content: string } | null>(
    null,
  );

  async function refreshAuditLogs() {
    setAuditLogs(await getAuditLogs());
  }

  async function handleExportAuditLogs(privacyMode: boolean) {
    try {
      const rawJson = await exportAuditLogs(privacyMode);
      const json = privacyMode ? maskSensitiveJson(rawJson, true) : rawJson;
      const copied = await copyTextSafe(json);
      const modeLabel = privacyMode ? "脱敏审计日志" : "完整审计日志";
      setExportPreview({ label: modeLabel, content: json });
      setStatusMessage(
        copied
          ? `已导出${modeLabel}并复制到剪贴板（${json.length} 字符）。`
          : `已导出${modeLabel}（${json.length} 字符），可在下方折叠框中复制。`,
      );
    } catch (err) {
      setStatusMessage(formatFailureBanner("导出审计日志失败", err));
    }
  }

  async function handleCollectDiagnostics() {
    try {
      const json = await collectDiagnostics();
      const copied = await copyTextSafe(json);
      setExportPreview({ label: "隐私安全诊断包（零密钥/零路径）", content: json });
      setStatusMessage(
        copied
          ? `已生成隐私安全诊断包并复制到剪贴板（${json.length} 字符）。`
          : `已生成隐私安全诊断包（${json.length} 字符），可在下方折叠框中复制。`,
      );
    } catch (err) {
      setStatusMessage(formatFailureBanner("生成诊断包失败", err));
    }
  }

  return {
    auditLogs,
    exportPreview,
    refreshAuditLogs,
    handleExportAuditLogs,
    handleCollectDiagnostics,
  };
}

export type AuditController = ReturnType<typeof useAuditLogs>;
