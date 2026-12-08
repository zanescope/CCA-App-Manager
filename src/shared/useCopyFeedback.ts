import { useCallback, useEffect, useRef, useState } from "react";

export async function copyToClipboard(text: string): Promise<boolean> {
  if (typeof navigator === "undefined" || !navigator.clipboard?.writeText) return false;
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

export function useCopyFeedback<K extends string = string>(durationMs = 1500) {
  const [copiedKey, setCopiedKey] = useState<K | null>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => () => {
    if (timerRef.current) clearTimeout(timerRef.current);
  }, []);

  const clear = useCallback(() => {
    if (timerRef.current) clearTimeout(timerRef.current);
    timerRef.current = null;
    setCopiedKey(null);
  }, []);

  const copy = useCallback(
    async (key: K, value: string): Promise<boolean> => {
      const ok = await copyToClipboard(value);
      if (ok) {
        setCopiedKey(key);
        if (timerRef.current) clearTimeout(timerRef.current);
        timerRef.current = setTimeout(() => {
          timerRef.current = null;
          setCopiedKey(null);
        }, durationMs);
      }
      return ok;
    },
    [durationMs],
  );

  return { copiedKey, copy, clear };
}
