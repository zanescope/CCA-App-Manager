import { LastChecked } from "../lifecycle/LastChecked";
import { useEffect, useId, useRef, useState } from "react";
import { handleTabListKeyDown } from "../../ui/tabNavigation";
import { BusyButton, useBusyAction } from "../../shared/BusyButton";
import type { AllAppsScanReport, PendingConnectionImport } from "../../shared/ipc";
import { CheckIcon, ClientBrandLogo } from "../../ui/Icons";
import { StepMoreMenu } from "../../ui/StepMoreMenu";
import { claudeRuntimeMenu } from "../lifecycle/useClaudeRuntime";
import { ClientConnections } from "../connections/ClientConnections";
import { downloadSourceLabel } from "../lifecycle/catalogSources";
import { clientInstallView } from "../lifecycle/clientInstallView";
import { hasNoClientUpdate, isCurrentHostPlatform, NO_UPDATE_LABEL } from "../lifecycle/clientUpdates";
import { SourceRouteMenu } from "../lifecycle/SourceRouteMenu";
import { useInstallerVersionDialog } from "../lifecycle/InstallerCatalogSection";
import type { LifecycleController } from "../lifecycle/useLifecycle";
import { ClaudeRuntimeDialog } from "./ClaudeRuntimeDialog";
import { ClientExtensionsBlock } from "./ClientExtensionsBlock";
import { ClaudeTrackNotice } from "./ClaudeTrackNotice";
import { ClientLocalizationCard } from "./ClientLocalizationCard";
import {
  CLIENT_DISPLAY_NAMES,
  CLIENT_ORDER,
  clientLaunchInfo,
  currentCompatibility,
  firstDetectedClient,
  formatClientInstallKind,
  isClientLocalized,
  installedClientVersion,
  type ClientKey,
} from "./clientMetadata";
import { PackUpdaterCard } from "./PackUpdaterCard";
import { PackUpdaterDialog } from "./PackUpdaterDialog";
import { RunningProcessDialog } from "./RunningProcessDialog";
import { UnverifiedVersionDialog } from "./UnverifiedVersionDialog";
import type { LocalizationController } from "./useLocalization";

export { PackUpdaterCard };
export type { ClientKey };

export interface LocalizationPageProps {
  scan: AllAppsScanReport | null;
  privacyMode: boolean;
  actions: LocalizationController;
  lifecycle?: LifecycleController;
  selectedClient?: ClientKey | null;
  onSelectClient?: (client: ClientKey) => void;
  focusCodex?: boolean;
  onFocusCodexHandled?: () => void;
  pendingImport?: PendingConnectionImport | null;
  onBeginImportConfirm?: (id: string) => void;
  onDismissImport?: (id: string) => void;
  onAuditUpdated?: () => void;
  onConnectionNotice?: (notice: { text: string; error?: boolean; client: string }) => void;
  handleCodexPortableClone?: (sourceRoot: string | null) => Promise<void>;
  handleClaudePortableClone?: (sourceRoot: string | null) => Promise<void>;
  renderDialogs?: boolean;
}

export function LocalizationPage({
  scan,
  privacyMode,
  actions,
  lifecycle,
  selectedClient,
  onSelectClient,
  focusCodex,
  onFocusCodexHandled,
  pendingImport,
  onBeginImportConfirm,
  onDismissImport,
  onAuditUpdated,
  onConnectionNotice,
  renderDialogs = true,
}: LocalizationPageProps) {
  const uid = useId();
  const codexPluginControl = useRef<HTMLSpanElement>(null);
  const codexTabBtn = useRef<HTMLButtonElement>(null);
  const [localSelected, setLocalSelected] = useState<ClientKey | null>(() => (focusCodex ? "codex" : null));
  const [routeMenuOpen, setRouteMenuOpen] = useState(false);
  const [step1MenuOpen, setStep1MenuOpen] = useState(false);
  const { openVersionPicker, openFromMenu, menuTrigger, versionDialog } = useInstallerVersionDialog(lifecycle, privacyMode);
  const [packDialogOpen, setPackDialogOpen] = useState(false);

  const focusedClient: ClientKey = selectedClient ?? localSelected ?? firstDetectedClient(scan);
  const switching = useBusyAction(`${focusedClient}:TrackProtocol`).pending;
  const compatibility = currentCompatibility(focusedClient, scan, lifecycle?.compatibility?.report);

  function selectClient(next: ClientKey) {
    setRouteMenuOpen(false);
    setStep1MenuOpen(false);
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
      const control = codexPluginControl.current;
      (control?.querySelector<HTMLInputElement>("input:enabled") ?? control ?? codexTabBtn.current)?.focus();
      onFocusCodexHandled?.();
    }
  }, [focusCodex, onFocusCodexHandled, onSelectClient]);

  const isInitialScan = !scan && Boolean(lifecycle?.scanning);
  if (isInitialScan) {
    return (
      <div className="stack-md" aria-busy="true">
        <section className="card skeleton-card" role="status">
          <div className="section-heading-sm">正在检测本机客户端…</div>
          <div className="skeleton-line skeleton-w-70" />
          <div className="skeleton-line skeleton-w-45" />
        </section>
      </div>
    );
  }

  const detectedByClient: Record<ClientKey, boolean> = {
    claude: Boolean(scan?.claude.detected),
    codex: Boolean(scan?.codex.detected),
    antigravity: Boolean(scan?.antigravity.detected),
  };

  const detected = detectedByClient[focusedClient];
  const isLocalized = isClientLocalized(focusedClient, scan);

  const { active, target, targetLabel, updateInfo, cached, canInstall } = clientInstallView(lifecycle, focusedClient);
  const localVersion = target && updateInfo?.inAppVersion && !/^\d+(\.\d+){3}$/.test(target.version)
    ? updateInfo.inAppVersion
    : updateInfo?.remoteEntry ? updateInfo.localVersion : installedClientVersion(focusedClient, scan);
  const inAppVersion = updateInfo?.inAppVersion ?? (focusedClient === "codex" &&
    scan?.codex.installKind === "msix-store" ? scan.codexMsixAppVersion : null);
  const needsUpdate = updateInfo?.status === "update-available";
  const updateCached = Boolean(needsUpdate && cached);
  const installDetected = updateInfo?.remoteEntry ? updateInfo.installed : detected;
  const channelLabel = active?.label ?? (scan?.os === "windows" && updateInfo?.remoteEntry &&
    (scan[focusedClient].installKind === "portable" || (focusedClient === "claude" && scan.claude.installKind === "msix-store"))
    ? (updateInfo.installKind === "portable" ? "便携版" : focusedClient === "claude" ? "官网版" : "系统版")
    : null);
  const step1Done = installDetected && (!needsUpdate || active?.ambiguousInstaller);
  const step2State: "active" | "done" | "waiting" = !detected
    ? "waiting"
    : isLocalized
      ? "done"
      : step1Done
        ? "active"
        : "waiting";
  const step3Active =
    Boolean(pendingImport && pendingImport.kind !== "portalStatus") || (step1Done && isLocalized);

  const {
    installRoot: focusedInstallRoot,
    canLaunchCodexPortable,
    storeOriginalRootForMenu,
    canLaunchClient,
  } = clientLaunchInfo(focusedClient, scan, Boolean(actions.handleLaunchApp));

  const activeSource = lifecycle?.activeDownloadSource;
  const activeSourceLabel = activeSource
    ? downloadSourceLabel(activeSource, privacyMode)
    : null;
  const clientName = CLIENT_DISPLAY_NAMES[focusedClient];
  const canInstallOneClick = Boolean(lifecycle?.handleOneClickInstallClient && activeSource);
  const installBusy = switching || (lifecycle?.busyByClient?.[focusedClient] ?? lifecycle?.busyAction);
  const versionPicker = lifecycle && (
    <button
      type="button"
      className="btn step-inline-btn"
      aria-haspopup="dialog"
      disabled={installBusy}
      onClick={() => openVersionPicker({ client: focusedClient })}
    >
      版本选择
    </button>
  );
  const launchKindLabel = detected ? formatClientInstallKind(focusedClient, scan) : null;
  const launchTitle = canLaunchClient
    ? `打开 ${clientName}${launchKindLabel ? `（${launchKindLabel}）` : ""}`
    : !detected
      ? `安装 ${clientName} 后可打开`
      : `请先完成第 2 步生成便携副本`;

  return (
    <div className="stack-md">
      {/* Top Tactile Recessed Client Segmented Well + Right Action Group */}
      <div className={`client-well-wrap ${routeMenuOpen ? "client-well-wrap--menu-open" : ""}`}>
        <div
          className="segmented-well client-well"
          role="tablist"
          aria-label="选择客户端"
          onKeyDown={(e) => handleTabListKeyDown(e, CLIENT_ORDER, focusedClient, selectClient)}
        >
          {CLIENT_ORDER.map((id) => {
            const active = id === focusedClient;
            const isInstalled = detectedByClient[id];
            return (
              <button
                key={id}
                ref={id === "codex" ? codexTabBtn : undefined}
                id={`${uid}-client-tab-${id}`}
                type="button"
                role="tab"
                aria-selected={active}
                aria-controls={`${uid}-client-panel`}
                tabIndex={active ? 0 : -1}
                data-client-switch={id}
                className={`seg-tab ${active ? "active" : ""}`}
                onClick={() => selectClient(id)}
              >
                <span className="client-logo-glyph" aria-hidden="true">
                  <ClientBrandLogo client={id} size={15} />
                </span>
                <span>{CLIENT_DISPLAY_NAMES[id]}</span>
                <span
                  className={`status-dot ${isInstalled ? "detected" : "missing"}`}
                  aria-label={isInstalled ? "已安装" : "未安装"}
                />
              </button>
            );
          })}
        </div>

        <div className="client-action-group" role="group" aria-label="客户端快捷操作">
          <BusyButton
            busyKey={canLaunchCodexPortable ? "codex:LaunchCodexPortable" : `${focusedClient}:LaunchApp`}
            className="btn client-launch-btn"
            disabled={switching || !canLaunchClient}
            title={launchTitle}
            onAction={() =>
              canLaunchCodexPortable
                ? actions.handleLaunchCodexPortable(focusedInstallRoot)
                : actions.handleLaunchApp(focusedClient, focusedInstallRoot)
            }
          >
            打开应用
          </BusyButton>

          {lifecycle && (lifecycle.allDownloadSources?.length ?? 0) > 1 && (
            <SourceRouteMenu
              variant="button"
              buttonClassName="btn client-route-btn"
              sources={lifecycle.allDownloadSources ?? []}
              activeSourceId={activeSource?.id ?? ""}
              autoRoute={lifecycle.autoRoute}
              activeSourceLabel={activeSourceLabel}
              privacyMode={privacyMode}
              disabled={Boolean(lifecycle.busyAction)}
              open={routeMenuOpen}
              onOpenChange={setRouteMenuOpen}
              onSelect={(next) => lifecycle.selectDownloadSource(next)}
            />
          )}
        </div>
      </div>

      {/* 3-Step Vertical Task Flow (identical vertical alignment across all 3 clients) */}
      <div
        id={`${uid}-client-panel`}
        role="tabpanel"
        aria-labelledby={`${uid}-client-tab-${focusedClient}`}
        className="step-stack"
      >
        {/* Step 1: Install / Update Client */}
        <section
          className={`step-card step-card--row ${step1Done ? "step-card--done" : "step-card--active"} ${step1MenuOpen ? "step-card--menu-open" : ""}`}
          aria-label="第 1 步：安装客户端"
        >
          <div className="step-header">
            <div className="step-title-group">
              <span
                className={`step-index ${step1Done ? "step-index--done" : "step-index--active"}`}
                aria-hidden="true"
              >
                {step1Done ? <CheckIcon size={14} /> : "1"}
              </span>
              <h3 className="step-heading">
                {step1Done ? "安装客户端" : needsUpdate ? `更新 ${clientName}` : `安装 ${clientName}`}
              </h3>
              {targetLabel && (
                <span className={`step-summary step-summary--truncate ${canInstall || updateInfo?.status === "up-to-date" ? "" : "text-warn"}`}
                  title={targetLabel}>
                  {localVersion && updateInfo?.status !== "up-to-date" ? `已安装 v${localVersion} · ` : ""}
                  {targetLabel}
                </span>
              )}
              {!targetLabel && step1Done && (
                <span className="step-summary step-summary--truncate"
                  data-dual-version={inAppVersion && inAppVersion !== localVersion ? "true" : undefined}
                  title={inAppVersion && inAppVersion !== localVersion
                    ? `MSIX 包 v${localVersion}（应用内版本 ${inAppVersion}）`
                    : updateInfo?.versionNote ?? undefined}>
                  {channelLabel && inAppVersion && inAppVersion !== localVersion
                    ? channelLabel : (channelLabel ? channelLabel + " · " : "") + "已安装"}{localVersion ? ` v${localVersion}` : ""}
                  {hasNoClientUpdate(updateInfo?.status) ? ` · ${NO_UPDATE_LABEL}` : ""}
                  {inAppVersion && inAppVersion !== localVersion
                    ? `（应用内 ${inAppVersion}）`
                    : ""}
                </span>
              )}
              {!targetLabel && needsUpdate && (
                <span className={`status-badge ${updateCached ? "status-ok" : "status-warn"}`}>
                  {channelLabel && channelLabel + " · "}{updateInfo?.latestVersion
                    ? `v${updateInfo.latestVersion} ${updateCached ? "已下载" : "可用"}`
                    : "MSIX 版本待校验"}
                </span>
              )}
              {!targetLabel && !step1Done && !needsUpdate && activeSourceLabel && (
                <span className="step-summary step-summary--truncate" title={`当前线路：${activeSourceLabel}`}>
                  {activeSourceLabel}
                </span>
              )}
              {!(focusedClient === "claude" && active && active.channel !== "system") &&
                <LastChecked at={lifecycle?.lastCheckedAt} />}
            </div>

            {step1Done && lifecycle && (
              <div className="step-inline-actions">
                {versionPicker}
                <BusyButton
                  busyKey={`step1:CheckUpdates:${focusedClient}`}
                  className="btn step-inline-btn"
                  disabled={
                    installBusy ||
                    !activeSource
                  }
                  onAction={() => lifecycle.handleCheckClientUpdates(focusedClient)}
                >
                  检查更新
                </BusyButton>
                <StepMoreMenu
                  ariaLabel="更多安装操作"
                  triggerRef={menuTrigger}
                  disabled={lifecycle.busyByClient?.[focusedClient] ?? lifecycle.busyAction}
                  onOpenChange={setStep1MenuOpen}
                  items={[
                    ...(focusedClient === "claude" && scan?.claude.appAsarPath
                      ? claudeRuntimeMenu(lifecycle.handleClaudeRuntime, lifecycle.openClaudeRuntimeDialog)
                      : []),
                    ...(storeOriginalRootForMenu && actions.handleLaunchApp
                      ? [
                          {
                            id: "open-store-original",
                            label: focusedClient === "codex" ? "打开官方 MSIX 版" : "打开商店原版",
                            onSelect: () =>
                              actions.handleLaunchApp(focusedClient, storeOriginalRootForMenu),
                          },
                        ]
                      : []),
                    {
                      id: "reinstall",
                      label: "重新安装",
                      disabled: !canInstallOneClick,
                      opensDialog: true,
                      onSelect: () => openFromMenu(focusedClient),
                    },
                  ]}
                />
              </div>
            )}

            {!step1Done && lifecycle && (
              <div className="step-inline-actions">
                {versionPicker}
                <BusyButton
                  busyKey={`step1:Install:${focusedClient}`}
                  className="btn btn-primary step-cta-btn"
                  title={
                    targetLabel ?? (needsUpdate
                      ? updateCached && updateInfo?.latestVersion
                        ? `本地已缓存 v${updateInfo.latestVersion}，更新前会刷新清单`
                        : focusedClient === "claude" && active?.channel === "portable" ? "从本机商店版同步到便携版" : "刷新安装包清单并更新"
                      : focusedClient === "codex" && scan?.os === "windows"
                        ? "默认使用最新的官方离线 MSIX，指定版本请点「版本选择」"
                        : "安装当前来源推荐的最新版本")
                  }
                  disabled={
                    installBusy ||
                    !canInstallOneClick || !canInstall
                  }
                  onAction={() => lifecycle.handleOneClickInstallClient(focusedClient)}
                >
                  {needsUpdate ? "一键更新" : "一键下载并安装"}
                </BusyButton>
                {needsUpdate && (
                  <StepMoreMenu
                    ariaLabel="更多安装操作"
                    triggerRef={menuTrigger}
                    disabled={lifecycle.busyByClient?.[focusedClient] ?? lifecycle.busyAction}
                    onOpenChange={setStep1MenuOpen}
                    items={[
                      ...(focusedClient === "claude" && scan?.claude.appAsarPath
                      ? claudeRuntimeMenu(lifecycle.handleClaudeRuntime, lifecycle.openClaudeRuntimeDialog)
                      : []),
                      {
                        id: "check-updates",
                        label: "检查更新",
                        disabled: !activeSource,
                        onSelect: () => lifecycle.handleCheckClientUpdates(focusedClient),
                      },
                      ...(storeOriginalRootForMenu && actions.handleLaunchApp
                        ? [
                            {
                              id: "open-store-original",
                              label: focusedClient === "codex" ? "打开官方 MSIX 版" : "打开商店原版",
                              onSelect: () =>
                                actions.handleLaunchApp(focusedClient, storeOriginalRootForMenu),
                            },
                          ]
                        : []),
                      {
                        id: "reinstall",
                        label: "重新安装",
                        disabled: !canInstallOneClick,
                        opensDialog: true,
                        onSelect: () => openFromMenu(focusedClient),
                      },
                    ]}
                  />
                )}
              </div>
            )}
          </div>
        </section>

        {/* Step 2: Interface Localization */}
        <ClientLocalizationCard
          client={focusedClient}
          scan={scan}
          compatibility={compatibility}
          actions={actions}
          stepState={step2State}
          onOpenPackUpdater={() => setPackDialogOpen(true)}
        />

        {/* Step 3: API / Connection Configuration */}
        <section
          className={`step-card ${step3Active ? "step-card--active" : ""}`}
          aria-label="第 3 步：配置接口"
        >
          <ClientConnections
            client={focusedClient}
            scan={scan}
            actions={actions}
            lifecycle={lifecycle}
            privacyMode={privacyMode}
            codexPluginControl={codexPluginControl}
            pendingImport={pendingImport}
            onBeginImportConfirm={onBeginImportConfirm}
            onDismissImport={onDismissImport}
            onAuditUpdated={onAuditUpdated}
            onConnectionNotice={onConnectionNotice}
            prominent={step3Active}
            heading={
              <>
                <span className={`step-index ${step3Active ? "step-index--active" : ""}`} aria-hidden="true">
                  3
                </span>
                <h3 className="step-heading">配置接口</h3>
              </>
            }
          />
        </section>

        {/* CLI-only optional extras (Claude Code statusLine); desktop config plugins live inside Step 3 */}
        <ClientExtensionsBlock
          client={focusedClient}
          scan={scan}
          actions={actions}
        />
      </div>

      {renderDialogs && (
        <RunningProcessDialog
          prompt={actions.runningProcessPrompt}
          onConfirm={actions.confirmCloseAndContinue}
          onCancel={actions.dismissRunningProcessPrompt}
        />
      )}

      {versionDialog}
      <PackUpdaterDialog
        open={packDialogOpen}
        client={focusedClient}
        isLocalized={isLocalized}
        privacyMode={privacyMode}
        activeSource={activeSource}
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

      <ClaudeTrackNotice disabled={installBusy} client={focusedClient} privacyMode={privacyMode} scan={scan} actions={actions} />
    </div>
  );
}
