import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { StatusNoticeOptions } from "../../app/useWorkbench";
import { formatFailureBanner, resolveFailure } from "../../shared/errorCopy";
import {
  checkManagerUpdate,
  downloadManagerUpdate,
  getManagerVersion,
  isTauriRuntime,
  launchManagerInstaller,
  openManagerReleaseUrl,
  revealDownloadedArtifact,
  type ManagerUpdateCheckReport,
  type ManagerUpdateDownloadResult,
  type ManagerVersionInfo,
} from "../../shared/ipc";
import {
  resolveGitHubRoute,
  type DownloadSourceProfile,
} from "../lifecycle/catalogSources";

const MANAGER_UPDATE_URL_STORAGE_KEY = "cca.ui.managerUpdateUrl.v1";
const MANAGER_AUTO_CHECK_STORAGE_KEY = "cca.ui.managerAutoCheck.v1";

function storageKey(base: string, flavorId?: string): string {
  return !flavorId || flavorId.toLowerCase() === "default" ? base : `${base}.${flavorId}`;
}

function loadStoredUpdateUrl(flavorId?: string): string | null {
  try {
    return window.localStorage.getItem(storageKey(MANAGER_UPDATE_URL_STORAGE_KEY, flavorId))?.trim() || null;
  } catch {
    return null;
  }
}

function saveStoredUpdateUrl(url: string, flavorId?: string): void {
  try {
    if (typeof window === "undefined" || !window.localStorage) return;
    const trimmed = url.trim();
    const key = storageKey(MANAGER_UPDATE_URL_STORAGE_KEY, flavorId);
    if (!trimmed) {
      window.localStorage.removeItem(key);
    } else {
      window.localStorage.setItem(key, trimmed);
    }
  } catch {
    // Ignore restricted storage environments.
  }
}

function loadAutoCheckEnabled(flavorId?: string): boolean {
  try {
    if (typeof window === "undefined" || !window.localStorage) return false;
    return window.localStorage.getItem(storageKey(MANAGER_AUTO_CHECK_STORAGE_KEY, flavorId)) === "true";
  } catch {
    return false;
  }
}

function saveAutoCheckEnabled(enabled: boolean, flavorId?: string): void {
  try {
    if (typeof window === "undefined" || !window.localStorage) return;
    window.localStorage.setItem(storageKey(MANAGER_AUTO_CHECK_STORAGE_KEY, flavorId), String(enabled));
  } catch {
    // Ignore restricted storage environments.
  }
}

export interface ManagerUpdateDependencies {
  activeSource?: DownloadSourceProfile | null;
  autoRoute?: boolean;
  allSources?: DownloadSourceProfile[];
  compatibilityManagerUrl?: string | null;
  privacyMode: boolean;
  onStatus: (message: string, options?: StatusNoticeOptions) => void;
  refreshAuditLogs?: () => Promise<void>;
}

export function useManagerUpdate({
  activeSource,
  autoRoute,
  allSources,
  compatibilityManagerUrl,
  privacyMode,
  onStatus,
  refreshAuditLogs,
}: ManagerUpdateDependencies) {
  const [versionInfo, setVersionInfo] = useState<ManagerVersionInfo | null>(null);
  const [urlDraft, setCustomUpdateUrlState] = useState<string | null>(null);
  const [autoCheck, setAutoCheckState] = useState(false);
  const [checking, setChecking] = useState(false);
  const [downloading, setDownloading] = useState(false);
  const [report, setReport] = useState<ManagerUpdateCheckReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [downloaded, setDownloaded] = useState<ManagerUpdateDownloadResult | null>(null);
  const checkSeq = useRef(0);
  const startupChecked = useRef(false);

  const channelUrl = compatibilityManagerUrl?.trim();
  const defaultUpdateUrl = channelUrl && channelUrl !== versionInfo?.defaultReleasePageUrl
    ? channelUrl : versionInfo?.defaultUpdateUrl || "";
  const customUpdateUrl = urlDraft ?? defaultUpdateUrl;
  const effectiveUpdateUrl = customUpdateUrl.trim();
  const isCustomUrl = effectiveUpdateUrl !== defaultUpdateUrl;
  const flavorId = versionInfo?.flavorId;
  const route = resolveGitHubRoute(effectiveUpdateUrl, activeSource, privacyMode, {
    autoRoute,
    allSources,
  });

  // Discard both the visible result and any response still in flight.
  useLayoutEffect(() => {
    checkSeq.current++;
    setReport(null);
    setDownloaded(null);
    setError(null);
    setChecking(false);
    setDownloading(false);
    return () => { checkSeq.current++; };
  }, [activeSource?.id, route.mirrorPrefix, effectiveUpdateUrl, flavorId]);

  useEffect(() => {
    let active = true;
    void Promise.resolve(getManagerVersion?.())
      .then((info) => {
        if (active && info) {
          setCustomUpdateUrlState(loadStoredUpdateUrl(info.flavorId));
          setAutoCheckState(loadAutoCheckEnabled(info.flavorId));
          setVersionInfo(info);
        }
      })
      .catch(() => {
        // Non-fatal in browser preview or older test mocks.
      });
    return () => {
      active = false;
    };
  }, []);

  const setCustomUpdateUrl = useCallback(
    (next: string) => {
      startupChecked.current = true;
      const trimmed = next.trim();
      setCustomUpdateUrlState(next);
      saveStoredUpdateUrl(trimmed === defaultUpdateUrl ? "" : next, flavorId);
    },
    [defaultUpdateUrl, flavorId],
  );

  const resetUpdateUrl = useCallback(() => {
    setCustomUpdateUrlState(null);
    saveStoredUpdateUrl("", flavorId);
  }, [flavorId]);

  const setAutoCheck = useCallback((next: boolean) => {
    setAutoCheckState(next);
    saveAutoCheckEnabled(next, flavorId);
  }, [flavorId]);

  const checkForUpdate = useCallback(
    async (options?: { silent?: boolean; overrideUrl?: string }) => {
      const seq = ++checkSeq.current;
      const targetUrl = (options?.overrideUrl ?? effectiveUpdateUrl).trim();
      setReport(null);
      setDownloaded(null);
      setDownloading(false);
      if (!targetUrl || !versionInfo) {
        setChecking(false);
        return null;
      }
      const resolved = resolveGitHubRoute(targetUrl, activeSource, privacyMode, {
        autoRoute,
        allSources,
      });
      setChecking(true);
      if (!options?.silent) setError(null);
      try {
        const result = await checkManagerUpdate(targetUrl, resolved.mirrorPrefix);
        if (seq !== checkSeq.current) return null;
        setReport(result);
        setError(null);
        if (!options?.silent) {
          if (result.hasUpdate) {
            onStatus(
              `发现管理器新版本 v${result.latestVersion}（当前 v${result.currentVersion}）。`,
              { scope: "manager-update" },
            );
          } else {
            onStatus(`当前已是最新管理器版本（v${result.currentVersion}）。`, {
              scope: "manager-update",
            });
          }
        } else if (result.hasUpdate) {
          onStatus(`发现管理器新版本 v${result.latestVersion}，可在「版本管理」查看并更新。`, {
            scope: "manager-update",
          });
        }
        return result;
      } catch (err) {
        if (seq !== checkSeq.current) return null;
        if (resolveFailure(err).code === "operation_cancelled") return null;
        const message = privacyMode ? "检查管理器更新失败。" : formatFailureBanner("检查管理器更新失败", err);
        setError(message);
        if (!options?.silent) {
          onStatus(message, { scope: "manager-update", level: "error", privacyMessage: "检查管理器更新失败。" });
        }
        return null;
      } finally {
        if (seq === checkSeq.current) setChecking(false);
      }
    },
    [
      activeSource,
      allSources,
      autoRoute,
      versionInfo,
      effectiveUpdateUrl,
      onStatus,
      privacyMode,
    ],
  );

  // Optional opt-in check on desktop startup. Runs at most once per session.
  useEffect(() => {
    if (startupChecked.current || !isTauriRuntime() || !versionInfo) return;
    // A dedicated update channel may arrive with the signed compatibility
    // report after the desktop version query. Never probe an empty URL.
    if (autoCheck && !effectiveUpdateUrl) return;
    startupChecked.current = true;
    if (autoCheck && effectiveUpdateUrl) void checkForUpdate({ silent: true });
  }, [autoCheck, versionInfo, effectiveUpdateUrl, checkForUpdate]);

  const refreshAfterUpdate = useCallback(async () => {
    try {
      await refreshAuditLogs?.();
    } catch {
      onStatus("审计记录刷新失败，请稍后重试。", { scope: "manager-update", level: "warning" });
    }
  }, [refreshAuditLogs, onStatus]);

  const downloadUpdate = useCallback(async () => {
    const asset = report?.asset;
    if (!asset?.sha256) {
      onStatus("该版本未提供 SHA-256 校验摘要，请打开 GitHub 发布页手动核对后下载。", {
        scope: "manager-update",
        level: "warning",
      });
      return null;
    }
    const assetRoute = resolveGitHubRoute(asset.downloadUrl, activeSource, privacyMode, {
      autoRoute,
      allSources,
    });
    const seq = ++checkSeq.current;
    setDownloading(true);
    try {
      const result = await downloadManagerUpdate({
        downloadUrl: asset.downloadUrl,
        fileName: asset.fileName,
        expectedSizeBytes: asset.sizeBytes,
        expectedSha256: asset.sha256,
        mirrorPrefix: assetRoute.mirrorPrefix,
      });
      if (seq !== checkSeq.current) return null;
      setDownloaded(result);
      onStatus(`管理器安装包 ${result.fileName} 已下载并完成 SHA-256 校验。`, {
        scope: "manager-update",
        privacyMessage: "管理器安装包已下载并完成 SHA-256 校验。",
        persist: true,
      });
      await refreshAfterUpdate();
      return result;
    } catch (err) {
      if (seq !== checkSeq.current || resolveFailure(err).code === "operation_cancelled") return null;
      onStatus(privacyMode ? "下载管理器安装包失败。" : formatFailureBanner("下载管理器安装包失败", err), {
        scope: "manager-update",
        privacyMessage: "下载管理器安装包失败。",
        level: "error",
      });
      return null;
    } finally {
      if (seq === checkSeq.current) setDownloading(false);
    }
  }, [activeSource, allSources, autoRoute, onStatus, privacyMode, refreshAfterUpdate, report]);

  const launchDownloadedInstaller = useCallback(async () => {
    if (!downloaded) return;
    const seq = checkSeq.current;
    try {
      await launchManagerInstaller(downloaded.fileName, downloaded.sha256);
      if (seq !== checkSeq.current) return;
      onStatus(`已启动管理器安装程序 ${downloaded.fileName}，请按系统向导完成更新。`, {
        scope: "manager-update",
        privacyMessage: "已启动管理器安装程序，请按系统向导完成更新。",
        persist: true,
      });
      await refreshAfterUpdate();
    } catch (err) {
      if (seq !== checkSeq.current) return;
      // The native ticket is single-use. Require fresh evidence after failure.
      setDownloaded(null);
      setReport(null);
      const timeout = resolveFailure(err).code === "timeout";
      const message = timeout
        ? "系统未及时确认安装程序是否已打开。请先检查系统安装窗口，再决定是否重新检查更新。"
        : privacyMode ? "启动管理器安装程序失败。" : formatFailureBanner("启动管理器安装程序失败", err);
      onStatus(message, {
        scope: "manager-update", level: "error",
        privacyMessage: timeout ? message : "启动管理器安装程序失败。",
      });
    }
  }, [downloaded, onStatus, privacyMode, refreshAfterUpdate]);

  const revealDownloadedInstaller = useCallback(async () => {
    if (!downloaded) return;
    const seq = checkSeq.current;
    try {
      await revealDownloadedArtifact(downloaded.fileName, downloaded.sha256);
    } catch (err) {
      if (seq !== checkSeq.current) return;
      onStatus(privacyMode ? "打开下载目录失败。" : formatFailureBanner("打开下载目录失败", err), {
        scope: "manager-update",
        privacyMessage: "打开下载目录失败。",
        level: "error",
      });
    }
  }, [downloaded, onStatus, privacyMode]);

  const openReleasePage = useCallback(
    async (url?: string | null) => {
      const target =
        url?.trim() ||
        report?.releaseUrl ||
        (isCustomUrl ? "" : compatibilityManagerUrl?.trim() || versionInfo?.defaultReleasePageUrl);
      if (!target) return;
      const seq = checkSeq.current;
      try {
        await openManagerReleaseUrl(target);
      } catch (err) {
        if (seq !== checkSeq.current) return;
        onStatus(privacyMode ? "打开发布页失败。" : formatFailureBanner("打开发布页失败", err), {
          scope: "manager-update",
          privacyMessage: "打开发布页失败。",
          level: "error",
        });
      }
    },
    [compatibilityManagerUrl, isCustomUrl, privacyMode, onStatus, report?.releaseUrl, versionInfo?.defaultReleasePageUrl],
  );

  return {
    versionInfo,
    currentVersion: report?.currentVersion ?? versionInfo?.currentVersion ?? "",
    defaultUpdateUrl,
    customUpdateUrl,
    effectiveUpdateUrl,
    isCustomUrl,
    route,
    autoCheck: Boolean(autoCheck && effectiveUpdateUrl),
    canOpenPage: Boolean(report?.releaseUrl || (!isCustomUrl && (compatibilityManagerUrl || versionInfo?.defaultReleasePageUrl))),
    checking,
    downloading,
    report,
    error,
    downloaded,
    setCustomUpdateUrl,
    resetUpdateUrl,
    setAutoCheck,
    checkForUpdate,
    downloadUpdate,
    launchDownloadedInstaller,
    revealDownloadedInstaller,
    openReleasePage,
  };
}

export type ManagerUpdateController = ReturnType<typeof useManagerUpdate>;
