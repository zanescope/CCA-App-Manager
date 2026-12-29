import { Channel } from "@tauri-apps/api/core";
import type {
  AcceptUnverifiedVersionReport,
  AllAppsScanReport as WireScanReport,
  AntigravityLocalizeResult,
  AntigravityRestoreResult,
  AsarSummary,
  AuditRecord,
  BrandTitleMode,
  ClaudeLocalizeResult,
  ClaudeProtocolApplyResult,
  ClearOverridePacksReport,
  CodexLocalizeResult,
  CodexRestoreResult,
  PackLocale,
  PackSummary,
  RemotePackSyncReport,
  TxJournal,
} from "./generated";
import { invokeCommand, isTauriRuntime } from "./runtime";

// The pending flag is local display state on a streamed discovery; the Rust wire DTO is shared.
export type AllAppsScanReport = WireScanReport & {
  backupCheckPending?: boolean;
  pendingBackups?: string[];
};

export type ClaudeInstallTrack = "official" | "store" | "msix" | "portable";

export function confirmMacosInstallation(app: string, track: string) {
  return invokeCommand("confirm_macos_installation", { app, track });
}
export type ClientInstallTrack = ClaudeInstallTrack | `portable-${string}` | "system" | "windows-user" | "windows-user-alt" | "windows-system"
  | `linux-appimage-${string}` | "linux-appimage" | "linux-opt" | "linux-system" | "linux-user-opt" | "linux-user"
  | "macos-system" | "macos-user" | "macos-system-codex" | "macos-user-codex";

export async function scanAllApps(
  manual = false,
  onDiscovery?: (report: AllAppsScanReport) => void,
): Promise<AllAppsScanReport> {
  if (!isTauriRuntime()) {
    return {
      capabilities: [],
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
  const channel =
    onDiscovery &&
    new Channel<AllAppsScanReport>((report) => {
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

export async function createAsarBackup(app: string, asarPath: string, processReview?: string): Promise<AuditRecord> {
  return invokeCommand("create_asar_backup", { app, asarPath, ...(processReview && { processReview }) });
}

export async function acceptUnverifiedVersion(
  app: string,
  asarPath: string,
  processReview?: string,
): Promise<AcceptUnverifiedVersionReport> {
  return invokeCommand("accept_unverified_version", { app, asarPath, ...(processReview && { processReview }) });
}

export function getLocalizationTerms(app: "claude" | "antigravity", locale: PackLocale) {
  return invokeCommand("get_localization_terms", { app, locale });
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
    processReview?: string;
    locale?: PackLocale;
    brandTitleMode?: BrandTitleMode;
    clearCaches?: boolean;
    overridePackDir?: string;
  },
): Promise<AntigravityLocalizeResult> {
  return invokeCommand("localize_antigravity", {
    asarPath,
    ...(options?.processReview && { processReview: options.processReview }),
    locale: options?.locale ?? "zh-CN",
    brandTitleMode: options?.brandTitleMode ?? "english",
    clearCaches: options?.clearCaches ?? true,
    overridePackDir: options?.overridePackDir ?? null,
  });
}

export async function restoreAntigravityLocalization(
  asarPath: string,
  clearCaches = true,
  processReview?: string,
): Promise<AntigravityRestoreResult> {
  return invokeCommand("restore_antigravity_localization", {
    asarPath,
    clearCaches,
    ...(processReview && { processReview }),
  });
}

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
  targetTrack?: ClientInstallTrack | null,
  openSystemSettings = false,
): Promise<ClaudeProtocolApplyResult> {
  return invokeCommand("sync_client_protocol_handler", {
    app,
    targetTrack: targetTrack ?? null,
    openSystemSettings,
  });
}
