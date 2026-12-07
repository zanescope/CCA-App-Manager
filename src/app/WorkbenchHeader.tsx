import { useFlavor } from "./FlavorContext";
import { BusyButton } from "../shared/BusyButton";
import {
  EyeIcon,
  EyeOffIcon,
  LayoutSidebarIcon,
  LayoutTopbarIcon,
  MoonIcon,
  RefreshIcon,
  SunIcon,
} from "../ui/Icons";
import type { LayoutMode, ThemeMode } from "../ui/usePreferences";

export interface PrivacyControl {
  hidden: boolean;
  label: string;
  disabled: boolean;
  onClick: () => void;
}

interface WorkbenchHeaderProps {
  privacy: PrivacyControl;
  scanning: boolean;
  onRescan: () => Promise<void>;
  /** When inside the dual-layout shell, render the current page heading instead of duplicating brand h1 */
  pageTitle?: string;
  pageSubtitle?: string;
  theme?: ThemeMode;
  onToggleTheme?: () => void;
  layout?: LayoutMode;
  onToggleLayout?: () => void;
}

export function PrivacyToggleButton({ privacy }: { privacy: PrivacyControl }) {
  return (
    <button
      type="button"
      className={`btn btn-privacy ${privacy.hidden ? "btn-privacy-on" : ""}`}
      disabled={privacy.disabled}
      aria-pressed={privacy.hidden}
      title={privacy.label}
      onClick={privacy.onClick}
    >
      {privacy.hidden ? <EyeOffIcon size={14} /> : <EyeIcon size={14} />}
      {privacy.label}
      <span className="privacy-dot" aria-hidden="true" />
    </button>
  );
}

export function GlobalToolbarActions({
  privacy,
  scanning,
  onRescan,
  theme,
  onToggleTheme,
  layout,
  onToggleLayout,
  compactScan = false,
}: Pick<
  WorkbenchHeaderProps,
  "privacy" | "scanning" | "onRescan" | "theme" | "onToggleTheme" | "layout" | "onToggleLayout"
> & { compactScan?: boolean }) {
  return (
    <div className="topbar-actions">
      <PrivacyToggleButton privacy={privacy} />
      <BusyButton
        className="btn btn-primary"
        busyKey="manual-scan"
        onAction={onRescan}
        disabled={scanning}
        title="重新扫描本机三端安装与配置状态"
      >
        <RefreshIcon size={14} />
        {scanning ? "正在扫描…" : compactScan ? "扫描" : "重新扫描本机"}
      </BusyButton>
      {onToggleLayout && layout && (
        <button
          type="button"
          className="btn btn-ghost btn-icon"
          onClick={onToggleLayout}
          aria-label={layout === "sidebar" ? "切换至三厂商顶栏布局" : "切换至左侧导航栏布局"}
          title={layout === "sidebar" ? "切换至轻量三厂商顶栏（方案 V）" : "切换至左侧栏聚焦模式（方案 B）"}
        >
          {layout === "sidebar" ? <LayoutTopbarIcon size={15} /> : <LayoutSidebarIcon size={15} />}
        </button>
      )}
      {onToggleTheme && theme && (
        <button
          type="button"
          className="btn btn-ghost btn-icon"
          onClick={onToggleTheme}
          aria-label={theme === "dark" ? "切换浅色主题" : "切换深色主题"}
          title={theme === "dark" ? "切换为明亮浅色主题" : "切换为深色石墨主题"}
        >
          {theme === "dark" ? <SunIcon size={15} /> : <MoonIcon size={15} />}
        </button>
      )}
    </div>
  );
}

export function WorkbenchHeader({
  privacy,
  scanning,
  onRescan,
  pageTitle,
  pageSubtitle,
  theme,
  onToggleTheme,
  layout,
  onToggleLayout,
}: WorkbenchHeaderProps) {
  const branding = useFlavor().flavor?.branding;
  return (
    <header className="topbar">
      {pageTitle ? (
        <div className="topbar-heading">
          <h2 className="topbar-title">{pageTitle}</h2>
          {pageSubtitle && <p className="topbar-subtitle">{pageSubtitle}</p>}
        </div>
      ) : (
        <div className="topbar-heading">
          <h1 className="brand-title">
            {branding?.logoDataUrl && <img className="brand-logo" src={branding.logoDataUrl} alt="" />}
            {branding?.appName ?? "CCA-App-Manager"}
            <span className="license-pill">{branding?.badgeText ?? "AGPL-3.0-only · 开源可审计"}</span>
          </h1>
          <p className="brand-sub">
            {branding?.subtitle ?? "Codex、Claude 与 Antigravity 桌面端统一管理工具：支持安装、汉化、接口配置与模型核验（无遥测上报，所有文件改动均留存 SHA-256 记录）"}
          </p>
        </div>
      )}
      <GlobalToolbarActions
        privacy={privacy}
        scanning={scanning}
        onRescan={onRescan}
        theme={theme}
        onToggleTheme={onToggleTheme}
        layout={layout}
        onToggleLayout={onToggleLayout}
      />
    </header>
  );
}
