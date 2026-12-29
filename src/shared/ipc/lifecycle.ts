import type {
  CachedCatalogArtifact,
  CatalogDownloadResult,
  ClaudePortableCloneReport,
  ClaudeRuntimeRequest,
  ClaudeRuntimeStatus,
  CloseAppProcessesReport,
  CodexArchiveInstallResult,
  CodexPortableCloneReport,
  CodexPortableLaunchSpec,
  CodexStoreUpgradeResult,
  DeepCleanExecutionReport,
  DeepCleanPlan,
  DeepCleanSelection,
  DowngradeSnapshot,
  DowngradeSnapshotPreview,
  FetchedCatalogManifest,
  LaunchDesktopAppReport,
  ManagedInstallRecord,
  PackLocale,
  ProcessCheckReport,
  ReplacementPreview,
  ReplacementRequest,
  ReplacementStatus,
  TargetApp,
  UninstallExecutionReport,
  UninstallPlan,
  UninstallPlanInput,
  UninstallSelection,
  VerifiedInstallerLaunchResult,
} from "./generated";
import { invokeCommand, isTauriRuntime } from "./runtime";

export async function prepareCodexPortableCopy(
  sourceRoot: string,
  destRoot?: string,
): Promise<CodexPortableCloneReport> {
  return invokeCommand("prepare_codex_portable_copy", {
    sourceRoot,
    destRoot: destRoot ?? null,
  });
}

export async function prepareClaudeRuntime(request: ClaudeRuntimeRequest): Promise<ClaudeRuntimeStatus> {
  return invokeCommand("prepare_claude_runtime", { request });
}

export function syncClaudePortableFromStore(
  expectedVersion: string, expectedInstallRoot?: string, expectedPackageVersion?: string, confirmPackageRevision = false,
): Promise<string> {
  if (expectedPackageVersion || confirmPackageRevision) {
    if (!expectedPackageVersion || !expectedInstallRoot) throw new Error("请重新核对商店包和便携副本。");
    return invokeCommand("sync_claude_portable_release", {
      expectedVersion, expectedInstallRoot, expectedPackageVersion, confirmPackageRevision,
    });
  }
  return invokeCommand("sync_claude_portable_from_store", { expectedVersion, expectedInstallRoot });
}

export async function prepareClaudePortableCopy(
  sourceRoot: string,
  destRoot?: string,
): Promise<ClaudePortableCloneReport> {
  return invokeCommand("prepare_claude_portable_copy", {
    sourceRoot,
    destRoot: destRoot ?? null,
  });
}

export function catalogPartialBytes(sha256: string, clearAt?: number): Promise<number> {
  return invokeCommand("catalog_partial_bytes", { sha256, clearAt });
}

export async function listManagedInstallations(): Promise<ManagedInstallRecord[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invokeCommand("list_managed_installations");
}

export async function importLocalCodexArchive(params: {
  archivePath: string;
  destRoot?: string;
  expectedSha256?: string;
  catalogVersion?: string;
  expectedInstallRoot?: string;
  autoRelocalize?: boolean;
  deferRelocalize?: boolean;
  acceptUnverifiedUpgrade?: boolean;
  locale?: PackLocale;
}): Promise<CodexArchiveInstallResult> {
  return invokeCommand("import_local_codex_archive", {
    archivePath: params.archivePath,
    destRoot: params.destRoot?.trim() ? params.destRoot.trim() : null,
    expectedSha256: params.expectedSha256?.trim() ? params.expectedSha256.trim() : null,
    catalogVersion: params.catalogVersion ?? null,
    expectedInstallRoot: params.expectedInstallRoot,
    autoRelocalize: params.autoRelocalize ?? true,
    deferRelocalize: params.deferRelocalize ?? false,
    acceptUnverifiedUpgrade: params.acceptUnverifiedUpgrade ?? false,
    locale: params.locale ?? null,
  });
}

export async function previewUninstallPlan(
  installId: string,
  selection: UninstallSelection,
): Promise<UninstallPlan> {
  return invokeCommand("preview_uninstall_plan", { installId, selection });
}

export async function executeUninstallPlan(
  installId: string,
  expectedPlan: UninstallPlanInput,
  selection: UninstallSelection,
  processReview?: string,
): Promise<UninstallExecutionReport> {
  return invokeCommand("execute_uninstall_plan", {
    installId,
    expectedPlan,
    selection,
    ...(processReview && { processReview }),
  });
}

export async function previewDeepClean(
  app: TargetApp,
  cleanSelection: DeepCleanSelection,
): Promise<DeepCleanPlan> {
  return invokeCommand("preview_deep_clean", { app, cleanSelection });
}

export async function executeDeepClean(
  app: TargetApp,
  expectedPlanDigest: string,
  cleanSelection: DeepCleanSelection,
  processReview?: string,
): Promise<DeepCleanExecutionReport> {
  return invokeCommand("execute_deep_clean", {
    app,
    expectedPlanDigest,
    cleanSelection,
    ...(processReview && { processReview }),
  });
}

export async function checkAppProcesses(app: string): Promise<ProcessCheckReport> {
  return invokeCommand("check_app_processes", { app });
}

export async function closeAppProcesses(
  app: string,
  installRoot?: string | null,
): Promise<CloseAppProcessesReport> {
  return invokeCommand("close_app_processes", {
    app,
    installRoot: installRoot?.trim() ? installRoot.trim() : null,
  });
}

export async function launchCodexPortable(
  installRoot: string,
): Promise<CodexPortableLaunchSpec> {
  return invokeCommand("launch_codex_portable", { installRoot });
}

export async function launchDesktopApp(
  app: string,
  installRoot: string,
): Promise<LaunchDesktopAppReport> {
  return invokeCommand("launch_desktop_app", { app, installRoot });
}

export async function fetchCatalogManifest(
  manifestUrl: string,
  options?: { expectedManifestSha256?: string | null; mirrorPrefix?: string | null; runtimeOnly?: boolean },
): Promise<FetchedCatalogManifest> {
  return invokeCommand("fetch_catalog_manifest", {
    manifestUrl,
    ...(options?.runtimeOnly ? { runtimeOnly: true } : {}),
    expectedManifestSha256: options?.expectedManifestSha256 ?? null,
    mirrorPrefix: options?.mirrorPrefix ?? null,
  });
}

export async function downloadAndStageCatalogArtifact(params: {
  catalog: string;
  manifestSha256: string;
  appId: string;
  version: string;
  platform: string;
  selectedSourceUrl?: string | null;
  mirrorPrefix?: string | null;
  exportToDownloads?: boolean;
  automaticRoutes?: boolean;
  resumeMirrors?: string[];
}): Promise<CatalogDownloadResult> {
  return invokeCommand("download_and_stage_catalog_artifact", {
    catalog: params.catalog,
    manifestSha256: params.manifestSha256,
    appId: params.appId,
    version: params.version,
    platform: params.platform,
    selectedSourceUrl: params.selectedSourceUrl ?? null,
    mirrorPrefix: params.mirrorPrefix ?? null,
    exportToDownloads: params.exportToDownloads ?? true,
    automaticRoutes: params.automaticRoutes ?? false,
    resumeMirrors: params.resumeMirrors ?? [],
  });
}

export async function listCachedCatalogArtifacts(
  codexStoreCandidateSha256?: string,
): Promise<CachedCatalogArtifact[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invokeCommand("list_cached_catalog_artifacts", { codexStoreCandidateSha256 });
}

export async function revealDownloadedArtifact(
  fileName: string,
  expectedSha256: string,
): Promise<void> {
  await invokeCommand("reveal_downloaded_artifact", { fileName, expectedSha256 });
}

export async function launchVerifiedInstaller(
  appId: string,
  fileName: string,
  expectedSha256: string,
  expectedInstallRoot?: string,
  processReview?: string,
): Promise<VerifiedInstallerLaunchResult> {
  return invokeCommand("launch_verified_installer", {
    expectedInstallRoot,
    ...(processReview && { processReview }),
    appId,
    fileName,
    expectedSha256,
  });
}

export async function upgradeCodexMsixStore(params: {
  archivePath: string;
  expectedSha256: string;
  catalogVersion: string;
  storeProductId?: string | null;
  expectedInstallRoot?: string;
  syncPortableIfPresent: false;
  autoRelocalize: false;
  acceptUnverifiedUpgrade: false;
  openStoreOnFallback: false;
}): Promise<CodexStoreUpgradeResult> {
  return invokeCommand("upgrade_codex_msix_store", params);
}

export function previewCatalogReplacement(request: ReplacementRequest): Promise<ReplacementPreview> {
  return invokeCommand("preview_catalog_replacement", { request });
}

export function confirmCatalogReplacement(params: {
  confirmation: string;
  confirmed: boolean;
  acceptDataRisk: boolean;
  confirmL1: boolean;
}): Promise<ReplacementStatus> {
  return invokeCommand("confirm_catalog_replacement", params);
}

export function discardCatalogReplacement(confirmation: string): Promise<boolean> {
  return invokeCommand("discard_catalog_replacement", { confirmation });
}

export function getCatalogReplacement(app: TargetApp): Promise<ReplacementStatus | null> {
  return invokeCommand("get_catalog_replacement", { app });
}

export function confirmReplacementHealth(
  app: TargetApp, installRoot: string, confirmed: boolean, confirmation: string,
): Promise<boolean> {
  return invokeCommand("confirm_replacement_health", { app, installRoot, confirmed, confirmation });
}

export function abandonCatalogReplacement(app: TargetApp, confirmation: string): Promise<boolean> {
  return invokeCommand("abandon_catalog_replacement", { app, confirmation });
}

export function listDowngradeSnapshots(app: TargetApp): Promise<DowngradeSnapshot[]> {
  return invokeCommand("list_downgrade_snapshots", { app });
}

export function deleteDowngradeSnapshot(app: TargetApp, snapshotId: string, confirmed: boolean): Promise<null> {
  return invokeCommand("delete_downgrade_snapshot", { app, snapshotId, confirmed });
}

export function previewDowngradeRestore(app: TargetApp, snapshotId: string): Promise<DowngradeSnapshotPreview> {
  return invokeCommand("preview_downgrade_restore", { app, snapshotId });
}

export function restoreDowngradeSnapshot(
  app: TargetApp, snapshotId: string, confirmation: string, confirmed: boolean,
): Promise<DowngradeSnapshot> {
  return invokeCommand("restore_downgrade_snapshot", { app, snapshotId, confirmation, confirmed });
}
