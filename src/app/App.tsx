import { useCallback, useEffect, useState, type CSSProperties } from "react";
import { FlavorProvider, useFlavor } from "./FlavorContext";
import { WorkbenchFooter } from "./WorkbenchFooter";
import { availablePortalClients, ClientPortalPage } from "../features/connections/ClientPortalPage";
import { OperationProgressBar } from "./OperationProgressBar";
import { AuditLogPanel } from "../features/audit/AuditLogPanel";
import { ConnectionsPage } from "../features/connections/ConnectionsPage";
import { InstallationPage } from "../features/lifecycle/InstallationPage";
import { ConfigHealthBanner } from "../features/localization/ConfigHealthBanner";
import { LocalizationPage } from "../features/localization/LocalizationPage";
import { VerificationPanel } from "../features/verification/VerificationPanel";
import { parseStatusBanner } from "../shared/errorCopy";
import { maskSensitive } from "../shared/privacy";
import type { PendingConnectionImport, PortalClient } from "../shared/ipc";
import { useWorkbench } from "./useWorkbench";
import { useConnectionImport } from "./useConnectionImport";
import { usePrivacyMode } from "./usePrivacyMode";
import { WorkbenchHeader } from "./WorkbenchHeader";
import { TabKey, WorkbenchNavigation } from "./WorkbenchNavigation";

export default function App() {
  return <FlavorProvider><Workbench /></FlavorProvider>;
}

function accentStyle(accent?: string | null): CSSProperties | undefined {
  if (!accent) return;
  const luminance = [1, 3, 5].map(i => Number.parseInt(accent.slice(i, i + 2), 16) / 255)
    .map(channel => channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4);
  const dark = 0.2126 * luminance[0] + 0.7152 * luminance[1] + 0.0722 * luminance[2] < 0.18;
  return {
    "--accent": accent,
    "--accent-ink": dark ? "#fff" : "#000",
    "--accent-label": dark ? "color-mix(in srgb, var(--accent) 40%, white)" : accent,
  } as CSSProperties;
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
    return () => { document.title = previous; };
  }, [brandedTitle]);
  const [tab, setTab] = useState<TabKey>("localize");
  const [focusCodexSetup, setFocusCodexSetup] = useState(false);
  const [verificationVisited, setVerificationVisited] = useState(false);
  const [portalEntry, setPortalEntry] = useState<{ id: string; client: PortalClient } | null>(null);
  const openConnections = useCallback(() => { setPortalEntry(null); setTab("connect"); }, []);
  const openPortal = useCallback((request: PendingConnectionImport) => {
    const client = request.client === "codex" ? "codex" : request.client === "claude-desktop" ? "claude" : null;
    if (client && portal?.statusEnabled && availablePortalClients(portal).includes(client)) {
      setPortalEntry({ id: request.id, client });
      setTab("portal");
    }
  }, [portal]);
  const connectionImport = useConnectionImport(openConnections, flavor || flavorFailed ? openPortal : null);
  function navigate(next: TabKey, focusCodex = false) {
    if (connectionImport.pending && (next !== "connect" || connectionImport.pending.kind === "portalStatus")) {
      connectionImport.dismiss(connectionImport.pending.id);
    }
    if (next !== "portal") setPortalEntry(null);
    if (next === "audit") setVerificationVisited(true);
    setFocusCodexSetup(focusCodex);
    setTab(next);
  }
  const privacy = usePrivacyMode();
  const privacyMode = privacy.hidden;
  const { notifications, dismissNotice, audit, lifecycle, localization, verification } = useWorkbench(privacyMode);
  const extraSecrets = verification.apiKey.trim() ? [verification.apiKey.trim()] : [];

  return (
    <div className="app-shell" style={accentStyle(branding?.themeAccent)}>
      <WorkbenchHeader
        privacy={privacy}
        scanning={lifecycle.scanning}
        onRescan={() => lifecycle.refreshAll(true)}
      />
      <WorkbenchNavigation tab={tab} setTab={navigate} auditCount={audit.auditLogs.length} portalLabel={portalClients.length ? portal?.displayName : undefined} />
      {privacy.notice && <p className="banner" data-level="warning" role="alert">{privacy.notice}</p>}

      <OperationProgressBar />
      <ConfigHealthBanner
        health={lifecycle.configHealth}
        privacyMode={privacyMode}
        onRecoverPending={localization.handleRecoverPending}
        onResolveBlocked={localization.handleResolveBlocked}
      />

      {tab === "localize" && (
        <LocalizationPage
          scan={lifecycle.scan}
          privacyMode={privacyMode}
          actions={localization}
          focusCodex={focusCodexSetup}
          handleCodexPortableClone={lifecycle.handleCodexPortableClone}
          handleClaudePortableClone={lifecycle.handleClaudePortableClone}
        />
      )}
      {tab === "install" && <InstallationPage privacyMode={privacyMode} lifecycle={lifecycle} />}
      {tab === "connect" && <ConnectionsPage privacyMode={privacyMode} pendingImport={connectionImport.pending}
        onBeginImportConfirm={connectionImport.beginConfirm} onDismissImport={connectionImport.dismiss}
        onApplied={() => { void audit.refreshAuditLogs(); }} />}
      {tab === "portal" && portal && portalClients.length > 0 && <ClientPortalPage key={portalEntry?.id}
        initialClient={portalEntry?.client} portal={portal} available={portalClients} privacyMode={privacyMode}
        canInstallAntigravityApp={lifecycle.scan?.os === "windows" || lifecycle.scan?.os === "linux"}
        canInstallCodexNativeMcp={Boolean(lifecycle.scan?.os && lifecycle.scan.os !== "browser-preview")}
        canConfigureCodexSidebar={portal.codexInProcessSidebar && lifecycle.scan?.os === "windows" && lifecycle.scan.arch === "x86_64"}
        onConfigureCodexSidebar={() => navigate("localize", true)}
        onSwitchQueued={connectionImport.refreshPending}
        onAuditUpdated={() => { void audit.refreshAuditLogs(); }} />}
      {verificationVisited && (
        <div hidden={tab !== "audit"} style={{ display: tab === "audit" ? "grid" : "none", gap: 14 }}>
          <VerificationPanel privacyMode={privacyMode} verification={verification} onAuditUpdated={() => { void audit.refreshAuditLogs(); }} />
          <AuditLogPanel
            auditLogs={audit.auditLogs}
            privacyMode={privacyMode}
            exportPreview={audit.exportPreview}
            onExportAuditLogs={audit.handleExportAuditLogs}
            onCollectDiagnostics={audit.handleCollectDiagnostics}
          />
        </div>
      )}

      {notifications.map(({ source, message, level }) => {
        const parsedBanner = parseStatusBanner(message);
        return <div key={source} className="banner" data-level={level} role={level === "error" ? "alert" : "status"}>
          <button type="button" className="notice-dismiss" onClick={() => dismissNotice(source, message)} aria-label="关闭通知">×</button>
          <div>{maskSensitive(parsedBanner.primary, privacyMode, extraSecrets)}</div>
          {parsedBanner.detail && (
            <details style={{ marginTop: 6 }}>
              <summary style={{ cursor: "pointer", fontSize: 12 }}>查看技术详情</summary>
              <div className="mono" style={{ marginTop: 4, fontSize: 12 }}>
                {maskSensitive(parsedBanner.detail, privacyMode, extraSecrets)}
              </div>
            </details>
          )}
        </div>;
      })}
      {branding && <WorkbenchFooter branding={branding} />}
    </div>
  );
}
