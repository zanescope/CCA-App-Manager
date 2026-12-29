import { useCallback, useRef, useState } from "react";
import { useOptionalBusyStore } from "../../shared/BusyButton";
import {
  extractRunningProcessNames,
  formatFailureBanner,
  isBackgroundOnlyProcessError,
  isSignatureFailedError,
  isUnverifiedVersionChangeError,
  resolveFailure,
} from "../../shared/errorCopy";
import { acceptUnverifiedVersion, type PackLocale } from "../../shared/ipc";
import { closeConfirmedProcesses } from "../../app/closeConfirmedProcesses";
import { CLIENT_DISPLAY_NAMES, type ClientKey } from "./clientMetadata";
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

type Action = RecoveryActionOptions & { execute: (processReview?: string) => Promise<void> };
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
  setStatusMessage: (message: string) => void;
  clearCloseFailure?: (client: ClientKey, message: string) => void;
  refreshAuditLogs?: (isCurrent?: () => boolean) => Promise<void>;
}

export function useLocalizationRecovery({
  setStatusMessage,
  clearCloseFailure,
  refreshAuditLogs,
}: RecoveryDependencies) {
  const busyStore = useOptionalBusyStore();
  const closeFailures = useRef<Partial<Record<ClientKey, string>>>({});
  // Only the oldest unanswered request owns focus and Escape.
  const queue = useRef<PendingPrompt[]>([]);
  const [current, setCurrent] = useState<PendingPrompt | null>(null);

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
    return attempt({ ...options, execute });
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
    runningProcessPrompt: current?.kind === "process" ? current.prompt : null,
    unverifiedVersionPrompt: current?.kind === "version" ? current.prompt : null,
    confirmCloseAndContinue: () => confirm("process"),
    dismissRunningProcessPrompt,
    confirmAcceptUnverifiedVersion: () => confirm("version"),
    dismissUnverifiedVersionPrompt,
    startRetry,
    runRecoverableAction,
  };
}
