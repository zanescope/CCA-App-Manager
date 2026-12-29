import { useCallback, useLayoutEffect, useRef, useState } from "react";
import { useOptionalBusyStore } from "../../shared/BusyButton";
import {
  extractRunningProcessNames,
  formatFailureBanner,
  isBackgroundOnlyProcessError,
  isSignatureFailedError,
  isUnverifiedVersionChangeError,
  resolveFailure,
} from "../../shared/errorCopy";
import { acceptUnverifiedVersion, type AllAppsScanReport, type PackLocale } from "../../shared/ipc";
import { closeConfirmedProcesses } from "../../app/closeConfirmedProcesses";
import { installationKey } from "../lifecycle/activeInstallation";
import { CLIENT_DISPLAY_NAMES, installedClientVersion, localizationTarget, type ClientKey } from "./clientMetadata";
import type { RunningProcessPrompt } from "./RunningProcessDialog";
import type { UnverifiedVersionPrompt } from "./UnverifiedVersionDialog";

interface RecoveryActionOptions {
  client: ClientKey;
  asarPath?: string | null;
  installRoot: string | null;
  busyKey: string;
  failurePrefix: string;
  actionLabel?: string;
  allowUnverifiedPrompt?: boolean;
  allowProcessReview?: boolean;
  // A portable copy may already exist even if the remaining operation is abandoned.
  onAbort?: () => Promise<void> | void;
}

type Action = RecoveryActionOptions & {
  baseline: string | null;
  execute: (processReview?: string) => Promise<void>;
};

// A scan can finish while an operation is running, queued or awaiting a process
// close. Keep confirmation tied to the selection that produced the request.
function baselineIdentity(scan: AllAppsScanReport | null, client: ClientKey) {
  const target = localizationTarget(client, scan);
  return JSON.stringify([
    installationKey(scan, client), target.detected, target.installRoot, target.asarPath,
    target.capability?.instanceId, scan?.[client]?.installKind, scan?.[client]?.appVersion,
    installedClientVersion(client, scan),
  ]);
}

function baselineChanged(action: Action, scan: AllAppsScanReport | null) {
  return action.baseline !== null && action.baseline !== baselineIdentity(scan, action.client);
}

interface MissingPackPrompt {
  client: ClientKey;
  asarPath: string;
  installRoot: string | null;
  preferredLocale?: PackLocale;
}
type PendingPrompt =
  | { kind: "process"; action: Action; prompt: RunningProcessPrompt; acceptPath?: string }
  | { kind: "version"; action: Action; prompt: UnverifiedVersionPrompt; acceptPath: string }
  | { kind: "pack"; action?: Action; prompt: MissingPackPrompt };

interface RecoveryDependencies {
  scan?: AllAppsScanReport | null;
  setStatusMessage: (message: string) => void;
  clearCloseFailure?: (client: ClientKey, message: string) => void;
  refreshAuditLogs?: (isCurrent?: () => boolean) => Promise<void>;
}

export function useLocalizationRecovery({
  scan = null,
  setStatusMessage,
  clearCloseFailure,
  refreshAuditLogs,
}: RecoveryDependencies) {
  const busyStore = useOptionalBusyStore();
  const closeFailures = useRef<Partial<Record<ClientKey, string>>>({});
  // Only the oldest unanswered request owns focus and Escape.
  const queue = useRef<PendingPrompt[]>([]);
  const [current, setCurrent] = useState<PendingPrompt | null>(null);
  const latestScan = useRef(scan);

  function startRetry(client: ClientKey) {
    const message = closeFailures.current[client];
    if (message) {
      clearCloseFailure?.(client, message);
      delete closeFailures.current[client];
    }
  }

  function enqueue(request: PendingPrompt) {
    queue.current.push(request);
    if (queue.current.length === 1) setCurrent(request);
  }

  // A second click on an old dialog must never confirm or dismiss the next client.
  const takeCurrent = useCallback((kind: PendingPrompt["kind"]) => {
    if (!current || current.kind !== kind || queue.current[0] !== current) return null;
    queue.current.shift();
    setCurrent(queue.current[0] ?? null);
    return current;
  }, [current]);

  const cancelStaleBaseline = useCallback((action: Action) => {
    setStatusMessage(`${CLIENT_DISPLAY_NAMES[action.client]} 安装位置或版本已变化，请重新核对并执行操作。`);
    void action.onAbort?.();
  }, [setStatusMessage]);

  const stale = current && current.kind !== "pack" && baselineChanged(current.action, scan) ? current : null;
  useLayoutEffect(() => {
    latestScan.current = scan;
    if (stale && takeCurrent(stale.kind)) cancelStaleBaseline(stale.action);
  }, [scan, stale, takeCurrent, cancelStaleBaseline]);

  function promptForProcess(err: unknown, action: Action, acceptPath?: string) {
    if (resolveFailure(err).code !== "process_running") return false;
    enqueue({
      kind: "process",
      action,
      acceptPath,
      prompt: {
        client: action.client,
        clientName: CLIENT_DISPLAY_NAMES[action.client],
        installRoot: action.installRoot,
        allowProcessReview: Boolean(acceptPath || action.allowProcessReview),
        busyKey: action.busyKey,
        processes: extractRunningProcessNames(err),
        backgroundOnly: isBackgroundOnlyProcessError(err),
        mode: "continue",
        actionLabel: action.actionLabel ?? "汉化",
        closing: false,
      },
    });
    return true;
  }

  async function attempt(action: Action, processReview?: string): Promise<boolean> {
    try {
      await action.execute(...(processReview ? [processReview] : []));
      return true;
    } catch (err) {
      if (promptForProcess(err, action)) return false;
      const failure = resolveFailure(err);
      if (action.asarPath && failure.code === "precondition_failed" &&
          (failure.detail ?? failure.message).includes("自定义词库快照不可用")) {
        const { client, asarPath, installRoot } = action;
        enqueue({ kind: "pack", action, prompt: { client, asarPath, installRoot } });
        return false;
      }
      if (action.allowUnverifiedPrompt !== false && action.asarPath && isUnverifiedVersionChangeError(err)) {
        enqueue({
          kind: "version",
          action,
          acceptPath: action.asarPath,
          prompt: {
            client: action.client,
            clientName: CLIENT_DISPLAY_NAMES[action.client],
            actionLabel: action.actionLabel ?? "汉化",
            signatureFailed: isSignatureFailedError(err),
            accepting: false,
          },
        });
        return false;
      }
      setStatusMessage(formatFailureBanner(action.failurePrefix, err));
      await action.onAbort?.();
      return false;
    }
  }

  function runRecoverableAction(options: RecoveryActionOptions, execute: Action["execute"]) {
    startRetry(options.client);
    const baseline = scan && options.asarPath ? baselineIdentity(scan, options.client) : null;
    return attempt({ ...options, baseline, execute });
  }

  const dismissRunningProcessPrompt = useCallback(() => {
    void takeCurrent("process")?.action?.onAbort?.();
  }, [takeCurrent]);

  const dismissUnverifiedVersionPrompt = useCallback(() => {
    void takeCurrent("version")?.action?.onAbort?.();
  }, [takeCurrent]);

  async function confirm(kind: "process" | "version") {
    if (!current || current.kind === "pack" || current.kind !== kind) return;
    const resume = async () => {
      const request = takeCurrent(kind);
      if (!request || request.kind === "pack") return;
      const { action, acceptPath } = request;
      const { client } = action;
      const changed = () => baselineChanged(action, latestScan.current);
      if (changed()) return cancelStaleBaseline(action);
      let processReview: string | undefined;
      if (request.kind === "process") {
        try {
          processReview = await closeConfirmedProcesses(request.prompt);
          void refreshAuditLogs?.();
        } catch (err) {
          const message = formatFailureBanner(`关闭 ${CLIENT_DISPLAY_NAMES[client]} 失败`, err);
          closeFailures.current[client] = message;
          setStatusMessage(message);
          await action.onAbort?.();
          return;
        }
        if (changed()) return cancelStaleBaseline(action);
      }
      if (acceptPath) {
        try {
          await acceptUnverifiedVersion(client, acceptPath, ...(processReview ? [processReview] : []));
          void refreshAuditLogs?.();
        } catch (err) {
          // Only a blocked acceptance may carry this approval into the next process prompt.
          if (promptForProcess(err, action, acceptPath)) return;
          setStatusMessage(formatFailureBanner(`接纳 ${CLIENT_DISPLAY_NAMES[client]} 新版本失败`, err));
          await action.onAbort?.();
          return;
        }
        if (changed()) return cancelStaleBaseline(action);
      }
      // A receipt used to accept a baseline cannot also authorize localization.
      await attempt(action, acceptPath ? undefined : processReview);
    };
    if (busyStore) await busyStore.run(current.action.busyKey, resume);
    else await resume();
  }

  return {
    missingPackPrompt: current?.kind === "pack" ? current.prompt : null,
    async requestReplacementPack(prompt: MissingPackPrompt) {
      enqueue({ kind: "pack", prompt });
    },
    takeMissingPackPrompt() {
      const request = takeCurrent("pack");
      return request?.kind === "pack" ? request.prompt : null;
    },
    dismissMissingPackPrompt: () => { void takeCurrent("pack")?.action?.onAbort?.(); },
    runningProcessPrompt: !stale && current?.kind === "process" ? current.prompt : null,
    unverifiedVersionPrompt: !stale && current?.kind === "version" ? current.prompt : null,
    confirmCloseAndContinue: () => confirm("process"),
    dismissRunningProcessPrompt,
    confirmAcceptUnverifiedVersion: () => confirm("version"),
    dismissUnverifiedVersionPrompt,
    startRetry,
    runRecoverableAction,
  };
}
