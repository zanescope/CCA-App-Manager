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
  const [amount, setAmount] = useState<number | null>(null);
  const [state, setState] = useState<"hidden" | "reading" | "ready" | "failed">("hidden");
  const [cooling, setCooling] = useState(false);
  const refresh = useRef<(() => void) | null>(null);

  useEffect(() => {
    if (masked) {
      setAmount(null);
      setState("hidden");
      return;
    }
    let active = true;
    let reading = false;
    let cooldown: number | undefined;

    async function read(manual = false) {
      if (!active || reading || (manual && cooldown !== undefined)) return;
      if (manual) {
        setCooling(true);
        cooldown = window.setTimeout(() => {
          cooldown = undefined;
          setCooling(false);
        }, MANUAL_BALANCE_INTERVAL_MS);
      }
      reading = true;
      setState("reading");
      // The native cache resolves the current credential. Only an explicit click forces a refresh.
      const next = await (manual ? queryProfileBalance(client, id, true) : queryProfileBalance(client, id))
        .catch(() => null);
      if (!active) return;
      reading = false;
      if (typeof next === "number" && Number.isFinite(next)) {
        setAmount(next);
        setState("ready");
      } else {
        // Only a refresh of this same visible profile can retain a prior amount.
        setState("failed");
      }
    }

    refresh.current = () => void read(true);
    setCooling(false);
    // Defer past Strict Mode's immediate setup/cleanup pair.
    void Promise.resolve().then(() => read());
    return () => {
      active = false;
      refresh.current = null;
      window.clearTimeout(cooldown);
    };
  }, [client, id, masked]);

  const hidden = masked || state === "hidden";
  const reading = state === "reading";
  const failed = state === "failed";
  const label = hidden
    ? "余额已隐藏"
    : amount !== null
      ? (failed ? "上次 ¥" : "余额 ¥") + amount.toFixed(2)
      : failed
        ? "余额查询失败"
        : "余额查询中…";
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
        onClick={() => refresh.current?.()}
      >
        <RefreshIcon />
      </button>
    </span>
  );
}
