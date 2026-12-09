import type { AllAppsScanReport } from "../../shared/ipc";

export type ClientKey = "claude" | "codex" | "antigravity";

export const CLIENT_ORDER: readonly ClientKey[] = ["claude", "codex", "antigravity"];

export const CLIENT_DISPLAY_NAMES: Record<ClientKey, string> = {
  claude: "Claude",
  codex: "Codex",
  antigravity: "Antigravity",
};

const INSTALL_KIND_LABELS: Record<string, string> = {
  "msix-store": "商店版",
  portable: "便携版",
  "windows-user": "标准版",
  "official-installer": "官方版",
  "macos-app": "macOS 应用",
  "linux-system": "Linux 系统包",
};

export function formatInstallKind(kind?: string | null): string {
  if (!kind) return "已安装";
  return INSTALL_KIND_LABELS[kind] ?? kind;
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

export function isRedundantMsixNote(note: string): boolean {
  return /(?:MSIX|AppX|WindowsApps).*(?:便携副本|副本模式)/i.test(note);
}
