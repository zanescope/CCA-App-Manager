import type { ProfileAmount } from "../../shared/ipc/generated";
import { balanceText, useBalanceRequest } from "../../shared/BalanceReadout";
import { useEffect, useRef, useState } from "react";
import { queryProfileBalance } from "../../shared/ipc";
import { EyeIcon, EyeOffIcon, RefreshIcon } from "../../ui/Icons";

const MANUAL_BALANCE_INTERVAL_MS = 5_000;

export function ProfileBalance({
  client,
  id,
  name,
  masked,
  onMask,
}: {
  client: Parameters<typeof queryProfileBalance>[0];
  id: string;
  name: string;
  masked: boolean;
  onMask: (masked: boolean) => void;
}) {
  const [cooling, setCooling] = useState(false);
  const cooldown = useRef<number | undefined>(undefined);
  const { snapshot, read, clear } = useBalanceRequest<ProfileAmount>(
    JSON.stringify([client, id, masked]),
    async manual => {
      const value = await (manual ? queryProfileBalance(client, id, true) : queryProfileBalance(client, id));
      if (typeof value === "number") return Number.isFinite(value) ? value : null;
      return value && Number.isFinite(value.amountUsd) ? value : null;
    },
    { retainOnFailure: true },
  );
  useEffect(() => {
    let active = true;
    setCooling(false);
    if (masked) clear();
    else queueMicrotask(() => { if (active) void read(false); });
    return () => {
      active = false;
      window.clearTimeout(cooldown.current);
      cooldown.current = undefined;
    };
  }, [read, clear, masked]);

  const hidden = masked || !snapshot;
  const reading = snapshot?.reading ?? false;
  const failed = snapshot?.failed ?? false;
  const label = balanceText({ kind: "profile", amount: snapshot?.value ?? null, failed }, hidden, reading);
  function refresh() {
    if (hidden || reading || cooldown.current !== undefined) return;
    setCooling(true);
    cooldown.current = window.setTimeout(() => {
      cooldown.current = undefined;
      setCooling(false);
    }, MANUAL_BALANCE_INTERVAL_MS);
    void read(true);
  }
  const retry = failed ? "重试查询余额" : "刷新余额";
  return (
    <span
      className="connection-balance connection-balance-slot"
      role="group"
      aria-label={hidden ? "配置余额" : name + " 的余额"}
    >
      <span className="connection-balance-value" role="status" title={hidden ? undefined : label}>
        {label}
      </span>
      <button
        type="button"
        aria-label={masked ? "显示余额" : "隐藏余额"}
        title={masked ? "显示余额" : "隐藏余额"}
        onClick={() => onMask(!masked)}
      >
        {masked ? <EyeIcon /> : <EyeOffIcon />}
      </button>
      <button
        type="button"
        aria-label={retry}
        aria-busy={reading}
        disabled={hidden || reading || cooling}
        data-failed={failed}
        title={
          hidden
            ? "显示余额后可刷新"
            : reading
              ? "正在查询余额"
              : cooling
                ? "请稍后刷新"
                : failed
                  ? "未能更新余额，点击重试"
                  : "刷新余额"
        }
        onClick={refresh}
      >
        <RefreshIcon />
      </button>
    </span>
  );
}
