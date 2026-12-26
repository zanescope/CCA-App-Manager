import { useSyncExternalStore, type RefObject } from "react";
import { clientPortalForBuild } from "../../shared/buildFlavor";
import { clientCapabilities } from "../../shared/clientCapabilities";
import { invokeCommand, type AllAppsScanReport, type BuildFlavor } from "../../shared/ipc";
import type { ConfigPluginAction, PortalClient } from "../../shared/ipc/generated";
import type { LocalizationController } from "../localization/useLocalization";
import type { Client } from "./ProviderFields";

export interface ConfigPluginOption {
  /** Whether this flavor enables an in-app config plugin for this client on this OS. */
  available: boolean;
  /** Whether the currently detected local install can be patched directly. */
  supported: boolean;
  /** A version restriction can prevent installation while still allowing removal. */
  status?: string;
  /** Tooltip/hint shown when available && !supported (e.g. read-only MSIX Store install). */
  unsupportedReason?: string;
  /** Whether the plugin is currently detected as installed by scan. */
  installed: boolean;
  /** BusyButton key for independent install/remove actions. */
  busyKey: string;
  /** Inspect the actual target, since the scan can predate the configuration change. */
  onInspect: () => Promise<ConfigPluginAction>;
  /** Install plugin; resolves true on success / already installed, false on defer or error. */
  onInstall: (update?: boolean) => Promise<boolean>;
  /** Remove plugin; resolves true on success / already clean, false on defer or error. */
  onRemove: () => Promise<boolean>;
  /** Optional ref for programmatic focus (e.g. navigating from portal to Codex plugin). */
  focusRef?: RefObject<HTMLSpanElement | null>;
}

const preferencePrefix = "cca.ui.autoInstallPlugin.";
const preferenceChanged = "cca:auto-install-plugin-changed";
// Keep explicit choices for this session if the WebView blocks local storage.
const sessionChoices = new Map<string, boolean>();

function subscribeToPreferences(notify: () => void) {
  function onStorage(event: StorageEvent) {
    if (event.key === null) sessionChoices.clear();
    else if (event.key.startsWith(preferencePrefix)) sessionChoices.delete(event.key);
    else return;
    notify();
  }
  // The native storage event only reaches other windows. Advanced tools and
  // the connection panel can stay mounted together in this window.
  window.addEventListener("storage", onStorage);
  window.addEventListener(preferenceChanged, notify);
  return () => {
    window.removeEventListener("storage", onStorage);
    window.removeEventListener(preferenceChanged, notify);
  };
}

function readPreference(key: string) {
  const cached = sessionChoices.get(key);
  if (cached !== undefined) return cached;
  try {
    return window.localStorage.getItem(key) !== "false";
  } catch {
    return true;
  }
}

export function useAutoInstallPlugin(client: Client) {
  const key = preferencePrefix + client;
  const enabled = useSyncExternalStore(subscribeToPreferences, () => readPreference(key));
  function remember(value: boolean) {
    try {
      window.localStorage.setItem(key, String(value));
      sessionChoices.delete(key);
    } catch {
      sessionChoices.set(key, value);
    }
    window.dispatchEvent(new Event(preferenceChanged));
  }
  return [enabled, remember] as const;
}

function pluginInspector(client: PortalClient, asarPath: string | null) {
  return () => asarPath
    ? invokeCommand("inspect_config_plugin", { client, asarPath })
    : Promise.resolve("blocked" as const);
}

export function resolveConfigPluginOption(
  client: Client,
  scan: AllAppsScanReport | null,
  flavor: BuildFlavor | null,
  actions: Partial<
    Pick<
      LocalizationController,
      | "handleInstallCodexAccountSidebar"
      | "handleRemoveCodexAccountSidebar"
      | "handleApplyClaudeInProcessPortal"
      | "handleRemoveClaudeInProcessPortal"
      | "handleApplyAntigravityInProcessPortal"
      | "handleRemoveAntigravityInProcessPortal"
    >
  >,
  codexFocusRef?: RefObject<HTMLSpanElement | null>,
): ConfigPluginOption | null {
  const portal = clientPortalForBuild(flavor);
  if (!portal || scan?.os !== "windows") {
    return null;
  }

  if (client === "claude-desktop") {
    if (!portal.clients?.claude || !scan.claude.detected) return null;
    const asarPath = scan.claude.appAsarPath;
    const capability = clientCapabilities(scan, "claude");
    const supported = capability?.supportsInProcessPlugin ?? Boolean(scan.claude.installKind !== "msix-store" && asarPath);
    return {
      available: true,
      supported,
      unsupportedReason: capability?.pluginReason ?? (supported
        ? undefined
        : scan.claude.installKind === "msix-store"
          ? scan.claudeInstallOptions?.some(o => o.installKind === "portable")
            ? "请切换到便携版安装插件" : "商店版请先创建便携副本"
          : "未找到 Claude 应用文件，请重新检测"),
      installed: Boolean(scan.claude.portalInstalled),
      busyKey: "claude:InProcessPortal",
      onInspect: pluginInspector("claude", asarPath),
      onInstall: (update = Boolean(scan.claude.portalInstalled)) =>
        actions.handleApplyClaudeInProcessPortal
          ? actions.handleApplyClaudeInProcessPortal(asarPath, scan.claude.installRoot, update)
          : Promise.resolve(false),
      onRemove: () =>
        actions.handleRemoveClaudeInProcessPortal
          ? actions.handleRemoveClaudeInProcessPortal(asarPath, scan.claude.installRoot)
          : Promise.resolve(false),
    };
  }

  if (client === "codex") {
    if (!portal.codexInProcessSidebar || !portal.clients?.codex ||
        portal.presentations?.codex !== "sidebar" || !scan.codex.detected) return null;
    const asarPath = scan.codex.asarPath;
    const capability = clientCapabilities(scan, "codex");
    const supported = capability?.supportsInProcessPlugin ?? Boolean(scan.codex.installKind === "portable" && asarPath);
    return {
      available: true,
      supported,
      unsupportedReason: capability?.pluginReason ?? (supported ? undefined : scan.codex.installKind !== "portable"
        ? scan.codexInstallOptions?.some(o => o.installKind === "portable")
          ? "请切换到便携版安装插件" : "请先创建 Codex 便携副本"
        : "未找到 Codex 应用文件，请重新检测"),
      installed: Boolean(scan.codex.portalInstalled),
      busyKey: "codex:AccountSidebar",
      onInspect: pluginInspector("codex", asarPath),
      onInstall: (update = Boolean(scan.codex.portalInstalled)) =>
        actions.handleInstallCodexAccountSidebar
          ? actions.handleInstallCodexAccountSidebar(asarPath, scan.codex.installRoot, update)
          : Promise.resolve(false),
      onRemove: () =>
        actions.handleRemoveCodexAccountSidebar
          ? actions.handleRemoveCodexAccountSidebar(asarPath, scan.codex.installRoot)
          : Promise.resolve(false),
      focusRef: codexFocusRef,
    };
  }

  if (client === "antigravity") {
    if (!portal.clients?.antigravity || !scan.antigravity.detected) return null;
    const asarPath = scan.antigravity.asarPath;
    const capability = clientCapabilities(scan, "antigravity");
    const supported = capability?.supportsInProcessPlugin ?? Boolean(asarPath);
    return {
      available: true,
      supported,
      unsupportedReason: capability?.pluginReason ?? (supported ? undefined : "未找到 Antigravity 应用文件，请重新检测"),
      installed: Boolean(scan.antigravity.portalInstalled),
      busyKey: "antigravity:InProcessPortal",
      onInspect: pluginInspector("antigravity", asarPath),
      onInstall: (update = Boolean(scan.antigravity.portalInstalled)) =>
        actions.handleApplyAntigravityInProcessPortal
          ? actions.handleApplyAntigravityInProcessPortal(asarPath, scan.antigravity.installRoot, update)
          : Promise.resolve(false),
      onRemove: () =>
        actions.handleRemoveAntigravityInProcessPortal
          ? actions.handleRemoveAntigravityInProcessPortal(asarPath, scan.antigravity.installRoot)
          : Promise.resolve(false),
    };
  }

  return null;
}
