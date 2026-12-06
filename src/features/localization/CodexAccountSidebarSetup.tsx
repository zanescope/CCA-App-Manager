import { useState } from "react";
import type { CodexAccountSidebarAction, CodexAccountSidebarPreview } from "../../shared/ipc";
import { maskSensitive } from "../../shared/privacy";
import type { LocalizationController } from "./useLocalization";

interface Props {
  asarPath: string;
  privacyMode: boolean;
  actions: Pick<LocalizationController, "handlePreviewCodexAccountSidebar" | "handleApplyCodexAccountSidebar">;
}

export function CodexAccountSidebarSetup({ asarPath, privacyMode, actions }: Props) {
  const [busy, setBusy] = useState(false);
  const [preview, setPreview] = useState<CodexAccountSidebarPreview | null>(null);

  async function review(action: CodexAccountSidebarAction) {
    setBusy(true);
    try {
      setPreview(await actions.handlePreviewCodexAccountSidebar(asarPath, action));
    } finally {
      setBusy(false);
    }
  }

  async function apply() {
    if (!preview) return;
    setBusy(true);
    setPreview(null);
    try {
      await actions.handleApplyCodexAccountSidebar(asarPath, preview);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="note-box" role="group" aria-label="Codex 原侧栏账户入口" aria-busy={busy}>
      {preview ? (
        <>
          <p>
            {preview.action === "install" ? "安装" : "移除"}原侧栏账户入口 · Codex {preview.version}
            <br />
            {privacyMode ? "安装路径已隐藏" : preview.installRoot}
            {preview.providerOrigin && <><br />服务商 {maskSensitive(preview.providerOrigin, privacyMode)}</>}
            {preview.balanceOrigin && (
              <><br />只读余额查询将向 {maskSensitive(preview.balanceOrigin, privacyMode)} 发送当前线路的 API Key。</>
            )}
          </p>
          <p>请先退出此便携副本。{preview.action === "install" ? "安装会修改应用资源和启动器，并建立版本绑定备份。" : "移除会从版本绑定备份恢复原版应用资源和启动器。"}</p>
          <div className="card-actions">
            <button type="button" className="btn btn-primary" onClick={() => void apply()}>
              {preview.action === "install" ? "确认安装" : "确认移除"}
            </button>
            <button type="button" className="btn" onClick={() => setPreview(null)}>取消</button>
          </div>
        </>
      ) : (
        <div className="card-actions">
          <button type="button" className="btn" disabled={busy} onClick={() => void review("install")}>
            预览安装账户侧栏
          </button>
          <button type="button" className="btn" disabled={busy} onClick={() => void review("remove")}>
            预览移除账户侧栏
          </button>
        </div>
      )}
    </div>
  );
}
