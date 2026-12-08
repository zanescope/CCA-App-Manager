import { useEffect, useState } from "react";
import { useFlavor } from "../../app/FlavorContext";
import { BusyButton } from "../../shared/BusyButton";
import type { AllAppsScanReport } from "../../shared/ipc";
import { maskSensitive } from "../../shared/privacy";
import { CodexAccountSidebarSetup } from "./CodexAccountSidebarSetup";
import { isRedundantMsixNote, needsPortableCopy, type ClientKey } from "./clientMetadata";
import type { LocalizationController } from "./useLocalization";

export interface ClientExtensionsBlockProps {
  client: ClientKey;
  scan: AllAppsScanReport | null;
  privacyMode: boolean;
  actions: LocalizationController;
  marginTop?: number;
}

export function ClientExtensionsBlock({
  client,
  scan,
  privacyMode,
  actions,
  marginTop,
}: ClientExtensionsBlockProps) {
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
    <div className="stack-sm" style={marginTop ? { marginTop } : undefined}>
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
            <div className="extension-title">Claude Code 原生状态栏（statusLine）</div>
            <div className="brand-sub">在终端显示实时状态，不修改原有配置，并自动遵循隐私模式</div>
          </div>
          <div className="card-actions mt-0">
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
            <div className="stack-xs full-width">
              <p className="m-0">
                {confirmClaudePortal === "install"
                  ? "确认安装 Claude Desktop 进程内入口（系统托盘、应用菜单、3P 底栏与同窗口 1P/3P 切线）？"
                  : "确认移除 Claude Desktop 进程内入口？"}
                <br />
                <span className="mono">{privacyMode ? "安装路径已隐藏" : scan.claude.installRoot}</span>
              </p>
              <p className="brand-sub m-0">
                请先退出 Claude Desktop。操作会自动同步 Claude.exe 完整性哈希并保留版本绑定备份。
              </p>
              <div className="card-actions mt-xxs">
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
                <div className="extension-title">Claude Desktop 进程内托盘与底栏</div>
                <div className="brand-sub">支持在窗口内切换官方与第三方线路，提供系统托盘菜单与余额查看入口</div>
              </div>
              <div className="card-actions mt-0">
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
            <div className="stack-xs full-width">
              <p className="m-0">
                {confirmAgPortal === "install"
                  ? "确认安装 Antigravity 应用内固定底栏与线路切换功能（仅修改资源包，不改动 Antigravity.exe）？"
                  : "确认移除 Antigravity 应用内固定底栏？"}
                <br />
                <span className="mono">{privacyMode ? "安装路径已隐藏" : scan.antigravity.installRoot}</span>
              </p>
              <p className="brand-sub m-0">
                请先退出 Antigravity Desktop。移除时若存在汉化将自动保留汉化，否则字节级还原原包。
              </p>
              <div className="card-actions mt-xxs">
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
                <div className="extension-title">Antigravity 进程内固定底栏与原生网关</div>
                <div className="brand-sub">在应用底部添加快捷开关与线路切换入口，不修改主程序文件</div>
              </div>
              <div className="card-actions mt-0">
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
        <div className="note-box mt-0" key={i}>
          {maskSensitive(n, privacyMode)}
        </div>
      ))}
    </div>
  );
}
