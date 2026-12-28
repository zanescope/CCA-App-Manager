import { useCallback, useEffect, useRef, useState } from "react";
import { isTauriRuntime, reconcileClientCompatibility, type CompatibilityReport } from "../../shared/ipc";

// The native side separately rate-limits network requests. These checks also
// pick up clients updated outside the workbench and deferred restores.
const RECHECK_MS = 15 * 60_000;
const FOCUS_COOLDOWN_MS = 60_000;

type Options = Parameters<typeof reconcileClientCompatibility>[0];

function manualProblem(options?: Options) {
  if (options?.forceSync) return "上次手动同步未完成，请重试。";
  if (options?.confirmExpiredRevision) return "上次恢复确认未完成，请核对最新兼容规则。";
  return options ? "未能应用兼容设置，请重试。" : "兼容性检查未完成，请重新检测。";
}

export function useClientCompatibility(
  generation: number,
  busy: boolean,
  refresh: () => Promise<void>,
  getMirrorPrefix?: () => string | null,
) {
  const [report, setReport] = useState<CompatibilityReport | null>(null);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const mounted = useRef(false);
  const running = useRef(false);
  // Retain only a public notice, never the obsolete installation report,
  // option values, or an affirmative one-time recovery decision.
  const lastManualProblem = useRef("");
  const [manualError, setManualError] = useState("");
  const checked = useRef(0);
  const refreshDue = useRef(0);
  const lastFinished = useRef(0);
  const ready = generation > 0 && !busy && isTauriRuntime();
  const latest = useRef({ generation, ready, refresh, getMirrorPrefix });
  latest.current = { generation, ready, refresh, getMirrorPrefix };
  const waitingForFirstSync = report?.configured === true && report.syncEnabled &&
    (report.revision === 0 || report.pendingAssets === true);

  const check = useCallback(async (options?: Options, manual = false) => {
    if (running.current || !mounted.current || !latest.current.ready) return;
    const requested = latest.current.generation;
    checked.current = requested;
    running.current = true;
    setPending(true);
    try {
      const mirrorPrefix =
        options && "mirrorPrefix" in options
          ? options.mirrorPrefix
          : latest.current.getMirrorPrefix?.() ?? null;
      const effectiveOptions = mirrorPrefix && !options?.confirmExpiredRevision
        ? { ...(options ?? {}), mirrorPrefix }
        : options;
      const next = await reconcileClientCompatibility(effectiveOptions);
      if (!mounted.current || !next) return;
      if (manual) {
        // A failed forced sync can resolve with the verified cache instead
        // of rejecting the IPC. An ordinary scanner pass is not a retry.
        const incomplete = options?.forceSync && (next.pendingAssets || next.expired ||
          (next.configured && !next.revision) || next.warning?.startsWith("同步失败"));
        lastManualProblem.current = incomplete ? manualProblem(options) : "";
        setManualError(lastManualProblem.current);
      }
      if (latest.current.generation !== requested) {
        if (manual && lastManualProblem.current) setError(lastManualProblem.current);
        return;
      }
      // Preserve feedback across coalesced checks without making a valid
      // fresh report look unusable to the automatic recovery policy.
      setReport(!manual && lastManualProblem.current
        ? { ...next, warning: [next.warning, lastManualProblem.current].filter(Boolean).join(" ") }
        : next);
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
      if (mounted.current && (manual || latest.current.generation === requested)) {
        if (manual) {
          lastManualProblem.current = manualProblem(options);
          setManualError(lastManualProblem.current);
        }
        setError(lastManualProblem.current || "兼容性检查未完成，请重新检测。");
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
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onFocus);
    return () => {
      mounted.current = false;
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onFocus);
    };
  }, [check]);

  // Retry an empty channel or unfinished assets without forcing a download
  // or changing the user's settings. Never retry an explicit confirmation.
  useEffect(() => {
    if (!ready) return;
    // Keep a single timer. The fourth cold retry and the ordinary first
    // check would otherwise coincide at minute 15 and restart the backoff.
    let delay = waitingForFirstSync ? FOCUS_COOLDOWN_MS : RECHECK_MS;
    let timer: number;
    function schedule(wait = delay) {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        if (!document.hidden && !running.current && Date.now() - lastFinished.current >= FOCUS_COOLDOWN_MS) {
          void check();
          delay = Math.min(delay * 2, RECHECK_MS);
        }
        schedule();
      }, wait);
    }
    function online() {
      delay = FOCUS_COOLDOWN_MS;
      const remaining = FOCUS_COOLDOWN_MS - (Date.now() - lastFinished.current);
      if (!document.hidden && remaining <= 0) void check();
      // Repeated network changes must not push back an already due retry.
      schedule(remaining > 0 ? Math.min(remaining, delay) : delay);
    }
    schedule();
    if (waitingForFirstSync) window.addEventListener("online", online);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("online", online);
    };
  }, [waitingForFirstSync, ready, check]);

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

  const checkNow = useCallback((options?: Options) => check(options, true), [check]);
  return { report, pending, error, manualError, check: checkNow, disabled: !ready || pending };
}

export type CompatibilityController = ReturnType<typeof useClientCompatibility>;
