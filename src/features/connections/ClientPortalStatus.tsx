import { balanceText, useBalanceRequest } from "../../shared/BalanceReadout";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { getClientPortalStatus, type PortalClient } from "../../shared/ipc";
import { watchBalanceVisibility } from "./balanceVisibility";
import { portalBusyKey } from "./clientIdentity";

export type PortalStatusResult = Awaited<ReturnType<typeof getClientPortalStatus>>;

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
  const [visible, setVisible] = useState(false);
  const panel = useRef<HTMLDivElement>(null);
  const active = useRef(false);
  const { snapshot, read, clear } = useBalanceRequest<PortalStatusResult>(
    client, manual => getClientPortalStatus(client, manual), { onChange: onStatusChange },
  );
  const status = snapshot?.value ?? null;
  const reading = snapshot?.reading ?? visible;

  useEffect(() => {
    let subscribed = true;
    // Revalidate through the native account cache only on an actual foreground transition.
    const stop = watchBalanceVisibility(panel.current, foreground => {
      active.current = foreground;
      setVisible(foreground);
      if (!foreground) {
        clear();
        return;
      }
      queueMicrotask(() => { if (subscribed && active.current) void read(false); });
    });
    return () => {
      subscribed = false;
      stop();
      active.current = false;

    };
  }, [read, clear]);

  const summary = visible ? balanceText({ kind: "portal", status }, privacyMode, reading) : "余额已隐藏";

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
              if (active.current) await read(false);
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
