import { useCallback, useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { resolveFailure } from "../../shared/errorCopy";
import {
  closeAppProcesses,
  type DeepCleanCategory,
  type DeepCleanItemKind,
  type DeepCleanMode,
  type TargetApp,
} from "../../shared/ipc";
import { maskSensitive, maskUrlOrPathField } from "../../shared/privacy";
import { ClientBrandLogo } from "../../ui/Icons";
import {
  RunningProcessDialog,
  type RunningProcessPrompt,
} from "../localization/RunningProcessDialog";
import { defaultDeepCleanSelection } from "./deepCleanState";
import type { LifecycleController } from "./useLifecycle";

interface DeepCleanSectionProps {
  privacyMode: boolean;
  lifecycle: LifecycleController;
  lockedApp?: TargetApp;
  embedded?: boolean;
}

const APP_META: Array<{ id: TargetApp; name: string }> = [
  { id: "claude", name: "Claude" },
  { id: "codex", name: "Codex" },
  { id: "antigravity", name: "Antigravity" },
];

const CATEGORY_LABELS: Record<DeepCleanCategory, string> = {
  "l1-app-body": "应用本体",
  "l2-tool-state": "工具备份",
  "l3-caches-and-vm": "缓存与临时文件",
  "l3-session-and-traces": "登录状态与痕迹",
  "l4-user-data": "个人数据",
};

const KIND_LABELS: Record<DeepCleanItemKind, string> = {
  "native-uninstaller": "官方卸载器",
  "msix-package": "商店应用包",
  directory: "目录",
  file: "文件",
  "json-account-scrub": "登录字段清理",
  shortcut: "快捷方式",
  "registry-hkcu": "用户注册表",
  credential: "系统凭据",
};

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function actionBadge(kind: DeepCleanItemKind, willRemove: boolean): { text: string; cls: string } {
  if (!willRemove) {
    return { text: "保留", cls: "status-ok" };
  }
  if (kind === "native-uninstaller" || kind === "msix-package") {
    return { text: "唤起卸载", cls: "status-warn" };
  }
  if (kind === "json-account-scrub") {
    return { text: "清理登录态", cls: "status-warn" };
  }
  return { text: "清理", cls: "status-danger" };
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
    deepCleanApp,
    deepCleanSelection,
    deepCleanPlan,
    deepCleanPreviewError,
    deepCleanPreviewLoading,
    canConfirmDeepClean,
    lastDeepCleanReport,
    handleSelectDeepCleanApp,
    handleSelectDeepCleanMode,
    handleUpdateDeepCleanSelection,
    handleCloseDeepCleanPreview,
    handlePreviewDeepClean,
    handleExecuteDeepClean,
  } = lifecycle;

  const uid = useId();
  const [closePrompt, setClosePrompt] = useState<RunningProcessPrompt | null>(null);
  const closePromptRef = useRef<RunningProcessPrompt | null>(null);
  closePromptRef.current = closePrompt;
  const [closeError, setCloseError] = useState<string | null>(null);

  const activeApp: TargetApp = lockedApp ?? deepCleanApp ?? "claude";
  const activeAppName = APP_META.find((item) => item.id === activeApp)?.name ?? activeApp;

  useEffect(() => {
    setCloseError(null);
  }, [activeApp, deepCleanPlan?.planDigest]);

  const handleCancelClose = useCallback(() => {
    if (closePromptRef.current?.closing) return;
    setClosePrompt(null);
  }, []);

  if (!deepCleanSelection || !handlePreviewDeepClean) {
    return null;
  }

  const isLockedMismatch = Boolean(lockedApp && deepCleanApp && lockedApp !== deepCleanApp);
  const effectiveSelection = isLockedMismatch
    ? defaultDeepCleanSelection(deepCleanSelection.mode)
    : deepCleanSelection;
  const activePlan =
    deepCleanPlan && deepCleanPlan.app === activeApp && !isLockedMismatch ? deepCleanPlan : null;
  const activeError = isLockedMismatch ? null : deepCleanPreviewError;
  const activeLoading = !isLockedMismatch && Boolean(deepCleanPreviewLoading);
  const activeReport =
    lastDeepCleanReport && lastDeepCleanReport.app === activeApp ? lastDeepCleanReport : null;
  const canConfirm = !isLockedMismatch && Boolean(canConfirmDeepClean);

  const installRootFor = (app: TargetApp): string | null => {
    if (app === "claude") return scan?.claude?.installRoot ?? null;
    if (app === "codex") return scan?.codex?.installRoot ?? null;
    return scan?.antigravity?.installRoot ?? null;
  };

  async function handleConfirmCloseAndRescan() {
    const current = closePromptRef.current;
    if (!current || current.closing) return;
    const closingState = { ...current, closing: true };
    closePromptRef.current = closingState;
    setClosePrompt(closingState);
    setCloseError(null);
    try {
      await closeAppProcesses(current.client, current.installRoot);
    } catch (err) {
      closePromptRef.current = null;
      setClosePrompt(null);
      const surface = resolveFailure(err, `关闭 ${current.clientName} 失败`);
      setCloseError(surface.detail ? `${surface.message}（${surface.detail}）` : surface.message);
      return;
    }
    closePromptRef.current = null;
    setClosePrompt(null);
    await handlePreviewDeepClean?.(current.client, effectiveSelection);
  }

  const isDetected = (app: TargetApp): boolean => {
    if (app === "claude") return Boolean(scan?.claude?.detected);
    if (app === "codex") return Boolean(scan?.codex?.detected);
    return Boolean(scan?.antigravity?.detected);
  };

  const applySelectionPatch = (patch: Partial<typeof effectiveSelection>) => {
    if (isLockedMismatch) {
      const nextSel = { ...effectiveSelection, ...patch };
      void handlePreviewDeepClean(activeApp, nextSel);
      return;
    }
    handleUpdateDeepCleanSelection?.(patch);
  };

  const applyModeSwitch = (mode: DeepCleanMode) => {
    if (isLockedMismatch) {
      void handlePreviewDeepClean(activeApp, defaultDeepCleanSelection(mode));
      return;
    }
    handleSelectDeepCleanMode?.(mode);
  };

  const isUninstallMode = effectiveSelection.mode === "uninstall-and-clean";
  const hasRunningProcesses = Boolean(activePlan && activePlan.runningProcesses.length > 0);
  const willRemoveItems = [...(activePlan?.items.filter((i) => i.willRemove) ?? [])].sort(
    (a, b) => b.bytes - a.bytes,
  );
  const preservedItems = activePlan?.items.filter((i) => !i.willRemove) ?? [];

  const activePreset =
    !isUninstallMode && !effectiveSelection.includeL4UserData
      ? !effectiveSelection.includeL2ToolState &&
        effectiveSelection.includeL3CachesAndVm &&
        !effectiveSelection.includeL3SessionAndTraces &&
        !effectiveSelection.includeL3RegistryAndShortcuts &&
        !effectiveSelection.includeL3Credentials
        ? "slim"
        : !effectiveSelection.includeL2ToolState &&
            effectiveSelection.includeL3CachesAndVm &&
            effectiveSelection.includeL3SessionAndTraces &&
            !effectiveSelection.includeL3RegistryAndShortcuts &&
            effectiveSelection.includeL3Credentials
          ? "relogin"
          : effectiveSelection.includeL2ToolState &&
              effectiveSelection.includeL3CachesAndVm &&
              effectiveSelection.includeL3SessionAndTraces &&
              effectiveSelection.includeL3RegistryAndShortcuts &&
              effectiveSelection.includeL3Credentials
            ? "full-traces"
            : null
      : null;

  function applyPreset(preset: "slim" | "relogin" | "full-traces") {
    if (preset === "slim") {
      applySelectionPatch({
        includeL2ToolState: false,
        includeL3CachesAndVm: true,
        includeL3SessionAndTraces: false,
        includeL3RegistryAndShortcuts: false,
        includeL3Credentials: false,
        includeL4UserData: false,
        confirmL4DataLoss: false,
      });
    } else if (preset === "relogin") {
      applySelectionPatch({
        includeL2ToolState: false,
        includeL3CachesAndVm: true,
        includeL3SessionAndTraces: true,
        includeL3RegistryAndShortcuts: false,
        includeL3Credentials: true,
        includeL4UserData: false,
        confirmL4DataLoss: false,
      });
    } else {
      applySelectionPatch({
        includeL2ToolState: true,
        includeL3CachesAndVm: true,
        includeL3SessionAndTraces: true,
        includeL3RegistryAndShortcuts: true,
        includeL3Credentials: true,
        includeL4UserData: false,
        confirmL4DataLoss: false,
      });
    }
  }

  function handleClientTabKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const ids = APP_META.map((m) => m.id);
    const idx = ids.indexOf(activeApp);
    if (idx < 0) return;
    let nextIdx: number | null = null;
    if (event.key === "ArrowRight") nextIdx = (idx + 1) % ids.length;
    else if (event.key === "ArrowLeft") nextIdx = (idx - 1 + ids.length) % ids.length;
    else if (event.key === "Home") nextIdx = 0;
    else if (event.key === "End") nextIdx = ids.length - 1;
    if (nextIdx === null) return;
    event.preventDefault();
    handleSelectDeepCleanApp?.(ids[nextIdx]);
  }

  const inner = (
    <div className="stack-md">
      {!lockedApp && (
        <div
          className="segmented-well client-well"
          role="tablist"
          aria-label="选择要清理的客户端"
          onKeyDown={handleClientTabKeyDown}
        >
          {APP_META.map((meta) => {
            const selected = activeApp === meta.id;
            const detected = isDetected(meta.id);
            return (
              <button
                key={meta.id}
                id={`${uid}-dc-tab-${meta.id}`}
                type="button"
                role="tab"
                aria-selected={selected}
                aria-controls={`${uid}-dc-panel`}
                tabIndex={selected ? 0 : -1}
                className={`seg-tab ${selected ? "active" : ""}`}
                disabled={busyAction || activeLoading}
                onClick={() => handleSelectDeepCleanApp?.(meta.id)}
              >
                <span className="client-logo-glyph" aria-hidden="true">
                  <ClientBrandLogo client={meta.id} size={15} />
                </span>
                <span>{meta.name}</span>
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
        className="stack-md"
      >
        <div className="clean-mode-grid" role="radiogroup" aria-label="选择清理方式">
          <button
            type="button"
            role="radio"
            aria-checked={!isUninstallMode}
            className={`mode-option ${!isUninstallMode ? "active" : ""}`}
            disabled={busyAction || activeLoading}
            onClick={() => applyModeSwitch("clean-traces-only")}
          >
            <strong>只清缓存，保留聊天记录</strong>
            <span>释放缓存与临时文件，或重置登录状态，不删软件本体</span>
          </button>
          <button
            type="button"
            role="radio"
            aria-checked={isUninstallMode}
            className={`mode-option ${isUninstallMode ? "active danger" : ""}`}
            disabled={busyAction || activeLoading}
            onClick={() => applyModeSwitch("uninstall-and-clean")}
          >
            <strong>彻底卸载</strong>
            <span>卸载客户端并清理本地残留，默认保留聊天记录与配置</span>
          </button>
        </div>

        {!isUninstallMode && (
          <div className="preset-bar mt-0" role="group" aria-label="快捷方案">
            <span className="preset-label">常用：</span>
            <button
              type="button"
              className={`preset-chip ${activePreset === "slim" ? "active" : ""}`}
              disabled={busyAction || activeLoading}
              onClick={() => applyPreset("slim")}
            >
              仅清缓存与大文件
            </button>
            <button
              type="button"
              className={`preset-chip ${activePreset === "relogin" ? "active" : ""}`}
              disabled={busyAction || activeLoading}
              onClick={() => applyPreset("relogin")}
            >
              重置登录状态
            </button>
            <button
              type="button"
              className={`preset-chip ${activePreset === "full-traces" ? "active" : ""}`}
              disabled={busyAction || activeLoading}
              onClick={() => applyPreset("full-traces")}
            >
              清理全部残留
            </button>
          </div>
        )}

        <details className="details-box">
          <summary>自定义清理范围（默认保留个人配置与聊天记录）</summary>
          <div className="tier-grid">
            <label className={`tier-card ${!isUninstallMode ? "disabled-card" : ""}`}>
              <input
                type="checkbox"
                checked={isUninstallMode && effectiveSelection.includeL1AppBody}
                disabled={!isUninstallMode || busyAction || activeLoading}
                onChange={(e) => applySelectionPatch({ includeL1AppBody: e.target.checked })}
              />
              <span>
                <strong>卸载应用本体</strong>
                <small className="tier-desc">
                  {isUninstallMode ? "调用系统卸载程序或移除便携目录" : "只清缓存模式下保留软件本体"}
                </small>
              </span>
            </label>

            <label className="tier-card">
              <input
                type="checkbox"
                checked={effectiveSelection.includeL2ToolState}
                disabled={busyAction || activeLoading}
                onChange={(e) => applySelectionPatch({ includeL2ToolState: e.target.checked })}
              />
              <span>
                <strong>清理汉化备份记录</strong>
                <small className="tier-desc">删除本工具保存的该客户端备份与记录</small>
              </span>
            </label>

            <label className="tier-card">
              <input
                type="checkbox"
                checked={effectiveSelection.includeL3CachesAndVm}
                disabled={busyAction || activeLoading}
                onChange={(e) => applySelectionPatch({ includeL3CachesAndVm: e.target.checked })}
              />
              <span>
                <strong>清理缓存、日志与更新包</strong>
                <small className="tier-desc">
                  {activeApp === "claude"
                    ? "虚拟机镜像、应用缓存与日志"
                    : activeApp === "codex"
                      ? "应用缓存与临时文件"
                      : "历史更新包与浏览器缓存"}
                </small>
              </span>
            </label>

            <label className="tier-card">
              <input
                type="checkbox"
                checked={effectiveSelection.includeL3SessionAndTraces}
                disabled={busyAction || activeLoading}
                onChange={(e) => applySelectionPatch({ includeL3SessionAndTraces: e.target.checked })}
              />
              <span>
                <strong>退出登录与会话痕迹</strong>
                <small className="tier-desc">清除登录态与 Cookies，保留聊天记录与 MCP</small>
              </span>
            </label>

            <label className="tier-card">
              <input
                type="checkbox"
                checked={effectiveSelection.includeL3RegistryAndShortcuts}
                disabled={busyAction || activeLoading}
                onChange={(e) =>
                  applySelectionPatch({ includeL3RegistryAndShortcuts: e.target.checked })
                }
              />
              <span>
                <strong>清理注册表与快捷方式</strong>
                <small className="tier-desc">仅清理该应用相关的协议注册表与快捷方式</small>
              </span>
            </label>

            <label className="tier-card">
              <input
                type="checkbox"
                checked={effectiveSelection.includeL3Credentials}
                disabled={busyAction || activeLoading}
                onChange={(e) => applySelectionPatch({ includeL3Credentials: e.target.checked })}
              />
              <span>
                <strong>清理系统凭据 / 钥匙串</strong>
                <small className="tier-desc">删除该客户端的登录凭据</small>
              </span>
            </label>
          </div>

          <div className="danger-zone" role="region" aria-label="个人数据清理选项">
            <div className="danger-zone-head">
              <span>个人数据（删除后无法恢复）</span>
            </div>
            <label className={`tier-card ${effectiveSelection.includeL4UserData ? "danger-active" : ""}`}>
              <input
                type="checkbox"
                checked={effectiveSelection.includeL4UserData}
                disabled={busyAction || activeLoading}
                onChange={(e) =>
                  applySelectionPatch({
                    includeL4UserData: e.target.checked,
                    confirmL4DataLoss: false,
                  })
                }
              />
              <span>
                <strong>同时删除个人配置、MCP 与聊天记录</strong>
                <small className="tier-desc">勾选后需再次确认方可执行</small>
              </span>
            </label>
          </div>
        </details>

        <div className="card-actions mt-0">
          <BusyButton
            busyKey={`PreviewDeepClean:${activeApp}`}
            className={isUninstallMode ? "btn btn-danger btn-danger-lg" : "btn btn-primary"}
            disabled={busyAction || activeLoading}
            onAction={() => handlePreviewDeepClean(activeApp, effectiveSelection)}
          >
            {activeLoading ? "正在扫描…" : isUninstallMode ? "扫描待卸载与清理项" : "扫描可清理项"}
          </BusyButton>
          {activePlan && handleCloseDeepCleanPreview && (
            <button
              type="button"
              className="btn btn-text"
              disabled={busyAction || activeLoading}
              onClick={() => handleCloseDeepCleanPreview()}
            >
              收起清单
            </button>
          )}
        </div>

        {activeError &&
          !activeLoading &&
          (() => {
            const surface = resolveFailure(activeError, "扫描失败");
            return (
              <div className="banner" data-level="error">
                <strong>{maskSensitive(surface.message, privacyMode)}</strong>
                {surface.detail && (
                  <details className="mt-xs">
                    <summary style={{ cursor: "pointer", fontSize: 12 }}>查看技术详情</summary>
                    <div className="mono mt-xxs">{maskSensitive(surface.detail, privacyMode)}</div>
                  </details>
                )}
              </div>
            );
          })()}

        {activePlan && !activeLoading && (
          <div className="banner">
            <div className="row-between">
              <strong>
                待处理 {activePlan.removeItemCount} 项 · 预计释放 {formatBytes(activePlan.totalRemoveBytes)}
              </strong>
              <span className="inline-tip">总扫描占用 {formatBytes(activePlan.totalDiscoveredBytes)}</span>
            </div>

            {hasRunningProcesses && (
              <div className="banner mt-sm" data-level="error">
                <div className="row-between">
                  <strong>
                    检测到客户端正在运行（{activePlan.runningProcesses.join("、")}），请先完全退出后重新扫描。
                  </strong>
                  <button
                    type="button"
                    className="btn btn-sm"
                    disabled={busyAction || Boolean(closePrompt?.closing)}
                    onClick={() => {
                      setCloseError(null);
                      setClosePrompt({
                        client: activeApp,
                        clientName: activeAppName,
                        installRoot: installRootFor(activeApp),
                        processes: activePlan.runningProcesses,
                        mode: "rescan",
                        closing: false,
                      });
                    }}
                  >
                    关闭 {activeAppName} 并重新扫描
                  </button>
                </div>
                {closeError && (
                  <div className="mt-xs" role="alert">
                    {maskSensitive(closeError, privacyMode)}
                  </div>
                )}
              </div>
            )}

            {activePlan.protectedItems.length > 0 && (
              <div className="deep-clean-protected" aria-label="本次保留不删">
                <strong>本次保留不删</strong>
                <ul>
                  {activePlan.protectedItems.map((item) => (
                    <li key={item.label}>
                      <span className={`status-badge ${item.present ? "status-ok" : "status-missing"}`}>
                        {item.present ? "保留" : "未发现"}
                      </span>
                      <span>
                        <strong>{item.label}</strong> — {item.detail}
                      </span>
                    </li>
                  ))}
                </ul>
              </div>
            )}

            {activePlan.items.length === 0 ? (
              <p className="inline-tip mt-sm mb-0">未发现可清理的文件或残留项。</p>
            ) : (
              <div className="table-wrap">
                <table className="audit-table">
                  <thead>
                    <tr>
                      <th>处置</th>
                      <th>分类</th>
                      <th>项目与路径</th>
                      <th>大小</th>
                    </tr>
                  </thead>
                  <tbody>
                    {[...willRemoveItems, ...preservedItems].map((item) => {
                      const badge = actionBadge(item.kind, item.willRemove);
                      return (
                        <tr key={item.id}>
                          <td>
                            <span className={`status-badge ${badge.cls}`}>{badge.text}</span>
                          </td>
                          <td>
                            <div>{CATEGORY_LABELS[item.category]}</div>
                            <small className="inline-tip">{KIND_LABELS[item.kind]}</small>
                          </td>
                          <td>
                            <div className="extension-title">{item.label}</div>
                            <div className="inline-tip">{item.detail}</div>
                            <div className="mono mt-xxs">{maskUrlOrPathField(item.target, privacyMode)}</div>
                          </td>
                          <td className="mono">{item.bytes > 0 ? formatBytes(item.bytes) : "—"}</td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            )}

            {activePlan.advisories.length > 0 && (
              <div className="deep-clean-advisories">
                <strong>注意事项</strong>
                <ul>
                  {activePlan.advisories.map((tip) => (
                    <li key={tip}>• {tip}</li>
                  ))}
                </ul>
              </div>
            )}

            {effectiveSelection.includeL4UserData && (
              <label className="tier-card danger-active mt-sm">
                <input
                  type="checkbox"
                  checked={effectiveSelection.confirmL4DataLoss}
                  disabled={busyAction}
                  onChange={(e) => applySelectionPatch({ confirmL4DataLoss: e.target.checked })}
                />
                <strong>我已知晓：删除个人配置、MCP 与聊天记录后无法恢复</strong>
              </label>
            )}

            <div className="card-actions">
              <BusyButton
                busyKey={`ExecuteDeepClean:${activeApp}`}
                className={
                  effectiveSelection.includeL4UserData || isUninstallMode
                    ? "btn btn-danger btn-danger-lg"
                    : "btn btn-primary"
                }
                disabled={!canConfirm}
                onAction={() => handleExecuteDeepClean?.()}
              >
                {busyAction
                  ? "正在清理…"
                  : isUninstallMode
                    ? "确认卸载并清理"
                    : "确认清理"}
              </BusyButton>
            </div>
          </div>
        )}

        {activeReport && (
          <div
            className="banner"
            data-level={activeReport.failedItems.length > 0 ? "warning" : "info"}
          >
            <strong>
              {activeReport.mode === "uninstall-and-clean" ? "卸载与清理已完成" : "缓存清理已完成"}
            </strong>
            <div className="inline-tip mt-xxs">
              清理 {activeReport.removedItems.length} 项 · 保留 {activeReport.preservedL4Count} 项个人数据 · 释放约{" "}
              {formatBytes(activeReport.freedBytes)}
            </div>
            {activeReport.backupDir && (
              <div className="mono mt-xs">
                恢复备份目录：{maskUrlOrPathField(activeReport.backupDir, privacyMode)}
              </div>
            )}
            {activeReport.failedItems.length > 0 && (
              <details className="mt-xs" open>
                <summary style={{ cursor: "pointer", fontSize: 12.5, fontWeight: 600 }}>
                  查看 {activeReport.failedItems.length} 项未完成原因
                </summary>
                <ul className="meta-list mt-xs">
                  {activeReport.failedItems.map((fail) => (
                    <li key={`${fail.kind}-${fail.target}`}>
                      • <span className="mono">{maskUrlOrPathField(fail.target, privacyMode)}</span>：
                      {maskSensitive(fail.reason, privacyMode)}
                    </li>
                  ))}
                </ul>
              </details>
            )}
          </div>
        )}
      </div>

      <RunningProcessDialog
        prompt={closePrompt}
        onConfirm={handleConfirmCloseAndRescan}
        onCancel={handleCancelClose}
      />
    </div>
  );

  if (embedded) return inner;
  return <section className="card">{inner}</section>;
}
