import assert from "node:assert/strict";

// The host controls when each account response arrives between a trusted press
// and release. Neither a provider nor a Windows protocol handler is invoked.
function mountHost(view, width) {
  const outside = document.createElement("button");
  const frame = document.createElement("iframe");
  frame.style.cssText = "display:block;border:0;height:450px";
  frame.style.width = width + "px";
  document.body.replaceChildren(outside, frame);
  outside.textContent = "Host";
  outside.focus();
  const reads = new Map();
  const qa = window.qa = {
    launched: [], trace: [], ready: false,
    button: (id) => frame.contentDocument.getElementById(id),
    hasRead: (intent) => reads.has(intent),
    focusPanel: () => frame.contentWindow.focus(),
    blurPanel: () => outside.focus(),
    statusLines() {
      const range = frame.contentDocument.createRange();
      range.selectNodeContents(qa.button("account-status"));
      return new Set(Array.from(range.getClientRects(), (part) => part.y)).size;
    },
    reply(intent, account) {
      const id = reads.get(intent);
      if (id === undefined) throw new Error("No pending " + intent);
      reads.delete(intent);
      respond(id, { _meta: {
        "cca/portalAccount": account, "cca/portalSession": "pointer-test", "cca/statusPageViaTool": true,
      } });
    },
    rect(id) {
      const box = qa.button(id).getBoundingClientRect();
      const outer = frame.getBoundingClientRect();
      return { x: outer.x + box.x, y: outer.y + box.y, width: box.width, height: box.height };
    },
  };
  function respond(id, result) {
    frame.contentWindow.postMessage({ jsonrpc: "2.0", id, result }, "*");
  }
  window.onmessage = (event) => {
    if (event.source !== frame.contentWindow) return;
    const { id, method, params } = event.data;
    if (method === "ui/initialize") {
      respond(id, { protocolVersion: "2026-01-26", hostCapabilities: { serverTools: {} } });
    } else if (method === "ui/notifications/initialized") {
      for (const type of ["pointerdown", "pointerup", "click"]) {
        frame.contentDocument.addEventListener(type, (e) => {
          qa.trace.push([e.type, e.target.id, e.isTrusted]);
        }, true);
      }
      qa.ready = true;
    } else if (method === "tools/call" && params.name === "read_account_status") {
      reads.set(params.arguments.intent, id);
    } else if (method === "tools/call" || method === "ui/open-link") {
      qa.launched.push([method, params]);
      respond(id, { _meta: { "cca/statusPage": "dispatched" } });
    }
  };
  frame.srcdoc = view;
}

export async function testSidebarStatusPointer({ view, ev, send, waitForCondition }) {
  const wait = (condition) => waitForCondition(() => ev(condition), { label: condition });
  const reply = (intent, account) => ev("qa.reply(" + JSON.stringify(intent) + "," + JSON.stringify(account) + ")");
  const privacy = { hidden: false };
  const cases = [
    { width: 560, refocus: false, mode: "pending" },
    { width: 180, refocus: true, mode: "live" },
    { width: 210, refocus: true, mode: "invalidKey" },
  ];

  async function clickAcrossReplies(id, transition) {
    const rect = "qa.rect(" + JSON.stringify(id) + ")";
    const before = await ev(rect);
    const position = { x: before.x + before.width / 2, y: before.y + before.height / 2 };
    const count = await ev("qa.launched.length");
    await ev("qa.trace.length = 0");
    const mouse = (type) => send("Input.dispatchMouseEvent", { type, ...position, button: "left", clickCount: 1 });
    await mouse("mousePressed");
    const assertStable = async (phase) => assert.deepEqual(await ev(rect), before, id + " moved during " + phase);
    await transition(assertStable);
    await assertStable("press and release");
    await mouse("mouseReleased");
    await wait("qa.launched.length > " + count);
    assert.deepEqual(await ev("qa.trace"), ["pointerdown", "pointerup", "click"].map((type) => [type, id, true]));
    assert.deepEqual(await ev("qa.launched.slice(" + count + ")"), [
      ["tools/call", { name: "open_codex_status_page", arguments: {} }],
    ]);
  }

  for (const { width, refocus, mode } of cases) {
    await ev("(" + mountHost.toString() + ")(" + JSON.stringify(view) + "," + width + ")");
    await wait("qa.ready && !qa.button('account-focus').hidden");
    if (refocus) {
      await ev("qa.focusPanel()");
      await wait("qa.hasRead('privacy')");
      await reply("privacy", privacy);
      await wait("qa.hasRead('read')");
      await reply("read", { mode: "official", hidden: false });
      await wait("qa.button('account-status').textContent.includes('官方订阅')");
      await ev("qa.blurPanel()");
      await wait("!qa.button('account-focus').hidden");
    }
    await clickAcrossReplies("account-open", async (assertStable) => {
      await wait("qa.hasRead('privacy') && qa.button('account-focus').hidden");
      await assertStable("focus before the privacy reply");
      if (mode === "pending") return;
      await reply("privacy", privacy);
      await wait("qa.hasRead('read') && !qa.button('account-refresh').hidden");
      await assertStable("account read in flight");
      if (mode === "live") {
        await reply("read", { mode, hidden: false, balanceCny: 123456.78, lowBalance: true });
        await wait("qa.hasRead('privacy')");
        await reply("privacy", privacy);
        await wait("qa.button('account-status').textContent.includes('余额偏低')");
        assert.ok(await ev("qa.statusLines()") >= 2, "narrow view must exercise a wrapped status");
      } else {
        await reply("read", { mode, hidden: false, homepageAvailable: true });
        await wait("!qa.button('account-home').hidden");
      }
    });
    if (mode === "invalidKey") {
      await wait("qa.button('status').textContent.includes('已请求打开')");
      await clickAcrossReplies("account-home", async (assertStable) => {
        await wait("qa.hasRead('privacy')");
        await reply("privacy", privacy);
        await assertStable("heartbeat while the conditional homepage is visible");
      });
    }
    console.log("PASS Codex sidebar pointer:", width + "px", refocus ? "refocus" : "first focus", mode);
  }
}
