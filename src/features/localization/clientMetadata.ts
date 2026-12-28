import { clientVersionEvidence } from "../lifecycle/activeInstallation";
import { compareVersions } from "../../../mirror-kit/scripts/lib/client-version.mjs";
import type { LocalizationController } from "./useLocalization";
import { clientCapabilities } from "../../shared/clientCapabilities";
import type { AllAppsScanReport, ClientCompatibility, CodexLocalizeResult, CompatibilityReport, TargetApp } from "../../shared/ipc";

export type ClientKey = TargetApp;

export function codexLanguageWarning(result: CodexLocalizeResult | null) {
  if (!result) return;
  if (result.localeStatus === "skipped-user-modified") return "modified";
  if (result.localeStatus === "disabled") return "disabled";
  if (result.i18nGate?.status === "missing" && result.menuStats.replacedCount === 0) return "unverified";
}

export function currentCompatibility(
  client: ClientKey, scan: AllAppsScanReport | null, report?: CompatibilityReport | null,
) {
  const info = scan?.[client];
  if (!info?.detected) return;
  const status = report?.clients.find(entry => entry.app === client);
  // A new installation may have been discovered before its checks completed.
  if (status?.version && info.appVersion && status.version !== info.appVersion) return;
  const current = clientCapabilities(scan, client);
  if (current?.instanceId !== status?.instanceId) return;
  return status;
}

export function isBackupPending(client: ClientKey, scan: AllAppsScanReport | null | undefined): boolean {
  return Boolean(scan?.backupCheckPending && scan[client]?.detected && (scan.pendingBackups?.includes(client) ?? true));
}

export const CLIENT_ORDER: readonly ClientKey[] = ["claude", "codex", "antigravity"];

export const CLIENT_DISPLAY_NAMES: Record<ClientKey, string> = {
  claude: "Claude",
  codex: "Codex",
  antigravity: "Antigravity",
};

const INSTALL_KIND_LABELS: Record<string, string> = {
  "msix-store": "商店版",
  portable: "便携副本",
  "windows-user": "用户版",
  "windows-system": "系统版",
  "official-installer": "官方版",
  "macos-app": "macOS 应用",
  "linux-system": "Linux 系统包",
  "linux-appimage": "只读 AppImage",
  "linux-portable": "Linux 用户副本",
};

export function isMacOs(os?: string | null): boolean {
  const lower = os?.toLowerCase();
  return lower === "macos" || lower === "darwin";
}

function formatInstallKind(kind?: string | null): string {
  if (!kind) return "已安装";
  return INSTALL_KIND_LABELS[kind] ?? kind;
}

function isStoreBackedPortable(client: ClientKey, scan: AllAppsScanReport | null): boolean {
  if (client === "codex") {
    return Boolean(
      scan?.codex.detected &&
        scan.codex.installKind === "portable" &&
        scan.codexMsixPackageVersion,
    );
  }
  if (client === "claude") {
    return Boolean(
      scan?.claude.detected &&
        scan.claude.installKind === "portable" &&
        scan.claudeMsixPackageVersion,
    );
  }
  return false;
}

export function formatClientInstallKind(client: ClientKey, scan: AllAppsScanReport | null): string {
  const info = scan?.[client];
  if (!info?.detected) return "未检测到";
  if (client === "codex" && info.installKind === "msix-store") return "官方 MSIX";
  return formatInstallKind(info.installKind);
}

export function formatClientInstallKindTooltip(client: ClientKey, scan: AllAppsScanReport | null): string | undefined {
  const info = scan?.[client];
  if (!info?.detected) return undefined;
  if (isStoreBackedPortable(client, scan)) {
    if (client === "codex") {
      return `本机另有官方 MSIX（包版本 v${scan?.codexMsixPackageVersion}）。离线安装只更新系统应用，保留当前便携副本。`;
    }
    const storeVer = scan?.claudeMsixPackageVersion;
    return `已关联微软商店原版（包版本 v${storeVer}）：汉化与运行使用便携副本，商店原版独立更新。`;
  }
  return info.installKind ? `安装类型：${formatClientInstallKind(client, scan)}` : undefined;
}

export function installedClientVersion(client: ClientKey, scan: AllAppsScanReport | null): string | null {
  const row = scan?.[client];
  if (!scan || !row?.detected) return null;
  const evidence = clientVersionEvidence(scan, client);
  if (scan.clientVersions?.some(item => item.app === client)) {
    return evidence?.evidence === "known" && evidence.appSource !== "unknown" ? evidence.appVersion : null;
  }
  // Old reports could copy a normalized AppX identity into appVersion.
  if (row.installKind === "msix-store") {
    const codex = client === "codex";
    const inner = codex ? scan.codexMsixAppVersion : scan.claudeMsixAppVersion;
    if (inner) return inner;
    // Before version evidence was available Codex could report an exported
    // package label in the generic field. Preserve it only as a diagnostic.
    if (codex && scan.codexMsixPackageVersion) return null;
    const pkg = codex ? scan.codexMsixPackageVersion : scan.claudeMsixPackageVersion;
    if (pkg && compareVersions(pkg, row.appVersion) === 0) return null;
  }
  return row.appVersion ?? null;
}

export function firstDetectedClient(scan: AllAppsScanReport | null): ClientKey {
  return CLIENT_ORDER.find((client) => scan?.[client]?.detected) ?? CLIENT_ORDER[0];
}

export function needsPortableCopy(client: ClientKey, scan: AllAppsScanReport | null): boolean {
  if (!scan) return false;
  const route = clientCapabilities(scan, client)?.localizationRoute;
  if (route) return route === "createPortable" || route === "selectPortable";
  if (client === "codex") return Boolean(scan.codex.portableRecommended);
  if (client === "claude") return scan.os === "windows" && scan.claude.installKind === "msix-store";
  return false;
}

export function isClientLocalized(client: ClientKey, scan: AllAppsScanReport | null): boolean {
  const info = scan?.[client];
  if (!info?.detected) return false;
  // Trust explicit `localized` boolean from Rust baseline scan (`PatchedByCca`);
  // after 一键还原, `hasBackup` remains true while `localized` flips to false.
  if (typeof info.localized === "boolean") {
    return info.localized;
  }
  return Boolean(info.hasBackup);
}

export function localizationTarget(client: ClientKey, scan: AllAppsScanReport | null) {
  const info = scan?.[client];
  const capability = clientCapabilities(scan, client);
  const detected = Boolean(info?.detected);
  const installRoot = info?.installRoot ?? null;
  const asarPath = client === "claude"
    ? scan?.claude.frontendAsarPath ?? scan?.claude.appAsarPath ?? null
    : scan?.[client].asarPath ?? null;
  const autoPortable = needsPortableCopy(client, scan);
  const hasBackup = Boolean(info?.hasBackup);
  const isLocalized = isClientLocalized(client, scan);
  const canBackup = capability?.canBackup ?? (detected && Boolean(asarPath) && !autoPortable && info?.installKind !== "msix-store");
  return {
    detected, installRoot, asarPath, autoPortable, hasBackup, isLocalized, canBackup,
    capability,
    canLocalize: capability ? capability.localizationRoute !== "unavailable" : detected && Boolean(autoPortable ? installRoot : asarPath),
    canRestore: capability?.canRestore ?? (canBackup && hasBackup && (isLocalized || Boolean(info?.portalInstalled))),
  };
}

export function localizationAction(
  client: ClientKey, scan: AllAppsScanReport | null, actions: LocalizationController, compatibility?: ClientCompatibility,
) {
  const target = localizationTarget(client, scan);
  const { installRoot, asarPath, autoPortable } = target;
  const name = CLIENT_DISPLAY_NAMES[client];
  // MSIX is immutable. Never clone into an existing portable directory or
  // silently patch a different version when the user selected the original.
  const switchToPortable = target.capability ? target.capability.localizationRoute === "selectPortable" :
    Boolean(autoPortable && scan?.[`${client}InstallOptions`]?.some(
    option => option.installKind === "portable" && !option.active,
  ));
  const busyKey = switchToPortable ? `${client}:TrackProtocol` : autoPortable ? `${client}:${name}PortableClone` : `${client}:Localize${name}`;
  const missingPack = !autoPortable && compatibility?.localization === "deferred" &&
    Boolean(compatibility.message?.includes("自定义词库快照不可用"));
  const runLocalize = () => {
    if (missingPack && asarPath) {
      return actions.requestReplacementPack({ client, asarPath, installRoot, preferredLocale: compatibility?.preferredLocale });
    }
    if (switchToPortable) {
      return client === "claude" ? actions.handleConfigureClaudeProtocol("portable", false)
        : actions.handleSyncClientProtocol(client, "portable", false);
    }
    switch (client) {
      case "codex":
        return autoPortable ? actions.handleOneClickLocalizeMsixCodex(installRoot) : actions.handleLocalizeCodex(asarPath, installRoot);
      case "claude":
        return autoPortable ? actions.handleOneClickLocalizeMsixClaude(installRoot) : actions.handleLocalizeClaude(asarPath, installRoot);
      case "antigravity":
        return actions.handleLocalizeAntigravity(asarPath, installRoot);
    }
  };
  const blocked = compatibility?.localization === "blocked";
  const unsupported = !autoPortable && compatibility?.localization === "unsupported";
  const canLocalize = switchToPortable || (target.canLocalize && !blocked && !unsupported);
  const referenceClient = target.detected && isMacOs(scan?.os) && client !== "codex" &&
    !target.isLocalized && (blocked || unsupported) ? client : null;
  const localizationHint = missingPack ? "原自定义词库不可用，请重新选择词库" : switchToPortable
    ? "原版只读，请切换到已有的便携版进行汉化或还原"
    : referenceClient
      ? client === "antigravity" ? "优先使用应用内语言设置" : "保留原版，可离线查词"
      : blocked
    ? "当前版本汉化受限，请查看「版本兼容性」"
    : unsupported ? "当前版本暂不支持汉化" : target.detected ? target.capability?.localizationReason ?? undefined : undefined;
  const canKeepPlugin = target.canRestore && target.capability?.canDisableLanguage === true &&
    Boolean(scan?.[client].portalInstalled);
  const restoreAll = () => actions.handleRestore(client, asarPath, installRoot);
  const disableLanguage = () => actions.handleDisableLanguage(client, asarPath, installRoot);
  return { ...target, switchToPortable, canLocalize, referenceClient, localizationHint, busyKey, runLocalize,
    canKeepPlugin, restoreAll, disableLanguage, missingPack };
}

export function clientLaunchInfo(
  client: ClientKey,
  scan: AllAppsScanReport | null,
  hasLaunchApp: boolean,
) {
  const info = scan?.[client];
  const detected = Boolean(info?.detected);
  const installRoot = info?.installRoot ?? null;
  const isWin = scan?.os === "windows";
  const route = clientCapabilities(scan, client)?.launchRoute;
  const canLaunchCodexPortable = route ? route === "codexPortable" : Boolean(
    client === "codex" && isWin && info?.installKind === "portable" && detected && installRoot,
  );
  const canLaunchStoreOriginal = route ? route === "store" && hasLaunchApp : Boolean(
    (client === "claude" || client === "codex") &&
      isWin &&
      info?.installKind === "msix-store" &&
      detected &&
      installRoot &&
      hasLaunchApp,
  );
  const storeOriginalRootForMenu: string | null =
    client === "claude" && info?.installKind === "portable"
      ? (scan?.claudeMsixInstallRoot ?? null)
      : client === "codex" && info?.installKind === "portable"
        ? (scan?.codexMsixInstallRoot ?? null)
        : null;
  const canLaunchClient = route ? canLaunchCodexPortable || (route !== "unavailable" && hasLaunchApp) : Boolean(
    detected &&
      installRoot &&
      (canLaunchCodexPortable ||
        canLaunchStoreOriginal ||
        (!needsPortableCopy(client, scan) && hasLaunchApp)),
  );
  return {
    installRoot,
    canLaunchCodexPortable,
    canLaunchStoreOriginal,
    storeOriginalRootForMenu,
    canLaunchClient,
  };
}
