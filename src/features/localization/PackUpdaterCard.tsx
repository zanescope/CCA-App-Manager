import { memo, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import type { LocalizationController } from "./useLocalization";

export interface PackUpdaterCardProps {
  privacyMode: boolean;
  actions: Pick<
    LocalizationController,
    "activePacks" | "handleRefreshActivePacks" | "handleSyncRemotePacks" | "handleClearOverridePacks"
  >;
  defaultExpanded?: boolean;
}

export const PackUpdaterCard = memo(function PackUpdaterCard({
  privacyMode,
  actions,
  defaultExpanded = false,
}: PackUpdaterCardProps) {
  const [showPackUpdater, setShowPackUpdater] = useState(defaultExpanded);
  const [manifestUrlInput, setManifestUrlInput] = useState("");
  const [manifestShaInput, setManifestShaInput] = useState("");
  const { activePacks, handleRefreshActivePacks, handleSyncRemotePacks, handleClearOverridePacks } = actions;
  const overrideCount = activePacks?.filter((p) => p.sourceKind === "verified-override").length ?? 0;

  return (
    <section className="card" aria-label="词库版本与 SHA-256 远程热更新">
      <div className={`card-header ${showPackUpdater ? "" : "card-header-tight"}`}>
        <div>
          <div className="row-wrap">
            <h3 className="card-title">离线词库与 SHA-256 远程热更新</h3>
            <span className={`status-badge ${overrideCount > 0 ? "status-accent" : "status-missing"}`}>
              {activePacks && activePacks.length > 0
                ? overrideCount > 0
                  ? `已启用 ${overrideCount} 份远程词库`
                  : `内置离线基线 · ${activePacks.length} 个应用`
                : "内置离线基线"}
            </span>
          </div>
          <p className="brand-sub mt-xxs">
            默认使用内置离线词库；仅在手动点击时通过 HTTPS 下载，并校验 64 位 SHA-256 摘要。
          </p>
        </div>
        <div className="card-actions">
          <BusyButton
            busyKey="packs:Refresh"
            className="btn btn-sm"
            onAction={async () => {
              setShowPackUpdater(true);
              await handleRefreshActivePacks();
            }}
          >
            检查词库状态
          </BusyButton>
          {showPackUpdater && !defaultExpanded && (
            <button type="button" className="btn btn-ghost btn-sm" onClick={() => setShowPackUpdater(false)}>
              收起
            </button>
          )}
        </div>
      </div>
      {showPackUpdater && (
        <div className="divider-top stack-sm">
          {activePacks && activePacks.length > 0 && (
            <ul className="meta-list">
              {activePacks.map((p) => (
                <li key={`${p.app}-${p.locale}`}>
                  <strong>{p.app}</strong>（{p.locale}）：v{p.packVersion} ·{" "}
                  <span className={`status-badge ${p.sourceKind === "verified-override" ? "status-accent" : "status-missing"}`}>
                    {p.sourceKind === "verified-override" ? "远程已校验覆盖" : "内置离线基线"}
                  </span>{" "}
                  · {p.entryCount} 条 · <span className="mono">{p.sha256.slice(0, 12)}…</span>
                </li>
              ))}
            </ul>
          )}
          <div className="note-box mt-0">
            仅在点击下方按钮时发起 HTTPS 请求；写入前会先核对清单的 64 位 SHA-256 校验值，并对每个词库包完成哈希与完整性检查后再安全替换。
          </div>
          {privacyMode && (
            <p className="brand-sub m-0">
              隐私模式已开启：关闭隐私模式后可填写远程词库清单地址并触发同步。
            </p>
          )}
          <div className="form-grid mb-0">
            <label className="field">
              清单 HTTPS 地址（manifest.json）：
              <input
                type="url"
                className="input"
                value={privacyMode ? "https://***" : manifestUrlInput}
                disabled={privacyMode}
                placeholder="https://example.com/i18n-packs/manifest.json"
                onChange={(e) => setManifestUrlInput(e.target.value)}
              />
            </label>
            <label className="field">
              清单预期 SHA-256 校验值（64 位十六进制）：
              <input
                type="text"
                className="input mono"
                value={manifestShaInput}
                disabled={privacyMode}
                placeholder="请输入 64 位十六进制 SHA-256 校验值"
                onChange={(e) => setManifestShaInput(e.target.value)}
              />
            </label>
          </div>
          <div className="card-actions mt-xxs">
            <BusyButton
              busyKey="packs:SyncRemote"
              className="btn btn-primary btn-sm"
              disabled={privacyMode || !manifestUrlInput.trim() || !manifestShaInput.trim()}
              onAction={() => handleSyncRemotePacks(manifestUrlInput.trim(), manifestShaInput.trim())}
            >
              下载并核验词库
            </BusyButton>
            <BusyButton
              busyKey="packs:ClearOverride"
              className="btn btn-sm"
              onAction={() => handleClearOverridePacks()}
            >
              恢复内置离线词库
            </BusyButton>
          </div>
        </div>
      )}
    </section>
  );
});
