import type { CcSwitchProvider } from "../../shared/ipc";
import { parseCcSwitchProvider } from "./ccSwitchProvider";
import { CC_SWITCH_IMPORT_PREFIX, MAX_IMPORT_BYTES } from "./clientIdentity";

export type ProvidedProfile = { provider: CcSwitchProvider; apiKey: string };

const encoder = new TextEncoder();
const fields = new Set(["app", "endpoint", "model", "sonnetModel", "opusModel", "haikuModel", "apiFormat"]);

export function providedClient(app: string): "claude-code" | "claude-desktop" | "codex" | null {
  if (app === "claude") return "claude-code";
  return app === "claude-desktop" || app === "codex" ? app : null;
}

export function providedClientName(app: string): string {
  switch (providedClient(app)) {
    case "claude-code": return "Claude Code";
    case "claude-desktop": return "Claude 桌面";
    case "codex": return "Codex";
    default: return "对应客户端";
  }
}

function validKey(key: string): boolean {
  return key.length > 0 && key.length <= 8192 && encoder.encode(key).length <= 8192
    && !/[\s\p{Cc}\p{Cf}\p{Cs}]/u.test(key);
}

function pastedLink(text: string): ProvidedProfile[] | null {
  // The public parser checks resource, duplicate parameters and malformed escapes.
  // Decode just the explicit key; embedded documents and scripts stay opaque.
  const provider = parseCcSwitchProvider(text);
  if (!provider) return null;
  const match = /(?:^|&)apiKey=([^&]+)/.exec(text.slice(CC_SWITCH_IMPORT_PREFIX.length));
  if (!match) return null;
  const apiKey = decodeURIComponent(match[1].replace(/\+/g, " "));
  return validKey(apiKey) ? [{ provider, apiKey }] : null;
}

function exchangeJson(text: string): ProvidedProfile[] | null {
  const input: unknown = JSON.parse(text.replace(/^\uFEFF/, ""));
  const entries: unknown[] = Array.isArray(input) ? input : [input];
  if (!entries.length || entries.length > 32) return null;

  const profiles: ProvidedProfile[] = [];
  let members = 0;
  for (const entry of entries) {
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) return null;
    const params = new URLSearchParams({ resource: "provider" });
    let apiKey = "";
    for (const [name, value] of Object.entries(entry)) {
      members++;
      if (typeof value !== "string") return null;
      if (name === "apiKey") apiKey = value;
      else if (fields.has(name)) params.set(name, value);
      else return null;
    }
    if (!validKey(apiKey) || !params.has("model")) return null;
    const provider = parseCcSwitchProvider(CC_SWITCH_IMPORT_PREFIX + params.toString());
    if (!provider) return null;
    profiles.push({ provider, apiKey });
  }
  // JSON.parse silently overwrites duplicate names. Count the separators outside
  // string literals in the validated flat document to reject ambiguous imports.
  let quoted = false;
  for (let i = 0; i < text.length; i++) {
    if (quoted && text[i] === "\\") i++;
    else if (text[i] === '"') quoted = !quoted;
    else if (!quoted && text[i] === ":") members--;
  }
  return members === 0 ? profiles : null;
}

/** For an explicit user import only. Never use this path for protocol activation. */
export function parseProvidedProfiles(text: string): ProvidedProfile[] | null {
  if (!text || text.length > MAX_IMPORT_BYTES || encoder.encode(text).length > MAX_IMPORT_BYTES) return null;
  try {
    const profiles = text.startsWith(CC_SWITCH_IMPORT_PREFIX) ? pastedLink(text) : exchangeJson(text);
    if (!profiles) return null;
    // A key from any row must never reach another row's public preview.
    for (const { provider } of profiles) {
      for (const value of Object.values(provider)) {
        if (typeof value === "string" && profiles.some(({ apiKey }) =>
          value === apiKey || (apiKey.length >= 4 && value.includes(apiKey)),
        )) return null;
      }
    }
    return profiles;
  } catch {
    // Parser exceptions can include excerpts of the original input.
    return null;
  }
}
