// Clean-room Cloudflare Worker for dual-tier R2 / CN-S3 geo-routed installer mirrors.
//
// Routes:
// - GET|HEAD /health           -> safe JSON status (never leaks secrets)
// - GET|HEAD /catalog.json     -> 200 OK directly from R2 (ZERO 302 redirect, required by CCA-App-Manager)
// - GET|HEAD /SHA256SUMS.txt   -> 200 OK directly from R2
// - GET|HEAD /catalog.sha256   -> 200 OK directly from R2
// - GET|HEAD /dl/<object-key>  -> CN + CN_S3_* configured => 302 AWS SigV4 pre-signed HTTPS URL;
//                                 otherwise => direct R2 streaming with HTTP Range / 206 resume
// - GET|HEAD /r2/<object-key>  -> direct R2 streaming with HTTP Range / 206 resume
//
// Architectural concept inspired by MIT-licensed Wangnov/agents-mirror-kit;
// implemented independently from scratch for CCA-App-Manager's CatalogManifest contract.
//
// SPDX-License-Identifier: AGPL-3.0-only

import { presignS3GetUrl } from "../scripts/lib/sigv4.mjs";

const DIRECT_METADATA_FILES = new Map([
  ["/catalog.json", { key: "catalog.json", contentType: "application/json; charset=utf-8" }],
  ["/SHA256SUMS.txt", { key: "SHA256SUMS.txt", contentType: "text/plain; charset=utf-8" }],
  ["/catalog.sha256", { key: "catalog.sha256", contentType: "text/plain; charset=utf-8" }],
]);

export function validateObjectKey(rawSuffix) {
  let decoded;
  try {
    decoded = decodeURIComponent(rawSuffix);
  } catch {
    return null;
  }
  const key = decoded.replace(/^\/+/, "");
  if (
    !key ||
    key.length > 512 ||
    key.includes("..") ||
    key.includes("\\") ||
    !/^[A-Za-z0-9._/-]+$/.test(key)
  ) {
    return null;
  }
  const segments = key.split("/");
  if (segments.some((seg) => !seg || seg === "." || seg === "..")) {
    return null;
  }
  return key;
}

export function parseSingleByteRange(rangeHeader, totalSize) {
  if (!rangeHeader || !Number.isSafeInteger(totalSize) || totalSize <= 0) {
    return null;
  }
  const match = String(rangeHeader)
    .trim()
    .match(/^bytes=(\d*)-(\d*)$/i);
  if (!match) return { invalid: true };
  const [, rawStart, rawEnd] = match;
  if (!rawStart && !rawEnd) return { invalid: true };

  let start;
  let end;
  if (!rawStart && rawEnd) {
    const suffix = Number.parseInt(rawEnd, 10);
    if (!Number.isSafeInteger(suffix) || suffix <= 0) return { invalid: true };
    start = Math.max(0, totalSize - suffix);
    end = totalSize - 1;
  } else {
    start = Number.parseInt(rawStart, 10);
    end = rawEnd ? Number.parseInt(rawEnd, 10) : totalSize - 1;
    if (!Number.isSafeInteger(start) || !Number.isSafeInteger(end) || start < 0 || start >= totalSize) {
      return { invalid: true };
    }
    end = Math.min(end, totalSize - 1);
    if (end < start) return { invalid: true };
  }

  return {
    invalid: false,
    offset: start,
    length: end - start + 1,
    end,
  };
}

function isCnS3Configured(env) {
  return Boolean(
    env?.CN_S3_ENDPOINT &&
      env?.CN_S3_BUCKET &&
      env?.CN_S3_ACCESS_KEY_ID &&
      env?.CN_S3_SECRET_ACCESS_KEY,
  );
}

function getVisitorCountry(request) {
  const cfCountry = request?.cf?.country;
  if (typeof cfCountry === "string" && cfCountry.trim()) {
    return cfCountry.trim().toUpperCase();
  }
  const headerCountry = request.headers.get("CF-IPCountry") || "";
  return headerCountry.trim().toUpperCase();
}

function joinPrefix(prefix, key) {
  const cleanPrefix = String(prefix || "")
    .trim()
    .replace(/^\/+|\/+$/g, "");
  return cleanPrefix ? `${cleanPrefix}/${key}` : key;
}

function baseSecurityHeaders(extra = {}) {
  return {
    "X-Content-Type-Options": "nosniff",
    "Access-Control-Allow-Origin": "*",
    ...extra,
  };
}

async function serveDirectMetadata(request, env, meta) {
  if (!env?.R2_BUCKET) {
    return new Response("R2_BUCKET binding is not configured.", {
      status: 503,
      headers: baseSecurityHeaders({ "Content-Type": "text/plain; charset=utf-8" }),
    });
  }
  const r2Key = joinPrefix(env.R2_PREFIX, meta.key);
  const headOnly = request.method === "HEAD";
  const obj = headOnly ? await env.R2_BUCKET.head(r2Key) : await env.R2_BUCKET.get(r2Key);
  if (!obj) {
    return new Response("Not Found", {
      status: 404,
      headers: baseSecurityHeaders({ "Content-Type": "text/plain; charset=utf-8" }),
    });
  }
  const headers = baseSecurityHeaders({
    "Content-Type": meta.contentType,
    "Cache-Control": "public, max-age=60",
    "X-Mirror-Route": "r2-metadata",
  });
  if (Number.isSafeInteger(obj.size)) {
    headers["Content-Length"] = String(obj.size);
  }
  if (obj.httpEtag) {
    headers.ETag = obj.httpEtag;
  }
  return new Response(headOnly ? null : obj.body, { status: 200, headers });
}

async function serveFromR2(request, env, objectKey) {
  if (!env?.R2_BUCKET) {
    return new Response("R2_BUCKET binding is not configured.", {
      status: 503,
      headers: baseSecurityHeaders({ "Content-Type": "text/plain; charset=utf-8" }),
    });
  }
  const r2Key = joinPrefix(env.R2_PREFIX, objectKey);
  const fileName = objectKey.split("/").pop() || "artifact.bin";
  const headOnly = request.method === "HEAD";
  const rangeHeader = request.headers.get("Range");

  const metaObj = await env.R2_BUCKET.head(r2Key);
  if (!metaObj) {
    return new Response("Not Found", {
      status: 404,
      headers: baseSecurityHeaders({ "Content-Type": "text/plain; charset=utf-8" }),
    });
  }

  const totalSize = metaObj.size;
  const parsedRange = rangeHeader ? parseSingleByteRange(rangeHeader, totalSize) : null;
  if (parsedRange?.invalid) {
    return new Response("Requested Range Not Satisfiable", {
      status: 416,
      headers: baseSecurityHeaders({
        "Content-Range": `bytes */${totalSize}`,
        "Accept-Ranges": "bytes",
      }),
    });
  }

  const commonHeaders = baseSecurityHeaders({
    "Content-Type": metaObj.httpMetadata?.contentType || "application/octet-stream",
    "Content-Disposition": `attachment; filename="${fileName}"`,
    "Accept-Ranges": "bytes",
    "Cache-Control": "public, max-age=31536000, immutable",
    "X-Mirror-Route": "r2-direct",
  });
  if (metaObj.httpEtag) {
    commonHeaders.ETag = metaObj.httpEtag;
  }

  if (headOnly) {
    commonHeaders["Content-Length"] = String(parsedRange ? parsedRange.length : totalSize);
    if (parsedRange) {
      commonHeaders["Content-Range"] = `bytes ${parsedRange.offset}-${parsedRange.end}/${totalSize}`;
    }
    return new Response(null, { status: parsedRange ? 206 : 200, headers: commonHeaders });
  }

  if (parsedRange) {
    const obj = await env.R2_BUCKET.get(r2Key, {
      range: { offset: parsedRange.offset, length: parsedRange.length },
    });
    if (!obj) {
      return new Response("Not Found", { status: 404, headers: baseSecurityHeaders() });
    }
    commonHeaders["Content-Length"] = String(parsedRange.length);
    commonHeaders["Content-Range"] = `bytes ${parsedRange.offset}-${parsedRange.end}/${totalSize}`;
    return new Response(obj.body, { status: 206, headers: commonHeaders });
  }

  const obj = await env.R2_BUCKET.get(r2Key);
  if (!obj) {
    return new Response("Not Found", { status: 404, headers: baseSecurityHeaders() });
  }
  commonHeaders["Content-Length"] = String(totalSize);
  return new Response(obj.body, { status: 200, headers: commonHeaders });
}

async function serveGeoRoutedDownload(request, env, objectKey, now = new Date()) {
  const country = getVisitorCountry(request);
  if (country === "CN" && isCnS3Configured(env)) {
    const s3Key = joinPrefix(env.CN_S3_PREFIX, objectKey);
    const fileName = objectKey.split("/").pop() || "artifact.bin";
    const presigned = await presignS3GetUrl({
      endpoint: env.CN_S3_ENDPOINT,
      bucket: env.CN_S3_BUCKET,
      key: s3Key,
      region: env.CN_S3_REGION || "auto",
      accessKeyId: env.CN_S3_ACCESS_KEY_ID,
      secretAccessKey: env.CN_S3_SECRET_ACCESS_KEY,
      sessionToken: env.CN_S3_SESSION_TOKEN || "",
      expiresSeconds: Number(env.CN_S3_EXPIRES_SECONDS) || 900,
      addressingStyle: env.CN_S3_ADDRESSING_STYLE || "virtual-host",
      responseContentDisposition: `attachment; filename="${fileName}"`,
      now,
    });
    return new Response(null, {
      status: 302,
      headers: baseSecurityHeaders({
        Location: presigned.url,
        "Cache-Control": "no-store",
        Vary: "CF-IPCountry",
        "X-Mirror-Route": "cn-s3-presigned",
      }),
    });
  }

  return serveFromR2(request, env, objectKey);
}

export async function handleRequest(request, env, now = new Date()) {
  if (request.method !== "GET" && request.method !== "HEAD") {
    return new Response("Method Not Allowed", {
      status: 405,
      headers: baseSecurityHeaders({ Allow: "GET, HEAD" }),
    });
  }

  const url = new URL(request.url);
  const pathname = url.pathname;

  if (pathname === "/health") {
    const body = JSON.stringify({
      ok: true,
      r2Bound: Boolean(env?.R2_BUCKET),
      cnS3Configured: isCnS3Configured(env),
      cnAddressingStyle: env?.CN_S3_ADDRESSING_STYLE || "virtual-host",
      country: getVisitorCountry(request) || "UNKNOWN",
    });
    return new Response(request.method === "HEAD" ? null : body, {
      status: 200,
      headers: baseSecurityHeaders({
        "Content-Type": "application/json; charset=utf-8",
        "Cache-Control": "no-store",
      }),
    });
  }

  const metadataFile = DIRECT_METADATA_FILES.get(pathname);
  if (metadataFile) {
    return serveDirectMetadata(request, env, metadataFile);
  }

  if (pathname.startsWith("/dl/")) {
    const objectKey = validateObjectKey(pathname.slice("/dl/".length));
    if (!objectKey) {
      return new Response("Invalid object key", {
        status: 400,
        headers: baseSecurityHeaders({ "Content-Type": "text/plain; charset=utf-8" }),
      });
    }
    return serveGeoRoutedDownload(request, env, objectKey, now);
  }

  if (pathname.startsWith("/r2/")) {
    const objectKey = validateObjectKey(pathname.slice("/r2/".length));
    if (!objectKey) {
      return new Response("Invalid object key", {
        status: 400,
        headers: baseSecurityHeaders({ "Content-Type": "text/plain; charset=utf-8" }),
      });
    }
    return serveFromR2(request, env, objectKey);
  }

  return new Response("Not Found", {
    status: 404,
    headers: baseSecurityHeaders({ "Content-Type": "text/plain; charset=utf-8" }),
  });
}

export default {
  async fetch(request, env) {
    return handleRequest(request, env);
  },
};
