import { useState, type ReactNode } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { ClientPortalStatus } from "./ClientPortalStatus";
import {
  activateClientPortalAction, exportClientPortalPackage, installAntigravityAppPlugin, type AntigravityAppPluginInstallResult,
  type ClientPortal, type PortalAction, type PortalClient, type PortalPresentation,
} from "../../shared/ipc";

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

type Props = { portal: ClientPortal; available: PortalClient[]; initialClient?: PortalClient; privacyMode: boolean; canInstallAntigravityApp: boolean; onSwitchQueued: () => void };
export function ClientPortalPage({ portal, available, initialClient, privacyMode, canInstallAntigravityApp, onSwitchQueued }: Props) {
  const [client, setClient] = useState(initialClient ?? available[0]);
  const [presentation, setPresentation] = useState<PortalPresentation | "">("");
  const [saved, setSaved] = useState("");
  const [installed, setInstalled] = useState<AntigravityAppPluginInstallResult | null>(null);
  const [failed, setFailed] = useState(false);
  const [working, setWorking] = useState(false);
  if (!client) return null;

  async function run(action: () => Promise<void>) {
    setWorking(true);
    setFailed(false);
    try { await action(); }
    catch { setFailed(true); }
    finally { setWorking(false); }
  }
  async function save() {
    setSaved("");
    const filename = presentation ? await exportClientPortalPackage(client, presentation) : await exportClientPortalPackage(client);
    setSaved(filename);
  }
  const requested = portal.requestedHostPlacements ?? [];
  const menuAvailable = client === "codex" ? requested.includes("codexNativeMenu")
    : client === "claude" && requested.includes("claudeNativeMenu");
  const hostPresentation = portal.presentations?.[client];
  const selected = presentation === "macServicesMenu" ? macServices : presentation ? hostEntries[client] : clients[client];
  const antigravityAppMcp = client === "antigravity" && !presentation ? portal.antigravityAppMcpUrl : null;
  const quickInstall = canInstallAntigravityApp && client === "antigravity" && !presentation;
  const notices: string[] = [];
  if (menuAvailable) notices.push("可导出 macOS 服务。Windows 原生应用菜单尚未接入。");
  if (client === "claude" && requested.includes("claudeTray")) notices.push("Claude 现有系统托盘尚未接入。");
  if (client === "antigravity" && requested.includes("antigravityDesktopStatusBar")) notices.push("独立 Antigravity Desktop 的状态栏尚未接入。");
  const actions = portal.actions.filter(action => availableAction(action, client));
  return <section className="card client-portal" aria-labelledby="portal-title">
    <header className="card-header">
      <h2 className="card-title" id="portal-title">
        {portal.badgeIconDataUrl && <img className="brand-logo" src={portal.badgeIconDataUrl} alt="" />}
        {portal.displayName}
      </h2>
      <div className="field">
        <label htmlFor="portal-client">目标客户端</label>
        <select id="portal-client" value={client} disabled={working}
          onChange={event => { setClient(event.target.value as PortalClient); setPresentation(""); setSaved(""); setInstalled(null); setFailed(false); }}>
          {available.map(id => <option value={id} key={id}>{clients[id].name}</option>)}
        </select>
      </div>
    </header>
    {portal.statusEnabled && client !== "antigravity" && <ClientPortalStatus key={client}
      client={client} privacyMode={privacyMode} disabled={working}
      onHomepage={() => run(() => activateClientPortalAction(client, "homepage"))} />}
    {actions.length > 0 && <div className="portal-actions" aria-label="服务商操作">
      {actions.map(action => <div key={action.id}>
        <BusyButton className="btn" busyKey="client-portal-action" disabled={working}
          onAction={() => run(async () => {
            await activateClientPortalAction(client, action.id);
            if (action.kind === "manager_deep_link") onSwitchQueued();
          })}>{action.label}</BusyButton>
        {action.kind === "open_url"
          ? <small>{privacyMode ? "目标主机已隐藏" : new URL(action.url).host}</small>
          : <small>在接口配置中预览并确认</small>}
      </div>)}
    </div>}
    <div className="portal-install">
      <h3>{presentation ? selected.name : `在 ${clients[client].name} 中添加入口`}</h3>
      {(hostPresentation || menuAvailable) && <div className="field">
        <label htmlFor="portal-presentation">安装包类型</label>
        <select id="portal-presentation" value={presentation} disabled={working}
          onChange={event => { setPresentation(event.target.value as PortalPresentation | ""); setSaved(""); setInstalled(null); setFailed(false); }}>
          <option value="">{client === "antigravity" ? "Antigravity App 插件" : "静态快捷入口"}</option>
          {hostPresentation && <option value={hostPresentation}>{hostEntries[client].name}</option>}
          {menuAvailable && <option value="macServicesMenu">{macServices.name}</option>}
        </select>
      </div>}
      {quickInstall ? <>
        <p>安装到当前 Windows 用户的插件目录。安装后在 App 的「自定义 → 已安装」查看或移除。</p>
        <BusyButton className="btn" busyKey="client-portal-action" disabled={working} onAction={() => run(async () => {
          setInstalled(null);
          setInstalled(await installAntigravityAppPlugin());
        })}>安装到 Antigravity App</BusyButton>
        {installed && <p role="status">{installed === "installed"
          ? "插件已安装。请在 Antigravity App 的「自定义 → 已安装」核对。"
          : "插件已存在或安装位置已占用。请在 Antigravity App 的「自定义 → 已安装」核对。"}</p>}
        {installed && antigravityAppMcp && <p>如果连接持续显示 Starting… 或重启后面板无法查询，请在「自定义 → 已安装」打开插件详情，停用后重新启用，再打开账户面板。</p>}
        <details>
          <summary>手动安装说明</summary>
          <p>{selected.install}</p>
        </details>
      </> : <p>{selected.install}</p>}
      {antigravityAppMcp && <p>在 App 左侧「插件」打开账户面板。服务商启用右侧面板后，收起左栏时也可从右上角「⋯ → 插件」打开。首次连接按 App 提示授权。{privacyMode ? "服务商主机已隐藏。" : `服务商主机 ${new URL(antigravityAppMcp).host}。`}</p>}
      {presentation === "sidebar" && portal.statusEnabled && <p>{client === "codex"
        ? "保持本发行版管理器运行，在 Codex 侧栏打开插件即可查看本机余额与密钥状态。隐私模式会隐藏余额。"
        : "在侧栏选择「在管理器查看余额与密钥状态」，即可查看这台设备上的 Claude 线路。"}</p>}
      {notices.length > 0 && <p>{notices.join("")}</p>}
      <BusyButton className="btn" busyKey="client-portal-action" disabled={working} onAction={() => run(save)}>
        保存入口安装包
      </BusyButton>
      {saved && <p role="status">已保存到系统下载目录：{saved}</p>}
    </div>
    {failed && <p className="banner" data-level="warning" role="alert">未能完成操作，请重试。</p>}
  </section>;
}
