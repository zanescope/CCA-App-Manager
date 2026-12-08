import { useEffect, useRef, useState } from "react";
import { AuditLogPanel } from "../features/audit/AuditLogPanel";
import { ClientPortalPage } from "../features/connections/ClientPortalPage";
import { ConnectionsPage } from "../features/connections/ConnectionsPage";
import type { Client } from "../features/connections/ProviderFields";

const CLAUDE_SLOT_CLIENTS: Client[] = ["claude-code", "claude-desktop"];
import { DeepCleanSection } from "../features/lifecycle/DeepCleanSection";
import { CodexArchiveImportSection, ManagedUninstallSection } from "../features/lifecycle/InstallationPage";
import { InstallerCatalogSection } from "../features/lifecycle/InstallerCatalogSection";
import {
  ClientExtensionsBlock,
  ClientLocalizationCard,
  PackUpdaterCard,
  type ClientKey,
} from "../features/localization/LocalizationPage";
import { VerificationPanel } from "../features/verification/VerificationPanel";
import type { Branding, ClientPortal, PendingConnectionImport, PortalClient } from "../shared/ipc";
import type { LayoutMode, ThemeMode } from "../ui/usePreferences";
import {
  ActivityIcon,
  ArrowRightIcon,
  ChevronDownIcon,
  DownloadIcon,
  FileTextIcon,
  PackageIcon,
  ShieldIcon,
} from "../ui/Icons";
import { GlobalToolbarActions, UtilityIconBar, type PrivacyControl } from "./WorkbenchHeader";
import { WorkbenchFooter } from "./WorkbenchFooter";
import type { useWorkbench } from "./useWorkbench";

export type VendorTabKey = ClientKey | "verify" | "audit";

type WorkbenchData = ReturnType<typeof useWorkbench>;

interface VendorWorkspaceProps {
  vendorTab: VendorTabKey;
  onSelectVendorTab: (tab: VendorTabKey) => void;
  branding?: Branding | null;
  portal: ClientPortal | null;
  portalClients: PortalClient[];
  portalEntry: { id: string; client: PortalClient } | null;
  privacy: PrivacyControl;
  privacyMode: boolean;
  theme: ThemeMode;
  onToggleTheme: () => void;
  layout: LayoutMode;
  onToggleLayout: () => void;
  workbench: WorkbenchData;
  pendingImport: PendingConnectionImport | null;
  onBeginImportConfirm: (id: string) => void;
  onDismissImport: (id: string) => void;
  onRefreshPendingImport: () => void;
  statusBanners: React.ReactNode;
}

export function VendorWorkspace({
  vendorTab,
  onSelectVendorTab,
  branding,
  portal,
  portalClients,
  portalEntry,
  privacy,
  privacyMode,
  theme,
  onToggleTheme,
  layout,
  onToggleLayout,
  workbench,
  pendingImport,
  onBeginImportConfirm,
  onDismissImport,
  onRefreshPendingImport,
  statusBanners,
}: VendorWorkspaceProps) {
  const { audit, lifecycle, localization, verification } = workbench;
  const scan = lifecycle.scan;
  const codexHeading = useRef<HTMLHeadingElement>(null);
  const scrollRef = useRef<HTMLElement>(null);
  const [verificationVisited, setVerificationVisited] = useState(vendorTab === "verify");
  const [codexMaintOpen, setCodexMaintOpen] = useState(false);
  const [claudeMaintOpen, setClaudeMaintOpen] = useState(false);
  const [deepCleanOpenByClient, setDeepCleanOpenByClient] = useState<Partial<Record<ClientKey, boolean>>>({});
  const [downloadOpenByClient, setDownloadOpenByClient] = useState<Partial<Record<ClientKey, boolean>>>({});

  useEffect(() => {
    if (vendorTab === "verify") {
      setVerificationVisited(true);
    }
    if (scrollRef.current) {
      scrollRef.current.scrollTop = 0;
    }
  }, [vendorTab]);

  const renderClientDeepCleanCard = (client: ClientKey, label: string) => {
    const open = Boolean(deepCleanOpenByClient[client]);
    return (
      <section className="card card-compact">
        <div className={`card-header ${open ? "" : "card-header-tight"}`}>
          <div className="row-wrap">
            <ShieldIcon size={15} />
            <strong className="section-heading-sm">{label} 卸载与残留清理</strong>
            <span className="status-badge status-ok">先预览再执行 · 默认保留个人数据</span>
          </div>
          <button
            type="button"
            className="btn btn-sm"
            aria-expanded={open}
            onClick={() =>
              setDeepCleanOpenByClient((prev) => ({ ...prev, [client]: !open }))
            }
          >
            {open ? "收起" : "展开清理与卸载"}
            <span className={`chevron-icon ${open ? "rotated" : ""}`}>
              <ChevronDownIcon size={14} />
            </span>
          </button>
        </div>
        {open && (
          <div className="divider-top">
            <DeepCleanSection
              privacyMode={privacyMode}
              lifecycle={lifecycle}
              lockedApp={client}
              embedded={true}
            />
          </div>
        )}
      </section>
    );
  };

  const isDownloadOpen = (client: ClientKey, detected: boolean) =>
    downloadOpenByClient[client] ??
    (!detected || lifecycle.clientUpdates?.byClient?.[client]?.status === "update-available");

  const renderClientDownloadCard = (client: ClientKey, label: string, detected: boolean) => {
    const open = isDownloadOpen(client, detected);
    const upd = lifecycle.clientUpdates?.byClient?.[client];
    return (
      <section className="card card-compact">
        <div className={`card-header ${open ? "" : "card-header-tight"}`}>
          <div className="row-wrap">
            <DownloadIcon size={15} />
            <strong className="section-heading-sm">{label} 版本更新与安装包下载</strong>
            {upd?.status === "update-available" && upd.latestVersion && (
              <span className="status-badge status-warn">有新版本 v{upd.latestVersion}</span>
            )}
            {!detected && <span className="status-badge status-warn">未安装 · 可从镜像源下载</span>}
          </div>
          <button
            type="button"
            className="btn btn-sm"
            aria-expanded={open}
            onClick={() =>
              setDownloadOpenByClient((prev) => ({ ...prev, [client]: !open }))
            }
          >
            {open ? "收起" : "展开更新与下载"}
            <span className={`chevron-icon ${open ? "rotated" : ""}`}>
              <ChevronDownIcon size={14} />
            </span>
          </button>
        </div>
        {open && (
          <div className="divider-top">
            <InstallerCatalogSection
              privacyMode={privacyMode}
              lifecycle={lifecycle}
              filterAppId={client}
              embedded={true}
            />
          </div>
        )}
      </section>
    );
  };

  const detectedCount = [scan?.codex.detected, scan?.claude.detected, scan?.antigravity.detected].filter(Boolean).length;
  const codexManagedCount = lifecycle.managedInstalls.filter((r) => r.appId.toLowerCase().includes("codex")).length;
  const claudeManagedCount = lifecycle.managedInstalls.filter((r) => r.appId.toLowerCase().includes("claude")).length;

  const canInstallAntigravityApp = scan?.os === "windows" || scan?.os === "linux";
  const canInstallCodexNativeMcp = Boolean(scan?.os && scan.os !== "browser-preview");
  const canConfigureCodexSidebar = Boolean(portal?.codexInProcessSidebar && scan?.os === "windows" && scan.arch === "x86_64");

  const appName = branding?.appName ?? "CCA-App-Manager";
  const monogram = appName.slice(0, 2).toUpperCase();

  const renderEmbeddedPortal = (client: PortalClient) => {
    if (!portal || !portalClients.includes(client)) return null;
    return (
      <ClientPortalPage
        key={portalEntry?.client === client ? portalEntry.id : `vendor-portal-${client}`}
        lockedClient={client}
        portal={portal}
        available={portalClients}
        privacyMode={privacyMode}
        canInstallAntigravityApp={canInstallAntigravityApp}
        canInstallCodexNativeMcp={canInstallCodexNativeMcp}
        canConfigureCodexSidebar={canConfigureCodexSidebar}
        onConfigureCodexSidebar={() => {
          onSelectVendorTab("codex");
          codexHeading.current?.focus();
        }}
        onSwitchQueued={onRefreshPendingImport}
        onAuditUpdated={() => { void audit.refreshAuditLogs(); }}
      />
    );
  };

  return (
    <>
      {/* Scheme V Single-Row Lightweight Topbar */}
      <header className="vendor-topbar">
        <div className="vendor-topbar-left">
          <div className="vendor-brand-inline">
            {branding?.logoDataUrl ? (
              <img className="brand-logo" src={branding.logoDataUrl} alt="" />
            ) : (
              <span className="brand-mark" aria-hidden="true">{monogram}</span>
            )}
            <h1 className="brand-title">
              <span className="brand-name-text">{appName}</span>
            </h1>
          </div>

          <nav className="vendor-bar" aria-label="三大客户端入口">
            {(
              [
                ["codex", "Codex", Boolean(scan?.codex.detected)],
                ["claude", "Claude", Boolean(scan?.claude.detected)],
                ["antigravity", "Antigravity", Boolean(scan?.antigravity.detected)],
              ] as Array<[ClientKey, string, boolean]>
            ).map(([id, label, detected]) => {
              const hasUpdate =
                lifecycle.clientUpdates?.byClient?.[id]?.status === "update-available";
              return (
                <button
                  key={id}
                  type="button"
                  className={`vendor-tab ${vendorTab === id ? "active" : ""}`}
                  aria-current={vendorTab === id ? "page" : undefined}
                  onClick={() => onSelectVendorTab(id)}
                >
                  <span className={`status-dot ${detected ? "detected" : "missing"}`} aria-hidden="true" />
                  <span>{label}</span>
                  {hasUpdate && <span className="nav-badge nav-badge-warn">新</span>}
                </button>
              );
            })}
          </nav>

          <span className="topbar-divider" aria-hidden="true" />

          <nav className="vendor-tools-nav" aria-label="通用工具">
            <button
              type="button"
              className={`tool-tab ${vendorTab === "verify" ? "active" : ""}`}
              aria-current={vendorTab === "verify" ? "page" : undefined}
              onClick={() => onSelectVendorTab("verify")}
            >
              <ActivityIcon size={14} />
              <span>模型核验</span>
            </button>
            <button
              type="button"
              className={`tool-tab ${vendorTab === "audit" ? "active" : ""}`}
              aria-current={vendorTab === "audit" ? "page" : undefined}
              onClick={() => onSelectVendorTab("audit")}
            >
              <FileTextIcon size={14} />
              <span>日志与词库</span>
              {audit.auditLogs.length > 0 && (
                <span className="nav-badge">{audit.auditLogs.length > 99 ? "99+" : audit.auditLogs.length}</span>
              )}
            </button>
          </nav>
        </div>

        <GlobalToolbarActions
          privacy={privacy}
          scanning={lifecycle.scanning}
          onRescan={() => lifecycle.refreshAll(true)}
          compactScan={true}
        />
      </header>

      {/* Single-Column Centered Content Canvas with 4-Tier Priority Ordering */}
      <main className="workspace-scroll" ref={scrollRef}>
        <div className={`workspace-inner ${vendorTab === "audit" ? "workspace-wide" : ""}`}>
          {statusBanners}

          {vendorTab === "codex" && (
            <>
              {/* Tier 1: Compact Codex Identity & Quick Localization */}
              <ClientLocalizationCard
                client="codex"
                scan={scan}
                privacyMode={privacyMode}
                actions={localization}
                lifecycle={lifecycle}
                handleCodexPortableClone={lifecycle.handleCodexPortableClone}
                handleClaudePortableClone={lifecycle.handleClaudePortableClone}
                codexHeadingRef={codexHeading}
                headerOnly={true}
              />

              {/* Tier 2: High-Frequency Daily Workspace — Codex Slot Switch */}
              <ConnectionsPage
                lockedClient="codex"
                privacyMode={privacyMode}
                pendingImport={
                  pendingImport && (pendingImport.client === "codex" || pendingImport.kind === "rejected" || !pendingImport.client)
                    ? pendingImport
                    : null
                }
                onBeginImportConfirm={onBeginImportConfirm}
                onDismissImport={onDismissImport}
                onApplied={() => { void audit.refreshAuditLogs(); }}
              />

              {/* Tier 3: Codex Extensions & Branded Portal */}
              <ClientExtensionsBlock client="codex" scan={scan} privacyMode={privacyMode} actions={localization} />
              {renderEmbeddedPortal("codex")}
              {renderClientDownloadCard("codex", "Codex", Boolean(scan?.codex.detected))}
              {renderClientDeepCleanCard("codex", "Codex")}

              {/* Tier 4: Low-Frequency Maintenance & Destructive Uninstall (Collapsed by Default) */}
              <section className="card card-compact">
                <div className={`card-header ${codexMaintOpen ? "" : "card-header-tight"}`}>
                  <div className="row-wrap">
                    <PackageIcon size={15} />
                    <strong className="section-heading-sm">便携版离线更新与分级卸载（L1–L4）</strong>
                    <span className="status-badge status-missing">由本工具管理 {codexManagedCount} 份</span>
                  </div>
                  <button
                    type="button"
                    className="btn btn-sm"
                    aria-expanded={codexMaintOpen}
                    onClick={() => setCodexMaintOpen((v) => !v)}
                  >
                    {codexMaintOpen ? "收起" : "展开管理"}
                    <span className={`chevron-icon ${codexMaintOpen ? "rotated" : ""}`}>
                      <ChevronDownIcon size={14} />
                    </span>
                  </button>
                </div>
                {codexMaintOpen && (
                  <div className="stack-lg divider-top-tight">
                    <CodexArchiveImportSection privacyMode={privacyMode} lifecycle={lifecycle} embedded={true} />
                    <div className="divider-top">
                      <ManagedUninstallSection privacyMode={privacyMode} lifecycle={lifecycle} filterAppId="codex" embedded={true} />
                    </div>
                  </div>
                )}
              </section>
            </>
          )}

          {vendorTab === "claude" && (
            <>
              {/* Tier 1: Compact Claude Identity & Localization (1-line slim strip when undetected) */}
              <ClientLocalizationCard
                client="claude"
                scan={scan}
                privacyMode={privacyMode}
                actions={localization}
                lifecycle={lifecycle}
                handleCodexPortableClone={lifecycle.handleCodexPortableClone}
                handleClaudePortableClone={lifecycle.handleClaudePortableClone}
                headerOnly={true}
              />

              {/* Tier 2: High-Frequency Daily Workspace — Claude Code / Claude Desktop Slot Switch */}
              <ConnectionsPage
                allowedClients={CLAUDE_SLOT_CLIENTS}
                privacyMode={privacyMode}
                pendingImport={
                  pendingImport && (pendingImport.client === "claude-code" || pendingImport.client === "claude-desktop")
                    ? pendingImport
                    : null
                }
                onBeginImportConfirm={onBeginImportConfirm}
                onDismissImport={onDismissImport}
                onApplied={() => { void audit.refreshAuditLogs(); }}
              />

              {/* Tier 3: Unified Client Extensions & Branded Portal */}
              <ClientExtensionsBlock client="claude" scan={scan} privacyMode={privacyMode} actions={localization} />
              {renderEmbeddedPortal("claude")}
              {renderClientDownloadCard("claude", "Claude", Boolean(scan?.claude.detected))}
              {renderClientDeepCleanCard("claude", "Claude")}

              {/* Tier 4: Managed Portable Uninstall (Shown when Claude managed installs exist) */}
              {claudeManagedCount > 0 && (
                <section className="card card-compact">
                  <div className={`card-header ${claudeMaintOpen ? "" : "card-header-tight"}`}>
                    <div className="row-wrap">
                      <PackageIcon size={15} />
                      <strong className="section-heading-sm">便携版分级卸载（L1–L4）</strong>
                      <span className="status-badge status-ok">默认保留聊天记录</span>
                    </div>
                    <button
                      type="button"
                      className="btn btn-sm"
                      aria-expanded={claudeMaintOpen}
                      onClick={() => setClaudeMaintOpen((v) => !v)}
                    >
                      {claudeMaintOpen ? "收起" : "展开卸载"}
                      <span className={`chevron-icon ${claudeMaintOpen ? "rotated" : ""}`}>
                        <ChevronDownIcon size={14} />
                      </span>
                    </button>
                  </div>
                  {claudeMaintOpen && (
                    <div className="divider-top-tight">
                      <ManagedUninstallSection privacyMode={privacyMode} lifecycle={lifecycle} filterAppId="claude" embedded={true} />
                    </div>
                  )}
                </section>
              )}
            </>
          )}

          {vendorTab === "antigravity" && (
            <>
              {/* Tier 1: Compact Antigravity Identity & Quick Localization */}
              <ClientLocalizationCard
                client="antigravity"
                scan={scan}
                privacyMode={privacyMode}
                actions={localization}
                lifecycle={lifecycle}
                handleCodexPortableClone={lifecycle.handleCodexPortableClone}
                handleClaudePortableClone={lifecycle.handleClaudePortableClone}
                headerOnly={true}
              />

              {/* Tier 2: Client Notes, Native Bottom Bar / Gateway & Branded Portal */}
              <ClientExtensionsBlock client="antigravity" scan={scan} privacyMode={privacyMode} actions={localization} />
              {renderEmbeddedPortal("antigravity")}
              {renderClientDownloadCard("antigravity", "Antigravity", Boolean(scan?.antigravity.detected))}
              {renderClientDeepCleanCard("antigravity", "Antigravity")}

              {/* Tier 3: Quick Companion Link to Gemini Verification */}
              <section className="card card-compact">
                <div className="client-hero-row">
                  <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
                    <ActivityIcon size={16} />
                    <div>
                      <div style={{ fontWeight: 700, fontSize: 13.5 }}>Gemini / Antigravity 协议与模型核验</div>
                      <div className="brand-sub">测试第三方 Gemini 兼容端点真实性、Token 计量与长上下文召回（不保存 Key）</div>
                    </div>
                  </div>
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => {
                      verification.setProtocol("gemini");
                      onSelectVendorTab("verify");
                    }}
                  >
                    前往模型核验
                    <ArrowRightIcon size={13} />
                  </button>
                </div>
              </section>
            </>
          )}

          {verificationVisited && (
            <div hidden={vendorTab !== "verify"} style={{ display: vendorTab === "verify" ? "flex" : "none", flexDirection: "column", gap: 14 }}>
              <VerificationPanel
                privacyMode={privacyMode}
                verification={verification}
                onAuditUpdated={() => { void audit.refreshAuditLogs(); }}
              />
            </div>
          )}

          {vendorTab === "audit" && (
            <>
              <PackUpdaterCard privacyMode={privacyMode} actions={localization} />
              <AuditLogPanel
                auditLogs={audit.auditLogs}
                privacyMode={privacyMode}
                exportPreview={audit.exportPreview}
                onExportAuditLogs={audit.handleExportAuditLogs}
                onCollectDiagnostics={audit.handleCollectDiagnostics}
              />
            </>
          )}
        </div>
      </main>

      {/* Slim 32px Docked Status Bar (Non-<footer> so community baseline keeps footer === null!) */}
      <div className="status-bar">
        <div className="status-bar-group">
          <span className="telemetry-dot">● 无数据上报</span>
          <span>{scan ? `${scan.os} · ${scan.arch}` : "本地离线模式"}</span>
          <span>· 已检测到 {detectedCount}/3 个应用</span>
        </div>
        <div className="status-bar-group">
          <UtilityIconBar
            layout={layout}
            onToggleLayout={onToggleLayout}
            theme={theme}
            onToggleTheme={onToggleTheme}
            variant="statusbar"
          />
          {branding ? <WorkbenchFooter branding={branding} /> : <span>AGPL-3.0-only</span>}
        </div>
      </div>
    </>
  );
}
