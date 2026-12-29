import type { ProviderProfile } from "../../shared/ipc";
import { hasEmbeddedCredential } from "./clientIdentity";
import type { RouteFields } from "./ProviderFields";

export function sameRoute(left: ProviderProfile, right: ProviderProfile): boolean {
  return (
    left.base_url === right.base_url &&
    left.model === right.model &&
    (left.wire_protocol ?? "openai") === (right.wire_protocol ?? "openai") &&
    (left.context_window ?? null) === (right.context_window ?? null) &&
    (left.sonnet_model ?? "") === (right.sonnet_model ?? "") &&
    (left.opus_model ?? "") === (right.opus_model ?? "") &&
    (left.haiku_model ?? "") === (right.haiku_model ?? "") &&
    (left.subagent_model ?? "") === (right.subagent_model ?? "")
  );
}

/** Normalized deduplication key for discovering and merging external profiles (strips trailing slashes). */
export function normalizedProfileKey(profile: ProviderProfile): string {
  return JSON.stringify([
    profile.base_url.replace(/\/+$/, ""),
    profile.model,
    profile.wire_protocol ?? "openai",
    profile.context_window ?? null,
    profile.sonnet_model,
    profile.opus_model,
    profile.haiku_model,
    profile.subagent_model,
  ]);
}

export function balanceOrigin(value: string): string | null {
  if (!value) return null;
  try {
    const url = new URL(value);
    if (url.protocol === "https:" && !url.username && !url.password) return url.origin;
  } catch {
    // Malformed saved endpoints cannot be a fallback for the official slot.
  }
  return null;
}

const loopbackNames = ["127.0.0.1", "[::1]", "localhost"];

function loopbackAuthority(raw: string, editing: boolean): boolean {
  const authority = raw.toLowerCase();
  return loopbackNames.some((host) => {
    if (authority === host || (editing && host.startsWith(authority))) return true;
    if (!authority.startsWith(host + ":")) return false;
    const port = authority.slice(host.length + 1);
    return (editing && port === "") || (/^\d+$/.test(port) && Number(port) > 0 && Number(port) <= 65535);
  });
}

/** Accept prefixes during editing only. Submission still requires routeOrigin. */
export function loopbackDraft(value: string): boolean {
  const raw = value.trim().toLowerCase();
  if ("http://".startsWith(raw)) return true;
  if (!raw.startsWith("http://")) return false;
  const rest = raw.slice(7);
  return loopbackAuthority(rest.split("/")[0], !rest.includes("/"));
}

/** Inspect the literal host before URL turns e.g. 127.1 into 127.0.0.1. */
export function routeOrigin(value: string): string | null {
  const raw = value.trim();
  if (/[?#\\\s]/.test(raw)) return null;
  const match = /^(https?):\/\/([^/]+)/i.exec(raw);
  if (!match || match[2].includes("@") || match[2].endsWith(":")) return null;
  if (match[1].toLowerCase() === "http" && !loopbackAuthority(match[2], false)) return null;
  try {
    const url = new URL(raw);
    return url.port !== "0" && !url.username && !url.password ? url.origin : null;
  } catch {
    return null;
  }
}

export function sameRouteOrigin(left: string, right: string): boolean {
  const origin = routeOrigin(left);
  return origin !== null && origin === routeOrigin(right);
}

export function isLocalGateway(value: string): boolean {
  return routeOrigin(value)?.startsWith("http://") === true;
}

export function publicFieldContainsKey(field: keyof RouteFields, value: string, key: string): boolean {
  if (field === "wireProtocol") return false;
  if (field === "contextWindow") {
    const raw = value.startsWith("custom:") ? value.slice("custom:".length).trim() : value.trim();
    if (/^\d*$/.test(raw)) return false;
  }
  const secret = key.trim();
  if (!secret) return false;
  // Only the three fixed loopback authorities can collide with a placeholder.
  // Public hosts still require the full credential check.
  let candidate = value;
  if (field === "baseUrl") {
    const raw = value.trim();
    const lower = raw.toLowerCase();
    if ("https://".startsWith(lower) || "http://".startsWith(lower)) return false;
    if (loopbackDraft(raw)) candidate = raw.replace(/^http:\/\/[^/]*/i, "");
  }
  if (candidate.trim() === secret || (secret.length >= 4 && candidate.includes(secret))) return true;
  if (field !== "baseUrl") return false;
  try {
    const path = new URL(value.trim()).pathname;
    let decoded = path;
    for (let i = 0; i <= 2; i++) {
      if (secret.length < 3 ? decoded.split("/").includes(secret) : decoded.includes(secret)) return true;
      decoded = decodeURIComponent(decoded);
    }
  } catch {
    // A partial input may not be a URL yet. Submission requires routeOrigin.
  }
  return false;
}

export function unsafePublicField(field: keyof RouteFields, value: string, key: string): boolean {
  if (field === "wireProtocol") return false;
  if (field === "contextWindow") {
    const raw = value.startsWith("custom:") ? value.slice("custom:".length).trim() : value.trim();
    if (/^\d*$/.test(raw)) return false;
    return publicFieldContainsKey(field, raw, key) || hasEmbeddedCredential(raw);
  }
  if (publicFieldContainsKey(field, value, key)) return true;
  if (hasEmbeddedCredential(value)) return true;
  if (field !== "baseUrl" || !value) return false;
  const raw = value.trim();
  const url = raw.toLowerCase();
  if ("https://".startsWith(url)) return false;
  if (/[?#\\\s]/.test(url)) return true;
  if (!url.startsWith("https://")) return !loopbackDraft(raw);
  const authority = url.slice(8).split("/")[0];
  return authority.includes("@") || (!authority.startsWith("[") && /:\D/.test(authority));
}
