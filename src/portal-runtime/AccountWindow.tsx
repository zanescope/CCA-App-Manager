import { useEffect, useRef, useState } from "react";
import type { PortalAccountStatus } from "../shared/ipc/generated";
import { localPortal, readPrivacy, type LocalPortalContext } from "./ipc";

import { balanceText, useBalanceRequest } from "../shared/BalanceReadout";

export function AccountWindow({ context, hidden }: { context: LocalPortalContext; hidden: boolean }) {
  const { snapshot, read } = useBalanceRequest<{ status: PortalAccountStatus | null; masked: boolean }>(
    JSON.stringify([context.client, hidden]),
    async (manual, current) => {
      const next = await localPortal.status(manual);
      if (!current()) return null;
      const masked = hidden || (next?.mode === "live" && await readPrivacy());
      return { masked, status: next && masked ? { ...next, balanceCny: null, balanceUsd: undefined, lowBalance: false } : next };
    },
  );
  const { status, masked } = snapshot?.value ?? { status: null, masked: true };
  const reading = snapshot?.reading ?? true;
  const [openError, setOpenError] = useState(false);
  const [opening, setOpening] = useState(false);
  const openInFlight = useRef(false);
  const mounted = useRef(false);

  useEffect(() => {
    mounted.current = true;
    void read(false);
    return () => { mounted.current = false; };
  }, [read]);

  async function open(id: string) {
    if (openInFlight.current) return;
    openInFlight.current = true;
    setOpening(true);
    setOpenError(false);
    try {
      await localPortal.open(id);
    } catch {
      if (mounted.current) setOpenError(true);
    } finally {
      openInFlight.current = false;
      if (mounted.current) {
        setOpening(false);
        if (id === "homepage") void read(false);
      }
    }
  }

  const invalid = status?.mode === "invalidKey";
  return <>
    <section aria-label="账户状态" className="panel">
      <h2>{balanceText({ kind: "window", status }, hidden || masked, reading)}</h2>
      {!reading && status?.mode !== "official" && <p role="status">{
        invalid ? "服务商密钥已确认无效" : status?.keyStatus === "valid" ? "服务商密钥已验证" : "服务商密钥暂未核验"
      }</p>}
      <div className="buttons">
        <button type="button" disabled={reading || opening} onClick={() => { setOpenError(false); void read(true); }}>
          {invalid ? "重新检测" : "刷新状态"}</button>
        {invalid && status.homepageLabel && <button type="button" disabled={opening} onClick={() => void open("homepage")}>{status.homepageLabel}</button>}
      </div>
    </section>
    {context.links.length > 0 && <nav aria-label="服务商入口">{context.links.filter(link => link.id !== "homepage").map(link =>
      <button type="button" key={link.id} disabled={opening} onClick={() => void open(link.id)}>{link.label}</button>)}</nav>}
    {openError && <p role="alert">入口暂不可用，请刷新状态后重试。</p>}
  </>;
}
