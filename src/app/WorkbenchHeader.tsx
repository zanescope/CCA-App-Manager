import { memo } from "react";
import { useFlavor } from "./FlavorContext";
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
}

export function PrivacyToggleButton({ privacy }: { privacy: PrivacyControl }) {
  return (
    <button
      type="button"
      className={`btn btn-privacy ${privacy.hidden ? "btn-privacy-on" : ""}`}
      disabled={privacy.disabled}
      aria-pressed={privacy.hidden}
      title={`${privacy.label}（快捷键 Ctrl+Shift+P）`}
      onClick={privacy.onClick}
    >
      {privacy.hidden ? <EyeOffIcon size={14} /> : <EyeIcon size={14} />}
      {privacy.label}
      <span className="privacy-dot" aria-hidden="true" />
    </button>
  );
}

export function UtilityIconBar({
  layout,
  onToggleLayout,
  theme,
  onToggleTheme,
  variant = "sidebar",
}: {
  layout: LayoutMode;
  onToggleLayout: () => void;
  theme: ThemeMode;
  onToggleTheme: () => void;
  variant?: "sidebar" | "statusbar";
}) {
  const btnClass = variant === "sidebar" ? "utility-icon-btn" : "status-icon-btn";
  return (
    <div className={variant === "sidebar" ? "sidebar-utility-bar" : "statusbar-utility-bar"} role="group" aria-label="视图与仓库快捷操作">
      <button
        type="button"
        className={btnClass}
        onClick={onToggleLayout}
        aria-label={layout === "sidebar" ? "切换为顶栏布局" : "切换为侧栏布局"}
        title={layout === "sidebar" ? "切换为顶栏布局（按客户端切换）" : "切换为侧栏布局（按功能导航）"}
      >
        {layout === "sidebar" ? <LayoutTopbarIcon size={15} /> : <LayoutSidebarIcon size={15} />}
      </button>
      <button
        type="button"
        className={btnClass}
        onClick={onToggleTheme}
        aria-label={theme === "dark" ? "切换浅色主题" : "切换深色主题"}
        title={theme === "dark" ? "切换为明亮浅色主题" : "切换为深色石墨主题"}
      >
        {theme === "dark" ? <SunIcon size={15} /> : <MoonIcon size={15} />}
      </button>
      <button
        type="button"
        className={btnClass}
        onClick={() => { void openRepositoryUrl().catch(() => {}); }}
        aria-label="打开 GitHub 开源仓库"
        title={`GitHub 开源仓库 · AGPL-3.0-only（${REPOSITORY_URL}）`}
      >
        <GitHubIcon size={15} />
      </button>
    </div>
  );
}

export function GlobalToolbarActions({
  privacy,
  scanning,
  onRescan,
  compactScan = false,
}: Pick<WorkbenchHeaderProps, "privacy" | "scanning" | "onRescan"> & { compactScan?: boolean }) {
  return (
    <div className="topbar-actions">
      <PrivacyToggleButton privacy={privacy} />
      <BusyButton
        className={`btn ${compactScan ? "btn-scan-compact" : "btn-scan"}`}
        busyKey="manual-scan"
        onAction={onRescan}
        disabled={scanning}
        title="重新扫描本机各客户端的安装与配置状态"
      >
        <RefreshIcon size={14} />
        {scanning ? (compactScan ? "扫描中…" : "正在扫描…") : compactScan ? "扫描" : "重新扫描本机"}
      </BusyButton>
    </div>
  );
}

export const WorkbenchHeader = memo(function WorkbenchHeader({
  privacy,
  scanning,
  onRescan,
  pageTitle,
  pageSubtitle,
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
            {branding?.subtitle ?? "Codex、Claude 与 Antigravity 桌面端统一管理工具：支持安装、汉化、接口配置与模型核验（无数据上报，每次文件改动均保留 SHA-256 记录）"}
          </p>
        </div>
      )}
      <GlobalToolbarActions privacy={privacy} scanning={scanning} onRescan={onRescan} />
    </header>
  );
});
