import { useCallback, useEffect, useRef, useState, type CSSProperties } from "react";
import { FlavorProvider, useFlavor } from "./FlavorContext";
import { WorkbenchFooter } from "./WorkbenchFooter";
import { availablePortalClients, ClientPortalPage } from "../features/connections/ClientPortalPage";
import { OperationProgressBar } from "./OperationProgressBar";
import { AdvancedToolsPage } from "../features/advanced/AdvancedToolsPage";
import { DeepCleanSection } from "../features/lifecycle/DeepCleanSection";
import { ManagedUninstallSection } from "../features/lifecycle/InstallationPage";
import { ConfigHealthBanner } from "../features/localization/ConfigHealthBanner";
import { LocalizationPage, type ClientKey } from "../features/localization/LocalizationPage";
import { ErrorBoundary } from "../shared/ErrorBoundary";
import { parseStatusBanner } from "../shared/errorCopy";
import { maskSensitive } from "../shared/privacy";
import type { PendingConnectionImport, PortalClient } from "../shared/ipc";
import { useThemeMode } from "../ui/usePreferences";
import { useWorkbench } from "./useWorkbench";
import { useConnectionImport } from "./useConnectionImport";
import { useDesktopShortcuts } from "./useDesktopShortcuts";
import { usePrivacyMode } from "./usePrivacyMode";
import { WorkbenchHeader } from "./WorkbenchHeader";
import type { TabKey } from "./WorkbenchNavigation";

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
  const [tab, setTab] = useState<TabKey>("start");
  const [advancedMounted, setAdvancedMounted] = useState(false);
  const [selectedClient, setSelectedClient] = useState<ClientKey | null>(null);
  const [focusCodexSetup, setFocusCodexSetup] = useState(false);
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
    setTab("start");
    if (request?.client === "claude-code" || request?.client === "claude-desktop") {
      setSelectedClient("claude");
    } else if (request?.client === "codex") {
      setSelectedClient("codex");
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
        setTab("portal");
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
      if (next !== "portal") setPortalEntry(null);
      if (focusCodex) {
        setSelectedClient("codex");
      }
      setFocusCodexSetup(focusCodex);
      if (next === "advanced") setAdvancedMounted(true);
      setTab(next);
    },
    [connectionImport],
  );

  const handleSelectClient = useCallback(
    (next: ClientKey) => {
      if (connectionImport.pending && connectionImport.pending.kind !== "portalStatus") {
        const importClient: ClientKey =
          connectionImport.pending.client === "claude-code" ||
          connectionImport.pending.client === "claude-desktop"
            ? "claude"
            : "codex";
        if (next !== importClient) {
          connectionImport.dismiss(connectionImport.pending.id);
        }
      }
      setSelectedClient(next);
    },
    [connectionImport],
  );

  const privacy = usePrivacyMode();
  const privacyMode = privacy.hidden;
  const workbench = useWorkbench(privacyMode);
  const { notifications, dismissNotice, audit, lifecycle, localization, verification } = workbench;
  const extraSecrets = verification.apiKey.trim() ? [verification.apiKey.trim()] : [];

  const handleRescan = useCallback(async () => {
    await lifecycle.refreshAll?.(true);
  }, [lifecycle]);

  useDesktopShortcuts({
    hasPortal: portalClients.length > 0,
    onSelectTab: navigate,
    onTogglePrivacy: privacy.onClick,
    privacyDisabled: privacy.disabled,
  });

  const managedCount = (lifecycle.managedInstalls ?? []).length;

  return (
    <div className="app-shell" style={accentStyle(branding?.themeAccent)}>
      <main className="workspace-scroll" ref={scrollRef}>
        <WorkbenchHeader
          privacy={privacy}
          scanning={Boolean(lifecycle.scanning)}
          onRescan={handleRescan}
          tab={tab}
          setTab={navigate}
          updateCount={lifecycle.clientUpdates?.availableCount ?? 0}
          portalLabel={portalClients.length ? portal?.displayName : undefined}
          theme={theme}
          onToggleTheme={toggleTheme}
          wide={tab === "advanced"}
        />

        <div className={`workspace-inner ${tab === "advanced" ? "workspace-wide" : ""}`}>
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

            <OperationProgressBar />

            <ConfigHealthBanner
              health={lifecycle.configHealth ?? null}
              privacyMode={privacyMode}
              onRecoverPending={localization.handleRecoverPending}
              onResolveBlocked={localization.handleResolveBlocked}
            />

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
              />
            )}

            {tab === "clean" && (
              <div className="stack-md">
                <DeepCleanSection privacyMode={privacyMode} lifecycle={lifecycle} />
                <details className="details-box" open={managedCount > 0}>
                  <summary>
                    便携版卸载{managedCount > 0 ? `（${managedCount} 份）` : ""}
                  </summary>
                  <div className="mt-sm">
                    <ManagedUninstallSection
                      privacyMode={privacyMode}
                      lifecycle={lifecycle}
                      embedded
                    />
                  </div>
                </details>
              </div>
            )}

            {tab === "portal" && portal && portalClients.length > 0 && (
              <ClientPortalPage
                key={portalEntry?.id}
                initialClient={portalEntry?.client}
                portal={portal}
                available={portalClients}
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
                onSwitchQueued={connectionImport.refreshPending}
                onAuditUpdated={() => {
                  void audit.refreshAuditLogs?.();
                }}
              />
            )}

            {advancedMounted && (
              <div hidden={tab !== "advanced"} style={{ display: tab === "advanced" ? "block" : "none" }}>
                <AdvancedToolsPage
                  privacy={privacy}
                  privacyMode={privacyMode}
                  lifecycle={lifecycle}
                  localization={localization}
                  verification={verification}
                  audit={audit}
                />
              </div>
            )}

            {branding && <WorkbenchFooter branding={branding} />}
          </div>
      </main>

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
    </div>
  );
}
