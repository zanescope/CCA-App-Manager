import { useEffect, useState } from "react";
import { cancelOperation, getOperationSnapshot, listenOperationProgress, type OperationProgress } from "../shared/ipc";

const labels: Record<string, string> = {
  "catalog-download": "下载安装包", "verify-models": "核验接口", "codex-archive-install": "安装预检",
  "managed-uninstall": "卸载预检", "codex-portable-clone": "准备便携副本",
};

export function OperationCancellation() {
  const [active, setActive] = useState<OperationProgress | null>(null);
  const [failedId, setFailedId] = useState<string | null>(null);
  useEffect(() => {
    let mounted = true;
    let generation = 0;
    let unlisten: (() => void) | undefined;
    async function refresh() {
      const request = ++generation;
      try {
        const snapshot = await getOperationSnapshot();
        if (mounted && request === generation) setActive(snapshot.progress ?? null);
      } catch {
        if (mounted && request === generation) setActive(null);
      }
    }
    void listenOperationProgress(() => { void refresh(); }).then((stop) => {
      if (!mounted) { stop(); return; }
      unlisten = stop;
      void refresh();
    }).catch(() => { if (mounted) void refresh(); });
    return () => { mounted = false; unlisten?.(); };
  }, []);

  if (!active?.cancellable) return null;
  const id = active.operationId;
  async function cancel() {
    try {
      await cancelOperation(id);
      setFailedId(null);
      setActive((current) => current?.operationId === id ? null : current);
    } catch {
      setFailedId(id);
    }
  }
  return <div className="banner" role="status">
    {labels[active.operationKind] ?? "准备操作"}
    {active.totalBytes != null && active.totalBytes > 0 && active.completedBytes != null
      ? ` · ${Math.floor(active.completedBytes / active.totalBytes * 100)}%` : ""}
    {" "}<button type="button" className="btn" onClick={() => void cancel()}>取消此操作</button>
    {failedId === id && " 取消请求未送达，请重试。"}
  </div>;
}
