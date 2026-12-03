// SPDX-License-Identifier: AGPL-3.0-only
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const https = require("node:https");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const host = "cca-account.example.test";
const firstKey = "cca-test-key-one";
const secondKey = "cca-test-key-two";
const publicV4 = { address: "93.184.215.14", family: 4 };
const publicV6 = { address: "2606:4700::1111", family: 6 };
const unavailable = { mode: "unavailable", keyStatus: "unknown" };
const status = (keyStatus, balanceCny) => ({
  mode: "provider", keyStatus, hidden: false, ...(balanceCny === undefined ? {} : { balanceCny }),
});

function json(res, payload, code = 200) {
  res.writeHead(code, { "content-type": "application/json; charset=utf-8" });
  res.end(JSON.stringify(payload));
}

async function fixture(t) {
  const root = path.join(__dirname, "..");
  // This isolated certificate and key are fixtures shared only by the TLS test origin.
  const [key, cert, source] = await Promise.all([
    fs.readFile(path.join(root, "tests/fixtures/codex-account-test-key.pem")),
    fs.readFile(path.join(root, "tests/fixtures/codex-account-test-cert.pem")),
    fs.readFile(path.join(root, "crates/adapters/codex/src/account_portal/main.cjs"), "utf8"),
  ]);
  const tempRoot = await fs.realpath(os.tmpdir());
  const appData = await fs.mkdtemp(path.join(tempRoot, "cca-account-https-"));
  const shared = path.join(appData, "CCA-Shared-State");
  await fs.mkdir(shared);
  await fs.writeFile(path.join(shared, "privacy-mode.json"), "false");

  const requests = [];
  const pinning = [];
  const wire = {
    answers: [publicV4],
    respond(req, res) {
      if (req.url === "/balance") json(res, { data: { balance: 42, currency: "CNY" } });
      else json(res, { data: [{ id: "synthetic-model" }] });
    },
  };
  const server = https.createServer({ key, cert }, (req, res) => {
    requests.push({ method: req.method, url: req.url, auth: req.headers.authorization });
    wire.respond(req, res);
  });
  await new Promise((resolve, reject) => server.once("error", reject).listen(0, "127.0.0.1", resolve));
  t.after(async () => {
    server.closeAllConnections();
    await new Promise(resolve => server.close(resolve));
    const resolved = await fs.realpath(appData);
    assert.equal(path.dirname(resolved), tempRoot);
    assert.ok(path.basename(resolved).startsWith("cca-account-https-"));
    await fs.rm(resolved, { recursive: true });
  });

  function client({ serverHost = host, trustFixture = true, timeout = AbortSignal.timeout } = {}) {
    const origin = `https://${serverHost}:${server.address().port}`;
    const provider = {
      base_url: origin + "/v1", wire_api: "responses", requires_openai_auth: false,
      experimental_bearer_token: firstKey,
    };
    let connected = true;
    let connection = makeConnection();
    let handler, now = 0;
    function makeConnection() {
      return {
        getConnectionState: () => connected ? "connected" : "disconnected",
        async sendAppServerRequest(method, options) {
          assert.equal(method, "config/read");
          assert.equal(options.includeLayers, false);
          return { config: { model_provider: "cca_managed", model_providers: { cca_managed: provider } } };
        },
      };
    }

    const module = { exports: {} };
    const requireFixture = id => {
      if (id === "electron") return {
        BrowserWindow: { fromWebContents: () => ({}) },
        ipcMain: { handle(channel, read) {
          assert.equal(channel, "cca:codex-account:read");
          handler = read;
        } },
      };
      if (id === "node:dns") return {
        lookup(name, options, callback) {
          assert.equal(name, serverHost);
          assert.equal(options.all, true);
          assert.equal(options.family, undefined);
          callback(null, wire.answers);
        },
      };
      if (id === "node:https") return {
        get(url, options, callback) {
          assert.equal(options.agent, false);
          assert.equal(options.rejectUnauthorized, true);
          return https.get(url, {
            ...options,
            ca: trustFixture ? cert : undefined,
            lookup(name, socketOptions, done) {
              // Run the actual DNS policy before substituting the one local test socket.
              // The production URL and TLS server name still reach Node's TLS stack.
              options.lookup(name, socketOptions, (error, address, family) => {
                if (error) {
                  pinning.push({ name, blocked: true });
                  done(error);
                  return;
                }
                pinning.push({ name, addresses: Array.isArray(address) ? address : [{ address, family }] });
                if (Array.isArray(address)) done(null, [{ address: "127.0.0.1", family: 4 }]);
                else done(null, "127.0.0.1", 4);
              });
            },
          }, callback);
        },
      };
      return require(id);
    };
    vm.runInNewContext(source, {
      module, require: requireFixture, URL, Buffer, TextDecoder,
      AbortSignal: { timeout }, performance: { now: () => now }, process: { env: { LOCALAPPDATA: appData } },
    });
    module.exports.install(() => connection, {
      balance: origin + "/balance", validation: origin + "/v1/models",
      balanceCooldownMs: 1000, validationCooldownMs: 60_000,
    });
    const frame = { url: "app://-/index.html" };
    const sender = { mainFrame: frame, getType: () => "window", isDestroyed: () => false };
    return {
      origin, provider, frame,
      advance(ms) { now += ms; },
      connected(value) { connected = value; },
      replaceConnection() { connection = makeConnection(); },
      async read() {
        const serialized = JSON.stringify(await handler({ sender, senderFrame: frame }, "account"));
        assert.ok(!serialized.includes(firstKey) && !serialized.includes(secondKey));
        assert.ok(!serialized.includes("synthetic-model"));
        return JSON.parse(serialized);
      },
    };
  }
  return { wire, requests, pinning, client };
}

test("production requests use the pinned HTTPS origin and reject untrusted or mismatched certificates", async t => {
  const { client, requests, pinning } = await fixture(t);
  const trusted = client();
  assert.deepEqual(await trusted.read(), status("valid", 42));
  assert.deepEqual(await trusted.read(), status("valid"));
  assert.deepEqual(requests, [{ method: "GET", url: "/balance", auth: "Bearer " + firstKey }]);
  assert.deepEqual(pinning, [{ name: host, addresses: [publicV4] }]);

  assert.deepEqual(await client({ trustFixture: false }).read(), status("unknown"));
  assert.deepEqual(await client({ serverHost: "wrong.example.test" }).read(), status("unknown"));
  assert.equal(requests.length, 1);
  assert.equal(pinning.length, 3);
});

test("production DNS pins public IPv6 and rejects an answer set containing any local or reserved address", async t => {
  const { client, requests, pinning, wire } = await fixture(t);
  wire.answers = [publicV6];
  assert.deepEqual(await client().read(), status("valid", 42));
  assert.deepEqual(pinning.at(-1), { name: host, addresses: [publicV6] });
  for (const answer of [
    { address: "127.0.0.1", family: 4 },
    { address: "168.63.129.16", family: 4 },
    { address: "192.0.2.1", family: 4 },
    { address: "fc00::1", family: 6 },
    { address: "::ffff:10.0.0.1", family: 6 },
    { address: "2001:db8::1", family: 6 },
    { address: "2002::1", family: 6 },
    { address: "3fff::1", family: 6 },
  ]) {
    wire.answers = [publicV4, answer];
    assert.deepEqual(await client().read(), status("unknown"));
    assert.deepEqual(pinning.at(-1), { name: host, blocked: true });
    assert.equal(requests.length, 1);
  }
});

test("independent key evidence and cooldowns belong to the active credential and connection", async t => {
  const { client, requests, wire } = await fixture(t);
  wire.respond = (req, res) => {
    if (req.url === "/balance" || req.headers.authorization === "Bearer " + firstKey) {
      json(res, { error: "rejected" }, 401);
    } else {
      json(res, { data: [{ id: "synthetic-model" }] });
    }
  };
  const sidebar = client();
  assert.deepEqual(await sidebar.read(), status("invalid"));
  assert.deepEqual(await sidebar.read(), status("invalid"));
  assert.equal(requests.length, 2);
  sidebar.advance(1000);
  assert.deepEqual(await sidebar.read(), status("invalid"));
  assert.equal(requests.length, 3);
  sidebar.provider.experimental_bearer_token = secondKey;
  assert.deepEqual(await sidebar.read(), status("valid"));
  assert.deepEqual(requests.slice(-2).map(req => [req.url, req.auth]), [
    ["/balance", "Bearer " + secondKey], ["/v1/models", "Bearer " + secondKey],
  ]);

  sidebar.connected(false);
  assert.deepEqual(await sidebar.read(), unavailable);
  sidebar.connected(true);
  assert.deepEqual(await sidebar.read(), status("valid"));
  sidebar.replaceConnection();
  assert.deepEqual(await sidebar.read(), status("valid"));
  assert.equal(requests.length, 9);
  sidebar.provider.experimental_bearer_token = "";
  assert.deepEqual(await sidebar.read(), { mode: "provider", keyStatus: "missing", hidden: true });
  assert.equal(requests.length, 9);
});

test("balance and validation redirects end at their first response", async t => {
  const { client, requests, pinning, wire } = await fixture(t);
  const sidebar = client();
  wire.respond = (req, res) => {
    res.writeHead(302, { location: "/unexpected", "content-type": "application/json" });
    res.end();
  };
  assert.deepEqual(await sidebar.read(), status("unknown"));
  assert.deepEqual(requests.map(req => req.url), ["/balance"]);
  sidebar.advance(1000);
  wire.respond = (req, res) => {
    if (req.url === "/balance") return json(res, {}, 404);
    res.writeHead(302, { location: `https://outside.example.test:${new URL(sidebar.origin).port}/unexpected` });
    res.end();
  };
  assert.deepEqual(await sidebar.read(), status("unknown"));
  assert.deepEqual(requests.map(req => req.url), ["/balance", "/balance", "/v1/models"]);
  assert.deepEqual(pinning.map(x => x.name), [host, host, host]);
});

test("new balance evidence supersedes an earlier independent key rejection", async t => {
  const { client, requests, wire } = await fixture(t);
  const sidebar = client();
  wire.respond = (_, res) => json(res, {}, 401);
  assert.deepEqual(await sidebar.read(), status("invalid"));

  sidebar.advance(1000);
  wire.respond = (_, res) => json(res, { balance: 42, currency: "CNY" });
  assert.deepEqual(await sidebar.read(), status("valid", 42));

  sidebar.advance(1000);
  wire.respond = (_, res) => json(res, {}, 401);
  assert.deepEqual(await sidebar.read(), status("unknown"));
  assert.deepEqual(requests.map(req => req.url), ["/balance", "/v1/models", "/balance", "/balance"]);

  sidebar.advance(60_000);
  wire.respond = (req, res) => {
    if (req.url === "/balance") json(res, {}, 404);
    else json(res, { data: [{ id: "synthetic-model" }] });
  };
  assert.deepEqual(await sidebar.read(), status("valid"));
  assert.equal(requests.at(-1).url, "/v1/models");
});

test("a successful subscription response verifies the key without exposing a balance", async t => {
  const { client, requests, wire } = await fixture(t);
  const sidebar = client();
  let validationCode = 200;
  wire.respond = (req, res) => {
    if (req.url === "/balance") {
      return json(res, { object: "billing_subscription", hard_limit_usd: 42 });
    }
    if (validationCode === 200) return json(res, { data: [{ id: "synthetic-model" }] });
    json(res, { error: "key verification unavailable" }, validationCode);
  };

  assert.deepEqual(await sidebar.read(), status("valid"));
  assert.deepEqual(requests.map(req => req.url), ["/balance", "/v1/models"]);
  sidebar.advance(1_000);
  assert.deepEqual(await sidebar.read(), status("valid"));
  assert.equal(requests.at(-1).url, "/balance");

  sidebar.advance(60_000);
  validationCode = 503;
  assert.deepEqual(await sidebar.read(), status("unknown"));
  sidebar.advance(60_000);
  validationCode = 401;
  assert.deepEqual(await sidebar.read(), status("invalid"));
  assert.equal(requests.filter(req => req.url === "/v1/models").length, 3);
});

test("malformed or ambiguous balance responses and routes stay out of the renderer", async t => {
  const { client, requests, wire } = await fixture(t);
  const sidebar = client();
  const malformed = [
    ["explicit null data", res => json(res, { data: null, currency: "CNY", balance: 42 })],
    ["an error envelope", res => json(res, { data: { currency: "CNY", balance: 42 }, success: false })],
    ["invalid media type", res => {
      res.writeHead(200, { "content-type": "application/json invalid" });
      res.end('{"currency":"CNY","balance":42}');
    }],
    ["invalid UTF-8", res => {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(Buffer.concat([
        Buffer.from('{"currency":"CNY","balance":42,"unknown":"'), Buffer.from([0xff]), Buffer.from('"}'),
      ]));
    }],
    ["oversized response after a complete-looking JSON prefix", res => {
      res.writeHead(200, { "content-type": "application/json" });
      res.write('{"currency":"CNY","balance":42}');
      res.end(" ".repeat(64 * 1024));
    }],
  ];
  for (const [name, reply] of malformed) {
    wire.respond = (_, res) => reply(res);
    assert.deepEqual(await sidebar.read(), status("unknown"), name);
    sidebar.advance(1000);
  }
  wire.respond = (_, res) => {
    const body = '{"currency":"CNY","balance":42}';
    res.writeHead(200, { "content-type": "application/json" });
    res.write(body);
    res.end(" ".repeat(64 * 1024 - body.length));
  };
  assert.deepEqual(await sidebar.read(), status("valid", 42), "a complete response at the exact size limit");
  const count = requests.length;
  for (const url of [
    sidebar.origin + "/v1?", sidebar.origin + "/v1#", sidebar.origin.replace(host, "outside.example.test"),
  ]) {
    sidebar.provider.base_url = url;
    assert.deepEqual(await sidebar.read(), unavailable);
  }
  assert.equal(requests.length, count);
});

test("route changes, navigation and cancellation stop pending account requests", async t => {
  const { client, requests, wire } = await fixture(t);
  const changing = client();
  wire.respond = (_, res) => {
    changing.provider.experimental_bearer_token = secondKey;
    json(res, { error: "rejected" }, 401);
  };
  assert.deepEqual(await changing.read(), unavailable);
  assert.deepEqual(requests.map(req => req.url), ["/balance"]);
  wire.respond = (_, res) => json(res, { currency: "CNY", balance: 42 });
  assert.deepEqual(await changing.read(), status("valid", 42));
  assert.equal(requests.at(-1).auth, "Bearer " + secondKey);

  const navigating = client();
  wire.respond = (_, res) => {
    navigating.frame.url = "https://outside.example.test/";
    json(res, { error: "rejected" }, 401);
  };
  assert.deepEqual(await navigating.read(), unavailable);
  assert.deepEqual(requests.map(req => req.url), ["/balance", "/balance", "/balance"]);

  const abort = new AbortController();
  const entered = Promise.withResolvers();
  wire.respond = () => entered.resolve();
  const waiting = client({ timeout: () => abort.signal });
  const pending = waiting.read();
  await entered.promise;
  assert.deepEqual(await waiting.read(), unavailable);
  abort.abort();
  assert.deepEqual(await pending, unavailable);
  assert.deepEqual(requests.map(req => req.url), ["/balance", "/balance", "/balance", "/balance"]);
});
