import { useState } from "react";
import { OperationCancellation } from "./OperationCancellation";
import { AuditLogPanel } from "../features/audit/AuditLogPanel";
import { ConnectionsPage } from "../features/connections/ConnectionsPage";
import { InstallationPage } from "../features/lifecycle/InstallationPage";
import { ConfigHealthBanner } from "../features/localization/ConfigHealthBanner";
import { LocalizationPage } from "../features/localization/LocalizationPage";
import { VerificationPanel } from "../features/verification/VerificationPanel";
import { parseStatusBanner } from "../shared/errorCopy";
import { maskSensitive } from "../shared/privacy";
import { useWorkbench } from "./useWorkbench";
import { WorkbenchHeader } from "./WorkbenchHeader";
import { TabKey, WorkbenchNavigation } from "./WorkbenchNavigation";

export default function App() {
  const [tab, setTab] = useState<TabKey>("localize");
  const [privacyMode, setPrivacyMode] = useState(false);
  const { statusMessage, audit, lifecycle, localization, verification } = useWorkbench(privacyMode);
  const extraSecrets = verification.apiKey.trim() ? [verification.apiKey.trim()] : [];
  const parsedBanner = statusMessage ? parseStatusBanner(statusMessage) : null;

  return (
    <div className="app-shell">
      <WorkbenchHeader
        privacyMode={privacyMode}
        scanning={lifecycle.scanning}
        onTogglePrivacy={() => setPrivacyMode((value) => !value)}
        onRescan={() => void lifecycle.refreshAll(true)}
      />
      <WorkbenchNavigation tab={tab} setTab={setTab} auditCount={audit.auditLogs.length} />

      <OperationCancellation />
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
      {tab === "connect" && <ConnectionsPage />}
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

      {parsedBanner && (
        <div className="banner">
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
      )}
    </div>
  );
}
