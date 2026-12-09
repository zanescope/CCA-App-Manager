import { useState, type RefObject } from "react";
import type { CodexAccountSidebarAction, CodexAccountSidebarPreview } from "../../shared/ipc";
import { maskSensitive } from "../../shared/privacy";
import type { LocalizationController } from "./useLocalization";

interface Props {
  asarPath: string;
  privacyMode: boolean;
  actions: Pick<LocalizationController, "handlePreviewCodexAccountSidebar" | "handleApplyCodexAccountSidebar">;
  titleRef?: RefObject<HTMLDivElement | null>;
}

export function CodexAccountSidebarSetup({ asarPath, privacyMode, actions, titleRef }: Props) {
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
        <div className="stack-xs full-width">
          <p className="m-0">
            <strong>{preview.action === "install" ? "安装" : "移除"}原侧栏账户入口</strong> · Codex {preview.version}
            <br />
            <span className="mono">{privacyMode ? "安装路径已隐藏" : preview.installRoot}</span>
            {preview.providerOrigin && (
              <>
                <br />
                服务商 {maskSensitive(preview.providerOrigin, privacyMode)}
              </>
            )}
            {preview.balanceOrigin && (
              <>
                <br />
                余额查询将向 {maskSensitive(preview.balanceOrigin, privacyMode)} 发送当前线路 API Key。
              </>
            )}
          </p>
          <p className="inline-tip m-0">请先退出 Codex 后再确认。</p>
          <div className="card-actions mt-xxs">
            <button type="button" className="btn btn-primary btn-sm" onClick={() => void apply()}>
              {preview.action === "install" ? "确认安装" : "确认移除"}
            </button>
            <button type="button" className="btn btn-sm" onClick={() => setPreview(null)}>
              取消
            </button>
          </div>
        </div>
      ) : (
        <>
          <div>
            <div className="extension-title" tabIndex={-1} ref={titleRef}>
              Codex 原侧栏账户入口
            </div>
            <div className="inline-tip">在 Codex 侧栏查看余额与切回官方线路</div>
          </div>
          <div className="card-actions mt-0">
            <button type="button" className="btn btn-sm" disabled={busy} onClick={() => void review("install")}>
              预览安装账户侧栏
            </button>
            <button type="button" className="btn btn-text" disabled={busy} onClick={() => void review("remove")}>
              预览移除账户侧栏
            </button>
          </div>
        </>
      )}
    </div>
  );
}
