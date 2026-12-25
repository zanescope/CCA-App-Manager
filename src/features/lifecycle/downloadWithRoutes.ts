import { resolveFailure } from "../../shared/errorCopy";
import { downloadAndStageCatalogArtifact, type CatalogArtifactSummary } from "../../shared/ipc";
import { isGitHubHostedUrl, type DownloadSourceProfile } from "./catalogSources";

type Request = Parameters<typeof downloadAndStageCatalogArtifact>[0];

// Only the transport may vary. Native code revalidates the same manifest,
// entry, byte count and digest for each attempt, including hits in the cache.
export async function downloadWithRoutes(
  entry: CatalogArtifactSummary,
  request: Request,
  automatic: boolean,
  profiles: DownloadSourceProfile[],
  current: () => boolean,
  notify: (message: string) => void,
) {
  // Once any bytes exist, the native transfer retains its lock and checks all
  // authorized routes before offering a restart. This loop only retries failures
  // that reached the caller without a usable partial file.
  const resumeMirrors = profiles.flatMap(p => p.kind === "builtin" && p.mirrorPrefix ? [p.mirrorPrefix] : []);
  const initial = { ...request, automaticRoutes: automatic, resumeMirrors };
  const attempts = [initial, initial];
  function add(url: string, prefix: string | null) {
    if (attempts.length >= 4 || !url.startsWith("https://") ||
        attempts.some(a => a.selectedSourceUrl === url && (a.mirrorPrefix ?? null) === prefix)) return;
    attempts.push({ ...initial, selectedSourceUrl: url, mirrorPrefix: prefix });
  }
  if (automatic) {
    const sources = [...entry.sources].sort((a, b) => a.priority - b.priority);
    for (const { url } of sources) {
      if (url !== request.selectedSourceUrl) add(url, isGitHubHostedUrl(url) ? request.mirrorPrefix ?? null : null);
    }
    for (const { url } of sources) {
      if (!isGitHubHostedUrl(url)) continue;
      add(url, null);
      for (const profile of profiles) {
        if (profile.kind === "builtin" && profile.mirrorPrefix) add(url, profile.mirrorPrefix);
      }
    }
  }
  for (const [index, attempt] of attempts.entries()) {
    if (!current()) return;
    try {
      return await downloadAndStageCatalogArtifact(attempt);
    } catch (error) {
      if (!current()) return;
      const { code, detail } = resolveFailure(error);
      if (code === "operation_cancelled" && detail === "已保留下载进度。") {
        notify("已保留下载进度，可在下载任务中继续。");
        return;
      }
      if ((code !== "network" && code !== "timeout") || index === attempts.length - 1) throw error;
      notify(index === 0 ? "下载中断，正在重试当前线路…" : "当前线路不可用，正在改用同一安装包的备用线路…");
      await new Promise(resolve => setTimeout(resolve, 300 * (index + 1)));
    }
  }
}
