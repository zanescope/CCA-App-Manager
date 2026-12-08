import { useCallback, useEffect, useRef, useState, type CSSProperties } from "react";
import { FlavorProvider, useFlavor } from "./FlavorContext";
import { WorkbenchFooter } from "./WorkbenchFooter";
import { availablePortalClients, ClientPortalPage } from "../features/connections/ClientPortalPage";
import { OperationProgressBar } from "./OperationProgressBar";
import { AuditLogPanel } from "../features/audit/AuditLogPanel";
import { ConnectionsPage } from "../features/connections/ConnectionsPage";
import { ConfigHealthBanner } from "../features/localization/ConfigHealthBanner";
import { LocalizationPage, PackUpdaterCard } from "../features/localization/LocalizationPage";
import { VerificationPanel } from "../features/verification/VerificationPanel";
import { ErrorBoundary } from "../shared/ErrorBoundary";
import { parseStatusBanner } from "../shared/errorCopy";
import { maskSensitive } from "../shared/privacy";
import type { PendingConnectionImport, PortalClient } from "../shared/ipc";
import { useLayoutMode, useThemeMode } from "../ui/usePreferences";
import { useWorkbench } from "./useWorkbench";
import { useConnectionImport } from "./useConnectionImport";
import { useDesktopShortcuts } from "./useDesktopShortcuts";
import { usePrivacyMode } from "./usePrivacyMode";
import { UtilityIconBar, WorkbenchHeader } from "./WorkbenchHeader";
import { TabKey, WorkbenchNavigation } from "./WorkbenchNavigation";
import { VendorWorkspace, type VendorTabKey } from "./VendorWorkspace";

interface ToastNotificationProps {
  source: string;
  message: string;
  level: "error" | "warning" | "info";
  privacyMode: boolean;
  extraSecrets: string[];
  onDismiss: (source: string, message: string) => void;
}

function ToastNotification({
  source,
  message,
  level,
  privacyMode,
  extraSecrets,
  onDismiss,
}: ToastNotificationProps) {
  const [hovered, setHovered] = useState(false);
  const dismissRef = useRef(onDismiss);
  dismissRef.current = onDismiss;

  useEffect(() => {
    if (level !== "info" || hovered) return;
    const timer = setTimeout(() => dismissRef.current(source, message), 5000);
    return () => clearTimeout(timer);
  }, [level, hovered, source, message]);

  const parsedBanner = parseStatusBanner(message);
  return (
    <div
      className="banner toast-item"
      data-level={level}
      role={level === "error" ? "alert" : "status"}
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
    >
      <div className="toast-row">
        <div className="toast-body">
          <div>{maskSensitive(parsedBanner.primary, privacyMode, extraSecrets)}</div>
          {parsedBanner.detail && (
            <details style={{ marginTop: 6 }}>
              <summary style={{ cursor: "pointer", fontSize: 12 }}>查看技术详情</summary>
              <div className="mono" style={{ marginTop: 4, fontSize: 12 }}>
                {maskSensitive(parsedBanner.detail, privacyMode, extraSecrets)}
              </div>
            </details>
          )}
        </div>
        <button
          type="button"
          className="notice-dismiss"
          onClick={() => dismissRef.current(source, message)}
          aria-label="关闭通知"
        >
          ×
        </button>
      </div>
    </div>
  );
}

export default function App() {
  return <ErrorBoundary><FlavorProvider><Workbench /></FlavorProvider></ErrorBoundary>;
}

function accentStyle(accent?: string | null, theme: "dark" | "light" = "dark"): CSSProperties | undefined {
  if (!accent) return;
  const luminance = [1, 3, 5].map(i => Number.parseInt(accent.slice(i, i + 2), 16) / 255)
    .map(channel => channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4);
  const dark = 0.2126 * luminance[0] + 0.7152 * luminance[1] + 0.0722 * luminance[2] < 0.18;
  const label = theme === "light"
    ? (dark ? accent : "color-mix(in srgb, var(--accent) 72%, black)")
    : (dark ? "color-mix(in srgb, var(--accent) 40%, white)" : accent);
  return {
    "--accent": accent,
    "--accent-ink": dark ? "#fff" : "#000",
    "--accent-label": label,
  } as CSSProperties;
}

const PAGE_HEADINGS: Record<TabKey, [string, string]> = {
  localize: ["应用管理", "统一管理 Codex、Claude 与 Antigravity 的安装更新、界面汉化、版本备份与残留清理"],
  connect: ["接口配置与切换", "在官方订阅与第三方 API 之间安全切换，密钥仅保存在系统凭据库中"],
  verify: ["模型与协议核验", "快速检查接口连通性与可用模型，按需验证协议真实性、Token 计量与长上下文（绝不保存 API Key）"],
  audit: ["操作日志与词库管理", "查看本地操作记录与 SHA-256 校验值、导出脱敏诊断包，以及管理离线或远程中文词库"],
  portal: ["客户端快捷入口", "管理当前发行版提供的客户端快捷入口、账户余额查看与线路切换"],
};

function Workbench() {
  const { flavor, failed: flavorFailed } = useFlavor();
  const branding = flavor?.branding;
  const isCommunity = !flavor || flavor.flavorId?.toLowerCase() === "community";
  const portal = isCommunity ? null : flavor.clientPortal;
  const portalClients = availablePortalClients(portal);
  const brandedTitle = !isCommunity ? branding?.appName : undefined;

  useEffect(() => {
    if (!brandedTitle) return;
    const previous = document.title;
    document.title = brandedTitle;
    return () => { document.title = previous; };
  }, [brandedTitle]);

  const [theme, toggleTheme] = useThemeMode();
  const [layout, changeLayout] = useLayoutMode();
  const [tab, setTab] = useState<TabKey>("localize");
  const [vendorTab, setVendorTab] = useState<VendorTabKey>("codex");
  const [focusCodexSetup, setFocusCodexSetup] = useState(false);
  const [verificationVisited, setVerificationVisited] = useState(false);
  const [portalEntry, setPortalEntry] = useState<{ id: string; client: PortalClient } | null>(null);
  const scrollRef = useRef<HTMLElement>(null);

  useEffect(() => {
    if (scrollRef.current) {
      scrollRef.current.scrollTop = 0;
    }
  }, [tab]);

  const handleFocusCodexHandled = useCallback(() => {
    setFocusCodexSetup(false);
  }, []);

  const openConnections = useCallback((request?: PendingConnectionImport) => {
    setPortalEntry(null);
    setTab("connect");
    if (request?.client === "claude-code" || request?.client === "claude-desktop") {
      setVendorTab("claude");
    } else {
      setVendorTab("codex");
    }
  }, []);

  const openPortal = useCallback((request: PendingConnectionImport) => {
    const client = request.client === "codex" ? "codex" : request.client === "claude-desktop" ? "claude" : null;
    if (client && portal?.statusEnabled && availablePortalClients(portal).includes(client)) {
      setPortalEntry({ id: request.id, client });
      setTab("portal");
      setVendorTab(client);
    }
  }, [portal]);

  const connectionImport = useConnectionImport(openConnections, flavor || flavorFailed ? openPortal : null);

  const navigate = useCallback((next: TabKey, focusCodex = false) => {
    if (connectionImport.pending && (next !== "connect" || connectionImport.pending.kind === "portalStatus")) {
      connectionImport.dismiss(connectionImport.pending.id);
    }
    if (next !== "portal") setPortalEntry(null);
    if (next === "verify") setVerificationVisited(true);
    setFocusCodexSetup(focusCodex);
    setTab(next);
  }, [connectionImport]);

  const navigateVendor = useCallback((next: VendorTabKey) => {
    if (connectionImport.pending) {
      const targetTabForImport: VendorTabKey =
        connectionImport.pending.client === "claude-code" || connectionImport.pending.client === "claude-desktop"
          ? "claude"
          : "codex";
      if (next !== targetTabForImport || connectionImport.pending.kind === "portalStatus") {
        connectionImport.dismiss(connectionImport.pending.id);
      }
    }
    if (next !== "codex" && next !== "claude") setPortalEntry(null);
    setVendorTab(next);
  }, [connectionImport]);

  const privacy = usePrivacyMode();
  const privacyMode = privacy.hidden;
  const workbench = useWorkbench(privacyMode);
  const { notifications, dismissNotice, audit, lifecycle, localization, verification } = workbench;
  const extraSecrets = verification.apiKey.trim() ? [verification.apiKey.trim()] : [];

  const handleRescan = useCallback(() => lifecycle.refreshAll(true), [lifecycle]);
  const handleOpenAudit = useCallback(() => navigate("audit"), [navigate]);
  const handleSelectSidebarTab = useCallback((next: TabKey) => navigate(next), [navigate]);

  useDesktopShortcuts({
    layout,
    hasPortal: portalClients.length > 0,
    onSelectTab: handleSelectSidebarTab,
    onSelectVendorTab: navigateVendor,
    onTogglePrivacy: privacy.onClick,
    privacyDisabled: privacy.disabled,
  });

  const detectedCount = [
    lifecycle.scan?.codex.detected,
    lifecycle.scan?.claude.detected,
    lifecycle.scan?.antigravity.detected,
  ].filter(Boolean).length;

  const statusBanners = (
    <>
      {privacy.notice && (
        <p className="banner" data-level="warning" role="alert" style={{ margin: 0 }}>
          {privacy.notice}
        </p>
      )}
      <OperationProgressBar />
      <ConfigHealthBanner
        health={lifecycle.configHealth}
        privacyMode={privacyMode}
        onRecoverPending={localization.handleRecoverPending}
        onResolveBlocked={localization.handleResolveBlocked}
      />
    </>
  );

  const floatingToasts = (
    <div className="toast-stack" aria-label="系统通知" aria-live="polite">
      {notifications.length > 2 && (
        <div className="toast-clear-row">
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => {
              for (const item of notifications) {
                dismissNotice(item.source, item.message);
              }
            }}
          >
            清除全部通知（{notifications.length}）
          </button>
        </div>
      )}
      {notifications.map(({ source, message, level }) => (
        <ToastNotification
          key={`${source}:${message}`}
          source={source}
          message={message}
          level={level}
          privacyMode={privacyMode}
          extraSecrets={extraSecrets}
          onDismiss={dismissNotice}
        />
      ))}
    </div>
  );

  const isCustomBrand = Boolean(flavor?.flavorId && flavor.flavorId.toLowerCase() !== "community");
  const appName = branding?.appName ?? "CCA-App-Manager";
  const badgeText = branding?.badgeText ?? "AGPL-3.0-only · 开源可审计";
  const appSubtitle =
    branding?.subtitle ??
    "Codex、Claude 与 Antigravity 桌面端统一管理工具：支持安装、汉化、接口配置与模型核验（无数据上报，每次文件改动均保留 SHA-256 记录）";
  const monogram = appName.slice(0, 2).toUpperCase();
  const [pageTitle, pageSubtitle] = tab === "portal" && portal?.displayName
    ? [portal.displayName, PAGE_HEADINGS.portal[1]]
    : PAGE_HEADINGS[tab];

  return (
    <div
      className={`app-shell ${layout === "vendor" ? "layout-vendor" : "layout-sidebar"}`}
      data-layout={layout}
      style={accentStyle(branding?.themeAccent, theme)}
    >
      {layout === "vendor" ? (
        <VendorWorkspace
          vendorTab={vendorTab}
          onSelectVendorTab={navigateVendor}
          branding={branding}
          portal={portal}
          portalClients={portalClients}
          portalEntry={portalEntry}
          privacy={privacy}
          privacyMode={privacyMode}
          theme={theme}
          onToggleTheme={toggleTheme}
          layout={layout}
          onToggleLayout={() => changeLayout("sidebar")}
          workbench={workbench}
          pendingImport={connectionImport.pending}
          onBeginImportConfirm={connectionImport.beginConfirm}
          onDismissImport={connectionImport.dismiss}
          onRefreshPendingImport={connectionImport.refreshPending}
          statusBanners={statusBanners}
        />
      ) : (
        <>
          {/* Scheme B (Default): Fixed Left Sidebar */}
          <aside className="sidebar">
            <div className="sidebar-top">
              <div className="brand-block" title={`${badgeText} — ${appSubtitle}`}>
                <div className="brand-row">
                  {branding?.logoDataUrl ? (
                    <img className="brand-logo" src={branding.logoDataUrl} alt="" />
                  ) : (
                    <span className="brand-mark" aria-hidden="true">{monogram}</span>
                  )}
                  <h1 className="brand-title">
                    <span className="brand-name-text">{appName}</span>
                    {isCustomBrand && badgeText && <span className="license-pill">{badgeText}</span>}
                  </h1>
                </div>
                {isCustomBrand && appSubtitle && <p className="brand-sub">{appSubtitle}</p>}
              </div>

              <WorkbenchNavigation
                tab={tab}
                setTab={handleSelectSidebarTab}
                auditCount={audit.auditLogs.length}
                updateCount={lifecycle.clientUpdates?.availableCount ?? 0}
                portalLabel={portalClients.length ? portal?.displayName : undefined}
              />
            </div>

            <div className="sidebar-bottom">
              <UtilityIconBar
                layout={layout}
                onToggleLayout={() => changeLayout("vendor")}
                theme={theme}
                onToggleTheme={toggleTheme}
                variant="sidebar"
              />
              <div className="sidebar-meta">
                <span>{lifecycle.scan ? `${lifecycle.scan.os} · ${lifecycle.scan.arch}` : "本地离线"}</span>
                <span className="telemetry-dot">● 无数据上报 · {detectedCount}/3</span>
              </div>
              {branding && <WorkbenchFooter branding={branding} />}
            </div>
          </aside>

          {/* Scheme B Main Column: Sticky Topbar + Scrollable Canvas */}
          <div className="main-column">
            <WorkbenchHeader
              privacy={privacy}
              scanning={lifecycle.scanning}
              onRescan={handleRescan}
              pageTitle={pageTitle}
              pageSubtitle={pageSubtitle}
            />

            <main className="workspace-scroll" ref={scrollRef}>
              <div className={`workspace-inner ${tab === "audit" ? "workspace-wide" : ""}`}>
                {statusBanners}

                {tab === "localize" && (
                  <LocalizationPage
                    scan={lifecycle.scan}
                    privacyMode={privacyMode}
                    actions={localization}
                    lifecycle={lifecycle}
                    focusCodex={focusCodexSetup}
                    onFocusCodexHandled={handleFocusCodexHandled}
                    onOpenAudit={handleOpenAudit}
                    handleCodexPortableClone={lifecycle.handleCodexPortableClone}
                    handleClaudePortableClone={lifecycle.handleClaudePortableClone}
                  />
                )}
                {tab === "connect" && (
                  <ConnectionsPage
                    privacyMode={privacyMode}
                    pendingImport={connectionImport.pending}
                    onBeginImportConfirm={connectionImport.beginConfirm}
                    onDismissImport={connectionImport.dismiss}
                    onApplied={() => { void audit.refreshAuditLogs(); }}
                  />
                )}
                {tab === "portal" && portal && portalClients.length > 0 && (
                  <ClientPortalPage
                    key={portalEntry?.id}
                    initialClient={portalEntry?.client}
                    portal={portal}
                    available={portalClients}
                    privacyMode={privacyMode}
                    canInstallAntigravityApp={lifecycle.scan?.os === "windows" || lifecycle.scan?.os === "linux"}
                    canInstallCodexNativeMcp={Boolean(lifecycle.scan?.os && lifecycle.scan.os !== "browser-preview")}
                    canConfigureCodexSidebar={
                      portal.codexInProcessSidebar &&
                      lifecycle.scan?.os === "windows" &&
                      lifecycle.scan.arch === "x86_64"
                    }
                    onConfigureCodexSidebar={() => navigate("localize", true)}
                    onSwitchQueued={connectionImport.refreshPending}
                    onAuditUpdated={() => { void audit.refreshAuditLogs(); }}
                  />
                )}
                {verificationVisited && (
                  <div hidden={tab !== "verify"} style={{ display: tab === "verify" ? "flex" : "none", flexDirection: "column", gap: 14 }}>
                    <VerificationPanel
                      privacyMode={privacyMode}
                      verification={verification}
                      onAuditUpdated={() => { void audit.refreshAuditLogs(); }}
                    />
                  </div>
                )}
                {tab === "audit" && (
                  <>
                    <PackUpdaterCard privacyMode={privacyMode} actions={localization} />
                    <AuditLogPanel
                      auditLogs={audit.auditLogs}
                      privacyMode={privacyMode}
                      exportPreview={audit.exportPreview}
                      onExportAuditLogs={audit.handleExportAuditLogs}
                      onCollectDiagnostics={audit.handleCollectDiagnostics}
                    />
                  </>
                )}
              </div>
            </main>
          </div>
        </>
      )}

      {floatingToasts}
    </div>
  );
}
