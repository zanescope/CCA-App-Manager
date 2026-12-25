#!/usr/bin/env node
// Build CCA-App-Manager's canonical `catalog.json`, `SHA256SUMS.txt`, and `catalog.sha256`
// from `state/manifest-state.json` and mirror publication parameters.
//
// Usage:
//   node mirror-kit/scripts/build-catalog.mjs \
//     --state state/manifest-state.json \
//     --out-dir dist \
//     [--worker-base-url https://dl.example.cn] \
//     [--github-repo owner/cca-app-mirror] \
//     [--cn-s3-endpoint https://oss-cn-hangzhou.aliyuncs.com] \
//     [--cn-s3-bucket your-cn-bucket] \
//     [--cn-s3-addressing-style virtual-host]
//
// SPDX-License-Identifier: AGPL-3.0-only

import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

import { buildCatalogArtifacts } from "./lib/catalog.mjs";

function parseCliArgs(argv) {
  const args = {
    state: "",
    outDir: "dist",
    workerBaseUrl: process.env.MIRROR_WORKER_BASE_URL || "",
    githubRepo: process.env.MIRROR_GITHUB_REPO || process.env.GITHUB_REPOSITORY || "",
    gitcodeRepo: process.env.MIRROR_GITCODE_REPO || "",
    cnS3Endpoint: process.env.CN_S3_ENDPOINT || "",
    cnS3Bucket: process.env.CN_S3_BUCKET || "",
    cnS3AddressingStyle: process.env.CN_S3_ADDRESSING_STYLE || "virtual-host",
    includeOfficialFallback: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const token = argv[i];
    if (token === "--state") args.state = argv[++i];
    else if (token === "--out-dir") args.outDir = argv[++i];
    else if (token === "--worker-base-url") args.workerBaseUrl = argv[++i];
    else if (token === "--github-repo") args.githubRepo = argv[++i];
    else if (token === "--gitcode-repo") args.gitcodeRepo = argv[++i];
    else if (token === "--cn-s3-endpoint") args.cnS3Endpoint = argv[++i];
    else if (token === "--cn-s3-bucket") args.cnS3Bucket = argv[++i];
    else if (token === "--cn-s3-addressing-style") args.cnS3AddressingStyle = argv[++i];
    else if (token === "--include-official-fallback") args.includeOfficialFallback = true;
  }
  return args;
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  const args = parseCliArgs(process.argv.slice(2));
  if (!args.state) {
    console.error("Usage: node build-catalog.mjs --state <manifest-state.json> --out-dir <dist>");
    process.exit(1);
  }
  const state = JSON.parse(fs.readFileSync(path.resolve(args.state), "utf8"));
  const entries = Array.isArray(state.entries) ? state.entries : Object.values(state.entries || {});
  const artifacts = buildCatalogArtifacts({
    entries,
    history: state.history,
    workerBaseUrl: args.workerBaseUrl,
    githubRepo: args.githubRepo,
    gitcodeRepo: args.gitcodeRepo,
    includeOfficialFallback: args.includeOfficialFallback,
    cnS3Endpoint: args.cnS3Endpoint,
    cnS3Bucket: args.cnS3Bucket,
    cnS3AddressingStyle: args.cnS3AddressingStyle,
  });

  const outDir = path.resolve(args.outDir);
  fs.mkdirSync(outDir, { recursive: true });
  fs.writeFileSync(path.join(outDir, "catalog.json"), artifacts.catalogJson, "utf8");
  fs.writeFileSync(path.join(outDir, "SHA256SUMS.txt"), artifacts.sha256SumsText, "utf8");
  fs.writeFileSync(path.join(outDir, "catalog.sha256"), `${artifacts.catalogSha256}  catalog.json\n`, "utf8");

  console.log(
    JSON.stringify(
      {
        outDir,
        appCount: artifacts.manifest.apps.length,
        catalogSha256: artifacts.catalogSha256,
        allowedRedirectHosts: artifacts.manifest.allowedRedirectHosts || [],
      },
      null,
      2,
    ),
  );
}
