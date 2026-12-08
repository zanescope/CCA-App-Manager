import { useEffect, useMemo, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import type { CatalogArtifactSummary, InstallerKind } from "../../shared/ipc";
import { DownloadIcon } from "../../ui/Icons";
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
  clientKeyForAppId,
  isCurrentHostPlatform,
  isDirectlyLaunchableInstaller,
  selectPreferredSourceUrl,
} from "./clientUpdates";
import type { LifecycleController } from "./useLifecycle";

interface InstallerCatalogSectionProps {
  privacyMode: boolean;
  lifecycle: LifecycleController;
  filterAppId?: string;
  embedded?: boolean;
  /** Hide the top download-source dropdown when the parent page already renders a shared source strip. */
  compactSourceBar?: boolean;
}

const INSTALLER_KIND_LABELS: Record<InstallerKind, string> = {
  "portable-zip": "便携压缩包",
  "native-installer": "官方安装程序",
  "cli-binary": "独立 CLI",
};

const APP_DISPLAY_NAMES: Record<string, string> = {
  "codex-desktop": "Codex Desktop",
  codex: "Codex Desktop",
  "codex-cli": "Codex CLI",
  "claude-desktop": "Claude Desktop",
  claude: "Claude Desktop",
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

function appGlyph(id: string): { glyph: string; tone: "codex" | "claude" | "antigravity" } {
  const lower = id.toLowerCase();
  if (lower.includes("claude")) return { glyph: "CL", tone: "claude" };
  if (lower.includes("antigravity")) return { glyph: "AG", tone: "antigravity" };
  return { glyph: "CX", tone: "codex" };
}

function appSortRank(id: string): number {
  const lower = id.toLowerCase();
  if (lower.includes("codex")) return lower.includes("cli") ? 1 : 0;
  if (lower.includes("claude")) return lower.includes("code") ? 3 : 2;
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
    fetchedCatalog,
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
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
      {/* Top Download Source Selector Bar (hidden when parent already shows the unified source bar) */}
      {!compactSourceBar && (
        <div className="catalog-source-bar">
          <div style={{ minWidth: 0, flex: "1 1 320px" }}>
            <h2 className="card-title">切换下载源</h2>
            <p className="brand-sub" style={{ marginTop: 3 }}>
              检测和下载仅使用所选来源；失败或超时不会自动切换，请手动选择其他来源重试。镜像代理由第三方提供。
            </p>
          </div>
          <div className="catalog-source-controls">
            <select
              aria-label="选择下载源"
              className="catalog-source-select"
              value={activeSource?.id ?? ""}
              disabled={privacyMode || busyAction}
              onChange={(e) => selectDownloadSource(e.target.value)}
            >
              {allDownloadSources.map((src) => (
                <option key={src.id} value={src.id}>
                  {privacyMode && src.kind === "custom" ? `${src.label}（已隐藏）` : src.label}
                </option>
              ))}
            </select>
            <button
              type="button"
              className="btn"
              disabled={privacyMode || busyAction}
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
                className="btn btn-ghost btn-sm"
                disabled={privacyMode || busyAction}
                onClick={handleRemoveActiveCustomSource}
              >
                删除此源
              </button>
            )}
          </div>
        </div>
      )}

      {privacyMode && (
        <p className="brand-sub" style={{ margin: 0 }}>
          隐私模式已开启：关闭隐私模式后可切换自定义源、拉取清单并下载安装包。
        </p>
      )}

      {/* Inline Add Custom Source Form */}
      {addingCustom && !privacyMode && (
        <div className="catalog-add-box" role="region" aria-label="添加自定义下载源">
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", flexWrap: "wrap", gap: 8 }}>
            <strong style={{ fontSize: 13 }}>添加自定义下载源</strong>
            <div className="seg" role="group" aria-label="自定义源类型">
              <button
                type="button"
                className={customMode === "custom-manifest" ? "active" : ""}
                onClick={() => { setCustomMode("custom-manifest"); setCustomError(null); }}
              >
                独立镜像站 / 清单（推荐）
              </button>
              <button
                type="button"
                className={customMode === "mirror-proxy" ? "active" : ""}
                onClick={() => { setCustomMode("mirror-proxy"); setCustomError(null); }}
              >
                GitHub 代理前缀
              </button>
            </div>
          </div>

          <p className="brand-sub" style={{ margin: 0 }}>
            {customMode === "custom-manifest"
              ? "适用于自建 Cloudflare Worker / R2 / 阿里云 OSS / 腾讯云 COS 镜像站：填站点根域名（自动补全 /catalog.json）或完整清单地址。"
              : "仅适合加速托管在 GitHub（github.com / raw.githubusercontent.com）的清单与发行包；非 GitHub 官方直链请改用「独立镜像站 / 清单」。"}
          </p>

          <div className="form-grid" style={{ marginBottom: 0 }}>
            <label className="field">
              来源名称
              <input
                value={customLabel}
                onChange={(e) => { setCustomLabel(e.target.value); setCustomError(null); }}
                placeholder={customMode === "custom-manifest" ? "例如：自建 R2 / OSS 镜像" : "例如：GitHub 加速代理"}
              />
            </label>
            <label className="field">
              {customMode === "custom-manifest"
                ? "镜像站 HTTPS 地址或清单 URL"
                : "GitHub 代理 HTTPS 前缀"}
              <input
                type="url"
                value={customUrl}
                onChange={(e) => { setCustomUrl(e.target.value); setCustomError(null); }}
                placeholder={
                  customMode === "custom-manifest"
                    ? "例如：https://dl.example.cn/ 或 https://dl.example.cn/catalog.json"
                    : "例如：https://proxy.example.cn/"
                }
              />
            </label>
          </div>

          {customMode === "custom-manifest" && (
            <label className="field">
              清单预期 SHA-256 校验值（可选，64 位十六进制；填写后可防止清单被镜像站篡改）
              <input
                className="mono"
                value={customSha}
                onChange={(e) => { setCustomSha(e.target.value); setCustomError(null); }}
                placeholder="可留空；下载安装包时仍会校验文件大小与 SHA-256"
              />
            </label>
          )}

          {customError && (
            <div className="banner" data-level="error" role="alert" style={{ padding: "8px 12px" }}>
              {customError}
            </div>
          )}

          <div className="card-actions" style={{ marginTop: 0 }}>
            <button type="button" className="btn btn-primary btn-sm" onClick={handleSaveCustomSource}>
              保存并切换至此源
            </button>
            <button
              type="button"
              className="btn btn-sm"
              onClick={() => { setAddingCustom(false); setCustomError(null); }}
            >
              取消
            </button>
          </div>
        </div>
      )}

      {/* Client Installer Download Toolbar & List */}
      <div className="catalog-list-section">
        <div className="catalog-toolbar">
          <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
            <strong style={{ fontSize: 13.5, display: "inline-flex", alignItems: "center", gap: 6 }}>
              <DownloadIcon size={14} />
              <span>客户端更新与安装包下载（Codex / Claude / Antigravity）</span>
            </strong>
            <select
              aria-label="目标平台"
              className="catalog-platform-select"
              value={selectedPlatform}
              onChange={(e) => {
                setUserChangedPlatform(true);
                setSelectedPlatform(e.target.value as CatalogPlatform);
              }}
            >
              {SUPPORTED_CATALOG_PLATFORMS.map((plat) => (
                <option key={plat} value={plat}>
                  {PLATFORM_LABELS[plat]}
                </option>
              ))}
            </select>
            {fetchedCatalog && (
              <span className={`status-badge ${fetchedCatalog.pinned ? "status-ok" : "status-missing"}`}>
                {fetchedCatalog.pinned ? "清单已校验 SHA-256" : "未固定清单校验值 · 仍校验安装包 SHA-256"}
              </span>
            )}
            {fetchedCatalog && selectedPlatform === detectedPlatform && (clientUpdates?.availableCount ?? 0) > 0 && (
              <span className="status-badge status-warn">
                发现 {clientUpdates?.availableCount} 项可更新
              </span>
            )}
          </div>
          <div className="card-actions" style={{ marginTop: 0 }}>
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
                    className="btn btn-ghost btn-sm"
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
              disabled={privacyMode || busyAction || !activeSource || !handleFetchCatalogManifest}
              onAction={async () => {
                if (!activeSource || !handleFetchCatalogManifest) return;
                await handleFetchCatalogManifest(activeSource.manifestUrl, {
                  expectedManifestSha256: activeSource.expectedManifestSha256 ?? null,
                  mirrorPrefix: activeSource.mirrorPrefix ?? null,
                  sourceLabel: activeSource.label,
                });
              }}
            >
              检查更新并拉取列表
            </BusyButton>
          </div>
        </div>

        {!privacyMode && activeSource && (
          <div className="brand-sub" style={{ fontSize: 11.5 }}>
            当前来源：
            <span className="mono">
              {activeSource.mirrorPrefix
                ? `${extractUrlHost(activeSource.mirrorPrefix)} → ${extractUrlHost(activeSource.manifestUrl)}`
                : extractUrlHost(activeSource.manifestUrl)}
            </span>
            {fetchedCatalog && <span> · 清单发布于 {fetchedCatalog.publishedAt}</span>}
          </div>
        )}

        {!fetchedCatalog ? (
          <div className="empty-state-box">
            <p>
              本工具不会在后台自动联网。选择适合当前网络的下载源后点击下方按钮，即可获取各平台安装包列表并支持断点续传下载（所有文件均严格校验 SHA-256）。
            </p>
            <BusyButton
              busyKey="catalog:Fetch"
              className="btn btn-primary btn-sm"
              disabled={privacyMode || busyAction || !activeSource || !handleFetchCatalogManifest}
              onAction={async () => {
                if (!activeSource || !handleFetchCatalogManifest) return;
                await handleFetchCatalogManifest(activeSource.manifestUrl, {
                  expectedManifestSha256: activeSource.expectedManifestSha256 ?? null,
                  mirrorPrefix: activeSource.mirrorPrefix ?? null,
                  sourceLabel: activeSource.label,
                });
              }}
            >
              <DownloadIcon size={13} />
              立即拉取安装包列表
            </BusyButton>
          </div>
        ) : visibleApps.length === 0 ? (
          <div className="note-box" style={{ marginTop: 0 }}>
            当前清单中暂无匹配 {PLATFORM_LABELS[selectedPlatform]}
            {filterAppId ? `（${filterAppId}）` : ""} 的安装包条目，可切换目标平台或更换下载源后重新检测。
          </div>
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            {visibleApps.map((app) => {
              const itemKey = `${app.id}:${app.version}:${app.platform}`;
              const { glyph, tone } = appGlyph(app.id);
              const chosenSourceUrl = resolveEntrySourceUrl(app);
              const downloaded = downloadedArtifacts?.[itemKey];
              const downloadedLower = downloaded?.fileName.toLowerCase() ?? "";
              const hostMatches = isCurrentHostPlatform(scan, app.platform);
              const clientKey = clientKeyForAppId(app.id);
              const updateInfo =
                hostMatches && clientKey && app.kind === "desktop"
                  ? (clientUpdates?.byClient?.[clientKey] ?? null)
                  : null;
              const isCodexEntry =
                hostMatches &&
                clientKey === "codex" &&
                (app.installerKind === "portable-zip" ||
                  (chosenSourceUrl?.toLowerCase().endsWith(".msix") ?? false) ||
                  (chosenSourceUrl?.toLowerCase().endsWith(".zip") ?? false) ||
                  downloadedLower.endsWith(".msix") ||
                  downloadedLower.endsWith(".zip"));
              const isCodexPortableCandidate =
                hostMatches &&
                app.id.toLowerCase().includes("codex") &&
                !app.id.toLowerCase().includes("cli") &&
                (app.installerKind === "portable-zip" ||
                  downloadedLower.endsWith(".msix") ||
                  downloadedLower.endsWith(".zip"));
              const canLaunchDirectly = Boolean(
                downloaded &&
                  downloaded.exportedPath &&
                  hostMatches &&
                  isDirectlyLaunchableInstaller(downloaded.fileName, scan?.os),
              );
              const showDirectUpdatePrimary =
                hostMatches &&
                app.kind === "desktop" &&
                (updateInfo?.status === "update-available" || updateInfo?.status === "not-installed");
              return (
                <div key={itemKey} className="catalog-item-card">
                  <div className="extension-row" style={{ background: "transparent", border: 0, padding: 0 }}>
                    <div style={{ display: "flex", alignItems: "center", gap: 10, minWidth: 0, flex: "1 1 280px" }}>
                      <span className={`client-emblem ${tone}`} aria-hidden="true">{glyph}</span>
                      <div style={{ minWidth: 0 }}>
                        <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 6 }}>
                          <strong style={{ fontSize: 13.5 }}>{formatAppName(app.id)}</strong>
                          <span className="status-badge status-ok">v{app.version}</span>
                          {updateInfo?.status === "update-available" && (
                            <span className="status-badge status-warn">
                              可更新{updateInfo.localVersion ? ` · 当前 v${updateInfo.localVersion}` : ""}
                            </span>
                          )}
                          {updateInfo?.status === "up-to-date" && (
                            <span className="status-badge status-ok">已是最新</span>
                          )}
                          {updateInfo?.status === "ahead" && (
                            <span className="status-badge status-missing">
                              本地较新{updateInfo.localVersion ? ` v${updateInfo.localVersion}` : ""}
                            </span>
                          )}
                          {updateInfo?.status === "not-installed" && (
                            <span className="status-badge status-missing">本机未安装</span>
                          )}
                          <span className="status-badge status-missing">{INSTALLER_KIND_LABELS[app.installerKind]}</span>
                        </div>
                        <div className="client-hero-sub">
                          <span>{formatBytes(app.sizeBytes)}</span>
                          <span>·</span>
                          <span className="mono" title={`SHA-256: ${app.sha256}`}>
                            SHA-256 {app.sha256.slice(0, 12)}…
                          </span>
                        </div>
                      </div>
                    </div>

                    <div className="card-actions" style={{ marginTop: 0 }}>
                      {app.sources.length > 1 && (
                        <select
                          aria-label={`选择 ${formatAppName(app.id)} 节点`}
                          className="catalog-node-select"
                          disabled={privacyMode || busyAction}
                          value={chosenSourceUrl ?? ""}
                          onChange={(e) =>
                            setSelectedEntrySources((prev) => ({ ...prev, [itemKey]: e.target.value }))
                          }
                        >
                          {[...app.sources]
                            .sort((a, b) => a.priority - b.priority)
                            .map((src) => (
                              <option key={src.url} value={src.url}>
                                {src.regionHint?.toLowerCase() === "cn"
                                  ? "CN 镜像"
                                  : isGitHubHostedUrl(src.url)
                                    ? "GitHub 镜像"
                                    : src.kind === "mirror"
                                      ? "镜像源"
                                      : "官方源"}
                                {privacyMode ? "" : ` · ${src.host}`}
                              </option>
                            ))}
                        </select>
                      )}

                      {showDirectUpdatePrimary && (
                        <BusyButton
                          busyKey={`catalog:InstallOrUpdate:${itemKey}`}
                          className="btn btn-primary btn-sm"
                          disabled={privacyMode || busyAction || !chosenSourceUrl}
                          onAction={async () => {
                            await handleInstallOrUpdateCatalogArtifact({
                              catalog: fetchedCatalog.rawCatalog,
                              manifestSha256: fetchedCatalog.manifestSha256,
                              entry: app,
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
                        disabled={privacyMode || busyAction || !chosenSourceUrl || !handleDownloadCatalogArtifact}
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
                    <div className="brand-sub text-warn" style={{ fontSize: 11.5 }}>
                      提示：当前节点非 GitHub 域名，部分公共 GitHub 加速代理可能不支持转发；建议改选 GitHub 节点或使用独立镜像站。
                    </div>
                  )}

                  {downloaded && (
                    <div className="catalog-download-result" role="status">
                      <div className="flex-1-min">
                        <strong className="text-ok">SHA-256 校验通过</strong>
                        <span className="mono" style={{ marginLeft: 8 }}>
                          {privacyMode ? "文件名已隐藏" : downloaded.fileName}
                        </span>
                        <div className="brand-sub mt-xxs">
                          {!hostMatches
                            ? "该安装包属于其他操作系统，可点击「打开所在目录」复制到目标设备安装。"
                            : isCodexPortableCandidate
                              ? "可直接一键解压到本地便携目录并自动汉化（避开微软商店权限限制），也可以运行系统安装程序。"
                              : canLaunchDirectly
                                ? "可直接运行已校验的官方安装程序，安装完成后将自动重新扫描本机以便一键汉化。"
                                : "完成安装后点击顶部「重新扫描本机」即可识别并汉化。"}
                        </div>
                      </div>
                      <div className="card-actions mt-0">
                        {isCodexPortableCandidate && (
                          <BusyButton
                            busyKey={`catalog:InstallCodex:${itemKey}`}
                            className="btn btn-primary btn-sm"
                            disabled={busyAction}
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
                            disabled={privacyMode || busyAction}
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
                            disabled={privacyMode}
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
  return <section className="card" aria-label="切换下载源与安装包下载">{content}</section>;
}
