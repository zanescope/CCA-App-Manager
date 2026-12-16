import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { useFlavor } from "../../app/FlavorContext";
import { BusyButton } from "../../shared/BusyButton";
import {
  installAntigravityAppPlugin,
  type AllAppsScanReport,
  type AntigravityAppPluginInstallResult,
  type PendingConnectionImport,
} from "../../shared/ipc";
import { CheckIcon, ClientBrandLogo } from "../../ui/Icons";
import { StepMoreMenu } from "../../ui/StepMoreMenu";
import { ConnectionsPage } from "../connections/ConnectionsPage";
import { resolveConfigPluginOption } from "../connections/configPlugin";
import { hasNoClientUpdate, NO_UPDATE_LABEL } from "../lifecycle/clientUpdates";
import { SourceRouteMenu } from "../lifecycle/SourceRouteMenu";
import type { LifecycleController } from "../lifecycle/useLifecycle";
import { ClientExtensionsBlock } from "./ClientExtensionsBlock";
import { ClaudeTrackNotice } from "./ClaudeTrackNotice";
import { ClientLocalizationCard } from "./ClientLocalizationCard";
import {
  CLIENT_DISPLAY_NAMES,
  CLIENT_ORDER,
  firstDetectedClient,
  formatClientInstallKind,
  isClientLocalized,
  installedClientVersion,
  needsPortableCopy,
  type ClientKey,
} from "./clientMetadata";
import { PackUpdaterCard } from "./PackUpdaterCard";
import { PackUpdaterDialog } from "./PackUpdaterDialog";
import { RunningProcessDialog } from "./RunningProcessDialog";
import { UnverifiedVersionDialog } from "./UnverifiedVersionDialog";
import type { LocalizationController } from "./useLocalization";

export { ClientExtensionsBlock, ClientLocalizationCard, PackUpdaterCard };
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

function handleTabListKeyDown<T extends string>(
  event: KeyboardEvent<HTMLElement>,
  order: readonly T[],
  current: T,
  onSelect: (next: T) => void,
) {
  const idx = order.indexOf(current);
  if (idx < 0) return;
  let nextIdx: number | null = null;
  if (event.key === "ArrowRight") nextIdx = (idx + 1) % order.length;
  else if (event.key === "ArrowLeft") nextIdx = (idx - 1 + order.length) % order.length;
  else if (event.key === "Home") nextIdx = 0;
  else if (event.key === "End") nextIdx = order.length - 1;
  if (nextIdx === null) return;
  event.preventDefault();
  onSelect(order[nextIdx]);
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
  const { flavor } = useFlavor();
  const codexPluginCheckbox = useRef<HTMLInputElement>(null);
  const codexTabBtn = useRef<HTMLButtonElement>(null);
  const [localSelected, setLocalSelected] = useState<ClientKey | null>(() => (focusCodex ? "codex" : null));
  const [routeMenuOpen, setRouteMenuOpen] = useState(false);
  const [step1MenuOpen, setStep1MenuOpen] = useState(false);
  const [packDialogOpen, setPackDialogOpen] = useState(false);
  const [agPluginResult, setAgPluginResult] = useState<AntigravityAppPluginInstallResult | null>(null);

  const focusedClient: ClientKey = selectedClient ?? localSelected ?? firstDetectedClient(scan);

  function selectClient(next: ClientKey) {
    setRouteMenuOpen(false);
    setStep1MenuOpen(false);
    setAgPluginResult(null);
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
      if (codexPluginCheckbox.current) {
        codexPluginCheckbox.current.focus();
      } else {
        codexTabBtn.current?.focus();
      }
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

  const updateInfo = lifecycle?.clientUpdates?.byClient?.[focusedClient] ?? null;
  const localVersion = updateInfo?.localVersion ?? installedClientVersion(focusedClient, scan);
  const needsUpdate = updateInfo?.status === "update-available";
  const updateCached = Boolean(needsUpdate && lifecycle?.cachedUpdatesByClient?.[focusedClient]);
  const step1Done = detected && !needsUpdate;
  const step2State: "active" | "done" | "waiting" = !detected
    ? "waiting"
    : isLocalized
      ? "done"
      : step1Done
        ? "active"
        : "waiting";
  const isCommunity = !flavor || flavor.flavorId?.toLowerCase() === "community";
  const portal = isCommunity ? null : flavor.clientPortal;
  const canInstallAgAppPlugin = Boolean(
    portal?.clients?.antigravity &&
      portal.antigravityAppMcpUrl &&
      (scan?.os === "windows" || scan?.os === "linux"),
  );
  const step3Active =
    Boolean(pendingImport && pendingImport.kind !== "portalStatus") || (step1Done && isLocalized);

  const focusedInstallRoot =
    focusedClient === "codex"
      ? (scan?.codex.installRoot ?? null)
      : focusedClient === "claude"
        ? (scan?.claude.installRoot ?? null)
        : (scan?.antigravity.installRoot ?? null);
  const canLaunchCodexPortable = Boolean(
    focusedClient === "codex" &&
      scan?.os === "windows" &&
      scan.codex.installKind === "portable" &&
      scan.codex.detected &&
      scan.codex.installRoot,
  );
  const canLaunchStoreOriginal = Boolean(
    (focusedClient === "claude" || focusedClient === "codex") &&
      scan?.os === "windows" &&
      (focusedClient === "claude"
        ? scan.claude.installKind === "msix-store" && scan.claude.detected && scan.claude.installRoot
        : scan.codex.installKind === "msix-store" && scan.codex.detected && scan.codex.installRoot) &&
      Boolean(actions.handleLaunchApp),
  );
  const storeOriginalRootForMenu: string | null =
    focusedClient === "claude" && scan?.claude.installKind === "portable"
      ? (scan.claudeMsixInstallRoot ?? null)
      : focusedClient === "codex" && scan?.codex.installKind === "portable"
        ? (scan.codexMsixInstallRoot ?? null)
        : null;
  const canLaunchClient = Boolean(
    detected &&
      focusedInstallRoot &&
      (canLaunchCodexPortable ||
        canLaunchStoreOriginal ||
        (!needsPortableCopy(focusedClient, scan) && Boolean(actions.handleLaunchApp))),
  );

  const activeSource = lifecycle?.activeDownloadSource;
  const activeSourceLabel = activeSource
    ? privacyMode && activeSource.kind === "custom"
      ? `${activeSource.label}（已隐藏）`
      : activeSource.label
    : null;
  const clientName = CLIENT_DISPLAY_NAMES[focusedClient];
  const canInstallOneClick = Boolean(lifecycle?.handleOneClickInstallClient && activeSource);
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
            disabled={!canLaunchClient}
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
              {step1Done && (
                <span className="step-summary step-summary--truncate" title={updateInfo?.versionNote ?? undefined}>
                  已安装{localVersion ? ` v${localVersion}` : ""}
                  {hasNoClientUpdate(updateInfo?.status) ? ` · ${NO_UPDATE_LABEL}` : ""}
                  {updateInfo?.inAppVersion && updateInfo.inAppVersion !== localVersion
                    ? `（应用内 ${updateInfo.inAppVersion}）`
                    : ""}
                </span>
              )}
              {needsUpdate && (
                <span className={`status-badge ${updateCached ? "status-ok" : "status-warn"}`}>
                  {updateInfo?.latestVersion
                    ? `v${updateInfo.latestVersion} ${updateCached ? "已下载" : "可用"}`
                    : "MSIX 版本待校验"}
                </span>
              )}
              {!step1Done && !needsUpdate && activeSourceLabel && (
                <span className="step-summary step-summary--truncate" title={`当前线路：${activeSourceLabel}`}>
                  {activeSourceLabel}
                </span>
              )}
            </div>

            {step1Done && lifecycle && (
              <div className="step-inline-actions">
                <BusyButton
                  busyKey={`step1:CheckUpdates:${focusedClient}`}
                  className="btn step-inline-btn"
                  disabled={
                    (lifecycle.busyByClient?.[focusedClient] ?? lifecycle.busyAction) ||
                    !activeSource
                  }
                  onAction={() => lifecycle.handleCheckClientUpdates()}
                >
                  检查更新
                </BusyButton>
                <StepMoreMenu
                  ariaLabel="更多安装操作"
                  disabled={lifecycle.busyByClient?.[focusedClient] ?? lifecycle.busyAction}
                  onOpenChange={setStep1MenuOpen}
                  items={[
                    ...(storeOriginalRootForMenu && actions.handleLaunchApp
                      ? [
                          {
                            id: "open-store-original",
                            label: "打开商店原版",
                            onSelect: () =>
                              actions.handleLaunchApp(focusedClient, storeOriginalRootForMenu),
                          },
                        ]
                      : []),
                    {
                      id: "reinstall",
                      label: "重新安装",
                      disabled: !canInstallOneClick,
                      onSelect: () => lifecycle.handleOneClickInstallClient(focusedClient),
                    },
                  ]}
                />
              </div>
            )}

            {!step1Done && lifecycle && (
              <div className="step-inline-actions">
                <BusyButton
                  busyKey={`step1:Install:${focusedClient}`}
                  className="btn btn-primary step-cta-btn"
                  title={
                    needsUpdate
                      ? updateCached && updateInfo?.latestVersion
                        ? `本地已缓存 v${updateInfo.latestVersion}，更新前会刷新清单`
                        : "刷新安装包清单并更新"
                      : undefined
                  }
                  disabled={
                    (lifecycle.busyByClient?.[focusedClient] ?? lifecycle.busyAction) ||
                    !canInstallOneClick
                  }
                  onAction={() => lifecycle.handleOneClickInstallClient(focusedClient)}
                >
                  {needsUpdate ? "一键更新" : "一键下载并安装"}
                </BusyButton>
                {needsUpdate && (
                  <StepMoreMenu
                    ariaLabel="更多安装操作"
                    disabled={lifecycle.busyByClient?.[focusedClient] ?? lifecycle.busyAction}
                    onOpenChange={setStep1MenuOpen}
                    items={[
                      {
                        id: "check-updates",
                        label: "检查更新",
                        disabled: !activeSource,
                        onSelect: () => lifecycle.handleCheckClientUpdates(),
                      },
                      ...(storeOriginalRootForMenu && actions.handleLaunchApp
                        ? [
                            {
                              id: "open-store-original",
                              label: "打开商店原版",
                              onSelect: () =>
                                actions.handleLaunchApp(focusedClient, storeOriginalRootForMenu),
                            },
                          ]
                        : []),
                      {
                        id: "reinstall",
                        label: "重新安装",
                        disabled: !canInstallOneClick,
                        onSelect: () => lifecycle.handleOneClickInstallClient(focusedClient),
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
          actions={actions}
          stepState={step2State}
          onOpenPackUpdater={() => setPackDialogOpen(true)}
        />

        {/* Step 3: API / Connection Configuration */}
        <section
          className={`step-card ${step3Active ? "step-card--active" : ""}`}
          aria-label="第 3 步：配置接口"
        >
          {(() => {
            const step3Prefix = (
              <>
                <span className={`step-index ${step3Active ? "step-index--active" : ""}`} aria-hidden="true">
                  3
                </span>
                <h3 className="step-heading">配置接口</h3>
                {focusedClient === "antigravity" && canInstallAgAppPlugin && agPluginResult && (
                  <span role="status" className="step-summary">
                    {agPluginResult === "installed"
                      ? "插件已安装，请在「自定义 → 已安装」中查看"
                      : "插件已存在，请在「自定义 → 已安装」中核对"}
                  </span>
                )}
              </>
            );
            const step3ExtraActions =
              focusedClient === "antigravity" && canInstallAgAppPlugin ? (
                <BusyButton
                  busyKey="step3:InstallAgAppPlugin"
                  className={step3Active ? "btn btn-primary step-cta-btn" : "btn step-cta-btn"}
                  onAction={async () => {
                    const res = await installAntigravityAppPlugin();
                    setAgPluginResult(res);
                    onAuditUpdated?.();
                  }}
                >
                  安装 Antigravity 插件
                </BusyButton>
              ) : undefined;

            if (focusedClient === "claude") {
              const claudePendingImport =
                pendingImport &&
                (pendingImport.kind === "rejected" ||
                  pendingImport.client === "claude-code" ||
                  pendingImport.client === "claude-desktop" ||
                  !pendingImport.client)
                  ? pendingImport
                  : null;
              const desktopInstalled = Boolean(scan?.claude.detected);
              const codeInstalled = Boolean(scan?.claude.cliDetected);
              // Only show the sub-client switcher when both Desktop & Code are present (or scan hasn't resolved),
              // so desktop-only beginners aren't confronted with an unnecessary choice.
              const claudeOnlyDesktop = Boolean(scan && desktopInstalled && !codeInstalled);
              const claudeOnlyCode = Boolean(scan && !desktopInstalled && codeInstalled);
              return (
                <ConnectionsPage
                  embedded
                  prominent={step3Active}
                  privacyMode={privacyMode}
                  headerPrefix={step3Prefix}
                  headerActions={step3ExtraActions}
                  resolvePlugin={(clientId) =>
                    resolveConfigPluginOption(clientId, scan, flavor, actions, codexPluginCheckbox)
                  }
                  lockedClient={
                    claudeOnlyDesktop
                      ? "claude-desktop"
                      : claudeOnlyCode
                        ? "claude-code"
                        : undefined
                  }
                  allowedClients={
                    claudeOnlyDesktop || claudeOnlyCode
                      ? undefined
                      : ["claude-desktop", "claude-code"]
                  }
                  syncTarget={desktopInstalled && codeInstalled ? "claude-code" : undefined}
                  pendingImport={claudePendingImport}
                  onBeginImportConfirm={onBeginImportConfirm}
                  onDismissImport={onDismissImport}
                  onApplied={onAuditUpdated}
                  onNotify={onConnectionNotice}
                />
              );
            }

            if (focusedClient === "codex") {
              return (
                <ConnectionsPage
                  embedded
                  prominent={step3Active}
                  privacyMode={privacyMode}
                  headerPrefix={step3Prefix}
                  headerActions={step3ExtraActions}
                  resolvePlugin={(clientId) =>
                    resolveConfigPluginOption(clientId, scan, flavor, actions, codexPluginCheckbox)
                  }
                  lockedClient="codex"
                  pendingImport={
                    pendingImport &&
                    (pendingImport.kind === "rejected" ||
                      pendingImport.client === "codex" ||
                      !pendingImport.client)
                      ? pendingImport
                      : null
                  }
                  onBeginImportConfirm={onBeginImportConfirm}
                  onDismissImport={onDismissImport}
                  onApplied={onAuditUpdated}
                  onNotify={onConnectionNotice}
                />
              );
            }

            return (
              <ConnectionsPage
                embedded
                prominent={step3Active}
                privacyMode={privacyMode}
                headerPrefix={step3Prefix}
                headerActions={step3ExtraActions}
                resolvePlugin={(clientId) =>
                  resolveConfigPluginOption(clientId, scan, flavor, actions, codexPluginCheckbox)
                }
                lockedClient="antigravity"
                pendingImport={
                  pendingImport &&
                  (pendingImport.kind === "rejected" ||
                    pendingImport.client === "antigravity" ||
                    !pendingImport.client)
                    ? pendingImport
                    : null
                }
                onBeginImportConfirm={onBeginImportConfirm}
                onDismissImport={onDismissImport}
                onApplied={onAuditUpdated}
                onNotify={onConnectionNotice}
              />
            );
          })()}
        </section>

        {/* CLI-only optional extras (Claude Code statusLine); desktop config plugins live inside Step 3 */}
        <ClientExtensionsBlock
          client={focusedClient}
          scan={scan}
          privacyMode={privacyMode}
          actions={actions}
          includeDesktopPortals={false}
        />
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
        isLocalized={isLocalized}
        privacyMode={privacyMode}
        activeSource={activeSource}
        actions={actions}
        onClose={() => setPackDialogOpen(false)}
      />

      {renderDialogs && (
        <UnverifiedVersionDialog
          prompt={actions.unverifiedVersionPrompt}
          detectedVersion={
            actions.unverifiedVersionPrompt?.client === "claude"
              ? (scan?.claude.appVersion ?? null)
              : actions.unverifiedVersionPrompt?.client === "codex"
                ? (scan?.codex.appVersion ?? null)
                : actions.unverifiedVersionPrompt?.client === "antigravity"
                  ? (scan?.antigravity.appVersion ?? null)
                  : null
          }
          onConfirm={actions.confirmAcceptUnverifiedVersion}
          onCancel={actions.dismissUnverifiedVersionPrompt}
        />
      )}

      <ClaudeTrackNotice client={focusedClient} scan={scan} actions={actions} />
    </div>
  );
}
