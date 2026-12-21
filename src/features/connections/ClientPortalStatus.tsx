import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { getClientPortalStatus, type PortalClient } from "../../shared/ipc";
import { watchBalanceVisibility } from "./balanceVisibility";
import { portalBusyKey } from "./clientIdentity";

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
  const [visible, setVisible] = useState(false);
  const panel = useRef<HTMLDivElement>(null);
  const active = useRef(false);
  const pending = useRef<symbol | null>(null);
  const onStatusChangeRef = useRef(onStatusChange);
  onStatusChangeRef.current = onStatusChange;

  const read = useCallback(async (manual: boolean) => {
    if (!active.current || pending.current) return;
    const request = Symbol();
    pending.current = request;
    setReading(true);
    setStatus(null);
    onStatusChangeRef.current?.(null);
    let result: PortalStatusResult | null;
    try {
      result = await getClientPortalStatus(client, manual);
    } catch {
      result = null;
    }
    if (pending.current !== request) return;
    pending.current = null;
    setStatus(result);
    onStatusChangeRef.current?.(result);
    setReading(false);
  }, [client]);

  useEffect(() => {
    let subscribed = true;
    // Revalidate through the native account cache only on an actual foreground transition.
    const stop = watchBalanceVisibility(panel.current, foreground => {
      active.current = foreground;
      setVisible(foreground);
      if (!foreground) {
        pending.current = null;
        setReading(false);
        setStatus(null);
        onStatusChangeRef.current?.(null);
        return;
      }
      queueMicrotask(() => { if (subscribed && active.current) void read(false); });
    });
    return () => {
      subscribed = false;
      stop();
      active.current = false;
      pending.current = null;
    };
  }, [read]);

  let summary = "余额查询失败";
  if (!visible) summary = "余额已隐藏";
  else if (reading) summary = "正在查询服务商状态…";
  else if (status?.mode === "official") summary = "当前使用官方订阅";
  else if (status?.mode === "invalidKey") summary = "服务商密钥未生效";
  else if (status?.mode === "live" && typeof status.balanceCny === "number" && Number.isFinite(status.balanceCny)) {
    summary = privacyMode ? "余额已隐藏" : `实时余额 ${currency.format(status.balanceCny)}${status.lowBalance ? "（余额较低）" : ""}`;
  }

  return (
    <div ref={panel} className="portal-status" aria-label="服务商状态">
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
            busyKey={portalBusyKey(client)}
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
          disabled={disabled || reading || !visible}
          onClick={() => void read(true)}
        >
          {status?.mode === "invalidKey" ? "重新检测" : "刷新状态"}
        </button>
      </div>
    </div>
  );
}
