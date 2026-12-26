import { memo, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { Select } from "../../ui/Select";
import {
  DEFAULT_REPO_I18N_PACKS_MANIFEST_URL,
  buildVersionDownloadSources,
  downloadSourceLabel,
  isGitHubHostedUrl,
  resolveI18nPackRoute,
  type DownloadSourceProfile,
} from "../lifecycle/catalogSources";
import { CLIENT_DISPLAY_NAMES } from "./clientMetadata";
import { describePackSources, groupPackVersions, packSourceLabel } from "./packVersions";
import type { LocalizationController } from "./useLocalization";

export interface PackUpdaterCardProps {
  privacyMode: boolean;
  activeSource?: DownloadSourceProfile | null;
  autoRoute?: boolean;
  allSources?: DownloadSourceProfile[];
  onSelectSource?: (id: string) => void;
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
  autoRoute,
  allSources,
  onSelectSource,
  actions,
  defaultExpanded = false,
  embedded = false,
}: PackUpdaterCardProps) {
  const [showPackUpdater, setShowPackUpdater] = useState(defaultExpanded);
  const [manifestUrlInput, setManifestUrlInput] = useState(DEFAULT_REPO_I18N_PACKS_MANIFEST_URL);
  const [manifestShaInput, setManifestShaInput] = useState("");
  const { activePacks, handleRefreshActivePacks, handleSyncRemotePacks, handleClearOverridePacks } = actions;
  const sources = describePackSources(activePacks);
  const trimmedUrl = manifestUrlInput.trim();
  const { mirrorPrefix, routeLabel } = resolveI18nPackRoute(trimmedUrl, activeSource, privacyMode, {
    autoRoute,
    allSources,
  });
  const selectableRoutes = allSources ? buildVersionDownloadSources(allSources) : [];
  const selectedRouteId =
    activeSource && selectableRoutes.some((src) => src.id === activeSource.id)
      ? activeSource.id
      : selectableRoutes.find((src) => (src.mirrorPrefix ?? null) === mirrorPrefix)?.id ??
        selectableRoutes[0]?.id ??
        "";
  return (
    <section
      className={embedded ? "pack-updater-embedded" : "card card-compact"}
      aria-label="词库版本与远程更新"
    >
      <div className={`card-header ${showPackUpdater ? "" : "card-header-tight"}`}>
        <div className="row-wrap">
          <h3 className={embedded ? "extension-title m-0" : "card-title"}>中文词库更新</h3>
          <span className={`status-badge ${sources.remoteCount > 0 ? "status-accent" : "status-missing"}`}>
            {sources.label}
          </span>
          {routeLabel && <span className="inline-tip">线路：{routeLabel}</span>}
        </div>
        <div className="card-actions mt-0">
          {onSelectSource && selectableRoutes.length > 1 && isGitHubHostedUrl(trimmedUrl) && (
            <Select
              ariaLabel="选择词库下载线路"
              size="sm"
              className="catalog-platform-select"
              value={selectedRouteId}
              options={selectableRoutes.map((src, index) => ({
                value: src.id,
                label: downloadSourceLabel(src, privacyMode, index),
              }))}
              onChange={(next) => onSelectSource(next)}
            />
          )}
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
              {groupPackVersions(activePacks).map((p) => (
                <div key={p.key} className="pack-status-tile">
                  <div className="pack-status-top">
                    <strong>{CLIENT_DISPLAY_NAMES[p.app]}</strong>
                    <span className={`status-badge ${p.sourceKind === "builtin" ? "status-missing" : "status-accent"}`}>
                      {packSourceLabel(p.sourceKind)}
                    </span>
                  </div>
                  <div className="inline-tip">
                    v{p.packVersion} · {p.locales}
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
                value={privacyMode ? "" : manifestShaInput}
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
              disabled={!sources.canClear}
              title={sources.clearHint}
              onAction={() => handleClearOverridePacks()}
            >
              清除手动覆盖
            </BusyButton>
          </div>
        </div>
      )}
    </section>
  );
});
