import { useEffect, useRef, useState, type RefObject } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { AllAppsScanReport } from "../../shared/ipc";
import { maskSensitive, maskUrlOrPathField } from "../../shared/privacy";
import { useFlavor } from "../../app/FlavorContext";
import { CheckIcon, ChevronDownIcon, CopyIcon, DownloadIcon, RefreshIcon, ShieldIcon } from "../../ui/Icons";
import { DeepCleanSection } from "../lifecycle/DeepCleanSection";
import { CodexArchiveImportSection, ManagedUninstallSection } from "../lifecycle/InstallationPage";
import { InstallerCatalogSection } from "../lifecycle/InstallerCatalogSection";
import type { LifecycleController } from "../lifecycle/useLifecycle";
import { CodexAccountSidebarSetup } from "./CodexAccountSidebarSetup";
import { LocalizationController } from "./useLocalization";

export type ClientKey = "codex" | "claude" | "antigravity";

export interface LocalizationPageProps {
  scan: AllAppsScanReport | null;
  privacyMode: boolean;
  actions: LocalizationController;
  lifecycle?: LifecycleController;
  focusCodex?: boolean;
  handleCodexPortableClone: (sourceRoot: string | null) => Promise<void>;
  handleClaudePortableClone?: (sourceRoot: string | null) => Promise<void>;
}

const INSTALL_KIND_LABELS: Record<string, string> = {
  "msix-store": "微软商店版",
  portable: "受管便携版",
  "windows-user": "本机用户版",
  "official-installer": "官方安装版",
  "macos-app": "macOS 应用",
  "linux-system": "Linux 系统包",
};

function formatInstallKind(kind?: string | null): string {
  if (!kind) return "已检测到";
  return INSTALL_KIND_LABELS[kind] ?? kind;
}

function firstDetectedClient(scan: AllAppsScanReport | null): ClientKey {
  if (!scan) return "codex";
  if (scan.codex.detected) return "codex";
  if (scan.claude.detected) return "claude";
  if (scan.antigravity.detected) return "antigravity";
  return "codex";
}

function needsPortableCopy(client: ClientKey, scan: AllAppsScanReport | null): boolean {
  if (!scan) return false;
  if (client === "codex") return Boolean(scan.codex.portableRecommended);
  if (client === "claude") return scan.os === "windows" && scan.claude.installKind === "msix-store";
  return false;
}

function isRedundantMsixNote(note: string): boolean {
  return /(?:MSIX|AppX|WindowsApps).*(?:便携副本|副本模式)/i.test(note);
}

async function copyText(text: string): Promise<boolean> {
  if (typeof navigator === "undefined" || !navigator.clipboard?.writeText) return false;
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

export function PackUpdaterCard({
  privacyMode,
  actions,
  defaultExpanded = false,
}: {
  privacyMode: boolean;
  actions: Pick<
    LocalizationController,
    "activePacks" | "handleRefreshActivePacks" | "handleSyncRemotePacks" | "handleClearOverridePacks"
  >;
  defaultExpanded?: boolean;
}) {
  const [showPackUpdater, setShowPackUpdater] = useState(defaultExpanded);
  const [manifestUrlInput, setManifestUrlInput] = useState("");
  const [manifestShaInput, setManifestShaInput] = useState("");
  const { activePacks, handleRefreshActivePacks, handleSyncRemotePacks, handleClearOverridePacks } = actions;

  return (
    <section className="card" aria-label="词库版本与 SHA-256 远程热更新">
      <div className={`card-header ${showPackUpdater ? "" : "card-header-tight"}`}>
        <div>
          <h3 className="card-title">离线词库与 SHA-256 远程热更新</h3>
          <p className="brand-sub" style={{ marginTop: 2 }}>
            默认完全离线内置；仅在手动点击时发起 HTTPS 拉取并校验 64 位 SHA-256 钉扎摘要。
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
        <div style={{ marginTop: 12, paddingTop: 12, borderTop: "1px solid var(--border)", display: "flex", flexDirection: "column", gap: 10 }}>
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
          <div className="note-box" style={{ marginTop: 0 }}>
            仅在手动点击下方按钮时发起 HTTPS 请求；下载前强制校验清单 64 位 SHA-256 摘要，并逐包复核哈希与词库质检（占位符与受保护标识）后原子替换。
          </div>
          {privacyMode && (
            <p className="brand-sub" style={{ margin: 0 }}>
              隐私模式已开启：关闭隐私模式后可填写远程词库清单地址并触发同步。
            </p>
          )}
          <div className="form-grid" style={{ marginBottom: 0 }}>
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
              清单 SHA-256 钉扎摘要（64 位十六进制）：
              <input
                type="text"
                className="input mono"
                value={manifestShaInput}
                disabled={privacyMode}
                placeholder="64 位小写或大写 SHA-256 摘要"
                onChange={(e) => setManifestShaInput(e.target.value)}
              />
            </label>
          </div>
          <div className="card-actions" style={{ marginTop: 2 }}>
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
}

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

export function ClientExtensionsBlock({
  client,
  scan,
  privacyMode,
  actions,
  marginTop,
}: Pick<ClientLocalizationHeaderProps, "client" | "scan" | "privacyMode" | "actions"> & {
  marginTop?: number;
}) {
  const { flavor } = useFlavor();
  const isCommunityFlavor = !flavor || flavor.flavorId?.toLowerCase() === "community";
  const [confirmClaudePortal, setConfirmClaudePortal] = useState<"install" | "remove" | null>(null);
  const [confirmAgPortal, setConfirmAgPortal] = useState<"install" | "remove" | null>(null);

  useEffect(() => {
    setConfirmClaudePortal(null);
  }, [scan?.claude.appAsarPath]);

  useEffect(() => {
    setConfirmAgPortal(null);
  }, [scan?.antigravity.asarPath]);

  const {
    handleApplyClaudeCodeStatusline,
    handleRemoveClaudeCodeStatusline,
    handleApplyClaudeInProcessPortal,
    handleRemoveClaudeInProcessPortal,
    handleApplyAntigravityInProcessPortal,
    handleRemoveAntigravityInProcessPortal,
  } = actions;

  const isCodex = client === "codex";
  const isClaude = client === "claude";
  const isAg = client === "antigravity";

  const rawNotes = isCodex
    ? (scan?.codex.notes ?? [])
    : isClaude
      ? (scan?.claude.notes ?? [])
      : (scan?.antigravity.notes ?? []);
  const portableHintActive = needsPortableCopy(client, scan);
  const notes = portableHintActive ? rawNotes.filter((n) => !isRedundantMsixNote(n)) : rawNotes;

  const hasCodexSidebar = Boolean(
    isCodex &&
      !isCommunityFlavor &&
      flavor?.clientPortal?.codexInProcessSidebar &&
      scan?.os === "windows" &&
      scan.codex.installKind === "portable" &&
      scan.codex.asarPath,
  );

  const hasClaudeStatusline = Boolean(isClaude && scan?.claude.cliDetected);
  const hasClaudePortal = Boolean(
    isClaude &&
      !isCommunityFlavor &&
      flavor?.clientPortal?.clients?.claude &&
      scan?.os === "windows" &&
      scan.claude.installKind !== "msix-store" &&
      scan.claude.appAsarPath,
  );

  const hasAgPortal = Boolean(
    isAg &&
      !isCommunityFlavor &&
      flavor?.clientPortal?.clients?.antigravity &&
      scan?.os === "windows" &&
      scan.antigravity.asarPath,
  );

  const hasContent = hasCodexSidebar || hasClaudeStatusline || hasClaudePortal || hasAgPortal || notes.length > 0;
  if (!hasContent) return null;

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 10, ...(marginTop ? { marginTop } : {}) }}>
      {hasCodexSidebar && scan?.codex.asarPath && (
        <CodexAccountSidebarSetup
          key={scan.codex.asarPath}
          asarPath={scan.codex.asarPath}
          privacyMode={privacyMode}
          actions={actions}
        />
      )}

      {hasClaudeStatusline && (
        <div className="extension-row" role="group" aria-label="Claude Code 原生状态栏">
          <div>
            <div style={{ fontWeight: 600, fontSize: 13 }}>Claude Code 原生状态栏（statusLine）</div>
            <div className="brand-sub">零侵入终端状态输出，自动遵循隐私遮罩</div>
          </div>
          <div className="card-actions" style={{ marginTop: 0 }}>
            <BusyButton busyKey="claude:StatusLine" className="btn btn-sm" onAction={handleApplyClaudeCodeStatusline}>
              启用原生状态栏
            </BusyButton>
            <BusyButton busyKey="claude:StatusLine" className="btn btn-ghost btn-sm" onAction={handleRemoveClaudeCodeStatusline}>
              移除原生状态栏
            </BusyButton>
          </div>
        </div>
      )}

      {hasClaudePortal && scan?.claude.appAsarPath && (
        <div className="extension-row extension-accent" role="group" aria-label="Claude Desktop 进程内入口">
          {confirmClaudePortal ? (
            <div style={{ width: "100%", display: "flex", flexDirection: "column", gap: 8 }}>
              <p style={{ margin: 0 }}>
                {confirmClaudePortal === "install"
                  ? "确认安装 Claude Desktop 进程内入口（系统托盘、应用菜单、3P 底栏与同窗口 1P/3P 切线）？"
                  : "确认移除 Claude Desktop 进程内入口？"}
                <br />
                <span className="mono">{privacyMode ? "安装路径已隐藏" : scan.claude.installRoot}</span>
              </p>
              <p className="brand-sub" style={{ margin: 0 }}>
                请先退出 Claude Desktop。操作会自动同步 Claude.exe 完整性哈希并保留版本绑定备份。
              </p>
              <div className="card-actions" style={{ marginTop: 2 }}>
                <BusyButton
                  busyKey="claude:InProcessPortal"
                  className="btn btn-primary btn-sm"
                  onAction={async () => {
                    const action = confirmClaudePortal;
                    try {
                      if (action === "install") {
                        await handleApplyClaudeInProcessPortal(scan.claude.appAsarPath);
                      } else {
                        await handleRemoveClaudeInProcessPortal(scan.claude.appAsarPath);
                      }
                    } finally {
                      setConfirmClaudePortal(null);
                    }
                  }}
                >
                  {confirmClaudePortal === "install" ? "确认安装" : "确认移除"}
                </BusyButton>
                <button type="button" className="btn btn-sm" onClick={() => setConfirmClaudePortal(null)}>取消</button>
              </div>
            </div>
          ) : (
            <>
              <div>
                <div style={{ fontWeight: 600, fontSize: 13 }}>Claude Desktop 进程内托盘与底栏</div>
                <div className="brand-sub">同窗口 1P↔3P 快速切线、托盘菜单与余额入口</div>
              </div>
              <div className="card-actions" style={{ marginTop: 0 }}>
                <button type="button" className="btn btn-sm" onClick={() => setConfirmClaudePortal("install")}>
                  安装进程内托盘与底栏
                </button>
                <button type="button" className="btn btn-ghost btn-sm" onClick={() => setConfirmClaudePortal("remove")}>
                  移除进程内入口
                </button>
              </div>
            </>
          )}
        </div>
      )}

      {hasAgPortal && scan?.antigravity.asarPath && (
        <div className="extension-row extension-accent" role="group" aria-label="Antigravity 进程内底栏与原生网关">
          {confirmAgPortal ? (
            <div style={{ width: "100%", display: "flex", flexDirection: "column", gap: 8 }}>
              <p style={{ margin: 0 }}>
                {confirmAgPortal === "install"
                  ? "确认安装 Antigravity 进程内固定底栏与原生网关切线（纯 ASAR，不改 Antigravity.exe）？"
                  : "确认移除 Antigravity 进程内固定底栏？"}
                <br />
                <span className="mono">{privacyMode ? "安装路径已隐藏" : scan.antigravity.installRoot}</span>
              </p>
              <p className="brand-sub" style={{ margin: 0 }}>
                请先退出 Antigravity Desktop。移除时若存在汉化将自动保留汉化，否则字节级还原原包。
              </p>
              <div className="card-actions" style={{ marginTop: 2 }}>
                <BusyButton
                  busyKey="antigravity:InProcessPortal"
                  className="btn btn-primary btn-sm"
                  onAction={async () => {
                    const action = confirmAgPortal;
                    try {
                      if (action === "install") {
                        await handleApplyAntigravityInProcessPortal(scan.antigravity.asarPath);
                      } else {
                        await handleRemoveAntigravityInProcessPortal(scan.antigravity.asarPath);
                      }
                    } finally {
                      setConfirmAgPortal(null);
                    }
                  }}
                >
                  {confirmAgPortal === "install" ? "确认安装" : "确认移除"}
                </BusyButton>
                <button type="button" className="btn btn-sm" onClick={() => setConfirmAgPortal(null)}>取消</button>
              </div>
            </div>
          ) : (
            <>
              <div>
                <div style={{ fontWeight: 600, fontSize: 13 }}>Antigravity 进程内固定底栏与原生网关</div>
                <div className="brand-sub">纯 ASAR 注入底栏开关与 App 级切线，主程序零改动</div>
              </div>
              <div className="card-actions" style={{ marginTop: 0 }}>
                <button type="button" className="btn btn-sm" onClick={() => setConfirmAgPortal("install")}>
                  安装进程内底栏与网关
                </button>
                <button type="button" className="btn btn-ghost btn-sm" onClick={() => setConfirmAgPortal("remove")}>
                  移除进程内底栏
                </button>
              </div>
            </>
          )}
        </div>
      )}

      {notes.map((n, i) => (
        <div className="note-box" style={{ marginTop: 0 }} key={i}>
          {maskSensitive(n, privacyMode)}
        </div>
      ))}
    </div>
  );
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
  const [copiedField, setCopiedField] = useState<"root" | "asar" | null>(null);
  const copyTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    setPathsOpen(false);
    setCopiedField(null);
  }, [client]);

  useEffect(() => () => {
    if (copyTimer.current) clearTimeout(copyTimer.current);
  }, []);

  async function handleCopyPath(field: "root" | "asar", value: string) {
    if (privacyMode) return;
    if (await copyText(value)) {
      setCopiedField(field);
      if (copyTimer.current) clearTimeout(copyTimer.current);
      copyTimer.current = setTimeout(() => setCopiedField(null), 1500);
    }
  }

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
      ? "微软商店（MSIX）目录受系统只读保护，无法原地修改；直接点击右上角「一键汉化」将自动创建可写便携副本并完成汉化，随后即可安装进程内入口。"
      : "微软商店（MSIX）目录受系统只读保护，无法原地修改；直接点击右上角「一键汉化」将自动创建可写便携副本并完成汉化（原商店版不受影响）。";

  return (
    <section className="card card-compact">
      {/* Tier 1: Compact Client Identity + Direct Localization Actions */}
      <div className="client-hero-row">
        <div className="client-hero-identity">
          <div className={`client-emblem ${client} ${detected ? "" : "dimmed"}`} aria-hidden="true">
            {glyph}
          </div>
          <div style={{ minWidth: 0 }}>
            <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
              <h2
                className="card-title"
                tabIndex={isCodex ? -1 : undefined}
                ref={isCodex ? codexHeadingRef : undefined}
              >
                {title}
              </h2>
              <span
                className={`status-badge ${detected ? "status-ok" : "status-missing"}`}
                title={detected && installKind ? `安装形态：${installKind}` : undefined}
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
                  <span>残留检查：{scan?.claude.hasStaleApiKeyHelper ? "发现 apiKeyHelper 残留" : "正常"}</span>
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

      {/* Inline one-click client update callout when a newer version is available */}
      {lifecycle && updateInfo?.status === "update-available" && updateInfo.latestVersion && (
        <div className="hint-callout update-callout" role="status">
          <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0, flex: 1 }}>
            <DownloadIcon size={14} />
            <span>
              发现 <strong>{updateInfo.displayName}</strong> 新版本{" "}
              <span className="mono">v{updateInfo.latestVersion}</span>
              {localVersion ? `（当前 v${localVersion}）` : ""}
              {lifecycle.activeDownloadSource ? ` · 将通过「${lifecycle.activeDownloadSource.label}」下载校验` : ""}
              {isCodex ? "并自动更新便携版与汉化。" : "并运行官方安装程序。"}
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

      {/* Unified actionable MSIX portable-copy callout for both Codex and Claude */}
      {showPortableHint && (
        <div className="hint-callout" role="note">
          <ShieldIcon size={14} />
          <span>{portableHintText}</span>
        </div>
      )}

      {/* Collapsible Structured Paths & ASAR Inspection Drawer */}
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
                  onClick={() => { void handleCopyPath("root", installRoot); }}
                >
                  {copiedField === "root" ? <CheckIcon size={13} style={{ color: "var(--ok-text)" }} /> : <CopyIcon size={13} />}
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
                  onClick={() => { void handleCopyPath("asar", asarPath); }}
                >
                  {copiedField === "asar" ? <CheckIcon size={13} style={{ color: "var(--ok-text)" }} /> : <CopyIcon size={13} />}
                </button>
              )}
            </div>
          </div>

          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", flexWrap: "wrap", gap: 8 }}>
            <span className="brand-sub">查看打包结构与文件头 SHA-256 摘要（纯只读检查）</span>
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
                <span className="kpi-label">外置解包</span>
                <span className="kpi-value">{asarPreview.unpackedCount}</span>
              </div>
              <div className="kpi-cell">
                <span className="kpi-label">符号链接</span>
                <span className="kpi-value">{asarPreview.symlinkCount}</span>
              </div>
              <div className="kpi-cell">
                <span className="kpi-label">文件头 SHA-256</span>
                <span className="mono-path" style={{ display: "block", marginTop: 3 }} title={asarPreview.headerSha256}>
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

type ClientSubTab = "overview" | "install" | "clean";

const CLIENT_DISPLAY_NAMES: Record<ClientKey, string> = {
  codex: "Codex",
  claude: "Claude",
  antigravity: "Antigravity",
};

/**
 * Scheme B (Default): Unified "应用管理" — single global source strip, top 3-client master
 * switcher, compact hero card, and 3 clean per-client sub-tabs (汉化与扩展 / 安装与更新 / 清痕与卸载).
 */
export function LocalizationPage({
  scan,
  privacyMode,
  actions,
  lifecycle,
  focusCodex,
  handleCodexPortableClone,
  handleClaudePortableClone,
}: LocalizationPageProps) {
  const codexHeading = useRef<HTMLHeadingElement>(null);
  const [userSelected, setUserSelected] = useState<ClientKey | null>(null);
  const [subTabByClient, setSubTabByClient] = useState<Partial<Record<ClientKey, ClientSubTab>>>({});
  const [showAllCatalog, setShowAllCatalog] = useState(false);
  const focusedClient: ClientKey = focusCodex
    ? "codex"
    : (userSelected ?? firstDetectedClient(scan));

  useEffect(() => {
    if (focusCodex) {
      setUserSelected("codex");
      setSubTabByClient((prev) => ({ ...prev, codex: "overview" }));
      codexHeading.current?.focus();
    }
  }, [focusCodex]);

  const clients: Array<{
    id: ClientKey;
    shortName: string;
    glyph: string;
    detected: boolean;
    version: string | null;
    kindLabel: string;
    subRight: string;
    subLeft: string;
  }> = [
    {
      id: "codex",
      shortName: "Codex",
      glyph: "CX",
      detected: Boolean(scan?.codex.detected),
      version: scan?.codex.appVersion ?? null,
      kindLabel: scan?.codex.detected ? formatInstallKind(scan.codex.installKind) : "未检测到",
      subLeft: scan?.codex.appVersion
        ? `v${scan.codex.appVersion}`
        : scan?.codex.cliDetected
          ? "CLI 已就绪"
          : "CLI 未检测",
      subRight: scan?.backupCheckPending && scan.codex.detected ? "校验中" : scan?.codex.hasBackup ? "备份已就绪" : "暂无备份",
    },
    {
      id: "claude",
      shortName: "Claude",
      glyph: "CL",
      detected: Boolean(scan?.claude.detected),
      version: scan?.claude.appVersion ?? null,
      kindLabel: scan?.claude.detected ? formatInstallKind(scan.claude.installKind) : "未检测到",
      subLeft: scan?.claude.appVersion
        ? `v${scan.claude.appVersion}`
        : scan?.claude.cliDetected
          ? "Code 已就绪"
          : "Code 未检测",
      subRight: scan?.backupCheckPending && scan.claude.detected ? "校验中" : scan?.claude.hasBackup ? "备份已就绪" : "暂无备份",
    },
    {
      id: "antigravity",
      shortName: "Antigravity",
      glyph: "AG",
      detected: Boolean(scan?.antigravity.detected),
      version: scan?.antigravity.appVersion ?? null,
      kindLabel: scan?.antigravity.detected ? formatInstallKind(scan.antigravity.installKind) : "未检测到",
      subLeft: scan?.antigravity.appVersion
        ? `v${scan.antigravity.appVersion}`
        : `缓存 ${scan?.antigravity.cacheDirsFound ?? 0} 处`,
      subRight: scan?.backupCheckPending && scan.antigravity.detected ? "校验中" : scan?.antigravity.hasBackup ? "备份已就绪" : "暂无备份",
    },
  ];

  const availableUpdates = lifecycle?.clientUpdates?.availableCount ?? 0;
  const quickSources = lifecycle?.allDownloadSources ?? [];
  const focusedDetected =
    focusedClient === "codex"
      ? Boolean(scan?.codex.detected)
      : focusedClient === "claude"
        ? Boolean(scan?.claude.detected)
        : Boolean(scan?.antigravity.detected);
  const focusedUpdate = lifecycle?.clientUpdates?.byClient?.[focusedClient] ?? null;
  const focusedManagedCount = (lifecycle?.managedInstalls ?? []).filter((rec) =>
    rec.appId.toLowerCase().includes(focusedClient),
  ).length;
  const activeSubTab: ClientSubTab =
    focusCodex && focusedClient === "codex"
      ? "overview"
      : (subTabByClient[focusedClient] ?? (focusedDetected ? "overview" : "install"));

  function selectSubTab(next: ClientSubTab) {
    setSubTabByClient((prev) => ({ ...prev, [focusedClient]: next }));
  }

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
      {/* On-demand Client Update Check Strip (Zero background requests until clicked) */}
      {lifecycle && lifecycle.handleCheckClientUpdates && quickSources.length > 0 && (
        <section className="card card-compact update-check-bar" aria-label="客户端更新检查">
          <div style={{ minWidth: 0, flex: "1 1 280px" }}>
            <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
              <strong style={{ fontSize: 13.5 }}>客户端版本更新检查</strong>
              {lifecycle.fetchedCatalog ? (
                availableUpdates > 0 ? (
                  <span className="status-badge status-warn">发现 {availableUpdates} 个客户端可更新</span>
                ) : (
                  <span className="status-badge status-ok">已装客户端均为最新</span>
                )
              ) : (
                <span className="status-badge status-missing">手动触发 · 不在后台自动联网</span>
              )}
            </div>
            <p className="brand-sub" style={{ marginTop: 2 }}>
              针对国内网络优化：通过所选镜像源比对 Codex、Claude、Antigravity 最新版本，支持一键下载校验并更新。
            </p>
          </div>
          <div className="catalog-source-controls">
            <select
              aria-label="快速切换更新源"
              className="catalog-platform-select"
              value={lifecycle.activeDownloadSource?.id ?? ""}
              disabled={privacyMode || lifecycle.busyAction}
              onChange={(e) => lifecycle.selectDownloadSource?.(e.target.value)}
            >
              {quickSources.map((src) => (
                <option key={src.id} value={src.id}>
                  {privacyMode && src.kind === "custom" ? `${src.label}（已隐藏）` : src.label}
                </option>
              ))}
            </select>
            <BusyButton
              busyKey="localize:CheckUpdates"
              className="btn btn-primary btn-sm"
              disabled={privacyMode || lifecycle.busyAction || !lifecycle.activeDownloadSource}
              onAction={() => lifecycle.handleCheckClientUpdates()}
            >
              <RefreshIcon size={13} />
              检查客户端更新
            </BusyButton>
          </div>
        </section>
      )}

      {/* Top 3-Client Selector Cards (Scheme B Single-Client Focus) */}
      <div className="client-switcher-grid" role="tablist" aria-label="选择客户端工作区">
        {clients.map((c) => {
          const active = c.id === focusedClient;
          const upd = lifecycle?.clientUpdates?.byClient?.[c.id];
          return (
            <button
              key={c.id}
              type="button"
              role="tab"
              aria-selected={active}
              data-client-switch={c.id}
              className={`client-switcher-card ${active ? "active" : ""}`}
              onClick={() => setUserSelected(c.id)}
            >
              <div className="switcher-top">
                <span className="switcher-identity">
                  <span className={`client-emblem ${c.id} ${c.detected ? "" : "dimmed"}`} aria-hidden="true">
                    {c.glyph}
                  </span>
                  <span className="switcher-name">{c.shortName}</span>
                </span>
                {upd?.status === "update-available" && upd.latestVersion ? (
                  <span className="status-badge status-warn">可更新 v{upd.latestVersion}</span>
                ) : (
                  <span className={`status-badge ${c.detected ? "status-ok" : "status-missing"}`}>
                    {c.kindLabel}
                  </span>
                )}
              </div>
              <div className="switcher-meta">
                <span className={c.version ? "mono" : undefined}>{c.subLeft}</span>
                <span>{upd?.status === "up-to-date" ? "已是最新" : c.subRight}</span>
              </div>
            </button>
          );
        })}
      </div>

      {/* Focused Single-Client Detail Workspace */}
      <ClientLocalizationCard
        key={focusedClient}
        client={focusedClient}
        scan={scan}
        privacyMode={privacyMode}
        actions={actions}
        lifecycle={lifecycle}
        handleCodexPortableClone={handleCodexPortableClone}
        handleClaudePortableClone={handleClaudePortableClone}
        codexHeadingRef={codexHeading}
        headerOnly={Boolean(lifecycle)}
      />

      {/* Scheme A: Clean Per-Client 3-Segment Lifecycle Sub-Tabs */}
      {lifecycle && (
        <section className="card card-compact app-subtab-shell" aria-label="当前客户端管理面板">
          <div className="app-subtabs" role="tablist" aria-label="当前客户端管理分区">
            <button
              type="button"
              role="tab"
              aria-selected={activeSubTab === "overview"}
              data-app-subtab="overview"
              className={`app-subtab ${activeSubTab === "overview" ? "active" : ""}`}
              onClick={() => selectSubTab("overview")}
            >
              <span>汉化与扩展</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={activeSubTab === "install"}
              data-app-subtab="install"
              className={`app-subtab ${activeSubTab === "install" ? "active" : ""}`}
              onClick={() => selectSubTab("install")}
            >
              <span>安装与更新</span>
              {focusedUpdate?.status === "update-available" && (
                <span className="nav-badge nav-badge-warn">新</span>
              )}
              {!focusedDetected && (
                <span className="status-badge status-missing" style={{ padding: "1px 6px", fontSize: 10.5 }}>
                  未安装
                </span>
              )}
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={activeSubTab === "clean"}
              data-app-subtab="clean"
              className={`app-subtab ${activeSubTab === "clean" ? "active" : ""}`}
              onClick={() => selectSubTab("clean")}
            >
              <span>清痕与卸载</span>
            </button>
          </div>

          <div className="app-subtab-body">
            {activeSubTab === "overview" && (
              <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                <ClientExtensionsBlock
                  client={focusedClient}
                  scan={scan}
                  privacyMode={privacyMode}
                  actions={actions}
                />
                <div className="subtab-quick-strip">
                  <span className="brand-sub">
                    当前聚焦 <strong>{CLIENT_DISPLAY_NAMES[focusedClient]}</strong>：上方可直接执行汉化、备份与路径检查；需要重装更新或清理本地残余可切换右侧分区。
                  </span>
                  <div className="card-actions" style={{ marginTop: 0 }}>
                    <button type="button" className="btn btn-sm" onClick={() => selectSubTab("install")}>
                      安装与更新
                    </button>
                    <button type="button" className="btn btn-sm" onClick={() => selectSubTab("clean")}>
                      清痕与卸载
                    </button>
                  </div>
                </div>
              </div>
            )}

            {activeSubTab === "install" && (
              <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                <div className="subtab-scope-row">
                  <span className="brand-sub">
                    安装包筛选：{showAllCatalog ? "显示全部三端安装包" : `仅显示 ${CLIENT_DISPLAY_NAMES[focusedClient]} 安装包`}
                  </span>
                  <div className="seg" role="group" aria-label="安装包显示范围">
                    <button
                      type="button"
                      className={!showAllCatalog ? "active" : ""}
                      onClick={() => setShowAllCatalog(false)}
                    >
                      仅看 {CLIENT_DISPLAY_NAMES[focusedClient]}
                    </button>
                    <button
                      type="button"
                      className={showAllCatalog ? "active" : ""}
                      onClick={() => setShowAllCatalog(true)}
                    >
                      全部三端
                    </button>
                  </div>
                </div>

                <InstallerCatalogSection
                  privacyMode={privacyMode}
                  lifecycle={lifecycle}
                  filterAppId={showAllCatalog ? undefined : focusedClient}
                  embedded={true}
                  compactSourceBar={true}
                />

                {focusedClient === "codex" && (
                  <details className="details-box">
                    <summary>离线导入本地 Codex 安装包（.zip / .msix，支持自动汉化交接）</summary>
                    <div style={{ marginTop: 10 }}>
                      <CodexArchiveImportSection
                        privacyMode={privacyMode}
                        lifecycle={lifecycle}
                        embedded={true}
                      />
                    </div>
                  </details>
                )}
              </div>
            )}

            {activeSubTab === "clean" && (
              <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                <DeepCleanSection
                  privacyMode={privacyMode}
                  lifecycle={lifecycle}
                  lockedApp={focusedClient}
                  embedded={true}
                />
                <details className="details-box">
                  <summary>
                    受管便携版安全分级卸载（L1–L4）
                    {focusedManagedCount > 0 ? ` · 已纳管 ${focusedManagedCount} 份` : ""}
                  </summary>
                  <div style={{ marginTop: 10 }}>
                    <ManagedUninstallSection
                      privacyMode={privacyMode}
                      lifecycle={lifecycle}
                      filterAppId={focusedClient}
                      embedded={true}
                    />
                  </div>
                </details>
              </div>
            )}
          </div>
        </section>
      )}
    </div>
  );
}
