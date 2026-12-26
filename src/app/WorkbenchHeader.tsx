import { memo } from "react";
import { useFlavor } from "./FlavorContext";
import { isCustomBuild } from "../shared/buildFlavor";
import { BusyButton } from "../shared/BusyButton";
import { openRepositoryUrl, REPOSITORY_URL } from "../shared/ipc";
import {
  EyeIcon,
  EyeOffIcon,
  GitHubIcon,
  LayoutSidebarIcon,
  LayoutTopbarIcon,
  MoonIcon,
  RefreshIcon,
  SunIcon,
} from "../ui/Icons";
import type { LayoutMode, ThemeMode } from "../ui/usePreferences";
import { TabKey, WorkbenchNavigation } from "./WorkbenchNavigation";

export interface PrivacyControl {
  hidden: boolean;
  label: string;
  shortcut: string;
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
  managerUpdateAvailable?: boolean;
  layout?: LayoutMode;
  onToggleLayout?: () => void;
  theme?: ThemeMode;
  onToggleTheme?: () => void;
}

export const BrandBlock = memo(function BrandBlock() {
  const { flavor } = useFlavor();
  const branding = flavor?.branding;
  const isCustomBrand = isCustomBuild(flavor);
  const appName = branding?.appName ?? "CCA-App-Manager";
  const badgeText = branding?.badgeText ?? "";
  const appSubtitle = branding?.subtitle ?? "";
  const monogram = appName.slice(0, 2).toUpperCase();

  return (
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
  );
});

export function PrivacyToggleButton({ privacy }: { privacy: PrivacyControl }) {
  return (
    <button
      type="button"
      className={`btn btn-sm btn-privacy ${privacy.hidden ? "btn-privacy-on" : ""}`}
      disabled={privacy.disabled}
      aria-pressed={privacy.hidden}
      title={`${privacy.label}（${privacy.shortcut}）`}
      onClick={privacy.onClick}
    >
      <span>{privacy.label}</span>
      <span className="privacy-dot" aria-hidden="true" />
    </button>
  );
}

export const SidebarUtilityBar = memo(function SidebarUtilityBar({
  onSwitchToDock,
  theme,
  onToggleTheme,
}: {
  onSwitchToDock: () => void;
  theme: ThemeMode;
  onToggleTheme: () => void;
}) {
  return (
    <div className="sidebar-utility-bar" role="group" aria-label="视图与仓库快捷操作">
      <button
        type="button"
        className="sidebar-utility-btn"
        onClick={onSwitchToDock}
        aria-label="切换为悬浮顶栏布局"
        title="切换为悬浮顶栏布局（三步引导主流程）"
      >
        <LayoutTopbarIcon size={15} />
      </button>
      <button
        type="button"
        className="sidebar-utility-btn"
        onClick={onToggleTheme}
        aria-label={theme === "dark" ? "切换浅色主题" : "切换深色主题"}
        title={theme === "dark" ? "切换浅色主题" : "切换深色主题"}
      >
        {theme === "dark" ? <SunIcon size={15} /> : <MoonIcon size={15} />}
      </button>
      <button
        type="button"
        className="sidebar-utility-btn"
        onClick={() => {
          void openRepositoryUrl().catch(() => {});
        }}
        aria-label="打开 GitHub 开源仓库"
        title={REPOSITORY_URL}
      >
        <GitHubIcon size={15} />
      </button>
    </div>
  );
});

export const SidebarTopbar = memo(function SidebarTopbar({
  privacy,
  scanning,
  onRescan,
  pageTitle,
  pageSubtitle,
}: {
  privacy: PrivacyControl;
  scanning: boolean;
  onRescan: () => Promise<void>;
  pageTitle: string;
  pageSubtitle?: string;
}) {
  return (
    <header className="sidebar-topbar">
      <div className="topbar-heading">
        <h2 className="topbar-title">{pageTitle}</h2>
        {pageSubtitle && <p className="topbar-subtitle">{pageSubtitle}</p>}
      </div>
      <div className="topbar-actions">
        <PrivacyToggleButton privacy={privacy} />
        <BusyButton
          className="btn btn-sm sidebar-topbar-rescan"
          busyKey="manual-scan"
          onAction={onRescan}
          disabled={scanning}
          title="重新扫描本机各客户端的安装与配置状态"
        >
          {scanning ? "正在扫描…" : "重新扫描本机"}
        </BusyButton>
      </div>
    </header>
  );
});

export const WorkbenchHeader = memo(function WorkbenchHeader({
  privacy,
  scanning,
  onRescan,
  tab,
  setTab,
  updateCount = 0,
  managerUpdateAvailable = false,
  layout = "dock",
  onToggleLayout,
  theme = "light",
  onToggleTheme,
}: WorkbenchHeaderProps) {
  return (
    <header className="floating-chrome-wrap">
      <div className="floating-dock">
        <BrandBlock />

        {tab && setTab && (
          <WorkbenchNavigation
            tab={tab}
            setTab={setTab}
            updateCount={updateCount}
            managerUpdateAvailable={managerUpdateAvailable}
          />
        )}

        <div className="floating-utility-bar" role="group" aria-label="快捷操作">
          <BusyButton
            className="utility-icon-btn"
            busyKey="manual-scan"
            onAction={onRescan}
            disabled={scanning}
            aria-label={scanning ? "正在扫描客户端" : "重新扫描"}
            title="重新扫描客户端与接口状态"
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
              title={`${privacy.label}（${privacy.shortcut}）`}
              onClick={privacy.onClick}
            >
              {privacy.hidden ? <EyeOffIcon size={15} /> : <EyeIcon size={15} />}
            </button>
          )}

          {onToggleLayout && (
            <button
              type="button"
              className="utility-icon-btn"
              onClick={onToggleLayout}
              aria-label={layout === "dock" ? "切换为侧栏布局" : "切换为悬浮顶栏布局"}
              title={
                layout === "dock"
                  ? "切换为侧栏布局（应用管理 / 接口配置 / 模型核验 / 操作日志）"
                  : "切换为悬浮顶栏布局（三步引导主流程）"
              }
            >
              {layout === "dock" ? <LayoutSidebarIcon size={15} /> : <LayoutTopbarIcon size={15} />}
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
