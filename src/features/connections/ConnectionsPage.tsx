import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { ConnectionPreviewBox } from "./ConnectionPreviewBox";
import { ConnectionToolbar } from "./ConnectionToolbar";
import { CcSwitchImportDialog } from "./CcSwitchImportDialog";
import { SyncProfilesDialog } from "./SyncProfilesDialog";
import { ConnectionVerifyDialog } from "./ConnectionVerifyDialog";
import type { ConfigPluginOption } from "./configPlugin";
import { CONNECTION_CLIENT_NAMES } from "./clientIdentity";
import {
  IMPORT_TARGET_LABELS,
  PendingProfileImport,
  type ConnectionNotice,
  type SwitchImport,
} from "./PendingImportBanner";
import { ProfileBalance } from "./ProfileBalance";
import { useConnectionPanel } from "./useConnectionPanel";
import { useClaudeSessionRepair } from "./useClaudeSessionRepair";
import { BusyButton } from "../../shared/BusyButton";
import { isTauriRuntime, type PendingConnectionImport } from "../../shared/ipc";
import {
  ApiKeyField,
  ProviderFields,
  type Client,
  type Flavor,
} from "./ProviderFields";
import { useFlavor } from "../../app/FlavorContext";
import { privacyShortcut } from "../../app/useDesktopShortcuts";
import { EyeIcon, RefreshIcon } from "../../ui/Icons";
import { Select } from "../../ui/Select";
import { handleTabListKeyDown } from "../../ui/tabNavigation";
import { ProcessCloseSource } from "../../app/ProcessCloseController";
import "./connections.css";

function isSwitchImport(request: PageProps["pendingImport"]): request is SwitchImport {
  return !!request && request.kind !== "portalStatus";
}

type PageProps = {
  privacyMode: boolean;
  os?: string;
  onApplied?: () => void;
  /** Optional workbench toast notifier; when provided, verification/save/switch notices route to notifications instead of an inline card banner. */
  onNotify?: (notice: { text: string; error?: boolean; client: Client }) => void;
  pendingImport?: PendingConnectionImport | null;
  onDismissImport?: (id: string) => void;
  onBeginImportConfirm?: (id: string) => void;
  lockedClient?: Client;
  allowedClients?: Client[];
  /** Optional companion client synced alongside the primary provider switch (e.g. Claude Desktop -> Claude Code). */
  syncTarget?: Client;
  /** Optional left-side header content (e.g. Step 3 index + heading) merged into the top toolbar row. */
  installation?: { key: string; label: string; shared: boolean; multiple: boolean };
  switching?: boolean;
  headerPrefix?: ReactNode;
  /** Optional extra right-side header buttons (e.g. 打开应用) merged alongside status actions. */
  headerActions?: ReactNode;
  /** Optional resolver providing the active client's in-app config plugin option. */
  resolvePlugin?: (client: Client) => ConfigPluginOption | null;
  embedded?: boolean;
};

type Notice = ConnectionNotice;
const clientNames = CONNECTION_CLIENT_NAMES;
const importTargets = IMPORT_TARGET_LABELS;

export function ConnectionsPage(props: PageProps) {
  const desktop = isTauriRuntime();
  if (props.embedded) {
    if (!desktop) {
      return (
        <div className="connection-layout connection-layout--embedded">
          {(props.headerPrefix || props.headerActions) && (
            <div className="connection-toolbar">
              <div className="connection-toolbar-left">{props.headerPrefix}</div>
              {props.headerActions && (
                <div className="connection-status-actions">{props.headerActions}</div>
              )}
            </div>
          )}
          <div className={props.headerPrefix ? "connection-embedded-body" : undefined}>
            <p className="inline-tip m-0">请在桌面应用中打开此页配置接口。</p>
          </div>
        </div>
      );
    }
    return (
      <div className="connection-layout connection-layout--embedded">
        <DesktopConnectionsPage {...props} />
      </div>
    );
  }

  const standalonePrefix = <h2 className="card-title">接口配置</h2>;
  if (!desktop) {
    return (
      <section className="card card-compact connection-layout">
        <header className="card-header card-header-tight">{standalonePrefix}</header>
        <p className="inline-tip m-0">请在桌面应用中打开此页配置接口。</p>
      </section>
    );
  }

  return (
    <section className="card card-compact connection-layout">
      <DesktopConnectionsPage {...props} headerPrefix={props.headerPrefix ?? standalonePrefix} />
    </section>
  );
}

function DesktopConnectionsPage({
  privacyMode,
  os,
  onApplied,
  onNotify,
  pendingImport: request,
  onDismissImport,
  onBeginImportConfirm,
  lockedClient,
  allowedClients,
  syncTarget,
  installation,
  switching,
  headerPrefix,
  headerActions,
  resolvePlugin,
  embedded,
}: PageProps) {
  const pendingImport = isSwitchImport(request) ? request : null;
  const selectableClients = allowedClients?.length
    ? allowedClients
    : (Object.keys(clientNames) as Client[]);
  const initialClient = lockedClient ?? selectableClients[0] ?? "codex";
  const [client, setClient] = useState<Client>(initialClient);
  const clientTabs = useRef<HTMLDivElement>(null);
  const restoreTabFocus = useRef(false);
  useLayoutEffect(() => {
    // Switching the client replaces the keyed panel, including the focused tab.
    if (!restoreTabFocus.current) return;
    restoreTabFocus.current = false;
    clientTabs.current?.querySelector<HTMLButtonElement>('[aria-selected="true"]')?.focus();
  }, [client]);
  const [importResult, setImportResult] = useState<Notice | null>(null);
  const [deferredBalanceIds, setDeferredBalanceIds] = useState<ReadonlySet<string>>(
    () => new Set(),
  );
  const { flavor, failed: loadError, retry } = useFlavor();

  useEffect(() => {
    if (lockedClient) {
      setClient(lockedClient);
    } else if (allowedClients?.length && !allowedClients.includes(client)) {
      setClient(allowedClients[0]);
    }
  }, [lockedClient, allowedClients, client]);

  const finishImport = useCallback(
    (result: Notice | null = null) => {
      if (!pendingImport) return;
      if (
        pendingImport.client &&
        (!allowedClients || allowedClients.includes(pendingImport.client))
      ) {
        setClient(pendingImport.client);
      }
      if (result && onNotify) {
        onNotify({ ...result, client: pendingImport.client ?? client });
        setImportResult(null);
      } else {
        setImportResult(result);
      }
      onDismissImport?.(pendingImport.id);
    },
    [pendingImport, onDismissImport, allowedClients, onNotify, client],
  );

  const selectedClient =
    pendingImport?.client ??
    lockedClient ??
    (selectableClients.includes(client) ? client : initialClient);
  const keyedProfile = pendingImport?.kind === "provider" && pendingImport.hasApiKey === true;
  if (
    pendingImport &&
    (pendingImport.kind === "rejected" || !pendingImport.client || keyedProfile)
  ) {
    return (
      <>
        {(headerPrefix || headerActions) && (
          <div className="connection-toolbar">
            <div className="connection-toolbar-left">{headerPrefix}</div>
            {headerActions && <div className="connection-status-actions">{headerActions}</div>}
          </div>
        )}
        <div className={embedded && headerPrefix ? "connection-embedded-body" : undefined}>
          {keyedProfile && pendingImport.client ? (
            <PendingProfileImport
              key={pendingImport.id}
              request={pendingImport}
              privacyMode={privacyMode}
              onBegin={onBeginImportConfirm}
              onSaved={(id) => setDeferredBalanceIds((previous) => new Set(previous).add(id))}
              finish={finishImport}
            />
          ) : (
            <div className="banner" data-level="error" role="alert">
              <p className="mb-xs">外部连接请求无效或未获此发行版授权。</p>
              <button type="button" className="btn btn-sm" onClick={() => finishImport()}>
                关闭导入
              </button>
            </div>
          )}
        </div>
      </>
    );
  }

  const clientSelector =
    !pendingImport && !lockedClient ? (
      allowedClients ? (
        <div
          ref={clientTabs}
          className="segmented-well connection-client-tabs"
          role="tablist"
          aria-label="选择 Claude 客户端"
          onKeyDown={(event) =>
            handleTabListKeyDown(event, selectableClients, selectedClient, (next) => {
              restoreTabFocus.current = next !== selectedClient;
              setImportResult(null);
              setClient(next);
            })
          }
        >
          {selectableClients.map((id) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={selectedClient === id}
              tabIndex={selectedClient === id ? 0 : -1}
              className={`seg-tab ${selectedClient === id ? "active" : ""}`}
              onClick={() => {
                setImportResult(null);
                setClient(id);
              }}
            >
              {clientNames[id]}
            </button>
          ))}
        </div>
      ) : (
        <div className="connection-client-select">
          <label htmlFor="connection-client" className="sr-only">
            客户端
          </label>
          <Select
            id="connection-client"
            ariaLabel="客户端"
            size="sm"
            value={client}
            options={Object.entries(clientNames).map(([id, name]) => ({ value: id, label: name }))}
            onChange={(next) => {
              setImportResult(null);
              setClient(next as Client);
            }}
          />
        </div>
      )
    ) : null;

  return (
    <>
      {!pendingImport && loadError && (
        <div className="banner" data-level="warning" role="status">
          未读取到预置线路。{" "}
          <button type="button" className="btn btn-sm" onClick={retry}>
            重新读取线路
          </button>
        </div>
      )}
      <ConnectionPanel
        key={pendingImport?.id ?? selectedClient}
        deferredBalanceIds={deferredBalanceIds}
        client={selectedClient}
        os={os}
        clientSelector={clientSelector}
        installation={selectedClient === "claude-code" ? undefined : installation}
        switching={switching}
        headerPrefix={headerPrefix}
        headerActions={headerActions}
        embedded={Boolean(embedded)}
        indentBody={Boolean(embedded && headerPrefix)}
        syncTarget={syncTarget && syncTarget !== selectedClient ? syncTarget : undefined}
        plugin={resolvePlugin ? resolvePlugin(selectedClient) : null}
        flavor={flavor}
        privacyMode={privacyMode}
        onApplied={onApplied}
        onNotify={onNotify}
        pendingImport={pendingImport}
        importActive={Boolean(request)}
        finishImport={finishImport}
        onBeginImportConfirm={onBeginImportConfirm}
        initialNotice={pendingImport ? null : importResult}
      />
    </>
  );
}

type PanelProps = Pick<
  PageProps,
  "os" | "privacyMode" | "onApplied" | "onNotify" | "onBeginImportConfirm"
> & {
  pendingImport: SwitchImport | null;
  importActive: boolean;
  deferredBalanceIds: ReadonlySet<string>;
  client: Client;
  clientSelector?: ReactNode;
  installation?: { key: string; label: string; shared: boolean; multiple: boolean };
  switching?: boolean;
  headerPrefix?: ReactNode;
  headerActions?: ReactNode;
  embedded?: boolean;
  indentBody?: boolean;
  syncTarget?: Client;
  plugin?: ConfigPluginOption | null;
  flavor: Flavor | null;
  initialNotice: Notice | null;
  finishImport: (result?: Notice | null) => void;
};

function ConnectionPanel({
  client,
  deferredBalanceIds,
  os,
  clientSelector,
  installation,
  switching,
  headerPrefix,
  headerActions,
  embedded = false,
  indentBody = false,
  syncTarget,
  plugin = null,
  flavor,
  privacyMode,
  onApplied,
  onNotify,
  pendingImport,
  importActive,
  finishImport,
  onBeginImportConfirm,
  initialNotice,
}: PanelProps) {
  const vm = useConnectionPanel({
    installationKey: installation?.key,
    client,
    deferredBalanceIds,
    syncTarget,
    plugin,
    flavor,
    privacyMode,
    onApplied,
    onNotify,
    pendingImport,
    finishImport,
    onBeginImportConfirm,
    initialNotice,
  });

  const repair = useClaudeSessionRepair({
    available: client === "claude-desktop" && os === "windows" && !switching && !importActive &&
      !vm.statusError && !vm.pending && !vm.mutating && !vm.preview && !vm.phase &&
      !vm.verifyWarning && !vm.exitPrompt && !vm.importDialog && !vm.confirmDelete,
    installationKey: installation?.key, status: vm.status, busyKey: vm.busyKey, privacyMode, onApplied,
  });
  const primaryBtnClass = "btn btn-primary step-cta-btn";
  const dismissLabel = pendingImport?.kind === "provider" ? "关闭导入" : "取消请求";

  const balance =
    vm.balanceEnabled &&
    vm.balanceClient &&
    vm.balanceProfile &&
    (vm.concealBalance ? (
      <span className="connection-balance-slot connection-balance-muted">
        <span className="connection-balance-value">余额已隐藏</span>
        <span aria-hidden="true">
          <EyeIcon />
        </span>
        <span aria-hidden="true">
          <RefreshIcon />
        </span>
      </span>
    ) : (
      <>
        {!vm.gatewayActive && vm.showBalanceOwner && (
          <span className="connection-balance-owner" title={vm.balanceProfile.name}>
            {vm.balanceProfile.name}
          </span>
        )}
        <ProfileBalance
          key={JSON.stringify([
            client,
            vm.status?.slot,
            vm.balanceProfile.id,
            vm.balanceProfile.verificationRevision,
            vm.balanceProfile.hasPendingChanges,
            vm.balanceProfile.keyHint,
            vm.balanceProfile.profile.base_url,
          ])}
          client={vm.balanceClient}
          id={vm.balanceProfile.id}
          name={vm.balanceProfile.name}
          masked={vm.balanceMasked}
          onMask={vm.setBalanceMasked}
        />
      </>
    ));

  const profileHeading = (
    <div className="connection-profile-heading">
      {vm.activeFormMode === "provider" && (
        <label htmlFor="connection-profile-name">配置名称（可选）</label>
      )}
      {vm.appliedText && (vm.activeFormMode === "provider" || vm.showBalanceOwner) && (
        <span className="connection-applied" title={vm.appliedText} aria-live="polite">
          {vm.appliedText}
        </span>
      )}
      {balance}
    </div>
  );

  const bodyContent = (
    <>
      {installation?.multiple && (
        <div className="inline-tip" role="status">
          {installation.shared ? (
            <><strong className="text-warn">多版本共享配置</strong> · {client === "claude-desktop"
              ? "官网版和便携版共用，应用后两者都会生效。"
              : "应用后当前用户的所有版本都会生效。"}</>
          ) : <>{installation.label} · {client === "claude-desktop" && installation.label.includes("商店")
            ? "使用商店版独立配置。" : "使用当前版本的配置目录。"}</>}
          {plugin?.available && (plugin.supported ? " 应用内插件仅修改" + installation.label + "。" : " " + vm.pluginHint)}
        </div>
      )}
      {os === "macos" && client === "claude-desktop" && (
        <p className="inline-tip">
          在 Mac 上切换 Claude Desktop 线路时，官方和第三方模式各自保留 Code 会话历史，不会自动同步。请切回原模式查看原有会话。
        </p>
      )}
      {pendingImport && pendingImport.kind !== "rejected" ? (
        <div className="connection-diff banner" data-level="warning" aria-label="外部连接请求">
          <strong>外部连接请求</strong>
          <span>
            {clientNames[client]} · {importTargets[pendingImport.kind]}
          </span>
          {pendingImport.providerHost && !vm.preview && (
            <span>目标主机　{privacyMode ? "已隐藏" : pendingImport.providerHost}</span>
          )}
          {pendingImport.kind === "provider" && !pendingImport.providerHost && !vm.preview && (
            <span>请在变更预览中核对目标主机。</span>
          )}
          {!vm.allowPreview && vm.pending && (
            <p className="m-0">请点击「{dismissLabel}」，先处理上次未完成的切换。</p>
          )}
          {vm.savedPortal && !vm.pending && !vm.statusError && vm.status && !vm.savedPortalReady && (
            <p className="m-0">
              {vm.status.slot === "Provider"
                ? "当前已使用服务商 API 线路。"
                : !vm.status.hasSavedProvider
                  ? "此客户端没有已保存的 API 线路。"
                  : "请先核对当前槽位，再预览已保存的 API 线路。"}
            </p>
          )}
          {vm.allowPreview &&
            pendingImport.kind === "provider" &&
            !vm.preview &&
            !vm.mutating && (
              <ApiKeyField
                password={vm.password}
                hasKey={vm.hasKey}
                onKeyInput={vm.enteredKey}
                privacyMode={privacyMode}
                disabled={vm.phase === "preview"}
              />
            )}
          {!vm.preview && (
            <div className="card-actions">
              <button
                type="button"
                className="btn btn-sm"
                disabled={vm.mutating}
                onClick={() => finishImport()}
              >
                {dismissLabel}
              </button>
            </div>
          )}
        </div>
      ) : vm.pending ? (
        <div className="connection-diff banner" data-level="warning">
          <strong>恢复上次切换</strong>
          <span>请先完全退出 {clientNames[client]}，再恢复配置。</span>
          {!vm.preview && (
            <div className="card-actions">
              <BusyButton
                busyKey={vm.busyKey}
                className={primaryBtnClass}
                disabled={vm.mutating}
                onAction={() => vm.guardSwitch(processReview => vm.apply("recover", { processReview }), "恢复配置")}
              >
                {vm.phase === "recover" ? "正在恢复…" : "恢复未完成的切换"}
              </BusyButton>
              {vm.status?.canReturnOfficial && (
                <BusyButton
                  busyKey={vm.busyKey}
                  className="btn"
                  disabled={vm.mutating}
                  onAction={() =>
                    vm.guardSwitch(processReview => vm.requestPreview("official", processReview), "还原连接配置")
                  }
                >
                  预览还原配置
                </BusyButton>
              )}
            </div>
          )}
        </div>
      ) : (
        <>
          {vm.activeFormMode !== "provider" && balance && profileHeading}
          {vm.activeFormMode === "provider" && flavor && vm.canUseNew && (
            <>
              <div className="field">
                {profileHeading}
                {privacyMode && (
                  <span id="connection-privacy-hint" className="inline-tip">
                    在顶部关闭隐私模式（{privacyShortcut(os)}），即可编辑名称和模型。
                  </span>
                )}
                <input
                  id="connection-profile-name"
                  aria-describedby={privacyMode ? "connection-privacy-hint" : undefined}
                  autoComplete="off"
                  maxLength={120}
                  placeholder={privacyMode ? "名称已隐藏" : "留空时使用接口域名和模型"}
                  disabled={vm.mutating || privacyMode}
                  value={privacyMode ? "" : vm.profileName}
                  onChange={(event) => vm.changeProfileName(event.target.value)}
                />
              </div>
              <ProviderFields
                client={client}
                flavor={flavor}
                presetId={vm.presetId}
                onPreset={vm.changePreset}
                route={vm.activeRoute}
                onField={vm.changeRoute}
                onAddressBlur={vm.finishAddressDraft}
                password={vm.password}
                hasKey={vm.hasKey}
                onKeyInput={vm.enteredKey}
                savedKeyHint={vm.reuseKey ? (vm.selected?.keyHint ?? null) : null}
                privacyMode={privacyMode}
                disabled={vm.mutating}
              />
            </>
          )}
          {!vm.showModeSelector && vm.activeFormMode === "savedProvider" && (
            <div className="inline-tip">
              当前存在已保存的 API 线路，点击「预览变更」即可查看并切回该线路。
            </div>
          )}
          {!vm.canUseNew && flavor && (
            <div className="inline-tip">当前发行版未开放新增服务商线路。</div>
          )}
        </>
      )}

      {vm.preview ? (
        <ConnectionPreviewBox
          client={client}
          syncTarget={syncTarget}
          preview={vm.preview}
          pendingImport={Boolean(pendingImport)}
          privacyMode={privacyMode}
          busyKey={vm.busyKey}
          onConfirm={vm.confirmPreview}
          onCancel={() => (pendingImport ? finishImport() : vm.edit(true))}
        />
      ) : (
        vm.allowPreview && (
          <div className="connection-action-row">
            <BusyButton
              busyKey={vm.busyKey}
              className={primaryBtnClass}
              disabled={vm.mutating || !vm.canPreview || vm.phase !== null}
              title={(!vm.canPreview && vm.phase === null && vm.previewDisabledHint) || undefined}
              onAction={() => vm.handlePrimaryAction()}
            >
              {pendingImport || vm.activeFormMode !== "provider"
                ? vm.phase === "preview"
                  ? "正在预览…"
                  : pendingImport && vm.phase === "confirm"
                    ? "正在切换…"
                    : "预览变更"
                : vm.phase === "preview"
                  ? "准备配置…"
                  : vm.phase === "verify"
                    ? "正在验证密钥…"
                    : vm.phase === "save"
                      ? "正在保存…"
                      : "保存配置"}
            </BusyButton>
            {vm.selected &&
              vm.activeFormMode === "provider" &&
              flavor &&
              vm.canUseNew &&
              !pendingImport &&
              !vm.pending && (
                <>
                  <button
                    type="button"
                    className="btn step-inline-btn"
                    disabled={vm.mutating || vm.phase !== null || privacyMode}
                    onClick={() =>
                      vm.confirmDelete ? void vm.removeProfile() : vm.setConfirmDelete(true)
                    }
                  >
                    {vm.confirmDelete ? "确认从列表删除" : "删除配置"}
                  </button>
                  {vm.confirmDelete && (
                    <button
                      type="button"
                      className="btn step-inline-btn"
                      onClick={() => vm.setConfirmDelete(false)}
                    >
                      取消删除
                    </button>
                  )}
                </>
              )}
            {syncTarget &&
              !pendingImport &&
              !vm.pending &&
              vm.activeFormMode === "provider" &&
              vm.canUseNew && (
                <label className="checkbox-row connection-sync-toggle">
                  <input
                    id="connection-sync-companion"
                    type="checkbox"
                    checked={vm.syncEnabled}
                    disabled={vm.mutating || vm.phase !== null}
                    onChange={(e) => {
                      vm.edit(false);
                      vm.setSyncEnabled(e.target.checked);
                    }}
                  />
                  <span>同时配置到 {clientNames[syncTarget]}</span>
                </label>
              )}
            {(vm.phase === "preview" || vm.phase === "verify") && !pendingImport && (
              <button
                type="button"
                className="btn step-inline-btn"
                onClick={() => vm.edit(true)}
              >
                取消
              </button>
            )}
          </div>
        )
      )}

      {vm.notice && (
        <div
          role={vm.notice.error ? "alert" : "status"}
          className="banner"
          data-level={vm.notice.error ? "error" : "info"}
        >
          {vm.notice.text}
        </div>
      )}
      {repair.notice}
    </>
  );

  return (
    <>
      <div style={{ display: "contents" }} inert={switching || repair.open || undefined}>
      <ConnectionToolbar
        key={installation?.key}
        toolbarRef={vm.toolbarRef}
        headerPrefix={headerPrefix}
        clientSelector={clientSelector}
        headerActions={headerActions}
        client={client}
        embedded={embedded}
        privacyMode={privacyMode}
        pending={vm.pending}
        pendingImport={Boolean(pendingImport)}
        statusError={vm.statusError}
        statusPillClass={vm.statusBadge.pillClass}
        statusLabel={vm.statusBadge.label}
        statusTitle={vm.statusBadge.title}
        showPlugin={vm.showPlugin}
        plugin={plugin}
        pluginProgress={vm.pluginProgress}
        pluginPending={vm.pluginPending}
        canInstallPlugin={vm.canInstallPlugin}
        installPlugin={vm.installPlugin}
        pluginHint={vm.pluginHint}
        showModeSelector={vm.showModeSelector}
        candidate={vm.candidate}
        candidates={vm.candidates}
        profiles={vm.profiles}
        selected={vm.selected}
        activeProfile={vm.activeProfile}
        isPendingProfile={vm.isPendingProfile}
        onChooseProfile={vm.chooseProfile}
        showSwitchToGateway={vm.showSwitchToGateway}
        switchBusyKey={vm.busyKey}
        switchDisabledHint={vm.switchDisabledHint}
        activeFormMode={vm.activeFormMode}
        unsavedChanges={vm.unsavedChanges}
        phase={vm.phase}
        mutating={vm.mutating}
        switchActionPending={vm.switchActionPending}
        onSwitchProvider={vm.switchProvider}
        onReadStatus={vm.readStatus}
        moreItems={repair.item ? [...vm.moreItems, repair.item] : vm.moreItems}
        moreTriggerRef={vm.moreTrigger}
      />
      {indentBody ? <div className="connection-embedded-body">{bodyContent}</div> : bodyContent}
      </div>
      {repair.dialog}
      {vm.canImport && vm.canUseNew && vm.importDialog === "sync" && (
        <SyncProfilesDialog
          trigger={vm.moreTrigger}
          onClose={vm.closeImportDialog}
          client={client}
          clientName={clientNames[client]}
          onSync={vm.syncProfiles}
        />
      )}
      {vm.canImport && vm.importDialog === "ccSwitch" && (
        <CcSwitchImportDialog
          trigger={vm.moreTrigger}
          onClose={vm.closeImportDialog}
          client={client}
          onImported={(ids) => void vm.syncProfiles([], ids, false)}
        />
      )}
      <ProcessCloseSource
        prompt={vm.exitPrompt}
        onCancel={vm.dismissExitPrompt}
        onConfirm={vm.closeAndContinue}
      />
      <ConnectionVerifyDialog
        warning={vm.verifyWarning}
        privacyMode={privacyMode}
        onCancel={vm.invalidate}
        onConfirm={vm.confirmVerifyWarning}
      />
    </>
  );
}
