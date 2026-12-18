import { memo, useEffect, useMemo, useRef, useState } from "react";
import { BusyButton } from "../shared/BusyButton";
import { cancelOperation, type CancelOutcome, type OperationPhase } from "../shared/ipc";
import { useOperationReattach } from "./useOperationReattach";

const FAST_METADATA_DELAY_MS = 1200;
const INDETERMINATE_DELAY_MS = 450;

const kinds: Record<string, string> = {
  "catalog-fetch": "获取安装包信息",
  "catalog-download": "下载安装包",
  "catalog-download:claude": "下载 Claude",
  "catalog-download:codex": "下载 Codex",
  "catalog-download:antigravity": "下载 Antigravity",
  "installer-launch": "运行安装程序",
  "installer-launch:claude": "安装 Claude",
  "installer-launch:codex": "安装 Codex",
  "installer-launch:antigravity": "安装 Antigravity",
  "verify-models": "核验接口",
  "verify-evidence": "深度核验",
  "codex-archive-install": "安装 Codex",
  "codex-store-upgrade": "升级微软商店版 Codex",
  "managed-uninstall": "卸载",
  "codex-portable-clone": "准备 Codex 运行目录",
  "claude-portable-clone": "准备 Claude 运行目录",
  "claude-portable-sync": "同步 Claude 便携副本",
  "close-app-processes": "关闭客户端进程",
  "close-app-processes:claude": "关闭 Claude",
  "close-app-processes:codex": "关闭 Codex",
  "close-app-processes:antigravity": "关闭 Antigravity",
  "localize": "应用汉化",
  "claude-localize": "汉化 Claude",
  "codex-localize": "汉化 Codex",
  "antigravity-localize": "汉化 Antigravity",
  "restore": "还原原版界面",
  "claude-restore": "还原 Claude",
  "codex-restore": "还原 Codex",
  "antigravity-restore": "还原 Antigravity",
  "backup": "创建原版备份",
  "claude-backup": "备份 Claude",
  "codex-backup": "备份 Codex",
  "antigravity-backup": "备份 Antigravity",
  "accept-local-baseline": "接纳新版本基线",
  "deep-clean": "清理与卸载",
  "codex-sidebar-install": "安装账户侧栏",
  "codex-sidebar-remove": "移除账户侧栏",
  "codex-native-mcp-install": "安装 Codex 侧栏插件",
  "claude-portal-install": "安装 Claude 入口",
  "claude-portal-remove": "移除 Claude 入口",
  "claude-claude-portal-install": "安装 Claude 配置插件",
  "claude-claude-portal-remove": "移除 Claude 配置插件",
  "antigravity-portal-install": "安装 Antigravity 底栏",
  "antigravity-portal-remove": "移除 Antigravity 底栏",
  "antigravity-antigravity-portal-install": "安装 Antigravity 配置插件",
  "antigravity-antigravity-portal-remove": "移除 Antigravity 配置插件",
  "claude-statusline-install": "启用 Claude Code 状态栏",
  "claude-statusline-remove": "移除 Claude Code 状态栏",
  "i18n-pack-sync": "同步远程词库",
  "i18n-pack-clear": "清除手动词库覆盖",
  "connection-save": "保存接口配置",
  "connection-switch": "应用接口配置",
  "connection-recovery": "恢复接口配置",
  "antigravity-route-save": "保存网关配置",
};

const phases: Record<OperationPhase, string> = {
  idle: "空闲",
  queued: "排队中",
  preparing: "准备中",
  downloading: "下载中",
  verifying: "校验中",
  applying: "应用中",
  committing: "提交中",
  finishing: "收尾中",
};

interface ActiveDisplayOperation {
  key: string;
  id?: string;
  kind?: string;
  phase: OperationPhase;
  cancellable: boolean;
  completedBytes: number | null;
  totalBytes: number | null;
}

function formatTransferBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function getRevealDelayMs(op: ActiveDisplayOperation): number {
  if (op.phase === "queued") return 0;
  const hasActiveTransfer =
    op.totalBytes != null &&
    op.totalBytes > 0 &&
    op.completedBytes != null &&
    op.completedBytes < op.totalBytes;
  if (hasActiveTransfer) return 0;
  if (op.kind?.startsWith("close-app-processes")) return 0;
  return op.kind === "catalog-fetch" ? FAST_METADATA_DELAY_MS : INDETERMINATE_DELAY_MS;
}

export const OperationProgressBar = memo(function OperationProgressBar() {
  const { snapshot, refresh } = useOperationReattach();
  const [cancelResults, setCancelResults] = useState<Record<string, CancelOutcome | "failed">>({});
  const [revealedKeys, setRevealedKeys] = useState<Record<string, true>>({});
  const timersRef = useRef<Map<string, number>>(new Map());

  const activeOperations = useMemo<ActiveDisplayOperation[]>(() => {
    if (!snapshot?.busy) return [];
    if (snapshot.operations && snapshot.operations.length > 0) {
      return snapshot.operations.map((op) => ({
        key: op.operationId,
        id: op.operationId,
        kind: op.operationKind,
        phase: op.phase,
        cancellable: op.cancellable,
        completedBytes: op.completedBytes,
        totalBytes: op.totalBytes,
      }));
    }
    if (snapshot.progress) {
      const p = snapshot.progress;
      return [
        {
          key: p.operationId,
          id: p.operationId,
          kind: p.operationKind,
          phase: p.phase,
          cancellable: p.cancellable,
          completedBytes: p.completedBytes,
          totalBytes: p.totalBytes,
        },
      ];
    }
    return [
      {
        key: snapshot.operationKind ?? "active",
        id: undefined,
        kind: snapshot.operationKind ?? undefined,
        phase: snapshot.phase,
        cancellable: false,
        completedBytes: null,
        totalBytes: null,
      },
    ];
  }, [snapshot]);

  // Show active byte-tracked transfers right away; delay metadata fetches (e.g. catalog-fetch)
  // and indeterminate/instant cache-hit phases so fast actions never flash when the button
  // already shows an inline spinner.
  useEffect(() => {
    const activeKeySet = new Set(activeOperations.map((op) => op.key));

    for (const [key, timer] of timersRef.current.entries()) {
      if (!activeKeySet.has(key)) {
        window.clearTimeout(timer);
        timersRef.current.delete(key);
      }
    }

    setRevealedKeys((prev) => {
      let changed = false;
      const next: Record<string, true> = {};
      for (const key of Object.keys(prev)) {
        if (activeKeySet.has(key)) {
          next[key] = true;
        } else {
          changed = true;
        }
      }
      for (const op of activeOperations) {
        if (getRevealDelayMs(op) === 0 && !next[op.key]) {
          next[op.key] = true;
          changed = true;
        }
      }
      return changed ? next : prev;
    });

    setCancelResults((prev) => {
      let changed = false;
      const next: Record<string, CancelOutcome | "failed"> = {};
      for (const [id, outcome] of Object.entries(prev)) {
        if (activeKeySet.has(id)) {
          next[id] = outcome;
        } else {
          changed = true;
        }
      }
      return changed ? next : prev;
    });

    for (const op of activeOperations) {
      const delayMs = getRevealDelayMs(op);
      if (delayMs === 0) {
        const pending = timersRef.current.get(op.key);
        if (pending !== undefined) {
          window.clearTimeout(pending);
          timersRef.current.delete(op.key);
        }
        continue;
      }
      if (revealedKeys[op.key] || timersRef.current.has(op.key)) {
        continue;
      }
      const timer = window.setTimeout(() => {
        timersRef.current.delete(op.key);
        setRevealedKeys((prev) => (prev[op.key] ? prev : { ...prev, [op.key]: true }));
      }, delayMs);
      timersRef.current.set(op.key, timer);
    }
  }, [activeOperations, revealedKeys]);

  useEffect(() => {
    return () => {
      for (const timer of timersRef.current.values()) {
        window.clearTimeout(timer);
      }
      timersRef.current.clear();
    };
  }, []);

  const visibleOperations = activeOperations.filter(
    (op) => getRevealDelayMs(op) === 0 || Boolean(revealedKeys[op.key]),
  );
  if (visibleOperations.length === 0) return null;

  async function cancel(id: string) {
    try {
      const result = await cancelOperation(id);
      setCancelResults((prev) => ({ ...prev, [id]: result }));
      await refresh();
    } catch {
      setCancelResults((prev) => ({ ...prev, [id]: "failed" }));
    }
  }

  return (
    <>
      {visibleOperations.map((op) => {
        const label = (op.kind && kinds[op.kind]) || "当前操作";
        const queued = op.phase === "queued";
        const percent =
          !queued && op.totalBytes != null && op.totalBytes > 0 && op.completedBytes != null
            ? Math.max(0, Math.min(100, Math.floor((op.completedBytes / op.totalBytes) * 100)))
            : undefined;
        const outcome = op.id ? cancelResults[op.id] : undefined;

        return (
          <section
            key={op.key}
            className="banner toast-item op-progress-toast"
            data-level="info"
            aria-label="操作进度"
          >
            <div className="op-progress-head">
              <div role="status" className="op-progress-status">
                <span className="extension-title">
                  {label} · {phases[op.phase]}
                  {percent != null && ` ${percent}%`}
                </span>
                {percent != null && op.totalBytes != null && op.completedBytes != null && (
                  <span className="op-progress-bytes">
                    {formatTransferBytes(op.completedBytes)} / {formatTransferBytes(op.totalBytes)}
                  </span>
                )}
              </div>
              {op.cancellable && op.id && (
                <BusyButton
                  busyKey={`cancel:${op.id}`}
                  className="btn btn-sm op-progress-cancel"
                  disabled={outcome !== undefined && outcome !== "failed"}
                  onAction={() => cancel(op.id!)}
                >
                  {outcome === "accepted" ? "已请求取消" : queued ? "取消排队" : "取消此操作"}
                </BusyButton>
              )}
            </div>
            {queued ? (
              !outcome && <div className="inline-tip">前面的操作结束后将自动执行。</div>
            ) : (
              <progress className="op-progress" aria-label={label} value={percent} max={100} />
            )}
            {outcome === "failed" && <div className="inline-tip">取消请求未能送达，请重试。</div>}
            {outcome === "past-boundary" && (
              <div className="inline-tip">当前操作已越过可取消阶段，请等待完成。</div>
            )}
            {outcome === "not-active" && <div className="inline-tip">此操作已结束。</div>}
          </section>
        );
      })}
    </>
  );
});
