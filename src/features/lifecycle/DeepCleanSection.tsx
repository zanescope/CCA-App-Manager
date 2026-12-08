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

  const isUninstallMode = effectiveSelection.mode === "uninstall-and-clean";
  const hasRunningProcesses = Boolean(activePlan && activePlan.runningProcesses.length > 0);
  const willRemoveItems = activePlan?.items.filter((i) => i.willRemove) ?? [];
  const preservedItems = activePlan?.items.filter((i) => !i.willRemove) ?? [];

  const inner = (
    <>
      {!embedded && (
        <div className="card-header">
          <div>
            <h2 className="card-title">
              <ShieldIcon size={15} />
              <span>三端深度卸载与本地清痕（Claude / Codex / Antigravity）</span>
            </h2>
            <p className="brand-sub" style={{ marginTop: 3 }}>
              先只读扫描并生成 SHA-256 绑定预览清单，再按勾选层级执行。支持释放大体积缓存与 Cowork 虚拟机镜像、清理本地设备标识与残余注册表，或窄范围重置登录态同时保全 MCP、Skills 与聊天记录。
            </p>
          </div>
          <span className="status-badge status-ok">只读预演 · 默认保全 L4</span>
        </div>
      )}

      {!lockedApp && (
        <div className="deep-clean-tabs" role="tablist" aria-label="选择要清理的客户端">
          {APP_META.map((meta) => {
            const selected = activeApp === meta.id;
            const detected = isDetected(meta.id);
            return (
              <button
                key={meta.id}
                type="button"
                role="tab"
                aria-selected={selected}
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
                ? "唤起官方卸载程序 / Windows MSIX 卸载包 / 便携目录"
                : "「仅清痕模式」下自动锁定保留程序本体"}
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
            <strong>L3+ 登录态、标识与窄范围账号清洗</strong>
            <small className="tier-desc">
              {activeApp === "claude"
                ? "清空 Cookies、ant-did、.user-data-ids、config.json.journal；仅清除 ~/.claude.json 登录键（先备份，保留 MCP 与项目）"
                : activeApp === "codex"
                  ? "清空 Cookies、Local State 与 ~/.codex/auth.json（先备份，保留 config.toml 与会话）"
                  : "清空 Cookies、Local State、.updaterId 与 installation_id（退出登录，保留对话）"}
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
            <strong>L3+ HKCU 注册表残余与快捷方式</strong>
            <small className="tier-desc">仅清理当前用户白名单协议键、自启单值与桌面/开始菜单快捷方式</small>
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
            <small className="tier-desc">仅清除该客户端凭据，绝不触碰 CCA 自身接口凭据库</small>
          </span>
        </label>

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
              {activePlan.mode === "uninstall-and-clean" ? "卸载与清痕预览" : "只读清痕预览"}：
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
                      {item.present ? "已保全" : "本机未发现"}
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
                ? "正在执行深度清理…"
                : isUninstallMode
                  ? "确认执行卸载与清痕"
                  : "确认执行深度清痕"}
            </BusyButton>
            <span className="brand-sub mono" style={{ fontSize: 11.5 }}>
              计划绑定摘要：{activePlan.planDigest.slice(0, 12)}
            </span>
          </div>
        </div>
      )}

      {activeReport && (
        <div
          className="banner"
          data-level={activeReport.failedItems.length > 0 ? "warning" : "info"}
          style={{ marginTop: 12 }}
        >
          <strong>
            {activeReport.mode === "uninstall-and-clean" ? "卸载与清痕已完成" : "深度清痕已完成"}
            （事务 {activeReport.txId}）
          </strong>
          <div className="brand-sub" style={{ marginTop: 4 }}>
            清理 {activeReport.removedItems.length} 项 · 唤起官方/MSIX 卸载{" "}
            {activeReport.launchedUninstallers.length} 项 · 保全 {activeReport.preservedL4Count}{" "}
            项 L4 数据 · 释放约 {formatBytes(activeReport.freedBytes)}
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
    </>
  );

  if (embedded) return <div>{inner}</div>;
  return <section className="card">{inner}</section>;
}
