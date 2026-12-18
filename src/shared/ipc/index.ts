import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  AcceptUnverifiedVersionReport,
  AllAppsScanReport as WireScanReport,
  ActiveOperationSnapshot,
  AntigravityLocalizeResult,
  AntigravityPortalApplyResult,
  AntigravityPortalRemoveResult,
  AntigravityRestoreResult,
  AsarSummary,
  AuditRecord,
  BrandTitleMode,
  CachedCatalogArtifact,
  CancelOutcome,
  CatalogDownloadResult,
  CcSwitchProvider,
  ClaudeLocalizeResult,
  ClaudePortalApplyResult,
  ClaudePortalRemoveResult,
  ClaudePortableCloneReport,
  ClaudeProtocolApplyResult,
  ClaudeStatusLineApplyResult,
  ClaudeStatusLineRemoveResult,
  ClearOverridePacksReport,
  CloseAppProcessesReport,
  CodexArchiveInstallResult,
  CodexLocalizeResult,
  CodexNativeMcpInstallReport,
  CodexPortableCloneReport,
  CodexPortableLaunchSpec,
  CodexRestoreResult,
  CodexStoreUpgradeResult,
  ConfigHealthReport,
  DeepCleanExecutionReport,
  DeepCleanPlan,
  DeepCleanSelection,
  FetchedCatalogManifest,
  IpcCommands,
  LaunchDesktopAppReport,
  ManagedInstallRecord,
  ModelsCheckReport,
  OperationProgress,
  PackLocale,
  PackSummary,
  PortalClient,
  PortalPresentation,
  ProcessCheckReport,
  QuitPolicy,
  RecoveryOutcome,
  RemotePackSyncReport,
  TargetApp,
  TxJournal,
  UninstallExecutionReport,
  UninstallPlan,
  UninstallPlanInput,
  UninstallSelection,
  VerifiedInstallerLaunchResult,
} from "./generated";

export type * from "./generated";

export function reconcileClientCompatibility(options: {
  forceSync?: boolean;
  autoRestore?: boolean;
  syncEnabled?: boolean;
} = {}) {
  return invokeCommand("reconcile_client_compatibility", options);
}

// The pending flag is local display state on a streamed discovery; the Rust wire DTO is shared.
export type AllAppsScanReport = WireScanReport & { backupCheckPending?: boolean; pendingBackups?: string[] };

export function invokeCommand<K extends keyof IpcCommands>(
  name: K,
  ...args: {} extends IpcCommands[K]["args"] ? [args?: IpcCommands[K]["args"]] : [args: IpcCommands[K]["args"]]
): Promise<IpcCommands[K]["result"]> {
  return invoke<IpcCommands[K]["result"]>(name, args[0]);
}

export function getBuildFlavor() {
  return invokeCommand("get_build_flavor");
}

type ConnectionClient = IpcCommands["get_connection_status"]["args"]["client"];
type ConnectionSelection = IpcCommands["preview_connection_switch"]["args"]["selection"];

export const REPOSITORY_URL = "https://github.com/zanescope/CCA-App-Manager";

export async function openBrandSupportLink(id: string): Promise<void> {
  await invokeCommand("open_brand_support_link", { id });
}

export async function openRepositoryUrl(): Promise<void> {
  if (!isTauriRuntime()) {
    if (typeof window !== "undefined") {
      window.open(REPOSITORY_URL, "_blank", "noopener,noreferrer");
    }
    return;
  }
  await invokeCommand("open_repository_url");
}

export async function activateClientPortalAction(client: PortalClient, actionId: string): Promise<void> {
  await invokeCommand("activate_client_portal_action", { client, actionId });
}

export function getClientPortalStatus(client: PortalClient, refresh: boolean) {
  return invokeCommand("get_client_portal_status", { client, refresh });
}

const previewPrivacyKey = "cca.browser-preview.privacy";

export async function getPrivacyMode(): Promise<boolean> {
  if (!isTauriRuntime()) return window.localStorage.getItem(previewPrivacyKey) !== "false";
  return invokeCommand("get_privacy_mode");
}

export async function setPrivacyMode(privacyMode: boolean): Promise<void> {
  if (!isTauriRuntime()) {
    window.localStorage.setItem(previewPrivacyKey, String(privacyMode));
    return;
  }
  await invokeCommand("set_privacy_mode", { privacyMode });
}

export function exportClientPortalPackage(client: PortalClient, presentation?: PortalPresentation): Promise<string> {
  return invokeCommand("export_client_portal_package", { client, presentation });
}

export function installAntigravityAppPlugin() {
  return invokeCommand("install_antigravity_app_plugin");
}

export function installCodexNativeMcpPlugin(): Promise<CodexNativeMcpInstallReport> {
  return invokeCommand("install_codex_native_mcp_plugin");
}

export function getPendingConnectionImport() {
  return invokeCommand("get_pending_connection_import");
}

export function getCcSwitchImportEnabled() {
  return invokeCommand("get_cc_switch_import_enabled");
}

export function getCcSwitchDefaultStatus() {
  return invokeCommand("get_cc_switch_default_status");
}

export function openCcSwitchDefaultApps() {
  return invokeCommand("open_cc_switch_default_apps");
}

export function discoverConnectionProfiles(client: ConnectionClient, source: "local" | "ccSwitch") {
  return invokeCommand("discover_connection_profiles", { client, source });
}

export function importProvidedProfile(client: ConnectionClient, provider: CcSwitchProvider, apiKey: string) {
  return invokeCommand("import_provided_profile", { client, provider, apiKey });
}

export function savePendingConnectionProfile(importId: string, keyName?: string) {
  return invokeCommand("save_pending_connection_profile", { importId, ...(keyName && { keyName }) });
}

export async function setCcSwitchImportEnabled(enabled: boolean): Promise<void> {
  await invokeCommand("set_cc_switch_import_enabled", { enabled });
}

export async function queueCcSwitchImport(provider: CcSwitchProvider): Promise<void> {
  await invokeCommand("queue_cc_switch_import", { provider });
}

export function previewConnectionImport(importId: string, apiKey?: string) {
  return invokeCommand("preview_connection_import", { importId, apiKey });
}

export function discardConnectionImport(importId: string) {
  return invokeCommand("discard_connection_import", { importId });
}

export async function listenConnectionImport(onWake: () => void): Promise<() => void> {
  if (!isTauriRuntime()) return () => {};
  return listen<null>("cca://connection-import", () => onWake(), { target: "main" });
}

export function balanceWindowActive() {
  return invokeCommand("balance_window_active");
}

export function queryProfileBalance(client: PortalClient, profileId: string, forceRefresh = false) {
  return invokeCommand("query_profile_balance", { client, profileId, forceRefresh });
}

export function listConnectionProfiles(client: ConnectionClient) {
  return invokeCommand("list_connection_profiles", { client });
}

export function deleteConnectionProfile(client: ConnectionClient, profileId: string) {
  return invokeCommand("delete_connection_profile", { client, profileId });
}

export function getConnectionStatus(client: ConnectionClient) {
  return invokeCommand("get_connection_status", { client });
}

export function previewConnectionSwitch(client: ConnectionClient, selection: ConnectionSelection) {
  return invokeCommand("preview_connection_switch", { client, selection });
}

export function stageConnectionProvider(client: ConnectionClient, selection: ConnectionSelection) {
  return invokeCommand("stage_connection_provider", { client, selection });
}

export function saveConnectionProvider(client: ConnectionClient, confirmation: string) {
  return invokeCommand("save_connection_provider", { client, confirmation });
}

export function verifyConnectionPreview(client: ConnectionClient, confirmation: string) {
  return invokeCommand("verify_connection_preview", { client, confirmation });
}

export function confirmConnectionSwitch(client: ConnectionClient, confirmation: string) {
  return invokeCommand("confirm_connection_switch", { client, confirmation });
}

export function discardConnectionPreview(confirmation: string) {
  return invokeCommand("discard_connection_preview", { confirmation });
}

export function recoverConnectionSwitch(client: ConnectionClient) {
  return invokeCommand("recover_connection_switch", { client });
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export async function scanAllApps(
  manual = false,
  onDiscovery?: (report: AllAppsScanReport) => void,
): Promise<AllAppsScanReport> {
  if (!isTauriRuntime()) {
    return {
      scannedAt: new Date().toISOString(),
      os: "browser-preview",
      arch: "x86_64",
      codex: {
        detected: false,
        installKind: "not-found",
        installRoot: null,
        asarPath: null,
        exePath: null,
        appVersion: null,
        hasBackup: false,
        localized: false,
        portalInstalled: false,
        cliDetected: false,
        portableRecommended: false,
        notes: ["浏览器预览模式：请在 Tauri 桌面端中执行本机扫描。"],
      },
      claude: {
        detected: false,
        installKind: "not-found",
        installRoot: null,
        appAsarPath: null,
        frontendAsarPath: null,
        exePath: null,
        appVersion: null,
        hasBackup: false,
        localized: false,
        portalInstalled: false,
        cliDetected: false,
        settingsPath: null,
        hasStaleApiKeyHelper: false,
        notes: ["浏览器预览模式：请在 Tauri 桌面端中执行本机扫描。"],
      },
      claudeInstallOptions: [],
      antigravity: {
        detected: false,
        installKind: "not-found",
        installRoot: null,
        asarPath: null,
        appVersion: null,
        hasBackup: false,
        localized: false,
        portalInstalled: false,
        cacheDirsFound: 0,
        notes: ["浏览器预览模式：请在 Tauri 桌面端中执行本机扫描。"],
      },
    };
  }
  let active = true;
  const channel = onDiscovery && new Channel<AllAppsScanReport>((report) => {
    if (active) onDiscovery({ ...report, backupCheckPending: true });
  });
  try {
    return await invokeCommand("scan_all_apps", { manual, onDiscovery: channel });
  } finally {
    active = false;
  }
}

export async function inspectAsarSummary(asarPath: string): Promise<AsarSummary> {
  return invokeCommand("inspect_asar_summary", { asarPath });
}

export async function createAsarBackup(app: string, asarPath: string): Promise<AuditRecord> {
  return invokeCommand("create_asar_backup", { app, asarPath });
}

export async function restoreAsarBackup(app: string, asarPath: string): Promise<AuditRecord> {
  return invokeCommand("restore_asar_backup", { app, asarPath });
}

export async function acceptUnverifiedVersion(
  app: string,
  asarPath: string,
): Promise<AcceptUnverifiedVersionReport> {
  return invokeCommand("accept_unverified_version", { app, asarPath });
}

export async function prepareCodexPortableCopy(
  sourceRoot: string,
  destRoot?: string,
): Promise<CodexPortableCloneReport> {
  return invokeCommand("prepare_codex_portable_copy", {
    sourceRoot,
    destRoot: destRoot ?? null,
  });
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

export async function applyClaudeCodeStatusline(): Promise<ClaudeStatusLineApplyResult> {
  return invokeCommand("apply_claude_code_statusline");
}

export async function removeClaudeCodeStatusline(): Promise<ClaudeStatusLineRemoveResult> {
  return invokeCommand("remove_claude_code_statusline");
}

export async function applyClaudeInProcessPortal(
  asarPath: string,
  allowModeRelaunch = true,
): Promise<ClaudePortalApplyResult> {
  return invokeCommand("apply_claude_in_process_portal", {
    asarPath,
    allowModeRelaunch,
  });
}

export async function removeClaudeInProcessPortal(
  asarPath: string,
): Promise<ClaudePortalRemoveResult> {
  return invokeCommand("remove_claude_in_process_portal", { asarPath });
}

export async function applyAntigravityInProcessPortal(
  asarPath: string,
  allowRouteSwitch = true,
): Promise<AntigravityPortalApplyResult> {
  return invokeCommand("apply_antigravity_in_process_portal", {
    asarPath,
    allowRouteSwitch,
  });
}

export async function removeAntigravityInProcessPortal(
  asarPath: string,
): Promise<AntigravityPortalRemoveResult> {
  return invokeCommand("remove_antigravity_in_process_portal", { asarPath });
}

export async function getActivePackSummaries(): Promise<PackSummary[]> {
  return invokeCommand("get_active_pack_summaries");
}

export async function syncRemoteI18nPacks(
  manifestUrl: string,
  expectedManifestSha256?: string | null,
  mirrorPrefix?: string | null,
): Promise<RemotePackSyncReport> {
  const trimmedSha = expectedManifestSha256?.trim() || null;
  const trimmedMirror = mirrorPrefix?.trim() || null;
  return invokeCommand("sync_remote_i18n_packs", {
    manifestUrl,
    expectedManifestSha256: trimmedSha,
    mirrorPrefix: trimmedMirror,
  });
}

export async function clearOverrideI18nPacks(): Promise<ClearOverridePacksReport> {
  return invokeCommand("clear_override_i18n_packs");
}

export async function localizeCodex(
  asarPath: string,
  options?: {
    locale?: PackLocale;
    forceLocaleOverride?: boolean;
    patchConfigToml?: boolean;
    overridePackDir?: string;
  },
): Promise<CodexLocalizeResult> {
  return invokeCommand("localize_codex", {
    asarPath,
    locale: options?.locale ?? "zh-CN",
    forceLocaleOverride: options?.forceLocaleOverride ?? false,
    patchConfigToml: options?.patchConfigToml ?? true,
    overridePackDir: options?.overridePackDir ?? null,
  });
}

export async function restoreCodexLocalization(asarPath: string): Promise<CodexRestoreResult> {
  return invokeCommand("restore_codex_localization", { asarPath });
}

export async function resolveCodexLocaleConflict(
  installRoot: string,
  resolutionNote: string,
): Promise<AuditRecord> {
  return invokeCommand("resolve_codex_locale_conflict", {
    installRoot,
    resolutionNote,
  });
}

export type VerificationProfileRef = { profileClient: ConnectionClient; profileId: string; profileRevision?: string };

export async function verifyEndpointModels(
  baseUrl: string,
  apiKey: string,
  protocol: "openai" | "anthropic" | "gemini",
  allowSameOriginRedirects = false,
  profile?: VerificationProfileRef,
): Promise<ModelsCheckReport> {
  return invokeCommand("verify_endpoint_models", {
    baseUrl,
    apiKey,
    protocol,
    allowSameOriginRedirects,
    ...profile,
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

export async function getAuditLogs(privacyMode = false): Promise<AuditRecord[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invokeCommand("get_audit_logs", { privacyMode });
}

export async function exportAuditLogs(privacyMode: boolean): Promise<string> {
  if (!isTauriRuntime()) {
    return "[]";
  }
  return invokeCommand("export_audit_logs", { privacyMode });
}

export async function localizeClaude(
  asarPath: string,
  options?: { locale?: PackLocale; overridePackDir?: string },
): Promise<ClaudeLocalizeResult> {
  return invokeCommand("localize_claude", {
    asarPath,
    locale: options?.locale ?? "zh-CN",
    overridePackDir: options?.overridePackDir ?? null,
  });
}

export async function restoreClaudeLocalization(asarPath: string): Promise<TxJournal> {
  return invokeCommand("restore_claude_localization", { asarPath });
}

export async function localizeAntigravity(
  asarPath: string,
  options?: {
    locale?: PackLocale;
    brandTitleMode?: BrandTitleMode;
    clearCaches?: boolean;
    overridePackDir?: string;
  },
): Promise<AntigravityLocalizeResult> {
  return invokeCommand("localize_antigravity", {
    asarPath,
    locale: options?.locale ?? "zh-CN",
    brandTitleMode: options?.brandTitleMode ?? "english",
    clearCaches: options?.clearCaches ?? true,
    overridePackDir: options?.overridePackDir ?? null,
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

export async function restoreAntigravityLocalization(
  asarPath: string,
  clearCaches = true,
): Promise<AntigravityRestoreResult> {
  return invokeCommand("restore_antigravity_localization", {
    asarPath,
    clearCaches,
  });
}

export async function recoverPendingTransaction(
  app: string,
  installRoot: string,
  txId: string,
): Promise<RecoveryOutcome> {
  return invokeCommand("recover_pending_transaction", {
    app,
    installRoot,
    txId,
  });
}

export async function resolveBlockedTransaction(
  installRoot: string,
  txId: string,
  resolutionNote: string,
): Promise<TxJournal> {
  return invokeCommand("resolve_blocked_transaction", {
    installRoot,
    txId,
    resolutionNote,
  });
}

export async function getConfigHealth(): Promise<ConfigHealthReport> {
  if (!isTauriRuntime()) {
    return {
      checkedAt: new Date().toISOString(),
      status: "healthy",
      issueCount: 0,
      pendingTransactionCount: 0,
      issues: [],
      pendingTransactions: [],
    };
  }
  return invokeCommand("get_config_health");
}

export async function collectDiagnostics(): Promise<string> {
  if (!isTauriRuntime()) {
    return JSON.stringify(
      {
        schemaVersion: 1,
        generatedAt: new Date().toISOString(),
        os: "browser-preview",
        healthStatus: "healthy",
        recentAuditEvents: [],
      },
      null,
      2,
    );
  }
  return invokeCommand("collect_diagnostics");
}

export function cancelOperation(operationId: string): Promise<CancelOutcome> {
  return invokeCommand("cancel_operation", { operationId });
}

export async function listenOperationProgress(onProgress: () => void): Promise<() => void> {
  if (!isTauriRuntime()) return () => {};
  return listen<OperationProgress>("cca://operation-progress", onProgress);
}

export async function getOperationSnapshot(): Promise<ActiveOperationSnapshot> {
  if (!isTauriRuntime()) {
    return { busy: false, phase: "idle", activeCount: 0 };
  }
  return invokeCommand("get_operation_snapshot");
}

export async function evaluateQuitPolicy(
  forceQuit = false,
  confirmClose = false,
): Promise<QuitPolicy> {
  if (!isTauriRuntime()) {
    return { decision: "allow" };
  }
  return invokeCommand("evaluate_quit_policy", { forceQuit, confirmClose });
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

export type ClaudeInstallTrack = "official" | "store";

export async function configureClaudeProtocolHandler(
  targetTrack?: ClaudeInstallTrack | null,
  openSystemSettings = false,
): Promise<ClaudeProtocolApplyResult> {
  return invokeCommand("configure_claude_protocol_handler", {
    targetTrack: targetTrack ?? null,
    openSystemSettings,
  });
}

export async function syncClientProtocolHandler(
  app: "claude" | "codex" | "antigravity",
  targetTrack?: ClaudeInstallTrack | null,
  openSystemSettings = false,
): Promise<ClaudeProtocolApplyResult> {
  return invokeCommand("sync_client_protocol_handler", {
    app,
    targetTrack: targetTrack ?? null,
    openSystemSettings,
  });
}

export type BlockedQuitPolicy = Extract<QuitPolicy, { decision: "block" }>;

export async function listenQuitBlocked(
  onBlocked: (policy: BlockedQuitPolicy) => void,
): Promise<() => void> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<BlockedQuitPolicy>("cca://quit-blocked", (event) => {
    if (event.payload && event.payload.decision === "block") {
      onBlocked(event.payload);
    }
  });
}
