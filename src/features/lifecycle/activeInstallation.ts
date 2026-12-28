import type { AllAppsScanReport, ClientVersionInfo } from "../../shared/ipc";
import { cleanDisplayPath } from "../../shared/format";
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

export function sameInstallationRoot(
  scan: AllAppsScanReport, first?: string | null, second?: string | null,
) {
  if (!first || !second) return false;
  const normalize = (path: string) => scan.os === "windows"
    ? cleanDisplayPath(path).replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase()
    : path.replace(/\/+$/, "");
  return normalize(first) === normalize(second);
}

export function clientVersionEvidence(
  scan: AllAppsScanReport | null,
  client: ClientKey,
  track?: string,
): ClientVersionInfo | undefined {
  if (!scan?.clientVersions) return;
  const options = scan[`${client}InstallOptions`] ?? [];
  const matches = options.filter(option => track === undefined ? option.active : option.track === track);
  if (matches.length > 1) return;
  const option = matches[0];
  const active = option?.active ?? true;
  const copy = option ?? scan[client];
  if (active && (!scan[client]?.detected || !sameInstallationRoot(scan, copy.installRoot, scan[client].installRoot) ||
    copy.installKind !== scan[client].installKind)) return;
  const id = active && scan.capabilities?.find(row => row.app === client)?.instanceId;
  const rows = scan.clientVersions.filter(row => row.app === client &&
    row.active === active && row.installKind === copy.installKind &&
    (track === undefined || row.track === track) && (!option || row.track === option.track) &&
    (!id || !row.instanceId || id === row.instanceId) &&
    sameInstallationRoot(scan, row.installRoot, copy.installRoot));
  return rows.length === 1 ? rows[0] : undefined;
}

function evidenceKey(scan: AllAppsScanReport | null, client: ClientKey) {
  const row = clientVersionEvidence(scan, client);
  return row ? [row.instanceId, row.evidence, row.appVersion, row.packageVersion, row.sourcePackageVersion,
    row.packageFormat, row.artifactSha256, row.architecture, row.packageArchitecture] : [];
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
  const version = clientVersionEvidence(scan, client);
  const appVersion = scan.clientVersions?.some(row => row.app === client)
    ? (version?.evidence === "known" ? version.appVersion : null) : active.appVersion;
  return {
    ...active, track, channel, shared,
    appVersion,
    key: JSON.stringify([client, track, active.installRoot, appVersion, ...evidenceKey(scan, client)]),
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
  return activeInstallation(scan, client)?.key ??
    JSON.stringify([client, scan?.[client]?.installRoot, ...evidenceKey(scan, client)]);
}

export function targetSlot(scan: AllAppsScanReport | null, client: ClientKey) {
  const version = clientVersionEvidence(scan, client);
  const slot = activeInstallation(scan, client)?.track ?? version?.track ?? "";
  return version?.instanceId && /^[a-zA-Z0-9_-]{1,128}$/.test(version.instanceId)
    ? slot + "." + version.instanceId : slot;
}
