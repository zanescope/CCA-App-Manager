import { useEffect } from "react";
import type { LayoutMode } from "../ui/usePreferences";
import type { SidebarTabKey, TabKey } from "./WorkbenchNavigation";

export function privacyShortcut(os?: string) {
  return os === "macos" ? "⌘⇧P" : "Ctrl+Shift+P";
}

function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  if (target.isContentEditable) return true;
  return Boolean(target.closest('[contenteditable="true"]'));
}

interface DesktopShortcutsOptions {
  layout: LayoutMode;
  hasPortal: boolean;
  onSelectTab: (tab: TabKey) => void;
  onSelectSidebarTab: (tab: SidebarTabKey) => void;
  onTogglePrivacy: () => void;
  onOpenUpdates: () => void;
  privacyDisabled: boolean;
}

export function useDesktopShortcuts({
  layout,
  hasPortal,
  onSelectTab,
  onSelectSidebarTab,
  onTogglePrivacy,
  onOpenUpdates,
  privacyDisabled,
}: DesktopShortcutsOptions) {
  useEffect(() => {
    function handleKeyDown(event: KeyboardEvent) {
      const mod = event.ctrlKey || event.metaKey;
      if (!mod || event.altKey) return;
      if (isEditableElement(event.target)) return;

      const key = event.key.toLowerCase();
      if (event.shiftKey && key === "p") {
        if (!privacyDisabled) {
          event.preventDefault();
          onTogglePrivacy();
        }
        return;
      }

      if (event.shiftKey) return;
      if (key === "6") {
        event.preventDefault();
        onOpenUpdates();
        return;
      }

      if (layout === "sidebar") {
        const map: Record<string, SidebarTabKey> = {
          "1": "localize",
          "2": "connect",
          "3": "verify",
          "4": "audit",
          ...(hasPortal ? { "5": "portal" as const } : {}),
        };
        const target = map[key];
        if (target) {
          event.preventDefault();
          onSelectSidebarTab(target);
        }
        return;
      }

      const map: Record<string, TabKey> = {
        "1": "start",
        "2": "clean",
        "3": "advanced",
        ...(hasPortal ? { "4": "portal" as const } : {}),
      };
      const target = map[key];
      if (target) {
        event.preventDefault();
        onSelectTab(target);
      }
    }

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [layout, hasPortal, onSelectTab, onSelectSidebarTab, onOpenUpdates, onTogglePrivacy, privacyDisabled]);
}
