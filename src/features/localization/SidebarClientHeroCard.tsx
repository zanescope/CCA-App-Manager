import { useEffect, useState, type RefObject } from "react";
import { useFlavor } from "../../app/FlavorContext";
import { clientPortalForBuild } from "../../shared/buildFlavor";
import { ChineseReference } from "./ChineseReference";
import { BusyButton } from "../../shared/BusyButton";
import type { AllAppsScanReport } from "../../shared/ipc";
import { useCopyFeedback } from "../../shared/useCopyFeedback";
import { ClientBrandLogo } from "../../ui/Icons";
import { StepMoreMenu, type StepMoreMenuItem } from "../../ui/StepMoreMenu";
import { downloadSourceLabel } from "../lifecycle/catalogSources";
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

  const isCodex = client === "codex";
  const isClaude = client === "claude";
  const isAg = client === "antigravity";

  const {
    detected, installRoot, asarPath, hasBackup, isLocalized, autoPortable,
    canLocalize, canRestore, canBackup, referenceClient, localizationHint, busyKey: localizeBusyKey, runLocalize,
  } = localizationAction(client, scan, actions, currentCompatibility(client, scan, lifecycle?.compatibility?.report));

  const localVersion = installedClientVersion(client, scan);
  const updateInfo = lifecycle?.clientUpdates?.byClient?.[client] ?? null;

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
      : "微软商店（MSIX）目录受系统只读保护，直接点击「一键汉化」将自动创建便携副本并完成汉化（原商店版不受影响）。";

  const activeSource = lifecycle?.activeDownloadSource;
  const activeSourceLabel = activeSource
    ? downloadSourceLabel(activeSource, privacyMode)
    : null;

  const {
    canLaunchCodexPortable,
    storeOriginalRootForMenu,
    canLaunchClient,
  } = clientLaunchInfo(client, scan, Boolean(handleLaunchApp));
  const clientBusy = lifecycle?.busyByClient?.[client] ?? lifecycle?.busyAction ?? false;

  const moreItems: StepMoreMenuItem[] = [];
  if (isLocalized && canRestore) {
    moreItems.push({
      id: "relocalize",
      label: "重新汉化",
      description: localizationHint,
      disabled: !canLocalize,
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
  if (autoPortable && isCodex && installRoot) {
    moreItems.push({
      id: "clone-codex",
      label: "仅创建便携副本",
      onSelect: () => handleCodexPortableClone(installRoot),
    });
  }
  if (autoPortable && isClaude && installRoot && handleClaudePortableClone) {
    moreItems.push({
      id: "clone-claude",
      label: "仅创建便携副本",
      onSelect: () => handleClaudePortableClone(installRoot),
    });
  }
  if (storeOriginalRootForMenu && handleLaunchApp) {
    moreItems.push({
      id: "open-store-original",
      label: "打开商店原版",
      onSelect: () => handleLaunchApp(client, storeOriginalRootForMenu),
    });
  }
  if (lifecycle?.handleOneClickInstallClient && activeSource) {
    moreItems.push({
      id: "reinstall",
      label: detected ? "重新安装" : "一键下载并安装",
      disabled: clientBusy,
      onSelect: () => lifecycle.handleOneClickInstallClient(client),
    });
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
                      ? `微软商店原版包 v${localVersion}（应用内版本 ${updateInfo.inAppVersion}）`
                      : updateInfo?.versionNote ?? `当前已安装版本：v${localVersion}`
                  }
                >
                  v{localVersion}
                </span>
              )}
              {updateInfo?.status === "update-available" && (
                <span
                  className="status-badge status-warn"
                  title={updateInfo.latestVersion ? `发现新版本 v${updateInfo.latestVersion}` : "MSIX 版本待校验"}
                >
                  {updateInfo.latestVersion ? `可更新 v${updateInfo.latestVersion}` : "待校验"}
                </span>
              )}
              {hasNoClientUpdate(updateInfo?.status) && (
                <span className="status-badge status-ok" title={updateInfo?.versionNote ?? undefined}>
                  {NO_UPDATE_LABEL}
                </span>
              )}
            </div>
            <div className="client-hero-sub">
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
                  <span>Claude Code：{scan?.claude.cliDetected ? "已就绪" : "未检测到"}</span>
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
              disabled={!canLocalize}
              title={localizationHint ?? (autoPortable ? "自动从微软商店版创建可写便携副本并立即完成汉化" : undefined)}
              onAction={runLocalize}
            >
              一键汉化
            </BusyButton>
          ) : canRestore ? (
            <BusyButton
              busyKey={`${client}:Restore`}
              className="btn btn-sm"
              onAction={() => handleRestore(client, asarPath, installRoot)}
            >
              一键还原
            </BusyButton>
          ) : (
            <BusyButton
              busyKey={localizeBusyKey}
              className="btn btn-sm"
              disabled={!canLocalize}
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
              onAction={() => lifecycle.handleCheckClientUpdates()}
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
              disabled={clientBusy}
              onOpenChange={setMenuOpen}
              items={moreItems}
            />
          )}
        </div>
      </div>

      {lifecycle && updateInfo?.status === "update-available" && (
        <div className="banner sidebar-update-banner mt-sm" data-level="warning" role="status">
          <div className="row-wrap flex-1-min">
            <span>
              <strong>{updateInfo.displayName}</strong>{" "}
              {updateInfo.latestVersion
                ? <span className="mono">v{updateInfo.latestVersion}</span>
                : "安装包版本待校验"}
              {updateInfo.localVersion ? `（当前 v${updateInfo.localVersion}）` : ""}
              {lifecycle.cachedUpdatesByClient?.[client]
                ? " · 本机已缓存安装包"
                : activeSourceLabel
                  ? ` · 将从「${activeSourceLabel}」下载并校验`
                  : ""}
              {isCodex
                ? "，将优先原地升级微软商店原版（如已有便携副本将自动同步）。"
                : "，随后运行官方安装程序。"}
            </span>
          </div>
          <BusyButton
            busyKey={`client-update:${client}`}
            className="btn btn-primary btn-sm"
            title="刷新安装包清单并更新"
            disabled={clientBusy || !activeSource}
            onAction={() => lifecycle.handleUpdateClient(client)}
          >
            一键更新
          </BusyButton>
        </div>
      )}

      {autoPortable && (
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
    </section>
  );
}
