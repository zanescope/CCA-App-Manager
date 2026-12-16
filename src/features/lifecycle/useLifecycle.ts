import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useFlavor } from "../../app/FlavorContext";
import type { StatusNoticeOptions } from "../../app/useWorkbench";
import { useOptionalBusyStore } from "../../shared/BusyButton";
import {
  AllAppsScanReport,
  CachedCatalogArtifact,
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
  closeAppProcesses,
  downloadAndStageCatalogArtifact,
  executeDeepClean,
  executeUninstallPlan,
  fetchCatalogManifest,
  getConfigHealth,
  importLocalCodexArchive,
  launchVerifiedInstaller,
  listCachedCatalogArtifacts,
  listManagedInstallations,
  prepareClaudePortableCopy,
  prepareCodexPortableCopy,
  previewDeepClean,
  previewUninstallPlan,
  revealDownloadedArtifact,
  scanAllApps,
  upgradeCodexMsixStore,
} from "../../shared/ipc";
import {
  extractRunningProcessNames,
  formatFailureBanner,
  isBackgroundOnlyProcessError,
  resolveFailure,
  serializeErrorForBanner,
} from "../../shared/errorCopy";
import { CLIENT_DISPLAY_NAMES, type ClientKey } from "../localization/clientMetadata";
import type { RunningProcessPrompt } from "../localization/RunningProcessDialog";
import {
  buildDefaultDownloadSources,
  detectCurrentPlatform,
  loadCachedCatalogManifest,
  catalogSourceKey,
  loadCustomDownloadSources,
  loadSelectedDownloadSourceId,
  saveCachedCatalogManifest,
  saveCustomDownloadSources,
  saveSelectedDownloadSourceId,
  type DownloadSourceProfile,
} from "./catalogSources";
import {
  clientKeyForAppId,
  compareVersions,
  normalizePathForCompare,
  evaluateAllClientUpdates,
  evaluateClientUpdate,
  findCachedCatalogArtifact,
  hasNoClientUpdate,
  isCodexStoreCatalogEntry,
  isCurrentHostPlatform,
  isDirectlyLaunchableInstaller,
  matchesCatalogDownload,
  NO_UPDATE_LABEL,
  selectClientCatalogEntry,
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

type BusyScope = ClientKeyId | "global";

interface InternalLifecycleProcessPrompt extends RunningProcessPrompt {
  busyKey?: string;
  busyScope?: BusyScope;
  failurePrefix: string;
  retry: () => Promise<void>;
}

interface LifecycleDependencies {
  onStatus: (message: string, options?: StatusNoticeOptions) => void;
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
  const busyStore = useOptionalBusyStore();
  const [scan, setScan] = useState<AllAppsScanReport | null>(null);
  const [managedInstalls, setManagedInstalls] = useState<ManagedInstallRecord[]>([]);
  const [configHealth, setConfigHealth] = useState<ConfigHealthReport | null>(null);
  const [scanning, setScanning] = useState(false);
  const busyCountsRef = useRef<Record<BusyScope, number>>({
    claude: 0,
    codex: 0,
    antigravity: 0,
    global: 0,
  });
  const [busyCounts, setBusyCounts] = useState<Record<BusyScope, number>>({
    claude: 0,
    codex: 0,
    antigravity: 0,
    global: 0,
  });
  const beginBusy = useCallback((scope: BusyScope) => {
    const next = { ...busyCountsRef.current, [scope]: busyCountsRef.current[scope] + 1 };
    busyCountsRef.current = next;
    setBusyCounts(next);
  }, []);
  const endBusy = useCallback((scope: BusyScope) => {
    const next = {
      ...busyCountsRef.current,
      [scope]: Math.max(0, busyCountsRef.current[scope] - 1),
    };
    busyCountsRef.current = next;
    setBusyCounts(next);
  }, []);
  const globalBusy = busyCounts.global > 0;
  const busyByClient = useMemo<Record<ClientKeyId, boolean>>(
    () => ({
      claude: globalBusy || busyCounts.claude > 0,
      codex: globalBusy || busyCounts.codex > 0,
      antigravity: globalBusy || busyCounts.antigravity > 0,
    }),
    [busyCounts.antigravity, busyCounts.claude, busyCounts.codex, globalBusy],
  );
  const busyAction =
    globalBusy || busyCounts.claude > 0 || busyCounts.codex > 0 || busyCounts.antigravity > 0;
  const isClientBusy = useCallback(
    (client: ClientKeyId | null | undefined): boolean =>
      client ? busyByClient[client] : busyAction,
    [busyAction, busyByClient],
  );
  const [processPromptQueue, setProcessPromptQueue] = useState<InternalLifecycleProcessPrompt[]>([]);
  const processPromptQueueRef = useRef<InternalLifecycleProcessPrompt[]>([]);
  const runningProcessPrompt = processPromptQueue[0] ?? null;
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
  const cacheGeneration = useRef(0);
  const [cachedArtifacts, setCachedArtifacts] = useState<CachedCatalogArtifact[]>([]);
  const [downloadedArtifacts, setDownloadedArtifacts] = useState<Record<string, CatalogDownloadResult>>({});
  const [confirmedUpToDateShas, setConfirmedUpToDateShas] = useState<Partial<Record<ClientKeyId, string>>>({});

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

  const initialCachedManifest = useMemo(() => loadCachedCatalogManifest(activeDownloadSource?.id, activeDownloadSource), []);
  const fetchedCatalogRef = useRef(initialCachedManifest?.manifest ?? null);
  const [fetchedCatalog, setFetchedCatalog] = useState<FetchedCatalogManifest | null>(
    () => fetchedCatalogRef.current,
  );
  const fetchedCatalogSourceId = useRef<string | null>(initialCachedManifest?.sourceId ?? null);
  const sourceGeneration = useRef(0);
  const fetchSeq = useRef(0);
  const activeSourceKey = activeDownloadSource && catalogSourceKey(activeDownloadSource);
  const catalogKey = useRef(initialCachedManifest ? activeSourceKey : null);
  const hostPlatform = detectCurrentPlatform(scan);
  const clientUpdates = useMemo(
    () =>
      evaluateAllClientUpdates(scan, fetchedCatalog, hostPlatform, {
        managedInstalls,
        confirmedUpToDateShas,
        cachedArtifacts,
      }),
    [scan, fetchedCatalog, hostPlatform, managedInstalls, confirmedUpToDateShas, cachedArtifacts],
  );

  const isCatalogArtifactCached = useCallback(
    (entry: CatalogArtifactSummary | null | undefined): boolean => {
      if (!entry) return false;
      const itemKey = `${entry.id}:${entry.version}:${entry.platform}`;
      return matchesCatalogDownload(entry, downloadedArtifacts[itemKey]) ||
        Boolean(findCachedCatalogArtifact(entry, cachedArtifacts));
    },
    [cachedArtifacts, downloadedArtifacts],
  );

  const cachedUpdatesByClient = useMemo<Record<ClientKeyId, boolean>>(
    () => ({
      claude: isCatalogArtifactCached(clientUpdates.byClient.claude.remoteEntry),
      codex: isCatalogArtifactCached(clientUpdates.byClient.codex.remoteEntry),
      antigravity: isCatalogArtifactCached(clientUpdates.byClient.antigravity.remoteEntry),
    }),
    [clientUpdates, isCatalogArtifactCached],
  );

  async function refreshCachedArtifacts(report = scan): Promise<CachedCatalogArtifact[]> {
    const generation = ++cacheGeneration.current;
    const entry = selectClientCatalogEntry("codex", fetchedCatalogRef.current, detectCurrentPlatform(report));
    const storeCandidateSha = entry && isCodexStoreCatalogEntry(entry) ? entry.sha256 : undefined;
    try {
      const items = (await listCachedCatalogArtifacts?.(storeCandidateSha)) ?? [];
      if (cacheGeneration.current === generation) setCachedArtifacts(items);
      return items;
    } catch {
      // Read-only cache hint failure should never disrupt scanning or updates.
      return [];
    }
  }

  function invalidateCatalog() {
    sourceGeneration.current++;
    fetchSeq.current++;
    cacheGeneration.current++;
    fetchedCatalogRef.current = null;
    fetchedCatalogSourceId.current = null;
    catalogKey.current = null;
    setFetchedCatalog(null);
    setDownloadedArtifacts({});
    setConfirmedUpToDateShas({});
    setAcceptUnverifiedUpgrade(false);
  }

  useEffect(() => {
    if (catalogKey.current && catalogKey.current !== activeSourceKey) invalidateCatalog();
    return () => { sourceGeneration.current++; };
  }, [activeSourceKey]);

  function selectDownloadSource(id: string) {
    if (activeDownloadSource?.id !== id) invalidateCatalog();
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
    await refreshAndRead(manual);
  }

  async function refreshAndRead(manual = false) {
    const generation = ++scanGeneration.current;
    const statusAtStart = getStatusGeneration();
    let refreshedScan = scan;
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
            if (scanGeneration.current === generation) {
              refreshedScan = report;
              setScan(report);
            }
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
      if (scanGeneration.current === generation) await refreshCachedArtifacts(refreshedScan);
    } finally {
      if (scanGeneration.current === generation) setScanning(false);
    }
    return scanGeneration.current === generation ? refreshedScan : null;
  }

  useEffect(() => {
    void refreshAll();
    return () => {
      scanGeneration.current += 1;
      cacheGeneration.current += 1;
    };
  }, []);

  function commitProcessPromptQueue(next: InternalLifecycleProcessPrompt[]) {
    processPromptQueueRef.current = next;
    setProcessPromptQueue(next);
  }

  function maybePromptProcessClose(
    err: unknown,
    params: {
      client: ClientKey;
      installRoot: string | null;
      actionLabel: string;
      failurePrefix: string;
      busyKey?: string;
      busyScope?: BusyScope;
      retry: () => Promise<void>;
    },
  ): boolean {
    if (resolveFailure(err).code !== "process_running") {
      return false;
    }
    const nextPrompt: InternalLifecycleProcessPrompt = {
      client: params.client,
      clientName: CLIENT_DISPLAY_NAMES[params.client],
      installRoot: params.installRoot,
      processes: extractRunningProcessNames(err),
      backgroundOnly: isBackgroundOnlyProcessError(err),
      mode: "continue",
      actionLabel: params.actionLabel,
      closing: false,
      busyKey: params.busyKey,
      busyScope: params.busyScope ?? params.client,
      failurePrefix: params.failurePrefix,
      retry: params.retry,
    };
    const existing = processPromptQueueRef.current;
    const existingIdx = existing.findIndex(
      (item) => item.client === params.client && !item.closing,
    );
    const nextQueue =
      existingIdx >= 0
        ? existing.map((item, idx) => (idx === existingIdx ? nextPrompt : item))
        : [...existing, nextPrompt];
    commitProcessPromptQueue(nextQueue);
    return true;
  }

  const dismissRunningProcessPrompt = useCallback(() => {
    const [current, ...rest] = processPromptQueueRef.current;
    if (!current || current.closing) return;
    commitProcessPromptQueue(rest);
  }, []);

  const confirmCloseAndContinue = useCallback(async () => {
    const current = processPromptQueueRef.current[0];
    if (!current || current.closing) return;
    // Dismiss the confirmation modal immediately so the user can keep operating
    // other clients and tabs while process shutdown and retry run in the background.
    commitProcessPromptQueue(
      processPromptQueueRef.current.filter((item) => item !== current),
    );
    const retryScope = current.busyScope ?? current.client;
    const runCloseAndRetry = async () => {
      beginBusy(retryScope);
      try {
        try {
          await closeAppProcesses(current.client, current.installRoot);
          void refreshAuditLogs(() => true);
        } catch (closeErr) {
          setStatusMessage(formatFailureBanner(`关闭 ${current.clientName} 失败`, closeErr), {
            scope: current.client,
          });
          return;
        }
        try {
          await current.retry();
        } catch (retryErr) {
          setStatusMessage(formatFailureBanner(current.failurePrefix, retryErr), {
            scope: current.client,
          });
        }
      } finally {
        endBusy(retryScope);
      }
    };
    if (busyStore && current.busyKey) {
      await busyStore.run(current.busyKey, runCloseAndRetry);
    } else {
      await runCloseAndRetry();
    }
  }, [beginBusy, busyStore, endBusy, refreshAuditLogs, setStatusMessage]);

  async function handleCodexPortableClone(sourceRoot: string | null) {
    if (!sourceRoot) return;
    const execute = async () => {
      const report = await prepareCodexPortableCopy(sourceRoot);
      setStatusMessage(`已准备 Codex 本地运行目录（v${report.appVersion}）。`, {
        scope: "codex",
      });
      await refreshAll();
    };
    beginBusy("codex");
    try {
      await execute();
    } catch (err) {
      if (
        maybePromptProcessClose(err, {
          client: "codex",
          installRoot: null,
          actionLabel: "安装",
          failurePrefix: "准备 Codex 运行目录失败",
          busyKey: "codex:CodexPortableClone",
          retry: execute,
        })
      ) {
        return;
      }
      setStatusMessage(formatFailureBanner("准备 Codex 运行目录失败", err), { scope: "codex" });
    } finally {
      endBusy("codex");
    }
  }

  async function handleClaudePortableClone(sourceRoot: string | null) {
    if (!sourceRoot) return;
    const execute = async () => {
      const report = await prepareClaudePortableCopy(sourceRoot);
      setStatusMessage(`已准备 Claude 本地运行目录（v${report.appVersion}）。`, {
        scope: "claude",
      });
      await refreshAll();
    };
    beginBusy("claude");
    try {
      await execute();
    } catch (err) {
      if (
        maybePromptProcessClose(err, {
          client: "claude",
          installRoot: null,
          actionLabel: "安装",
          failurePrefix: "准备 Claude 运行目录失败",
          busyKey: "claude:ClaudePortableClone",
          retry: execute,
        })
      ) {
        return;
      }
      setStatusMessage(formatFailureBanner("准备 Claude 运行目录失败", err), { scope: "claude" });
    } finally {
      endBusy("claude");
    }
  }

  // Both the primary button and the downloaded row must target the same active
  // portable copy. The manual import form's destination belongs to that form only.
  function catalogPortableDestination(): string | undefined | null {
    const active = scan?.codex.installKind === "portable" ? scan.codex.installRoot : null;
    const portable = managedInstalls.filter(
      (rec) => clientKeyForAppId(rec.appId) === "codex" && rec.installMethod === "portable-zip",
    );
    if (active) {
      return portable.find((rec) =>
        normalizePathForCompare(rec.installRoot) === normalizePathForCompare(active),
      )?.installRoot ?? active;
    }
    if (portable.length > 1) {
      setStatusMessage("检测到多个便携副本，请从本地导入选择目标目录。", { level: "warning" });
      return null;
    }
    return portable[0]?.installRoot;
  }

  async function handleImportCodexArchive(override?: { archivePath: string; expectedSha256?: string }) {
    const sourceGen = sourceGeneration.current;
    const destination = override ? catalogPortableDestination() : destRoot.trim() || undefined;
    if (destination === null) return;
    const effectivePath = (override?.archivePath ?? archivePath).trim();
    const effectiveSha = (override ? override.expectedSha256 ?? "" : expectedSha256).trim();
    const allowThisArchive = !override && acceptUnverifiedUpgrade && /^[a-f0-9]{64}$/i.test(effectiveSha);
    setAcceptUnverifiedUpgrade(false);
    if (!effectivePath) {
      setStatusMessage("请先填写本地 Codex 安装包（.zip 或 .msix）路径。", { scope: "codex" });
      return;
    }
    const execute = async () => {
      if (override && sourceGen !== sourceGeneration.current) return;
      const res = await importLocalCodexArchive({
        archivePath: effectivePath,
        destRoot: destination,
        expectedSha256: effectiveSha || undefined,
        autoRelocalize,
        acceptUnverifiedUpgrade: allowThisArchive,
      });
      setLastInstallResult(res);
      commitUninstallState(createInitialUninstallState());
      await refreshAll(true);
      const isWarning =
        res.relocalizeStatus === "skipped-incompatible-client" ||
        res.relocalizeStatus === "awaiting-baseline-confirmation";
      setStatusMessage(res.relocalizeDetail, {
        persist: true,
        level: isWarning ? "warning" : "info",
        scope: "codex",
      });
    };
    beginBusy("codex");
    try {
      await execute();
    } catch (err) {
      if (
        maybePromptProcessClose(err, {
          client: "codex",
          installRoot: destination ?? null,
          actionLabel: scan?.codex.detected ? "更新" : "安装",
          failurePrefix: "导入并安装 Codex 失败",
          busyKey: "ImportCodexArchive",
          retry: execute,
        })
      ) {
        return;
      }
      setStatusMessage(formatFailureBanner("导入并安装 Codex 失败", err), { scope: "codex" });
    } finally {
      endBusy("codex");
    }
  }

  async function fetchCatalogManifestInternal(
    manifestUrl: string,
    options?: {
      expectedManifestSha256?: string | null;
      mirrorPrefix?: string | null;
      sourceLabel?: string;
      sourceId?: string;
      silentStatus?: boolean;
      statusScope?: ClientKeyId;
    },
  ): Promise<{ manifest: FetchedCatalogManifest | null; terminalFailure: boolean }> {
    const sourceGen = sourceGeneration.current;
    const seq = ++fetchSeq.current;
    try {
      const manifest = await fetchCatalogManifest(manifestUrl, {
        expectedManifestSha256: options?.expectedManifestSha256 ?? null,
        mirrorPrefix: options?.mirrorPrefix ?? null,
      });
      if (sourceGen !== sourceGeneration.current) {
        return { manifest: null, terminalFailure: true };
      }
      if (seq !== fetchSeq.current) {
        return { manifest: fetchedCatalogRef.current ?? manifest, terminalFailure: false };
      }
      catalogKey.current = activeSourceKey;
      fetchedCatalogRef.current = manifest;
      setFetchedCatalog(manifest);
      const resolvedSourceId = options?.sourceId ?? activeDownloadSource?.id ?? null;
      fetchedCatalogSourceId.current = resolvedSourceId;
      if (resolvedSourceId) {
        saveCachedCatalogManifest(resolvedSourceId, manifest, activeDownloadSource);
      }
      const catalogCache = await refreshCachedArtifacts();
      if (sourceGen !== sourceGeneration.current) {
        return { manifest: null, terminalFailure: true };
      }
      if (seq !== fetchSeq.current) {
        return { manifest: fetchedCatalogRef.current ?? manifest, terminalFailure: false };
      }
      if (!options?.silentStatus) {
        const summary = evaluateAllClientUpdates(scan, manifest, hostPlatform, {
          managedInstalls,
          confirmedUpToDateShas,
          cachedArtifacts: catalogCache,
        });
        const srcTag = options?.sourceLabel ? `（${options.sourceLabel}）` : "";
        const clientsWithoutUpdates = Object.values(summary.byClient).filter(
          (item) => hasNoClientUpdate(item.status),
        );
        if (summary.availableCount > 0) {
          const names = summary.availableUpdates
            .map((item) => item.latestVersion
              ? `${item.displayName}${item.localVersion ? ` v${item.localVersion} →` : ""} v${item.latestVersion}`
              : `${item.displayName}（MSIX 版本待校验）`)
            .join("、");
          setStatusMessage(`检查完成${srcTag}。发现 ${summary.availableCount} 个更新候选（${names}）。`);
        } else if (clientsWithoutUpdates.length > 0) {
          const names = clientsWithoutUpdates.map((item) => item.displayName).join("、");
          setStatusMessage(`检查完成${srcTag}。${names} ${NO_UPDATE_LABEL}。`);
        } else {
          setStatusMessage(`已获取安装包列表${srcTag}（共 ${manifest.apps.length} 项）。`);
        }
      }
      await refreshAuditLogs(() => true);
      if (sourceGen !== sourceGeneration.current) {
        return { manifest: null, terminalFailure: true };
      }
      return { manifest: fetchedCatalogRef.current ?? manifest, terminalFailure: false };
    } catch (err) {
      if (sourceGen !== sourceGeneration.current) {
        return { manifest: null, terminalFailure: true };
      }
      const { code } = resolveFailure(err);
      setStatusMessage(
        formatFailureBanner("获取安装包列表失败", err),
        options?.statusScope ? { scope: options.statusScope } : undefined,
      );
      // A cancellation or failed integrity check is terminal, even when a cache exists.
      const terminalFailure = code !== "network" && code !== "timeout";
      return { manifest: null, terminalFailure };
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
    const { manifest } = await fetchCatalogManifestInternal(manifestUrl, options);
    return manifest;
  }

  async function handleCheckClientUpdates() {
    if (!activeDownloadSource) return;
    setConfirmedUpToDateShas({});
    await handleFetchCatalogManifest(activeDownloadSource.manifestUrl, {
      expectedManifestSha256: activeDownloadSource.expectedManifestSha256 ?? null,
      mirrorPrefix: activeDownloadSource.mirrorPrefix ?? null,
      sourceLabel: activeDownloadSource.label,
      sourceId: activeDownloadSource.id,
    });
  }

  function isCurrentCatalog(
    params: { catalog: string; manifestSha256: string },
    entry?: Pick<CatalogArtifactSummary, "id" | "version" | "platform" | "sha256">,
  ) {
    const active = fetchedCatalogRef.current;
    if (catalogKey.current !== activeSourceKey || !active) return false;
    if (active.rawCatalog === params.catalog && active.manifestSha256 === params.manifestSha256) {
      return true;
    }
    if (!entry) return false;
    return active.apps.some(
      (candidate) =>
        candidate.id === entry.id &&
        candidate.version === entry.version &&
        candidate.platform === entry.platform &&
        candidate.sha256.toLowerCase() === entry.sha256.toLowerCase(),
    );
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
    if (!isCurrentCatalog(params)) return;
    const sourceGen = sourceGeneration.current;
    const client = clientKeyForAppId(params.appId);
    const scope: BusyScope = client ?? "global";
    const noticeOpts = client ? { scope: client } : undefined;
    beginBusy(scope);
    try {
      const result = await downloadAndStageCatalogArtifact({
        ...params,
        exportToDownloads: true,
      });
      if (sourceGen !== sourceGeneration.current) return;
      const key = `${result.appId}:${result.version}:${result.platform}`;
      setDownloadedArtifacts((prev) => ({ ...prev, [key]: result }));
      void refreshCachedArtifacts();
      setStatusMessage(`已下载 ${result.fileName}。`, noticeOpts);
      await refreshAuditLogs(() => true);
    } catch (err) {
      setStatusMessage(formatFailureBanner("下载安装包失败", err), noticeOpts);
    } finally {
      endBusy(scope);
    }
  }

  async function handleInstallOrUpdateCatalogArtifact(params: {
    catalog: string;
    manifestSha256: string;
    entry: CatalogArtifactSummary;
    installMode?: "portable" | "system";
    selectedSourceUrl?: string | null;
    mirrorPrefix?: string | null;
  }) {
    if (!isCurrentCatalog(params, params.entry)) return;
    const sourceGen = sourceGeneration.current;
    const client = clientKeyForAppId(params.entry.id);
    const scope: BusyScope = client ?? "global";
    const scopeOpt = client ? { scope: client } : {};
    setAcceptUnverifiedUpgrade(false);
    beginBusy(scope);
    try {
      const isCodexStoreUpgrade = params.installMode !== "portable" &&
        (scan?.os ?? "").toLowerCase() === "windows" &&
        isCurrentHostPlatform(scan, params.entry.platform) &&
        isCodexStoreCatalogEntry(params.entry);

      let result: CatalogDownloadResult | null = null;
      try {
        result = await downloadAndStageCatalogArtifact({
          catalog: params.catalog,
          manifestSha256: params.manifestSha256,
          appId: params.entry.id,
          version: params.entry.version,
          platform: params.entry.platform,
          selectedSourceUrl: params.selectedSourceUrl ?? null,
          mirrorPrefix: params.mirrorPrefix ?? null,
          exportToDownloads: true,
        });
        if (sourceGen !== sourceGeneration.current) return;
        const key = `${result.appId}:${result.version}:${result.platform}`;
        setDownloadedArtifacts((prev) => ({ ...prev, [key]: result! }));
        void refreshCachedArtifacts();
      } catch (downloadErr) {
        // Hybrid fallback: for Windows Codex Store entries, if the mirror download fails
        // (and wasn't cancelled by the user), continue seamlessly into winget / Microsoft Store.
        if (sourceGen !== sourceGeneration.current) return;
        if (isCodexStoreUpgrade && ["timeout", "network"].includes(resolveFailure(downloadErr).code)) {
          result = null;
        } else {
          throw downloadErr;
        }
      }

      if (isCodexStoreUpgrade) {
        const runStoreUpgrade = async () => {
          if (sourceGen !== sourceGeneration.current || !isCurrentCatalog(params, params.entry)) return;
          const res = await upgradeCodexMsixStore({
            archivePath: result?.verifiedPath ?? null,
            expectedSha256: result?.sha256 ?? null,
            catalogVersion: params.entry.version,
            storeProductId: params.entry.systemProductId ?? "9PLM9XGG6VKS",
            syncPortableIfPresent: true,
            autoRelocalize,
            acceptUnverifiedUpgrade: false,
            openStoreOnFallback: true,
          });
          const alreadyUpToDate = res.method === "already-up-to-date";
          if (alreadyUpToDate) {
            setConfirmedUpToDateShas((prev) => ({
              ...prev,
              codex: params.entry.sha256.toLowerCase(),
            }));
          }
          commitUninstallState(createInitialUninstallState());
          await refreshAll(true);
          const isWarning =
            res.method === "opened-msstore" ||
            res.method === "portable-fallback" ||
            Boolean(res.mirrorSkippedReason) ||
            res.relocalizeStatus === "skipped-incompatible-client";
          setStatusMessage(res.summary || NO_UPDATE_LABEL, {
            persist: true,
            level: isWarning ? "warning" : "info",
            scope: "codex",
          });
        };
        try {
          await runStoreUpgrade();
        } catch (err) {
          if (
            maybePromptProcessClose(err, {
              client: "codex",
              installRoot: null,
              actionLabel: scan?.codex.detected ? "更新" : "安装",
              failurePrefix: "更新 Codex 失败",
              busyKey: "step1:Install:codex",
              retry: runStoreUpgrade,
            })
          ) {
            return;
          }
          throw err;
        }
        return;
      }

      if (!result) return;

      if (!isCurrentHostPlatform(scan, result.platform)) {
        await refreshAuditLogs(() => true);
        setStatusMessage(`已下载跨平台安装包 ${result.fileName}，可打开所在目录复制到目标设备。`, {
          persist: true,
          ...scopeOpt,
        });
        return;
      }

      const lowerName = result.fileName.toLowerCase();
      const isCodexPortable =
        client === "codex" && scan?.os?.toLowerCase() === "windows" &&
        (params.entry.installerKind === "portable-zip" ||
          lowerName.endsWith(".msix") ||
          lowerName.endsWith(".zip"));

      if (isCodexPortable) {
        const destination = catalogPortableDestination();
        if (destination === null) return;
        const applyCodexArchive = async () => {
          if (sourceGen !== sourceGeneration.current || !isCurrentCatalog(params, params.entry)) return;
          const res = await importLocalCodexArchive({
            archivePath: result!.verifiedPath,
            destRoot: destination,
            expectedSha256: result!.sha256,
            autoRelocalize,
            acceptUnverifiedUpgrade: false,
          });
          setLastInstallResult(res);
          commitUninstallState(createInitialUninstallState());
          await refreshAll(true);
          const isWarning =
            res.relocalizeStatus === "skipped-incompatible-client" ||
            res.relocalizeStatus === "awaiting-baseline-confirmation";
          setStatusMessage(res.relocalizeDetail, {
            persist: true,
            level: isWarning ? "warning" : "info",
            scope: "codex",
          });
        };
        try {
          await applyCodexArchive();
        } catch (err) {
          if (
            maybePromptProcessClose(err, {
              client: "codex",
              installRoot: destination ?? null,
              actionLabel: scan?.codex.detected ? "更新" : "安装",
              failurePrefix: "下载并安装失败",
              busyKey: "step1:Install:codex",
              retry: applyCodexArchive,
            })
          ) {
            return;
          }
          throw err;
        }
        return;
      }

      if (scan?.os?.toLowerCase() !== "windows" && !fetchedCatalogRef.current?.pinned) {
        setStatusMessage("安装包已下载。此平台尚未核实发布者，请先核对来源再手动安装。", {
          persist: true,
          level: "warning",
          ...scopeOpt,
        });
        return;
      }
      if (result.exportedPath && isDirectlyLaunchableInstaller(result.fileName, scan?.os)) {
        const hadBackupBefore =
          client === "claude"
            ? Boolean(scan?.claude.hasBackup)
            : client === "antigravity"
              ? Boolean(scan?.antigravity.hasBackup)
              : false;
        const runInstaller = async () => {
          if (sourceGen !== sourceGeneration.current || !isCurrentCatalog(params, params.entry)) return;
          const launch = await launchVerifiedInstaller(result!.appId, result!.fileName, result!.sha256);
          if (launch.waited) {
            const observed = await refreshAndRead(true);
            const actual = client && observed?.[client];
            if (launch.exitCode === 0 && actual?.detected && compareVersions(actual.appVersion, result!.version) === 0) {
              const syncNote = launch.portableSyncNote ? ` ${launch.portableSyncNote}` : "";
              const autoRelocalized = Boolean(launch.portableSyncNote?.includes("重新应用汉化增强"));
              const syncWarn = Boolean(launch.portableSyncNote?.includes("未完成"));
              setStatusMessage(
                autoRelocalized
                  ? `${result!.appId} v${result!.version} 已更新。${syncNote}`
                  : hadBackupBefore
                    ? `${result!.appId} v${result!.version} 已更新；官方更新会恢复英文界面，可点击「一键汉化」重新汉化。${syncNote}`
                    : `${result!.appId} v${result!.version} 安装完成。${syncNote}`,
                { persist: true, level: syncWarn ? "warning" : "info", ...scopeOpt },
              );
            } else {
              const codeDetail = launch.exitCode !== null ? `（退出码 ${launch.exitCode}）` : "";
              const syncNote = launch.portableSyncNote ? ` ${launch.portableSyncNote}` : "";
              setStatusMessage(`安装程序已退出${codeDetail}，尚未确认目标版本 v${result!.version}，请稍后重新扫描。${syncNote}`, {
                persist: true,
                level: "warning",
                ...scopeOpt,
              });
            }
          } else {
            await refreshAuditLogs(() => true);
            setStatusMessage(`已打开安装程序 ${result!.fileName}，安装完成后点击右上角「重新扫描」即可。`, {
              persist: true,
              ...scopeOpt,
            });
          }
        };
        try {
          await runInstaller();
        } catch (err) {
          if (
            client &&
            maybePromptProcessClose(err, {
              client,
              installRoot: scan?.[client]?.installRoot ?? null,
              actionLabel:
                (client === "claude" ? scan?.claude.detected : scan?.antigravity.detected)
                  ? "更新"
                  : "安装",
              failurePrefix: "下载并安装失败",
              busyKey: `step1:Install:${client}`,
              retry: runInstaller,
            })
          ) {
            return;
          }
          throw err;
        }
        return;
      }

      await refreshAuditLogs(() => true);
      setStatusMessage(`已下载 ${result.fileName}，可到系统下载目录运行安装。`, {
        persist: true,
        ...scopeOpt,
      });
    } catch (err) {
      setStatusMessage(formatFailureBanner("下载并安装失败", err), client ? { scope: client } : undefined);
    } finally {
      endBusy(scope);
    }
  }

  /**
   * One-click serial flow for Step 1:
   * fetch_catalog_manifest -> match host platform entry -> download_and_stage_catalog_artifact
   * -> Windows Codex hybrid Store upgrade (mirror MSIX -> winget -> Store) / portable archive /
   *    Claude & Antigravity launch_verified_installer -> rescan -> persistent notice.
   */
  async function handleOneClickInstallClient(client: ClientKeyId) {
    const source = activeDownloadSource;
    if (!source) return;
    const sourceGen = sourceGeneration.current;
    const saved = fetchedCatalogRef.current;
    const matchesSourcePin = !source.expectedManifestSha256 ||
      saved?.manifestSha256.toLowerCase() === source.expectedManifestSha256.toLowerCase();
    const cachedManifest = fetchedCatalogSourceId.current === source.id && matchesSourcePin
      ? saved
      : null;
    beginBusy(client);
    try {
      const { manifest: freshManifest, terminalFailure } = await fetchCatalogManifestInternal(
        source.manifestUrl,
        {
          expectedManifestSha256: source.expectedManifestSha256 ?? null,
          mirrorPrefix: source.mirrorPrefix ?? null,
          sourceLabel: source.label,
          sourceId: source.id,
          silentStatus: true,
          statusScope: client,
        },
      );
      if (terminalFailure || sourceGen !== sourceGeneration.current) return;
      const manifest = freshManifest ?? cachedManifest;
      if (!freshManifest && cachedManifest) {
        setStatusMessage("未能刷新所选线路，将使用上次校验过的清单。", {
          level: "warning",
          scope: client,
        });
      }
      if (!manifest) {
        if (client === "codex" && (scan?.os ?? "").toLowerCase() === "windows") {
          const runFallbackStoreUpgrade = async () => {
            if (sourceGen !== sourceGeneration.current) return;
            const res = await upgradeCodexMsixStore({
              archivePath: null,
              storeProductId: "9PLM9XGG6VKS",
              syncPortableIfPresent: true,
              autoRelocalize,
              acceptUnverifiedUpgrade: false,
              openStoreOnFallback: true,
            });
            commitUninstallState(createInitialUninstallState());
            await refreshAll(true);
            const alreadyUpToDate = res.method === "already-up-to-date";
            setStatusMessage(res.summary || NO_UPDATE_LABEL, {
              persist: true,
              level: alreadyUpToDate ? "info" : "warning",
              scope: "codex",
            });
          };
          try {
            await runFallbackStoreUpgrade();
          } catch (err) {
            if (
              maybePromptProcessClose(err, {
                client: "codex",
                installRoot: null,
                actionLabel: scan?.codex.detected ? "更新" : "安装",
                failurePrefix: "更新 Codex 失败",
                busyKey: "step1:Install:codex",
                retry: runFallbackStoreUpgrade,
              })
            ) {
              return;
            }
            setStatusMessage(formatFailureBanner("更新 Codex 失败", err), { scope: "codex" });
          }
        }
        return;
      }

      const info = evaluateClientUpdate(client, scan, manifest, hostPlatform, {
        managedInstalls,
        confirmedUpToDateShas,
        cachedArtifacts,
      });
      const entry = info.remoteEntry;
      if (!entry) {
        setStatusMessage(`当前线路暂无适配当前系统的 ${info.displayName} 安装包，可切换线路重试。`, {
          scope: client,
        });
        return;
      }
      if (hasNoClientUpdate(info.status)) {
        setStatusMessage(
          isCodexStoreCatalogEntry(entry)
            ? `当前微软商店原版 Codex 已是最新或更高版本（${info.localVersion ? `v${info.localVersion}` : NO_UPDATE_LABEL}${info.inAppVersion ? `，应用内 ${info.inAppVersion}` : ""}），无需关闭应用或重复升级。`
            : NO_UPDATE_LABEL,
          { scope: client },
        );
        return;
      }
      const chosenSourceUrl = selectPreferredSourceUrl(entry, source.mirrorPrefix);
      if (!chosenSourceUrl) {
        setStatusMessage(`当前线路缺少可用的 ${info.displayName} 下载地址，请切换线路重试。`, {
          scope: client,
        });
        return;
      }
      await handleInstallOrUpdateCatalogArtifact({
        catalog: manifest.rawCatalog,
        manifestSha256: manifest.manifestSha256,
        entry,
        selectedSourceUrl: chosenSourceUrl,
        mirrorPrefix: source.mirrorPrefix ?? null,
      });
    } finally {
      endBusy(client);
    }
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
    const client = clientKeyForAppId(params.appId);
    const scope: BusyScope = client ?? "global";
    const noticeOpts = client ? { scope: client } : undefined;
    const sourceGen = sourceGeneration.current;
    const execute = async () => {
      if (sourceGen !== sourceGeneration.current) return;
      const result = await launchVerifiedInstaller(
        params.appId,
        params.fileName,
        params.expectedSha256,
      );
      if (result.waited) {
        const syncNote = result.portableSyncNote ? ` ${result.portableSyncNote}` : "";
        await refreshAll(true);
        if (result.exitCode === 0) {
          setStatusMessage(`安装程序 ${result.fileName} 已退出，请核对扫描到的版本。${syncNote}`, noticeOpts);
        } else {
          const codeDetail = result.exitCode !== null ? `（退出码 ${result.exitCode}）` : "";
          setStatusMessage(`安装程序 ${result.fileName} 已退出${codeDetail}，已重新扫描。${syncNote}`, noticeOpts);
        }
      } else {
        setStatusMessage(`已打开安装程序 ${result.fileName}，安装完成后点击「重新扫描」即可。`, noticeOpts);
        await refreshAuditLogs(() => true);
      }
    };
    beginBusy(scope);
    try {
      await execute();
    } catch (err) {
      if (
        client &&
        maybePromptProcessClose(err, {
          client,
          installRoot: null,
          actionLabel: "安装",
          failurePrefix: "运行安装程序失败",
          busyKey: `step1:Install:${client}`,
          retry: execute,
        })
      ) {
        return;
      }
      setStatusMessage(formatFailureBanner("运行安装程序失败", err), noticeOpts);
    } finally {
      endBusy(scope);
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
    if (!current.plan) return;
    const planSnapshot = current.plan;
    const selectionSnapshot = current.selection;
    const targetRecord = managedInstalls.find((rec) => rec.installId === planSnapshot.installId);
    const uninstallClient = targetRecord ? clientKeyForAppId(targetRecord.appId) : null;
    const uninstallScope: BusyScope = uninstallClient ?? "global";
    const noticeOpts = uninstallClient ? { scope: uninstallClient } : undefined;
    if (!canExecuteUninstall(current, isClientBusy(uninstallClient))) return;
    const execute = async () => {
      const report = await executeUninstallPlan(
        planSnapshot.installId,
        planSnapshot,
        selectionSnapshot,
      );
      setLastUninstallReport(report);
      commitUninstallState(createInitialUninstallState());
      setStatusMessage(
        `卸载完成：已清理 ${report.removedPaths.length} 项，保留 ${report.preservedUserData.length} 项个人数据。`,
        noticeOpts,
      );
      await refreshAll();
    };
    beginBusy(uninstallScope);
    try {
      await execute();
    } catch (err) {
      if (
        uninstallClient &&
        maybePromptProcessClose(err, {
          client: uninstallClient,
          installRoot: null,
          actionLabel: "卸载",
          failurePrefix: "执行卸载失败",
          busyKey: "ExecuteUninstall",
          busyScope: uninstallScope,
          retry: execute,
        })
      ) {
        return;
      }
      setStatusMessage(formatFailureBanner("执行卸载失败", err), noticeOpts);
    } finally {
      endBusy(uninstallScope);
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
    if (!current.plan) return;
    const planSnapshot = current.plan;
    const cleanScope: BusyScope = planSnapshot.app;
    if (!canExecuteDeepClean(current, isClientBusy(cleanScope))) return;
    const selectionSnapshot = current.selection;
    beginBusy(cleanScope);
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
        { scope: planSnapshot.app },
      );
      await refreshAll(true);
    } catch (err) {
      setStatusMessage(formatFailureBanner("执行清理失败", err), { scope: planSnapshot.app });
    } finally {
      endBusy(cleanScope);
    }
  }

  const selectedUninstallRecord = uninstallState.selectedInstallId
    ? managedInstalls.find((rec) => rec.installId === uninstallState.selectedInstallId)
    : undefined;
  const selectedUninstallClient = selectedUninstallRecord
    ? clientKeyForAppId(selectedUninstallRecord.appId)
    : null;

  return {
    scan,
    managedInstalls,
    configHealth,
    scanning,
    busyAction,
    globalBusy,
    busyByClient,
    isClientBusy,
    archivePath,
    setArchivePath: (value: string) => { setAcceptUnverifiedUpgrade(false); setArchivePath(value); },
    destRoot,
    setDestRoot: (value: string) => { setAcceptUnverifiedUpgrade(false); setDestRoot(value); },
    expectedSha256,
    setExpectedSha256: (value: string) => { setAcceptUnverifiedUpgrade(false); setExpectedSha256(value); },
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
    canConfirmUninstall: canExecuteUninstall(uninstallState, isClientBusy(selectedUninstallClient)),
    lastUninstallReport,
    deepCleanApp: deepCleanState.selectedApp,
    deepCleanSelection: deepCleanState.selection,
    deepCleanPlan: deepCleanState.plan,
    deepCleanPreviewError: deepCleanState.previewError,
    deepCleanPreviewLoading: deepCleanState.loading,
    canConfirmDeepClean: canExecuteDeepClean(
      deepCleanState,
      isClientBusy(deepCleanState.selectedApp),
    ),
    lastDeepCleanReport,
    fetchedCatalog,
    cachedArtifacts,
    cachedUpdatesByClient,
    isCatalogArtifactCached,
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
    runningProcessPrompt,
    confirmCloseAndContinue,
    dismissRunningProcessPrompt,
  };
}

export type LifecycleController = ReturnType<typeof useLifecycle>;
