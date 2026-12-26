import { useEffect, useState } from "react";
import { PORTAL_CLIENT_NAMES as clientNames } from "../features/connections/clientIdentity";
import { localPortal, readPrivacy, type LocalPortalContext } from "./ipc";
import { AccountWindow } from "./AccountWindow";
import { SwitchWindow } from "./SwitchWindow";

// Each return to the window must pass a new privacy read before showing private data.
// The preference may also change in a different process while this window is open.
function useWindowPrivacy() {
  const [visit, setVisit] = useState({ visible: document.visibilityState !== "hidden", revision: 0 });
  const [pref, setPref] = useState<{ revision: number; hidden: boolean } | null>(null);
  useEffect(() => {
    const show = () => setVisit(current => ({ visible: document.visibilityState !== "hidden", revision: current.revision + 1 }));
    const hide = () => setVisit(current => ({ visible: false, revision: current.revision + 1 }));
    const visibility = () => document.visibilityState === "hidden" ? hide() : show();
    window.addEventListener("focus", show);
    window.addEventListener("blur", hide);
    document.addEventListener("visibilitychange", visibility);
    return () => {
      window.removeEventListener("focus", show);
      window.removeEventListener("blur", hide);
      document.removeEventListener("visibilitychange", visibility);
    };
  }, []);
  useEffect(() => {
    if (!visit.visible) return;
    let active = true;
    let timer: number;
    async function read() {
      const hidden = await readPrivacy();
      if (!active) return;
      setPref(previous => previous?.revision === visit.revision && previous.hidden === hidden ? previous : { revision: visit.revision, hidden });
      timer = window.setTimeout(read, 1000);
    }
    void read();
    return () => { active = false; window.clearTimeout(timer); };
  }, [visit]);
  return { visit, privacy: pref?.revision === visit.revision && visit.visible ? pref.hidden : null };
}

export function LocalPortal() {
  const [context, setContext] = useState<LocalPortalContext | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let active = true;
    localPortal.context().then(result => {
      if (!active) return;
      if (result.client === "antigravity" && result.action !== "account_status") setFailed(true);
      else setContext(result);
    })
      .catch(() => { if (active) setFailed(true); });
    return () => { active = false; };
  }, []);
  if (!context) return <main><p role={failed ? "alert" : "status"}>{failed ? "入口已失效，请从客户端重新打开。" : "正在打开本机入口…"}</p></main>;
  return <PortalContent context={context} />;
}

function PortalContent({ context }: { context: LocalPortalContext }) {
  const { visit, privacy } = useWindowPrivacy();
  const isAccount = context.action === "account_status";
  const title = isAccount ? "余额与密钥状态" : "线路切换预览";
  return <main>
    <header><p>{context.title} · {clientNames[context.client]}</p><h1>{title}</h1></header>
    {isAccount
      ? privacy === null ? <p role="status">正在读取隐私设置…</p>
        : <AccountWindow key={`${visit.revision}-${privacy}`} context={context} hidden={privacy} />
      : <SwitchWindow context={context} clientName={clientNames[context.client]} revision={visit.revision}
          ready={privacy !== null} hidden={privacy !== false} />}
  </main>;
}
