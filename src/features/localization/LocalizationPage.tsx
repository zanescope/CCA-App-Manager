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
import { ConnectionsPage } from "../connections/ConnectionsPage";
import type { DownloadSourceProfile } from "../lifecycle/catalogSources";
import { hasNoClientUpdate, NO_UPDATE_LABEL } from "../lifecycle/clientUpdates";
import type { LifecycleController } from "../lifecycle/useLifecycle";
import { ClientExtensionsBlock } from "./ClientExtensionsBlock";
import { ClientLocalizationCard } from "./ClientLocalizationCard";
import {
  CLIENT_DISPLAY_NAMES,
  CLIENT_ORDER,
  firstDetectedClient,
  isClientLocalized,
  installedClientVersion,
  type ClientKey,
} from "./clientMetadata";
import { PackUpdaterCard } from "./PackUpdaterCard";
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
  handleCodexPortableClone?: (sourceRoot: string | null) => Promise<void>;
  handleClaudePortableClone?: (sourceRoot: string | null) => Promise<void>;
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

function SourceRouteMenu({
  open,
  onOpenChange,
  sources,
  activeSourceId,
  activeSourceLabel,
  privacyMode,
  disabled,
  onSelect,
}: {
  open: boolean;
  onOpenChange: (next: boolean) => void;
  sources: DownloadSourceProfile[];
  activeSourceId: string;
  activeSourceLabel: string | null;
  privacyMode: boolean;
  disabled: boolean;
  onSelect: (id: string) => void;
}) {
  const anchorRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    function onPointerDown(event: MouseEvent) {
      if (anchorRef.current && !anchorRef.current.contains(event.target as Node)) {
        onOpenChange(false);
      }
    }
    function onKeyDown(event: globalThis.KeyboardEvent) {
      if (event.key === "Escape") {
        event.preventDefault();
        onOpenChange(false);
        triggerRef.current?.focus();
      }
    }
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [open, onOpenChange]);

  return (
    <div ref={anchorRef} className={`source-menu-anchor ${open ? "source-menu-anchor--open" : ""}`}>
      <button
        ref={triggerRef}
        type="button"
        className={`btn step-inline-btn ${open ? "source-menu-trigger--open" : ""}`}
        aria-haspopup="menu"
        aria-expanded={open}
        title={activeSourceLabel ? `当前线路：${activeSourceLabel}` : undefined}
        disabled={disabled}
        onClick={() => onOpenChange(!open)}
      >
        切换线路
      </button>
      {open && (
        <div role="menu" aria-label="切换下载线路" className="custom-select-menu source-menu">
          <div className="custom-select-group-label" role="presentation">
            下载线路
          </div>
          {sources.map((src) => {
            const label = privacyMode && src.kind === "custom" ? `${src.label}（已隐藏）` : src.label;
            const selected = src.id === activeSourceId;
            return (
              <button
                key={src.id}
                type="button"
                role="menuitemradio"
                aria-checked={selected}
                className={`custom-select-option ${selected ? "selected" : ""}`}
                onClick={() => {
                  onSelect(src.id);
                  onOpenChange(false);
                  triggerRef.current?.focus();
                }}
              >
                <span className="custom-select-option-label">{label}</span>
                {selected && (
                  <span className="custom-select-check" aria-hidden="true">
                    <CheckIcon size={13} />
                  </span>
                )}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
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
}: LocalizationPageProps) {
  const uid = useId();
  const { flavor } = useFlavor();
  const codexSidebarTitle = useRef<HTMLDivElement>(null);
  const codexTabBtn = useRef<HTMLButtonElement>(null);
  const [localSelected, setLocalSelected] = useState<ClientKey | null>(() => (focusCodex ? "codex" : null));
  const [showSourcePicker, setShowSourcePicker] = useState(false);
  const [agPluginResult, setAgPluginResult] = useState<AntigravityAppPluginInstallResult | null>(null);

  const focusedClient: ClientKey = selectedClient ?? localSelected ?? firstDetectedClient(scan);

  function selectClient(next: ClientKey) {
    setShowSourcePicker(false);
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
      if (codexSidebarTitle.current) {
        codexSidebarTitle.current.focus();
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
  const step3Active =
    Boolean(pendingImport && pendingImport.kind !== "portalStatus") || (step1Done && isLocalized);

  const isCommunity = !flavor || flavor.flavorId?.toLowerCase() === "community";
  const portal = isCommunity ? null : flavor.clientPortal;
  const canInstallAgAppPlugin = Boolean(
    portal?.clients?.antigravity &&
      portal.antigravityAppMcpUrl &&
      (scan?.os === "windows" || scan?.os === "linux"),
  );
  const canLaunchCodexPortable = Boolean(
    focusedClient === "codex" &&
      scan?.os === "windows" &&
      scan.codex.installKind === "portable" &&
      scan.codex.detected &&
      scan.codex.installRoot,
  );
  const canLaunchCodexStore = Boolean(
    focusedClient === "codex" &&
      scan?.os === "windows" &&
      scan.codex.installKind === "msix-store" &&
      scan.codex.detected &&
      scan.codex.installRoot &&
      actions.handleLaunchApp,
  );

  const sources = lifecycle?.allDownloadSources ?? [];
  const activeSource = lifecycle?.activeDownloadSource;
  const activeSourceLabel = activeSource
    ? privacyMode && activeSource.kind === "custom"
      ? `${activeSource.label}（已隐藏）`
      : activeSource.label
    : null;
  const clientName = CLIENT_DISPLAY_NAMES[focusedClient];
  const canInstallOneClick = Boolean(lifecycle?.handleOneClickInstallClient && activeSource);

  return (
    <div className="stack-md">
      {/* Top Tactile Recessed Client Segmented Well */}
      <div className="client-well-wrap">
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
      </div>

      {/* 3-Step Vertical Task Flow */}
      <div
        id={`${uid}-client-panel`}
        role="tabpanel"
        aria-labelledby={`${uid}-client-tab-${focusedClient}`}
        className="step-stack"
      >
        {/* Step 1: Install / Update Client */}
        <section
          className={`step-card step-card--row ${step1Done ? "step-card--done" : "step-card--active"} ${showSourcePicker ? "step-card--menu-open" : ""}`}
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
                <span className="step-summary" title={updateInfo?.versionNote ?? undefined}>
                  已安装{localVersion ? ` v${localVersion}` : ""}
                  {hasNoClientUpdate(updateInfo?.status) ? ` · ${NO_UPDATE_LABEL}` : ""}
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
                <BusyButton
                  busyKey={`step1:Reinstall:${focusedClient}`}
                  className="btn step-inline-btn"
                  disabled={
                    (lifecycle.busyByClient?.[focusedClient] ?? lifecycle.busyAction) ||
                    !canInstallOneClick
                  }
                  onAction={() => lifecycle.handleOneClickInstallClient(focusedClient)}
                >
                  重新安装
                </BusyButton>
                {sources.length > 1 && (
                  <SourceRouteMenu
                    open={showSourcePicker}
                    onOpenChange={setShowSourcePicker}
                    sources={sources}
                    activeSourceId={activeSource?.id ?? ""}
                    activeSourceLabel={activeSourceLabel}
                    privacyMode={privacyMode}
                    disabled={lifecycle.busyAction}
                    onSelect={(next) => lifecycle.selectDownloadSource(next)}
                  />
                )}
              </div>
            )}

            {!step1Done && lifecycle && (
              <div className="step-inline-actions">
                {sources.length > 1 && (
                  <SourceRouteMenu
                    open={showSourcePicker}
                    onOpenChange={setShowSourcePicker}
                    sources={sources}
                    activeSourceId={activeSource?.id ?? ""}
                    activeSourceLabel={activeSourceLabel}
                    privacyMode={privacyMode}
                    disabled={lifecycle.busyAction}
                    onSelect={(next) => lifecycle.selectDownloadSource(next)}
                  />
                )}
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
        />

        {/* Step 3: API / Connection Configuration */}
        <section
          className={`step-card ${focusedClient === "antigravity" ? "step-card--row" : ""} ${step3Active ? "step-card--active" : ""}`}
          aria-label="第 3 步：配置接口"
        >
          <div className="step-header">
            <div className="step-title-group">
              <span className={`step-index ${step3Active ? "step-index--active" : ""}`} aria-hidden="true">
                3
              </span>
              <h3 className="step-heading">配置接口</h3>
              {focusedClient === "antigravity" && !canInstallAgAppPlugin && (
                <span className="step-summary">账号与接口在应用内管理，打开应用登录后即可使用</span>
              )}
              {focusedClient === "antigravity" && canInstallAgAppPlugin && agPluginResult && (
                <span role="status" className="step-summary">
                  {agPluginResult === "installed"
                    ? "插件已安装，请在「自定义 → 已安装」中查看"
                    : "插件已存在，请在「自定义 → 已安装」中核对"}
                </span>
              )}
              {focusedClient !== "antigravity" && detected && (
                <span className="step-summary">使用官方账号可跳过；接入第三方 API 请在下方配置</span>
              )}
            </div>

            {focusedClient === "antigravity" && canInstallAgAppPlugin && (
              <div className="step-inline-actions">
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
              </div>
            )}

            {(canLaunchCodexPortable || canLaunchCodexStore) && (
              <div className="step-inline-actions">
                <BusyButton
                  busyKey={canLaunchCodexPortable ? "codex:LaunchCodexPortable" : "codex:LaunchApp"}
                  className="btn step-inline-btn"
                  title="启动 Codex"
                  onAction={() =>
                    canLaunchCodexPortable
                      ? actions.handleLaunchCodexPortable(scan?.codex.installRoot ?? null)
                      : actions.handleLaunchApp("codex", scan?.codex.installRoot ?? null)
                  }
                >
                  打开应用
                </BusyButton>
              </div>
            )}
          </div>

          {focusedClient !== "antigravity" && (
            <div className="step-body">
              {focusedClient === "claude" && (
                <ConnectionsPage
                  embedded
                  prominent={step3Active}
                  privacyMode={privacyMode}
                  allowedClients={["claude-code", "claude-desktop"]}
                  pendingImport={
                    pendingImport &&
                    (pendingImport.kind === "rejected" ||
                      pendingImport.client === "claude-code" ||
                      pendingImport.client === "claude-desktop" ||
                      !pendingImport.client)
                      ? pendingImport
                      : null
                  }
                  onBeginImportConfirm={onBeginImportConfirm}
                  onDismissImport={onDismissImport}
                  onApplied={onAuditUpdated}
                />
              )}

              {focusedClient === "codex" && (
                <ConnectionsPage
                  embedded
                  prominent={step3Active}
                  privacyMode={privacyMode}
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
                />
              )}
            </div>
          )}
        </section>

        {/* Optional client-specific extensions (flavor-gated portals & Claude Code statusLine) */}
        <ClientExtensionsBlock
          client={focusedClient}
          scan={scan}
          privacyMode={privacyMode}
          actions={actions}
          codexSidebarTitleRef={codexSidebarTitle}
        />
      </div>

      <RunningProcessDialog
        prompt={actions.runningProcessPrompt}
        onConfirm={actions.confirmCloseAndContinue}
        onCancel={actions.dismissRunningProcessPrompt}
      />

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
    </div>
  );
}
