import { useState } from "react";
import { BusyButton } from "../shared/BusyButton";
import { cancelOperation, type CancelOutcome, type OperationPhase } from "../shared/ipc";
import { useOperationReattach } from "./useOperationReattach";

const kinds: Record<string, string> = {
  "catalog-download": "下载安装包", "verify-models": "核验接口", "verify-evidence": "深度核验", "codex-archive-install": "安装便携包",
  "managed-uninstall": "卸载", "codex-portable-clone": "准备便携副本",
  "codex-sidebar-install": "安装账户侧栏", "codex-sidebar-remove": "移除账户侧栏",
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
  return <section className="banner" aria-label="操作进度">
    <div role="status">{label} · {phases[progress?.phase ?? snapshot.phase]} {percent != null && `${percent}%`}</div>
    <progress aria-label={label} value={percent} max={100} />
    {progress?.cancellable && id &&
      <BusyButton busyKey={`cancel:${id}`} className="btn" disabled={outcome !== undefined && outcome !== "failed"} onAction={cancel}>
        {outcome === "accepted" ? "已请求取消" : "取消此操作"}
      </BusyButton>}
    {outcome === "failed" && " 取消请求未送达，请重试。"}
    {outcome === "past-boundary" && " 操作已越过可取消阶段。"}
    {outcome === "not-active" && " 此操作已结束。"}
  </section>;
}

