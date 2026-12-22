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
  FetchedCatalogManifest,
  LaunchDesktopAppReport,
  ManagedInstallRecord,
  PackLocale,
  ProcessCheckReport,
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

export async function prepareClaudePortableCopy(
  sourceRoot: string,
  destRoot?: string,
): Promise<ClaudePortableCloneReport> {
  return invokeCommand("prepare_claude_portable_copy", {
    sourceRoot,
    destRoot: destRoot ?? null,
  });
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
  autoRelocalize?: boolean;
  acceptUnverifiedUpgrade?: boolean;
  locale?: PackLocale;
}): Promise<CodexArchiveInstallResult> {
  return invokeCommand("import_local_codex_archive", {
    archivePath: params.archivePath,
    destRoot: params.destRoot?.trim() ? params.destRoot.trim() : null,
    expectedSha256: params.expectedSha256?.trim() ? params.expectedSha256.trim() : null,
    autoRelocalize: params.autoRelocalize ?? true,
    acceptUnverifiedUpgrade: params.acceptUnverifiedUpgrade ?? false,
    locale: params.locale ?? "zh-CN",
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
): Promise<UninstallExecutionReport> {
  return invokeCommand("execute_uninstall_plan", {
    installId,
    expectedPlan,
    selection,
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
): Promise<DeepCleanExecutionReport> {
  return invokeCommand("execute_deep_clean", {
    app,
    expectedPlanDigest,
    cleanSelection,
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

export async function planCodexPortableLaunch(
  installRoot: string,
): Promise<CodexPortableLaunchSpec> {
  return invokeCommand("plan_codex_portable_launch", { installRoot });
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
  options?: { expectedManifestSha256?: string | null; mirrorPrefix?: string | null },
): Promise<FetchedCatalogManifest> {
  return invokeCommand("fetch_catalog_manifest", {
    manifestUrl,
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
): Promise<VerifiedInstallerLaunchResult> {
  return invokeCommand("launch_verified_installer", {
    appId,
    fileName,
    expectedSha256,
  });
}

export async function upgradeCodexMsixStore(params: {
  archivePath?: string | null;
  expectedSha256?: string | null;
  catalogVersion?: string | null;
  storeProductId?: string | null;
  syncPortableIfPresent?: boolean | null;
  autoRelocalize?: boolean | null;
  acceptUnverifiedUpgrade?: boolean | null;
  openStoreOnFallback?: boolean | null;
}): Promise<CodexStoreUpgradeResult> {
  return invokeCommand("upgrade_codex_msix_store", {
    archivePath: params.archivePath ?? null,
    expectedSha256: params.expectedSha256 ?? null,
    catalogVersion: params.catalogVersion ?? null,
    storeProductId: params.storeProductId ?? null,
    syncPortableIfPresent: params.syncPortableIfPresent ?? true,
    autoRelocalize: params.autoRelocalize ?? true,
    acceptUnverifiedUpgrade: params.acceptUnverifiedUpgrade ?? false,
    openStoreOnFallback: params.openStoreOnFallback ?? true,
  });
}
