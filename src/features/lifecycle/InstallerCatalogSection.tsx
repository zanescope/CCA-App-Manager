import { useEffect, useMemo, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import type { CatalogArtifactSummary, InstallerKind } from "../../shared/ipc";
import { ClientBrandLogo, DownloadIcon } from "../../ui/Icons";
import { Select } from "../../ui/Select";
import type { ClientKey } from "../localization/clientMetadata";
import {
  SUPPORTED_CATALOG_PLATFORMS,
  buildDefaultDownloadSources,
  detectCurrentPlatform,
  extractUrlHost,
  isGitHubHostedUrl,
  validateCustomSourceInput,
  type CatalogPlatform,
} from "./catalogSources";
import {
  catalogVersionForDisplay,
  clientKeyForAppId,
  evaluateClientUpdate,
  findCachedCatalogArtifact,
  hasNoClientUpdate,
  isCurrentHostPlatform,
  isDirectlyLaunchableInstaller,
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

const APP_DISPLAY_NAMES: Record<string, string> = {
  "codex-desktop": "Codex Desktop",
  codex: "Codex Desktop",
  "codex-cli": "Codex CLI",
  "claude-desktop": "Claude 桌面端",
  claude: "Claude 桌面端",
  "claude-code": "Claude Code",
  "antigravity-desktop": "Antigravity Desktop",
  antigravity: "Antigravity Desktop",
};

const PLATFORM_LABELS: Record<CatalogPlatform, string> = {
  "windows-x64": "Windows x64",
  "macos-arm64": "macOS Apple Silicon",
  "macos-x64": "macOS Intel",
  "linux-x64": "Linux x64",
};

function formatAppName(id: string): string {
  return APP_DISPLAY_NAMES[id.toLowerCase()] ?? id;
}

function clientForAppId(id: string): ClientKey {
  const lower = id.toLowerCase();
  if (lower.includes("claude")) return "claude";
  if (lower.includes("antigravity")) return "antigravity";
  return "codex";
}

function appSortRank(id: string): number {
  const lower = id.toLowerCase();
  if (lower.includes("claude")) return lower.includes("code") ? 1 : 0;
  if (lower.includes("codex")) return lower.includes("cli") ? 3 : 2;
  if (lower.includes("antigravity")) return 4;
  return 5;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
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
    handleFetchCatalogManifest,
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
  const [customMode, setCustomMode] = useState<"custom-manifest" | "mirror-proxy">("custom-manifest");
  const [customLabel, setCustomLabel] = useState("");
  const [customUrl, setCustomUrl] = useState("");
  const [customSha, setCustomSha] = useState("");
  const [customError, setCustomError] = useState<string | null>(null);
  const [selectedEntrySources, setSelectedEntrySources] = useState<Record<string, string>>({});

  function handleSaveCustomSource() {
    const base = allDownloadSources[0];
    if (!base) return;
    const result = validateCustomSourceInput({
      label: customLabel,
      mode: customMode,
      url: customUrl,
      sha256: customSha,
      baseManifestUrl: base.manifestUrl,
      baseManifestSha256: base.expectedManifestSha256,
    });
    if (!result.ok) {
      setCustomError(result.error);
      return;
    }
    addCustomDownloadSource(result.profile);
    setAddingCustom(false);
    setCustomLabel("");
    setCustomUrl("");
    setCustomSha("");
    setCustomError(null);
  }

  function handleRemoveActiveCustomSource() {
    if (!activeSource || activeSource.kind !== "custom") return;
    removeCustomDownloadSource(activeSource.id);
  }

  const visibleApps = useMemo<CatalogArtifactSummary[]>(() => {
    if (!fetchedCatalog) return [];
    return fetchedCatalog.apps
      .filter((app) => app.platform === selectedPlatform)
      .filter((app) => !filterAppId || app.id.toLowerCase().includes(filterAppId.toLowerCase()))
      .sort((a, b) => appSortRank(a.id) - appSortRank(b.id) || a.id.localeCompare(b.id));
  }, [fetchedCatalog, selectedPlatform, filterAppId]);

  function resolveEntrySourceUrl(app: CatalogArtifactSummary): string | null {
    const key = `${app.id}:${app.version}:${app.platform}`;
    return selectPreferredSourceUrl(app, activeSource?.mirrorPrefix, selectedEntrySources[key]);
  }

  const content = (
    <div className="stack-md">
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
              options={allDownloadSources.map((src) => ({
                value: src.id,
                label: privacyMode && src.kind === "custom" ? `${src.label}（已隐藏）` : src.label,
              }))}
              onChange={(next) => selectDownloadSource(next)}
            />
            <button
              type="button"
              className="btn btn-sm"
              disabled={privacyMode || busyAction}
              title={privacyMode ? "关闭隐私遮罩后可添加私有下载源" : undefined}
              onClick={() => {
                setAddingCustom((prev) => !prev);
                setCustomError(null);
              }}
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

      {addingCustom && !privacyMode && (
        <div className="catalog-add-box" role="region" aria-label="添加自定义下载源">
          <div className="row-between">
            <strong className="extension-title">添加自定义下载源</strong>
            <div className="seg" role="group" aria-label="自定义源类型">
              <button
                type="button"
                className={customMode === "custom-manifest" ? "active" : ""}
                onClick={() => {
                  setCustomMode("custom-manifest");
                  setCustomError(null);
                }}
              >
                独立镜像站 / 清单
              </button>
              <button
                type="button"
                className={customMode === "mirror-proxy" ? "active" : ""}
                onClick={() => {
                  setCustomMode("mirror-proxy");
                  setCustomError(null);
                }}
              >
                GitHub 代理前缀
              </button>
            </div>
          </div>

          <div className="form-grid mb-0">
            <label className="field">
              来源名称
              <input
                value={customLabel}
                onChange={(e) => {
                  setCustomLabel(e.target.value);
                  setCustomError(null);
                }}
                placeholder={customMode === "custom-manifest" ? "例如：自建镜像站" : "例如：GitHub 加速代理"}
              />
            </label>
            <label className="field">
              {customMode === "custom-manifest" ? "镜像站 HTTPS 地址或清单 URL" : "GitHub 代理 HTTPS 前缀"}
              <input
                type="url"
                value={customUrl}
                onChange={(e) => {
                  setCustomUrl(e.target.value);
                  setCustomError(null);
                }}
                placeholder={
                  customMode === "custom-manifest"
                    ? "https://dl.example.cn/catalog.json"
                    : "https://proxy.example.cn/"
                }
              />
            </label>
          </div>

          {customMode === "custom-manifest" && (
            <label className="field">
              清单预期 SHA-256（可选）
              <input
                className="mono"
                value={customSha}
                onChange={(e) => {
                  setCustomSha(e.target.value);
                  setCustomError(null);
                }}
                placeholder="64 位十六进制校验值（可留空）"
              />
            </label>
          )}

          {customError && (
            <div className="banner" data-level="error" role="alert">
              {customError}
            </div>
          )}

          <div className="card-actions mt-0">
            <button type="button" className="btn btn-primary btn-sm" onClick={handleSaveCustomSource}>
              保存并切换至此源
            </button>
            <button
              type="button"
              className="btn btn-sm"
              onClick={() => {
                setAddingCustom(false);
                setCustomError(null);
              }}
            >
              取消
            </button>
          </div>
        </div>
      )}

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
                  onClick={() => {
                    setAddingCustom((prev) => !prev);
                    setCustomError(null);
                  }}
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
              disabled={(globalBusy ?? busyAction) || !activeSource || !handleFetchCatalogManifest}
              onAction={async () => {
                if (!activeSource || !handleFetchCatalogManifest) return;
                await handleFetchCatalogManifest(activeSource.manifestUrl, {
                  expectedManifestSha256: activeSource.expectedManifestSha256 ?? null,
                  mirrorPrefix: activeSource.mirrorPrefix ?? null,
                  sourceLabel: activeSource.label,
                  sourceId: activeSource.id,
                });
              }}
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
          <div className="empty-state-box">
            <p>点击下方按钮获取所选下载源的安装包列表。</p>
            <BusyButton
              busyKey="catalog:Fetch"
              className="btn btn-primary btn-sm"
              disabled={(globalBusy ?? busyAction) || !activeSource || !handleFetchCatalogManifest}
              onAction={async () => {
                if (!activeSource || !handleFetchCatalogManifest) return;
                await handleFetchCatalogManifest(activeSource.manifestUrl, {
                  expectedManifestSha256: activeSource.expectedManifestSha256 ?? null,
                  mirrorPrefix: activeSource.mirrorPrefix ?? null,
                  sourceLabel: activeSource.label,
                  sourceId: activeSource.id,
                });
              }}
            >
              <DownloadIcon size={13} />
              拉取安装包列表
            </BusyButton>
          </div>
        ) : visibleApps.length === 0 ? (
          <div className="surface-muted">
            当前下载源暂无匹配 {PLATFORM_LABELS[selectedPlatform]} 的安装包，可切换平台或下载源重试。
          </div>
        ) : (
          <div className="stack-xs">
            {visibleApps.map((app) => {
              const itemKey = `${app.id}:${app.version}:${app.platform}`;
              const chosenSourceUrl = resolveEntrySourceUrl(app);
              const savedDownload = downloadedArtifacts?.[itemKey];
              const downloaded = matchesCatalogDownload(app, savedDownload) ? savedDownload : undefined;
              const version = catalogVersionForDisplay(
                app,
                findCachedCatalogArtifact(app, cachedArtifacts),
                downloaded?.msixPackageVersion,
              );
              const downloadedLower = downloaded?.fileName.toLowerCase() ?? "";
              const hostMatches = isCurrentHostPlatform(scan, app.platform);
              const clientKey = clientKeyForAppId(app.id);
              const entryBusy = clientKey ? (busyByClient?.[clientKey] ?? busyAction) : busyAction;
              const updateInfo =
                hostMatches && clientKey && app.kind === "desktop"
                  ? clientUpdates?.byClient?.[clientKey]?.remoteEntry?.sha256 === app.sha256
                    ? clientUpdates.byClient[clientKey]
                    : evaluateClientUpdate(clientKey, scan, { ...fetchedCatalog, apps: [app] }, detectedPlatform, {
                        cachedArtifacts, managedInstalls: lifecycle.managedInstalls,
                      })
                  : null;
              const showNoUpdate = hasNoClientUpdate(updateInfo?.status) &&
                (updateInfo?.status !== "no-newer-mirror-package" ||
                  updateInfo.remoteEntry?.sha256.toLowerCase() === app.sha256.toLowerCase());
              const isCodexEntry =
                hostMatches && scan?.os?.toLowerCase() === "windows" &&
                clientKey === "codex" &&
                (app.installerKind === "portable-zip" ||
                  /\.(?:zip|msix)(?:[?#]|$)/i.test(chosenSourceUrl ?? "") ||
                  downloadedLower.endsWith(".msix") ||
                  downloadedLower.endsWith(".zip"));
              const isCodexPortableCandidate =
                hostMatches && scan?.os?.toLowerCase() === "windows" &&
                app.id.toLowerCase().includes("codex") &&
                !app.id.toLowerCase().includes("cli") &&
                (app.installerKind === "portable-zip" ||
                  downloadedLower.endsWith(".msix") ||
                  downloadedLower.endsWith(".zip"));
              const platformCanVerify = scan?.os?.toLowerCase() === "windows" || fetchedCatalog.pinned;
              const canLaunchDirectly = Boolean(
                platformCanVerify &&
                downloaded &&
                  downloaded.exportedPath &&
                  hostMatches &&
                  isDirectlyLaunchableInstaller(downloaded.fileName, scan?.os),
              );
              const unsupportedArchive = clientKey === "codex" && !isCodexEntry &&
                (app.installerKind === "portable-zip" || /\.(?:zip|msix)(?:[?#]|$)/i.test(chosenSourceUrl ?? ""));
              const showDirectUpdatePrimary =
                hostMatches && platformCanVerify && !unsupportedArchive &&
                app.kind === "desktop" &&
                (updateInfo?.status === "update-available" || updateInfo?.status === "not-installed");
              return (
                <div key={itemKey} className="catalog-item-card">
                  <div className="row-between">
                    <div className="row-wrap min-w-0">
                      <span className="client-logo-glyph" aria-hidden="true">
                        <ClientBrandLogo client={clientForAppId(app.id)} size={16} />
                      </span>
                      <div className="min-w-0">
                        <div className="row-wrap">
                          <strong className="extension-title">{formatAppName(app.id)}</strong>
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
                          ariaLabel={`选择 ${formatAppName(app.id)} 节点`}
                          size="sm"
                          className="catalog-node-select"
                          disabled={entryBusy}
                          value={chosenSourceUrl ?? ""}
                          options={[...app.sources]
                            .sort((a, b) => a.priority - b.priority)
                            .map((src) => ({
                              value: src.url,
                              label: `${
                                src.regionHint?.toLowerCase() === "cn"
                                  ? "CN 镜像"
                                  : isGitHubHostedUrl(src.url)
                                    ? "GitHub 镜像"
                                    : src.kind === "mirror"
                                      ? "镜像源"
                                      : "官方源"
                              }${privacyMode ? "" : ` · ${src.host}`}`,
                            }))}
                          onChange={(next) =>
                            setSelectedEntrySources((prev) => ({ ...prev, [itemKey]: next }))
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
                              ? "下载并安装便携版"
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
                        <DownloadIcon size={13} />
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
                        {hostMatches && !platformCanVerify && (
                          <div className="inline-tip mt-xxs">
                            此平台尚未核实发布者，请先核对来源再手动安装。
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
                            {isCodexPortableCandidate ? "系统安装" : "直接运行安装程序"}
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
    <section className="card" aria-label="下载源与安装包列表">
      {content}
    </section>
  );
}
