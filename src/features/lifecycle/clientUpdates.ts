import type {
  AllAppsScanReport,
  CatalogArtifactSummary,
  FetchedCatalogManifest,
} from "../../shared/ipc";
import { isGitHubHostedUrl, type CatalogPlatform } from "./catalogSources";

export type ClientKeyId = "codex" | "claude" | "antigravity";

export type ClientUpdateStatus =
  | "update-available"
  | "up-to-date"
  | "ahead"
  | "not-installed"
  | "unknown-local-version"
  | "unchecked"
  | "not-in-catalog";

export interface ClientUpdateInfo {
  client: ClientKeyId;
  displayName: string;
  installed: boolean;
  installKind: string | null;
  localVersion: string | null;
  latestVersion: string | null;
  remoteEntry: CatalogArtifactSummary | null;
  status: ClientUpdateStatus;
  hasBackup: boolean;
}

export interface AllClientUpdatesSummary {
  byClient: Record<ClientKeyId, ClientUpdateInfo>;
  availableUpdates: ClientUpdateInfo[];
  availableCount: number;
}

interface ParsedVersion {
  nums: number[];
  prerelease: string | null;
}

function parseVersion(raw: string | null | undefined): ParsedVersion | null {
  if (!raw) return null;
  const cleaned = raw.trim().replace(/^[vV]/, "").split("+")[0]?.trim() ?? "";
  if (!cleaned) return null;
  const dashIdx = cleaned.indexOf("-");
  const core = dashIdx >= 0 ? cleaned.slice(0, dashIdx) : cleaned;
  const prerelease = dashIdx >= 0 ? cleaned.slice(dashIdx + 1).trim() || null : null;
  if (!/^\d+(?:\.\d+)*$/.test(core)) return null;
  const nums = core.split(".").map((seg) => Number.parseInt(seg, 10));
  if (nums.some((n) => !Number.isSafeInteger(n))) return null;
  return { nums, prerelease };
}

/**
 * Compare two numeric version strings (ignoring leading `v`, `+build` metadata, and trailing `.0`
 * padding such as MSIX 4-part `18.35363.2.0` vs 3-part `18.35363.2`).
 * Returns `-1` when `local < remote`, `0` when equal, `1` when `local > remote`, or `null` if unparseable.
 */
export function compareVersions(
  local: string | null | undefined,
  remote: string | null | undefined,
): -1 | 0 | 1 | null {
  const a = parseVersion(local);
  const b = parseVersion(remote);
  if (!a || !b) return null;
  const maxLen = Math.max(a.nums.length, b.nums.length);
  for (let i = 0; i < maxLen; i += 1) {
    const na = a.nums[i] ?? 0;
    const nb = b.nums[i] ?? 0;
    if (na < nb) return -1;
    if (na > nb) return 1;
  }
  if (a.prerelease === b.prerelease) return 0;
  if (a.prerelease === null) return 1;
  if (b.prerelease === null) return -1;
  const aParts = a.prerelease.split(".");
  const bParts = b.prerelease.split(".");
  const pLen = Math.max(aParts.length, bParts.length);
  for (let i = 0; i < pLen; i += 1) {
    const sa = aParts[i];
    const sb = bParts[i];
    if (sa === undefined) return -1;
    if (sb === undefined) return 1;
    const aNum = /^\d+$/.test(sa) ? Number.parseInt(sa, 10) : null;
    const bNum = /^\d+$/.test(sb) ? Number.parseInt(sb, 10) : null;
    if (aNum !== null && bNum !== null) {
      if (aNum < bNum) return -1;
      if (aNum > bNum) return 1;
    } else if (sa !== sb) {
      return sa < sb ? -1 : 1;
    }
  }
  return 0;
}

export function isCurrentHostPlatform(
  scan: AllAppsScanReport | null,
  artifactPlatform: string,
): boolean {
  const os = (scan?.os ?? "").toLowerCase();
  if (!os || os === "browser-preview") return true;
  if (os === "windows") return artifactPlatform.startsWith("windows");
  if (os === "macos" || os === "darwin") return artifactPlatform.startsWith("macos");
  if (os === "linux") return artifactPlatform.startsWith("linux");
  return false;
}

export function isDirectlyLaunchableInstaller(fileName: string, osRaw?: string): boolean {
  const lower = fileName.toLowerCase();
  const os = (osRaw ?? "").toLowerCase();
  if (!os || os === "browser-preview" || os === "windows") {
    return (
      lower.endsWith(".exe") ||
      lower.endsWith(".msi") ||
      lower.endsWith(".msix") ||
      lower.endsWith(".msixbundle")
    );
  }
  if (os === "macos" || os === "darwin") {
    return lower.endsWith(".dmg") || lower.endsWith(".pkg");
  }
  if (os === "linux") {
    return lower.endsWith(".deb") || lower.endsWith(".rpm");
  }
  return false;
}

export function matchesDesktopClientEntry(
  client: ClientKeyId,
  entry: CatalogArtifactSummary,
): boolean {
  if (entry.kind !== "desktop") return false;
  const id = entry.id.toLowerCase();
  if (client === "codex") return id === "codex-desktop" || id === "codex";
  if (client === "claude") return id === "claude-desktop" || id === "claude";
  return id === "antigravity-desktop" || id === "antigravity";
}

export function clientKeyForAppId(appId: string): ClientKeyId | null {
  const id = appId.toLowerCase();
  if (id === "codex-desktop" || id === "codex") return "codex";
  if (id === "claude-desktop" || id === "claude") return "claude";
  if (id === "antigravity-desktop" || id === "antigravity") return "antigravity";
  return null;
}

export function selectPreferredSourceUrl(
  entry: CatalogArtifactSummary,
  mirrorPrefix?: string | null,
  overrideUrl?: string | null,
): string | null {
  if (overrideUrl && entry.sources.some((src) => src.url === overrideUrl)) {
    return overrideUrl;
  }
  const ordered = [...entry.sources].sort((a, b) => a.priority - b.priority);
  if (mirrorPrefix) {
    const githubFirst = ordered.find((src) => isGitHubHostedUrl(src.url));
    if (githubFirst) {
      return githubFirst.url;
    }
  }
  return ordered[0]?.url ?? null;
}

const CLIENT_LABELS: Record<ClientKeyId, string> = {
  codex: "Codex Desktop",
  claude: "Claude Desktop",
  antigravity: "Antigravity Desktop",
};

function selectHighestEntry(entries: CatalogArtifactSummary[]): CatalogArtifactSummary | null {
  if (entries.length === 0) return null;
  return [...entries].sort((a, b) => {
    const cmp = compareVersions(a.version, b.version);
    if (cmp !== null && cmp !== 0) return -cmp;
    return b.version.localeCompare(a.version);
  })[0];
}

export function evaluateClientUpdate(
  client: ClientKeyId,
  scan: AllAppsScanReport | null,
  catalog: FetchedCatalogManifest | null,
  platform: CatalogPlatform,
): ClientUpdateInfo {
  const info =
    client === "codex"
      ? scan?.codex
      : client === "claude"
        ? scan?.claude
        : scan?.antigravity;
  const installed = Boolean(info?.detected);
  const localVersion = info?.appVersion?.trim() || null;
  const installKind = info?.installKind ?? null;
  const hasBackup = Boolean(info?.hasBackup);

  const remoteEntry = catalog
    ? selectHighestEntry(
        catalog.apps.filter(
          (entry) => entry.platform === platform && matchesDesktopClientEntry(client, entry),
        ),
      )
    : null;
  const latestVersion = remoteEntry?.version?.trim() || null;

  let status: ClientUpdateStatus;
  if (!catalog) {
    status = installed ? "unchecked" : "not-installed";
  } else if (!remoteEntry || !latestVersion) {
    status = installed ? "not-in-catalog" : "not-installed";
  } else if (!installed) {
    status = "not-installed";
  } else if (!localVersion) {
    status = "unknown-local-version";
  } else {
    const cmp = compareVersions(localVersion, latestVersion);
    if (cmp === -1) status = "update-available";
    else if (cmp === 0) status = "up-to-date";
    else if (cmp === 1) status = "ahead";
    else status = localVersion === latestVersion ? "up-to-date" : "unknown-local-version";
  }

  return {
    client,
    displayName: CLIENT_LABELS[client],
    installed,
    installKind,
    localVersion,
    latestVersion,
    remoteEntry,
    status,
    hasBackup,
  };
}

export function evaluateAllClientUpdates(
  scan: AllAppsScanReport | null,
  catalog: FetchedCatalogManifest | null,
  platform: CatalogPlatform,
): AllClientUpdatesSummary {
  const codex = evaluateClientUpdate("codex", scan, catalog, platform);
  const claude = evaluateClientUpdate("claude", scan, catalog, platform);
  const antigravity = evaluateClientUpdate("antigravity", scan, catalog, platform);
  const byClient: Record<ClientKeyId, ClientUpdateInfo> = { codex, claude, antigravity };
  const availableUpdates = [codex, claude, antigravity].filter(
    (item) => item.status === "update-available",
  );
  return {
    byClient,
    availableUpdates,
    availableCount: availableUpdates.length,
  };
}
