import { compareVersions, isStableVersion } from "../../../mirror-kit/scripts/lib/client-version.mjs";
import type { CachedCatalogArtifact, CatalogArtifactSummary, CatalogDownloadResult } from "../../shared/ipc";
import type { ClientInstallation } from "./clientUpdates";

type DecisionKind = "install" | "upgrade" | "same" | "package-revision" | "repack" |
  "downgrade" | "conflict" | "unknown" | "mismatch" | "unavailable";

export interface VersionDecision {
  kind: DecisionKind;
  localAppVersion: string | null;
  localPackageVersion: string | null;
  targetAppVersion: string | null;
  targetPackageVersion: string | null;
  sourcePackageVersion: string | null;
  sourceAppVersion: string | null;
  canAutoInstall: boolean;
  canReplace: boolean;
  requiresDowngradeConsent: boolean;
  note: string | null;
}

export function packageNumber(version: string) {
  return /^[vV]?\d+(\.\d+){3}$/.test(version.trim());
}

export function catalogIsMsix(entry: CatalogArtifactSummary) {
  if (!entry.platform.startsWith("windows-")) return false;
  if (entry.packageFormat) return /^\.?(msix|msixbundle|appx|appxbundle)$/i.test(entry.packageFormat);
  return /^(?:codex|codex-desktop)$/i.test(entry.id) && entry.kind === "desktop" &&
    Boolean(entry.actions?.store || entry.installerKind === "native-installer" || entry.systemProductId);
}

function declaredVersions(entry: CatalogArtifactSummary) {
  const app = entry.appVersion?.trim();
  const pkg = entry.packageVersion?.trim();
  if (app || pkg) return { appVersion: app || null, packageVersion: pkg || null };
  const label = entry.version.trim();
  if (catalogIsMsix(entry) && packageNumber(label)) return { appVersion: null, packageVersion: label };
  return { appVersion: label || null, packageVersion: null };
}

export function catalogMismatch(entry: CatalogArtifactSummary, pkg?: string, app?: string) {
  if (!catalogIsMsix(entry)) return;
  const declared = declaredVersions(entry);
  // The exact AppX identity and embedded application version are independent.
  // Numeric equivalence cannot make a different signed label authoritative.
  if (app && declared.appVersion && app !== declared.appVersion) return app;
  if (pkg && declared.packageVersion && pkg !== declared.packageVersion) return pkg;
}

export function catalogVersions(entry: CatalogArtifactSummary, cached?: CachedCatalogArtifact, download?: CatalogDownloadResult) {
  const matches = (item?: { sha256: string; sizeBytes: number }) =>
    item?.sha256?.toLowerCase() === entry.sha256?.toLowerCase() && item?.sizeBytes === entry.sizeBytes;
  const inspected = download && matches(download) && download.platform === entry.platform &&
    download.version === entry.version && download.appId === entry.id ? download : undefined;
  const cache = matches(cached) && catalogIsMsix(entry) ? cached?.codexStoreVersions : undefined;
  const expected = declaredVersions(entry);
  const msix = catalogIsMsix(entry);
  const actualApp = msix ? inspected?.msixAppVersion ?? cache?.cachedAppVersion : undefined;
  const actualPackage = msix ? inspected?.msixPackageVersion ?? cache?.cachedPackageVersion : undefined;
  const contradiction = (claim?: string | null, seen?: string | null) =>
    claim && seen && claim !== seen ? seen : undefined;
  const mismatch = catalogMismatch(entry, actualPackage, actualApp) ||
    contradiction(expected.appVersion, inspected?.appVersion) ||
    contradiction(expected.packageVersion, inspected?.packageVersion) ||
    contradiction(inspected?.appVersion, actualApp) || contradiction(inspected?.packageVersion, actualPackage) ||
    contradiction(cache?.cachedAppVersion, actualApp) || contradiction(cache?.cachedPackageVersion, actualPackage);
  return {
    label: entry.version,
    appVersion: actualApp ?? inspected?.appVersion ?? expected.appVersion,
    packageVersion: actualPackage ?? inspected?.packageVersion ?? expected.packageVersion,
    packageFormat: inspected?.packageFormat ?? entry.packageFormat ?? (msix ? "msix" : null),
    mismatch: mismatch ?? null,
  };
}

const notes: Partial<Record<DecisionKind, string>> = {
  "package-revision": "应用版本相同，安装包有新修订。请预览后再重装。",
  repack: "版本相同，但安装包摘要已变化。请核对并确认重装。",
  conflict: "安装包与应用版本的升级方向冲突，仅支持下载。",
  unknown: "缺少可核对的应用或包版本，请先下载校验或重新扫描。",
  mismatch: "安装包与清单版本不符，请重新选择",
};

interface Candidate {
  appVersion: string | null;
  packageVersion: string | null;
  sha256?: string | null;
  mismatch?: string | null;
  needsPackage?: boolean;
  incomplete?: boolean;
  conflict?: boolean;
  installedDigest?: string | null;
}

export function decideVersion(local: ClientInstallation | undefined, target: Candidate | null): VersionDecision {
  const localAppVersion = local?.version ?? null;
  const localPackageVersion = local?.packageVersion ?? null;
  const sourcePackageVersion = local?.sourcePackageVersion ?? null;
  const sourceAppVersion = local?.sourceAppVersion ?? null;
  const targetAppVersion = target?.appVersion ?? null;
  const targetPackageVersion = target?.packageVersion ?? null;
  const packageBasis = local?.kind === "portable" ? sourcePackageVersion ?? localPackageVersion : localPackageVersion;
  const app = compareVersions(localAppVersion, targetAppVersion);
  const pkg = compareVersions(packageBasis, targetPackageVersion);
  // AppX deployment enforces monotonic identities. Bundle build counters can
  // legitimately restart when an application moves to a new release.
  const appx = local?.kind === "msix-store" || (local?.kind === "portable" &&
    (Boolean(sourcePackageVersion) || local.packageFormat === "msix"));
  const receipt = local?.artifactSha256 ?? target?.installedDigest;
  const sameBytes = receipt && /^[0-9a-f]{64}$/i.test(receipt) &&
    receipt.toLowerCase() === target?.sha256?.toLowerCase();
  let kind: DecisionKind;
  if (!target) kind = "unavailable";
  else if (target.mismatch) kind = "mismatch";
  else if (target.conflict || local?.evidence === "conflict") kind = "conflict";
  else if (target.incomplete || !isStableVersion(targetAppVersion) ||
    (targetPackageVersion && !isStableVersion(targetPackageVersion)) ||
    (local && (app === null || (target.needsPackage && pkg === null)))) kind = "unknown";
  else if (!local) kind = "install";
  else if (sameBytes && (app !== 0 || (pkg !== null && pkg !== 0))) kind = "conflict";
  else if (app === 1) kind = "downgrade";
  else if (app === -1) kind = (pkg === 1 && appx) || (pkg === 0 && local.kind === "msix-store") ? "conflict" : "upgrade";
  else if (pkg === 1) kind = "downgrade";
  else if (pkg === -1) kind = "package-revision";
  else if (receipt && target.sha256 && /^[0-9a-f]{64}$/i.test(receipt) &&
    receipt.toLowerCase() !== target.sha256.toLowerCase()) kind = "repack";
  else kind = "same";
  return {
    kind, localAppVersion, localPackageVersion, sourceAppVersion, sourcePackageVersion, targetAppVersion, targetPackageVersion,
    canAutoInstall: kind === "install" || kind === "upgrade",
    canReplace: kind === "same" || kind === "package-revision" || kind === "repack" || kind === "downgrade",
    requiresDowngradeConsent: kind === "downgrade",
    note: notes[kind] ?? null,
  };
}
