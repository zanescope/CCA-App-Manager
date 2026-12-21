import { useCallback, useRef } from "react";

/**
 * Keeps an uncontrolled secret input clear on mount and unmount so pasted keys
 * never enter React state or outlive the dialog.
 */
export function useTransientSecretInput() {
  const inputRef = useRef<HTMLInputElement | null>(null);
  const bindInput = useCallback((node: HTMLInputElement | null) => {
    if (inputRef.current) inputRef.current.value = "";
    inputRef.current = node;
    if (node) node.value = "";
  }, []);
  const clearInput = useCallback(() => {
    if (inputRef.current) inputRef.current.value = "";
  }, []);
  return { inputRef, bindInput, clearInput };
}
