import { useCallback, useRef, useState } from "react";
import type { StatusNoticeOptions } from "../../app/useWorkbench";
import { useOptionalBusyStore } from "../../shared/BusyButton";
import { closeConfirmedProcesses } from "../../app/closeConfirmedProcesses";
import {
  extractRunningProcessNames,
  formatFailureBanner,
  isBackgroundOnlyProcessError,
  resolveFailure,
} from "../../shared/errorCopy";
import { CLIENT_DISPLAY_NAMES, type ClientKey } from "../localization/clientMetadata";
import type { RunningProcessPrompt } from "../localization/RunningProcessDialog";
import type { BusyScope } from "./useScopedBusy";

export interface InternalLifecycleProcessPrompt extends RunningProcessPrompt {
  isCurrent?: () => boolean;
  cancelMessage?: string;
  busyKey?: string;
  busyScope?: BusyScope;
  failurePrefix: string;
  allowProcessClose?: boolean;
  retry: (processReview?: string) => Promise<void>;
}

export interface ProcessClosePromptParams {
  client: ClientKey;
  installRoot: string | null;
  actionLabel: string;
  failurePrefix: string;
  allowProcessClose?: boolean;
  cancelMessage?: string;
  busyKey?: string;
  busyScope?: BusyScope;
  isCurrent?: () => boolean;
  retry: (processReview?: string) => Promise<void>;
  allowProcessReview?: boolean;
  cleanupPlan?: string;
}

export function useProcessPromptQueue(deps: {
  beginBusy: (scope: BusyScope) => void;
  endBusy: (scope: BusyScope) => void;
  setStatusMessage: (message: string, options?: StatusNoticeOptions) => void;
  refreshAuditLogs: (isCurrent: () => boolean) => Promise<void>;
}) {
  const { beginBusy, endBusy, setStatusMessage, refreshAuditLogs } = deps;
  const busyStore = useOptionalBusyStore();
  const [processPromptQueue, setProcessPromptQueue] = useState<InternalLifecycleProcessPrompt[]>([]);
  const processPromptQueueRef = useRef<InternalLifecycleProcessPrompt[]>([]);
  const runningProcessPrompt = processPromptQueue[0] ?? null;

  function commitProcessPromptQueue(next: InternalLifecycleProcessPrompt[]) {
    processPromptQueueRef.current = next;
    setProcessPromptQueue(next);
  }

  function maybePromptProcessClose(err: unknown, params: ProcessClosePromptParams): boolean {
    if (resolveFailure(err).code !== "process_running") {
      return false;
    }
    const nextPrompt: InternalLifecycleProcessPrompt = {
      client: params.client,
      clientName: CLIENT_DISPLAY_NAMES[params.client],
      installRoot: params.installRoot,
      processes: extractRunningProcessNames(err),
      backgroundOnly: isBackgroundOnlyProcessError(err),
      mode: "continue",
      actionLabel: params.actionLabel,
      closing: false,
      cancelMessage: params.cancelMessage,
      busyKey: params.busyKey,
      busyScope: params.busyScope ?? params.client,
      isCurrent: params.isCurrent,
      failurePrefix: params.failurePrefix,
      allowProcessClose: params.allowProcessClose,
      allowProcessReview: params.allowProcessReview === true,
      cleanupPlan: params.cleanupPlan,
      retry: params.retry,
    };
    const existing = processPromptQueueRef.current;
    const existingIdx = existing.findIndex(
      (item) => item.client === params.client && !item.closing,
    );
    const nextQueue =
      existingIdx >= 0
        ? existing.map((item, idx) => (idx === existingIdx ? nextPrompt : item))
        : [...existing, nextPrompt];
    commitProcessPromptQueue(nextQueue);
    return true;
  }

  const dismissRunningProcessPrompt = useCallback(() => {
    const [current, ...rest] = processPromptQueueRef.current;
    if (!current || current.closing) return;
    commitProcessPromptQueue(rest);
  }, []);

  const confirmCloseAndContinue = useCallback(async () => {
    const current = processPromptQueueRef.current[0];
    if (!current || current.closing) return;
    // Dismiss the confirmation modal immediately so the user can keep operating
    // other clients and tabs while process shutdown and retry run in the background.
    commitProcessPromptQueue(
      processPromptQueueRef.current.filter((item) => item !== current),
    );
    const retryScope = current.busyScope ?? current.client;
    const runCloseAndRetry = async () => {
      const cancelled = () => {
        if (!current.isCurrent || current.isCurrent()) return false;
        const message =
          current.cancelMessage ?? "下载源或清单已变更，已取消本次安装，请重新选择安装包。";
        setStatusMessage(message, { scope: current.client });
        return true;
      };
      if (cancelled()) return;
      beginBusy(retryScope);
      try {
        let processReview: string | undefined;
        try {
          processReview = await closeConfirmedProcesses(current);
          void refreshAuditLogs(() => true);
        } catch (closeErr) {
          setStatusMessage(formatFailureBanner(`关闭 ${current.clientName} 失败`, closeErr), {
            scope: current.client, allowProcessClose: current.allowProcessClose,
          });
          return;
        }
        try {
          if (!cancelled()) await current.retry(...(processReview ? [processReview] : []));
        } catch (retryErr) {
          setStatusMessage(formatFailureBanner(current.failurePrefix, retryErr), {
            scope: current.client, allowProcessClose: current.allowProcessClose,
          });
        }
      } finally {
        endBusy(retryScope);
      }
    };
    if (busyStore && current.busyKey) {
      await busyStore.run(current.busyKey, runCloseAndRetry);
    } else {
      await runCloseAndRetry();
    }
  }, [beginBusy, busyStore, endBusy, refreshAuditLogs, setStatusMessage]);

  return {
    runningProcessPrompt,
    maybePromptProcessClose,
    dismissRunningProcessPrompt,
    confirmCloseAndContinue,
  };
}
