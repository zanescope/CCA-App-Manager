import { useCallback, useEffect, useRef, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { getClientPortalStatus, type PortalClient } from "../../shared/ipc";

type Status = Awaited<ReturnType<typeof getClientPortalStatus>>;
const currency = new Intl.NumberFormat("zh-CN", { style: "currency", currency: "CNY" });

type Props = {
  client: PortalClient;
  privacyMode: boolean;
  disabled: boolean;
  onHomepage: () => Promise<void>;
};

export function ClientPortalStatus({ client, privacyMode, disabled, onHomepage }: Props) {
  const [status, setStatus] = useState<Status | null>(null);
  const [reading, setReading] = useState(true);
  const active = useRef(false);
  const pending = useRef<{ again: boolean } | null>(null);

  const read = useCallback(async (manual: boolean) => {
    if (!active.current) return;
    if (pending.current) {
      pending.current.again = true;
      return;
    }
    const request = { again: false };
    pending.current = request;
    setReading(true);
    setStatus(null);
    let result: Status | null;
    do {
      request.again = false;
      try {
        result = await getClientPortalStatus(client, manual);
      } catch {
        result = null;
      }
      if (pending.current !== request) return;
      // Focus can mean the user changed their connection while the previous reply was in transit.
      manual = false;
    } while (request.again);
    pending.current = null;
    setStatus(result);
    setReading(false);
  }, [client]);

  useEffect(() => {
    active.current = true;
    let subscribed = true;
    const onFocus = () => { if (document.visibilityState !== "hidden") void read(false); };
    queueMicrotask(() => { if (subscribed) onFocus(); });
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onFocus);
    return () => {
      subscribed = false;
      active.current = false;
      pending.current = null;
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onFocus);
    };
  }, [read]);

  let summary = "实时余额暂不可用";
  if (reading) summary = "正在查询服务商状态…";
  else if (status?.mode === "official") summary = "当前使用官方订阅";
  else if (status?.mode === "invalidKey") summary = "服务商密钥未生效";
  else if (status?.mode === "live" && typeof status.balanceCny === "number" && Number.isFinite(status.balanceCny)) {
    summary = privacyMode ? "余额已隐藏" : `实时余额 ${currency.format(status.balanceCny)}${status.lowBalance ? "（余额较低）" : ""}`;
  }

  return <div className="portal-status" aria-label="服务商状态">
    <span role="status">{summary}</span>
    {status?.mode === "invalidKey" && status.homepageLabel &&
      <BusyButton className="btn" busyKey="client-portal-action" disabled={disabled}
        onAction={async () => { await onHomepage(); await read(false); }}>{status.homepageLabel}</BusyButton>}
    <button className="btn" type="button" disabled={disabled || reading}
      onClick={() => void read(true)}>{status?.mode === "invalidKey" ? "重新检测" : "刷新状态"}</button>
  </div>;
}
