import { memo, useState } from "react";
import { BusyButton } from "../shared/BusyButton";
import { cancelOperation, type CancelOutcome, type OperationPhase } from "../shared/ipc";
import { useOperationReattach } from "./useOperationReattach";

const kinds: Record<string, string> = {
  "catalog-fetch": "获取安装包信息",
  "catalog-download": "下载安装包",
  "verify-models": "核验接口",
  "verify-evidence": "深度核验",
  "codex-archive-install": "安装 Codex",
  "managed-uninstall": "卸载",
  "codex-portable-clone": "准备 Codex 运行目录",
  "claude-portable-clone": "准备 Claude 运行目录",
  "codex-sidebar-install": "安装账户侧栏",
  "codex-sidebar-remove": "移除账户侧栏",
  "codex-native-mcp-install": "安装 Codex 侧栏插件",
  "claude-portal-install": "安装 Claude 入口",
  "claude-portal-remove": "移除 Claude 入口",
  "antigravity-portal-install": "安装 Antigravity 底栏",
  "antigravity-portal-remove": "移除 Antigravity 底栏",
  "claude-statusline-install": "启用 Claude Code 状态栏",
  "claude-statusline-remove": "移除 Claude Code 状态栏",
  "i18n-pack-sync": "同步远程词库",
  "i18n-pack-clear": "恢复内置词库",
};

const phases: Record<OperationPhase, string> = {
  idle: "空闲",
  preparing: "准备中",
  downloading: "下载中",
  verifying: "校验中",
  applying: "应用中",
  committing: "提交中",
  finishing: "收尾中",
};

function formatTransferBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export const OperationProgressBar = memo(function OperationProgressBar() {
  const { snapshot, refresh } = useOperationReattach();
  const [cancelResult, setCancelResult] = useState<{ id: string; outcome: CancelOutcome | "failed" } | null>(null);
  if (!snapshot?.busy) return null;

  const progress = snapshot.progress;
  const id = progress?.operationId;
  const kind = progress?.operationKind ?? snapshot.operationKind;
  const label = (kind && kinds[kind]) || "当前操作";
  const total = progress?.totalBytes;
  const completed = progress?.completedBytes;
  const percent =
    total != null && total > 0 && completed != null
      ? Math.max(0, Math.min(100, Math.floor((completed / total) * 100)))
      : undefined;
  const outcome = cancelResult?.id === id ? cancelResult?.outcome : undefined;

  async function cancel() {
    if (!id) return;
    try {
      const result = await cancelOperation(id);
      setCancelResult({ id, outcome: result });
      await refresh();
    } catch {
      setCancelResult({ id, outcome: "failed" });
    }
  }

  return (
    <section className="banner" aria-label="操作进度">
      <div className="row-between">
        <div role="status" className="extension-title">
          {label} · {phases[progress?.phase ?? snapshot.phase]}
          {percent != null && ` ${percent}%`}
          {total != null && total > 0 && completed != null && (
            <span className="text-muted" style={{ marginLeft: 8, fontWeight: 400, fontSize: 12.5 }}>
              ({formatTransferBytes(completed)} / {formatTransferBytes(total)})
            </span>
          )}
        </div>
        <div className="row-wrap">
          <progress className="op-progress" aria-label={label} value={percent} max={100} />
          {progress?.cancellable && id && (
            <BusyButton
              busyKey={`cancel:${id}`}
              className="btn btn-sm"
              disabled={outcome !== undefined && outcome !== "failed"}
              onAction={cancel}
            >
              {outcome === "accepted" ? "已请求取消" : "取消此操作"}
            </BusyButton>
          )}
        </div>
      </div>
      {outcome === "failed" && <div className="mt-xs inline-tip">取消请求未能送达，请重试。</div>}
      {outcome === "past-boundary" && <div className="mt-xs inline-tip">当前操作已越过可取消阶段，请等待完成。</div>}
      {outcome === "not-active" && <div className="mt-xs inline-tip">此操作已结束。</div>}
    </section>
  );
});
