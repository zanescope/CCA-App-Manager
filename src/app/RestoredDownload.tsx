import { useState } from "react";
import { formatBytes } from "../shared/format";
import { CLIENT_DISPLAY_NAMES } from "../features/localization/clientMetadata";
import { activeInstallation, installationKey } from "../features/lifecycle/activeInstallation";
import { clientKeyForAppId } from "../features/lifecycle/clientUpdates";
import type { PausedTask } from "../features/lifecycle/useDownloadTasks";
import type { LifecycleController } from "../features/lifecycle/useLifecycle";

export type DownloadTaskActions = LifecycleController["downloadTasks"];

export function RestoredDownload({ downloads, task }: { downloads: DownloadTaskActions; task: PausedTask }) {
  const [pending, setPending] = useState(false);
  const [error, setError] = useState(false);
  const [clear, setClear] = useState(false);
  const client = clientKeyForAppId(task.id);
  if (!client) return null;
  const { scan, scanning, isClientBusy } = downloads;
  const current = installationKey(scan, client);
  const changed = task.mode && scan && task.installation !== current;
  const restriction = downloads.resumeRestriction(task);
  const mode = task.mode === "portable" ? "便携版" : task.mode ? client === "claude" ? "官网安装版" : "系统版" : "仅下载";
  const label = CLIENT_DISPLAY_NAMES[client] + " v" + task.version.replace(/^v/, "");
  const percent = task.bytes == null ? undefined : Math.min(100, Math.floor(100 * task.bytes / task.sizeBytes));
  const busy = pending || isClientBusy(client) || (task.bytes == null && !task.unavailable);
  const action = (title: string, run: () => Promise<void>, primary = false, disabled = false) => (
    <button type="button" className={"btn btn-sm" + (primary ? " btn-primary" : "")} disabled={busy || disabled}
      onClick={async () => {
        setPending(true);
        setError(false);
        try { await run(); } catch { setError(true); }
        finally { setPending(false); setClear(false); }
      }}>{title}</button>
  );
  return (
    <section className="banner toast-item op-progress-toast" data-level="info" aria-label={label + " 下载任务"}>
      <div className="op-progress-status">
        <span className="extension-title">{label} · {task.unavailable ? "待核对" : "已暂停"}
          {percent != null && !task.unavailable && " " + percent + "%"}</span>
        <span className="op-progress-bytes">{mode} · {task.platform} · {task.bytes == null ? "正在读取进度" :
          formatBytes(task.bytes) + " / " + formatBytes(task.sizeBytes)}</span>
      </div>
      <progress className="op-progress" aria-label={label} max={100} value={percent} />
      <div className="op-download-controls">
        {error && <div className="inline-tip text-warn" role="alert">操作失败，已保留任务，请重试。</div>}
        {clear ? <div className="inline-tip text-warn">清除这项任务和已下载的部分文件？</div> :
          task.unavailable ? <div className="inline-tip">无法确认进度，请检查文件或稍后重试。</div> :
          restriction ? <div className="inline-tip text-warn">{restriction}</div> :
          changed ? <div className="inline-tip text-warn">安装目标已变化。当前选择为{activeInstallation(scan, client)?.label ?? mode}，请确认后再安装。</div> :
          task.mode && <div className="inline-tip">继续后将校验安装包并安装到{mode}。</div>}
        <div className="card-actions mt-0">
          {clear ? <>
            <button className="btn btn-sm" disabled={busy} onClick={() => setClear(false)}>返回</button>
            {action("确认清除", () => downloads.discard(task))}
          </> : <>
            {task.bytes != null && <button type="button" className="btn btn-sm" disabled={busy} onClick={() => setClear(true)}>取消并清除</button>}
            {task.unavailable ? action("重新读取", () => downloads.refresh(task), true) : <>
              {task.mode && action("仅下载", () => downloads.resumeDownload(task, true), Boolean(restriction), scanning || !scan)}
              {!restriction && action(changed ? "确认继续并安装" : "继续下载",
                () => downloads.resumeDownload(task, false, changed ? current : undefined), true, scanning || !scan || task.bytes == null)}
            </>}
          </>}
        </div>
      </div>
    </section>
  );
}
