import { useCallback, useEffect, useId, useRef, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { resolveFailure } from "../../shared/errorCopy";
import type { TargetApp } from "../../shared/ipc";
import { closeConfirmedProcesses } from "../../app/closeConfirmedProcesses";
import { cleanDisplayPath } from "../../shared/format";
import { handleTabListKeyDown } from "../../ui/tabNavigation";
import { CLIENT_DISPLAY_NAMES, CLIENT_ORDER } from "../localization/clientMetadata";
import { ClientBrandLogo } from "../../ui/Icons";
import type { RunningProcessPrompt } from "../localization/RunningProcessDialog";
import { ProcessCloseSource } from "../../app/ProcessCloseController";
import { clientKeyForAppId } from "./clientUpdates";
import { DeepCleanPlanView } from "./DeepCleanPlanView";
import {
  activeDeepCleanPreset,
  selectionForPreset,
  type DeepCleanPreset,
  defaultDeepCleanSelection,
  defaultSelectedL1Targets,
  discoverClientBodies,
  normalizeBodyGroupId,
  normalizeTargetList,
} from "./deepCleanState";
import { ManagedUninstallSection } from "./ManagedUninstallSection";
import type { LifecycleController } from "./useLifecycle";

interface DeepCleanSectionProps {
  privacyMode: boolean;
  lifecycle: LifecycleController;
  lockedApp?: TargetApp;
  embedded?: boolean;
}

export function DeepCleanSection({
  privacyMode,
  lifecycle,
  lockedApp,
  embedded = false,
}: DeepCleanSectionProps) {
  const {
    scan,
    busyAction,
    busyByClient,
    deepCleanApp,
    deepCleanSelection,
    deepCleanPlan,
    deepCleanPreviewError,
    deepCleanPreviewLoading,
    canConfirmDeepClean,
    lastDeepCleanReport,
    handleSelectDeepCleanApp,
    handleUpdateDeepCleanSelection,
    handleCloseDeepCleanPreview,
    handlePreviewDeepClean,
    handleExecuteDeepClean,
  } = lifecycle;

  const uid = useId();
  const [closePrompt, setClosePrompt] = useState<RunningProcessPrompt | null>(null);
  const closePromptRef = useRef<RunningProcessPrompt | null>(null);
  closePromptRef.current = closePrompt;
  const [closingByApp, setClosingByApp] = useState<Partial<Record<TargetApp, boolean>>>({});
  const [closeErrorByApp, setCloseErrorByApp] = useState<Partial<Record<TargetApp, string | null>>>({});

  const activeApp: TargetApp = lockedApp ?? deepCleanApp ?? "claude";
  const mac = scan?.os === "macos" || scan?.os === "darwin" || scan?.[activeApp]?.installKind === "macos-app";
  const previewRef = useRef(deepCleanPlan);
  const activeAppName = CLIENT_DISPLAY_NAMES[activeApp];
  const activeAppBusy = busyByClient?.[activeApp] ?? busyAction;
  const activeAppClosing = Boolean(closingByApp[activeApp]);
  const closeError = closeErrorByApp[activeApp] ?? null;

  useEffect(() => {
    if (lockedApp && deepCleanApp && lockedApp !== deepCleanApp) {
      handleSelectDeepCleanApp?.(lockedApp);
    }
  }, [lockedApp, deepCleanApp, handleSelectDeepCleanApp]);

  useEffect(() => {
    previewRef.current = deepCleanPlan?.app === activeApp ? deepCleanPlan : null;
    setClosePrompt(null);
    setCloseErrorByApp((prev) => (prev[activeApp] ? { ...prev, [activeApp]: null } : prev));
    return () => { previewRef.current = null; };
  }, [activeApp, deepCleanPlan]);

  const handleCancelClose = useCallback(() => {
    if (closePromptRef.current?.closing) return;
    setClosePrompt(null);
  }, []);

  if (!deepCleanSelection || !handlePreviewDeepClean) {
    return null;
  }

  const isLockedMismatch = Boolean(lockedApp && deepCleanApp && lockedApp !== deepCleanApp);
  const effectiveSelection = isLockedMismatch
    ? defaultDeepCleanSelection("clean-traces-only")
    : deepCleanSelection;
  const activePlan =
    deepCleanPlan && deepCleanPlan.app === activeApp && !isLockedMismatch ? deepCleanPlan : null;
  const activeError = isLockedMismatch ? null : deepCleanPreviewError;
  const activeLoading = !isLockedMismatch && Boolean(deepCleanPreviewLoading);
  const activeReport =
    lastDeepCleanReport && lastDeepCleanReport.app === activeApp ? lastDeepCleanReport : null;
  const missingBody = activePlan?.mode === "uninstall-and-clean" &&
    !activePlan.items.some((item) => item.category === "l1-app-body" && item.willRemove);
  const blocked = Boolean(missingBody || activePlan?.blockingReasons?.length);
  const canConfirm = Boolean(activePlan && canConfirmDeepClean && !blocked);
  // The scan's active copy can be unrelated to the preview. A legacy
  // trace-only plan can ask the backend to resolve a single authorized root.
  const closeRoot = activePlan?.runningInstallRoot ?? null;
  const closeUnavailable = activePlan?.mode === "uninstall-and-clean" && !closeRoot;

  async function handleConfirmCloseAndRescan() {
    const current = closePromptRef.current;
    if (!current || current.closing || current.client !== activeApp || !activePlan || blocked ||
        activeLoading || activeAppBusy || closeUnavailable || current.installRoot !== closeRoot ||
        previewRef.current !== activePlan) {
      setClosePrompt(null);
      return;
    }
    const targetApp = current.client;
    const planSnapshot = activePlan;
    // Close the confirmation modal immediately so the user can switch apps/tabs
    // while process termination runs in the background.
    closePromptRef.current = null;
    setClosePrompt(null);
    setCloseErrorByApp((prev) => ({ ...prev, [targetApp]: null }));
    setClosingByApp((prev) => ({ ...prev, [targetApp]: true }));
    try {
      await closeConfirmedProcesses(current);
    } catch (err) {
      if (previewRef.current !== planSnapshot) return;
      const surface = resolveFailure(err, `关闭 ${current.clientName} 失败`);
      const errMsg = surface.detail ? `${surface.message}（${surface.detail}）` : surface.message;
      setCloseErrorByApp((prev) => ({ ...prev, [targetApp]: errMsg }));
      return;
    } finally {
      setClosingByApp((prev) => ({ ...prev, [targetApp]: false }));
    }
    if (previewRef.current === planSnapshot) {
      await handlePreviewDeepClean?.(targetApp, planSnapshot.effectiveSelection);
    }
  }

  const applySelectionPatch = (patch: Partial<typeof effectiveSelection>) => {
    if (isLockedMismatch) {
      const nextSel = { ...effectiveSelection, ...patch };
      void handlePreviewDeepClean(activeApp, nextSel);
      return;
    }
    handleUpdateDeepCleanSelection?.(patch);
  };

  const isUninstallMode = effectiveSelection.mode === "uninstall-and-clean";
  const hasRunningProcesses = Boolean(activePlan && activePlan.runningProcesses.length > 0);
  const willRemoveItems = (activePlan?.items.filter((i) => i.willRemove) ?? []).sort(
    (a, b) => b.bytes - a.bytes,
  );
  const preservedItems = activePlan?.items.filter((i) => !i.willRemove) ?? [];
  const detectedBodies = discoverClientBodies(activeApp, scan, lifecycle.managedInstalls, privacyMode, activePlan);
  const isBodyGroupSelected = (groupId: string): boolean => {
    return effectiveSelection.selectedL1Targets?.includes(normalizeBodyGroupId(groupId)) ?? false;
  };
  const selectedBodyCount = detectedBodies.filter((b) => isBodyGroupSelected(b.groupId)).length;
  const recoveryId = activePlan?.interruptedInstallId;
  const recoveryPlan = lifecycle.uninstallPlan;
  const recoveryRecord = lifecycle.managedInstalls?.find((rec) => rec.installId === recoveryPlan?.installId);
  const nativeRecovery = recoveryPlan?.installMethod === "native-installer";
  const hasInterruptedManagedUninstall = Boolean(
    recoveryPlan?.resumingInterruptedTx && lifecycle.selectedUninstallId === recoveryPlan.installId &&
      clientKeyForAppId(recoveryPlan.appId) === activeApp &&
      (nativeRecovery
        ? recoveryPlan.appId === activeApp && recoveryId === `${activeApp}-native` &&
          recoveryId === recoveryPlan.installId &&
          (!recoveryRecord || (recoveryRecord.installMethod === "native-installer" && recoveryRecord.appId === activeApp))
        : recoveryRecord?.installMethod !== "native-installer"),
  );

  const toggleBody = (groupId: string, checked: boolean, preview: boolean) => {
    const key = normalizeBodyGroupId(groupId);
    const base = effectiveSelection.selectedL1Targets ?? [];
    const selected = checked ? [...base, key] : base.filter((id) => id !== key);
    const patch = {
      mode: "uninstall-and-clean" as const,
      includeL1AppBody: true,
      selectedL1Targets: normalizeTargetList(selected) ?? [],
    };
    if (preview) void handlePreviewDeepClean(activeApp, { ...effectiveSelection, ...patch });
    else applySelectionPatch(patch);
  };

  const activePreset = activeDeepCleanPreset(effectiveSelection, mac);
  const l1EffectivelySelected =
    isUninstallMode &&
    effectiveSelection.includeL1AppBody &&
    (mac || detectedBodies.length === 0 || selectedBodyCount > 0);

  const selectedScopeCount = [
    l1EffectivelySelected,
    effectiveSelection.includeL2ToolState,
    effectiveSelection.includeL3CachesAndVm,
    effectiveSelection.includeL3SessionAndTraces,
    effectiveSelection.includeL3RegistryAndShortcuts,
    effectiveSelection.includeL3Credentials,
    effectiveSelection.includeL4UserData,
  ].filter(Boolean).length;

  function applyPreset(preset: DeepCleanPreset) {
    applySelectionPatch(selectionForPreset(preset, detectedBodies, mac));
  }

  const inner = (
    <div className="stack-md">
      {!lockedApp && (
        <div
          className="segmented-well client-well"
          role="tablist"
          aria-label="选择要清理的客户端"
          onKeyDown={(event) => handleTabListKeyDown(event, CLIENT_ORDER, activeApp, handleSelectDeepCleanApp)}
        >
          {CLIENT_ORDER.map((client) => {
            const selected = activeApp === client;
            const detected = scan?.[client]?.detected;
            return (
              <button
                key={client}
                id={`${uid}-dc-tab-${client}`}
                type="button"
                role="tab"
                aria-selected={selected}
                aria-controls={`${uid}-dc-panel`}
                tabIndex={selected ? 0 : -1}
                className={`seg-tab ${selected ? "active" : ""}`}
                onClick={() => handleSelectDeepCleanApp?.(client)}
              >
                <span className="client-logo-glyph" aria-hidden="true">
                  <ClientBrandLogo client={client} size={15} />
                </span>
                <span>{CLIENT_DISPLAY_NAMES[client]}</span>
                <span className={`status-dot ${detected ? "detected" : "missing"}`} aria-hidden="true" />
              </button>
            );
          })}
        </div>
      )}

      <div
        id={!lockedApp ? `${uid}-dc-panel` : undefined}
        role={!lockedApp ? "tabpanel" : undefined}
        aria-labelledby={!lockedApp ? `${uid}-dc-tab-${activeApp}` : undefined}
        className="stack-sm"
      >
        <div className="clean-preset-grid" role="radiogroup" aria-label="快捷清理方案">
          <button
            type="button"
            role="radio"
            aria-checked={activePreset === "slim"}
            className={`clean-preset-card ${activePreset === "slim" ? "active" : ""}`}
            disabled={activeAppBusy || activeLoading}
            onClick={() => applyPreset("slim")}
          >
            <strong>仅清缓存</strong>
            <span>释放缓存与大文件</span>
          </button>
          <button
            type="button"
            role="radio"
            aria-checked={activePreset === "relogin"}
            className={`clean-preset-card ${activePreset === "relogin" ? "active" : ""}`}
            disabled={activeAppBusy || activeLoading}
            onClick={() => applyPreset("relogin")}
          >
            <strong>{mac ? "清理登录痕迹" : "重置登录"}</strong>
            <span>{mac ? "保留系统钥匙串" : "清除登录态与凭据"}</span>
          </button>
          <button
            type="button"
            role="radio"
            aria-checked={activePreset === "full-traces"}
            className={`clean-preset-card ${activePreset === "full-traces" ? "active" : ""}`}
            disabled={activeAppBusy || activeLoading}
            onClick={() => applyPreset("full-traces")}
          >
            <strong>清理残留</strong>
            <span>{mac ? "清理缓存与登录痕迹" : "清理缓存、登录态与凭据"}</span>
          </button>
          <button
            type="button"
            role="radio"
            aria-checked={activePreset === "uninstall"}
            className={`clean-preset-card ${activePreset === "uninstall" ? "active danger" : ""}`}
            disabled={activeAppBusy || activeLoading}
            onClick={() => applyPreset("uninstall")}
          >
            <strong>{mac ? "移到废纸篓" : "彻底卸载"}</strong>
            <span>{mac ? "扫描后逐项选择应用" : "卸载应用并清痕"}</span>
          </button>
        </div>

        {mac && (
          <div className="banner">
            <strong>{activeAppName} · macOS</strong>
            <div>仅处理已核实的桌面应用和清单内的 Library 项目。保留独立 CLI、IDE 及主目录中的项目和历史。</div>
            <div>不读取或删除钥匙串。请在“钥匙串访问”中单独核对账号。</div>
            {isUninstallMode && <div>请在扫描清单中勾选应用副本。未能核实的应用可在 Finder 中核对后手动移到废纸篓。</div>}
          </div>
        )}
        <div className="clean-scope-panel" role="group" aria-label="清理范围">
          <div className="clean-scope-head">
            <span className="clean-section-label">清理范围</span>
            <span className="clean-section-hint">
              {selectedScopeCount > 0
                ? `已选 ${selectedScopeCount} 项 · ${effectiveSelection.includeL4UserData ? "包含个人数据（不可恢复）" : "默认保留个人配置与聊天记录"}`
                : "请至少勾选一项清理内容"}
            </span>
          </div>

          <div className="clean-scope-grid">
            <label className="tier-card clean-tier-card">
              <input
                type="checkbox"
                checked={effectiveSelection.includeL3CachesAndVm}
                disabled={activeAppBusy || activeLoading}
                onChange={(e) => applySelectionPatch({ includeL3CachesAndVm: e.target.checked })}
              />
              <span>
                <strong>缓存、日志与更新包</strong>
                <small className="tier-desc">
                  {mac ? "仅清理列表中的桌面缓存和日志，保留虚拟机镜像" : activeApp === "claude"
                    ? "虚拟机镜像、应用缓存与日志"
                    : activeApp === "codex"
                      ? "应用缓存与临时文件"
                      : "历史更新包与浏览器缓存"}
                </small>
              </span>
            </label>

            <label className="tier-card clean-tier-card">
              <input
                type="checkbox"
                checked={effectiveSelection.includeL3SessionAndTraces}
                disabled={activeAppBusy || activeLoading}
                onChange={(e) => applySelectionPatch({ includeL3SessionAndTraces: e.target.checked })}
              />
              <span>
                <strong>登录态与会话痕迹</strong>
                <small className="tier-desc">清理登录信息与 Cookies，可能需要重新登录</small>
              </span>
            </label>

            {!mac && <label className="tier-card clean-tier-card">
              <input
                type="checkbox"
                checked={effectiveSelection.includeL3Credentials}
                disabled={activeAppBusy || activeLoading}
                onChange={(e) => applySelectionPatch({ includeL3Credentials: e.target.checked })}
              />
              <span>
                <strong>系统凭据 / 钥匙串</strong>
                <small className="tier-desc">删除该客户端的登录凭据</small>
              </span>
            </label>}

            <label className="tier-card clean-tier-card">
              <input
                type="checkbox"
                checked={effectiveSelection.includeL2ToolState}
                disabled={activeAppBusy || activeLoading}
                onChange={(e) => applySelectionPatch({ includeL2ToolState: e.target.checked })}
              />
              <span>
                <strong>汉化备份记录</strong>
                <small className="tier-desc">删除本工具保存的备份与记录</small>
              </span>
            </label>

            {!mac && <label className="tier-card clean-tier-card">
              <input
                type="checkbox"
                checked={effectiveSelection.includeL3RegistryAndShortcuts}
                disabled={activeAppBusy || activeLoading}
                onChange={(e) =>
                  applySelectionPatch({ includeL3RegistryAndShortcuts: e.target.checked })
                }
              />
              <span>
                <strong>注册表与快捷方式</strong>
                <small className="tier-desc">清理相关协议注册表与快捷方式</small>
              </span>
            </label>}

            <label
              className={`tier-card clean-tier-card ${isUninstallMode && effectiveSelection.includeL1AppBody ? "danger-active" : ""}`}
            >
              <input
                type="checkbox"
                checked={isUninstallMode && effectiveSelection.includeL1AppBody}
                disabled={activeAppBusy || activeLoading}
                onChange={(e) =>
                  applySelectionPatch(mac && e.target.checked ? selectionForPreset("uninstall", [], true) : {
                    mode: e.target.checked ? "uninstall-and-clean" : "clean-traces-only",
                    includeL1AppBody: e.target.checked,
                    selectedL1Targets: e.target.checked
                      ? defaultSelectedL1Targets(detectedBodies, "active-only")
                      : undefined,
                  })
                }
              />
              <span>
                <strong>{mac ? "将应用移到废纸篓" : "卸载应用本体"}</strong>
                <small className="tier-desc">{mac ? "只移动已选择的副本，可从废纸篓放回" : "按已检测版本逐项勾选卸载（支持官网版、商店版与便携副本）"}</small>
              </span>
            </label>
          </div>

          {!mac && isUninstallMode && effectiveSelection.includeL1AppBody && detectedBodies.length > 0 && (
            <div className="clean-body-picker" role="group" aria-label="选择要卸载的应用本体">
              <div className="clean-scope-head">
                <span className="clean-section-label">选择要卸载的本体</span>
                <span className="clean-section-hint">
                  {selectedBodyCount > 0
                    ? `已选 ${selectedBodyCount} / ${detectedBodies.length} 项 · 保留其他桌面副本时，共享数据将一并保留`
                    : "请至少勾选一个要卸载的应用本体"}
                </span>
              </div>
              <div className="clean-body-chip-grid">
                {detectedBodies.map((body) => {
                  const checked = isBodyGroupSelected(body.groupId);
                  const displayPath = !privacyMode && body.path ? cleanDisplayPath(body.path) : undefined;
                  return (
                    <label
                      key={body.groupId}
                      className={`clean-body-chip${checked ? " is-selected" : ""}`}
                      title={displayPath}
                    >
                      <input
                        type="checkbox"
                        checked={checked}
                        disabled={activeAppBusy || activeLoading}
                        onChange={(e) => toggleBody(body.groupId, e.target.checked, false)}
                      />
                      <span className="clean-body-chip-label">{body.label}</span>
                      {body.version && <span className="clean-body-tag">v{body.version}</span>}
                      {body.isActive && <span className="clean-body-tag clean-body-tag--active">当前</span>}
                    </label>
                  );
                })}
              </div>
            </div>
          )}

          <label
            className={`clean-danger-row ${effectiveSelection.includeL4UserData ? "danger-active" : ""}`}
          >
            <span className="clean-danger-main">
              <input
                type="checkbox"
                checked={effectiveSelection.includeL4UserData}
                disabled={activeAppBusy || activeLoading}
                onChange={(e) =>
                  applySelectionPatch({
                    includeL4UserData: e.target.checked,
                    confirmL4DataLoss: false,
                  })
                }
              />
              <strong>{mac ? "同时删除桌面应用的个人配置、对话与本地数据" : "同时删除个人配置、MCP 与聊天记录"}</strong>
            </span>
            <span className="clean-danger-tag">无法恢复，执行前需二次确认</span>
          </label>
        </div>

        <div className="card-actions mt-0">
          <BusyButton
            busyKey={`PreviewDeepClean:${activeApp}`}
            className={isUninstallMode ? "btn btn-danger btn-danger-lg" : "btn btn-primary"}
            disabled={activeAppBusy || activeLoading || selectedScopeCount === 0}
            onAction={() => handlePreviewDeepClean(activeApp, effectiveSelection)}
          >
            {activeLoading ? "正在扫描…" : isUninstallMode ? "扫描待卸载与清理项" : "扫描可清理项"}
          </BusyButton>
          {activePlan && handleCloseDeepCleanPreview && (
            <button
              type="button"
              className="btn btn-text"
              disabled={activeAppBusy || activeLoading}
              onClick={() => handleCloseDeepCleanPreview()}
            >
              收起清单
            </button>
          )}
        </div>

        <DeepCleanPlanView
          activeApp={activeApp}
          activeAppName={activeAppName}
          activeAppBusy={activeAppBusy}
          activeAppClosing={activeAppClosing}
          activeLoading={activeLoading}
          activeError={activeError}
          activePlan={activePlan}
          activeReport={activeReport}
          willRemoveItems={willRemoveItems}
          preservedItems={preservedItems}
          effectiveSelection={effectiveSelection}
          isUninstallMode={isUninstallMode}
          mac={mac}
          blocked={blocked}
          missingBody={missingBody}
          hasRunningProcesses={hasRunningProcesses}
          manualReview={scan?.os === "linux" && hasRunningProcesses && !closeRoot}
          closeUnavailable={closeUnavailable}
          hasInterruptedManagedUninstall={hasInterruptedManagedUninstall && recoveryId === recoveryPlan?.installId}
          uninstallPreviewLoading={lifecycle.uninstallPreviewLoading}
          closeError={closeError}
          canConfirm={canConfirm}
          privacyMode={privacyMode}
          onPreviewInterruptedUninstall={(id) => void lifecycle.handlePreviewUninstall(id)}
          onRequestCloseRunning={() => {
            if (!activePlan || closeUnavailable || activeLoading || activeAppBusy || blocked) return;
            setCloseErrorByApp((prev) => ({ ...prev, [activeApp]: null }));
            setClosePrompt({
              client: activeApp,
              clientName: activeAppName,
              installRoot: closeRoot,
              processes: activePlan.runningProcesses,
              mode: "rescan",
              closing: false,
            });
          }}
          onToggleBody={(groupId, checked) => toggleBody(groupId, checked, true)}
          onConfirmL4Change={(confirmed) => applySelectionPatch({ confirmL4DataLoss: confirmed })}
          onExecuteDeepClean={async () => {
            await handleExecuteDeepClean?.();
          }}
        />
        {recoveryId && lifecycle.selectedUninstallId === recoveryId && lifecycle.uninstallPreviewError && (
          <div className="banner mt-sm" data-level="error" role="alert">
            未能载入原卸载计划。请核对提示后再次查看，或重新扫描。
          </div>
        )}
        {hasInterruptedManagedUninstall && (
          <div className="clean-portable-section" aria-label={`${activeAppName} 中断卸载恢复`}>
            <ManagedUninstallSection
              privacyMode={privacyMode}
              lifecycle={lifecycle}
              filterAppId={activeApp}
              embedded
              hideWhenEmpty
              nativeRecoveryId={nativeRecovery ? recoveryId : undefined}
              sectionTitle={`${activeAppName} ${nativeRecovery ? "系统安装版" : "便携副本"}卸载恢复`}
              sectionHint={nativeRecovery
                ? "仅核对系统卸载结果并完成原计划，不会再次启动卸载程序。"
                : "检测到上次便携副本卸载未完成，可在此继续恢复"}
            />
          </div>
        )}
      </div>

      <ProcessCloseSource
        prompt={closePrompt}
        onConfirm={handleConfirmCloseAndRescan}
        onCancel={handleCancelClose}
      />
    </div>
  );

  if (embedded) return inner;
  return <section className="card">{inner}</section>;
}
