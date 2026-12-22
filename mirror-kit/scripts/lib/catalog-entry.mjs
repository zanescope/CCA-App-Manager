// SPDX-License-Identifier: AGPL-3.0-only
export const ALLOWED_APP_KINDS = new Set(["desktop", "cli"]);
export const ALLOWED_INSTALLER_KINDS = new Set(["portable-zip", "native-installer", "cli-binary"]);
export const ALLOWED_PLATFORMS = new Set(["windows-x64", "windows-arm64", "macos-arm64", "macos-x64", "linux-x64", "linux-arm64"]);
export const SHA256_RE = /^[0-9a-fA-F]{64}$/;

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
