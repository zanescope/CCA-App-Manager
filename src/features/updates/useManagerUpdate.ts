import { useCallback, useEffect, useRef, useState } from "react";
import type { StatusNoticeOptions } from "../../app/useWorkbench";
import { formatFailureBanner } from "../../shared/errorCopy";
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
  DEFAULT_MANAGER_UPDATE_URL,
  resolveGitHubRoute,
  type DownloadSourceProfile,
} from "../lifecycle/catalogSources";

const MANAGER_UPDATE_URL_STORAGE_KEY = "cca.ui.managerUpdateUrl.v1";
const MANAGER_AUTO_CHECK_STORAGE_KEY = "cca.ui.managerAutoCheck.v1";

function loadStoredUpdateUrl(): string {
  try {
    if (typeof window === "undefined" || !window.localStorage) return "";
    return window.localStorage.getItem(MANAGER_UPDATE_URL_STORAGE_KEY)?.trim() ?? "";
  } catch {
    return "";
  }
}

function saveStoredUpdateUrl(url: string): void {
  try {
    if (typeof window === "undefined" || !window.localStorage) return;
    const trimmed = url.trim();
    if (!trimmed || trimmed === DEFAULT_MANAGER_UPDATE_URL) {
      window.localStorage.removeItem(MANAGER_UPDATE_URL_STORAGE_KEY);
    } else {
      window.localStorage.setItem(MANAGER_UPDATE_URL_STORAGE_KEY, trimmed);
    }
  } catch {
    // Ignore restricted storage environments.
  }
}

function loadAutoCheckEnabled(): boolean {
  try {
    if (typeof window === "undefined" || !window.localStorage) return false;
    return window.localStorage.getItem(MANAGER_AUTO_CHECK_STORAGE_KEY) === "true";
  } catch {
    return false;
  }
}

function saveAutoCheckEnabled(enabled: boolean): void {
  try {
    if (typeof window === "undefined" || !window.localStorage) return;
    window.localStorage.setItem(MANAGER_AUTO_CHECK_STORAGE_KEY, String(enabled));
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
  const [customUpdateUrl, setCustomUpdateUrlState] = useState<string>(() => loadStoredUpdateUrl());
  const [autoCheck, setAutoCheckState] = useState<boolean>(() => loadAutoCheckEnabled());
  const [checking, setChecking] = useState(false);
  const [downloading, setDownloading] = useState(false);
  const [report, setReport] = useState<ManagerUpdateCheckReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [downloaded, setDownloaded] = useState<ManagerUpdateDownloadResult | null>(null);
  const checkSeq = useRef(0);
  const startupChecked = useRef(false);

  const defaultUpdateUrl =
    compatibilityManagerUrl?.trim() ||
    versionInfo?.defaultReleasePageUrl ||
    DEFAULT_MANAGER_UPDATE_URL;
  const effectiveUpdateUrl = customUpdateUrl.trim() || defaultUpdateUrl;
  const isCustomUrl = Boolean(
    customUpdateUrl.trim() && customUpdateUrl.trim() !== defaultUpdateUrl,
  );
  const route = resolveGitHubRoute(effectiveUpdateUrl, activeSource, privacyMode, {
    autoRoute,
    allSources,
  });

  useEffect(() => {
    let active = true;
    void Promise.resolve(getManagerVersion?.())
      .then((info) => {
        if (active && info) setVersionInfo(info);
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
      const trimmed = next.trim();
      setCustomUpdateUrlState(trimmed === defaultUpdateUrl ? "" : next);
      saveStoredUpdateUrl(trimmed === defaultUpdateUrl ? "" : next);
    },
    [defaultUpdateUrl],
  );

  const resetUpdateUrl = useCallback(() => {
    setCustomUpdateUrlState("");
    saveStoredUpdateUrl("");
  }, []);

  const setAutoCheck = useCallback((next: boolean) => {
    setAutoCheckState(next);
    saveAutoCheckEnabled(next);
  }, []);

  const checkForUpdate = useCallback(
    async (options?: { silent?: boolean; overrideUrl?: string }) => {
      const seq = ++checkSeq.current;
      const targetUrl = (options?.overrideUrl ?? effectiveUpdateUrl).trim() || defaultUpdateUrl;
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
        if (
          downloaded &&
          result.asset?.sha256 &&
          downloaded.sha256.toLowerCase() !== result.asset.sha256.toLowerCase()
        ) {
          setDownloaded(null);
        }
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
        const message = formatFailureBanner("检查管理器更新失败", err);
        setError(message);
        if (!options?.silent) {
          onStatus(message, { scope: "manager-update", level: "error" });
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
      defaultUpdateUrl,
      downloaded,
      effectiveUpdateUrl,
      onStatus,
      privacyMode,
    ],
  );

  // Optional opt-in check on desktop startup. Runs at most once per session.
  useEffect(() => {
    if (!autoCheck || startupChecked.current || !isTauriRuntime()) return;
    if (!versionInfo) return;
    startupChecked.current = true;
    void checkForUpdate({ silent: true });
  }, [autoCheck, versionInfo, checkForUpdate]);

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
    setDownloading(true);
    try {
      const result = await downloadManagerUpdate({
        downloadUrl: asset.downloadUrl,
        fileName: asset.fileName,
        expectedSizeBytes: asset.sizeBytes,
        expectedSha256: asset.sha256,
        mirrorPrefix: assetRoute.mirrorPrefix,
      });
      setDownloaded(result);
      onStatus(`管理器安装包 ${result.fileName} 已下载并完成 SHA-256 校验。`, {
        scope: "manager-update",
        persist: true,
      });
      await refreshAuditLogs?.();
      return result;
    } catch (err) {
      onStatus(formatFailureBanner("下载管理器安装包失败", err), {
        scope: "manager-update",
        level: "error",
      });
      return null;
    } finally {
      setDownloading(false);
    }
  }, [activeSource, allSources, autoRoute, onStatus, privacyMode, refreshAuditLogs, report]);

  const launchDownloadedInstaller = useCallback(async () => {
    if (!downloaded) return;
    try {
      await launchManagerInstaller(downloaded.fileName, downloaded.sha256);
      onStatus(`已启动管理器安装程序 ${downloaded.fileName}，请按系统向导完成更新。`, {
        scope: "manager-update",
        persist: true,
      });
      await refreshAuditLogs?.();
    } catch (err) {
      onStatus(formatFailureBanner("启动管理器安装程序失败", err), {
        scope: "manager-update",
        level: "error",
      });
    }
  }, [downloaded, onStatus, refreshAuditLogs]);

  const revealDownloadedInstaller = useCallback(async () => {
    if (!downloaded) return;
    try {
      await revealDownloadedArtifact(downloaded.fileName, downloaded.sha256);
    } catch (err) {
      onStatus(formatFailureBanner("打开下载目录失败", err), {
        scope: "manager-update",
        level: "error",
      });
    }
  }, [downloaded, onStatus]);

  const openReleasePage = useCallback(
    async (url?: string | null) => {
      const target =
        url?.trim() ||
        report?.releaseUrl ||
        compatibilityManagerUrl?.trim() ||
        versionInfo?.defaultReleasePageUrl ||
        DEFAULT_MANAGER_UPDATE_URL;
      try {
        await openManagerReleaseUrl(target);
      } catch (err) {
        onStatus(formatFailureBanner("打开发布页失败", err), {
          scope: "manager-update",
          level: "error",
        });
      }
    },
    [compatibilityManagerUrl, onStatus, report?.releaseUrl, versionInfo?.defaultReleasePageUrl],
  );

  return {
    versionInfo,
    currentVersion: report?.currentVersion ?? versionInfo?.currentVersion ?? "1.0.0",
    defaultUpdateUrl,
    customUpdateUrl,
    effectiveUpdateUrl,
    isCustomUrl,
    route,
    autoCheck,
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
