import { memo, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { Select } from "../../ui/Select";
import {
  buildVersionDownloadSources,
  downloadSourceLabel,
  isGitHubHostedUrl,
} from "../lifecycle/catalogSources";
import { CLIENT_DISPLAY_NAMES } from "./clientMetadata";
import { groupPackVersions, packSourceLabel } from "./packVersions";
import { usePackUpdateForm, type PackUpdateProps } from "./PackUpdateForm";

export interface PackUpdaterCardProps extends PackUpdateProps {
  onSelectSource?: (id: string) => void;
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
  const { activePacks, handleRefreshActivePacks } = actions;
  const form = usePackUpdateForm({ privacyMode, activeSource, autoRoute, allSources, actions }, "card");
  const { routeLabel, mirrorPrefix, trimmedUrl } = form;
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
          {form.badge}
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

          {form.fields}
          <div className="card-actions mt-0">{form.sync}{form.clear}</div>
        </div>
      )}
    </section>
  );
});
