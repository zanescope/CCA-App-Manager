import { useState } from "react";
import { AuditLogPanel } from "../features/audit/AuditLogPanel";
import { ConnectionsPage } from "../features/connections/ConnectionsPage";
import { InstallationPage } from "../features/lifecycle/InstallationPage";
import { LocalizationPage } from "../features/localization/LocalizationPage";
import { VerificationPanel } from "../features/verification/VerificationPanel";
import { maskSensitive } from "../shared/privacy";
import { useWorkbench } from "./useWorkbench";
import { WorkbenchHeader } from "./WorkbenchHeader";
import { TabKey, WorkbenchNavigation } from "./WorkbenchNavigation";

export default function App() {
  const [tab, setTab] = useState<TabKey>("localize");
  const [privacyMode, setPrivacyMode] = useState(false);
  const { statusMessage, audit, lifecycle, localization, verification } = useWorkbench();

  return (
    <div className="app-shell">
      <WorkbenchHeader
        privacyMode={privacyMode}
        scanning={lifecycle.scanning}
        onTogglePrivacy={() => setPrivacyMode((value) => !value)}
        onRescan={() => void lifecycle.refreshAll(true)}
      />
      <WorkbenchNavigation tab={tab} setTab={setTab} auditCount={audit.auditLogs.length} />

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
          <AuditLogPanel auditLogs={audit.auditLogs} privacyMode={privacyMode} />
        </div>
      )}

      {statusMessage && (
        <div className="banner">
          {maskSensitive(
            statusMessage,
            privacyMode,
            verification.apiKey.trim() ? [verification.apiKey.trim()] : [],
          )}
        </div>
      )}
    </div>
  );
}
