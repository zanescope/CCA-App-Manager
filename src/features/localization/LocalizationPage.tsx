import { useEffect, useRef, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { AllAppsScanReport, BrandTitleMode } from "../../shared/ipc";
import { maskSensitive, maskUrlOrPathField } from "../../shared/privacy";
import { useFlavor } from "../../app/FlavorContext";
import { CodexAccountSidebarSetup } from "./CodexAccountSidebarSetup";
import { LocalizationController } from "./useLocalization";

interface LocalizationPageProps {
  scan: AllAppsScanReport | null;
  privacyMode: boolean;
  actions: LocalizationController;
  focusCodex?: boolean;
  handleCodexPortableClone: (sourceRoot: string | null) => Promise<void>;
  handleClaudePortableClone?: (sourceRoot: string | null) => Promise<void>;
}

export function LocalizationPage({
  scan,
  privacyMode,
  actions,
  focusCodex,
  handleCodexPortableClone,
  handleClaudePortableClone,
}: LocalizationPageProps) {
  const { flavor } = useFlavor();
  const codexHeading = useRef<HTMLHeadingElement>(null);
  const [confirmClaudePortal, setConfirmClaudePortal] = useState<"install" | "remove" | null>(null);
  const [confirmAgPortal, setConfirmAgPortal] = useState<"install" | "remove" | null>(null);
  const [showPackUpdater, setShowPackUpdater] = useState(false);
  const [manifestUrlInput, setManifestUrlInput] = useState("");
  const [manifestShaInput, setManifestShaInput] = useState("");
  useEffect(() => {
    if (focusCodex) codexHeading.current?.focus();
  }, [focusCodex]);
  useEffect(() => {
    setConfirmClaudePortal(null);
  }, [scan?.claude.appAsarPath]);
  useEffect(() => {
    setConfirmAgPortal(null);
  }, [scan?.antigravity.asarPath]);
  const isCommunityFlavor = !flavor || flavor.flavorId?.toLowerCase() === "community";
  const {
    asarPreview,
    activePacks,
    antigravityBrandMode,
    setAntigravityBrandMode,
    handleInspectAsar,
    handleBackup,
    handleRestore,
    handleLocalizeCodex,
    handleLocalizeClaude,
    handleLocalizeAntigravity,
    handleLaunchCodexPortable,
    handleApplyClaudeCodeStatusline,
    handleRemoveClaudeCodeStatusline,
    handleApplyClaudeInProcessPortal,
    handleRemoveClaudeInProcessPortal,
    handleApplyAntigravityInProcessPortal,
    handleRemoveAntigravityInProcessPortal,
    handleRefreshActivePacks,
    handleSyncRemotePacks,
    handleClearOverridePacks,
  } = actions;

  return (
    <>
      <div className="grid-3">
        {/* Codex Card */}
        <section className="card">
          <div className="card-header">
            <h2 className="card-title" tabIndex={-1} ref={codexHeading}>Codex Desktop / CLI</h2>
            <span className={`status-badge ${scan?.codex.detected ? "status-ok" : "status-missing"}`}>
              {scan?.codex.detected ? `已检测到（${scan.codex.installKind}）` : "未检测到"}
            </span>
          </div>
          <ul className="meta-list">
            <li>
              <strong>安装路径：</strong>
              <span className="mono">{maskUrlOrPathField(scan?.codex.installRoot ?? null, privacyMode)}</span>
            </li>
            <li>
              <strong>ASAR 文件：</strong>
              <span className="mono">{maskUrlOrPathField(scan?.codex.asarPath ?? null, privacyMode)}</span>
            </li>
            <li>
              <strong>Codex CLI：</strong>
              {scan?.codex.cliDetected ? "已在 PATH 检测到" : "未检测到"} ｜ <strong>版本绑定备份：</strong>
              {scan?.backupCheckPending && scan.codex.detected ? "校验中" : scan?.codex.hasBackup ? "已就绪" : "无可用备份"}
            </li>
          </ul>
          <div className="card-actions">
            <BusyButton busyKey="codex:InspectAsar"
              className="btn"
              disabled={!scan?.codex.asarPath}
              onAction={() => handleInspectAsar(scan?.codex.asarPath ?? null)}
            >
              检查 ASAR 信息
            </BusyButton>
            {scan?.codex.portableRecommended ? (
              <BusyButton busyKey="codex:CodexPortableClone"
                className="btn btn-primary"
                disabled={!scan.codex.installRoot}
                onAction={() => handleCodexPortableClone(scan.codex.installRoot ?? null)}
              >
                创建便携副本
              </BusyButton>
            ) : (
              <>
                <BusyButton busyKey="codex:LocalizeCodex"
                  className="btn btn-primary"
                  disabled={!scan?.codex.asarPath}
                  onAction={() => handleLocalizeCodex(scan?.codex.asarPath ?? null)}
                >
                  一键汉化
                </BusyButton>
                <BusyButton busyKey="codex:Backup"
                  className="btn"
                  disabled={!scan?.codex.asarPath}
                  onAction={() => handleBackup("codex", scan?.codex.asarPath ?? null)}
                >
                  备份当前版本
                </BusyButton>
                <BusyButton busyKey="codex:Restore"
                  className="btn"
                  disabled={!scan?.codex.hasBackup}
                  onAction={() => handleRestore("codex", scan?.codex.asarPath ?? null)}
                >
                  一键还原
                </BusyButton>
                {scan?.os === "windows" && scan.codex.installKind === "portable" && (
                  <BusyButton busyKey="codex:LaunchCodexPortable"
                    className="btn"
                    disabled={!scan.codex.detected || !scan.codex.installRoot}
                    onAction={() => handleLaunchCodexPortable(scan.codex.installRoot ?? null)}
                  >
                    安全启动便携版
                  </BusyButton>
                )}
              </>
            )}
          </div>
          {!isCommunityFlavor && flavor?.clientPortal?.codexInProcessSidebar &&
            scan?.os === "windows" && scan.codex.installKind === "portable" && scan.codex.asarPath && (
              <CodexAccountSidebarSetup
                key={scan.codex.asarPath} asarPath={scan.codex.asarPath} privacyMode={privacyMode} actions={actions}
              />
            )}
          {scan?.codex.notes.map((n, i) => (
            <div className="note-box" key={i}>
              {maskSensitive(n, privacyMode)}
            </div>
          ))}
        </section>
    
        {/* Claude Card */}
        <section className="card">
          <div className="card-header">
            <h2 className="card-title">Claude Desktop / Code</h2>
            <span className={`status-badge ${scan?.claude.detected ? "status-ok" : "status-missing"}`}>
              {scan?.claude.detected ? `已检测到（${scan.claude.installKind}）` : "未检测到"}
            </span>
          </div>
          <ul className="meta-list">
            <li>
              <strong>安装路径：</strong>
              <span className="mono">{maskUrlOrPathField(scan?.claude.installRoot ?? null, privacyMode)}</span>
            </li>
            <li>
              <strong>前端包：</strong>
              <span className="mono">
                {maskUrlOrPathField(scan?.claude.frontendAsarPath ?? scan?.claude.appAsarPath ?? null, privacyMode)}
              </span>
            </li>
            <li>
              <strong>Claude Code：</strong>
              {scan?.claude.cliDetected ? "已检测到" : "未检测到"} ｜ <strong>残留检查：</strong>
              {scan?.claude.hasStaleApiKeyHelper ? "发现 apiKeyHelper 残留" : "正常"} ｜ <strong>版本绑定备份：</strong>
              {scan?.backupCheckPending && scan.claude.detected ? "校验中" : scan?.claude.hasBackup ? "已就绪" : "无可用备份"}
            </li>
          </ul>
          <div className="card-actions">
            <BusyButton busyKey="claude:InspectAsar"
              className="btn"
              disabled={!(scan?.claude.frontendAsarPath ?? scan?.claude.appAsarPath)}
              onAction={() =>
                handleInspectAsar(scan?.claude.frontendAsarPath ?? scan?.claude.appAsarPath ?? null)
              }
            >
              检查 ASAR 信息
            </BusyButton>
            {scan?.os === "windows" && scan.claude.installKind === "msix-store" && handleClaudePortableClone ? (
              <BusyButton busyKey="claude:ClaudePortableClone"
                className="btn btn-primary"
                disabled={!scan.claude.installRoot}
                onAction={() => handleClaudePortableClone(scan.claude.installRoot ?? null)}
              >
                创建便携副本
              </BusyButton>
            ) : (
              <>
                <BusyButton busyKey="claude:LocalizeClaude"
                  className="btn btn-primary"
                  disabled={!(scan?.claude.frontendAsarPath ?? scan?.claude.appAsarPath) || scan?.claude.installKind === "msix-store"}
                  onAction={() =>
                    handleLocalizeClaude(scan?.claude.frontendAsarPath ?? scan?.claude.appAsarPath ?? null)
                  }
                >
                  一键汉化
                </BusyButton>
                <BusyButton busyKey="claude:Backup"
                  className="btn"
                  disabled={!(scan?.claude.frontendAsarPath ?? scan?.claude.appAsarPath) || scan?.claude.installKind === "msix-store"}
                  onAction={() =>
                    handleBackup("claude", scan?.claude.frontendAsarPath ?? scan?.claude.appAsarPath ?? null)
                  }
                >
                  备份当前版本
                </BusyButton>
                <BusyButton busyKey="claude:Restore"
                  className="btn"
                  disabled={!scan?.claude.hasBackup || scan.claude.installKind === "msix-store"}
                  onAction={() =>
                    handleRestore("claude", scan?.claude.frontendAsarPath ?? scan?.claude.appAsarPath ?? null)
                  }
                >
                  一键还原
                </BusyButton>
              </>
            )}
          </div>
          {scan?.claude.cliDetected && (
            <div className="note-box" role="group" aria-label="Claude Code 原生状态栏">
              <p>Claude Code 官方 statusLine（零侵入状态栏，支持隐私遮罩）</p>
              <div className="card-actions">
                <BusyButton busyKey="claude:StatusLine" className="btn" onAction={handleApplyClaudeCodeStatusline}>
                  启用原生状态栏
                </BusyButton>
                <BusyButton busyKey="claude:StatusLine" className="btn" onAction={handleRemoveClaudeCodeStatusline}>
                  移除原生状态栏
                </BusyButton>
              </div>
            </div>
          )}
          {!isCommunityFlavor && flavor?.clientPortal?.clients?.claude &&
            scan?.os === "windows" && scan.claude.installKind !== "msix-store" && scan.claude.appAsarPath && (
              <div className="note-box" role="group" aria-label="Claude Desktop 进程内入口">
                {confirmClaudePortal ? (
                  <>
                    <p>
                      {confirmClaudePortal === "install"
                        ? "确认安装 Claude Desktop 进程内入口（系统托盘、应用菜单、3P 底栏与同窗口 1P/3P 切线）？"
                        : "确认移除 Claude Desktop 进程内入口？"}
                      <br />
                      {privacyMode ? "安装路径已隐藏" : scan.claude.installRoot}
                    </p>
                    <p>请先退出 Claude Desktop。操作会自动同步 Claude.exe 完整性哈希并保留版本绑定备份。</p>
                    <div className="card-actions">
                      <BusyButton
                        busyKey="claude:InProcessPortal"
                        className="btn btn-primary"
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
                      <button type="button" className="btn" onClick={() => setConfirmClaudePortal(null)}>取消</button>
                    </div>
                  </>
                ) : (
                  <div className="card-actions">
                    <button type="button" className="btn" onClick={() => setConfirmClaudePortal("install")}>
                      安装进程内托盘与底栏
                    </button>
                    <button type="button" className="btn" onClick={() => setConfirmClaudePortal("remove")}>
                      移除进程内入口
                    </button>
                  </div>
                )}
              </div>
            )}
          {scan?.claude.notes.map((n, i) => (
            <div className="note-box" key={i}>
              {maskSensitive(n, privacyMode)}
            </div>
          ))}
        </section>
    
        {/* Antigravity Card */}
        <section className="card">
          <div className="card-header">
            <h2 className="card-title">Antigravity Desktop</h2>
            <span className={`status-badge ${scan?.antigravity.detected ? "status-ok" : "status-missing"}`}>
              {scan?.antigravity.detected ? `已检测到（${scan.antigravity.installKind}）` : "未检测到"}
            </span>
          </div>
          <ul className="meta-list">
            <li>
              <strong>安装路径：</strong>
              <span className="mono">{maskUrlOrPathField(scan?.antigravity.installRoot ?? null, privacyMode)}</span>
            </li>
            <li>
              <strong>ASAR 文件：</strong>
              <span className="mono">{maskUrlOrPathField(scan?.antigravity.asarPath ?? null, privacyMode)}</span>
            </li>
            <li>
              <strong>发现缓存目录：</strong>
              {scan?.antigravity.cacheDirsFound ?? 0} 处 ｜ <strong>版本绑定备份：</strong>
              {scan?.backupCheckPending && scan.antigravity.detected ? "校验中" : scan?.antigravity.hasBackup ? "已就绪" : "无可用备份"}
            </li>
            <li>
              <strong>品牌标题策略：</strong>
              <select
                value={antigravityBrandMode}
                onChange={(e) => setAntigravityBrandMode(e.target.value as BrandTitleMode)}
                style={{ marginLeft: 6 }}
              >
                <option value="english">保持英文 Antigravity（默认）</option>
                <option value="hidden">隐藏左上角品牌标题</option>
                <option value="translated">显示中文品牌标题</option>
              </select>
            </li>
          </ul>
          <div className="card-actions">
            <BusyButton busyKey="antigravity:InspectAsar"
              className="btn"
              disabled={!scan?.antigravity.asarPath}
              onAction={() => handleInspectAsar(scan?.antigravity.asarPath ?? null)}
            >
              检查 ASAR 信息
            </BusyButton>
            <BusyButton busyKey="antigravity:LocalizeAntigravity"
              className="btn btn-primary"
              disabled={!scan?.antigravity.asarPath}
              onAction={() => handleLocalizeAntigravity(scan?.antigravity.asarPath ?? null)}
            >
              一键汉化
            </BusyButton>
            <BusyButton busyKey="antigravity:Backup"
              className="btn"
              disabled={!scan?.antigravity.asarPath}
              onAction={() => handleBackup("antigravity", scan?.antigravity.asarPath ?? null)}
            >
              备份当前版本
            </BusyButton>
            <BusyButton busyKey="antigravity:Restore"
              className="btn"
              disabled={!scan?.antigravity.hasBackup}
              onAction={() => handleRestore("antigravity", scan?.antigravity.asarPath ?? null)}
            >
              一键还原
            </BusyButton>
          </div>
          {!isCommunityFlavor && flavor?.clientPortal?.clients?.antigravity &&
            scan?.os === "windows" && scan.antigravity.asarPath && (
              <div className="note-box" role="group" aria-label="Antigravity 进程内底栏与原生网关">
                {confirmAgPortal ? (
                  <>
                    <p>
                      {confirmAgPortal === "install"
                        ? "确认安装 Antigravity 进程内固定底栏与原生网关切线（纯 ASAR，不改 Antigravity.exe）？"
                        : "确认移除 Antigravity 进程内固定底栏？"}
                      <br />
                      {privacyMode ? "安装路径已隐藏" : scan.antigravity.installRoot}
                    </p>
                    <p>请先退出 Antigravity Desktop。移除时若存在汉化将自动保留汉化，否则字节级还原原包。</p>
                    <div className="card-actions">
                      <BusyButton
                        busyKey="antigravity:InProcessPortal"
                        className="btn btn-primary"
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
                      <button type="button" className="btn" onClick={() => setConfirmAgPortal(null)}>取消</button>
                    </div>
                  </>
                ) : (
                  <div className="card-actions">
                    <button type="button" className="btn" onClick={() => setConfirmAgPortal("install")}>
                      安装进程内底栏与网关
                    </button>
                    <button type="button" className="btn" onClick={() => setConfirmAgPortal("remove")}>
                      移除进程内底栏
                    </button>
                  </div>
                )}
              </div>
            )}
          {scan?.antigravity.notes.map((n, i) => (
            <div className="note-box" key={i}>
              {maskSensitive(n, privacyMode)}
            </div>
          ))}
        </section>
      </div>
    
      {asarPreview && (
        <div className="banner">
          <strong>ASAR 文件信息：</strong>
          <span className="mono">{maskUrlOrPathField(asarPreview.path, privacyMode)}</span>
          <br />
          内嵌文件 <strong>{asarPreview.fileCount}</strong> · 外置解包文件{" "}
          <strong>{asarPreview.unpackedCount}</strong> · 符号链接 <strong>{asarPreview.symlinkCount}</strong>
          <br />
          文件头 SHA-256：<span className="mono">{asarPreview.headerSha256}</span>
        </div>
      )}

      <section className="card" style={{ marginTop: "1rem" }} aria-label="词库版本与 SHA-256 远程热更新">
        <div className="card-header">
          <h3 className="card-title">离线词库与 SHA-256 远程热更新</h3>
          <div className="card-actions">
            <BusyButton
              busyKey="packs:Refresh"
              className="btn"
              onAction={async () => {
                setShowPackUpdater(true);
                await handleRefreshActivePacks();
              }}
            >
              检查词库状态
            </BusyButton>
            {showPackUpdater && (
              <button type="button" className="btn" onClick={() => setShowPackUpdater(false)}>
                收起
              </button>
            )}
          </div>
        </div>
        {showPackUpdater && (
          <div style={{ marginTop: "0.75rem" }}>
            {activePacks && activePacks.length > 0 && (
              <ul className="meta-list">
                {activePacks.map((p) => (
                  <li key={`${p.app}-${p.locale}`}>
                    <strong>{p.app}</strong>（{p.locale}）：v{p.packVersion} ·{" "}
                    {p.sourceKind === "verified-override" ? "远程已校验覆盖" : "内置离线基线"} ·{" "}
                    {p.entryCount} 条 · <span className="mono">{p.sha256.slice(0, 12)}…</span>
                  </li>
                ))}
              </ul>
            )}
            <div className="note-box">
              仅在手动点击下方按钮时发起 HTTPS 请求；下载前强制校验清单 64 位 SHA-256 摘要，并逐包复核哈希与词库质检（占位符与受保护标识）后原子替换。
            </div>
            <div style={{ display: "grid", gap: "0.5rem", marginTop: "0.5rem" }}>
              <label>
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
              <label>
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
            <div className="card-actions" style={{ marginTop: "0.75rem" }}>
              <BusyButton
                busyKey="packs:SyncRemote"
                className="btn btn-primary"
                disabled={privacyMode || !manifestUrlInput.trim() || !manifestShaInput.trim()}
                onAction={() => handleSyncRemotePacks(manifestUrlInput.trim(), manifestShaInput.trim())}
              >
                下载并核验词库
              </BusyButton>
              <BusyButton
                busyKey="packs:ClearOverride"
                className="btn"
                onAction={() => handleClearOverridePacks()}
              >
                恢复内置离线词库
              </BusyButton>
            </div>
          </div>
        )}
      </section>
    </>
  );
}
