import type { RefObject } from "react";
import type { AllAppsScanReport, BuildFlavor } from "../../shared/ipc";
import type { LocalizationController } from "../localization/useLocalization";
import type { Client } from "./ProviderFields";

export interface ConfigPluginOption {
  /** Whether this flavor enables an in-app config plugin for this client on this OS. */
  available: boolean;
  /** Whether the currently detected local install can be patched directly. */
  supported: boolean;
  /** Tooltip/hint shown when available && !supported (e.g. read-only MSIX Store install). */
  unsupportedReason?: string;
  /** Whether the plugin is currently detected as installed by scan. */
  installed: boolean;
  /** BusyButton key for independent install/remove actions. */
  busyKey: string;
  /** Install plugin; resolves true on success / already installed, false on defer or error. */
  onInstall: () => Promise<boolean>;
  /** Remove plugin; resolves true on success / already clean, false on defer or error. */
  onRemove: () => Promise<boolean>;
  /** Optional ref for programmatic focus (e.g. navigating from portal to Codex plugin). */
  focusRef?: RefObject<HTMLInputElement | null>;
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
  codexFocusRef?: RefObject<HTMLInputElement | null>,
): ConfigPluginOption | null {
  const isCommunityFlavor = !flavor || flavor.flavorId?.toLowerCase() === "community";
  if (isCommunityFlavor || !scan || scan.os !== "windows") {
    return null;
  }

  if (client === "claude-desktop") {
    if (!flavor.clientPortal?.clients?.claude || !scan.claude.detected) return null;
    const asarPath = scan.claude.appAsarPath;
    const supported = Boolean(scan.claude.installKind !== "msix-store" && asarPath);
    return {
      available: true,
      supported,
      unsupportedReason: supported
        ? undefined
        : "微软商店版需先完成汉化创建便携副本后再安装配置插件",
      installed: Boolean(scan.claude.portalInstalled),
      busyKey: "claude:InProcessPortal",
      onInstall: () =>
        actions.handleApplyClaudeInProcessPortal
          ? actions.handleApplyClaudeInProcessPortal(asarPath, scan.claude.installRoot, Boolean(scan.claude.portalInstalled))
          : Promise.resolve(false),
      onRemove: () =>
        actions.handleRemoveClaudeInProcessPortal
          ? actions.handleRemoveClaudeInProcessPortal(asarPath, scan.claude.installRoot)
          : Promise.resolve(false),
    };
  }

  if (client === "codex") {
    if (!flavor.clientPortal?.codexInProcessSidebar || !scan.codex.detected) return null;
    const asarPath = scan.codex.asarPath;
    const supported = Boolean(scan.codex.installKind === "portable" && asarPath);
    return {
      available: true,
      supported,
      unsupportedReason: supported ? undefined : "微软商店版需先完成汉化创建便携副本后再安装配置插件",
      installed: Boolean(scan.codex.portalInstalled),
      busyKey: "codex:AccountSidebar",
      onInstall: () =>
        actions.handleInstallCodexAccountSidebar
          ? actions.handleInstallCodexAccountSidebar(asarPath, scan.codex.installRoot, Boolean(scan.codex.portalInstalled))
          : Promise.resolve(false),
      onRemove: () =>
        actions.handleRemoveCodexAccountSidebar
          ? actions.handleRemoveCodexAccountSidebar(asarPath, scan.codex.installRoot)
          : Promise.resolve(false),
      focusRef: codexFocusRef,
    };
  }

  if (client === "antigravity") {
    if (!flavor.clientPortal?.clients?.antigravity || !scan.antigravity.detected) return null;
    const asarPath = scan.antigravity.asarPath;
    const supported = Boolean(asarPath);
    return {
      available: true,
      supported,
      unsupportedReason: supported ? undefined : "未检测到可写入的 Antigravity app.asar",
      installed: Boolean(scan.antigravity.portalInstalled),
      busyKey: "antigravity:InProcessPortal",
      onInstall: () =>
        actions.handleApplyAntigravityInProcessPortal
          ? actions.handleApplyAntigravityInProcessPortal(asarPath, scan.antigravity.installRoot, Boolean(scan.antigravity.portalInstalled))
          : Promise.resolve(false),
      onRemove: () =>
        actions.handleRemoveAntigravityInProcessPortal
          ? actions.handleRemoveAntigravityInProcessPortal(asarPath, scan.antigravity.installRoot)
          : Promise.resolve(false),
    };
  }

  return null;
}
