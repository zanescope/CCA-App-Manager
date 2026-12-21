import { useEffect, useMemo, useState } from "react";
import { formatBytes } from "../../shared/format";
import { BusyButton } from "../../shared/BusyButton";
import type { CatalogArtifactSummary, InstallerKind } from "../../shared/ipc";
import { ClientBrandLogo } from "../../ui/Icons";
import { Select } from "../../ui/Select";
import { CLIENT_DISPLAY_NAMES, CLIENT_ORDER, isMacOs } from "../localization/clientMetadata";
import {
  SUPPORTED_CATALOG_PLATFORMS,
  buildDefaultDownloadSources,
  catalogItemKey,
  downloadSourceLabel,
  detectCurrentPlatform,
  extractUrlHost,
  isGitHubHostedUrl,
  type CatalogPlatform,
} from "./catalogSources";
import { CustomSourceForm } from "./CustomSourceForm";
import {
  catalogVersionForDisplay,
  clientKeyForAppId,
  evaluateClientUpdate,
  findCachedCatalogArtifact,
  hasNoClientUpdate,
  isCurrentHostPlatform,
  catalogInstallActions,
  matchesCatalogDownload,
  NO_UPDATE_LABEL,
  selectPreferredSourceUrl,
} from "./clientUpdates";
import type { LifecycleController } from "./useLifecycle";

interface InstallerCatalogSectionProps {
  privacyMode: boolean;
  lifecycle: LifecycleController;
  filterAppId?: string;
  embedded?: boolean;
  compactSourceBar?: boolean;
}

const INSTALLER_KIND_LABELS: Record<InstallerKind, string> = {
  "portable-zip": "便携包",
  "native-installer": "官方安装程序",
  "cli-binary": "独立 CLI",
};

const PLATFORM_LABELS: Record<CatalogPlatform, string> = {
  "windows-x64": "Windows x64",
  "windows-arm64": "Windows ARM64",
  "macos-arm64": "macOS Apple Silicon",
  "macos-x64": "macOS Intel",
  "linux-x64": "Linux x64",
  "linux-arm64": "Linux ARM64",
};

// CLI entries share the desktop brand but never its install/update permissions.
function catalogPresentation(id: string) {
  const lower = id.toLowerCase();
  if (lower === "claude-code") return { client: "claude" as const, name: "Claude Code", rank: 1 };
  if (lower === "codex-cli") return { client: "codex" as const, name: "Codex CLI", rank: 3 };
  const client = clientKeyForAppId(id);
  if (!client) return { client: null, name: id, rank: Infinity };
  return {
    client,
    name: `${CLIENT_DISPLAY_NAMES[client]} Desktop`,
    rank: CLIENT_ORDER.indexOf(client) * 2,
  };
}

export function InstallerCatalogSection({
  privacyMode,
  lifecycle,
  filterAppId,
  embedded = false,
  compactSourceBar = false,
}: InstallerCatalogSectionProps) {
  const {
    scan,
    busyAction,
    globalBusy,
    busyByClient,
    fetchedCatalog,
    cachedArtifacts,
    downloadedArtifacts,
    allDownloadSources: rawSources,
    activeDownloadSource,
    clientUpdates,
    selectDownloadSource,
    addCustomDownloadSource,
    removeCustomDownloadSource,
    handleCheckClientUpdates,
    handleDownloadCatalogArtifact,
    handleInstallOrUpdateCatalogArtifact,
    handleRevealDownloadedArtifact,
    handleLaunchVerifiedInstaller,
    handleImportCodexArchive,
  } = lifecycle;

  const allDownloadSources = useMemo(
    () => (rawSources && rawSources.length > 0 ? rawSources : buildDefaultDownloadSources(null)),
    [rawSources],
  );
  const activeSource = activeDownloadSource ?? allDownloadSources[0];

  const detectedPlatform = detectCurrentPlatform(scan);
  const [selectedPlatform, setSelectedPlatform] = useState<CatalogPlatform>(detectedPlatform);
  const [userChangedPlatform, setUserChangedPlatform] = useState(false);

  useEffect(() => {
    if (!userChangedPlatform) {
      setSelectedPlatform(detectedPlatform);
    }
  }, [detectedPlatform, userChangedPlatform]);

  const [addingCustom, setAddingCustom] = useState(false);
  const [selectedEntrySources, setSelectedEntrySources] = useState<Record<string, string>>({});

  function handleRemoveActiveCustomSource() {
    if (!activeSource || activeSource.kind !== "custom") return;
    removeCustomDownloadSource(activeSource.id);
  }

  const visibleApps = useMemo(() => {
    if (!fetchedCatalog) return [];
    return fetchedCatalog.apps
      .filter((app) => app.platform === selectedPlatform)
      .map((app) => ({ app, ...catalogPresentation(app.id) }))
      .filter(({ client }) => !filterAppId || client === filterAppId.toLowerCase())
      .sort((a, b) => a.rank - b.rank || a.app.id.localeCompare(b.app.id));
  }, [fetchedCatalog, selectedPlatform, filterAppId]);

  function resolveEntrySourceUrl(app: CatalogArtifactSummary): string | null {
    const key = catalogItemKey(app.id, app.version, app.platform);
    return selectPreferredSourceUrl(app, activeSource?.mirrorPrefix, selectedEntrySources[key]);
  }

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
              value={activeSource?.id ?? ""}
              disabled={busyAction}
              options={allDownloadSources.map((src, index) => ({
                value: src.id,
                label: downloadSourceLabel(src, privacyMode, index),
              }))}
              onChange={(next) => selectDownloadSource(next)}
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
            <strong className="extension-title">安装包列表</strong>
            <Select
              ariaLabel="目标平台"
              size="sm"
              className="catalog-platform-select"
              value={selectedPlatform}
              options={SUPPORTED_CATALOG_PLATFORMS.map((plat) => ({
                value: plat,
                label: PLATFORM_LABELS[plat],
              }))}
              onChange={(next) => {
                setUserChangedPlatform(true);
                setSelectedPlatform(next as CatalogPlatform);
              }}
            />
            {fetchedCatalog && selectedPlatform === detectedPlatform && (clientUpdates?.availableCount ?? 0) > 0 && (
              <span className="status-badge status-warn">{clientUpdates?.availableCount} 项可更新</span>
            )}
          </div>
          <div className="card-actions mt-0">
            {compactSourceBar && (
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
            <BusyButton
              busyKey="catalog:Fetch"
              className={fetchedCatalog ? "btn btn-sm" : "btn btn-primary btn-sm"}
              disabled={(globalBusy ?? busyAction) || !activeSource || !handleCheckClientUpdates}
              onAction={handleCheckClientUpdates}
            >
              检查更新并拉取列表
            </BusyButton>
          </div>
        </div>

        {!privacyMode && activeSource && (
          <div className="inline-tip">
            当前来源：
            <span className="mono">
              {activeSource.mirrorPrefix
                ? `${extractUrlHost(activeSource.mirrorPrefix)} → ${extractUrlHost(activeSource.manifestUrl)}`
                : extractUrlHost(activeSource.manifestUrl)}
            </span>
          </div>
        )}

        {!fetchedCatalog ? (
          <div className="surface-muted catalog-empty-strip">
            <span>点击右上角「检查更新并拉取列表」获取所选平台的最新安装包。</span>
          </div>
        ) : visibleApps.length === 0 ? (
          <div className="surface-muted">
            当前下载源暂无匹配 {PLATFORM_LABELS[selectedPlatform]} 的安装包，可切换平台或下载源重试。
          </div>
        ) : (
          <div className="stack-xs">
            {visibleApps.map(({ app, client, name }) => {
              const itemKey = catalogItemKey(app.id, app.version, app.platform);
              const chosenSourceUrl = resolveEntrySourceUrl(app);
              const savedDownload = downloadedArtifacts?.[itemKey];
              const downloaded = matchesCatalogDownload(app, savedDownload) ? savedDownload : undefined;
              const version = catalogVersionForDisplay(
                app,
                findCachedCatalogArtifact(app, cachedArtifacts),
                downloaded?.msixPackageVersion,
              );
              const hostMatches = isCurrentHostPlatform(scan, app.platform);
              const clientKey = clientKeyForAppId(app.id);
              const entryBusy = clientKey ? (busyByClient?.[clientKey] ?? busyAction) : busyAction;
              const updateInfo =
                hostMatches && clientKey && app.kind === "desktop"
                  ? clientUpdates?.byClient?.[clientKey]?.remoteEntry === app
                    ? clientUpdates.byClient[clientKey]
                    : evaluateClientUpdate(clientKey, scan, { ...fetchedCatalog, apps: [app] }, detectedPlatform, {
                        cachedArtifacts, managedInstalls: lifecycle.managedInstalls,
                      })
                  : null;
              const showNoUpdate = hasNoClientUpdate(updateInfo?.status) &&
                (updateInfo?.status !== "no-newer-mirror-package" ||
                  updateInfo.remoteEntry?.sha256.toLowerCase() === app.sha256.toLowerCase());
              const preview = catalogInstallActions(app, updateInfo?.status);
              const actions = catalogInstallActions(app, updateInfo?.status, downloaded);
              const isCodexEntry = preview.portable;
              const isCodexPortableCandidate = actions.portable;
              const canLaunchDirectly = actions.native;
              const showDirectUpdatePrimary = preview.portable || preview.native || preview.store;
              return (
                <div key={itemKey} className="catalog-item-card">
                  <div className="row-between">
                    <div className="row-wrap min-w-0">
                      {client && (
                        <span className="client-logo-glyph" aria-hidden="true">
                          <ClientBrandLogo client={client} size={16} />
                        </span>
                      )}
                      <div className="min-w-0">
                        <div className="row-wrap">
                          <strong className="extension-title">{name}</strong>
                          <span className="status-badge status-missing">
                            {version ? `v${version}` : "MSIX 版本待校验"}
                          </span>
                          {lifecycle.isCatalogArtifactCached?.(app) && (
                            <span className="status-badge status-ok">已下载</span>
                          )}
                          {updateInfo?.status === "update-available" && version && (
                            <span className="status-badge status-warn">可更新</span>
                          )}
                          {showNoUpdate && (
                            <span className="status-badge status-ok" title={updateInfo?.versionNote ?? undefined}>
                              {NO_UPDATE_LABEL}
                            </span>
                          )}
                          <span className="inline-tip">
                            {INSTALLER_KIND_LABELS[app.installerKind]} · {formatBytes(app.sizeBytes)}
                          </span>
                        </div>
                      </div>
                    </div>

                    <div className="card-actions mt-0">
                      {app.sources.length > 1 && (
                        <Select
                          ariaLabel={`选择 ${name} 节点`}
                          size="sm"
                          className="catalog-node-select"
                          disabled={entryBusy}
                          value={String(app.sources.findIndex((src) => src.url === chosenSourceUrl))}
                          options={app.sources
                            .map((src, index) => ({
                              value: String(index),
                              priority: src.priority,
                              label: `${
                                src.regionHint?.toLowerCase() === "cn"
                                  ? "CN 镜像"
                                  : isGitHubHostedUrl(src.url)
                                    ? "GitHub 镜像"
                                    : src.kind === "mirror"
                                      ? "镜像源"
                                      : "官方源"
                              }${privacyMode ? "" : ` · ${src.host}`}`,
                            }))
                            .sort((a, b) => a.priority - b.priority)}
                          onChange={(next) =>
                            setSelectedEntrySources((prev) => ({ ...prev, [itemKey]: app.sources[Number(next)].url }))
                          }
                        />
                      )}

                      {showDirectUpdatePrimary && (
                        <BusyButton
                          busyKey={`catalog:InstallOrUpdate:${itemKey}`}
                          className="btn btn-primary btn-sm"
                          disabled={entryBusy || !chosenSourceUrl}
                          onAction={async () => {
                            await handleInstallOrUpdateCatalogArtifact({
                              catalog: fetchedCatalog.rawCatalog,
                              manifestSha256: fetchedCatalog.manifestSha256,
                              entry: app,
                              installMode: isCodexEntry && updateInfo?.status === "not-installed" ? "portable" : "system",
                              selectedSourceUrl: chosenSourceUrl,
                              mirrorPrefix: activeSource?.mirrorPrefix ?? null,
                            });
                          }}
                        >
                          {updateInfo?.status === "update-available"
                            ? isCodexEntry
                              ? "一键更新并汉化"
                              : "下载并更新"
                            : isCodexEntry
                              ? "下载并安装便携副本"
                              : "下载并安装"}
                        </BusyButton>
                      )}

                      <BusyButton
                        busyKey={`catalog:Download:${itemKey}`}
                        className={showDirectUpdatePrimary ? "btn btn-sm" : "btn btn-primary btn-sm"}
                        disabled={entryBusy || !chosenSourceUrl || !handleDownloadCatalogArtifact}
                        onAction={async () => {
                          if (!handleDownloadCatalogArtifact) return;
                          await handleDownloadCatalogArtifact({
                            catalog: fetchedCatalog.rawCatalog,
                            manifestSha256: fetchedCatalog.manifestSha256,
                            appId: app.id,
                            version: app.version,
                            platform: app.platform,
                            selectedSourceUrl: chosenSourceUrl,
                            mirrorPrefix: activeSource?.mirrorPrefix ?? null,
                          });
                        }}
                      >
                        {downloaded ? "重新下载" : showDirectUpdatePrimary ? "仅下载" : "下载安装包"}
                      </BusyButton>
                    </div>
                  </div>

                  {activeSource?.mirrorPrefix && chosenSourceUrl && !isGitHubHostedUrl(chosenSourceUrl) && (
                    <div className="inline-tip text-warn">
                      当前节点非 GitHub 域名，代理前缀可能无法转发，建议改选 GitHub 节点或独立镜像站。
                    </div>
                  )}

                  {downloaded && (
                    <div className="catalog-download-result" role="status">
                      <div className="flex-1-min">
                        <strong className="text-ok">已下载并校验</strong>
                        <span className="mono" style={{ marginLeft: 8 }}>
                          {privacyMode ? "文件名已隐藏" : downloaded.fileName}
                        </span>
                        {hostMatches && !downloaded.actions?.native && !downloaded.actions?.portable && !downloaded.actions?.store && (
                          <div className="inline-tip mt-xxs">
                            {isMacOs(scan?.os) && app.kind === "desktop" && /\.zip$/i.test(downloaded.fileName)
                              ? "请核对发布者，在访达中解压并将 .app 拖入「应用程序」手动安装，然后重新扫描。"
                              : "当前平台或来源仅支持下载，请核对发布者后再手动安装。"}
                          </div>
                        )}
                        {!hostMatches && (
                          <div className="inline-tip mt-xxs">
                            该安装包属于其他操作系统或架构，可打开所在目录复制到目标设备。
                          </div>
                        )}
                      </div>
                      <div className="card-actions mt-0">
                        {isCodexPortableCandidate && (
                          <BusyButton
                            busyKey={`catalog:InstallCodex:${itemKey}`}
                            className="btn btn-primary btn-sm"
                            disabled={entryBusy}
                            onAction={() =>
                              handleImportCodexArchive({
                                archivePath: downloaded.verifiedPath,
                                expectedSha256: downloaded.sha256,
                              })
                            }
                          >
                            一键便携安装并汉化
                          </BusyButton>
                        )}
                        {canLaunchDirectly && (
                          <BusyButton
                            busyKey={`catalog:LaunchInstaller:${itemKey}`}
                            className={isCodexPortableCandidate ? "btn btn-sm" : "btn btn-primary btn-sm"}
                            disabled={entryBusy}
                            onAction={() =>
                              handleLaunchVerifiedInstaller({
                                appId: app.id,
                                fileName: downloaded.fileName,
                                expectedSha256: downloaded.sha256,
                              })
                            }
                          >
                            {isCodexPortableCandidate ? "系统安装" : isMacOs(scan?.os) ? "打开安装包" : "直接运行安装程序"}
                          </BusyButton>
                        )}
                        {downloaded.exportedPath && handleRevealDownloadedArtifact && (
                          <BusyButton
                            busyKey={`catalog:Reveal:${itemKey}`}
                            className="btn btn-sm"
                            onAction={() =>
                              handleRevealDownloadedArtifact(downloaded.fileName, downloaded.sha256)
                            }
                          >
                            打开所在目录
                          </BusyButton>
                        )}
                      </div>
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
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
