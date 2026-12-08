import { useEffect, useId, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { isTauriRuntime, UninstallTier } from "../../shared/ipc";
import { resolveFailure } from "../../shared/errorCopy";
import { maskSensitive, maskUrlOrPathField } from "../../shared/privacy";
import { PackageIcon } from "../../ui/Icons";
import { DeepCleanSection } from "./DeepCleanSection";
import { InstallerCatalogSection } from "./InstallerCatalogSection";
import { LifecycleController } from "./useLifecycle";

interface InstallationPageProps {
  privacyMode: boolean;
  lifecycle: LifecycleController;
}

const TIER_LABELS: Record<UninstallTier, string> = {
  "l1-app-body": "L1 应用本体（必选）",
  "l2-tool-state": "L2 本工具备份与事务记录",
  "l3-caches-and-temps": "L3 应用缓存与临时文件",
  "l4-user-data-and-chats": "L4 个人配置与聊天记录（高风险）",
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
          <div>
            <h2 className="card-title">
              <PackageIcon size={15} />
              <span>由本工具管理的应用与分级卸载（L1–L4）</span>
            </h2>
            <p className="brand-sub mt-xxs">
              仅对由本工具安装或管理的目录提供卸载功能，绝不会误删其他软件；默认只移除应用本体（L1）与本工具备份记录（L2），完整保留你的个人配置与聊天记录（L4）。
            </p>
          </div>
          <span className="status-badge status-ok">默认保留 L4 个人数据</span>
        </div>
      )}

      {visibleInstalls.length === 0 ? (
        <p className="brand-sub">
          {filterAppId
            ? "当前没有该客户端的便携版安装记录。"
            : "当前没有由本工具管理的安装记录。通过下方导入安装包或创建便携副本后，会自动显示在这里。"}
        </p>
      ) : (
        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          {visibleInstalls.map((rec) => (
            <div key={rec.installId} className="extension-row">
              <div style={{ minWidth: 0, flex: 1 }}>
                <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
                  <strong style={{ fontSize: 13.5 }}>
                    {rec.appId} ({rec.version})
                  </strong>
                  <span className="status-badge status-missing">{rec.installMethod}</span>
                </div>
                <div className="mono-path" style={{ marginTop: 3 }} title={maskUrlOrPathField(rec.installRoot, privacyMode)}>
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

      {uninstallPreviewLoading && (
        <div className="banner" style={{ marginTop: 12 }}>
          正在生成最新卸载预览清单，旧预览已失效…
        </div>
      )}

      {showActivePreview && selectedUninstallId && !uninstallPreviewLoading && (
        <div className="banner" style={{ marginTop: 12 }}>
          {uninstallPlan?.resumingInterruptedTx && (
            <div style={{ marginBottom: 8 }}>
              <strong>
                检测到上次卸载在完成前中断，已载入持久化原卸载计划（清理层级已锁定为原事务范围，确认后将继续完成收尾）。
              </strong>
            </div>
          )}

          {uninstallPlan ? (
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", flexWrap: "wrap", gap: 8 }}>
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
                      : "卸载预览未通过（可调整下方层级后重新预览）：请重新选择卸载层级。"}
                  </strong>
                  {surface?.detail && (
                    <details style={{ marginTop: 6 }}>
                      <summary style={{ cursor: "pointer", fontSize: 12 }}>查看技术详情</summary>
                      <div className="mono" style={{ marginTop: 4, fontSize: 12 }}>
                        {maskSensitive(surface.detail, privacyMode)}
                      </div>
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
                    confirmL4DataLoss: e.target.checked
                      ? uninstallSelection.confirmL4DataLoss
                      : false,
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
                            [{item.willRemove ? "将移除" : "将保留"}]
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
                <label className="tier-card danger-active" style={{ marginTop: 10 }}>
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

          <div className="card-actions" style={{ marginTop: 12 }}>
            <BusyButton
              busyKey="ExecuteUninstall"
              className={`btn ${uninstallSelection.includeL4UserData ? "btn-danger" : "btn-primary"}`}
              disabled={!canConfirmUninstall}
              onAction={() => handleExecuteUninstall()}
            >
              {busyAction
                ? "正在执行安全卸载…"
                : uninstallPlan?.resumingInterruptedTx
                  ? "继续完成上次卸载"
                  : "确认执行卸载"}
            </BusyButton>
            {handleCloseUninstallPreview && (
              <button
                type="button"
                className="btn"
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
        <div className="banner" data-level="info" style={{ marginTop: 12 }}>
          已完成安全卸载：移除了 {lastUninstallReport.removedPaths.length} 项受管路径，完整保留{" "}
          {lastUninstallReport.preservedUserData.length} 项用户个人数据目录。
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
    scan,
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
      .catch(() => {
        // Non-desktop or test environment without native webview drag-drop.
      });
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
          <div>
            <h2 className="card-title">安装或更新 Codex 便携版（支持本地导入与自动重新汉化）</h2>
            <p className="brand-sub mt-xxs">
              当前系统：{scan?.os ?? "-"} / {scan?.arch ?? "-"} · 所有安装包在写入前都会校验 SHA-256 与启动完整性，采用两代目录安全切换，即使升级中途中断也可自动恢复。
            </p>
          </div>
        </div>
      )}

      {privacyMode ? (
        <p className="brand-sub mb-sm">
          隐私模式已开启：关闭隐私模式后可编辑压缩包路径与安装目录并导入。
        </p>
      ) : isTauriRuntime() ? (
        <div className={`dropzone-box ${dragOver ? "active" : ""}`} role="note">
          {dragOver
            ? "松开鼠标即可填入本地 .zip / .msix 安装包路径"
            : "支持直接将本地 Codex .zip / .msix 安装包拖入窗口自动填入路径，或在下方手动粘贴路径"}
        </div>
      ) : null}
      <div className="form-grid">
        <div className="field">
          <label htmlFor={`${uid}-archive-path`}>本地 Codex 安装包路径（.zip / .msix）</label>
          <input
            id={`${uid}-archive-path`}
            value={privacyMode ? "***" : archivePath}
            onChange={(e) => setArchivePath(e.target.value)}
            disabled={privacyMode || busyAction}
            placeholder="例如：D:\Downloads\codex-portable.zip 或 Codex.msix"
          />
        </div>
        <div className="field">
          <label htmlFor={`${uid}-dest-root`}>目标安装目录（留空则使用默认便携目录）</label>
          <input
            id={`${uid}-dest-root`}
            value={privacyMode ? "***" : destRoot}
            onChange={(e) => setDestRoot(e.target.value)}
            disabled={privacyMode || busyAction}
            placeholder="默认保存到本机可写便携目录"
          />
        </div>
      </div>

      <div className="field" style={{ marginBottom: 12 }}>
        <label htmlFor={`${uid}-expected-sha`}>预期 SHA-256 校验值（可选；填写后若不一致将直接拒绝导入）</label>
        <input
          id={`${uid}-expected-sha`}
          className="mono"
          value={expectedSha256}
          onChange={(e) => setExpectedSha256(e.target.value)}
          disabled={busyAction}
          placeholder="64 位十六进制 SHA-256 摘要（可留空）"
        />
      </div>

      <div style={{ display: "flex", flexDirection: "column", gap: 8, marginBottom: 12 }}>
        <label className="checkbox-row">
          <input
            type="checkbox"
            checked={autoRelocalize}
            disabled={busyAction}
            onChange={(e) => setAutoRelocalize(e.target.checked)}
          />
          <span>安装或升级完成后自动重新应用中文汉化（若新版本暂不兼容则自动跳过，不影响正常使用）</span>
        </label>
        <label className="checkbox-row">
          <input
            type="checkbox"
            checked={acceptUnverifiedUpgrade}
            disabled={busyAction}
            onChange={(e) => setAcceptUnverifiedUpgrade(e.target.checked)}
          />
          <span>若新版本未通过官方签名校验，仍将其登记为新的本地基准版本</span>
        </label>
      </div>

      <BusyButton
        busyKey="ImportCodexArchive"
        className="btn btn-primary"
        disabled={busyAction || !archivePath.trim() || privacyMode || !handleImportCodexArchive}
        onAction={() => handleImportCodexArchive?.()}
      >
        {busyAction ? "正在校验并安装…" : "导入并安装 / 更新 Codex 便携版"}
      </BusyButton>

      {lastInstallResult && (
        <div className="banner" data-level="info" style={{ marginTop: 12 }}>
          <strong>{maskSensitive(lastInstallResult.relocalizeDetail, privacyMode)}</strong>
          <div className="mono" style={{ marginTop: 6 }}>
            已检测版本：{lastInstallResult.detectedVersion} ｜ 汉化同步状态：
            {lastInstallResult.relocalizeStatus} ｜ 安装目录：
            {maskUrlOrPathField(lastInstallResult.installRoot, privacyMode)}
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
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
      <InstallerCatalogSection privacyMode={privacyMode} lifecycle={lifecycle} />
      <DeepCleanSection privacyMode={privacyMode} lifecycle={lifecycle} />
      <ManagedUninstallSection privacyMode={privacyMode} lifecycle={lifecycle} />
      <CodexArchiveImportSection privacyMode={privacyMode} lifecycle={lifecycle} />
      <details className="details-box">
        <summary>三大桌面客户端环境与安全边界说明</summary>
        <ul className="meta-list">
          <li>
            • <strong>Codex Desktop</strong>：在 Windows 上优先使用本地便携目录运行，避开微软商店权限限制与自动更新覆盖问题。
          </li>
          <li>
            • <strong>Claude Desktop</strong>：自动识别官方安装版与微软商店版目录结构，修改文件前会提醒退出 Claude.exe 与 cowork-svc.exe。
          </li>
          <li>
            • <strong>Antigravity Desktop</strong>：完整保留独立资源文件与符号链接，不改动主程序，汉化或还原后自动清理旧缓存。
          </li>
        </ul>
      </details>
    </div>
  );
}
