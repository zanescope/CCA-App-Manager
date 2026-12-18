import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useFlavor } from "../../app/FlavorContext";
import type { StatusNoticeOptions } from "../../app/useWorkbench";
import { useOptionalBusyStore } from "../../shared/BusyButton";
import { useClientCompatibility } from "./useClientCompatibility";
import {
  AllAppsScanReport,
  CachedCatalogArtifact,
  CatalogArtifactSummary,
  CatalogDownloadResult,
  type ClaudeProtocolApplyResult,
  CodexArchiveInstallResult,
  ConfigHealthReport,
  DeepCleanExecutionReport,
  DeepCleanSelection,
  FetchedCatalogManifest,
  ManagedInstallRecord,
  TargetApp,
  UninstallExecutionReport,
  UninstallSelection,
  type VerifiedInstallerLaunchResult,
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
import { CLIENT_DISPLAY_NAMES, currentCompatibility, isClientLocalized, type ClientKey } from "../localization/clientMetadata";
import type { RunningProcessPrompt } from "../localization/RunningProcessDialog";
import {
  buildDefaultDownloadSources,
  downloadSourceLabel,
  detectCurrentPlatform,
  loadCachedCatalogManifest,
  catalogSourceKey,
  loadCustomDownloadSources,
  loadSelectedDownloadSourceId,
  saveCachedCatalogManifest,
  saveCustomDownloadSources,
  saveSelectedDownloadSourceId,
  signedCatalogSource,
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
  catalogInstallActions,
  matchesCatalogDownload,
  NO_UPDATE_LABEL,
  selectClientCatalogEntry,
  selectPreferredSourceUrl,
} from "./clientUpdates";
import {
  DeepCleanPreviewState,
  applyDeepCleanPreviewError,
  applyDeepCleanPreviewResult,
  beginDeepCleanPreview,
  canExecuteDeepClean,
  clearDeepCleanPreview,
  createInitialDeepCleanState,
  deepCleanReportTitle,
  switchDeepCleanApp,
  updateDeepCleanSelection,
} from "./deepCleanState";
import {
  UninstallPreviewState,
  applyUninstallPreviewError,
  applyUninstallPreviewResult,
  beginUninstallPreview,
  canExecuteUninstall,
  clearUninstallPreview,
  createInitialUninstallState,
  setL4Confirmation,
} from "./uninstallState";

export interface LifecycleRefreshDeps {
  scanAllApps: typeof scanAllApps;
  listManagedInstallations: () => Promise<ManagedInstallRecord[]>;
  getConfigHealth: () => Promise<ConfigHealthReport>;
  refreshAuditLogs: () => Promise<void>;
  setScan: (report: AllAppsScanReport | null, complete?: boolean) => void;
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
    deps.setScan(report, true);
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

type BusyScope = ClientKey | "global";

interface InternalLifecycleProcessPrompt extends RunningProcessPrompt {
  isCurrent?: () => boolean;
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
  const [{ scan, generation: reportGeneration }, setScan] = useState<{
    scan: AllAppsScanReport | null;
    generation: number;
  }>({ scan: null, generation: 0 });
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
  const busyByClient = useMemo<Record<ClientKey, boolean>>(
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
    (client: ClientKey | null | undefined): boolean =>
      client ? busyByClient[client] : busyAction,
    [busyAction, busyByClient],
  );
  const [processPromptQueue, setProcessPromptQueue] = useState<InternalLifecycleProcessPrompt[]>([]);
  const processPromptQueueRef = useRef<InternalLifecycleProcessPrompt[]>([]);
  const runningProcessPrompt = processPromptQueue[0] ?? null;
  const lastRefreshError = useRef<string | null>(null);
  const scanGeneration = useRef(0);
  const [compatibilityGeneration, setCompatibilityGeneration] = useState(0);
  const compatibility = useClientCompatibility(
    compatibilityGeneration,
    scanning || busyAction || Boolean(runningProcessPrompt),
    async () => { await refreshAndRead(false, false); },
  );

  const [archivePath, setArchivePath] = useState("");
  const [destRoot, setDestRoot] = useState("");
  const [expectedSha256, setExpectedSha256] = useState("");
  // Before native preferences are known, never opt a user into an automatic
  // write. A manual archive import has its own explicit, one-off choice.
  const [manualRelocalize, setAutoRelocalize] = useState<boolean | null>(null);
  const autoRestore = compatibility.report?.autoRestore;
  useEffect(() => {
    if (autoRestore === false) setAutoRelocalize(null);
  }, [autoRestore]);
  const canRestore = autoRestore === true && !compatibility.pending && !compatibility.error;
  const autoRelocalize = manualRelocalize ?? canRestore;
  const codexStatus = currentCompatibility("codex", scan, compatibility.report);
  const restoreCodexOnUpgrade = canRestore &&
    (codexStatus?.localization === "installed" || codexStatus?.localization === "restored");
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
  const cacheSnapshot = useRef<CachedCatalogArtifact[]>([]);
  const [cachedArtifacts, setCachedArtifacts] = useState<CachedCatalogArtifact[]>([]);
  const [downloadedArtifacts, setDownloadedArtifacts] = useState<Record<string, CatalogDownloadResult>>({});
  const [confirmedUpToDateShas, setConfirmedUpToDateShas] = useState<Partial<Record<ClientKey, string>>>({});

  const { flavor } = useFlavor();
  const { catalogUrl, catalogSha256 } = compatibility.report ?? {};
  const signedSource = useMemo(() => signedCatalogSource(catalogUrl, catalogSha256), [catalogUrl, catalogSha256]);
  const defaultSources = useMemo(() => {
    const defaults = buildDefaultDownloadSources(flavor);
    return signedSource ? [signedSource, ...defaults] : defaults;
  }, [flavor, signedSource]);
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
  const sourceGeneration = useRef(0);
  const fetchSeq = useRef(0);
  const installFetch = useRef<{
    generation: number;
    seq: number;
    request: ReturnType<typeof fetchCatalogManifestInternal>;
  } | null>(null);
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

  const cachedUpdatesByClient = useMemo<Record<ClientKey, boolean>>(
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
      if (cacheGeneration.current === generation) {
        cacheSnapshot.current = items;
        setCachedArtifacts(items);
      }
      return items;
    } catch {
      // Read-only cache hint failure should never disrupt scanning or updates.
      if (cacheGeneration.current === generation) {
        cacheSnapshot.current = [];
        setCachedArtifacts([]);
      }
      return [];
    }
  }

  function invalidateCatalog() {
    sourceGeneration.current++;
    fetchSeq.current++;
    cacheGeneration.current++;
    fetchedCatalogRef.current = null;
    catalogKey.current = null;
    setFetchedCatalog(null);
    setDownloadedArtifacts({});
    setConfirmedUpToDateShas({});
    setAcceptUnverifiedUpgrade(false);
  }

  useEffect(() => {
    if (catalogKey.current && catalogKey.current !== activeSourceKey) invalidateCatalog();
    // This source only becomes known after the initial scan. Restore cached
    // metadata only when its URL and digest match the newly verified policy.
    if (!catalogKey.current && signedSource && activeDownloadSource === signedSource) {
      const cached = loadCachedCatalogManifest(signedSource.id, signedSource);
      if (cached) {
        catalogKey.current = activeSourceKey;
        fetchedCatalogRef.current = cached.manifest;
        setFetchedCatalog(cached.manifest);
      }
    }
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
      selectDownloadSource(defaultSources[0].id);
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

  function applyClaudeSnapshot(result: ClaudeProtocolApplyResult): boolean {
    // The callback captures the report displayed when the switch began. A concurrent
    // refresh may have discovered a different installation while IPC was in flight.
    if (!scan || scanning || scan.backupCheckPending || reportGeneration !== scanGeneration.current) {
      return false;
    }
    const snapshot = result.claudeSnapshot;
    if (!snapshot?.claude?.detected || !snapshot.claude.installRoot || !result.status) return false;
    const { claude } = snapshot;
    const active = snapshot.claudeInstallOptions?.filter((option) => option.active);
    if (
      active?.length !== 1 ||
      active[0].track !== result.activeTrack ||
      active[0].installKind !== claude.installKind ||
      active[0].installRoot !== claude.installRoot ||
      typeof claude.hasBackup !== "boolean" ||
      typeof claude.localized !== "boolean" ||
      typeof claude.portalInstalled !== "boolean"
    ) {
      return false;
    }

    // Replace the whole installation, including backup/portal flags and both ASAR
    // paths. A missing MSIX field must clear its old value. Downloads are unchanged.
    const generation = ++scanGeneration.current;
    setScan({
      generation,
      scan: {
        ...scan,
        claude,
        claudeInstallOptions: snapshot.claudeInstallOptions,
        claudeMsixPackageVersion: snapshot.claudeMsixPackageVersion,
        claudeMsixInstallRoot: snapshot.claudeMsixInstallRoot,
        claudeProtocolStatus: result.status,
      },
    });
    setCompatibilityGeneration(generation);
    return true;
  }

  async function refreshAndRead(manual = false, reconcile = true) {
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
          setScan: (report, complete) => {
            if (scanGeneration.current === generation) {
              refreshedScan = report;
              setScan({ scan: report, generation });
              if (reconcile) {
                const ready = complete && report && !report.backupCheckPending && report.os !== "browser-preview";
                setCompatibilityGeneration(ready ? generation : 0);
              }
            }
          },
          setManagedInstalls,
          setConfigHealth,
          setStatusMessage: (message) => {
            if (reconcile && statusAtStart === getStatusGeneration()) {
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
      isCurrent?: () => boolean;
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
      isCurrent: params.isCurrent,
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
      const cancelled = () => {
        if (!current.isCurrent || current.isCurrent()) return false;
        const message = current.busyKey === "ExecuteUninstall"
          ? "卸载清单或确认状态已变更，已取消本次卸载。"
          : "下载源或清单已变更，已取消本次安装，请重新选择安装包。";
        setStatusMessage(message, { scope: current.client });
        return true;
      };
      if (cancelled()) return;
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
          if (!cancelled()) await current.retry();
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

  async function preparePortable(client: "codex" | "claude", sourceRoot: string | null) {
    if (!sourceRoot) return;
    const name = CLIENT_DISPLAY_NAMES[client];
    const prepare = client === "codex" ? prepareCodexPortableCopy : prepareClaudePortableCopy;
    const failurePrefix = `准备 ${name} 运行目录失败`;
    const execute = async () => {
      const report = await prepare(sourceRoot);
      setStatusMessage(`已准备 ${name} 本地运行目录（v${report.appVersion}）。`, { scope: client });
      await refreshAll();
    };
    beginBusy(client);
    try {
      await execute();
    } catch (err) {
      if (!maybePromptProcessClose(err, {
        client, installRoot: sourceRoot, actionLabel: "安装", failurePrefix,
        busyKey: `${client}:${name}PortableClone`, retry: execute,
      })) {
        setStatusMessage(formatFailureBanner(failurePrefix, err), { scope: client });
      }
    } finally {
      endBusy(client);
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
      const activeKey = normalizePathForCompare(active);
      return portable.find((rec) =>
        normalizePathForCompare(rec.installRoot) === activeKey,
      )?.installRoot ?? active;
    }
    if (portable.length > 1) {
      setStatusMessage("检测到多个便携副本，请从本地导入选择目标目录。", { level: "warning" });
      return null;
    }
    return portable[0]?.installRoot;
  }

  async function applyPortableArchive(path: string, destination: string | undefined, sha: string | undefined, accept = false, manualImport = false) {
    const res = await importLocalCodexArchive({
      archivePath: path,
      destRoot: destination,
      expectedSha256: sha,
      autoRelocalize: manualImport ? autoRelocalize : restoreCodexOnUpgrade,
      acceptUnverifiedUpgrade: accept,
    });
    setLastInstallResult(res);
    if (manualImport) setAutoRelocalize(null);
    commitUninstallState(clearUninstallPreview(uninstallStateRef.current));
    await refreshAll(true);
    const warning = res.relocalizeStatus === "skipped-incompatible-client" ||
      res.relocalizeStatus === "awaiting-baseline-confirmation";
    setStatusMessage(res.relocalizeDetail, {
      persist: true, level: warning ? "warning" : "info", scope: "codex",
    });
  }

  function currentDownloadAction() {
    const sourceGen = sourceGeneration.current;
    const digest = fetchedCatalogRef.current?.manifestSha256;
    return () => sourceGen === sourceGeneration.current && fetchedCatalogRef.current?.manifestSha256 === digest;
  }

  async function handleImportCodexArchive(override?: { archivePath: string; expectedSha256?: string }) {
    const current = override ? currentDownloadAction() : undefined;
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
      if (current && !current()) return;
      await applyPortableArchive(effectivePath, destination, effectiveSha || undefined, allowThisArchive, !override);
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
          isCurrent: current,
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

  async function fetchCatalogManifestInternal(source: DownloadSourceProfile, statusScope?: ClientKey) {
    const sourceGen = sourceGeneration.current;
    const seq = ++fetchSeq.current;
    const current = () => sourceGen === sourceGeneration.current && seq === fetchSeq.current;
    const superseded = { manifest: null, terminalFailure: true };
    try {
      const manifest = await fetchCatalogManifest(source.manifestUrl, {
        expectedManifestSha256: source.expectedManifestSha256 ?? null,
        mirrorPrefix: source.mirrorPrefix ?? null,
      });
      if (!current()) return superseded;
      catalogKey.current = activeSourceKey;
      fetchedCatalogRef.current = manifest;
      setFetchedCatalog(manifest);
      saveCachedCatalogManifest(source.id, manifest, source);
      const catalogCache = await refreshCachedArtifacts();
      if (!current()) return superseded;
      if (!statusScope) {
        const summary = evaluateAllClientUpdates(scan, manifest, hostPlatform, {
          managedInstalls,
          cachedArtifacts: catalogCache,
        });
        // Notices outlive a privacy toggle, so never persist a private source label here.
        const srcTag = `（${downloadSourceLabel(source, true)}）`;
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
      await refreshAuditLogs(current);
      return current() ? { manifest, terminalFailure: false } : superseded;
    } catch (err) {
      if (!current()) return superseded;
      const { code } = resolveFailure(err);
      setStatusMessage(
        formatFailureBanner("获取安装包列表失败", err),
        statusScope ? { scope: statusScope } : undefined,
      );
      // A cancellation or failed integrity check is terminal, even when a cache exists.
      const terminalFailure = code !== "network" && code !== "timeout";
      return { manifest: null, terminalFailure };
    }
  }

  async function handleCheckClientUpdates() {
    if (!activeDownloadSource) return;
    setConfirmedUpToDateShas({});
    await fetchCatalogManifestInternal(activeDownloadSource);
  }

  // Concurrent one-click actions share the same verification. A manual refresh
  // supersedes the entire group, including any delayed error or Store fallback.
  function catalogForInstall(source: DownloadSourceProfile, client: ClientKey) {
    const pending = installFetch.current;
    const generation = sourceGeneration.current;
    if (pending && pending.generation === generation && pending.seq === fetchSeq.current) {
      return pending.request;
    }
    const request = fetchCatalogManifestInternal(source, client).finally(() => {
      if (installFetch.current?.request === request) installFetch.current = null;
    });
    installFetch.current = { generation, seq: fetchSeq.current, request };
    return request;
  }

  function isCurrentCatalog(
    params: { catalog: string; manifestSha256: string },
    entry?: Pick<CatalogArtifactSummary, "id" | "version" | "platform" | "sha256">,
  ) {
    const active = fetchedCatalogRef.current;
    if (catalogKey.current !== activeSourceKey || !active) return false;
    if (active.rawCatalog !== params.catalog || active.manifestSha256 !== params.manifestSha256) return false;
    return !entry || active.apps.some(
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
    const current = () => sourceGen === sourceGeneration.current && isCurrentCatalog(params);
    const client = clientKeyForAppId(params.appId);
    const scope: BusyScope = client ?? "global";
    const noticeOpts = client ? { scope: client } : undefined;
    beginBusy(scope);
    try {
      const result = await downloadAndStageCatalogArtifact({
        ...params,
        exportToDownloads: true,
      });
      if (!current()) return;
      const key = `${result.appId}:${result.version}:${result.platform}`;
      setDownloadedArtifacts((prev) => ({ ...prev, [key]: result }));
      void refreshCachedArtifacts();
      setStatusMessage(`已下载 ${result.fileName}。`, noticeOpts);
      await refreshAuditLogs(current);
    } catch (err) {
      if (current()) setStatusMessage(formatFailureBanner("下载安装包失败", err), noticeOpts);
    } finally {
      endBusy(scope);
    }
  }

  async function runCodexStoreUpgrade(
    current: () => boolean,
    entry?: CatalogArtifactSummary,
    download?: CatalogDownloadResult | null,
  ) {
    const upgrade = async () => {
      if (!current()) return;
      const res = await upgradeCodexMsixStore({
        archivePath: download?.verifiedPath ?? null,
        expectedSha256: download?.sha256 ?? null,
        catalogVersion: entry?.version ?? null,
        // Rust owns the fallback product ID and validates any explicit catalog ID.
        storeProductId: entry?.systemProductId ?? null,
        syncPortableIfPresent: true,
        autoRelocalize: restoreCodexOnUpgrade,
        acceptUnverifiedUpgrade: false,
        openStoreOnFallback: true,
      });
      const alreadyUpToDate = res.method === "already-up-to-date";
      if (alreadyUpToDate && entry && current()) {
        setConfirmedUpToDateShas((prev) => ({ ...prev, codex: entry.sha256.toLowerCase() }));
      }
      commitUninstallState(clearUninstallPreview(uninstallStateRef.current));
      await refreshAll(true);
      const warning = entry
        ? res.method === "opened-msstore" || res.method === "portable-fallback" ||
          Boolean(res.mirrorSkippedReason) || res.relocalizeStatus === "skipped-incompatible-client"
        : !alreadyUpToDate;
      setStatusMessage(res.summary || NO_UPDATE_LABEL, {
        persist: true, level: warning ? "warning" : "info", scope: "codex",
      });
    };
    try {
      await upgrade();
    } catch (err) {
      if (!current()) return;
      if (maybePromptProcessClose(err, {
        client: "codex",
        installRoot: null,
        actionLabel: scan?.codex.detected ? "更新" : "安装",
        failurePrefix: "更新 Codex 失败",
        busyKey: "step1:Install:codex",
        isCurrent: current,
        retry: upgrade,
      })) return;
      setStatusMessage(formatFailureBanner("更新 Codex 失败", err), { scope: "codex" });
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
    const stillCurrent = () => sourceGen === sourceGeneration.current && isCurrentCatalog(params, params.entry);
    const client = clientKeyForAppId(params.entry.id);
    const scope: BusyScope = client ?? "global";
    const scopeOpt = client ? { scope: client } : {};
    setAcceptUnverifiedUpgrade(false);
    beginBusy(scope);
    try {
      const manifest = fetchedCatalogRef.current!;
      const info = client && isCurrentHostPlatform(scan, params.entry.platform)
        ? evaluateClientUpdate(client, scan, { ...manifest, apps: [params.entry] }, hostPlatform, {
            managedInstalls, confirmedUpToDateShas, cachedArtifacts: cacheSnapshot.current,
          })
        : null;
      if (hasNoClientUpdate(info?.status)) {
        setStatusMessage(NO_UPDATE_LABEL, scopeOpt);
        return;
      }
      const preview = catalogInstallActions(params.entry, info?.status);
      const preferPortable = params.installMode === "portable" ||
        (!params.installMode && info?.status === "not-installed" && preview.portable);
      const isCodexStoreUpgrade = !preferPortable && preview.store;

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
        if (!stillCurrent()) return;
        if (!matchesCatalogDownload(params.entry, result)) {
          throw new Error("下载结果与所选清单条目不一致，请重新拉取清单。");
        }
        const key = `${result.appId}:${result.version}:${result.platform}`;
        setDownloadedArtifacts((prev) => ({ ...prev, [key]: result! }));
        void refreshCachedArtifacts();
      } catch (downloadErr) {
        // Hybrid fallback: for Windows Codex Store entries, if the mirror download fails
        // (and wasn't cancelled by the user), continue seamlessly into winget / Microsoft Store.
        if (!stillCurrent()) return;
        if (isCodexStoreUpgrade && ["timeout", "network"].includes(resolveFailure(downloadErr).code)) {
          result = null;
        } else {
          throw downloadErr;
        }
      }

      const actions = catalogInstallActions(params.entry, info?.status, result ?? undefined);
      if (isCodexStoreUpgrade && actions.store) {
        await runCodexStoreUpgrade(stillCurrent, params.entry, result);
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

      if (actions.portable) {
        const destination = catalogPortableDestination();
        if (destination === null) return;
        const applyCodexArchive = async () => {
          if (!stillCurrent()) return;
          await applyPortableArchive(result!.verifiedPath, destination, result!.sha256);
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
              isCurrent: stillCurrent,
              retry: applyCodexArchive,
            })
          ) {
            return;
          }
          throw err;
        }
        return;
      }

      if (client && actions.native && !preferPortable) {
        const wasLocalized = isClientLocalized(client, scan);
        const runInstaller = async () => {
          if (!stillCurrent()) return;
          const launch = await launchVerifiedInstaller(result!.appId, result!.fileName, result!.sha256);
          await reportNativeInstall(launch, wasLocalized, scopeOpt);
        };
        try {
          await runInstaller();
        } catch (err) {
          if (
            client &&
            maybePromptProcessClose(err, {
              client,
              installRoot: scan?.[client]?.installRoot ?? null,
              actionLabel: scan?.[client]?.detected ? "更新" : "安装",
              isCurrent: stillCurrent,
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
      const manual = scan?.os === "macos" && client && /\.zip$/i.test(result.fileName)
        ? "请核对发布者，在访达中解压并将 .app 拖入「应用程序」手动安装，然后点击「重新扫描」。"
        : "当前平台、来源或版本条件不支持自动安装，请核对后再手动安装。";
      setStatusMessage(`已下载 ${result.fileName}。${manual}`, {
        level: "warning",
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
  async function handleOneClickInstallClient(client: ClientKey) {
    const source = activeDownloadSource;
    if (!source) return;
    const sourceGen = sourceGeneration.current;
    const saved = fetchedCatalogRef.current;
    const cachedManifest = catalogKey.current === catalogSourceKey(source) ? saved : null;
    beginBusy(client);
    try {
      const { manifest: freshManifest, terminalFailure } = await catalogForInstall(source, client);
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
          await runCodexStoreUpgrade(currentDownloadAction());
        }
        return;
      }

      const info = evaluateClientUpdate(client, scan, manifest, hostPlatform, {
        managedInstalls,
        confirmedUpToDateShas,
        cachedArtifacts: cacheSnapshot.current,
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

  async function handleRevealDownloadedArtifact(fileName: string, expectedSha256: string) {
    try {
      await revealDownloadedArtifact(fileName, expectedSha256);
    } catch (err) {
      setStatusMessage(formatFailureBanner("打开下载目录失败", err));
    }
  }

  async function reportNativeInstall(
    result: VerifiedInstallerLaunchResult,
    wasLocalized: boolean,
    scope: StatusNoticeOptions,
  ) {
    const options = { persist: true, ...scope };
    if (result.status === "launched") {
      await refreshAuditLogs(() => true);
      const message = scan?.os === "macos"
        ? `已打开 ${result.fileName}，尚未确认安装。请${/\.dmg$/i.test(result.fileName) ? "按镜像中的说明将应用装入「应用程序」" : "按系统提示完成安装"}，然后点击「重新扫描」核对版本。`
        : `已打开安装程序 ${result.fileName}，安装完成后点击「重新扫描」即可。`;
      setStatusMessage(message, options);
      return;
    }
    await refreshAll(true);
    const note = result.portableSyncNote ? ` ${result.portableSyncNote}` : "";
    const confirmed = (result.status === "reconciled" || (result.status === "verified" && result.exitCode === 0))
      && result.observedVersion && compareVersions(result.observedVersion, result.expectedVersion) === 0;
    if (!confirmed) {
      const code = result.exitCode == null ? "" : `（退出码 ${result.exitCode}）`;
      const version = result.observedVersion ? `，检测到 v${result.observedVersion}` : "";
      const reason = result.status === "failed" ? "安装程序执行失败" : "安装程序已退出";
      setStatusMessage(`${reason}${code}${version}，尚未确认目标版本 v${result.expectedVersion}，请稍后重新扫描。${note}`, {
        ...options, level: "warning",
      });
      return;
    }
    const warning = result.portableSync === "failed" || result.relocalization === "failed";
    const next = wasLocalized && !compatibility.report?.autoRestore && result.relocalization === "notRequested" && !warning
      ? "可点击「一键汉化」重新汉化。" : "";
    const outcome = result.status === "reconciled" ? "已核实安装结果" : wasLocalized ? "已更新" : "安装完成";
    setStatusMessage(`${result.appId} v${result.observedVersion} ${outcome}。${next}${note}`, {
      ...options, level: warning ? "warning" : "info",
    });
  }

  async function handleLaunchVerifiedInstaller(params: {
    appId: string;
    fileName: string;
    expectedSha256: string;
  }) {
    const client = clientKeyForAppId(params.appId);
    const scope: BusyScope = client ?? "global";
    const noticeOpts = client ? { scope: client } : undefined;
    const current = currentDownloadAction();
    const execute = async () => {
      if (!current()) return;
      const result = await launchVerifiedInstaller(
        params.appId,
        params.fileName,
        params.expectedSha256,
      );
      await reportNativeInstall(result, Boolean(client && isClientLocalized(client, scan)), noticeOpts ?? {});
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
          isCurrent: current,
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
      if (uninstallStateRef.current.activeRequestSeq !== transition.requestSeq) return;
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
    const isCurrent = () => uninstallStateRef.current === current;
    const execute = async () => {
      const report = await executeUninstallPlan(
        planSnapshot.installId,
        planSnapshot,
        selectionSnapshot,
      );
      if (isCurrent()) {
        setLastUninstallReport(report);
        commitUninstallState(clearUninstallPreview(current));
        if (deepCleanStateRef.current.plan?.interruptedInstallId === planSnapshot.installId) {
          commitDeepCleanState(clearDeepCleanPreview(deepCleanStateRef.current));
        }
      }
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
        uninstallClient && isCurrent() &&
        maybePromptProcessClose(err, {
          client: uninstallClient,
          installRoot: null,
          actionLabel: "卸载",
          failurePrefix: "执行卸载失败",
          busyKey: "ExecuteUninstall",
          busyScope: uninstallScope,
          isCurrent,
          retry: execute,
        })
      ) {
        return;
      }
      if (isCurrent()) commitUninstallState(clearUninstallPreview(current));
      setStatusMessage(formatFailureBanner("执行卸载失败", err), noticeOpts);
    } finally {
      endBusy(uninstallScope);
    }
  }

  function handleSelectDeepCleanApp(app: TargetApp) {
    setLastDeepCleanReport(null);
    if (app !== deepCleanStateRef.current.selectedApp && uninstallStateRef.current.selectedInstallId) {
      handleCloseUninstallPreview();
    }
    commitDeepCleanState(switchDeepCleanApp(deepCleanStateRef.current, app));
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
      if (deepCleanStateRef.current.activeRequestSeq !== transition.requestSeq) return;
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
      if (deepCleanStateRef.current === current) {
        setLastDeepCleanReport(report);
        commitDeepCleanState(clearDeepCleanPreview(current));
      }
      setStatusMessage(
        `${deepCleanReportTitle(report)}。已清理 ${report.removedItems.length} 项，保留 ${report.preservedL4Count} 项个人数据。`,
        { scope: planSnapshot.app, level: report.failedItems.length > 0 ? "warning" : "info" },
      );
      await refreshAll(true);
    } catch (err) {
      if (deepCleanStateRef.current === current) commitDeepCleanState(clearDeepCleanPreview(current));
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
    compatibility,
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
    applyClaudeSnapshot,
    handleCodexPortableClone: (root: string | null) => preparePortable("codex", root),
    handleClaudePortableClone: (root: string | null) => preparePortable("claude", root),
    handleImportCodexArchive,
    handleCheckClientUpdates,
    handleDownloadCatalogArtifact,
    handleInstallOrUpdateCatalogArtifact,
    handleOneClickInstallClient,
    handleUpdateClient: handleOneClickInstallClient,
    handleRevealDownloadedArtifact,
    handleLaunchVerifiedInstaller,
    handlePreviewUninstall,
    handleCloseUninstallPreview,
    handleToggleL4Confirm,
    handleExecuteUninstall,
    handleSelectDeepCleanApp,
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
