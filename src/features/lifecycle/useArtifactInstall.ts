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
  downloadAndStageCatalogArtifact,
  importLocalCodexArchive,
  launchVerifiedInstaller,
  prepareClaudePortableCopy,
  prepareCodexPortableCopy,
  revealDownloadedArtifact,
  upgradeCodexMsixStore,
} from "../../shared/ipc";
import { formatFailureBanner, resolveFailure } from "../../shared/errorCopy";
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
  evaluateClientUpdate,
  hasNoClientUpdate,
  isCodexStoreCatalogEntry,
  isCurrentHostPlatform,
  matchesCatalogDownload,
  NO_UPDATE_LABEL,
  normalizePathForCompare,
  selectPreferredSourceUrl,
} from "./clientUpdates";
import type { InstallerCatalogState } from "./useInstallerCatalog";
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
  const canRestore = autoRestore === true && !compatibilityPending && !compatibilityError;
  const autoRelocalize = manualRelocalize ?? canRestore;
  const codexStatus = currentCompatibility("codex", scan, compatibilityReport);
  const restoreCodexOnUpgrade =
    canRestore &&
    (codexStatus?.localization === "installed" || codexStatus?.localization === "restored");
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
      if (client === "claude") runtime.afterInstall(report.appVersion, true);
      setStatusMessage(`已准备 ${name} 本地运行目录（v${report.appVersion}）。`, { scope: client });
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

  // Both the primary button and the downloaded row must target the same active
  // portable copy. The manual import form's destination belongs to that form only.
  function catalogPortableDestination(): string | undefined | null {
    const active = scan?.codex.installKind === "portable" ? scan.codex.installRoot : null;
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

  async function applyPortableArchive(
    path: string,
    destination: string | undefined,
    sha: string | undefined,
    accept = false,
    manualImport = false,
  ) {
    const res = await importLocalCodexArchive({
      archivePath: path,
      destRoot: destination,
      expectedSha256: sha,
      autoRelocalize: manualImport ? autoRelocalize : restoreCodexOnUpgrade,
      acceptUnverifiedUpgrade: accept,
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
      await applyPortableArchive(
        effectivePath,
        destination,
        effectiveSha || undefined,
        allowThisArchive,
        !override,
      );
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
  }) {
    if (!catalog.isCurrentCatalog(params)) return;
    const sourceGen = catalog.sourceGeneration.current;
    const current = () =>
      sourceGen === catalog.sourceGeneration.current && catalog.isCurrentCatalog(params);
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
      const key = catalogItemKey(result.appId, result.version, result.platform);
      catalog.setDownloadedArtifacts((prev) => ({ ...prev, [key]: result }));
      void catalog.refreshCachedArtifacts();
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
        catalog.setConfirmedUpToDateShas((prev) => ({
          ...prev,
          codex: entry.sha256.toLowerCase(),
        }));
      }
      closeUninstallPreview("codex");
      await refreshAll(true);
      const warning = entry
        ? res.method === "opened-msstore" ||
          res.method === "portable-fallback" ||
          Boolean(res.mirrorSkippedReason) ||
          res.relocalizeStatus === "skipped-incompatible-client"
        : !alreadyUpToDate;
      setStatusMessage(res.summary || NO_UPDATE_LABEL, {
        persist: true,
        level: warning ? "warning" : "info",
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
          installRoot: null,
          actionLabel: scan?.codex.detected ? "更新" : "安装",
          failurePrefix: "更新 Codex 失败",
          busyKey: "step1:Install:codex",
          isCurrent: current,
          retry: upgrade,
        })
      ) {
        return;
      }
      setStatusMessage(formatFailureBanner("更新 Codex 失败", err), { scope: "codex" });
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
      if (prepareRuntime) runtime.afterInstall(result.expectedVersion, true);
      await refreshAuditLogs(() => true);
      const message = isMacOs(scan?.os)
        ? `已打开 ${result.fileName}，尚未确认安装。请${/\.dmg$/i.test(result.fileName) ? "按镜像中的说明将应用装入「应用程序」" : "按系统提示完成安装"}，然后点击「重新扫描」核对版本。`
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
    if (prepareRuntime) runtime.afterInstall(result.expectedVersion);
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
  }) {
    if (!catalog.isCurrentCatalog(params, params.entry)) return;
    const sourceGen = catalog.sourceGeneration.current;
    const stillCurrent = () =>
      sourceGen === catalog.sourceGeneration.current &&
      catalog.isCurrentCatalog(params, params.entry);
    const client = clientKeyForAppId(params.entry.id);
    const scope: BusyScope = client ?? "global";
    const scopeOpt = client ? { scope: client } : {};
    setAcceptUnverifiedUpgrade(false);
    beginBusy(scope);
    try {
      const manifest = catalog.fetchedCatalogRef.current!;
      const info =
        client && isCurrentHostPlatform(scan, params.entry.platform)
          ? evaluateClientUpdate(
              client,
              scan,
              { ...manifest, apps: [params.entry] },
              catalog.hostPlatform,
              {
                managedInstalls,
                confirmedUpToDateShas: catalog.confirmedUpToDateShas,
                cachedArtifacts: catalog.cacheSnapshot.current,
              },
            )
          : null;
      if (hasNoClientUpdate(info?.status)) {
        setStatusMessage(NO_UPDATE_LABEL, scopeOpt);
        return;
      }
      const preview = catalogInstallActions(params.entry, info?.status);
      const preferPortable =
        params.installMode === "portable" ||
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
        const key = catalogItemKey(result.appId, result.version, result.platform);
        catalog.setDownloadedArtifacts((prev) => ({ ...prev, [key]: result! }));
        void catalog.refreshCachedArtifacts();
      } catch (downloadErr) {
        // Hybrid fallback: for Windows Codex Store entries, if the mirror download fails
        // (and wasn't cancelled by the user), continue seamlessly into winget / Microsoft Store.
        if (!stillCurrent()) return;
        if (
          isCodexStoreUpgrade &&
          ["timeout", "network"].includes(resolveFailure(downloadErr).code)
        ) {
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
        setStatusMessage(
          `已下载跨平台安装包 ${result.fileName}，可打开所在目录复制到目标设备。`,
          {
            persist: true,
            ...scopeOpt,
          },
        );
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
          const launch = await launchVerifiedInstaller(
            result!.appId,
            result!.fileName,
            result!.sha256,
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
      const manual =
        isMacOs(scan?.os) && client && /\.zip$/i.test(result.fileName)
          ? "请核对发布者，在访达中解压并将 .app 拖入「应用程序」手动安装，然后点击「重新扫描」。"
          : "当前平台、来源或版本条件不支持自动安装，请核对后再手动安装。";
      setStatusMessage(`已下载 ${result.fileName}。${manual}`, {
        level: "warning",
        persist: true,
        ...scopeOpt,
      });
    } catch (err) {
      setStatusMessage(
        formatFailureBanner("下载并安装失败", err),
        client ? { scope: client } : undefined,
      );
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
    const source = catalog.activeDownloadSource;
    if (!source) return;
    const sourceGen = catalog.sourceGeneration.current;
    const saved = catalog.fetchedCatalogRef.current;
    const cachedManifest = catalog.catalogKey.current === catalogSourceKey(source) ? saved : null;
    beginBusy(client);
    try {
      const { manifest: freshManifest, terminalFailure } = await catalog.catalogForInstall(
        source,
        client,
      );
      if (terminalFailure || sourceGen !== catalog.sourceGeneration.current) return;
      const manifest = freshManifest ?? cachedManifest;
      if (!freshManifest && cachedManifest) {
        setStatusMessage("未能刷新所选线路，将使用上次校验过的清单。", {
          level: "warning",
          scope: client,
        });
      }
      if (!manifest) {
        if (client === "codex" && (scan?.os ?? "").toLowerCase() === "windows") {
          await runCodexStoreUpgrade(catalog.currentDownloadAction());
        }
        return;
      }

      const info = evaluateClientUpdate(client, scan, manifest, catalog.hostPlatform, {
        managedInstalls,
        confirmedUpToDateShas: catalog.confirmedUpToDateShas,
        cachedArtifacts: catalog.cacheSnapshot.current,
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

  async function handleLaunchVerifiedInstaller(params: {
    appId: string;
    fileName: string;
    expectedSha256: string;
  }) {
    const client = clientKeyForAppId(params.appId);
    const scope: BusyScope = client ?? "global";
    const noticeOpts = client ? { scope: client } : undefined;
    const current = catalog.currentDownloadAction();
    const execute = async () => {
      if (!current()) return;
      const result = await launchVerifiedInstaller(
        params.appId,
        params.fileName,
        params.expectedSha256,
      );
      await reportNativeInstall(
        result,
        Boolean(client && isClientLocalized(client, scan)),
        noticeOpts ?? {},
      );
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
    handleCodexPortableClone: (root: string | null) => preparePortable("codex", root),
    handleClaudePortableClone: (root: string | null) => preparePortable("claude", root),
    handleImportCodexArchive,
    handleDownloadCatalogArtifact,
    handleInstallOrUpdateCatalogArtifact,
    handleOneClickInstallClient,
    handleUpdateClient: handleOneClickInstallClient,
    handleRevealDownloadedArtifact,
    handleLaunchVerifiedInstaller,
  };
}
