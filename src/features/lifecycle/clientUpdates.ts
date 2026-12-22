import { cleanDisplayPath } from "../../shared/format";
import type {
  AllAppsScanReport,
  CachedCatalogArtifact,
  CatalogArtifactSummary,
  CatalogDownloadResult,
  FetchedCatalogManifest,
  ManagedInstallRecord,
} from "../../shared/ipc";
import { installedClientVersion, type ClientKey } from "../localization/clientMetadata";
import { isGitHubHostedUrl, type CatalogPlatform } from "./catalogSources";

export type ClientUpdateStatus =
  | "update-available"
  | "no-newer-mirror-package"
  | "up-to-date"
  | "ahead"
  | "not-installed"
  | "unknown-local-version"
  | "unchecked"
  | "not-in-catalog";

export const NO_UPDATE_LABEL = "暂无更新";

export function hasNoClientUpdate(status?: ClientUpdateStatus | null): boolean {
  return status === "up-to-date" || status === "ahead" || status === "no-newer-mirror-package";
}

export interface ClientUpdateInfo {
  client: ClientKey;
  displayName: string;
  installed: boolean;
  installKind: string | null;
  localVersion: string | null;
  inAppVersion?: string | null;
  latestVersion: string | null;
  remoteEntry: CatalogArtifactSummary | null;
  status: ClientUpdateStatus;
  hasBackup: boolean;
  versionNote?: string | null;
}

export interface ClientUpdateEvalOptions {
  managedInstalls?: ManagedInstallRecord[];
  confirmedUpToDateShas?: Partial<Record<ClientKey, string>>;
  cachedArtifacts?: CachedCatalogArtifact[];
}

export interface AllClientUpdatesSummary {
  byClient: Record<ClientKey, ClientUpdateInfo>;
  availableUpdates: ClientUpdateInfo[];
  availableCount: number;
}

interface ParsedVersion {
  nums: number[];
  prerelease: string | null;
}

function parseVersion(raw: string | null | undefined): ParsedVersion | null {
  if (!raw) return null;
  const match = /^[vV]?(\d+(?:\.\d+)*)(?:-([a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*))?(?:\+[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*)?$/.exec(raw.trim());
  if (!match) return null;
  const [, core, prerelease = null] = match;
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
  return a && b ? compareParsedVersions(a, b) : null;
}

function compareParsedVersions(a: ParsedVersion, b: ParsedVersion): -1 | 0 | 1 {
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
    const aNum = /^\d+$/.test(sa);
    const bNum = /^\d+$/.test(sb);
    if (aNum !== bNum) return aNum ? -1 : 1;
    if (aNum) {
      const x = sa.replace(/^0+/, "");
      const y = sb.replace(/^0+/, "");
      if (x.length !== y.length) return x.length < y.length ? -1 : 1;
      if (x !== y) return x < y ? -1 : 1;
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
  if (!os || os === "browser-preview") return false;
  const arch = scan?.arch?.toLowerCase();
  const family = os === "darwin" ? "macos" : os;
  const cpu = arch === "aarch64" ? "arm64" : arch === "x86_64" || arch === "amd64" ? "x64" : arch;
  return ["windows", "macos", "linux"].includes(family) &&
    (cpu ? artifactPlatform === `${family}-${cpu}` : artifactPlatform.startsWith(family + "-"));
}

// The backend checks host, format, source trust and client identity. Re-evaluate
// the version gate against the current scan even for an already downloaded file.
export function catalogInstallActions(
  entry: CatalogArtifactSummary,
  status: ClientUpdateStatus | undefined,
  downloaded?: CatalogDownloadResult,
) {
  const allowed = status === "not-installed" || status === "update-available";
  const actions = downloaded ? downloaded.actions : entry.actions;
  const eligible = allowed && Boolean(entry.actions && actions);
  return {
    portable: eligible && (entry.actions.portable || entry.actions.store) && actions.portable,
    native: eligible && entry.actions.native && actions.native && (!downloaded || Boolean(downloaded.exportedPath)),
    store: eligible && entry.actions.store && actions.store,
  };
}

function matchesDesktopClientEntry(
  client: ClientKey,
  entry: CatalogArtifactSummary,
): boolean {
  return entry.kind === "desktop" && clientKeyForAppId(entry.id) === client;
}

export function isCodexStoreCatalogEntry(entry: CatalogArtifactSummary): boolean {
  return (
    entry.platform.startsWith("windows") &&
    matchesDesktopClientEntry("codex", entry) &&
    (entry.installerKind === "native-installer" || Boolean(entry.systemProductId))
  );
}

export function findCachedCatalogArtifact(
  entry: CatalogArtifactSummary,
  cachedArtifacts?: readonly CachedCatalogArtifact[],
): CachedCatalogArtifact | undefined {
  const sha = entry.sha256.toLowerCase();
  return cachedArtifacts?.find(
    (item) => item.sha256.toLowerCase() === sha && item.sizeBytes === entry.sizeBytes,
  );
}

export function matchesCatalogDownload(
  entry: CatalogArtifactSummary,
  artifact: CatalogDownloadResult | undefined,
): artifact is CatalogDownloadResult {
  return artifact?.appId === entry.id && artifact.platform === entry.platform &&
    artifact.version === entry.version && artifact.sha256?.toLowerCase() === entry.sha256.toLowerCase() &&
    artifact.sizeBytes === entry.sizeBytes;
}

export function catalogVersionForDisplay(
  entry: CatalogArtifactSummary,
  cached?: CachedCatalogArtifact,
  downloadedMsixVersion?: string | null,
): string | null {
  if (downloadedMsixVersion) return downloadedMsixVersion;
  if (isCodexStoreCatalogEntry(entry)) return cached?.codexStoreVersions?.cachedPackageVersion ?? null;
  return entry.version.trim() || null;
}

export function clientKeyForAppId(appId: string): ClientKey | null {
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
  let preferred: (typeof entry.sources)[number] | undefined;
  let github: typeof preferred;
  for (const source of entry.sources) {
    if (overrideUrl && source.url === overrideUrl) return overrideUrl;
    if (!preferred || source.priority < preferred.priority) preferred = source;
    if (mirrorPrefix && (!github || source.priority < github.priority) && isGitHubHostedUrl(source.url)) {
      github = source;
    }
  }
  return (github ?? preferred)?.url ?? null;
}

const CLIENT_LABELS: Record<ClientKey, string> = {
  codex: "Codex Desktop",
  claude: "Claude Desktop",
  antigravity: "Antigravity Desktop",
};

export function selectClientCatalogEntry(
  client: ClientKey,
  catalog: FetchedCatalogManifest | null,
  platform: CatalogPlatform,
): CatalogArtifactSummary | null {
  let best: CatalogArtifactSummary | null = null;
  let bestVersion: ParsedVersion | null = null;
  for (const entry of catalog?.apps ?? []) {
    if (entry.platform !== platform || !matchesDesktopClientEntry(client, entry)) continue;
    const version = parseVersion(entry.version);
    // Keep manifest order for equal or opaque labels, preferring a comparable version.
    if (!best || (version && (!bestVersion || compareParsedVersions(version, bestVersion) > 0))) {
      best = entry;
      bestVersion = version;
    }
  }
  return best;
}

export function normalizePathForCompare(raw: string | null | undefined): string {
  if (!raw) return "";
  return cleanDisplayPath(raw.trim())
    .replace(/\\/g, "/")
    .replace(/\/+$/, "")
    .toLowerCase();
}

export function evaluateClientUpdate(
  client: ClientKey,
  scan: AllAppsScanReport | null,
  catalog: FetchedCatalogManifest | null,
  platform: CatalogPlatform,
  options?: ClientUpdateEvalOptions,
): ClientUpdateInfo {
  const info = scan?.[client];
  const installed = Boolean(info?.detected);
  const appVersion = info?.appVersion?.trim() || null;
  const installKind = info?.installKind ?? null;
  const hasBackup = Boolean(info?.hasBackup);

  const remoteEntry = selectClientCatalogEntry(client, catalog, platform);
  const catalogVersion = remoteEntry?.version?.trim() || null;
  const isCodexStoreEntry = remoteEntry !== null && isCodexStoreCatalogEntry(remoteEntry);
  const cached = remoteEntry ? findCachedCatalogArtifact(remoteEntry, options?.cachedArtifacts) : undefined;
  const storeVersions = isCodexStoreEntry ? cached?.codexStoreVersions : undefined;
  const installedPackageVersion =
    isCodexStoreEntry || (client === "codex" && !remoteEntry && Boolean(scan?.codexMsixPackageVersion))
      ? scan?.codexMsixPackageVersion ?? storeVersions?.installedPackageVersion ?? null
      : null;
  const localVersion = installedPackageVersion ?? installedClientVersion(client, scan);
  const inAppVersion =
    client === "codex" &&
    installedPackageVersion &&
    appVersion &&
    appVersion !== installedPackageVersion
      ? appVersion
      : null;
  const latestVersion = remoteEntry ? catalogVersionForDisplay(remoteEntry, cached) : null;
  const registeredStoreAppOrder = compareVersions(appVersion, storeVersions?.installedAppVersion);
  const appliesToActiveInstall =
    installKind === "msix-store" || registeredStoreAppOrder === 0 || registeredStoreAppOrder === 1;
  const packageOrder = appliesToActiveInstall && storeVersions
    ? compareVersions(installedPackageVersion, storeVersions.cachedPackageVersion)
    : null;
  // Older catalogs advertise the Electron release. Newer catalogs may publish the four-part MSIX version.
  const catalogComparisonVersion = isCodexStoreEntry && /^\d+(\.\d+){3}$/.test(catalogVersion ?? "")
    ? installedPackageVersion
    : appVersion;

  let status: ClientUpdateStatus;
  let versionNote: string | null = null;
  if (!catalog) {
    status = installed ? "unchecked" : "not-installed";
  } else if (!remoteEntry || !catalogVersion) {
    status = installed ? "not-in-catalog" : "not-installed";
  } else if (!installed) {
    status = "not-installed";
  } else if (packageOrder === -1) {
    status = "update-available";
  } else if (storeVersions && (packageOrder === 0 || packageOrder === 1)) {
    status = "no-newer-mirror-package";
    versionNote = `缓存商店包 v${storeVersions.cachedPackageVersion}，已安装商店包 v${installedPackageVersion}。`;
  } else if (!catalogComparisonVersion) {
    status = "unknown-local-version";
  } else {
    const cmp = compareVersions(catalogComparisonVersion, catalogVersion);
    if (cmp === -1) status = "update-available";
    else if (cmp === 0) status = "up-to-date";
    else if (cmp === 1) status = "ahead";
    else status = catalogComparisonVersion === catalogVersion ? "up-to-date" : "unknown-local-version";
  }

  // Prevent infinite "update available" loops when the upstream catalog's label version is ahead
  // of the binary's internal package.json version (e.g., stale mirror package or Store already at
  // latest):
  // - Always honor an explicit Store/mirror verification match (`confirmedUpToDateShas`).
  // - A first Windows install may have unpacked the MSIX into a portable copy.
  //   Require its actual Electron version, active root and archive digest to
  //   match. Never infer the state of a registered Store app from that copy.
  if (status === "update-available" && remoteEntry) {
    const remoteSha = remoteEntry.sha256.toLowerCase();
    const confirmedSha = options?.confirmedUpToDateShas?.[client]?.toLowerCase();
    const activeRoot = normalizePathForCompare(info?.installRoot);
    const isStoreBacked = Boolean(remoteEntry.systemProductId) || isCodexStoreEntry;
    const portableMsix = isCodexStoreEntry && installKind === "portable" && !installedPackageVersion;
    const sameManagedSha =
      (!isStoreBacked || portableMsix) &&
      /^[a-f0-9]{64}$/.test(remoteSha) &&
      Boolean(activeRoot) &&
      options?.managedInstalls?.some((rec) => {
        if (clientKeyForAppId(rec.appId) !== client) return false;
        if (portableMsix && (
          rec.installMethod !== "portable-zip" || !appVersion || rec.version !== appVersion
        )) return false;
        if ((rec.artifactSha256 ?? "").toLowerCase() !== remoteSha) return false;
        return normalizePathForCompare(rec.installRoot) === activeRoot;
      });
    if (packageOrder === null && (confirmedSha === remoteSha || sameManagedSha)) {
      status = "up-to-date";
      if (portableMsix && sameManagedSha) {
        versionNote = `当前便携副本 v${appVersion} 已安装该线路提供的安装包。`;
      } else if (isCodexStoreEntry) {
        versionNote = "微软商店暂无更高版本的安装包。";
      } else {
        versionNote = localVersion
          ? `镜像目录标称 v${latestVersion}，当前实际版本为 v${localVersion}（已是该源最新包）`
          : "当前已安装该源最新安装包";
      }
    }
  }

  const combinedVersionNote =
    versionNote ??
    (inAppVersion && installedPackageVersion
      ? `微软商店原版包 ${installedPackageVersion}（应用内「关于」显示版本 ${inAppVersion}）`
      : null);

  return {
    client,
    displayName: CLIENT_LABELS[client],
    installed,
    installKind,
    localVersion,
    inAppVersion,
    latestVersion,
    remoteEntry,
    status,
    hasBackup,
    versionNote: combinedVersionNote,
  };
}

export function evaluateAllClientUpdates(
  scan: AllAppsScanReport | null,
  catalog: FetchedCatalogManifest | null,
  platform: CatalogPlatform,
  options?: ClientUpdateEvalOptions,
): AllClientUpdatesSummary {
  const codex = evaluateClientUpdate("codex", scan, catalog, platform, options);
  const claude = evaluateClientUpdate("claude", scan, catalog, platform, options);
  const antigravity = evaluateClientUpdate("antigravity", scan, catalog, platform, options);
  const byClient: Record<ClientKey, ClientUpdateInfo> = { codex, claude, antigravity };
  const availableUpdates = [codex, claude, antigravity].filter(
    (item) => item.status === "update-available",
  );
  return {
    byClient,
    availableUpdates,
    availableCount: availableUpdates.length,
  };
}
