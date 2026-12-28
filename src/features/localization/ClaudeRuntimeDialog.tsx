import { compareVersions } from "../lifecycle/clientUpdates";
import { useId } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { parseStatusBanner } from "../../shared/errorCopy";
import { ModalDialog } from "../../ui/ModalDialog";
import type { ClaudeRuntimeMode } from "../lifecycle/useClaudeRuntime";

export interface ClaudeRuntimeDialogProps {
  open: boolean;
  privacyMode?: boolean;
  busy: boolean;
  activeCopyLabel?: string | null;
  activeVersion?: string | null;
  catalogDesktopVersion?: string | null;
  lastNotice?: string | null;
  onRun: (mode: ClaudeRuntimeMode) => Promise<void>;
  onClose: () => void;
}

export function ClaudeRuntimeDialog({
  open,
  privacyMode = false,
  busy,
  activeCopyLabel,
  activeVersion,
  catalogDesktopVersion,
  lastNotice,
  onRun,
  onClose,
}: ClaudeRuntimeDialogProps) {
  const descId = useId();
  if (!open) return null;

  const parsedNotice = lastNotice ? parseStatusBanner(lastNotice) : null;
  const copySummary = [activeCopyLabel, activeVersion ? `v${activeVersion}` : null]
    .filter(Boolean)
    .join(" · ");

  return (
    <ModalDialog
      title="Claude Code 组件"
      descriptionId={descId}
      closable={!busy}
      onClose={onClose}
      actions={
        <button type="button" className="btn" disabled={busy} onClick={onClose}>
          关闭
        </button>
      }
    >
      <div id={descId} className="stack-sm">
        <p className="modal-lead m-0">
          为当前选中的 Claude 桌面端{copySummary ? `（${copySummary}）` : ""}预装顶部「Code」模式所需的内置引擎，避免首次进入 Code 模式时卡在海外下载。
          <span className="inline-tip">（与终端独立使用的 Claude Code CLI 互不影响）</span>
        </p>

        {activeVersion && catalogDesktopVersion && (compareVersions(catalogDesktopVersion, activeVersion) ?? 0) > 0 && (
          <div className="inline-tip text-warn" role="status">
            当前副本为 v{activeVersion}，下载源最新清单为 v{catalogDesktopVersion}；若旧版组件直连官方源较慢，可先将当前副本更新或切换到新版。
          </div>
        )}

        <div className="modal-process-box stack-sm">
          <div className="row-between">
            <span className="modal-process-label">常规安装（推荐，本机联网或已缓存时使用）</span>
            <span className="status-badge status-ok">首选</span>
          </div>
          <p className="inline-tip m-0">
            自动识别并直接安装当前 Claude 桌面端绑定的官方签名组件（优先复用本机缓存或镜像加速）。安装完成后无需再运行其他安装程序，打开 Claude 也不会弹出安装提示——直接在 Claude 顶部切换到「Code」模式选择文件夹即可使用（若 Claude 已在后台运行，请先从系统右下角托盘退出再重开）。
          </p>
          <div className="card-actions mt-0">
            <BusyButton
              busyKey="claude:Runtime:prepare"
              className="btn btn-primary btn-sm"
              disabled={busy}
              onAction={() => onRun("prepare")}
            >
              一键检测并安装
            </BusyButton>
          </div>
        </div>

        <details className="modal-process-box">
          <summary style={{ cursor: "pointer", fontWeight: 600 }}>
            给另一台无网电脑离线安装（两步迁移）
          </summary>
          <div className="stack-sm" style={{ marginTop: "10px" }}>
            <div className="row-between">
              <div className="flex-1-min">
                <strong>第 1 步 · 在有网电脑导出</strong>
                <div className="inline-tip">
                  下载当前版本配套的组件与官方签名文件，在系统「下载」目录生成 <span className="mono">Claude-Code-…</span> 文件夹。
                </div>
              </div>
              <BusyButton
                busyKey="claude:Runtime:export"
                className="btn btn-sm"
                disabled={busy}
                onAction={() => onRun("export")}
              >
                导出离线包
              </BusyButton>
            </div>

            <div className="row-between">
              <div className="flex-1-min">
                <strong>第 2 步 · 在无网电脑导入</strong>
                <div className="inline-tip">
                  将整个 <span className="mono">Claude-Code-…</span> 文件夹复制到目标电脑的系统「下载」目录后点击此处，全程不联网完成部署。
                </div>
              </div>
              <BusyButton
                busyKey="claude:Runtime:offline"
                className="btn btn-sm"
                disabled={busy}
                onAction={() => onRun("offline")}
              >
                从本地离线包安装
              </BusyButton>
            </div>
          </div>
        </details>

        {parsedNotice && (
          <div
            className="modal-process-box"
            role={parsedNotice.isError ? "alert" : "status"}
          >
            <div className={parsedNotice.isError ? "text-warn" : "text-ok"}>
              <strong>{privacyMode
                ? parsedNotice.isError ? "组件操作未完成。隐私模式下已隐藏诊断详情。" : "隐私模式下已隐藏组件操作详情。"
                : parsedNotice.primary}</strong>
            </div>
            {!privacyMode && parsedNotice.detail && (
              <div className="inline-tip mono" style={{ marginTop: "4px", wordBreak: "break-word" }}>
                {parsedNotice.detail}
              </div>
            )}
          </div>
        )}
      </div>
    </ModalDialog>
  );
}
