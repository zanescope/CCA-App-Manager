"use strict";
const assert = require("node:assert/strict");
const { EventEmitter } = require("node:events");
const test = require("node:test");
const path = require("node:path");
const { install } = require("../crates/adapters/codex/src/account_portal/route-switch.cjs");

function fixture(t) {
  const initialHome = process.env.CODEX_HOME;
  const home = path.resolve("isolated-codex-fixture");
  process.env.CODEX_HOME = home;
  t.after(() => {
    if (initialHome === undefined) delete process.env.CODEX_HOME;
    else process.env.CODEX_HOME = initialHome;
  });
  const file = path.join(home, "config.toml");
  const apiKey = "synthetic-save-key";
  const reviewSecret = "internal-confirmation-digest";
  const sentMessages = [];
  let reloadCount = 0;
  const sender = {
    mainFrame: { url: "app://-/index.html" },
    isDestroyed: () => false,
    reload: () => { reloadCount++; },
    send: (channel, payload) => { sentMessages.push({ channel, payload }); },
  };
  const event = { sender, senderFrame: sender.mainFrame };
  const state = { from: "Official", version: "sha256:first", write: "ok", reads: 0,
    writes: 0, staged: 0, recoveries: 0, hidden: true, extraLayers: [], connectionState: "connected",
    mismatchedThreads: 2, totalThreads: 3, threadProvider: "cca_managed", threadActive: false,
    syncCalls: 0, stopCalls: 0, restartCalls: 0, syncError: null, singleWrites: [] };
  const route = () => state.activeProvider ?? (state.from === "Provider" ? "cca_managed" : "openai");
  const local = {
    connection: { proc: { exitCode: 0 } },
    getConnectionState: () => state.connectionState,
    stopProcess: () => { state.stopCalls++; },
    restart: async () => { state.restartCalls++; },
    async sendAppServerRequest(method, params) {
      if (method === "thread/read") {
        assert.equal(params.includeTurns, false);
        if (state.readUnavailable) throw Error("offline");
        return {
          thread: {
            id: state.otherId ?? params.threadId,
            modelProvider: state.threadProvider,
            status: { type: state.threadActive ? "active" : state.threadState ?? "idle" },
          },
        };
      }
      if (method === "thread/loaded/list") {
        return state.pages?.[params.cursor ?? "first"] ?? { data: [], nextCursor: null };
      }
      if (method === "config/read") {
        assert.deepEqual(params, { includeLayers: true });
        state.reads++;
        return {
          config: { model_provider: route() },
          layers: [{ name: { type: "user", file: state.file ?? file, profile: null },
            version: state.version, config: { model_provider: route() } }, ...state.extraLayers],
        };
      }
      if (method === "modelProvider/list") return { defaultProviderId: state.defaultProvider ?? route() };
      assert.equal(method, "config/batchWrite");
      assert.equal(params.filePath, file);
      assert.equal(params.expectedVersion, state.version);
      assert.equal(params.edits[1].value?.experimental_bearer_token, state.target === "Provider" ? apiKey : undefined);
      state.writes++;
      if (state.write === "unapplied") throw Error(apiKey);
      state.activeProvider = params.edits[0].value;
      state.version = "sha256:next";
      if (state.write === "lost") throw Error(apiKey);
    },
  };
  let handler;
  install({
    ipcMain: { handle: (channel, callback) => { assert.equal(channel, "cca:codex-route:switch"); handler = callback; } },
    getLocalConnection: () => state.replacement ?? local,
    trustedWindow: candidate => candidate.senderFrame === candidate.sender.mainFrame,
    privacyHidden: async () => state.hidden,
    policy: { flavor: "fixture", allowCustomEndpoints: false, allowedHosts: ["example.test"] },
    exchange: request => {
      const { operation, ...scope } = JSON.parse(request);
      assert.deepEqual(scope, { home, flavor: "fixture", allowCustomEndpoints: false, allowedHosts: ["example.test"] });
      switch (operation.kind) {
        case "status":
          if (state.statusError) return JSON.stringify({ error: state.statusError });
          return JSON.stringify({ value: { hasSavedProvider: state.hasSavedProvider ?? true, slot: state.from, recoveryPending: Boolean(state.target) } });
        case "preview":
          return JSON.stringify({ value: { from: state.from, to: operation.to,
            providerHost: "example.test", confirmation: reviewSecret, ignored: apiKey } });
        case "prepare":
          assert.equal(operation.confirmation, reviewSecret);
          state.target = operation.to;
          state.staged++;
          return JSON.stringify({ value: { transaction: "connection-fixture", edits: [
            { keyPath: "model_provider", value: state.target === "Provider" ? "cca_managed" : "openai", mergeStrategy: "replace" },
            { keyPath: "model_providers.cca_managed", value: state.target === "Provider"
              ? { experimental_bearer_token: apiKey } : null, mergeStrategy: "replace" },
          ] } });
        case "recover":
          state.recoveries++;
          assert.ok([null, "connection-fixture"].includes(operation.transaction));
          if (state.activeProvider === undefined && state.target) return JSON.stringify({ error: "pending" });
          if (state.activeProvider) {
            state.from = state.target;
            state.target = state.activeProvider = undefined;
          }
          return JSON.stringify({ value: state.from });
        case "historySummary":
          return JSON.stringify({
            value: {
              activeSlot: state.from,
              matchingThreads: state.totalThreads - state.mismatchedThreads,
              mismatchedThreads: state.mismatchedThreads,
              totalThreads: state.totalThreads,
            },
          });
        case "syncThread":
          state.singleWrites.push(operation);
          if (state.syncError) return JSON.stringify({ error: state.syncError });
          state.threadProvider = route();
          state.readUnavailable = state.lostReadback;
          return JSON.stringify({ value: { slot: state.from, migratedDatabases: 1, migratedRollouts: 1 } });
        case "syncHistory":
          state.syncCalls++;
          if (state.syncError) return JSON.stringify({ error: state.syncError });
          state.mismatchedThreads = 0;
          state.threadProvider = state.from === "Provider" ? "cca_managed" : "openai";
          return JSON.stringify({
            value: { slot: state.from, migratedDatabases: 2, migratedRollouts: 2 },
          });
        default: throw Error("unexpected operation");
      }
    },
  });
  const invoke = async (action, id, caller = event) => {
    const result = await handler(caller, action, id);
    assert.doesNotMatch(JSON.stringify(result), /synthetic-save-key|internal-confirmation-digest|connection-fixture/);
    return result;
  };
  return { invoke, state, event, local, sentMessages, getReloadCount: () => reloadCount };
}

test("missing saved gateway preserves a confirmed Provider source only for returning to Official", async t => {
  const { invoke, state } = fixture(t);
  state.hasSavedProvider = false;
  state.from = "Official";
  assert.deepEqual(await invoke("status"), { status: "unconfigured" });
  state.from = "Provider";
  assert.deepEqual(await invoke("status"), { status: "unconfigured", from: "Provider" });
  const preview = await invoke("preview");
  assert.equal(preview.to, "Official");
});

test("native route status keeps read errors distinct from a missing gateway", async t => {
  const { invoke, state } = fixture(t);
  state.statusError = "unavailable";
  assert.deepEqual(await invoke("status"), { status: "unavailable" });
  state.statusError = "pending";
  assert.deepEqual(await invoke("status"), { status: "pending" });
});

test("history sync requires an observable App Server exit even on timeout", async t => {
  const { invoke, state, local, getReloadCount } = fixture(t);
  local.connection.proc = null;
  assert.equal((await invoke("thread-info")).canSyncLive, false);
  assert.deepEqual(await invoke("sync-history"), { status: "unavailable" });
  assert.equal(state.stopCalls, 0);
  const child = local.connection.proc = new EventEmitter();
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const result = invoke("sync-history");
  t.mock.timers.tick(4000);
  assert.deepEqual(await result, { status: "stop-timeout" });
  assert.equal(child.listenerCount("exit") + child.listenerCount("close"), 0);
  assert.equal(state.stopCalls, 1);
  assert.equal(state.restartCalls, 1);
  assert.equal(state.syncCalls, 0);
  assert.equal(getReloadCount(), 0);
  const retry = invoke("sync-history");
  child.emit("exit");
  t.mock.timers.tick(150);
  assert.equal((await retry).status, "synced");
  assert.equal(state.syncCalls, 1);
});

test("an unexpected migration failure does not lose the committed route", async t => {
  const { invoke, state, local } = fixture(t);
  local.stopProcess = () => { throw Error("host unavailable"); };
  const review = await invoke("preview");
  assert.deepEqual(await invoke("confirm-sync", review.id), {
    status: "committed", to: "Provider", syncStatus: "unavailable",
  });
  assert.equal(state.writes, 1);
  assert.equal(state.restartCalls, 1);
  assert.equal(state.syncCalls, 0);
});

test("managed context overrides block preview and invalidate an outstanding route review", async t => {
  const {invoke,state} = fixture(t);
  for (const type of ["sessionFlags","project"]) {
    for (const key of ["model_context_window","model_auto_compact_token_limit"]) {
      state.extraLayers = [];
      const review = await invoke("preview");
      assert.equal(review.status,"preview");
      state.extraLayers = [{name:{type},config:{[key]:500000}}];
      assert.equal((await invoke("confirm",review.id)).status,"stale");
      assert.equal((await invoke("preview")).status,"unavailable");
      assert.equal(state.writes,0);
      assert.equal(state.staged,0);
    }
  }
});

test("native route preview only authorizes one confirmation in its window and version", async t => {
  const { invoke, state, event } = fixture(t);
  const review = await invoke("preview");
  assert.equal(review.status, "preview");
  assert.equal(review.providerHost, null);
  assert.equal(state.writes, 0);
  assert.equal(state.staged, 0);
  assert.equal((await invoke("confirm", review.id, { ...event, senderFrame: {} })).status, "unavailable");
  assert.equal((await invoke("cancel", review.id)).status, "cancelled");
  assert.equal((await invoke("confirm", review.id)).status, "unavailable");
  const next = await invoke("preview");
  state.version = "sha256:external";
  assert.equal((await invoke("confirm", next.id)).status, "stale");
  assert.equal(state.staged, 0);
  state.extraLayers = [{ name: { type: "sessionFlags" }, config: { model_provider: "openai" } }];
  assert.equal((await invoke("preview")).status, "unavailable");
  state.extraLayers = [];
  state.file = path.resolve("other-codex-fixture", "config.toml");
  assert.equal((await invoke("preview")).status, "unavailable");
  assert.equal(state.writes, 0);
});

test("committed App Server write with lost reply reconciles without replaying the RPC", async t => {
  const { invoke, state } = fixture(t);
  state.write = "lost";
  const first = await invoke("preview");
  assert.deepEqual(await invoke("confirm", first.id), { status: "recovered", to: "Provider" });
  assert.equal(state.writes, 1);
  assert.equal(state.staged, 1);
  assert.equal(state.recoveries, 1);
  assert.equal((await invoke("confirm", first.id)).status, "unavailable");
  const back = await invoke("preview");
  state.write = "ok";
  assert.deepEqual(await invoke("confirm", back.id), { status: "committed", to: "Official" });
  assert.equal(state.writes, 2);
});

test("unapplied App Server write stays pending and can be reconciled later", async t => {
  const { invoke, state } = fixture(t);
  state.write = "unapplied";
  const review = await invoke("preview");
  assert.equal((await invoke("confirm", review.id)).status, "pending");
  assert.equal((await invoke("status")).status, "pending");
  assert.equal((await invoke("recover")).status, "pending");
  state.activeProvider = "cca_managed";
  assert.deepEqual(await invoke("recover"), { status: "recovered", to: "Provider" });
  assert.equal(state.writes, 1);
});

test("fork action dispatches Codex native forkThread command only when connected and trusted", async t => {
  const { invoke, state, event, sentMessages } = fixture(t);
  assert.deepEqual(await invoke("fork"), { status: "forked" });
  assert.deepEqual(sentMessages, [{
    channel: "codex_desktop:message-for-view",
    payload: { type: "run-command", id: "forkThread" },
  }]);
  // Reject untrusted window
  assert.deepEqual(await invoke("fork", undefined, { ...event, senderFrame: {} }), { status: "unavailable" });
  // Reject unexpected id argument
  assert.deepEqual(await invoke("fork", "extra-id"), { status: "unavailable" });
  // Reject disconnected App Server
  state.connectionState = "disconnected";
  assert.deepEqual(await invoke("fork"), { status: "unavailable" });
  assert.equal(sentMessages.length, 1);
});

const oldThread = "019a27b1-2f6f-7ae0-b99d-79e3ecb33ab0";
test("provider block migrates only the reviewed thread in either direction without restarting", async t => {
  const { invoke, state, local, event, getReloadCount } = fixture(t);
  delete local.connection; // Desktop RPC proxy has no process handle.
  state.threadState = "notLoaded";
  for (const to of ["Official", "Provider"]) {
    state.from = to;
    const review = await invoke("preview-thread", oldThread);
    assert.equal(review.status, "preview");
    assert.equal(review.to, to);
    assert.notEqual(review.from, to);
    const other = { ...event.sender, mainFrame: { ...event.senderFrame } };
    assert.deepEqual(await invoke("confirm-thread", review.id, { sender: other, senderFrame: other.mainFrame }), { status: "unavailable" });
    assert.deepEqual(await invoke("confirm-thread", review.id), { status: "synced", to });
    assert.deepEqual(state.singleWrites.pop(), { kind: "syncThread", threadId: oldThread, to });
    assert.deepEqual(await invoke("confirm-thread", review.id), { status: "unavailable" });
  }
  assert.equal(state.singleWrites.length + state.writes + state.syncCalls + state.stopCalls + state.restartCalls + getReloadCount(), 0);
});

test("a single-thread review cannot authorize a stale, loaded or unrelated conversation", async t => {
  const { invoke, state, event } = fixture(t);
  state.threadState = "notLoaded";
  assert.deepEqual(await invoke("preview-thread", "../session-abcd"), { status: "unavailable" });
  assert.deepEqual(await invoke("preview-thread", oldThread, { ...event, senderFrame: {} }), { status: "unavailable" });
  const cancel = await invoke("preview-thread", oldThread);
  assert.deepEqual(await invoke("cancel-thread", cancel.id), { status: "cancelled" });
  assert.deepEqual(await invoke("confirm-thread", cancel.id), { status: "unavailable" });
  for (const [key, value, expected] of [
    ["threadProvider", "third-party", "stale"], ["threadProvider", "openai", "stale"],
    ["otherId", "different-thread", "stale"], ["version", "changed", "stale"],
    ["defaultProvider", "cca_managed", "stale"], ["threadState", "idle", "loaded"],
    ["pages", { first: { data: [], nextCursor: "p2" }, p2: { data: [oldThread] } }, "loaded"],
    ["pages", { first: { data: [], nextCursor: "first" } }, "unavailable"],
    ["threadState", "systemError", "unavailable"],
    ["threadActive", true, "loaded"], ["readUnavailable", true, "unavailable"],
    ["target", "Provider", "pending"],
  ]) {
    const { id } = await invoke("preview-thread", oldThread);
    assert.ok(id);
    const prior = state[key];
    state[key] = value;
    assert.deepEqual(await invoke("confirm-thread", id), { status: expected }, key);
    state[key] = prior;
  }
  assert.equal(state.singleWrites.length + state.syncCalls + state.stopCalls + state.restartCalls, 0);
});

test("a native conflict never triggers full sync and uncertain readback never reports success", async t => {
  const { invoke, state } = fixture(t);
  state.threadState = "notLoaded";
  state.syncError = "conflict";
  const ticket = async () => (await invoke("preview-thread", oldThread)).id;
  assert.deepEqual(await invoke("confirm-thread", await ticket()), { status: "stale" });
  state.syncError = null;
  state.lostReadback = true;
  assert.deepEqual(await invoke("confirm-thread", await ticket()), { status: "recheck" });
  assert.equal(state.singleWrites.length, 2);
  assert.equal(state.syncCalls + state.stopCalls + state.restartCalls, 0);
});

test("thread-info reports live conversation route and mismatched count", async t => {
  const { invoke, state, event } = fixture(t);
  const info = await invoke("thread-info", "019a27b1-2f6f-7ae0-b99d-79e3ecb33ab0");
  assert.deepEqual(info, {
    status: "ok",
    activeSlot: "Official",
    mismatchedThreads: 2,
    totalThreads: 3,
    threadProvider: "cca_managed",
    threadSlot: "Provider",
    threadActive: false,
    canSyncLive: true,
  });
  // Reject malformed threadId and untrusted window
  assert.deepEqual(await invoke("thread-info", "../bad"), { status: "unavailable" });
  assert.deepEqual(
    await invoke("thread-info", "019a27b1-2f6f-7ae0-b99d-79e3ecb33ab0", { ...event, senderFrame: {} }),
    { status: "unavailable" }
  );
  // Active turn detection
  state.threadActive = true;
  const activeInfo = await invoke("thread-info", "019a27b1-2f6f-7ae0-b99d-79e3ecb33ab0");
  assert.equal(activeInfo.threadActive, true);
});

test("sync-history and confirm-sync stop App Server, migrate history, restart, and reload", async t => {
  const { invoke, state, getReloadCount } = fixture(t);
  // 1. Standalone sync-history aligns mismatched old sessions
  const synced = await invoke("sync-history");
  assert.deepEqual(synced, { status: "synced", to: "Official", migratedDatabases: 2, migratedRollouts: 2 });
  assert.equal(state.stopCalls, 1);
  assert.equal(state.syncCalls, 1);
  assert.equal(state.restartCalls, 1);
  await new Promise(r => setTimeout(r, 240));
  assert.equal(getReloadCount(), 1);

  // 2. If syncHistory fails with busy, App Server MUST still restart
  state.syncError = "busy";
  assert.deepEqual(await invoke("sync-history"), { status: "busy" });
  assert.equal(state.stopCalls, 2);
  assert.equal(state.restartCalls, 2);
  assert.equal(getReloadCount(), 1);

  // 3. confirm-sync switches route and migrates all old conversations in one action
  state.syncError = null;
  const review = await invoke("preview");
  const committed = await invoke("confirm-sync", review.id);
  assert.deepEqual(committed, {
    status: "committed-synced",
    to: "Provider",
    migratedDatabases: 2,
    migratedRollouts: 2,
  });
  assert.equal(state.writes, 1);
  assert.equal(state.stopCalls, 3);
  assert.equal(state.restartCalls, 3);
  await new Promise(r => setTimeout(r, 240));
  assert.equal(getReloadCount(), 2);
});
