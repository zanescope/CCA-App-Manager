import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useFlavor } from "../../app/FlavorContext";
import type { StatusNoticeOptions } from "../../app/useWorkbench";
import {
  AllAppsScanReport,
  CachedCatalogArtifact,
  CatalogArtifactSummary,
  CatalogDownloadResult,
  FetchedCatalogManifest,
  ManagedInstallRecord,
  fetchCatalogManifest,
  listCachedCatalogArtifacts,
} from "../../shared/ipc";
import { formatFailureBanner, resolveFailure } from "../../shared/errorCopy";
import type { ClientKey } from "../localization/clientMetadata";
import {
  buildDefaultDownloadSources,
  catalogItemKey,
  catalogSourceKey,
  detectCurrentPlatform,
  downloadSourceLabel,
  loadCachedCatalogManifest,
  loadCustomDownloadSources,
  loadSelectedDownloadSourceId,
  runtimeCatalogUrl,
  saveCachedCatalogManifest,
  saveCustomDownloadSources,
  saveSelectedDownloadSourceId,
  signedCatalogSource,
  type DownloadSourceProfile,
} from "./catalogSources";
import {
  evaluateAllClientUpdates,
  findCachedCatalogArtifact,
  hasNoClientUpdate,
  isCodexStoreCatalogEntry,
  matchesCatalogDownload,
  NO_UPDATE_LABEL,
  selectClientCatalogEntry,
} from "./clientUpdates";

export function useInstallerCatalog(deps: {
  scan: AllAppsScanReport | null;
  managedInstalls: ManagedInstallRecord[];
  catalogUrl?: string | null;
  catalogSha256?: string | null;
  onCatalogInvalidated: () => void;
  setStatusMessage: (message: string, options?: StatusNoticeOptions) => void;
  refreshAuditLogs: (isCurrent: () => boolean) => Promise<void>;
}) {
  const {
    scan,
    managedInstalls,
    catalogUrl,
    catalogSha256,
    onCatalogInvalidated,
    setStatusMessage,
    refreshAuditLogs,
  } = deps;

  const cacheGeneration = useRef(0);
  const cacheSnapshot = useRef<CachedCatalogArtifact[]>([]);
  const [cachedArtifacts, setCachedArtifacts] = useState<CachedCatalogArtifact[]>([]);
  const [downloadedArtifacts, setDownloadedArtifacts] = useState<
    Record<string, CatalogDownloadResult>
  >({});
  const [confirmedUpToDateShas, setConfirmedUpToDateShas] = useState<
    Partial<Record<ClientKey, string>>
  >({});

  const { flavor } = useFlavor();
  const signedSource = useMemo(
    () => signedCatalogSource(catalogUrl, catalogSha256),
    [catalogUrl, catalogSha256],
  );
  const defaultSources = useMemo(() => {
    const defaults = buildDefaultDownloadSources(flavor);
    return signedSource ? [signedSource, ...defaults] : defaults;
  }, [flavor, signedSource]);
  const [customSources, setCustomSources] = useState<DownloadSourceProfile[]>(() =>
    loadCustomDownloadSources(),
  );
  const allDownloadSources = useMemo(
    () => [...defaultSources, ...customSources],
    [defaultSources, customSources],
  );
  const [selectedSourceId, setSelectedSourceId] = useState<string | null>(() =>
    loadSelectedDownloadSourceId(),
  );
  const activeDownloadSource = useMemo(
    () =>
      (selectedSourceId
        ? allDownloadSources.find((src) => src.id === selectedSourceId)
        : undefined) ?? allDownloadSources[0],
    [allDownloadSources, selectedSourceId],
  );

  const initialCachedManifest = useMemo(
    () => loadCachedCatalogManifest(activeDownloadSource?.id, activeDownloadSource),
    [],
  );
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
      const itemKey = catalogItemKey(entry.id, entry.version, entry.platform);
      return (
        matchesCatalogDownload(entry, downloadedArtifacts[itemKey]) ||
        Boolean(findCachedCatalogArtifact(entry, cachedArtifacts))
      );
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
    const entry = selectClientCatalogEntry(
      "codex",
      fetchedCatalogRef.current,
      detectCurrentPlatform(report),
    );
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
    onCatalogInvalidated();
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
    return () => {
      sourceGeneration.current++;
    };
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

  function currentDownloadAction() {
    const sourceGen = sourceGeneration.current;
    const digest = fetchedCatalogRef.current?.manifestSha256;
    return () =>
      sourceGen === sourceGeneration.current &&
      fetchedCatalogRef.current?.manifestSha256 === digest;
  }

  async function fetchCatalogManifestInternal(
    source: DownloadSourceProfile,
    statusScope?: ClientKey,
    reason?: "runtime",
  ) {
    const sourceGen = sourceGeneration.current;
    const seq = ++fetchSeq.current;
    const current = () => sourceGen === sourceGeneration.current && seq === fetchSeq.current;
    const superseded = { manifest: null, terminalFailure: true };
    try {
      const url = reason === "runtime" ? runtimeCatalogUrl(source) : source.manifestUrl;
      const manifest = await fetchCatalogManifest(url, {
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
        const clientsWithoutUpdates = Object.values(summary.byClient).filter((item) =>
          hasNoClientUpdate(item.status),
        );
        if (summary.availableCount > 0) {
          const names = summary.availableUpdates
            .map((item) =>
              item.latestVersion
                ? `${item.displayName}${item.localVersion ? ` v${item.localVersion} →` : ""} v${item.latestVersion}`
                : `${item.displayName}（MSIX 版本待校验）`,
            )
            .join("、");
          setStatusMessage(
            `检查完成${srcTag}。发现 ${summary.availableCount} 个更新候选（${names}）。`,
          );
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
  function catalogForInstall(source: DownloadSourceProfile, client: ClientKey, reason?: "runtime") {
    const pending = installFetch.current;
    const generation = sourceGeneration.current;
    if (pending && pending.generation === generation && pending.seq === fetchSeq.current) {
      return pending.request;
    }
    const request = fetchCatalogManifestInternal(source, client, reason).finally(() => {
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
    if (active.rawCatalog !== params.catalog || active.manifestSha256 !== params.manifestSha256)
      return false;
    return (
      !entry ||
      active.apps.some(
        (candidate) =>
          candidate.id === entry.id &&
          candidate.version === entry.version &&
          candidate.platform === entry.platform &&
          candidate.sha256.toLowerCase() === entry.sha256.toLowerCase(),
      )
    );
  }

  return {
    cacheGeneration,
    cacheSnapshot,
    cachedArtifacts,
    downloadedArtifacts,
    setDownloadedArtifacts,
    confirmedUpToDateShas,
    setConfirmedUpToDateShas,
    allDownloadSources,
    activeDownloadSource,
    fetchedCatalog,
    fetchedCatalogRef,
    sourceGeneration,
    catalogKey,
    hostPlatform,
    clientUpdates,
    isCatalogArtifactCached,
    cachedUpdatesByClient,
    refreshCachedArtifacts,
    selectDownloadSource,
    addCustomDownloadSource,
    removeCustomDownloadSource,
    currentDownloadAction,
    handleCheckClientUpdates,
    catalogForInstall,
    isCurrentCatalog,
  };
}

export type InstallerCatalogState = ReturnType<typeof useInstallerCatalog>;
