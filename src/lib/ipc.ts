import { invoke } from "@tauri-apps/api/core";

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

export interface AuditRecord {
  timestamp: string;
  app: string;
  action: string;
  targetPath: string;
  beforeSha256: string | null;
  afterSha256: string | null;
  backupPath: string | null;
  note: string;
}

export interface ModelsCheckReport {
  ok: boolean;
  statusCode: number;
  latencyMs: number;
  endpointChecked: string;
  modelCount: number;
  sampleModels: string[];
  message: string;
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export async function scanAllApps(): Promise<AllAppsScanReport> {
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
  return invoke<AllAppsScanReport>("scan_all_apps");
}

export async function inspectAsarSummary(asarPath: string): Promise<AsarSummary> {
  return invoke<AsarSummary>("inspect_asar_summary", { asarPath });
}

export async function createAsarBackup(app: string, asarPath: string): Promise<AuditRecord> {
  return invoke<AuditRecord>("create_asar_backup", { app, asarPath });
}

export async function restoreAsarBackup(app: string, asarPath: string): Promise<AuditRecord> {
  return invoke<AuditRecord>("restore_asar_backup", { app, asarPath });
}

export async function verifyEndpointModels(
  baseUrl: string,
  apiKey: string,
  protocol: "openai" | "anthropic",
): Promise<ModelsCheckReport> {
  return invoke<ModelsCheckReport>("verify_endpoint_models", {
    baseUrl,
    apiKey,
    protocol,
  });
}

export async function getAuditLogs(): Promise<AuditRecord[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<AuditRecord[]>("get_audit_logs");
}
