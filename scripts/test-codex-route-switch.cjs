"use strict";
const assert = require("node:assert/strict");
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
    syncCalls: 0, stopCalls: 0, restartCalls: 0, syncError: null };
  const route = () => state.activeProvider ?? (state.from === "Provider" ? "cca_managed" : "openai");
  const local = {
    connection: { proc: { exitCode: 0 } },
    getConnectionState: () => state.connectionState,
    stopProcess: () => { state.stopCalls++; },
    restart: async () => { state.restartCalls++; },
    async sendAppServerRequest(method, params) {
      if (method === "thread/read") {
        return {
          thread: {
            id: params.threadId,
            modelProvider: state.threadProvider,
            status: { type: state.threadActive ? "active" : "idle" },
          },
        };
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
      if (method === "modelProvider/list") return { defaultProviderId: route() };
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
          return JSON.stringify({ value: { hasSavedProvider: true, slot: state.from, recoveryPending: Boolean(state.target) } });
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
  return { invoke, state, event, sentMessages, getReloadCount: () => reloadCount };
}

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
