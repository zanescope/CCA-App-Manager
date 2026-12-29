import { LinuxVaultSettings } from "../features/advanced/LinuxVaultSettings";
import { useCallback, useEffect, type CSSProperties } from "react";
import { FlavorProvider, useFlavor } from "./FlavorContext";
import { clientPortalForBuild, isCustomBuild } from "../shared/buildFlavor";
import { WorkbenchFooter } from "./WorkbenchFooter";
import { AuditLogPanel } from "../features/audit/AuditLogPanel";
import { SidebarConnectionsView } from "../features/connections/SidebarConnectionsView";
import { availablePortalClients, ClientPortalPage } from "../features/connections/ClientPortalPage";
import { CONNECTION_REFRESH_EVENT } from "../features/connections/clientIdentity";
import { AdvancedToolsPage } from "../features/advanced/AdvancedToolsPage";
import { DeepCleanSection } from "../features/lifecycle/DeepCleanSection";
import { ConfigHealthBanner } from "../features/localization/ConfigHealthBanner";
import { CompatibilityExpiryBanner } from "../features/lifecycle/CompatibilityExpiryBanner";
import { installedClientVersion, isMacOs } from "../features/localization/clientMetadata";
import { LocalizationPage } from "../features/localization/LocalizationPage";
import { MissingPackDialog } from "../features/localization/MissingPackDialog";
import { ProcessCloseController, ProcessCloseSource } from "./ProcessCloseController";
import { UnverifiedVersionDialog } from "../features/localization/UnverifiedVersionDialog";
import { SidebarAppManagementPage } from "../features/localization/SidebarAppManagementPage";
import { VersionManagementPage } from "../features/updates/VersionManagementPage";
import { VerificationPanel } from "../features/verification/VerificationPanel";
import { ErrorBoundary } from "../shared/ErrorBoundary";
import type { PortalClient } from "../shared/ipc";
import { PackageIcon } from "../ui/Icons";
import { useLayoutMode, useThemeMode } from "../ui/usePreferences";
import { ToastStack, useToastProcessClose } from "./ToastStack";
import { privacyShortcut, useDesktopShortcuts } from "./useDesktopShortcuts";
import { usePrivacyMode } from "./usePrivacyMode";
import { useWorkbench } from "./useWorkbench";
import { useWorkbenchNavigation } from "./useWorkbenchNavigation";
import { BrandBlock, SidebarTopbar, SidebarUtilityBar, WorkbenchHeader } from "./WorkbenchHeader";
import { SidebarNavigation, type SidebarTabKey } from "./WorkbenchNavigation";

export default function App() {
  return (
    <ErrorBoundary>
      <FlavorProvider>
        <ProcessCloseController><Workbench /></ProcessCloseController>
      </FlavorProvider>
    </ErrorBoundary>
  );
}

function accentStyle(accent?: string | null): CSSProperties | undefined {
  if (!accent) return;
  return { "--accent": accent } as CSSProperties;
}

const SIDEBAR_PAGE_HEADINGS: Record<SidebarTabKey, [string, string]> = {
  localize: [
    "应用管理",
    "统一管理 Claude、Codex 与 Antigravity 的安装更新、汉化增强、版本备份与残留清理",
  ],
  connect: ["接口配置与切换", "管理各客户端的接口、模型和密钥，切换或还原连接配置"],
  verify: [
    "模型与协议核验",
    "快速检查接口连通性与可用模型，按需验证协议真实性、Token 计量与长上下文（绝不保存 API Key）",
  ],
  audit: ["操作日志", "查看本地操作记录与 SHA-256 校验值，按需导出脱敏诊断包"],
  updates: ["版本管理", "切换下载源、检查并更新桌面管理器，查看发布说明"],
  portal: ["客户端快捷入口", "管理当前发行版提供的客户端快捷入口、账户余额查看与线路切换"],
};

function Workbench() {
  const { flavor, failed: flavorFailed } = useFlavor();
  const branding = flavor?.branding;
  const isCustomBrand = isCustomBuild(flavor);
  const portal = clientPortalForBuild(flavor);
  const portalClients = availablePortalClients(portal);
  const brandedTitle = isCustomBrand ? branding?.appName : undefined;

  useEffect(() => {
    if (!brandedTitle) return;
    const previous = document.title;
    document.title = brandedTitle;
    return () => {
      document.title = previous;
    };
  }, [brandedTitle]);

  const [theme, toggleTheme] = useThemeMode();
  const [layout, changeLayout] = useLayoutMode();
  const privacyState = usePrivacyMode();
  const privacyMode = privacyState.hidden;
  const workbench = useWorkbench(privacyMode);
  const privacy = { ...privacyState, shortcut: privacyShortcut(workbench.lifecycle.scan?.os) };
  const nav = useWorkbenchNavigation({
    layout,
    changeLayout,
    deepCleanApp: workbench.lifecycle.deepCleanApp,
    portal,
    portalClients,
    flavorReady: Boolean(flavor || flavorFailed),
  });

  const {
    notifications,
    publishNotice,
    dismissNotice,
    audit,
    lifecycle,
    localization,
    verification,
    managerUpdate,
  } = workbench;
  const extraSecrets = verification.apiKey.trim() ? [verification.apiKey.trim()] : [];

  const {
    toastClosePrompt,
    handleRequestToastClose,
    handleCancelToastClose,
    handleConfirmToastClose,
  } = useToastProcessClose({
    scan: lifecycle.scan,
    dismissNotice,
    publishNotice,
    refreshAuditLogs: audit.refreshAuditLogs,
  });

  const handleRescan = useCallback(async () => {
    window.dispatchEvent(new Event(CONNECTION_REFRESH_EVENT));
    await lifecycle.refreshAll?.(true);
  }, [lifecycle]);

  useDesktopShortcuts({
    layout,
    hasPortal: portalClients.length > 0,
    onSelectTab: nav.navigate,
    onSelectSidebarTab: nav.handleSelectSidebarTab,
    onOpenUpdates: () => {
      if (layout === "sidebar") nav.handleSelectSidebarTab("updates");
      else {
        nav.navigate("advanced");
        nav.setAdvancedSection("updates");
      }
    },
    onTogglePrivacy: privacy.onClick,
    privacyDisabled: privacy.disabled,
  });

  const hasPublishNotice = typeof publishNotice === "function";
  const handleConnectionNotify = useCallback(
    ({ text, error, client }: { text: string; error?: boolean; client: string }) => {
      publishNotice?.("connections", text, {
        level: error ? "error" : "info",
        scope: client,
      });
    },
    [publishNotice],
  );
  const connectionNotify = hasPublishNotice ? handleConnectionNotify : undefined;

  const renderPortalPage = (navigateToClient: (target: PortalClient | null) => void) =>
    portal && portalClients.length > 0 ? (
      <ClientPortalPage
        key={nav.portalEntry?.id}
        initialClient={nav.portalEntry?.client}
        portal={portal}
        available={portalClients}
        scan={lifecycle.scan}
        privacyMode={privacyMode}
        canInstallAntigravityApp={
          lifecycle.scan?.os === "windows" || lifecycle.scan?.os === "linux" || isMacOs(lifecycle.scan?.os)
        }
        canInstallCodexNativeMcp={Boolean(
          lifecycle.scan?.os && lifecycle.scan.os !== "browser-preview",
        )}
        canConfigureCodexSidebar={
          portal.codexInProcessSidebar &&
          lifecycle.scan?.os === "windows" &&
          (lifecycle.scan.arch === "x86_64" || lifecycle.scan.arch === "aarch64")
        }
        onConfigureCodexSidebar={() => navigateToClient(null)}
        onConfigureClient={(target) => {
          nav.setSelectedClient(target);
          navigateToClient(target);
        }}
        onSwitchQueued={nav.connectionImport.refreshPending}
        onAuditUpdated={() => {
          void audit.refreshAuditLogs?.();
        }}
      />
    ) : null;

  const clientPageProps = {
    scan: lifecycle.scan,
    privacyMode,
    actions: localization,
    lifecycle,
    selectedClient: nav.selectedClient,
    onSelectClient: nav.handleSelectClient,
    focusCodex: nav.focusCodexSetup,
    onFocusCodexHandled: nav.handleFocusCodexHandled,
    pendingImport: nav.connectionImport.pending,
    onBeginImportConfirm: nav.connectionImport.beginConfirm,
    onDismissImport: nav.connectionImport.dismiss,
    onAuditUpdated: () => {
      void audit.refreshAuditLogs?.();
    },
    onConnectionNotice: connectionNotify,
  };

  const [sidebarPageTitle, sidebarPageSubtitle] =
    nav.sidebarTab === "portal" && portal?.displayName
      ? [portal.displayName, SIDEBAR_PAGE_HEADINGS.portal[1]]
      : SIDEBAR_PAGE_HEADINGS[nav.sidebarTab];

  const statusBanners = (
    <>
      {privacy.notice && (
        <div className="banner row-between" data-level="warning" role="alert">
          <span>{privacy.notice}</span>
          <button
            type="button"
            className="btn btn-sm"
            disabled={privacy.disabled}
            onClick={privacy.onClick}
          >
            {privacy.label}
          </button>
        </div>
      )}

      <ConfigHealthBanner
        health={lifecycle.configHealth ?? null}
        privacyMode={privacyMode}
        onRecoverPending={localization.handleRecoverPending}
        onResolveBlocked={localization.handleResolveBlocked}
      />
      <CompatibilityExpiryBanner controller={lifecycle.compatibility} scan={lifecycle.scan} />
    </>
  );

  return (
    <div
      className={`app-shell ${layout === "sidebar" ? "layout-sidebar" : "layout-dock"}`}
      data-layout={layout}
      style={accentStyle(branding?.themeAccent)}
    >
      {layout === "sidebar" ? (
        <>
          <aside className="sidebar">
            <div className="sidebar-top">
              <BrandBlock />

              <SidebarNavigation
                tab={nav.sidebarTab}
                setTab={nav.handleSelectSidebarTab}
                auditCount={audit.auditLogs.length}
                updateCount={lifecycle.clientUpdates?.availableCount ?? 0}
                portalLabel={portalClients.length ? portal?.displayName : undefined}
              />
            </div>

            <div className="sidebar-bottom">
              <button
                type="button"
                className={`sidebar-tab sidebar-version-btn ${nav.sidebarTab === "updates" ? "active" : ""}`}
                aria-current={nav.sidebarTab === "updates" ? "page" : undefined}
                title={lifecycle.scan?.os === "macos" ? "版本管理与下载源设置（⌘6）" : "版本管理与下载源设置（Ctrl+6）"}
                onClick={() => nav.handleSelectSidebarTab("updates")}
              >
                <span className="tab-main">
                  <PackageIcon size={15} />
                  <span>版本管理</span>
                </span>
                {managerUpdate?.report?.hasUpdate && (
                  <span className="nav-badge nav-badge-warn" title="发现管理器新版本">
                    新
                  </span>
                )}
              </button>
              <SidebarUtilityBar
                onSwitchToDock={nav.handleToggleLayout}
                theme={theme}
                onToggleTheme={toggleTheme}
              />
              <div className="sidebar-meta">
                <span className="telemetry-dot">● 无数据上报</span>
              </div>
            </div>
          </aside>

          <div className="main-column">
            <SidebarTopbar
              privacy={privacy}
              scanning={Boolean(lifecycle.scanning)}
              onRescan={handleRescan}
              pageTitle={sidebarPageTitle}
              pageSubtitle={sidebarPageSubtitle}
            />

            <main className="workspace-scroll" ref={nav.scrollRef}>
              <div className="workspace-inner">
                {statusBanners}

                {nav.sidebarTab === "localize" && (
                  <SidebarAppManagementPage
                    scan={lifecycle.scan}
                    privacyMode={privacyMode}
                    actions={localization}
                    lifecycle={lifecycle}
                    selectedClient={nav.selectedClient}
                    onSelectClient={nav.handleSelectClient}
                    requestedSubTab={nav.requestedSidebarSubTab}
                    onRequestedSubTabHandled={nav.handleRequestedSubTabHandled}
                    onActiveSubTabChange={nav.setActiveSidebarSubTab}
                    focusCodex={nav.focusCodexSetup}
                    onFocusCodexHandled={nav.handleFocusCodexHandled}
                    handleCodexPortableClone={lifecycle.handleCodexPortableClone}
                    handleClaudePortableClone={lifecycle.handleClaudePortableClone}
                    renderDialogs={false}
                  />
                )}

                {nav.sidebarTab === "connect" && <SidebarConnectionsView {...clientPageProps} />}

                {nav.sidebarTab === "portal" &&
                  renderPortalPage((target) =>
                    nav.navigateSidebar("connect", target === null || target === "codex"),
                  )}

                {nav.sidebarVerifyMounted && (
                  <div
                    hidden={nav.sidebarTab !== "verify"}
                    style={{ display: nav.sidebarTab === "verify" ? "block" : "none" }}
                  >
                    <VerificationPanel
                      active={nav.sidebarTab === "verify"}
                      privacyMode={privacyMode}
                      verification={verification}
                      onAuditUpdated={() => {
                        void audit.refreshAuditLogs?.();
                      }}
                    />
                  </div>
                )}

                {nav.sidebarTab === "audit" && lifecycle.scan?.os === "linux" && <LinuxVaultSettings />}
                {nav.sidebarTab === "audit" && (
                  <AuditLogPanel
                    auditLogs={audit.auditLogs}
                    privacyMode={privacyMode}
                    exportPreview={audit.exportPreview}
                    onExportAuditLogs={audit.handleExportAuditLogs}
                    onCollectDiagnostics={audit.handleCollectDiagnostics}
                    onClearAuditLogs={audit.handleClearAuditLogs}
                    onSaveScanSummary={audit.handleSaveScanSummary}
                  />
                )}

                {nav.sidebarTab === "updates" && managerUpdate && (
                  <VersionManagementPage
                    privacyMode={privacyMode}
                    lifecycle={lifecycle}
                    managerUpdate={managerUpdate}
                  />
                )}
              </div>
            </main>

            {branding && <WorkbenchFooter branding={branding} />}
          </div>
        </>
      ) : (
        <>
          <main className="workspace-scroll" ref={nav.scrollRef}>
            <WorkbenchHeader
              privacy={privacy}
              scanning={Boolean(lifecycle.scanning)}
              onRescan={handleRescan}
              tab={nav.tab}
              setTab={nav.navigate}
              updateCount={lifecycle.clientUpdates?.availableCount ?? 0}
              managerUpdateAvailable={Boolean(managerUpdate?.report?.hasUpdate)}
              layout={layout}
              onToggleLayout={nav.handleToggleLayout}
              theme={theme}
              onToggleTheme={toggleTheme}
            />

            <div className="workspace-inner">
              {statusBanners}

              {nav.tab === "start" && <LocalizationPage {...clientPageProps} renderDialogs={false} />}

              {nav.tab === "clean" && (
                <DeepCleanSection privacyMode={privacyMode} lifecycle={lifecycle} />
              )}

              {nav.advancedMounted && (
                <div
                  hidden={nav.tab !== "advanced"}
                  style={{ display: nav.tab === "advanced" ? "block" : "none" }}
                >
                  <AdvancedToolsPage
                    active={nav.tab === "advanced"}
                    privacy={privacy}
                    privacyMode={privacyMode}
                    lifecycle={lifecycle}
                    localization={localization}
                    verification={verification}
                    audit={audit}
                    managerUpdate={managerUpdate}
                    section={nav.advancedSection}
                    onSectionChange={nav.setAdvancedSection}
                    portalTab={
                      portal && portalClients.length > 0
                        ? {
                            label: portal.displayName,
                            content: renderPortalPage((target) =>
                              nav.navigate("start", target === null || target === "codex"),
                            ),
                          }
                        : null
                    }
                  />
                </div>
              )}
            </div>
          </main>

          {branding && <WorkbenchFooter branding={branding} />}
        </>
      )}

      <ToastStack
        downloads={lifecycle.downloadTasks}
        notifications={notifications}
        privacyMode={privacyMode}
        extraSecrets={extraSecrets}
        onDismiss={dismissNotice}
        onRequestCloseClient={handleRequestToastClose}
      />

      <ProcessCloseSource
        prompt={
          lifecycle.runningProcessPrompt ??
          localization.runningProcessPrompt ??
          (localization.unverifiedVersionPrompt || localization.missingPackPrompt ? null : toastClosePrompt)
        }
        onConfirm={
          lifecycle.runningProcessPrompt
            ? lifecycle.confirmCloseAndContinue
            : localization.runningProcessPrompt
              ? localization.confirmCloseAndContinue
              : handleConfirmToastClose
        }
        onCancel={
          lifecycle.runningProcessPrompt
            ? lifecycle.dismissRunningProcessPrompt
            : localization.runningProcessPrompt
              ? localization.dismissRunningProcessPrompt
              : handleCancelToastClose
        }
      />

      <UnverifiedVersionDialog
        prompt={lifecycle.runningProcessPrompt ? null : localization.unverifiedVersionPrompt}
        detectedVersion={
          localization.unverifiedVersionPrompt
            ? installedClientVersion(localization.unverifiedVersionPrompt.client, lifecycle.scan)
            : null
        }
        onConfirm={localization.confirmAcceptUnverifiedVersion}
        onCancel={localization.dismissUnverifiedVersionPrompt}
      />
      {!lifecycle.runningProcessPrompt && <MissingPackDialog actions={localization} privacyMode={privacyMode} />}
    </div>
  );
}
