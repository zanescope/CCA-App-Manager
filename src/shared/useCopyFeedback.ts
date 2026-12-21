import { useCallback, useEffect, useRef, useState } from "react";

export async function copyToClipboard(text: string): Promise<boolean> {
  try {
    if (typeof navigator === "undefined" || !navigator.clipboard?.writeText) return false;
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

export function useCopyFeedback<K extends string = string>(durationMs = 1500) {
  const [copiedKey, setCopiedKey] = useState<K | null>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const mountedRef = useRef(false);
  const seqRef = useRef(0);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      seqRef.current += 1;
      if (timerRef.current) clearTimeout(timerRef.current);
      timerRef.current = null;
    };
  }, []);

  const clear = useCallback(() => {
    seqRef.current += 1;
    if (timerRef.current) clearTimeout(timerRef.current);
    timerRef.current = null;
    setCopiedKey(null);
  }, []);

  const copy = useCallback(
    async (key: K, value: string): Promise<boolean> => {
      const seq = ++seqRef.current;
      const ok = await copyToClipboard(value);
      if (ok && mountedRef.current && seq === seqRef.current) {
        setCopiedKey(key);
        if (timerRef.current) clearTimeout(timerRef.current);
        timerRef.current = setTimeout(() => {
          timerRef.current = null;
          if (mountedRef.current && seq === seqRef.current) {
            setCopiedKey(null);
          }
        }, durationMs);
      }
      return ok;
    },
    [durationMs],
  );

  return { copiedKey, copy, clear };
}
