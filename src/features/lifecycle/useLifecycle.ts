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

interface LifecycleDependencies {
  onStatus: (message: string) => void;
  refreshAuditLogs: () => Promise<void>;
}

export function useLifecycle({ onStatus: setStatusMessage, refreshAuditLogs }: LifecycleDependencies) {
  const [scan, setScan] = useState<AllAppsScanReport | null>(null);
  const [managedInstalls, setManagedInstalls] = useState<ManagedInstallRecord[]>([]);
  const [configHealth, setConfigHealth] = useState<ConfigHealthReport | null>(null);
  const [scanning, setScanning] = useState(false);
  const [busyAction, setBusyAction] = useState(false);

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
    setScanning(true);
    try {
      const [report, managed] = await Promise.all([scanAllApps(manual), listManagedInstallations()]);
      setScan(report);
      setManagedInstalls(managed);
      const [health] = await Promise.all([getConfigHealth(), refreshAuditLogs()]);
      setConfigHealth(health);
    } catch (err) {
      setStatusMessage(`扫描失败：${String(err)}`);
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
      setStatusMessage(`创建 Codex 便携副本失败：${String(err)}`);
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
      setStatusMessage(`导入并安装 Codex 便携包失败：${String(err)}`);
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
      commitUninstallState(
        applyUninstallPreviewError(uninstallStateRef.current, transition.requestSeq, String(err)),
      );
      setStatusMessage(`生成卸载预览失败：${String(err)}`);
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
      setStatusMessage(`执行安全卸载失败：${String(err)}`);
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
