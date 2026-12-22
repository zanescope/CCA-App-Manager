// Derive opt-in mirror-kit targets from a Desktop-compatible offline kit. Never resolve "latest".
import { createPublicKey, verify } from "node:crypto";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { ALLOWED_PLATFORMS } from "../mirror-kit/scripts/lib/catalog-entry.mjs";

export function runtimeTargets(manifest, signature) {
  const sidecar = JSON.parse(signature);
  const key = createPublicKey({
    key: Buffer.from(readFileSync(new URL("../crates/workbench/src/coordinator/claude_runtime/release-key.b64", import.meta.url), "utf8"), "base64"),
    format: "der", type: "pkcs1",
  });
  if (sidecar.schema !== 1 || sidecar.algorithm !== "RSASSA-PKCS1-v1_5-SHA512" ||
      !verify("sha512", Buffer.from("claude-code-manifest-v1\0" + manifest), key, Buffer.from(sidecar.signature, "base64"))) {
    throw new Error("Invalid Claude Code release signature");
  }
  const { version, platforms } = JSON.parse(manifest);
  if (!/^\d+\.\d+\.\d+$/.test(version)) throw new Error("Unexpected version");
  const targets = [];
  for (const platform of ALLOWED_PLATFORMS) {
    const host = platform.replace(/^windows-/, "win32-").replace(/^macos-/, "darwin-");
    const data = platforms[host];
    if (!data) continue;
    const bundle = host.startsWith("darwin-") && data.bundle;
    const name = bundle ? "claude.app.tar.zst" : data.binary;
    const { size, checksum } = bundle || data;
    if (!["claude.app.tar.zst", "claude.zst", "claude.exe.zst"].includes(name) ||
        !/^[a-f0-9]{64}$/.test(checksum) || !Number.isSafeInteger(size) || size <= 0) {
      throw new Error("Unsupported Claude Code payload");
    }
    targets.push({
      id: "claude-code-runtime", kind: "cli", platform, installerKind: "cli-binary",
      strategy: "direct-url", version, sizeBytes: size, sha256: checksum,
      url: `https://downloads.claude.ai/claude-code-releases/${version}/${host}/${name}`,
      fileNameTemplate: "Claude-Code-{version}-{platform}.zst",
      claudeCodeRelease: { manifest, signature },
    });
  }
  if (!targets.length) throw new Error("No supported platform");
  return targets;
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const [dir, config] = process.argv.slice(2);
  if (!dir) throw new Error("Expected an exported Claude Code offline directory and optional mirror config");
  const read = name => readFileSync(join(dir, name), "utf8");
  const existing = config ? JSON.parse(readFileSync(config, "utf8")) : { targets: [] };
  const targets = existing.targets.filter(t => t.id !== "claude-code-runtime");
  targets.push(...runtimeTargets(read("manifest.zst.json"), read("manifest.zst.json.raw-sig.json")));
  console.log(JSON.stringify({ ...existing, targets }, null, 2));
}
