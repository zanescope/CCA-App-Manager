import type { AllAppsScanReport } from "../../shared/ipc";
import { BusyButton } from "../../shared/BusyButton";
import { clientCapabilities } from "../../shared/clientCapabilities";
import type { StepMoreMenuItem } from "../../ui/StepMoreMenu";
import type { LifecycleController } from "../lifecycle/useLifecycle";
import { claudeRuntimeMenu } from "../lifecycle/useClaudeRuntime";
import { ChineseReference } from "./ChineseReference";
import { clientLaunchInfo, type ClientKey, type localizationAction } from "./clientMetadata";
import type { LocalizationController } from "./useLocalization";

type LanguageAction = ReturnType<typeof localizationAction>;
type ClientProps = { client: ClientKey; actions: LocalizationController; switching: boolean };

export function ClientLanguageAction({ client, actions, switching, language, done, sidebar }: ClientProps & {
  language: LanguageAction;
  done: boolean;
  sidebar?: boolean;
}) {
  const { autoPortable, switchToPortable, canRestore, referenceClient, localizationHint, canKeepPlugin } = language;
  const className = sidebar
    ? done ? "btn btn-sm" : "btn btn-primary btn-sm"
    : done ? "btn step-inline-btn" : "btn btn-primary step-cta-btn";
  if (referenceClient && !done) {
    return <ChineseReference key={referenceClient} client={referenceClient}
      locale={actions.packLocales?.[client]} className={className} />;
  }
  if (done && canRestore) {
    return <BusyButton busyKey={`${client}:Restore`} className={className} disabled={switching}
      title={canKeepPlugin ? "关闭汉化并保留配置插件" : undefined}
      onAction={canKeepPlugin ? language.disableLanguage : language.restoreAll}>
      {canKeepPlugin ? "关闭汉化" : "一键还原"}
    </BusyButton>;
  }
  return (
    <BusyButton busyKey={language.busyKey} className={className} disabled={switching || !language.canLocalize}
      title={localizationHint ?? (sidebar && !done && autoPortable ? "自动从 MSIX 创建可写便携副本并立即完成汉化" : undefined)}
      onAction={language.runLocalize}>
      {language.missingPack ? "选择词库" : done ? "重新汉化" : switchToPortable ? "切换到便携版" : "一键汉化"}
    </BusyButton>
  );
}

export function ClientLaunchButton({ client, actions, switching, launch, title, sidebar }: ClientProps & {
  launch: ReturnType<typeof clientLaunchInfo>;
  title?: string;
  sidebar?: boolean;
}) {
  if (sidebar && !launch.canLaunchClient) return null;
  return (
    <BusyButton busyKey={`${client}:LaunchApp`}
      pendingLabel={client === "codex" ? <span title="如果刚关闭 Codex，管理器会等待会话文件释放后自动打开。">正在启动</span> : undefined}
      className={sidebar ? "btn btn-sm" : "btn client-launch-btn"}
      disabled={switching || !launch.canLaunchClient} title={title}
      onAction={() => launch.canLaunchCodexPortable
        ? actions.handleLaunchCodexPortable(launch.installRoot)
        : actions.handleLaunchApp(client, launch.installRoot)}>
      打开应用
    </BusyButton>
  );
}

export function languageMenu(language: LanguageAction, switching: boolean): StepMoreMenuItem[] {
  if (!language.canRestore) return [];
  const items: StepMoreMenuItem[] = [];
  if (language.isLocalized) items.push({
    id: "relocalize", label: language.missingPack ? "选择词库" : "重新汉化", description: language.localizationHint,
    disabled: switching || !language.canLocalize, onSelect: language.runLocalize,
  });
  if (language.canKeepPlugin || !language.isLocalized) items.push({
    id: "restore-stock", label: "完整还原（同时移除配置插件）",
    disabled: switching, onSelect: language.restoreAll,
  });
  return items;
}

type MenuOptions = {
  client: ClientKey;
  scan: AllAppsScanReport | null;
  actions: LocalizationController;
  lifecycle?: LifecycleController;
  storeRoot: string | null;
  openFromMenu: (client: ClientKey) => void;
  checkUpdates?: boolean;
  sidebar?: {
    busy: boolean;
    detected: boolean;
    canInstall: boolean;
    targetLabel?: string | null;
    extraItems: StepMoreMenuItem[];
  };
};

export function clientMenuItems({
  client, scan, actions, lifecycle, storeRoot, openFromMenu, checkUpdates, sidebar,
}: MenuOptions): StepMoreMenuItem[] {
  const items: StepMoreMenuItem[] = [];
  if (client === "claude" && lifecycle &&
      (clientCapabilities(scan, client)?.canPrepareRuntime ?? Boolean(scan?.claude.appAsarPath))) {
    items.push(...claudeRuntimeMenu(lifecycle.handleClaudeRuntime, lifecycle.openClaudeRuntimeDialog));
  }
  if (sidebar) items.push(...sidebar.extraItems);
  if (checkUpdates && lifecycle) items.push({
    id: "check-updates", label: "检查更新", disabled: !lifecycle.activeDownloadSource,
    onSelect: () => lifecycle.handleCheckClientUpdates(client),
  });
  if (storeRoot && actions.handleLaunchApp) items.push({
    id: "open-store-original",
    label: client === "codex" ? "打开官方 MSIX 版" : "打开商店原版",
    onSelect: () => actions.handleLaunchApp(client, storeRoot),
  });
  const available = Boolean(lifecycle?.handleOneClickInstallClient && lifecycle.activeDownloadSource);
  if (sidebar && !available) return items;
  const direct = sidebar && !sidebar.detected;
  items.push({
    id: "reinstall", label: direct ? "一键下载并安装" : "重新安装",
    disabled: !available || Boolean(sidebar?.busy) || Boolean(direct && !sidebar.canInstall),
    description: direct && sidebar.targetLabel ? sidebar.targetLabel : undefined,
    opensDialog: !direct,
    onSelect: () => direct && lifecycle ? lifecycle.handleOneClickInstallClient(client) : openFromMenu(client),
  });
  if (direct) items.push({
    id: "choose-version", label: "版本选择", disabled: sidebar.busy, opensDialog: true,
    onSelect: () => openFromMenu(client),
  });
  return items;
}
