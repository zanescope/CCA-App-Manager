import assert from "node:assert/strict";
import crypto from "node:crypto";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import "./test-mirror-kit-phase2.mjs";

import { buildCatalogArtifacts } from "../mirror-kit/scripts/lib/catalog.mjs";
import { pendingReleaseFiles } from "../mirror-kit/scripts/lib/artifact.mjs";
import { runtimeTargets } from "./claude-runtime-targets.mjs";
import { buildS3TargetUrl, presignS3GetUrl, signS3Request } from "../mirror-kit/scripts/lib/sigv4.mjs";
import { parseSparkleAppcast } from "../mirror-kit/scripts/lib/sparkle.mjs";
import { parseElectronUpdaterYaml, runProbeCycle } from "../mirror-kit/scripts/probe-upstream.mjs";
import { uploadFileToS3 } from "../mirror-kit/scripts/sync-s3.mjs";
import { handleRequest, parseSingleByteRange, validateObjectKey } from "../mirror-kit/worker/download-router.mjs";
import { dispatchAllTargets } from "../mirror-kit/worker/github-dispatcher.mjs";

test("Claude Desktop mirror carries the exact signed release and the macOS bundles", () => {
  const release = JSON.parse(fs.readFileSync(new URL("../tests/fixtures/claude-code-release.json", import.meta.url)));
  const { manifest, signature } = release;
  const targets = runtimeTargets(manifest, signature);
  const signed = JSON.parse(manifest);
  assert.equal(targets.length, 6);
  const mac = targets.find(t => t.platform === "macos-arm64");
  assert.equal(mac.sha256, signed.platforms["darwin-arm64"].bundle.checksum);
  assert.ok(mac.url.endsWith("/darwin-arm64/claude.app.tar.zst"));
  assert.equal(targets.find(t => t.platform === "windows-x64").sha256, signed.platforms["win32-x64"].checksum);
  const entries = targets.map(t => ({...t, fileName: t.platform + ".zst"}));
  const out = buildCatalogArtifacts({ entries, githubRepo: "test/repo" });
  assert.deepEqual(JSON.parse(out.catalogJson).apps[0].claudeCodeRelease, release);
  assert.throws(() => runtimeTargets(manifest + " ", signature), /signature/);
  assert.throws(() => buildCatalogArtifacts({ entries: [{ ...entries[0], version: "0.1" }], githubRepo: "test/repo" }), /metadata/);
});

test("both catalog generators support ARM64 slots and validate explicit sources", (t) => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "cca-catalog-"));
  t.after(() => fs.rmSync(tmp, { recursive: true, force: true }));
  const file = "installer.bin";
  const bytes = Buffer.alloc(256 * 1024 + 17, 42);
  fs.writeFileSync(path.join(tmp, file), bytes);
  const sources = [
    { url: "https://example.org/one", priority: 1 },
    { url: "https://example.org/two" },
  ];
  const apps = ["windows-arm64", "linux-arm64"].map(platform => ({
    id: "codex-cli", kind: "cli", version: "1.2.3", installerKind: "cli-binary",
    platform, localFile: file, sources,
  }));
  const config = path.join(tmp, "config.json");
  const output = path.join(tmp, "catalog.json");
  fs.writeFileSync(config, JSON.stringify({ apps }));
  const script = fileURLToPath(new URL("./generate-catalog-manifest.mjs", import.meta.url));
  const summary = JSON.parse(execFileSync(process.execPath, [script, config, output], { cwd: tmp }));
  const raw = fs.readFileSync(output);
  assert.equal(summary.manifestSha256, sha256(raw));
  const entries = JSON.parse(raw).apps;
  assert.equal(entries.length, 2);
  for (const app of entries) {
    assert.equal(app.sha256, sha256(bytes));
    assert.equal(app.sizeBytes, bytes.length);
    assert.deepEqual(app.sources.map(s => s.kind), ["official", "official"]);
  }
  const mirror = buildCatalogArtifacts({ entries: entries.map(entry => ({ ...entry, sources })) });
  for (const app of mirror.manifest.apps) {
    assert.deepEqual(app.sources.map(s => s.priority), [1, 2]);
    assert.deepEqual(app.sources.map(s => s.kind), ["mirror", "mirror"]);
  }
  for (const invalid of [{ priority: -1 }, { priority: 2 ** 32 }, { url: "https://user:pass@example.org/" }]) {
    const entry = { ...entries[0], sources: [{ ...sources[0], ...invalid }] };
    assert.throws(() => buildCatalogArtifacts({ entries: [entry] }), /priority|valid HTTPS/);
  }
});

function sha256(buf) {
  return crypto.createHash("sha256").update(buf).digest("hex");
}

function createMockR2Bucket(initialObjects = {}) {
  const store = new Map();
  for (const [key, value] of Object.entries(initialObjects)) {
    const bytes = typeof value === "string" ? Buffer.from(value, "utf8") : Buffer.from(value);
    store.set(key, {
      bytes,
      httpEtag: `"${sha256(bytes).slice(0, 16)}"`,
      httpMetadata: {
        contentType: key.endsWith(".json") ? "application/json; charset=utf-8" : "application/octet-stream",
      },
    });
  }
  return {
    async head(key) {
      const item = store.get(key);
      if (!item) return null;
      return { size: item.bytes.length, httpEtag: item.httpEtag, httpMetadata: item.httpMetadata };
    },
    async get(key, options) {
      const item = store.get(key);
      if (!item) return null;
      const slice = options?.range
        ? item.bytes.subarray(options.range.offset, options.range.offset + options.range.length)
        : item.bytes;
      return {
        size: item.bytes.length,
        httpEtag: item.httpEtag,
        httpMetadata: item.httpMetadata,
        body: new Uint8Array(slice),
      };
    },
  };
}

test("SigV4 helper supports virtual-host (OSS/COS) and path-style (R2) signing and rejects insecure URLs", async () => {
  const fixedNow = new Date("2026-12-08T00:00:00Z");

  const ossTarget = buildS3TargetUrl({
    endpoint: "https://oss-cn-hangzhou.aliyuncs.com",
    bucket: "cca-cn-mirror",
    key: "codex-desktop/26.1120.0/windows-x64/Codex.msix",
    addressingStyle: "virtual-host",
  });
  assert.equal(
    ossTarget.url,
    "https://cca-cn-mirror.oss-cn-hangzhou.aliyuncs.com/codex-desktop/26.1120.0/windows-x64/Codex.msix",
  );

  const r2Target = buildS3TargetUrl({
    endpoint: "https://account123.r2.cloudflarestorage.com",
    bucket: "cca-r2",
    key: "catalog.json",
    addressingStyle: "path",
  });
  assert.equal(r2Target.url, "https://account123.r2.cloudflarestorage.com/cca-r2/catalog.json");

  const signed1 = await presignS3GetUrl({
    endpoint: "https://oss-cn-hangzhou.aliyuncs.com",
    bucket: "cca-cn-mirror",
    key: "codex-desktop/26.1120.0/windows-x64/Codex.msix",
    region: "oss-cn-hangzhou",
    accessKeyId: "AKID_FIXTURE",
    secretAccessKey: "SECRET_FIXTURE",
    expiresSeconds: 10, // clamped to 60
    addressingStyle: "virtual-host",
    now: fixedNow,
  });
  const signed2 = await presignS3GetUrl({
    endpoint: "https://oss-cn-hangzhou.aliyuncs.com",
    bucket: "cca-cn-mirror",
    key: "codex-desktop/26.1120.0/windows-x64/Codex.msix",
    region: "oss-cn-hangzhou",
    accessKeyId: "AKID_FIXTURE",
    secretAccessKey: "SECRET_FIXTURE",
    expiresSeconds: 10,
    addressingStyle: "virtual-host",
    now: fixedNow,
  });
  assert.equal(signed1.url, signed2.url);
  const parsed = new URL(signed1.url);
  assert.equal(parsed.hostname, "cca-cn-mirror.oss-cn-hangzhou.aliyuncs.com");
  assert.equal(parsed.searchParams.get("X-Amz-Algorithm"), "AWS4-HMAC-SHA256");
  assert.equal(parsed.searchParams.get("X-Amz-Expires"), "60");
  assert.match(parsed.searchParams.get("X-Amz-Signature") || "", /^[0-9a-f]{64}$/);

  const req = await signS3Request({
    method: "PUT",
    endpoint: "https://account123.r2.cloudflarestorage.com",
    bucket: "cca-r2",
    key: "catalog.json",
    region: "auto",
    accessKeyId: "AKID_FIXTURE",
    secretAccessKey: "SECRET_FIXTURE",
    addressingStyle: "path",
    now: fixedNow,
  });
  assert.match(req.headers.authorization, /^AWS4-HMAC-SHA256 Credential=AKID_FIXTURE\/20261208\/auto\/s3\/aws4_request/);

  assert.throws(
    () =>
      buildS3TargetUrl({
        endpoint: "http://oss-cn-hangzhou.aliyuncs.com",
        bucket: "cca-cn-mirror",
        key: "a.bin",
      }),
    /https:\/\//,
  );
});

test("Sparkle appcast parser selects highest version and ignores delta enclosures", () => {
  const xml = `<?xml version="1.0" encoding="utf-8"?>
  <rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
    <channel>
      <item>
        <sparkle:shortVersionString>26.915.0</sparkle:shortVersionString>
        <enclosure url="https://downloads.example.invalid/Codex-26.915.0.dmg" length="1000" />
      </item>
      <item>
        <sparkle:shortVersionString>26.1120.1</sparkle:shortVersionString>
        <sparkle:deltas>
          <enclosure url="https://downloads.example.invalid/Codex-delta.delta" length="50" />
        </sparkle:deltas>
        <enclosure url="https://downloads.example.invalid/Codex-26.1120.1.dmg?a=1&amp;b=2" length="2048" sparkle:edSignature="sig123" />
      </item>
    </channel>
  </rss>`;

  const items = parseSparkleAppcast(xml);
  assert.equal(items.length, 2);
  assert.equal(items[0].version, "26.1120.1");
  assert.equal(items[0].url, "https://downloads.example.invalid/Codex-26.1120.1.dmg?a=1&b=2");
  assert.equal(items[0].length, 2048);
  assert.equal(items[0].edSignature, "sig123");
});

test("download-router Worker serves 200 OK metadata, Range/206 from R2, and CN S3 presigned 302 geo-routing", async () => {
  const payload = Buffer.from("0123456789abcdef-installer-bytes");
  const catalogBody = JSON.stringify({ schemaVersion: 1, publishedAt: "2026-12-08T00:00:00Z", apps: [] });
  const r2 = createMockR2Bucket({
    "catalog.json": catalogBody,
    "SHA256SUMS.txt": `${sha256(payload)}  codex-desktop/1.0.0/windows-x64/Codex.msix\n`,
    "codex-desktop/1.0.0/windows-x64/Codex.msix": payload,
  });

  // Phase 1 ($0 R2-only mode: CN_S3_* unset)
  const phase1Env = { R2_BUCKET: r2 };

  // Metadata MUST return 200 OK directly (zero 302 redirect!)
  const metaResp = await handleRequest(new Request("https://dl.example.invalid/catalog.json"), phase1Env);
  assert.equal(metaResp.status, 200);
  assert.equal(metaResp.headers.get("X-Mirror-Route"), "r2-metadata");
  assert.equal(await metaResp.text(), catalogBody);

  // US visitor gets R2 direct 200 + Accept-Ranges
  const usResp = await handleRequest(
    new Request("https://dl.example.invalid/dl/codex-desktop/1.0.0/windows-x64/Codex.msix", {
      headers: { "CF-IPCountry": "US" },
    }),
    phase1Env,
  );
  assert.equal(usResp.status, 200);
  assert.equal(usResp.headers.get("X-Mirror-Route"), "r2-direct");
  assert.equal(usResp.headers.get("Accept-Ranges"), "bytes");
  assert.deepEqual(Buffer.from(await usResp.arrayBuffer()), payload);

  // Range resume request returns 206 Partial Content with exact slice
  const rangeResp = await handleRequest(
    new Request("https://dl.example.invalid/dl/codex-desktop/1.0.0/windows-x64/Codex.msix", {
      headers: { "CF-IPCountry": "US", Range: "bytes=4-11" },
    }),
    phase1Env,
  );
  assert.equal(rangeResp.status, 206);
  assert.equal(rangeResp.headers.get("Content-Range"), `bytes 4-11/${payload.length}`);
  assert.equal(await rangeResp.text(), "456789ab");

  // Unsatisfiable range returns 416
  const badRange = await handleRequest(
    new Request("https://dl.example.invalid/dl/codex-desktop/1.0.0/windows-x64/Codex.msix", {
      headers: { Range: "bytes=99999-" },
    }),
    phase1Env,
  );
  assert.equal(badRange.status, 416);

  // CN visitor in Phase 1 (no CN S3 configured yet) falls back cleanly to R2 direct
  const cnPhase1 = await handleRequest(
    new Request("https://dl.example.invalid/dl/codex-desktop/1.0.0/windows-x64/Codex.msix", {
      headers: { "CF-IPCountry": "CN" },
    }),
    phase1Env,
  );
  assert.equal(cnPhase1.status, 200);
  assert.equal(cnPhase1.headers.get("X-Mirror-Route"), "r2-direct");

  // Phase 2 (China OSS/COS configured): CN visitor gets 302 SigV4 presigned URL, while /r2 stays R2 direct
  const phase2Env = {
    R2_BUCKET: r2,
    CN_S3_ENDPOINT: "https://oss-cn-hangzhou.aliyuncs.com",
    CN_S3_BUCKET: "cca-cn-bucket",
    CN_S3_REGION: "oss-cn-hangzhou",
    CN_S3_ADDRESSING_STYLE: "virtual-host",
    CN_S3_ACCESS_KEY_ID: "AKID_CN_TEST",
    CN_S3_SECRET_ACCESS_KEY: "SUPER_SECRET_NEVER_LEAK",
  };
  const cnPhase2 = await handleRequest(
    new Request("https://dl.example.invalid/dl/codex-desktop/1.0.0/windows-x64/Codex.msix", {
      headers: { "CF-IPCountry": "CN" },
    }),
    phase2Env,
    new Date("2026-12-08T00:00:00Z"),
  );
  assert.equal(cnPhase2.status, 302);
  assert.equal(cnPhase2.headers.get("X-Mirror-Route"), "cn-s3-presigned");
  assert.equal(cnPhase2.headers.get("Cache-Control"), "no-store");
  const redirectLoc = new URL(cnPhase2.headers.get("Location") || "");
  assert.equal(redirectLoc.hostname, "cca-cn-bucket.oss-cn-hangzhou.aliyuncs.com");
  assert.equal(redirectLoc.searchParams.get("X-Amz-Algorithm"), "AWS4-HMAC-SHA256");

  // Explicit /r2 route remains R2 direct even for CN visitors
  const r2Explicit = await handleRequest(
    new Request("https://dl.example.invalid/r2/codex-desktop/1.0.0/windows-x64/Codex.msix", {
      headers: { "CF-IPCountry": "CN" },
    }),
    phase2Env,
  );
  assert.equal(r2Explicit.status, 200);
  assert.equal(r2Explicit.headers.get("X-Mirror-Route"), "r2-direct");

  // Path traversal & illegal keys rejected (normalized traversal -> 404, invalid segment -> 400) & /health never leaks secrets
  assert.equal(validateObjectKey("../etc/passwd"), null);
  assert.equal(validateObjectKey("%2e%2e/secret"), null);
  const normalizedTraversal = await handleRequest(new Request("https://dl.example.invalid/dl/%2e%2e/secret"), phase2Env);
  assert.equal(normalizedTraversal.status, 404);
  const encodedDots = await handleRequest(new Request("https://dl.example.invalid/dl/codex/a..b/file.msix"), phase2Env);
  assert.equal(encodedDots.status, 400);
  const encodedBackslash = await handleRequest(new Request("https://dl.example.invalid/dl/codex%5Cevil.msix"), phase2Env);
  assert.equal(encodedBackslash.status, 400);

  const health = await handleRequest(new Request("https://dl.example.invalid/health"), phase2Env);
  assert.equal(health.status, 200);
  const healthText = await health.text();
  assert.equal(healthText.includes("SUPER_SECRET_NEVER_LEAK"), false);
  assert.equal(JSON.parse(healthText).cnS3Configured, true);

  assert.equal(parseSingleByteRange("bytes=0-3", 10).length, 4);
});

test("End-to-end probe -> dedupe -> catalog build -> S3 upload with SHA-256 skip (hermetic in-memory HTTP)", async () => {
  const claudeBytes = Buffer.from("official-claude-msix-payload");
  const codexBytes = Buffer.from("official-codex-dmg-payload");
  const agBytes = Buffer.from("official-antigravity-exe-payload");

  const upstreamBase = "https://upstream.example.invalid";
  const upstreamFetch = async (urlStr, init = {}) => {
    const url = new URL(urlStr);
    const method = (init.method || "GET").toUpperCase();
    if (url.pathname === "/claude/latest/redirect") {
      return new Response(null, {
        status: 302,
        headers: { Location: `${upstreamBase}/files/Claude-1.4.2-win-x64.msix` },
      });
    }
    if (url.pathname === "/files/Claude-1.4.2-win-x64.msix") {
      return new Response(method === "HEAD" ? null : claudeBytes, {
        status: 200,
        headers: { "Content-Length": String(claudeBytes.length) },
      });
    }
    if (url.pathname === "/codex/appcast.xml") {
      return new Response(
        `<rss><channel><item>
          <sparkle:shortVersionString>26.1120.0</sparkle:shortVersionString>
          <enclosure url="${upstreamBase}/files/Codex-26.1120.0-macos-arm64.dmg" length="${codexBytes.length}" />
        </item></channel></rss>`,
        { status: 200, headers: { "Content-Type": "application/xml" } },
      );
    }
    if (url.pathname === "/files/Codex-26.1120.0-macos-arm64.dmg") {
      return new Response(method === "HEAD" ? null : codexBytes, {
        status: 200,
        headers: { "Content-Length": String(codexBytes.length) },
      });
    }
    if (url.pathname === "/antigravity/releases.json") {
      return new Response(
        JSON.stringify({
          windows: {
            x64: {
              version: "2.39.0",
              url: `${upstreamBase}/files/Antigravity-2.39.0-win-x64.exe`,
              sha256: sha256(agBytes),
            },
          },
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    }
    if (url.pathname === "/files/Antigravity-2.39.0-win-x64.exe") {
      return new Response(method === "HEAD" ? null : agBytes, {
        status: 200,
        headers: { "Content-Length": String(agBytes.length) },
      });
    }
    return new Response("Not Found", { status: 404 });
  };

  const s3Store = new Map();
  let putCount = 0;
  const s3Fetch = async (urlStr, init = {}) => {
    const url = new URL(urlStr);
    const method = (init.method || "GET").toUpperCase();
    const key = url.pathname;
    if (method === "HEAD") {
      const existing = s3Store.get(key);
      if (!existing) return new Response(null, { status: 404 });
      return new Response(null, {
        status: 200,
        headers: {
          "Content-Length": String(existing.body.length),
          "x-amz-meta-sha256": existing.sha256,
        },
      });
    }
    if (method === "PUT") {
      assert.match(init.headers?.authorization || "", /^AWS4-HMAC-SHA256 /);
      assert.equal(init.headers["if-none-match"], "*");
      assert.equal(init.duplex, "half");
      assert.equal(typeof init.body?.pipe, "function");
      putCount += 1;
      s3Store.set(key, {
        body: Buffer.from(await new Response(init.body).arrayBuffer()),
        sha256: String(init.headers?.["x-amz-meta-sha256"] || ""),
      });
      return new Response(null, { status: 200 });
    }
    return new Response("Method Not Allowed", { status: 405 });
  };

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-mirror-kit-"));

  try {
    const config = {
      targets: [
        {
          id: "claude-desktop",
          kind: "desktop",
          platform: "windows-x64",
          installerKind: "native-installer",
          strategy: "http-redirect",
          probeUrl: `${upstreamBase}/claude/latest/redirect`,
          versionRegex: "([0-9]+\\.[0-9]+\\.[0-9]+)",
          fileNameTemplate: "Claude-{version}-win-x64.msix",
        },
        {
          id: "codex-desktop",
          kind: "desktop",
          platform: "macos-arm64",
          installerKind: "native-installer",
          strategy: "sparkle-appcast",
          appcastUrl: `${upstreamBase}/codex/appcast.xml`,
          fileNameTemplate: "Codex-{version}-macos-arm64.dmg",
        },
        {
          id: "antigravity-desktop",
          kind: "desktop",
          platform: "windows-x64",
          installerKind: "native-installer",
          strategy: "json-feed",
          feedUrl: `${upstreamBase}/antigravity/releases.json`,
          urlPath: "windows.x64.url",
          versionPath: "windows.x64.version",
          sha256Path: "windows.x64.sha256",
          fileNameTemplate: "Antigravity-{version}-win-x64.exe",
        },
      ],
    };

    // First cycle downloads and hashes all 3 targets (strict HTTPS enforced!)
    const first = await runProbeCycle({
      config,
      previousState: { entries: {} },
      outDir: path.join(tmpDir, "downloads"),
      fetchImpl: upstreamFetch,
    });
    assert.equal(first.changed.length, 3);
    assert.equal(first.unchanged.length, 0);

    // Second cycle detects zero upstream changes and skips re-downloading
    const second = await runProbeCycle({
      config,
      previousState: first.state,
      outDir: path.join(tmpDir, "downloads"),
      fetchImpl: upstreamFetch,
    });
    assert.equal(second.changed.length, 0);
    assert.equal(second.unchanged.length, 3);

    // Build canonical dual-track catalog.json (including optional GitCode domestic mirror host allowlist)
    const built = buildCatalogArtifacts({
      entries: Object.values(first.state.entries),
      workerBaseUrl: "https://dl.example.invalid",
      githubRepo: "example-org/cca-app-mirror",
      gitcodeRepo: "example-org/cca-app-mirror",
      cnS3Endpoint: "https://oss-cn-hangzhou.aliyuncs.com",
      cnS3Bucket: "cca-cn-bucket",
      cnS3AddressingStyle: "virtual-host",
    });
    assert.equal(built.manifest.schemaVersion, 1);
    assert.equal(built.manifest.apps.length, 3);
    assert.deepEqual(built.manifest.allowedRedirectHosts, [
      "api.gitcode.com",
      "cca-cn-bucket.oss-cn-hangzhou.aliyuncs.com",
      "file-cdn.gitcode.com",
      "gitcode.com",
      "objects.githubusercontent.com",
      "release-assets.githubusercontent.com",
    ]);
    assert.match(built.catalogSha256, /^[0-9a-f]{64}$/);
    for (const app of built.manifest.apps) {
      assert.equal(app.sources.length, 3);
      assert.equal(app.sources[0].regionHint, "cn");
      assert.equal(app.sources[0].url.startsWith("https://dl.example.invalid/dl/"), true);
      assert.equal(app.sources[1].url.startsWith("https://api.gitcode.com/api/v5/repos/example-org/cca-app-mirror/releases/"), true);
      assert.equal(app.sources[2].url.startsWith("https://github.com/example-org/cca-app-mirror/releases/download/"), true);
    }

    // S3 uploader uploads once, then skips identical immutable object via HEAD x-amz-meta-sha256
    assert.equal(first.state.entries["claude-desktop:windows-x64"].localPath, undefined);
    const localClaude = first.changed.find((item) => item.slotKey === "claude-desktop:windows-x64").localPath;
    const up1 = await uploadFileToS3({
      filePath: localClaude,
      objectKey: first.state.entries["claude-desktop:windows-x64"].objectKey,
      endpoint: "https://account123.r2.cloudflarestorage.com",
      bucket: "cca-r2",
      accessKeyId: "AKID",
      secretAccessKey: "SECRET",
      addressingStyle: "path",
      skipIfMatched: true,
      fetchImpl: s3Fetch,
    });
    assert.equal(up1.uploaded, true);
    assert.equal(putCount, 1);

    const up2 = await uploadFileToS3({
      filePath: localClaude,
      objectKey: first.state.entries["claude-desktop:windows-x64"].objectKey,
      endpoint: "https://account123.r2.cloudflarestorage.com",
      bucket: "cca-r2",
      accessKeyId: "AKID",
      secretAccessKey: "SECRET",
      addressingStyle: "path",
      skipIfMatched: true,
      fetchImpl: s3Fetch,
    });
    assert.equal(up2.uploaded, false);
    assert.equal(up2.skipped, true);
    assert.equal(putCount, 1);
    fs.writeFileSync(localClaude, "different bytes");
    await assert.rejects(uploadFileToS3({
      filePath: localClaude,
      objectKey: first.state.entries["claude-desktop:windows-x64"].objectKey,
      endpoint: "https://account123.r2.cloudflarestorage.com",
      bucket: "cca-r2",
      accessKeyId: "AKID",
      secretAccessKey: "SECRET",
      skipIfMatched: true,
      fetchImpl: s3Fetch,
    }), /Refusing to replace immutable/);
    assert.equal(putCount, 1);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test("github-dispatcher fans out workflow_dispatch calls and rejects malformed repo slugs", async () => {
  const calls = [];
  const mockFetch = async (url, init) => {
    calls.push({ url, method: init.method, body: JSON.parse(init.body) });
    return new Response(null, { status: 204 });
  };
  const results = await dispatchAllTargets(
    {
      GITHUB_DISPATCH_TOKEN: "ghp_fixture",
      DISPATCH_TARGETS: JSON.stringify([
        { repo: "example-org/cca-app-mirror", workflow: "sync-mirror.yml", ref: "main" },
      ]),
    },
    mockFetch,
  );
  assert.equal(results.length, 1);
  assert.equal(results[0].ok, true);
  assert.equal(
    calls[0].url,
    "https://api.github.com/repos/example-org/cca-app-mirror/actions/workflows/sync-mirror.yml/dispatches",
  );
  assert.deepEqual(calls[0].body, { ref: "main" });

  await assert.rejects(
    () =>
      dispatchAllTargets(
        {
          GITHUB_DISPATCH_TOKEN: "ghp_fixture",
          DISPATCH_TARGETS: JSON.stringify([{ repo: "../evil", workflow: "sync.yml" }]),
        },
        mockFetch,
      ),
    /invalid/,
  );
});

test("electron-updater-yml strategy selects matching artifact and enforces official SHA-512 integrity", async () => {
  const debBytes = Buffer.from("official-antigravity-deb-payload");
  const debSha512 = crypto.createHash("sha512").update(debBytes).digest("base64");
  const yml = [
    "version: 2.38.0",
    "files:",
    "  - url: https://storage.example.invalid/Antigravity.AppImage",
    "    sha512: AAAA",
    "    size: 999",
    "  - url: https://storage.example.invalid/Antigravity.deb",
    `    sha512: ${debSha512}`,
    `    size: ${debBytes.length}`,
    "path: Antigravity.AppImage",
  ].join("\r\n");

  const parsed = parseElectronUpdaterYaml(yml);
  assert.equal(parsed.version, "2.38.0");
  assert.equal(parsed.files.length, 2);
  assert.equal(parsed.files[1].size, debBytes.length);

  const mockFetch = async (urlStr) => {
    if (urlStr.endsWith("latest-x64-linux.yml")) {
      return new Response(yml, { status: 200 });
    }
    if (urlStr.endsWith("Antigravity.deb")) {
      return new Response(debBytes, { status: 200 });
    }
    return new Response("not found", { status: 404 });
  };

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-yml-probe-"));
  try {
    const res = await runProbeCycle({
      config: {
        targets: [
          {
            id: "antigravity-desktop",
            kind: "desktop",
            platform: "linux-x64",
            installerKind: "native-installer",
            enabled: true,
            strategy: "electron-updater-yml",
            feedUrl: "https://updater.example.invalid/manifest/latest-x64-linux.yml",
            fileMatchRegex: "\\.deb$",
            fileNameTemplate: "Antigravity-{version}-linux-x64.deb",
            extension: ".deb",
          },
        ],
      },
      outDir: tmpDir,
      fetchImpl: mockFetch,
    });
    assert.equal(res.changed.length, 1);
    assert.equal(res.changed[0].version, "2.38.0");
    assert.equal(res.changed[0].sha256, sha256(debBytes));
    assert.equal(res.changed[0].fileName, "Antigravity-2.38.0-linux-x64.deb");

    // Corrupted payload must fail SHA-512 check
    const badFetch = async (urlStr) => {
      if (urlStr.endsWith("latest-x64-linux.yml")) return new Response(yml, { status: 200 });
      return new Response(Buffer.from("tampered-deb-bytes-same-size-xxx"), { status: 200 });
    };
    await assert.rejects(
      () =>
        runProbeCycle({
          config: {
            targets: [
              {
                id: "antigravity-desktop",
                kind: "desktop",
                platform: "linux-x64",
                installerKind: "native-installer",
                enabled: true,
                strategy: "electron-updater-yml",
                feedUrl: "https://updater.example.invalid/manifest/latest-x64-linux.yml",
                fileMatchRegex: "\\.deb$",
              },
            ],
          },
          outDir: tmpDir,
          fetchImpl: badFetch,
        }),
      /SHA-512 mismatch/,
    );
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test("msstore strategy resolves signed Store MSIX via DisplayCatalog + FE3 and verifies digest", async () => {
  const msixBytes = Buffer.from("official-store-signed-codex-msix-26.1209");
  const msixSha1Base64 = crypto.createHash("sha1").update(msixBytes).digest("base64");
  const msixSha256 = sha256(msixBytes);

  const mockFetch = async (urlStr, init = {}) => {
    if (urlStr.startsWith("https://displaycatalog.mp.microsoft.com/v7.0/products")) {
      return new Response(
        JSON.stringify({
          Products: [
            {
              DisplaySkuAvailabilities: [
                {
                  Sku: {
                    Properties: {
                      Packages: [
                        {
                          PackageFullName: "OpenAI.Codex_26.1209.2433.0_x64__2p2nqsd0c76g0",
                          Architectures: ["x64"],
                          PackageFormat: "Msix",
                          FulfillmentData: { WuCategoryId: "fdf7dba1-a7bc-4592-ad8e-04aa3b974675" },
                        },
                      ],
                    },
                  },
                },
              ],
            },
          ],
        }),
        { status: 200 },
      );
    }
    if (urlStr === "https://fe3.delivery.mp.microsoft.com/ClientWebService/client.asmx") {
      const body = String(init.body || "");
      if (body.includes("GetCookie")) {
        return new Response(
          "<r><EncryptedData>COOKIE123</EncryptedData><Expiration>2026-12-12T00:00:00Z</Expiration></r>",
          { status: 200 },
        );
      }
      return new Response(
        `<r>&lt;UpdateIdentity UpdateID="aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa" RevisionNumber="1"/&gt;&lt;File FileName="pkg.msix" Digest="${msixSha1Base64}" DigestAlgorithm="SHA1" Size="${msixBytes.length}" InstallerSpecificIdentifier="OpenAI.Codex_26.1209.2433.0_x64__2p2nqsd0c76g0"/&gt;</r>`,
        { status: 200 },
      );
    }
    if (urlStr === "https://fe3.delivery.mp.microsoft.com/ClientWebService/client.asmx/secured") {
      return new Response(
        `<r><FileLocation><FileDigest>${msixSha1Base64}</FileDigest><Url>http://tlu.dl.delivery.mp.microsoft.com/filestreamingservice/files/codex-26.1209.msix</Url></FileLocation></r>`,
        { status: 200 },
      );
    }
    if (urlStr === "https://persistent.oaistatic.com/codex-app-prod/windows-store-update.json") {
      return new Response(
        JSON.stringify({ buildVersion: "26.1209.2433.0", releaseVersion: "26.1209.21633" }),
        { status: 200 },
      );
    }
    if (urlStr === "http://tlu.dl.delivery.mp.microsoft.com/filestreamingservice/files/codex-26.1209.msix") {
      return new Response(msixBytes, { status: 200 });
    }
    return new Response("not found", { status: 404 });
  };

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-msstore-probe-"));
  try {
    const res = await runProbeCycle({
      config: {
        targets: [
          {
            id: "codex-desktop",
            kind: "desktop",
            platform: "windows-x64",
            installerKind: "native-installer",
            enabled: true,
            strategy: "msstore",
            productId: "9PLM9XGG6VKS",
            architecture: "x64",
            versionFeedUrl: "https://persistent.oaistatic.com/codex-app-prod/windows-store-update.json",
            buildVersionPath: "buildVersion",
            releaseVersionPath: "releaseVersion",
            systemProductId: "9PLM9XGG6VKS",
            fileNameTemplate: "Codex-{version}-windows-x64.msix",
            extension: ".msix",
          },
        ],
      },
      outDir: tmpDir,
      fetchImpl: mockFetch,
    });
    assert.equal(res.changed.length, 1);
    assert.equal(res.changed[0].version, "26.1209.21633");
    assert.equal(res.changed[0].appVersion, "26.1209.21633");
    assert.equal(res.changed[0].packageVersion, "26.1209.2433.0");
    assert.equal(res.changed[0].packageFormat, "msix");
    assert.equal(res.changed[0].sha256, msixSha256);
    assert.equal(res.changed[0].systemProductId, "9PLM9XGG6VKS");
    let live=false, pulls=0;
    const [platformTarget]=JSON.parse(fs.readFileSync(new URL("../mirror-kit/upstream-sources.example.json",import.meta.url))).targets;
    const target={...platformTarget,strategy:"msstore",productId:"9PLM9XGG6VKS",architecture:"x64",
      versionFeedUrl:"https://persistent.oaistatic.com/codex-app-prod/windows-store-update.json",
      buildVersionPath:"buildVersion",releaseVersionPath:"releaseVersion"};
    const probe=previousState=>runProbeCycle({config:{targets:[target]},outDir:tmpDir,previousState,
      fetchImpl:async(url,init)=>{
        if(url===target.versionFeedUrl&&!live) return Response.json({});
        if(url.startsWith("http://tlu.dl.delivery.mp.microsoft.com/"))pulls++;
        return mockFetch(url,init);
      }});
    const older=await probe();
    assert.equal(older.changed[0].version,"26.1209.2433.0");
    live=true;
    const recovered=await probe(older.state);
    assert.equal(recovered.state.entries["codex-desktop:windows-x64"].appVersion,"26.1209.21633");
    const recoveredPulls=pulls;
    const unchanged=await probe(recovered.state);
    assert.equal(pulls,recoveredPulls);
    assert.equal(unchanged.changed.length,0);
    live=false;
    assert.equal((await probe(unchanged.state)).changed.length,0);
    assert.equal(pulls,recoveredPulls);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test("json-feed staticUrl refuses to stamp newer feed version when x-ms-meta-package_version lags", async () => {
  const staleBytes = Buffer.from("stale-26.1201-msix");
  const mockFetch = async (urlStr, init = {}) => {
    if (urlStr.endsWith("windows-store-update.json")) {
      return new Response(
        JSON.stringify({ buildVersion: "26.1209.2433.0", releaseVersion: "26.1209.21633" }),
        { status: 200 },
      );
    }
    if (urlStr.endsWith("ChatGPT-x64.msix") && init.method === "HEAD") {
      return new Response(null, {
        status: 200,
        headers: { "x-ms-meta-package_version": "26.1201.5006.0" },
      });
    }
    if (urlStr.endsWith("ChatGPT-x64.msix")) {
      return new Response(staleBytes, { status: 200 });
    }
    return new Response("not found", { status: 404 });
  };

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-stale-guard-"));
  try {
    const res = await runProbeCycle({
      config: {
        targets: [
          {
            id: "codex-desktop",
            kind: "desktop",
            platform: "windows-x64",
            installerKind: "native-installer",
            enabled: true,
            strategy: "json-feed",
            feedUrl: "https://persistent.oaistatic.com/codex-app-prod/windows-store-update.json",
            versionPath: "releaseVersion",
            buildVersionPath: "buildVersion",
            staticUrl: "https://persistent.oaistatic.com/codex-app-prod/ChatGPT-x64.msix",
            fileNameTemplate: "Codex-{version}-windows-x64.msix",
          },
        ],
      },
      outDir: tmpDir,
      fetchImpl: mockFetch,
    });
    assert.equal(res.changed.length, 1);
    assert.equal(res.changed[0].version, "26.1201.5006.0");
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test("Windows Codex probes OpenAI offline MSIX and only uses the exact build's application label", async t => {
  const outDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-offline-msix-"));
  t.after(() => fs.rmSync(outDir, { recursive: true, force: true }));
  const example = JSON.parse(fs.readFileSync(new URL("../mirror-kit/upstream-sources.example.json", import.meta.url)));
  const targets = example.targets.filter(x => x.id === "codex-desktop" && x.platform.startsWith("windows-"));
  assert.deepEqual(targets.map(x => x.platform), ["windows-x64", "windows-arm64"]);
  assert.ok(targets.every(x => x.strategy === "codex-msix"));
  const build = "26.1215.2850.0";
  const release = "26.1215.22330";
  let feedBuild = build;
  let mutateGet = false;
  let architecture;
  let downloads = 0;
  const fetchImpl = async (url, init) => {
    if (url === "https://persistent.oaistatic.com/codex-app-prod/windows-store-update.json") {
      return Response.json({
        packageIdentity: "OpenAI.Codex", storeProductId: "9PLM9XGG6VKS",
        buildVersion: feedBuild, releaseVersion: release,
      });
    }
    const matched = /^https:\/\/persistent\.oaistatic\.com\/codex-app-prod\/ChatGPT-(arm64|x64)\.msix$/.exec(url);
    assert.ok(matched, "never contact Microsoft Store");
    const bytes = Buffer.from("offline-msix-" + matched[1]);
    const headers = {
      "x-ms-meta-package_identity": "OpenAI.Codex",
      "x-ms-meta-architecture": architecture ?? matched[1],
      "x-ms-meta-package_version": build,
      "content-length": String(bytes.length),
      etag: '"signed-blob"',
    };
    if (init.method === "HEAD") return new Response(null, { headers });
    assert.equal(init.headers["If-Match"], headers.etag);
    assert.equal(init.redirect, "error");
    downloads++;
    if (mutateGet) headers.etag = '"different-blob"';
    return new Response(bytes, { headers });
  };
  const probe = previousState => runProbeCycle({ config: { targets }, outDir, previousState, fetchImpl });
  const first = await probe();
  assert.equal(downloads, 2);
  const [x64, arm] = first.changed;
  const existing = { name: x64.fileName, digest: "sha256:" + x64.sha256, size: x64.sizeBytes };
  assert.deepEqual(pendingReleaseFiles(first.changed, [existing]), [arm.localPath]);
  assert.throws(() => pendingReleaseFiles(first.changed, [{ ...existing, digest: null }]), /Refusing to overwrite/);
  for (const entry of first.changed) {
    assert.equal(entry.version, release);
    assert.equal(entry.appVersion, release);
    assert.equal(entry.packageVersion, build);
    assert.equal(entry.packageFormat, "msix");
    assert.equal(entry.msixPackageVersion, build);
    assert.equal(entry.sha256, sha256(fs.readFileSync(entry.localPath)));
  }
  feedBuild = "26.1218.6710.0";
  assert.equal((await probe(first.state)).unchanged.length, 2, "do not relabel a known package during feed drift");
  assert.equal(downloads, 2);
  const stale = await probe();
  assert.ok(stale.changed.every(x => x.version === build), "unknown release must use the real MSIX package version");
  for (const item of stale.changed) {
    assert.equal(item.packageVersion, build);
    assert.equal(item.packageFormat, "msix");
    assert.ok(!Object.hasOwn(item, "appVersion"));
  }
  feedBuild = build;
  const relabeled = await probe(stale.state);
  assert.deepEqual(relabeled.state.history["codex-desktop:windows-x64"], [], "one artifact must not appear under two labels");
  mutateGet = true;
  await assert.rejects(probe(), /changed during download/);
  architecture = "arm64";
  await assert.rejects(probe(), /Invalid Codex offline MSIX metadata/);
});

test("mirror CLI retains scoped desktop versions and never points old releases at a moving endpoint", async t => {
  const outDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-catalog-history-"));
  t.after(() => fs.rmSync(outDir, { recursive: true, force: true }));
  const ids = ["claude-desktop", "codex-desktop", "antigravity-desktop", "codex-cli"];
  let state;
  function probe(version, body = version) {
    const targets = ids.map(id => ({
      id, kind: id.endsWith("-cli") ? "cli" : "desktop", platform: "windows-x64",
      installerKind: id.endsWith("-cli") ? "cli-binary" : "native-installer",
      strategy: "direct-url", url: `https://example.org/${id}/latest`, version, sha256: sha256(body),
      fileNameTemplate: "{id}-{version}-{platform}.bin",
    }));
    return runProbeCycle({
      previousState: state, outDir, config: { targets },
      fetchImpl: async () => new Response(body),
    });
  }
  for (const version of ["1.8", "1.9", "1.10", "1.11", "1.12", "1.13"]) {
    state = (await probe(version)).state;
    if (version === "1.8") delete state.history; // migration from prior single-version state
  }
  const slot = "codex-desktop:windows-x64";
  assert.equal(state.entries[slot].version, "1.13");
  assert.deepEqual(state.history[slot].map(x => x.version), ["1.12", "1.11", "1.10", "1.9"]);
  assert.equal(state.history["codex-cli:windows-x64"], undefined);
  assert.equal((await probe("1.13")).changed.length, 0);
  const stale = await probe("1.14", "1.13");
  assert.equal(stale.skipped.length, 3);
  assert.equal(stale.state.entries[slot].version, "1.13");
  assert.equal((await probe("1.10")).state.history[slot].some(x => x.version === "1.10"), false);
  const archived = state.history["claude-desktop:windows-x64"][0];
  await assert.rejects(probe("1.12", "repacked"), /Refusing to overwrite/);
  assert.equal(fs.readFileSync(path.join(outDir, archived.objectKey), "utf8"), "1.12");
  // Even a manually imported snapshot must not expose a temporary upstream URL.
  archived.upstreamUrl = "https://example.org/other/latest";
  state.history[slot].push({ ...state.entries[slot], version: "1.13.0.0", sha256: state.entries[slot].sha256.toUpperCase() });
  const stateFile = path.join(outDir, "state.json");
  fs.writeFileSync(stateFile, JSON.stringify(state));
  const script = fileURLToPath(new URL("../mirror-kit/scripts/build-catalog.mjs", import.meta.url));
  const summary = JSON.parse(execFileSync(process.execPath, [
    script, "--state", stateFile, "--out-dir", outDir, "--github-repo", "test/installer", "--include-official-fallback",
  ], { env: { ...process.env, MIRROR_WORKER_BASE_URL: "", MIRROR_GITCODE_REPO: "" } }));
  const bytes = fs.readFileSync(path.join(outDir, "catalog.json"));
  assert.equal(summary.catalogSha256, sha256(bytes));
  const { apps } = JSON.parse(bytes);
  assert.equal(apps.length, 16);
  for (const id of ids.slice(0, 3)) {
    const list = apps.filter(x => x.id === id);
    assert.deepEqual(list.map(x => x.version), ["1.13", "1.12", "1.11", "1.10", "1.9"]);
    assert.ok(list[0].sources.some(s => s.kind === "official"));
    for (const entry of list.slice(1)) {
      assert.equal(entry.sources.length, 1);
      assert.ok(entry.sources[0].url.includes(`/download/${id}-${entry.version}/`));
      assert.equal(entry.sha256, sha256(entry.version));
    }
  }
  const upstreamOnly = buildCatalogArtifacts({
    entries: Object.values(state.entries), history: state.history, includeOfficialFallback: true,
  });
  assert.equal(upstreamOnly.manifest.apps.length, 4, "history requires an immutable mirror");
});

test("catalog job forwards the optional GitCode repository to the builder", () => {
  const flow = fs.readFileSync(new URL("../mirror-kit/workflows/sync-mirror.example.yml", import.meta.url), "utf8");
  const step = flow.slice(flow.indexOf("- name: Build canonical catalog"), flow.indexOf("node scripts/build-catalog.mjs"));
  assert.ok(step.includes("MIRROR_GITCODE_REPO: ${{ vars.MIRROR_GITCODE_REPO }}"));
});
