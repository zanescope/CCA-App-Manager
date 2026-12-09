import { memo } from "react";
import { useFlavor } from "./FlavorContext";
import { BusyButton } from "../shared/BusyButton";
import { openRepositoryUrl, REPOSITORY_URL } from "../shared/ipc";
import { EyeIcon, EyeOffIcon, GitHubIcon, MoonIcon, RefreshIcon, SunIcon } from "../ui/Icons";
import type { ThemeMode } from "../ui/usePreferences";
import { TabKey, WorkbenchNavigation } from "./WorkbenchNavigation";

export interface PrivacyControl {
  hidden: boolean;
  label: string;
  disabled: boolean;
  onClick: () => void;
}

interface WorkbenchHeaderProps {
  privacy?: PrivacyControl;
  scanning: boolean;
  onRescan: () => Promise<void>;
  tab?: TabKey;
  setTab?: (tab: TabKey) => void;
  updateCount?: number;
  portalLabel?: string;
  theme?: ThemeMode;
  onToggleTheme?: () => void;
  wide?: boolean;
}

export const WorkbenchHeader = memo(function WorkbenchHeader({
  privacy,
  scanning,
  onRescan,
  tab,
  setTab,
  updateCount = 0,
  portalLabel,
  theme = "light",
  onToggleTheme,
  wide = false,
}: WorkbenchHeaderProps) {
  const { flavor } = useFlavor();
  const branding = flavor?.branding;
  const isCustomBrand = Boolean(flavor?.flavorId && flavor.flavorId.toLowerCase() !== "community");
  const appName = branding?.appName ?? "CCA-App-Manager";
  const badgeText = branding?.badgeText ?? "";
  const appSubtitle = branding?.subtitle ?? "";
  const monogram = appName.slice(0, 2).toUpperCase();

  return (
    <header className={`floating-chrome-wrap ${wide ? "floating-wide" : ""}`}>
      <div className="floating-dock">
        <div className="brand-block" title={isCustomBrand ? undefined : "开源协议：AGPL-3.0-only"}>
          <div className="brand-row">
            {branding?.logoDataUrl ? (
              <img className="brand-logo" src={branding.logoDataUrl} alt="" />
            ) : (
              <span className="brand-mark" aria-hidden="true">
                {monogram}
              </span>
            )}
            <h1 className="brand-title">
              <span className="brand-name-text">{appName}</span>
              {isCustomBrand && badgeText && <span className="license-pill">{badgeText}</span>}
            </h1>
          </div>
          {isCustomBrand && appSubtitle && <p className="brand-sub">{appSubtitle}</p>}
        </div>

        {tab && setTab && (
          <WorkbenchNavigation
            tab={tab}
            setTab={setTab}
            updateCount={updateCount}
            portalLabel={portalLabel}
          />
        )}

        <div className="floating-utility-bar" role="group" aria-label="快捷操作">
          <BusyButton
            className="utility-icon-btn"
            busyKey="manual-scan"
            onAction={onRescan}
            disabled={scanning}
            aria-label={scanning ? "正在扫描客户端" : "重新扫描"}
            title="重新扫描本机客户端状态"
          >
            <RefreshIcon size={15} />
          </BusyButton>

          {privacy && (
            <button
              type="button"
              className="utility-icon-btn"
              disabled={privacy.disabled}
              aria-pressed={privacy.hidden}
              aria-label={privacy.label}
              title={`${privacy.label}（Ctrl+Shift+P）`}
              onClick={privacy.onClick}
            >
              {privacy.hidden ? <EyeOffIcon size={15} /> : <EyeIcon size={15} />}
            </button>
          )}

          {onToggleTheme && (
            <button
              type="button"
              className="utility-icon-btn"
              onClick={onToggleTheme}
              aria-label={theme === "dark" ? "切换浅色主题" : "切换深色主题"}
              title={theme === "dark" ? "切换浅色主题" : "切换深色主题"}
            >
              {theme === "dark" ? <SunIcon size={15} /> : <MoonIcon size={15} />}
            </button>
          )}

          <button
            type="button"
            className="utility-icon-btn"
            onClick={() => {
              void openRepositoryUrl().catch(() => {});
            }}
            aria-label="打开 GitHub 开源仓库"
            title={REPOSITORY_URL}
          >
            <GitHubIcon size={15} />
          </button>
        </div>
      </div>
    </header>
  );
});
