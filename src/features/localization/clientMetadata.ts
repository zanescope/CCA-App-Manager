import type { AllAppsScanReport } from "../../shared/ipc";

export type ClientKey = "claude" | "codex" | "antigravity";

export function isBackupPending(client: ClientKey, scan: AllAppsScanReport | null | undefined): boolean {
  return Boolean(scan?.backupCheckPending && scan[client]?.detected && (scan.pendingBackups?.includes(client) ?? true));
}

export const CLIENT_ORDER: readonly ClientKey[] = ["claude", "codex", "antigravity"];

export const CLIENT_DISPLAY_NAMES: Record<ClientKey, string> = {
  claude: "Claude",
  codex: "Codex",
  antigravity: "Antigravity",
};

const INSTALL_KIND_LABELS: Record<string, string> = {
  "msix-store": "商店版",
  portable: "便携副本",
  "windows-user": "标准版",
  "official-installer": "官方版",
  "macos-app": "macOS 应用",
  "linux-system": "Linux 系统包",
};

export function formatInstallKind(kind?: string | null): string {
  if (!kind) return "已安装";
  return INSTALL_KIND_LABELS[kind] ?? kind;
}

export function isStoreBackedPortable(client: ClientKey, scan: AllAppsScanReport | null): boolean {
  if (client === "codex") {
    return Boolean(
      scan?.codex.detected &&
        scan.codex.installKind === "portable" &&
        scan.codexMsixPackageVersion,
    );
  }
  if (client === "claude") {
    return Boolean(
      scan?.claude.detected &&
        scan.claude.installKind === "portable" &&
        scan.claudeMsixPackageVersion,
    );
  }
  return false;
}

export function formatClientInstallKind(client: ClientKey, scan: AllAppsScanReport | null): string {
  const info =
    client === "claude"
      ? scan?.claude
      : client === "codex"
        ? scan?.codex
        : scan?.antigravity;
  if (!info?.detected) return "未检测到";
  if (isStoreBackedPortable(client, scan)) {
    return "便携副本";
  }
  return formatInstallKind(info.installKind);
}

export function formatClientInstallKindTooltip(client: ClientKey, scan: AllAppsScanReport | null): string | undefined {
  const info =
    client === "claude"
      ? scan?.claude
      : client === "codex"
        ? scan?.codex
        : scan?.antigravity;
  if (!info?.detected) return undefined;
  if (isStoreBackedPortable(client, scan)) {
    const storeVer = client === "codex" ? scan?.codexMsixPackageVersion : scan?.claudeMsixPackageVersion;
    return `已关联微软商店原版（包版本 v${storeVer}）：汉化与运行使用便携副本，更新时优先原地升级商店原版并自动同步`;
  }
  return info.installKind ? `安装类型：${info.installKind}` : undefined;
}

export function installedClientVersion(client: ClientKey, scan: AllAppsScanReport | null): string | null {
  if (client === "codex" && scan?.codex?.installKind === "msix-store") {
    return scan.codexMsixPackageVersion ?? null;
  }
  if (client === "claude" && scan?.claude?.installKind === "msix-store") {
    return scan.claude.appVersion ?? scan.claudeMsixPackageVersion ?? null;
  }
  return scan?.[client]?.appVersion ?? null;
}

export function firstDetectedClient(scan: AllAppsScanReport | null): ClientKey {
  if (!scan) return "claude";
  if (scan.claude.detected) return "claude";
  if (scan.codex.detected) return "codex";
  if (scan.antigravity.detected) return "antigravity";
  return "claude";
}

export function needsPortableCopy(client: ClientKey, scan: AllAppsScanReport | null): boolean {
  if (!scan) return false;
  if (client === "codex") return Boolean(scan.codex.portableRecommended);
  if (client === "claude") return scan.os === "windows" && scan.claude.installKind === "msix-store";
  return false;
}

export function isClientLocalized(client: ClientKey, scan: AllAppsScanReport | null): boolean {
  if (!scan) return false;
  const info =
    client === "claude"
      ? scan.claude
      : client === "codex"
        ? scan.codex
        : scan.antigravity;
  if (!info.detected) return false;
  // Trust explicit `localized` boolean from Rust baseline scan (`PatchedByCca`);
  // after 一键还原, `hasBackup` remains true while `localized` flips to false.
  if (typeof info.localized === "boolean") {
    return info.localized;
  }
  return Boolean(info.hasBackup);
}

export function isRedundantMsixNote(note: string): boolean {
  return /(?:MSIX|AppX|WindowsApps).*(?:便携副本|副本模式)/i.test(note);
}
