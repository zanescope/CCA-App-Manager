import { useState, type ReactNode } from "react";
import { BusyButton } from "../../shared/BusyButton";
import {
  activateClientPortalAction, exportClientPortalPackage, type ClientPortal, type PortalAction, type PortalClient,
} from "../../shared/ipc";

const clients = {
  codex: { name: "Codex Desktop", install: <>解压后进入保留目录，运行 <code>codex plugin marketplace add .</code>，然后从 Codex 插件目录选择该本地市场中的插件并安装。</> },
  claude: { name: "Claude Desktop", install: "在 Claude 的「设置 → 桌面应用 → 扩展旁的管理 → 高级设置 → 安装扩展」中选择下载的 .mcpb 文件。旧版从「设置 → 扩展」进入高级设置。安装后，可从聊天的提示词列表打开入口。" },
  antigravity: { name: "Antigravity Desktop", install: <>解压到保留目录，在 Antigravity 输入 <code>{"/plugin install <解压目录>"}</code>。安装后，可从插件的起始提示或 <code>/cca-portal</code> 打开入口。</> },
} satisfies Record<PortalClient, { name: string; install: ReactNode }>;

function availableAction(action: PortalAction, client: PortalClient) {
  return action.kind === "open_url" || (action.kind === "manager_deep_link" && client !== "antigravity");
}

export function availablePortalClients(portal?: ClientPortal | null) {
  return (Object.keys(clients) as PortalClient[]).filter(client =>
    portal?.clients[client] && portal.actions.some(action => availableAction(action, client)));
}

type Props = { portal: ClientPortal; available: PortalClient[]; privacyMode: boolean; onSwitchQueued: () => void };
export function ClientPortalPage({ portal, available, privacyMode, onSwitchQueued }: Props) {
  const [client, setClient] = useState(available[0]);
  const [saved, setSaved] = useState("");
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
    const filename = await exportClientPortalPackage(client);
    setSaved(filename);
  }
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
          onChange={event => { setClient(event.target.value as PortalClient); setSaved(""); setFailed(false); }}>
          {available.map(id => <option value={id} key={id}>{clients[id].name}</option>)}
        </select>
      </div>
    </header>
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
      <h3>在 {clients[client].name} 中添加入口</h3>
      <p>{clients[client].install}</p>
      <BusyButton className="btn" busyKey="client-portal-action" disabled={working} onAction={() => run(save)}>
        保存入口安装包
      </BusyButton>
      {saved && <p role="status">已保存到系统下载目录：{saved}</p>}
    </div>
    {failed && <p className="banner" data-level="warning" role="alert">未能完成操作，请重试。</p>}
  </section>;
}
