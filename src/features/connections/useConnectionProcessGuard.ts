import { useRef, useState, type MutableRefObject } from "react";
import { CONNECTION_CLIENT_NAMES, toDesktopProcessTarget } from "./clientIdentity";
import type { ConnectionNotice } from "./PendingImportBanner";
import { operationError } from "./operationError";
import { runningClient } from "./connectionFormHelpers";
import { resolveFailure } from "../../shared/errorCopy";
import { closeConfirmedProcesses } from "../../app/closeConfirmedProcesses";
import type { Client } from "./ProviderFields";
import type { RunningProcessPrompt } from "../localization/RunningProcessDialog";

type Retry = (processReview?: string) => Promise<void>;

export type ConnectionExitPrompt = RunningProcessPrompt & {
  retry?: Retry;
  generation: number;
};

export function useConnectionProcessGuard(params: {
  client: Client;
  generation: MutableRefObject<number>;
  writeInFlight: MutableRefObject<boolean>;
  emitNotice: (next: ConnectionNotice | null) => void;
}) {
  const { client, generation, writeInFlight, emitNotice } = params;
  const [exitPrompt, setExitPrompt] = useState<ConnectionExitPrompt | null>(null);
  const closing = useRef(false);

  async function guardSwitch(retry: Retry, label: string) {
    const id = generation.current;
    let prompt: RunningProcessPrompt | null;
    try {
      prompt = await runningClient(client);
    } catch {
      if (id === generation.current) {
        emitNotice({ text: "无法确认客户端进程状态，请稍后重试。", error: true });
      }
      return;
    }
    if (id !== generation.current || writeInFlight.current) return;
    if (prompt) {
      setExitPrompt({
        ...prompt, actionLabel: label, generation: id, retry,
        connectionReview: toDesktopProcessTarget(client) === prompt.client,
      });
      return;
    }
    await retry();
  }

  async function closeAndContinue() {
    const current = exitPrompt;
    if (!current || closing.current) return;
    if (current.generation !== generation.current) {
      setExitPrompt(null);
      return;
    }
    closing.current = true;
    setExitPrompt({ ...current, closing: true });
    let stage: "close" | "check" | "retry" = "close";
    try {
      const processReview = await closeConfirmedProcesses(current);
      if (current.generation !== generation.current) return;
      stage = "check";
      // A valid receipt is checked by the native confirmation together with
      // all CLI processes. A fresh name-only scan would lose that distinction.
      const remaining = processReview ? null : await runningClient(client);
      if (current.generation !== generation.current) return;
      if (remaining) {
        emitNotice({ text: "仍检测到同名进程，请检查其他安装或命令行任务后重试。", error: true });
        return;
      }
      stage = "retry";
      await current.retry?.(...(processReview ? [processReview] : []));
    } catch (cause) {
      if (current.generation !== generation.current) return;
      // Only expose localized summaries here. The raw detail can contain private data.
      const text =
        stage === "close"
          ? resolveFailure(cause, `关闭 ${current.clientName} 失败`).message
          : stage === "check"
            ? "退出后无法复查进程状态，请稍后重试。"
            : operationError(cause);
      emitNotice({ text, error: true });
    } finally {
      closing.current = false;
      setExitPrompt((previous) => (previous?.closing ? null : previous));
    }
  }

  function showProcessRunningPrompt(opts: {
    target: RunningProcessPrompt["client"];
    actionLabel: string;
    generationId: number;
    retry?: Retry;
  }) {
    setExitPrompt({
      client: opts.target,
      clientName: CONNECTION_CLIENT_NAMES[client],
      installRoot: null,
      processes: [],
      actionLabel: opts.actionLabel,
      generation: opts.generationId,
      closing: false,
      mode: opts.retry ? "continue" : "close-only",
      connectionReview: Boolean(opts.retry) && toDesktopProcessTarget(client) === opts.target,
      retry: opts.retry,
    });
  }

  function dismissExitPrompt() {
    if (!closing.current) setExitPrompt(null);
  }

  return {
    exitPrompt,
    guardSwitch,
    closeAndContinue,
    showProcessRunningPrompt,
    dismissExitPrompt,
  };
}
