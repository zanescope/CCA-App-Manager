import type { ReactNode, RefObject } from "react";
import { BusyButton } from "../../shared/BusyButton";
import type { listConnectionProfiles, ProviderProfile } from "../../shared/ipc";
import { Select } from "../../ui/Select";
import { StepMoreMenu, type StepMoreMenuItem } from "../../ui/StepMoreMenu";
import type { ConfigPluginOption } from "./configPlugin";
import type { Client } from "./ProviderFields";

type SavedProfile = Awaited<ReturnType<typeof listConnectionProfiles>>[number];

interface ConnectionToolbarProps {
  toolbarRef: RefObject<HTMLDivElement | null>;
  headerPrefix?: ReactNode;
  clientSelector?: ReactNode;
  headerActions?: ReactNode;
  client: Client;
  embedded: boolean;
  privacyMode: boolean;
  pending: boolean;
  pendingImport: boolean;
  statusError: boolean;
  statusPillClass: string;
  statusLabel: string;
  statusTitle?: string;
  showPlugin: boolean;
  plugin: ConfigPluginOption | null;
  pluginProgress: string | null;
  pluginPending: boolean;
  canInstallPlugin: boolean;
  installPlugin: boolean;
  pluginHint: string;
  showModeSelector: boolean;
  candidate: ProviderProfile | null;
  candidates: ProviderProfile[];
  profiles: SavedProfile[];
  selected: SavedProfile | undefined;
  activeProfile: SavedProfile | undefined;
  isPendingProfile: (entry: SavedProfile) => boolean;
  onChooseProfile: (value: string) => void;
  showSwitchToGateway: boolean;
  switchBusyKey: string;
  switchDisabledHint: string | null;
  activeFormMode: string | null;
  unsavedChanges: boolean;
  phase: string | null;
  mutating: boolean;
  switchActionPending: boolean;
  onSwitchProvider: () => Promise<void>;
  onReadStatus: () => Promise<void>;
  moreItems: StepMoreMenuItem[];
  moreTriggerRef: RefObject<HTMLButtonElement | null>;
}

export function ConnectionToolbar({
  toolbarRef,
  headerPrefix,
  clientSelector,
  headerActions,
  client,
  embedded,
  privacyMode,
  pending,
  pendingImport,
  statusError,
  statusPillClass,
  statusLabel,
  statusTitle,
  showPlugin,
  plugin,
  pluginProgress,
  pluginPending,
  canInstallPlugin,
  installPlugin,
  pluginHint,
  showModeSelector,
  candidate,
  candidates,
  profiles,
  selected,
  activeProfile,
  isPendingProfile,
  onChooseProfile,
  showSwitchToGateway,
  switchBusyKey,
  switchDisabledHint,
  activeFormMode,
  unsavedChanges,
  phase,
  mutating,
  switchActionPending,
  onSwitchProvider,
  onReadStatus,
  moreItems,
  moreTriggerRef,
}: ConnectionToolbarProps) {
  const showActions =
    showModeSelector ||
    moreItems.length > 0 ||
    showSwitchToGateway ||
    Boolean(headerActions) ||
    !embedded ||
    pendingImport ||
    statusError ||
    pending;

  return (
    <div className="connection-toolbar" ref={toolbarRef}>
      <div className="connection-toolbar-left">
        {headerPrefix}
        {clientSelector}
        <span role="status" className={`status-badge ${statusPillClass}`} title={statusTitle}>
          {statusLabel}
        </span>
        {showPlugin && plugin && (
          <span
            className="connection-plugin-inline"
            ref={plugin.focusRef}
            tabIndex={-1}
            role="group"
            aria-label="配置插件"
            aria-busy={pluginPending || Boolean(pluginProgress)}
          >
            {pluginProgress ? (
              <span role="status" className="connection-plugin-badge">
                {pluginProgress}
              </span>
            ) : (
              <span
                className="connection-plugin-badge"
                title={
                  canInstallPlugin
                    ? `可在「更多配置操作」中管理插件。自动更新已${installPlugin ? "开启" : "关闭"}，可在「高级工具」中调整。`
                    : pluginHint
                }
              >
                {!plugin.installed
                  ? "配置插件未安装"
                  : plugin.status === "outdated"
                    ? "配置插件可更新"
                    : plugin.status === "damaged"
                      ? "配置插件需修复"
                      : "配置插件已安装"}
              </span>
            )}
            {!canInstallPlugin && <span className="inline-tip">{pluginHint}</span>}
            {pluginPending && (
              <span role="status" className="inline-tip">
                正在处理插件…
              </span>
            )}
          </span>
        )}
      </div>

      {showActions && (
        <div className="connection-status-actions">
          {showModeSelector && (
            <Select
              id="connection-mode"
              ariaLabel="已保存的配置列表"
              size="sm"
              className="connection-mode-select"
              disabled={mutating || phase !== null}
              value={candidate ? `draft:${candidates.indexOf(candidate)}` : selected?.id ?? "provider"}
              options={[
                { value: "provider", label: "新建" },
                ...candidates.map((draft, index) => ({
                  value: `draft:${index}`,
                  label: privacyMode
                    ? `同步配置 ${index + 1}`
                    : `${draft.base_url.replace(/^https:\/\//, "")} · ${draft.model}`,
                  badge: "待补密钥",
                })),
                ...profiles.map((entry, index) => ({
                  value: entry.id,
                  label: privacyMode ? "配置 " + (index + 1) : entry.name,
                  badge: entry === activeProfile ? "生效中" : isPendingProfile(entry) ? "待应用" : undefined,
                })),
              ]}
              onChange={onChooseProfile}
            />
          )}
          {showSwitchToGateway && (
            <BusyButton
              busyKey={switchBusyKey}
              className="btn step-inline-btn connection-switch-btn"
              disabled={mutating || phase !== null || Boolean(switchDisabledHint)}
              title={
                switchDisabledHint ??
                (activeFormMode === "provider" && unsavedChanges
                  ? "验证通过后自动保存并应用配置"
                  : selected
                    ? "验证并应用所选配置"
                    : "应用网关配置")
              }
              onAction={onSwitchProvider}
            >
              {phase === "confirm" ? "正在应用…" : "应用配置"}
            </BusyButton>
          )}
          {headerActions}
          {(!embedded || pendingImport || statusError || pending) && (
            <BusyButton
              busyKey={`ConnectionStatus:${client}`}
              className="btn step-inline-btn"
              disabled={mutating}
              onAction={onReadStatus}
            >
              刷新状态
            </BusyButton>
          )}
          {moreItems.length > 0 && (
            <StepMoreMenu
              ariaLabel="更多配置操作"
              triggerRef={moreTriggerRef}
              disabled={mutating || phase !== null || switchActionPending || moreItems.every((item) => item.disabled)}
              items={moreItems}
            />
          )}
        </div>
      )}
    </div>
  );
}
