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
import { useWorkbench } from "./useWorkbench";
import { useConnectionImport } from "./useConnectionImport";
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
  const { flavor } = useFlavor();
  const branding = flavor?.branding;
  const portal = flavor?.flavorId === "community" ? null : flavor?.clientPortal;
  const portalClients = availablePortalClients(portal);
  const brandedTitle = flavor?.flavorId !== "community" ? branding?.appName : undefined;
  useEffect(() => {
    if (!brandedTitle) return;
    const previous = document.title;
    document.title = brandedTitle;
    return () => { document.title = previous; };
  }, [brandedTitle]);
  const [tab, setTab] = useState<TabKey>("localize");
  const openConnections = useCallback(() => setTab("connect"), []);
  const connectionImport = useConnectionImport(openConnections);
  function navigate(next: TabKey) {
    if (next !== "connect" && connectionImport.pending) connectionImport.dismiss(connectionImport.pending.id);
    setTab(next);
  }
  const [privacyMode, setPrivacyMode] = useState(false);
  const { notifications, dismissNotice, audit, lifecycle, localization, verification } = useWorkbench(privacyMode);
  const extraSecrets = verification.apiKey.trim() ? [verification.apiKey.trim()] : [];

  return (
    <div className="app-shell" style={accentStyle(branding?.themeAccent)}>
      <WorkbenchHeader
        privacyMode={privacyMode}
        scanning={lifecycle.scanning}
        onTogglePrivacy={() => setPrivacyMode((value) => !value)}
        onRescan={() => lifecycle.refreshAll(true)}
      />
      <WorkbenchNavigation tab={tab} setTab={navigate} auditCount={audit.auditLogs.length} portalLabel={portalClients.length ? portal?.displayName : undefined} />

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
          handleCodexPortableClone={lifecycle.handleCodexPortableClone}
        />
      )}
      {tab === "install" && <InstallationPage privacyMode={privacyMode} lifecycle={lifecycle} />}
      {tab === "connect" && <ConnectionsPage privacyMode={privacyMode} pendingImport={connectionImport.pending}
        onBeginImportConfirm={connectionImport.beginConfirm} onDismissImport={connectionImport.dismiss}
        onApplied={() => { void audit.refreshAuditLogs(); }} />}
      {tab === "portal" && portal && portalClients.length > 0 && <ClientPortalPage portal={portal} available={portalClients} privacyMode={privacyMode}
        onSwitchQueued={connectionImport.refreshPending} />}
      {tab === "audit" && (
        <div style={{ display: "grid", gap: 14 }}>
          <VerificationPanel privacyMode={privacyMode} verification={verification} />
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
