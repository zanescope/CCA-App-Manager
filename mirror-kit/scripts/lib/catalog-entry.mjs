// SPDX-License-Identifier: AGPL-3.0-only
import { parseVersion, compareVersions, isStableVersion } from "./client-version.mjs";
export const ALLOWED_APP_KINDS = new Set(["desktop", "cli"]);
export const ALLOWED_INSTALLER_KINDS = new Set(["portable-zip", "native-installer", "cli-binary"]);
export const ALLOWED_PLATFORMS = new Set(["windows-x64", "windows-arm64", "macos-arm64", "macos-x64", "linux-x64", "linux-arm64"]);
export const SHA256_RE = /^[0-9a-fA-F]{64}$/;

const storeFormats = new Set(["msix", "msixbundle", "appx", "appxbundle"]);
const formats = {
  windows: new Set(["zip", "exe", "msi", ...storeFormats]),
  macos: new Set(["zip", "dmg", "pkg"]),
  linux: new Set(["zip", "deb", "rpm", "appimage"]),
};

export function packageFormatOf(location) {
  if (!location) return;
  const url = URL.canParse(location) ? new URL(location) : null;
  let path = url ? url.pathname : location;
  if (url?.hostname === "api.gitcode.com") path = path.replace(/\/download$/, "");
  const ext = /\.([a-z0-9]+)$/i.exec(path)?.[1].toLowerCase();
  return Object.values(formats).some(set => set.has(ext)) ? ext : undefined;
}

// Metadata is optional, never inferred from a version's component count.
// Check explicit declarations both when constructing a mirror and before
// an independently supplied catalog can reach the offline signer.
export function packageMetadata(raw) {
  const { appVersion, packageVersion, packageFormat, kind, installerKind, version, platform } = raw;
  const declared = [appVersion, packageVersion].filter(v => v !== undefined);
  if (kind !== "desktop" && !declared.length && packageFormat === undefined) return {};
  const locations = [raw.fileName, raw.objectKey, ...(raw.sources ?? []).map(s => s.url)];
  const extensions = new Set(locations.map(packageFormatOf).filter(Boolean));
  const allowed = formats[platform.split("-")[0]];
  const inferred = extensions.size === 1 ? [...extensions][0] : undefined;
  const format = packageFormat === undefined && allowed?.has(inferred) ? inferred : packageFormat;
  const store = storeFormats.has(format) || [...extensions].some(ext => storeFormats.has(ext));
  const codexStore = store && platform.startsWith("windows-") && ["codex-desktop", "codex"].includes(raw.id);
  const legacyLabel = /^[vV]?\d+(?:\.\d+){3}$/.test(version) ? packageVersion : appVersion;
  if (kind !== "desktop" || declared.some(v => typeof v !== "string" || v !== v.trim() ||
      v.length > 128 || !parseVersion(v)) || (declared.length && !declared.includes(version)) ||
      (declared.length && codexStore && legacyLabel !== version) ||
      (format !== undefined && (!allowed?.has(format) ||
        [...extensions].some(ext => ext !== format) || (installerKind === "portable-zip" && format !== "zip"))) ||
      (packageVersion !== undefined && store &&
        (!/^\d+(?:\.\d+){3}$/.test(packageVersion) || packageVersion.split(".").some(n => Number(n) > 65535)))) {
    throw new Error("Inconsistent desktop package metadata for " + raw.id);
  }
  return {
    ...(appVersion && {appVersion}),
    ...(packageVersion && {packageVersion}),
    ...(format && {packageFormat: format}),
  };
}

// Both the standalone generator and mirror builder must emit the same slots.
export function catalogEntry(raw, seenSlots) {
  const id = String(raw.id || "").trim();
  const version = String(raw.version || "").trim();
  const kind = String(raw.kind || "").trim();
  const platform = String(raw.platform || "").trim();
  const installerKind = String(raw.installerKind || "").trim();
  const sizeBytes = raw.sizeBytes;
  const sha256 = String(raw.sha256 || "").trim().toLowerCase();
  if (!id || !version) throw new Error("Artifact entry missing id or version.");
  if (!ALLOWED_APP_KINDS.has(kind)) throw new Error(`Invalid app kind for ${id}: ${kind}`);
  if (!ALLOWED_PLATFORMS.has(platform)) throw new Error(`Unsupported platform for ${id}: ${platform}`);
  if (!ALLOWED_INSTALLER_KINDS.has(installerKind)) {
    throw new Error(`Invalid installerKind for ${id}: ${installerKind}`);
  }
  if (!Number.isSafeInteger(sizeBytes) || sizeBytes <= 0) {
    throw new Error(`Invalid sizeBytes for ${id}: ${raw.sizeBytes}`);
  }
  if (typeof raw.sha256 !== "string" || !SHA256_RE.test(sha256)) {
    throw new Error(`Invalid 64-hex sha256 for ${id}: ${raw.sha256}`);
  }
  const slotKey = `${id}:${version}:${platform}`;
  if (seenSlots.has(slotKey)) {
    throw new Error(`Duplicate catalog slot: ${slotKey}`);
  }
  seenSlots.add(slotKey);

  const appEntry = {
    id,
    kind,
    platform,
    version,
    installerKind,
    sizeBytes,
    sha256,
    ...packageMetadata({...raw, kind, platform, installerKind, version}),
    sources: [],
  };
  if (raw.releaseNotesUrl) appEntry.releaseNotesUrl = String(raw.releaseNotesUrl).trim();
  if (raw.systemProductId) appEntry.systemProductId = String(raw.systemProductId).trim();
  if (raw.binaryName) appEntry.binaryName = String(raw.binaryName).trim();
  if (id === "claude-code-runtime" && raw.claudeCodeRelease) {
    const { manifest, signature } = raw.claudeCodeRelease;
    if (typeof manifest !== "string" || typeof signature !== "string" ||
        manifest.length + signature.length > 128 * 1024 || JSON.parse(manifest).version !== version) {
      throw new Error("Invalid Claude Code release metadata");
    }
    appEntry.claudeCodeRelease = { manifest, signature };
  }
  return appEntry;
}

export function addReleaseHosts(hosts, domain) {
  if (domain === "github.com") {
    hosts.add("objects.githubusercontent.com");
    hosts.add("release-assets.githubusercontent.com");
  } else if (domain === "gitcode.com" || domain === "api.gitcode.com") {
    hosts.add("api.gitcode.com");
    hosts.add("gitcode.com");
    hosts.add("file-cdn.gitcode.com");
  }
}

export function catalogSource(src, index, defaultKind, id, redirectHosts) {
  const url = String(src?.url || "").trim();
  let parsed;
  try {
    parsed = new URL(url);
  } catch {
    // Do not include an untrusted URL or its possible credentials in build logs.
    throw new Error(`Entry ${id} source[${index}] has an invalid URL.`);
  }
  if (parsed.protocol !== "https:" || parsed.username || parsed.password || parsed.port === "0") {
    throw new Error(`Entry ${id} source[${index}] must use a valid HTTPS URL without credentials.`);
  }
  const priority = src.priority ?? index + 1;
  if (!Number.isInteger(priority) || priority < 0 || priority > 0xffffffff) {
    throw new Error(`Entry ${id} source[${index}] priority must be an unsigned 32-bit integer.`);
  }
  if (redirectHosts) addReleaseHosts(redirectHosts, parsed.hostname);
  const source = {
    kind: String(src.kind || defaultKind).trim() || defaultKind,
    priority,
    url: parsed.href,
  };
  if (src.regionHint) source.regionHint = String(src.regionHint).trim();
  return source;
}

// Staging and publishing must agree on which releases occupy the five slots.
// The v1 lookup key and the declared application release are separate axes.
export function acceptDesktopRelease(histories, entry) {
  if (entry.kind !== "desktop") return true;
  const key = entry.id + ":" + entry.platform;
  const prior = histories.get(key) ?? [];
  const stable = [entry.version, entry.appVersion, entry.packageVersion]
    .every(value => value === undefined || isStableVersion(value));
  if (!stable || prior.length >= 5 || prior.some(item =>
    item.sha256.toLowerCase() === entry.sha256.toLowerCase() ||
    compareVersions(item.version, entry.version) === 0 ||
    (item.appVersion && entry.appVersion && compareVersions(item.appVersion, entry.appVersion) === 0))) return false;
  prior.push(entry);
  histories.set(key, prior);
  return true;
}
