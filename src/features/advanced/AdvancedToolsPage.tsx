import { useEffect, useState, type KeyboardEvent, type ReactNode } from "react";
import type { PrivacyControl } from "../../app/WorkbenchHeader";
import { AuditLogPanel } from "../audit/AuditLogPanel";
import type { AuditController } from "../audit/useAuditLogs";
import { ClientCompatibilityPanel } from "../lifecycle/ClientCompatibilityPanel";
import { CodexArchiveImportSection } from "../lifecycle/InstallationPage";
import { InstallerCatalogSection } from "../lifecycle/InstallerCatalogSection";
import type { LifecycleController } from "../lifecycle/useLifecycle";
import { ClientPathInspector } from "../localization/ClientPathInspector";
import { PackUpdaterCard } from "../localization/PackUpdaterCard";
import type { LocalizationController } from "../localization/useLocalization";
import type { VerificationController } from "../verification/useVerification";
import { VerificationPanel } from "../verification/VerificationPanel";

export type AdvancedSectionKey = "verify" | "sources" | "packs" | "compatibility" | "logs" | "portal";

const BASE_SECTIONS: Array<{ id: AdvancedSectionKey; label: string }> = [
  { id: "verify", label: "模型核验" },
  { id: "sources", label: "下载与导入" },
  { id: "packs", label: "词库与路径" },
  { id: "compatibility", label: "版本兼容性" },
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
  initialSection?: AdvancedSectionKey;
  requestedSection?: AdvancedSectionKey | null;
  onRequestedSectionHandled?: () => void;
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
  initialSection = "verify",
  requestedSection = null,
  onRequestedSectionHandled,
  portalTab = null,
}: AdvancedToolsPageProps) {
  const sections = portalTab
    ? [...BASE_SECTIONS, { id: "portal" as const, label: portalTab.label }]
    : BASE_SECTIONS;
  const startingSection =
    requestedSection && (requestedSection !== "portal" || Boolean(portalTab))
      ? requestedSection
      : initialSection;
  const [section, setSection] = useState<AdvancedSectionKey>(startingSection);
  const [verifyMounted, setVerifyMounted] = useState(startingSection === "verify");

  useEffect(() => {
    if (!requestedSection) return;
    if (requestedSection === "portal" && !portalTab) {
      onRequestedSectionHandled?.();
      return;
    }
    if (requestedSection === "verify") setVerifyMounted(true);
    setSection(requestedSection);
    onRequestedSectionHandled?.();
  }, [requestedSection, portalTab, onRequestedSectionHandled]);

  useEffect(() => {
    if (section === "portal" && !portalTab) {
      setSection("verify");
      setVerifyMounted(true);
    }
  }, [section, portalTab]);

  function selectSection(next: AdvancedSectionKey) {
    if (next === "verify") setVerifyMounted(true);
    setSection(next);
  }

  function handleTabKeyDown(event: KeyboardEvent<HTMLElement>) {
    const idx = sections.findIndex((item) => item.id === section);
    if (idx < 0) return;
    let nextIdx: number | null = null;
    if (event.key === "ArrowRight") nextIdx = (idx + 1) % sections.length;
    else if (event.key === "ArrowLeft") nextIdx = (idx - 1 + sections.length) % sections.length;
    else if (event.key === "Home") nextIdx = 0;
    else if (event.key === "End") nextIdx = sections.length - 1;
    if (nextIdx === null) return;
    event.preventDefault();
    selectSection(sections[nextIdx].id);
  }

  return (
    <div className={active && section === "logs" ? "stack-sm advanced-logs" : "stack-sm"}>
      <div
        className="subtab-bar"
        role="tablist"
        aria-label="高级工具分类"
        onKeyDown={handleTabKeyDown}
      >
        {sections.map((item) => (
          <button
            key={item.id}
            type="button"
            role="tab"
            aria-selected={section === item.id}
            tabIndex={section === item.id ? 0 : -1}
            className={`subtab-item ${section === item.id ? "active" : ""}`}
            onClick={() => selectSection(item.id)}
          >
            {item.label}
          </button>
        ))}
      </div>

      {verifyMounted && (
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

      {section === "logs" && (
        <div className="stack-sm audit-section">
          <section className="card card-compact privacy-inline-card" aria-label="隐私遮罩设置">
            <div className="row-between">
              <div className="row-wrap">
                <h3 className="card-title">屏幕与导出隐私遮罩</h3>
                <span className="inline-tip">
                  隐藏本机路径、私有地址、余额与导出日志敏感信息（Ctrl+Shift+P）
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
          />
        </div>
      )}

      {active && section === "portal" && portalTab && portalTab.content}
    </div>
  );
}
