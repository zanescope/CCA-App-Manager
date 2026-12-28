import { LastChecked } from "./LastChecked";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { BusyButton, useBusyAction } from "../../shared/BusyButton";
import { getCatalogReplacement, type CatalogArtifactSummary, type ReplacementStatus } from "../../shared/ipc";
import { ModalDialog } from "../../ui/ModalDialog";
import { Select } from "../../ui/Select";
import { CLIENT_DISPLAY_NAMES, CLIENT_ORDER, type ClientKey } from "../localization/clientMetadata";
import {
  SUPPORTED_CATALOG_PLATFORMS,
  buildDefaultDownloadSources,
  routeOptions,
  detectCurrentPlatform,
  extractUrlHost,
  type CatalogPlatform,
} from "./catalogSources";
import { CustomSourceForm } from "./CustomSourceForm";
import { clientKeyForAppId, compareCatalogReleases, stableCatalogEntry } from "./clientUpdates";
import { targetSlot } from "./activeInstallation";
import { CatalogVersionCard } from "./CatalogVersionCard";
import { CatalogReplacementPanel } from "./CatalogReplacementPanel";
import { useCatalogReplacement } from "./useCatalogReplacement";
import type { LifecycleController } from "./useLifecycle";

interface InstallerCatalogSectionProps {
  privacyMode: boolean;
  lifecycle: LifecycleController;
  filterAppId?: string;
  embedded?: boolean;
  compactSourceBar?: boolean;
}

type VersionTarget =
  | { client: ClientKey }
  | { appId: string; name: string; platform: CatalogPlatform };

const PLATFORM_LABELS: Record<CatalogPlatform, string> = {
  "windows-x64": "Windows x64",
  "windows-arm64": "Windows ARM64",
  "macos-arm64": "macOS Apple Silicon",
  "macos-x64": "macOS Intel",
  "linux-x64": "Linux x64",
  "linux-arm64": "Linux ARM64",
};

const APP_ORDER = ["claude", "claude-code", "codex", "codex-cli", "antigravity"];

function catalogRank(id: string) {
  const rank = APP_ORDER.indexOf(clientKeyForAppId(id) ?? id);
  return rank < 0 ? APP_ORDER.length : rank;
}

export function useInstallerVersionDialog(lifecycle: LifecycleController | undefined, privacyMode: boolean, focused?: ClientKey) {
  const [target, setTarget] = useState<VersionTarget | null>(null);
  const menuTrigger = useRef<HTMLButtonElement>(null);
  const catalogFetch = useBusyAction("catalog:Fetch");

  function openVersionPicker(next: VersionTarget) {
    setTarget(next);
    if (lifecycle?.handleCheckClientUpdates && (!lifecycle.fetchedCatalog || lifecycle.catalogFromDisk)) {
      void catalogFetch.run(lifecycle.handleCheckClientUpdates);
    }
  }

  function openFromMenu(client: ClientKey) {
    // The menu item unmounts as soon as it is selected.
    menuTrigger.current?.focus();
    openVersionPicker({ client });
  }

  const close = () => setTarget(null);
  const setPickerOpen = lifecycle?.setVersionPickerOpen;
  const [handoff, setHandoff] = useState<ReplacementStatus | null>(null);
  const ready = Boolean(lifecycle?.runReplacement);
  useEffect(() => {
    let current = true;
    setHandoff(null);
    if (focused && !target && ready) {
      void getCatalogReplacement(focused)?.then(value => {
        if (current && value?.app === focused) setHandoff(value);
      }).catch(() => {
        // The version dialog offers a retry and reports the read error.
      });
    }
    return () => { current = false; };
  }, [target, ready, focused, lifecycle?.scan]);
  const reminder = !target && handoff && handoff.app === focused && (
    <div className="banner row-between" role="status">
      <span>{CLIENT_DISPLAY_NAMES[focused]} 正等待安装后的启动确认。</span>
      <button type="button" className="btn btn-sm" onClick={() => setTarget({client: focused})}>核对安装结果</button>
    </div>
  );
  const prompt = lifecycle?.runningProcessPrompt;
  const visible = Boolean(target && lifecycle && (!prompt || prompt.busyKey?.startsWith("catalog:Recheck:")));
  useLayoutEffect(() => {
    if (!visible || !setPickerOpen) return;
    setPickerOpen(true);
    return () => setPickerOpen(false);
  }, [visible, setPickerOpen]);
  const versionDialog = target && lifecycle && visible && (
    <ModalDialog
      title={("client" in target ? CLIENT_DISPLAY_NAMES[target.client] : target.name) + " · 版本选择"}
      className="installer-version-dialog"
      onClose={close}
    >
      <CatalogContent
        lifecycle={lifecycle}
        privacyMode={privacyMode}
        embedded
        compactSourceBar
        picker={target}
        loading={catalogFetch.pending}
        onInstall={close}
      />
    </ModalDialog>
  );
  return { openVersionPicker, openFromMenu, menuTrigger, versionDialog, reminder };
}

function LocalRecovery({ lifecycle, filterAppId }: Pick<InstallerCatalogSectionProps, "lifecycle" | "filterAppId">) {
  const [chosen, setChosen] = useState<ClientKey>();
  const fixed = filterAppId ? clientKeyForAppId(filterAppId) : null;
  const app = fixed ?? chosen ?? CLIENT_ORDER.find(client => lifecycle.scan?.[client]?.detected) ?? "claude";
  const flow = useCatalogReplacement(app, lifecycle);
  if (!flow.enabled) return null;
  return <section aria-label="本机安装与回退" className="stack-sm">
    <div className="row-between">
      <strong className="extension-title">本机安装与回退</strong>
      {!fixed && <Select ariaLabel="选择本机恢复客户端" size="sm" value={app} disabled={flow.busy}
        options={CLIENT_ORDER.map(client => ({value:client, label:CLIENT_DISPLAY_NAMES[client]}))}
        onChange={next => { if (CLIENT_ORDER.includes(next as ClientKey)) setChosen(next as ClientKey); }} />}
    </div>
    <CatalogReplacementPanel flow={flow} />
  </section>;
}

export function InstallerCatalogSection(props: InstallerCatalogSectionProps) {
  const { openVersionPicker, versionDialog } = useInstallerVersionDialog(props.lifecycle, props.privacyMode);
  return (
    <>
      <CatalogContent {...props} onChooseVersion={openVersionPicker} />
      {!versionDialog && <LocalRecovery lifecycle={props.lifecycle} filterAppId={props.filterAppId} />}
      {versionDialog}
    </>
  );
}

function CatalogContent({
  privacyMode,
  lifecycle,
  filterAppId,
  embedded = false,
  compactSourceBar = false,
  picker,
  loading,
  onChooseVersion,
  onInstall,
}: InstallerCatalogSectionProps & {
  picker?: VersionTarget;
  loading?: boolean;
  onChooseVersion?: (target: VersionTarget) => void;
  onInstall?: () => void;
}) {
  const {
    scan,
    busyAction,
    globalBusy,
    fetchedCatalog,
    allDownloadSources: rawSources,
    activeDownloadSource,
    clientUpdates,
    selectDownloadSource,
    addCustomDownloadSource,
    removeCustomDownloadSource,
    handleCheckClientUpdates,
  } = lifecycle;

  const allDownloadSources = useMemo(
    () => (rawSources && rawSources.length > 0 ? rawSources : buildDefaultDownloadSources(null)),
    [rawSources],
  );
  const activeSource = activeDownloadSource === undefined ? allDownloadSources[0] : activeDownloadSource;

  const detectedPlatform = detectCurrentPlatform(scan);
  const [platform, setPlatform] = useState<CatalogPlatform | null>(
    picker && "platform" in picker ? picker.platform : null,
  );
  const selectedPlatform = platform ?? detectedPlatform;
  const targetClient = picker && ("client" in picker ? picker.client : clientKeyForAppId(picker.appId));
  const target = targetClient && selectedPlatform === detectedPlatform ? lifecycle.catalogTargets?.[targetClient] : undefined;
  const replacement = useCatalogReplacement(
    targetClient && selectedPlatform === detectedPlatform ? targetClient : undefined,
    lifecycle,
  );

  const routeChanged = useRef(false);
  const routeFetch = useBusyAction("catalog:Fetch");
  const routeSelect = {
    value: lifecycle.autoRoute ? "auto" : activeSource?.id ?? "signed-compatibility",
    options: activeSource ? routeOptions(allDownloadSources, privacyMode) : [
      { value: "signed-compatibility", label: "签名目录待就绪" }, ...routeOptions(allDownloadSources, privacyMode),
    ],
    onChange(next: string) {
      routeChanged.current = Boolean(picker);
      selectDownloadSource(next === "auto" ? "" : next);
    },
  };
  useEffect(() => {
    if (!routeChanged.current) return;
    routeChanged.current = false;
    if (picker && !fetchedCatalog && handleCheckClientUpdates) void routeFetch.run(handleCheckClientUpdates);
  }, [picker, activeSource, lifecycle.autoRoute, fetchedCatalog, handleCheckClientUpdates, routeFetch]);

  const [addingCustom, setAddingCustom] = useState(false);

  function handleRemoveActiveCustomSource() {
    if (!activeSource || activeSource.kind !== "custom") return;
    removeCustomDownloadSource(activeSource.id);
  }

  const visibleApps = useMemo(() => {
    const groups = new Map<string, CatalogArtifactSummary[]>();
    for (const app of fetchedCatalog?.apps ?? []) {
      if (app.platform !== selectedPlatform || !stableCatalogEntry(app)) continue;
      if (picker && ("appId" in picker
        ? app.id !== picker.appId
        : app.kind !== "desktop" || clientKeyForAppId(app.id) !== picker.client)) continue;
      const client = clientKeyForAppId(app.id) ?? (
        app.id === "claude-code" ? "claude" : app.id === "codex-cli" ? "codex" : null
      );
      if (filterAppId && client !== filterAppId.toLowerCase()) continue;
      const entries = groups.get(app.id);
      if (entries) entries.push(app);
      else groups.set(app.id, [app]);
    }
    return [...groups.values()]
      .map(entries => entries[0].kind === "desktop" ? entries : entries.sort(compareCatalogReleases))
      .sort(([a], [b]) => catalogRank(a.id) - catalogRank(b.id) || a.id.localeCompare(b.id));
  }, [fetchedCatalog, selectedPlatform, filterAppId, picker]);

  const content = (
    <div className="stack-sm">
      {!compactSourceBar && (
        <div className="catalog-source-bar">
          <h2 className="card-title">下载源设置</h2>
          <div className="catalog-source-controls">
            <Select
              ariaLabel="选择下载源"
              size="sm"
              className="catalog-source-select"
              {...routeSelect}
              disabled={busyAction || loading}
            />
            <button
              type="button"
              className="btn btn-sm"
              disabled={privacyMode || busyAction}
              title={privacyMode ? "关闭隐私遮罩后可添加私有下载源" : undefined}
              onClick={() => setAddingCustom((prev) => !prev)}
            >
              {addingCustom ? "收起表单" : "添加自定义源"}
            </button>
            {activeSource?.kind === "custom" && (
              <button
                type="button"
                className="btn btn-text"
                disabled={privacyMode || busyAction}
                onClick={handleRemoveActiveCustomSource}
              >
                删除此源
              </button>
            )}
          </div>
        </div>
      )}

      <CustomSourceForm
        open={addingCustom && !privacyMode}
        busy={busyAction}
        baseSource={allDownloadSources[0]}
        onSave={(profile) => {
          addCustomDownloadSource(profile);
          setAddingCustom(false);
        }}
        onCancel={() => setAddingCustom(false)}
      />

      <div className="catalog-list-section">
        <div className="catalog-toolbar">
          <div className="row-wrap">
            <strong className="extension-title">{picker ? "目标平台" : "安装包列表"}</strong>
            <Select
              ariaLabel="目标平台"
              size="sm"
              className="catalog-platform-select"
              value={selectedPlatform}
              options={SUPPORTED_CATALOG_PLATFORMS.map((plat) => ({
                value: plat,
                label: PLATFORM_LABELS[plat],
              }))}
              onChange={(next) => setPlatform(next as CatalogPlatform)}
            />
            {picker && allDownloadSources.length > 0 && (
              <Select ariaLabel="下载线路（三端共用）" size="sm" className="catalog-platform-select"
                disabled={busyAction || loading || routeFetch.pending} {...routeSelect} />
            )}
            {!picker && fetchedCatalog && selectedPlatform === detectedPlatform && (clientUpdates?.availableCount ?? 0) > 0 && (
              <span className="status-badge status-warn">{clientUpdates?.availableCount} 项可更新</span>
            )}
          </div>
          <div className="card-actions mt-0">
            {target !== undefined && targetClient && (
              <button type="button" className="btn btn-text"
                disabled={busyAction || loading}
                title={target ? `取消目标${target.info?.decision?.targetAppVersion ? " v" + target.info.decision.targetAppVersion : "版本"}，改为跟随最新可用版本` : "清除异常记录，跟随最新可用版本"}
                onClick={() => {
                  lifecycle.clearCatalogTarget(targetClient);
                  onInstall?.();
                }}>恢复最新</button>
            )}
            {compactSourceBar && !picker && (
              <>
                <button
                  type="button"
                  className="btn btn-sm"
                  disabled={privacyMode || busyAction}
                  onClick={() => setAddingCustom((prev) => !prev)}
                >
                  {addingCustom ? "收起自定义源" : "添加自定义源"}
                </button>
                {activeSource?.kind === "custom" && (
                  <button
                    type="button"
                    className="btn btn-text"
                    disabled={privacyMode || busyAction}
                    onClick={handleRemoveActiveCustomSource}
                  >
                    删除此源
                  </button>
                )}
              </>
            )}
            {target === undefined && <LastChecked at={lifecycle.lastCheckedAt} />}
            <BusyButton
              busyKey="catalog:Fetch"
              className={fetchedCatalog ? "btn btn-sm" : "btn btn-primary btn-sm"}
              disabled={loading || (globalBusy ?? busyAction) || !activeSource || !handleCheckClientUpdates}
              onAction={handleCheckClientUpdates}
            >
              {picker ? "刷新版本" : "检查更新并拉取列表"}
            </BusyButton>
          </div>
        </div>

        {!picker && !privacyMode && activeSource && (
          <div className="inline-tip">
            当前来源：
            <span className="mono">
              {activeSource.mirrorPrefix
                ? `${extractUrlHost(activeSource.mirrorPrefix)} → ${extractUrlHost(activeSource.manifestUrl)}`
                : extractUrlHost(activeSource.manifestUrl)}
            </span>
          </div>
        )}

        {!activeSource ? (
          <div className="surface-muted catalog-empty-strip" role="status">签名目录尚未就绪，请稍候或切换线路。</div>
        ) : picker && loading && (!fetchedCatalog || lifecycle.catalogFromDisk) ? (
          <div className="surface-muted catalog-empty-strip" role="status">正在获取可用版本…</div>
        ) : !fetchedCatalog ? (
          <div className="surface-muted catalog-empty-strip">
            <span>点击「{picker ? "刷新版本" : "检查更新并拉取列表"}」获取所选平台的可用版本。</span>
          </div>
        ) : visibleApps.length === 0 ? (
          <div className="surface-muted">
            当前下载源暂无匹配 {PLATFORM_LABELS[selectedPlatform]} 的安装包，可切换平台或下载源重试。
          </div>
        ) : (
          <div className="stack-sm">
            {picker && activeSource?.id === "signed-compatibility" && visibleApps.length === 1 &&
              visibleApps[0].length === 1 && (
                <div className="inline-tip">签名目录只提供此版本。查看历史版本可切换到 GitHub 直连或国内镜像。</div>
              )}
            {visibleApps.map(entries => (
              <CatalogVersionCard
                key={entries[0].id + ":" + selectedPlatform + ":" + (targetClient ? targetSlot(scan, targetClient) : "")}
                entries={entries}
                catalog={fetchedCatalog}
                source={activeSource}
                lifecycle={lifecycle}
                replacement={replacement}
                privacyMode={privacyMode}
                onChooseVersion={onChooseVersion && (name => onChooseVersion({
                  appId: entries[0].id, name, platform: selectedPlatform,
                }))}
                onInstall={onInstall}
              />
            ))}
          </div>
        )}
        <CatalogReplacementPanel flow={replacement} />
      </div>
    </div>
  );

  if (embedded) return content;
  return (
    <section className="card card-compact" aria-label="下载源与安装包列表">
      {content}
    </section>
  );
}
