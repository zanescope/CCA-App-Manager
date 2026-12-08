import { useId, type KeyboardEvent } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { resolveFailure } from "../../shared/errorCopy";
import type {
  DeepCleanCategory,
  DeepCleanItemKind,
  DeepCleanMode,
  TargetApp,
} from "../../shared/ipc";
import { maskSensitive, maskUrlOrPathField } from "../../shared/privacy";
import { ShieldIcon } from "../../ui/Icons";
import { defaultDeepCleanSelection } from "./deepCleanState";
import type { LifecycleController } from "./useLifecycle";

interface DeepCleanSectionProps {
  privacyMode: boolean;
  lifecycle: LifecycleController;
  lockedApp?: TargetApp;
  embedded?: boolean;
}

const APP_META: Array<{ id: TargetApp; name: string; sub: string }> = [
  { id: "claude", name: "Claude", sub: "Desktop / MSIX / Claude Code / Cowork VM" },
  { id: "codex", name: "Codex", sub: "Desktop / MSIX / 便携版 / ~/.codex" },
  { id: "antigravity", name: "Antigravity", sub: "Desktop / 更新缓存 / ~/.gemini/antigravity" },
];

const CATEGORY_LABELS: Record<DeepCleanCategory, string> = {
  "l1-app-body": "L1 应用本体",
  "l2-tool-state": "L2 CCA 状态",
  "l3-caches-and-vm": "L3 缓存 / VM",
  "l3-session-and-traces": "L3+ 登录 / 痕迹",
  "l4-user-data": "L4 个人数据",
};

const KIND_LABELS: Record<DeepCleanItemKind, string> = {
  "native-uninstaller": "官方卸载器",
  "msix-package": "MSIX 商店包",
  directory: "目录",
  file: "文件",
  "json-account-scrub": "JSON 字段清洗",
  shortcut: "快捷方式",
  "registry-hkcu": "HKCU 注册表",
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
    return { text: "[将保留]", cls: "status-ok" };
  }
  if (kind === "native-uninstaller" || kind === "msix-package") {
    return { text: "[唤起卸载]", cls: "status-warn" };
  }
  if (kind === "json-account-scrub") {
    return { text: "[窄范围清洗]", cls: "status-warn" };
  }
  return { text: "[将清理]", cls: "status-danger" };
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

  // Support partial mock stubs in legacy unit tests gracefully.
  if (!deepCleanSelection || !handlePreviewDeepClean) {
    return null;
  }

  const activeApp: TargetApp = lockedApp ?? deepCleanApp ?? "claude";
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

  const uid = useId();
  const isUninstallMode = effectiveSelection.mode === "uninstall-and-clean";
  const hasRunningProcesses = Boolean(activePlan && activePlan.runningProcesses.length > 0);
  const willRemoveItems = [...(activePlan?.items.filter((i) => i.willRemove) ?? [])].sort(
    (a, b) => b.bytes - a.bytes,
  );
  const preservedItems = activePlan?.items.filter((i) => !i.willRemove) ?? [];

  const activePreset = !isUninstallMode && !effectiveSelection.includeL4UserData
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
    <>
      {!embedded && (
        <div className="card-header">
          <div>
            <h2 className="card-title">
              <ShieldIcon size={15} />
              <span>应用卸载与残留清理（Claude / Codex / Antigravity）</span>
            </h2>
            <p className="brand-sub mt-xxs">
              先扫描并生成带 SHA-256 校验的清理清单，确认后再按勾选范围执行。支持释放大体积缓存与虚拟机镜像、清理残余注册表，或在保留聊天记录与 MCP 配置的前提下重置登录状态。
            </p>
          </div>
          <span className="status-badge status-ok">先预览再执行 · 默认保留个人数据</span>
        </div>
      )}

      {!lockedApp && (
        <div
          className="deep-clean-tabs"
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
                className={`deep-clean-tab ${selected ? "active" : ""}`}
                disabled={busyAction || activeLoading}
                onClick={() => handleSelectDeepCleanApp?.(meta.id)}
              >
                <span className="deep-clean-tab-title">
                  <span className={`status-dot ${detected ? "detected" : "missing"}`} aria-hidden="true" />
                  <strong>{meta.name}</strong>
                </span>
                <span className="deep-clean-tab-sub">{meta.sub}</span>
              </button>
            );
          })}
        </div>
      )}

      <div
        id={!lockedApp ? `${uid}-dc-panel` : undefined}
        role={!lockedApp ? "tabpanel" : undefined}
        aria-labelledby={!lockedApp ? `${uid}-dc-tab-${activeApp}` : undefined}
      >
      <div className="deep-clean-mode-bar" role="radiogroup" aria-label="选择清理模式">
        <button
          type="button"
          role="radio"
          aria-checked={!isUninstallMode}
          className={`mode-pill ${!isUninstallMode ? "active" : ""}`}
          disabled={busyAction || activeLoading}
          onClick={() => applyModeSwitch("clean-traces-only")}
        >
          <strong>不卸载，仅清痕 / 瘦身</strong>
          <span>保留程序本体，清理缓存、VM 镜像或重置登录态</span>
        </button>
        <button
          type="button"
          role="radio"
          aria-checked={isUninstallMode}
          className={`mode-pill ${isUninstallMode ? "active danger" : ""}`}
          disabled={busyAction || activeLoading}
          onClick={() => applyModeSwitch("uninstall-and-clean")}
        >
          <strong>卸载并深度清痕</strong>
          <span>唤起官方/MSIX 卸载器并同步清理各类本地残余</span>
        </button>
      </div>

      {!isUninstallMode && (
        <div className="preset-bar" role="group" aria-label="常用清理方案">
          <span className="preset-label">常用方案：</span>
          <button
            type="button"
            className={`preset-chip ${activePreset === "slim" ? "active" : ""}`}
            disabled={busyAction || activeLoading}
            onClick={() => applyPreset("slim")}
          >
            仅释放缓存与虚拟机空间
          </button>
          <button
            type="button"
            className={`preset-chip ${activePreset === "relogin" ? "active" : ""}`}
            disabled={busyAction || activeLoading}
            onClick={() => applyPreset("relogin")}
          >
            重置登录状态（保留聊天与 MCP）
          </button>
          <button
            type="button"
            className={`preset-chip ${activePreset === "full-traces" ? "active" : ""}`}
            disabled={busyAction || activeLoading}
            onClick={() => applyPreset("full-traces")}
          >
            清理全部本地残留（保留个人数据）
          </button>
        </div>
      )}

      <div className="tier-grid" style={{ marginTop: 10 }}>
        <label className={`tier-card ${!isUninstallMode ? "disabled-card" : ""}`}>
          <input
            type="checkbox"
            checked={isUninstallMode && effectiveSelection.includeL1AppBody}
            disabled={!isUninstallMode || busyAction || activeLoading}
            onChange={(e) => applySelectionPatch({ includeL1AppBody: e.target.checked })}
          />
          <span>
            <strong>L1 卸载应用本体</strong>
            <small className="tier-desc">
              {isUninstallMode
                ? "调用官方卸载程序 / Windows 商店卸载 / 删除便携目录"
                : "仅清理模式下保留应用本体，不执行卸载"}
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
            <strong>L2 本工具备份与事务记录</strong>
            <small className="tier-desc">清理 CCA 保存的该客户端版本备份集与事务目录</small>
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
            <strong>L3 缓存、日志、更新包与 VM 镜像</strong>
            <small className="tier-desc">
              {activeApp === "claude"
                ? "Cowork vm_bundles（2–15 GB）、LevelCache、corrupt 残留、Electron 缓存与日志"
                : activeApp === "codex"
                  ? "Electron 缓存、TempState 与 ~/.codex 异常遗留的 .tmp-* 临时文件"
                  : "antigravity-updater 历史安装包、内置浏览器分区缓存与日志"}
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
            <strong>L3+ 登录状态与本地账号信息</strong>
            <small className="tier-desc">
              {activeApp === "claude"
                ? "清空 Cookies 与本地临时状态；仅清除 ~/.claude.json 中的登录字段（先自动备份，保留 MCP 与项目配置）"
                : activeApp === "codex"
                  ? "清空 Cookies、Local State 与 ~/.codex/auth.json（先自动备份，保留 config.toml 与会话记录）"
                  : "清空 Cookies、Local State 与安装标识（仅退出登录，保留对话记录）"}
            </small>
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
            <strong>L3+ 当前用户注册表与快捷方式</strong>
            <small className="tier-desc">仅清理该应用相关的协议注册表项、开机自启项以及桌面和开始菜单快捷方式</small>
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
            <strong>L3+ 系统凭据管理器 / 钥匙串条目</strong>
            <small className="tier-desc">仅删除该客户端在系统中保存的登录凭据，不影响本工具的接口配置</small>
          </span>
        </label>
      </div>

      <div className="danger-zone" role="region" aria-label="高风险个人数据清理区">
        <div className="danger-zone-head">
          <span>高风险个人数据区（默认保留，谨慎勾选）</span>
          <span className="status-badge status-danger">删除后无法自动恢复</span>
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
            <strong>L4 一并删除个人配置、MCP 与聊天记录</strong>
            <small className="tier-desc">高风险不可逆（默认不勾选）；勾选后须经二次确认方可执行</small>
          </span>
        </label>
      </div>

      <div className="card-actions" style={{ marginTop: 12 }}>
        <BusyButton
          busyKey={`PreviewDeepClean:${activeApp}`}
          className="btn btn-primary"
          disabled={busyAction || activeLoading}
          onAction={() => handlePreviewDeepClean(activeApp, effectiveSelection)}
        >
          {activeLoading ? "正在只读扫描残余项…" : "扫描并预览清理清单"}
        </BusyButton>
        {activePlan && handleCloseDeepCleanPreview && (
          <button
            type="button"
            className="btn"
            disabled={busyAction || activeLoading}
            onClick={() => handleCloseDeepCleanPreview()}
          >
            收起预览
          </button>
        )}
      </div>

      {activeError && !activeLoading && (() => {
        const surface = resolveFailure(activeError, "扫描预览未通过");
        return (
          <div className="banner" data-level="error" style={{ marginTop: 12 }}>
            <strong>{maskSensitive(surface.message, privacyMode)}</strong>
            {surface.detail && (
              <details style={{ marginTop: 6 }}>
                <summary style={{ cursor: "pointer", fontSize: 12 }}>查看技术详情</summary>
                <div className="mono" style={{ marginTop: 4, fontSize: 12 }}>
                  {maskSensitive(surface.detail, privacyMode)}
                </div>
              </details>
            )}
          </div>
        );
      })()}

      {activePlan && !activeLoading && (
        <div className="banner" style={{ marginTop: 12 }}>
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              flexWrap: "wrap",
              gap: 8,
            }}
          >
            <strong>
              {activePlan.mode === "uninstall-and-clean" ? "卸载与清理预览" : "残留清理预览"}：
              {activePlan.app.toUpperCase()}
            </strong>
            <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 6 }}>
              <span className="status-badge status-warn">
                待处理 {activePlan.removeItemCount} 项 · 预计释放 {formatBytes(activePlan.totalRemoveBytes)}
              </span>
              <span className="status-badge status-missing">
                总扫描占用 {formatBytes(activePlan.totalDiscoveredBytes)}
              </span>
            </div>
          </div>

          {hasRunningProcesses && (
            <div className="banner" data-level="error" style={{ marginTop: 10 }}>
              <strong>
                检测到目标客户端正在运行（{activePlan.runningProcesses.join("、")}）：请先完全退出相关进程后重新扫描，再执行清理。
              </strong>
            </div>
          )}

          {activePlan.protectedItems.length > 0 && (
            <div className="deep-clean-protected" aria-label="以下资料默认保留">
              <strong>受保护资料（本次不删除）</strong>
              <ul>
                {activePlan.protectedItems.map((item) => (
                  <li key={item.label}>
                    <span className={`status-badge ${item.present ? "status-ok" : "status-missing"}`}>
                      {item.present ? "保留不删" : "本机未发现"}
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
            <p className="brand-sub" style={{ marginTop: 10 }}>
              未在当前用户环境下发现该客户端的可清理文件、注册表项或凭据。
            </p>
          ) : (
            <>
              <div className="table-wrap" style={{ marginTop: 10 }}>
                <table className="audit-table">
                  <thead>
                    <tr>
                      <th>处置</th>
                      <th>层级 / 类型</th>
                      <th>目标说明与路径</th>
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
                            <small className="brand-sub">{KIND_LABELS[item.kind]}</small>
                          </td>
                          <td>
                            <div style={{ fontWeight: 600 }}>{item.label}</div>
                            <div className="brand-sub">{item.detail}</div>
                            <div className="mono" style={{ fontSize: 11.5, marginTop: 2 }}>
                              {maskUrlOrPathField(item.target, privacyMode)}
                            </div>
                          </td>
                          <td className="mono">
                            {item.bytes > 0 ? formatBytes(item.bytes) : "—"}
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            </>
          )}

          {activePlan.advisories.length > 0 && (
            <div className="deep-clean-advisories">
              <strong>环境核对与边界提示</strong>
              <ul>
                {activePlan.advisories.map((tip) => (
                  <li key={tip}>• {tip}</li>
                ))}
              </ul>
            </div>
          )}

          {effectiveSelection.includeL4UserData && (
            <label className="tier-card danger-active" style={{ marginTop: 10 }}>
              <input
                type="checkbox"
                checked={effectiveSelection.confirmL4DataLoss}
                disabled={busyAction}
                onChange={(e) => applySelectionPatch({ confirmL4DataLoss: e.target.checked })}
              />
              <strong>
                我已确认：勾选了 L4 个人配置、MCP、插件与历史聊天记录，删除后无法自动恢复
              </strong>
            </label>
          )}

          <div className="card-actions" style={{ marginTop: 12 }}>
            <BusyButton
              busyKey={`ExecuteDeepClean:${activeApp}`}
              className={`btn ${
                effectiveSelection.includeL4UserData || isUninstallMode ? "btn-danger" : "btn-primary"
              }`}
              disabled={!canConfirm}
              onAction={() => handleExecuteDeepClean?.()}
            >
              {busyAction
                ? "正在执行清理…"
                : isUninstallMode
                  ? "确认执行卸载与清理"
                  : "确认执行深度清痕"}
            </BusyButton>
            <span className="brand-sub mono" style={{ fontSize: 11.5 }}>
              预览校验摘要：{activePlan.planDigest.slice(0, 12)}
            </span>
          </div>
        </div>
      )}

      {activeReport && (
        <div
          className="banner mt-md"
          data-level={activeReport.failedItems.length > 0 ? "warning" : "info"}
        >
          <strong>
            {activeReport.mode === "uninstall-and-clean" ? "卸载与清理已完成" : "残留清理已完成"}
            （操作编号 {activeReport.txId}）
          </strong>
          <div className="brand-sub mt-xxs">
            清理 {activeReport.removedItems.length} 项 · 调用系统卸载{" "}
            {activeReport.launchedUninstallers.length} 项 · 保留 {activeReport.preservedL4Count}{" "}
            项个人数据 · 释放约 {formatBytes(activeReport.freedBytes)}
          </div>
          {activeReport.backupDir && (
            <div className="mono" style={{ marginTop: 6, fontSize: 12 }}>
              SHA-256 恢复备份目录：{maskUrlOrPathField(activeReport.backupDir, privacyMode)}
            </div>
          )}
          {activeReport.failedItems.length > 0 && (
            <details style={{ marginTop: 8 }} open>
              <summary style={{ cursor: "pointer", fontSize: 12.5, fontWeight: 600 }}>
                查看 {activeReport.failedItems.length} 项未完成原因
              </summary>
              <ul className="meta-list" style={{ marginTop: 6 }}>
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
    </>
  );

  if (embedded) return <div>{inner}</div>;
  return <section className="card">{inner}</section>;
}
