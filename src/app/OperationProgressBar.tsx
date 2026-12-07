import { useState } from "react";
import { BusyButton } from "../shared/BusyButton";
import { cancelOperation, type CancelOutcome, type OperationPhase } from "../shared/ipc";
import { useOperationReattach } from "./useOperationReattach";

const kinds: Record<string, string> = {
  "catalog-fetch": "检测软件清单",
  "catalog-download": "下载安装包",
  "verify-models": "核验接口",
  "verify-evidence": "深度核验",
  "codex-archive-install": "安装便携包",
  "managed-uninstall": "卸载",
  "codex-portable-clone": "准备 Codex 便携副本",
  "claude-portable-clone": "准备 Claude 便携副本",
  "codex-sidebar-install": "安装账户侧栏",
  "codex-sidebar-remove": "移除账户侧栏",
  "codex-native-mcp-install": "部署 Codex 原生 MCP 侧栏",
  "claude-portal-install": "安装 Claude 进程内入口",
  "claude-portal-remove": "移除 Claude 进程内入口",
  "antigravity-portal-install": "安装 Antigravity 进程内底栏",
  "antigravity-portal-remove": "移除 Antigravity 进程内底栏",
  "claude-statusline-install": "配置 Claude Code 状态栏",
  "claude-statusline-remove": "移除 Claude Code 状态栏",
  "i18n-pack-sync": "同步远程词库",
  "i18n-pack-clear": "恢复内置离线词库",
};
const phases: Record<OperationPhase, string> = {
  idle: "空闲", preparing: "准备中", downloading: "下载中", verifying: "核验中",
  applying: "应用更改中", committing: "提交中", finishing: "收尾中",
};

export function OperationProgressBar() {
  const { snapshot, refresh } = useOperationReattach();
  const [cancelResult, setCancelResult] = useState<{ id: string; outcome: CancelOutcome | "failed" } | null>(null);
  if (!snapshot?.busy) return null;
  const progress = snapshot.progress;
  const id = progress?.operationId;
  const kind = progress?.operationKind ?? snapshot.operationKind;
  const label = (kind && kinds[kind]) || "当前操作";
  const total = progress?.totalBytes;
  const completed = progress?.completedBytes;
  const percent = total != null && total > 0 && completed != null
    ? Math.max(0, Math.min(100, Math.floor(completed / total * 100))) : undefined;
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
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", flexWrap: "wrap", gap: 10 }}>
        <div role="status" style={{ fontWeight: 600 }}>
          {label} · {phases[progress?.phase ?? snapshot.phase]} {percent != null && `${percent}%`}
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <progress aria-label={label} value={percent} max={100} />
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
      {outcome === "failed" && <div style={{ marginTop: 6 }}>取消请求未送达，请重试。</div>}
      {outcome === "past-boundary" && <div style={{ marginTop: 6 }}>操作已越过可取消阶段。</div>}
      {outcome === "not-active" && <div style={{ marginTop: 6 }}>此操作已结束。</div>}
    </section>
  );
}
