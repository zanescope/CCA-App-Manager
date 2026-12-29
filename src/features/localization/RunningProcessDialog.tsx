import { useEffect, useState } from "react";
import { invokeCommand, isTauriRuntime } from "../../shared/ipc";
import { markReviewed, processReviewRefreshMs, processReviewWindow, reviewRoot } from "../../app/closeConfirmedProcesses";
import { ClientConfirmation } from "./ClientConfirmation";
import { useBusyAction, useOptionalBusyStore } from "../../shared/BusyButton";
import type { ClientKey } from "./clientMetadata";

export type RunningProcessDialogMode = "continue" | "rescan" | "close-only";

export interface RunningProcessPrompt {
  client: ClientKey;
  clientName: string;
  installRoot: string | null;
  processes: string[];
  closing: boolean;
  busyKey?: string;
  backgroundOnly?: boolean;
  mode?: RunningProcessDialogMode;
  actionLabel?: string;
  allowProcessReview?: boolean;
  connectionReview?: boolean;
  cleanupPlan?: string;
}

export interface RunningProcessDialogProps {
  prompt: RunningProcessPrompt | null;
  onConfirm: () => Promise<void>;
  onCancel: () => void;
}

function buildDialogCopy(prompt: RunningProcessPrompt) {
  const { clientName, backgroundOnly = false, mode = "continue", actionLabel = "汉化" } = prompt;
  const title = backgroundOnly ? `${clientName} 仍有后台进程运行` : `${clientName} 正在运行`;

  let lead: string;
  if (mode === "rescan") {
    lead = backgroundOnly
      ? `检测到 ${clientName} 仍有后台无窗口进程在运行（可能驻留在系统托盘或后台服务），需结束这些残留进程后才能继续清理。是否立即关闭并重新扫描？`
      : `清理与卸载需要访问 ${clientName} 的相关目录，请先完全退出应用后再重新扫描。是否立即关闭 ${clientName} 并重新扫描？`;
  } else if (mode === "close-only") {
    lead = backgroundOnly
      ? `检测到 ${clientName} 仍有后台无窗口进程在运行（可能驻留在系统托盘或后台服务），需结束这些残留进程后再重试刚才的操作。是否立即关闭？`
      : `当前操作需要 ${clientName} 完全退出后才能继续。是否立即关闭 ${clientName}？`;
  } else if (backgroundOnly) {
    lead = `检测到 ${clientName} 仍有后台无窗口进程在运行（可能驻留在系统托盘或后台服务），需结束这些残留进程后才能继续${actionLabel}。是否立即关闭并继续？`;
  } else if (actionLabel === "汉化") {
    lead = `汉化需要更新 ${clientName} 的界面文件，请先完全退出应用后再继续。是否立即关闭 ${clientName} 并继续汉化？`;
  } else if (actionLabel === "还原") {
    lead = `还原需要恢复 ${clientName} 的原版文件，请先完全退出应用后再继续。是否立即关闭 ${clientName} 并继续还原？`;
  } else if (actionLabel === "更新") {
    lead = `更新需要替换 ${clientName} 的客户端文件，请先完全退出应用后再继续。是否立即关闭 ${clientName} 并继续更新？`;
  } else if (actionLabel === "安装") {
    lead = `安装需要写入 ${clientName} 的客户端文件，请先完全退出应用后再继续。是否立即关闭 ${clientName} 并继续安装？`;
  } else if (actionLabel === "卸载") {
    lead = `卸载需要移除 ${clientName} 的安装目录，请先完全退出应用后再继续。是否立即关闭 ${clientName} 并继续卸载？`;
  } else {
    lead = `${actionLabel}需要读写 ${clientName} 的客户端文件，请先完全退出应用后再继续。是否立即关闭 ${clientName} 并继续？`;
  }

  let confirmLabel: string;
  if (mode === "rescan") {
    confirmLabel = "关闭并重新扫描";
  } else if (mode === "close-only") {
    confirmLabel = `立即关闭 ${clientName}`;
  } else {
    confirmLabel = actionLabel.length <= 2 ? `关闭并继续${actionLabel}` : "关闭并继续";
  }

  const tip = backgroundOnly
    ? "结束后台残留进程不会影响已保存的对话或文件；若仍有未完成的后台任务，将在退出后中断。"
    : "将一并退出仍在后台驻留的相关进程；如有未保存的内容，请先保存后再继续。";

  return { title, lead, confirmLabel, tip };
}

export function RunningProcessDialog({
  prompt,
  onConfirm,
  onCancel,
}: RunningProcessDialogProps) {
  const store = useOptionalBusyStore();
  const { pending } = useBusyAction(prompt?.busyKey ?? "");
  const [review, setReview] = useState<{ prompt: RunningProcessPrompt; ticket: string; current: () => boolean }>();
  const [revision, setRevision] = useState(0);
  function refreshReview() {
    setReview(undefined);
    setRevision(v => v + 1);
  }
  useEffect(() => {
    if (!prompt || prompt.closing || !isTauriRuntime() || !/Linux/.test(navigator.userAgent)) return;
    const installRoot = reviewRoot(prompt);
    if (installRoot === null) return;
    let live = true;
    const current = processReviewWindow();
    const timer = window.setTimeout(refreshReview, processReviewRefreshMs);
    const { client: app } = prompt;
    void (async () => {
      try {
        const ticket = await invokeCommand("review_linux_process_exit", { app, installRoot, ...(prompt.cleanupPlan && { cleanupPlan: prompt.cleanupPlan }) });
        if (!live) return;
        if (ticket) setReview({ prompt, ticket, current });
        else window.clearTimeout(timer);
      } catch {
        // An unavailable review cannot bypass the normal close confirmation.
        if (live) {
          window.clearTimeout(timer);
          setReview(undefined);
        }
      }
    })();
    return () => { live = false; window.clearTimeout(timer); };
  }, [prompt, revision]);
  if (!prompt) return null;

  const { client, clientName, processes, closing } = prompt;
  const { title, lead, confirmLabel, tip } = buildDialogCopy(prompt);
  const manualOnly = Boolean(prompt.cleanupPlan);
  const canReview = review?.prompt === prompt;


  return (
    <ClientConfirmation client={client} title={manualOnly ? "核对客户端退出状态" : title}
      lead={manualOnly ? `请先手动退出 ${clientName}，确认后将继续本次${prompt.actionLabel ?? "操作"}。` : lead}
      tip={manualOnly ? "仅在系统无法读取进程路径时可以人工确认。若无法确认，请取消后重新扫描。" : tip}
      busy={closing} confirmLabel={manualOnly ? "我已确认客户端已退出，继续执行" : confirmLabel}
      pendingLabel={manualOnly ? "正在核对进程…" : `正在关闭 ${clientName}…`}
      confirmDisabled={Boolean(prompt.busyKey && pending) || (manualOnly && !canReview)}
      onConfirm={async () => {
        if (manualOnly) {
          if (!canReview || (prompt.busyKey && store?.isPending(prompt.busyKey))) return;
          if (!review.current()) return refreshReview();
          markReviewed(prompt, review.ticket);
        }
        // A previous copy can still be closing. Check before the global
        // controller consumes this confirmation, including between renders.
        if (!prompt.busyKey || !store?.isPending(prompt.busyKey)) await onConfirm();
      }} onCancel={onCancel}>

      {!manualOnly && canReview && (
        <div className="stack-sm">
          <p className="text-warn">系统限制了桌面进程路径的读取。请先手动退出客户端。此选项不会结束进程。</p>
          <button type="button" className="btn" disabled={pending || closing}
            onClick={() => {
              if (prompt.busyKey && store?.isPending(prompt.busyKey)) return;
              if (!review.current()) return refreshReview();
              markReviewed(prompt, review.ticket);
              void onConfirm();
            }}>我已确认客户端已退出，继续执行</button>
        </div>
      )}
      {processes.length > 0 && (
        <div className="modal-process-box">
          <span className="modal-process-label">检测到的进程</span>
          <span className="mono">{processes.join("、")}</span>
        </div>
      )}
    </ClientConfirmation>
  );
}
