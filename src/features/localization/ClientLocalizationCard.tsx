import { useEffect, useState, type RefObject } from "react";
import { useFlavor } from "../../app/FlavorContext";
import { BusyButton } from "../../shared/BusyButton";
import type { AllAppsScanReport } from "../../shared/ipc";
import { maskUrlOrPathField } from "../../shared/privacy";
import { useCopyFeedback } from "../../shared/useCopyFeedback";
import { CheckIcon, ChevronDownIcon, CopyIcon, DownloadIcon, RefreshIcon, ShieldIcon } from "../../ui/Icons";
import type { LifecycleController } from "../lifecycle/useLifecycle";
import { ClientExtensionsBlock } from "./ClientExtensionsBlock";
import { formatInstallKind, needsPortableCopy, type ClientKey } from "./clientMetadata";
import type { LocalizationController } from "./useLocalization";

export interface ClientLocalizationHeaderProps {
  client: ClientKey;
  scan: AllAppsScanReport | null;
  privacyMode: boolean;
  actions: LocalizationController;
  lifecycle?: LifecycleController;
  handleCodexPortableClone: (sourceRoot: string | null) => Promise<void>;
  handleClaudePortableClone?: (sourceRoot: string | null) => Promise<void>;
  codexHeadingRef?: RefObject<HTMLHeadingElement | null>;
  /** When true, hide client-specific extras so Scheme V can place them in Tier 2/3 */
  headerOnly?: boolean;
}

export function ClientLocalizationCard({
  client,
  scan,
  privacyMode,
  actions,
  lifecycle,
  handleCodexPortableClone,
  handleClaudePortableClone,
  codexHeadingRef,
  headerOnly = false,
}: ClientLocalizationHeaderProps) {
  const { flavor } = useFlavor();
  const isCommunityFlavor = !flavor || flavor.flavorId?.toLowerCase() === "community";
  const [pathsOpen, setPathsOpen] = useState(false);
  const { copiedKey: copiedField, copy: copyField, clear: clearCopied } = useCopyFeedback<"root" | "asar">();

  useEffect(() => {
    setPathsOpen(false);
    clearCopied();
  }, [client, clearCopied]);

  const {
    asarPreview,
    handleInspectAsar,
    handleBackup,
    handleRestore,
    handleLocalizeCodex,
    handleOneClickLocalizeMsixCodex,
    handleLocalizeClaude,
    handleOneClickLocalizeMsixClaude,
    handleLocalizeAntigravity,
    handleLaunchCodexPortable,
  } = actions;

  const isCodex = client === "codex";
  const isClaude = client === "claude";
  const isAg = client === "antigravity";

  const detected = isCodex
    ? Boolean(scan?.codex.detected)
    : isClaude
      ? Boolean(scan?.claude.detected)
      : Boolean(scan?.antigravity.detected);

  const installKind = isCodex
    ? scan?.codex.installKind
    : isClaude
      ? scan?.claude.installKind
      : scan?.antigravity.installKind;

  const installRoot = isCodex
    ? (scan?.codex.installRoot ?? null)
    : isClaude
      ? (scan?.claude.installRoot ?? null)
      : (scan?.antigravity.installRoot ?? null);

  const asarPath = isCodex
    ? (scan?.codex.asarPath ?? null)
    : isClaude
      ? (scan?.claude.frontendAsarPath ?? scan?.claude.appAsarPath ?? null)
      : (scan?.antigravity.asarPath ?? null);

  const hasBackup = isCodex
    ? Boolean(scan?.codex.hasBackup)
    : isClaude
      ? Boolean(scan?.claude.hasBackup)
      : Boolean(scan?.antigravity.hasBackup);

  const localVersion = isCodex
    ? (scan?.codex.appVersion ?? null)
    : isClaude
      ? (scan?.claude.appVersion ?? null)
      : (scan?.antigravity.appVersion ?? null);

  const updateInfo = lifecycle?.clientUpdates?.byClient?.[client] ?? null;

  const title = isCodex
    ? "Codex Desktop / CLI"
    : isClaude
      ? "Claude Desktop / Code"
      : "Antigravity Desktop";

  const glyph = isCodex ? "CX" : isClaude ? "CL" : "AG";
  const maskedRoot = maskUrlOrPathField(installRoot, privacyMode);
  const maskedAsar = maskUrlOrPathField(asarPath, privacyMode);
  const previewMatchesClient = Boolean(asarPreview && asarPath && asarPreview.path === asarPath);

  const backupLabel = scan?.backupCheckPending && detected
    ? "校验中"
    : hasBackup
      ? "备份已就绪"
      : "暂无备份";
  const showPortableHint = needsPortableCopy(client, scan);
  const portableHintText =
    isClaude && !isCommunityFlavor && flavor?.clientPortal?.clients?.claude
      ? "微软商店（MSIX）目录受系统只读保护，无法原地修改；直接点击「一键汉化」将自动创建可写便携副本并完成汉化，随后即可安装进程内入口。"
      : "微软商店（MSIX）目录受系统只读保护，无法原地修改；直接点击「一键汉化」将自动创建可写便携副本并完成汉化（原商店版不受影响）。";

  return (
    <section className="card card-compact">
      <div className="client-hero-row">
        <div className="client-hero-identity">
          <div className={`client-emblem ${client} ${detected ? "" : "dimmed"}`} aria-hidden="true">
            {glyph}
          </div>
          <div className="min-w-0">
            <div className="row-wrap">
              <h2
                className="card-title"
                tabIndex={isCodex ? -1 : undefined}
                ref={isCodex ? codexHeadingRef : undefined}
              >
                {title}
              </h2>
              <span
                className={`status-badge ${detected ? "status-ok" : "status-missing"}`}
                title={detected && installKind ? `安装类型：${installKind}` : undefined}
              >
                {detected ? formatInstallKind(installKind) : "未检测到"}
              </span>
              {detected && localVersion && (
                <span className="status-badge status-missing mono" title={`当前已安装版本：v${localVersion}`}>
                  v{localVersion}
                </span>
              )}
              {updateInfo?.status === "update-available" && updateInfo.latestVersion && (
                <span className="status-badge status-warn">
                  发现新版本 v{updateInfo.latestVersion}
                </span>
              )}
              {updateInfo?.status === "up-to-date" && (
                <span className="status-badge status-ok">已是最新</span>
              )}
            </div>
            <div className="client-hero-sub">
              {isCodex && (
                <>
                  <span>Codex CLI：{scan?.codex.cliDetected ? "已就绪" : "未检测到"}</span>
                  <span>·</span>
                  <span>{backupLabel}</span>
                </>
              )}
              {isClaude && (
                <>
                  <span>Claude Code：{scan?.claude.cliDetected ? "已就绪" : "未检测到"}</span>
                  <span>·</span>
                  <span>旧配置检查：{scan?.claude.hasStaleApiKeyHelper ? "发现遗留 apiKeyHelper" : "正常"}</span>
                  <span>·</span>
                  <span>{backupLabel}</span>
                </>
              )}
              {isAg && (
                <>
                  <span>发现缓存目录：{scan?.antigravity.cacheDirsFound ?? 0} 处</span>
                  <span>·</span>
                  <span>{backupLabel}</span>
                </>
              )}
            </div>
          </div>
        </div>

        <div className="client-hero-actions">
          {isCodex && (
            scan?.codex.portableRecommended ? (
              <>
                <BusyButton
                  busyKey="codex:CodexPortableClone"
                  className="btn btn-primary"
                  disabled={!scan.codex.installRoot}
                  title="自动从微软商店版创建可写便携副本并立即完成汉化"
                  onAction={() => handleOneClickLocalizeMsixCodex?.(scan.codex.installRoot ?? null)}
                >
                  一键汉化
                </BusyButton>
                <BusyButton
                  busyKey="codex:CodexPortableClone"
                  className="btn"
                  disabled={!scan.codex.installRoot}
                  onAction={() => handleCodexPortableClone(scan.codex.installRoot ?? null)}
                >
                  创建便携副本
                </BusyButton>
              </>
            ) : (
              <>
                <BusyButton
                  busyKey="codex:LocalizeCodex"
                  className="btn btn-primary"
                  disabled={!scan?.codex.asarPath}
                  onAction={() => handleLocalizeCodex(scan?.codex.asarPath ?? null)}
                >
                  一键汉化
                </BusyButton>
                <BusyButton
                  busyKey="codex:Backup"
                  className="btn"
                  disabled={!scan?.codex.asarPath}
                  onAction={() => handleBackup("codex", scan?.codex.asarPath ?? null)}
                >
                  备份当前版本
                </BusyButton>
                <BusyButton
                  busyKey="codex:Restore"
                  className="btn"
                  disabled={!scan?.codex.hasBackup}
                  onAction={() => handleRestore("codex", scan?.codex.asarPath ?? null)}
                >
                  一键还原
                </BusyButton>
                {scan?.os === "windows" && scan.codex.installKind === "portable" && (
                  <BusyButton
                    busyKey="codex:LaunchCodexPortable"
                    className="btn"
                    disabled={!scan.codex.detected || !scan.codex.installRoot}
                    onAction={() => handleLaunchCodexPortable(scan.codex.installRoot ?? null)}
                  >
                    安全启动便携版
                  </BusyButton>
                )}
              </>
            )
          )}

          {isClaude && (
            scan?.os === "windows" && scan.claude.installKind === "msix-store" && handleClaudePortableClone ? (
              <>
                <BusyButton
                  busyKey="claude:ClaudePortableClone"
                  className="btn btn-primary"
                  disabled={!scan.claude.installRoot}
                  title="自动从微软商店版创建可写便携副本并立即完成汉化"
                  onAction={() => handleOneClickLocalizeMsixClaude?.(scan.claude.installRoot ?? null)}
                >
                  一键汉化
                </BusyButton>
                <BusyButton
                  busyKey="claude:ClaudePortableClone"
                  className="btn"
                  disabled={!scan.claude.installRoot}
                  onAction={() => handleClaudePortableClone(scan.claude.installRoot ?? null)}
                >
                  创建便携副本
                </BusyButton>
              </>
            ) : (
              <>
                <BusyButton
                  busyKey="claude:LocalizeClaude"
                  className="btn btn-primary"
                  disabled={!asarPath || scan?.claude.installKind === "msix-store"}
                  onAction={() => handleLocalizeClaude(asarPath)}
                >
                  一键汉化
                </BusyButton>
                <BusyButton
                  busyKey="claude:Backup"
                  className="btn"
                  disabled={!asarPath || scan?.claude.installKind === "msix-store"}
                  onAction={() => handleBackup("claude", asarPath)}
                >
                  备份当前版本
                </BusyButton>
                <BusyButton
                  busyKey="claude:Restore"
                  className="btn"
                  disabled={!scan?.claude.hasBackup || scan.claude.installKind === "msix-store"}
                  onAction={() => handleRestore("claude", asarPath)}
                >
                  一键还原
                </BusyButton>
              </>
            )
          )}

          {isAg && (
            <>
              <BusyButton
                busyKey="antigravity:LocalizeAntigravity"
                className="btn btn-primary"
                disabled={!scan?.antigravity.asarPath}
                onAction={() => handleLocalizeAntigravity(scan?.antigravity.asarPath ?? null)}
              >
                一键汉化
              </BusyButton>
              <BusyButton
                busyKey="antigravity:Backup"
                className="btn"
                disabled={!scan?.antigravity.asarPath}
                onAction={() => handleBackup("antigravity", scan?.antigravity.asarPath ?? null)}
              >
                备份当前版本
              </BusyButton>
              <BusyButton
                busyKey="antigravity:Restore"
                className="btn"
                disabled={!scan?.antigravity.hasBackup}
                onAction={() => handleRestore("antigravity", scan?.antigravity.asarPath ?? null)}
              >
                一键还原
              </BusyButton>
            </>
          )}

          {headerOnly && lifecycle && (
            <BusyButton
              busyKey={`client-check-update:${client}`}
              className="btn btn-sm"
              disabled={privacyMode || lifecycle.busyAction}
              onAction={() => lifecycle.handleCheckClientUpdates()}
              title={`通过当前下载源检查 ${title} 更新`}
            >
              <RefreshIcon size={13} />
              检查更新
            </BusyButton>
          )}

          <button
            type="button"
            className="btn btn-ghost btn-sm"
            aria-expanded={pathsOpen}
            onClick={() => setPathsOpen((prev) => !prev)}
          >
            {pathsOpen ? "收起路径" : "路径与 ASAR"}
            <span className={`chevron-icon ${pathsOpen ? "rotated" : ""}`}>
              <ChevronDownIcon size={14} />
            </span>
          </button>
        </div>
      </div>

      {lifecycle && updateInfo?.status === "update-available" && updateInfo.latestVersion && (
        <div className="hint-callout update-callout" role="status">
          <div className="row-wrap flex-1-min">
            <DownloadIcon size={14} />
            <span>
              发现 <strong>{updateInfo.displayName}</strong> 新版本{" "}
              <span className="mono">v{updateInfo.latestVersion}</span>
              {localVersion ? `（当前 v${localVersion}）` : ""}
              {lifecycle.activeDownloadSource ? ` · 将从「${lifecycle.activeDownloadSource.label}」下载并校验` : ""}
              {isCodex ? "，随后自动更新便携版与汉化。" : "，随后运行官方安装程序。"}
            </span>
          </div>
          <BusyButton
            busyKey={`client-update:${client}`}
            className="btn btn-primary btn-sm"
            disabled={privacyMode || lifecycle.busyAction}
            onAction={() => lifecycle.handleUpdateClient(client)}
          >
            {isCodex ? `一键更新到 v${updateInfo.latestVersion}` : `下载并更新到 v${updateInfo.latestVersion}`}
          </BusyButton>
        </div>
      )}

      {showPortableHint && (
        <div className="hint-callout" role="note">
          <ShieldIcon size={14} />
          <span>{portableHintText}</span>
        </div>
      )}

      {(pathsOpen || previewMatchesClient) && (
        <div className="path-drawer">
          <div className="path-grid">
            <div className="path-item">
              <div className="path-item-text">
                <div className="path-label">安装路径</div>
                <div className="mono-path" title={maskedRoot}>{maskedRoot}</div>
              </div>
              {installRoot && (
                <button
                  type="button"
                  className="btn btn-ghost btn-sm btn-icon"
                  disabled={privacyMode}
                  title={privacyMode ? "隐私模式下已禁用复制路径" : copiedField === "root" ? "已复制安装路径" : "复制安装路径"}
                  aria-label={copiedField === "root" ? "已复制安装路径" : "复制安装路径"}
                  onClick={() => { if (!privacyMode) void copyField("root", installRoot); }}
                >
                  {copiedField === "root" ? <CheckIcon size={13} className="text-ok" /> : <CopyIcon size={13} />}
                </button>
              )}
            </div>
            <div className="path-item">
              <div className="path-item-text">
                <div className="path-label">{isClaude ? "核心前端包" : "ASAR 文件"}</div>
                <div className="mono-path" title={maskedAsar}>{maskedAsar}</div>
              </div>
              {asarPath && (
                <button
                  type="button"
                  className="btn btn-ghost btn-sm btn-icon"
                  disabled={privacyMode}
                  title={privacyMode ? "隐私模式下已禁用复制路径" : copiedField === "asar" ? "已复制 ASAR 路径" : "复制 ASAR 路径"}
                  aria-label={copiedField === "asar" ? "已复制 ASAR 路径" : "复制 ASAR 路径"}
                  onClick={() => { if (!privacyMode) void copyField("asar", asarPath); }}
                >
                  {copiedField === "asar" ? <CheckIcon size={13} className="text-ok" /> : <CopyIcon size={13} />}
                </button>
              )}
            </div>
          </div>

          <div className="row-between">
            <span className="brand-sub">查看应用资源包结构与文件头 SHA-256 校验值（仅读取，不做修改）</span>
            <BusyButton
              busyKey={`${client}:InspectAsar`}
              className="btn btn-sm"
              disabled={!asarPath}
              onAction={() => handleInspectAsar(asarPath)}
            >
              检查 ASAR 信息
            </BusyButton>
          </div>

          {previewMatchesClient && asarPreview && (
            <div className="asar-kpi-grid" aria-label="ASAR 文件信息">
              <div className="kpi-cell">
                <span className="kpi-label">内嵌文件</span>
                <span className="kpi-value">{asarPreview.fileCount}</span>
              </div>
              <div className="kpi-cell">
                <span className="kpi-label">独立资源</span>
                <span className="kpi-value">{asarPreview.unpackedCount}</span>
              </div>
              <div className="kpi-cell">
                <span className="kpi-label">符号链接</span>
                <span className="kpi-value">{asarPreview.symlinkCount}</span>
              </div>
              <div className="kpi-cell">
                <span className="kpi-label">文件头 SHA-256</span>
                <span className="mono-path kpi-hash" title={asarPreview.headerSha256}>
                  {asarPreview.headerSha256}
                </span>
              </div>
            </div>
          )}
        </div>
      )}

      {!headerOnly && (
        <ClientExtensionsBlock
          client={client}
          scan={scan}
          privacyMode={privacyMode}
          actions={actions}
          marginTop={12}
        />
      )}
    </section>
  );
}
