import { useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import {
  DEFAULT_REPO_I18N_PACKS_MANIFEST_URL as DEFAULT_URL,
  resolveI18nPackRoute,
  type DownloadSourceProfile,
} from "../lifecycle/catalogSources";
import { describePackSources } from "./packVersions";
import type { LocalizationController } from "./useLocalization";

export interface PackUpdateProps {
  privacyMode: boolean;
  activeSource?: DownloadSourceProfile | null;
  autoRoute?: boolean;
  allSources?: DownloadSourceProfile[];
  actions: Pick<LocalizationController,
    "activePacks" | "handleRefreshActivePacks" | "handleSyncRemotePacks" | "handleClearOverridePacks"
  >;
}

// A dialog may sync the public default while masked. The editable card
// requires disclosure for every sync. Neither exposes a private URL or pin.
export function usePackUpdateForm(
  { privacyMode, activeSource, autoRoute, allSources, actions }: PackUpdateProps,
  surface: "card" | "dialog",
) {
  const [url, setUrl] = useState(DEFAULT_URL);
  const [pin, setPin] = useState("");
  const trimmedUrl = url.trim();
  const isDefault = trimmedUrl === DEFAULT_URL;
  const compact = surface === "card";
  const masked = privacyMode && (compact || !isDefault || activeSource?.kind === "custom");
  const sources = describePackSources(actions.activePacks);
  const { mirrorPrefix, routeLabel } = resolveI18nPackRoute(trimmedUrl, activeSource, privacyMode, {
    autoRoute, allSources,
  });
  const size = compact ? " btn-sm" : "";
  const inputSize = compact ? " verify-input-sm" : "";
  const badge = (
    <span className={`status-badge ${sources.remoteCount > 0 ? "status-accent" : "status-missing"}`}>
      {sources.label}
    </span>
  );
  const fields = <>
    {masked && <p className="inline-tip m-0">{compact
      ? "关闭隐私遮罩后可填写远程词库地址并同步。"
      : "已开启隐私遮罩，自定义地址或私有线路已隐藏。"}</p>}
    <div className={compact ? "pack-form-grid" : "stack-sm"}>
      <label className="field">
        <span className="pack-field-head">
          <span>词库清单地址（HTTPS）</span>
          {!isDefault && !privacyMode && (
            <button type="button" className="btn-link-inline" onClick={() => setUrl(DEFAULT_URL)}>
              恢复本仓默认地址
            </button>
          )}
        </span>
        <input type="url" className={`input${inputSize}`} disabled={privacyMode}
          value={masked ? "https://***" : url} placeholder={DEFAULT_URL} spellCheck={false}
          autoComplete="off" onChange={event => setUrl(event.target.value)} />
        {!compact && routeLabel && <span className="pack-route-note">
          当前线路：{routeLabel}{mirrorPrefix ? "（随顶部线路选择自动切换）" : ""}
        </span>}
      </label>
      <label className="field">
        预期清单 SHA-256（可选）
        <input type="text" className={`input mono${inputSize}`} disabled={privacyMode}
          value={privacyMode ? "" : pin} spellCheck={false} autoComplete="off"
          placeholder={compact ? "留空则逐一校验各词库 SHA-256" : "留空则按清单内各词库 SHA-256 逐一校验"}
          onChange={event => setPin(event.target.value)} />
      </label>
    </div>
  </>;
  const sync = (
    <BusyButton busyKey="packs:SyncRemote" className={`btn btn-primary${size}`}
      disabled={masked || !trimmedUrl}
      onAction={() => actions.handleSyncRemotePacks(trimmedUrl, pin.trim() || null, mirrorPrefix)}>
      下载并核验词库
    </BusyButton>
  );
  const clear = (
    <BusyButton busyKey="packs:ClearOverride" className={`btn${size}`} disabled={!sources.canClear}
      title={sources.clearHint} onAction={() => actions.handleClearOverridePacks()}>
      清除手动覆盖
    </BusyButton>
  );
  return { badge, fields, sync, clear, trimmedUrl, mirrorPrefix, routeLabel };
}
