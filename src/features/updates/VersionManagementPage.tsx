import { useMemo, useState } from "react";
import { useFlavor } from "../../app/FlavorContext";
import { BusyButton } from "../../shared/BusyButton";
import { formatBytes } from "../../shared/format";
import { maskSensitive } from "../../shared/privacy";
import { FileTextIcon, RefreshIcon } from "../../ui/Icons";
import { Select } from "../../ui/Select";
import {
  buildVersionDownloadSources,
  downloadSourceLabel,
  type DownloadSourceProfile,
} from "../lifecycle/catalogSources";
import { CustomSourceForm } from "../lifecycle/CustomSourceForm";
import type { LifecycleController } from "../lifecycle/useLifecycle";
import type { ManagerUpdateController } from "./useManagerUpdate";

export interface VersionManagementPageProps {
  privacyMode: boolean;
  lifecycle: LifecycleController;
  managerUpdate: ManagerUpdateController;
}

function ExternalLinkIcon() {
  return (
    <svg
      width={14}
      height={14}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" />
      <polyline points="15 3 21 3 21 9" />
      <line x1="10" y1="14" x2="21" y2="3" />
    </svg>
  );
}

function ChevronIcon({ expanded }: { expanded: boolean }) {
  return (
    <svg
      width={14}
      height={14}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.9"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      style={{
        transform: expanded ? "rotate(180deg)" : "rotate(0deg)",
        transition: "transform 140ms ease",
      }}
    >
      <polyline points="6 9 12 15 18 9" />
    </svg>
  );
}

export function VersionManagementPage({
  privacyMode,
  lifecycle,
  managerUpdate,
}: VersionManagementPageProps) {
  const { flavor } = useFlavor();
  const appName = flavor?.branding?.appName || "CCA-App-Manager";

  const [addingCustomSource, setAddingCustomSource] = useState(false);
  const [showCustomManagerUrl, setShowCustomManagerUrl] = useState(false);
  const [notesExpanded, setNotesExpanded] = useState(true);

  const allSources = lifecycle.allDownloadSources ?? [];
  const versionSources = useMemo(() => buildVersionDownloadSources(allSources), [allSources]);
  const activeSource = lifecycle.activeDownloadSource;

  const selectedSourceId = useMemo(() => {
    if (activeSource && versionSources.some((src) => src.id === activeSource.id)) {
      return activeSource.id;
    }
    const effectiveMirror = managerUpdate.route.mirrorPrefix;
    const match = versionSources.find((src) => (src.mirrorPrefix ?? null) === effectiveMirror);
    return match?.id ?? versionSources[0]?.id ?? "";
  }, [activeSource, managerUpdate.route.mirrorPrefix, versionSources]);

  const selectedSourceProfile: DownloadSourceProfile | undefined = versionSources.find(
    (src) => src.id === selectedSourceId,
  );

  const latestVersionDisplay = managerUpdate.checking
    ? "检测中…"
    : managerUpdate.report
      ? `v${managerUpdate.report.latestVersion}`
      : "未检查";

  const publishedDate = managerUpdate.report?.publishedAt
    ? (() => {
        const d = new Date(managerUpdate.report.publishedAt);
        return Number.isFinite(d.valueOf())
          ? d.toLocaleString("zh-CN")
          : managerUpdate.report.publishedAt;
      })()
    : null;

  const canCheck = Boolean(managerUpdate.versionInfo && managerUpdate.effectiveUpdateUrl);
  const revealOnly = managerUpdate.downloaded?.fileName.toLowerCase().endsWith(".appimage");

  return (
    <div className="version-mgmt-page" aria-label="版本管理">
      {/* 1. Unified Top Card: Download Source + Manager Update Address + Auto-check + Check Update */}
      <section className="card card-compact version-source-card" aria-label="切换下载源与管理器更新">
        <div className="version-source-header">
          <div className="version-source-copy">
            <h2 className="card-title">切换下载源</h2>
            <p className="inline-tip m-0">
              GitHub 版本信息通过官方 API 直连查询。安装包与校验清单可使用所选第三方镜像。自定义更新清单直连。
            </p>
          </div>
          <div className="version-source-controls">
            <Select
              ariaLabel="选择下载源"
              size="sm"
              className="version-source-select"
              value={selectedSourceId}
              disabled={lifecycle.busyAction || managerUpdate.checking || managerUpdate.downloading}
              options={versionSources.map((src, index) => ({
                value: src.id,
                label: downloadSourceLabel(src, privacyMode, index),
              }))}
              onChange={(next) => lifecycle.selectDownloadSource(next)}
            />
            <button
              type="button"
              className="btn btn-primary btn-sm"
              disabled={privacyMode || lifecycle.busyAction}
              title={privacyMode ? "关闭隐私遮罩后可添加自定义下载源" : undefined}
              onClick={() => setAddingCustomSource((prev) => !prev)}
            >
              {addingCustomSource ? "收起表单" : "添加自定义源"}
            </button>
            {selectedSourceProfile?.kind === "custom" && (
              <button
                type="button"
                className="btn btn-text"
                disabled={privacyMode || lifecycle.busyAction}
                onClick={() => lifecycle.removeCustomDownloadSource(selectedSourceProfile.id)}
              >
                删除此源
              </button>
            )}
          </div>
        </div>

        <CustomSourceForm
          open={addingCustomSource && !privacyMode}
          busy={lifecycle.busyAction}
          baseSource={versionSources[0] ?? allSources[0]}
          defaultMode="mirror-proxy"
          onSave={(profile) => {
            lifecycle.addCustomDownloadSource(profile);
            setAddingCustomSource(false);
          }}
          onCancel={() => setAddingCustomSource(false)}
        />

        <div className="version-url-bar divider-top-tight">
          <div className="row-between">
            <div className="row-wrap">
              <span className="inline-tip">
                管理器更新地址：
                <span className="mono">
                  {!canCheck ? "未配置" : privacyMode ? "https://***" : managerUpdate.effectiveUpdateUrl}
                </span>
              </span>
              {managerUpdate.route.routeLabel && (
                <span className="status-badge status-missing">
                  安装包线路：{managerUpdate.route.routeLabel}
                </span>
              )}
            </div>
            <button
              type="button"
              className="btn-link-inline"
              disabled={privacyMode || !managerUpdate.versionInfo}
              onClick={() => setShowCustomManagerUrl((prev) => !prev)}
            >
              {showCustomManagerUrl ? "收起地址设置" : "自定义更新地址"}
            </button>
          </div>

          {showCustomManagerUrl && !privacyMode && (
            <div className="version-custom-url-row">
              <label className="field">
                <span className="pack-field-head">
                  <span>管理器更新地址（支持 GitHub 仓库/Releases 或自定义 HTTPS JSON 清单）</span>
                  {managerUpdate.isCustomUrl && (
                    <button
                      type="button"
                      className="btn-link-inline"
                      onClick={() => managerUpdate.resetUpdateUrl()}
                    >
                      恢复默认地址
                    </button>
                  )}
                </span>
                <input
                  type="url"
                  className="input verify-input-sm"
                  value={managerUpdate.customUpdateUrl}
                  placeholder={managerUpdate.defaultUpdateUrl}
                  spellCheck={false}
                  autoComplete="off"
                  onChange={(e) => managerUpdate.setCustomUpdateUrl(e.target.value)}
                />
              </label>
            </div>
          )}
        </div>

        <div className="version-manager-bar divider-top-tight">
          <div className="version-manager-left">
            <div className="version-manager-meta">
              <span className="version-version-pill">
                <span className="version-version-label">当前版本</span>
                <strong className="mono">{managerUpdate.currentVersion ? `v${managerUpdate.currentVersion}` : "未读取"}</strong>
              </span>
              <span className="version-version-pill">
                <span className="version-version-label">最新版本</span>
                <strong className={managerUpdate.report ? "mono" : ""}>
                  {latestVersionDisplay}
                </strong>
              </span>
              {managerUpdate.report && (
                <span
                  className={`status-badge ${managerUpdate.report.hasUpdate ? "status-warn" : "status-ok"}`}
                >
                  {managerUpdate.report.hasUpdate ? "发现新版本" : "已是最新"}
                </span>
              )}
            </div>

            <div className="version-auto-inline">
              <label className="version-switch-row">
                <span className="version-switch-label">启动时自动检查更新</span>
                <input
                  type="checkbox"
                  role="switch"
                  aria-label="启动时自动检查更新"
                  disabled={!canCheck}
                  checked={managerUpdate.autoCheck}
                  onChange={(e) => managerUpdate.setAutoCheck(e.currentTarget.checked)}
                />
              </label>
              <span className="inline-tip">
                开启后，启动 {appName} 时将按所选下载源自动检查新版本并提醒，不会未经确认自动安装。
              </span>
            </div>
          </div>

          <div className="version-manager-actions">
            <BusyButton
              busyKey="manager:CheckUpdate"
              className="btn btn-primary btn-sm"
              disabled={!canCheck || managerUpdate.checking || managerUpdate.downloading}
              onAction={() => managerUpdate.checkForUpdate()}
            >
              <RefreshIcon size={13} />
              <span>{managerUpdate.checking ? "检查中…" : "检查更新"}</span>
            </BusyButton>
            <button
              type="button"
              className="btn btn-sm"
              disabled={!managerUpdate.canOpenPage}
              onClick={() => void managerUpdate.openReleasePage()}
            >
              <ExternalLinkIcon />
              <span>打开发行页</span>
            </button>
          </div>
        </div>

        {managerUpdate.error && (
          <p className="inline-tip version-error-text mt-xs mb-0" role="alert">
            {privacyMode ? "检查管理器更新失败。" : managerUpdate.error}
          </p>
        )}

        {managerUpdate.report?.hasUpdate && (
          <div className="version-download-bar divider-top-tight">
            {managerUpdate.downloaded ? (
              <div className="row-between">
                <div className="row-wrap">
                  <span className="inline-tip">
                    已校验：<span className="mono">{privacyMode ? "已隐藏" : managerUpdate.downloaded.fileName}</span>
                  </span>
                  <span className="status-badge status-ok">SHA-256 通过</span>
                </div>
                <div className="row-wrap">
                  {!revealOnly && <BusyButton
                    busyKey="manager:LaunchInstaller"
                    className="btn btn-primary btn-sm"
                    onAction={() => managerUpdate.launchDownloadedInstaller()}
                  >
                    启动安装程序并退出
                  </BusyButton>}
                  <button
                    type="button"
                    className={revealOnly ? "btn btn-primary btn-sm" : "btn btn-sm"}
                    onClick={() => void managerUpdate.revealDownloadedInstaller()}
                  >
                    打开所在目录
                  </button>
                </div>
              </div>
            ) : managerUpdate.report.asset?.sha256 ? (
              <div className="row-between">
                <div className="row-wrap">
                  <span className="inline-tip mono">{privacyMode ? "已隐藏" : managerUpdate.report.asset.fileName}</span>
                  <span className="inline-tip">
                    {formatBytes(managerUpdate.report.asset.sizeBytes)}
                  </span>
                </div>
                <BusyButton
                  busyKey="manager:DownloadUpdate"
                  className="btn btn-primary btn-sm"
                  disabled={managerUpdate.downloading || managerUpdate.checking}
                  onAction={() => managerUpdate.downloadUpdate()}
                >
                  {managerUpdate.downloading ? "正在下载并校验…" : "下载并校验安装包"}
                </BusyButton>
              </div>
            ) : (
              <p className="inline-tip m-0">
                当前版本未匹配到带 SHA-256 摘要的本机安装包，请点击「打开发行页」手动下载。
              </p>
            )}
          </div>
        )}
      </section>

      {/* 2. Expanded Collapsible Release Notes Card (fills remaining viewport, scrolls internally) */}
      <section
        className={`card card-compact version-notes-card ${notesExpanded ? "version-notes-card--expanded" : ""}`}
        aria-label="软件更新说明"
      >
        <div className="row-between version-notes-header">
          <h3 className="card-title version-notes-title">
            <FileTextIcon size={15} />
            <span>软件更新说明</span>
          </h3>
          <button
            type="button"
            className="btn btn-text version-collapse-btn"
            aria-expanded={notesExpanded}
            onClick={() => setNotesExpanded((prev) => !prev)}
          >
            <span>{notesExpanded ? "收起" : "展开"}</span>
            <ChevronIcon expanded={notesExpanded} />
          </button>
        </div>

        {notesExpanded && (
          <div className="version-notes-body divider-top-tight">
            <div
              className="version-notes-scroll"
              role="region"
              aria-label="软件更新说明正文"
              tabIndex={0}
            >
              {managerUpdate.report ? (
                <div className="stack-xs">
                  <div className="row-wrap inline-tip">
                    <strong className="mono">v{managerUpdate.report.latestVersion}</strong>
                    {managerUpdate.report.releaseName && (
                      <span>· {maskSensitive(managerUpdate.report.releaseName, privacyMode)}</span>
                    )}
                    {publishedDate && <span>· 发布于 {publishedDate}</span>}
                  </div>
                  {managerUpdate.report.releaseNotes ? (
                    <pre className="version-notes-pre">{maskSensitive(managerUpdate.report.releaseNotes, privacyMode)}</pre>
                  ) : (
                    <p className="inline-tip m-0">该版本未附带详细发布说明。</p>
                  )}
                </div>
              ) : (
                <p className="inline-tip m-0">检查软件更新后，将显示最新版本的更新说明。</p>
              )}
            </div>

            <div className="version-notes-footer divider-top-tight">
              <button
                type="button"
                className="btn-link-inline version-external-link"
                disabled={!managerUpdate.canOpenPage}
                onClick={() => void managerUpdate.openReleasePage()}
              >
                <span>查看完整发布说明</span>
                <ExternalLinkIcon />
              </button>
            </div>
          </div>
        )}
      </section>
    </div>
  );
}
