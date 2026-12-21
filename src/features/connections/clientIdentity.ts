import type { ConnectionClient, PortalClient, TargetApp } from "../../shared/ipc";

export const CONNECTION_CLIENT_NAMES: Record<ConnectionClient, string> = {
  codex: "Codex Desktop / CLI",
  "claude-desktop": "Claude Desktop",
  "claude-code": "Claude Code",
  antigravity: "Antigravity",
};

export const PORTAL_CLIENT_NAMES: Record<PortalClient, string> = {
  codex: "Codex Desktop",
  claude: "Claude Desktop",
  antigravity: "Antigravity App",
};

export const CONNECTION_REFRESH_EVENT = "cca:connection-refresh-requested";
export const CC_SWITCH_IMPORT_PREFIX = "ccswitch://v1/import?";
export const MAX_IMPORT_BYTES = 1024 * 1024;

export function portalBusyKey(client: PortalClient): string {
  return `client-portal-action:${client}`;
}

export function toTargetApp(client: ConnectionClient): TargetApp {
  if (client === "claude-code" || client === "claude-desktop") return "claude";
  return client;
}

export function toDesktopProcessTarget(client: ConnectionClient): TargetApp | null {
  switch (client) {
    case "codex":
      return "codex";
    case "claude-desktop":
      return "claude";
    case "antigravity":
      return "antigravity";
    case "claude-code":
      return null;
  }
}

export function toPortalClient(client: ConnectionClient): PortalClient | null {
  switch (client) {
    case "codex":
      return "codex";
    case "claude-desktop":
      return "claude";
    case "antigravity":
      return "antigravity";
    case "claude-code":
      return null;
  }
}

export function toConnectionClient(client: PortalClient): ConnectionClient {
  return client === "claude" ? "claude-desktop" : client;
}

const PUBLIC_CREDENTIAL_PATTERN =
  /\b(?:sk[-_][\w-]{6,}|AIza[\w-]{8,}|gh[pousr]_[\w-]{16,}|eyJ[\w-]+\.eyJ[\w-]+\.|(?:Bearer|Basic)\s+\S+)/i;

export function hasEmbeddedCredential(value: string): boolean {
  return PUBLIC_CREDENTIAL_PATTERN.test(value);
}
