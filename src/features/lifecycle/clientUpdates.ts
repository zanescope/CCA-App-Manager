import { activeInstallation } from "./activeInstallation";
import { cleanDisplayPath } from "../../shared/format";
import type {
  AllAppsScanReport,
  CachedCatalogArtifact,
  CatalogArtifactSummary,
  CatalogDownloadResult,
  FetchedCatalogManifest,
  ManagedInstallRecord,
} from "../../shared/ipc";
import { type ClientKey } from "../localization/clientMetadata";
import { catalogItemKey, isGitHubHostedUrl, type CatalogPlatform } from "./catalogSources";

export type ClientUpdateStatus =
  | "version-mismatch"
  | "update-available"
  | "no-newer-mirror-package"
  | "up-to-date"
  | "ahead"
  | "not-installed"
  | "unknown-local-version"
  | "unchecked"
  | "not-in-catalog";

export const NO_UPDATE_LABEL = "暂无更新";
export const VERSION_MISMATCH_LABEL = "安装包与清单版本不符，请重新选择";

// A four-part label identifies AppX, a three-part label identifies Electron.
// Keep this exact comparison in sync with check_codex_version in the installer.
export function mismatchedCodexVersion(entry: CatalogArtifactSummary, pkg?: string, app?: string) {
  if (!isCodexStoreCatalogEntry(entry)) return;
  const actual = isPackageVersion(entry.version) ? pkg : app;
  return actual && actual !== entry.version ? actual : undefined;
}

export interface VerifiedActualCodexInstall {
  targetVersion: string;
  status: "not-installed" | "update-available";
}

/**
 * Evaluates whether an already-inspected (cached or downloaded) Codex Windows MSIX whose
 * manifest label differs from its actual signed payload version can be explicitly installed
 * by user confirmation under its real inspected version (`targetVersion`).
 *
 * Automatic one-click install and catalog target pinning remain blocked (`version-mismatch`),
 * and packages that are equal to or older than the installed copy are never offered.
 */
export function verifiedActualCodexInstall(
  entry: CatalogArtifactSummary,
  scan: AllAppsScanReport | null,
  mode: CatalogInstallMode,
  cached?: CachedCatalogArtifact,
  downloaded?: CatalogDownloadResult,
): VerifiedActualCodexInstall | null {
  if (!scan || !isCodexStoreCatalogEntry(entry) || !isCurrentHostPlatform(scan, entry.platform)) {
    return null;
  }
  const matchedDownload = matchesCatalogDownload(entry, downloaded) ? downloaded : undefined;
  const pkgVer =
    matchedDownload?.msixPackageVersion ?? cached?.codexStoreVersions?.cachedPackageVersion ?? null;
  const appVer =
    matchedDownload?.msixAppVersion ?? cached?.codexStoreVersions?.cachedAppVersion ?? null;
  const mismatched = mismatchedCodexVersion(entry, pkgVer ?? undefined, appVer ?? undefined);
  if (!mismatched) return null;
  const actions = matchedDownload ? matchedDownload.actions : entry.actions;

  if (mode === "portable") {
    if (!entry.actions?.portable || !actions?.portable || !appVer) return null;
    const local = clientInstallations("codex", scan, cached).portable;
    if (!local) {
      return { targetVersion: appVer, status: "not-installed" };
    }
    if (!local.version || compareVersions(local.version, appVer) !== -1) {
      return null;
    }
    return { targetVersion: appVer, status: "update-available" };
  }

  if (!entry.actions?.store || !actions?.store || !pkgVer) return null;
  const targetVersion = isPackageVersion(entry.version) ? pkgVer : (appVer ?? pkgVer);
  const local = clientInstallations("codex", scan, cached).system;
  if (!local) {
    return { targetVersion, status: "not-installed" };
  }
  if (local.packageVersion && compareVersions(local.packageVersion, pkgVer) !== -1) {
    return null;
  }
  if (local.version && appVer && compareVersions(local.version, appVer) !== -1) {
    return null;
  }
  const confirmedNewer =
    (Boolean(local.packageVersion) && compareVersions(local.packageVersion, pkgVer) === -1) ||
    (Boolean(local.version && appVer) && compareVersions(local.version, appVer) === -1);
  if (!confirmedNewer) return null;
  return { targetVersion, status: "update-available" };
}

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
  installModes?: Partial<Record<ClientKey, CatalogInstallMode>>;
  managedInstalls?: ManagedInstallRecord[];
  confirmedUpToDateShas?: Partial<Record<ClientKey, string>>;
  cachedArtifacts?: CachedCatalogArtifact[];
  downloadedArtifacts?: Record<string, CatalogDownloadResult>;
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

// Only the registered system installation is subject to Windows package ordering.
export function catalogTargetStatus(
  entry: CatalogArtifactSummary,
  scan: AllAppsScanReport | null,
  status: ClientUpdateStatus | undefined,
  mode: CatalogInstallMode = defaultInstallMode(entry),
  cached?: CachedCatalogArtifact,
): ClientUpdateStatus | undefined {
  if (!scan || !isCurrentHostPlatform(scan, entry.platform)) return undefined;
  if (!status || !entry.platform.startsWith("windows-") || !matchesDesktopClientEntry("codex", entry)) return status;
  if (mode !== "system" || status === "ahead") return status;
  if (status === "no-newer-mirror-package") {
    const versions = cached?.codexStoreVersions;
    const cmp = compareVersions(scan.codexMsixPackageVersion ?? versions?.installedPackageVersion, versions?.cachedPackageVersion);
    if (cmp === 1) return "ahead";
    if (cmp === 0) return "up-to-date";
  }
  return status;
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
  const codexWindows = matchesDesktopClientEntry("codex", entry) && entry.platform.startsWith("windows-");
  return {
    portable: eligible && codexWindows && entry.actions.portable && actions.portable,
    native: eligible && !codexWindows && entry.actions.native && actions.native && (!downloaded || Boolean(downloaded.exportedPath)),
    store: eligible && codexWindows && entry.actions.store && actions.store,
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
    (entry.actions?.store || entry.installerKind === "native-installer" || Boolean(entry.systemProductId))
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

// The OpenAI MSIX link always tracks the latest package. Only use it when
// present on this exact record. Never send it through a GitHub proxy.
export function catalogDelivery(
  entry: CatalogArtifactSummary,
  mirrorPrefix?: string | null,
  preferDirectMsix = false,
  overrideUrl?: string,
) {
  const official = isCodexStoreCatalogEntry(entry)
    ? entry.sources.find(source => source.kind === "official" && source.url ===
        "https://persistent.oaistatic.com/codex-app-prod/ChatGPT-" +
        (entry.platform === "windows-arm64" ? "arm64" : "x64") + ".msix")
    : undefined;
  const selectedSourceUrl = selectPreferredSourceUrl(
    entry, mirrorPrefix, overrideUrl ?? (preferDirectMsix ? official?.url : undefined),
  );
  return {
    selectedSourceUrl,
    mirrorPrefix: selectedSourceUrl && isGitHubHostedUrl(selectedSourceUrl) ? mirrorPrefix ?? null : null,
  };
}

const CLIENT_LABELS: Record<ClientKey, string> = {
  codex: "Codex Desktop",
  claude: "Claude Desktop",
  antigravity: "Antigravity Desktop",
};

function isPackageVersion(version: string): boolean {
  return /^[vV]?\d+(\.\d+){3}$/.test(version.trim());
}

export type CatalogInstallMode = "system" | "portable";
export type InstallationChannel = CatalogInstallMode | "store";

export function defaultInstallMode(entry: CatalogArtifactSummary): CatalogInstallMode {
  return entry.actions?.portable && !entry.actions.store && !entry.actions.native ? "portable" : "system";
}

export interface ClientInstallation {
  version: string | null;
  kind: string;
  root?: string | null;
  packageVersion?: string | null;
}

// The active launch/localization path may point at a different copy. An absent
// channel is an install, never an update of whichever copy happens to be active.
export function clientInstallations(client: ClientKey, scan: AllAppsScanReport | null, cached?: CachedCatalogArtifact) {
  const result: Partial<Record<InstallationChannel, ClientInstallation>> = {};
  const active = scan?.[client];
  if (active?.detected) {
    const kind = active.installKind || "native";
    const channel = kind.endsWith("portable") ? "portable" :
      client === "claude" && kind === "msix-store" ? "store" : "system";
    result[channel] = { version: active.appVersion?.trim() || null, root: active.installRoot, kind };
  }
  if (scan?.os !== "windows") return result;
  if (client === "claude") {
    for (const option of scan.claudeInstallOptions ?? []) {
      const channel = option.installKind === "portable" ? "portable" :
        option.installKind === "msix-store" || option.track === "store" ? "store" : "system";
      result[channel] = { kind: option.installKind, root: option.installRoot,
        version: option.appVersion || result[channel]?.version || null };
    }
    if (scan.claudeMsixInstallRoot || scan.claudeMsixAppVersion || scan.claudeMsixPackageVersion) {
      result.store = { kind: "msix-store", root: scan.claudeMsixInstallRoot ?? result.store?.root,
        version: scan.claudeMsixAppVersion ?? result.store?.version ?? null, packageVersion: scan.claudeMsixPackageVersion };
    }
  }
  if (client === "codex") {
    const portable = scan.codexInstallOptions?.find(option => option.installKind === "portable");
    if (portable && !result.portable) {
      result.portable = { kind: "portable", version: portable.appVersion ?? null, root: portable.installRoot };
    }
    const cachedStore = cached?.codexStoreVersions;
    const packageVersion = scan.codexMsixPackageVersion ?? cachedStore?.installedPackageVersion;
    const app = scan.codexMsixAppVersion ?? cachedStore?.installedAppVersion;
    const activeSystem = result.system?.version;
    if (result.system || packageVersion || app || scan.codexMsixInstallRoot) {
      // AppxManifest identity with a stripped final zero isn't an Electron release.
      const fallback = activeSystem && !isPackageVersion(activeSystem) &&
        compareVersions(activeSystem, packageVersion) !== 0 ? activeSystem : null;
      result.system = { kind: "msix-store", version: app ?? fallback, packageVersion,
        root: scan.codexMsixInstallRoot ?? result.system?.root };
    }
    if (result.portable) result.portable.packageVersion = scan.codexPortablePackageVersion;
  }
  return result;
}

/** Newest first. When the two Codex version schemes overlap on the same day,
 * keep catalog order instead of comparing an app build with a package build. */
export function compareCatalogReleases(a: CatalogArtifactSummary, b: CatalogArtifactSummary): number {
  const left = parseVersion(a.version);
  const right = parseVersion(b.version);
  if (!left || !right) return Number(Boolean(right)) - Number(Boolean(left));
  if (isCodexStoreCatalogEntry(a) && isCodexStoreCatalogEntry(b) &&
      isPackageVersion(a.version) !== isPackageVersion(b.version) &&
      left.nums[0] === right.nums[0] && left.nums[1] === right.nums[1]) return 0;
  return compareParsedVersions(right, left);
}

export function selectClientCatalogEntry(
  client: ClientKey,
  catalog: Pick<FetchedCatalogManifest, "apps"> | null,
  platform: CatalogPlatform,
  mode?: CatalogInstallMode,
): CatalogArtifactSummary | null {
  let best: CatalogArtifactSummary | null = null;
  for (const entry of catalog?.apps ?? []) {
    if (entry.platform !== platform || !matchesDesktopClientEntry(client, entry)) continue;
    if (mode && !supportsInstallMode(entry, mode)) continue;
    if (!mode && client === "codex" && platform.startsWith("windows-") &&
        best && Boolean(entry.actions?.store) !== Boolean(best.actions?.store)) {
      if (entry.actions?.store) best = entry;
      continue;
    }
    if (!best || compareCatalogReleases(entry, best) < 0) best = entry;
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
  catalog: Pick<FetchedCatalogManifest, "apps"> | null,
  platform: CatalogPlatform,
  options?: ClientUpdateEvalOptions,
): ClientUpdateInfo {
  const preferredMode = options?.installModes?.[client];
  const remoteEntry = selectClientCatalogEntry(client, catalog, platform, preferredMode);
  const mode = preferredMode ?? (remoteEntry ? defaultInstallMode(remoteEntry) :
    scan?.[client]?.installKind?.endsWith("portable") ? "portable" : "system");
  const catalogVersion = remoteEntry?.version?.trim() || null;
  const isCodexStoreEntry = remoteEntry !== null && isCodexStoreCatalogEntry(remoteEntry);
  const cached = remoteEntry ? findCachedCatalogArtifact(remoteEntry, options?.cachedArtifacts) : undefined;
  const local = clientInstallations(client, scan, cached)[mode];
  const installed = Boolean(local);
  const installKind = local?.kind ?? null;
  const hasBackup = Boolean(scan?.[client]?.hasBackup);
  const systemMsix = mode === "system" && isCodexStoreEntry;
  const storeVersions = systemMsix ? cached?.codexStoreVersions : undefined;
  const installedPackageVersion = local?.packageVersion ?? null;
  const appVersion = local?.version ?? null;
  const showPackage = client === "codex" && (mode === "system" || isPackageVersion(catalogVersion ?? ""));
  const localVersion = showPackage ? installedPackageVersion ?? appVersion : appVersion;
  const inAppVersion = showPackage && installedPackageVersion ? appVersion : null;
  const latestVersion = isCodexStoreEntry && mode === "portable" ? catalogVersion :
    remoteEntry ? catalogVersionForDisplay(remoteEntry, cached) : null;
  const packageOrder = storeVersions
    ? compareVersions(installedPackageVersion, storeVersions.cachedPackageVersion)
    : null;
  // Older catalogs advertise the Electron release. Newer catalogs may publish the four-part MSIX version.
  const catalogComparisonVersion = isCodexStoreEntry && isPackageVersion(catalogVersion ?? "")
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
  } else if (!catalogComparisonVersion) {
    status = "unknown-local-version";
  } else {
    const cmp = compareVersions(catalogComparisonVersion, catalogVersion);
    if (cmp === -1) status = "update-available";
    else if (cmp === 0) status = "up-to-date";
    else if (cmp === 1) status = "ahead";
    else status = catalogComparisonVersion === catalogVersion ? "up-to-date" : "unknown-local-version";
  }
  // An inspected MSIX can rule out an update even if the app release is unknown.
  // A higher package build cannot override a known older or identical app release.
  if ((status === "update-available" || status === "unknown-local-version") &&
      storeVersions && (packageOrder === 0 || packageOrder === 1)) {
    status = "no-newer-mirror-package";
    versionNote = `缓存 MSIX 包 v${storeVersions.cachedPackageVersion}，已安装 MSIX 包 v${installedPackageVersion}。`;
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
    const confirmedSha = mode === "system" ? options?.confirmedUpToDateShas?.[client]?.toLowerCase() : undefined;
    const activeRoot = normalizePathForCompare(local?.root);
    const isStoreBacked = Boolean(remoteEntry.systemProductId) || isCodexStoreEntry;
    const portableMsix = isCodexStoreEntry && mode === "portable";
    const sameManagedSha =
      (!isStoreBacked || portableMsix) &&
      /^[a-f0-9]{64}$/.test(remoteSha) &&
      Boolean(activeRoot) &&
      options?.managedInstalls?.some((rec) => {
        if (clientKeyForAppId(rec.appId) !== client ||
            (rec.installMethod === "portable-zip") !== (mode === "portable")) return false;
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
        versionNote = "官方 MSIX 暂无更高版本的安装包。";
      } else {
        versionNote = localVersion
          ? `镜像目录标称 v${latestVersion}，当前实际版本为 v${localVersion}（已是该源最新包）`
          : "当前已安装该源最新安装包";
      }
    }
  }

  const verified = cached?.codexStoreVersions;
  const download = remoteEntry ? options?.downloadedArtifacts?.[catalogItemKey(remoteEntry.id, remoteEntry.version, remoteEntry.platform)] : undefined;
  if (remoteEntry && ((verified && mismatchedCodexVersion(remoteEntry, verified.cachedPackageVersion, verified.cachedAppVersion)) ||
      (matchesCatalogDownload(remoteEntry, download) && mismatchedCodexVersion(remoteEntry, download.msixPackageVersion, download.msixAppVersion)))) {
    status = "version-mismatch";
    versionNote = VERSION_MISMATCH_LABEL;
  }
  const combinedVersionNote =
    versionNote ??
    (inAppVersion && installedPackageVersion
      ? `官方 MSIX 包 ${installedPackageVersion}（应用内「关于」显示版本 ${inAppVersion}）`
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

export type CatalogSelection = Pick<CatalogArtifactSummary, "id" | "platform" | "version" | "sha256">;
export function supportsInstallMode(entry: CatalogArtifactSummary, mode: CatalogInstallMode) {
  const actions = catalogInstallActions(entry, "not-installed");
  return mode === "portable" ? actions.portable : actions.store || actions.native;
}

export function findCatalogEntry(catalog: FetchedCatalogManifest | null, target: CatalogSelection) {
  return catalog?.apps.find(entry =>
    entry.id === target.id && entry.platform === target.platform && entry.version === target.version &&
    entry.sha256.toLowerCase() === target.sha256.toLowerCase(),
  );
}

export function evaluateCatalogEntry(
  entry: CatalogArtifactSummary,
  scan: AllAppsScanReport | null,
  options?: ClientUpdateEvalOptions,
  downloaded?: CatalogDownloadResult,
  mode: CatalogInstallMode = defaultInstallMode(entry),
): ClientUpdateInfo | null {
  const client = clientKeyForAppId(entry.id);
  if (!client || entry.kind !== "desktop" || !scan || !isCurrentHostPlatform(scan, entry.platform)) return null;
  const info = evaluateClientUpdate(client, scan, { apps: [entry] }, entry.platform as CatalogPlatform,
    { ...options, installModes: { [client]: mode } });
  const cached = findCachedCatalogArtifact(entry, options?.cachedArtifacts);
  const status = catalogTargetStatus(entry, scan, info.status, mode, cached) ?? info.status;
  if (status === "version-mismatch" || (matchesCatalogDownload(entry, downloaded) &&
      mismatchedCodexVersion(entry, downloaded.msixPackageVersion, downloaded.msixAppVersion))) {
    return { ...info, status: "version-mismatch", versionNote: VERSION_MISMATCH_LABEL };
  }
  // The cache refresh is asynchronous. A package inspected during this action
  // may reveal that the release labelled as an update is already installed.
  if (mode === "system" && isCodexStoreCatalogEntry(entry) && matchesCatalogDownload(entry, downloaded) && downloaded.msixPackageVersion) {
    const cmp = compareVersions(scan.codexMsixPackageVersion ?? cached?.codexStoreVersions?.installedPackageVersion,
      downloaded.msixPackageVersion);
    return {
      ...info,
      latestVersion: downloaded.msixPackageVersion,
      status: cmp === 1 ? "ahead" : cmp === 0 && status !== "ahead" ? "up-to-date" : status,
    };
  }
  return { ...info, status };
}

export function evaluateAllClientUpdates(
  scan: AllAppsScanReport | null,
  catalog: FetchedCatalogManifest | null,
  platform: CatalogPlatform,
  options?: ClientUpdateEvalOptions,
): AllClientUpdatesSummary {
  const current = (client: ClientKey): ClientUpdateInfo => {
    const active = activeInstallation(scan, client);
    if (!active) return evaluateClientUpdate(client, scan, catalog, platform, options);
    const mode = active.channel === "portable" ? "portable" : "system";
    const info = evaluateClientUpdate(client, scan, catalog, platform, {
      ...options, installModes: { ...options?.installModes, [client]: mode },
    });
    if (client === "claude" && active.channel !== "system") {
      const portable = active.channel === "portable";
      const from = portable ? clientInstallations(client, scan).store?.version : null;
      const cmp = compareVersions(active.appVersion, from);
      const status = !from ? "not-in-catalog" : cmp === null ? "unknown-local-version" :
        cmp < 0 ? "update-available" : cmp > 0 ? "ahead" : "up-to-date";
      return { ...info, installed: true, installKind: active.installKind, localVersion: active.appVersion,
        inAppVersion: null, latestVersion: from ?? null, remoteEntry: null, status,
        versionNote: !portable ? "微软商店版请在 Microsoft Store 检查更新" :
          !from ? "未检测到可用的本机商店版，无法同步便携版" :
          cmp === null ? "无法核对便携版版本，请重新扫描" : "更新来源为本机微软商店版" };
    }
    return active.ambiguousInstaller
      ? { ...info, versionNote: "安装程序无法指定用户版或系统版，仅支持下载" }
      : info;
  };
  const codex = current("codex");
  const claude = current("claude");
  const antigravity = current("antigravity");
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
