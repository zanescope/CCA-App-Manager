import { useEffect, useState, type ReactNode } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { ClientPortalStatus, type PortalStatusResult } from "./ClientPortalStatus";
import {
  activateClientPortalAction, exportClientPortalPackage, getConnectionStatus, installAntigravityAppPlugin, installCodexNativeMcpPlugin,
  type AllAppsScanReport, type AntigravityAppPluginInstallResult, type ClientPortal, type CodexNativeMcpInstallReport,
  type ConnectionClient, type PortalAction, type PortalClient, type PortalPresentation,
} from "../../shared/ipc";
import { resolveFailure } from "../../shared/errorCopy";
import { maskSensitive } from "../../shared/privacy";
import { useCopyFeedback } from "../../shared/useCopyFeedback";
import { ClientBrandLogo } from "../../ui/Icons";
import { Select, type SelectOption } from "../../ui/Select";

const clients = {
  codex: { name: "Codex Desktop", install: <>解压后进入保留目录，运行 <code>codex plugin marketplace add .</code>，然后从 Codex 插件目录选择该本地市场中的插件并安装。</> },
  claude: { name: "Claude Desktop", install: "在 Claude 的「设置 → 桌面应用 → 扩展旁的管理 → 高级设置 → 安装扩展」中选择下载的 .mcpb 文件。旧版从「设置 → 扩展」进入高级设置。安装后，可从聊天的提示词列表打开入口。" },
  antigravity: { name: "Antigravity App", install: <>将解压后的插件文件夹放入 <code>~/.gemini/config/plugins/</code>，然后在 App 的「自定义 → 已安装」打开插件详情。Windows 可在资源管理器地址栏输入 <code>%USERPROFILE%\.gemini\config\plugins</code>。</> },
} satisfies Record<PortalClient, { name: string; install: ReactNode }>;

const hostEntries = {
  codex: { name: "Codex 全局侧栏", install: "准备好 Node.js，解压并添加本地插件市场。安装侧栏插件后，在支持全局入口的 Codex 中打开。移除时卸载该插件并移除其本地市场。" },
  claude: { name: "Claude 侧栏连接器", install: "解压并按包内说明将连接器部署到自己的 HTTPS 服务。在已开通统一体验与侧栏入口的 Claude 账户中添加远程连接器，从 Artifacts 固定到侧栏。移除时取消固定并断开连接器。" },
  antigravity: { name: "Antigravity IDE 右侧状态栏", install: "在 Antigravity IDE 的扩展视图选择「从 VSIX 安装」。启用后在右侧状态栏打开入口，可在扩展视图禁用或卸载。" },
};

const claudeAccountEntry = {
  name: "Claude 账户面板",
  install: "使用 Claude Desktop 标准版时，从左侧打开「Plugins → Add → Add custom connector」，粘贴地址并按提示授权。之后可从 Artifacts 打开账户面板，支持固定的账户可将面板固定到侧栏。",
};

const macServices = {
  name: "macOS「服务」菜单",
  install: "解压 ZIP，将包内 .workflow 放入 Mac 的 ~/Library/Services。回到目标客户端，在应用菜单的「服务」中选择切回官方订阅，再在管理器预览并确认。移除此工作流即可卸载。需要匹配发行版已注册 cca://。",
};

function availableAction(action: PortalAction, client: PortalClient) {
  return action.id !== "homepage" &&
    (action.kind === "open_url" || (action.kind === "manager_deep_link" && client !== "antigravity"));
}

export function availablePortalClients(portal?: ClientPortal | null) {
  return (Object.keys(clients) as PortalClient[]).filter(client =>
    portal?.clients[client] && ((client === "antigravity" && Boolean(portal.antigravityAppMcpUrl))
      || portal.actions.some(action => availableAction(action, client))));
}

function safeUrlHost(raw: string): string {
  try {
    return new URL(raw).host || raw;
  } catch {
    return raw;
  }
}

const codexSetupOption = "codex-native-sidebar";

type Props = {
  portal: ClientPortal;
  available: PortalClient[];
  initialClient?: PortalClient;
  /** Optional single-client lock for embedding inside Scheme V vendor tabs */
  lockedClient?: PortalClient;
  /** Optional local read-only scan snapshot used strictly for local status badges & OS filtering */
  scan?: AllAppsScanReport | null;
  privacyMode: boolean;
  canInstallAntigravityApp: boolean;
  canInstallCodexNativeMcp?: boolean;
  canConfigureCodexSidebar: boolean;
  onConfigureCodexSidebar: () => void;
  onConfigureClient?: (client: PortalClient) => void;
  onSwitchQueued: () => void;
  onAuditUpdated?: () => void;
};
export function ClientPortalPage({
  portal, available, initialClient, lockedClient, scan = null, privacyMode, canInstallAntigravityApp, canInstallCodexNativeMcp,
  canConfigureCodexSidebar, onConfigureCodexSidebar, onConfigureClient, onSwitchQueued, onAuditUpdated,
}: Props) {
  const [client, setClient] = useState(lockedClient ?? initialClient ?? available[0]);
  const [packageChoice, setPackageChoice] = useState<PortalPresentation | "" | null>(null);
  const [saved, setSaved] = useState("");
  const [installed, setInstalled] = useState<AntigravityAppPluginInstallResult | null>(null);
  const [codexNativeMcp, setCodexNativeMcp] = useState<CodexNativeMcpInstallReport | null>(null);
  const [portalStatus, setPortalStatus] = useState<PortalStatusResult | null>(null);
  const [fallbackSlot, setFallbackSlot] = useState<"Official" | "Provider" | null>(null);
  const { copiedKey, copy: copyUrl, clear: clearCopied } = useCopyFeedback<"connector">(1800);
  const copied = copiedKey === "connector";
  const [failure, setFailure] = useState<{ message: string; detail: string | null } | null>(null);
  const [workingByClient, setWorkingByClient] = useState<Partial<Record<PortalClient, number>>>({});

  useEffect(() => {
    if (lockedClient && lockedClient !== client) {
      setClient(lockedClient);
      setPackageChoice(null);
      setSaved("");
      setInstalled(null);
      setCodexNativeMcp(null);
      setPortalStatus(null);
      setFallbackSlot(null);
      clearCopied();
      setFailure(null);
    }
  }, [lockedClient, client, clearCopied]);

  const activeClient = lockedClient ?? client;
  const actions = activeClient ? portal.actions.filter(action => availableAction(action, activeClient)) : [];
  const webActions = actions.filter(action => action.kind === "open_url");
  const switchActions = actions.filter(action => action.kind === "manager_deep_link");
  const officialSwitchAction = switchActions.find(a => a.id === "switch_official");
  const providerSwitchAction = switchActions.find(a => a.id === "switch_saved_provider");
  const needsFallbackSlotRead = Boolean(
    activeClient && !portal.statusEnabled && officialSwitchAction && providerSwitchAction,
  );

  useEffect(() => {
    if (!needsFallbackSlotRead || !activeClient) {
      setFallbackSlot(null);
      return;
    }
    let cancelled = false;
    const connClient: ConnectionClient =
      activeClient === "claude" ? "claude-desktop" : activeClient === "codex" ? "codex" : "antigravity";
    void getConnectionStatus(connClient)
      .then((res) => {
        if (!cancelled) {
          setFallbackSlot(res.slot === "Official" ? "Official" : res.slot === "Provider" ? "Provider" : null);
        }
      })
      .catch(() => {
        if (!cancelled) setFallbackSlot(null);
      });
    return () => {
      cancelled = true;
    };
  }, [needsFallbackSlotRead, activeClient]);

  if (!activeClient) return null;

  const isWindowsHost = scan?.os === "windows";
  const codexSetupAvailable = canConfigureCodexSidebar && activeClient === "codex";
  const showCodexSetup = codexSetupAvailable && packageChoice === null;
  const presentation = packageChoice ?? (activeClient === "claude" && portal.claudeAppMcpUrl ? "sidebar" : "");

  const selectPortalClient = (target: PortalClient) => {
    if (target === activeClient) return;
    setClient(target);
    setPackageChoice(null);
    setSaved("");
    setInstalled(null);
    setCodexNativeMcp(null);
    setPortalStatus(null);
    setFallbackSlot(null);
    clearCopied();
    setFailure(null);
  };

  const working = Boolean(workingByClient[activeClient]);
  const portalBusyKey = `client-portal-action:${activeClient}`;

  async function run(action: () => Promise<void>) {
    const targetClient = activeClient;
    setWorkingByClient((prev) => ({ ...prev, [targetClient]: (prev[targetClient] ?? 0) + 1 }));
    setFailure(null);
    try { await action(); }
    catch (err) { setFailure(resolveFailure(err, "未能完成操作，请重试。")); }
    finally {
      setWorkingByClient((prev) => ({
        ...prev,
        [targetClient]: Math.max(0, (prev[targetClient] ?? 1) - 1),
      }));
    }
  }
  async function save() {
    setPackageChoice(presentation);
    setSaved("");
    const filename = presentation
      ? await exportClientPortalPackage(activeClient, presentation)
      : await exportClientPortalPackage(activeClient);
    setSaved(filename);
  }
  const requested = portal.requestedHostPlacements ?? [];
  const menuRequested = activeClient === "codex" ? requested.includes("codexNativeMenu")
    : activeClient === "claude" && requested.includes("claudeNativeMenu");
  const menuAvailable = menuRequested && !isWindowsHost;
  const hostPresentation = portal.presentations?.[activeClient];
  const hostEntry = activeClient === "claude" && portal.claudeAppMcpUrl ? claudeAccountEntry : hostEntries[activeClient];
  const selected = presentation === "macServicesMenu" ? macServices : presentation ? hostEntry : clients[activeClient];
  const claudeAppMcp = activeClient === "claude" && presentation === "sidebar" ? portal.claudeAppMcpUrl : null;
  const antigravityAppMcp = activeClient === "antigravity" && !presentation ? portal.antigravityAppMcpUrl : null;
  const quickInstall = canInstallAntigravityApp && activeClient === "antigravity" && !presentation;
  const notices: string[] = [];
  if (!isWindowsHost) {
    if (menuAvailable) {
      notices.push("可导出 macOS 服务。");
      if (activeClient === "codex" && portal.codexInProcessSidebar) {
        notices.push("在受支持的 Windows 便携副本安装原侧栏后，可从「视图」打开账户与线路。");
      } else if (activeClient === "claude") {
        notices.push("Windows 原生应用菜单尚未接入。");
      }
    }
    if (activeClient === "claude" && requested.includes("claudeTray")) notices.push("Claude 现有系统托盘尚未接入。");
    if (activeClient === "antigravity" && requested.includes("antigravityDesktopStatusBar")) notices.push("独立 Antigravity Desktop 的状态栏尚未接入。");
  }

  const activeSwitchAction: PortalAction | null =
    officialSwitchAction && providerSwitchAction
      ? (portal.statusEnabled ? portalStatus?.mode === "official" : fallbackSlot === "Official")
        ? providerSwitchAction
        : officialSwitchAction
      : (officialSwitchAction ?? providerSwitchAction ?? null);

  const routeToggleControl: ReactNode = activeSwitchAction ? (
    <BusyButton
      key={activeSwitchAction.id}
      className="btn btn-sm"
      busyKey={portalBusyKey}
      disabled={working}
      title="在接口配置中预览并确认"
      onAction={() => run(async () => {
        await activateClientPortalAction(activeClient, activeSwitchAction.id);
        onSwitchQueued();
      })}
    >
      {activeSwitchAction.label}
    </BusyButton>
  ) : activeClient === "antigravity" && portal.statusEnabled && onConfigureClient ? (
    <button
      type="button"
      className="btn btn-sm"
      disabled={working}
      onClick={() => onConfigureClient("antigravity")}
    >
      前往配置接口
    </button>
  ) : null;

  const localSummaryFor = (id: PortalClient): { detected: boolean; meta: string; pluginInstalled: boolean } | null => {
    if (!scan) return null;
    if (id === "claude") {
      const detected = Boolean(scan.claude.detected);
      const pluginInstalled = Boolean(scan.claude.portalInstalled);
      const ver = scan.claude.appVersion ? `v${scan.claude.appVersion}` : "";
      const meta = !detected
        ? "未安装"
        : [ver, pluginInstalled ? "配置插件已装" : "未装配置插件"].filter(Boolean).join(" · ");
      return { detected, meta, pluginInstalled };
    }
    if (id === "codex") {
      const detected = Boolean(scan.codex.detected);
      const pluginInstalled = Boolean(scan.codex.portalInstalled);
      const ver = scan.codex.appVersion ? `v${scan.codex.appVersion}` : "";
      const meta = !detected
        ? "未安装"
        : [ver, pluginInstalled ? "配置插件已装" : "未装配置插件"].filter(Boolean).join(" · ");
      return { detected, meta, pluginInstalled };
    }
    const detected = Boolean(scan.antigravity.detected);
    const pluginInstalled = Boolean(scan.antigravity.portalInstalled);
    const ver = scan.antigravity.appVersion ? `v${scan.antigravity.appVersion}` : "";
    const meta = !detected
      ? "未安装"
      : [ver, pluginInstalled ? "配置插件已装" : "未装配置插件"].filter(Boolean).join(" · ");
    return { detected, meta, pluginInstalled };
  };

  return (
    <section className="card card-compact client-portal" aria-labelledby="portal-title">
      <header className="portal-header">
        <div className="portal-title-group">
          <h2 className="card-title portal-title" id="portal-title">
            {portal.badgeIconDataUrl && <img className="brand-logo" src={portal.badgeIconDataUrl} alt="" />}
            <span>{portal.displayName}</span>
          </h2>
          <span className="portal-subtitle">账户总览与快捷控制台</span>
        </div>
      </header>

      {!lockedClient && (
        <div
          id="portal-client"
          data-value={activeClient}
          className="portal-client-grid"
          role="tablist"
          aria-label="客户端总览"
        >
          {available.map((id) => {
            const isSelected = id === activeClient;
            const info = localSummaryFor(id);
            return (
              <button
                key={id}
                type="button"
                role="tab"
                data-value={id}
                aria-selected={isSelected}
                className={`portal-client-card${isSelected ? " active" : ""}`}
                onClick={() => selectPortalClient(id)}
              >
                <span className="portal-client-card-head">
                  <span className="portal-client-card-name">
                    <span className="client-logo-glyph" aria-hidden="true">
                      <ClientBrandLogo client={id} size={15} />
                    </span>
                    <span>{clients[id].name}</span>
                  </span>
                  {info && (
                    <span
                      className={`status-dot ${info.detected ? "detected" : "missing"}`}
                      aria-hidden="true"
                    />
                  )}
                </span>
                {info && (
                  <span className="portal-client-card-meta">{info.meta}</span>
                )}
              </button>
            );
          })}
        </div>
      )}

      {webActions.length > 0 && (
        <div className="portal-section-block">
          <div className="portal-section-label">账户快捷服务</div>
          <div className="portal-actions" aria-label="服务商操作">
            {webActions.map(action => (
              <div key={action.id} className="portal-action-tile">
                <BusyButton
                  className="btn btn-sm portal-action-btn"
                  busyKey={portalBusyKey}
                  disabled={working}
                  onAction={() => run(async () => {
                    await activateClientPortalAction(activeClient, action.id);
                  })}
                >
                  {action.label}
                </BusyButton>
                <small className="portal-action-meta">
                  {privacyMode ? "目标主机已隐藏" : safeUrlHost(action.url)}
                </small>
              </div>
            ))}
          </div>
        </div>
      )}

      {portal.statusEnabled ? (
        <ClientPortalStatus
          key={activeClient}
          client={activeClient}
          privacyMode={privacyMode}
          disabled={working}
          onStatusChange={setPortalStatus}
          onHomepage={() => run(() => activateClientPortalAction(activeClient, "homepage"))}
          extraActions={routeToggleControl}
        />
      ) : (
        routeToggleControl && (
          <div className="portal-route-bar" aria-label="快捷线路切换">
            <span className="portal-route-bar-label">
              当前客户端（{clients[activeClient].name}）
            </span>
            <div className="portal-route-bar-actions">{routeToggleControl}</div>
          </div>
        )
      )}

      <details className="portal-advanced-export">
        <summary className="portal-advanced-summary">
          高级：离线扩展包与兼容入口导出（{clients[activeClient].name}）
        </summary>
        <div className="portal-install">
          <div className="portal-install-head">
            <h3>{showCodexSetup ? "Codex 原侧栏" : presentation ? selected.name : `在 ${clients[activeClient].name} 中添加入口`}</h3>
            {(codexSetupAvailable || hostPresentation || menuAvailable) && (
              <div className="portal-inline-field">
                <label htmlFor="portal-presentation" className="portal-inline-label">入口方式</label>
                <Select
                  id="portal-presentation"
                  ariaLabel="入口方式"
                  size="sm"
                  className="portal-presentation-select"
                  value={showCodexSetup ? codexSetupOption : presentation}
                  disabled={working}
                  options={
                    [
                      ...(codexSetupAvailable ? [{ value: codexSetupOption, label: "Codex 原侧栏" }] : []),
                      { value: "", label: activeClient === "antigravity" ? "Antigravity App 插件" : "静态快捷入口" },
                      ...(hostPresentation
                        ? [{ value: hostPresentation, label: codexSetupAvailable ? "Codex 全局侧栏（兼容包）" : hostEntry.name }]
                        : []),
                      ...(menuAvailable ? [{ value: "macServicesMenu", label: macServices.name }] : []),
                    ] satisfies SelectOption[]
                  }
                  onChange={(value) => {
                    setPackageChoice(value === codexSetupOption ? null : (value as PortalPresentation | ""));
                    setSaved("");
                    setInstalled(null);
                    setCodexNativeMcp(null);
                    clearCopied();
                    setFailure(null);
                  }}
                />
              </div>
            )}
          </div>
          {showCodexSetup ? (
            <div className="portal-install-cta-row">
              <p className="portal-install-desc">请使用管理器登记的 Windows Codex 便携副本，预览并确认安装。完成后可关闭管理器，直接在 Codex 内查看余额与密钥状态。</p>
              <button type="button" className="btn btn-primary btn-sm" disabled={working} onClick={onConfigureCodexSidebar}>
                前往设置 Codex 原侧栏
              </button>
            </div>
          ) : quickInstall ? (
            <>
              <div className="portal-install-cta-row">
                <p className="portal-install-desc">安装到当前用户的插件目录。安装后在 App 的「自定义 → 已安装」查看或移除。</p>
                <BusyButton className="btn btn-primary btn-sm" busyKey={portalBusyKey} disabled={working} onAction={() => run(async () => {
                  setInstalled(null);
                  setInstalled(await installAntigravityAppPlugin());
                  onAuditUpdated?.();
                })}>安装到 Antigravity App</BusyButton>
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
                <p>{selected.install}</p>
              </details>
            </>
          ) : (
            <div className="portal-install-cta-row">
              <p className="portal-install-desc">{selected.install}</p>
              <BusyButton className="btn btn-sm" busyKey={portalBusyKey} disabled={working} onAction={() => run(save)}>
                {claudeAppMcp ? "保存连接器说明" : "保存入口安装包"}
              </BusyButton>
            </div>
          )}
        {antigravityAppMcp && (
          <div style={{ display: "flex", flexDirection: "column", gap: 8, marginTop: 4 }}>
            <div className="surface-muted">
              <p>在 App 左侧「插件」打开账户面板。服务商启用右侧面板后，收起左栏时也可从右上角「⋯ → 插件」打开。{privacyMode ? "服务商主机已隐藏。" : `服务商主机 ${safeUrlHost(antigravityAppMcp)}。`}</p>
            </div>
            <details className="details-box">
              <summary>遇到插件未出现、需授权或加载失败？查看排查步骤</summary>
              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                <p>若服务需要授权，在 App 中打开「自定义 → 已安装 → 插件详情 → Accounts（账户）」，也可点击「Go to Accounts」。选择对应服务并按 App 提示在浏览器授权，收到授权码后填回 App。</p>
                <p>首次安装后，若「已安装」列出插件但左侧账户入口尚未出现，从插件的「⋯」菜单停用后重新启用。</p>
                <p>账户面板加载失败或无法刷新时，请在「插件 → 已安装」打开此插件，进入「MCP」，从账户服务的「⋯」菜单选择「Restart（重启）」。重启后，从左侧重新打开全页面板。右侧面板需先关闭旧标签再打开。</p>
                <p>找不到重启项或重启后仍无法查询时，从插件的「⋯」菜单停用后重新启用，再打开面板。入口仍未出现、连接一直显示 Starting… 或重试后仍无法查询时，请完全退出 Antigravity App 再打开。</p>
              </div>
            </details>
          </div>
        )}
        {claudeAppMcp && (
          <>
            <p>{privacyMode ? "连接器地址已隐藏。" : <>服务商主机 <bdi>{safeUrlHost(claudeAppMcp)}</bdi>。</>}</p>
            <div>
              <BusyButton className="btn" busyKey={portalBusyKey} disabled={working} onAction={() => run(async () => {
                clearCopied();
                const ok = await copyUrl("connector", claudeAppMcp);
                if (!ok) throw new Error("clipboard unavailable");
              })}>复制连接器地址</BusyButton>
            </div>
            {copied && <p role="status">已复制连接器地址。</p>}
            <details className="details-box">
              <summary>我使用 Claude 第三方 API（3P）</summary>
              <ol>
                <li>在 Claude 的「Configure Third-Party Inference…」打开当前配置，在 Connectors 添加连接器。</li>
                <li>
                  选择 Streamable HTTP，粘贴复制的地址。
                  {portal.claudeAppOAuth && <>在 OAuth 设置中选择「Bring your own client」，按「保存连接器说明」中的配置文件填写公开注册信息。</>}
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
                <li>若左栏会话的「⋯」菜单提供 Pin（固定），将账户会话固定起来。Claude 仍在运行时，从 Pinned（已固定）点击同一会话返回面板，需要时点 Expand view（展开视图）再刷新。若重启后未看到面板，在原会话重新请 Claude 打开账户面板。</li>
              </ol>
              <p>连接器测试通过后，若面板仍显示加载错误，请让部署管理员核对 Claude 的 MCP Apps 渲染策略。</p>
            </details>
            <p>连接成功后，关闭管理器也可以在 Claude 内查询。</p>
          </>
        )}
        {presentation === "sidebar" && portal.statusEnabled && !claudeAppMcp && (
          <p>{activeClient === "codex"
            ? "保持本发行版管理器运行，在 Codex 侧栏打开插件即可查看本机余额与密钥状态。隐私模式会隐藏余额。"
            : "在侧栏选择「在管理器查看余额与密钥状态」，即可查看这台设备上的 Claude 线路。"}</p>
        )}
        {!showCodexSetup && activeClient === "codex" && presentation === "sidebar" && canInstallCodexNativeMcp && (
          <div style={{ marginBottom: 4 }}>
            <BusyButton
              className="btn btn-primary btn-sm"
              busyKey={portalBusyKey}
              disabled={working}
              onAction={() => run(async () => {
                setCodexNativeMcp(null);
                setCodexNativeMcp(await installCodexNativeMcpPlugin());
                onAuditUpdated?.();
              })}
            >
              本机免 Node 部署原生 MCP 侧栏
            </BusyButton>
            {codexNativeMcp && (
              <p role="status">
                {codexNativeMcp.alreadyInstalled ? "免 Node 原生 MCP 侧栏插件已就绪。" : "已部署免 Node 原生 MCP 侧栏插件（无需 Node.js 与 CCA 常驻）。"}
                <br />
                <code>{maskSensitive(codexNativeMcp.marketplaceCommand, privacyMode)}</code>
              </p>
            )}
          </div>
        )}
        {quickInstall && (
          <div className="portal-install-footer-actions">
            <BusyButton className="btn btn-sm" busyKey={portalBusyKey} disabled={working} onAction={() => run(save)}>
              保存入口安装包
            </BusyButton>
          </div>
        )}
        {saved && <p role="status">已保存到系统下载目录：{saved}</p>}
        {notices.length > 0 && (
          <ul className="portal-notices-list" aria-label="平台支持说明">
            {notices.map((note) => <li key={note}>{note}</li>)}
          </ul>
        )}
        </div>
      </details>
      {failure && <p className="banner" data-level="warning" role="alert" style={{ marginTop: 12 }}>{maskSensitive(failure.message, privacyMode)}</p>}
    </section>
  );
}
