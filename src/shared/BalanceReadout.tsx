import { useCallback, useLayoutEffect, useRef, useState } from "react";
import type { PortalAccountStatus, ProfileAmount } from "./ipc/generated";

const currency = new Intl.NumberFormat("zh-CN", { style: "currency", currency: "CNY" });

interface Snapshot<T> {
  owner: string;
  value: T | null;
  reading: boolean;
  failed: boolean;
}

/** Only a response for the same visible profile and request can reach the UI.
 * The caller decides which foreground transitions or clicks permit a read. */
export function useBalanceRequest<T>(
  owner: string,
  request: (manual: boolean, current: () => boolean) => Promise<T | null>,
  options: { retainOnFailure?: boolean; onChange?: (value: T | null) => void } = {},
) {
  const [snapshot, setSnapshot] = useState<Snapshot<T> | null>(null);
  const pending = useRef<symbol | null>(null);
  const policy = useRef({ request, ...options });
  policy.current = { request, ...options };
  useLayoutEffect(() => () => { pending.current = null; }, [owner]);
  const clear = useCallback(() => {
    pending.current = null;
    setSnapshot(null);
    policy.current.onChange?.(null);
  }, []);
  const read = useCallback(async (manual: boolean) => {
    if (pending.current) return;
    const token = Symbol();
    pending.current = token;
    const current = () => pending.current === token;
    const { request, retainOnFailure, onChange } = policy.current;
    const retained = (previous: Snapshot<T> | null) =>
      retainOnFailure && previous?.owner === owner ? previous.value : null;
    setSnapshot(previous => ({ owner, value: retained(previous), reading: true, failed: false }));
    onChange?.(null);
    let value: T | null;
    try {
      value = await request(manual, current);
    } catch {
      value = null;
    }
    if (!current()) return;
    pending.current = null;
    setSnapshot(previous => ({ owner, value: value ?? retained(previous), reading: false, failed: value === null }));
    policy.current.onChange?.(value);
  }, [owner]);
  return { snapshot: snapshot?.owner === owner ? snapshot : null, read, clear };
}

type Surface =
  | { kind: "profile"; amount: ProfileAmount | null; failed: boolean }
  | { kind: "portal" | "window"; status: PortalAccountStatus | null };

export function balanceText(surface: Surface, hidden: boolean, reading: boolean): string {
  if (surface.kind === "profile") {
    if (hidden) return "余额已隐藏";
    const { amount, failed } = surface;
    const prefix = failed ? "上次 " : "余额 ";
    if (typeof amount === "number" && Number.isFinite(amount)) return prefix + "¥" + amount.toFixed(2);
    if (typeof amount === "object" && amount && Number.isFinite(amount.amountUsd))
      return prefix + "USD " + amount.amountUsd.toFixed(2);
    return failed ? "余额查询失败" : "余额查询中…";
  }
  if (reading) return "正在查询服务商状态…";
  const { status, kind } = surface;
  if (status?.mode === "official") return "当前使用官方订阅";
  if (kind === "portal" && status?.mode === "invalidKey") return "服务商密钥未生效";
  if (status?.mode !== "live") return "余额查询失败";
  if (hidden) return "余额已隐藏";
  if (status.balanceUsd !== undefined) {
    if (status.balanceCny !== null || !Number.isFinite(status.balanceUsd)) return "余额查询失败";
    return (kind === "portal" ? "实时余额 " : "") + "USD " + status.balanceUsd.toFixed(2);
  }
  if (typeof status.balanceCny !== "number" || !Number.isFinite(status.balanceCny)) return "余额查询失败";
  return (kind === "portal" ? "实时余额 " : "") +
    currency.format(status.balanceCny) + (status.lowBalance ? "（余额较低）" : "");
}
