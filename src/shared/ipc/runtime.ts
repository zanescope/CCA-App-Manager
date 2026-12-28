import { invoke } from "@tauri-apps/api/core";
import type { IpcCommands } from "./generated";

export const REPOSITORY_URL = "https://github.com/zanescope/CCA-App-Manager";
export const MANAGER_RELEASES_URL = `${REPOSITORY_URL}/releases`;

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
    confirmExpiredRevision?: number;
    autoRestore?: boolean;
    syncEnabled?: boolean;
    mirrorPrefix?: string | null;
  } = {},
) {
  return invokeCommand("reconcile_client_compatibility", options);
}

export async function getManagerVersion() {
  if (!isTauriRuntime()) {
    return {
      currentVersion: "",
      platform: "preview",
      flavorId: "default",
      defaultReleasePageUrl: MANAGER_RELEASES_URL,
      defaultUpdateUrl: "https://api.github.com/repos/zanescope/CCA-App-Manager/releases/latest",
    };
  }
  return invokeCommand("get_manager_version");
}

export async function checkManagerUpdate(
  updateUrl?: string | null,
  mirrorPrefix?: string | null,
) {
  return invokeCommand("check_manager_update", {
    updateUrl: updateUrl?.trim() ? updateUrl.trim() : null,
    mirrorPrefix: mirrorPrefix?.trim() ? mirrorPrefix.trim() : null,
  });
}

export async function downloadManagerUpdate(params: {
  downloadUrl: string;
  fileName: string;
  expectedSizeBytes: number;
  expectedSha256: string;
  mirrorPrefix?: string | null;
}) {
  return invokeCommand("download_manager_update", {
    downloadUrl: params.downloadUrl,
    fileName: params.fileName,
    expectedSizeBytes: params.expectedSizeBytes,
    expectedSha256: params.expectedSha256,
    mirrorPrefix: params.mirrorPrefix?.trim() ? params.mirrorPrefix.trim() : null,
  });
}

export async function launchManagerInstaller(fileName: string, expectedSha256: string) {
  return invokeCommand("launch_manager_installer", {
    fileName,
    expectedSha256,
  });
}

export async function openManagerReleaseUrl(url?: string | null): Promise<void> {
  const target = url?.trim() || MANAGER_RELEASES_URL;
  if (!isTauriRuntime()) {
    if (typeof window !== "undefined") {
      window.open(target, "_blank", "noopener,noreferrer");
    }
    return;
  }
  await invokeCommand("open_manager_release_url", { url: target });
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
