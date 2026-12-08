import type { AllAppsScanReport, BuildFlavor } from "../../shared/ipc";

export const DEFAULT_GITHUB_CATALOG_URL =
  "https://raw.githubusercontent.com/zanescope/cca-app-mirror/main/catalog/catalog.json";

export const BUILTIN_GITHUB_MIRROR_PROXIES: ReadonlyArray<{
  id: string;
  label: string;
  mirrorPrefix: string;
}> = [
  {
    id: "github-mirror-gh-proxy",
    label: "GitHub 镜像 · gh-proxy.com",
    mirrorPrefix: "https://gh-proxy.com/",
  },
  {
    id: "github-mirror-ghfast",
    label: "GitHub 镜像 · ghfast.top",
    mirrorPrefix: "https://ghfast.top/",
  },
];

export const SUPPORTED_CATALOG_PLATFORMS = [
  "windows-x64",
  "macos-arm64",
  "macos-x64",
  "linux-x64",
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
const SHA256_RE = /^[0-9a-fA-F]{64}$/;
const GITHUB_HOSTS = new Set([
  "github.com",
  "raw.githubusercontent.com",
  "objects.githubusercontent.com",
  "release-assets.githubusercontent.com",
]);

export function extractUrlHost(raw: string): string {
  try {
    return new URL(raw).host || raw;
  } catch {
    return raw;
  }
}

export function isGitHubHostedUrl(raw: string): boolean {
  try {
    const parsed = new URL(raw);
    return parsed.protocol === "https:" && GITHUB_HOSTS.has(parsed.hostname.toLowerCase());
  } catch {
    return false;
  }
}

/**
 * Normalize a standalone mirror endpoint or manifest URL into a concrete `catalog.json` URL.
 * - `https://mirror.example.cn` -> `https://mirror.example.cn/catalog.json`
 * - `https://mirror.example.cn/cca/` -> `https://mirror.example.cn/cca/catalog.json`
 * - `https://mirror.example.cn/custom-manifest.json` -> unchanged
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
  if (os === "macos" || os === "darwin") {
    return arch === "aarch64" || arch === "arm64" ? "macos-arm64" : "macos-x64";
  }
  if (os === "linux") {
    return "linux-x64";
  }
  return "windows-x64";
}

export function buildDefaultDownloadSources(flavor: BuildFlavor | null): DownloadSourceProfile[] {
  const manifestUrl = flavor?.catalogManifestUrl?.trim();
  const pin = flavor?.catalogVerifySha256?.trim() || null;
  const sources: DownloadSourceProfile[] = [];
  const seenManifestUrls = new Set<string>();

  if (manifestUrl) {
    sources.push({
      id: "flavor-official",
      label: `发行版默认源（${extractUrlHost(manifestUrl)}）`,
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
      label: `预置镜像站 ${index + 1}（${extractUrlHost(resolvedManifest)}）`,
      kind: "flavor",
      manifestUrl: resolvedManifest,
      expectedManifestSha256: pin,
      mirrorPrefix: null,
    });
  }

  if (sources.length > 0) {
    return sources;
  }

  return [
    {
      id: "github-official",
      label: "GitHub 官方源",
      kind: "builtin",
      manifestUrl: DEFAULT_GITHUB_CATALOG_URL,
      expectedManifestSha256: null,
      mirrorPrefix: null,
    },
    ...BUILTIN_GITHUB_MIRROR_PROXIES.map((preset) => ({
      id: preset.id,
      label: preset.label,
      kind: "builtin" as const,
      manifestUrl: DEFAULT_GITHUB_CATALOG_URL,
      expectedManifestSha256: null,
      mirrorPrefix: preset.mirrorPrefix,
    })),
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
    return { ok: false, error: "请填写下载源名称（例如：自建镜像站或国内加速代理）。" };
  }
  const rawUrl = params.url.trim();
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return { ok: false, error: "请输入合法的 HTTPS 地址。" };
  }
  if (parsed.protocol !== "https:") {
    return { ok: false, error: "下载源仅允许使用 HTTPS 协议。" };
  }
  if (parsed.username || parsed.password || parsed.search || parsed.hash) {
    return { ok: false, error: "下载源地址不能包含账号密码、查询参数或锚点。" };
  }
  if (params.mode === "mirror-proxy") {
    if (parsed.port) {
      return { ok: false, error: "镜像代理前缀不能指定自定义非标准端口。" };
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
    return { ok: false, error: "清单 SHA-256 摘要需为 64 位十六进制字符（可留空）。" };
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
