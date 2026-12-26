import type { CcSwitchProvider } from "../../shared/ipc";

const publicFields = new Set([
  "resource", "app", "endpoint", "model", "sonnetModel", "opusModel", "haikuModel", "apiFormat",
]);
const credential = /\b(?:sk[-_][\w-]{6,}|AIza[\w-]{8,}|gh[pousr]_[\w-]{16,}|eyJ[\w-]+\.eyJ[\w-]+\.)/i;

// Match the native import boundary for literal addresses. DNS answers are
// checked by the transport when the user explicitly verifies the route.
function publicAddress(hostname: string): boolean {
  if (hostname.startsWith("[")) {
    const [a, b] = hostname.slice(1, -1).split(":").map((part) => parseInt(part || "0", 16));
    return (a & 0xe000) === 0x2000 && !(a === 0x2001 && (b < 0x200 || b === 0xdb8))
      && a !== 0x2002 && !(a === 0x3fff && b < 0x1000);
  }
  if (!/^\d+\.\d+\.\d+\.\d+$/.test(hostname)) return true;
  const [a, b, c] = hostname.split(".").map(Number);
  return !(
    [0, 10, 127].includes(a) || a >= 224 ||
    (a === 100 && b >= 64 && b <= 127) || (a === 169 && b === 254) ||
    (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168) ||
    (a === 192 && b === 0 && (c === 0 || c === 2)) || (a === 192 && b === 88 && c === 99) ||
    (a === 198 && (b === 18 || b === 19 || (b === 51 && c === 100))) ||
    (a === 203 && b === 0 && c === 113) || hostname === "168.63.129.16"
  );
}

function validEndpoint(value: string): boolean {
  if (value.length > 2048 || credential.test(value)) return false;
  // Inspect the spelling before URL normalizes credentials, dot segments or numeric hosts.
  const match = /^https:\/\/([a-zA-Z0-9.:\[\]-]+)(?:\/[a-zA-Z0-9._~+/-]*)?$/.exec(value);
  if (!match || match[1].endsWith(":") || /\/\.{1,2}(?:\/|$)/.test(value)) return false;
  const { hostname, port } = new URL(value);
  if (port === "0" || hostname === "localhost" || hostname.endsWith(".localhost")) return false;
  if (hostname.startsWith(".") || hostname.endsWith(".") || hostname.includes("..")) return false;
  return publicAddress(hostname) && (hostname.startsWith("[") || hostname === match[1].split(":")[0].toLowerCase());
}

function validModel(value: string): boolean {
  return /^[\w./:@+\[\]~-]{1,256}$/.test(value) && !value.includes("://") && !credential.test(value);
}

/** Called only on explicit paste submission. Never decode or forward private/embedded fields. */
export function parseCcSwitchProvider(raw: string): CcSwitchProvider | null {
  if (raw.length > 32_768 || /[\s\p{Cc}#\\]|%(?![\da-f]{2})/iu.test(raw)) return null;
  const query = raw.indexOf("?");
  if (query < 0) return null;
  const route = raw.slice(0, query);
  if (route !== "ccswitch://v1/import" && route !== "cca://v1/import") return null;

  try {
    const seen = new Set<string>();
    const fields = new Map<string, string>();
    for (const pair of raw.slice(query + 1).split("&")) {
      const split = pair.indexOf("=");
      if (split <= 0 || split === pair.length - 1) return null;
      const key = pair.slice(0, split);
      if (!/^[a-zA-Z][\w-]*$/.test(key) || seen.has(key)) return null;
      seen.add(key);
      if (publicFields.has(key)) {
        fields.set(key, decodeURIComponent(pair.slice(split + 1).replace(/\+/g, " ")));
      }
    }
    const app = fields.get("app");
    const endpoint = fields.get("endpoint");
    if (fields.get("resource") !== "provider" || !endpoint || !validEndpoint(endpoint)) return null;
    if (app !== "claude" && app !== "claude-desktop" && app !== "codex") return null;
    const model = fields.get("model") ?? fields.get("sonnetModel");
    if (!model || !validModel(model)) return null;

    const provider: CcSwitchProvider = { app, endpoint, model };
    const format = fields.get("apiFormat");
    if (format !== undefined) {
      if (format !== (app === "codex" ? "openai_responses" : "anthropic")) return null;
      provider.apiFormat = format;
    }
    for (const field of ["sonnetModel", "opusModel", "haikuModel"] as const) {
      const roleModel = fields.get(field);
      if (roleModel === undefined) continue;
      if (app === "codex" || !validModel(roleModel)) return null;
      provider[field] = roleModel;
    }
    return provider;
  } catch {
    // Invalid UTF-8 or malformed endpoint. Never echo the exception or supplied text.
    return null;
  }
}
