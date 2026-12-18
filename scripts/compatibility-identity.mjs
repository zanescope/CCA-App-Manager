// Only call isPreviousPayload after verifying the original signed bytes.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { parseUniqueJson } from "./pack-schema.mjs";

function embedded(name) {
  const file = new URL("../compatibility/" + name, import.meta.url);
  return parseUniqueJson(readFileSync(file, "utf8"), name);
}

export const channel = embedded("default.json");
export const policy = embedded("policy.json");

export function isPreviousPayload(payload, publicKey) {
  return publicKey === channel.publicKey &&
    channel.previousPayloadSha256.includes(createHash("sha256").update(payload).digest("hex"));
}
