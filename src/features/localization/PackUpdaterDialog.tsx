import { useEffect, useId, useRef, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import {
  DEFAULT_REPO_I18N_PACKS_MANIFEST_URL,
  isGitHubHostedUrl,
  resolveI18nPackMirrorPrefix,
  type DownloadSourceProfile,
} from "../lifecycle/catalogSources";
import { CLIENT_DISPLAY_NAMES, type ClientKey } from "./clientMetadata";
import type { LocalizationController } from "./useLocalization";

export interface PackUpdaterDialogProps {
  open: boolean;
  client: ClientKey;
  isLocalized: boolean;
  privacyMode: boolean;
  activeSource?: DownloadSourceProfile | null;
  actions: Pick<
    LocalizationController,
    "activePacks" | "handleRefreshActivePacks" | "handleSyncRemotePacks" | "handleClearOverridePacks"
  >;
  onClose: () => void;
}

export function PackUpdaterDialog({
  open,
  client,
  isLocalized,
  privacyMode,
  activeSource,
  actions,
  onClose,
}: PackUpdaterDialogProps) {
  const titleId = useId();
  const descId = useId();
  const [manifestUrlInput, setManifestUrlInput] = useState(DEFAULT_REPO_I18N_PACKS_MANIFEST_URL);
  const [manifestShaInput, setManifestShaInput] = useState("");
  const { activePacks, handleRefreshActivePacks, handleSyncRemotePacks, handleClearOverridePacks } = actions;
  const refreshRef = useRef(handleRefreshActivePacks);
  refreshRef.current = handleRefreshActivePacks;
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

  useEffect(() => {
    if (!open) return;
    void refreshRef.current();
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        closeRef.current();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [open]);

  if (!open) return null;

  const clientName = CLIENT_DISPLAY_NAMES[client];
  const clientPacks = (activePacks ?? []).filter((p) => p.app.toLowerCase() === client);
  const overrideCount = (activePacks ?? []).filter((p) => p.sourceKind === "verified-override").length;

  const trimmedUrl = manifestUrlInput.trim();
  const isDefaultUrl = trimmedUrl === DEFAULT_REPO_I18N_PACKS_MANIFEST_URL;
  const mirrorPrefix = resolveI18nPackMirrorPrefix(trimmedUrl, activeSource);
  const isCustomRoute = Boolean(activeSource && activeSource.kind === "custom");
  const maskUrl = privacyMode && (!isDefaultUrl || isCustomRoute);

  const routeLabel = !trimmedUrl
    ? null
    : !isGitHubHostedUrl(trimmedUrl)
      ? "直连自定义地址"
      : mirrorPrefix && activeSource
        ? privacyMode && isCustomRoute
          ? `${activeSource.label}（已隐藏）`
          : activeSource.label
        : "GitHub 直连";

  return (
    <div
      className="modal-backdrop"
      onClick={(event) => {
        if (event.target === event.currentTarget) {
          onClose();
        }
      }}
    >
      <div
        className="modal-dialog pack-updater-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={descId}
      >
        <div className="modal-header">
          <div className="modal-title-group">
            <h2 id={titleId} className="modal-title">
              更新中文词库
            </h2>
            <span className={`status-badge ${overrideCount > 0 ? "status-accent" : "status-missing"}`}>
              {overrideCount > 0 ? `已启用 ${overrideCount} 份远程词库` : "当前使用内置词库"}
            </span>
          </div>
          <button
            type="button"
            className="notice-dismiss"
            onClick={onClose}
            aria-label="关闭对话框"
          >
            ×
          </button>
        </div>

        <div id={descId} className="modal-body">
          <div className="modal-process-box">
            <span className="modal-process-label">{clientName} 当前词库</span>
            {clientPacks.length > 0 ? (
              <div className="pack-dialog-summary">
                {clientPacks.map((p) => (
                  <span key={`${p.app}-${p.locale}`}>
                    v{p.packVersion}（{p.locale} · {p.entryCount} 条 ·{" "}
                    {p.sourceKind === "verified-override" ? "远程已校验覆盖" : "内置离线"}）
                  </span>
                ))}
              </div>
            ) : (
              <span>正在读取当前词库版本…</span>
            )}
          </div>

          {maskUrl && (
            <p className="inline-tip m-0">已开启隐私遮罩，自定义地址或私有线路已隐藏。</p>
          )}

          <div className="stack-sm">
            <label className="field">
              <span className="pack-field-head">
                <span>词库清单地址（HTTPS）</span>
                {!isDefaultUrl && !privacyMode && (
                  <button
                    type="button"
                    className="btn-link-inline"
                    onClick={() => setManifestUrlInput(DEFAULT_REPO_I18N_PACKS_MANIFEST_URL)}
                  >
                    恢复本仓默认地址
                  </button>
                )}
              </span>
              <input
                type="url"
                className="input"
                value={maskUrl ? "https://***" : manifestUrlInput}
                disabled={privacyMode}
                placeholder={DEFAULT_REPO_I18N_PACKS_MANIFEST_URL}
                spellCheck={false}
                autoComplete="off"
                onChange={(e) => setManifestUrlInput(e.target.value)}
              />
              {routeLabel && (
                <span className="pack-route-note">
                  当前线路：{routeLabel}
                  {mirrorPrefix ? "（随顶部「切换线路」自动切换）" : ""}
                </span>
              )}
            </label>
            <label className="field">
              预期清单 SHA-256（可选）
              <input
                type="text"
                className="input mono"
                value={privacyMode ? "" : manifestShaInput}
                disabled={privacyMode}
                placeholder="留空则按清单内各词库 SHA-256 逐一校验"
                spellCheck={false}
                autoComplete="off"
                onChange={(e) => setManifestShaInput(e.target.value)}
              />
            </label>
          </div>

          <p className="inline-tip m-0">
            {isLocalized
              ? "下载校验完成后，点击第 2 步「··· → 重新汉化」即可应用新词库。"
              : "默认同步本仓库远端最新词库并逐一校验 SHA-256，更新后直接点击「一键汉化」生效。"}
          </p>
        </div>

        <div className="modal-actions modal-actions--split">
          <BusyButton
            busyKey="packs:ClearOverride"
            className="btn"
            disabled={overrideCount === 0}
            title={overrideCount === 0 ? "当前已在使用内置离线词库" : "清除远程覆盖并恢复内置词库"}
            onAction={() => handleClearOverridePacks()}
          >
            恢复内置词库
          </BusyButton>
          <div className="modal-actions-end">
            <button type="button" className="btn" onClick={onClose}>
              关闭
            </button>
            <BusyButton
              busyKey="packs:SyncRemote"
              className="btn btn-primary"
              disabled={maskUrl || !trimmedUrl}
              onAction={() =>
                handleSyncRemotePacks(trimmedUrl, manifestShaInput.trim() || null, mirrorPrefix)
              }
            >
              下载并核验词库
            </BusyButton>
          </div>
        </div>
      </div>
    </div>
  );
}
