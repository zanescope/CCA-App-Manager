import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { getClientPortalStatus, type PortalClient } from "../../shared/ipc";

export type PortalStatusResult = Awaited<ReturnType<typeof getClientPortalStatus>>;
const currency = new Intl.NumberFormat("zh-CN", { style: "currency", currency: "CNY" });

type Props = {
  client: PortalClient;
  privacyMode: boolean;
  disabled: boolean;
  onHomepage: () => Promise<void>;
  onStatusChange?: (status: PortalStatusResult | null) => void;
  extraActions?: ReactNode;
};

export function ClientPortalStatus({
  client,
  privacyMode,
  disabled,
  onHomepage,
  onStatusChange,
  extraActions,
}: Props) {
  const [status, setStatus] = useState<PortalStatusResult | null>(null);
  const [reading, setReading] = useState(true);
  const active = useRef(false);
  const pending = useRef<{ again: boolean } | null>(null);
  const onStatusChangeRef = useRef(onStatusChange);
  onStatusChangeRef.current = onStatusChange;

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
    onStatusChangeRef.current?.(null);
    let result: PortalStatusResult | null;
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
    onStatusChangeRef.current?.(result);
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

  return (
    <div className="portal-status" aria-label="服务商状态">
      <div className="portal-status-summary">
        <span
          className={`portal-status-dot${
            status?.mode === "live"
              ? " is-live"
              : status?.mode === "invalidKey"
                ? " is-warn"
                : ""
          }`}
          aria-hidden="true"
        />
        <span role="status">{summary}</span>
      </div>
      <div className="portal-status-actions">
        {status?.mode === "invalidKey" && status.homepageLabel && (
          <BusyButton
            className="btn btn-sm"
            busyKey={`client-portal-action:${client}`}
            disabled={disabled}
            onAction={async () => {
              await onHomepage();
              await read(false);
            }}
          >
            {status.homepageLabel}
          </BusyButton>
        )}
        {extraActions}
        <button
          className="btn btn-sm"
          type="button"
          disabled={disabled || reading}
          onClick={() => void read(true)}
        >
          {status?.mode === "invalidKey" ? "重新检测" : "刷新状态"}
        </button>
      </div>
    </div>
  );
}
