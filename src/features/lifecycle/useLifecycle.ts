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
 * a corrupt `managed-installs.json` or `audit.jsonl` NEVER suppresses `ConfigHealthBanner`!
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
  const [downloadedArtifacts, setDownloadedArtifacts] = useState<Record<string, CatalogDownloadResult>>({});

  const { flavor } = useFlavor();
  const defaultSources = useMemo(() => buildDefaultDownloadSources(flavor), [flavor]);
  const [customSources, setCustomSources] = useState<DownloadSourceProfile[]>(() => loadCustomDownloadSources());
  const allDownloadSources = useMemo(
    () => [...defaultSources, ...customSources],
    [defaultSources, customSources],
  );
  const [selectedSourceId, setSelectedSourceId] = useState<string>(
    () => loadSelectedDownloadSourceId() ?? defaultSources[0]?.id ?? "github-official",
  );
  const activeDownloadSource = useMemo(
    () => allDownloadSources.find((src) => src.id === selectedSourceId) ?? allDownloadSources[0],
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
      selectDownloadSource(defaultSources[0]?.id ?? "github-official");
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
    return () => { scanGeneration.current += 1; };
  }, []);

  async function handleCodexPortableClone(sourceRoot: string | null) {
    if (!sourceRoot) return;
    setBusyAction(true);
    try {
      const report = await prepareCodexPortableCopy(sourceRoot);
      setStatusMessage(
        `已创建 Codex 便携副本（版本 ${report.appVersion}，共 ${report.copiedFileCount} 个文件校验通过）。`,
      );
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("创建 Codex 便携副本失败", err));
    } finally {
      setBusyAction(false);
    }
  }

  async function handleClaudePortableClone(sourceRoot: string | null) {
    if (!sourceRoot) return;
    setBusyAction(true);
    try {
      const report = await prepareClaudePortableCopy(sourceRoot);
      const dualDetail = report.secondaryAsarPath ? "含 app.asar + ion-dist.asar 双包" : "含 app.asar";
      setStatusMessage(
        `已创建 Claude Desktop 便携副本（版本 ${report.appVersion}，${dualDetail}，共 ${report.copiedFileCount} 个文件校验通过）。`,
      );
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("创建 Claude Desktop 便携副本失败", err));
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
      // Invalidate any stale uninstall preview after an install or upgrade!
      commitUninstallState(createInitialUninstallState());
      setStatusMessage(res.relocalizeDetail);
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("导入并安装 Codex 便携包失败", err));
    } finally {
      setBusyAction(false);
    }
  }

  async function handleFetchCatalogManifest(
    manifestUrl: string,
    options?: { expectedManifestSha256?: string | null; mirrorPrefix?: string | null; sourceLabel?: string },
  ) {
    try {
      const manifest = await fetchCatalogManifest(manifestUrl, {
        expectedManifestSha256: options?.expectedManifestSha256 ?? null,
        mirrorPrefix: options?.mirrorPrefix ?? null,
      });
      setFetchedCatalog(manifest);
      const summary = evaluateAllClientUpdates(scan, manifest, hostPlatform);
      const srcTag = options?.sourceLabel ? `（${options.sourceLabel}）` : "";
      if (summary.availableCount > 0) {
        const names = summary.availableUpdates
          .map((item) => `${item.displayName} ${item.localVersion} → ${item.latestVersion}`)
          .join("、");
        setStatusMessage(`检查更新完成${srcTag}：发现 ${summary.availableCount} 个客户端可更新（${names}）。`);
      } else if (
        Object.values(summary.byClient).some(
          (item) => item.status === "up-to-date" || item.status === "ahead",
        )
      ) {
        setStatusMessage(
          `检查更新完成${srcTag}：本机已检测到的客户端均为最新（清单共 ${manifest.apps.length} 项）。`,
        );
      } else {
        setStatusMessage(
          `已拉取软件清单${srcTag}（共 ${manifest.apps.length} 项，${manifest.pinned ? "已通过 SHA-256 钉扎校验" : "下载安装包时仍强制校验 SHA-256"}）。`,
        );
      }
      await refreshAuditLogs(() => true);
    } catch (err) {
      setStatusMessage(formatFailureBanner("检查更新 / 拉取软件清单失败", err));
    }
  }

  async function handleCheckClientUpdates() {
    if (!activeDownloadSource) return;
    await handleFetchCatalogManifest(activeDownloadSource.manifestUrl, {
      expectedManifestSha256: activeDownloadSource.expectedManifestSha256 ?? null,
      mirrorPrefix: activeDownloadSource.mirrorPrefix ?? null,
      sourceLabel: activeDownloadSource.label,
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
      setStatusMessage(
        `已下载并校验 ${result.appId} ${result.version}（SHA-256 校验通过，已保存为 ${result.fileName}）。`,
      );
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
        setStatusMessage(
          `已下载并校验跨平台安装包 ${result.fileName}，可点击「打开所在目录」拷贝至目标设备安装。`,
        );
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
                ? `${result.appId} v${result.version} 安装程序已完成并重扫；官方更新会恢复默认英文界面，请点击「一键汉化」重新应用中文。`
                : `${result.appId} v${result.version} 安装程序已完成，已自动重新扫描本机客户端。`,
            );
          } else {
            const codeDetail = launch.exitCode !== null ? `（退出码 ${launch.exitCode}）` : "";
            setStatusMessage(
              `安装程序 ${result.fileName} 已退出${codeDetail}，已重新扫描本机安装状态。`,
            );
          }
          await refreshAll(true);
        } else {
          setStatusMessage(
            `已下载校验并启动系统安装程序 ${result.fileName}；完成安装向导后请点击右上角「重新扫描本机」即可识别并汉化。`,
          );
          await refreshAuditLogs(() => true);
        }
        return;
      }

      setStatusMessage(
        `已下载并校验 ${result.appId} v${result.version}（${result.fileName}），请点击「打开所在目录」查看安装包。`,
      );
      await refreshAuditLogs(() => true);
    } catch (err) {
      setStatusMessage(formatFailureBanner("下载并执行更新失败", err));
    } finally {
      setBusyAction(false);
    }
  }

  async function handleUpdateClient(client: ClientKeyId) {
    if (!fetchedCatalog) return;
    const entry = clientUpdates.byClient[client].remoteEntry;
    if (!entry) return;
    const chosenSourceUrl = selectPreferredSourceUrl(entry, activeDownloadSource?.mirrorPrefix);
    if (!chosenSourceUrl) return;
    await handleInstallOrUpdateCatalogArtifact({
      catalog: fetchedCatalog.rawCatalog,
      manifestSha256: fetchedCatalog.manifestSha256,
      entry,
      selectedSourceUrl: chosenSourceUrl,
      mirrorPrefix: activeDownloadSource?.mirrorPrefix ?? null,
    });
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
          setStatusMessage(
            `安装程序 ${result.fileName} 已完成退出，已自动重新扫描本机客户端。`,
          );
        } else {
          const codeDetail = result.exitCode !== null ? `（退出码 ${result.exitCode}）` : "";
          setStatusMessage(
            `安装程序 ${result.fileName} 已结束${codeDetail}，已重新扫描本机安装状态。`,
          );
        }
        await refreshAll(true);
      } else {
        setStatusMessage(
          `已启动系统安装程序 ${result.fileName}；完成安装向导后请点击右上角「重新扫描本机」即可识别并汉化。`,
        );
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
        `卸载完成：已清理 ${report.removedPaths.length} 项受管路径，保留 ${report.preservedUserData.length} 项用户个人数据目录。`,
      );
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("执行安全卸载失败", err));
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
      const modeName = report.mode === "uninstall-and-clean" ? "卸载与深度清痕" : "深度清痕/瘦身";
      const failNote =
        report.failedItems.length > 0 ? `，${report.failedItems.length} 项未完成请查看明细` : "";
      setStatusMessage(
        `${modeName}已完成：清理 ${report.removedItems.length} 项、唤起卸载 ${report.launchedUninstallers.length} 项，保全 ${report.preservedL4Count} 项 L4 个人数据${failNote}。`,
      );
      await refreshAll(true);
    } catch (err) {
      setStatusMessage(formatFailureBanner("执行深度清理失败", err));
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
