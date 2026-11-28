import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export interface CodexInstallation {
  detected: boolean;
  installKind: string;
  installRoot: string | null;
  asarPath: string | null;
  exePath: string | null;
  hasBackup: boolean;
  cliDetected: boolean;
  portableRecommended: boolean;
  notes: string[];
}

export interface ClaudeInstallation {
  detected: boolean;
  installKind: string;
  installRoot: string | null;
  appAsarPath: string | null;
  frontendAsarPath: string | null;
  exePath: string | null;
  hasBackup: boolean;
  cliDetected: boolean;
  settingsPath: string | null;
  hasStaleApiKeyHelper: boolean;
  notes: string[];
}

export interface AntigravityInstallation {
  detected: boolean;
  installKind: string;
  installRoot: string | null;
  asarPath: string | null;
  hasBackup: boolean;
  cacheDirsFound: number;
  notes: string[];
}

export interface AllAppsScanReport {
  backupCheckPending?: boolean;
  scannedAt: string;
  os: string;
  arch: string;
  codex: CodexInstallation;
  claude: ClaudeInstallation;
  antigravity: AntigravityInstallation;
}

export interface AsarSummary {
  path: string;
  fileCount: number;
  unpackedCount: number;
  symlinkCount: number;
  headerSha256: string;
  archiveSha256: string;
  sampleEntries: string[];
}

export interface AuditFileRecord {
  targetPath: string;
  beforeSha256: string | null;
  afterSha256: string | null;
}

export interface AuditRecord {
  files?: AuditFileRecord[];
  timestamp: string;
  app: string;
  action: string;
  targetPath: string;
  beforeSha256: string | null;
  afterSha256: string | null;
  backupPath: string | null;
  note: string;
}

export type AuthEvidence =
  | "valid-model-list"
  | "empty-model-list"
  | "auth-rejected"
  | "redirect-blocked"
  | "invalid-payload"
  | "http-error";

export interface ModelsCheckReport {
  ok: boolean;
  statusCode: number;
  latencyMs: number;
  endpointChecked: string;
  requestedUrl: string;
  finalUrl: string;
  redirectLocation?: string | null;
  contentType?: string | null;
  networkReachable: boolean;
  responseSchemaValid: boolean;
  authEvidence: AuthEvidence;
  modelCount: number;
  sampleModels: string[];
  message: string;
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
        hasBackup: false,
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
        hasBackup: false,
        cliDetected: false,
        settingsPath: null,
        hasStaleApiKeyHelper: false,
        notes: ["浏览器预览模式：请在 Tauri 桌面端中执行本机扫描。"],
      },
      antigravity: {
        detected: false,
        installKind: "not-found",
        installRoot: null,
        asarPath: null,
        hasBackup: false,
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
    return await invoke<AllAppsScanReport>("scan_all_apps", { manual, onDiscovery: channel });
  } finally {
    active = false;
  }
}

export async function inspectAsarSummary(asarPath: string): Promise<AsarSummary> {
  return invoke<AsarSummary>("inspect_asar_summary", { asarPath });
}

export async function createAsarBackup(app: string, asarPath: string): Promise<AuditRecord> {
  return invoke<AuditRecord>("create_asar_backup", { app, asarPath });
}

export interface CodexPortableCloneReport {
  sourceRoot: string;
  payloadRoot: string;
  destRoot: string;
  asarPath: string;
  exePath: string | null;
  appVersion: string;
  copiedFileCount: number;
  asarSha256: string;
  exeSha256: string | null;
  unpackedTreeDigest: string | null;
}

export interface CodexLocalizeResult {
  i18nGate: {
    status: "missing" | "already-enabled" | "patched" | "ambiguous";
    changedCount: number;
    recognizedCount: number;
    ambiguousCount: number;
  };
  menuStats: {
    replacedCount: number;
    alreadyLocalizedCount: number;
    skippedTrapCount: number;
  };
  packVersion: string;
  packSourceKind: string;
  localeStatus: "applied" | "already-applied" | "skipped-user-modified" | "disabled";
  localeDetail: string;
}

export interface CodexRestoreResult {
  localeStatus: "reverted" | "already-absent" | "conflict-preserved" | "no-patch-recorded";
  localeDetail: string;
}

export async function restoreAsarBackup(app: string, asarPath: string): Promise<AuditRecord> {
  return invoke<AuditRecord>("restore_asar_backup", { app, asarPath });
}

export async function prepareCodexPortableCopy(
  sourceRoot: string,
  destRoot?: string,
): Promise<CodexPortableCloneReport> {
  return invoke<CodexPortableCloneReport>("prepare_codex_portable_copy", {
    sourceRoot,
    destRoot: destRoot ?? null,
  });
}

export async function localizeCodex(
  asarPath: string,
  options?: {
    locale?: "zh-CN" | "zh-TW";
    forceLocaleOverride?: boolean;
    patchConfigToml?: boolean;
    overridePackDir?: string;
  },
): Promise<CodexLocalizeResult> {
  return invoke<CodexLocalizeResult>("localize_codex", {
    asarPath,
    locale: options?.locale ?? "zh-CN",
    forceLocaleOverride: options?.forceLocaleOverride ?? false,
    patchConfigToml: options?.patchConfigToml ?? true,
    overridePackDir: options?.overridePackDir ?? null,
  });
}

export async function restoreCodexLocalization(asarPath: string): Promise<CodexRestoreResult> {
  return invoke<CodexRestoreResult>("restore_codex_localization", { asarPath });
}

export async function resolveCodexLocaleConflict(
  installRoot: string,
  resolutionNote: string,
): Promise<AuditRecord> {
  return invoke<AuditRecord>("resolve_codex_locale_conflict", {
    installRoot,
    resolutionNote,
  });
}

export async function verifyEndpointModels(
  baseUrl: string,
  apiKey: string,
  protocol: "openai" | "anthropic" | "gemini",
  allowSameOriginRedirects = false,
): Promise<ModelsCheckReport> {
  return invoke<ModelsCheckReport>("verify_endpoint_models", {
    baseUrl,
    apiKey,
    protocol,
    allowSameOriginRedirects,
  });
}

export interface ManagedInstallRecord {
  installId: string;
  appId: string;
  kind: "desktop" | "cli";
  scope: string;
  installMethod: "portable-zip" | "native-installer" | "cli-binary";
  version: string;
  artifactSha256: string;
  installRoot: string;
  binaryPath?: string | null;
  systemProductId?: string | null;
  ownedShortcuts: string[];
  ownedPathEntries: { dir: string; addedByCca: boolean }[];
  installedAt: string;
  updatedAt: string;
}

export type UninstallTier =
  | "l1-app-body"
  | "l2-tool-state"
  | "l3-caches-and-temps"
  | "l4-user-data-and-chats";

export interface UninstallSelection {
  includeL2ToolState: boolean;
  includeL3Caches: boolean;
  includeL4UserData: boolean;
  confirmL4DataLoss: boolean;
}

export interface UninstallPlanItem {
  tier: UninstallTier;
  path: string;
  description: string;
  bytes: number;
  willRemove: boolean;
}

export interface UninstallPlan {
  installId: string;
  appId: string;
  version: string;
  artifactSha256: string;
  installUpdatedAt: string;
  installMethod: "portable-zip" | "native-installer" | "cli-binary";
  installRoot: string;
  items: UninstallPlanItem[];
  preservedUserData: string[];
  pathEntriesToRemove: string[];
  pathEntriesKeptShared: string[];
  totalRemoveBytes: number;
  l4ConfirmationRequired: boolean;
  resumingInterruptedTx: boolean;
  filesAlreadyDeleted?: boolean;
  effectiveSelection: UninstallSelection;
  planDigest: string;
}

export interface UninstallExecutionReport {
  installId: string;
  removedPaths: string[];
  preservedUserData: string[];
  removedPathEntries: string[];
}

export type RelocalizeHandoffStatus =
  | "not-requested"
  | "applied"
  | "awaiting-baseline-confirmation"
  | "skipped-incompatible-client";

export interface CodexArchiveInstallResult {
  installRoot: string;
  asarPath: string;
  exePath: string;
  detectedVersion: string;
  baselineStateAfterPublish: string;
  relocalizeStatus: RelocalizeHandoffStatus;
  relocalizeDetail: string;
  localizeResult?: CodexLocalizeResult | null;
}

export async function listManagedInstallations(): Promise<ManagedInstallRecord[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<ManagedInstallRecord[]>("list_managed_installations");
}

export async function importLocalCodexArchive(params: {
  archivePath: string;
  destRoot?: string;
  expectedSha256?: string;
  autoRelocalize?: boolean;
  acceptUnverifiedUpgrade?: boolean;
  locale?: "zh-CN" | "zh-TW";
}): Promise<CodexArchiveInstallResult> {
  return invoke<CodexArchiveInstallResult>("import_local_codex_archive", {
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
  return invoke<UninstallPlan>("preview_uninstall_plan", { installId, selection });
}

export async function executeUninstallPlan(
  installId: string,
  expectedPlan: UninstallPlan,
  selection: UninstallSelection,
): Promise<UninstallExecutionReport> {
  return invoke<UninstallExecutionReport>("execute_uninstall_plan", {
    installId,
    expectedPlan,
    selection,
  });
}

export async function getAuditLogs(privacyMode = false): Promise<AuditRecord[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<AuditRecord[]>("get_audit_logs", { privacyMode });
}

export async function exportAuditLogs(privacyMode: boolean): Promise<string> {
  if (!isTauriRuntime()) {
    return "[]";
  }
  return invoke<string>("export_audit_logs", { privacyMode });
}

export type BrandTitleMode = "english" | "hidden" | "translated";

export interface ClaudeLocalizeResult {
  primaryStats: {
    replacedCount: number;
    alreadyLocalizedCount: number;
    skippedTrapCount: number;
  };
  secondaryStats?: {
    replacedCount: number;
    alreadyLocalizedCount: number;
    skippedTrapCount: number;
  } | null;
  totalStats: {
    replacedCount: number;
    alreadyLocalizedCount: number;
    skippedTrapCount: number;
  };
  patchedPrimaryEntries: string[];
  patchedSecondaryEntries: string[];
  packVersion: string;
  packSourceKind: string;
}

export interface AntigravityLocalizeResult {
  preloadEntryPath: string;
  brandTitleMode: BrandTitleMode;
  entryCount: number;
  skipSelectorCount: number;
  clearedCacheDirs: string[];
  skippedCacheDirs: string[];
  packVersion: string;
  packSourceKind: string;
}

export interface AntigravityRestoreResult {
  clearedCacheDirs: string[];
  skippedCacheDirs: string[];
}

export interface RecoveryOutcome {
  txId: string;
  finalState: string;
  rolledBackFiles: number;
  detail: string;
}

export type ConfigHealthStatus = "healthy" | "warning" | "degraded";

export interface ConfigHealthIssue {
  code: string;
  severity: "error" | "warning" | string;
  component: string;
  summary: string;
  guidance: string;
  app?: string | null;
  installRoot?: string | null;
  txId?: string | null;
}

export interface PendingTransactionSummary {
  app: string;
  installRoot: string;
  txId: string;
  action: string;
  state: string;
  blockedExternalChange: boolean;
  updatedAt: string;
  detail: string;
}

export interface ConfigHealthReport {
  checkedAt: string;
  status: ConfigHealthStatus;
  issueCount: number;
  pendingTransactionCount: number;
  issues: ConfigHealthIssue[];
  pendingTransactions: PendingTransactionSummary[];
}

export async function localizeClaude(
  asarPath: string,
  options?: { locale?: "zh-CN" | "zh-TW"; overridePackDir?: string },
): Promise<ClaudeLocalizeResult> {
  return invoke<ClaudeLocalizeResult>("localize_claude", {
    asarPath,
    locale: options?.locale ?? "zh-CN",
    overridePackDir: options?.overridePackDir ?? null,
  });
}

export async function restoreClaudeLocalization(asarPath: string): Promise<unknown> {
  return invoke("restore_claude_localization", { asarPath });
}

export async function localizeAntigravity(
  asarPath: string,
  options?: {
    locale?: "zh-CN" | "zh-TW";
    brandTitleMode?: BrandTitleMode;
    clearCaches?: boolean;
    overridePackDir?: string;
  },
): Promise<AntigravityLocalizeResult> {
  return invoke<AntigravityLocalizeResult>("localize_antigravity", {
    asarPath,
    locale: options?.locale ?? "zh-CN",
    brandTitleMode: options?.brandTitleMode ?? "english",
    clearCaches: options?.clearCaches ?? true,
    overridePackDir: options?.overridePackDir ?? null,
  });
}

export async function restoreAntigravityLocalization(
  asarPath: string,
  clearCaches = true,
): Promise<AntigravityRestoreResult> {
  return invoke<AntigravityRestoreResult>("restore_antigravity_localization", {
    asarPath,
    clearCaches,
  });
}

export async function recoverPendingTransaction(
  app: string,
  installRoot: string,
  txId: string,
): Promise<RecoveryOutcome> {
  return invoke<RecoveryOutcome>("recover_pending_transaction", {
    app,
    installRoot,
    txId,
  });
}

export async function resolveBlockedTransaction(
  installRoot: string,
  txId: string,
  resolutionNote: string,
): Promise<unknown> {
  return invoke("resolve_blocked_transaction", {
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
  return invoke<ConfigHealthReport>("get_config_health");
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
  return invoke<string>("collect_diagnostics");
}

export type OperationPhase =
  | "idle"
  | "preparing"
  | "downloading"
  | "verifying"
  | "applying"
  | "committing"
  | "finishing";

export interface OperationProgress {
  operationId: string;
  operationKind: string;
  phase: OperationPhase;
  revision: number;
  cancellable: boolean;
  completedBytes: number | null;
  totalBytes: number | null;
}

export function cancelOperation(operationId: string): Promise<"accepted" | "past-boundary" | "not-active"> {
  return invoke("cancel_operation", { operationId });
}

export async function listenOperationProgress(onProgress: () => void): Promise<() => void> {
  if (!isTauriRuntime()) return () => {};
  return listen<OperationProgress>("cca://operation-progress", onProgress);
}

export interface ActiveOperationSnapshot {
  progress?: OperationProgress | null;
  busy: boolean;
  phase: OperationPhase;
  operationKind?: string | null;
  txId?: string | null;
}

export type QuitPolicy =
  | { decision: "allow" }
  | { decision: "confirm" }
  | {
      decision: "block";
      phase: OperationPhase;
      reasonCode: string;
      reason: string;
      operationKind?: string | null;
    };

export interface CodexPortableLaunchSpec {
  installRoot: string;
  payloadRoot: string;
  exePath: string;
  bundledCliPath: string | null;
  requiresBundledCli: boolean;
  usesUserCliOverride: boolean;
  workingDir: string;
  disableSparkle: boolean;
  clearRegisteredCoreEnv: boolean;
}

export async function getOperationSnapshot(): Promise<ActiveOperationSnapshot> {
  if (!isTauriRuntime()) {
    return { busy: false, phase: "idle" };
  }
  return invoke<ActiveOperationSnapshot>("get_operation_snapshot");
}

export async function evaluateQuitPolicy(
  forceQuit = false,
  confirmClose = false,
): Promise<QuitPolicy> {
  if (!isTauriRuntime()) {
    return { decision: "allow" };
  }
  return invoke<QuitPolicy>("evaluate_quit_policy", { forceQuit, confirmClose });
}

export async function planCodexPortableLaunch(
  installRoot: string,
): Promise<CodexPortableLaunchSpec> {
  return invoke<CodexPortableLaunchSpec>("plan_codex_portable_launch", { installRoot });
}

export async function launchCodexPortable(
  installRoot: string,
): Promise<CodexPortableLaunchSpec> {
  return invoke<CodexPortableLaunchSpec>("launch_codex_portable", { installRoot });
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
