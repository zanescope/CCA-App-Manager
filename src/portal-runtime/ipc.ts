import { invoke } from "@tauri-apps/api/core";
import type { ConnectionSlot, PortalAccountStatus, PortalClient, SwitchPreview } from "../shared/ipc/generated";

export type LocalPortalContext = {
  client: PortalClient;
  action: "account_status" | "switch_official" | "switch_saved_provider";
  title: string;
  links: { id: string; label: string }[];
};

export const localPortal = {
  context: () => invoke<LocalPortalContext>("local_portal_context"),
  privacy: () => invoke<boolean>("local_portal_privacy"),
  status: (refresh: boolean) => invoke<PortalAccountStatus>("local_portal_status", { refresh }),
  open: (actionId: string) => invoke<void>("local_portal_open", { actionId }),
  preview: () => invoke<SwitchPreview>("local_portal_preview"),
  confirm: (confirmation: string) => invoke<ConnectionSlot>("local_portal_confirm", { confirmation }),
  discard: (confirmation: string) => invoke<boolean>("local_portal_discard", { confirmation }),
};

// Two missed seconds of local IPC expire a disclosure even when the request never settles.
export function readPrivacy(): Promise<boolean> {
  return new Promise(resolve => {
    const timeout = window.setTimeout(() => resolve(true), 2000);
    localPortal.privacy().then(value => resolve(value !== false), () => resolve(true))
      .finally(() => window.clearTimeout(timeout));
  });
}
