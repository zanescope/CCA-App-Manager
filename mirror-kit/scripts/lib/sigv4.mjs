// Pure WebCrypto AWS Signature Version 4 helper (zero dependencies).
// Runs identically in Cloudflare Workers and Node.js 20+.
// Supports both virtual-host-style (Aliyun OSS, Tencent COS, AWS S3) and path-style (Cloudflare R2, MinIO).
//
// SPDX-License-Identifier: AGPL-3.0-only

const encoder = new TextEncoder();

export function encodeRfc3986(value) {
  return encodeURIComponent(String(value)).replace(
    /[!'()*]/g,
    (ch) => `%${ch.charCodeAt(0).toString(16).toUpperCase()}`,
  );
}

export function encodeS3Key(rawKey) {
  const normalized = String(rawKey || "").replace(/^\/+/, "");
  if (!normalized) return "";
  return normalized
    .split("/")
    .map((segment) => encodeRfc3986(segment))
    .join("/");
}

export function formatAmzDate(date = new Date()) {
  const iso = date.toISOString().replace(/[-:]/g, "").replace(/\.\d{3}Z$/, "Z");
  return {
    amzDate: iso,
    dateStamp: iso.slice(0, 8),
  };
}

function toHex(buffer) {
  const bytes = buffer instanceof Uint8Array ? buffer : new Uint8Array(buffer);
  let out = "";
  for (let i = 0; i < bytes.length; i += 1) {
    out += bytes[i].toString(16).padStart(2, "0");
  }
  return out;
}

export async function sha256Hex(data) {
  const input = typeof data === "string" ? encoder.encode(data) : data;
  const digest = await globalThis.crypto.subtle.digest("SHA-256", input);
  return toHex(digest);
}

async function hmacSha256(keyBytes, message) {
  const cryptoKey = await globalThis.crypto.subtle.importKey(
    "raw",
    keyBytes,
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const sig = await globalThis.crypto.subtle.sign("HMAC", cryptoKey, encoder.encode(message));
  return new Uint8Array(sig);
}

async function deriveSigningKey(secretAccessKey, dateStamp, region, service) {
  const kDate = await hmacSha256(encoder.encode(`AWS4${secretAccessKey}`), dateStamp);
  const kRegion = await hmacSha256(kDate, region);
  const kService = await hmacSha256(kRegion, service);
  return hmacSha256(kService, "aws4_request");
}

export function normalizeEndpointUrl(rawEndpoint, { allowInsecureLocal = false } = {}) {
  const parsed = new URL(String(rawEndpoint || "").trim());
  const isLoopback = parsed.hostname === "127.0.0.1" || parsed.hostname === "localhost";
  if (parsed.protocol !== "https:" && !(allowInsecureLocal && parsed.protocol === "http:" && isLoopback)) {
    throw new Error(`S3 endpoint must use https:// (got ${parsed.protocol})`);
  }
  if (parsed.username || parsed.password || parsed.search || parsed.hash) {
    throw new Error("S3 endpoint must not contain credentials, query parameters, or fragment.");
  }
  return parsed;
}

/**
 * Resolve target S3 URL, host header, and canonical URI for an object key.
 * - `virtual-host` (default): `https://<bucket>.<endpoint-host>/<key>` (required by Aliyun OSS / Tencent COS)
 * - `path`: `https://<endpoint-host>/<bucket>/<key>` (standard for Cloudflare R2 S3 API / MinIO)
 */
export function buildS3TargetUrl({
  endpoint,
  bucket,
  key,
  addressingStyle = "virtual-host",
  allowInsecureLocal = false,
}) {
  const cleanBucket = String(bucket || "").trim();
  if (!cleanBucket || !/^[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]$/.test(cleanBucket)) {
    throw new Error(`Invalid S3 bucket name: ${cleanBucket}`);
  }
  const parsed = normalizeEndpointUrl(endpoint, { allowInsecureLocal });
  const encodedKey = encodeS3Key(key);
  const basePath = parsed.pathname.replace(/\/+$/, "");

  if (addressingStyle === "virtual-host") {
    const hostWithBucket = `${cleanBucket}.${parsed.hostname}`;
    const authority = parsed.port ? `${hostWithBucket}:${parsed.port}` : hostWithBucket;
    const canonicalUri = `${basePath}/${encodedKey}`.replace(/\/{2,}/g, "/");
    return {
      origin: `${parsed.protocol}//${authority}`,
      host: authority,
      canonicalUri,
      url: `${parsed.protocol}//${authority}${canonicalUri}`,
    };
  }

  if (addressingStyle === "path") {
    const authority = parsed.host;
    const encodedBucket = encodeRfc3986(cleanBucket);
    const canonicalUri = `${basePath}/${encodedBucket}/${encodedKey}`.replace(/\/{2,}/g, "/");
    return {
      origin: `${parsed.protocol}//${authority}`,
      host: authority,
      canonicalUri,
      url: `${parsed.protocol}//${authority}${canonicalUri}`,
    };
  }

  throw new Error(`Unsupported S3 addressingStyle: ${addressingStyle}`);
}

function buildCanonicalQueryString(entries) {
  return [...entries]
    .sort(([kA, vA], [kB, vB]) => (kA < kB ? -1 : kA > kB ? 1 : vA < vB ? -1 : vA > vB ? 1 : 0))
    .map(([k, v]) => `${encodeRfc3986(k)}=${encodeRfc3986(v)}`)
    .join("&");
}

/**
 * Generate an AWS SigV4 query-string pre-signed GET URL for S3-compatible object storage.
 */
export async function presignS3GetUrl({
  endpoint,
  bucket,
  key,
  region = "auto",
  accessKeyId,
  secretAccessKey,
  sessionToken = "",
  expiresSeconds = 900,
  addressingStyle = "virtual-host",
  responseContentDisposition = "",
  allowInsecureLocal = false,
  now = new Date(),
}) {
  if (!accessKeyId || !secretAccessKey) {
    throw new Error("Missing S3 accessKeyId or secretAccessKey.");
  }
  const ttl = Math.max(60, Math.min(3600, Math.trunc(Number(expiresSeconds) || 900)));
  const cleanRegion = String(region || "auto").trim() || "auto";
  const target = buildS3TargetUrl({ endpoint, bucket, key, addressingStyle, allowInsecureLocal });
  const { amzDate, dateStamp } = formatAmzDate(now);
  const credentialScope = `${dateStamp}/${cleanRegion}/s3/aws4_request`;

  const queryParams = [
    ["X-Amz-Algorithm", "AWS4-HMAC-SHA256"],
    ["X-Amz-Credential", `${accessKeyId}/${credentialScope}`],
    ["X-Amz-Date", amzDate],
    ["X-Amz-Expires", String(ttl)],
    ["X-Amz-SignedHeaders", "host"],
  ];
  if (sessionToken) {
    queryParams.push(["X-Amz-Security-Token", sessionToken]);
  }
  if (responseContentDisposition) {
    queryParams.push(["response-content-disposition", responseContentDisposition]);
  }

  const canonicalQuery = buildCanonicalQueryString(queryParams);
  const canonicalHeaders = `host:${target.host}\n`;
  const canonicalRequest = [
    "GET",
    target.canonicalUri,
    canonicalQuery,
    canonicalHeaders,
    "host",
    "UNSIGNED-PAYLOAD",
  ].join("\n");

  const stringToSign = [
    "AWS4-HMAC-SHA256",
    amzDate,
    credentialScope,
    await sha256Hex(canonicalRequest),
  ].join("\n");

  const signingKey = await deriveSigningKey(secretAccessKey, dateStamp, cleanRegion, "s3");
  const signature = toHex(await hmacSha256(signingKey, stringToSign));
  const signedQuery = `${canonicalQuery}&X-Amz-Signature=${signature}`;

  return {
    url: `${target.url}?${signedQuery}`,
    host: target.host,
    expiresAt: new Date(now.getTime() + ttl * 1000).toISOString(),
  };
}

/**
 * Sign an S3 HTTP request (e.g. HEAD / PUT) using AWS SigV4 Authorization header.
 */
export async function signS3Request({
  method = "PUT",
  endpoint,
  bucket,
  key,
  region = "auto",
  accessKeyId,
  secretAccessKey,
  sessionToken = "",
  headers = {},
  payloadHash = "UNSIGNED-PAYLOAD",
  addressingStyle = "path",
  allowInsecureLocal = false,
  now = new Date(),
}) {
  if (!accessKeyId || !secretAccessKey) {
    throw new Error("Missing S3 accessKeyId or secretAccessKey.");
  }
  const cleanMethod = String(method).toUpperCase();
  const cleanRegion = String(region || "auto").trim() || "auto";
  const target = buildS3TargetUrl({ endpoint, bucket, key, addressingStyle, allowInsecureLocal });
  const { amzDate, dateStamp } = formatAmzDate(now);
  const credentialScope = `${dateStamp}/${cleanRegion}/s3/aws4_request`;

  const normalizedHeaders = new Map();
  normalizedHeaders.set("host", target.host);
  normalizedHeaders.set("x-amz-content-sha256", payloadHash);
  normalizedHeaders.set("x-amz-date", amzDate);
  if (sessionToken) {
    normalizedHeaders.set("x-amz-security-token", sessionToken);
  }
  for (const [k, v] of Object.entries(headers || {})) {
    if (v == null || v === "") continue;
    normalizedHeaders.set(k.toLowerCase().trim(), String(v).trim().replace(/\s+/g, " "));
  }

  const sortedNames = [...normalizedHeaders.keys()].sort();
  const canonicalHeaders = sortedNames.map((name) => `${name}:${normalizedHeaders.get(name)}\n`).join("");
  const signedHeaders = sortedNames.join(";");
  const canonicalRequest = [
    cleanMethod,
    target.canonicalUri,
    "",
    canonicalHeaders,
    signedHeaders,
    payloadHash,
  ].join("\n");

  const stringToSign = [
    "AWS4-HMAC-SHA256",
    amzDate,
    credentialScope,
    await sha256Hex(canonicalRequest),
  ].join("\n");

  const signingKey = await deriveSigningKey(secretAccessKey, dateStamp, cleanRegion, "s3");
  const signature = toHex(await hmacSha256(signingKey, stringToSign));
  const authorization = `AWS4-HMAC-SHA256 Credential=${accessKeyId}/${credentialScope}, SignedHeaders=${signedHeaders}, Signature=${signature}`;

  const outHeaders = {};
  for (const [k, v] of normalizedHeaders.entries()) {
    if (k === "host") continue;
    outHeaders[k] = v;
  }
  outHeaders.authorization = authorization;

  return {
    url: target.url,
    host: target.host,
    headers: outHeaders,
  };
}
