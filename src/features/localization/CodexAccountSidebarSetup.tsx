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
    <div className="extension-row extension-accent" role="group" aria-label="Codex 原侧栏账户入口" aria-busy={busy}>
      {preview ? (
        <div style={{ width: "100%", display: "flex", flexDirection: "column", gap: 8 }}>
          <p style={{ margin: 0 }}>
            <strong>{preview.action === "install" ? "安装" : "移除"}原侧栏账户入口</strong> · Codex {preview.version}
            <br />
            <span className="mono">{privacyMode ? "安装路径已隐藏" : preview.installRoot}</span>
            {preview.providerOrigin && <><br />服务商 {maskSensitive(preview.providerOrigin, privacyMode)}</>}
            {preview.balanceOrigin && (
              <><br />只读余额查询将向 {maskSensitive(preview.balanceOrigin, privacyMode)} 发送当前线路的 API Key。</>
            )}
          </p>
          <p className="brand-sub" style={{ margin: 0 }}>
            请先退出此便携副本。{preview.action === "install" ? "安装会修改应用资源和启动器，并建立版本绑定备份。" : "移除会从版本绑定备份恢复原版应用资源和启动器。"}
          </p>
          <div className="card-actions" style={{ marginTop: 2 }}>
            <button type="button" className="btn btn-primary btn-sm" onClick={() => void apply()}>
              {preview.action === "install" ? "确认安装" : "确认移除"}
            </button>
            <button type="button" className="btn btn-sm" onClick={() => setPreview(null)}>取消</button>
          </div>
        </div>
      ) : (
        <>
          <div>
            <div style={{ fontWeight: 600, fontSize: 13 }}>Codex 原侧栏账户入口</div>
            <div className="brand-sub">在便携副本中集成只读余额与线路切回入口，可随时从备份恢复</div>
          </div>
          <div className="card-actions" style={{ marginTop: 0 }}>
            <button type="button" className="btn btn-sm" disabled={busy} onClick={() => void review("install")}>
              预览安装账户侧栏
            </button>
            <button type="button" className="btn btn-ghost btn-sm" disabled={busy} onClick={() => void review("remove")}>
              预览移除账户侧栏
            </button>
          </div>
        </>
      )}
    </div>
  );
}
