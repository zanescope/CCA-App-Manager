import { memo, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import {
  DEFAULT_REPO_I18N_PACKS_MANIFEST_URL,
  isGitHubHostedUrl,
  resolveI18nPackMirrorPrefix,
  type DownloadSourceProfile,
} from "../lifecycle/catalogSources";
import type { LocalizationController } from "./useLocalization";

export interface PackUpdaterCardProps {
  privacyMode: boolean;
  activeSource?: DownloadSourceProfile | null;
  actions: Pick<
    LocalizationController,
    "activePacks" | "handleRefreshActivePacks" | "handleSyncRemotePacks" | "handleClearOverridePacks"
  >;
  defaultExpanded?: boolean;
  embedded?: boolean;
}

export const PackUpdaterCard = memo(function PackUpdaterCard({
  privacyMode,
  activeSource,
  actions,
  defaultExpanded = false,
  embedded = false,
}: PackUpdaterCardProps) {
  const [showPackUpdater, setShowPackUpdater] = useState(defaultExpanded);
  const [manifestUrlInput, setManifestUrlInput] = useState(DEFAULT_REPO_I18N_PACKS_MANIFEST_URL);
  const [manifestShaInput, setManifestShaInput] = useState("");
  const { activePacks, handleRefreshActivePacks, handleSyncRemotePacks, handleClearOverridePacks } = actions;
  const overrideCount = activePacks?.filter((p) => p.sourceKind === "verified-override").length ?? 0;
  const trimmedUrl = manifestUrlInput.trim();
  const mirrorPrefix = resolveI18nPackMirrorPrefix(trimmedUrl, activeSource);
  const routeLabel = !trimmedUrl
    ? null
    : !isGitHubHostedUrl(trimmedUrl)
      ? "直连自定义地址"
      : mirrorPrefix && activeSource
        ? privacyMode && activeSource.kind === "custom"
          ? `${activeSource.label}（已隐藏）`
          : activeSource.label
        : "GitHub 直连";

  return (
    <section
      className={embedded ? "pack-updater-embedded" : "card card-compact"}
      aria-label="词库版本与远程更新"
    >
      <div className={`card-header ${showPackUpdater ? "" : "card-header-tight"}`}>
        <div className="row-wrap">
          <h3 className={embedded ? "extension-title m-0" : "card-title"}>中文词库更新</h3>
          <span className={`status-badge ${overrideCount > 0 ? "status-accent" : "status-missing"}`}>
            {activePacks && activePacks.length > 0
              ? overrideCount > 0
                ? `已启用 ${overrideCount} 份远程词库`
                : `内置词库 · ${activePacks.length} 个应用`
              : "内置词库"}
          </span>
          {routeLabel && <span className="inline-tip">线路：{routeLabel}</span>}
        </div>
        <div className="card-actions mt-0">
          <BusyButton
            busyKey="packs:Refresh"
            className="btn btn-sm"
            onAction={async () => {
              setShowPackUpdater(true);
              await handleRefreshActivePacks();
            }}
          >
            检查词库状态
          </BusyButton>
          {showPackUpdater && !defaultExpanded && (
            <button type="button" className="btn btn-text" onClick={() => setShowPackUpdater(false)}>
              收起
            </button>
          )}
        </div>
      </div>

      {showPackUpdater && (
        <div className="divider-top stack-sm">
          {activePacks && activePacks.length > 0 && (
            <div className="pack-status-grid">
              {activePacks.map((p) => (
                <div key={`${p.app}-${p.locale}`} className="pack-status-tile">
                  <div className="pack-status-top">
                    <strong>{p.app}</strong>
                    <span className={`status-badge ${p.sourceKind === "verified-override" ? "status-accent" : "status-missing"}`}>
                      {p.sourceKind === "verified-override" ? "远程已校验覆盖" : "内置词库"}
                    </span>
                  </div>
                  <div className="inline-tip">
                    v{p.packVersion} · {p.locale} · {p.entryCount} 条
                  </div>
                </div>
              ))}
            </div>
          )}

          {privacyMode && (
            <p className="inline-tip m-0">关闭隐私遮罩后可填写远程词库地址并同步。</p>
          )}

          <div className="pack-form-grid">
            <label className="field">
              <span className="pack-field-head">
                <span>词库清单地址（HTTPS）</span>
                {trimmedUrl !== DEFAULT_REPO_I18N_PACKS_MANIFEST_URL && !privacyMode && (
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
                className="input verify-input-sm"
                value={privacyMode ? "https://***" : manifestUrlInput}
                disabled={privacyMode}
                placeholder={DEFAULT_REPO_I18N_PACKS_MANIFEST_URL}
                onChange={(e) => setManifestUrlInput(e.target.value)}
              />
            </label>
            <label className="field">
              预期清单 SHA-256（可选）
              <input
                type="text"
                className="input mono verify-input-sm"
                value={manifestShaInput}
                disabled={privacyMode}
                placeholder="留空则逐一校验各词库 SHA-256"
                onChange={(e) => setManifestShaInput(e.target.value)}
              />
            </label>
          </div>

          <div className="card-actions mt-0">
            <BusyButton
              busyKey="packs:SyncRemote"
              className="btn btn-primary btn-sm"
              disabled={privacyMode || !trimmedUrl}
              onAction={() =>
                handleSyncRemotePacks(trimmedUrl, manifestShaInput.trim() || null, mirrorPrefix)
              }
            >
              下载并核验词库
            </BusyButton>
            <BusyButton
              busyKey="packs:ClearOverride"
              className="btn btn-sm"
              onAction={() => handleClearOverridePacks()}
            >
              恢复内置离线词库
            </BusyButton>
          </div>
        </div>
      )}
    </section>
  );
});
