// Opt-in live test. Only the test process uses this local CONNECT allowlist.
// The proxy sees destination hostnames, never TLS contents, tokens or payloads.
import http from "node:http";
import net from "node:net";
import { spawn } from "node:child_process";
import { once } from "node:events";
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { resolve, join } from "node:path";

// node --test does not forward a positional fixture path. Keep the existing
// CLI form and require a real, extracted desktop archive in either mode.
const dir = resolve(process.argv[2] || process.env.CCA_CLAUDE_RUNTIME_FIXTURES ||
  (existsSync("app.asar") ? "." : "target/fixtures/claude-runtime"));
if (!existsSync(join(dir, "app.asar"))) throw new Error("Pass a fixture directory containing a stock Claude app.asar");
const allowed = new Set(["raw.githubusercontent.com", "github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"]);
const seen = new Set(), blocked = [];
const server = http.createServer((req, res) => res.writeHead(403).end());
server.on("connect", (req, socket, head) => {
  const host = req.url.split(":")[0];
  if (!allowed.has(host) || req.url !== host + ":443") {
    blocked.push(host);
    socket.end("HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n");
    return;
  }
  seen.add(host);
  console.log("CONNECT", host);
  const remote = net.connect(443, host, () => {
    socket.write("HTTP/1.1 200 Connection Established\r\n\r\n");
    if (head.length) remote.write(head);
    remote.pipe(socket).pipe(remote);
  });
  remote.on("error", () => socket.destroy());
  socket.on("error", () => remote.destroy());
  socket.on("close", () => remote.destroy());
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
try {
  const { port } = server.address();
  const control = http.request({ method:"CONNECT", host:"127.0.0.1", port, path:"downloads.claude.ai:443" });
  control.end();
  const [res,socket] = await once(control, "connect");
  socket.destroy();
  assert.equal(res.statusCode, 403);
  console.log("Upstream blocked (control)", res.statusCode);
  const child = spawn("cargo", [
    "test", "--offline", "--locked", "-j", "2", "-p", "workbench", "--lib",
    "signed_mirror_cache_to_offline_install_and_idempotent_rescan", "--", "--nocapture", "--test-threads=1",
  ], {
    stdio:"inherit",
    env: {
      ...Object.fromEntries(Object.entries(process.env).filter(([k]) => !/^(?:no|https?|all)_proxy$/i.test(k))),
      HTTPS_PROXY: "http://127.0.0.1:" + port,
      CCA_CLAUDE_RUNTIME_FIXTURES: dir,
      CCA_CLAUDE_RUNTIME_MIRROR: "https://raw.githubusercontent.com/zanescope/cca-app-mirror/main/catalog/catalog.json",
    },
  });
  const [code] = await once(child, "exit");
  assert.equal(code, 0);
  assert.deepEqual(blocked, ["downloads.claude.ai"]);
  assert.ok(seen.has("raw.githubusercontent.com") && seen.has("github.com") &&
    (seen.has("release-assets.githubusercontent.com") || seen.has("objects.githubusercontent.com")));
  console.log("Verified cold mirror install, export, offline install and rescan. No upstream attempts.");
} finally {
  server.close();
}
