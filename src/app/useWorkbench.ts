import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { useAuditLogs } from "../features/audit/useAuditLogs";
import { useLifecycle } from "../features/lifecycle/useLifecycle";
import { useLocalization } from "../features/localization/useLocalization";
import { useManagerUpdate } from "../features/updates/useManagerUpdate";
import { useVerification } from "../features/verification/useVerification";
import { parseStatusBanner } from "../shared/errorCopy";
import { isTauriRuntime, listenQuitBlocked } from "../shared/ipc";
import type { WorkbenchNoticeItem } from "./ToastStack";

export interface StatusNoticeOptions {
  persist?: boolean;
  privacyMessage?: string;
  level?: "error" | "warning" | "info";
  scope?: string;
  allowProcessClose?: boolean;
}

function inferLocalizationScope(message: string): string | undefined {
  const lower = message.toLowerCase();
  const hasClaude = lower.includes("claude");
  const hasCodex = lower.includes("codex");
  const hasAntigravity = lower.includes("antigravity");
  const count = Number(hasClaude) + Number(hasCodex) + Number(hasAntigravity);
  if (count !== 1) return undefined;
  if (hasClaude) return "claude";
  if (hasCodex) return "codex";
  return "antigravity";
}

// Keep feature state mounted across tab changes, including unfinished verifier inputs.
export function useWorkbench(privacyMode = false) {
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [notices, setNotices] = useState<WorkbenchNoticeItem[]>([]);
  const statusOwnerRef = useRef<{ source: string; message: string } | null>(null);
  const statusGeneration = useRef(0);
  const getStatusGeneration = () => statusGeneration.current;

  const publishStatus = useCallback((source: string, message: string, options?: StatusNoticeOptions) => {
    const effectiveSource = options?.scope ? `${source}:${options.scope}` : source;
    statusGeneration.current += 1;
    statusOwnerRef.current = message ? { source: effectiveSource, message } : null;
    const level =
      options?.level ??
      (parseStatusBanner(message).isError ? "error" : source === "quit-guard" ? "warning" : "info");
    const persist = Boolean(options?.persist);
    setNotices((previous) => {
      const others = previous.filter((notice) => notice.source !== effectiveSource);
      return message ? [...others, {
        source: effectiveSource, message, level, persist, allowProcessClose: options?.allowProcessClose,
        privacyMessage: options?.privacyMessage,
      }] : others;
    });
    setStatusMessage(message);
  }, []);

  function clearOwnedStatus(source: string, expectedMessage: string) {
    setNotices((previous) => previous.filter((notice) => notice.source !== source || notice.message !== expectedMessage));
    if (
      statusOwnerRef.current &&
      statusOwnerRef.current.source === source &&
      statusOwnerRef.current.message === expectedMessage
    ) {
      statusOwnerRef.current = null;
      // Clearing the banner a retry repaired does not publish a newer message.
      setStatusMessage("");
    }
  }

  const audit = useAuditLogs({
    getStatusGeneration,
    onStatus: (msg) => publishStatus("audit", msg),
    clearOwnedStatus: (expected) => clearOwnedStatus("audit", expected),
    currentStatus: statusMessage,
    privacyMode,
  });
  // Background log reads have their own notice. A full scan aggregates its own errors.
  const refreshAuditLogs = (isCurrent?: () => boolean, reportErrorInline = true) =>
    audit.refreshAuditLogs(undefined, reportErrorInline, isCurrent);
  const lifecycle = useLifecycle({
    getStatusGeneration,
    onStatus: (msg, options) => publishStatus("lifecycle", msg, options),
    clearOwnedStatus: (expected) => clearOwnedStatus("lifecycle", expected),
    refreshAuditLogs,
  });
  const localization = useLocalization({
    scan: lifecycle.scan,
    compatibilityRevision: lifecycle.compatibility?.report?.revision,
    onStatus: (msg, options) => publishStatus("localization", msg, { scope: inferLocalizationScope(msg), ...options }),
    clearCloseFailure: (client, message) => clearOwnedStatus(`localization:${client}`, message),
    refreshAll: lifecycle.refreshAll,
    applyClaudeSnapshot: (result) => {
      if (!lifecycle.applyClaudeSnapshot(result)) return false;
      // Audit errors have their own notice and must not hold the channel switch open.
      void audit.refreshAuditLogs(undefined, true);
      return true;
    },
    refreshAuditLogs,
  });
  const verification = useVerification({
    onStatus: (msg) => publishStatus("verification", msg),
    clearOwnedStatus: (expected) => clearOwnedStatus("verification", expected),
    refreshAuditLogs: (isCurrent) => audit.refreshAuditLogs(undefined, isCurrent),
  });
  const managerUpdate = useManagerUpdate({
    activeSource: lifecycle.activeDownloadSource,
    autoRoute: lifecycle.autoRoute,
    allSources: lifecycle.allDownloadSources,
    compatibilityManagerUrl: lifecycle.compatibility?.report?.managerUrl,
    privacyMode,
    onStatus: (msg, options) => publishStatus("manager-update", msg, options),
    refreshAuditLogs: () => audit.refreshAuditLogs(undefined, false),
  });

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | null = null;
    void listenQuitBlocked((policy) => {
      if (active) {
        publishStatus("quit-guard", `暂时无法关闭窗口：${policy.reason}`);
      }
    }).then((dispose) => {
      if (active) {
        unlisten = dispose;
      } else {
        dispose();
      }
    });
    return () => {
      active = false;
      if (unlisten) {
        unlisten();
      }
    };
  }, []);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    let unlisten: (() => void) | undefined;
    void listen<string>("cca://antigravity-portal-warning", ({ payload }) => {
      if (!active || typeof payload !== "string" || !payload.trim()) return;
      // A successful save, switch or installation publishes its own notice.
      publishStatus("antigravity-portal", payload.trim(), { level: "warning" });
    }, { target: "main" }).then((dispose) => {
      if (active) unlisten = dispose;
      else dispose();
    }).catch(() => {
      // This optional event is unavailable on older desktop runtimes.
    });
    return () => {
      active = false;
      unlisten?.();
    };
  }, [publishStatus]);

  const priority = { error: 0, warning: 1, info: 2 };
  const notifications = [...notices].reverse().sort((a, b) => priority[a.level] - priority[b.level]);
  return {
    statusMessage,
    notifications,
    publishNotice: publishStatus,
    dismissNotice: clearOwnedStatus,
    audit,
    lifecycle,
    localization,
    verification,
    managerUpdate,
  };
}
