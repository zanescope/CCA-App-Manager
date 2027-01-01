import { compareParsedVersions, compareVersions, isStableVersion, parseVersion } from "../../../mirror-kit/scripts/lib/client-version.mjs";
export { compareVersions };
import { activeInstallation, clientVersionEvidence, isPortableCopy, sameInstallationRoot } from "./activeInstallation";
import {
  catalogIsMsix, catalogMismatch, catalogVersions, decideVersion, packageNumber, type VersionDecision,
} from "./versionDecision";
export { catalogVersions, clientVersionEvidence, type VersionDecision };
import { cleanDisplayPath } from "../../shared/format";
import type {
  AllAppsScanReport,
  CachedCatalogArtifact,
  CatalogArtifactSummary,
  CatalogDownloadResult,
  ClientVersionInfo,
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
  return catalogMismatch(entry, pkg, app);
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
  const evidence = cached && findCachedCatalogArtifact(entry, [cached]);
  // A stale or contradictory inspection must not supply half of an actual
  // version pair for a different file. Recheck both values after download.
  const inspected = evidence?.codexStoreVersions;
  const pkgVer = matchedDownload ? matchedDownload.msixPackageVersion : inspected?.cachedPackageVersion;
  const appVer = matchedDownload ? matchedDownload.msixAppVersion : inspected?.cachedAppVersion;
  if (!appVer || !pkgVer || !mismatchedCodexVersion(entry, pkgVer, appVer)) return null;
  if (inspected && (inspected.cachedPackageVersion !== pkgVer ||
      (inspected.cachedAppVersion && inspected.cachedAppVersion !== appVer))) return null;
  const action = mode === "portable" ? "portable" : "store";
  if (!entry.actions?.[action] || (matchedDownload && !matchedDownload.actions?.[action])) return null;
  const local = clientInstallations("codex", scan, evidence)[mode];
  const decision = decideVersion(local, {
    appVersion: appVer, packageVersion: pkgVer, needsPackage: mode === "system", sha256: entry.sha256,
  });
  if (!decision.canAutoInstall) return null;
  return {
    targetVersion: mode === "system" && isPackageVersion(entry.version) ? pkgVer : appVer,
    status: local ? "update-available" : "not-installed",
  };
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
  decision: VersionDecision;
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
  return matchesDesktopClientEntry("codex", entry) && catalogIsMsix(entry);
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
  return packageNumber(version);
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
  sourcePackageVersion?: string | null;
  sourceAppVersion?: string | null;
  artifactSha256?: string | null;
  evidence?: ClientVersionInfo["evidence"];
  packageFormat?: string | null;
}

function withEvidence(
  result: Partial<Record<InstallationChannel, ClientInstallation>>,
  client: ClientKey,
  scan: AllAppsScanReport,
) {
  const versions = scan.clientVersions?.filter(row => row.app === client);
  if (!versions?.length) return result;
  const active = clientVersionEvidence(scan, client);
  const channelOf = (row: ClientVersionInfo): InstallationChannel => row.channel === "portable" ? "portable" :
    row.channel === "store" && client === "claude" ? "store" : "system";
  const selected = scan[client];
  const activeChannel = selected.detected ? (isPortableCopy(selected.installKind ?? "") ? "portable" :
    selected.installKind === "msix-store" && client === "claude" ? "store" : "system") : null;
  for (const channel of ["system", "portable", "store"] as const) {
    const prior = result[channel];
    const isActive = activeChannel === channel;
    const matches = versions.filter(row => !row.active && channelOf(row) === channel &&
      (!prior?.root || sameInstallationRoot(scan, prior.root, row.installRoot)) &&
      (clientVersionEvidence(scan, client, row.track) === row ||
        (row.channel === "store" && sameInstallationRoot(scan, row.installRoot,
          client === "claude" ? scan.claudeMsixInstallRoot : scan.codexMsixInstallRoot))));
    const evidence = isActive ? active && channelOf(active) === channel ? active : undefined
      : matches.length === 1 ? matches[0] : undefined;
    if (!evidence) {
      if (prior) result[channel] = {
        kind: prior.kind, root: isActive ? selected.installRoot : prior.root, version: null, evidence: "unknown",
      };
      continue;
    }
    result[channel] = {
      version: evidence.evidence === "known" && evidence.appSource !== "unknown" ? evidence.appVersion : null,
      kind: evidence.installKind, root: evidence.installRoot, evidence: evidence.evidence,
      packageFormat: evidence.packageFormat, artifactSha256: evidence.artifactSha256,
      packageVersion: evidence.packageVersion, sourcePackageVersion: evidence.sourcePackageVersion,
    };
  }
  if (client === "claude" && result.portable) result.portable.sourceAppVersion = result.store?.version ?? null;
  return result;
}

// The active launch/localization path may point at a different copy. An absent
// channel is an install, never an update of whichever copy happens to be active.
export function clientInstallations(client: ClientKey, scan: AllAppsScanReport | null, cached?: CachedCatalogArtifact) {
  const result: Partial<Record<InstallationChannel, ClientInstallation>> = {};
  const active = scan?.[client];
  if (active?.detected) {
    const kind = active.installKind || "native";
    const channel = isPortableCopy(kind) ? "portable" :
      client === "claude" && kind === "msix-store" ? "store" : "system";
    result[channel] = { version: active.appVersion?.trim() || null, root: active.installRoot, kind };
  }
  if (!scan) return result;
  if (scan.os !== "windows") return withEvidence(result, client, scan);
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
    if (result.portable) {
      result.portable.packageVersion = scan.codexPortablePackageVersion;
      result.portable.sourcePackageVersion = scan.codexPortablePackageVersion;
    }
  }
  return withEvidence(result, client, scan);
}

// The initial list sort has no information about the other rows. Keep
// every Codex day together. The full group below can safely decide whether
// counters within a day share a scheme.
export function compareCatalogReleases(a: CatalogArtifactSummary, b: CatalogArtifactSummary): number {
  const group = a.id.localeCompare(b.id) || a.platform.localeCompare(b.platform);
  if (group) return group;
  const left = parseVersion(a.version);
  const right = parseVersion(b.version);
  if (!left || !right) return Number(Boolean(right)) - Number(Boolean(left));
  if (matchesDesktopClientEntry("codex", a) && a.platform.startsWith("windows-")) {
    return right.nums[0] - left.nums[0] || (right.nums[1] ?? 0) - (left.nums[1] ?? 0);
  }
  return compareParsedVersions(right, left);
}

export function stableCatalogEntry(entry: CatalogArtifactSummary) {
  return entry.kind !== "desktop" || (isStableVersion(entry.version) &&
    (entry.appVersion === undefined || isStableVersion(entry.appVersion)) &&
    (entry.packageVersion === undefined || isStableVersion(entry.packageVersion)));
}

function compareRevision(a: CatalogArtifactSummary, b: CatalogArtifactSummary) {
  return Number(Boolean(b.packageVersion)) - Number(Boolean(a.packageVersion)) ||
    compareVersions(b.packageVersion, a.packageVersion) || 0;
}

// Download IPC selects by this exact triple. Ambiguous entries cannot be
// made selectable by sorting, collapsing digests or filtering by mode.
function uniqueDownloadKeys(entries: CatalogArtifactSummary[]) {
  const key = (row: CatalogArtifactSummary) => JSON.stringify([row.id, row.platform, row.version]);
  const counts = new Map<string, number>();
  for (const row of entries) {
    const id = key(row);
    counts.set(id, (counts.get(id) ?? 0) + 1);
  }
  return entries.filter(row => row.kind !== "desktop" || counts.get(key(row)) === 1);
}

// Use the same ordering as release_history::project and desktop-history.
// Proven applications occupy the first slots. Package-only entries and
// legacy labels can fill remaining slots without moving a known release.
export function visibleCatalogReleases(entries: CatalogArtifactSummary[]) {
  if (entries[0]?.kind !== "desktop") return entries;
  return orderReleases(uniqueDownloadKeys(entries));
}

function orderReleases(entries: CatalogArtifactSummary[]) {
  const stable = entries.filter(stableCatalogEntry);
  const known = stable.filter(item => item.appVersion)
    .sort((a, b) => compareVersions(b.appVersion, a.appVersion) || compareRevision(a, b));
  const rows = stable.filter(item => !item.appVersion);
  const byPackage = rows.every(item => item.packageVersion);
  const schemes = new Map<string, Set<number>>();
  const days = new Map<CatalogArtifactSummary, string>();
  for (const item of rows) {
    const parts = parseVersion(item.version)!.nums;
    const day = parts[0] + "." + parts[1];
    days.set(item, day);
    if (isCodexStoreCatalogEntry(item) && (parts.length === 3 || parts.length === 4)) {
      if (!schemes.has(day)) schemes.set(day, new Set());
      schemes.get(day)!.add(parts.length);
    }
  }
  rows.sort((a, b) => {
    if (byPackage) return compareRevision(a, b) || compareVersions(b.version, a.version) || 0;
    const day = days.get(a)!;
    if (day === days.get(b) && schemes.get(day)?.size === 2) return 0;
    return compareVersions(b.version, a.version) ?? 0;
  });
  const result: CatalogArtifactSummary[] = [];
  for (const item of [...known, ...rows]) {
    if (result.some(other => (item.sha256 && other.sha256?.toLowerCase() === item.sha256.toLowerCase()) ||
      compareVersions(other.version, item.version) === 0 ||
      compareVersions(other.appVersion, item.appVersion) === 0)) continue;
    result.push(item);
    if (result.length === 5) break;
  }
  return result;
}

export function projectCatalog(manifest: FetchedCatalogManifest): FetchedCatalogManifest {
  const groups = new Map<string, CatalogArtifactSummary[]>();
  const slot = (entry: CatalogArtifactSummary) => entry.id + ":" + entry.platform;
  for (const entry of uniqueDownloadKeys(manifest.apps)) {
    if (entry.kind !== "desktop") continue;
    const key = slot(entry);
    const group = groups.get(key);
    if (group) group.push(entry);
    else groups.set(key, [entry]);
  }
  for (const [key, entries] of groups) groups.set(key, orderReleases(entries));
  const apps: CatalogArtifactSummary[] = [];
  for (const entry of manifest.apps) {
    const next = entry.kind === "desktop" ? groups.get(slot(entry))?.shift() : entry;
    if (next) apps.push(next);
  }
  return apps.length === manifest.apps.length && apps.every((item, i) => item === manifest.apps[i])
    ? manifest : { ...manifest, apps };
}

export function selectClientCatalogEntry(
  client: ClientKey,
  catalog: Pick<FetchedCatalogManifest, "apps"> | null,
  platform: CatalogPlatform,
  mode?: CatalogInstallMode,
): CatalogArtifactSummary | null {
  let candidates = uniqueDownloadKeys(catalog?.apps ?? []).filter(entry =>
    entry.platform === platform && matchesDesktopClientEntry(client, entry) && stableCatalogEntry(entry) &&
    (!mode || supportsInstallMode(entry, mode)));
  if (!mode && client === "codex" && platform.startsWith("windows-") && candidates.some(entry => entry.actions?.store)) {
    candidates = candidates.filter(entry => entry.actions?.store);
  }
  const releases = orderReleases(candidates);
  return releases[0] ?? null;
}

export function normalizePathForCompare(raw: string | null | undefined): string {
  if (!raw) return "";
  return cleanDisplayPath(raw.trim())
    .replace(/\\/g, "/")
    .replace(/\/+$/, "")
    .toLowerCase();
}

function decisionStatus(decision: VersionDecision): ClientUpdateStatus {
  switch (decision.kind) {
    case "upgrade": return "update-available";
    case "install": return "not-installed";
    case "downgrade": return "ahead";
    case "mismatch": return "version-mismatch";
    case "unknown": return "unknown-local-version";
    case "conflict": return "no-newer-mirror-package";
    case "unavailable": return "not-in-catalog";
    default: return "up-to-date";
  }
}

export function claudePortableDecision(scan: AllAppsScanReport | null) {
  const { portable, store } = clientInstallations("claude", scan);
  return decideVersion(portable, store && {
    appVersion: store.version, packageVersion: store.packageVersion ?? null,
    sha256: store.artifactSha256, conflict: store.evidence === "conflict",
  } || null);
}

// Store clones and recovered portable directories record the original app.asar
// digest in the same field that archive imports use for the whole installer.
function managedArchiveDigest(record?: ManagedInstallRecord | null) {
  if (!record) return;
  const source = record.provenance;
  if (record.installMethod === "portable-zip" && clientKeyForAppId(record.appId) === "codex" &&
      source && "userSuppliedLocal" in source) {
    const path = source.userSuppliedLocal.source_path;
    if (normalizePathForCompare(path) === normalizePathForCompare(record.installRoot) ||
        !/\.(?:msix|zip|verified)$/i.test(path)) return;
  }
  return record.artifactSha256;
}

export function evaluateClientUpdate(
  client: ClientKey,
  scan: AllAppsScanReport | null,
  catalog: Pick<FetchedCatalogManifest, "apps"> | null,
  platform: CatalogPlatform,
  options?: ClientUpdateEvalOptions,
): ClientUpdateInfo {
  const selected = clientVersionEvidence(scan, client);
  const preferredMode = options?.installModes?.[client] ??
    (selected?.channel === "portable" ? "portable" : undefined);
  const remoteEntry = selectClientCatalogEntry(client, catalog, platform, preferredMode);
  const mode = preferredMode ?? (remoteEntry ? defaultInstallMode(remoteEntry) :
    isPortableCopy(scan?.[client]?.installKind ?? "") ? "portable" : "system");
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
    const activeRoot = local?.root;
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
        if (managedArchiveDigest(rec)?.toLowerCase() !== remoteSha) return false;
        return Boolean(scan && sameInstallationRoot(scan, rec.installRoot, activeRoot));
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
  const versions = remoteEntry ? catalogVersions(remoteEntry, cached, download) : null;
  const modern = Boolean(local?.evidence || remoteEntry?.appVersion || remoteEntry?.packageVersion || remoteEntry?.packageFormat);
  const inspected = remoteEntry && matchesCatalogDownload(remoteEntry, download) ? download : null;
  const bound = remoteEntry && local?.root && scan ? options?.managedInstalls?.find(record =>
    clientKeyForAppId(record.appId) === client && (record.installMethod === "portable-zip") === (mode === "portable") &&
    record.version === local.version && sameInstallationRoot(scan, record.installRoot, local.root)) : null;
  const decision = decideVersion(local, versions && remoteEntry ? {
    ...versions,
    sha256: remoteEntry.sha256,
    installedDigest: managedArchiveDigest(bound),
    needsPackage: isCodexStoreEntry && mode === "system" && (modern || Boolean(inspected?.msixAppVersion)) &&
      Boolean(versions.packageVersion || inspected || !local?.packageVersion),
    incomplete: Boolean(modern && isCodexStoreEntry && inspected &&
      (!inspected.msixAppVersion || !inspected.msixPackageVersion)),
  } : null);
  if (remoteEntry && (modern || decision.kind === "mismatch" || decision.kind === "package-revision" ||
      decision.kind === "repack" || (decision.kind === "downgrade" && decision.targetAppVersion && decision.targetPackageVersion))) {
    status = decisionStatus(decision);
    versionNote = decision.note;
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
    localVersion: modern ? decision.localAppVersion : localVersion,
    inAppVersion: modern ? null : inAppVersion,
    latestVersion: modern ? decision.targetAppVersion : latestVersion,
    remoteEntry,
    status,
    decision,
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
  const downloadedArtifacts = matchesCatalogDownload(entry, downloaded)
    ? { [catalogItemKey(entry.id, entry.version, entry.platform)]: downloaded } : options?.downloadedArtifacts;
  const info = evaluateClientUpdate(client, scan, { apps: [entry] }, entry.platform as CatalogPlatform,
    { ...options, downloadedArtifacts, installModes: { [client]: mode } });
  if (entry.appVersion || entry.packageVersion || entry.packageFormat || scan.clientVersions?.some(row => row.app === client)) {
    return info;
  }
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
      const decision = portable ? claudePortableDecision(scan) :
        decideVersion(clientInstallations(client, scan).store, null);
      const status = decisionStatus(decision);
      return { ...info, installed: true, installKind: active.installKind, localVersion: active.appVersion,
        inAppVersion: null, latestVersion: from ?? null, remoteEntry: null, status, decision,
        versionNote: !portable ? "微软商店版请在 Microsoft Store 检查更新" :
          !from ? "未检测到可用的本机商店版，无法同步便携版" :
          decision.note ?? "更新来源为本机微软商店版" };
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
    (item) => item.status === "update-available" && item.decision.canAutoInstall,
  );
  return {
    byClient,
    availableUpdates,
    availableCount: availableUpdates.length,
  };
}
