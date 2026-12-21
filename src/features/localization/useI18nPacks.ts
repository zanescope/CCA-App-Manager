import { useEffect, useRef, useState } from "react";
import { formatFailureBanner } from "../../shared/errorCopy";
import {
  clearOverrideI18nPacks,
  getActivePackSummaries,
  syncRemoteI18nPacks,
  type PackLocale,
  type PackSummary,
} from "../../shared/ipc";
import type { ClientKey } from "./clientMetadata";

interface I18nPacksDependencies {
  compatibilityRevision?: number;
  setStatusMessage: (message: string) => void;
  refreshAll: (manual?: boolean) => Promise<void>;
}

export function useI18nPacks({
  compatibilityRevision,
  setStatusMessage,
  refreshAll,
}: I18nPacksDependencies) {
  const mountedRef = useRef(false);
  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);
  const packRead = useRef(0);
  const [activePacks, setActivePacks] = useState<PackSummary[] | null>(null);
  const [packLocales, setPackLocales] = useState<Record<ClientKey, PackLocale>>({
    codex: "zh-CN",
    claude: "zh-CN",
    antigravity: "zh-CN",
  });

  function selectPackLocale(client: ClientKey, locale: PackLocale) {
    if (activePacks?.some((pack) => pack.app === client && pack.locale === locale)) {
      setPackLocales((previous) => ({ ...previous, [client]: locale }));
    }
  }

  async function handleRefreshActivePacks(silent = false) {
    const id = ++packRead.current;
    try {
      const packs = await getActivePackSummaries();
      if (mountedRef.current && id === packRead.current) setActivePacks(packs);
    } catch (err) {
      if (mountedRef.current && !silent && id === packRead.current) {
        setStatusMessage(formatFailureBanner("读取词库版本失败", err));
      }
    }
  }

  // Keep an already opened pack view current without querying unused packs
  // or producing toasts when a background refresh fails.
  useEffect(() => {
    if (compatibilityRevision !== undefined && packRead.current > 0) {
      void handleRefreshActivePacks(true);
    }
  }, [compatibilityRevision]);

  async function handleSyncRemotePacks(
    manifestUrl: string,
    expectedManifestSha256?: string | null,
    mirrorPrefix?: string | null,
  ) {
    try {
      const trimmedSha = expectedManifestSha256?.trim() || null;
      const trimmedMirror = mirrorPrefix?.trim() || null;
      const res = trimmedMirror
        ? await syncRemoteI18nPacks(manifestUrl, trimmedSha, trimmedMirror)
        : await syncRemoteI18nPacks(manifestUrl, trimmedSha);
      const appCount = new Set(res.updatedPacks.map((pack) => pack.app)).size;
      setStatusMessage(`已同步 ${appCount} 个应用的中文词库。`);
      // A downloaded pack can be older than the built-in one. Only report the effective set.
      setActivePacks(null);
      await handleRefreshActivePacks();
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("远程词库同步失败", err));
    }
  }

  async function handleClearOverridePacks() {
    try {
      const res = await clearOverrideI18nPacks();
      packRead.current++;
      setActivePacks(res.activePacks);
      setStatusMessage(
        res.removedFiles > 0
          ? `已移除 ${res.removedFiles} 份手动覆盖文件，优先使用有效的签名渠道词库，否则使用内置词库。`
          : "当前没有手动覆盖的词库。",
      );
      await refreshAll();
    } catch (err) {
      setStatusMessage(formatFailureBanner("清除手动词库覆盖失败", err));
    }
  }

  return {
    activePacks,
    packLocales,
    selectPackLocale,
    handleRefreshActivePacks,
    handleSyncRemotePacks,
    handleClearOverridePacks,
  };
}
