import { useEffect, useRef, useState } from "react";
import { getOperationSnapshot, listenOperationProgress, type ActiveOperationSnapshot } from "../shared/ipc";

function sameSnapshot(a: ActiveOperationSnapshot | null, b: ActiveOperationSnapshot | null): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  if (
    a.busy !== b.busy ||
    a.phase !== b.phase ||
    a.activeCount !== b.activeCount ||
    a.operationKind !== b.operationKind
  ) {
    return false;
  }
  const pa = a.progress;
  const pb = b.progress;
  if (pa === pb) return true;
  if (!pa || !pb) return false;
  return (
    pa.operationId === pb.operationId &&
    pa.operationKind === pb.operationKind &&
    pa.phase === pb.phase &&
    pa.cancellable === pb.cancellable &&
    pa.completedBytes === pb.completedBytes &&
    pa.totalBytes === pb.totalBytes &&
    pa.revision === pb.revision
  );
}

// Subscribe before querying so a completion during attachment cannot leave a stale banner.
export function useOperationReattach() {
  const [snapshot, setSnapshot] = useState<ActiveOperationSnapshot | null>(null);
  const refreshRef = useRef<() => Promise<void>>(async () => {});
  useEffect(() => {
    let mounted = true;
    let generation = 0;
    let pending = 0;
    let unlisten: (() => void) | undefined;
    let busyRef = false;
    let pollTimer: number | undefined;
    function schedulePoll() {
      if (!mounted) return;
      const intervalMs = busyRef || !unlisten ? 2000 : 10000;
      pollTimer = window.setTimeout(() => {
        if (pending === 0 && document.visibilityState !== "hidden") {
          void refresh().finally(schedulePoll);
        } else {
          schedulePoll();
        }
      }, intervalMs);
    }
    async function refresh() {
      const request = ++generation;
      pending += 1;
      try {
        const next = await getOperationSnapshot();
        if (mounted && request === generation) {
          busyRef = Boolean(next?.busy);
          setSnapshot((prev) => (sameSnapshot(prev, next) ? prev : next));
        }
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
    }).catch(() => {}).finally(() => {
      if (mounted) void refresh().finally(schedulePoll);
    });
    const resume = () => { if (document.visibilityState !== "hidden") void refresh(); };
    window.addEventListener("focus", resume);
    document.addEventListener("visibilitychange", resume);
    return () => {
      mounted = false;
      unlisten?.();
      window.clearTimeout(pollTimer);
      window.removeEventListener("focus", resume);
      document.removeEventListener("visibilitychange", resume);
    };
  }, []);
  return { snapshot, refresh: () => refreshRef.current() };
}

