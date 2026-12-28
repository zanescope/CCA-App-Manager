#!/usr/bin/env node
// Zero-dependency S3-compatible uploader using AWS SigV4 (works with Cloudflare R2,
// Aliyun OSS S3-compatible endpoint, Tencent COS S3-compatible endpoint, and MinIO).
//
// Skips uploading versioned immutable binaries when HEAD reports an already-matching
// `x-amz-meta-sha256` and `content-length`.
//
// Usage:
//   node mirror-kit/scripts/sync-s3.mjs \
//     --file ./dist/catalog.json \
//     --key catalog.json \
//     --content-type "application/json; charset=utf-8" \
//     --cache-control "public, max-age=60" \
//     [--immutable]
//
// Environment variables:
//   S3_ENDPOINT           (required, e.g. https://<account>.r2.cloudflarestorage.com)
//   S3_BUCKET             (required)
//   S3_ACCESS_KEY_ID      (required)
//   S3_SECRET_ACCESS_KEY  (required)
//   S3_REGION             (optional, default "auto")
//   S3_ADDRESSING_STYLE   (optional, "path" for R2/MinIO, "virtual-host" for OSS/COS; default "path")
//   S3_PREFIX             (optional key prefix)
//
// SPDX-License-Identifier: AGPL-3.0-only

import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

import { measureArtifact } from "./lib/artifact.mjs";
import { sanitizeObjectKey } from "./lib/catalog.mjs";
import { signS3Request } from "./lib/sigv4.mjs";
import { closeResponse } from "./lib/upstream-http.mjs";

export async function uploadFileToS3({
  filePath,
  objectKey,
  endpoint,
  bucket,
  region = "auto",
  accessKeyId,
  secretAccessKey,
  sessionToken = "",
  addressingStyle = "path",
  prefix = "",
  contentType = "application/octet-stream",
  cacheControl = "public, max-age=31536000, immutable",
  contentDisposition = "",
  skipIfMatched = false,
  allowInsecureLocal = false,
  fetchImpl = globalThis.fetch,
}) {
  const cleanKey = sanitizeObjectKey(objectKey);
  const cleanPrefix = String(prefix || "")
    .trim()
    .replace(/^\/+|\/+$/g, "");
  const fullKey = cleanPrefix ? `${cleanPrefix}/${cleanKey}` : cleanKey;
  const { sizeBytes, sha256 } = await measureArtifact(filePath);

  if (skipIfMatched) {
    const signedHead = await signS3Request({
      method: "HEAD",
      endpoint,
      bucket,
      key: fullKey,
      region,
      accessKeyId,
      secretAccessKey,
      sessionToken,
      payloadHash: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
      addressingStyle,
      allowInsecureLocal,
    });
    const headResp = await fetchImpl(signedHead.url, {
      method: "HEAD",
      headers: signedHead.headers,
      redirect: "error",
      signal: AbortSignal.timeout(45_000),
    });
    await closeResponse(headResp);
    if (headResp.ok) {
      const remoteLen = Number.parseInt(headResp.headers.get("content-length") || "", 10);
      const remoteSha = (headResp.headers.get("x-amz-meta-sha256") || "").trim().toLowerCase();
      if (remoteLen === sizeBytes && remoteSha === sha256) {
        return { uploaded: false, skipped: true, key: fullKey, sizeBytes, sha256 };
      }
      throw new Error(`Refusing to replace immutable mirror object ${fullKey}.`);
    }
    if (headResp.status !== 404) throw new Error(`S3 HEAD failed (${headResp.status}) for ${fullKey}`);
  }

  const putHeaders = {
    "content-type": contentType,
    "content-length": String(sizeBytes),
    "cache-control": cacheControl,
    "x-amz-meta-sha256": sha256,
    ...(skipIfMatched ? { "if-none-match": "*" } : {}),
  };
  if (contentDisposition) {
    putHeaders["content-disposition"] = contentDisposition;
  }

  const signedPut = await signS3Request({
    method: "PUT",
    endpoint,
    bucket,
    key: fullKey,
    region,
    accessKeyId,
    secretAccessKey,
    sessionToken,
    headers: putHeaders,
    payloadHash: "UNSIGNED-PAYLOAD",
    addressingStyle,
    allowInsecureLocal,
  });

  const body = fs.createReadStream(filePath);
  let putResp;
  try {
    putResp = await fetchImpl(signedPut.url, {
      method: "PUT",
      headers: signedPut.headers,
      body,
      duplex: "half",
      redirect: "error",
      signal: AbortSignal.timeout(15 * 60_000),
    });
  } finally {
    body.destroy();
  }
  await closeResponse(putResp);
  if (!putResp.ok) throw new Error("S3 PUT failed (" + putResp.status + ") for " + fullKey);

  return { uploaded: true, skipped: false, key: fullKey, sizeBytes, sha256 };
}

function parseCliArgs(argv) {
  const args = {
    file: "",
    key: "",
    contentType: "application/octet-stream",
    cacheControl: "public, max-age=31536000, immutable",
    disposition: "",
    immutable: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const token = argv[i];
    if (token === "--file") args.file = argv[++i];
    else if (token === "--key") args.key = argv[++i];
    else if (token === "--content-type") args.contentType = argv[++i];
    else if (token === "--cache-control") args.cacheControl = argv[++i];
    else if (token === "--disposition") args.disposition = argv[++i];
    else if (token === "--immutable") args.immutable = true;
  }
  return args;
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  const args = parseCliArgs(process.argv.slice(2));
  if (!args.file || !args.key) {
    console.error("Usage: node sync-s3.mjs --file <localFile> --key <objectKey> [--immutable]");
    process.exit(1);
  }
  const result = await uploadFileToS3({
    filePath: path.resolve(args.file),
    objectKey: args.key,
    endpoint: process.env.S3_ENDPOINT || "",
    bucket: process.env.S3_BUCKET || "",
    region: process.env.S3_REGION || "auto",
    accessKeyId: process.env.S3_ACCESS_KEY_ID || "",
    secretAccessKey: process.env.S3_SECRET_ACCESS_KEY || "",
    sessionToken: process.env.S3_SESSION_TOKEN || "",
    addressingStyle: process.env.S3_ADDRESSING_STYLE || "path",
    prefix: process.env.S3_PREFIX || "",
    contentType: args.contentType,
    cacheControl: args.cacheControl,
    contentDisposition: args.disposition,
    skipIfMatched: args.immutable,
  });
  console.log(JSON.stringify(result, null, 2));
}
