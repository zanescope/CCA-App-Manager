import { invoke } from "@tauri-apps/api/core";
import type { IpcCommands } from "./generated";

export const REPOSITORY_URL = "https://github.com/zanescope/CCA-App-Manager";

const previewPrivacyKey = "cca.browser-preview.privacy";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export function invokeCommand<K extends keyof IpcCommands>(
  name: K,
  ...args: {} extends IpcCommands[K]["args"]
    ? [args?: IpcCommands[K]["args"]]
    : [args: IpcCommands[K]["args"]]
): Promise<IpcCommands[K]["result"]> {
  return invoke<IpcCommands[K]["result"]>(name, args[0]);
}

export function getBuildFlavor() {
  return invokeCommand("get_build_flavor");
}

export function reconcileClientCompatibility(
  options: {
    forceSync?: boolean;
    autoRestore?: boolean;
    syncEnabled?: boolean;
  } = {},
) {
  return invokeCommand("reconcile_client_compatibility", options);
}

export async function openBrandSupportLink(id: string): Promise<void> {
  await invokeCommand("open_brand_support_link", { id });
}

export async function openRepositoryUrl(): Promise<void> {
  if (!isTauriRuntime()) {
    if (typeof window !== "undefined") {
      window.open(REPOSITORY_URL, "_blank", "noopener,noreferrer");
    }
    return;
  }
  await invokeCommand("open_repository_url");
}

export async function getPrivacyMode(): Promise<boolean> {
  if (!isTauriRuntime()) return window.localStorage.getItem(previewPrivacyKey) !== "false";
  return invokeCommand("get_privacy_mode");
}

export async function setPrivacyMode(privacyMode: boolean): Promise<void> {
  if (!isTauriRuntime()) {
    window.localStorage.setItem(previewPrivacyKey, String(privacyMode));
    return;
  }
  await invokeCommand("set_privacy_mode", { privacyMode });
}
