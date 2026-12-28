import { useEffect, useRef, useState } from "react";
import type { StatusNoticeOptions } from "../../app/useWorkbench";
import { prepareClaudeRuntime, type AllAppsScanReport } from "../../shared/ipc";
import { formatFailureBanner } from "../../shared/errorCopy";
import type { InstallerCatalogState } from "./useInstallerCatalog";
import { compareVersions } from "./clientUpdates";
import { clientVersionEvidence } from "./activeInstallation";

export type ClaudeRuntimeMode = "prepare" | "offline" | "export";
type Mode = ClaudeRuntimeMode;
type TrackedInstall = { expected?: string; prepared?: string };
const key = "cca.claudeDesktop.runtime.v1";

function storedInstall(slot: string): TrackedInstall {
  try {
    const value = JSON.parse(localStorage.getItem(slot) ?? "{}");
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
  const attempted = useRef<string | null>(null);
  const [records, setRecords] = useState<Record<string, TrackedInstall>>({});
  const [dialogOpen, setDialogOpen] = useState(false);
  const [lastNotice, setLastNotice] = useState<string | null>(null);
  const waitingForScan = useRef<AllAppsScanReport | null>(null);
  const busy = useRef(false);
  const active = clientVersionEvidence(scan, "claude");
  // Runtime pins belong to the selected application. A coexisting Store
  // registration and a portable copy's source package are separate releases.
  const version = scan?.clientVersions?.some(entry => entry.app === "claude")
    ? active?.evidence === "known" && active.appSource !== "unknown" ? active.appVersion : null
    : scan?.claude?.appVersion;
  const asarPath = scan?.claude?.appAsarPath;
  const instances = scan?.clientVersions?.filter(row => row.app === "claude") ?? [];
  const scoped = active?.instanceId && /^[a-f0-9]{64}$/i.test(active.instanceId)
    ? key + "." + active.instanceId : null;
  const storageKey = scoped ?? key;
  const channelKey = (channel: string) => key + ".awaiting." + channel;
  // A first installation has no physical ID until the next scan. Adopt
  // that request only on an unambiguous installation of the intended kind.
  const waitingKey = scoped && active && instances.filter(item => item.channel === active.channel).length === 1
    ? channelKey(active.channel) : null;
  const own = records[storageKey] ?? storedInstall(storageKey);
  const waiting = waitingKey ? records[waitingKey] ?? storedInstall(waitingKey) : undefined;
  const expected = own.expected ?? waiting?.expected;
  const prepared = own.prepared;
  function remember(next: TrackedInstall, slot = storageKey) {
    setRecords(previous => ({ ...previous, [slot]: next }));
    try {
      if (next.expected || next.prepared) localStorage.setItem(slot, JSON.stringify(next));
      else localStorage.removeItem(slot);
    } catch { /* in-memory only */ }
  }

  function afterInstall(expected: string, waitForScan = false, channel?: "native" | "portable") {
    waitingForScan.current = waitForScan ? scan : null;
    attempted.current = null;
    const first = channel && (!active || channel !== active.channel);
    const slot = first && (instances.length || !scan?.claude?.detected) ? channelKey(channel) : storageKey;
    remember({ expected }, slot);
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
          compareVersions(version, entry.appVersion ?? (entry.packageVersion ? null : entry.version)) === 0)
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
        const msg = `已导出到下载目录的 ${result.folder} 文件夹。将该文件夹复制到目标电脑的下载目录后，点击「从本地离线包安装」即可。`;
        setLastNotice(msg);
        setStatusMessage(msg, scope);
      } else {
        if (version) {
          remember({ prepared: version });
          if (waitingKey && waiting?.expected && (compareVersions(version, waiting.expected) ?? -1) >= 0) {
            remember({}, waitingKey);
          }
        }
        const msg = result.alreadyReady
          ? `Claude Code 组件 v${result.version}（${result.platform}）已安装到位（无需重复安装），打开 Claude 后在顶部切换到「Code」模式即可使用。`
          : `Claude Code 组件 v${result.version}（${result.platform}）已安装完成（无需再手动安装）。若 Claude 已在运行请先从右下角托盘退出再重开，在顶部切换到「Code」模式即可直接使用。`;
        setLastNotice(msg);
        setStatusMessage(msg, scope);
      }
    } catch (err) {
      const action = mode === "export" ? "导出 Claude Code 离线包失败" : "Claude 桌面端已检测到，运行组件准备失败";
      const msg = formatFailureBanner(action, err);
      setLastNotice(msg);
      setStatusMessage(msg, { ...scope, level: "warning" });
    } finally {
      endBusy("claude");
      busy.current = false;
    }
  }

  // A .dmg / interactive installer can finish after the manager closes. Once the user has
  // installed through this workflow, also handle later Desktop self-updates once per version.
  useEffect(() => {
    if (!scan || scan === waitingForScan.current || !asarPath || !version || busy.current) return;
    if (scan.backupCheckPending || scan.macosPendingHandoffs?.includes("claude")) return;
    if (expected) {
      if ((compareVersions(version, expected) ?? -1) < 0) return;
    } else if (!prepared || (compareVersions(version, prepared) ?? 0) <= 0) return;
    // Failed transfers are not receipts. Keep the last successful version on disk
    // and suppress repeated automatic attempts on the same physical copy in memory.
    const attempt = JSON.stringify([storageKey, asarPath, version]);
    if (attempted.current === attempt) return;
    attempted.current = attempt;
    void handleClaudeRuntime();
  }, [scan, asarPath, version, expected, prepared, storageKey]);

  function openDialog() {
    setLastNotice(null);
    setDialogOpen(true);
  }

  function closeDialog() {
    if (!busy.current) setDialogOpen(false);
  }

  return {
    afterInstall,
    handleClaudeRuntime,
    claudeRuntimeDialogOpen: dialogOpen,
    claudeRuntimeNotice: lastNotice,
    openClaudeRuntimeDialog: openDialog,
    closeClaudeRuntimeDialog: closeDialog,
  };
}

export function claudeRuntimeMenu(run: (mode: Mode) => Promise<void>, openDialog?: () => void) {
  if (openDialog) {
    return [
      {
        id: "claude-runtime-dialog",
        group: "runtime",
        label: "Claude Code 组件",
        opensDialog: true,
        onSelect: openDialog,
      },
    ];
  }
  return [
    { id: "claude-runtime", label: "检测并准备 Claude Code 组件", onSelect: () => run("prepare") },
    { id: "claude-runtime-offline", label: "离线安装 Claude Code 组件", onSelect: () => run("offline") },
    { id: "claude-runtime-export", label: "导出 Claude Code 离线包", onSelect: () => run("export") },
  ];
}
