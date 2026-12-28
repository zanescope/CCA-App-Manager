import { useEffect, useRef, useState, type ReactNode } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { extractUrlHost } from "../../shared/format";
import {
  activateClientPortalAction,
  exportClientPortalPackage,
  getConnectionStatus,
  type AllAppsScanReport,
  type AntigravityAppPluginInstallResult,
  type ClientPortal,
  type CodexNativeMcpInstallReport,
  type PortalAction,
  type PortalClient,
  type PortalPresentation,
} from "../../shared/ipc";
import { resolveFailure } from "../../shared/errorCopy";
import { maskSensitive } from "../../shared/privacy";
import { useCopyFeedback } from "../../shared/useCopyFeedback";
import { installedClientVersion, isMacOs } from "../localization/clientMetadata";
import { ClientBrandLogo } from "../../ui/Icons";
import { handleTabListKeyDown } from "../../ui/tabNavigation";
import { portalBusyKey as buildPortalBusyKey, toConnectionClient } from "./clientIdentity";
import { ClientPortalStatus, type PortalStatusResult } from "./ClientPortalStatus";
import {
  availableAction,
  availablePortalClients,
  computePortalNotices,
  PORTAL_CLIENTS,
} from "./portalCatalog";
import { PortalInstallSection } from "./PortalInstallSection";

export { availablePortalClients };

type Props = {
  portal: ClientPortal;
  available: PortalClient[];
  initialClient?: PortalClient;
  /** Optional local read-only scan snapshot used strictly for local status badges & OS filtering */
  scan?: AllAppsScanReport | null;
  privacyMode: boolean;
  canInstallAntigravityApp: boolean;
  canInstallCodexNativeMcp?: boolean;
  canConfigureCodexSidebar: boolean;
  onConfigureCodexSidebar: () => void;
  onConfigureClient?: (client: PortalClient) => void;
  onSwitchQueued: () => void;
  onAuditUpdated?: () => void;
};

export function ClientPortalPage({
  portal,
  available,
  initialClient,
  scan = null,
  privacyMode,
  canInstallAntigravityApp,
  canInstallCodexNativeMcp,
  canConfigureCodexSidebar,
  onConfigureCodexSidebar,
  onConfigureClient,
  onSwitchQueued,
  onAuditUpdated,
}: Props) {
  const [client, setClient] = useState(initialClient ?? available[0]);
  const [packageChoice, setPackageChoice] = useState<PortalPresentation | "" | null>(null);
  const [saved, setSaved] = useState("");
  const [installed, setInstalled] = useState<AntigravityAppPluginInstallResult | null>(null);
  const [codexNativeMcp, setCodexNativeMcp] = useState<CodexNativeMcpInstallReport | null>(null);
  const [portalStatus, setPortalStatus] = useState<PortalStatusResult | null>(null);
  const [fallbackSlot, setFallbackSlot] = useState<"Official" | "Provider" | null>(null);
  // An operation may finish after switching clients, even after switching back again.
  const feedbackVersion = useRef(0);
  const version = feedbackVersion.current;
  const { copiedKey, copy: copyUrl, clear: clearCopied } = useCopyFeedback(1800);
  const copied = copiedKey === String(version);
  const [failure, setFailure] = useState<{ message: string; detail: string | null } | null>(null);
  const [workingByClient, setWorkingByClient] = useState<Partial<Record<PortalClient, number>>>({});

  const activeClient = client;
  const actions = activeClient ? portal.actions.filter((action) => availableAction(action, activeClient)) : [];
  const webActions = actions.filter((action) => action.kind === "open_url");
  const switchActions = actions.filter((action) => action.kind === "manager_deep_link");
  const officialSwitchAction = switchActions.find((a) => a.id === "switch_official");
  const providerSwitchAction = switchActions.find((a) => a.id === "switch_saved_provider");
  const needsFallbackSlotRead = Boolean(
    activeClient && !portal.statusEnabled && officialSwitchAction && providerSwitchAction,
  );

  useEffect(() => {
    if (!needsFallbackSlotRead || !activeClient) {
      setFallbackSlot(null);
      return;
    }
    let cancelled = false;
    void getConnectionStatus(toConnectionClient(activeClient))
      .then((res) => {
        if (!cancelled) {
          setFallbackSlot(res.slot === "Official" ? "Official" : res.slot === "Provider" ? "Provider" : null);
        }
      })
      .catch(() => {
        if (!cancelled) setFallbackSlot(null);
      });
    return () => {
      cancelled = true;
    };
  }, [needsFallbackSlotRead, activeClient]);

  if (!activeClient) return null;

  const isWindowsHost = scan?.os === "windows";
  const codexSetupAvailable = canConfigureCodexSidebar && activeClient === "codex";
  const showCodexSetup = codexSetupAvailable && packageChoice === null;
  const mac = isMacOs(scan?.os);
  const defaultSidebar =
    (mac && activeClient === "codex" && portal.presentations?.codex === "sidebar") ||
    (activeClient === "claude" && portal.claudeAppMcpUrl);
  const presentation = packageChoice ?? (defaultSidebar ? "sidebar" : "");

  const resetExportFeedback = () => {
    feedbackVersion.current++;
    setSaved("");
    setInstalled(null);
    setCodexNativeMcp(null);
    clearCopied();
    setFailure(null);
  };

  const selectPortalClient = (target: PortalClient) => {
    if (target === activeClient) return;
    setClient(target);
    setPackageChoice(null);
    setPortalStatus(null);
    setFallbackSlot(null);
    resetExportFeedback();
  };

  const working = Boolean(workingByClient[activeClient]);
  const portalBusyKey = buildPortalBusyKey(activeClient);

  async function run(action: () => Promise<void>) {
    const targetClient = activeClient;
    setWorkingByClient((prev) => ({ ...prev, [targetClient]: (prev[targetClient] ?? 0) + 1 }));
    setFailure(null);
    try {
      await action();
    } catch (err) {
      if (feedbackVersion.current === version) setFailure(resolveFailure(err, "未能完成操作，请重试。"));
    } finally {
      setWorkingByClient((prev) => ({
        ...prev,
        [targetClient]: Math.max(0, (prev[targetClient] ?? 1) - 1),
      }));
    }
  }

  async function save() {
    setPackageChoice(presentation);
    setSaved("");
    const filename = presentation
      ? await exportClientPortalPackage(activeClient, presentation)
      : await exportClientPortalPackage(activeClient);
    if (feedbackVersion.current === version) setSaved(filename);
  }

  const requested = portal.requestedHostPlacements ?? [];
  const menuRequested =
    activeClient === "codex"
      ? requested.includes("codexNativeMenu")
      : activeClient === "claude" && requested.includes("claudeNativeMenu");
  const menuAvailable = menuRequested && !isWindowsHost;
  const hostPresentation = portal.presentations?.[activeClient];
  const notices = computePortalNotices(portal, activeClient, scan, menuAvailable);

  const activeSwitchAction: PortalAction | null =
    officialSwitchAction && providerSwitchAction
      ? (portal.statusEnabled ? portalStatus?.mode === "official" : fallbackSlot === "Official")
        ? providerSwitchAction
        : officialSwitchAction
      : (officialSwitchAction ?? providerSwitchAction ?? null);

  const routeToggleControl: ReactNode = activeSwitchAction ? (
    <BusyButton
      key={activeSwitchAction.id}
      className="btn btn-sm"
      busyKey={portalBusyKey}
      disabled={working}
      title="在接口配置中预览并确认"
      onAction={() =>
        run(async () => {
          await activateClientPortalAction(activeClient, activeSwitchAction.id);
          onSwitchQueued();
        })
      }
    >
      {activeSwitchAction.label}
    </BusyButton>
  ) : activeClient === "antigravity" && portal.statusEnabled && onConfigureClient ? (
    <button
      type="button"
      className="btn btn-sm"
      disabled={working}
      onClick={() => onConfigureClient("antigravity")}
    >
      前往配置接口
    </button>
  ) : null;

  const localSummaryFor = (id: PortalClient) => {
    if (!scan) return null;
    const app = scan[id];
    const detected = Boolean(app.detected);
    const release = installedClientVersion(id, scan);
    const ver = release ? `v${release}` : "应用版本待核实";
    const plugin = scan.os !== "windows" ? "" : app.portalInstalled ? "配置插件已装" : "未装配置插件";
    const meta = !detected ? "未安装" : [ver, plugin].filter(Boolean).join(" · ") || "已安装";
    return { detected, meta };
  };

  return (
    <section className="card card-compact client-portal" aria-labelledby="portal-title">
      <header className="portal-header">
        <div className="portal-title-group">
          <h2 className="card-title portal-title" id="portal-title">
            {portal.badgeIconDataUrl && <img className="brand-logo" src={portal.badgeIconDataUrl} alt="" />}
            <span>{portal.displayName}</span>
          </h2>
          <span className="portal-subtitle">账户总览与快捷控制台</span>
        </div>
      </header>

      <div
        id="portal-client"
        data-value={activeClient}
        className="portal-client-grid"
        role="tablist"
        aria-label="客户端总览"
        onKeyDown={(event) => handleTabListKeyDown(event, available, activeClient, selectPortalClient)}
      >
        {available.map((id) => {
          const isSelected = id === activeClient;
          const info = localSummaryFor(id);
          return (
            <button
              key={id}
              type="button"
              role="tab"
              data-value={id}
              aria-selected={isSelected}
              tabIndex={isSelected ? 0 : -1}
              className={`portal-client-card${isSelected ? " active" : ""}`}
              onClick={() => selectPortalClient(id)}
            >
              <span className="portal-client-card-head">
                <span className="portal-client-card-name">
                  <span className="client-logo-glyph" aria-hidden="true">
                    <ClientBrandLogo client={id} size={15} />
                  </span>
                  <span>{PORTAL_CLIENTS[id].name}</span>
                </span>
                {info && (
                  <span className={`status-dot ${info.detected ? "detected" : "missing"}`} aria-hidden="true" />
                )}
              </span>
              {info && <span className="portal-client-card-meta">{info.meta}</span>}
            </button>
          );
        })}
      </div>

      {webActions.length > 0 && (
        <div className="portal-section-block">
          <div className="portal-section-label">账户快捷服务</div>
          <div className="portal-actions" aria-label="服务商操作">
            {webActions.map((action) => (
              <div key={action.id} className="portal-action-tile">
                <BusyButton
                  className="btn btn-sm portal-action-btn"
                  busyKey={portalBusyKey}
                  disabled={working}
                  onAction={() =>
                    run(async () => {
                      await activateClientPortalAction(activeClient, action.id);
                    })
                  }
                >
                  {action.label}
                </BusyButton>
                <small className="portal-action-meta">
                  {privacyMode ? "目标主机已隐藏" : extractUrlHost(action.url)}
                </small>
              </div>
            ))}
          </div>
        </div>
      )}

      {portal.statusEnabled ? (
        <ClientPortalStatus
          key={activeClient}
          client={activeClient}
          privacyMode={privacyMode}
          disabled={working}
          onStatusChange={setPortalStatus}
          onHomepage={() => run(() => activateClientPortalAction(activeClient, "homepage"))}
          extraActions={routeToggleControl}
        />
      ) : (
        routeToggleControl && (
          <div className="portal-route-bar" aria-label="快捷线路切换">
            <span className="portal-route-bar-label">当前客户端（{PORTAL_CLIENTS[activeClient].name}）</span>
            <div className="portal-route-bar-actions">{routeToggleControl}</div>
          </div>
        )
      )}

      <PortalInstallSection
        mac={mac}
        portal={portal}
        activeClient={activeClient}
        presentation={presentation}
        codexSetupAvailable={codexSetupAvailable}
        showCodexSetup={showCodexSetup}
        hostPresentation={hostPresentation}
        menuAvailable={menuAvailable}
        canInstallAntigravityApp={canInstallAntigravityApp}
        canInstallCodexNativeMcp={canInstallCodexNativeMcp}
        privacyMode={privacyMode}
        working={working}
        portalBusyKey={portalBusyKey}
        saved={saved}
        installed={installed}
        codexNativeMcp={codexNativeMcp}
        copied={copied}
        notices={notices}
        onSelectPresentation={(next) => {
          setPackageChoice(next);
          resetExportFeedback();
        }}
        onConfigureCodexSidebar={onConfigureCodexSidebar}
        onSavePackage={save}
        onInstalledChange={(result) => {
          if (feedbackVersion.current === version) setInstalled(result);
        }}
        onCodexNativeMcpChange={(result) => {
          if (feedbackVersion.current === version) setCodexNativeMcp(result);
        }}
        onCopyConnectorUrl={async (url) => {
          clearCopied();
          const ok = await copyUrl(String(version), url);
          if (!ok) throw new Error("clipboard unavailable");
        }}
        onAuditUpdated={onAuditUpdated}
        run={run}
      />

      {failure && (
        <p className="banner mt-sm" data-level="warning" role="alert">
          {maskSensitive(failure.message, privacyMode)}
        </p>
      )}
    </section>
  );
}
