import { useEffect } from "react";
import type { TabKey } from "./WorkbenchNavigation";

function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  if (target.isContentEditable) return true;
  return Boolean(target.closest('[contenteditable="true"]'));
}

interface DesktopShortcutsOptions {
  hasPortal: boolean;
  onSelectTab: (tab: TabKey) => void;
  onTogglePrivacy: () => void;
  privacyDisabled: boolean;
}

export function useDesktopShortcuts({
  hasPortal,
  onSelectTab,
  onTogglePrivacy,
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

      const map: Record<string, TabKey> = hasPortal
        ? { "1": "start", "2": "clean", "3": "portal", "4": "advanced" }
        : { "1": "start", "2": "clean", "3": "advanced" };
      const target = map[key];
      if (target) {
        event.preventDefault();
        onSelectTab(target);
      }
    }

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [hasPortal, onSelectTab, onTogglePrivacy, privacyDisabled]);
}
