import { useCallback, useEffect, useRef, useState } from "react";
import { isTauriRuntime, reconcileClientCompatibility, type CompatibilityReport } from "../../shared/ipc";

// The native side separately rate-limits network requests. These checks also
// pick up clients updated outside the workbench and deferred restores.
const RECHECK_MS = 15 * 60_000;
const FOCUS_COOLDOWN_MS = 60_000;

type Options = Parameters<typeof reconcileClientCompatibility>[0];

export function useClientCompatibility(generation: number, busy: boolean, refresh: () => Promise<void>) {
  const [report, setReport] = useState<CompatibilityReport | null>(null);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const mounted = useRef(false);
  const running = useRef(false);
  const checked = useRef(0);
  const refreshDue = useRef(0);
  const lastFinished = useRef(0);
  const ready = generation > 0 && !busy && isTauriRuntime();
  const latest = useRef({ generation, ready, refresh });
  latest.current = { generation, ready, refresh };

  const check = useCallback(async (options?: Options) => {
    if (running.current || !mounted.current || !latest.current.ready) return;
    const requested = latest.current.generation;
    checked.current = requested;
    running.current = true;
    setPending(true);
    try {
      const next = await reconcileClientCompatibility(options);
      if (!mounted.current || latest.current.generation !== requested || !next) return;
      setReport(next);
      setError("");
      // This refresh updates the normal scan and audit views. It must not queue
      // another reconciliation, even when the native report says changed again.
      if (next.changed) {
        // A foreground scan or installer may have started during a slow sync.
        // Its scan takes precedence, or we refresh when the operation finishes.
        if (latest.current.ready) await latest.current.refresh();
        else refreshDue.current = requested;
      }
    } catch {
      if (mounted.current && latest.current.generation === requested) {
        setError(options ? "未能应用兼容设置，请重试。" : "兼容性检查未完成，请重新检测。");
      }
    } finally {
      running.current = false;
      lastFinished.current = Date.now();
      if (mounted.current) setPending(false);
    }
  }, []);

  useEffect(() => {
    mounted.current = true;
    const onFocus = () => {
      if (!document.hidden && Date.now() - lastFinished.current >= FOCUS_COOLDOWN_MS) void check();
    };
    const timer = window.setInterval(onFocus, RECHECK_MS);
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onFocus);
    return () => {
      mounted.current = false;
      window.clearInterval(timer);
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onFocus);
    };
  }, [check]);

  // A newer completed scan can arrive while a slow check is pending. Coalesce
  // intermediate requests and always use the most recent installation.
  useEffect(() => {
    if (!ready || pending) return;
    if (checked.current !== generation) {
      refreshDue.current = 0;
      void check();
    } else if (refreshDue.current === generation) {
      refreshDue.current = 0;
      void latest.current.refresh();
    }
  }, [ready, pending, generation, check]);

  return { report, pending, error, check, disabled: !ready || pending };
}

export type CompatibilityController = ReturnType<typeof useClientCompatibility>;
