import { extractUrlHost } from "../../shared/format";
import type { AllAppsScanReport, BuildFlavor, FetchedCatalogManifest } from "../../shared/ipc";
import { isMacOs } from "../localization/clientMetadata";

export { extractUrlHost };

export const DEFAULT_GITHUB_CATALOG_URL =
  "https://raw.githubusercontent.com/zanescope/cca-app-mirror/main/catalog/catalog.json";

// Raw GitHub may serve the previous catalog for several minutes after Desktop
// updates. Keep the stored source identity and any pinned/custom URLs intact.
export function runtimeCatalogUrl(source: DownloadSourceProfile): string {
  return (source.kind === undefined || source.kind === "builtin") &&
    source.manifestUrl === DEFAULT_GITHUB_CATALOG_URL && !source.expectedManifestSha256
    ? `${source.manifestUrl}?refresh=${Date.now()}`
    : source.manifestUrl;
}

export const DEFAULT_REPO_I18N_PACKS_MANIFEST_URL =
  "https://raw.githubusercontent.com/zanescope/CCA-App-Manager/main/crates/foundation/i18n-pack/packs/manifest.json";

export const DEFAULT_MANAGER_UPDATE_URL =
  "https://api.github.com/repos/zanescope/CCA-App-Manager/releases/latest";

export const BUILTIN_GITHUB_MIRROR_PROXIES: ReadonlyArray<{
  id: string;
  label: string;
  mirrorPrefix: string;
}> = [
  {
    id: "github-mirror-gh-proxy",
    label: "国内镜像 · gh-proxy.com",
    mirrorPrefix: "https://gh-proxy.com/",
  },
];

export const SUPPORTED_CATALOG_PLATFORMS = [
  "windows-x64",
  "windows-arm64",
  "macos-arm64",
  "macos-x64",
  "linux-x64",
  "linux-arm64",
] as const;

export type CatalogPlatform = (typeof SUPPORTED_CATALOG_PLATFORMS)[number];

export interface DownloadSourceProfile {
  id: string;
  label: string;
  kind: "builtin" | "flavor" | "custom";
  manifestUrl: string;
  expectedManifestSha256?: string | null;
  mirrorPrefix?: string | null;
}

const CUSTOM_SOURCES_STORAGE_KEY = "cca.ui.catalogSources.v1";
const SELECTED_SOURCE_STORAGE_KEY = "cca.ui.selectedCatalogSource.v1";
export const LAST_FETCHED_CATALOG_STORAGE_KEY = "cca.ui.lastFetchedCatalog.v1";
export const SHA256_RE = /^[0-9a-fA-F]{64}$/;
export function catalogItemKey(id: string, version: string, platform: string): string {
  return `${id}:${version}:${platform}`;
}
const GITHUB_HOSTS = new Set([
  "github.com",
  "api.github.com",
  "raw.githubusercontent.com",
  "objects.githubusercontent.com",
  "release-assets.githubusercontent.com",
  "github-releases.githubusercontent.com",
]);

export function isGitHubHostedUrl(raw: string): boolean {
  try {
    const parsed = new URL(raw);
    return parsed.protocol === "https:" && GITHUB_HOSTS.has(parsed.hostname.toLowerCase());
  } catch {
    return false;
  }
}

export function downloadSourceLabel(source: DownloadSourceProfile, privacyMode: boolean, index?: number): string {
  if (!privacyMode || source.kind === "builtin") return source.label;
  // Flavor labels also contain hosts. Keep choices distinguishable without echoing private names.
  const kind = source.kind === "custom" ? "自定义源" : "预设源";
  return index === undefined ? kind : `${kind}（线路 ${index + 1}）`;
}

export interface GitHubRouteContext {
  autoRoute?: boolean;
  allSources?: DownloadSourceProfile[];
}

export function resolveGitHubRoute(
  targetUrl: string,
  activeSource: DownloadSourceProfile | null | undefined,
  privacyMode: boolean,
  context?: GitHubRouteContext,
): { mirrorPrefix: string | null; routeLabel: string | null } {
  const trimmed = targetUrl.trim();
  if (!trimmed) return { mirrorPrefix: null, routeLabel: null };
  if (!isGitHubHostedUrl(trimmed)) return { mirrorPrefix: null, routeLabel: "直连自定义地址" };

  const activeMirror = activeSource?.mirrorPrefix?.trim() || null;
  if (activeMirror && activeSource) {
    if (activeSource.id === "signed-compatibility") {
      const matchedProxy =
        context?.allSources?.find(
          (src) => src.id !== "signed-compatibility" && src.mirrorPrefix?.trim() === activeMirror,
        ) ?? BUILTIN_GITHUB_MIRROR_PROXIES.find((p) => p.mirrorPrefix === activeMirror);
      const routeLabel = matchedProxy
        ? "kind" in matchedProxy
          ? downloadSourceLabel(matchedProxy, privacyMode)
          : matchedProxy.label
        : downloadSourceLabel(activeSource, privacyMode);
      return { mirrorPrefix: activeMirror, routeLabel };
    }
    return {
      mirrorPrefix: activeMirror,
      routeLabel: downloadSourceLabel(activeSource, privacyMode),
    };
  }
  if (activeSource?.id === "github-official") {
    return { mirrorPrefix: null, routeLabel: "GitHub 直连" };
  }
  // When using the automatic route or the signed client catalog (which has no proxy prefix of its
  // own), GitHub-hosted packs and manager releases should still use the configured GitHub mirror
  // proxy (e.g. gh-proxy.com) instead of silently degrading to direct GitHub access.
  if (context?.autoRoute || activeSource?.id === "signed-compatibility") {
    const proxySource = context?.allSources?.find((src) => Boolean(src.mirrorPrefix?.trim()));
    if (proxySource?.mirrorPrefix?.trim()) {
      return {
        mirrorPrefix: proxySource.mirrorPrefix.trim(),
        routeLabel: downloadSourceLabel(proxySource, privacyMode),
      };
    }
    const builtin = BUILTIN_GITHUB_MIRROR_PROXIES[0];
    if (builtin) {
      return { mirrorPrefix: builtin.mirrorPrefix, routeLabel: builtin.label };
    }
  }
  return { mirrorPrefix: null, routeLabel: "GitHub 直连" };
}

export function resolveI18nPackRoute(
  manifestUrl: string,
  activeSource: DownloadSourceProfile | null | undefined,
  privacyMode: boolean,
  context?: GitHubRouteContext,
) {
  return resolveGitHubRoute(manifestUrl, activeSource, privacyMode, context);
}

/**
 * Download source choices for GitHub-based updates (manager & packs). Ensures the built-in
 * `gh-proxy.com` mirror and direct GitHub options are always selectable even on custom flavor builds.
 */
export function buildVersionDownloadSources(allSources: DownloadSourceProfile[]): DownloadSourceProfile[] {
  const result: DownloadSourceProfile[] = [];
  const seenIds = new Set<string>();
  const add = (src: DownloadSourceProfile) => {
    if (seenIds.has(src.id)) return;
    seenIds.add(src.id);
    result.push(src);
  };
  for (const preset of BUILTIN_GITHUB_MIRROR_PROXIES) {
    const existing = allSources.find((src) => src.id === preset.id);
    add(
      existing ?? {
        id: preset.id,
        label: preset.label,
        kind: "builtin",
        manifestUrl: DEFAULT_GITHUB_CATALOG_URL,
        expectedManifestSha256: null,
        mirrorPrefix: preset.mirrorPrefix,
      },
    );
  }
  const direct = allSources.find((src) => src.id === "github-official");
  add(
    direct ?? {
      id: "github-official",
      label: "GitHub 直连",
      kind: "builtin",
      manifestUrl: DEFAULT_GITHUB_CATALOG_URL,
      expectedManifestSha256: null,
      mirrorPrefix: null,
    },
  );
  for (const src of allSources) {
    if (src.kind === "custom" && src.mirrorPrefix?.trim()) {
      add(src);
    }
  }
  return result;
}

/**
 * Normalize a standalone mirror endpoint or manifest URL into a concrete `catalog.json` URL.
 */
export function resolveStandaloneManifestUrl(raw: string): string {
  const parsed = new URL(raw.trim());
  const lowerPath = parsed.pathname.toLowerCase();
  if (lowerPath.endsWith(".json")) {
    return parsed.toString();
  }
  const basePath = parsed.pathname.endsWith("/") ? parsed.pathname : `${parsed.pathname}/`;
  parsed.pathname = `${basePath}catalog.json`;
  return parsed.toString();
}

export function detectCurrentPlatform(scan: AllAppsScanReport | null): CatalogPlatform {
  const os = scan?.os?.toLowerCase() ?? "";
  const arch = scan?.arch?.toLowerCase() ?? "";
  const family = isMacOs(os) ? "macos" : os === "linux" ? "linux" : "windows";
  const cpu = arch === "aarch64" || arch === "arm64" ? "arm64" : "x64";
  return `${family}-${cpu}`;
}

// The native compatibility verifier only returns a catalog for a valid signed
// policy. A partial response must never turn into an unpinned download.
export function signedCatalogSource(
  url?: string | null,
  sha256?: string | null,
  preferredMirrorPrefix?: string | null,
): DownloadSourceProfile | null {
  if (!url || !sha256 || !SHA256_RE.test(sha256)) return null;
  try {
    const parsed = new URL(url);
    if (parsed.protocol !== "https:" || parsed.username || parsed.password || parsed.search || parsed.hash) return null;
    const mirrorPrefix = isGitHubHostedUrl(url)
      ? preferredMirrorPrefix === undefined
        ? BUILTIN_GITHUB_MIRROR_PROXIES[0]?.mirrorPrefix ?? null
        : preferredMirrorPrefix?.trim() || null
      : null;
    return {
      id: "signed-compatibility",
      label: "签名目录",
      kind: "flavor",
      manifestUrl: url,
      expectedManifestSha256: sha256.toLowerCase(),
      mirrorPrefix,
    };
  } catch {
    return null;
  }
}

export function resolveInitialGitHubMirrorPrefix(flavor: BuildFlavor | null): string | null {
  const defaults = buildDefaultDownloadSources(flavor);
  const custom = loadCustomDownloadSources();
  const allSources = [...defaults, ...custom];
  const selectedId = loadSelectedDownloadSourceId();
  const activeSource = allSources.find((src) => src.id === selectedId) ?? (selectedId === "signed-compatibility" ? null : allSources[0]);
  const autoRoute = !selectedId && activeSource?.kind !== "custom";
  return resolveGitHubRoute(DEFAULT_REPO_I18N_PACKS_MANIFEST_URL, activeSource, false, {
    autoRoute: autoRoute || selectedId === "signed-compatibility",
    allSources,
  }).mirrorPrefix;
}

export function buildDefaultDownloadSources(flavor: BuildFlavor | null): DownloadSourceProfile[] {
  const manifestUrl = flavor?.catalogManifestUrl?.trim();
  const pin = flavor?.catalogVerifySha256?.trim() || null;
  const sources: DownloadSourceProfile[] = [];
  const seenManifestUrls = new Set<string>();

  if (manifestUrl) {
    sources.push({
      id: "flavor-official",
      label: `默认源（${extractUrlHost(manifestUrl)}）`,
      kind: "flavor",
      manifestUrl,
      expectedManifestSha256: pin,
      mirrorPrefix: null,
    });
    seenManifestUrls.add(manifestUrl);
  }

  for (const [index, mirror] of (flavor?.mirrorBaseUrls ?? []).entries()) {
    const trimmed = mirror.trim();
    if (!trimmed) continue;
    let resolvedManifest: string;
    try {
      resolvedManifest = resolveStandaloneManifestUrl(trimmed);
    } catch {
      continue;
    }
    if (seenManifestUrls.has(resolvedManifest)) continue;
    seenManifestUrls.add(resolvedManifest);
    sources.push({
      id: `flavor-mirror-${index}`,
      label: `备用镜像 ${index + 1}（${extractUrlHost(resolvedManifest)}）`,
      kind: "flavor",
      manifestUrl: resolvedManifest,
      expectedManifestSha256: pin,
      mirrorPrefix: null,
    });
  }

  if (sources.length > 0) {
    return sources;
  }

  // Prefer domestic mirror proxy first when no flavor manifest URL is configured.
  return [
    ...BUILTIN_GITHUB_MIRROR_PROXIES.map((preset) => ({
      id: preset.id,
      label: preset.label,
      kind: "builtin" as const,
      manifestUrl: DEFAULT_GITHUB_CATALOG_URL,
      expectedManifestSha256: null,
      mirrorPrefix: preset.mirrorPrefix,
    })),
    {
      id: "github-official",
      label: "GitHub 直连",
      kind: "builtin",
      manifestUrl: DEFAULT_GITHUB_CATALOG_URL,
      expectedManifestSha256: null,
      mirrorPrefix: null,
    },
  ];
}

export function routeOptions(sources: DownloadSourceProfile[], privacyMode: boolean) {
  return [
    { value: "auto", label: "自动选择线路" },
    ...sources.map((src, index) => ({ value: src.id, label: downloadSourceLabel(src, privacyMode, index) })),
  ];
}

export function loadCustomDownloadSources(): DownloadSourceProfile[] {
  try {
    if (typeof window === "undefined" || !window.localStorage) return [];
    const raw = window.localStorage.getItem(CUSTOM_SOURCES_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((item): item is DownloadSourceProfile => {
        if (!item || typeof item !== "object") return false;
        if (typeof item.id !== "string" || !item.id.trim()) return false;
        if (typeof item.label !== "string" || !item.label.trim()) return false;
        if (typeof item.manifestUrl !== "string" || !item.manifestUrl.startsWith("https://")) return false;
        if (item.expectedManifestSha256 != null &&
            (typeof item.expectedManifestSha256 !== "string" || !SHA256_RE.test(item.expectedManifestSha256.trim()))) return false;
        if (item.mirrorPrefix != null && (typeof item.mirrorPrefix !== "string" || !item.mirrorPrefix.startsWith("https://"))) {
          return false;
        }
        return true;
      })
      .map((item) => ({
        id: item.id,
        label: item.label.trim(),
        kind: "custom" as const,
        manifestUrl: item.manifestUrl.trim(),
        expectedManifestSha256:
          typeof item.expectedManifestSha256 === "string" && SHA256_RE.test(item.expectedManifestSha256.trim())
            ? item.expectedManifestSha256.trim().toLowerCase()
            : null,
        mirrorPrefix: item.mirrorPrefix ? item.mirrorPrefix.trim() : null,
      }));
  } catch {
    return [];
  }
}

export function saveCustomDownloadSources(sources: DownloadSourceProfile[]): void {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      window.localStorage.setItem(CUSTOM_SOURCES_STORAGE_KEY, JSON.stringify(sources));
    }
  } catch {
    // Ignore restricted storage environments.
  }
}

export function loadSelectedDownloadSourceId(): string | null {
  try {
    if (typeof window === "undefined" || !window.localStorage) return null;
    return window.localStorage.getItem(SELECTED_SOURCE_STORAGE_KEY);
  } catch {
    return null;
  }
}

export function saveSelectedDownloadSourceId(id: string): void {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      window.localStorage.setItem(SELECTED_SOURCE_STORAGE_KEY, id);
    }
  } catch {
    // Ignore restricted storage environments.
  }
}

export function catalogSourceKey(source: DownloadSourceProfile): string {
  return JSON.stringify([source.id, source.manifestUrl, source.mirrorPrefix ?? "", source.expectedManifestSha256?.toLowerCase() ?? ""]);
}

function validCachedEntry(entry: unknown): boolean {
  if (!entry || typeof entry !== "object") return false;
  const item = entry as Partial<FetchedCatalogManifest["apps"][number]>;
  return typeof item.actions?.native === "boolean" && typeof item.actions.portable === "boolean" &&
    typeof item.actions.store === "boolean" &&
    typeof item.id === "string" && typeof item.platform === "string" &&
    [item.appVersion, item.packageVersion, item.packageFormat].every(value =>
      value === undefined || (typeof value === "string" && value.length > 0)) &&
    typeof item.version === "string" && typeof item.sha256 === "string" && SHA256_RE.test(item.sha256) &&
    typeof item.sizeBytes === "number" && Number.isSafeInteger(item.sizeBytes) && item.sizeBytes > 0 &&
    Array.isArray(item.sources) && item.sources.length > 0 && item.sources.every(source =>
      source && typeof source.url === "string" && typeof source.host === "string" &&
      (source.regionHint == null || typeof source.regionHint === "string") && Number.isFinite(source.priority));
}

type Summary = FetchedCatalogManifest["apps"][number];

// The cache stores a projection and the original serialized manifest. Check
// the projection against its own source before using it for version decisions.
// Native code still rechecks the full digest and the independent trust pin.
function matchesCachedRows(raw: string, apps: Summary[], legacy: boolean) {
  const parsed = JSON.parse(raw);
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return false;
  if (!Array.isArray(parsed.apps)) {
    // Old display-only snapshots have no raw rows. Never use this path
    // for a source-bound catalog with actual package entries.
    return (legacy || !apps.length) && !Object.keys(parsed).length;
  }
  const key = (row: Summary) => JSON.stringify([row.id, row.platform, row.version]);
  const rows = new Map<string, Summary | null>();
  for (const row of parsed.apps) {
    const id = key(row);
    rows.set(id, rows.has(id) ? null : row);
  }
  return apps.every(item => {
    const row = rows.get(key(item));
    return row && item.kind === row.kind && item.installerKind === row.installerKind &&
      item.sha256.toLowerCase() === row.sha256.toLowerCase() && item.sizeBytes === row.sizeBytes &&
      item.appVersion === row.appVersion && item.packageVersion === row.packageVersion &&
      item.packageFormat === row.packageFormat && (item.systemProductId ?? null) === (row.systemProductId ?? null) &&
      item.sources.length === row.sources.length && item.sources.every((source, i) => {
        const declared = row.sources[i];
        return source.url === declared.url && source.kind === declared.kind &&
          source.priority === (declared.priority ?? 0) && (source.regionHint ?? null) === (declared.regionHint ?? null);
      });
  });
}

type CatalogCache = { sourceId?: unknown; manifest?: unknown; sourceKey?: unknown; checkedAt?: unknown; others?: CatalogCache[] };

function snapshots(raw: string | null): CatalogCache[] {
  if (!raw) return [];
  try {
    const { others, ...head } = JSON.parse(raw) as CatalogCache;
    return [head, ...(Array.isArray(others) ? others.slice(0, 3) : [])].filter(item => item && typeof item === "object");
  } catch { return []; }
}

export function loadCachedCatalogManifest(expectedSourceId?: string | null, source?: DownloadSourceProfile): {
  sourceId: string;
  checkedAt: number;
  manifest: FetchedCatalogManifest;
} | null {
  try {
    if (typeof window === "undefined" || !window.localStorage) return null;
    const raw = window.localStorage.getItem(LAST_FETCHED_CATALOG_STORAGE_KEY);
    if (!raw) return null;
    const parsed = snapshots(raw).find(item => !expectedSourceId || item.sourceId === expectedSourceId);
    if (!parsed || typeof parsed !== "object" || typeof parsed.sourceId !== "string" || !parsed.sourceId.trim()) {
      return null;
    }
    if (expectedSourceId && parsed.sourceId !== expectedSourceId) {
      return null;
    }
    const manifest = parsed.manifest as Partial<FetchedCatalogManifest> | null | undefined;
    if (
      !manifest ||
      typeof manifest !== "object" ||
      typeof manifest.manifestSource !== "string" ||
      typeof manifest.manifestSha256 !== "string" || !SHA256_RE.test(manifest.manifestSha256) ||
      typeof manifest.rawCatalog !== "string" ||
      !Array.isArray(manifest.apps) || !manifest.apps.every(validCachedEntry) ||
      !matchesCachedRows(manifest.rawCatalog, manifest.apps, !parsed.sourceKey)
    ) {
      return null;
    }
    if (source) {
      // Migrate only the original, fixed built-in URL. Never inherit a custom source's pin.
      if (parsed.sourceKey ? parsed.sourceKey !== catalogSourceKey(source)
        : source.kind !== "builtin" || source.manifestUrl !== manifest.manifestSource) return null;
      if (source.expectedManifestSha256 && manifest.manifestSha256.toLowerCase() !== source.expectedManifestSha256.toLowerCase()) return null;
    }
    return {
      sourceId: parsed.sourceId,
      checkedAt: typeof parsed.checkedAt === "number" && parsed.checkedAt > 0 && parsed.checkedAt <= Date.now()
        ? parsed.checkedAt : 0,
      manifest: manifest as FetchedCatalogManifest,
    };
  } catch {
    return null;
  }
}

export function saveCachedCatalogManifest(sourceId: string, manifest: FetchedCatalogManifest, source?: DownloadSourceProfile, checkedAt = 0): void {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      const head = { sourceId, manifest, checkedAt, sourceKey: source && catalogSourceKey(source) };
      const others = snapshots(window.localStorage.getItem(LAST_FETCHED_CATALOG_STORAGE_KEY))
        .filter(item => item.sourceId !== sourceId).slice(0, 3);
      // Drop least recent sources first if this webview's quota is small.
      for (;;) {
        try {
          window.localStorage.setItem(LAST_FETCHED_CATALOG_STORAGE_KEY, JSON.stringify({ ...head, others }));
          break;
        } catch {
          if (!others.length) break;
          others.pop();
        }
      }
    }
  } catch {
    // Ignore restricted storage environments or quota limits.
  }
}

export function validateCustomSourceInput(params: {
  label: string;
  mode: "mirror-proxy" | "custom-manifest";
  url: string;
  sha256: string;
  baseManifestUrl: string;
  baseManifestSha256?: string | null;
}): { ok: true; profile: DownloadSourceProfile } | { ok: false; error: string } {
  const label = params.label.trim();
  if (!label) {
    return { ok: false, error: "请填写下载源名称。" };
  }
  const rawUrl = params.url.trim();
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return { ok: false, error: "请输入合法的 HTTPS 地址。" };
  }
  if (parsed.protocol !== "https:") {
    return { ok: false, error: "仅支持 HTTPS 地址。" };
  }
  if (parsed.username || parsed.password || parsed.search || parsed.hash) {
    return { ok: false, error: "地址不能包含账号密码、查询参数或锚点。" };
  }
  if (params.mode === "mirror-proxy") {
    if (parsed.port) {
      return { ok: false, error: "镜像代理前缀不能指定非标准端口。" };
    }
    const normalizedPrefix = parsed.toString().endsWith("/") ? parsed.toString() : `${parsed.toString()}/`;
    return {
      ok: true,
      profile: {
        id: `custom-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
        label,
        kind: "custom",
        manifestUrl: params.baseManifestUrl,
        expectedManifestSha256: params.baseManifestSha256 ?? null,
        mirrorPrefix: normalizedPrefix,
      },
    };
  }

  const trimmedSha = params.sha256.trim();
  if (trimmedSha && !SHA256_RE.test(trimmedSha)) {
    return { ok: false, error: "SHA-256 校验值需为 64 位十六进制字符（可留空）。" };
  }
  return {
    ok: true,
    profile: {
      id: `custom-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
      label,
      kind: "custom",
      manifestUrl: resolveStandaloneManifestUrl(parsed.toString()),
      expectedManifestSha256: trimmedSha ? trimmedSha.toLowerCase() : null,
      mirrorPrefix: null,
    },
  };
}
