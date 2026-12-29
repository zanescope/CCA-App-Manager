import { memo, useEffect, useMemo, useRef, useState } from "react";
import { BusyButton } from "../shared/BusyButton";
import { formatBytes } from "../shared/format";
import { controlCatalogDownload, type DownloadControl, cancelOperation, type CancelOutcome, type OperationPhase } from "../shared/ipc";
import { taskKey } from "../features/lifecycle/useDownloadTasks";
import { RestoredDownload, type DownloadTaskActions } from "./RestoredDownload";
import { useOperationReattach } from "./useOperationReattach";

const FAST_METADATA_DELAY_MS = 1200;
const INDETERMINATE_DELAY_MS = 450;

const kinds: Record<string, string> = {
  "audit-clear": "清空审计日志",
  "claude-session-repair": "修复 Claude 会话",
  "downgrade-prepare": "准备版本回退",
  "create-downgrade-snapshot": "创建回退快照",
  "restore-downgrade-snapshot": "还原回退快照",
  "delete-downgrade-snapshot": "删除回退快照",
  "macos-install-confirm": "确认 macOS 安装结果",
  "codex-publish-recovery": "恢复 Codex 安装",
  "claude-publish-recovery": "恢复 Claude 安装",
  "antigravity-publish-recovery": "恢复 Antigravity 安装",
  "codex-provenance-backfill": "补录 Codex 安装来源",
  "codex-shared-wal-recovery": "恢复 Codex 共享配置",
  "uninstall-marker-finalize": "完成卸载登记",
  "install-wal-finalize": "完成安装事务",
  "codex-install-wal-finalize": "完成 Codex 安装事务",
  "claude-install-wal-finalize": "完成 Claude 安装事务",
  "antigravity-install-wal-finalize": "完成 Antigravity 安装事务",
  "portable-install-wal-finalize": "完成便携版安装事务",
  "claude-portable-wal-finalize": "完成 Claude 便携版安装事务",
  "uninstall-install-wal-finalize": "核对卸载前的安装事务",
  "codex-shared-wal-finalize": "完成 Codex 共享配置事务",
  "安装 Antigravity App 插件": "安装 Antigravity App 插件",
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
  "codex-store-upgrade": "安装 Codex 官方离线包",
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
  "manager-update-check": "检查管理器更新",
  "manager-update-download": "下载管理器安装包",
  "manager-update-launch": "启动管理器安装程序",
  "connection-import": "导入接口配置",
  "connection-delete": "删除接口配置",
  "connection-draft-retirement": "核对门户草稿",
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
  downloadState?: string;
  revision?: number;
  cancellable: boolean;
  completedBytes: number | null;
  totalBytes: number | null;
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

const transferLabels: Record<string, string> = {
  connecting: "连接中", receiving: "下载中", paused: "已暂停",
  resuming: "正在尝试续传", continued: "正在续传", switching: "切换线路，尝试续传",
  "confirm-switch": "进度已保留", "confirm-restart": "进度已保留",
  retry: "连接中断", restarting: "重新下载中", changing: "处理中", verifying: "校验中",
};

function TransferControls({ op, refresh }: { op: ActiveDisplayOperation; refresh: () => Promise<void> }) {
  const [error, setError] = useState(false);
  const [pending, setPending] = useState(false);
  const state = op.downloadState;
  if (!op.id || !op.cancellable || !state || state === "changing" || state === "verifying") return null;
  const control = (action: DownloadControl, title: string, primary = false) => (
    <button type="button" className={`btn btn-sm${primary ? " btn-primary" : ""}`} disabled={pending}
      onClick={async () => {
        setPending(true);
        setError(false);
        try {
          if (!await controlCatalogDownload(op.id!, action, op.revision ?? 0)) setError(true);
          await refresh();
        } catch { setError(true); }
        finally { setPending(false); }
      }}>{title}</button>
  );
  const restart = state === "confirm-restart";
  const switching = state === "confirm-switch";
  const waiting = state === "paused" || state === "retry";
  const message = restart ? "所有可用线路均不支持续传。重新下载将清除已有进度，从 0% 开始。"
    : switching ? "指定线路暂时无法续传。是否尝试同一安装包的其他线路？仅本次生效。"
    : state === "retry" ? "部分线路暂时无法连接，已保留进度。请检查网络后重试。"
    : state === "paused" ? "继续下载时将从已保存的位置尝试续传。" : null;
  return (
    <div className="op-download-controls" role={restart || switching ? "group" : undefined}
      aria-label={restart ? "确认重新下载" : switching ? "确认切换线路" : undefined}>
      {message && <div role="status" className={restart ? "inline-tip text-warn" : "inline-tip"}>{message}</div>}
      <div className="card-actions mt-0">
        {(restart || switching || waiting) && control("keep", "保留进度并停止")}
        {restart ? control("restart", "从头重新下载") :
          switching ? control("try-others", "尝试其他线路", true) :
          waiting ? control("resume", "继续下载", true) : control("pause", "暂停下载")}
      </div>
      {error && <div className="inline-tip" role="alert">下载状态已变化，请核对进度后重试。</div>}
    </div>
  );
}

export const OperationProgressBar = memo(function OperationProgressBar({ downloads }: { downloads?: DownloadTaskActions }) {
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
        revision: op.revision,
        downloadState: op.downloadState,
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
          revision: p.revision,
          downloadState: p.downloadState,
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
  const [collapsed, setCollapsed] = useState(false);
  // Idle cards cover the version dialog's actions on the default Windows window.
  // Keep running transfers and their cancel/retry prompts accessible.
  const restored = downloads?.versionPickerOpen ? undefined : downloads;
  const count = (restored?.paused.length ?? 0) + visibleOperations.filter(op => op.downloadState).length;
  const needsChoice = visibleOperations.some(op => op.downloadState?.startsWith("confirm-") || op.downloadState === "retry");
  useEffect(() => {
    if (!count || needsChoice) setCollapsed(false);
  }, [count, needsChoice]);
  if (!count && !visibleOperations.length) return null;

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
      {count > 0 && (
        <button type="button" className="btn btn-sm op-tasks-toggle" aria-expanded={!collapsed}
          onClick={() => setCollapsed(previous => !previous)}>
          {collapsed ? "展开" : "收起"}下载任务（{count}）
        </button>
      )}
      {!collapsed && restored?.paused.map(task => (
        <RestoredDownload key={taskKey(task)} downloads={restored} task={task} />
      ))}
      {visibleOperations.map((op) => {
        if (collapsed && op.downloadState) return null;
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
            data-level={op.downloadState === "confirm-restart" ? "warning" : "info"}
            aria-label="操作进度"
          >
            <div className="op-progress-head">
              <div role="status" className="op-progress-status">
                <span className="extension-title">
                  {label} · {(op.downloadState && transferLabels[op.downloadState]) || phases[op.phase]}
                  {percent != null && ` ${percent}%`}
                </span>
                {percent != null && op.totalBytes != null && op.completedBytes != null && (
                  <span className="op-progress-bytes">
                    {formatBytes(op.completedBytes)} / {formatBytes(op.totalBytes)}
                  </span>
                )}
              </div>
              {op.cancellable && op.id && !op.downloadState?.startsWith("confirm-") && op.downloadState !== "retry" && (
                <BusyButton
                  busyKey={`cancel:${op.id}`}
                  className="btn btn-sm op-progress-cancel"
                  disabled={outcome !== undefined && outcome !== "failed"}
                  onAction={() => cancel(op.id!)}
                >
                  {outcome === "accepted" ? "已请求取消" : queued ? "取消排队" : op.downloadState ? "取消并清除" : "取消此操作"}
                </BusyButton>
              )}
            </div>
            {queued ? (
              !outcome && <div className="inline-tip">前面的操作结束后将自动执行。</div>
            ) : (
              <progress className="op-progress" aria-label={label} value={percent} max={100} />
            )}
            {op.downloadState && (!outcome || outcome === "failed") && <TransferControls key={op.key} op={op} refresh={refresh} />}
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
