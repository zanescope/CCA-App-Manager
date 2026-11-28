import { useEffect, useRef, useState } from "react";
import {
  AllAppsScanReport,
  CodexArchiveInstallResult,
  ConfigHealthReport,
  ManagedInstallRecord,
  UninstallExecutionReport,
  UninstallSelection,
  executeUninstallPlan,
  getConfigHealth,
  importLocalCodexArchive,
  listManagedInstallations,
  prepareCodexPortableCopy,
  previewUninstallPlan,
  scanAllApps,
} from "../../shared/ipc";
import { formatFailureBanner, serializeErrorForBanner } from "../../shared/errorCopy";
import {
  DEFAULT_UNINSTALL_SELECTION,
  UninstallPreviewState,
  applyUninstallPreviewError,
  applyUninstallPreviewResult,
  beginUninstallPreview,
  canExecuteUninstall,
  createInitialUninstallState,
  setL4Confirmation,
} from "./uninstallState";

export { DEFAULT_UNINSTALL_SELECTION };

export interface LifecycleRefreshDeps {
  scanAllApps: (manual?: boolean) => Promise<AllAppsScanReport>;
  listManagedInstallations: () => Promise<ManagedInstallRecord[]>;
  getConfigHealth: () => Promise<ConfigHealthReport>;
  refreshAuditLogs: () => Promise<void>;
  setScan: (report: AllAppsScanReport) => void;
  setManagedInstalls: (records: ManagedInstallRecord[]) => void;
  setConfigHealth: (health: ConfigHealthReport) => void;
  setStatusMessage: (message: string) => void;
  clearRefreshError?: () => void;
}

/**
 * Fault-tolerant refresh orchestrator: runs `scanAllApps` first (updating `PathGuard`), then
 * settles `listManagedInstallations`, `getConfigHealth`, and `refreshAuditLogs` independently so
 * a corrupt `managed-installs.json` or `audit.jsonl` NEVER suppresses `ConfigHealthBanner`!
 */
export async function runLifecycleRefresh(deps: LifecycleRefreshDeps, manual = false): Promise<void> {
  const failures: unknown[] = [];

  try {
    const report = await deps.scanAllApps(manual);
    deps.setScan(report);
  } catch (err) {
    failures.push(err);
  }

  const [managedRes, healthRes, auditRes] = await Promise.allSettled([
    deps.listManagedInstallations(),
    deps.getConfigHealth(),
    deps.refreshAuditLogs(),
  ]);

  if (managedRes.status === "fulfilled") {
    deps.setManagedInstalls(managedRes.value);
  } else {
    deps.setManagedInstalls([]);
    failures.push(managedRes.reason);
  }

  if (healthRes.status === "fulfilled") {
    deps.setConfigHealth(healthRes.value);
  } else {
    failures.push(healthRes.reason);
  }

  if (auditRes.status === "rejected") {
    failures.push(auditRes.reason);
  }

  if (failures.length > 0) {
    deps.setStatusMessage(formatFailureBanner("扫描失败", failures[0]));
  } else {
    deps.clearRefreshError?.();
  }
}

interface LifecycleDependencies {
  onStatus: (message: string) => void;
  getStatusGeneration: () => number;
  clearOwnedStatus: (expected: string) => void;
  refreshAuditLogs: () => Promise<void>;
}

export function useLifecycle({
  onStatus: setStatusMessage,
  getStatusGeneration,
  clearOwnedStatus,
  refreshAuditLogs,
}: LifecycleDependencies) {
  const [scan, setScan] = useState<AllAppsScanReport | null>(null);
  const [managedInstalls, setManagedInstalls] = useState<ManagedInstallRecord[]>([]);
  const [configHealth, setConfigHealth] = useState<ConfigHealthReport | null>(null);
  const [scanning, setScanning] = useState(false);
  const [busyAction, setBusyAction] = useState(false);
  const lastRefreshError = useRef<string | null>(null);

  const [archivePath, setArchivePath] = useState("");
  const [destRoot, setDestRoot] = useState("");
  const [expectedSha256, setExpectedSha256] = useState("");
  const [autoRelocalize, setAutoRelocalize] = useState(true);
  const [acceptUnverifiedUpgrade, setAcceptUnverifiedUpgrade] = useState(false);
  const [lastInstallResult, setLastInstallResult] = useState<CodexArchiveInstallResult | null>(null);

  const [uninstallState, setUninstallState] = useState<UninstallPreviewState>(
    createInitialUninstallState,
  );
  const uninstallStateRef = useRef<UninstallPreviewState>(uninstallState);
  const [lastUninstallReport, setLastUninstallReport] = useState<UninstallExecutionReport | null>(null);

  function commitUninstallState(next: UninstallPreviewState) {
    uninstallStateRef.current = next;
    setUninstallState(next);
  }

  async function refreshAll(manual = false) {
    const statusAtStart = getStatusGeneration();
    setScanning(true);
    try {
      await runLifecycleRefresh(
        {
          scanAllApps,
          listManagedInstallations,
          getConfigHealth,
          refreshAuditLogs,
          setScan,
          setManagedInstalls,
          setConfigHealth,
          setStatusMessage: (message) => {
            if (statusAtStart === getStatusGeneration()) {
              lastRefreshError.current = message;
              setStatusMessage(message);
            }
          },
          clearRefreshError: () => {
            if (statusAtStart === getStatusGeneration() && lastRefreshError.current !== null) {
              clearOwnedStatus(lastRefreshError.current);
              lastRefreshError.current = null;
            }
          },
        },
        manual,
      );
    } finally {
      setScanning(false);
    }
  }

  useEffect(() => {
    void refreshAll();
  }, []);

  async function handleCodexPortableClone(sourceRoot: string | null) {
    if (!sourceRoot) return;
    setBusyAction(true);
    try {
      const report = await prepareCodexPortableCopy(sourceRoot);
      setStatusMessage(
        `已创建 Codex 便携副本（版本 ${report.appVersion}，共 ${report.copiedFileCount} 个文件校验通过）。`,
      );
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("创建 Codex 便携副本失败", err));
    } finally {
      setBusyAction(false);
    }
  }

  async function handleImportCodexArchive() {
    if (!archivePath.trim()) {
      setStatusMessage("请先填写本地 Codex 便携压缩包（.zip）路径。");
      return;
    }
    setBusyAction(true);
    try {
      const res = await importLocalCodexArchive({
        archivePath: archivePath.trim(),
        destRoot: destRoot.trim() || undefined,
        expectedSha256: expectedSha256.trim() || undefined,
        autoRelocalize,
        acceptUnverifiedUpgrade,
      });
      setLastInstallResult(res);
      // Invalidate any stale uninstall preview after an install or upgrade!
      commitUninstallState(createInitialUninstallState());
      setStatusMessage(res.relocalizeDetail);
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("导入并安装 Codex 便携包失败", err));
    } finally {
      setBusyAction(false);
    }
  }

  async function handlePreviewUninstall(installId: string, nextSelection?: UninstallSelection) {
    setLastUninstallReport(null);
    const transition = beginUninstallPreview(uninstallStateRef.current, installId, nextSelection);
    commitUninstallState(transition.state);
    try {
      const plan = await previewUninstallPlan(installId, transition.effectiveSelection);
      commitUninstallState(
        applyUninstallPreviewResult(uninstallStateRef.current, transition.requestSeq, plan),
      );
    } catch (err) {
      const serialized = serializeErrorForBanner(err);
      commitUninstallState(
        applyUninstallPreviewError(uninstallStateRef.current, transition.requestSeq, serialized),
      );
      setStatusMessage(formatFailureBanner("生成卸载预览失败", err));
    }
  }

  function handleToggleL4Confirm(confirmed: boolean) {
    commitUninstallState(setL4Confirmation(uninstallStateRef.current, confirmed));
  }

  async function handleExecuteUninstall() {
    const current = uninstallStateRef.current;
    if (!canExecuteUninstall(current, busyAction) || !current.plan) return;
    const planSnapshot = current.plan;
    const selectionSnapshot = current.selection;
    setBusyAction(true);
    try {
      const report = await executeUninstallPlan(
        planSnapshot.installId,
        planSnapshot,
        selectionSnapshot,
      );
      setLastUninstallReport(report);
      commitUninstallState(createInitialUninstallState());
      setStatusMessage(
        `卸载完成：已清理 ${report.removedPaths.length} 项受管路径，保留 ${report.preservedUserData.length} 项用户个人数据目录。`,
      );
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("执行安全卸载失败", err));
    } finally {
      setBusyAction(false);
    }
  }

  return {
    scan,
    managedInstalls,
    configHealth,
    scanning,
    busyAction,
    archivePath,
    setArchivePath,
    destRoot,
    setDestRoot,
    expectedSha256,
    setExpectedSha256,
    autoRelocalize,
    setAutoRelocalize,
    acceptUnverifiedUpgrade,
    setAcceptUnverifiedUpgrade,
    lastInstallResult,
    selectedUninstallId: uninstallState.selectedInstallId,
    uninstallSelection: uninstallState.selection,
    uninstallPlan: uninstallState.plan,
    uninstallPreviewError: uninstallState.previewError,
    uninstallPreviewLoading: uninstallState.loading,
    canConfirmUninstall: canExecuteUninstall(uninstallState, busyAction),
    lastUninstallReport,
    refreshAll,
    handleCodexPortableClone,
    handleImportCodexArchive,
    handlePreviewUninstall,
    handleToggleL4Confirm,
    handleExecuteUninstall,
  };
}

export type LifecycleController = ReturnType<typeof useLifecycle>;
