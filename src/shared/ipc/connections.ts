import { listen } from "@tauri-apps/api/event";
import type {
  CcSwitchProvider,
  IpcCommands,
  ModelsCheckReport,
  PortalClient,
  SwitchPreview,
} from "./generated";
import { invokeCommand, isTauriRuntime } from "./runtime";

type ConnectionClient = IpcCommands["get_connection_status"]["args"]["client"];
type ConnectionSelection = IpcCommands["preview_connection_switch"]["args"]["selection"];

export type VerificationProfileRef = {
  profileClient: ConnectionClient;
  profileId: string;
  profileRevision?: string;
};

export function getPendingConnectionImport() {
  return invokeCommand("get_pending_connection_import");
}

export function getCcSwitchImportEnabled() {
  return invokeCommand("get_cc_switch_import_enabled");
}

export function getCcSwitchDefaultStatus() {
  return invokeCommand("get_cc_switch_default_status");
}

export function openCcSwitchDefaultApps() {
  return invokeCommand("open_cc_switch_default_apps");
}

export function discoverConnectionProfiles(client: ConnectionClient, source: "local" | "ccSwitch") {
  return invokeCommand("discover_connection_profiles", { client, source });
}

export function importProvidedProfile(
  client: ConnectionClient,
  provider: CcSwitchProvider,
  apiKey: string,
) {
  return invokeCommand("import_provided_profile", { client, provider, apiKey });
}

export function savePendingConnectionProfile(importId: string, keyName?: string) {
  return invokeCommand("save_pending_connection_profile", {
    importId,
    ...(keyName && { keyName }),
  });
}

export async function setCcSwitchImportEnabled(enabled: boolean): Promise<void> {
  await invokeCommand("set_cc_switch_import_enabled", { enabled });
}

export async function queueCcSwitchImport(provider: CcSwitchProvider): Promise<void> {
  await invokeCommand("queue_cc_switch_import", { provider });
}

export function previewConnectionImport(importId: string, apiKey?: string) {
  return invokeCommand("preview_connection_import", { importId, apiKey });
}

export function discardConnectionImport(importId: string) {
  return invokeCommand("discard_connection_import", { importId });
}

export async function listenConnectionImport(onWake: () => void): Promise<() => void> {
  if (!isTauriRuntime()) return () => {};
  return listen<null>("cca://connection-import", () => onWake(), { target: "main" });
}

export function balanceWindowActive() {
  return invokeCommand("balance_window_active");
}

export function queryProfileBalance(
  client: PortalClient,
  profileId: string,
  forceRefresh = false,
) {
  return invokeCommand("query_profile_balance", { client, profileId, forceRefresh });
}

export function listConnectionProfiles(client: ConnectionClient) {
  return invokeCommand("list_connection_profiles", { client });
}

export function deleteConnectionProfile(client: ConnectionClient, profileId: string) {
  return invokeCommand("delete_connection_profile", { client, profileId });
}

export function getConnectionStatus(client: ConnectionClient) {
  return invokeCommand("get_connection_status", { client });
}

export function previewConnectionSwitch(
  client: ConnectionClient,
  selection: ConnectionSelection,
) {
  return invokeCommand("preview_connection_switch", { client, selection });
}

export function previewClaudeSessionRepair(): Promise<SwitchPreview> {
  return invokeCommand("preview_claude_session_repair", {});
}

export function stageConnectionProvider(
  client: ConnectionClient,
  selection: ConnectionSelection,
) {
  return invokeCommand("stage_connection_provider", { client, selection });
}

export function saveConnectionProvider(client: ConnectionClient, confirmation: string) {
  return invokeCommand("save_connection_provider", { client, confirmation });
}

export function verifyConnectionPreview(client: ConnectionClient, confirmation: string) {
  return invokeCommand("verify_connection_preview", { client, confirmation });
}

export function confirmConnectionSwitch(client: ConnectionClient, confirmation: string, processReview?: string) {
  return invokeCommand("confirm_connection_switch", { client, confirmation, ...(processReview && { processReview }) });
}

export function discardConnectionPreview(confirmation: string) {
  return invokeCommand("discard_connection_preview", { confirmation });
}

export function recoverConnectionSwitch(client: ConnectionClient, processReview?: string) {
  return invokeCommand("recover_connection_switch", { client, ...(processReview && { processReview }) });
}

export async function verifyEndpointModels(
  baseUrl: string,
  apiKey: string,
  protocol: "openai" | "anthropic" | "gemini",
  allowSameOriginRedirects = false,
  profile?: VerificationProfileRef,
): Promise<ModelsCheckReport> {
  return invokeCommand("verify_endpoint_models", {
    baseUrl,
    apiKey,
    protocol,
    allowSameOriginRedirects,
    ...profile,
  });
}
