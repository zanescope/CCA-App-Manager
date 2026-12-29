import { useCallback, useRef, useState } from "react";
import type { StatusNoticeOptions } from "../../app/useWorkbench";
import { formatFailureBanner, resolveFailure, serializeErrorForBanner } from "../../shared/errorCopy";
import {
  executeDeepClean,
  executeUninstallPlan,
  previewDeepClean,
  previewUninstallPlan,
  type DeepCleanExecutionReport,
  type DeepCleanSelection,
  type ManagedInstallRecord,
  type TargetApp,
  type UninstallExecutionReport,
  type UninstallSelection,
} from "../../shared/ipc";
import type { ClientKey } from "../localization/clientMetadata";
import { clientKeyForAppId } from "./clientUpdates";
import {
  applyDeepCleanPreviewError,
  applyDeepCleanPreviewResult,
  beginDeepCleanPreview,
  canExecuteDeepClean,
  clearDeepCleanPreview,
  createInitialDeepCleanState,
  deepCleanReportTitle,
  switchDeepCleanApp,
  updateDeepCleanSelection,
  type DeepCleanPreviewState,
} from "./deepCleanState";
import {
  applyUninstallPreviewError,
  applyUninstallPreviewResult,
  beginUninstallPreview,
  canExecuteUninstall,
  clearUninstallPreview,
  createInitialUninstallState,
  setL4Confirmation,
  type UninstallPreviewState,
} from "./uninstallState";
import type { BusyScope } from "./useScopedBusy";
import type { ProcessClosePromptParams } from "./useProcessPromptQueue";

interface CleanupDependencies {
  linux?: boolean;
  managedInstalls: ManagedInstallRecord[];
  beginBusy: (scope: BusyScope) => void;
  endBusy: (scope: BusyScope) => void;
  isClientBusy: (client: ClientKey | null | undefined) => boolean;
  setStatusMessage: (message: string, options?: StatusNoticeOptions) => void;
  refreshAll: (manual?: boolean) => Promise<void>;
  maybePromptProcessClose: (err: unknown, params: ProcessClosePromptParams) => boolean;
}

export function useCleanupActions({
  linux = false,
  managedInstalls,
  beginBusy,
  endBusy,
  isClientBusy,
  setStatusMessage,
  refreshAll,
  maybePromptProcessClose,
}: CleanupDependencies) {
  const [uninstallState, setUninstallState] = useState<UninstallPreviewState>(
    createInitialUninstallState,
  );
  const uninstallStateRef = useRef<UninstallPreviewState>(uninstallState);
  const [lastUninstallReport, setLastUninstallReport] = useState<UninstallExecutionReport | null>(
    null,
  );

  const [deepCleanState, setDeepCleanState] = useState<DeepCleanPreviewState>(() =>
    createInitialDeepCleanState("claude", "clean-traces-only"),
  );
  const deepCleanStateRef = useRef<DeepCleanPreviewState>(deepCleanState);
  const [lastDeepCleanReport, setLastDeepCleanReport] = useState<DeepCleanExecutionReport | null>(
    null,
  );

  function commitUninstallState(next: UninstallPreviewState) {
    uninstallStateRef.current = next;
    setUninstallState(next);
  }

  function commitDeepCleanState(next: DeepCleanPreviewState) {
    deepCleanStateRef.current = next;
    setDeepCleanState(next);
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
      if (uninstallStateRef.current.activeRequestSeq !== transition.requestSeq) return;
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

  function handleCloseUninstallPreview(client?: ClientKey) {
    const current = uninstallStateRef.current;
    if (client) {
      const appId = current.plan?.appId ??
        managedInstalls.find((rec) => rec.installId === current.selectedInstallId)?.appId;
      if (!appId || clientKeyForAppId(appId) !== client) return;
    }
    commitUninstallState(clearUninstallPreview(current));
  }

  async function handleExecuteUninstall() {
    const current = uninstallStateRef.current;
    if (!current.plan) return;
    const planSnapshot = current.plan;
    const selectionSnapshot = current.selection;
    const targetRecord = managedInstalls.find((rec) => rec.installId === planSnapshot.installId);
    const uninstallClient = targetRecord ? clientKeyForAppId(targetRecord.appId) : null;
    const uninstallScope: BusyScope = uninstallClient ?? "global";
    const noticeOpts = uninstallClient ? { scope: uninstallClient } : undefined;
    if (!canExecuteUninstall(current, isClientBusy(uninstallClient))) return;
    const isCurrent = () => uninstallStateRef.current === current;
    const execute = async (processReview?: string) => {
      const report = await executeUninstallPlan(
        planSnapshot.installId,
        planSnapshot,
        selectionSnapshot,
        ...(processReview ? [processReview] : []),
      );
      if (isCurrent()) {
        setLastUninstallReport(report);
        commitUninstallState(clearUninstallPreview(current));
        if (deepCleanStateRef.current.plan?.interruptedInstallId === planSnapshot.installId) {
          commitDeepCleanState(clearDeepCleanPreview(deepCleanStateRef.current));
        }
      }
      setStatusMessage(
        `卸载完成：已清理 ${report.removedPaths.length} 项，保留 ${report.preservedUserData.length} 项个人数据。`,
        noticeOpts,
      );
      await refreshAll();
    };
    beginBusy(uninstallScope);
    try {
      await execute();
    } catch (err) {
      if (
        uninstallClient &&
        isCurrent() &&
        maybePromptProcessClose(err, {
          client: uninstallClient,
          // Shared caches and user data may be blocked by a different copy.
          // A native product anchor is never an executable installation.
          installRoot: planSnapshot.installMethod === "portable-zip" &&
            targetRecord?.installMethod === "portable-zip" &&
            targetRecord.installRoot === planSnapshot.installRoot &&
            !selectionSnapshot.includeL3Caches && !selectionSnapshot.includeL4UserData
              ? planSnapshot.installRoot
              : null,
          cleanupPlan: linux && (selectionSnapshot.includeL3Caches || selectionSnapshot.includeL4UserData)
            ? `uninstall-${planSnapshot.planDigest}` : undefined,
          actionLabel: "卸载",
          allowProcessReview: true,
          allowProcessClose: false,
          failurePrefix: "执行卸载失败",
          cancelMessage: "卸载清单或确认状态已变更，已取消本次卸载。",
          busyKey: "ExecuteUninstall",
          busyScope: uninstallScope,
          isCurrent,
          retry: execute,
        })
      ) {
        return;
      }
      if (isCurrent()) commitUninstallState(clearUninstallPreview(current));
      setStatusMessage(formatFailureBanner("执行卸载失败", err), { ...noticeOpts, allowProcessClose: false });
    } finally {
      endBusy(uninstallScope);
    }
  }

  const handleSelectDeepCleanApp = useCallback((app: TargetApp) => {
    setLastDeepCleanReport(null);
    if (app !== deepCleanStateRef.current.selectedApp && uninstallStateRef.current.selectedInstallId) {
      commitUninstallState(clearUninstallPreview(uninstallStateRef.current));
    }
    commitDeepCleanState(switchDeepCleanApp(deepCleanStateRef.current, app));
  }, []);

  function handleUpdateDeepCleanSelection(patch: Partial<DeepCleanSelection>) {
    commitDeepCleanState(updateDeepCleanSelection(deepCleanStateRef.current, patch));
  }

  function handleCloseDeepCleanPreview() {
    commitDeepCleanState(clearDeepCleanPreview(deepCleanStateRef.current));
  }

  async function handlePreviewDeepClean(app?: TargetApp, nextSelection?: DeepCleanSelection) {
    setLastDeepCleanReport(null);
    const transition = beginDeepCleanPreview(deepCleanStateRef.current, app, nextSelection);
    commitDeepCleanState(transition.state);
    try {
      const plan = await previewDeepClean(transition.targetApp, transition.effectiveSelection);
      commitDeepCleanState(
        applyDeepCleanPreviewResult(deepCleanStateRef.current, transition.requestSeq, plan),
      );
    } catch (err) {
      if (deepCleanStateRef.current.activeRequestSeq !== transition.requestSeq) return;
      const serialized = serializeErrorForBanner(err);
      commitDeepCleanState(
        applyDeepCleanPreviewError(deepCleanStateRef.current, transition.requestSeq, serialized),
      );
      setStatusMessage(formatFailureBanner("扫描清理清单失败", err));
    }
  }

  async function handleExecuteDeepClean() {
    const current = deepCleanStateRef.current;
    if (!current.plan) return;
    const planSnapshot = current.plan;
    const cleanScope: BusyScope = planSnapshot.app;
    if (!canExecuteDeepClean(current, isClientBusy(cleanScope), linux)) return;
    const selectionSnapshot = current.selection;
    const execute = async (processReview?: string) => {
      const report = await executeDeepClean(
        planSnapshot.app,
        planSnapshot.planDigest,
        selectionSnapshot,
        ...(processReview ? [processReview] : []),
      );
      if (deepCleanStateRef.current === current) {
        setLastDeepCleanReport(report);
        commitDeepCleanState(clearDeepCleanPreview(current));
      }
      setStatusMessage(
        `${deepCleanReportTitle(report)}。已清理 ${report.removedItems.length} 项，保留 ${report.preservedL4Count} 项个人数据。`,
        { scope: planSnapshot.app, level: report.failedItems.length > 0 ? "warning" : "info" },
      );
      await refreshAll(true);
    };
    if (planSnapshot.runningProcesses.length > 0) {
      // Do not offer a general close or send an execution request until
      // Linux has identified only pathless processes in this exact plan.
      maybePromptProcessClose({
        code: "process_running", message: `检测到正在运行（${planSnapshot.runningProcesses.join("、")}）`,
      }, {
        client: planSnapshot.app, installRoot: null, allowProcessReview: true, allowProcessClose: false,
        cleanupPlan: `clean-${planSnapshot.planDigest}`, actionLabel: "清理", failurePrefix: "执行清理失败",
        isCurrent: () => deepCleanStateRef.current === current,
        cancelMessage: "清理范围发生变化，请重新预览。", busyScope: cleanScope,
        busyKey: `ExecuteDeepClean:${planSnapshot.app}`, retry: execute,
      });
      return;
    }
    beginBusy(cleanScope);
    try {
      await execute();
    } catch (err) {
      // A restart after preview invalidates its process evidence. Only the
      // fresh preview can offer a close action, never the active scan row.
      setStatusMessage(formatFailureBanner("执行清理失败", err), {
        scope: planSnapshot.app, allowProcessClose: false,
      });
      if (deepCleanStateRef.current === current) {
        if (resolveFailure(err).code === "process_running") {
          await handlePreviewDeepClean(planSnapshot.app, selectionSnapshot);
        } else {
          commitDeepCleanState(clearDeepCleanPreview(current));
        }
      }
    } finally {
      endBusy(cleanScope);
    }
  }

  const selectedUninstallRecord = uninstallState.selectedInstallId
    ? managedInstalls.find((rec) => rec.installId === uninstallState.selectedInstallId)
    : undefined;
  const selectedUninstallClient = selectedUninstallRecord
    ? clientKeyForAppId(selectedUninstallRecord.appId)
    : null;

  return {
    selectedUninstallId: uninstallState.selectedInstallId,
    uninstallSelection: uninstallState.selection,
    uninstallPlan: uninstallState.plan,
    uninstallPreviewError: uninstallState.previewError,
    uninstallPreviewLoading: uninstallState.loading,
    canConfirmUninstall: canExecuteUninstall(uninstallState, isClientBusy(selectedUninstallClient)),
    lastUninstallReport,
    deepCleanApp: deepCleanState.selectedApp,
    deepCleanSelection: deepCleanState.selection,
    deepCleanPlan: deepCleanState.plan,
    deepCleanPreviewError: deepCleanState.previewError,
    deepCleanPreviewLoading: deepCleanState.loading,
    canConfirmDeepClean: canExecuteDeepClean(
      deepCleanState,
      isClientBusy(deepCleanState.selectedApp),
      linux,
    ),
    lastDeepCleanReport,
    handlePreviewUninstall,
    handleCloseUninstallPreview,
    handleToggleL4Confirm,
    handleExecuteUninstall,
    handleSelectDeepCleanApp,
    handleUpdateDeepCleanSelection,
    handleCloseDeepCleanPreview,
    handlePreviewDeepClean,
    handleExecuteDeepClean,
  };
}
