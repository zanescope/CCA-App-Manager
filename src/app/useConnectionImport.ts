import { useCallback, useEffect, useRef, useState } from "react";
import {
  discardConnectionImport, getPendingConnectionImport, isTauriRuntime, listenConnectionImport,
} from "../shared/ipc";

type PendingImport = NonNullable<Awaited<ReturnType<typeof getPendingConnectionImport>>>;

/** An OS activation only wakes the renderer. Read the latest safe descriptor from native state. */
export function useConnectionImport(openConnections: (request: PendingImport) => void, openPortal: ((request: PendingImport) => void) | null) {
  const [pending, setPending] = useState<PendingImport | null>(null);
  const current = useRef<PendingImport | null>(null);
  const dismissed = useRef<string | null>(null);
  const confirming = useRef<string | null>(null);
  const reader = useRef<(() => Promise<void>) | null>(null);
  const refreshPending = useCallback(() => { void reader.current?.(); }, []);
  const portalHandler = useRef(openPortal);

  useEffect(() => {
    portalHandler.current = openPortal;
    if (openPortal && current.current?.kind === "portalStatus") refreshPending();
  }, [openPortal, refreshPending]);

  const beginConfirm = useCallback((id: string) => {
    if (current.current?.id === id) confirming.current = id;
  }, []);

  const dismiss = useCallback((id: string) => {
    if (current.current?.id === id) {
      dismissed.current = id;
      confirming.current = null;
      current.current = null;
      setPending(null);
    }
    void discardConnectionImport(id).catch(() => {});
  }, []);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    let unlisten: (() => void) | undefined;
    let reading = false;
    let changed = false;
    async function refresh() {
      changed = true;
      if (reading) return;
      reading = true;
      while (active && changed) {
        changed = false;
        try {
          const next = await getPendingConnectionImport();
          if (!active || changed || (next && next.id === dismissed.current)) continue;
          // Confirm consumes the native request before the write completes. Keep its result visible.
          if (!next && confirming.current && confirming.current === current.current?.id) continue;
          if (next?.id !== current.current?.id) {
            confirming.current = null;
            current.current = next;
            setPending(next);
            if (next && next.kind !== "portalStatus") openConnections(next);
          }
          if (next?.kind === "portalStatus" && portalHandler.current) {
            // A newer activation can replace this request while the build flavor is loading.
            const consumed = await discardConnectionImport(next.id);
            if (!active || current.current?.id !== next.id) continue;
            current.current = null;
            dismissed.current = next.id;
            setPending(null);
            if (consumed) {
              portalHandler.current?.(next);
            } else {
              changed = true;
            }
          }
        } catch {
          // A transport failure supplies no trustworthy metadata. Retry on the next wake or focus.
        }
      }
      reading = false;
    }
    reader.current = refresh;
    const resume = () => { if (document.visibilityState !== "hidden") void refresh(); };
    void listenConnectionImport(refresh).then((stop) => {
      if (active) unlisten = stop;
      else stop();
    }).catch(() => {}).finally(() => { if (active) void refresh(); });
    window.addEventListener("focus", resume);
    document.addEventListener("visibilitychange", resume);
    // A pending link can expire while the user is reading its preview.
    const timer = window.setInterval(() => { if ((current.current || !unlisten) && !reading) resume(); }, 10_000);
    return () => {
      active = false;
      reader.current = null;
      unlisten?.();
      window.clearInterval(timer);
      window.removeEventListener("focus", resume);
      document.removeEventListener("visibilitychange", resume);
    };
  }, [openConnections]);

  return { pending, dismiss, beginConfirm, refreshPending };
}
