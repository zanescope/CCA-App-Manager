import { BusyButton } from "../../shared/BusyButton";
import { resolveFailure } from "../../shared/errorCopy";
import { UninstallTier } from "../../shared/ipc";
import { maskSensitive, maskUrlOrPathField } from "../../shared/privacy";
import { clientKeyForAppId } from "./clientUpdates";
import type { LifecycleController } from "./useLifecycle";

export interface ManagedUninstallSectionProps {
  privacyMode: boolean;
  lifecycle: LifecycleController;
  filterAppId?: string;
  embedded?: boolean;
  hideWhenEmpty?: boolean;
  sectionTitle?: string;
  sectionHint?: string;
}

const TIER_LABELS: Record<UninstallTier, string> = {
  "l1-app-body": "应用本体（必选）",
  "l2-tool-state": "工具备份记录",
  "l3-caches-and-temps": "缓存与临时文件",
  "l4-user-data-and-chats": "个人配置与聊天记录（高风险）",
};

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function cleanDisplayPath(raw: string): string {
  if (raw.startsWith("\\\\?\\UNC\\")) {
    return `\\\\${raw.slice(8)}`;
  }
  if (raw.startsWith("\\\\?\\")) {
    return raw.slice(4);
  }
  return raw;
}

export function ManagedUninstallSection({
  privacyMode,
  lifecycle,
  filterAppId,
  embedded = false,
  hideWhenEmpty = false,
  sectionTitle,
  sectionHint,
}: ManagedUninstallSectionProps) {
  const {
    managedInstalls = [],
    busyAction = false,
    busyByClient,
    selectedUninstallId = null,
    uninstallSelection,
    uninstallPlan = null,
    uninstallPreviewError = null,
    uninstallPreviewLoading = false,
    canConfirmUninstall = false,
    lastUninstallReport = null,
    handlePreviewUninstall,
    handleCloseUninstallPreview,
    handleToggleL4Confirm,
    handleExecuteUninstall,
  } = lifecycle;

  const isAppBusy = (appId: string | undefined) => {
    const key = appId ? clientKeyForAppId(appId) : null;
    return key ? (busyByClient?.[key] ?? busyAction) : busyAction;
  };
  const selectedInstallRecord = selectedUninstallId
    ? managedInstalls.find((rec) => rec.installId === selectedUninstallId)
    : undefined;
  const activeUninstallBusy = isAppBusy(uninstallPlan?.appId ?? selectedInstallRecord?.appId);

  const visibleInstalls = filterAppId
    ? managedInstalls.filter((rec) => rec.appId.toLowerCase().includes(filterAppId.toLowerCase()))
    : managedInstalls;

  const showActivePreview = Boolean(
    selectedUninstallId &&
      (!filterAppId || visibleInstalls.some((rec) => rec.installId === selectedUninstallId)),
  );

  if (hideWhenEmpty && visibleInstalls.length === 0 && !showActivePreview) {
    return null;
  }

  const inner = (
    <>
      {!embedded && (
        <div className="card-header">
          <h2 className="card-title">{sectionTitle ?? "受管便携副本卸载"}</h2>
        </div>
      )}

      {embedded && sectionTitle && (
        <div className="clean-portable-head">
          <div className="clean-portable-title-group">
            <span className="clean-section-label">{sectionTitle}</span>
            {visibleInstalls.length > 0 && (
              <span className="status-badge status-missing">{visibleInstalls.length} 份</span>
            )}
          </div>
          {sectionHint && <span className="clean-section-hint">{sectionHint}</span>}
        </div>
      )}

      {visibleInstalls.length === 0 ? (
        <p className="inline-tip m-0">当前没有由本工具管理的便携副本安装记录。</p>
      ) : (
        <div className="stack-xs">
          {visibleInstalls.map((rec) => {
            const displayRoot = maskUrlOrPathField(cleanDisplayPath(rec.installRoot), privacyMode);
            return (
              <div key={rec.installId} className="extension-row clean-portable-row">
                <div className="flex-1-min">
                  <div className="row-wrap">
                    <strong className="extension-title">
                      {rec.appId} ({rec.version})
                    </strong>
                    <span className="status-badge status-missing">{rec.installMethod}</span>
                  </div>
                  <div className="mono-path mt-xxs" title={displayRoot}>
                    {displayRoot}
                  </div>
                </div>
                <BusyButton
                  busyKey={"PreviewUninstall:" + rec.installId}
                  className="btn btn-sm"
                  disabled={isAppBusy(rec.appId)}
                  onAction={() => handlePreviewUninstall(rec.installId)}
                >
                  预览卸载清单
                </BusyButton>
              </div>
            );
          })}
        </div>
      )}

      {uninstallPreviewLoading && <div className="banner mt-sm">正在生成卸载预览…</div>}

      {showActivePreview && selectedUninstallId && !uninstallPreviewLoading && uninstallSelection && (
        <div className="banner mt-sm">
          {uninstallPlan?.resumingInterruptedTx && (
            <div className="mb-sm">
              <strong>检测到上次卸载在完成前中断，已载入原卸载计划。</strong>
            </div>
          )}

          {uninstallPlan ? (
            <div className="row-between">
              <strong>
                {uninstallPlan.resumingInterruptedTx ? "待恢复卸载计划" : "卸载预览"}：
                {uninstallPlan.appId} {uninstallPlan.version}
              </strong>
              <span className="status-badge status-warn">
                预计释放 {formatBytes(uninstallPlan.totalRemoveBytes)}
              </span>
            </div>
          ) : (
            (() => {
              const surface = uninstallPreviewError
                ? resolveFailure(uninstallPreviewError, "卸载预览未通过")
                : null;
              return (
                <div>
                  <strong>
                    {surface
                      ? `${maskSensitive(surface.message, privacyMode)}（可调整下方层级后重新预览）`
                      : "卸载预览未通过，请调整选项后重试。"}
                  </strong>
                  {surface?.detail && (
                    <details className="mt-xs">
                      <summary style={{ cursor: "pointer", fontSize: 12 }}>查看技术详情</summary>
                      <div className="mono mt-xxs">{maskSensitive(surface.detail, privacyMode)}</div>
                    </details>
                  )}
                </div>
              );
            })()
          )}

          <div className="tier-grid">
            <label className="tier-card">
              <input
                type="checkbox"
                checked={uninstallSelection.includeL2ToolState}
                disabled={activeUninstallBusy || Boolean(uninstallPlan?.resumingInterruptedTx)}
                onChange={(e) =>
                  void handlePreviewUninstall(selectedUninstallId, {
                    ...uninstallSelection,
                    includeL2ToolState: e.target.checked,
                  })
                }
              />
              <span>清理 L2 工具备份与事务状态</span>
            </label>
            <label className="tier-card">
              <input
                type="checkbox"
                checked={uninstallSelection.includeL3Caches}
                disabled={activeUninstallBusy || Boolean(uninstallPlan?.resumingInterruptedTx)}
                onChange={(e) =>
                  void handlePreviewUninstall(selectedUninstallId, {
                    ...uninstallSelection,
                    includeL3Caches: e.target.checked,
                  })
                }
              />
              <span>清理 L3 缓存目录</span>
            </label>
            <label className={`tier-card ${uninstallSelection.includeL4UserData ? "danger-active" : ""}`}>
              <input
                type="checkbox"
                checked={uninstallSelection.includeL4UserData}
                disabled={activeUninstallBusy || Boolean(uninstallPlan?.resumingInterruptedTx)}
                onChange={(e) =>
                  void handlePreviewUninstall(selectedUninstallId, {
                    ...uninstallSelection,
                    includeL4UserData: e.target.checked,
                    confirmL4DataLoss: e.target.checked ? uninstallSelection.confirmL4DataLoss : false,
                  })
                }
              />
              <span>一并删除 L4 个人配置与聊天记录（默认不勾选）</span>
            </label>
          </div>

          {uninstallPlan && (
            <>
              <div className="table-wrap">
                <table className="audit-table">
                  <thead>
                    <tr>
                      <th>处置</th>
                      <th>层级</th>
                      <th>路径</th>
                      <th>大小</th>
                    </tr>
                  </thead>
                  <tbody>
                    {uninstallPlan.items.map((item) => (
                      <tr key={`${item.tier}-${item.path}`}>
                        <td>
                          <span className={`status-badge ${item.willRemove ? "status-danger" : "status-ok"}`}>
                            {item.willRemove ? "移除" : "保留"}
                          </span>
                        </td>
                        <td>{TIER_LABELS[item.tier]}</td>
                        <td className="mono">{maskUrlOrPathField(cleanDisplayPath(item.path), privacyMode)}</td>
                        <td className="mono">{formatBytes(item.bytes)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>

              {uninstallSelection.includeL4UserData && (
                <label className="tier-card danger-active mt-sm">
                  <input
                    type="checkbox"
                    checked={uninstallSelection.confirmL4DataLoss}
                    disabled={activeUninstallBusy}
                    onChange={(e) => handleToggleL4Confirm(e.target.checked)}
                  />
                  <strong>我已确认：删除上述 L4 个人配置与历史聊天记录后无法恢复</strong>
                </label>
              )}
            </>
          )}

          <div className="card-actions">
            <BusyButton
              busyKey="ExecuteUninstall"
              className={`btn ${uninstallSelection.includeL4UserData ? "btn-danger" : "btn-primary"}`}
              disabled={!canConfirmUninstall}
              onAction={() => handleExecuteUninstall()}
            >
              {activeUninstallBusy
                ? "正在卸载…"
                : uninstallPlan?.resumingInterruptedTx
                  ? "继续完成上次卸载"
                  : "确认执行卸载"}
            </BusyButton>
            {handleCloseUninstallPreview && (
              <button
                type="button"
                className="btn btn-text"
                disabled={activeUninstallBusy}
                onClick={() => handleCloseUninstallPreview()}
              >
                收起预览
              </button>
            )}
          </div>
        </div>
      )}

      {lastUninstallReport && (
        <div className="banner mt-sm" data-level="info">
          卸载完成：已清理 {lastUninstallReport.removedPaths.length} 项，保留{" "}
          {lastUninstallReport.preservedUserData.length} 项个人数据目录。
        </div>
      )}
    </>
  );

  if (embedded) return inner;
  return <section className="card">{inner}</section>;
}
