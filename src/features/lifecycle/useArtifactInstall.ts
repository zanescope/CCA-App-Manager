import { useCallback, useEffect, useRef, useState } from "react";
import type { StatusNoticeOptions } from "../../app/useWorkbench";
import {
  AllAppsScanReport,
  CatalogArtifactSummary,
  CatalogDownloadResult,
  CodexArchiveInstallResult,
  CompatibilityReport,
  ManagedInstallRecord,
  type VerifiedInstallerLaunchResult,
  importLocalCodexArchive,
  launchVerifiedInstaller,
  prepareClaudePortableCopy,
  syncClaudePortableFromStore,
  prepareCodexPortableCopy,
  revealDownloadedArtifact,
  upgradeCodexMsixStore,
} from "../../shared/ipc";
import { formatFailureBanner } from "../../shared/errorCopy";
import {
  CLIENT_DISPLAY_NAMES,
  codexLanguageWarning,
  currentCompatibility,
  isClientLocalized,
  isMacOs,
  type ClientKey,
} from "../localization/clientMetadata";
import { SHA256_RE, catalogItemKey, catalogSourceKey } from "./catalogSources";
import {
  catalogInstallActions,
  clientKeyForAppId,
  compareVersions,
  clientInstallations,
  claudePortableDecision,
  defaultInstallMode,
  evaluateCatalogEntry,
  type CatalogInstallMode,
  findCatalogEntry,
  findCachedCatalogArtifact,
  hasNoClientUpdate,
  isCurrentHostPlatform,
  matchesCatalogDownload,
  catalogVersions,
  verifiedActualCodexInstall,
  VERSION_MISMATCH_LABEL,
  NO_UPDATE_LABEL,
  normalizePathForCompare,
  catalogDelivery,
  selectClientCatalogEntry,
  supportsInstallMode,
} from "./clientUpdates";
import type { InstallerCatalogState } from "./useInstallerCatalog";
import { activeInstallation, installationKey, installRestriction } from "./activeInstallation";
import { useDownloadTasks, nodeKey, type DownloadTask } from "./useDownloadTasks";
import { useClaudeRuntime } from "./useClaudeRuntime";
import type { ProcessClosePromptParams } from "./useProcessPromptQueue";
import type { BusyScope } from "./useScopedBusy";

export function useArtifactInstall(deps: {
  scan: AllAppsScanReport | null;
  managedInstalls: ManagedInstallRecord[];
  compatibilityReport: CompatibilityReport | null;
  compatibilityPending: boolean;
  compatibilityError: string | null;
  catalog: InstallerCatalogState;
  acceptUnverifiedUpgrade: boolean;
  setAcceptUnverifiedUpgrade: (value: boolean) => void;
  beginBusy: (scope: BusyScope) => void;
  endBusy: (scope: BusyScope) => void;
  setStatusMessage: (message: string, options?: StatusNoticeOptions) => void;
  refreshAll: (manual?: boolean) => Promise<void>;
  refreshAuditLogs: (isCurrent: () => boolean) => Promise<void>;
  closeUninstallPreview: (client: ClientKey) => void;
  maybePromptProcessClose: (err: unknown, params: ProcessClosePromptParams) => boolean;
}) {
  const {
    scan,
    managedInstalls,
    compatibilityReport,
    compatibilityPending,
    compatibilityError,
    catalog,
    acceptUnverifiedUpgrade,
    setAcceptUnverifiedUpgrade,
    beginBusy,
    endBusy,
    setStatusMessage,
    refreshAll,
    refreshAuditLogs,
    closeUninstallPreview,
    maybePromptProcessClose,
  } = deps;

  const runtime = useClaudeRuntime(deps);
  const tasks = useDownloadTasks(setStatusMessage);
  // A scan can finish during manifest verification, transfer, or a process
  // prompt. Always apply the version gate to the latest available scan.
  const latest = useRef({ scan, managedInstalls, catalog });
  latest.current = { scan, managedInstalls, catalog };
  function unchanged(client: ClientKey) {
    return installationKey(scan, client) === installationKey(latest.current.scan, client);
  }
  function selectedRoot(client: ClientKey, mode: CatalogInstallMode) {
    const active = activeInstallation(scan, client);
    return active?.channel === mode ? active.installRoot : undefined;
  }
  function currentEntryStatus(entry: CatalogArtifactSummary, downloaded?: CatalogDownloadResult, mode?: CatalogInstallMode) {
    const current = latest.current;
    const key = catalogItemKey(entry.id, entry.version, entry.platform);
    const info = evaluateCatalogEntry(entry, current.scan, {
      managedInstalls: current.managedInstalls,
      confirmedUpToDateShas: current.catalog.confirmedUpToDateShas,
      cachedArtifacts: current.catalog.cacheSnapshot.current,
    }, downloaded ?? current.catalog.downloadedArtifacts[key], mode);
    if (info && !info.decision.canAutoInstall &&
        (info.status === "not-installed" || info.status === "update-available")) return "unknown-local-version";
    return info?.status;
  }
  const [archivePath, setArchivePath] = useState("");
  const [destRoot, setDestRoot] = useState("");
  const [expectedSha256, setExpectedSha256] = useState("");
  // A file drop can replace the draft while the process prompt is open.
  const manualImportGeneration = useRef(0);
  // Before native preferences are known, never opt a user into an automatic
  // write. A manual archive import has its own explicit, one-off choice.
  const [manualRelocalize, setAutoRelocalize] = useState<boolean | null>(null);
  const autoRestore = compatibilityReport?.autoRestore;
  useEffect(() => {
    if (autoRestore === false) setAutoRelocalize(null);
  }, [autoRestore]);
  const canRestore = autoRestore === true && !compatibilityPending && !compatibilityError &&
    (!compatibilityReport?.configured || compatibilityReport.revision > 0);
  const autoRelocalize = manualRelocalize ?? canRestore;
  const codexStatus = currentCompatibility("codex", scan, compatibilityReport);
  const restoreCodexOnUpgrade = canRestore && (
    codexStatus?.localization === "installed" || codexStatus?.localization === "restored" ||
    (codexStatus?.localization === "deferred" && Boolean(codexStatus.preferredLocale))
  );
  const handoff = useRef({ autoRelocalize, manualRelocalize, restoreCodexOnUpgrade, codexStatus });
  handoff.current = { autoRelocalize, manualRelocalize, restoreCodexOnUpgrade, codexStatus };
  const [lastInstallResult, setLastInstallResult] = useState<CodexArchiveInstallResult | null>(
    null,
  );

  async function preparePortable(client: "codex" | "claude", sourceRoot: string | null) {
    if (!sourceRoot) return;
    const name = CLIENT_DISPLAY_NAMES[client];
    const prepare = client === "codex" ? prepareCodexPortableCopy : prepareClaudePortableCopy;
    const failurePrefix = `准备 ${name} 运行目录失败`;
    const execute = async () => {
      const report = await prepare(sourceRoot);
      const application = client === "codex" ? report.appVersion :
        "applicationVersion" in report ? report.applicationVersion : null;
      if (client === "claude" && application) runtime.afterInstall(application, true, "portable");
      const label = application ? "v" + application : "应用版本待核实";
      setStatusMessage(`已准备 ${name} 本地运行目录（${label}）。`, { scope: client });
      await refreshAll();
    };
    beginBusy(client);
    try {
      await execute();
    } catch (err) {
      if (
        !maybePromptProcessClose(err, {
          client,
          installRoot: sourceRoot,
          actionLabel: "安装",
          failurePrefix,
          busyKey: `${client}:${name}PortableClone`,
          retry: execute,
        })
      ) {
        setStatusMessage(formatFailureBanner(failurePrefix, err), { scope: client });
      }
    } finally {
      endBusy(client);
    }
  }

  async function handleClaudePortableUpdate(expectedVersion: string, confirmPackageRevision = false) {
    const initial = claudePortableDecision(scan);
    const current = () => {
      const next = claudePortableDecision(latest.current.scan);
      return unchanged("claude") && !installRestriction(scan, "claude", "portable") &&
        initial.kind === (confirmPackageRevision ? "package-revision" : "upgrade") &&
        next.kind === initial.kind && next.targetAppVersion === expectedVersion &&
        initial.targetPackageVersion === next.targetPackageVersion &&
        initial.sourcePackageVersion === next.sourcePackageVersion &&
        initial.localAppVersion === next.localAppVersion;
    };
    const execute = async () => {
      if (!current()) return;
      const root = selectedRoot("claude", "portable");
      // Original reports normalize the Store package number for display.
      // Only per-instance, four-part identity evidence can pin a sync.
      const rawPackage = scan?.clientVersions?.some(item => item.app === "claude") &&
        initial.targetPackageVersion?.split(".").length === 4 ? initial.targetPackageVersion : undefined;
      const message = rawPackage || confirmPackageRevision
        ? await syncClaudePortableFromStore(expectedVersion, root, rawPackage, confirmPackageRevision)
        : await syncClaudePortableFromStore(expectedVersion, ...(root ? [root] : []));
      runtime.afterInstall(expectedVersion, true, "portable");
      await refreshAll(true);
      setStatusMessage(message, { scope: "claude", persist: true });
    };
    beginBusy("claude");
    try {
      await execute();
    } catch (err) {
      const failurePrefix = "更新 Claude 便携副本失败";
      if (!maybePromptProcessClose(err, {
        client: "claude", installRoot: clientInstallations("claude", scan).portable?.root ?? null,
        actionLabel: "更新", failurePrefix, busyKey: "claude:ClaudePortableClone",
        retry: execute, isCurrent: current,
      })) setStatusMessage(formatFailureBanner(failurePrefix, err), { scope: "claude" });
    } finally {
      endBusy("claude");
    }
  }

  // Legacy in-place updates must use the active copy, never a manual form draft.
  function catalogPortableDestination(): string | undefined | null {
    const active = clientInstallations("codex", scan).portable?.root;
    const portable = managedInstalls.filter(
      (rec) => clientKeyForAppId(rec.appId) === "codex" && rec.installMethod === "portable-zip",
    );
    if (active) {
      const activeKey = normalizePathForCompare(active);
      return (
        portable.find((rec) => normalizePathForCompare(rec.installRoot) === activeKey)
          ?.installRoot ?? active
      );
    }
    if (portable.length > 1) {
      setStatusMessage("检测到多个便携副本，请从本地导入选择目标目录。", { level: "warning" });
      return null;
    }
    return portable[0]?.installRoot;
  }

  async function applyPortableArchive(params: {
    archivePath: string;
    destRoot?: string;
    expectedSha256?: string;
    acceptUnverifiedUpgrade?: boolean;
    manualImport?: boolean;
    expectedInstallRoot?: string;
    catalogVersion?: string;
  }) {
    const { manualImport, ...archive } = params;
    const choice = handoff.current;
    const restore = manualImport ? choice.autoRelocalize : choice.restoreCodexOnUpgrade;
    const res = await importLocalCodexArchive({
      ...archive,
      autoRelocalize: restore,
      // A paused/failed preference lookup is never an explicit opt-out.
      deferRelocalize: !restore && !(manualImport && choice.manualRelocalize === false),
      locale: choice.codexStatus?.preferredLocale,
      acceptUnverifiedUpgrade: archive.acceptUnverifiedUpgrade ?? false,
    });
    setLastInstallResult(res);
    if (manualImport) setAutoRelocalize(null);
    closeUninstallPreview("codex");
    await refreshAll(true);
    const warning =
      res.relocalizeStatus === "skipped-incompatible-client" ||
      res.relocalizeStatus === "awaiting-baseline-confirmation" ||
      Boolean(codexLanguageWarning(res.localizeResult));
    setStatusMessage(res.relocalizeDetail, {
      persist: true,
      level: warning ? "warning" : "info",
      scope: "codex",
    });
  }

  async function handleImportCodexArchive(override?: {
    archivePath: string;
    expectedSha256?: string;
  }) {
    const generation = ++manualImportGeneration.current;
    const current = override
      ? catalog.currentDownloadAction()
      : () => generation === manualImportGeneration.current;
    const destination = override ? catalogPortableDestination() : destRoot.trim() || undefined;
    if (destination === null) return;
    const effectivePath = (override?.archivePath ?? archivePath).trim();
    const effectiveSha = (override ? (override.expectedSha256 ?? "") : expectedSha256).trim();
    const allowThisArchive = !override && acceptUnverifiedUpgrade && SHA256_RE.test(effectiveSha);
    setAcceptUnverifiedUpgrade(false);
    if (!effectivePath) {
      setStatusMessage("请先填写本地 Codex 安装包（.zip 或 .msix）路径。", { scope: "codex" });
      return;
    }
    const execute = async () => {
      if (!current()) return;
      await applyPortableArchive({
        archivePath: effectivePath,
        destRoot: destination,
        expectedSha256: effectiveSha || undefined,
        acceptUnverifiedUpgrade: allowThisArchive,
        manualImport: !override,
      });
    };
    beginBusy("codex");
    try {
      await execute();
    } catch (err) {
      if (!current()) return;
      if (
        maybePromptProcessClose(err, {
          client: "codex",
          installRoot: destination ?? null,
          actionLabel: scan?.codex.detected ? "更新" : "安装",
          failurePrefix: "导入并安装 Codex 失败",
          isCurrent: current,
          cancelMessage: override ? undefined : "导入设置已变更，已取消本次导入，请重新确认安装包。",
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

  async function handleDownloadCatalogArtifact(params: {
    catalog: string;
    manifestSha256: string;
    appId: string;
    version: string;
    platform: string;
    selectedSourceUrl?: string | null;
    mirrorPrefix?: string | null;
    manualNode?: boolean;
  }) {
    const entry = catalog.fetchedCatalogRef.current?.apps.find(
      (item) => item.id === params.appId && item.version === params.version && item.platform === params.platform,
    );
    if (!catalog.activeDownloadSource || !entry || !catalog.isCurrentCatalog(params, entry)) return;
    const sourceGen = catalog.sourceGeneration.current;
    const current = () =>
      sourceGen === catalog.sourceGeneration.current && catalog.isCurrentCatalog(params, entry);
    const client = clientKeyForAppId(params.appId);
    const scope: BusyScope = client ?? "global";
    const noticeOpts = client ? { scope: client } : undefined;
    beginBusy(scope);
    try {
      const { manualNode, ...request } = params;
      const result = await tasks.track({
        sourceId: catalog.activeDownloadSource.id, manualNode,
      }, entry, { ...request, exportToDownloads: true },
        catalog.autoRoute && !manualNode, catalog.allDownloadSources, current,
        message => setStatusMessage(message, noticeOpts));
      if (!result || !current()) return;
      if (!matchesCatalogDownload(entry, result)) {
        throw new Error("下载结果与所选清单条目不一致，请重新拉取清单。");
      }
      const key = catalogItemKey(result.appId, result.version, result.platform);
      catalog.setDownloadedArtifacts((prev) => ({ ...prev, [key]: result }));
      void catalog.refreshCachedArtifacts();
      const actual = catalogVersions(entry, findCachedCatalogArtifact(entry, catalog.cacheSnapshot.current), result).mismatch;
      if (actual) {
        const label = actual === result.msixPackageVersion ? "MSIX 包" : "应用版本";
        setStatusMessage(`已下载，实测${label} v${actual}。${VERSION_MISMATCH_LABEL}。`, { ...noticeOpts, level: "warning" });
      } else {
        setStatusMessage(`已下载 ${result.fileName}。`, noticeOpts);
      }
      await refreshAuditLogs(current);
      if (current()) return result;
    } catch (err) {
      if (current()) setStatusMessage(formatFailureBanner("下载安装包失败", err), noticeOpts);
    } finally {
      endBusy(scope);
    }
  }

  async function installCodexOffline(
    current: () => boolean,
    entry: CatalogArtifactSummary,
    download: CatalogDownloadResult,
  ) {
    const upgrade = async () => {
      if (!current()) return;
      const res = await upgradeCodexMsixStore({
        archivePath: download.verifiedPath,
        expectedSha256: download.sha256,
        catalogVersion: entry.version,
        storeProductId: entry.systemProductId ?? null,
        expectedInstallRoot: selectedRoot("codex", "system"),
        syncPortableIfPresent: false,
        autoRelocalize: false,
        acceptUnverifiedUpgrade: false,
        openStoreOnFallback: false,
      });
      const alreadyUpToDate = res.method === "already-up-to-date";
      if (alreadyUpToDate && current()) {
        catalog.setConfirmedUpToDateShas((prev) => ({
          ...prev,
          codex: entry.sha256.toLowerCase(),
        }));
      }
      closeUninstallPreview("codex");
      await refreshAll(true);
      setStatusMessage(res.summary || NO_UPDATE_LABEL, {
        persist: true,
        level: res.mirrorSkippedReason ? "warning" : "info",
        scope: "codex",
      });
    };
    try {
      await upgrade();
    } catch (err) {
      if (!current()) return;
      if (
        maybePromptProcessClose(err, {
          client: "codex",
          installRoot: scan?.codexMsixInstallRoot ?? null,
          actionLabel: "离线安装",
          failurePrefix: "离线安装 Codex 失败",
          busyKey: "step1:Install:codex",
          isCurrent: current,
          retry: upgrade,
        })
      ) {
        return;
      }
      setStatusMessage(formatFailureBanner("离线安装 Codex 失败", err), { scope: "codex" });
    }
  }

  async function reportNativeInstall(
    result: VerifiedInstallerLaunchResult,
    wasLocalized: boolean,
    scope: StatusNoticeOptions,
  ) {
    const options = { persist: true, ...scope };
    const prepareRuntime = Boolean(result.expectedVersion && result.appId && clientKeyForAppId(result.appId) === "claude");
    if (result.status === "launched") {
      if (prepareRuntime) runtime.afterInstall(result.expectedVersion, true, "native");
      await refreshAuditLogs(() => true);
      const message = isMacOs(scan?.os)
        ? `已打开 ${result.fileName}，尚未确认安装。请${/\.dmg$/i.test(result.fileName) ? "按镜像中的说明将应用装入「应用程序」" : "按系统提示完成安装"}。点击「重新扫描」，选中本次安装的副本，再点击「确认安装」核对版本。`
        : `已打开安装程序 ${result.fileName}，安装完成后点击「重新扫描」即可。`;
      setStatusMessage(message, options);
      return;
    }
    await refreshAll(true);
    const note = result.portableSyncNote ? ` ${result.portableSyncNote}` : "";
    const confirmed =
      (result.status === "reconciled" || (result.status === "verified" && result.exitCode === 0)) &&
      result.observedVersion &&
      compareVersions(result.observedVersion, result.expectedVersion) === 0;
    if (!confirmed) {
      const code = result.exitCode == null ? "" : `（退出码 ${result.exitCode}）`;
      const version = result.observedVersion ? `，检测到 v${result.observedVersion}` : "";
      const reason = result.status === "failed" ? "安装程序执行失败" : "安装程序已退出";
      setStatusMessage(
        `${reason}${code}${version}，尚未确认目标版本 v${result.expectedVersion}，请稍后重新扫描。${note}`,
        {
          ...options,
          level: "warning",
        },
      );
      return;
    }
    if (prepareRuntime) runtime.afterInstall(result.expectedVersion, false, "native");
    const warning = result.portableSync === "failed" || result.relocalization === "failed";
    const next =
      wasLocalized &&
      !compatibilityReport?.autoRestore &&
      result.relocalization === "notRequested" &&
      !warning
        ? "可点击「一键汉化」重新汉化。"
        : "";
    const outcome =
      result.status === "reconciled" ? "已核实安装结果" : wasLocalized ? "已更新" : "安装完成";
    setStatusMessage(`${result.appId} v${result.observedVersion} ${outcome}。${next}${note}`, {
      ...options,
      level: warning ? "warning" : "info",
    });
  }

  async function handleInstallOrUpdateCatalogArtifact(params: {
    catalog: string;
    manifestSha256: string;
    entry: CatalogArtifactSummary;
    installMode?: "portable" | "system";
    selectedSourceUrl?: string | null;
    mirrorPrefix?: string | null;
    manualNode?: boolean;
  }) {
    if (!catalog.activeDownloadSource || !catalog.isCurrentCatalog(params, params.entry)) return;
    const sourceGen = catalog.sourceGeneration.current;
    const client = clientKeyForAppId(params.entry.id);
    const target = client && catalog.targetsRef.current[client];
    const stillCurrent = () =>
      sourceGen === catalog.sourceGeneration.current &&
      (!client || (unchanged(client) && JSON.stringify(catalog.targetsRef.current[client]) === JSON.stringify(target))) &&
      catalog.isCurrentCatalog(params, params.entry);
    const scope: BusyScope = client ?? "global";
    const scopeOpt = client ? { scope: client } : {};
    setAcceptUnverifiedUpgrade(false);
    beginBusy(scope);
    try {
      const mode = params.installMode ?? defaultInstallMode(params.entry);
      if (!stillCurrent()) return;
      const restriction = client && isCurrentHostPlatform(scan, params.entry.platform) &&
        installRestriction(scan, client, mode);
      if (restriction) {
        setStatusMessage(restriction, scopeOpt);
        return;
      }
      const targetStatus = currentEntryStatus(params.entry, undefined, mode);
      if (targetStatus === "version-mismatch") {
        setStatusMessage(VERSION_MISMATCH_LABEL, scopeOpt);
        return;
      }
      if (hasNoClientUpdate(targetStatus)) {
        setStatusMessage(targetStatus === "ahead"
          ? "本机已有较新版本。请使用「仅下载」保存所选安装包。"
          : NO_UPDATE_LABEL, scopeOpt);
        return;
      }
      // Inspection can enable a later action, never retroactive consent.
      const inspectOnly = targetStatus === "unknown-local-version";
      const portable = mode === "portable";
      const result = await tasks.track({
        sourceId: catalog.activeDownloadSource.id, manualNode: params.manualNode,
        ...(!inspectOnly && client && isCurrentHostPlatform(scan, params.entry.platform)
          ? { mode, installation: installationKey(scan, client) } : {}),
      }, params.entry, {
        catalog: params.catalog,
        manifestSha256: params.manifestSha256,
        appId: params.entry.id,
        version: params.entry.version,
        platform: params.entry.platform,
        selectedSourceUrl: params.selectedSourceUrl ?? null,
        mirrorPrefix: params.mirrorPrefix ?? null,
        exportToDownloads: true,
      }, catalog.autoRoute && !params.manualNode, catalog.allDownloadSources, stillCurrent,
        message => setStatusMessage(message, scopeOpt));
      if (!result || !stillCurrent()) return;
      if (!matchesCatalogDownload(params.entry, result)) {
        throw new Error("下载结果与所选清单条目不一致，请重新拉取清单。");
      }
      const key = catalogItemKey(result.appId, result.version, result.platform);
      catalog.setDownloadedArtifacts((prev) => ({ ...prev, [key]: result }));
      void catalog.refreshCachedArtifacts();

      if (!isCurrentHostPlatform(scan, result.platform)) {
        await refreshAuditLogs(() => true);
        setStatusMessage(
          `已下载跨平台安装包 ${result.fileName}，可打开所在目录复制到目标设备。`,
          {
            persist: true,
            ...scopeOpt,
          },
        );
        return;
      }

      // Honor the selected delivery mode, even if inspection of the downloaded
      // artifact allows fewer actions than the catalog originally advertised.
      const verifiedStatus = currentEntryStatus(params.entry, result, mode);
      if (verifiedStatus === "version-mismatch") {
        setStatusMessage(VERSION_MISMATCH_LABEL, { ...scopeOpt, level: "warning" });
        return;
      }
      if (hasNoClientUpdate(verifiedStatus)) {
        setStatusMessage("安装包已下载。该版本不高于当前版本，已停止安装。", scopeOpt);
        return;
      }
      const actions = catalogInstallActions(params.entry, inspectOnly ? "unknown-local-version" : verifiedStatus, result);
      const installStillAllowed = () => {
        if (!stillCurrent()) return false;
        const status = currentEntryStatus(params.entry, result, mode);
        return status === "not-installed" || status === "update-available";
      };
      if (!portable && actions.store) {
        await installCodexOffline(installStillAllowed, params.entry, result);
        return;
      }
      if (portable && actions.portable) {
        const expectedInstallRoot = selectedRoot("codex", "portable");
        const destination = expectedInstallRoot ?? (params.installMode === "portable" ? undefined : catalogPortableDestination());
        if (destination === null) return;
        const applyCodexArchive = async () => {
          if (!installStillAllowed()) return;
          await applyPortableArchive({
            archivePath: result.verifiedPath,
            destRoot: destination,
            expectedInstallRoot,
            expectedSha256: result.sha256,
            catalogVersion: params.entry.version,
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
              isCurrent: installStillAllowed,
              retry: applyCodexArchive,
            })
          ) {
            return;
          }
          throw err;
        }
        return;
      }

      if (client && actions.native && !portable) {
        const wasLocalized = isClientLocalized(client, scan);
        const runInstaller = async (processReview?: string) => {
          if (!installStillAllowed()) return;
          const root = selectedRoot(client, "system");
          const launch = await launchVerifiedInstaller(
            result.appId,
            result.fileName,
            result.sha256,
            ...(root ? (processReview ? [root, processReview] : [root]) : []),
          );
          await reportNativeInstall(launch, wasLocalized, scopeOpt);
        };
        try {
          await runInstaller();
        } catch (err) {
          if (
            client &&
            maybePromptProcessClose(err, {
              client,
              installRoot: clientInstallations(client, scan).system?.root ?? null,
              actionLabel: targetStatus === "update-available" ? "更新" : "安装",
              isCurrent: installStillAllowed,
              allowProcessReview: Boolean(selectedRoot(client, "system")),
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
      if (!stillCurrent()) return;
      const manual = client === "codex" && result.platform.startsWith("windows-")
        ? inspectOnly || verifiedStatus === "unknown-local-version" ? "请核对应用和安装包版本后重新选择操作。"
        : `该文件不支持所选的${portable ? "便携安装" : "官方离线安装"}，请重新选择安装包或下载源。`
        : isMacOs(scan?.os) && client && /\.zip$/i.test(result.fileName)
          ? "请核对发布者，在访达中解压并将 .app 拖入「应用程序」手动安装，然后点击「重新扫描」。"
          : "当前平台、来源或版本条件不支持自动安装，请核对后再手动安装。";
      setStatusMessage(`已下载 ${result.fileName}。${manual}`, {
        level: "warning",
        persist: true,
        ...scopeOpt,
      });
    } catch (err) {
      if (!stillCurrent()) return;
      setStatusMessage(
        formatFailureBanner("下载并安装失败", err),
        client ? { scope: client } : undefined,
      );
    } finally {
      endBusy(scope);
    }
  }

  async function handleInstallActualCodexArtifact(params: {
    catalog: string;
    manifestSha256: string;
    entry: CatalogArtifactSummary;
    actualVersion: string;
    installMode?: "portable" | "system";
    selectedSourceUrl?: string | null;
    mirrorPrefix?: string | null;
    manualNode?: boolean;
  }) {
    if (!catalog.activeDownloadSource || !catalog.isCurrentCatalog(params, params.entry)) return;
    const sourceGen = catalog.sourceGeneration.current;
    const stillCurrent = () =>
      sourceGen === catalog.sourceGeneration.current &&
      unchanged("codex") &&
      catalog.isCurrentCatalog(params, params.entry);
    const scopeOpt = { scope: "codex" as const };
    setAcceptUnverifiedUpgrade(false);
    beginBusy("codex");
    try {
      const mode = params.installMode ?? defaultInstallMode(params.entry);
      if (!stillCurrent()) return;
      const restriction = isCurrentHostPlatform(scan, params.entry.platform) &&
        installRestriction(scan, "codex", mode);
      if (restriction) {
        setStatusMessage(restriction, scopeOpt);
        return;
      }
      const result = await tasks.track(
        {
          sourceId: catalog.activeDownloadSource.id,
          manualNode: params.manualNode,
          mode,
          installation: installationKey(scan, "codex"),
        },
        params.entry,
        {
          catalog: params.catalog,
          manifestSha256: params.manifestSha256,
          appId: params.entry.id,
          version: params.entry.version,
          platform: params.entry.platform,
          selectedSourceUrl: params.selectedSourceUrl ?? null,
          mirrorPrefix: params.mirrorPrefix ?? null,
          exportToDownloads: true,
        },
        catalog.autoRoute && !params.manualNode,
        catalog.allDownloadSources,
        stillCurrent,
        (message) => setStatusMessage(message, scopeOpt),
      );
      if (!result || !stillCurrent()) return;
      if (!matchesCatalogDownload(params.entry, result)) {
        throw new Error("下载结果与所选清单条目不一致，请重新拉取清单。");
      }
      const key = catalogItemKey(result.appId, result.version, result.platform);
      catalog.setDownloadedArtifacts((prev) => ({ ...prev, [key]: result }));
      void catalog.refreshCachedArtifacts();

      const cached = findCachedCatalogArtifact(params.entry, latest.current.catalog.cacheSnapshot.current);
      const actual = verifiedActualCodexInstall(params.entry, latest.current.scan, mode, cached, result);
      if (!actual || actual.targetVersion !== params.actualVersion) {
        setStatusMessage("包内实测版本已变化或不高于本机版本，已停止安装。", {
          ...scopeOpt,
          level: "warning",
        });
        return;
      }
      const installStillAllowed = () => {
        if (!stillCurrent()) return false;
        const latestCached = findCachedCatalogArtifact(
          params.entry,
          latest.current.catalog.cacheSnapshot.current,
        );
        const rechecked = verifiedActualCodexInstall(
          params.entry,
          latest.current.scan,
          mode,
          latestCached,
          result,
        );
        return Boolean(rechecked && rechecked.targetVersion === params.actualVersion);
      };
      if (mode !== "portable") {
        await installCodexOffline(
          installStillAllowed,
          { ...params.entry, version: actual.targetVersion },
          result,
        );
        return;
      }
      const expectedInstallRoot = selectedRoot("codex", "portable");
      const destination =
        expectedInstallRoot ?? (params.installMode === "portable" ? undefined : catalogPortableDestination());
      if (destination === null) return;
      const applyCodexArchive = async () => {
        if (!installStillAllowed()) return;
        await applyPortableArchive({
          archivePath: result.verifiedPath,
          destRoot: destination,
          expectedInstallRoot,
          expectedSha256: result.sha256,
          catalogVersion: actual.targetVersion,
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
            failurePrefix: "按实测版本安装 Codex 失败",
            busyKey: "step1:Install:codex",
            isCurrent: installStillAllowed,
            retry: applyCodexArchive,
          })
        ) {
          return;
        }
        throw err;
      }
    } catch (err) {
      if (!stillCurrent()) return;
      setStatusMessage(formatFailureBanner("按实测版本安装 Codex 失败", err), scopeOpt);
    } finally {
      endBusy("codex");
    }
  }

  /**
   * One-click serial flow for Step 1:
   * fetch_catalog_manifest -> match host platform entry -> download_and_stage_catalog_artifact
   * -> Windows Codex offline MSIX / portable archive /
   *    Claude & Antigravity launch_verified_installer -> rescan -> persistent notice.
   */
  async function handleOneClickInstallClient(client: ClientKey) {
    const active = activeInstallation(scan, client);
    if (client === "claude" && active && active.channel !== "system") {
      const from = clientInstallations("claude", scan).store?.version;
      if (active.channel === "portable" && from && claudePortableDecision(scan).kind === "upgrade") {
        return handleClaudePortableUpdate(from);
      }
      setStatusMessage(active.channel === "store" ? "请在 Microsoft Store 检查 Claude 商店版更新。" :
        "本机没有更高版本的 Claude 商店版可用于同步。", { scope: client });
      return;
    }
    if (active?.ambiguousInstaller) {
      setStatusMessage(installRestriction(scan, client, "system")!, { scope: client });
      return;
    }
    const source = catalog.activeDownloadSource;
    if (!source) return;
    const target = catalog.targetsRef.current[client];
    if (target === null) {
      setStatusMessage("无法读取保存的目标版本，请重新选择。", { scope: client, level: "warning" });
      return;
    }
    const sourceGen = catalog.sourceGeneration.current;
    const saved = catalog.fetchedCatalogRef.current;
    const cachedManifest = catalog.catalogKey.current === catalogSourceKey(source) ? saved : null;
    beginBusy(client);
    try {
      const { manifest: freshManifest, terminalFailure } = await catalog.catalogForInstall(
        source,
        client,
      );
      if (terminalFailure || sourceGen !== catalog.sourceGeneration.current ||
          !unchanged(client) || JSON.stringify(catalog.targetsRef.current[client]) !== JSON.stringify(target)) return;
      const manifest = freshManifest ?? cachedManifest;
      if (!freshManifest && cachedManifest) {
        setStatusMessage("未能刷新所选线路，将使用上次校验过的清单。", {
          level: "warning",
          scope: client,
        });
      }
      if (!manifest) return;

      const mode = target?.installMode ?? (active?.channel === "portable" ? "portable" : active ? "system" : undefined);
      const entry = target
        ? findCatalogEntry(manifest, target)
        : selectClientCatalogEntry(client, manifest, catalog.hostPlatform, mode);
      if (target && (!entry || entry.platform !== latest.current.catalog.hostPlatform ||
          !currentEntryStatus(entry, undefined, target.installMode) || !supportsInstallMode(entry, target.installMode))) {
        setStatusMessage(`所选版本 ${target.version} 已不可用或安装包发生变化，请重新选择。`, {
          scope: client, level: "warning",
        });
        return;
      }
      if (!entry) {
        setStatusMessage(`当前线路暂无适配当前系统的 ${CLIENT_DISPLAY_NAMES[client]} 安装包，可切换线路重试。`, {
          scope: client,
        });
        return;
      }
      const delivery = catalogDelivery(entry, source.mirrorPrefix, catalog.preferDirectMsix);
      if (!delivery.selectedSourceUrl) {
        setStatusMessage(`当前线路缺少可用的 ${CLIENT_DISPLAY_NAMES[client]} 下载地址，请切换线路重试。`, {
          scope: client,
        });
        return;
      }
      await handleInstallOrUpdateCatalogArtifact({
        catalog: manifest.rawCatalog,
        manifestSha256: manifest.manifestSha256,
        entry,
        installMode: mode,
        ...delivery,
      });
    } finally {
      endBusy(client);
    }
  }

  function resumeRestriction(task: DownloadTask) {
    const client = clientKeyForAppId(task.id);
    if (!client || !scan || !task.mode) return;
    const restriction = installRestriction(scan, client, task.mode);
    if (restriction) return restriction;
    const entry = findCatalogEntry(catalog.fetchedCatalog, task);
    const status = entry && currentEntryStatus(entry, undefined, task.mode);
    if (status === "version-mismatch") return VERSION_MISMATCH_LABEL;
    if (status === "unknown-local-version") return "缺少可核对的版本信息，本次仅继续下载。";
    if (hasNoClientUpdate(status)) {
      return "本机已安装相同或更高版本，只能下载。";
    }
  }

  // The saved record identifies an artifact, never a trusted URL, path or authorization.
  async function resumeDownload(task: DownloadTask, downloadOnly: boolean, confirmedKey?: string) {
    const client = clientKeyForAppId(task.id);
    const source = catalog.activeDownloadSource;
    if (!client || !scan) return;
    if (!source) {
      setStatusMessage("签名目录尚未就绪，请稍后重试或在版本选择中切换线路。已保留下载进度。", { level: "warning" });
      return;
    }
    const mode = downloadOnly ? undefined : task.mode;
    const generation = catalog.sourceGeneration.current;
    const current = () => generation === catalog.sourceGeneration.current &&
      (!mode || (unchanged(client) && (confirmedKey ?? task.installation) === installationKey(scan, client)));
    if (!current()) return;
    beginBusy(client);
    try {
      const { manifest, terminalFailure } = await catalog.catalogForInstall(source, client);
      if (terminalFailure || !current()) return;
      const checked = manifest ?? (catalog.catalogKey.current === catalogSourceKey(source)
        ? catalog.fetchedCatalogRef.current : null);
      if (!checked) return;
      const entry = findCatalogEntry(checked, task);
      if (!entry || entry.sizeBytes !== task.sizeBytes) {
        setStatusMessage("原版本已失效或安装包已变化，请重新选择版本。已保留下载进度。", { scope: client, level: "warning" });
        return;
      }
      let node: string | undefined;
      if (task.node) {
        for (const candidate of entry.sources) {
          if (await nodeKey(candidate.url) === task.node) { node = candidate.url; break; }
        }
        if (!node) {
          setStatusMessage("原指定节点已不可用，请在版本选择中重新选择下载节点。", { scope: client, level: "warning" });
          return;
        }
      }
      if (!current()) return;
      const delivery = catalogDelivery(entry, source.mirrorPrefix, catalog.preferDirectMsix, node);
      const common = { catalog: checked.rawCatalog, manifestSha256: checked.manifestSha256,
        ...delivery, manualNode: Boolean(node) };
      const status = currentEntryStatus(entry, undefined, mode);
      if (mode && supportsInstallMode(entry, mode) && isCurrentHostPlatform(scan, entry.platform) &&
          !installRestriction(scan, client, mode) && (status === "not-installed" || status === "update-available")) {
        await handleInstallOrUpdateCatalogArtifact({ ...common, entry, installMode: mode });
      } else {
        if (mode) setStatusMessage("当前副本或版本不满足安装条件，本次仅继续下载。", { scope: client, level: "warning" });
        await handleDownloadCatalogArtifact({ ...common, appId: entry.id, version: entry.version, platform: entry.platform });
      }
    } finally { endBusy(client); }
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
    version: string;
    fileName: string;
    expectedSha256: string;
  }) {
    const client = clientKeyForAppId(params.appId);
    const manifest = catalog.fetchedCatalogRef.current;
    const entry = manifest?.apps.find((item) =>
      item.id === params.appId && item.version === params.version &&
      item.platform === catalog.hostPlatform && item.sha256.toLowerCase() === params.expectedSha256.toLowerCase(),
    );
    if (!client || !manifest || !entry) return;
    const scope: BusyScope = client;
    const noticeOpts = { scope: client };
    const downloaded = catalog.downloadedArtifacts[catalogItemKey(entry.id, entry.version, entry.platform)];
    const currentDownload = catalog.currentDownloadAction();
    const root = selectedRoot(client, "system");
    const current = () => currentDownload() && unchanged(client) && !installRestriction(scan, client, "system") &&
      catalogInstallActions(entry, currentEntryStatus(entry, downloaded), downloaded).native;
    if (!matchesCatalogDownload(entry, downloaded) || downloaded.fileName !== params.fileName ||
        !current()) {
      setStatusMessage("无法确认所选版本可直接安装，请重新选择安装包。", noticeOpts);
      return;
    }
    const execute = async (processReview?: string) => {
      if (!current()) return;
      const result = await launchVerifiedInstaller(
        params.appId,
        params.fileName,
        params.expectedSha256,
        ...(root ? (processReview ? [root, processReview] : [root]) : []),
      );
      await reportNativeInstall(result, isClientLocalized(client, scan), noticeOpts);
    };
    beginBusy(scope);
    try {
      await execute();
    } catch (err) {
      if (
        maybePromptProcessClose(err, {
          client,
          installRoot: clientInstallations(client, scan).system?.root ?? null,
          actionLabel: "安装",
          failurePrefix: "运行安装程序失败",
          allowProcessReview: Boolean(root),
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

  const handleSetArchivePath = useCallback(
    (value: string) => {
      manualImportGeneration.current++;
      setAcceptUnverifiedUpgrade(false);
      setArchivePath(value);
    },
    [setAcceptUnverifiedUpgrade],
  );

  const handleSetDestRoot = useCallback(
    (value: string) => {
      manualImportGeneration.current++;
      setAcceptUnverifiedUpgrade(false);
      setDestRoot(value);
    },
    [setAcceptUnverifiedUpgrade],
  );

  const handleSetExpectedSha256 = useCallback(
    (value: string) => {
      manualImportGeneration.current++;
      setAcceptUnverifiedUpgrade(false);
      setExpectedSha256(value);
    },
    [setAcceptUnverifiedUpgrade],
  );

  return {
    archivePath,
    setArchivePath: handleSetArchivePath,
    destRoot,
    setDestRoot: handleSetDestRoot,
    expectedSha256,
    setExpectedSha256: handleSetExpectedSha256,
    autoRelocalize,
    setAutoRelocalize: (value: boolean) => {
      manualImportGeneration.current++;
      setAutoRelocalize(value);
    },
    setAcceptUnverifiedUpgrade: (value: boolean) => {
      manualImportGeneration.current++;
      setAcceptUnverifiedUpgrade(value);
    },
    lastInstallResult,
    handleClaudeRuntime: runtime.handleClaudeRuntime,
    claudeRuntimeDialogOpen: runtime.claudeRuntimeDialogOpen,
    claudeRuntimeNotice: runtime.claudeRuntimeNotice,
    openClaudeRuntimeDialog: runtime.openClaudeRuntimeDialog,
    closeClaudeRuntimeDialog: runtime.closeClaudeRuntimeDialog,
    handleCodexPortableClone: (root: string | null) => preparePortable("codex", root),
    handleClaudePortableUpdate,
    handleClaudePortableClone: (root: string | null) => preparePortable("claude", root),
    handleImportCodexArchive,
    handleDownloadCatalogArtifact,
    handleInstallOrUpdateCatalogArtifact,
    handleInstallActualCodexArtifact,
    handleOneClickInstallClient,
    downloadTasks: { paused: tasks.paused, discard: tasks.discard, refresh: tasks.refresh, resumeRestriction, resumeDownload },
    handleUpdateClient: handleOneClickInstallClient,
    handleRevealDownloadedArtifact,
    handleLaunchVerifiedInstaller,
  };
}
