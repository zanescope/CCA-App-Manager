import { useEffect, useId, useRef, useState } from "react";
import { handleTabListKeyDown } from "../../ui/tabNavigation";
import { BusyButton } from "../../shared/BusyButton";
import type { AllAppsScanReport } from "../../shared/ipc";
import { ClientBrandLogo } from "../../ui/Icons";
import { Select } from "../../ui/Select";
import { routeOptions } from "../lifecycle/catalogSources";
import { hasNoClientUpdate, isCurrentHostPlatform, NO_UPDATE_LABEL } from "../lifecycle/clientUpdates";
import { DeepCleanSection } from "../lifecycle/DeepCleanSection";
import { ClientCompatibilityPanel } from "../lifecycle/ClientCompatibilityPanel";
import { CodexArchiveImportSection } from "../lifecycle/InstallationPage";
import { InstallerCatalogSection } from "../lifecycle/InstallerCatalogSection";
import type { LifecycleController } from "../lifecycle/useLifecycle";
import { ClaudeRuntimeDialog } from "./ClaudeRuntimeDialog";
import { ClientExtensionsBlock } from "./ClientExtensionsBlock";
import { ClaudeTrackNotice } from "./ClaudeTrackNotice";
import {
  CLIENT_DISPLAY_NAMES,
  CLIENT_ORDER,
  firstDetectedClient,
  formatClientInstallKind,
  formatClientInstallKindTooltip,
  installedClientVersion,
  isBackupPending,
  isClientLocalized,
  type ClientKey,
} from "./clientMetadata";
import { PackUpdaterCard } from "./PackUpdaterCard";
import { PackUpdaterDialog } from "./PackUpdaterDialog";
import { RunningProcessDialog } from "./RunningProcessDialog";
import { SidebarClientHeroCard } from "./SidebarClientHeroCard";
import { UnverifiedVersionDialog } from "./UnverifiedVersionDialog";
import type { LocalizationController } from "./useLocalization";

const SUBTAB_ORDER = ["overview", "install", "compatibility", "clean"] as const;
export type SidebarClientSubTab = typeof SUBTAB_ORDER[number];

export interface SidebarAppManagementPageProps {
  scan: AllAppsScanReport | null;
  privacyMode: boolean;
  actions: LocalizationController;
  lifecycle?: LifecycleController;
  selectedClient?: ClientKey | null;
  onSelectClient?: (client: ClientKey) => void;
  requestedSubTab?: SidebarClientSubTab | null;
  onRequestedSubTabHandled?: () => void;
  onActiveSubTabChange?: (tab: SidebarClientSubTab) => void;
  focusCodex?: boolean;
  onFocusCodexHandled?: () => void;
  handleCodexPortableClone: (sourceRoot: string | null) => Promise<void>;
  handleClaudePortableClone?: (sourceRoot: string | null) => Promise<void>;
  renderDialogs?: boolean;
}

export function SidebarAppManagementPage({
  scan,
  privacyMode,
  actions,
  lifecycle,
  selectedClient,
  onSelectClient,
  requestedSubTab,
  onRequestedSubTabHandled,
  onActiveSubTabChange,
  focusCodex,
  onFocusCodexHandled,
  handleCodexPortableClone,
  handleClaudePortableClone,
  renderDialogs = true,
}: SidebarAppManagementPageProps) {
  const uid = useId();
  const codexHeading = useRef<HTMLHeadingElement>(null);
  const [localSelected, setLocalSelected] = useState<ClientKey | null>(() => (focusCodex ? "codex" : null));
  const [subTabByClient, setSubTabByClient] = useState<Partial<Record<ClientKey, SidebarClientSubTab>>>(() =>
    focusCodex ? { codex: "overview" } : {},
  );
  const [showAllCatalog, setShowAllCatalog] = useState(false);
  const [packDialogOpen, setPackDialogOpen] = useState(false);

  const focusedClient: ClientKey = selectedClient ?? localSelected ?? firstDetectedClient(scan);

  function selectClient(next: ClientKey) {
    if (onSelectClient) {
      onSelectClient(next);
    } else {
      setLocalSelected(next);
    }
  }

  useEffect(() => {
    if (focusCodex) {
      if (onSelectClient) {
        onSelectClient("codex");
      } else {
        setLocalSelected("codex");
      }
      setSubTabByClient((prev) => ({ ...prev, codex: "overview" }));
      codexHeading.current?.focus();
      onFocusCodexHandled?.();
    }
  }, [focusCodex, onFocusCodexHandled, onSelectClient]);

  useEffect(() => {
    if (requestedSubTab) {
      setSubTabByClient((prev) => ({ ...prev, [focusedClient]: requestedSubTab }));
      onRequestedSubTabHandled?.();
    }
  }, [requestedSubTab, focusedClient, onRequestedSubTabHandled]);

  const claudeVersion = installedClientVersion("claude", scan);
  const codexVersion = installedClientVersion("codex", scan);
  const clients: Array<{
    id: ClientKey;
    shortName: string;
    detected: boolean;
    version: string | null;
    kindLabel: string;
    kindTooltip?: string;
    subRight: string;
    subLeft: string;
  }> = [
    {
      id: "claude",
      shortName: "Claude",
      detected: Boolean(scan?.claude.detected),
      version: claudeVersion,
      kindLabel: formatClientInstallKind("claude", scan),
      kindTooltip: formatClientInstallKindTooltip("claude", scan),
      subLeft: claudeVersion
        ? `v${claudeVersion}`
        : scan?.claude.cliDetected
          ? "Code 已就绪"
          : "Code 未检测",
      subRight:
        isBackupPending("claude", scan)
          ? "校验中"
          : isClientLocalized("claude", scan)
            ? "已汉化"
            : scan?.claude.hasBackup
              ? "原版 · 有备份"
              : "暂无备份",
    },
    {
      id: "codex",
      shortName: "Codex",
      detected: Boolean(scan?.codex.detected),
      version: codexVersion,
      kindLabel: formatClientInstallKind("codex", scan),
      kindTooltip: formatClientInstallKindTooltip("codex", scan),
      subLeft: codexVersion
        ? `v${codexVersion}`
        : scan?.codex.cliDetected
          ? "CLI 已就绪"
          : "CLI 未检测",
      subRight:
        isBackupPending("codex", scan)
          ? "校验中"
          : isClientLocalized("codex", scan)
            ? "已汉化"
            : scan?.codex.hasBackup
              ? "原版 · 有备份"
              : "暂无备份",
    },
    {
      id: "antigravity",
      shortName: "Antigravity",
      detected: Boolean(scan?.antigravity.detected),
      version: scan?.antigravity.appVersion ?? null,
      kindLabel: formatClientInstallKind("antigravity", scan),
      kindTooltip: formatClientInstallKindTooltip("antigravity", scan),
      subLeft: scan?.antigravity.appVersion
        ? `v${scan.antigravity.appVersion}`
        : `缓存 ${scan?.antigravity.cacheDirsFound ?? 0} 处`,
      subRight:
        isBackupPending("antigravity", scan)
          ? "校验中"
          : isClientLocalized("antigravity", scan)
            ? "已汉化"
            : scan?.antigravity.hasBackup
              ? "原版 · 有备份"
              : "暂无备份",
    },
  ];

  const availableUpdates = lifecycle?.clientUpdates?.availableCount ?? 0;
  const installedUpdates = Object.values(lifecycle?.clientUpdates?.byClient ?? {}).filter((item) => item.installed);
  const uncertainUpdates = installedUpdates.filter((item) => !hasNoClientUpdate(item.status) && item.status !== "update-available");
  const quickSources = lifecycle?.allDownloadSources ?? [];
  const focusedDetected =
    focusedClient === "codex"
      ? Boolean(scan?.codex.detected)
      : focusedClient === "claude"
        ? Boolean(scan?.claude.detected)
        : Boolean(scan?.antigravity.detected);
  const focusedUpdate = lifecycle?.clientUpdates?.byClient?.[focusedClient] ?? null;
  const activeSubTab: SidebarClientSubTab =
    subTabByClient[focusedClient] ?? (focusedDetected ? "overview" : "install");

  useEffect(() => {
    onActiveSubTabChange?.(activeSubTab);
  }, [activeSubTab, onActiveSubTabChange]);

  function selectSubTab(next: SidebarClientSubTab) {
    setSubTabByClient((prev) => ({ ...prev, [focusedClient]: next }));
  }

  const isInitialScan = !scan && Boolean(lifecycle?.scanning);
  const focusedMeta = clients.find((item) => item.id === focusedClient) ?? clients[0];

  if (isInitialScan) {
    return (
      <div className="stack-md" aria-busy="true">
        <div className="client-switcher-grid" aria-label="正在检测本机客户端">
          {CLIENT_ORDER.map((id) => (
            <div key={id} className="card card-compact skeleton-card">
              <div className="skeleton-line skeleton-w-58" />
              <div className="skeleton-line skeleton-w-82 skeleton-thin" />
            </div>
          ))}
        </div>
        <section className="card skeleton-card" role="status">
          <div className="section-heading-sm">正在扫描本机 Claude、Codex 与 Antigravity 安装状态…</div>
          <div className="skeleton-line skeleton-w-70" />
          <div className="skeleton-line skeleton-w-45" />
        </section>
      </div>
    );
  }

  return (
    <div className="stack-sm">
      {lifecycle && lifecycle.handleCheckClientUpdates && quickSources.length > 0 && (
        <section className="card card-compact update-check-bar" aria-label="版本与词库更新">
          <div className="row-wrap update-check-title-wrap">
            <strong className="extension-title">版本与词库更新</strong>
            {lifecycle.fetchedCatalog ? (
              availableUpdates > 0 ? (
                <span className="status-badge status-warn">发现 {availableUpdates} 个客户端可更新</span>
              ) : uncertainUpdates.length || !installedUpdates.length ? (
                <span className="status-badge status-missing">
                  {uncertainUpdates.length ? `${uncertainUpdates.length} 个客户端版本待核实` : "暂无已确认的客户端版本"}
                </span>
              ) : (
                <span className="status-badge status-ok">已装客户端均为最新</span>
              )
            ) : (
              <span className="status-badge status-missing">手动检查客户端更新</span>
            )}
          </div>
          <div className="catalog-source-controls">
            <Select
              ariaLabel="快速切换更新源"
              size="sm"
              className="catalog-platform-select"
              value={lifecycle.autoRoute ? "auto" : lifecycle.activeDownloadSource?.id ?? ""}
              disabled={lifecycle.busyAction}
              options={routeOptions(quickSources, privacyMode)}
              onChange={(next) => lifecycle.selectDownloadSource?.(next === "auto" ? "" : next)}
            />
            <BusyButton
              busyKey="localize:CheckUpdates"
              className="btn btn-sm"
              disabled={(lifecycle.globalBusy ?? lifecycle.busyAction) || !lifecycle.activeDownloadSource}
              onAction={() => lifecycle.handleCheckClientUpdates()}
            >
              检查客户端更新
            </BusyButton>
            <button
              type="button"
              className="btn btn-sm"
              onClick={() => setPackDialogOpen(true)}
            >
              更新词库
            </button>
          </div>
        </section>
      )}

      <div
        className="client-switcher-grid"
        role="tablist"
        aria-label="选择客户端工作区"
        onKeyDown={(e) => handleTabListKeyDown(e, CLIENT_ORDER, focusedClient, selectClient)}
      >
        {clients.map((c) => {
          const active = c.id === focusedClient;
          const upd = lifecycle?.clientUpdates?.byClient?.[c.id];
          return (
            <button
              key={c.id}
              id={`${uid}-client-tab-${c.id}`}
              type="button"
              role="tab"
              aria-selected={active}
              aria-controls={`${uid}-client-panel`}
              tabIndex={active ? 0 : -1}
              data-client-switch={c.id}
              className={`client-switcher-card ${active ? "active" : ""}`}
              onClick={() => selectClient(c.id)}
            >
              <div className="switcher-top">
                <span className="switcher-identity">
                  <span className={`sidebar-client-emblem ${c.detected ? "" : "dimmed"}`} aria-hidden="true">
                    <ClientBrandLogo client={c.id} size={15} />
                  </span>
                  <span className="switcher-name">{c.shortName}</span>
                </span>
                {upd?.status === "update-available" ? (
                  <span className="status-badge status-warn">
                    {upd.latestVersion ? `可更新 v${upd.latestVersion}` : "MSIX 版本待校验"}
                  </span>
                ) : (
                  <span
                    className={`status-badge ${c.detected ? "status-ok" : "status-missing"}`}
                    title={c.kindTooltip}
                  >
                    {c.kindLabel}
                  </span>
                )}
              </div>
              <div className="switcher-meta">
                <span className={c.version ? "mono" : undefined}>{c.subLeft}</span>
                <span>{hasNoClientUpdate(upd?.status) ? NO_UPDATE_LABEL : c.subRight}</span>
              </div>
            </button>
          );
        })}
      </div>

      <div
        id={`${uid}-client-panel`}
        role="tabpanel"
        aria-labelledby={`${uid}-client-tab-${focusedClient}`}
        className="stack-sm"
      >
        <SidebarClientHeroCard
          key={focusedClient}
          client={focusedClient}
          scan={scan}
          privacyMode={privacyMode}
          actions={actions}
          lifecycle={lifecycle}
          handleCodexPortableClone={handleCodexPortableClone}
          handleClaudePortableClone={handleClaudePortableClone}
          codexHeadingRef={codexHeading}
        />

        {lifecycle && (
          <section className="card card-compact app-subtab-shell" aria-label="当前客户端管理面板">
            <div className="app-subtab-bar row-between">
              <div
                className="segmented-well app-subtabs"
                role="tablist"
                aria-label="当前客户端管理分区"
                onKeyDown={(e) => handleTabListKeyDown(e, SUBTAB_ORDER, activeSubTab, selectSubTab)}
              >
                <button
                  id={`${uid}-subtab-overview`}
                  type="button"
                  role="tab"
                  aria-selected={activeSubTab === "overview"}
                  aria-controls={`${uid}-subpanel-overview`}
                  tabIndex={activeSubTab === "overview" ? 0 : -1}
                  data-app-subtab="overview"
                  className={`seg-tab app-subtab ${activeSubTab === "overview" ? "active" : ""}`}
                  onClick={() => selectSubTab("overview")}
                >
                  <span>汉化与扩展</span>
                </button>
                <button
                  id={`${uid}-subtab-install`}
                  type="button"
                  role="tab"
                  aria-selected={activeSubTab === "install"}
                  aria-controls={`${uid}-subpanel-install`}
                  tabIndex={activeSubTab === "install" ? 0 : -1}
                  data-app-subtab="install"
                  className={`seg-tab app-subtab ${activeSubTab === "install" ? "active" : ""}`}
                  onClick={() => selectSubTab("install")}
                >
                  <span>安装与更新</span>
                  {focusedUpdate?.status === "update-available" && (
                    <span className="nav-badge nav-badge-warn">新</span>
                  )}
                  {!focusedDetected && (
                    <span className="status-badge status-missing badge-micro">未安装</span>
                  )}
                </button>
                <button
                  id={`${uid}-subtab-compatibility`}
                  type="button"
                  role="tab"
                  aria-selected={activeSubTab === "compatibility"}
                  aria-controls={`${uid}-subpanel-compatibility`}
                  tabIndex={activeSubTab === "compatibility" ? 0 : -1}
                  data-app-subtab="compatibility"
                  className={`seg-tab app-subtab ${activeSubTab === "compatibility" ? "active" : ""}`}
                  onClick={() => selectSubTab("compatibility")}
                >
                  <span>版本兼容性</span>
                </button>
                <button
                  id={`${uid}-subtab-clean`}
                  type="button"
                  role="tab"
                  aria-selected={activeSubTab === "clean"}
                  aria-controls={`${uid}-subpanel-clean`}
                  tabIndex={activeSubTab === "clean" ? 0 : -1}
                  data-app-subtab="clean"
                  className={`seg-tab app-subtab ${activeSubTab === "clean" ? "active" : ""}`}
                  onClick={() => selectSubTab("clean")}
                >
                  <span>清理与卸载</span>
                </button>
              </div>
              {activeSubTab === "overview" && (
                <ClaudeTrackNotice inline disabled={lifecycle?.busyByClient?.[focusedClient] ?? lifecycle?.busyAction} client={focusedClient} privacyMode={privacyMode} scan={scan} actions={actions} />
              )}
            </div>

            <div className="app-subtab-body">
              {activeSubTab === "overview" && (
                <div
                  id={`${uid}-subpanel-overview`}
                  role="tabpanel"
                  aria-labelledby={`${uid}-subtab-overview`}
                  className="stack-sm"
                >
                  <div className="overview-grid" aria-label="当前客户端状态概览">
                    <div className="overview-tile" title={focusedMeta.kindTooltip}>
                      <span className="overview-tile-label">安装类型</span>
                      <span className="overview-tile-value">{focusedMeta.kindLabel}</span>
                    </div>
                    <div className="overview-tile">
                      <span className="overview-tile-label">已安装版本</span>
                      <span className={`overview-tile-value ${focusedMeta.version ? "mono" : ""}`}>
                        {focusedMeta.version ? `v${focusedMeta.version}` : "待检测"}
                      </span>
                    </div>
                    <div className="overview-tile">
                      <span className="overview-tile-label">版本备份</span>
                      <span className="overview-tile-value">{focusedMeta.subRight}</span>
                    </div>
                    <div className="overview-tile">
                      <span className="overview-tile-label">命令行与环境</span>
                      <span className="overview-tile-value">
                        {focusedClient === "codex"
                          ? scan?.codex.cliDetected
                            ? "Codex CLI 已就绪"
                            : "Codex CLI 未检测"
                          : focusedClient === "claude"
                            ? scan?.claude.cliDetected
                              ? "Claude Code CLI 已就绪"
                              : "Claude Code CLI 未检测"
                            : `缓存目录 ${scan?.antigravity.cacheDirsFound ?? 0} 处`}
                      </span>
                    </div>
                  </div>

                  <ClientExtensionsBlock
                    client={focusedClient}
                    scan={scan}
                    actions={actions}
                  />

                  <PackUpdaterCard
                    privacyMode={privacyMode}
                    actions={actions}
                    activeSource={lifecycle.activeDownloadSource}
                    autoRoute={lifecycle.autoRoute}
                    allSources={lifecycle.allDownloadSources}
                    onSelectSource={lifecycle.selectDownloadSource}
                    embedded
                  />
                </div>
              )}

              {activeSubTab === "install" && (
                <div
                  id={`${uid}-subpanel-install`}
                  role="tabpanel"
                  aria-labelledby={`${uid}-subtab-install`}
                  className="stack-sm"
                >
                  <div className="subtab-scope-row">
                    <span className="inline-tip">
                      安装包筛选：{showAllCatalog ? "显示全部应用" : `仅显示 ${CLIENT_DISPLAY_NAMES[focusedClient]}`}
                    </span>
                    <div className="seg" role="group" aria-label="安装包显示范围">
                      <button
                        type="button"
                        className={!showAllCatalog ? "active" : ""}
                        onClick={() => setShowAllCatalog(false)}
                      >
                        仅看 {CLIENT_DISPLAY_NAMES[focusedClient]}
                      </button>
                      <button
                        type="button"
                        className={showAllCatalog ? "active" : ""}
                        onClick={() => setShowAllCatalog(true)}
                      >
                        全部应用
                      </button>
                    </div>
                  </div>

                  <InstallerCatalogSection
                    privacyMode={privacyMode}
                    lifecycle={lifecycle}
                    filterAppId={showAllCatalog ? undefined : focusedClient}
                    embedded
                    compactSourceBar
                  />

                  {focusedClient === "codex" && (
                    <details className="details-box">
                      <summary>导入本地 Codex 安装包（.zip / .msix，升级后自动重新汉化）</summary>
                      <div className="mt-sm">
                        <CodexArchiveImportSection privacyMode={privacyMode} lifecycle={lifecycle} embedded />
                      </div>
                    </details>
                  )}
                </div>
              )}

              {activeSubTab === "compatibility" && (
                <div
                  id={`${uid}-subpanel-compatibility`}
                  role="tabpanel"
                  aria-labelledby={`${uid}-subtab-compatibility`}
                >
                  <ClientCompatibilityPanel
                    controller={lifecycle.compatibility}
                    scan={scan}
                    privacyMode={privacyMode}
                    embedded
                  />
                </div>
              )}

              {activeSubTab === "clean" && (
                <div
                  id={`${uid}-subpanel-clean`}
                  role="tabpanel"
                  aria-labelledby={`${uid}-subtab-clean`}
                  className="stack-md"
                >
                  <DeepCleanSection
                    privacyMode={privacyMode}
                    lifecycle={lifecycle}
                    lockedApp={focusedClient}
                    embedded
                  />
                </div>
              )}
            </div>
          </section>
        )}
      </div>

      {renderDialogs && (
        <RunningProcessDialog
          prompt={actions.runningProcessPrompt}
          onConfirm={actions.confirmCloseAndContinue}
          onCancel={actions.dismissRunningProcessPrompt}
        />
      )}

      <PackUpdaterDialog
        open={packDialogOpen}
        client={focusedClient}
        isLocalized={isClientLocalized(focusedClient, scan)}
        privacyMode={privacyMode}
        activeSource={lifecycle?.activeDownloadSource}
        autoRoute={lifecycle?.autoRoute}
        allSources={lifecycle?.allDownloadSources}
        actions={actions}
        onClose={() => setPackDialogOpen(false)}
      />
      {lifecycle && (
        <ClaudeRuntimeDialog
          open={Boolean(lifecycle.claudeRuntimeDialogOpen)}
          busy={Boolean(lifecycle.busyByClient?.claude ?? lifecycle.busyAction)}
          activeCopyLabel={formatClientInstallKind("claude", scan)}
          activeVersion={scan?.claude.appVersion ?? scan?.claudeMsixPackageVersion}
          catalogDesktopVersion={
            lifecycle.fetchedCatalog?.apps.find(
              (item) => item.id === "claude-desktop" && isCurrentHostPlatform(scan, item.platform),
            )?.version ?? null
          }
          lastNotice={lifecycle.claudeRuntimeNotice}
          onRun={(mode) => lifecycle.handleClaudeRuntime(mode)}
          onClose={() => lifecycle.closeClaudeRuntimeDialog?.()}
        />
      )}

      {renderDialogs && (
        <UnverifiedVersionDialog
          prompt={actions.unverifiedVersionPrompt}
          detectedVersion={
            actions.unverifiedVersionPrompt
              ? (scan?.[actions.unverifiedVersionPrompt.client]?.appVersion ?? null)
              : null
          }
          onConfirm={actions.confirmAcceptUnverifiedVersion}
          onCancel={actions.dismissUnverifiedVersionPrompt}
        />
      )}
    </div>
  );
}
