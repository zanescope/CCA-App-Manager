import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { useFlavor } from "../../app/FlavorContext";
import { BusyButton } from "../../shared/BusyButton";
import {
  installAntigravityAppPlugin,
  type AllAppsScanReport,
  type AntigravityAppPluginInstallResult,
  type PendingConnectionImport,
} from "../../shared/ipc";
import { CheckIcon, ClientBrandLogo, DownloadIcon, PlayIcon } from "../../ui/Icons";
import { Select } from "../../ui/Select";
import { ConnectionsPage } from "../connections/ConnectionsPage";
import type { LifecycleController } from "../lifecycle/useLifecycle";
import { ClientExtensionsBlock } from "./ClientExtensionsBlock";
import { ClientLocalizationCard } from "./ClientLocalizationCard";
import {
  CLIENT_DISPLAY_NAMES,
  CLIENT_ORDER,
  firstDetectedClient,
  type ClientKey,
} from "./clientMetadata";
import { PackUpdaterCard } from "./PackUpdaterCard";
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
  const localVersion =
    focusedClient === "claude"
      ? (scan?.claude.appVersion ?? null)
      : focusedClient === "codex"
        ? (scan?.codex.appVersion ?? null)
        : (scan?.antigravity.appVersion ?? null);
  const hasBackup =
    focusedClient === "claude"
      ? Boolean(scan?.claude.hasBackup)
      : focusedClient === "codex"
        ? Boolean(scan?.codex.hasBackup)
        : Boolean(scan?.antigravity.hasBackup);

  const updateInfo = lifecycle?.clientUpdates?.byClient?.[focusedClient] ?? null;
  const needsUpdate = updateInfo?.status === "update-available";
  const step1Done = detected && !needsUpdate;
  const step2State: "active" | "done" | "waiting" = !detected
    ? "waiting"
    : hasBackup
      ? "done"
      : step1Done
        ? "active"
        : "waiting";
  const step3Active =
    Boolean(pendingImport && pendingImport.kind !== "portalStatus") || (step1Done && hasBackup);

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

  const sources = lifecycle?.allDownloadSources ?? [];
  const activeSource = lifecycle?.activeDownloadSource;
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
          className={`step-card ${step1Done ? "step-card--done" : "step-card--active"}`}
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
                <span className="step-summary">
                  已安装{localVersion ? ` v${localVersion}` : ""}
                  {updateInfo?.status === "up-to-date" ? " · 最新" : ""}
                </span>
              )}
              {needsUpdate && updateInfo?.latestVersion && (
                <span className="status-badge status-warn">
                  v{updateInfo.latestVersion} 可用
                </span>
              )}
            </div>

            {step1Done && lifecycle && (
              <div className="step-inline-actions">
                <BusyButton
                  busyKey={`step1:CheckUpdates:${focusedClient}`}
                  className="btn btn-text"
                  disabled={lifecycle.busyAction || !activeSource}
                  onAction={() => lifecycle.handleCheckClientUpdates()}
                >
                  检查更新
                </BusyButton>
                <BusyButton
                  busyKey={`step1:Reinstall:${focusedClient}`}
                  className="btn btn-text"
                  disabled={lifecycle.busyAction || !canInstallOneClick}
                  onAction={() => lifecycle.handleOneClickInstallClient(focusedClient)}
                >
                  重新安装
                </BusyButton>
                {sources.length > 1 && (
                  <button
                    type="button"
                    className="btn btn-text"
                    aria-expanded={showSourcePicker}
                    onClick={() => setShowSourcePicker((prev) => !prev)}
                  >
                    切换线路
                  </button>
                )}
              </div>
            )}
          </div>

          {!step1Done && lifecycle && (
            <div className="step-body">
              <div className="step-action-row">
                <BusyButton
                  busyKey={`step1:Install:${focusedClient}`}
                  className="btn btn-primary"
                  disabled={lifecycle.busyAction || !canInstallOneClick}
                  onAction={() => lifecycle.handleOneClickInstallClient(focusedClient)}
                >
                  <DownloadIcon size={15} />
                  {needsUpdate && updateInfo?.latestVersion
                    ? `一键更新到 v${updateInfo.latestVersion}`
                    : "一键下载并安装"}
                </BusyButton>
                {sources.length > 1 && (
                  <button
                    type="button"
                    className="btn btn-text"
                    aria-expanded={showSourcePicker}
                    onClick={() => setShowSourcePicker((prev) => !prev)}
                  >
                    切换线路
                  </button>
                )}
              </div>
              {activeSource && (
                <p className="inline-tip m-0">
                  当前线路：{privacyMode && activeSource.kind === "custom" ? `${activeSource.label}（已隐藏）` : activeSource.label}
                </p>
              )}
            </div>
          )}

          {showSourcePicker && lifecycle && sources.length > 0 && (
            <div className="source-picker-popover">
              <span className="inline-tip">下载线路</span>
              <Select
                ariaLabel="选择下载线路"
                size="sm"
                className="catalog-platform-select"
                value={activeSource?.id ?? ""}
                disabled={lifecycle.busyAction}
                options={sources.map((src) => ({
                  value: src.id,
                  label: privacyMode && src.kind === "custom" ? `${src.label}（已隐藏）` : src.label,
                }))}
                onChange={(next) => lifecycle.selectDownloadSource(next)}
              />
            </div>
          )}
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
          className={`step-card ${step3Active ? "step-card--active" : ""}`}
          aria-label="第 3 步：配置接口"
        >
          <div className="step-header">
            <div className="step-title-group">
              <span className={`step-index ${step3Active ? "step-index--active" : ""}`} aria-hidden="true">
                3
              </span>
              <h3 className="step-heading">配置接口</h3>
            </div>
          </div>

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

            {focusedClient === "antigravity" && (
              <div className="stack-xs">
                {canInstallAgAppPlugin ? (
                  <>
                    <div className="step-action-row">
                      <BusyButton
                        busyKey="step3:InstallAgAppPlugin"
                        className={step3Active ? "btn btn-primary" : "btn"}
                        onAction={async () => {
                          const res = await installAntigravityAppPlugin();
                          setAgPluginResult(res);
                          onAuditUpdated?.();
                        }}
                      >
                        安装 Antigravity 插件
                      </BusyButton>
                    </div>
                    {agPluginResult && (
                      <p role="status" className="inline-tip m-0">
                        {agPluginResult === "installed"
                          ? "插件已安装，请在 Antigravity 的「自定义 → 已安装」中查看。"
                          : "插件已存在，请在 Antigravity 的「自定义 → 已安装」中核对。"}
                      </p>
                    )}
                  </>
                ) : (
                  <p className="inline-tip m-0">
                    Antigravity 的账号与接口在应用内管理，打开 Antigravity 登录后即可使用。
                  </p>
                )}
              </div>
            )}

            {canLaunchCodexPortable ? (
              <div className="launch-ready-row">
                <span className="inline-tip">配置完成后可直接启动 Codex。</span>
                <BusyButton
                  busyKey="codex:LaunchCodexPortable"
                  className="btn"
                  onAction={() => actions.handleLaunchCodexPortable(scan?.codex.installRoot ?? null)}
                >
                  <PlayIcon size={14} />
                  启动 Codex
                </BusyButton>
              </div>
            ) : (
              detected && (
                <p className="inline-tip m-0">
                  全部就绪后，直接从桌面打开 {clientName} 即可。
                </p>
              )
            )}
          </div>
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
    </div>
  );
}
