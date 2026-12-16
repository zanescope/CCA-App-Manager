import { useCallback, useEffect, useRef, useState, type CSSProperties } from "react";
import { FlavorProvider, useFlavor } from "./FlavorContext";
import { WorkbenchFooter } from "./WorkbenchFooter";
import { AuditLogPanel } from "../features/audit/AuditLogPanel";
import { availablePortalClients, ClientPortalPage } from "../features/connections/ClientPortalPage";
import { SidebarConnectionsView } from "../features/connections/SidebarConnectionsView";
import { OperationProgressBar } from "./OperationProgressBar";
import { AdvancedToolsPage, type AdvancedSectionKey } from "../features/advanced/AdvancedToolsPage";
import { DeepCleanSection } from "../features/lifecycle/DeepCleanSection";
import { ConfigHealthBanner } from "../features/localization/ConfigHealthBanner";
import { LocalizationPage, type ClientKey } from "../features/localization/LocalizationPage";
import { CLIENT_DISPLAY_NAMES } from "../features/localization/clientMetadata";
import {
  RunningProcessDialog,
  type RunningProcessPrompt,
} from "../features/localization/RunningProcessDialog";
import { UnverifiedVersionDialog } from "../features/localization/UnverifiedVersionDialog";
import {
  SidebarAppManagementPage,
  type SidebarClientSubTab,
} from "../features/localization/SidebarAppManagementPage";
import { VerificationPanel } from "../features/verification/VerificationPanel";
import { useOptionalBusyStore } from "../shared/BusyButton";
import { ErrorBoundary } from "../shared/ErrorBoundary";
import {
  extractRunningProcessNames,
  formatFailureBanner,
  inferClientFromProcessError,
  isBackgroundOnlyProcessError,
  parseStatusBanner,
} from "../shared/errorCopy";
import { maskSensitive } from "../shared/privacy";
import { closeAppProcesses, type PendingConnectionImport, type PortalClient } from "../shared/ipc";
import { useLayoutMode, useThemeMode } from "../ui/usePreferences";
import { useWorkbench } from "./useWorkbench";
import { useConnectionImport } from "./useConnectionImport";
import { useDesktopShortcuts } from "./useDesktopShortcuts";
import { usePrivacyMode } from "./usePrivacyMode";
import { SidebarTopbar, SidebarUtilityBar, WorkbenchHeader } from "./WorkbenchHeader";
import { SidebarNavigation, type SidebarTabKey, type TabKey } from "./WorkbenchNavigation";

interface ToastCloseRequest {
  client: ClientKey;
  processes: string[];
  backgroundOnly: boolean;
  source: string;
  message: string;
}

interface ToastNotificationProps {
  source: string;
  message: string;
  level: "error" | "warning" | "info";
  persist?: boolean;
  privacyMode: boolean;
  extraSecrets: string[];
  onDismiss: (source: string, message: string) => void;
  onRequestCloseClient?: (request: ToastCloseRequest) => void;
}

function ToastNotification({
  source,
  message,
  level,
  persist = false,
  privacyMode,
  extraSecrets,
  onDismiss,
  onRequestCloseClient,
}: ToastNotificationProps) {
  const [hovered, setHovered] = useState(false);
  const dismissRef = useRef(onDismiss);
  dismissRef.current = onDismiss;

  useEffect(() => {
    if (level !== "info" || persist || hovered) return;
    const timer = setTimeout(() => dismissRef.current(source, message), 5000);
    return () => clearTimeout(timer);
  }, [level, persist, hovered, source, message]);

  const parsedBanner = parseStatusBanner(message);
  const inferredClient =
    parsedBanner.code === "process_running" ? inferClientFromProcessError(message) : null;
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
          {inferredClient && onRequestCloseClient && (
            <div className="toast-actions mt-xs">
              <button
                type="button"
                className="btn btn-sm"
                onClick={() =>
                  onRequestCloseClient({
                    client: inferredClient,
                    processes: extractRunningProcessNames(message),
                    backgroundOnly: isBackgroundOnlyProcessError(message),
                    source,
                    message,
                  })
                }
              >
                关闭 {CLIENT_DISPLAY_NAMES[inferredClient]}
              </button>
            </div>
          )}
          {parsedBanner.detail && (
            <details className="mt-xs">
              <summary style={{ cursor: "pointer", fontSize: 12 }}>查看技术详情</summary>
              <div className="mono mt-xxs">{maskSensitive(parsedBanner.detail, privacyMode, extraSecrets)}</div>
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
  return (
    <ErrorBoundary>
      <FlavorProvider>
        <Workbench />
      </FlavorProvider>
    </ErrorBoundary>
  );
}

function accentStyle(accent?: string | null): CSSProperties | undefined {
  if (!accent) return;
  return { "--accent": accent } as CSSProperties;
}

const SIDEBAR_PAGE_HEADINGS: Record<SidebarTabKey, [string, string]> = {
  localize: ["应用管理", "统一管理 Claude、Codex 与 Antigravity 的安装更新、汉化增强、版本备份与残留清理"],
  connect: ["接口配置与切换", "在官方订阅与第三方 API 之间安全切换，密钥仅保存在系统凭据库中"],
  verify: [
    "模型与协议核验",
    "快速检查接口连通性与可用模型，按需验证协议真实性、Token 计量与长上下文（绝不保存 API Key）",
  ],
  audit: ["操作日志", "查看本地操作记录与 SHA-256 校验值，按需导出脱敏诊断包"],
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
    return () => {
      document.title = previous;
    };
  }, [brandedTitle]);

  const [theme, toggleTheme] = useThemeMode();
  const [layout, changeLayout] = useLayoutMode();
  const [tab, setTab] = useState<TabKey>("start");
  const [sidebarTab, setSidebarTab] = useState<SidebarTabKey>("localize");
  const [advancedMounted, setAdvancedMounted] = useState(false);
  const [sidebarVerifyMounted, setSidebarVerifyMounted] = useState(false);
  const [selectedClient, setSelectedClient] = useState<ClientKey | null>(null);
  const [focusCodexSetup, setFocusCodexSetup] = useState(false);
  const [requestedSidebarSubTab, setRequestedSidebarSubTab] = useState<SidebarClientSubTab | null>(null);
  const [requestedAdvancedSection, setRequestedAdvancedSection] = useState<AdvancedSectionKey | null>(null);
  const [portalEntry, setPortalEntry] = useState<{ id: string; client: PortalClient } | null>(null);
  const scrollRef = useRef<HTMLElement>(null);

  useEffect(() => {
    if (scrollRef.current) {
      scrollRef.current.scrollTop = 0;
    }
  }, [layout, tab, sidebarTab]);

  const handleFocusCodexHandled = useCallback(() => {
    setFocusCodexSetup(false);
  }, []);

  const handleRequestedSubTabHandled = useCallback(() => {
    setRequestedSidebarSubTab(null);
  }, []);

  const handleRequestedAdvancedSectionHandled = useCallback(() => {
    setRequestedAdvancedSection(null);
  }, []);

  const openConnections = useCallback((request?: PendingConnectionImport) => {
    setPortalEntry(null);
    setTab("start");
    setSidebarTab("connect");
    if (request?.client === "claude-code" || request?.client === "claude-desktop") {
      setSelectedClient("claude");
    } else if (request?.client === "codex") {
      setSelectedClient("codex");
    } else if (request?.client === "antigravity") {
      setSelectedClient("antigravity");
    } else {
      setSelectedClient("claude");
    }
  }, []);

  const openPortal = useCallback(
    (request: PendingConnectionImport) => {
      const client =
        request.client === "codex" ? "codex" : request.client === "claude-desktop" ? "claude" : null;
      if (client && portal?.statusEnabled && availablePortalClients(portal).includes(client)) {
        setPortalEntry({ id: request.id, client });
        setAdvancedMounted(true);
        setRequestedAdvancedSection("portal");
        setTab("advanced");
        setSidebarTab("portal");
      }
    },
    [portal],
  );

  const connectionImport = useConnectionImport(
    openConnections,
    flavor || flavorFailed ? openPortal : null,
  );

  const navigate = useCallback(
    (next: TabKey, focusCodex = false) => {
      if (
        connectionImport.pending &&
        (next !== "start" || connectionImport.pending.kind === "portalStatus")
      ) {
        connectionImport.dismiss(connectionImport.pending.id);
      }
      if (next !== "portal" && next !== "advanced") setPortalEntry(null);
      if (focusCodex) {
        setSelectedClient("codex");
      }
      setFocusCodexSetup(focusCodex);
      if (next === "portal") {
        setAdvancedMounted(true);
        setRequestedAdvancedSection("portal");
        setTab("advanced");
        return;
      }
      if (next === "advanced") setAdvancedMounted(true);
      setTab(next);
    },
    [connectionImport],
  );

  const navigateSidebar = useCallback(
    (next: SidebarTabKey, focusCodex = false) => {
      if (
        connectionImport.pending &&
        (next !== "connect" || connectionImport.pending.kind === "portalStatus")
      ) {
        connectionImport.dismiss(connectionImport.pending.id);
      }
      if (next !== "portal") setPortalEntry(null);
      if (next === "verify") setSidebarVerifyMounted(true);
      if (focusCodex) {
        setSelectedClient("codex");
      }
      setFocusCodexSetup(focusCodex);
      setSidebarTab(next);
    },
    [connectionImport],
  );

  const handleSelectSidebarTab = useCallback(
    (next: SidebarTabKey) => navigateSidebar(next),
    [navigateSidebar],
  );

  const handleToggleLayout = useCallback(() => {
    if (layout === "dock") {
      if (connectionImport.pending && connectionImport.pending.kind !== "portalStatus") {
        setSidebarTab("connect");
      } else if (tab === "portal" && portalClients.length > 0) {
        setSidebarTab("portal");
      } else if (tab === "advanced") {
        setSidebarTab((prev) => {
          const next = prev === "verify" || prev === "audit" ? prev : "verify";
          if (next === "verify") setSidebarVerifyMounted(true);
          return next;
        });
      } else if (tab === "clean") {
        setRequestedSidebarSubTab("clean");
        setSidebarTab("localize");
      } else {
        setSidebarTab("localize");
      }
      changeLayout("sidebar");
      return;
    }

    if (sidebarTab === "portal" && portalClients.length > 0) {
      setAdvancedMounted(true);
      setRequestedAdvancedSection("portal");
      setTab("advanced");
    } else if (sidebarTab === "verify" || sidebarTab === "audit") {
      setAdvancedMounted(true);
      setTab("advanced");
    } else {
      setTab("start");
    }
    changeLayout("dock");
  }, [changeLayout, connectionImport.pending, layout, portalClients.length, sidebarTab, tab]);

  const handleSelectClient = useCallback(
    (next: ClientKey) => {
      if (connectionImport.pending && connectionImport.pending.kind !== "portalStatus") {
        const importClient: ClientKey =
          connectionImport.pending.client === "claude-code" ||
          connectionImport.pending.client === "claude-desktop"
            ? "claude"
            : connectionImport.pending.client === "antigravity"
              ? "antigravity"
              : "codex";
        if (next !== importClient) {
          connectionImport.dismiss(connectionImport.pending.id);
        }
      }
      setSelectedClient(next);
    },
    [connectionImport],
  );

  const busyStore = useOptionalBusyStore();
  const privacy = usePrivacyMode();
  const privacyMode = privacy.hidden;
  const workbench = useWorkbench(privacyMode);
  const { notifications, publishNotice, dismissNotice, audit, lifecycle, localization, verification } = workbench;
  const extraSecrets = verification.apiKey.trim() ? [verification.apiKey.trim()] : [];
  const [toastCloseState, setToastCloseState] = useState<{
    prompt: RunningProcessPrompt;
    source: string;
    message: string;
  } | null>(null);
  const toastCloseRef = useRef(toastCloseState);
  toastCloseRef.current = toastCloseState;

  const handleRequestToastClose = useCallback(
    (req: ToastCloseRequest) => {
      const scan = lifecycle.scan;
      const installRoot =
        req.client === "claude"
          ? (scan?.claude.installRoot ?? null)
          : req.client === "codex"
            ? (scan?.codex.installRoot ?? null)
            : (scan?.antigravity.installRoot ?? null);
      setToastCloseState({
        source: req.source,
        message: req.message,
        prompt: {
          client: req.client,
          clientName: CLIENT_DISPLAY_NAMES[req.client],
          installRoot,
          processes: req.processes,
          backgroundOnly: req.backgroundOnly,
          mode: "close-only",
          closing: false,
        },
      });
    },
    [lifecycle.scan],
  );

  const handleCancelToastClose = useCallback(() => {
    if (toastCloseRef.current?.prompt.closing) return;
    setToastCloseState(null);
  }, []);

  const handleConfirmToastClose = useCallback(async () => {
    const current = toastCloseRef.current;
    if (!current || current.prompt.closing) return;
    // Close the modal immediately so the user can operate other tabs/clients
    // while the target client exits in the background.
    toastCloseRef.current = null;
    setToastCloseState(null);
    dismissNotice(current.source, current.message);
    const runClose = async () => {
      try {
        await closeAppProcesses(current.prompt.client, current.prompt.installRoot);
        publishNotice(
          "process-close",
          `已关闭 ${current.prompt.clientName}，现在可以重试刚才的操作。`,
          { scope: current.prompt.client },
        );
        if (audit.refreshAuditLogs) {
          void audit.refreshAuditLogs();
        }
      } catch (err) {
        publishNotice(
          "process-close",
          formatFailureBanner(`关闭 ${current.prompt.clientName} 失败`, err),
          { scope: current.prompt.client },
        );
      }
    };
    if (busyStore) {
      await busyStore.run(`close-app:${current.prompt.client}`, runClose);
    } else {
      await runClose();
    }
  }, [audit, busyStore, dismissNotice, publishNotice]);

  const handleRescan = useCallback(async () => {
    window.dispatchEvent(new Event("cca:connection-refresh-requested"));
    await lifecycle.refreshAll?.(true);
  }, [lifecycle]);

  useDesktopShortcuts({
    layout,
    hasPortal: portalClients.length > 0,
    onSelectTab: navigate,
    onSelectSidebarTab: handleSelectSidebarTab,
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

  const isCustomBrand = Boolean(flavor?.flavorId && flavor.flavorId.toLowerCase() !== "community");
  const appName = branding?.appName ?? "CCA-App-Manager";
  const badgeText = branding?.badgeText ?? "";
  const appSubtitle = branding?.subtitle ?? "";
  const monogram = appName.slice(0, 2).toUpperCase();
  const [sidebarPageTitle, sidebarPageSubtitle] =
    sidebarTab === "portal" && portal?.displayName
      ? [portal.displayName, SIDEBAR_PAGE_HEADINGS.portal[1]]
      : SIDEBAR_PAGE_HEADINGS[sidebarTab];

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
    </>
  );

  const floatingToasts = (
    <div className="toast-stack" aria-label="系统通知" aria-live="polite">
      <OperationProgressBar />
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
      {notifications.map(({ source, message, level, persist }) => (
        <ToastNotification
          key={`${source}:${message}`}
          source={source}
          message={message}
          level={level}
          persist={persist}
          privacyMode={privacyMode}
          extraSecrets={extraSecrets}
          onDismiss={dismissNotice}
          onRequestCloseClient={handleRequestToastClose}
        />
      ))}
    </div>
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

              <SidebarNavigation
                tab={sidebarTab}
                setTab={handleSelectSidebarTab}
                auditCount={audit.auditLogs.length}
                updateCount={lifecycle.clientUpdates?.availableCount ?? 0}
                portalLabel={portalClients.length ? portal?.displayName : undefined}
              />
            </div>

            <div className="sidebar-bottom">
              <SidebarUtilityBar
                onSwitchToDock={handleToggleLayout}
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

            <main className="workspace-scroll" ref={scrollRef}>
              <div className="workspace-inner">
                {statusBanners}

                {sidebarTab === "localize" && (
                  <SidebarAppManagementPage
                    scan={lifecycle.scan}
                    privacyMode={privacyMode}
                    actions={localization}
                    lifecycle={lifecycle}
                    selectedClient={selectedClient}
                    onSelectClient={handleSelectClient}
                    requestedSubTab={requestedSidebarSubTab}
                    onRequestedSubTabHandled={handleRequestedSubTabHandled}
                    focusCodex={focusCodexSetup}
                    onFocusCodexHandled={handleFocusCodexHandled}
                    handleCodexPortableClone={lifecycle.handleCodexPortableClone}
                    handleClaudePortableClone={lifecycle.handleClaudePortableClone}
                    renderDialogs={false}
                  />
                )}

                {sidebarTab === "connect" && (
                  <SidebarConnectionsView
                    scan={lifecycle.scan}
                    privacyMode={privacyMode}
                    actions={localization}
                    selectedClient={selectedClient}
                    onSelectClient={handleSelectClient}
                    pendingImport={connectionImport.pending}
                    onBeginImportConfirm={connectionImport.beginConfirm}
                    onDismissImport={connectionImport.dismiss}
                    onApplied={() => {
                      void audit.refreshAuditLogs?.();
                    }}
                    onNotify={connectionNotify}
                  />
                )}

                {sidebarTab === "portal" && portal && portalClients.length > 0 && (
                  <ClientPortalPage
                    key={portalEntry?.id}
                    initialClient={portalEntry?.client}
                    portal={portal}
                    available={portalClients}
                    scan={lifecycle.scan}
                    privacyMode={privacyMode}
                    canInstallAntigravityApp={
                      lifecycle.scan?.os === "windows" || lifecycle.scan?.os === "linux"
                    }
                    canInstallCodexNativeMcp={Boolean(
                      lifecycle.scan?.os && lifecycle.scan.os !== "browser-preview",
                    )}
                    canConfigureCodexSidebar={
                      portal.codexInProcessSidebar &&
                      lifecycle.scan?.os === "windows" &&
                      lifecycle.scan.arch === "x86_64"
                    }
                    onConfigureCodexSidebar={() => navigateSidebar("connect", true)}
                    onConfigureClient={(target) => {
                      setSelectedClient(target);
                      navigateSidebar("connect", target === "codex");
                    }}
                    onSwitchQueued={connectionImport.refreshPending}
                    onAuditUpdated={() => {
                      void audit.refreshAuditLogs?.();
                    }}
                  />
                )}

                {sidebarVerifyMounted && (
                  <div
                    hidden={sidebarTab !== "verify"}
                    style={{ display: sidebarTab === "verify" ? "block" : "none" }}
                  >
                    <VerificationPanel
                      active={sidebarTab === "verify"}
                      privacyMode={privacyMode}
                      verification={verification}
                      onAuditUpdated={() => {
                        void audit.refreshAuditLogs?.();
                      }}
                    />
                  </div>
                )}

                {sidebarTab === "audit" && (
                  <AuditLogPanel
                    auditLogs={audit.auditLogs}
                    privacyMode={privacyMode}
                    exportPreview={audit.exportPreview}
                    onExportAuditLogs={audit.handleExportAuditLogs}
                    onCollectDiagnostics={audit.handleCollectDiagnostics}
                  />
                )}
              </div>
            </main>

            {branding && <WorkbenchFooter branding={branding} />}
          </div>
        </>
      ) : (
        <>
          <main className="workspace-scroll" ref={scrollRef}>
            <WorkbenchHeader
              privacy={privacy}
              scanning={Boolean(lifecycle.scanning)}
              onRescan={handleRescan}
              tab={tab}
              setTab={navigate}
              updateCount={lifecycle.clientUpdates?.availableCount ?? 0}
              layout={layout}
              onToggleLayout={handleToggleLayout}
              theme={theme}
              onToggleTheme={toggleTheme}
            />

            <div className="workspace-inner">
              {statusBanners}

              {tab === "start" && (
                <LocalizationPage
                  scan={lifecycle.scan}
                  privacyMode={privacyMode}
                  actions={localization}
                  lifecycle={lifecycle}
                  selectedClient={selectedClient}
                  onSelectClient={handleSelectClient}
                  focusCodex={focusCodexSetup}
                  onFocusCodexHandled={handleFocusCodexHandled}
                  pendingImport={connectionImport.pending}
                  onBeginImportConfirm={connectionImport.beginConfirm}
                  onDismissImport={connectionImport.dismiss}
                  onAuditUpdated={() => {
                    void audit.refreshAuditLogs?.();
                  }}
                  onConnectionNotice={connectionNotify}
                  renderDialogs={false}
                />
              )}

              {tab === "clean" && (
                <DeepCleanSection privacyMode={privacyMode} lifecycle={lifecycle} />
              )}

              {advancedMounted && (
                <div hidden={tab !== "advanced"} style={{ display: tab === "advanced" ? "block" : "none" }}>
                  <AdvancedToolsPage
                    active={tab === "advanced"}
                    privacy={privacy}
                    privacyMode={privacyMode}
                    lifecycle={lifecycle}
                    localization={localization}
                    verification={verification}
                    audit={audit}
                    requestedSection={requestedAdvancedSection}
                    onRequestedSectionHandled={handleRequestedAdvancedSectionHandled}
                    portalTab={
                      portal && portalClients.length > 0
                        ? {
                            label: portal.displayName,
                            content: (
                              <ClientPortalPage
                                key={portalEntry?.id}
                                initialClient={portalEntry?.client}
                                portal={portal}
                                available={portalClients}
                                scan={lifecycle.scan}
                                privacyMode={privacyMode}
                                canInstallAntigravityApp={
                                  lifecycle.scan?.os === "windows" || lifecycle.scan?.os === "linux"
                                }
                                canInstallCodexNativeMcp={Boolean(
                                  lifecycle.scan?.os && lifecycle.scan.os !== "browser-preview",
                                )}
                                canConfigureCodexSidebar={
                                  portal.codexInProcessSidebar &&
                                  lifecycle.scan?.os === "windows" &&
                                  lifecycle.scan.arch === "x86_64"
                                }
                                onConfigureCodexSidebar={() => navigate("start", true)}
                                onConfigureClient={(target) => {
                                  setSelectedClient(target);
                                  navigate("start", target === "codex");
                                }}
                                onSwitchQueued={connectionImport.refreshPending}
                                onAuditUpdated={() => {
                                  void audit.refreshAuditLogs?.();
                                }}
                              />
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

      {floatingToasts}

      <RunningProcessDialog
        prompt={
          lifecycle.runningProcessPrompt ??
          localization.runningProcessPrompt ??
          toastCloseState?.prompt ??
          null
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
        prompt={localization.unverifiedVersionPrompt}
        detectedVersion={
          localization.unverifiedVersionPrompt?.client === "claude"
            ? (lifecycle.scan?.claude.appVersion ?? null)
            : localization.unverifiedVersionPrompt?.client === "codex"
              ? (lifecycle.scan?.codex.appVersion ?? null)
              : localization.unverifiedVersionPrompt?.client === "antigravity"
                ? (lifecycle.scan?.antigravity.appVersion ?? null)
                : null
        }
        onConfirm={localization.confirmAcceptUnverifiedVersion}
        onCancel={localization.dismissUnverifiedVersionPrompt}
      />
    </div>
  );
}
