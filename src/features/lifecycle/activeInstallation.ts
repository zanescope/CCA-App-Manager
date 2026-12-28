import type { AllAppsScanReport } from "../../shared/ipc";
import { clientCapabilities } from "../../shared/clientCapabilities";
import type { ClientKey } from "../localization/clientMetadata";

export function isPortableTrack(track: string): track is `portable-${string}` {
  return /^portable-[a-f0-9]{64}$/.test(track);
}

// The Linux adapter uses "linux-portable" for discovered Antigravity
// installations, including packages managed by the distribution.
export function isPortableCopy(kind: string) {
  return kind !== "linux-portable" && kind.endsWith("portable");
}

// The native scanner resolves the installation. A webview must never invent a
// path from a label, and a saved download target must not select an installation.
export function activeInstallation(scan: AllAppsScanReport | null, client: ClientKey) {
  if (!scan || !["windows", "macos", "linux"].includes(scan.os) || !scan[client]?.detected) return undefined;
  const options = scan[`${client}InstallOptions`];
  const active = options?.find(item => item.active);
  if (!active) return undefined;
  const namedPortable = client === "codex" && active.installKind === "portable" && isPortableTrack(active.track);
  const track = active.installKind === "portable" && !namedPortable ? "portable"
    : active.installKind === "msix-store" ? (client === "claude" ? "msix" : "system") : active.track;
  const channel: "portable" | "store" | "system" = namedPortable || track === "portable" ? "portable" : track === "msix" ? "store" : "system";
  const shared = options?.some(other => !other.active && (client !== "claude" ||
    (other.installKind === "msix-store") === (active.installKind === "msix-store"))) ?? false;
  return {
    ...active, track, channel, shared,
    key: JSON.stringify([client, track, active.installRoot, active.appVersion]),
    label: track === "portable" ? "便携版" : active.label,
    multiple: (options?.length ?? 0) > 1,
    // Scope-less vendor installers cannot choose between two installations.
    ambiguousInstaller: (scan.os === "linux" && client === "antigravity" &&
      ((options?.length ?? 0) > 1 || !["linux-opt", "linux-system"].includes(track))) ||
      (clientCapabilities(scan, client)?.ambiguousInstaller ??
        (scan.os === "windows" && client === "antigravity" && (options?.length ?? 0) > 1)),
  } as const;
}

export function installRestriction(scan: AllAppsScanReport | null, client: ClientKey, mode: "portable" | "system") {
  const selected = activeInstallation(scan, client);
  if (!selected) return;
  if (selected.ambiguousInstaller) return "安装程序无法指定用户版或系统版，请仅下载后手动安装。";
  if (selected.channel === mode) return;
  const existing = scan?.[`${client}InstallOptions`]?.find(o =>
    mode === "portable" ? o.installKind === "portable" :
      o.installKind !== "portable" && (client !== "claude" || o.installKind !== "msix-store"));
  if (existing) return "请先在左下角切换到" + (mode === "portable" ? "便携版" : existing.label) + "再更新。";
}

export function installationKey(scan: AllAppsScanReport | null, client: ClientKey) {
  return activeInstallation(scan, client)?.key ?? JSON.stringify([client, scan?.[client]?.installRoot]);
}

export function targetSlot(scan: AllAppsScanReport | null, client: ClientKey) {
  return activeInstallation(scan, client)?.track ?? "";
}
