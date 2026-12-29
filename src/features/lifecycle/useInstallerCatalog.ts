import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { activeInstallation, installationKey, targetSlot } from "./activeInstallation";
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
import { catalogTargetKey, loadCatalogTargets, saveCatalogTarget, type SavedTargets, type SelectedTarget } from "./catalogTargets";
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
  clientKeyForAppId,
  defaultInstallMode,
  evaluateAllClientUpdates,
  evaluateCatalogEntry,
  findCachedCatalogArtifact,
  findCatalogEntry,
  hasNoClientUpdate,
  isCodexStoreCatalogEntry,
  matchesCatalogDownload,
  NO_UPDATE_LABEL,
  projectCatalog,
  selectClientCatalogEntry,
  supportsInstallMode,
  type CatalogInstallMode,
  type ClientUpdateInfo,
} from "./clientUpdates";

export const CATALOG_TTL_MS = 6 * 60 * 60 * 1000;

type CatalogTarget = SelectedTarget & { info: ClientUpdateInfo | null; invalid: boolean; pending: boolean };

export function useInstallerCatalog(deps: {
  scan: AllAppsScanReport | null;
  managedInstalls: ManagedInstallRecord[];
  deferBackground?: boolean;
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
  // Keep explicit choices across desktop layouts, but never rebind a version
  // to new bytes when a manifest is refreshed or a different route is chosen.
  const [catalogChoices, setCatalogChoices] = useState<
    Record<string, Pick<CatalogArtifactSummary, "version" | "sha256">>
  >({});
  function chooseCatalogArtifact(entry: CatalogArtifactSummary, mode: CatalogInstallMode) {
    const { id, platform, version, sha256 } = entry;
    const client = clientKeyForAppId(id);
    const slot = client ? targetSlot(scan, client) : "";
    setCatalogChoices(prev => ({ ...prev, [id + ":" + platform + ":" + mode + ":" + slot]: { version, sha256 } }));
  }
  const [confirmedUpToDateShas, setConfirmedUpToDateShas] = useState<
    Partial<Record<ClientKey, string>>
  >({});

  const { flavor } = useFlavor();
  const [customSources, setCustomSources] = useState<DownloadSourceProfile[]>(() =>
    loadCustomDownloadSources(),
  );
  const [selectedSourceId, setSelectedSourceId] = useState<string | null>(() =>
    loadSelectedDownloadSourceId(),
  );
  const signedMirrorPrefix = useMemo(() => {
    if (selectedSourceId === "github-official") return null;
    const customSelected = customSources.find((src) => src.id === selectedSourceId);
    if (customSelected) return customSelected.mirrorPrefix ?? null;
    return undefined;
  }, [customSources, selectedSourceId]);
  const signedSource = useMemo(
    () => signedCatalogSource(catalogUrl, catalogSha256, signedMirrorPrefix),
    [catalogUrl, catalogSha256, signedMirrorPrefix],
  );
  const defaultSources = useMemo(() => {
    const defaults = buildDefaultDownloadSources(flavor);
    return signedSource ? [signedSource, ...defaults] : defaults;
  }, [flavor, signedSource]);
  const allDownloadSources = useMemo(
    () => [...defaultSources, ...customSources],
    [defaultSources, customSources],
  );
  const activeDownloadSource = useMemo(
    () => {
      // Compatibility metadata arrives after the first scan. An explicit
      // signed selection must never briefly bind to a cached public mirror.
      const selected = allDownloadSources.find(src => src.id === selectedSourceId);
      return selected ?? (selectedSourceId === "signed-compatibility" ? null : allDownloadSources[0]);
    },
    [allDownloadSources, selectedSourceId],
  );

  const initialCachedManifest = useMemo(
    () => activeDownloadSource && loadCachedCatalogManifest(activeDownloadSource.id, activeDownloadSource),
    [],
  );
  const initialCatalog = useMemo(() => initialCachedManifest && projectCatalog(initialCachedManifest.manifest),
    [initialCachedManifest]);
  const fetchedCatalogRef = useRef(initialCatalog ?? null);
  const [fetchedCatalog, setFetchedCatalog] = useState<FetchedCatalogManifest | null>(
    () => fetchedCatalogRef.current,
  );
  const [checkedAt, setCheckedAt] = useState(initialCachedManifest?.checkedAt ?? 0);
  const deferBackground = useRef(deps.deferBackground);
  deferBackground.current = deps.deferBackground;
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

  // Browsing the picker or downloading a file must not change a one-click
  // action. Only an explicit confirmation pins an artifact and install mode.
  const [edits, setEdits] = useState<Record<string, SelectedTarget | undefined>>({});
  const targets = useMemo(() => {
    const saved = loadCatalogTargets(scan);
    for (const client of ["claude", "codex", "antigravity"] as const) {
      const key = catalogTargetKey(scan, client);
      if (key in edits) {
        if (edits[key]) saved[client] = edits[key];
        else delete saved[client];
      }
    }
    return saved;
  }, [scan, edits]);
  const targetsRef = useRef(targets);
  targetsRef.current = targets;
  const latestScan = useRef(scan);
  latestScan.current = scan;
  const catalogTargets = useMemo(() => {
    const resolved: Partial<Record<ClientKey, CatalogTarget | null>> = {};
    for (const client of Object.keys(targets) as ClientKey[]) {
      const target = targets[client];
      if (!target) {
        resolved[client] = null;
        continue;
      }
      // A missing local manifest is not proof that a release was removed.
      const pending = !scan || (target.platform === hostPlatform && !fetchedCatalog);
      const entry = target.platform === hostPlatform && findCatalogEntry(fetchedCatalog, target);
      const info = entry ? evaluateCatalogEntry(entry, scan, {
        managedInstalls, confirmedUpToDateShas, cachedArtifacts,
      }, downloadedArtifacts[catalogItemKey(entry.id, entry.version, entry.platform)], target.installMode) : null;
      resolved[client] = {
        ...target,
        info,
        pending,
        invalid: !pending && (!entry || !info || !supportsInstallMode(entry, target.installMode)),
      };
    }
    return resolved;
  }, [targets, hostPlatform, fetchedCatalog, scan, managedInstalls, confirmedUpToDateShas, cachedArtifacts, downloadedArtifacts]);

  function updateTarget(client: ClientKey, target?: SelectedTarget) {
    const next: SavedTargets = { ...targetsRef.current };
    if (target) next[client] = target;
    else delete next[client];
    targetsRef.current = next;
    setEdits(prev => ({ ...prev, [catalogTargetKey(scan, client)]: target }));
    if (!saveCatalogTarget(client, target, scan)) {
      setStatusMessage(
        target ? "无法保存目标版本，本次选择仅在退出前有效。" : "未能清除本地记录，重启后可能恢复原目标版本。",
        { scope: client, level: "warning" },
      );
    }
  }

  function confirmCatalogTarget(selection: CatalogArtifactSummary, mode?: CatalogInstallMode): boolean {
    const entry = findCatalogEntry(fetchedCatalogRef.current, selection);
    if (!entry || entry.platform !== hostPlatform || catalogKey.current !== activeSourceKey) return false;
    const { id, platform, version, sha256 } = entry;
    const downloaded = downloadedArtifacts[catalogItemKey(id, version, platform)];
    const installMode = mode ?? defaultInstallMode(entry);
    if (!supportsInstallMode(entry, installMode)) return false;
    const info = evaluateCatalogEntry(entry, scan, {
      managedInstalls, confirmedUpToDateShas, cachedArtifacts: cacheSnapshot.current,
    }, downloaded, installMode);
    if (!info?.decision.canAutoInstall || (info.status !== "not-installed" && info.status !== "update-available")) return false;
    const active = activeInstallation(scan, info.client);
    if (active && (active.channel !== installMode || active.ambiguousInstaller)) return false;
    updateTarget(info.client, { id, platform, version, sha256, installMode });
    chooseCatalogArtifact(entry, installMode);
    return true;
  }

  function clearCatalogTarget(client: ClientKey) {
    updateTarget(client);
    setCatalogChoices(prev => Object.fromEntries(Object.entries(prev).filter(([key]) => {
      const [id, platform, , slot] = key.split(":");
      return platform !== hostPlatform || clientKeyForAppId(id) !== client || slot !== targetSlot(scan, client);
    })));
  }

  function installModes(saved: SavedTargets) {
    return {
      claude: saved.claude?.installMode,
      codex: saved.codex?.installMode,
      antigravity: saved.antigravity?.installMode,
    };
  }

  const clientUpdates = useMemo(
    () =>
      evaluateAllClientUpdates(scan, fetchedCatalog, hostPlatform, {
        installModes: installModes(targets),
        managedInstalls,
        confirmedUpToDateShas,
        cachedArtifacts,
        downloadedArtifacts,
      }),
    [scan, fetchedCatalog, hostPlatform, targets, managedInstalls, confirmedUpToDateShas, cachedArtifacts, downloadedArtifacts],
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
    const platform = detectCurrentPlatform(report);
    const manifest = fetchedCatalogRef.current;
    const entry = selectClientCatalogEntry("codex", manifest, platform);
    const target = targetsRef.current.codex;
    const selected = target?.platform === platform && findCatalogEntry(manifest, target);
    const storeCandidateSha = entry && isCodexStoreCatalogEntry(entry) ? entry.sha256 : undefined;
    try {
      let items = (await listCachedCatalogArtifacts?.(storeCandidateSha)) ?? [];
      // The native cache inspector reads MSIX metadata for one digest per
      // call. Keep the latest-version check and inspect a different confirmed
      // package only when that exact artifact is already present on disk.
      if (selected && selected.sha256 !== storeCandidateSha && isCodexStoreCatalogEntry(selected) &&
          cacheGeneration.current === generation) {
        const cached = findCachedCatalogArtifact(selected, items);
        if (cached && !cached.codexStoreVersions) {
          const inspected = await listCachedCatalogArtifacts(selected.sha256).catch(() => []);
          const match = findCachedCatalogArtifact(selected, inspected);
          if (match?.codexStoreVersions) items = items.map(item => item === cached ? match : item);
        }
      }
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
    setCheckedAt(0);
    setDownloadedArtifacts({});
    setConfirmedUpToDateShas({});
    onCatalogInvalidated();
  }

  useEffect(() => {
    if (catalogKey.current && catalogKey.current !== activeSourceKey) invalidateCatalog();
    // Signed metadata may arrive after scanning. Never mix sources or pins.
    if (!catalogKey.current && activeDownloadSource) {
      const cached = loadCachedCatalogManifest(activeDownloadSource.id, activeDownloadSource);
      if (cached) {
        catalogKey.current = activeSourceKey;
        fetchedCatalogRef.current = projectCatalog(cached.manifest);
        setFetchedCatalog(fetchedCatalogRef.current);
        setCheckedAt(cached.checkedAt);
      }
    }
    return () => {
      sourceGeneration.current++;
    };
  }, [activeSourceKey]);

  function selectDownloadSource(id: string) {
    if (activeDownloadSource?.id !== (id || defaultSources[0]?.id)) invalidateCatalog();
    else if ((selectedSourceId ?? "") !== id) sourceGeneration.current++;
    setSelectedSourceId(id || null);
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
      selectDownloadSource("");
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
    reason?: "runtime" | "background",
  ) {
    const background = reason === "background";
    const sourceGen = sourceGeneration.current;
    const seq = ++fetchSeq.current;
    const current = () => sourceGen === sourceGeneration.current && seq === fetchSeq.current &&
      (!background || !deferBackground.current) &&
      (!statusScope || installationKey(scan, statusScope) === installationKey(latestScan.current, statusScope));
    const superseded = { manifest: null, terminalFailure: true };
    try {
      const url = reason === "runtime" ? runtimeCatalogUrl(source) : source.manifestUrl;
      const fetch = () => fetchCatalogManifest(url, {
        ...(reason === "runtime" ? { runtimeOnly: true } : {}),
        expectedManifestSha256: source.expectedManifestSha256 ?? null,
        mirrorPrefix: source.mirrorPrefix ?? null,
      });
      // A catalog selects the package. Retrying it must preserve the original
      // trust anchor and manifest URL even in automatic download mode.
      const response = await fetch().catch(async (error: unknown) => {
        const { code } = resolveFailure(error);
        if (!current() || (code !== "network" && code !== "timeout")) throw error;
        if (!background) setStatusMessage("获取版本清单中断，正在重试当前线路…", statusScope ? { scope: statusScope } : undefined);
        await new Promise(resolve => setTimeout(resolve, 350));
        if (!current()) throw error;
        return fetch();
      });
      if (!current()) return superseded;
      const manifest = projectCatalog(response);
      catalogKey.current = activeSourceKey;
      fetchedCatalogRef.current = manifest;
      setFetchedCatalog(manifest);
      const now = Date.now();
      setCheckedAt(now);
      saveCachedCatalogManifest(source.id, manifest, source, now);
      const catalogCache = await refreshCachedArtifacts();
      if (!current()) return superseded;
      if (background) return { manifest, terminalFailure: false };
      if (!statusScope) {
        const summary = evaluateAllClientUpdates(scan, manifest, hostPlatform, {
          installModes: installModes(targetsRef.current),
          managedInstalls,
          cachedArtifacts: catalogCache,
        });
        // Notices outlive a privacy toggle, so never persist a private source label here.
        const srcTag = `（${downloadSourceLabel(source, true)}）`;
        const clientsWithoutUpdates = Object.values(summary.byClient).filter((item) =>
          hasNoClientUpdate(item.status),
        );
        const notices = Object.values(summary.byClient)
          .filter(item => item.decision.note && (item.remoteEntry?.appVersion || item.remoteEntry?.packageVersion ||
            scan?.clientVersions?.some(row => row.app === item.client)))
          .map(item => item.displayName + " · " + item.decision.note);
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
        } else if (notices.length > 0) {
          setStatusMessage(notices.join(" "));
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
      if (!background) setStatusMessage(
        formatFailureBanner("获取安装包列表失败", err),
        statusScope ? { scope: statusScope } : undefined,
      );
      // A cancellation or failed integrity check is terminal, even when a cache exists.
      const terminalFailure = code !== "network" && code !== "timeout";
      return { manifest: null, terminalFailure };
    }
  }

  // A fresh snapshot is sufficient for display. Refresh stale metadata once for
  // all clients, never replacing a manual check or an in-flight install.
  const backgroundFetch = useRef(fetchCatalogManifestInternal);
  backgroundFetch.current = fetchCatalogManifestInternal;
  useEffect(() => {
    const source = activeDownloadSource;
    if (!scan || !source || !checkedAt || deps.deferBackground || !fetchedCatalog) return;
    let done = false;
    let scheduledAt = fetchSeq.current;
    let timer: number;
    const check = async () => {
      if (done || deferBackground.current || catalogKey.current !== activeSourceKey) return;
      // If a manual operation started while this timer was pending, let it finish.
      if (scheduledAt === fetchSeq.current && !installFetch.current) {
        const result = await backgroundFetch.current(source, undefined, "background");
        if (result.manifest) return;
      }
      scheduledAt = fetchSeq.current;
      if (!done) timer = window.setTimeout(check, 15 * 60 * 1000);
    };
    timer = window.setTimeout(check, Math.max(0, checkedAt + CATALOG_TTL_MS - Date.now()));
    return () => { done = true; window.clearTimeout(timer); };
  }, [checkedAt, activeSourceKey, fetchedCatalog, Boolean(scan), deps.deferBackground]);

  async function handleCheckClientUpdates(client?: ClientKey) {
    if (!activeDownloadSource) return;
    setConfirmedUpToDateShas({});
    const { manifest } = await fetchCatalogManifestInternal(activeDownloadSource, client);
    if (!client || !manifest || installationKey(scan, client) !== installationKey(latestScan.current, client)) return;
    const info = evaluateAllClientUpdates(scan, manifest, hostPlatform, {
      installModes: installModes(targetsRef.current), managedInstalls, cachedArtifacts: cacheSnapshot.current,
    }).byClient[client];
    const active = activeInstallation(scan, client);
    const result = info.decision.note ?? (info.status === "update-available" ? (info.latestVersion ? "可更新至 v" + info.latestVersion : "有更新，安装前将核对包版本")
      : info.status === "version-mismatch" ? info.versionNote
      : hasNoClientUpdate(info.status) ? NO_UPDATE_LABEL : "暂无可用的更新包");
    setStatusMessage([info.displayName, active?.label, result].filter(Boolean).join(" · "), { scope: client });
  }

  // Concurrent one-click actions share the same verification. A manual refresh
  // supersedes the entire group, including any delayed error.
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
    return !entry || Boolean(findCatalogEntry(active, entry));
  }

  return {
    // A previous build may have persisted only the latest version. Refresh
    // that snapshot once when the user first opens the version picker.
    lastCheckedAt: checkedAt,
    catalogFromDisk: Boolean(fetchedCatalog && !checkedAt),
    autoRoute: !selectedSourceId && activeDownloadSource?.kind !== "custom",
    preferDirectMsix: !selectedSourceId && activeDownloadSource?.kind === "builtin",
    catalogChoices,
    chooseCatalogArtifact,
    catalogTargets,
    confirmCatalogTarget,
    clearCatalogTarget,
    targetsRef,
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
