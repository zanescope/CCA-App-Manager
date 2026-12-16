import { useEffect, useState, type RefObject } from "react";
import { useFlavor } from "../../app/FlavorContext";
import { BusyButton } from "../../shared/BusyButton";
import type { AllAppsScanReport } from "../../shared/ipc";
import { CodexAccountSidebarSetup } from "./CodexAccountSidebarSetup";
import type { ClientKey } from "./clientMetadata";
import type { LocalizationController } from "./useLocalization";

export interface ClientExtensionsBlockProps {
  client: ClientKey;
  scan: AllAppsScanReport | null;
  privacyMode: boolean;
  actions: LocalizationController;
  codexSidebarTitleRef?: RefObject<HTMLDivElement | null>;
  /** Desktop in-app plugins now live inside ConnectionsPage; pass false to show only CLI extras. */
  includeDesktopPortals?: boolean;
}

export function ClientExtensionsBlock({
  client,
  scan,
  privacyMode,
  actions,
  codexSidebarTitleRef,
  includeDesktopPortals = true,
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

  const hasCodexSidebar = Boolean(
    includeDesktopPortals &&
      isCodex &&
      !isCommunityFlavor &&
      flavor?.clientPortal?.codexInProcessSidebar &&
      scan?.os === "windows" &&
      scan.codex.installKind === "portable" &&
      scan.codex.asarPath,
  );

  const hasClaudeStatusline = Boolean(isClaude && scan?.claude.cliDetected);

  const hasClaudePortal = Boolean(
    includeDesktopPortals &&
      isClaude &&
      !isCommunityFlavor &&
      flavor?.clientPortal?.clients?.claude &&
      scan?.os === "windows" &&
      scan.claude.installKind !== "msix-store" &&
      scan.claude.appAsarPath,
  );

  const hasAgPortal = Boolean(
    includeDesktopPortals &&
      isAg &&
      !isCommunityFlavor &&
      flavor?.clientPortal?.clients?.antigravity &&
      scan?.os === "windows" &&
      scan.antigravity.asarPath,
  );

  if (!hasCodexSidebar && !hasClaudeStatusline && !hasClaudePortal && !hasAgPortal) {
    return null;
  }

  return (
    <div className="stack-xs">
      {hasCodexSidebar && scan?.codex.asarPath && (
        <CodexAccountSidebarSetup
          key={scan.codex.asarPath}
          asarPath={scan.codex.asarPath}
          privacyMode={privacyMode}
          actions={actions}
          titleRef={codexSidebarTitleRef}
        />
      )}

      {hasClaudeStatusline && (
        <div className="extension-row" role="group" aria-label="Claude Code 状态栏">
          <div>
            <div className="extension-title">Claude Code 状态栏</div>
            <div className="inline-tip">在终端底部显示当前线路状态</div>
          </div>
          <div className="card-actions mt-0">
            <BusyButton busyKey="claude:StatusLine" className="btn btn-sm" onAction={handleApplyClaudeCodeStatusline}>
              启用原生状态栏
            </BusyButton>
            <BusyButton busyKey="claude:StatusLine" className="btn btn-text" onAction={handleRemoveClaudeCodeStatusline}>
              移除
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
                  ? "确认安装 Claude Desktop 应用内托盘与切线入口？"
                  : "确认移除 Claude Desktop 应用内入口？"}
                <br />
                <span className="mono">{privacyMode ? "安装路径已隐藏" : scan.claude.installRoot}</span>
              </p>
              <p className="inline-tip m-0">操作前请先退出 Claude Desktop。</p>
              <div className="card-actions mt-xxs">
                <BusyButton
                  busyKey="claude:InProcessPortal"
                  className="btn btn-primary btn-sm"
                  onAction={async () => {
                    const action = confirmClaudePortal;
                    try {
                      if (action === "install") {
                        await handleApplyClaudeInProcessPortal(scan.claude.appAsarPath, scan.claude.installRoot);
                      } else {
                        await handleRemoveClaudeInProcessPortal(scan.claude.appAsarPath, scan.claude.installRoot);
                      }
                    } finally {
                      setConfirmClaudePortal(null);
                    }
                  }}
                >
                  {confirmClaudePortal === "install" ? "确认安装" : "确认移除"}
                </BusyButton>
                <button type="button" className="btn btn-sm" onClick={() => setConfirmClaudePortal(null)}>
                  取消
                </button>
              </div>
            </div>
          ) : (
            <>
              <div>
                <div className="extension-title">Claude Desktop 进程内托盘与底栏</div>
                <div className="inline-tip">在应用内查看余额与切换线路</div>
              </div>
              <div className="card-actions mt-0">
                <button type="button" className="btn btn-sm" onClick={() => setConfirmClaudePortal("install")}>
                  安装进程内托盘与底栏
                </button>
                <button type="button" className="btn btn-text" onClick={() => setConfirmClaudePortal("remove")}>
                  移除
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
                  ? "确认安装 Antigravity 应用内底栏与切线入口？"
                  : "确认移除 Antigravity 应用内底栏？"}
                <br />
                <span className="mono">{privacyMode ? "安装路径已隐藏" : scan.antigravity.installRoot}</span>
              </p>
              <p className="inline-tip m-0">操作前请先退出 Antigravity。</p>
              <div className="card-actions mt-xxs">
                <BusyButton
                  busyKey="antigravity:InProcessPortal"
                  className="btn btn-primary btn-sm"
                  onAction={async () => {
                    const action = confirmAgPortal;
                    try {
                      if (action === "install") {
                        await handleApplyAntigravityInProcessPortal(scan.antigravity.asarPath, scan.antigravity.installRoot);
                      } else {
                        await handleRemoveAntigravityInProcessPortal(scan.antigravity.asarPath, scan.antigravity.installRoot);
                      }
                    } finally {
                      setConfirmAgPortal(null);
                    }
                  }}
                >
                  {confirmAgPortal === "install" ? "确认安装" : "确认移除"}
                </BusyButton>
                <button type="button" className="btn btn-sm" onClick={() => setConfirmAgPortal(null)}>
                  取消
                </button>
              </div>
            </div>
          ) : (
            <>
              <div>
                <div className="extension-title">Antigravity 应用内底栏与切线入口</div>
                <div className="inline-tip">在窗口底部添加快捷开关与线路切换</div>
              </div>
              <div className="card-actions mt-0">
                <button type="button" className="btn btn-sm" onClick={() => setConfirmAgPortal("install")}>
                  安装进程内底栏与网关
                </button>
                <button type="button" className="btn btn-text" onClick={() => setConfirmAgPortal("remove")}>
                  移除
                </button>
              </div>
            </>
          )}
        </div>
      )}
    </div>
  );
}
