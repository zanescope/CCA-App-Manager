import { BusyButton } from "../../shared/BusyButton";
import { extractUrlHost } from "../../shared/format";
import {
  installAntigravityAppPlugin,
  installCodexNativeMcpPlugin,
  type AntigravityAppPluginInstallResult,
  type ClientPortal,
  type CodexNativeMcpInstallReport,
  type PortalClient,
  type PortalPresentation,
} from "../../shared/ipc";
import { maskSensitive } from "../../shared/privacy";
import { Select, type SelectOption } from "../../ui/Select";
import {
  CLAUDE_ACCOUNT_ENTRY,
  CODEX_SETUP_OPTION,
  HOST_ENTRIES,
  macServicesEntry,
  PORTAL_CLIENTS,
} from "./portalCatalog";

interface PortalInstallSectionProps {
  mac: boolean;
  portal: ClientPortal;
  activeClient: PortalClient;
  presentation: PortalPresentation | "";
  codexSetupAvailable: boolean;
  showCodexSetup: boolean;
  hostPresentation: PortalPresentation | null | undefined;
  menuAvailable: boolean;
  canInstallAntigravityApp: boolean;
  canInstallCodexNativeMcp?: boolean;
  privacyMode: boolean;
  working: boolean;
  portalBusyKey: string;
  saved: string;
  installed: AntigravityAppPluginInstallResult | null;
  codexNativeMcp: CodexNativeMcpInstallReport | null;
  copied: boolean;
  notices: string[];
  onSelectPresentation: (value: PortalPresentation | "" | null) => void;
  onConfigureCodexSidebar: () => void;
  onSavePackage: () => Promise<void>;
  onInstalledChange: (result: AntigravityAppPluginInstallResult | null) => void;
  onCodexNativeMcpChange: (result: CodexNativeMcpInstallReport | null) => void;
  onCopyConnectorUrl: (url: string) => Promise<void>;
  onAuditUpdated?: () => void;
  run: (action: () => Promise<void>) => Promise<void>;
}

export function PortalInstallSection({
  mac,
  portal,
  activeClient,
  presentation,
  codexSetupAvailable,
  showCodexSetup,
  hostPresentation,
  menuAvailable,
  canInstallAntigravityApp,
  canInstallCodexNativeMcp,
  privacyMode,
  working,
  portalBusyKey,
  saved,
  installed,
  codexNativeMcp,
  copied,
  notices,
  onSelectPresentation,
  onConfigureCodexSidebar,
  onSavePackage,
  onInstalledChange,
  onCodexNativeMcpChange,
  onCopyConnectorUrl,
  onAuditUpdated,
  run,
}: PortalInstallSectionProps) {
  const hostEntry =
    activeClient === "claude" && portal.claudeAppMcpUrl ? CLAUDE_ACCOUNT_ENTRY : HOST_ENTRIES[activeClient];
  const services = macServicesEntry(portal.displayName);
  const selected =
    presentation === "macServicesMenu"
      ? services
      : presentation
        ? hostEntry
        : PORTAL_CLIENTS[activeClient];
  const claudeAppMcp = activeClient === "claude" && presentation === "sidebar" ? portal.claudeAppMcpUrl : null;
  const antigravityAppMcp =
    activeClient === "antigravity" && !presentation ? portal.antigravityAppMcpUrl : null;
  const quickInstall = canInstallAntigravityApp && activeClient === "antigravity" && !presentation;

  const macSidebar = mac && activeClient === "codex" && presentation === "sidebar";
  const macAppPlugin = mac && activeClient === "antigravity" && !presentation;
  const options: SelectOption[] = [
    ...(codexSetupAvailable ? [{ value: CODEX_SETUP_OPTION, label: "Codex 原侧栏" }] : []),
    { value: "", label: activeClient === "antigravity" ? "Antigravity App 插件" : "静态快捷入口" },
    ...(hostPresentation
      ? [{ value: hostPresentation, label: codexSetupAvailable ? "Codex 全局侧栏（兼容包）" : hostEntry.name }]
      : []),
    ...(menuAvailable ? [{ value: "macServicesMenu", label: services.name }] : []),
  ];

  return (
    <details className="portal-advanced-export" open={mac || undefined}>
      <summary className="portal-advanced-summary">
        {mac ? "安装客户端插件" : "高级：离线扩展包与兼容入口导出"}（{PORTAL_CLIENTS[activeClient].name}）
      </summary>
      <div className="portal-install">
        <div className="portal-install-head">
          <h3>
            {showCodexSetup
              ? "Codex 原侧栏"
              : presentation
                ? selected.name
                : `在 ${PORTAL_CLIENTS[activeClient].name} 中添加入口`}
          </h3>
          {(codexSetupAvailable || hostPresentation || menuAvailable) && (
            <div className="portal-inline-field">
              <label htmlFor="portal-presentation" className="portal-inline-label">
                入口方式
              </label>
              <Select
                id="portal-presentation"
                ariaLabel="入口方式"
                size="sm"
                className="portal-presentation-select"
                value={showCodexSetup ? CODEX_SETUP_OPTION : presentation}
                disabled={working}
                options={options}
                onChange={(value) =>
                  onSelectPresentation(value === CODEX_SETUP_OPTION ? null : (value as PortalPresentation | ""))
                }
              />
            </div>
          )}
        </div>

        {mac && activeClient === "claude" && !presentation && !portal.claudeAppMcpUrl && (
          <p>本版未配置远程账户面板。网关模式下，若客户端支持本地扩展，可安装 .mcpb 后从提示词列表打开服务链接。</p>
        )}
        {macAppPlugin && !antigravityAppMcp && <p>此插件仅提供服务链接。安装后请在 App 中启用。</p>}
        {macSidebar && canInstallCodexNativeMcp && (
          <p>免 Node 方式需要从固定位置打开工作台，再生成安装命令。也可使用下方 Node.js 安装包。</p>
        )}
        {showCodexSetup ? (
          <div className="portal-install-cta-row">
            <p className="portal-install-desc">
              请使用管理器登记的 Windows Codex 便携副本，预览并确认安装。完成后可关闭管理器，直接在 Codex 内查看余额与密钥状态。
            </p>
            <button
              type="button"
              className="btn btn-primary btn-sm"
              disabled={working}
              onClick={onConfigureCodexSidebar}
            >
              前往设置 Codex 原侧栏
            </button>
          </div>
        ) : quickInstall ? (
          <>
            <div className="portal-install-cta-row">
              <p className="portal-install-desc">
                安装到当前用户的插件目录，各版本共享。安装后在 App 的「自定义 → 已安装」查看或移除。
              </p>
              <BusyButton
                className="btn btn-primary btn-sm"
                busyKey={portalBusyKey}
                disabled={working}
                onAction={() =>
                  run(async () => {
                    onInstalledChange(null);
                    onInstalledChange(await installAntigravityAppPlugin());
                    onAuditUpdated?.();
                  })
                }
              >
                安装到 Antigravity App
              </BusyButton>
            </div>
            {installed && (
              <p role="status">
                {installed === "installed"
                  ? "插件已安装。请在 Antigravity App 的「自定义 → 已安装」核对。"
                  : "插件已存在或安装位置已占用。请在 Antigravity App 的「自定义 → 已安装」核对。"}
              </p>
            )}
            <details className="details-box">
              <summary>手动安装说明</summary>
              <p>{macAppPlugin
                ? <>将 ZIP 解压为独立文件夹，直接在该文件夹内看到 plugin.json 后，将整个文件夹放入 <code>~/.gemini/config/plugins/</code>。保留已有插件。</>
                : selected.install}</p>
            </details>
          </>
        ) : (
          <div className="portal-install-cta-row">
            <p className="portal-install-desc">{selected.install}</p>
            <BusyButton
              className="btn btn-sm"
              busyKey={portalBusyKey}
              disabled={working}
              onAction={() => run(onSavePackage)}
            >
              {claudeAppMcp ? "保存连接器说明" : "保存入口安装包"}
            </BusyButton>
          </div>
        )}

        {antigravityAppMcp && (
          <div className="stack-xs mt-xxs">
            <div className="surface-muted">
              <p>
                在 App 左侧「插件」打开账户面板。服务商启用右侧面板后，收起左栏时也可从右上角「⋯ → 插件」打开。
                {privacyMode ? "服务商主机已隐藏。" : `服务商主机 ${extractUrlHost(antigravityAppMcp)}。`}
              </p>
            </div>
            <details className="details-box">
              <summary>遇到插件未出现、需授权或加载失败？查看排查步骤</summary>
              <div className="stack-xs">
                <p>
                  若服务需要授权，在 App 中打开「自定义 → 已安装 → 插件详情 → Accounts（账户）」，也可点击「Go to Accounts」。选择对应服务并按 App 提示在浏览器授权，收到授权码后填回 App。
                </p>
                <p>首次安装后，若「已安装」列出插件但左侧账户入口尚未出现，从插件的「⋯」菜单停用后重新启用。</p>
                <p>
                  账户面板加载失败或无法刷新时，请在「插件 → 已安装」打开此插件，进入「MCP」，从账户服务的「⋯」菜单选择「Restart（重启）」。重启后，从左侧重新打开全页面板。右侧面板需先关闭旧标签再打开。
                </p>
                <p>
                  找不到重启项或重启后仍无法查询时，从插件的「⋯」菜单停用后重新启用，再打开面板。入口仍未出现、连接一直显示 Starting… 或重试后仍无法查询时，请完全退出 Antigravity App 再打开。
                </p>
              </div>
            </details>
          </div>
        )}

        {claudeAppMcp && (
          <>
            <p>
              {privacyMode ? "连接器地址已隐藏。" : <>服务商主机 <bdi>{extractUrlHost(claudeAppMcp)}</bdi>。</>}
            </p>
            <div>
              <BusyButton
                className="btn"
                busyKey={portalBusyKey}
                disabled={working}
                onAction={() => run(() => onCopyConnectorUrl(claudeAppMcp))}
              >
                复制连接器地址
              </BusyButton>
            </div>
            {copied && <p role="status">已复制连接器地址。</p>}
            <details className="details-box">
              <summary>我使用 Claude 第三方 API（3P）</summary>
              <ol>
                <li>在 Claude 的「Configure Third-Party Inference…」打开当前配置，在 Connectors 添加连接器。</li>
                <li>
                  选择 Streamable HTTP，粘贴复制的地址。
                  {portal.claudeAppOAuth && (
                    <>在 OAuth 设置中选择「Bring your own client」，按「保存连接器说明」中的配置文件填写公开注册信息。</>
                  )}
                  点击「Test this connection」验证连接，再在 Claude 中应用并重启。
                </li>
                {portal.claudeAppOAuth && (
                  <li>重启后打开「Customize → Connectors」，在该连接器右侧点「Connect」，在浏览器完成授权。</li>
                )}
                <li>
                  在该配置的会话中启用连接器。
                  {!portal.claudeAppOAuth && "如提示授权，按服务商指引完成。"}
                  请 Claude 打开账户面板，提示使用账户工具时选择「Allow once」。
                </li>
                <li>
                  若左栏会话的「⋯」菜单提供 Pin（固定），将账户会话固定起来。Claude 仍在运行时，从 Pinned（已固定）点击同一会话返回面板，需要时点 Expand view（展开视图）再刷新。若重启后未看到面板，在原会话重新请 Claude 打开账户面板。
                </li>
              </ol>
              <p>连接器测试通过后，若面板仍显示加载错误，请让部署管理员核对 Claude 的 MCP Apps 渲染策略。</p>
            </details>
            <p>连接成功后，关闭管理器也可以在 Claude 内查询。</p>
          </>
        )}

        {presentation === "sidebar" && portal.statusEnabled && !claudeAppMcp && (
          <p>
            {activeClient === "codex"
              ? "保持本发行版管理器运行，在 Codex 侧栏打开插件即可查看本机余额与密钥状态。隐私模式会隐藏余额。"
              : "在侧栏选择「在管理器查看余额与密钥状态」，即可查看这台设备上的 Claude 线路。"}
          </p>
        )}

        {!showCodexSetup &&
          activeClient === "codex" &&
          presentation === "sidebar" &&
          canInstallCodexNativeMcp && (
            <div className="mb-xs">
              <BusyButton
                className="btn btn-primary btn-sm"
                busyKey={portalBusyKey}
                disabled={working}
                onAction={() =>
                  run(async () => {
                    onCodexNativeMcpChange(null);
                    onCodexNativeMcpChange(await installCodexNativeMcpPlugin());
                    onAuditUpdated?.();
                  })
                }
              >
                {mac ? "生成免 Node 安装命令" : "本机免 Node 部署原生 MCP 侧栏"}
              </BusyButton>
              <p className="inline-tip">原生 MCP 侧栏安装到当前用户目录，各版本共享。</p>
              {codexNativeMcp && (
                <p role="status">
                  {mac
                    ? "插件文件已就绪，仍需在终端执行安装命令，再到 Codex 插件列表核对。"
                    : codexNativeMcp.alreadyInstalled
                    ? "免 Node 原生 MCP 侧栏插件已就绪。"
                    : "已部署免 Node 原生 MCP 侧栏插件（无需 Node.js 与 CCA 常驻）。"}
                  <br />
                  {mac && privacyMode ? (
                    "关闭隐私模式后可查看命令。"
                  ) : (
                    <code style={{ overflowWrap: "anywhere" }}>{maskSensitive(codexNativeMcp.marketplaceCommand, privacyMode)}</code>
                  )}
                </p>
              )}
            </div>
          )}

        {quickInstall && (
          <div className="portal-install-footer-actions">
            <BusyButton
              className="btn btn-sm"
              busyKey={portalBusyKey}
              disabled={working}
              onAction={() => run(onSavePackage)}
            >
              保存入口安装包
            </BusyButton>
          </div>
        )}
        {saved && (
          <p role="status">
            已保存到系统下载目录：{saved}
            {mac && !claudeAppMcp && presentation !== "macServicesMenu" &&
              !(activeClient === "claude" && presentation === "sidebar") && "。还需在客户端安装。"}
          </p>
        )}
        {notices.length > 0 && (
          <ul className="portal-notices-list" aria-label="平台支持说明">
            {notices.map((note) => (
              <li key={note}>{note}</li>
            ))}
          </ul>
        )}
      </div>
    </details>
  );
}
