import { useCallback, useEffect, useRef, useState } from "react";
import type { PortalAccountStatus } from "../shared/ipc/generated";
import { localPortal, readPrivacy, type LocalPortalContext } from "./ipc";

const currency = new Intl.NumberFormat("zh-CN", { style: "currency", currency: "CNY" });

function balanceText(status: PortalAccountStatus | null, hidden: boolean) {
  if (status?.mode === "official") return "当前使用官方订阅";
  if (status?.mode !== "live") return "实时余额暂不可用";
  if (hidden) return "余额已隐藏";
  return typeof status.balanceCny === "number" && Number.isFinite(status.balanceCny)
    ? `${currency.format(status.balanceCny)}${status.lowBalance ? "（余额较低）" : ""}` : "实时余额暂不可用";
}

export function AccountWindow({ context, hidden }: { context: LocalPortalContext; hidden: boolean }) {
  const [status, setStatus] = useState<PortalAccountStatus | null>(null);
  const [reading, setReading] = useState(true);
  const [masked, setMasked] = useState(true);
  const [openError, setOpenError] = useState(false);
  const [opening, setOpening] = useState(false);
  const openInFlight = useRef(false);
  const request = useRef(0);
  const mounted = useRef(false);

  const read = useCallback(async (manual: boolean) => {
    const id = ++request.current;
    setReading(true);
    setStatus(null);
    setMasked(true);
    const next = await localPortal.status(manual).catch(() => null);
    if (request.current !== id) return;
    const mask = hidden || (next?.mode === "live" && await readPrivacy());
    if (request.current !== id) return;
    setMasked(mask);
    setStatus(next && mask ? { ...next, balanceCny: null, lowBalance: false } : next);
    setReading(false);
  }, [hidden]);

  useEffect(() => {
    mounted.current = true;
    void read(false);
    return () => { mounted.current = false; ++request.current; };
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
      <h2>{reading ? "正在查询服务商状态…" : balanceText(status, hidden || masked)}</h2>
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
