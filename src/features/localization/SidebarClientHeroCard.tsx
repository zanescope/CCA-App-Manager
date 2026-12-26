import { LastChecked } from "../lifecycle/LastChecked";
import { useEffect, useState, type RefObject } from "react";
import { useFlavor } from "../../app/FlavorContext";
import { clientPortalForBuild } from "../../shared/buildFlavor";
import { ChineseReference } from "./ChineseReference";
import { BusyButton, useBusyAction } from "../../shared/BusyButton";
import type { AllAppsScanReport } from "../../shared/ipc";
import { useCopyFeedback } from "../../shared/useCopyFeedback";
import { ClientBrandLogo } from "../../ui/Icons";
import { StepMoreMenu, type StepMoreMenuItem } from "../../ui/StepMoreMenu";
import { claudeRuntimeMenu } from "../lifecycle/useClaudeRuntime";
import { downloadSourceLabel } from "../lifecycle/catalogSources";
import { clientInstallView } from "../lifecycle/clientInstallView";
import { useInstallerVersionDialog } from "../lifecycle/InstallerCatalogSection";
import { hasNoClientUpdate, NO_UPDATE_LABEL } from "../lifecycle/clientUpdates";
import type { LifecycleController } from "../lifecycle/useLifecycle";
import { AsarKpiGrid, ClientPathGrid } from "./ClientPathAndAsarView";
import {
  clientLaunchInfo,
  formatClientInstallKind,
  formatClientInstallKindTooltip,
  installedClientVersion,
  isBackupPending,
  localizationAction,
  currentCompatibility,
  type ClientKey,
} from "./clientMetadata";
import type { LocalizationController } from "./useLocalization";

export interface SidebarClientHeroCardProps {
  client: ClientKey;
  scan: AllAppsScanReport | null;
  privacyMode: boolean;
  actions: LocalizationController;
  lifecycle?: LifecycleController;
  handleCodexPortableClone: (sourceRoot: string | null) => Promise<void>;
  handleClaudePortableClone?: (sourceRoot: string | null) => Promise<void>;
  codexHeadingRef?: RefObject<HTMLHeadingElement | null>;
}

export function SidebarClientHeroCard({
  client,
  scan,
  privacyMode,
  actions,
  lifecycle,
  handleCodexPortableClone,
  handleClaudePortableClone,
  codexHeadingRef,
}: SidebarClientHeroCardProps) {
  const { flavor } = useFlavor();
  const portal = clientPortalForBuild(flavor);
  const [pathsOpen, setPathsOpen] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const { openFromMenu, menuTrigger, versionDialog } = useInstallerVersionDialog(lifecycle, privacyMode);
  const { copiedKey: copiedField, copy: copyField, clear: clearCopied } = useCopyFeedback<"root" | "asar">();

  useEffect(() => {
    setPathsOpen(false);
    setMenuOpen(false);
    clearCopied();
  }, [client, clearCopied]);

  const {
    asarPreview,
    handleInspectAsar,
    handleBackup,
    handleRestore,
    handleLaunchCodexPortable,
    handleLaunchApp,
  } = actions;

  const switching = useBusyAction(`${client}:TrackProtocol`).pending;
  const isCodex = client === "codex";
  const isClaude = client === "claude";
  const isAg = client === "antigravity";

  const {
    detected, installRoot, asarPath, hasBackup, isLocalized, autoPortable, switchToPortable,
    canLocalize, canRestore, canBackup, referenceClient, localizationHint, busyKey: localizeBusyKey, runLocalize,
  } = localizationAction(client, scan, actions, currentCompatibility(client, scan, lifecycle?.compatibility?.report));

  const localVersion = installedClientVersion(client, scan);
  const { active, target, targetLabel, updateInfo, cached, canInstall } = clientInstallView(lifecycle, client);

  const title = isCodex
    ? "Codex Desktop / CLI"
    : isClaude
      ? "Claude Desktop / Code"
      : "Antigravity Desktop";

  const previewMatchesClient = Boolean(asarPreview && asarPath && asarPreview.path === asarPath);

  const backupLabel =
    isBackupPending(client, scan)
      ? "校验中"
      : isLocalized
        ? "已汉化 · 备份就绪"
        : hasBackup
          ? "原版 · 备份已就绪"
          : "暂无备份";
  const portableHintText =
    isClaude && portal?.clients?.claude
      ? "微软商店（MSIX）目录受系统只读保护，直接点击「一键汉化」将自动创建便携副本并完成汉化，随后即可安装配置插件。"
      : "MSIX 目录受系统只读保护，点击「一键汉化」将自动创建便携副本并完成汉化，原安装保持不变。";

  const activeSource = lifecycle?.activeDownloadSource;
  const activeSourceLabel = activeSource
    ? downloadSourceLabel(activeSource, privacyMode)
    : null;

  const {
    canLaunchCodexPortable,
    storeOriginalRootForMenu,
    canLaunchClient,
  } = clientLaunchInfo(client, scan, Boolean(handleLaunchApp));
  const clientBusy = switching || (lifecycle?.busyByClient?.[client] ?? lifecycle?.busyAction ?? false);

  const moreItems: StepMoreMenuItem[] = [];
  if (isClaude && lifecycle && scan?.claude.appAsarPath) {
    moreItems.push(...claudeRuntimeMenu(lifecycle.handleClaudeRuntime, lifecycle.openClaudeRuntimeDialog));
  }
  if (isLocalized && canRestore) {
    moreItems.push({
      id: "relocalize",
      label: "重新汉化",
      description: localizationHint,
      disabled: switching || !canLocalize,
      onSelect: runLocalize,
    });
  }
  if (canBackup) {
    moreItems.push({
      id: "backup",
      label: "备份当前版本",
      onSelect: () => handleBackup(client, asarPath, installRoot),
    });
  }
  if (autoPortable && !switchToPortable && isCodex && installRoot) {
    moreItems.push({
      id: "clone-codex",
      label: "仅创建便携副本",
      onSelect: () => handleCodexPortableClone(installRoot),
    });
  }
  if (autoPortable && !switchToPortable && isClaude && installRoot && handleClaudePortableClone) {
    moreItems.push({
      id: "clone-claude",
      label: "仅创建便携副本",
      onSelect: () => handleClaudePortableClone(installRoot),
    });
  }
  if (storeOriginalRootForMenu && handleLaunchApp) {
    moreItems.push({
      id: "open-store-original",
      label: isCodex ? "打开官方 MSIX 版" : "打开商店原版",
      onSelect: () => handleLaunchApp(client, storeOriginalRootForMenu),
    });
  }
  if (lifecycle?.handleOneClickInstallClient && activeSource) {
    moreItems.push({
      id: "reinstall",
      label: detected ? "重新安装" : "一键下载并安装",
      disabled: clientBusy || (!detected && !canInstall),
      description: !detected && targetLabel ? targetLabel : undefined,
      opensDialog: detected,
      onSelect: () => detected ? openFromMenu(client) : lifecycle.handleOneClickInstallClient(client),
    });
    if (!detected) {
      moreItems.push({
        id: "choose-version",
        label: "版本选择",
        disabled: clientBusy,
        opensDialog: true,
        onSelect: () => openFromMenu(client),
      });
    }
  }

  return (
    <section className={`card card-compact ${menuOpen ? "step-card--menu-open" : ""}`}>
      <div className="client-hero-row">
        <div className="client-hero-identity">
          <div className={`sidebar-client-emblem ${detected ? "" : "dimmed"}`} aria-hidden="true">
            <ClientBrandLogo client={client} size={17} />
          </div>
          <div className="flex-1-min">
            <div className="client-hero-title-row">
              <h2
                className="card-title"
                tabIndex={isCodex ? -1 : undefined}
                ref={isCodex ? codexHeadingRef : undefined}
                title={title}
              >
                {title}
              </h2>
              <span
                className={`status-badge ${detected ? "status-ok" : "status-missing"}`}
                title={formatClientInstallKindTooltip(client, scan)}
              >
                {formatClientInstallKind(client, scan)}
              </span>
              {detected && localVersion && (
                <span
                  className="status-badge status-missing mono"
                  title={
                    updateInfo?.inAppVersion && updateInfo.inAppVersion !== localVersion
                      ? `MSIX 包 v${localVersion}（应用内版本 ${updateInfo.inAppVersion}）`
                      : updateInfo?.versionNote ?? `当前已安装版本：v${localVersion}`
                  }
                >
                  v{localVersion}
                </span>
              )}
              {targetLabel && (
                <span className={`status-badge ${canInstall || updateInfo?.status === "up-to-date" ? "status-ok" : "status-warn"}`}>
                  {targetLabel}
                </span>
              )}
              {!targetLabel && updateInfo?.status === "update-available" && (
                <span
                  className="status-badge status-warn"
                  title={updateInfo.latestVersion ? `发现新版本 v${updateInfo.latestVersion}` : "MSIX 版本待校验"}
                >
                  {updateInfo.latestVersion ? `可更新 v${updateInfo.latestVersion}` : "待校验"}
                </span>
              )}
              {!targetLabel && hasNoClientUpdate(updateInfo?.status) && (
                <span className="status-badge status-ok" title={updateInfo?.versionNote ?? undefined}>
                  {NO_UPDATE_LABEL}
                </span>
              )}
            </div>
            <div className="client-hero-sub">
              {!(client === "claude" && active && active.channel !== "system") &&
                <LastChecked at={lifecycle?.lastCheckedAt} />}
              {localizationHint && <span className="text-warn">{localizationHint}</span>}
              {isCodex && (
                <>
                  <span>Codex CLI：{scan?.codex.cliDetected ? "已就绪" : "未检测到"}</span>
                  <span>·</span>
                  <span>{backupLabel}</span>
                </>
              )}
              {isClaude && (
                <>
                  <span>Claude Code CLI：{scan?.claude.cliDetected ? "已就绪" : "未检测到"}</span>
                  <span>·</span>
                  <span>
                    旧配置检查：{scan?.claude.hasStaleApiKeyHelper ? "发现遗留 apiKeyHelper" : "正常"}
                  </span>
                  <span>·</span>
                  <span>{backupLabel}</span>
                </>
              )}
              {isAg && (
                <>
                  <span>发现缓存目录：{scan?.antigravity.cacheDirsFound ?? 0} 处</span>
                  <span>·</span>
                  <span>{backupLabel}</span>
                </>
              )}
            </div>
          </div>
        </div>

        <div className="client-hero-actions">
          {referenceClient ? (
            <ChineseReference key={referenceClient} client={referenceClient} locale={actions.packLocales?.[client]} className="btn btn-primary btn-sm" />
          ) : !isLocalized ? (
            <BusyButton
              busyKey={localizeBusyKey}
              className="btn btn-primary btn-sm"
              disabled={switching || !canLocalize}
              title={localizationHint ?? (autoPortable ? "自动从 MSIX 创建可写便携副本并立即完成汉化" : undefined)}
              onAction={runLocalize}
            >
              {switchToPortable ? "切换到便携版" : "一键汉化"}
            </BusyButton>
          ) : canRestore ? (
            <BusyButton
              busyKey={`${client}:Restore`}
              className="btn btn-sm"
              disabled={switching}
              onAction={() => handleRestore(client, asarPath, installRoot)}
            >
              一键还原
            </BusyButton>
          ) : (
            <BusyButton
              busyKey={localizeBusyKey}
              className="btn btn-sm"
              disabled={switching || !canLocalize}
              title={localizationHint}
              onAction={runLocalize}
            >
              重新汉化
            </BusyButton>
          )}

          {canLaunchClient && (
            <BusyButton
              busyKey={canLaunchCodexPortable ? "codex:LaunchCodexPortable" : `${client}:LaunchApp`}
              className="btn btn-sm"
              disabled={switching}
              onAction={() =>
                canLaunchCodexPortable
                  ? handleLaunchCodexPortable(installRoot)
                  : handleLaunchApp(client, installRoot)
              }
            >
              打开应用
            </BusyButton>
          )}

          {lifecycle && (
            <BusyButton
              busyKey={`client-check-update:${client}`}
              className="btn btn-sm"
              disabled={clientBusy || !activeSource}
              onAction={() => lifecycle.handleCheckClientUpdates(client)}
              title={`通过当前下载源检查 ${title} 更新`}
            >
              检查更新
            </BusyButton>
          )}

          <button
            type="button"
            className="btn btn-sm"
            aria-expanded={pathsOpen}
            onClick={() => setPathsOpen((prev) => !prev)}
          >
            {pathsOpen ? "收起路径" : "路径与 ASAR"}
          </button>

          {moreItems.length > 0 && (
            <StepMoreMenu
              ariaLabel="更多客户端操作"
              triggerRef={menuTrigger}
              disabled={clientBusy}
              onOpenChange={setMenuOpen}
              items={moreItems}
            />
          )}
        </div>
      </div>

      {lifecycle && canInstall && (updateInfo?.status === "update-available" ||
        (target && updateInfo?.status === "not-installed")) && (
        <div className="banner sidebar-update-banner mt-sm" data-level="warning" role="status">
          <div className="row-wrap flex-1-min">
            <span>
              <strong>{updateInfo.displayName}</strong>{" "}
              {target || updateInfo.latestVersion
                ? <span className="mono">v{target?.version ?? updateInfo.latestVersion}</span>
                : "安装包版本待校验"}
              {updateInfo.localVersion ? `（当前 v${updateInfo.localVersion}）` : ""}
              {isClaude && active?.channel === "portable" ? " · 从本机微软商店版同步到当前便携目录。" : <>{cached
                ? " · 本机已缓存安装包"
                : activeSourceLabel
                  ? ` · 将从「${activeSourceLabel}」下载并校验`
                  : ""}
              {active?.channel === "portable" ? "，仅更新当前便携目录。"
                : target?.installMode === "portable"
                ? "，安装到独立便携目录。"
                : isCodex && updateInfo.remoteEntry?.actions?.store
                ? "，通过官方离线包更新当前用户的 MSIX 版，保留便携副本。"
                : "，随后运行官方安装程序。"}</>}
            </span>
          </div>
          <BusyButton
            busyKey={`client-update:${client}`}
            className="btn btn-primary btn-sm"
            title={targetLabel ?? (isClaude && active?.channel === "portable" ? "从本机商店版同步" : "刷新安装包清单并更新")}
            disabled={clientBusy || !activeSource}
            onAction={() => lifecycle.handleUpdateClient(client)}
          >
            {updateInfo.status === "not-installed" ? "一键下载并安装" : "一键更新"}
          </BusyButton>
        </div>
      )}

      {autoPortable && !switchToPortable && (
        <div className="surface-muted sidebar-portable-note mt-sm" role="note">
          <span>{portableHintText}</span>
        </div>
      )}

      {(pathsOpen || previewMatchesClient) && (
        <div className="path-drawer">
          <ClientPathGrid
            client={client}
            installRoot={installRoot}
            asarPath={asarPath}
            privacyMode={privacyMode}
            copiedKey={copiedField}
            onCopy={copyField}
            rootLabel="安装路径"
            asarLabel={isClaude ? "核心前端包" : "ASAR 文件"}
          />

          <div className="row-between">
            <span className="inline-tip">查看应用资源包结构与文件头 SHA-256 校验值（仅读取，不做修改）</span>
            <BusyButton
              busyKey={`${client}:InspectAsar`}
              className="btn btn-sm"
              disabled={!asarPath}
              onAction={() => handleInspectAsar(asarPath)}
            >
              检查 ASAR 信息
            </BusyButton>
          </div>

          {previewMatchesClient && asarPreview && <AsarKpiGrid preview={asarPreview} />}
        </div>
      )}
      {versionDialog}
    </section>
  );
}
