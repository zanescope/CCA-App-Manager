import { useCallback, useEffect, useRef, useState } from "react";
import { useFlavor } from "../../app/FlavorContext";
import { activeInstallation } from "./activeInstallation";
import {
  DEFAULT_REPO_I18N_PACKS_MANIFEST_URL,
  resolveGitHubRoute,
  resolveInitialGitHubMirrorPrefix,
} from "./catalogSources";
import { evaluateAllClientUpdates } from "./clientUpdates";
import type { ClientKey } from "../localization/clientMetadata";
import type { StatusNoticeOptions } from "../../app/useWorkbench";
import { useClientCompatibility } from "./useClientCompatibility";
import {
  AllAppsScanReport,
  type ClaudeProtocolApplyResult,
  ConfigHealthReport,
  ManagedInstallRecord,
  getConfigHealth,
  listManagedInstallations,
  scanAllApps,
} from "../../shared/ipc";
import { formatFailureBanner } from "../../shared/errorCopy";
import { useArtifactInstall } from "./useArtifactInstall";
import { useCleanupActions } from "./useCleanupActions";
import { useInstallerCatalog } from "./useInstallerCatalog";
import { useProcessPromptQueue } from "./useProcessPromptQueue";
import { useScopedBusy } from "./useScopedBusy";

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

interface LifecycleDependencies {
  onStatus: (message: string, options?: StatusNoticeOptions) => void;
  getStatusGeneration: () => number;
  clearOwnedStatus: (expected: string) => void;
  refreshAuditLogs: (isCurrent: () => boolean, reportErrorInline?: boolean) => Promise<void>;
}

export function useLifecycle({
  onStatus: setStatusMessage,
  getStatusGeneration,
  clearOwnedStatus,
  refreshAuditLogs,
}: LifecycleDependencies) {
  const [{ scan, generation: reportGeneration }, setScan] = useState<{
    scan: AllAppsScanReport | null;
    generation: number;
  }>({ scan: null, generation: 0 });
  const [managedInstalls, setManagedInstalls] = useState<ManagedInstallRecord[]>([]);
  const [configHealth, setConfigHealth] = useState<ConfigHealthReport | null>(null);
  const [scanning, setScanning] = useState(false);
  const [versionPickerOpen, setVersionPickerOpen] = useState(false);
  const [acceptUnverifiedUpgrade, setAcceptUnverifiedUpgrade] = useState(false);
  const { beginBusy, endBusy, globalBusy, busyByClient, busyAction, isClientBusy } = useScopedBusy();
  const {
    runningProcessPrompt,
    maybePromptProcessClose,
    dismissRunningProcessPrompt,
    confirmCloseAndContinue,
  } = useProcessPromptQueue({
    beginBusy,
    endBusy,
    setStatusMessage,
    refreshAuditLogs,
  });

  const { flavor } = useFlavor();
  const compatibilityMirrorRef = useRef<string | null>(resolveInitialGitHubMirrorPrefix(flavor));
  const lastRefreshError = useRef<string | null>(null);
  const scanGeneration = useRef(0);
  const [compatibilityGeneration, setCompatibilityGeneration] = useState(0);
  const compatibility = useClientCompatibility(
    compatibilityGeneration,
    scanning || busyAction || Boolean(runningProcessPrompt),
    async () => {
      await refreshAndRead(false, false);
    },
    () => compatibilityMirrorRef.current,
  );

  const onCatalogInvalidated = useCallback(() => setAcceptUnverifiedUpgrade(false), []);
  const catalog = useInstallerCatalog({
    scan,
    managedInstalls,
    deferBackground: scanning || busyAction || Boolean(runningProcessPrompt) || compatibility.pending,
    catalogUrl: compatibility.report?.catalogUrl,
    catalogSha256: compatibility.report?.catalogSha256,
    onCatalogInvalidated,
    setStatusMessage,
    refreshAuditLogs,
  });
  compatibilityMirrorRef.current = resolveGitHubRoute(
    DEFAULT_REPO_I18N_PACKS_MANIFEST_URL,
    catalog.activeDownloadSource,
    false,
    { autoRoute: catalog.autoRoute, allSources: catalog.allDownloadSources },
  ).mirrorPrefix;

  async function refreshAll(manual = false) {
    await refreshAndRead(manual);
  }

  function applyClaudeSnapshot(result: ClaudeProtocolApplyResult): boolean {
    // The callback captures the report displayed when the switch began. A concurrent
    // refresh may have discovered a different installation while IPC was in flight.
    if (
      !scan ||
      scanning ||
      scan.backupCheckPending ||
      reportGeneration !== scanGeneration.current
    ) {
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
        clientVersions: [
          ...(scan.clientVersions ?? []).filter(entry => entry.app !== "claude"),
          ...(snapshot.clientVersions ?? []).filter(entry => entry.app === "claude"),
        ],
        capabilities: [
          ...(scan.capabilities ?? []).filter(entry => entry.app !== "claude"),
          ...(snapshot.capability ? [snapshot.capability] : []),
        ],
        claude,
        claudeInstallOptions: snapshot.claudeInstallOptions,
        claudeMsixPackageVersion: snapshot.claudeMsixPackageVersion,
        claudeMsixAppVersion: snapshot.claudeMsixAppVersion,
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
          refreshAuditLogs: () => refreshAuditLogs(() => scanGeneration.current === generation, false),
          setScan: (report, complete) => {
            if (scanGeneration.current === generation) {
              refreshedScan = report;
              setScan({ scan: report, generation });
              if (reconcile) {
                const ready =
                  complete &&
                  report &&
                  !report.backupCheckPending &&
                  report.os !== "browser-preview";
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
      if (scanGeneration.current === generation) await catalog.refreshCachedArtifacts(refreshedScan);
    } finally {
      if (scanGeneration.current === generation) setScanning(false);
    }
    return scanGeneration.current === generation ? refreshedScan : null;
  }

  useEffect(() => {
    void refreshAll();
    return () => {
      scanGeneration.current += 1;
      catalog.cacheGeneration.current += 1;
    };
  }, []);

  const cleanup = useCleanupActions({
    linux: scan?.os === "linux",
    managedInstalls,
    beginBusy,
    endBusy,
    isClientBusy,
    setStatusMessage,
    refreshAll,
    maybePromptProcessClose,
  });

  const installer = useArtifactInstall({
    scan,
    managedInstalls,
    compatibilityReport: compatibility.report,
    compatibilityPending: compatibility.pending,
    compatibilityError: compatibility.error,
    catalog,
    acceptUnverifiedUpgrade,
    setAcceptUnverifiedUpgrade,
    beginBusy,
    endBusy,
    setStatusMessage,
    refreshAll,
    refreshAuditLogs,
    closeUninstallPreview: cleanup.handleCloseUninstallPreview,
    maybePromptProcessClose,
  });

  const replacing = useRef(new Set<ClientKey>());
  async function runReplacement(client: ClientKey, action: () => Promise<void>) {
    if (replacing.current.has(client) || isClientBusy(client) || scanning || scan?.backupCheckPending) return;
    replacing.current.add(client);
    beginBusy(client);
    try {
      await action();
    } finally {
      replacing.current.delete(client);
      endBusy(client);
    }
  }

  return {
    scan,
    runReplacement,
    maybePromptProcessClose,
    compatibility,
    managedInstalls,
    configHealth,
    scanning,
    busyAction,
    globalBusy,
    busyByClient,
    isClientBusy,
    ...installer,
    setVersionPickerOpen,
    downloadTasks: { ...installer.downloadTasks, scan, isClientBusy, scanning, versionPickerOpen },
    acceptUnverifiedUpgrade,
    ...cleanup,
    fetchedCatalog: catalog.fetchedCatalog,
    catalogFromDisk: catalog.catalogFromDisk,
    lastCheckedAt: catalog.lastCheckedAt,
    autoRoute: catalog.autoRoute,
    preferDirectMsix: catalog.preferDirectMsix,
    catalogChoices: catalog.catalogChoices,
    chooseCatalogArtifact: catalog.chooseCatalogArtifact,
    catalogTargets: catalog.catalogTargets,
    confirmCatalogTarget: catalog.confirmCatalogTarget,
    clearCatalogTarget: catalog.clearCatalogTarget,
    cachedArtifacts: catalog.cachedArtifacts,
    cachedUpdatesByClient: catalog.cachedUpdatesByClient,
    isCatalogArtifactCached: catalog.isCatalogArtifactCached,
    downloadedArtifacts: catalog.downloadedArtifacts,
    allDownloadSources: catalog.allDownloadSources,
    activeDownloadSource: catalog.activeDownloadSource,
    hostPlatform: catalog.hostPlatform,
    clientUpdates: catalog.clientUpdates,
    selectDownloadSource: catalog.selectDownloadSource,
    addCustomDownloadSource: catalog.addCustomDownloadSource,
    removeCustomDownloadSource: catalog.removeCustomDownloadSource,
    async handleCheckClientUpdates(client?: ClientKey) {
      const active = client && activeInstallation(scan, client);
      if (client !== "claude" || !active || active.channel === "system") {
        return catalog.handleCheckClientUpdates(client);
      }
      const next = await refreshAndRead(false);
      if (!next || activeInstallation(next, client)?.installRoot !== active.installRoot) return;
      const info = evaluateAllClientUpdates(next, null, catalog.hostPlatform).byClient.claude;
      const message = info.status === "update-available" ? "可从本机商店版同步至 v" + info.latestVersion
        : info.latestVersion && info.status !== "unknown-local-version" ? "暂无更新" : info.versionNote;
      setStatusMessage([active.label, message].join(" · "), { scope: client });
    },
    refreshAll,
    applyClaudeSnapshot,
    runningProcessPrompt,
    confirmCloseAndContinue,
    dismissRunningProcessPrompt,
  };
}

export type LifecycleController = ReturnType<typeof useLifecycle>;
