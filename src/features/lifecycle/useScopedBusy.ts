import { useCallback, useMemo, useRef, useState } from "react";
import type { ClientKey } from "../localization/clientMetadata";

export type BusyScope = ClientKey | "global";

export function useScopedBusy() {
  const busyCountsRef = useRef<Record<BusyScope, number>>({
    claude: 0,
    codex: 0,
    antigravity: 0,
    global: 0,
  });
  const [busyCounts, setBusyCounts] = useState<Record<BusyScope, number>>({
    claude: 0,
    codex: 0,
    antigravity: 0,
    global: 0,
  });

  const beginBusy = useCallback((scope: BusyScope) => {
    const next = { ...busyCountsRef.current, [scope]: busyCountsRef.current[scope] + 1 };
    busyCountsRef.current = next;
    setBusyCounts(next);
  }, []);

  const endBusy = useCallback((scope: BusyScope) => {
    const next = {
      ...busyCountsRef.current,
      [scope]: Math.max(0, busyCountsRef.current[scope] - 1),
    };
    busyCountsRef.current = next;
    setBusyCounts(next);
  }, []);

  const globalBusy = busyCounts.global > 0;
  const busyByClient = useMemo<Record<ClientKey, boolean>>(
    () => ({
      claude: globalBusy || busyCounts.claude > 0,
      codex: globalBusy || busyCounts.codex > 0,
      antigravity: globalBusy || busyCounts.antigravity > 0,
    }),
    [busyCounts.antigravity, busyCounts.claude, busyCounts.codex, globalBusy],
  );
  const busyAction =
    globalBusy || busyCounts.claude > 0 || busyCounts.codex > 0 || busyCounts.antigravity > 0;

  const isClientBusy = useCallback(
    (client: ClientKey | null | undefined): boolean =>
      client ? busyByClient[client] : busyAction,
    [busyAction, busyByClient],
  );

  return {
    beginBusy,
    endBusy,
    globalBusy,
    busyByClient,
    busyAction,
    isClientBusy,
  };
}
