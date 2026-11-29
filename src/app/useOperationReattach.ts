import { useEffect, useRef, useState } from "react";
import { getOperationSnapshot, listenOperationProgress, type ActiveOperationSnapshot } from "../shared/ipc";

// Subscribe before querying so a completion during attachment cannot leave a stale banner.
export function useOperationReattach() {
  const [snapshot, setSnapshot] = useState<ActiveOperationSnapshot | null>(null);
  const refreshRef = useRef<() => Promise<void>>(async () => {});
  useEffect(() => {
    let mounted = true;
    let generation = 0;
    let pending = 0;
    let unlisten: (() => void) | undefined;
    async function refresh() {
      const request = ++generation;
      pending += 1;
      try {
        const next = await getOperationSnapshot();
        if (mounted && request === generation) setSnapshot(next);
      } catch {
        // Keep the last confirmed operation until a later snapshot supersedes it.
      } finally {
        pending -= 1;
      }
    }
    refreshRef.current = refresh;
    void listenOperationProgress(refresh).then((stop) => {
      if (mounted) unlisten = stop;
      else stop();
    }).catch(() => {}).finally(() => { if (mounted) void refresh(); });
    const resume = () => { if (document.visibilityState !== "hidden") void refresh(); };
    window.addEventListener("focus", resume);
    document.addEventListener("visibilitychange", resume);
    // Includes non-cancellable transactions without byte-progress events and missed event deliveries.
    const poll = window.setInterval(() => { if (pending === 0) resume(); }, 2000);
    return () => {
      mounted = false;
      unlisten?.();
      window.clearInterval(poll);
      window.removeEventListener("focus", resume);
      document.removeEventListener("visibilitychange", resume);
    };
  }, []);
  return { snapshot, refresh: () => refreshRef.current() };
}

