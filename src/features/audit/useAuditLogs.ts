import { useEffect, useRef, useState } from "react";
import { formatFailureBanner } from "../../shared/errorCopy";
import { maskSensitiveJson } from "../../shared/privacy";
import { copyToClipboard } from "../../shared/useCopyFeedback";
import {
  AuditRecord,
  clearAuditLogs,
  collectDiagnostics,
  exportAuditLogs,
  getAuditLogs,
  saveScanSummary,
} from "../../shared/ipc";

interface AuditDependencies {
  onStatus: (message: string) => void;
  getStatusGeneration?: () => number;
  clearOwnedStatus?: (expectedMessage: string) => void;
  currentStatus?: string | null;
  privacyMode?: boolean;
}

export function useAuditLogs({
  onStatus: setStatusMessage,
  getStatusGeneration,
  clearOwnedStatus,
  currentStatus,
  privacyMode = false,
}: AuditDependencies) {
  const [auditLogs, setAuditLogs] = useState<AuditRecord[]>([]);
  const [exportPreview, setExportPreview] = useState<{ label: string; content: string } | null>(
    null,
  );
  const privacyModeRef = useRef(privacyMode);
  privacyModeRef.current = privacyMode;
  const currentStatusRef = useRef(currentStatus);
  currentStatusRef.current = currentStatus;
  const clearOwnedStatusRef = useRef(clearOwnedStatus);
  clearOwnedStatusRef.current = clearOwnedStatus;
  const listRequestSeqRef = useRef(0);
  const exportRequestSeqRef = useRef(0);
  const lastInlineErrorRef = useRef<string | null>(null);

  function publishStatus(message: string, isInlineReadError = false) {
    lastInlineErrorRef.current = isInlineReadError ? message : null;
    setStatusMessage(message);
  }

  function clearInlineReadError() {
    const owned = lastInlineErrorRef.current;
    if (owned === null) {
      return;
    }
    lastInlineErrorRef.current = null;
    if (clearOwnedStatusRef.current) {
      clearOwnedStatusRef.current(owned);
      return;
    }
    if (currentStatusRef.current !== undefined) {
      if (currentStatusRef.current === owned) {
        setStatusMessage("");
      }
      return;
    }
    setStatusMessage("");
  }

  async function refreshAuditLogs(
    overridePrivacyMode?: boolean,
    reportErrorInline: boolean | (() => boolean) = true,
    isCurrent: () => boolean = () => true,
  ) {
    const reqSeq = ++listRequestSeqRef.current;
    const statusAtStart = getStatusGeneration?.();
    const effectivePrivacy = overridePrivacyMode ?? privacyModeRef.current;
    try {
      const records = await getAuditLogs(effectivePrivacy);
      // Discard stale out-of-order responses or non-private responses arriving after privacy mode turned ON!
      if (reqSeq !== listRequestSeqRef.current || !isCurrent()) {
        return;
      }
      if (!effectivePrivacy && privacyModeRef.current) {
        return;
      }
      setAuditLogs(records);
      if (statusAtStart === getStatusGeneration?.()) {
        clearInlineReadError();
      }
    } catch (err) {
      if (reqSeq !== listRequestSeqRef.current || !isCurrent()) {
        return;
      }
      if (reportErrorInline === false) {
        throw err;
      }
      if (
        statusAtStart === getStatusGeneration?.() &&
        (reportErrorInline === true || reportErrorInline())
      ) {
        publishStatus(formatFailureBanner("读取审计日志失败", err), true);
      }
    }
  }

  // Whenever privacy mode toggles:
  // 1. Invalidate any in-flight export/diagnostics requests so late plaintext responses can NEVER
  //    write to clipboard or overwrite preview after privacy mode is enabled;
  // 2. Refresh audit logs with a new generation token and inline error reporting (no unhandled rejection);
  // 3. Redact any existing preview immediately when entering privacy mode.
  useEffect(() => {
    exportRequestSeqRef.current += 1;
    void refreshAuditLogs(privacyMode, true);
    if (privacyMode) {
      setExportPreview((prev) =>
        prev
          ? {
              label: prev.label === "完整审计日志" ? "脱敏审计日志" : prev.label,
              content: maskSensitiveJson(prev.content, true),
            }
          : null,
      );
    }
  }, [privacyMode]);

  async function handleExportAuditLogs(exportPrivacyMode: boolean) {
    const reqSeq = ++exportRequestSeqRef.current;
    try {
      const rawJson = await exportAuditLogs(exportPrivacyMode);
      // Guard BEFORE writing clipboard or state against stale responses / mode flips!
      if (reqSeq !== exportRequestSeqRef.current) {
        return;
      }
      if (!exportPrivacyMode && privacyModeRef.current) {
        publishStatus("隐私模式已开启，已取消此前发起的完整审计日志导出，未写入剪贴板。");
        return;
      }
      const effectivePrivacy = exportPrivacyMode || privacyModeRef.current;
      const json = effectivePrivacy ? maskSensitiveJson(rawJson, true) : rawJson;
      const copied = await copyToClipboard(json);
      if (reqSeq !== exportRequestSeqRef.current) {
        return;
      }
      if (!effectivePrivacy && privacyModeRef.current) {
        return;
      }
      const modeLabel = effectivePrivacy ? "脱敏审计日志" : "完整审计日志";
      setExportPreview({ label: modeLabel, content: json });
      publishStatus(
        copied
          ? `已导出${modeLabel}并复制到剪贴板（${json.length} 字符）。`
          : `已导出${modeLabel}（${json.length} 字符），可在下方折叠框中复制。`,
      );
    } catch (err) {
      if (reqSeq !== exportRequestSeqRef.current) {
        return;
      }
      publishStatus(formatFailureBanner("导出审计日志失败", err));
    }
  }

  async function handleCollectDiagnostics() {
    const reqSeq = ++exportRequestSeqRef.current;
    try {
      const json = await collectDiagnostics();
      if (reqSeq !== exportRequestSeqRef.current) {
        return;
      }
      const copied = await copyToClipboard(json);
      if (reqSeq !== exportRequestSeqRef.current) {
        return;
      }
      setExportPreview({ label: "隐私安全诊断包（零密钥/零路径）", content: json });
      publishStatus(
        copied
          ? `已生成隐私安全诊断包并复制到剪贴板（${json.length} 字符）。`
          : `已生成隐私安全诊断包（${json.length} 字符），可在下方折叠框中复制。`,
      );
    } catch (err) {
      if (reqSeq !== exportRequestSeqRef.current) {
        return;
      }
      publishStatus(formatFailureBanner("生成诊断包失败", err));
    }
  }

  async function handleSaveScanSummary() {
    try {
      await saveScanSummary();
    } catch (err) {
      publishStatus(formatFailureBanner("记录扫描结果失败", err));
      return;
    }
    publishStatus("已记录最近一次扫描结果。");
    await refreshAuditLogs();
  }

  async function handleClearAuditLogs() {
    listRequestSeqRef.current += 1;
    exportRequestSeqRef.current += 1;
    try {
      const removed = await clearAuditLogs();
      setAuditLogs([]);
      setExportPreview(null);
      publishStatus(
        removed > 0 ? `已清理 ${removed} 条操作记录。` : "当前没有可清理的操作记录。",
      );
    } catch (err) {
      publishStatus(formatFailureBanner("清理操作记录失败", err));
    }
  }

  return {
    auditLogs,
    exportPreview,
    refreshAuditLogs,
    handleExportAuditLogs,
    handleCollectDiagnostics,
    handleClearAuditLogs,
    handleSaveScanSummary,
  };
}

export type AuditController = ReturnType<typeof useAuditLogs>;
