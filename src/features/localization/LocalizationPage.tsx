import { useEffect, useRef } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { AllAppsScanReport, BrandTitleMode } from "../../shared/ipc";
import { maskSensitive } from "../../shared/privacy";
import { useFlavor } from "../../app/FlavorContext";
import { CodexAccountSidebarSetup } from "./CodexAccountSidebarSetup";
import { LocalizationController } from "./useLocalization";

interface LocalizationPageProps {
  scan: AllAppsScanReport | null;
  privacyMode: boolean;
  actions: LocalizationController;
  focusCodex?: boolean;
  handleCodexPortableClone: (sourceRoot: string | null) => Promise<void>;
}

export function LocalizationPage({ scan, privacyMode, actions, focusCodex, handleCodexPortableClone }: LocalizationPageProps) {
  const { flavor } = useFlavor();
  const codexHeading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    if (focusCodex) codexHeading.current?.focus();
  }, [focusCodex]);
  const {
    asarPreview,
    antigravityBrandMode,
    setAntigravityBrandMode,
    handleInspectAsar,
    handleBackup,
    handleRestore,
    handleLocalizeCodex,
    handleLocalizeClaude,
    handleLocalizeAntigravity,
    handleLaunchCodexPortable,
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
              <span className="mono">{maskSensitive(scan?.codex.installRoot ?? null, privacyMode)}</span>
            </li>
            <li>
              <strong>ASAR 文件：</strong>
              <span className="mono">{maskSensitive(scan?.codex.asarPath ?? null, privacyMode)}</span>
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
          {flavor?.flavorId !== "community" && flavor?.clientPortal?.codexInProcessSidebar &&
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
              <span className="mono">{maskSensitive(scan?.claude.installRoot ?? null, privacyMode)}</span>
            </li>
            <li>
              <strong>前端包：</strong>
              <span className="mono">
                {maskSensitive(scan?.claude.frontendAsarPath ?? scan?.claude.appAsarPath ?? null, privacyMode)}
              </span>
            </li>
            <li>
              <strong>Claude Code：</strong>
              {scan?.claude.cliDetected ? "已检测到" : "未检测到"} ｜ <strong>残留检查：</strong>
              {scan?.claude.hasStaleApiKeyHelper ? "发现 apiKeyHelper 残留" : "正常"}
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
          </div>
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
              <span className="mono">{maskSensitive(scan?.antigravity.installRoot ?? null, privacyMode)}</span>
            </li>
            <li>
              <strong>ASAR 文件：</strong>
              <span className="mono">{maskSensitive(scan?.antigravity.asarPath ?? null, privacyMode)}</span>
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
          <span className="mono">{maskSensitive(asarPreview.path, privacyMode)}</span>
          <br />
          内嵌文件 <strong>{asarPreview.fileCount}</strong> · 外置解包文件{" "}
          <strong>{asarPreview.unpackedCount}</strong> · 符号链接 <strong>{asarPreview.symlinkCount}</strong>
          <br />
          文件头 SHA-256：<span className="mono">{asarPreview.headerSha256}</span>
        </div>
      )}
    </>
  );
}
