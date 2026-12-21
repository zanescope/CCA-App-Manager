import type {
  AntigravityPortalApplyResult,
  AntigravityPortalRemoveResult,
  ClaudePortalApplyResult,
  ClaudePortalRemoveResult,
  ClaudeStatusLineApplyResult,
  ClaudeStatusLineRemoveResult,
  CodexNativeMcpInstallReport,
  PortalClient,
  PortalPresentation,
} from "./generated";
import { invokeCommand } from "./runtime";

export async function activateClientPortalAction(
  client: PortalClient,
  actionId: string,
): Promise<void> {
  await invokeCommand("activate_client_portal_action", { client, actionId });
}

export function getClientPortalStatus(client: PortalClient, refresh: boolean) {
  return invokeCommand("get_client_portal_status", { client, refresh });
}

export function exportClientPortalPackage(
  client: PortalClient,
  presentation?: PortalPresentation,
): Promise<string> {
  return invokeCommand("export_client_portal_package", { client, presentation });
}

export function installAntigravityAppPlugin() {
  return invokeCommand("install_antigravity_app_plugin");
}

export function installCodexNativeMcpPlugin(): Promise<CodexNativeMcpInstallReport> {
  return invokeCommand("install_codex_native_mcp_plugin");
}

export async function applyClaudeCodeStatusline(): Promise<ClaudeStatusLineApplyResult> {
  return invokeCommand("apply_claude_code_statusline");
}

export async function removeClaudeCodeStatusline(): Promise<ClaudeStatusLineRemoveResult> {
  return invokeCommand("remove_claude_code_statusline");
}

export async function applyClaudeInProcessPortal(
  asarPath: string,
  allowModeRelaunch = true,
): Promise<ClaudePortalApplyResult> {
  return invokeCommand("apply_claude_in_process_portal", {
    asarPath,
    allowModeRelaunch,
  });
}

export async function removeClaudeInProcessPortal(
  asarPath: string,
): Promise<ClaudePortalRemoveResult> {
  return invokeCommand("remove_claude_in_process_portal", { asarPath });
}

export async function applyAntigravityInProcessPortal(
  asarPath: string,
  allowRouteSwitch = true,
): Promise<AntigravityPortalApplyResult> {
  return invokeCommand("apply_antigravity_in_process_portal", {
    asarPath,
    allowRouteSwitch,
  });
}

export async function removeAntigravityInProcessPortal(
  asarPath: string,
): Promise<AntigravityPortalRemoveResult> {
  return invokeCommand("remove_antigravity_in_process_portal", { asarPath });
}
