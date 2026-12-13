import { useEffect, useId, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { isTauriRuntime, UninstallTier } from "../../shared/ipc";
import { resolveFailure } from "../../shared/errorCopy";
import { maskSensitive, maskUrlOrPathField } from "../../shared/privacy";
import { DeepCleanSection } from "./DeepCleanSection";
import { InstallerCatalogSection } from "./InstallerCatalogSection";
import { LifecycleController } from "./useLifecycle";

interface InstallationPageProps {
  privacyMode: boolean;
  lifecycle: LifecycleController;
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

export function ManagedUninstallSection({
  privacyMode,
  lifecycle,
  filterAppId,
  embedded = false,
}: InstallationPageProps & { filterAppId?: string; embedded?: boolean }) {
  const {
    managedInstalls = [],
    busyAction = false,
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

  const visibleInstalls = filterAppId
    ? managedInstalls.filter((rec) => rec.appId.toLowerCase().includes(filterAppId.toLowerCase()))
    : managedInstalls;

  const showActivePreview = Boolean(
    selectedUninstallId &&
      (!filterAppId || visibleInstalls.some((rec) => rec.installId === selectedUninstallId)),
  );

  const inner = (
    <>
      {!embedded && (
        <div className="card-header">
          <h2 className="card-title">受管便携版卸载</h2>
        </div>
      )}

      {visibleInstalls.length === 0 ? (
        <p className="inline-tip m-0">当前没有由本工具管理的便携版安装记录。</p>
      ) : (
        <div className="stack-xs">
          {visibleInstalls.map((rec) => (
            <div key={rec.installId} className="extension-row">
              <div className="flex-1-min">
                <div className="row-wrap">
                  <strong className="extension-title">
                    {rec.appId} ({rec.version})
                  </strong>
                  <span className="status-badge status-missing">{rec.installMethod}</span>
                </div>
                <div className="mono-path mt-xxs" title={maskUrlOrPathField(rec.installRoot, privacyMode)}>
                  {maskUrlOrPathField(rec.installRoot, privacyMode)}
                </div>
              </div>
              <BusyButton
                busyKey={"PreviewUninstall:" + rec.installId}
                className="btn btn-sm"
                disabled={busyAction}
                onAction={() => handlePreviewUninstall(rec.installId)}
              >
                预览卸载清单
              </BusyButton>
            </div>
          ))}
        </div>
      )}

      {uninstallPreviewLoading && <div className="banner mt-sm">正在生成卸载预览…</div>}

      {showActivePreview && selectedUninstallId && !uninstallPreviewLoading && (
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
                disabled={busyAction || Boolean(uninstallPlan?.resumingInterruptedTx)}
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
                disabled={busyAction || Boolean(uninstallPlan?.resumingInterruptedTx)}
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
                disabled={busyAction || Boolean(uninstallPlan?.resumingInterruptedTx)}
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
                        <td className="mono">{maskUrlOrPathField(item.path, privacyMode)}</td>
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
                    disabled={busyAction}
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
              {busyAction
                ? "正在卸载…"
                : uninstallPlan?.resumingInterruptedTx
                  ? "继续完成上次卸载"
                  : "确认执行卸载"}
            </BusyButton>
            {handleCloseUninstallPreview && (
              <button
                type="button"
                className="btn btn-text"
                disabled={busyAction}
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

  if (embedded) return <div>{inner}</div>;
  return <section className="card">{inner}</section>;
}

export function CodexArchiveImportSection({
  privacyMode,
  lifecycle,
  embedded = false,
}: InstallationPageProps & { embedded?: boolean }) {
  const uid = useId();
  const [dragOver, setDragOver] = useState(false);
  const {
    busyAction = false,
    archivePath = "",
    setArchivePath,
    destRoot = "",
    setDestRoot,
    expectedSha256 = "",
    setExpectedSha256,
    autoRelocalize = true,
    setAutoRelocalize,
    acceptUnverifiedUpgrade = false,
    setAcceptUnverifiedUpgrade,
    lastInstallResult = null,
    handleImportCodexArchive,
  } = lifecycle;

  useEffect(() => {
    if (!isTauriRuntime() || privacyMode || busyAction || !setArchivePath) {
      setDragOver(false);
      return;
    }
    let active = true;
    let unlisten: (() => void) | null = null;
    void import("@tauri-apps/api/webview")
      .then(({ getCurrentWebview }) =>
        getCurrentWebview().onDragDropEvent((event) => {
          if (!active) return;
          const payload = event.payload;
          if (payload.type === "enter" || payload.type === "over") {
            setDragOver(true);
          } else if (payload.type === "drop") {
            setDragOver(false);
            const match = payload.paths.find((p) => /\.(zip|msix)$/i.test(p));
            if (match) {
              setArchivePath(match);
            }
          } else {
            setDragOver(false);
          }
        }),
      )
      .then((dispose) => {
        if (active) unlisten = dispose;
        else dispose();
      })
      .catch(() => {});
    return () => {
      active = false;
      setDragOver(false);
      unlisten?.();
    };
  }, [privacyMode, busyAction, setArchivePath]);

  const inner = (
    <>
      {!embedded && (
        <div className="card-header">
          <h2 className="card-title">导入本地 Codex 安装包（.zip / .msix）</h2>
        </div>
      )}

      {privacyMode ? (
        <p className="inline-tip mb-sm">关闭隐私遮罩后可填写本地压缩包路径并导入。</p>
      ) : isTauriRuntime() ? (
        <div className={`dropzone-box ${dragOver ? "active" : ""}`} role="note">
          {dragOver ? "松开鼠标填入安装包路径" : "将 Codex .zip 或 .msix 文件拖入窗口，或在下方粘贴路径"}
        </div>
      ) : null}

      <div className="form-grid">
        <div className="field">
          <label htmlFor={`${uid}-archive-path`}>安装包路径（.zip / .msix）</label>
          <input
            id={`${uid}-archive-path`}
            value={privacyMode ? "***" : archivePath}
            onChange={(e) => setArchivePath(e.target.value)}
            disabled={privacyMode || busyAction}
            placeholder="D:\Downloads\codex-portable.zip"
          />
        </div>
        <div className="field">
          <label htmlFor={`${uid}-dest-root`}>安装目录（留空使用默认目录）</label>
          <input
            id={`${uid}-dest-root`}
            value={privacyMode ? "***" : destRoot}
            onChange={(e) => setDestRoot(e.target.value)}
            disabled={privacyMode || busyAction}
            placeholder="默认可写目录"
          />
        </div>
      </div>

      <div className="field mb-sm">
        <label htmlFor={`${uid}-expected-sha`}>预期 SHA-256（可选）</label>
        <input
          id={`${uid}-expected-sha`}
          className="mono"
          value={expectedSha256}
          onChange={(e) => setExpectedSha256(e.target.value)}
          disabled={busyAction}
          placeholder="64 位十六进制校验值（可留空）"
        />
      </div>

      <div className="stack-xs mb-sm">
        <label className="checkbox-row">
          <input
            type="checkbox"
            checked={autoRelocalize}
            disabled={busyAction}
            onChange={(e) => setAutoRelocalize(e.target.checked)}
          />
          <span>安装或更新完成后自动重新汉化</span>
        </label>
        <label className="checkbox-row">
          <input
            type="checkbox"
            checked={acceptUnverifiedUpgrade}
            disabled={busyAction || !archivePath.trim() || !/^[a-f0-9]{64}$/i.test(expectedSha256.trim())}
            onChange={(e) => setAcceptUnverifiedUpgrade(e.target.checked)}
          />
          <span>仅本次允许此未签名版本作为新的本地基准（需填入 SHA-256）</span>
        </label>
      </div>

      <BusyButton
        busyKey="ImportCodexArchive"
        className="btn btn-primary"
        disabled={busyAction || !archivePath.trim() || privacyMode || !handleImportCodexArchive}
        onAction={() => handleImportCodexArchive?.()}
      >
        {busyAction ? "正在导入…" : "导入并安装 Codex"}
      </BusyButton>

      {lastInstallResult && (
        <div className="banner mt-sm" data-level="info">
          <strong>{maskSensitive(lastInstallResult.relocalizeDetail, privacyMode)}</strong>
          <div className="mono mt-xs">
            版本 {lastInstallResult.detectedVersion} · {maskUrlOrPathField(lastInstallResult.installRoot, privacyMode)}
          </div>
        </div>
      )}
    </>
  );

  if (embedded) return <div>{inner}</div>;
  return <section className="card">{inner}</section>;
}

export function InstallationPage({ privacyMode, lifecycle }: InstallationPageProps) {
  return (
    <div className="stack-md">
      <InstallerCatalogSection privacyMode={privacyMode} lifecycle={lifecycle} />
      <DeepCleanSection privacyMode={privacyMode} lifecycle={lifecycle} />
      <ManagedUninstallSection privacyMode={privacyMode} lifecycle={lifecycle} />
      <CodexArchiveImportSection privacyMode={privacyMode} lifecycle={lifecycle} />
    </div>
  );
}
