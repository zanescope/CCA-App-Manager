import type { ProviderProfile } from "../../shared/ipc";
import { hasEmbeddedCredential } from "./clientIdentity";
import type { RouteFields } from "./ProviderFields";

export function sameRoute(left: ProviderProfile, right: ProviderProfile): boolean {
  return (
    left.base_url === right.base_url &&
    left.model === right.model &&
    (left.wire_protocol ?? "openai") === (right.wire_protocol ?? "openai") &&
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

export function unsafePublicField(field: keyof RouteFields, value: string, key: string): boolean {
  if (field === "wireProtocol") return false;
  const secret = key.trim();
  if (secret && (value.trim() === secret || (secret.length >= 4 && value.includes(secret)))) return true;
  if (hasEmbeddedCredential(value)) return true;
  if (field !== "baseUrl" || !value) return false;
  const url = value.trim().toLowerCase();
  if ("https://".startsWith(url)) return false;
  if (!url.startsWith("https://") || /[?#\\\s]/.test(url)) return true;
  const authority = url.slice(8).split("/")[0];
  return authority.includes("@") || (!authority.startsWith("[") && /:\D/.test(authority));
}
