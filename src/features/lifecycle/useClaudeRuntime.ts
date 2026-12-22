import { useEffect, useRef, useState } from "react";
import type { StatusNoticeOptions } from "../../app/useWorkbench";
import { prepareClaudeRuntime, type AllAppsScanReport } from "../../shared/ipc";
import { formatFailureBanner } from "../../shared/errorCopy";
import type { InstallerCatalogState } from "./useInstallerCatalog";
import { compareVersions } from "./clientUpdates";

type Mode = "prepare" | "offline" | "export";
type TrackedInstall = { expected?: string; prepared?: string };
const key = "cca.claudeDesktop.runtime.v1";

function storedInstall(): TrackedInstall {
  try {
    const value = JSON.parse(localStorage.getItem(key) ?? "{}");
    if (typeof value?.expected === "string") return { expected: value.expected };
    if (typeof value?.prepared === "string") return { prepared: value.prepared };
  } catch { /* Storage may be disabled. */ }
  return {};
}

export function useClaudeRuntime({
  scan, catalog, beginBusy, endBusy, setStatusMessage,
}: {
  scan: AllAppsScanReport | null;
  catalog: InstallerCatalogState;
  beginBusy: (scope: "claude") => void;
  endBusy: (scope: "claude") => void;
  setStatusMessage: (message: string, options?: StatusNoticeOptions) => void;
}) {
  const [tracked, setTracked] = useState(storedInstall);
  const waitingForScan = useRef<AllAppsScanReport | null>(null);
  const busy = useRef(false);
  const version = scan?.claude?.appVersion ?? scan?.claudeMsixPackageVersion;
  const asarPath = scan?.claude?.appAsarPath;
  function remember(next: TrackedInstall) {
    setTracked(next);
    try { localStorage.setItem(key, JSON.stringify(next)); } catch { /* in-memory only */ }
  }

  function afterInstall(expected: string, waitForScan = false) {
    waitingForScan.current = waitForScan ? scan : null;
    remember({ expected });
  }

  async function handleClaudeRuntime(mode: Mode = "prepare") {
    if (!asarPath || busy.current) return;
    busy.current = true;
    beginBusy("claude");
    const scope = { scope: "claude", persist: true } as const;
    try {
      let manifest = catalog.fetchedCatalogRef.current;
      const source = catalog.activeDownloadSource;
      // A self-update can finish after the cached catalog was fetched. Refresh the
      // selected route once before handing the exact pin check to the backend.
      if (mode !== "offline" && source && (
        !manifest?.apps.some(entry => entry.id === "claude-code-runtime") ||
        !manifest.apps.some(entry => entry.id === "claude-desktop" &&
          [version, scan?.claudeMsixPackageVersion].some(v => compareVersions(v, entry.version) === 0))
      )) {
        const refreshed = await catalog.catalogForInstall(source, "claude", "runtime");
        if (refreshed.terminalFailure) return;
        manifest = refreshed.manifest ?? manifest;
      }
      const result = await prepareClaudeRuntime({
        asarPath, offlineOnly: mode === "offline", export: mode === "export",
        catalog: manifest?.rawCatalog ?? null,
        manifestSha256: manifest?.manifestSha256 ?? null,
        mirrorPrefix: source?.mirrorPrefix ?? null,
      });
      if (result.exported) {
        setStatusMessage(`已导出到下载目录的 ${result.folder} 文件夹。将整个文件夹复制到目标电脑的下载目录，再选择「离线安装 Claude Code 组件」。`, scope);
      } else {
        if (version) remember({ prepared: version });
        setStatusMessage(`Claude Code 运行组件 v${result.version}（${result.platform}）${result.alreadyReady ? "已就绪" : "已准备好，请重新打开 Claude"}。`, scope);
      }
    } catch (err) {
      const action = mode === "export" ? "导出 Claude Code 离线包失败" : "Claude 桌面端已检测到，运行组件准备失败";
      setStatusMessage(formatFailureBanner(action, err), { ...scope, level: "warning" });
    } finally {
      endBusy("claude");
      busy.current = false;
    }
  }

  // A .dmg / interactive installer can finish after the manager closes. Once the user has
  // installed through this workflow, also handle later Desktop self-updates once per version.
  useEffect(() => {
    if (!scan || scan === waitingForScan.current || !asarPath || !version || busy.current) return;
    if (tracked.expected) {
      if (![version, scan.claudeMsixPackageVersion].some(v => (compareVersions(v, tracked.expected) ?? -1) >= 0)) return;
    } else if (!tracked.prepared || tracked.prepared === version) return;
    remember({}); // Do not loop on a failed or cancelled download.
    void handleClaudeRuntime();
  }, [scan, asarPath, version, tracked]);

  return { afterInstall, handleClaudeRuntime };
}

export function claudeRuntimeMenu(run: (mode: Mode) => Promise<void>) {
  return [
    { id: "claude-runtime", label: "检测并准备 Claude Code 组件", onSelect: () => run("prepare") },
    { id: "claude-runtime-offline", label: "离线安装 Claude Code 组件", onSelect: () => run("offline") },
    { id: "claude-runtime-export", label: "导出 Claude Code 离线包", onSelect: () => run("export") },
  ];
}
