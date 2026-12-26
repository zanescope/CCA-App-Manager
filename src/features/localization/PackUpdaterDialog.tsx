import { useEffect, useId, useRef, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import {
  DEFAULT_REPO_I18N_PACKS_MANIFEST_URL,
  resolveI18nPackRoute,
  type DownloadSourceProfile,
} from "../lifecycle/catalogSources";
import { CLIENT_DISPLAY_NAMES, type ClientKey } from "./clientMetadata";
import { describePackSources, groupPackVersions, packSourceLabel } from "./packVersions";
import type { LocalizationController } from "./useLocalization";

export interface PackUpdaterDialogProps {
  open: boolean;
  client: ClientKey;
  isLocalized: boolean;
  privacyMode: boolean;
  activeSource?: DownloadSourceProfile | null;
  autoRoute?: boolean;
  allSources?: DownloadSourceProfile[];
  actions: Pick<
    LocalizationController,
    "activePacks" | "handleRefreshActivePacks" | "handleSyncRemotePacks" | "handleClearOverridePacks"
    | "packLocales" | "selectPackLocale"
  >;
  onClose: () => void;
}

export function PackUpdaterDialog({
  open,
  client,
  isLocalized,
  privacyMode,
  activeSource,
  autoRoute,
  allSources,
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
  const sources = describePackSources(activePacks);

  const trimmedUrl = manifestUrlInput.trim();
  const isDefaultUrl = trimmedUrl === DEFAULT_REPO_I18N_PACKS_MANIFEST_URL;
  const { mirrorPrefix, routeLabel } = resolveI18nPackRoute(trimmedUrl, activeSource, privacyMode, {
    autoRoute,
    allSources,
  });
  const isCustomRoute = Boolean(activeSource && activeSource.kind === "custom");
  const maskUrl = privacyMode && (!isDefaultUrl || isCustomRoute);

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
            <span className={`status-badge ${sources.remoteCount > 0 ? "status-accent" : "status-missing"}`}>
              {sources.label}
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
            {clientPacks.length > 1 && (
              <label className="stack-sm">
                下次汉化语言（本次运行有效）
                <select
                  aria-label="下次汉化语言"
                  value={actions.packLocales[client]}
                  onChange={(event) => {
                    const pack = clientPacks.find((p) => p.locale === event.target.value);
                    if (pack) actions.selectPackLocale(client, pack.locale);
                  }}
                >
                  {clientPacks.map(({ locale }) => (
                    <option key={locale} value={locale}>
                      {{ "zh-CN": "简体中文", "zh-TW": "繁體中文（台灣）", "zh-HK": "繁體中文（香港）" }[locale]}
                    </option>
                  ))}
                </select>
              </label>
            )}
            {clientPacks.length > 0 ? (
              <div className="pack-dialog-summary">
                {groupPackVersions(clientPacks).map((p) => (
                  <span key={p.key}>
                    v{p.packVersion} · {p.locales} · {packSourceLabel(p.sourceKind, "内置离线")}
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
                  {mirrorPrefix ? "（随顶部线路选择自动切换）" : ""}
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
              ? "下载校验完成后，点击「··· → 重新汉化」即可应用新词库。"
              : "默认同步本仓库远端最新词库并逐一校验 SHA-256，更新后直接点击「一键汉化」生效。"}
          </p>
        </div>

        <div className="modal-actions modal-actions--split">
          <BusyButton
            busyKey="packs:ClearOverride"
            className="btn"
            disabled={!sources.canClear}
            title={sources.clearHint}
            onAction={() => handleClearOverridePacks()}
          >
            清除手动覆盖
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
