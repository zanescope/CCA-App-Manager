import { useEffect } from "react";
import type { LayoutMode } from "../ui/usePreferences";
import type { TabKey } from "./WorkbenchNavigation";
import type { VendorTabKey } from "./VendorWorkspace";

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
  onSelectVendorTab: (tab: VendorTabKey) => void;
  onTogglePrivacy: () => void;
  privacyDisabled: boolean;
}

export function useDesktopShortcuts({
  layout,
  hasPortal,
  onSelectTab,
  onSelectVendorTab,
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

      if (layout === "sidebar") {
        const map: Record<string, TabKey> = {
          "1": "localize",
          "2": "connect",
          "3": "verify",
          "4": "audit",
          ...(hasPortal ? { "5": "portal" as const } : {}),
        };
        const target = map[key];
        if (target) {
          event.preventDefault();
          onSelectTab(target);
        }
      } else {
        const map: Record<string, VendorTabKey> = {
          "1": "codex",
          "2": "claude",
          "3": "antigravity",
          "4": "verify",
          "5": "audit",
        };
        const target = map[key];
        if (target) {
          event.preventDefault();
          onSelectVendorTab(target);
        }
      }
    }

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [layout, hasPortal, onSelectTab, onSelectVendorTab, onTogglePrivacy, privacyDisabled]);
}
