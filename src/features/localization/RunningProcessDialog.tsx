import { useEffect, useId, useRef } from "react";
import { ClientBrandLogo } from "../../ui/Icons";
import type { ClientKey } from "./clientMetadata";

export type RunningProcessDialogMode = "continue" | "rescan" | "close-only";

export interface RunningProcessPrompt {
  client: ClientKey;
  clientName: string;
  installRoot: string | null;
  processes: string[];
  closing: boolean;
  backgroundOnly?: boolean;
  mode?: RunningProcessDialogMode;
  actionLabel?: string;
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
  const titleId = useId();
  const descId = useId();
  const confirmBtnRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!prompt) return;
    confirmBtnRef.current?.focus();
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !prompt.closing) {
        event.preventDefault();
        onCancel();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [prompt, onCancel]);

  if (!prompt) return null;

  const { client, clientName, processes, closing } = prompt;
  const { title, lead, confirmLabel, tip } = buildDialogCopy(prompt);

  return (
    <div
      className="modal-backdrop"
      onClick={(event) => {
        if (event.target === event.currentTarget && !closing) {
          onCancel();
        }
      }}
    >
      <div
        className="modal-dialog"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={descId}
      >
        <div className="modal-header">
          <div className="modal-title-group">
            <span className="modal-emblem" aria-hidden="true">
              <ClientBrandLogo client={client} size={18} />
            </span>
            <h2 id={titleId} className="modal-title">
              {title}
            </h2>
          </div>
          <button
            type="button"
            className="notice-dismiss"
            disabled={closing}
            onClick={onCancel}
            aria-label="关闭对话框"
          >
            ×
          </button>
        </div>

        <div id={descId} className="modal-body">
          <p className="modal-lead">{lead}</p>

          {processes.length > 0 && (
            <div className="modal-process-box">
              <span className="modal-process-label">检测到的进程</span>
              <span className="mono">{processes.join("、")}</span>
            </div>
          )}

          <p className="inline-tip m-0">{tip}</p>
        </div>

        <div className="modal-actions">
          <button
            type="button"
            className="btn"
            disabled={closing}
            onClick={onCancel}
          >
            取消
          </button>
          <button
            ref={confirmBtnRef}
            type="button"
            className="btn btn-primary"
            disabled={closing}
            aria-busy={closing}
            onClick={() => void onConfirm()}
          >
            {closing && <span className="btn-spinner" aria-hidden="true" />}
            {closing ? `正在关闭 ${clientName}…` : confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}
