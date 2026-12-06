import { BusyButton } from "../../shared/BusyButton";
import { UninstallTier } from "../../shared/ipc";
import { resolveFailure } from "../../shared/errorCopy";
import { maskSensitive, maskUrlOrPathField } from "../../shared/privacy";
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

export function InstallationPage({ privacyMode, lifecycle }: InstallationPageProps) {
  const {
    scan,
    managedInstalls,
    busyAction,
    archivePath,
    setArchivePath,
    destRoot,
    setDestRoot,
    expectedSha256,
    setExpectedSha256,
    autoRelocalize,
    setAutoRelocalize,
    acceptUnverifiedUpgrade,
    setAcceptUnverifiedUpgrade,
    lastInstallResult,
    selectedUninstallId,
    uninstallSelection,
    uninstallPlan,
    uninstallPreviewError,
    uninstallPreviewLoading,
    canConfirmUninstall,
    lastUninstallReport,
    handleImportCodexArchive,
    handlePreviewUninstall,
    handleToggleL4Confirm,
    handleExecuteUninstall,
  } = lifecycle;

  return (
    <div style={{ display: "grid", gap: 14 }}>
      <section className="card">
        <h2 className="card-title">安装或更新 Codex 便携版（支持离线导入与自动汉化交接）</h2>
        <p className="brand-sub" style={{ marginBottom: 12 }}>
          当前系统：{scan?.os ?? "-"} / {scan?.arch ?? "-"} · 所有安装包在写入前都会校验 SHA-256 与启动完整性，采用两代目录切换保护，升级中断可自动恢复。
        </p>

        <div className="form-grid">
          <div className="field">
            <label>本地 Codex 便携压缩包路径（.zip）</label>
            <input
              value={privacyMode ? "***" : archivePath}
              onChange={(e) => setArchivePath(e.target.value)}
              disabled={privacyMode || busyAction}
              placeholder="例如：D:\Downloads\codex-portable.zip"
            />
          </div>
          <div className="field">
            <label>目标安装目录（留空则使用默认受管便携目录）</label>
            <input
              value={privacyMode ? "***" : destRoot}
              onChange={(e) => setDestRoot(e.target.value)}
              disabled={privacyMode || busyAction}
              placeholder="默认位于本机受管可写目录下"
            />
          </div>
        </div>

        <div className="field" style={{ marginBottom: 10 }}>
          <label>预期 SHA-256 校验值（可选；填写后若不一致将直接拒绝导入）</label>
          <input
            value={expectedSha256}
            onChange={(e) => setExpectedSha256(e.target.value)}
            disabled={busyAction}
            placeholder="64 位十六进制 SHA-256 摘要（可留空）"
          />
        </div>

        <div style={{ display: "flex", flexWrap: "wrap", gap: 16, marginBottom: 12 }}>
          <label style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <input
              type="checkbox"
              checked={autoRelocalize}
              disabled={busyAction}
              onChange={(e) => setAutoRelocalize(e.target.checked)}
            />
            安装或升级完成后自动衔接汉化（新版本不兼容时自动跳过，不破坏可用客户端）
          </label>
          <label style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <input
              type="checkbox"
              checked={acceptUnverifiedUpgrade}
              disabled={busyAction}
              onChange={(e) => setAcceptUnverifiedUpgrade(e.target.checked)}
            />
            若新版本未通过官方签名校验，确认将其登记为新的本地初始基线
          </label>
        </div>

        <BusyButton busyKey="ImportCodexArchive"
          className="btn btn-primary"
          disabled={busyAction || !archivePath.trim() || privacyMode}
          onAction={() => handleImportCodexArchive()}
        >
          {busyAction ? "正在校验并安装…" : "导入并安装 / 更新 Codex 便携版"}
        </BusyButton>

        {lastInstallResult && (
          <div className="banner" style={{ marginTop: 12 }}>
            <strong>{maskSensitive(lastInstallResult.relocalizeDetail, privacyMode)}</strong>
            <div className="mono" style={{ marginTop: 6 }}>
              已检测版本：{lastInstallResult.detectedVersion} ｜ 交接状态：
              {lastInstallResult.relocalizeStatus} ｜ 安装目录：
              {maskUrlOrPathField(lastInstallResult.installRoot, privacyMode)}
            </div>
          </div>
        )}
      </section>

      <section className="card">
        <h2 className="card-title">本工具纳管的应用与安全分级卸载（L1–L4）</h2>
        <p className="brand-sub" style={{ marginBottom: 12 }}>
          仅对由本工具安装或纳管的目录提供卸载操作，绝不擅自删除外部应用；默认仅清理应用本体（L1）与本工具备份状态（L2），完整保留你的个人配置与聊天记录（L4）。
        </p>

        {managedInstalls.length === 0 ? (
          <p className="brand-sub">当前暂无本工具纳管的安装记录。通过上方导入安装包后，将自动出现在此列表中。</p>
        ) : (
          <ul className="meta-list">
            {managedInstalls.map((rec) => (
              <li
                key={rec.installId}
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  alignItems: "center",
                  gap: 12,
                  padding: "8px 0",
                }}
              >
                <div>
                  <strong>
                    {rec.appId} ({rec.version})
                  </strong>{" "}
                  <span className="mono">
                    [{rec.installMethod}] · {maskUrlOrPathField(rec.installRoot, privacyMode)}
                  </span>
                </div>
                <BusyButton busyKey={"PreviewUninstall:" + rec.installId}
                  className="btn"
                  disabled={busyAction}
                  onAction={() => handlePreviewUninstall(rec.installId)}
                >
                  预览卸载清单
                </BusyButton>
              </li>
            ))}
          </ul>
        )}

        {uninstallPreviewLoading && (
          <div className="banner" style={{ marginTop: 12 }}>
            正在生成最新卸载预览清单，旧预览已失效…
          </div>
        )}

        {selectedUninstallId && !uninstallPreviewLoading && (
          <div className="banner" style={{ marginTop: 12 }}>
            {uninstallPlan?.resumingInterruptedTx && (
              <div style={{ marginBottom: 8 }}>
                <strong>
                  检测到上次卸载在完成前中断，已载入持久化原卸载计划（清理层级已锁定为原事务范围，确认后将继续完成收尾）。
                </strong>
              </div>
            )}

            {uninstallPlan ? (
              <strong>
                {uninstallPlan.resumingInterruptedTx ? "待恢复卸载计划" : "卸载预览"}：
                {uninstallPlan.appId} {uninstallPlan.version}（预计释放{" "}
                {formatBytes(uninstallPlan.totalRemoveBytes)}）
              </strong>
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

            <div style={{ display: "flex", flexWrap: "wrap", gap: 14, marginTop: 10 }}>
              <label style={{ display: "flex", alignItems: "center", gap: 6 }}>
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
                清理 L2 工具备份与事务状态
              </label>
              <label style={{ display: "flex", alignItems: "center", gap: 6 }}>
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
                清理 L3 缓存目录
              </label>
              <label style={{ display: "flex", alignItems: "center", gap: 6 }}>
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
                一并删除 L4 个人配置与聊天记录（默认不勾选）
              </label>
            </div>

            {uninstallPlan && (
              <>
                <ul className="meta-list" style={{ marginTop: 10 }}>
                  {uninstallPlan.items.map((item) => (
                    <li key={`${item.tier}-${item.path}`} className="mono">
                      [{item.willRemove ? "将移除" : "将保留"}] {TIER_LABELS[item.tier]} —{" "}
                      {maskUrlOrPathField(item.path, privacyMode)}（{formatBytes(item.bytes)}）
                    </li>
                  ))}
                </ul>

                {uninstallSelection.includeL4UserData && (
                  <label style={{ display: "flex", alignItems: "center", gap: 6, marginTop: 10 }}>
                    <input
                      type="checkbox"
                      checked={uninstallSelection.confirmL4DataLoss}
                      disabled={busyAction}
                      onChange={(e) => handleToggleL4Confirm(e.target.checked)}
                    />
                    我已确认：删除上述 L4 个人配置与历史聊天记录后无法恢复
                  </label>
                )}
              </>
            )}

            <div style={{ marginTop: 10 }}>
              <BusyButton busyKey="ExecuteUninstall"
                className="btn btn-primary"
                disabled={!canConfirmUninstall}
                onAction={() => handleExecuteUninstall()}
              >
                {busyAction
                  ? "正在执行安全卸载…"
                  : uninstallPlan?.resumingInterruptedTx
                    ? "继续完成上次卸载"
                    : "确认执行卸载"}
              </BusyButton>
            </div>
          </div>
        )}

        {lastUninstallReport && (
          <div className="banner" style={{ marginTop: 12 }}>
            已完成安全卸载：移除了 {lastUninstallReport.removedPaths.length} 项受管路径，完整保留{" "}
            {lastUninstallReport.preservedUserData.length} 项用户个人数据目录。
          </div>
        )}
      </section>

      <section className="card">
        <h2 className="card-title">三大桌面客户端环境说明</h2>
        <ul className="meta-list" style={{ marginTop: 8 }}>
          <li>
            • <strong>Codex Desktop</strong>：在 Windows 上优先使用受管便携目录运行，避开微软商店权限限制与自动更新覆盖问题。
          </li>
          <li>
            • <strong>Claude Desktop</strong>：自动识别官方安装包与商店版目录结构，修改文件前提醒退出 Claude.exe 与 cowork-svc.exe。
          </li>
          <li>
            • <strong>Antigravity Desktop</strong>：保留外置解包文件与符号链接，不改动主程序，汉化或还原后自动清理旧缓存。
          </li>
        </ul>
      </section>
    </div>
  );
}
