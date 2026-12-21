import { useEffect, useId, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { isTauriRuntime } from "../../shared/ipc";
import { maskSensitive, maskUrlOrPathField } from "../../shared/privacy";
import { SHA256_RE } from "./catalogSources";
import { DeepCleanSection } from "./DeepCleanSection";
import { InstallerCatalogSection } from "./InstallerCatalogSection";
import { ManagedUninstallSection } from "./ManagedUninstallSection";
import { LifecycleController } from "./useLifecycle";

interface InstallationPageProps {
  privacyMode: boolean;
  lifecycle: LifecycleController;
}

export function CodexArchiveImportSection({
  privacyMode,
  lifecycle,
  embedded = false,
}: InstallationPageProps & { embedded?: boolean }) {
  const uid = useId();
  const [dragOver, setDragOver] = useState(false);
  const {
    busyAction = false,
    busyByClient,
    archivePath = "",
    setArchivePath,
    destRoot = "",
    setDestRoot,
    expectedSha256 = "",
    setExpectedSha256,
    autoRelocalize = true,
    setAutoRelocalize,
    acceptUnverifiedUpgrade = false,
    setAcceptUnverifiedUpgrade,
    lastInstallResult = null,
    handleImportCodexArchive,
  } = lifecycle;
  const codexBusy = busyByClient?.codex ?? busyAction;

  useEffect(() => {
    if (!isTauriRuntime() || privacyMode || codexBusy || !setArchivePath) {
      setDragOver(false);
      return;
    }
    let active = true;
    let unlisten: (() => void) | null = null;
    void import("@tauri-apps/api/webview")
      .then(({ getCurrentWebview }) =>
        getCurrentWebview().onDragDropEvent((event) => {
          if (!active) return;
          const payload = event.payload;
          if (payload.type === "enter" || payload.type === "over") {
            setDragOver(true);
          } else if (payload.type === "drop") {
            setDragOver(false);
            const match = payload.paths.find((p) => /\.(zip|msix)$/i.test(p));
            if (match) {
              setArchivePath(match);
            }
          } else {
            setDragOver(false);
          }
        }),
      )
      .then((dispose) => {
        if (active) unlisten = dispose;
        else dispose();
      })
      .catch(() => {});
    return () => {
      active = false;
      setDragOver(false);
      unlisten?.();
    };
  }, [privacyMode, codexBusy, setArchivePath]);

  const inner = (
    <div className="stack-sm">
      {!embedded && (
        <div className="verify-section-head">
          <h2 className="card-title">导入本地 Codex 安装包（.zip / .msix）</h2>
          {privacyMode ? (
            <span className="inline-tip">关闭隐私遮罩后可填写本地压缩包路径</span>
          ) : isTauriRuntime() ? (
            <span className={`status-badge ${dragOver ? "status-accent" : "status-missing"}`} role="note">
              {dragOver ? "松开鼠标填入路径" : "支持拖拽 .zip / .msix 到窗口"}
            </span>
          ) : null}
        </div>
      )}

      {embedded && !privacyMode && isTauriRuntime() && dragOver && (
        <div className="dropzone-box active" role="note">
          松开鼠标填入安装包路径
        </div>
      )}

      <div className="import-fields-grid">
        <div className="field">
          <label htmlFor={`${uid}-archive-path`}>安装包路径（.zip / .msix）</label>
          <input
            id={`${uid}-archive-path`}
            className="verify-input-sm"
            value={privacyMode ? "***" : archivePath}
            onChange={(e) => setArchivePath(e.target.value)}
            disabled={privacyMode || codexBusy}
            placeholder="D:\Downloads\codex-portable.zip"
          />
        </div>
        <div className="field">
          <label htmlFor={`${uid}-dest-root`}>安装目录（留空默认）</label>
          <input
            id={`${uid}-dest-root`}
            className="verify-input-sm"
            value={privacyMode ? "***" : destRoot}
            onChange={(e) => setDestRoot(e.target.value)}
            disabled={privacyMode || codexBusy}
            placeholder="默认可写目录"
          />
        </div>
        <div className="field">
          <label htmlFor={`${uid}-expected-sha`}>预期 SHA-256（可选）</label>
          <input
            id={`${uid}-expected-sha`}
            className="mono verify-input-sm"
            value={expectedSha256}
            onChange={(e) => setExpectedSha256(e.target.value)}
            disabled={codexBusy}
            placeholder="64 位十六进制（可留空）"
          />
        </div>
      </div>

      <div className="import-footer-row">
        <div className="import-checks">
          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={autoRelocalize}
              disabled={codexBusy}
              onChange={(e) => setAutoRelocalize(e.target.checked)}
            />
            <span>本次导入后自动重新汉化</span>
          </label>
          <label className="checkbox-row" title="需同时填写 64 位 SHA-256 方可启用">
            <input
              type="checkbox"
              checked={acceptUnverifiedUpgrade}
              disabled={codexBusy || !archivePath.trim() || !SHA256_RE.test(expectedSha256.trim())}
              onChange={(e) => setAcceptUnverifiedUpgrade(e.target.checked)}
            />
            <span>允许未签名版本作为新基准（需填 SHA-256）</span>
          </label>
        </div>

        <BusyButton
          busyKey="ImportCodexArchive"
          className="btn btn-primary btn-sm"
          disabled={codexBusy || !archivePath.trim() || privacyMode || !handleImportCodexArchive}
          onAction={() => handleImportCodexArchive?.()}
        >
          {codexBusy ? "正在导入…" : "导入并安装 Codex"}
        </BusyButton>
      </div>

      {lastInstallResult && (
        <div className="banner mt-xs" data-level="info">
          <strong>{maskSensitive(lastInstallResult.relocalizeDetail, privacyMode)}</strong>
          <div className="mono mt-xs">
            版本 {lastInstallResult.detectedVersion} · {maskUrlOrPathField(lastInstallResult.installRoot, privacyMode)}
          </div>
        </div>
      )}
    </div>
  );

  if (embedded) return <div>{inner}</div>;
  return <section className="card card-compact">{inner}</section>;
}

export function InstallationPage({ privacyMode, lifecycle }: InstallationPageProps) {
  return (
    <div className="stack-md">
      <InstallerCatalogSection privacyMode={privacyMode} lifecycle={lifecycle} />
      <DeepCleanSection privacyMode={privacyMode} lifecycle={lifecycle} />
      <ManagedUninstallSection privacyMode={privacyMode} lifecycle={lifecycle} />
      <CodexArchiveImportSection privacyMode={privacyMode} lifecycle={lifecycle} />
    </div>
  );
}
