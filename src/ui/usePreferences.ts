import { useCallback, useEffect, useState } from "react";

export type ThemeMode = "light" | "dark";
export type LayoutMode = "dock" | "sidebar";

export const THEME_STORAGE_KEY = "cca.ui.theme";
const LAYOUT_STORAGE_KEY = "cca.ui.layout";

export function applyThemeToDocument(theme: ThemeMode): void {
  if (typeof document !== "undefined") {
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.dataset.theme = theme;
  }
}

export function readStoredThemeMode(): ThemeMode {
  return readStorage(THEME_STORAGE_KEY, ["light", "dark"] as const, "light");
}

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
  const [theme, setTheme] = useState<ThemeMode>(readStoredThemeMode);

  useEffect(() => {
    applyThemeToDocument(theme);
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
  const [layout, setLayout] = useState<LayoutMode>(() =>
    readStorage(LAYOUT_STORAGE_KEY, ["dock", "sidebar"] as const, "dock"),
  );

  useEffect(() => {
    if (typeof document !== "undefined") {
      document.documentElement.dataset.layout = layout;
    }
  }, [layout]);

  const changeLayout = useCallback((explicit?: LayoutMode) => {
    setLayout((prev) => {
      const next: LayoutMode = explicit ?? (prev === "dock" ? "sidebar" : "dock");
      writeStorage(LAYOUT_STORAGE_KEY, next);
      return next;
    });
  }, []);

  return [layout, changeLayout];
}
