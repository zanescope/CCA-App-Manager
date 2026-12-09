import { useEffect, useMemo, useRef, useState } from "react";
import { useFlavor } from "../../app/FlavorContext";
import {
  AllAppsScanReport,
  CatalogArtifactSummary,
  CatalogDownloadResult,
  CodexArchiveInstallResult,
  ConfigHealthReport,
  DeepCleanExecutionReport,
  DeepCleanMode,
  DeepCleanSelection,
  FetchedCatalogManifest,
  ManagedInstallRecord,
  TargetApp,
  UninstallExecutionReport,
  UninstallSelection,
  downloadAndStageCatalogArtifact,
  executeDeepClean,
  executeUninstallPlan,
  fetchCatalogManifest,
  getConfigHealth,
  importLocalCodexArchive,
  launchVerifiedInstaller,
  listManagedInstallations,
  prepareClaudePortableCopy,
  prepareCodexPortableCopy,
  previewDeepClean,
  previewUninstallPlan,
  revealDownloadedArtifact,
  scanAllApps,
} from "../../shared/ipc";
import { formatFailureBanner, serializeErrorForBanner } from "../../shared/errorCopy";
import {
  buildDefaultDownloadSources,
  detectCurrentPlatform,
  loadCustomDownloadSources,
  loadSelectedDownloadSourceId,
  saveCustomDownloadSources,
  saveSelectedDownloadSourceId,
  type DownloadSourceProfile,
} from "./catalogSources";
import {
  clientKeyForAppId,
  evaluateAllClientUpdates,
  evaluateClientUpdate,
  isCurrentHostPlatform,
  isDirectlyLaunchableInstaller,
  selectPreferredSourceUrl,
  type ClientKeyId,
} from "./clientUpdates";
import {
  DeepCleanPreviewState,
  applyDeepCleanPreviewError,
  applyDeepCleanPreviewResult,
  beginDeepCleanPreview,
  canExecuteDeepClean,
  clearDeepCleanPreview,
  createInitialDeepCleanState,
  switchDeepCleanApp,
  switchDeepCleanMode,
  updateDeepCleanSelection,
} from "./deepCleanState";
import {
  DEFAULT_UNINSTALL_SELECTION,
  UninstallPreviewState,
  applyUninstallPreviewError,
  applyUninstallPreviewResult,
  beginUninstallPreview,
  canExecuteUninstall,
  clearUninstallPreview,
  createInitialUninstallState,
  setL4Confirmation,
} from "./uninstallState";

export { DEFAULT_UNINSTALL_SELECTION };

export interface LifecycleRefreshDeps {
  scanAllApps: typeof scanAllApps;
  listManagedInstallations: () => Promise<ManagedInstallRecord[]>;
  getConfigHealth: () => Promise<ConfigHealthReport>;
  refreshAuditLogs: () => Promise<void>;
  setScan: (report: AllAppsScanReport | null) => void;
  setManagedInstalls: (records: ManagedInstallRecord[]) => void;
  setConfigHealth: (health: ConfigHealthReport) => void;
  setStatusMessage: (message: string) => void;
  isCurrent?: () => boolean;
  clearRefreshError?: () => void;
}

/**
 * Fault-tolerant refresh orchestrator: runs `scanAllApps` first (updating `PathGuard`), then
 * settles `listManagedInstallations`, `getConfigHealth`, and `refreshAuditLogs` independently so
 * a corrupt `managed-installs.json` or `audit.jsonl` NEVER suppresses `ConfigHealthBanner`.
 */
export async function runLifecycleRefresh(deps: LifecycleRefreshDeps, manual = false): Promise<void> {
  const failures: unknown[] = [];

  let discovery: AllAppsScanReport | undefined;
  try {
    const report = await deps.scanAllApps(manual, (preview) => {
      discovery = preview;
      deps.setScan(preview);
    });
    deps.setScan(report);
  } catch (err) {
    deps.setScan(discovery ? { ...discovery, backupCheckPending: false } : null);
    failures.push(err);
  }

  if (deps.isCurrent && !deps.isCurrent()) return;
  const [managedRes, healthRes, auditRes] = await Promise.allSettled([
    deps.listManagedInstallations(),
    deps.getConfigHealth(),
    deps.refreshAuditLogs(),
  ]);

  if (deps.isCurrent && !deps.isCurrent()) return;
  if (managedRes.status === "fulfilled") {
    deps.setManagedInstalls(managedRes.value);
  } else {
    deps.setManagedInstalls([]);
    failures.push(managedRes.reason);
  }

  if (healthRes.status === "fulfilled") {
    deps.setConfigHealth(healthRes.value);
  } else {
    failures.push(healthRes.reason);
  }

  if (auditRes.status === "rejected") {
    failures.push(auditRes.reason);
  }

  if (failures.length > 0) {
    deps.setStatusMessage(formatFailureBanner("扫描失败", failures[0]));
  } else {
    deps.clearRefreshError?.();
  }
}

interface LifecycleDependencies {
  onStatus: (message: string) => void;
  getStatusGeneration: () => number;
  clearOwnedStatus: (expected: string) => void;
  refreshAuditLogs: (isCurrent: () => boolean) => Promise<void>;
}

export function useLifecycle({
  onStatus: setStatusMessage,
  getStatusGeneration,
  clearOwnedStatus,
  refreshAuditLogs,
}: LifecycleDependencies) {
  const [scan, setScan] = useState<AllAppsScanReport | null>(null);
  const [managedInstalls, setManagedInstalls] = useState<ManagedInstallRecord[]>([]);
  const [configHealth, setConfigHealth] = useState<ConfigHealthReport | null>(null);
  const [scanning, setScanning] = useState(false);
  const [busyAction, setBusyAction] = useState(false);
  const lastRefreshError = useRef<string | null>(null);
  const scanGeneration = useRef(0);

  const [archivePath, setArchivePath] = useState("");
  const [destRoot, setDestRoot] = useState("");
  const [expectedSha256, setExpectedSha256] = useState("");
  const [autoRelocalize, setAutoRelocalize] = useState(true);
  const [acceptUnverifiedUpgrade, setAcceptUnverifiedUpgrade] = useState(false);
  const [lastInstallResult, setLastInstallResult] = useState<CodexArchiveInstallResult | null>(null);

  const [uninstallState, setUninstallState] = useState<UninstallPreviewState>(
    createInitialUninstallState,
  );
  const uninstallStateRef = useRef<UninstallPreviewState>(uninstallState);
  const [lastUninstallReport, setLastUninstallReport] = useState<UninstallExecutionReport | null>(null);
  const [deepCleanState, setDeepCleanState] = useState<DeepCleanPreviewState>(() =>
    createInitialDeepCleanState("claude", "clean-traces-only"),
  );
  const deepCleanStateRef = useRef<DeepCleanPreviewState>(deepCleanState);
  const [lastDeepCleanReport, setLastDeepCleanReport] = useState<DeepCleanExecutionReport | null>(null);
  const [fetchedCatalog, setFetchedCatalog] = useState<FetchedCatalogManifest | null>(null);
  const fetchedCatalogSourceId = useRef<string | null>(null);
  const [downloadedArtifacts, setDownloadedArtifacts] = useState<Record<string, CatalogDownloadResult>>({});

  const { flavor } = useFlavor();
  const defaultSources = useMemo(() => buildDefaultDownloadSources(flavor), [flavor]);
  const [customSources, setCustomSources] = useState<DownloadSourceProfile[]>(() => loadCustomDownloadSources());
  const allDownloadSources = useMemo(
    () => [...defaultSources, ...customSources],
    [defaultSources, customSources],
  );
  const [selectedSourceId, setSelectedSourceId] = useState<string | null>(() => loadSelectedDownloadSourceId());
  const activeDownloadSource = useMemo(
    () =>
      (selectedSourceId ? allDownloadSources.find((src) => src.id === selectedSourceId) : undefined) ??
      allDownloadSources[0],
    [allDownloadSources, selectedSourceId],
  );

  const hostPlatform = detectCurrentPlatform(scan);
  const clientUpdates = useMemo(
    () => evaluateAllClientUpdates(scan, fetchedCatalog, hostPlatform),
    [scan, fetchedCatalog, hostPlatform],
  );

  function selectDownloadSource(id: string) {
    setSelectedSourceId(id);
    saveSelectedDownloadSourceId(id);
  }

  function addCustomDownloadSource(profile: DownloadSourceProfile) {
    const next = [...customSources, profile];
    setCustomSources(next);
    saveCustomDownloadSources(next);
    selectDownloadSource(profile.id);
  }

  function removeCustomDownloadSource(id: string) {
    const next = customSources.filter((item) => item.id !== id);
    setCustomSources(next);
    saveCustomDownloadSources(next);
    if (selectedSourceId === id) {
      selectDownloadSource(defaultSources[0]?.id ?? "github-mirror-gh-proxy");
    }
  }

  function commitUninstallState(next: UninstallPreviewState) {
    uninstallStateRef.current = next;
    setUninstallState(next);
  }

  function commitDeepCleanState(next: DeepCleanPreviewState) {
    deepCleanStateRef.current = next;
    setDeepCleanState(next);
  }

  async function refreshAll(manual = false) {
    const generation = ++scanGeneration.current;
    const statusAtStart = getStatusGeneration();
    setScanning(true);
    try {
      await runLifecycleRefresh(
        {
          isCurrent: () => scanGeneration.current === generation,
          scanAllApps,
          listManagedInstallations,
          getConfigHealth,
          refreshAuditLogs: () => refreshAuditLogs(() => scanGeneration.current === generation),
          setScan: (report) => {
            if (scanGeneration.current === generation) setScan(report);
          },
          setManagedInstalls,
          setConfigHealth,
          setStatusMessage: (message) => {
            if (statusAtStart === getStatusGeneration()) {
              lastRefreshError.current = message;
              setStatusMessage(message);
            }
          },
          clearRefreshError: () => {
            if (statusAtStart === getStatusGeneration() && lastRefreshError.current !== null) {
              clearOwnedStatus(lastRefreshError.current);
              lastRefreshError.current = null;
            }
          },
        },
        manual,
      );
    } finally {
      if (scanGeneration.current === generation) setScanning(false);
    }
  }

  useEffect(() => {
    void refreshAll();
    return () => {
      scanGeneration.current += 1;
    };
  }, []);

  async function handleCodexPortableClone(sourceRoot: string | null) {
    if (!sourceRoot) return;
    setBusyAction(true);
    try {
      const report = await prepareCodexPortableCopy(sourceRoot);
      setStatusMessage(`已准备 Codex 本地运行目录（v${report.appVersion}）。`);
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("准备 Codex 运行目录失败", err));
    } finally {
      setBusyAction(false);
    }
  }

  async function handleClaudePortableClone(sourceRoot: string | null) {
    if (!sourceRoot) return;
    setBusyAction(true);
    try {
      const report = await prepareClaudePortableCopy(sourceRoot);
      setStatusMessage(`已准备 Claude 本地运行目录（v${report.appVersion}）。`);
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("准备 Claude 运行目录失败", err));
    } finally {
      setBusyAction(false);
    }
  }

  async function handleImportCodexArchive(override?: { archivePath: string; expectedSha256?: string }) {
    const effectivePath = (override?.archivePath ?? archivePath).trim();
    const effectiveSha = (override?.expectedSha256 ?? expectedSha256).trim();
    if (!effectivePath) {
      setStatusMessage("请先填写本地 Codex 安装包（.zip 或 .msix）路径。");
      return;
    }
    setBusyAction(true);
    try {
      const res = await importLocalCodexArchive({
        archivePath: effectivePath,
        destRoot: destRoot.trim() || undefined,
        expectedSha256: effectiveSha || undefined,
        autoRelocalize,
        acceptUnverifiedUpgrade,
      });
      setLastInstallResult(res);
      commitUninstallState(createInitialUninstallState());
      setStatusMessage(res.relocalizeDetail);
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("导入并安装 Codex 失败", err));
    } finally {
      setBusyAction(false);
    }
  }

  async function handleFetchCatalogManifest(
    manifestUrl: string,
    options?: {
      expectedManifestSha256?: string | null;
      mirrorPrefix?: string | null;
      sourceLabel?: string;
      sourceId?: string;
      silentStatus?: boolean;
    },
  ): Promise<FetchedCatalogManifest | null> {
    try {
      const manifest = await fetchCatalogManifest(manifestUrl, {
        expectedManifestSha256: options?.expectedManifestSha256 ?? null,
        mirrorPrefix: options?.mirrorPrefix ?? null,
      });
      setFetchedCatalog(manifest);
      fetchedCatalogSourceId.current = options?.sourceId ?? activeDownloadSource?.id ?? null;
      if (!options?.silentStatus) {
        const summary = evaluateAllClientUpdates(scan, manifest, hostPlatform);
        const srcTag = options?.sourceLabel ? `（${options.sourceLabel}）` : "";
        if (summary.availableCount > 0) {
          const names = summary.availableUpdates
            .map((item) => `${item.displayName} ${item.localVersion} → ${item.latestVersion}`)
            .join("、");
          setStatusMessage(`检查完成${srcTag}：发现 ${summary.availableCount} 个可更新版本（${names}）。`);
        } else if (
          Object.values(summary.byClient).some(
            (item) => item.status === "up-to-date" || item.status === "ahead",
          )
        ) {
          setStatusMessage(`检查完成${srcTag}：当前已安装的客户端已是最新。`);
        } else {
          setStatusMessage(`已获取安装包列表${srcTag}（共 ${manifest.apps.length} 项）。`);
        }
      }
      await refreshAuditLogs(() => true);
      return manifest;
    } catch (err) {
      setStatusMessage(formatFailureBanner("获取安装包列表失败", err));
      return null;
    }
  }

  async function handleCheckClientUpdates() {
    if (!activeDownloadSource) return;
    await handleFetchCatalogManifest(activeDownloadSource.manifestUrl, {
      expectedManifestSha256: activeDownloadSource.expectedManifestSha256 ?? null,
      mirrorPrefix: activeDownloadSource.mirrorPrefix ?? null,
      sourceLabel: activeDownloadSource.label,
      sourceId: activeDownloadSource.id,
    });
  }

  async function handleDownloadCatalogArtifact(params: {
    catalog: string;
    manifestSha256: string;
    appId: string;
    version: string;
    platform: string;
    selectedSourceUrl?: string | null;
    mirrorPrefix?: string | null;
  }) {
    setBusyAction(true);
    try {
      const result = await downloadAndStageCatalogArtifact({
        ...params,
        exportToDownloads: true,
      });
      const key = `${result.appId}:${result.version}:${result.platform}`;
      setDownloadedArtifacts((prev) => ({ ...prev, [key]: result }));
      setStatusMessage(`已下载 ${result.appId} v${result.version}（${result.fileName}）。`);
      await refreshAuditLogs(() => true);
    } catch (err) {
      setStatusMessage(formatFailureBanner("下载安装包失败", err));
    } finally {
      setBusyAction(false);
    }
  }

  async function handleInstallOrUpdateCatalogArtifact(params: {
    catalog: string;
    manifestSha256: string;
    entry: CatalogArtifactSummary;
    selectedSourceUrl?: string | null;
    mirrorPrefix?: string | null;
  }) {
    setBusyAction(true);
    try {
      const result = await downloadAndStageCatalogArtifact({
        catalog: params.catalog,
        manifestSha256: params.manifestSha256,
        appId: params.entry.id,
        version: params.entry.version,
        platform: params.entry.platform,
        selectedSourceUrl: params.selectedSourceUrl ?? null,
        mirrorPrefix: params.mirrorPrefix ?? null,
        exportToDownloads: true,
      });
      const key = `${result.appId}:${result.version}:${result.platform}`;
      setDownloadedArtifacts((prev) => ({ ...prev, [key]: result }));

      if (!isCurrentHostPlatform(scan, result.platform)) {
        setStatusMessage(`已下载跨平台安装包 ${result.fileName}，可打开所在目录复制到目标设备。`);
        await refreshAuditLogs(() => true);
        return;
      }

      const client = clientKeyForAppId(result.appId);
      const lowerName = result.fileName.toLowerCase();
      const isCodexPortable =
        client === "codex" &&
        (params.entry.installerKind === "portable-zip" ||
          lowerName.endsWith(".msix") ||
          lowerName.endsWith(".zip"));

      if (isCodexPortable) {
        const managedCodex = managedInstalls.find(
          (rec) => rec.appId.toLowerCase() === "codex" && rec.installMethod === "portable-zip",
        );
        const res = await importLocalCodexArchive({
          archivePath: result.verifiedPath,
          destRoot: managedCodex?.installRoot ?? (destRoot.trim() || undefined),
          expectedSha256: result.sha256,
          autoRelocalize,
          acceptUnverifiedUpgrade,
        });
        setLastInstallResult(res);
        commitUninstallState(createInitialUninstallState());
        setStatusMessage(res.relocalizeDetail);
        await refreshAll(true);
        return;
      }

      if (result.exportedPath && isDirectlyLaunchableInstaller(result.fileName, scan?.os)) {
        const hadBackupBefore =
          client === "claude"
            ? Boolean(scan?.claude.hasBackup)
            : client === "antigravity"
              ? Boolean(scan?.antigravity.hasBackup)
              : false;
        const launch = await launchVerifiedInstaller(result.appId, result.fileName, result.sha256);
        if (launch.waited) {
          if (launch.exitCode === 0) {
            setStatusMessage(
              hadBackupBefore
                ? `${result.appId} v${result.version} 已更新；官方更新会恢复英文界面，可点击「一键汉化」重新汉化。`
                : `${result.appId} v${result.version} 安装完成。`,
            );
          } else {
            const codeDetail = launch.exitCode !== null ? `（退出码 ${launch.exitCode}）` : "";
            setStatusMessage(`安装程序已退出${codeDetail}，已重新扫描安装状态。`);
          }
          await refreshAll(true);
        } else {
          setStatusMessage(`已打开安装程序 ${result.fileName}，安装完成后点击右上角「重新扫描」即可。`);
          await refreshAuditLogs(() => true);
        }
        return;
      }

      setStatusMessage(`已下载 ${result.appId} v${result.version}，可到系统下载目录运行安装。`);
      await refreshAuditLogs(() => true);
    } catch (err) {
      setStatusMessage(formatFailureBanner("下载并安装失败", err));
    } finally {
      setBusyAction(false);
    }
  }

  /**
   * One-click serial flow for Step 1:
   * fetch_catalog_manifest -> match host platform entry -> download_and_stage_catalog_artifact
   * -> Codex import_local_codex_archive / Claude & Antigravity launch_verified_installer -> rescan.
   */
  async function handleOneClickInstallClient(client: ClientKeyId) {
    if (!activeDownloadSource) return;
    let manifest =
      fetchedCatalog && fetchedCatalogSourceId.current === activeDownloadSource.id
        ? fetchedCatalog
        : null;
    if (!manifest) {
      manifest = await handleFetchCatalogManifest(activeDownloadSource.manifestUrl, {
        expectedManifestSha256: activeDownloadSource.expectedManifestSha256 ?? null,
        mirrorPrefix: activeDownloadSource.mirrorPrefix ?? null,
        sourceLabel: activeDownloadSource.label,
        sourceId: activeDownloadSource.id,
        silentStatus: true,
      });
      if (!manifest) return;
    }

    const info = evaluateClientUpdate(client, scan, manifest, hostPlatform);
    const entry = info.remoteEntry;
    if (!entry) {
      setStatusMessage(`当前线路暂无适配当前系统的 ${info.displayName} 安装包，可切换线路重试。`);
      return;
    }
    const chosenSourceUrl = selectPreferredSourceUrl(entry, activeDownloadSource.mirrorPrefix);
    if (!chosenSourceUrl) {
      setStatusMessage(`当前线路缺少可用的 ${info.displayName} 下载地址，请切换线路重试。`);
      return;
    }
    await handleInstallOrUpdateCatalogArtifact({
      catalog: manifest.rawCatalog,
      manifestSha256: manifest.manifestSha256,
      entry,
      selectedSourceUrl: chosenSourceUrl,
      mirrorPrefix: activeDownloadSource.mirrorPrefix ?? null,
    });
  }

  async function handleUpdateClient(client: ClientKeyId) {
    await handleOneClickInstallClient(client);
  }

  async function handleRevealDownloadedArtifact(fileName: string, expectedSha256: string) {
    try {
      await revealDownloadedArtifact(fileName, expectedSha256);
    } catch (err) {
      setStatusMessage(formatFailureBanner("打开下载目录失败", err));
    }
  }

  async function handleLaunchVerifiedInstaller(params: {
    appId: string;
    fileName: string;
    expectedSha256: string;
  }) {
    setBusyAction(true);
    try {
      const result = await launchVerifiedInstaller(
        params.appId,
        params.fileName,
        params.expectedSha256,
      );
      if (result.waited) {
        if (result.exitCode === 0) {
          setStatusMessage(`安装程序 ${result.fileName} 已完成，已重新扫描。`);
        } else {
          const codeDetail = result.exitCode !== null ? `（退出码 ${result.exitCode}）` : "";
          setStatusMessage(`安装程序 ${result.fileName} 已退出${codeDetail}，已重新扫描。`);
        }
        await refreshAll(true);
      } else {
        setStatusMessage(`已打开安装程序 ${result.fileName}，安装完成后点击「重新扫描」即可。`);
        await refreshAuditLogs(() => true);
      }
    } catch (err) {
      setStatusMessage(formatFailureBanner("运行安装程序失败", err));
    } finally {
      setBusyAction(false);
    }
  }

  async function handlePreviewUninstall(installId: string, nextSelection?: UninstallSelection) {
    setLastUninstallReport(null);
    const transition = beginUninstallPreview(uninstallStateRef.current, installId, nextSelection);
    commitUninstallState(transition.state);
    try {
      const plan = await previewUninstallPlan(installId, transition.effectiveSelection);
      commitUninstallState(
        applyUninstallPreviewResult(uninstallStateRef.current, transition.requestSeq, plan),
      );
    } catch (err) {
      const serialized = serializeErrorForBanner(err);
      commitUninstallState(
        applyUninstallPreviewError(uninstallStateRef.current, transition.requestSeq, serialized),
      );
      setStatusMessage(formatFailureBanner("生成卸载预览失败", err));
    }
  }

  function handleToggleL4Confirm(confirmed: boolean) {
    commitUninstallState(setL4Confirmation(uninstallStateRef.current, confirmed));
  }

  function handleCloseUninstallPreview() {
    commitUninstallState(clearUninstallPreview(uninstallStateRef.current));
  }

  async function handleExecuteUninstall() {
    const current = uninstallStateRef.current;
    if (!canExecuteUninstall(current, busyAction) || !current.plan) return;
    const planSnapshot = current.plan;
    const selectionSnapshot = current.selection;
    setBusyAction(true);
    try {
      const report = await executeUninstallPlan(
        planSnapshot.installId,
        planSnapshot,
        selectionSnapshot,
      );
      setLastUninstallReport(report);
      commitUninstallState(createInitialUninstallState());
      setStatusMessage(
        `卸载完成：已清理 ${report.removedPaths.length} 项，保留 ${report.preservedUserData.length} 项个人数据。`,
      );
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("执行卸载失败", err));
    } finally {
      setBusyAction(false);
    }
  }

  function handleSelectDeepCleanApp(app: TargetApp) {
    setLastDeepCleanReport(null);
    commitDeepCleanState(switchDeepCleanApp(deepCleanStateRef.current, app));
  }

  function handleSelectDeepCleanMode(mode: DeepCleanMode) {
    setLastDeepCleanReport(null);
    commitDeepCleanState(switchDeepCleanMode(deepCleanStateRef.current, mode));
  }

  function handleUpdateDeepCleanSelection(patch: Partial<DeepCleanSelection>) {
    commitDeepCleanState(updateDeepCleanSelection(deepCleanStateRef.current, patch));
  }

  function handleCloseDeepCleanPreview() {
    commitDeepCleanState(clearDeepCleanPreview(deepCleanStateRef.current));
  }

  async function handlePreviewDeepClean(app?: TargetApp, nextSelection?: DeepCleanSelection) {
    setLastDeepCleanReport(null);
    const transition = beginDeepCleanPreview(deepCleanStateRef.current, app, nextSelection);
    commitDeepCleanState(transition.state);
    try {
      const plan = await previewDeepClean(transition.targetApp, transition.effectiveSelection);
      commitDeepCleanState(
        applyDeepCleanPreviewResult(deepCleanStateRef.current, transition.requestSeq, plan),
      );
    } catch (err) {
      const serialized = serializeErrorForBanner(err);
      commitDeepCleanState(
        applyDeepCleanPreviewError(deepCleanStateRef.current, transition.requestSeq, serialized),
      );
      setStatusMessage(formatFailureBanner("扫描清理清单失败", err));
    }
  }

  async function handleExecuteDeepClean() {
    const current = deepCleanStateRef.current;
    if (!canExecuteDeepClean(current, busyAction) || !current.plan) return;
    const planSnapshot = current.plan;
    const selectionSnapshot = current.selection;
    setBusyAction(true);
    try {
      const report = await executeDeepClean(
        planSnapshot.app,
        planSnapshot.planDigest,
        selectionSnapshot,
      );
      setLastDeepCleanReport(report);
      commitDeepCleanState(clearDeepCleanPreview(deepCleanStateRef.current));
      const modeName = report.mode === "uninstall-and-clean" ? "彻底卸载" : "缓存清理";
      const failNote =
        report.failedItems.length > 0 ? `，另有 ${report.failedItems.length} 项未完成` : "";
      setStatusMessage(
        `${modeName}完成：清理 ${report.removedItems.length} 项，保留 ${report.preservedL4Count} 项个人数据${failNote}。`,
      );
      await refreshAll(true);
    } catch (err) {
      setStatusMessage(formatFailureBanner("执行清理失败", err));
    } finally {
      setBusyAction(false);
    }
  }

  return {
    scan,
    managedInstalls,
    configHealth,
    scanning,
    busyAction,
    archivePath,
    setArchivePath,
    destRoot,
    setDestRoot,
    expectedSha256,
    setExpectedSha256,
    autoRelocalize,
    setAutoRelocalize,
    acceptUnverifiedUpgrade,
    setAcceptUnverifiedUpgrade,
    lastInstallResult,
    selectedUninstallId: uninstallState.selectedInstallId,
    uninstallSelection: uninstallState.selection,
    uninstallPlan: uninstallState.plan,
    uninstallPreviewError: uninstallState.previewError,
    uninstallPreviewLoading: uninstallState.loading,
    canConfirmUninstall: canExecuteUninstall(uninstallState, busyAction),
    lastUninstallReport,
    deepCleanApp: deepCleanState.selectedApp,
    deepCleanSelection: deepCleanState.selection,
    deepCleanPlan: deepCleanState.plan,
    deepCleanPreviewError: deepCleanState.previewError,
    deepCleanPreviewLoading: deepCleanState.loading,
    canConfirmDeepClean: canExecuteDeepClean(deepCleanState, busyAction),
    lastDeepCleanReport,
    fetchedCatalog,
    downloadedArtifacts,
    allDownloadSources,
    activeDownloadSource,
    hostPlatform,
    clientUpdates,
    selectDownloadSource,
    addCustomDownloadSource,
    removeCustomDownloadSource,
    refreshAll,
    handleCodexPortableClone,
    handleClaudePortableClone,
    handleImportCodexArchive,
    handleFetchCatalogManifest,
    handleCheckClientUpdates,
    handleDownloadCatalogArtifact,
    handleInstallOrUpdateCatalogArtifact,
    handleOneClickInstallClient,
    handleUpdateClient,
    handleRevealDownloadedArtifact,
    handleLaunchVerifiedInstaller,
    handlePreviewUninstall,
    handleCloseUninstallPreview,
    handleToggleL4Confirm,
    handleExecuteUninstall,
    handleSelectDeepCleanApp,
    handleSelectDeepCleanMode,
    handleUpdateDeepCleanSelection,
    handleCloseDeepCleanPreview,
    handlePreviewDeepClean,
    handleExecuteDeepClean,
  };
}

export type LifecycleController = ReturnType<typeof useLifecycle>;
