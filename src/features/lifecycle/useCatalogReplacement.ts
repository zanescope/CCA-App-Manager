import { useLayoutEffect, useRef, useState } from "react";
import { resolveFailure } from "../../shared/errorCopy";
import {
  abandonCatalogReplacement, confirmCatalogReplacement, confirmReplacementHealth,
  discardCatalogReplacement, getCatalogReplacement, listDowngradeSnapshots, previewCatalogReplacement,
  previewDowngradeRestore, restoreDowngradeSnapshot, deleteDowngradeSnapshot,
  type CatalogArtifactSummary, type CatalogDownloadResult, type DowngradeSnapshot, type DowngradeSnapshotPreview,
  type ReplacementPreview, type ReplacementStatus, type ReplacementTrack, type TargetApp,
} from "../../shared/ipc";
import { activeInstallation, clientVersionEvidence, installationKey, installRestriction, isPortableCopy } from "./activeInstallation";
import { catalogItemKey } from "./catalogSources";
import {
  catalogDelivery, clientKeyForAppId, compareVersions, evaluateCatalogEntry,
  isCodexStoreCatalogEntry, isCurrentHostPlatform, matchesCatalogDownload, normalizePathForCompare,
  stableCatalogEntry, supportsInstallMode,
  type CatalogInstallMode,
} from "./clientUpdates";
import type { LifecycleController } from "./useLifecycle";

type StoreVersions = { fromPackage: string; toPackage: string; fromApp: string; toApp: string };

type Decision =
  | { kind: "replace"; value: ReplacementPreview; versions?: StoreVersions; repeatPreview: () => Promise<void> }
  | { kind: "delete"; value: DowngradeSnapshot }
  | { kind: "abandon"; value: ReplacementStatus }
  | { kind: "restore"; value: DowngradeSnapshotPreview; id: string };

function storeVersions(lifecycle: LifecycleController, entry: CatalogArtifactSummary, file: CatalogDownloadResult) {
  const { scan, cachedArtifacts, managedInstalls } = lifecycle;
  const decision = evaluateCatalogEntry(entry, scan, { cachedArtifacts, managedInstalls }, file, "system")?.decision;
  const fromPackage = decision?.localPackageVersion;
  const fromApp = decision?.localAppVersion;
  const { msixPackageVersion: toPackage, msixAppVersion: toApp } = file;
  return fromPackage && toPackage && fromApp && toApp ? { fromPackage, toPackage, fromApp, toApp } : undefined;
}

// Only the physical installation chosen by the scanner can be replaced.
// An inactive channel can still be browsed, downloaded or newly installed.
function replacementTrack(
  lifecycle: LifecycleController,
  entry: CatalogArtifactSummary,
  mode: CatalogInstallMode,
  downloaded?: CatalogDownloadResult,
): ReplacementTrack | undefined {
  const { scan, cachedArtifacts, managedInstalls } = lifecycle;
  const client = clientKeyForAppId(entry.id);
  if (!client || !scan || !scan.arch || !isCurrentHostPlatform(scan, entry.platform) || !stableCatalogEntry(entry) ||
    !supportsInstallMode(entry, mode) || installRestriction(scan, client, mode)) return;
  const selected = scan[client];
  const options = scan[`${client}InstallOptions`];
  const active = activeInstallation(scan, client);
  if (!selected.detected || !selected.installRoot) return;
  if (options?.length && (options.filter(option => option.active).length !== 1 ||
    !active || active.installRoot !== selected.installRoot || active.channel !== mode)) return;
  const inspected = downloaded ?? lifecycle.downloadedArtifacts?.[catalogItemKey(entry.id, entry.version, entry.platform)];
  const status = evaluateCatalogEntry(entry, scan, { cachedArtifacts, managedInstalls }, inspected, mode);
  if (!status || (status.status !== "up-to-date" && status.status !== "ahead")) return;
  // The legacy package-only rollback button first downloads and inspects the
  // exact file. It is never authority to preview or apply the uninspected package.
  const inspectOldPackage = !downloaded && status.status === "ahead" &&
    status.decision.kind === "unknown" && !status.decision.targetAppVersion &&
    Boolean(status.decision.localAppVersion) && !entry.packageVersion && !entry.appVersion &&
    isCodexStoreCatalogEntry(entry);
  if (!status.decision.canReplace && !inspectOldPackage) return;
  const portable = isPortableCopy(selected.installKind);
  if (portable !== (mode === "portable")) return;
  const registeredLegacy = client === "codex" && portable && active?.installRoot === selected.installRoot &&
    selected.detected && selected.installKind === "portable" && clientVersionEvidence(scan, client)?.legacyRegistered;
  if (portable && !registeredLegacy && !managedInstalls.some(record => record.appId === client && record.installMethod === "portable-zip" &&
    normalizePathForCompare(record.installRoot) === normalizePathForCompare(selected.installRoot))) return;
  const codexWindows = client === "codex" && scan.os === "windows";
  const track = portable ? "portable" : selected.installKind === "msix-store" ? "store" : "native";
  if (!entry.actions[track] || (track !== "native" && !codexWindows)) return;
  if (downloaded && (!matchesCatalogDownload(entry, downloaded) || !downloaded.actions?.[track] ||
    !downloaded.exportedPath || !downloaded.fileName)) return;
  if (downloaded && codexWindows && (isCodexStoreCatalogEntry(entry) || /\.msix$/i.test(downloaded.fileName))) {
    if (!downloaded.msixAppVersion || !downloaded.msixPackageVersion) return;
    if (track === "store" && !status.decision.localPackageVersion) return;
  }
  return track;
}

function discard(receipt: string) {
  void discardCatalogReplacement(receipt).catch(() => {
    // A stale local preview can never be confirmed here. The backend also
    // expires the receipt if the window closes during the discard call.
  });
}

export function useCatalogReplacement(app: TargetApp | undefined, lifecycle: LifecycleController) {
  const { scan, fetchedCatalog: catalog, activeDownloadSource: source } = lifecycle;
  const [pending, setPending] = useState<ReplacementStatus | null>();
  const [snapshots, setSnapshots] = useState<DowngradeSnapshot[]>();
  const [decision, setDecision] = useState<Decision>();
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const generation = useRef(0);
  const ticket = useRef<string | null>(null);
  const current = generation.current;
  const root = app && scan?.[app]?.installRoot;
  const key = app && JSON.stringify([
    installationKey(scan, app), root, scan?.[app]?.appVersion, scan?.[app]?.installKind,
    scan?.codexMsixPackageVersion, source?.id, catalog?.manifestSha256,
  ]);
  const enabled = Boolean(app && lifecycle.runReplacement);
  const recoveryHint = scan?.os === "linux"
    ? "Linux 客户端未通过官方签名核验时，汉化和插件只能手动恢复。"
    : "管理器将按已有偏好检查汉化和插件。若未能核验官方签名，只能手动恢复。";
  const busy = Boolean(app && (lifecycle.busyByClient?.[app] || lifecycle.scanning || scan?.backupCheckPending));
  const fresh = () => current === generation.current;

  useLayoutEffect(() => {
    const token = ++generation.current;
    setDecision(undefined);
    setPending(undefined);
    setSnapshots(undefined);
    setNotice("");
    setError("");
    if (app && enabled) {
      void (async () => {
        try {
          const status = await getCatalogReplacement(app);
          if (token === generation.current) setPending(status ?? null);
        } catch (err) {
          if (token === generation.current) setError(resolveFailure(err, "读取安装确认状态失败").message);
        }
      })();
    }
    return () => {
      ++generation.current;
      if (ticket.current) discard(ticket.current);
      ticket.current = null;
    };
  }, [key, app, enabled]);

  useLayoutEffect(() => {
    if (decision?.kind !== "replace") return;
    const receipt = decision.value.confirmation;
    const timer = window.setTimeout(() => {
      if (ticket.current !== receipt) return;
      discard(receipt);
      ticket.current = null;
      setDecision(undefined);
      setError("安装预览已过期，请重新预览。");
    }, 5 * 60_000);
    return () => window.clearTimeout(timer);
  }, [decision]);

  function cancel() {
    if (ticket.current) discard(ticket.current);
    ticket.current = null;
    setDecision(undefined);
  }

  async function readPending() {
    if (!app) return;
    try {
      const result = await getCatalogReplacement(app);
      if (fresh()) setPending(result);
      return result;
    } catch (err) {
      if (fresh()) {
        setPending(undefined);
        setError(resolveFailure(err, "读取安装确认状态失败").message);
      }
    }
  }

  async function run(action: () => Promise<void>, retryPreview?: () => Promise<void>) {
    if (!app || busy || !fresh()) return;
    await lifecycle.runReplacement(app, async () => {
      setError("");
      setNotice("");
      try {
        await action();
      } catch (err) {
        if (!fresh()) return;
        const retry = retryPreview ?? (decision?.kind === "replace" ? decision.repeatPreview :
          decision?.kind === "restore" ? () => inspectRestore(decision.id) : undefined);
        setError(resolveFailure(err, "版本操作未完成").message);
        if (retry && root && lifecycle.maybePromptProcessClose?.(err, {
          client: app, installRoot: root, actionLabel: "重新预览", failurePrefix: "重新核对安装状态失败",
          busyKey: `catalog:Recheck:${app}`, isCurrent: fresh,
          retry: async () => {
            // A close ticket authorizes only reinspection. Never replay the
            // installation, restore, or the user's earlier risk confirmation.
            const status = await readPending();
            if (!fresh() || status === undefined || (status && decision?.kind === "replace")) return;
            setError("");
            await retry();
          },
        })) return;
        // The backend publishes a durable handoff before invoking an
        // installer. Even a failed launch may have created a snapshot.
        if (decision?.kind === "replace" || decision?.kind === "abandon") {
          setSnapshots(undefined);
          await readPending();
        }
      }
    });
  }

  function choices(entry: CatalogArtifactSummary, mode: CatalogInstallMode): ReplacementTrack[] {
    if (!enabled || pending !== null || app !== clientKeyForAppId(entry.id)) return [];
    const track = replacementTrack(lifecycle, entry, mode);
    return track === "portable" ? ["portable", "separate"] : track ? [track] : [];
  }

  function start(entry: CatalogArtifactSummary, mode: CatalogInstallMode, track: ReplacementTrack) {
    const inspect = async () => {
      if (!app || !catalog || !source || !root || decision || !choices(entry, mode).includes(track)) return;
      const delivery = catalogDelivery(entry, source.mirrorPrefix);
      if (!delivery.selectedSourceUrl) return;
      // Always re-export through the downloader. An expired cache or a
      // synthetic path from the renderer must never act as a receipt.
      const file = await lifecycle.handleDownloadCatalogArtifact({
        catalog: catalog.rawCatalog, manifestSha256: catalog.manifestSha256, ...delivery,
        appId: entry.id, version: entry.version, platform: entry.platform,
      });
      if (!fresh() || !file) return;
      if (replacementTrack(lifecycle, entry, mode, file) !== (track === "separate" ? "portable" : track)) {
        setError("无法核对导出的安装包、实际版本或安装方式，请重新检查版本。");
        return;
      }
      const value = await previewCatalogReplacement({
        appId: entry.id, version: entry.version, sha256: file.sha256, fileName: file.fileName, installRoot: root, track,
      });
      const checked = evaluateCatalogEntry(entry, scan, { cachedArtifacts: lifecycle.cachedArtifacts,
        managedInstalls: lifecycle.managedInstalls }, file, mode)?.decision;
      const pairMatches = (from?: string | null, to?: string | null) =>
        compareVersions(value.fromVersion, from) === 0 && compareVersions(value.toVersion, to) === 0;
      // Dual-version receipts always identify the application in from/to.
      // Old Store receipts could instead label package-only downgrades by AppX.
      const dual = value.fromPackageVersion != null || value.toPackageVersion != null;
      const fromPackage = track === "portable" || track === "separate"
        ? checked?.sourcePackageVersion ?? checked?.localPackageVersion : checked?.localPackageVersion;
      const appMatches = pairMatches(checked?.localAppVersion, checked?.targetAppVersion);
      const matches = dual ? appMatches &&
        (value.fromPackageVersion ?? null) === (fromPackage ?? null) &&
        (value.toPackageVersion ?? null) === (checked?.targetPackageVersion ?? null)
        : appMatches || (track === "store" && pairMatches(fromPackage, checked?.targetPackageVersion));
      if (!fresh() || value.app !== app || value.track !== track || !value.confirmation ||
          !checked?.canReplace || !matches || value.downgrade !== checked.requiresDowngradeConsent ||
          (value.downgrade && !value.snapshot?.confirmation)) {
        discard(value.confirmation);
        if (fresh()) setError("安装目标已变化，请重新预览。");
        return;
      }
      const versions = track === "store" ? storeVersions(lifecycle, entry, file) : undefined;
      ticket.current = value.confirmation;
      setDecision({ kind: "replace", value, versions, repeatPreview: inspect });
    };
    return run(inspect, inspect);
  }

  function confirm(acceptDataRisk: boolean, confirmL1: boolean) {
    return run(async () => {
      if (!decision || !app) return;
      if (decision.kind === "delete") {
        const snapshot = decision.value;
        setDecision(undefined);
        if (snapshot.app !== app || snapshot.restorePending || snapshot.id === pending?.snapshotId) return;
        await deleteDowngradeSnapshot(app, snapshot.id, true);
        if (fresh()) {
          setSnapshots(items => items?.filter(item => item.id !== snapshot.id));
          setNotice("已删除所选回退快照及其专用密钥。");
        }
        return;
      }
      const { value } = decision;
      if (decision.kind === "replace") {
        const preview = decision.value;
        if (ticket.current !== value.confirmation || (preview.downgrade && !acceptDataRisk) ||
          (preview.requiresL1 && !confirmL1)) return;
        ticket.current = null;
        setDecision(undefined);
        const result = await confirmCatalogReplacement({
          confirmation: preview.confirmation, confirmed: true, acceptDataRisk, confirmL1,
        });
        if (fresh()) {
          setPending(result);
          setSnapshots(undefined);
        }
        return;
      }
      setDecision(undefined);
      if (decision.kind === "restore") {
        await restoreDowngradeSnapshot(app, decision.id, value.confirmation, true);
        if (fresh()) {
          setSnapshots(undefined);
          setNotice("已恢复快照中的配置与会话索引。");
        }
        await lifecycle.refreshAll(true);
      } else {
        const abandoned = await abandonCatalogReplacement(app, value.confirmation);
        if (fresh() && abandoned) {
          setPending(null);
          setNotice("已取消本次启动确认。");
        } else if (fresh()) {
          await readPending();
        }
      }
    });
  }

  function healthy() {
    return run(async () => {
      if (!app || !root || !pending || decision) return;
      const latest = await readPending();
      if (!fresh() || latest === undefined) return;
      if (!latest || latest.confirmation !== pending.confirmation) {
        setError("安装确认状态已变化，请核对当前副本。");
        return;
      }
      if (await confirmReplacementHealth(app, root, true, pending.confirmation)) {
        if (fresh()) {
          setPending(null);
          setNotice("已确认客户端正常启动。" + recoveryHint);
        }
        await lifecycle.refreshAll(true);
      }
    });
  }

  function loadSnapshots() {
    return run(async () => {
      if (!app || decision) return;
      const items = await listDowngradeSnapshots(app);
      if (fresh()) setSnapshots(items.filter(snapshot => snapshot.app === app));
    });
  }

  async function inspectRestore(id: string) {
    if (!app) return;
    const value = await previewDowngradeRestore(app, id);
    if (!fresh()) return;
    if (value.app !== app || value.snapshotId !== id || !value.confirmation) {
      setError("快照状态已变化，请重新加载。");
      return;
    }
    setDecision({ kind: "restore", value, id });
  }

  async function previewRestore(id: string) {
    if (decision) return;
    const inspect = () => inspectRestore(id);
    return run(inspect, inspect);
  }

  function askDelete(value: DowngradeSnapshot) {
    if (busy || decision || !fresh() || value.app !== app || value.restorePending ||
      pending === undefined || pending?.snapshotId === value.id || !snapshots?.includes(value)) return;
    setDecision({ kind: "delete", value });
  }

  return {
    enabled, busy, root, choices, start, pending, decision, cancel, confirm, healthy, error, notice, recoveryHint,
    snapshots, loadSnapshots, previewRestore, askDelete, refresh: () => lifecycle.refreshAll(true),
    retryPending: () => run(async () => { await readPending(); }),
    abandon: () => pending && setDecision({ kind: "abandon", value: pending }),
  };
}

export type CatalogReplacement = ReturnType<typeof useCatalogReplacement>;
