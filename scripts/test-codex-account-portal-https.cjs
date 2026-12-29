// SPDX-License-Identifier: AGPL-3.0-only
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const https = require("node:https");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");
const { loadPortalMainSource } = require("./portal-main-fixture.cjs");

const host = "cca-account.example.test";
const firstKey = "cca-test-key-one";
const secondKey = "cca-test-key-two";
const publicV4 = { address: "93.184.215.14", family: 4 };
const publicV6 = { address: "2606:4700::1111", family: 6 };
const unavailable = { mode: "unavailable", keyStatus: "unknown" };
const invalidApiKey = { error: { code: "invalid_api_key" } };
const status = (keyStatus, balanceCny) => ({
  mode: "provider", keyStatus, hidden: false, ...(balanceCny === undefined ? {} : { balanceCny }),
});

function json(res, payload, code = 200) {
  res.writeHead(code, { "content-type": "application/json; charset=utf-8" });
  res.end(JSON.stringify(payload));
}

async function fixture(t, { separateBalanceOrigin = false } = {}) {
  const root = path.join(__dirname, "..");
  // This isolated certificate and key are fixtures shared only by the TLS test origin.
  const [key, cert] = await Promise.all([
    fs.readFile(path.join(root, "tests/fixtures/codex-account-test-key.pem")),
    fs.readFile(path.join(root, "tests/fixtures/codex-account-test-cert.pem")),
  ]);
  const source = loadPortalMainSource("../crates/adapters/codex/src/account_portal/main.cjs");
  const tempRoot = await fs.realpath(os.tmpdir());
  const appData = await fs.mkdtemp(path.join(tempRoot, "cca-account-https-"));
  const shared = path.join(appData, "CCA-Shared-State");
  await fs.mkdir(shared);
  await fs.writeFile(path.join(shared, "privacy-mode.json"), "false");

  const requests = [];
  const separateRequests = [];
  const opened = [];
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
  let balanceServer;
  if (separateBalanceOrigin) {
    balanceServer = https.createServer({ key, cert }, (req, res) => {
      separateRequests.push({ method: req.method, url: req.url, auth: req.headers.authorization });
      wire.respond(req, res);
    });
    await new Promise((resolve, reject) => {
      balanceServer.once("error", reject).listen(0, "127.0.0.1", resolve);
    });
  }
  t.after(async () => {
    for (const listener of [server, balanceServer].filter(Boolean)) {
      listener.closeAllConnections();
      await new Promise(resolve => listener.close(resolve));
    }
    const resolved = await fs.realpath(appData);
    assert.equal(path.dirname(resolved), tempRoot);
    assert.ok(path.basename(resolved).startsWith("cca-account-https-"));
    await fs.rm(resolved, { recursive: true });
  });

  function client({
    allowCustomEndpoints = false,
    serverHost = host, trustFixture = true, timeout = AbortSignal.timeout,
    balanceFormat, allowModelKeyOnBalanceOrigin, webActions, validationOnly = false, validationProtocol,
  } = {}) {
    const origin = `https://${serverHost}:${server.address().port}`;
    const balanceOrigin = balanceServer ? `https://${serverHost}:${balanceServer.address().port}` : origin;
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
        shell: { async openExternal(url) { opened.push(url); } },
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
      allowCustomEndpoints,
      ...(validationOnly ? {} : { balance: balanceOrigin + "/balance", balanceCooldownMs: 1000 }),
      validation: origin + "/v1/models", validationCooldownMs: 60_000, validationProtocol,
      balanceFormat, allowModelKeyOnBalanceOrigin, webActions,
    });
    function openWindow() {
      const frame = { url: "app://-/index.html" };
      const sender = { mainFrame: frame, getType: () => "window", isDestroyed: () => false };
      return {
        frame,
        async read(action = "account", ...args) {
          const serialized = JSON.stringify(await handler({ sender, senderFrame: frame }, action, ...args));
          assert.ok(!serialized.includes(firstKey) && !serialized.includes(secondKey));
          assert.ok(!serialized.includes("synthetic-model"));
          return JSON.parse(serialized);
        },
      };
    }
    return {
      origin, provider, openWindow, ...openWindow(),
      advance(ms) { now += ms; },
      connected(value) { connected = value; },
      replaceConnection() { connection = makeConnection(); },
    };
  }
  return {
    wire, requests, separateRequests, opened, pinning, client,
    setPrivacy: hidden => fs.writeFile(path.join(shared, "privacy-mode.json"), JSON.stringify(hidden)),
  };
}

for (const validationProtocol of ["openai", "anthropic", "gemini"]) {
  test("direct " + validationProtocol + " validation skips empty model IDs but rejects malformed rows", async t => {
    const { client, wire } = await fixture(t);
    const gemini = validationProtocol === "gemini";
    const row = id => ({ [gemini ? "name" : "id"]: id });
    const good = row(gemini ? "models/fixture" : "fixture");
    const probe = async rows => {
      wire.respond = (_, res) => json(res, { [gemini ? "models" : "data"]: rows });
      return client({ validationOnly: true, validationProtocol }).read();
    };
    assert.deepEqual(await probe([good]), status("valid"));
    const empty = [row(" "), row(""), row(null), {}];
    for (const rows of [[], empty, [good, row(3)], [good, null], [good, []]]) {
      assert.deepEqual(await probe(rows), status("unknown"));
    }
    for (const body of ["null", "{}", "[]", ""]) {
      wire.respond = (_, res) => {
        res.writeHead(200, { "content-type": "application/json" });
        res.end(body);
      };
      assert.deepEqual(await client({ validationOnly: true, validationProtocol }).read(), status("unknown"));
    }
    assert.deepEqual(await probe([...empty, good]), status("valid"));
  });
}

test("managed route accepts printable portal keys and rejects malformed tokens before public or loopback reads", async t => {
  const {client, requests} = await fixture(t);
  const sidebar = client({ allowCustomEndpoints:true });
  const key = "test:key@fixture|!~";
  sidebar.provider.experimental_bearer_token = key;
  assert.deepEqual(await sidebar.read(), status("valid",42));
  assert.deepEqual(requests, [{method:"GET",url:"/balance",auth:"Bearer " + key}]);
  for (const base of [sidebar.origin + "/v1","http://localhost","http://[::1]:80/v1","HTTP://127.0.0.1:55123/v1"]) {
    sidebar.provider.base_url = base;
    for (const token of [10,{},true,"has space","x\n","x\u007f","a".repeat(8193),"令牌"]) {
      sidebar.provider.experimental_bearer_token = token;
      assert.deepEqual(await sidebar.read(), { ...unavailable, reason:"unrecognized-route" });
    }
  }
  sidebar.provider.experimental_bearer_token = key;
  assert.deepEqual(await sidebar.read(), {mode:"provider",localGateway:true,hidden:true,keyStatus:"unverified"});
  for (const base of ["http://198.18.1.1","http://192.168.0.11","http://127.0.0.2","http://[::ffff:127.0.0.1]"]) {
    sidebar.provider.base_url = base;
    assert.deepEqual(await sidebar.read(), { ...unavailable, reason:"unrecognized-route" });
  }
  assert.equal(requests.length,1);
});

test("model discovery never dials a benchmarking IPv6 or enables TUN for untrusted HTTP", async () => {
  const shared = require("../crates/adapters/shared/portal-main-helpers.cjs");
  const { Readable } = require("node:stream");
  const { EventEmitter } = require("node:events");
  const v4 = {family:4,address:"198.19.2.10"};
  const v6 = {family:6,address:"2001:2::19"};
  let answers = [v6, v4];
  const selected = [];
  const endpoint = "https://models.example.test/v1/models";
  const load = id => {
    if (id === "node:dns") return {lookup:(_,opts,done) => done(null, answers)};
    if (id === "node:https") return {request(url, opts, done) {
      const req = new EventEmitter();
      req.end = () => opts.lookup(new URL(url).hostname, {all:true}, (error,rows) => {
        if (error) return req.emit("error", error);
        selected.push(...rows);
        const response = Readable.from([Buffer.from('{"data":[{"id":"gpt-6"}]}')]);
        done(Object.assign(response,{headers:{},statusCode:200}));
      });
      return req;
    }};
    return require(id);
  };
  const read = () => shared.fetchModelRows(undefined, firstKey, "responses", endpoint, load);
  assert.deepEqual((await read()).map(row=>row.id), ["gpt-6"]);
  await assert.rejects(shared.pinnedJsonRequest(load,endpoint,{}),/address/);
  await assert.rejects(shared.pinnedJsonRequest(load,"http://198.19.2.10/v1/models",{allowLocal:true}),/address/);
  for (answers of [[v6],[v4,v6,publicV4],[v4,v6,{family:4,address:"127.0.0.1"}]]) {
    await assert.rejects(read(),/address/);
  }
  assert.deepEqual(selected,[v4]);
});

test("dual-stack TUN pairs use only the matching IPv4 for an authenticated HTTPS gateway", async t => {
  const {client, requests, pinning, wire} = await fixture(t);
  const v4 = {family:4,address:"198.18.23.7"};
  const v6 = {family:6,address:"2001:2::3"};
  for (const answers of [[v4,v6],[v6,v4,v6],[{family:6,address:"2001:0002:0000:0:0:0:0:3"},v4]]) {
    wire.answers = answers;
    assert.deepEqual(await client().read(), status("valid",42));
    assert.deepEqual(pinning.at(-1),{name:host,addresses:[v4]});
  }
  for (const answers of [[v6],[v6,publicV4],[v4,v6,publicV4],[v4,{family:6,address:"2001:2:1::3"}],
    [v6,v4,{family:4,address:"169.254.169.254"}],[v6,v4,{family:6,address:"::1"}]]) {
    wire.answers = answers;
    assert.deepEqual(await client().read(), status("unknown"));
    assert.equal(pinning.at(-1).blocked,true);
  }
  assert.equal(requests.length,3);
});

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

test("direct Codex balance requests tag the HTTPS call without tagging the model key check", async t => {
  const { client, wire } = await fixture(t);
  const seen = [];
  wire.respond = (req, res) => {
    const tags = ["x-cca-source", "x-cca-client", "x-cca-refresh-reason"].map(name => req.headers[name]);
    seen.push([req.url, ...tags]);
    if (req.url === "/balance") { res.writeHead(403); res.end(); }
    else json(res, { data: [{ id: "synthetic-model" }] });
  };
  const sidebar = client();
  await sidebar.read("account", "manual\r\nOther: ignored");
  assert.deepEqual(seen, []);
  await sidebar.read("account", "manual");
  assert.deepEqual(seen, [
    ["/balance", "plugin", "codex", "manual"],
    ["/v1/models", undefined, undefined, undefined],
  ]);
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
      json(res, invalidApiKey, 401);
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
  assert.deepEqual(await sidebar.read(), { ...unavailable, reason: "backend" });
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
  wire.respond = (_, res) => json(res, invalidApiKey, 401);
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
    json(res, validationCode === 401 ? invalidApiKey : {}, validationCode);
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

test("a separate balance origin requires explicit approval and independent model key validation", async t => {
  const { client, wire, requests, separateRequests, setPrivacy } = await fixture(t, { separateBalanceOrigin: true });
  assert.throws(() => client({ balanceFormat: "usdKeyBudget" }));
  assert.throws(() => client({ allowModelKeyOnBalanceOrigin: true }));
  const sidebar = client({ balanceFormat: "usdKeyBudget", allowModelKeyOnBalanceOrigin: true });
  let valid = false;
  let available = true;
  wire.respond = (req, res) => {
    if (req.url === "/v1/models") {
      return valid ? json(res, { data: [{ id: "synthetic-model" }] }) : json(res, invalidApiKey, 401);
    }
    return available ? json(res, { budget: 20, remaining: 12.375, label: secondKey }) : json(res, {}, 503);
  };

  assert.deepEqual(await sidebar.read(), status("invalid"));
  assert.deepEqual(separateRequests, []);
  assert.equal(requests.length, 1);

  valid = true;
  sidebar.provider.experimental_bearer_token = secondKey;
  const amount = { balance: { amount: 12.375, scope: "keyBudget", currency: "USD" } };
  assert.deepEqual(await sidebar.read(), { ...status("valid"), ...amount });
  assert.deepEqual(requests.map(req => req.url), ["/v1/models", "/v1/models"]);
  assert.deepEqual(separateRequests, [{ method: "GET", url: "/balance", auth: "Bearer " + secondKey }]);

  sidebar.advance(1000);
  available = false;
  assert.deepEqual(await sidebar.read(), status("valid"));
  sidebar.advance(1000);
  available = true;
  await setPrivacy(true);
  assert.deepEqual(await sidebar.read(), { ...status("valid"), hidden: true });
  assert.equal(separateRequests.length, 3);

  sidebar.provider.base_url = sidebar.origin.replace(host, "outside.example.test") + "/v1";
  assert.deepEqual(await sidebar.read(), { ...unavailable, reason: "unrecognized-route" });
  assert.equal(separateRequests.length, 3);
});

test("explicit formats keep the reported balance scope and USD key limit distinct", async t => {
  const { client, wire } = await fixture(t);
  const models = (req, res) => {
    if (req.url !== "/v1/models") return false;
    json(res, { data: [{ id: "synthetic-model" }] });
    return true;
  };
  const reported = client({ balanceFormat: "reportedBalance" });
  for (const currency of ["CNY","USD"]) {
    wire.respond = (req,res) => {
      if (!models(req,res)) json(res, {data: {balance: -5.2, currency, scope:"wallet"}});
    };
    assert.deepEqual(await reported.read(), {
      ...status("valid"), balance: { amount:-5.2, currency, scope:"wallet" },
    });
    reported.advance(1000);
  }
  for (const scope of ["accountAvailable", "wallet", "subscription", "rebate"]) {
    wire.respond = (req, res) => {
      if (!models(req, res)) json(res, { data: { balance: 8.85, currency: "CNY", scope } });
    };
    assert.deepEqual(await reported.read(), {
      ...status("valid"), balance: { amount: 8.85, currency: "CNY", scope },
    });
    reported.advance(1000);
  }
  wire.respond = (req, res) => {
    if (!models(req, res)) json(res, { data: { balance: 8.85, currency: "CNY" } });
  };
  assert.deepEqual(await reported.read(), status("valid"));

  const limited = client({ balanceFormat: "usdKeyLimit" });
  wire.respond = (req, res) => {
    if (!models(req,res)) json(res, {data: {limit: 100, limit_remaining: -5.2}});
  };
  assert.deepEqual(await limited.read(), {
    ...status("valid"), balance: {amount: -5.2, scope: "keyBudget", currency:"USD"},
  });
  limited.advance(1000);
  wire.respond = (req, res) => {
    if (!models(req, res)) json(res, { data: { limit: 100, limit_remaining: 74.5, label: firstKey } });
  };
  assert.deepEqual(await limited.read(), {
    ...status("valid"), balance: { amount: 74.5, scope: "keyBudget", currency: "USD" },
  });
  const incompatible = [
    { limit: null, limit_remaining: null },
    { limit: 100, limit_remaining: 74.5, is_management_key: true },
    { budget: 100, remaining: 74.5 },
    { limit: 100, limit_remaining: 74.5, currency: "CNY" },
  ];
  for (const data of incompatible) {
    limited.advance(1000);
    wire.respond = (req, res) => {
      if (!models(req, res)) json(res, { data });
    };
    assert.deepEqual(await limited.read(), status("valid"));
  }
});

test("Sub2API usage scopes remain distinct from independent model key validation", async t => {
  const { client, requests, setPrivacy, wire } = await fixture(t);
  const sidebar = client({ balanceFormat: "sub2ApiUsage" });
  const wallet = { mode: "unrestricted", isValid: true, unit: "USD", balance: 8.85, remaining: 8.85 };
  const subscription = {
    mode: "unrestricted", isValid: true, unit: "USD", remaining: 2,
    subscription: { daily_limit_usd: null, weekly_limit_usd: 10, monthly_limit_usd: 25 },
  };
  const quota = {
    mode: "quota_limited", isValid: true, status: "active", unit: "USD", remaining: 4,
    quota: { limit: 10, remaining: 4, unit: "USD" },
  };
  const exhausted = {
    ...quota, status: "quota_exhausted", remaining: 0, quota: { ...quota.quota, remaining: 0 },
  };
  let modelCode = 200;
  let balanceCode = 200;
  let modelError = "INVALID_API_KEY";
  let payload = wallet;
  wire.respond = (req, res) => {
    if (req.url === "/v1/models") {
      json(res, modelCode === 200 ? { data: [{ id: "synthetic-model" }] } : { code: modelError }, modelCode);
    } else {
      json(res, { ...payload, planName: firstKey }, balanceCode);
    }
  };
  for (const [response, amount, scope] of [
    [wallet, 8.85, "wallet"], [subscription, 2, "subscription"],
    [quota, 4, "keyBudget"], [exhausted, 0, "keyBudget"],
  ]) {
    payload = response;
    assert.deepEqual(await sidebar.read(), { ...status("valid"), balance: { amount, scope, currency: "USD" } });
    sidebar.advance(1000);
  }
  assert.deepEqual(requests.map(({ url }) => url), ["/v1/models", "/balance", "/balance", "/balance", "/balance"]);

  for (const [response, scope] of [
    [{ ...subscription, remaining: -1 }, "subscription"],
    [{ ...wallet, balance: -1, remaining: -1 }, "wallet"],
    [{ ...exhausted, remaining: -1, quota: { ...quota.quota, remaining: -1 } }, "keyBudget"],
  ]) {
    payload = response;
    assert.deepEqual(await sidebar.read(), { ...status("valid"), balance: { amount: -1, scope, currency: "USD" } });
    sidebar.advance(1000);
  }

  for (const response of [
    { ...wallet, unit: "CNY" }, { ...wallet, isValid: false }, { ...wallet, code: 500 },
    { ...wallet, balance: 9 }, { ...wallet, subscription: subscription.subscription },
    { ...subscription, remaining: "-1" }, { ...subscription, remaining: 11 },
    { ...subscription, subscription: {} }, { ...quota, status: "expired" },
    { ...quota, quota: { ...quota.quota, remaining: 9 } },
    { ...quota, quota: undefined, rate_limits: [{ remaining: 3 }] },
  ]) {
    payload = response;
    assert.deepEqual(await sidebar.read(), status("valid"));
    sidebar.advance(1000);
  }

  payload = wallet;
  balanceCode = 503;
  assert.deepEqual(await sidebar.read(), status("valid"));
  sidebar.advance(1000);
  balanceCode = 200;
  await setPrivacy(true);
  assert.deepEqual(await sidebar.read(), { ...status("valid"), hidden: true });

  modelCode = 401;
  sidebar.replaceConnection();
  const checksBefore = requests.length;
  assert.deepEqual(await sidebar.read(), { ...status("invalid"), hidden: true });
  assert.deepEqual(requests.slice(checksBefore).map(({ url }) => url), ["/v1/models"]);
  modelCode = 403;
  for (const [code, keyStatus] of [["SUBSCRIPTION_NOT_FOUND", "unknown"], ["API_KEY_EXPIRED", "invalid"]]) {
    modelError = code;
    sidebar.replaceConnection();
    const before = requests.length;
    assert.deepEqual(await sidebar.read(), { ...status(keyStatus), hidden: true });
    assert.deepEqual(requests.slice(before).map(({ url }) => url), ["/v1/models"]);
  }
  modelCode = 200;
  sidebar.replaceConnection();
  assert.deepEqual(await sidebar.read(), { ...status("valid"), hidden: true });
});

test("Sub2API billing refusals still show the same-origin balance and leave the key unverified", async t => {
  const { client, requests, setPrivacy, wire } = await fixture(t);
  const sidebar = client({ balanceFormat: "sub2ApiUsage" });
  const emptyWallet = { mode: "unrestricted", isValid: true, unit: "USD", balance: 0, remaining: 0 };
  const exhaustedKey = {
    mode: "quota_limited", isValid: true, status: "quota_exhausted", unit: "USD", remaining: 0,
    quota: { limit: 10, remaining: 0, unit: "USD" },
  };
  let modelStatus, modelCode, usage, usageStatus = 200;
  wire.respond = (req, res) => {
    if (req.url === "/v1/models") json(res, { code: modelCode }, modelStatus);
    else json(res, usage, usageStatus);
  };
  for (const [httpStatus, code, response, scope] of [
    [403, "INSUFFICIENT_BALANCE", emptyWallet, "wallet"],
    [429, "API_KEY_QUOTA_EXHAUSTED", exhaustedKey, "keyBudget"],
  ]) {
    [modelStatus, modelCode, usage] = [httpStatus, code, response];
    await setPrivacy(false);
    sidebar.replaceConnection();
    const before = requests.length;
    assert.deepEqual(await sidebar.read(), { ...status("unknown"), balance: { amount: 0, scope, currency: "USD" } });
    assert.deepEqual(requests.slice(before).map(({ url }) => url), ["/v1/models", "/balance"]);
    await setPrivacy(true);
    sidebar.connected(false);
    assert.deepEqual(await sidebar.read(), { ...unavailable, reason: "backend" });
    sidebar.connected(true);
    sidebar.replaceConnection();
    assert.deepEqual(await sidebar.read(), { ...status("unknown"), hidden: true });
  }

  await setPrivacy(false);
  usageStatus = 503;
  sidebar.replaceConnection();
  assert.deepEqual(await sidebar.read(), status("unknown"));
  usageStatus = 200;
  for (const [httpStatus, code] of [
    [403, "SUBSCRIPTION_NOT_FOUND"], [429, "RATE_LIMIT_EXCEEDED"],
    [403, "API_KEY_QUOTA_EXHAUSTED"], [429, "INSUFFICIENT_BALANCE"],
  ]) {
    [modelStatus, modelCode] = [httpStatus, code];
    sidebar.replaceConnection();
    const before = requests.length;
    assert.deepEqual(await sidebar.read(), status("unknown"));
    assert.deepEqual(requests.slice(before).map(({ url }) => url), ["/v1/models"]);
  }
});

test("Sub2API never sends a key to a separate balance origin after a billing refusal", async t => {
  const { client, requests, separateRequests, wire } = await fixture(t, { separateBalanceOrigin: true });
  const sidebar = client({ balanceFormat: "sub2ApiUsage", allowModelKeyOnBalanceOrigin: true });
  for (const [httpStatus, code] of [[403, "INSUFFICIENT_BALANCE"], [429, "API_KEY_QUOTA_EXHAUSTED"]]) {
    wire.respond = (_req, res) => json(res, { code }, httpStatus);
    sidebar.replaceConnection();
    assert.deepEqual(await sidebar.read(), status("unknown"));
  }
  assert.deepEqual(requests.map(({ url }) => url), ["/v1/models", "/v1/models"]);
  assert.deepEqual(separateRequests, []);
});

test("New API converts explicitly scoped raw quotas after independent key validation", async t => {
  const { client, requests, setPrivacy, wire } = await fixture(t);
  const format = (scope, currency, quotaUnitsPerCurrencyUnit) => ({
    newApiTokenUsage: { scope, currency, quotaUnitsPerCurrencyUnit },
  });
  assert.throws(() => client({ balanceFormat: "newApiTokenUsage" }));
  assert.throws(() => client({ balanceFormat: format("wallet", "CNY", 0) }));
  const wallet = client({ balanceFormat: format("wallet", "CNY", 100_000) });
  const key = client({ balanceFormat: format("keyBudget", "USD", 500_000) });
  const raw = {
    object: "token_usage", name: firstKey,
    total_granted: 2_500_000, total_used: 500_000, total_available: 2_000_000,
    unlimited_quota: false, expires_at: 0,
    user_quota: { total_available: 885_000, total_used: 175_000 },
  };
  let payload = { code: true, data: raw };
  let modelsCode = 200;
  let balanceCode = 200;
  wire.respond = (req, res) => {
    if (req.url === "/v1/models") {
      json(res, modelsCode === 200 ? { data: [{ id: "synthetic-model" }] } : { error: "rejected" }, modelsCode);
    } else {
      json(res, payload, balanceCode);
    }
  };
  const walletAmount = { ...status("valid"), balance: { amount: 8.85, scope: "wallet", currency: "CNY" } };
  assert.deepEqual(await wallet.read(), walletAmount);
  assert.deepEqual(await key.read(), {
    ...status("valid"), balance: { amount: 4, scope: "keyBudget", currency: "USD" },
  });
  assert.deepEqual(requests.map(({ url }) => url), ["/v1/models", "/balance", "/v1/models", "/balance"]);

  payload = { code: true, data: { ...raw, user_quota: { ...raw.user_quota, total_available: -1 } } };
  wallet.advance(1000);
  assert.deepEqual(await wallet.read(), {
    ...status("valid"), balance: { amount: -0.00001, scope: "wallet", currency: "CNY" },
  });

  for (const data of [
    { ...raw, user_quota: undefined },
    { ...raw, user_quota: { ...raw.user_quota, total_available: "885000" } },
    { ...raw, user_quota: { ...raw.user_quota, total_available: -1.5 } },
    { ...raw, user_quota: { ...raw.user_quota, total_available: 2 ** 53 } },
    { ...raw, expires_at: 1 },
    { ...raw, object: "credit_summary" },
  ]) {
    payload = { code: true, data };
    wallet.advance(1000);
    assert.deepEqual(await wallet.read(), status("valid"));
  }
  payload = { code: false, data: raw };
  wallet.advance(1000);
  assert.deepEqual(await wallet.read(), status("valid"));

  for (const data of [{ ...raw, unlimited_quota: true }, { ...raw, total_granted: 2_000_000 }]) {
    payload = { code: true, data };
    key.advance(1000);
    assert.deepEqual(await key.read(), status("valid"));
  }
  payload = { code: true, data: { ...raw, unlimited_quota: true } };
  wallet.advance(1000);
  assert.deepEqual(await wallet.read(), walletAmount);

  modelsCode = 401;
  wallet.replaceConnection();
  assert.deepEqual(await wallet.read(), status("unknown"), "exhausted keys can still read account quota");
  assert.deepEqual(requests.slice(-2).map(({ url }) => url), ["/v1/models", "/balance"]);
  balanceCode = 401;
  wallet.replaceConnection();
  assert.deepEqual(await wallet.read(), status("invalid"), "both same-origin endpoints rejected the key");
  assert.deepEqual(requests.slice(-2).map(({ url }) => url), ["/v1/models", "/balance"]);

  modelsCode = 403;
  const before = requests.length;
  wallet.replaceConnection();
  assert.deepEqual(await wallet.read(), status("unknown"), "a group or IP restriction leaves key status unknown");
  assert.deepEqual(requests.slice(before).map(({ url }) => url), ["/v1/models"]);

  modelsCode = 200;
  balanceCode = 503;
  wallet.replaceConnection();
  assert.deepEqual(await wallet.read(), status("valid"));
  balanceCode = 200;
  await setPrivacy(true);
  wallet.replaceConnection();
  assert.deepEqual(await wallet.read(), { ...status("valid"), hidden: true });
  await setPrivacy(false);
  wallet.replaceConnection();
  assert.deepEqual(await wallet.read(), walletAmount);
});

test("New API never sends a rejected model key to a separate quota origin for confirmation", async t => {
  const { client, requests, separateRequests, wire } = await fixture(t, { separateBalanceOrigin: true });
  const sidebar = client({
    balanceFormat: { newApiTokenUsage: { scope: "wallet", currency: "CNY", quotaUnitsPerCurrencyUnit: 100_000 } },
    allowModelKeyOnBalanceOrigin: true,
  });
  wire.respond = (_, res) => json(res, {}, 401);
  assert.deepEqual(await sidebar.read(), status("unknown"));
  assert.deepEqual(requests.map(({ url }) => url), ["/v1/models"]);
  assert.deepEqual(separateRequests, []);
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
    assert.deepEqual(await sidebar.read(), { ...unavailable, reason: "unrecognized-route" });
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

test("the brand website opens via a trusted frame with no account or balance probes", async t => {
  const { client, requests, opened } = await fixture(t);
  const website = "https://brand.example.test/";
  const sidebar = client({ validationOnly: true, webActions: [
    { id: "website", label: "品牌官网", url: website },
    { id: "homepage", label: "密钥帮助", url: "https://account.example.test/help" },
  ] });
  assert.equal(await sidebar.read("open-link", "homepage"), false);
  assert.equal(await sidebar.read("open-link", "website"), true);
  sidebar.frame.url = "https://other.example.test/";
  assert.deepEqual(await sidebar.read("open-link", "website"), unavailable);
  assert.deepEqual(opened, [website]);
  assert.equal(requests.length, 0);
});

test("native web actions keep L1 available and require fresh same-route evidence to open the homepage", async t => {
  const { client, requests, opened, wire } = await fixture(t);
  const homepage = "https://account.example.test/";
  const balanceUrl = homepage + "balance";
  const sidebar = client({
    balanceFormat: "sub2ApiUsage",
    webActions: [
      { id: "homepage", label: "访问官网", url: homepage },
      { id: "balance", label: "查看余额", url: balanceUrl },
    ],
  });
  let modelStatus = 503;
  wire.respond = (req, res) => {
    if (req.url === "/v1/models") {
      json(res, modelStatus === 401 ? { code: "INVALID_API_KEY" } : { data: [{ id: "fixture-model" }] }, modelStatus);
    }
    else json(res, {}, 404);
  };
  assert.equal(await sidebar.read("open-link", "homepage"), false);
  assert.deepEqual(await sidebar.read(), status("unknown"));
  sidebar.connected(false);
  assert.equal(await sidebar.read("open-link", "balance"), true);
  assert.equal(await sidebar.read("open-link", "https://other.example.test/"), false);
  assert.deepEqual(opened, [balanceUrl]);
  assert.deepEqual(requests.map(({ url }) => url), ["/v1/models"]);
  sidebar.frame.url = "https://other.example.test/";
  assert.deepEqual(await sidebar.read("open-link", "balance"), unavailable);
  sidebar.frame.url = "app://-/index.html";
  sidebar.connected(true);
  sidebar.replaceConnection();

  modelStatus = 401;
  assert.deepEqual(await sidebar.read(), { ...status("invalid"), homepageAvailable: true });
  assert.deepEqual(await sidebar.read("display"), { active: true, hidden: false });
  const beforeClick = requests.length;
  assert.equal(await sidebar.read("open-link", "homepage"), true);
  assert.deepEqual(requests.slice(beforeClick).map(({ url }) => url), ["/v1/models"]);
  assert.deepEqual(opened, [balanceUrl, homepage]);

  modelStatus = 200;
  assert.equal(await sidebar.read("open-link", "homepage"), false);
  assert.deepEqual(await sidebar.read("display"), { active: false, hidden: true });
  assert.deepEqual(await sidebar.read(), status("valid"));
  assert.deepEqual(opened, [balanceUrl, homepage]);

  sidebar.provider.experimental_bearer_token = null;
  assert.deepEqual(await sidebar.read(), { ...status("missing"), hidden: true, homepageAvailable: true });
  sidebar.provider.experimental_bearer_token = secondKey;
  const afterKeyChange = requests.length;
  assert.equal(await sidebar.read("open-link", "homepage"), false);
  assert.equal(requests.length, afterKeyChange);
  assert.deepEqual(await sidebar.read("display"), { active: false, hidden: true });
  assert.deepEqual(opened, [balanceUrl, homepage]);
});

test("a displayed amount expires with privacy changes, reconnection and key changes without another provider request", async t => {
  const { client, requests, setPrivacy } = await fixture(t);
  const sidebar = client();
  assert.deepEqual(await sidebar.read(), status("valid", 42));
  assert.deepEqual(await sidebar.read("display"), { active: true, hidden: false });
  await setPrivacy(true);
  assert.deepEqual(await sidebar.read("display"), { active: true, hidden: true });
  assert.equal(requests.length, 1);
  sidebar.connected(false);
  assert.deepEqual(await sidebar.read("display"), { active: false, hidden: true });
  sidebar.connected(true);
  sidebar.replaceConnection();
  assert.deepEqual(await sidebar.read("display"), { active: false, hidden: true });
  assert.equal(requests.length, 1);
  await setPrivacy(false);
  assert.deepEqual(await sidebar.read(), status("valid", 42));
  sidebar.provider.experimental_bearer_token = secondKey;
  assert.deepEqual(await sidebar.read("display"), { active: false, hidden: true });
  assert.equal(requests.length, 2);
});

const validationCases = [
  [undefined, { authorization: "Bearer " + firstKey }],
  ["openai", { authorization: "Bearer " + firstKey }],
  ["anthropic", { "x-api-key": firstKey, "anthropic-version": "2023-06-01" }],
  ["anthropic-bearer", { authorization: "Bearer " + firstKey, "anthropic-version": "2023-06-01" }],
  ["gemini", { "x-goog-api-key": firstKey }],
];
function validationHeaders(headers) {
  const allowed = ["authorization", "x-api-key", "x-goog-api-key", "anthropic-version"];
  return Object.fromEntries(Object.entries(headers).map(([k,v]) => [k.toLowerCase(),v]).filter(([k]) => allowed.includes(k)));
}
const validationPayload = protocol => protocol === "gemini"
  ? { models: [{ name: "models/gemini-5", inputTokenLimit: 32768 }] }
  : { data: [{ id: "gemini-5" }] };

test("validation-only and homepage rechecks send the single declared authentication to the compiled URL", async t => {
  const { client, requests, opened, wire } = await fixture(t);
  const homepage = "https://account.example.test/";
  for (const [validationProtocol, expected] of validationCases) {
    const sidebar = client({ validationOnly: true, validationProtocol,
      webActions: [{ id: "homepage", label: "访问官网", url: homepage }] });
    const seen = [];
    const start = requests.length;
    wire.respond = (req,res) => {
      seen.push(validationHeaders(req.headers));
      if (seen.length === 1) json(res, validationPayload(validationProtocol));
      else json(res, invalidApiKey, 401);
    };
    assert.deepEqual(await sidebar.read(), status("valid"));
    sidebar.advance(60_000);
    assert.deepEqual(await sidebar.read(), { ...status("invalid"), homepageAvailable: true });
    assert.equal(await sidebar.read("open-link", "homepage"), true);
    assert.deepEqual(seen, [expected, expected, expected]);
    assert.deepEqual(requests.slice(start).map(r=>[r.method,r.url]), Array(3).fill(["GET","/v1/models"]));
  }
  assert.deepEqual(opened, Array(validationCases.length).fill(homepage));
  const count = requests.length;
  assert.deepEqual(await client({ validationOnly:true, validationProtocol:"unknown" }).read(), status("unknown"));
  assert.equal(requests.length,count);
});

test("discovery authenticates the model endpoint independently from all three desktop wire protocols", async () => {
  const { createModelDiscovery, createModelRouter } = require("../crates/adapters/shared/portal-main-helpers.cjs");
  const origin = "https://synthetic.example", endpoint = origin + "/v1/models";
  for (const [validationProtocol, expected] of validationCases) {
    for (const protocol of ["responses","messages","openai","genai"]) {
      const calls = [];
      const discover = createModelDiscovery(require, async (url, init) => {
        calls.push([url,validationHeaders(init.headers)]);
        return Response.json(validationPayload(validationProtocol));
      }, endpoint, validationProtocol);
      const rows = await discover(origin, firstKey, protocol);
      assert.deepEqual(calls, [[endpoint,expected]]);
      assert.deepEqual(rows.map(r=>r.id), ["gemini-5"]);
      if (validationProtocol === "gemini") assert.equal(rows[0].context,32768);
      assert.equal(JSON.stringify(rows).includes(firstKey),false);
    }
    for (const [client, protocol] of [["codex","responses"],["claude","messages"],["antigravity","genai"]]) {
      const calls = [];
      const router = createModelRouter(require, client, null, async (url, init) => {
        calls.push([url,validationHeaders(init.headers)]);
        return Response.json(validationPayload(validationProtocol));
      }, { url:endpoint, validationProtocol });
      const route = {baseUrl:origin, token:firstKey, protocol};
      const catalog = await router.active(route);
      assert.deepEqual([...catalog.routes.keys()], ["gemini-5"]);
      assert.deepEqual(calls, [[endpoint,expected]]);
    }
  }
  for (const validationProtocol of ["gemini","unknown"]) {
    let count = 0;
    const discover = createModelDiscovery(require, async () => {
      ++count;
      return Response.json(validationPayload("openai"));
    }, endpoint, validationProtocol);
    assert.equal((await discover(origin,firstKey,"responses")).length,0);
    assert.equal(count,validationProtocol === "gemini" ? 1 : 0);
  }
});

test("a separate balance contract never inherits the authentication of the validation endpoint", async t => {
  const { client, wire } = await fixture(t);
  for (const [validationProtocol, expected] of validationCases) {
    const seen = [];
    wire.respond = (req,res) => {
      seen.push([req.url,validationHeaders(req.headers)]);
      if (req.url === "/balance") json(res, invalidApiKey, 401);
      else json(res, validationPayload(validationProtocol));
    };
    assert.deepEqual(await client({validationProtocol}).read(), status("valid"));
    assert.deepEqual(seen, [
      ["/balance", {authorization:"Bearer " + firstKey}],
      ["/v1/models", expected],
    ]);
  }
});

test("validation-only sidebars use one scoped endpoint and discard stale route evidence", async t => {
  const { client, requests, opened, setPrivacy, wire } = await fixture(t);
  const portal = "https://account.example.test/";
  const sidebar = client({ validationOnly: true, webActions: [
    { id: "balance", label: "查看网页余额", url: portal + "balance" },
    { id: "homepage", label: "访问官网", url: portal },
  ] });
  assert.throws(() => client({ validationOnly: true, balanceFormat: "usdKeyBudget" }));
  assert.throws(() => client({ validationOnly: true, allowModelKeyOnBalanceOrigin: true }));
  assert.equal(await sidebar.read("open-link", "balance"), true);
  assert.deepEqual(opened, [portal + "balance"]);
  assert.equal(requests.length, 0);

  const models = { data: [{ id: "synthetic-model" }], balance: 42, currency: "CNY" };
  wire.respond = (_, res) => json(res, models);
  assert.deepEqual(await sidebar.read(), status("valid"));
  await setPrivacy(true);
  assert.deepEqual(await sidebar.read(), { ...status("valid"), hidden: true });
  assert.equal(requests.length, 1);
  sidebar.advance(60_000);
  wire.respond = (_, res) => res.destroy();
  assert.deepEqual(await sidebar.read(), { ...status("unknown"), hidden: true });
  sidebar.connected(false);
  assert.deepEqual(await sidebar.read(), { ...unavailable, reason: "backend" });
  sidebar.connected(true);
  wire.respond = (_, res) => json(res, models);
  assert.deepEqual(await sidebar.read(), { ...status("valid"), hidden: true });
  assert.equal(requests.length, 3);

  sidebar.advance(60_000);
  wire.respond = (_, res) => {
    sidebar.provider.experimental_bearer_token = secondKey;
    json(res, invalidApiKey, 401);
  };
  assert.deepEqual(await sidebar.read(), unavailable);
  assert.equal(await sidebar.read("open-link", "homepage"), false);
  wire.respond = (_, res) => json(res, models);
  assert.deepEqual(await sidebar.read(), { ...status("valid"), hidden: true });
  assert.deepEqual(requests.map(({ method, url, auth }) => [method, url, auth]), [
    ...Array.from({length:4}, () => ["GET", "/v1/models", "Bearer " + firstKey]),
    ["GET", "/v1/models", "Bearer " + secondKey],
  ]);
});

test("native homepage requires typed credential rejection even when L2 is unavailable", async t => {
  const { client, requests, wire, opened } = await fixture(t);
  const homepage = "https://account.example.test/";
  for (const validationOnly of [true, false]) {
    const sidebar = client({ validationOnly, webActions: [{ id: "homepage", label: "访问官网", url: homepage }] });
    const respond = (code, body) => {
      wire.respond = (req, res) => req.url === "/balance" ? json(res, {}, 404) : json(res, body, code);
    };
    for (const [code, body] of [
      [401, { error: { message: "invalid token or exhausted quota" } }],
      [403, { code: "INSUFFICIENT_BALANCE" }],
      [403, { code: "GROUP_DISABLED" }],
      [429, { code: "API_KEY_QUOTA_EXHAUSTED" }],
      [401, { code: 403, ...invalidApiKey }],
    ]) {
      sidebar.replaceConnection();
      respond(code, body);
      assert.deepEqual(await sidebar.read(), status("unknown"));
      assert.equal(await sidebar.read("open-link", "homepage"), false);
    }

    for (const [code, body] of [
      [401, invalidApiKey], [401, { code: "INVALID_API_KEY" }],
      [401, { code: "API_KEY_DISABLED" }], [403, { code: "API_KEY_EXPIRED" }],
    ]) {
      sidebar.replaceConnection();
      respond(code, body);
      assert.deepEqual(await sidebar.read(), { ...status("invalid"), homepageAvailable: true });
    }
    const prior = requests.length;
    respond(200, { data: [{ id: "synthetic-model" }] });
    assert.equal(await sidebar.read("open-link", "homepage"), false);
    assert.deepEqual(requests.slice(prior).map(req => req.url), ["/v1/models"]);
    assert.deepEqual(await sidebar.read("display"), { active: false, hidden: true });
    assert.deepEqual(await sidebar.read(), status("valid"));
  }
  assert.deepEqual(opened, []);
});

test("one window's fresh key status revokes older homepage and balance displays in other windows", async t => {
  const { client, wire, requests, opened } = await fixture(t);
  const sidebar = client({ validationOnly: true, webActions: [
    { id: "homepage", label: "访问官网", url: "https://account.example.test/" },
  ] });
  const peer = sidebar.openWindow();
  const valid = (_, res) => json(res, { data: [{ id: "synthetic-model" }] });
  const invalid = (_, res) => json(res, invalidApiKey, 401);
  const cleared = { active: false, hidden: true };

  wire.respond = invalid;
  assert.equal((await sidebar.read()).homepageAvailable, true);
  assert.equal((await peer.read()).homepageAvailable, true);
  assert.deepEqual(await peer.read("display"), { active: true, hidden: false });
  sidebar.advance(60_000);
  wire.respond = valid;
  assert.deepEqual(await sidebar.read(), status("valid"));
  const refreshRequests = requests.length;
  assert.deepEqual(await peer.read("display"), cleared);
  assert.equal(await peer.read("open-link", "homepage"), false);
  assert.equal(requests.length, refreshRequests);

  sidebar.advance(60_000);
  wire.respond = invalid;
  assert.equal((await sidebar.read()).homepageAvailable, true);
  assert.equal((await peer.read()).homepageAvailable, true);
  wire.respond = valid;
  const beforeClick = requests.length;
  assert.equal(await sidebar.read("open-link", "homepage"), false);
  assert.deepEqual(await peer.read("display"), cleared);
  assert.equal(await peer.read("open-link", "homepage"), false);
  assert.equal(requests.length, beforeClick + 1);
  assert.deepEqual(opened, []);

  const balanceSidebar = client();
  const other = balanceSidebar.openWindow();
  wire.respond = (_, res) => json(res, { balance: 42, currency: "CNY" });
  assert.deepEqual(await balanceSidebar.read(), status("valid", 42));
  assert.deepEqual(await balanceSidebar.read("display"), { active: true, hidden: false });
  balanceSidebar.advance(1000);
  wire.respond = (req, res) => req.url === "/balance" ? json(res, {}, 404) : invalid(req, res);
  assert.deepEqual(await other.read(), status("invalid"));
  const otherRequests = requests.length;
  assert.deepEqual(await balanceSidebar.read("display"), cleared);
  assert.equal(requests.length, otherRequests);
});

test("native New API homepage rechecks both same-origin endpoints before opening", async t => {
  const { client, requests, opened, wire } = await fixture(t);
  const sidebar = client({
    balanceFormat: { newApiTokenUsage: { scope: "wallet", currency: "CNY", quotaUnitsPerCurrencyUnit: 1000 } },
    webActions: [{ id: "homepage", label: "访问官网", url: "https://account.example.test/" }],
  });
  let usageStatus = 401;
  wire.respond = (req, res) => json(res, {}, req.url === "/v1/models" ? 401 : usageStatus);
  assert.deepEqual(await sidebar.read(), { ...status("invalid"), homepageAvailable: true });
  assert.equal(await sidebar.read("open-link", "homepage"), true);
  assert.equal(opened.length, 1);
  usageStatus = 200;
  assert.equal(await sidebar.read("open-link", "homepage"), false);
  assert.deepEqual(requests.map(({ url }) => url),
    ["/v1/models", "/balance", "/v1/models", "/balance", "/v1/models", "/balance"]);
  assert.equal(opened.length, 1);
  assert.deepEqual(await sidebar.read("display"), { active: false, hidden: true });
});

test("CNY usage accepts valid signed remaining balances and masks them in privacy mode", async t => {
  const {client,wire,setPrivacy} = await fixture(t);
  const sidebar = client({balanceFormat:"cnyUsage"});
  const valid = {unit:"CNY",isValid:true,remaining:12.34};
  let body = valid;
  wire.respond = (req,res) => json(res,req.url === "/v1/models" ? {data:[{id:"demo"}]} : body);
  for (const amount of [0,12.34,-1]) {
    body = {...valid,remaining:amount};
    assert.deepEqual(await sidebar.read(),{...status("valid"),balance:{amount,scope:"accountAvailable",currency:"CNY"}});
    sidebar.advance(1000);
  }
  for (const bad of [{unit:"USD"},{isValid:false},{remaining:null},{remaining:"123"},{error:{message:firstKey}}]) {
    body = {...valid,...bad};
    const reply = await sidebar.read();
    assert.equal(reply.balance,undefined);
    assert.ok(!JSON.stringify(reply).includes(firstKey));
    sidebar.advance(1000);
  }
  body = valid;
  await setPrivacy(true);
  assert.equal((await sidebar.read()).balance,undefined);
});
