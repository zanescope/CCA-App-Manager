import { LinuxVaultSettings } from "./LinuxVaultSettings";
import { useEffect, useState, type ReactNode } from "react";
import type { PrivacyControl } from "../../app/WorkbenchHeader";
import { handleTabListKeyDown } from "../../ui/tabNavigation";
import { AuditLogPanel } from "../audit/AuditLogPanel";
import type { AuditController } from "../audit/useAuditLogs";
import { ClientCompatibilityPanel } from "../lifecycle/ClientCompatibilityPanel";
import { CodexArchiveImportSection } from "../lifecycle/CodexArchiveImportSection";
import { InstallerCatalogSection } from "../lifecycle/InstallerCatalogSection";
import type { LifecycleController } from "../lifecycle/useLifecycle";
import { ClientPathInspector } from "../localization/ClientPathInspector";
import { PackUpdaterCard } from "../localization/PackUpdaterCard";
import type { LocalizationController } from "../localization/useLocalization";
import type { ManagerUpdateController } from "../updates/useManagerUpdate";
import { VersionManagementPage } from "../updates/VersionManagementPage";
import type { VerificationController } from "../verification/useVerification";
import { VerificationPanel } from "../verification/VerificationPanel";

export type AdvancedSectionKey =
  | "verify"
  | "sources"
  | "packs"
  | "compatibility"
  | "updates"
  | "logs"
  | "portal";

const BASE_SECTIONS: Array<{ id: AdvancedSectionKey; label: string }> = [
  { id: "verify", label: "模型核验" },
  { id: "sources", label: "下载与导入" },
  { id: "packs", label: "词库与路径" },
  { id: "compatibility", label: "版本兼容性" },
  { id: "updates", label: "版本管理" },
  { id: "logs", label: "日志与隐私" },
];

interface AdvancedToolsPageProps {
  active?: boolean;
  privacy: PrivacyControl;
  privacyMode: boolean;
  lifecycle: LifecycleController;
  localization: LocalizationController;
  verification: VerificationController;
  audit: AuditController;
  managerUpdate?: ManagerUpdateController;
  section: AdvancedSectionKey;
  onSectionChange: (next: AdvancedSectionKey) => void;
  portalTab?: { label: string; content: ReactNode } | null;
}

export function AdvancedToolsPage({
  active = true,
  privacy,
  privacyMode,
  lifecycle,
  localization,
  verification,
  audit,
  managerUpdate,
  section,
  onSectionChange,
  portalTab = null,
}: AdvancedToolsPageProps) {
  const sections = portalTab
    ? [...BASE_SECTIONS, { id: "portal" as const, label: portalTab.label }]
    : BASE_SECTIONS;
  const [verifyMounted, setVerifyMounted] = useState(section === "verify");

  useEffect(() => {
    if (section === "portal" && !portalTab) onSectionChange("verify");
    if (section === "verify") setVerifyMounted(true);
  }, [section, portalTab, onSectionChange]);

  const sectionOrder = sections.map((item) => item.id);

  const containerClass =
    active && section === "logs"
      ? "stack-sm advanced-logs"
      : active && section === "updates"
        ? "stack-sm advanced-updates"
        : "stack-sm";

  return (
    <div className={containerClass}>
      <div
        className="subtab-bar"
        role="tablist"
        aria-label="高级工具分类"
        onKeyDown={(event) => handleTabListKeyDown(event, sectionOrder, section, onSectionChange)}
      >
        {sections.map((item) => (
          <button
            key={item.id}
            type="button"
            role="tab"
            aria-selected={section === item.id}
            tabIndex={section === item.id ? 0 : -1}
            className={`subtab-item ${section === item.id ? "active" : ""}`}
            onClick={() => onSectionChange(item.id)}
          >
            {item.label}
          </button>
        ))}
      </div>

      {(verifyMounted || section === "verify") && (
        <div hidden={section !== "verify"} style={{ display: section === "verify" ? "block" : "none" }}>
          <VerificationPanel
            active={active && section === "verify"}
            privacyMode={privacyMode}
            verification={verification}
            onAuditUpdated={() => {
              void audit.refreshAuditLogs?.();
            }}
          />
        </div>
      )}

      {section === "sources" && (
        <div className="stack-sm">
          <InstallerCatalogSection privacyMode={privacyMode} lifecycle={lifecycle} />
          <CodexArchiveImportSection privacyMode={privacyMode} lifecycle={lifecycle} />
        </div>
      )}

      {section === "packs" && (
        <div className="stack-sm">
          <ClientPathInspector
            scan={lifecycle.scan}
            privacyMode={privacyMode}
            actions={localization}
            onCodexPortableClone={lifecycle.handleCodexPortableClone}
            onClaudePortableClone={lifecycle.handleClaudePortableClone}
          />
          <PackUpdaterCard
            privacyMode={privacyMode}
            actions={localization}
            activeSource={lifecycle.activeDownloadSource}
            autoRoute={lifecycle.autoRoute}
            allSources={lifecycle.allDownloadSources}
            onSelectSource={lifecycle.selectDownloadSource}
            defaultExpanded
          />
        </div>
      )}

      {section === "compatibility" && (
        <ClientCompatibilityPanel
          controller={lifecycle.compatibility}
          scan={lifecycle.scan}
          privacyMode={privacyMode}
        />
      )}

      {section === "updates" && managerUpdate && (
        <VersionManagementPage
          privacyMode={privacyMode}
          lifecycle={lifecycle}
          managerUpdate={managerUpdate}
        />
      )}

      {section === "logs" && (
        <div className="stack-sm audit-section">
          {lifecycle?.scan?.os === "linux" && <LinuxVaultSettings />}
          <section className="card card-compact privacy-inline-card" aria-label="隐私遮罩设置">
            <div className="row-between">
              <div className="row-wrap">
                <h3 className="card-title">屏幕与导出隐私遮罩</h3>
                <span className="inline-tip">
                  隐藏本机路径、私有地址、余额与导出日志敏感信息（{privacy.shortcut}）
                </span>
              </div>
              <button
                type="button"
                className="btn btn-sm"
                disabled={privacy.disabled}
                aria-pressed={privacy.hidden}
                onClick={privacy.onClick}
              >
                {privacy.label}
              </button>
            </div>
          </section>

          <AuditLogPanel
            auditLogs={audit.auditLogs}
            privacyMode={privacyMode}
            exportPreview={audit.exportPreview}
            onExportAuditLogs={audit.handleExportAuditLogs}
            onCollectDiagnostics={audit.handleCollectDiagnostics}
            onClearAuditLogs={audit.handleClearAuditLogs}
            onSaveScanSummary={audit.handleSaveScanSummary}
          />
        </div>
      )}

      {active && section === "portal" && portalTab && portalTab.content}
    </div>
  );
}
