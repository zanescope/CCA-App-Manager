import { useCallback, useEffect, useState } from "react";

export type ThemeMode = "dark" | "light";
export type LayoutMode = "sidebar" | "vendor";

const THEME_STORAGE_KEY = "cca.ui.theme";
const LAYOUT_STORAGE_KEY = "cca.ui.layout";

function readStorage<T extends string>(key: string, allowed: readonly T[], fallback: T): T {
  try {
    if (typeof window === "undefined" || !window.localStorage) return fallback;
    const raw = window.localStorage.getItem(key);
    return raw && (allowed as readonly string[]).includes(raw) ? (raw as T) : fallback;
  } catch {
    return fallback;
  }
}

function writeStorage(key: string, value: string): void {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      window.localStorage.setItem(key, value);
    }
  } catch {
    // Ignore restricted storage environments.
  }
}

export function useThemeMode(): [ThemeMode, () => void] {
  const [theme, setTheme] = useState<ThemeMode>(() => readStorage(THEME_STORAGE_KEY, ["dark", "light"] as const, "dark"));

  useEffect(() => {
    if (typeof document !== "undefined") {
      document.documentElement.dataset.theme = theme;
    }
  }, [theme]);

  const toggle = useCallback(() => {
    setTheme((prev) => {
      const next: ThemeMode = prev === "dark" ? "light" : "dark";
      writeStorage(THEME_STORAGE_KEY, next);
      return next;
    });
  }, []);

  return [theme, toggle];
}

export function useLayoutMode(): [LayoutMode, (next?: LayoutMode) => void] {
  // Default to Scheme B ("sidebar") per user direction; seamlessly switchable to Scheme V ("vendor").
  const [layout, setLayout] = useState<LayoutMode>(() =>
    readStorage(LAYOUT_STORAGE_KEY, ["sidebar", "vendor"] as const, "sidebar"),
  );

  const changeLayout = useCallback((explicit?: LayoutMode) => {
    setLayout((prev) => {
      const next: LayoutMode = explicit ?? (prev === "sidebar" ? "vendor" : "sidebar");
      writeStorage(LAYOUT_STORAGE_KEY, next);
      return next;
    });
  }, []);

  return [layout, changeLayout];
}
