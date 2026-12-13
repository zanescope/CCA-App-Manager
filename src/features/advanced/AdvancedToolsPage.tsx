import { useState, type KeyboardEvent } from "react";
import type { PrivacyControl } from "../../app/WorkbenchHeader";
import { AuditLogPanel } from "../audit/AuditLogPanel";
import type { AuditController } from "../audit/useAuditLogs";
import { CodexArchiveImportSection } from "../lifecycle/InstallationPage";
import { InstallerCatalogSection } from "../lifecycle/InstallerCatalogSection";
import type { LifecycleController } from "../lifecycle/useLifecycle";
import { ClientPathInspector } from "../localization/ClientPathInspector";
import { PackUpdaterCard } from "../localization/PackUpdaterCard";
import type { LocalizationController } from "../localization/useLocalization";
import type { VerificationController } from "../verification/useVerification";
import { VerificationPanel } from "../verification/VerificationPanel";

export type AdvancedSectionKey = "verify" | "sources" | "packs" | "logs";

const SECTIONS: Array<{ id: AdvancedSectionKey; label: string }> = [
  { id: "verify", label: "模型核验" },
  { id: "sources", label: "下载与导入" },
  { id: "packs", label: "词库与路径" },
  { id: "logs", label: "日志与隐私" },
];

interface AdvancedToolsPageProps {
  privacy: PrivacyControl;
  privacyMode: boolean;
  lifecycle: LifecycleController;
  localization: LocalizationController;
  verification: VerificationController;
  audit: AuditController;
  initialSection?: AdvancedSectionKey;
}

export function AdvancedToolsPage({
  privacy,
  privacyMode,
  lifecycle,
  localization,
  verification,
  audit,
  initialSection = "verify",
}: AdvancedToolsPageProps) {
  const [section, setSection] = useState<AdvancedSectionKey>(initialSection);
  const [verifyMounted, setVerifyMounted] = useState(initialSection === "verify");

  function selectSection(next: AdvancedSectionKey) {
    if (next === "verify") setVerifyMounted(true);
    setSection(next);
  }

  function handleTabKeyDown(event: KeyboardEvent<HTMLElement>) {
    const idx = SECTIONS.findIndex((item) => item.id === section);
    if (idx < 0) return;
    let nextIdx: number | null = null;
    if (event.key === "ArrowRight") nextIdx = (idx + 1) % SECTIONS.length;
    else if (event.key === "ArrowLeft") nextIdx = (idx - 1 + SECTIONS.length) % SECTIONS.length;
    else if (event.key === "Home") nextIdx = 0;
    else if (event.key === "End") nextIdx = SECTIONS.length - 1;
    if (nextIdx === null) return;
    event.preventDefault();
    selectSection(SECTIONS[nextIdx].id);
  }

  return (
    <div className="stack-sm">
      <div
        className="subtab-bar"
        role="tablist"
        aria-label="高级工具分类"
        onKeyDown={handleTabKeyDown}
      >
        {SECTIONS.map((item) => (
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

      {section === "logs" && (
        <div className="stack-sm">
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
    </div>
  );
}
