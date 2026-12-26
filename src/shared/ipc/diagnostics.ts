import { listen } from "@tauri-apps/api/event";
import type {
  ActiveOperationSnapshot,
  AuditRecord,
  CancelOutcome,
  ConfigHealthReport,
  OperationProgress,
  QuitPolicy,
  RecoveryOutcome,
  TxJournal,
} from "./generated";
import { invokeCommand, isTauriRuntime } from "./runtime";

export type BlockedQuitPolicy = Extract<QuitPolicy, { decision: "block" }>;

export async function getAuditLogs(privacyMode = false): Promise<AuditRecord[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invokeCommand("get_audit_logs", { privacyMode });
}

export async function exportAuditLogs(privacyMode: boolean): Promise<string> {
  if (!isTauriRuntime()) {
    return "[]";
  }
  return invokeCommand("export_audit_logs", { privacyMode });
}

export async function saveScanSummary(): Promise<void> {
  await invokeCommand("save_scan_summary");
}

export async function clearAuditLogs(): Promise<number> {
  if (!isTauriRuntime()) {
    return 0;
  }
  return invokeCommand("clear_audit_logs");
}

export async function recoverPendingTransaction(
  app: string,
  installRoot: string,
  txId: string,
): Promise<RecoveryOutcome> {
  return invokeCommand("recover_pending_transaction", {
    app,
    installRoot,
    txId,
  });
}

export async function resolveBlockedTransaction(
  installRoot: string,
  txId: string,
  resolutionNote: string,
): Promise<TxJournal> {
  return invokeCommand("resolve_blocked_transaction", {
    installRoot,
    txId,
    resolutionNote,
  });
}

export async function getConfigHealth(): Promise<ConfigHealthReport> {
  if (!isTauriRuntime()) {
    return {
      checkedAt: new Date().toISOString(),
      status: "healthy",
      issueCount: 0,
      pendingTransactionCount: 0,
      issues: [],
      pendingTransactions: [],
    };
  }
  return invokeCommand("get_config_health");
}

export async function collectDiagnostics(): Promise<string> {
  if (!isTauriRuntime()) {
    return JSON.stringify(
      {
        schemaVersion: 1,
        generatedAt: new Date().toISOString(),
        os: "browser-preview",
        healthStatus: "healthy",
        recentAuditEvents: [],
      },
      null,
      2,
    );
  }
  return invokeCommand("collect_diagnostics");
}

export type DownloadControl = "pause" | "resume" | "try-others" | "restart" | "keep";

export function controlCatalogDownload(operationId: string, action: DownloadControl, revision: number): Promise<boolean> {
  return invokeCommand("control_catalog_download", { operationId, action, revision });
}

export function cancelOperation(operationId: string): Promise<CancelOutcome> {
  return invokeCommand("cancel_operation", { operationId });
}

export async function listenOperationProgress(onProgress: () => void): Promise<() => void> {
  if (!isTauriRuntime()) return () => {};
  return listen<OperationProgress>("cca://operation-progress", onProgress);
}

export async function getOperationSnapshot(): Promise<ActiveOperationSnapshot> {
  if (!isTauriRuntime()) {
    return { busy: false, phase: "idle", activeCount: 0 };
  }
  return invokeCommand("get_operation_snapshot");
}

export async function evaluateQuitPolicy(
  forceQuit = false,
  confirmClose = false,
): Promise<QuitPolicy> {
  if (!isTauriRuntime()) {
    return { decision: "allow" };
  }
  return invokeCommand("evaluate_quit_policy", { forceQuit, confirmClose });
}

export async function listenQuitBlocked(
  onBlocked: (policy: BlockedQuitPolicy) => void,
): Promise<() => void> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<BlockedQuitPolicy>("cca://quit-blocked", (event) => {
    if (event.payload && event.payload.decision === "block") {
      onBlocked(event.payload);
    }
  });
}
