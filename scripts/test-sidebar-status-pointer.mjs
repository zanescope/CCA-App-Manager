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
    fitBeforeChange() {
      frame.style.height = "1000px";
      const doc = frame.contentDocument;
      const margin = parseFloat(frame.contentWindow.getComputedStyle(doc.body).marginBottom);
      const contentHeight = Math.ceil(doc.body.getBoundingClientRect().bottom + margin);
      frame.style.height = (contentHeight + 1) + "px";
    },
    overflowing() {
      const root = frame.contentDocument.documentElement;
      return root.scrollHeight > root.clientHeight;
    },
    statusLines() {
      const range = frame.contentDocument.createRange();
      range.selectNodeContents(qa.button("account-status"));
      return new Set(Array.from(range.getClientRects(), (part) => part.y)).size;
    },
    reply(intent, account) {
      const id = reads.get(intent);
      if (id === undefined) throw new Error("No pending " + intent);
      reads.delete(intent);
      // The view already registered its listener. Finish after it handles this
      // specific reply, including when the view deliberately ignores a stale ID.
      return new Promise((resolve) => {
        const panel = frame.contentWindow;
        function received(event) {
          if (event.data?.id !== id) return;
          panel.removeEventListener("message", received);
          resolve();
        }
        panel.addEventListener("message", received);
        respond(id, { _meta: {
          "cca/portalAccount": account, "cca/portalSession": "pointer-test", "cca/statusPageViaTool": true,
        } });
      });
    },
    rect(id) {
      const box = qa.button(id).getBoundingClientRect();
      const outer = frame.getBoundingClientRect();
      return { x: outer.x + box.x, y: outer.y + box.y, width: box.width, height: box.height };
    },
    hit(x, y) {
      const outer = frame.getBoundingClientRect();
      const element = frame.contentDocument.elementFromPoint(x - outer.x, y - outer.y);
      return element?.id || element?.tagName;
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
      const receipt = { open_codex_official_preview: "cca/officialPreview",
        open_codex_saved_provider_preview: "cca/savedProviderPreview", open_codex_status_page: "cca/statusPage" }[params.name];
      respond(id, { _meta: { [receipt]: "dispatched" } });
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
    { width: 180, refocus: true, mode: "live", target: "official-preview" },
    { width: 210, refocus: true, mode: "invalidKey", target: "official-preview" },
  ];
  if (view.includes('id="saved-provider-preview"')) {
    cases.push({ width: 180, refocus: true, mode: "live", target: "saved-provider-preview" },
      { width: 210, refocus: true, mode: "invalidKey", target: "saved-provider-preview" });
  }

  async function clickAcrossReplies(id, transition, pressNearEdge = false) {
    await ev("qa.button(" + JSON.stringify(id) + ").scrollIntoView({block: 'nearest'})");
    const rect = "qa.rect(" + JSON.stringify(id) + ")";
    const before = await ev(rect);
    const middle = before.x + before.width / 2, rightEdge = before.x + before.width - 2;
    const position = { x: pressNearEdge ? rightEdge : middle, y: before.y + before.height / 2 };
    const hitTargets = `[qa.hit(${middle},${position.y}), qa.hit(${rightEdge},${position.y})]`;
    assert.deepEqual(await ev(hitTargets), [id, id]);
    const count = await ev("qa.launched.length");
    await ev("qa.trace.length = 0");
    const mouse = (type) => send("Input.dispatchMouseEvent", { type, ...position, button: "left", clickCount: 1 });
    await mouse("mousePressed");
    const changes = [];
    async function assertStable(phase) {
      const after = await ev(rect);
      const hits = await ev(hitTargets);
      if (Object.keys(before).some(key => before[key] !== after[key]) || hits.some(hit => hit !== id)) {
        changes.push({ phase, before, after, centerAndEdge: hits });
      }
    }
    await transition(assertStable);
    await assertStable("press and release");
    await mouse("mouseReleased");
    const trace = await ev("qa.trace");
    assert.deepEqual(changes, [], id + " changed under the pointer; events: " + JSON.stringify(trace));
    await wait("qa.launched.length > " + count);
    assert.deepEqual(trace, ["pointerdown", "pointerup", "click"].map((type) => [type, id, true]));
    const tool = { "official-preview": "open_codex_official_preview",
      "saved-provider-preview": "open_codex_saved_provider_preview" }[id] ?? "open_codex_status_page";
    assert.deepEqual(await ev("qa.launched.slice(" + count + ")"), [["tools/call", { name: tool, arguments: {} }]]);
  }

  // Check the actual text, not just the visibility of the focus control.
  // Delay one account response across a blur, then start a new privacy lease.
  await ev("(" + mountHost.toString() + ")(" + JSON.stringify(view) + ",320)");
  await wait("qa.ready && !qa.button('account-focus').hidden");
  const concealed = "qa.button('account-status').textContent === '可打开本机窗口查看账户状态。'" +
    " && qa.button('account-home').hidden && qa.button('account-refresh').hidden";
  const focusAndRead = async () => {
    await ev("qa.focusPanel()");
    await wait("qa.hasRead('privacy')");
    await reply("privacy", privacy);
    await wait("qa.hasRead('read')");
  };
  const balance = { mode: "live", hidden: false, balanceCny: 1234.56, lowBalance: true };
  await focusAndRead();
  await reply("read", balance);
  await wait("qa.hasRead('privacy')");
  assert.equal(await ev("qa.button('account-status').textContent.includes('1,234.56')"), false);
  await reply("privacy", privacy);
  await wait("qa.button('account-status').textContent.includes('1,234.56')");
  await ev("qa.blurPanel()");
  assert.equal(await ev(concealed), true);
  await focusAndRead();
  await ev("qa.blurPanel()");
  await reply("read", balance);
  assert.equal(await ev(concealed), true);
  await focusAndRead();
  await reply("read", balance);
  await wait("qa.hasRead('privacy')");
  await reply("privacy", { hidden: true });
  await wait("qa.hasRead('read')");
  await reply("read", balance);
  await wait("qa.button('account-status').textContent.includes('已隐藏余额')");
  assert.deepEqual(await ev("qa.launched"), []);
  console.log("PASS Codex sidebar blur, delayed reply, refocus and privacy change");

  for (const { width, refocus, mode, target = "account-open" } of cases) {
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
    assert.deepEqual(await ev("qa.launched"), []);
    if (mode === "invalidKey") {
      // Exercise an actual scrollbar transition even if the publisher's labels grow.
      await ev("qa.fitBeforeChange()");
      assert.equal(await ev("qa.overflowing()"), false);
    }
    await clickAcrossReplies(target, async (assertStable) => {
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
        assert.equal(await ev("qa.overflowing()"), true);
      }
    }, mode === "invalidKey");
    if (target.endsWith("-preview")) {
      await wait("qa.button('status').textContent.includes('本机窗口查看变更并确认')");
      await ev("qa.button(" + JSON.stringify(target) + ").click()");
      assert.equal(await ev("qa.launched.length"), 1, "a synthetic activation must not request another preview");
    }
    if (mode === "invalidKey") {
      await wait("qa.button('status').textContent.includes('已请求打开')");
      await clickAcrossReplies("account-home", async (assertStable) => {
        await wait("qa.hasRead('privacy')");
        await reply("privacy", privacy);
        await assertStable("heartbeat while the conditional homepage is visible");
      });
    }
    console.log("PASS Codex sidebar pointer:", target, width + "px", refocus ? "refocus" : "first focus", mode);
  }
}
