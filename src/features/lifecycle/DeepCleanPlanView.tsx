import { BusyButton } from "../../shared/BusyButton";
import { resolveFailure } from "../../shared/errorCopy";
import { cleanDisplayPath, formatBytes } from "../../shared/format";
import type {
  DeepCleanCategory,
  DeepCleanExecutionReport,
  DeepCleanItemKind,
  DeepCleanPlan,
  DeepCleanSelection,
  TargetApp,
} from "../../shared/ipc";

type DeepCleanPlanItem = DeepCleanPlan["items"][number];
import { maskSensitive, maskUrlOrPathField } from "../../shared/privacy";
import { deepCleanReportTitle } from "./deepCleanState";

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

interface DeepCleanPlanViewProps {
  activeApp: TargetApp;
  activeAppName: string;
  activeAppBusy: boolean;
  activeAppClosing: boolean;
  activeLoading: boolean;
  activeError: string | null;
  activePlan: DeepCleanPlan | null;
  activeReport: DeepCleanExecutionReport | null;
  willRemoveItems: DeepCleanPlanItem[];
  preservedItems: DeepCleanPlanItem[];
  effectiveSelection: DeepCleanSelection;
  isUninstallMode: boolean;
  mac: boolean;
  blocked: boolean;
  missingBody: boolean;
  hasRunningProcesses: boolean;
  manualReview?: boolean;
  closeUnavailable: boolean;
  hasInterruptedManagedUninstall: boolean;
  uninstallPreviewLoading?: boolean;
  closeError: string | null;
  canConfirm: boolean;
  privacyMode: boolean;
  onPreviewInterruptedUninstall: (id: string) => void;
  onRequestCloseRunning: () => void;
  onToggleBody: (groupId: string, checked: boolean) => void;
  onConfirmL4Change: (confirmed: boolean) => void;
  onExecuteDeepClean: () => Promise<void>;
}

export function DeepCleanPlanView({
  activeApp,
  activeAppName,
  activeAppBusy,
  activeAppClosing,
  activeLoading,
  activeError,
  activePlan,
  activeReport,
  willRemoveItems,
  preservedItems,
  effectiveSelection,
  isUninstallMode,
  mac,
  blocked,
  missingBody,
  hasRunningProcesses,
  manualReview = false,
  closeUnavailable,
  hasInterruptedManagedUninstall,
  uninstallPreviewLoading,
  closeError,
  canConfirm,
  privacyMode,
  onPreviewInterruptedUninstall,
  onRequestCloseRunning,
  onToggleBody,
  onConfirmL4Change,
  onExecuteDeepClean,
}: DeepCleanPlanViewProps) {
  return (
    <>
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

          {activePlan.blockingReasons?.map((reason) => (
            <div className="banner mt-sm" data-level="error" role="alert" key={reason}>
              {maskSensitive(reason, privacyMode)}
            </div>
          ))}
          {activePlan.interruptedInstallId && !hasInterruptedManagedUninstall && (
            <button
              type="button"
              className="btn btn-sm mt-sm"
              disabled={activeAppBusy || uninstallPreviewLoading}
              onClick={() => {
                if (activePlan.interruptedInstallId) {
                  onPreviewInterruptedUninstall(activePlan.interruptedInstallId);
                }
              }}
            >
              查看中断的卸载计划
            </button>
          )}
          {missingBody && !mac && (
            <div className="banner mt-sm" data-level="warning">
              未选中可卸载的本体。请勾选清单中的应用本体，或取消“卸载应用本体”后重新扫描。
            </div>
          )}

          {hasRunningProcesses && (
            <div className="banner mt-sm" data-level="error">
              <div className="row-between">
                <strong>
                  检测到客户端正在运行（{activePlan.runningProcesses.join("、")}），请先完全退出后重新扫描。
                  {!mac && closeUnavailable && " 无法核对占用目录，请手动退出相关副本。"}
                  {!mac && !privacyMode && activePlan.runningInstallRoot && (
                    <span className="mono"> {cleanDisplayPath(activePlan.runningInstallRoot)}</span>
                  )}
                </strong>
                {!mac && (
                  <button
                    type="button"
                    className="btn btn-sm"
                    disabled={activeAppBusy || activeAppClosing || activeLoading || blocked || closeUnavailable}
                    aria-busy={activeAppClosing}
                    onClick={onRequestCloseRunning}
                  >
                    {activeAppClosing && <span className="btn-spinner" aria-hidden="true" />}
                    {activeAppClosing
                      ? `正在关闭 ${activeAppName}…`
                      : `关闭 ${activeAppName} 并重新扫描`}
                  </button>
                )}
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
                      <strong>{item.label}</strong> — {maskSensitive(item.detail, privacyMode)}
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
                    const badge =
                      mac && item.willRemove && item.category === "l1-app-body"
                        ? { text: "移到废纸篓", cls: "status-warn" }
                        : actionBadge(item.kind, item.willRemove);
                    const toggleableBody =
                      isUninstallMode &&
                      effectiveSelection.includeL1AppBody &&
                      item.category === "l1-app-body" &&
                      Boolean(item.bodyGroup);
                    return (
                      <tr key={item.id}>
                        <td>
                          {toggleableBody ? (
                            <label
                              className="clean-row-toggle"
                              title={item.willRemove ? "取消勾选以保留该本体" : "勾选以一并卸载该本体"}
                            >
                              <input
                                type="checkbox"
                                checked={item.willRemove}
                                disabled={activeAppBusy || activeLoading}
                                aria-label={`勾选卸载 ${item.label}`}
                                onChange={(e) => onToggleBody(item.bodyGroup!, e.target.checked)}
                              />
                              <span className={`status-badge ${badge.cls}`}>{badge.text}</span>
                            </label>
                          ) : (
                            <span className={`status-badge ${badge.cls}`}>{badge.text}</span>
                          )}
                        </td>
                        <td>
                          <div>{CATEGORY_LABELS[item.category]}</div>
                          <small className="inline-tip">{KIND_LABELS[item.kind]}</small>
                        </td>
                        <td>
                          <div className="extension-title">{item.label}</div>
                          <div className="inline-tip">{maskSensitive(item.detail, privacyMode)}</div>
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
                  <li key={tip}>• {maskSensitive(tip, privacyMode)}</li>
                ))}
              </ul>
            </div>
          )}

          {effectiveSelection.includeL4UserData && (
            <label className="tier-card danger-active mt-sm">
              <input
                type="checkbox"
                checked={effectiveSelection.confirmL4DataLoss}
                disabled={activeAppBusy || blocked || (hasRunningProcesses && !manualReview)}
                onChange={(e) => onConfirmL4Change(e.target.checked)}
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
              onAction={onExecuteDeepClean}
            >
              {activeAppBusy
                ? "正在清理…"
                : manualReview
                  ? "核对退出状态并继续清理"
                : isUninstallMode
                  ? mac
                    ? "确认移到废纸篓并处理所选项目"
                    : "确认卸载并清理"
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
          <strong>{deepCleanReportTitle(activeReport)}</strong>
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
    </>
  );
}
