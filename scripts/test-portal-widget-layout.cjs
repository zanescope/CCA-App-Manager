"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const widgetSrc = fs.readFileSync(
  path.join(__dirname, "../crates/adapters/shared/portal-widget.js"),
  "utf8"
);
const claudePreloadSrc = fs.readFileSync(
  path.join(__dirname, "../crates/adapters/claude/src/portal/preload.js"),
  "utf8"
);
const codexPreloadSrc = fs.readFileSync(
  path.join(__dirname, "../crates/adapters/codex/src/account_portal/preload.js"),
  "utf8"
);
const agPreloadSrc = fs.readFileSync(
  path.join(__dirname, "../crates/adapters/antigravity/src/portal/preload.js"),
  "utf8"
);
const claudeMain = require("../crates/adapters/claude/src/portal/main.cjs");

function rectsOverlap(a, b) {
  return a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top;
}

function getToggleRect(toggle, vh, expandedWidth = 92) {
  const layout = toggle.getAttribute("data-cca-layout");
  const w = layout === "collapsed" ? 32 : layout === "expanded-compact" ? 28 : expandedWidth;
  const h = layout === "collapsed" ? 32 : 28;
  const left = parseFloat(toggle.style.left);
  const top =
    toggle.style.top && toggle.style.top !== "auto"
      ? parseFloat(toggle.style.top)
      : vh - parseFloat(toggle.style.bottom) - h;
  return { left, top, right: left + w, bottom: top + h, width: w, height: h };
}

function patchRangeMetrics(doc, textRectMap) {
  doc.createRange = () => {
    let targetNode = null;
    return {
      selectNodeContents(node) {
        targetNode = node;
      },
      getClientRects() {
        const r = textRectMap.get(targetNode);
        return r ? [r] : [];
      },
      getBoundingClientRect() {
        return textRectMap.get(targetNode) || { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 };
      },
    };
  };
}

function trustedClick(win, el) {
  const evt = new win.MouseEvent("click", { bubbles: true, cancelable: true });
  Object.defineProperty(evt, "isTrusted", { value: true });
  el.dispatchEvent(evt);
}

test("Claude footer avoids right-side official icon button and collapsed rail avatar", async () => {
  const { Window } = await import("happy-dom");
  const win = new Window({ url: "https://claude.ai/new", width: 1024, height: 682 });
  const doc = win.document;

  const nav = doc.createElement("nav");
  const footer = doc.createElement("div");
  const userBtn = doc.createElement("button");
  userBtn.setAttribute("data-testid", "user-menu-button");
  const nameSpan = doc.createElement("span");
  nameSpan.textContent = "Minna · Free";
  const chevronSvg = doc.createElement("svg");
  userBtn.append(nameSpan, chevronSvg);

  const rightIconBtn = doc.createElement("button");
  rightIconBtn.setAttribute("aria-label", "Download app");
  const rightSvg = doc.createElement("svg");
  rightIconBtn.appendChild(rightSvg);

  footer.append(userBtn, rightIconBtn);
  nav.appendChild(footer);
  doc.body.appendChild(nav);

  let sidebarWidth = 245;
  let railMode = false;
  let rightBtnRect = { left: 208, top: 644, right: 236, bottom: 672, width: 28, height: 28 };
  let userLabelRect = { left: 38, top: 650, right: 104, bottom: 666, width: 66, height: 16 };
  let chevronRect = { left: 110, top: 652, right: 118, bottom: 664, width: 8, height: 12 };

  const textMap = new Map();
  textMap.set(nameSpan.firstChild, userLabelRect);
  patchRangeMetrics(doc, textMap);

  nav.getBoundingClientRect = () => ({ left: 0, top: 0, right: sidebarWidth, bottom: 682, width: sidebarWidth, height: 682 });
  footer.getBoundingClientRect = () => ({ left: 0, top: 636, right: sidebarWidth, bottom: 682, width: sidebarWidth, height: 46 });
  userBtn.getBoundingClientRect = () =>
    railMode
      ? { left: 8, top: 640, right: 44, bottom: 676, width: 36, height: 36 }
      : { left: 10, top: 642, right: rightBtnRect.left - 4, bottom: 674, width: rightBtnRect.left - 14, height: 32 };
  nameSpan.getBoundingClientRect = () =>
    railMode ? { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 } : userLabelRect;
  chevronSvg.getBoundingClientRect = () =>
    railMode ? { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 } : chevronRect;
  rightIconBtn.getBoundingClientRect = () =>
    railMode ? { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 } : rightBtnRect;
  rightSvg.getBoundingClientRect = () =>
    railMode ? { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 } : { left: rightBtnRect.left + 6, top: 650, right: rightBtnRect.right - 6, bottom: 666, width: 16, height: 16 };

  const ipcCalls = [];
  const sandbox = {
    window: win,
    document: doc,
    NodeFilter: win.NodeFilter,
    MutationObserver: win.MutationObserver,
    ResizeObserver: win.ResizeObserver,
    setTimeout,
    clearTimeout,
    __ccaClaudePortalTestIpc: {
      invoke: async (ch, arg) => {
        ipcCalls.push([ch, arg]);
        if (ch === "cca-claude-portal:get-state") {
          return {
            brandName: "Fixture",
            mode: "1p",
            hasSaved3pProfile: true,
            allowModeRelaunch: true,
            actions: [],
          };
        }
        return { ok: true };
      },
    },
  };
  sandbox.globalThis = sandbox;
  vm.runInNewContext(`${widgetSrc}\n${claudePreloadSrc}`, sandbox);
  await new Promise((r) => setTimeout(r, 30));

  const host = doc.getElementById("cca-claude-portal-host");
  assert.ok(host && host.shadowRoot);
  const toggle = host.shadowRoot.querySelector('[data-cca-claude-toggle="1"]');

  // 1. Standard 245px sidebar with right icon button -> compact icon strictly inside gap, zero overlap
  assert.equal(toggle.getAttribute("data-cca-claude-layout"), "expanded-compact");
  const rNormal = getToggleRect(toggle, 682);
  assert.equal(rectsOverlap(rNormal, chevronRect), false, "must not overlap left chevron");
  assert.equal(rectsOverlap(rNormal, rightBtnRect), false, "must not overlap right official icon");
  assert.ok(rNormal.left >= chevronRect.right + 4);
  assert.ok(rNormal.right <= rightBtnRect.left - 4);

  // 2. Wider 310px sidebar -> expands to full Fixture pill, still zero overlap with right icon
  sidebarWidth = 310;
  rightBtnRect = { left: 274, top: 644, right: 302, bottom: 672, width: 28, height: 28 };
  sandbox.__ccaClaudePortalReposition();
  assert.equal(toggle.getAttribute("data-cca-claude-layout"), "expanded");
  const rWide = getToggleRect(toggle, 682, 93);
  assert.equal(rectsOverlap(rWide, chevronRect), false);
  assert.equal(rectsOverlap(rWide, rightBtnRect), false);

    // 3. Very narrow 150px sidebar (gap < 26px) -> never overlaps official icons, docks outside sidebar
  sidebarWidth = 150;
  rightBtnRect = { left: 120, top: 644, right: 146, bottom: 672, width: 26, height: 26 };
  sandbox.__ccaClaudePortalReposition();
  assert.equal(toggle.getAttribute("data-cca-claude-layout"), "collapsed");
  const rNarrow = getToggleRect(toggle, 682);
  assert.equal(rectsOverlap(rNarrow, rightBtnRect), false);
  assert.ok(rNarrow.left >= sidebarWidth + 8, "must dock outside narrow sidebar instead of covering footer");

  // 4. Collapsed 52px icon rail -> docks to the right of the rail, never covers (M) avatar
  railMode = true;
  sidebarWidth = 52;
  sandbox.__ccaClaudePortalReposition();
  assert.equal(toggle.getAttribute("data-cca-claude-layout"), "collapsed");
  const rRail = getToggleRect(toggle, 682);
  assert.equal(rectsOverlap(rRail, userBtn.getBoundingClientRect()), false);
  assert.ok(rRail.left >= 58);

  // 5. Collapsed via overflow:hidden width:0 ancestor (Claude slide/collapse animation) -> does not freeze in place
  railMode = false;
  sidebarWidth = 0;
  nav.style.overflow = "hidden";
  rightBtnRect = { left: 208, top: 644, right: 236, bottom: 672, width: 28, height: 28 };
  sandbox.__ccaClaudePortalReposition();
  assert.equal(toggle.getAttribute("data-cca-claude-layout"), "collapsed");
  assert.equal(toggle.style.left, "12px");
  assert.equal(toggle.style.bottom, "10px");

  await win.happyDOM.close();
});

test("Codex footer avoids trailing official circular button (both sibling button and inner trailing SVG)", async () => {
  const { Window } = await import("happy-dom");
  const win = new Window({ url: "app://-/index.html", width: 1280, height: 720 });
  const doc = win.document;
  doc.documentElement.dataset.codexWindowType = "electron";

  const frame = doc.createElement("div");
  frame.setAttribute("data-app-shell-frame", "");
  frame.setAttribute("data-app-shell-sidebar-open", "true");
  const sidebar = doc.createElement("div");
  sidebar.id = "app-shell-sidebar";
  const scrollList = doc.createElement("div");
  const bgThreadLink = doc.createElement("a");
  bgThreadLink.textContent = "评估 v-local-cli 发包标准";
  scrollList.appendChild(bgThreadLink);

  const footerRow = doc.createElement("div");
  const profileBtn = doc.createElement("button");
  profileBtn.setAttribute("aria-label", "Open profile menu");
  const labelSpan = doc.createElement("span");
  labelSpan.textContent = "zanescope";
  const trailingSvg = doc.createElement("svg");
  profileBtn.append(labelSpan, trailingSvg);

  const rightCircleBtn = doc.createElement("button");
  rightCircleBtn.setAttribute("aria-label", "Status");

  footerRow.append(profileBtn, rightCircleBtn);
  sidebar.append(scrollList, footerRow);
  frame.appendChild(sidebar);
  doc.body.appendChild(frame);

  const labelRect = { left: 36, top: 684, right: 108, bottom: 702, width: 72, height: 18 };
  const circleRect = { left: 204, top: 678, right: 232, bottom: 706, width: 28, height: 28 };
  // Simulate Codex scrollable thread item sitting BEHIND the floating footer at the exact same Y band!
  const bgThreadRect = { left: 24, top: 682, right: 210, bottom: 704, width: 186, height: 22 };
  let useSibling = true;

  const textMap = new Map();
  textMap.set(labelSpan.firstChild, labelRect);
  textMap.set(bgThreadLink.firstChild, bgThreadRect);
  patchRangeMetrics(doc, textMap);

  sidebar.getBoundingClientRect = () => ({ left: 0, top: 0, right: 240, bottom: 720, width: 240, height: 720 });
  scrollList.getBoundingClientRect = () => ({ left: 0, top: 40, right: 240, bottom: 720, width: 240, height: 680 });
  bgThreadLink.getBoundingClientRect = () => bgThreadRect;
  footerRow.getBoundingClientRect = () => ({ left: 0, top: 672, right: 240, bottom: 714, width: 240, height: 42 });
  profileBtn.getBoundingClientRect = () => ({ left: 8, top: 676, right: useSibling ? 200 : 232, bottom: 708, width: useSibling ? 192 : 224, height: 32 });
  labelSpan.getBoundingClientRect = () => labelRect;
  trailingSvg.getBoundingClientRect = () =>
    useSibling ? { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 } : circleRect;
  rightCircleBtn.getBoundingClientRect = () =>
    useSibling ? circleRect : { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 };

  const sandbox = {
    window: win,
    document: doc,
    NodeFilter: win.NodeFilter,
    MutationObserver: win.MutationObserver,
    ResizeObserver: win.ResizeObserver,
    process: { isMainFrame: true },
    location: { protocol: "app:", hostname: "-" },
    setTimeout,
    clearTimeout,
    require: () => ({
      ipcRenderer: {
        invoke: async (ch, action) => {
          if (action === "meta") return { brandName: "Fixture" };
          if (action === "account") return { mode: "official", keyStatus: "not-applicable" };
          return { status: "unconfigured" };
        },
      },
    }),
  };
  sandbox.globalThis = sandbox;
  vm.runInNewContext(`${widgetSrc}\n${codexPreloadSrc}`, sandbox);
  await new Promise((r) => setTimeout(r, 30));

  const host = doc.getElementById("cca-codex-portal-host");
  const toggle = host.shadowRoot.querySelector('[data-cca-codex-toggle="1"]');

  // Case A: sibling button on the right (must stay INSIDE sidebar, never ejected outside by behind-footer scroll text!)
  assert.notEqual(toggle.getAttribute("data-cca-layout"), "collapsed", "must stay inside Codex sidebar footer row");
  const rA = getToggleRect(toggle, 720);
  assert.equal(rectsOverlap(rA, labelRect), false);
  assert.equal(rectsOverlap(rA, circleRect), false);
  assert.ok(rA.left >= labelRect.right + 3 && rA.right <= circleRect.left - 3);

  // Case B: trailing SVG inside full-width profile button (justify-content: space-between)
  useSibling = false;
  sandbox.__ccaCodexPortalReposition();
  const rB = getToggleRect(toggle, 720);
  assert.equal(rectsOverlap(rB, labelRect), false);
  assert.equal(rectsOverlap(rB, circleRect), false);
  assert.ok(rB.right <= circleRect.left - 4);

  await win.happyDOM.close();
});

test("All 3 clients share unified unconfigured error and inline 2-step switch confirmation without OS dialog", async () => {
  const { Window } = await import("happy-dom");

  // --- 1. Claude Desktop: unconfigured error + inline confirm + skips OS dialog on confirmed:true ---
  {
    const win = new Window({ url: "https://claude.ai/new", width: 1024, height: 682 });
    const doc = win.document;
    let saved3p = false;
    const switchPayloads = [];
    const sandbox = {
      window: win,
      document: doc,
      NodeFilter: win.NodeFilter,
      MutationObserver: win.MutationObserver,
      ResizeObserver: win.ResizeObserver,
      setTimeout,
      clearTimeout,
      __ccaClaudePortalTestIpc: {
        invoke: async (ch, arg) => {
          if (ch === "cca-claude-portal:get-state") {
            return { brandName: "Fixture", mode: "1p", hasSaved3pProfile: saved3p, allowModeRelaunch: true, actions: [] };
          }
          if (ch === "cca-claude-portal:switch-mode") {
            switchPayloads.push(arg);
            return { ok: true };
          }
          return { ok: true };
        },
      },
    };
    sandbox.globalThis = sandbox;
    vm.runInNewContext(`${widgetSrc}\n${claudePreloadSrc}`, sandbox);
    await new Promise((r) => setTimeout(r, 30));

    const shadow = doc.getElementById("cca-claude-portal-host").shadowRoot;
    const badge = shadow.querySelector(".badge");
    const switchBtn = shadow.querySelector(".actions .pill:not(.primary):not(.compact)");
    const confirmBtn = shadow.querySelector(".actions .pill.primary");
    const errLine = shadow.querySelector(".error-line");
    const noteLine = shadow.querySelector(".note-line");

    // Unconfigured -> badge "未配置", inline error, no IPC switch call
    assert.equal(badge.textContent, "未配置");
    assert.equal(badge.getAttribute("data-state"), "unconfigured");
    trustedClick(win, switchBtn);
    assert.equal(errLine.textContent, "尚未配置网关线路");
    assert.equal(confirmBtn.style.display, "none");
    assert.equal(switchPayloads.length, 0);

    // Configured on official -> badge "未启用", inline 2-step confirmation with unified Fixture 网关 wording
    saved3p = true;
    trustedClick(win, shadow.querySelector('[data-cca-claude-toggle="1"]'));
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(badge.textContent, "未启用");
    assert.equal(badge.getAttribute("data-state"), "standby");
    trustedClick(win, switchBtn);
    assert.equal(confirmBtn.style.display, "");
    assert.match(noteLine.textContent, /^官方订阅 → Fixture 网关，/);
    assert.equal(noteLine.textContent.includes("3P"), false);

    // Confirm sends { targetMode: "3p", confirmed: true }
    trustedClick(win, confirmBtn);
    await new Promise((r) => setTimeout(r, 20));
    assert.deepEqual(JSON.parse(JSON.stringify(switchPayloads)), [{ targetMode: "3p", confirmed: true }]);
    await win.happyDOM.close();
  }

  // Verify Claude main process rejects stock empty `{}` Default entry and skips OS dialog when confirmed:true with real 3P gateway
  {
    const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-claude-inline-confirm-"));
    try {
      fs.mkdirSync(path.join(rootDir, "configLibrary"), { recursive: true });
      fs.writeFileSync(path.join(rootDir, "configLibrary", "_meta.json"), JSON.stringify({ appliedId: "default-uuid" }));
      fs.writeFileSync(path.join(rootDir, "configLibrary", "default-uuid.json"), JSON.stringify({}));
      fs.writeFileSync(path.join(rootDir, "claude_desktop_config.json"), JSON.stringify({ deploymentMode: "1p" }));

      // Stock empty `{}` Default entry MUST NOT count as configured 3P profile!
      assert.equal(claudeMain.hasSaved3pProfile(rootDir), false);

      fs.writeFileSync(path.join(rootDir, "configLibrary", "_meta.json"), JSON.stringify({ appliedId: "p1" }));
      fs.writeFileSync(
        path.join(rootDir, "configLibrary", "p1.json"),
        JSON.stringify({
          deploymentMode: "3p",
          inferenceProvider: "gateway",
          inferenceGatewayBaseUrl: "https://fixture.test",
          inferenceGatewayApiKey: "sk-test-valid",
        })
      );
      assert.equal(claudeMain.hasSaved3pProfile(rootDir), true);

      let dialogCalls = 0;
      let relaunchCalls = 0;
      const handlers = new Map();
      claudeMain.installClaudePortalMain(
        {
          app: { getPath: () => rootDir, relaunch: () => { relaunchCalls++; }, quit: () => {} },
          ipcMain: { handle: (ch, fn) => handlers.set(ch, fn), removeHandler: () => {} },
          dialog: { showMessageBox: async () => { dialogCalls++; return { response: 0 }; } },
          shell: { openExternal: async () => {} },
        },
        { force: true, rootDir, config: { brandName: "Fixture", allowModeRelaunch: true } }
      );
      const frame = { url: "https://claude.ai/new" };
      const evt = { sender: { mainFrame: frame }, senderFrame: frame };
      const res = await handlers.get("cca-claude-portal:switch-mode")(evt, { targetMode: "3p", confirmed: true });
      assert.equal(res.ok, true);
      assert.equal(dialogCalls, 0, "inline-confirmed popover switch must not pop up native OS dialog");
      assert.equal(relaunchCalls, 1);
    } finally {
      fs.rmSync(rootDir, { recursive: true, force: true });
    }
  }

  // --- 2. Antigravity App: same exact unconfigured error (no "切换失败：" prefix) + inline 2-step confirm ---
  {
    const win = new Window({ url: "http://127.0.0.1:52345/", width: 1200, height: 720 });
    const doc = win.document;
    let configured = false;
    let slot = "official";
    const switchCalls = [];
    const sandbox = {
      window: win,
      document: doc,
      NodeFilter: win.NodeFilter,
      MutationObserver: win.MutationObserver,
      ResizeObserver: win.ResizeObserver,
      setTimeout,
      clearTimeout,
      __ccaAgPortalTestIpc: {
        invoke: async (ch, arg) => {
          if (ch === "cca:ag-portal:snapshot") {
            return {
              brandName: "Fixture",
              activeSlot: slot,
              hasProviderConfig: configured,
              hasBalanceEndpoint: true,
              amountMasked: !arg.includeAmount,
              amountDisplay: arg.includeAmount ? "¥0.00" : null,
              allowRouteSwitch: true,
              actions: [{ id: "balance", label: "查余额 · 充值" }],
            };
          }
          if (ch === "cca:ag-portal:switch-route") {
            switchCalls.push(arg);
            slot = arg;
            return { ok: true, activeSlot: arg };
          }
          return { ok: true };
        },
      },
    };
    sandbox.globalThis = sandbox;
    vm.runInNewContext(`${widgetSrc}\n${agPreloadSrc}`, sandbox);
    await new Promise((r) => setTimeout(r, 30));

    const shadow = doc.getElementById("cca-ag-portal-host").shadowRoot;
    const badge = shadow.querySelector(".badge");
    const switchBtn = shadow.querySelector(".actions .pill:not(.primary):not(.compact)");
    const confirmBtn = shadow.querySelector(".actions .pill.primary");
    const errLine = shadow.querySelector(".error-line");
    const noteLine = shadow.querySelector(".note-line");

    // Unconfigured -> badge "未配置", exact same error message as Codex & Claude (no "切换失败：" prefix)
    assert.equal(badge.textContent, "未配置");
    assert.equal(badge.getAttribute("data-state"), "unconfigured");
    trustedClick(win, switchBtn);
    assert.equal(errLine.textContent, "尚未配置网关线路");
    assert.equal(confirmBtn.style.display, "none");
    assert.equal(switchCalls.length, 0);

    // Configured on official -> badge "未启用", enters inline 2-step confirm before switching
    configured = true;
    trustedClick(win, shadow.querySelector('[data-cca-ag-toggle="1"]'));
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(badge.textContent, "未启用");
    assert.equal(badge.getAttribute("data-state"), "standby");
    trustedClick(win, switchBtn);
    assert.equal(confirmBtn.style.display, "");
    assert.match(noteLine.textContent, /^官方订阅 → Fixture 网关，/);
    assert.equal(switchCalls.length, 0);

    trustedClick(win, confirmBtn);
    await new Promise((r) => setTimeout(r, 20));
    assert.deepEqual(switchCalls, ["provider"]);
    const label = shadow.querySelector(".brand-label");
    const reveal = shadow.querySelector(".balance-action .pill");
    assert.equal(label.textContent, "Fixture");
    trustedClick(win, reveal);
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(label.textContent, "Fixture");
    assert.equal(shadow.querySelector(".link-amount").textContent, "¥0.00");
    assert.equal(shadow.querySelector(".balance-row").style.display, "none");
    trustedClick(win, reveal);
    assert.equal(shadow.querySelector(".link-amount"), null);
    assert.equal(label.textContent, "Fixture");
    assert.match(noteLine.textContent, /^已切换至 Fixture 网关：原对话可直接发下一轮/);
    assert.equal(badge.textContent, "使用中");
    assert.equal(badge.getAttribute("data-state"), "active");
    await win.happyDOM.close();
  }

  // --- 3. Codex Desktop: unified brand gateway label & committed note ---
  {
    const win = new Window({ url: "app://-/index.html", width: 1280, height: 720 });
    const doc = win.document;
    doc.documentElement.dataset.codexWindowType = "electron";
    const enabledCodexSrc = codexPreloadSrc.replace("const routeSwitchEnabled = false;", "const routeSwitchEnabled = true;");
    const sandbox = {
      window: win,
      document: doc,
      NodeFilter: win.NodeFilter,
      MutationObserver: win.MutationObserver,
      ResizeObserver: win.ResizeObserver,
      process: { isMainFrame: true },
      location: { protocol: "app:", hostname: "-" },
      setTimeout,
      clearTimeout,
      require: () => ({
        ipcRenderer: {
          invoke: async (ch, action) => {
            if (ch === "cca:codex-account:read" && action === "meta") return { brandName: "Fixture" };
            if (ch === "cca:codex-account:read" && action === "account") return { mode: "official", keyStatus: "not-applicable" };
            if (ch === "cca:codex-route:switch" && action === "status") return { status: "ready", from: "Official" };
            if (ch === "cca:codex-route:switch" && action === "preview") {
              return { status: "preview", id: "t-1", from: "Official", to: "Provider", providerHost: "api.fixture.test" };
            }
            if (ch === "cca:codex-route:switch" && action === "confirm-sync") {
              return { status: "committed-synced", to: "Provider" };
            }
            return { status: "cancelled" };
          },
        },
      }),
    };
    sandbox.globalThis = sandbox;
    vm.runInNewContext(`${widgetSrc}\n${enabledCodexSrc}`, sandbox);
    await new Promise((r) => setTimeout(r, 30));

    const shadow = doc.getElementById("cca-codex-portal-host").shadowRoot;
    const badge = shadow.querySelector(".badge");
    const switchBtn = shadow.querySelector(".actions .pill:not(.primary):not(.compact)");
    const confirmBtn = shadow.querySelector(".actions .pill.primary");
    const noteLine = shadow.querySelector(".note-line");

    assert.equal(badge.textContent, "未启用");
    assert.equal(badge.getAttribute("data-state"), "standby");
    trustedClick(win, switchBtn);
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(confirmBtn.style.display, "");
    assert.ok(noteLine.textContent.startsWith("官方订阅 → Fixture 网关 · api.fixture.test。推荐「切换并迁移旧会话」"));
    assert.match(confirmBtn.textContent, /切换并迁移旧会话/);

    trustedClick(win, confirmBtn);
    await new Promise((r) => setTimeout(r, 20));
    assert.match(noteLine.textContent, /^已切换至.*Fixture 网关并迁移全部旧会话/);
    await win.happyDOM.close();
  }
});

test("Claude Chat relays visible turns in both directions without submitting the draft", async (t) => {
  const { Window } = await import("happy-dom");
  for (const from of ["1p", "3p"]) {
    let handoff;
    const calls = [];
    const target = from === "1p" ? "3p" : "1p";
    for (const mode of [from, target]) {
      const win = new Window({ url: "https://claude.ai/new", width: 1024, height: 720 });
      t.after(() => win.happyDOM.close());
      const doc = win.document;
      doc.body.innerHTML = [
        '<aside><article>private sidebar</article></aside>',
        '<main><article><h2 class="sr-only">You said: question 42</h2>',
        '<div data-testid="user-message">question 42</div>',
        '<button>显示更多</button><time>1:22 PM</time></article>',
        '<article><h2 class="sr-only">Claude回复：answer 43</h2>',
        '<div class="font-claude-response"><p>answer 43</p></div>',
        '<div role="toolbar">现在<button></button></div></article>',
        '<div data-testid="user-message-actions"><button>复制</button></div></main>',
        '<form><textarea aria-label="Composer"></textarea></form>',
      ].join("");
      const editor = doc.querySelector("textarea");
      editor.getBoundingClientRect = () => ({ width: 500, height: 80 });
      let submitted = false;
      doc.querySelector("form").onsubmit = () => { submitted = true; };
      let clipboard = "";
      const sandbox = {
        window: win, document: doc, Event: win.Event,
        NodeFilter: win.NodeFilter, HTMLTextAreaElement: win.HTMLTextAreaElement,
        MutationObserver: win.MutationObserver, ResizeObserver: win.ResizeObserver,
        setTimeout, clearTimeout,
        navigator: { clipboard: { writeText: async (text) => { clipboard = text; } } },
        __ccaClaudePortalTestIpc: { invoke: async (channel, arg) => {
          const action = channel.split(":").pop();
          if (action === "get-state") return {
            brandName: "Fixture", mode, hasSaved3pProfile: true, allowModeRelaunch: true,
            actions: [], hasPendingHandoff: Boolean(handoff), pendingHandoffFrom: handoff?.fromMode,
          };
          calls.push(action);
          if (action === "save-handoff") handoff = arg;
          if (action === "take-handoff") return { handoff };
          if (action === "switch-mode") calls.push(arg.targetMode);
          if (action === "clear-handoff") handoff = null;
          return { ok: true };
        } },
      };
      vm.runInNewContext(widgetSrc + "\n" + claudePreloadSrc, sandbox);
      await new Promise((resolve) => setTimeout(resolve, 30));
      const shadow = doc.getElementById("cca-claude-portal-host").shadowRoot;
      const action = [...shadow.querySelectorAll("button")].find((btn) =>
        /打包对话|打包进展|填入跨线路/.test(btn.textContent));
      assert.ok(action);
      trustedClick(win, action);
      await new Promise((resolve) => setTimeout(resolve, 20));
      if (from === mode) {
        assert.equal(handoff.fromMode, from);
        assert.equal(doc.querySelector("article time").textContent, "1:22 PM");
        assert.equal(handoff.content, "【用户】\nquestion 42\n\n---\n\n【Claude】\nanswer 43");
      } else {
        assert.match(editor.value, /跨线路接力[\s\S]*question 42[\s\S]*answer 43/);
        assert.equal(clipboard, editor.value);
        assert.equal(handoff, null);
      }
      assert.equal(submitted, false);
    }
    assert.deepEqual(calls, ["save-handoff", "switch-mode", target, "take-handoff", "clear-handoff"]);
  }
});

for (const [scenario, account, expected] of [
  ["balance only", 12.34, [["¥12.34", "充值", "↗"], ["使用记录对账", "↗"], ["API 密钥与分组", "↗"]]],
  ["all", {amountCny:0, usageDisplay:"今日 ¥0.00", groupName:"团队 A"},
    [["¥0.00", "充值", "↗"], ["今日 ¥0.00", "记录", "↗"], ["团队 A", "密钥", "↗"]]],
  ["group only", {groupName:"团队 A", usageDisplay:"  "},
    [["查余额 · 充值", "↗"], ["使用记录对账", "↗"], ["团队 A", "密钥", "↗"]]],
  ["usage only", {usageDisplay:"今日 120 tokens", groupName:"sk-private"},
    [["查余额 · 充值", "↗"], ["今日 120 tokens", "记录", "↗"], ["API 密钥与分组", "↗"]]],
]) {
  test("Claude portal updates only available fields and keeps all links: " + scenario, async (t) => {
    const { Window } = await import("happy-dom");
    const win = new Window({ url: "app://-/index.html", width: 1200, height: 720 });
    t.after(() => win.happyDOM.close());
    const sandbox = {
      window: win, document: win.document, setTimeout, clearTimeout,
      NodeFilter: win.NodeFilter, MutationObserver: win.MutationObserver, ResizeObserver: win.ResizeObserver,
      __ccaClaudePortalTestIpc: { invoke: async (ch, id) => {
        if (ch.endsWith(":open-action")) sandbox.opened = id;
        if (ch.endsWith(":get-state")) return {mode:"3p", brandName:"Fixture", balanceEnabled:true,
          actions:[{id:"balance",label:"查余额 · 充值"},{id:"usage",label:"使用记录对账"},{id:"keys",label:"API 密钥与分组"}]};
        if (ch.endsWith(":balance")) return account;
        return true;
      }},
    };
    vm.runInNewContext(widgetSrc + "\n" + claudePreloadSrc, sandbox);
    await new Promise(resolve => setTimeout(resolve, 40));
    const shadow = win.document.getElementById("cca-claude-portal-host").shadowRoot;
    assert.equal(shadow.querySelector(".brand-label").textContent, "Fixture");
    assert.equal(shadow.querySelector(".balance-row").style.display, "none");
    const links = Array.from(shadow.querySelectorAll(".link-btn"));
    assert.deepEqual(links.map(link => Array.from(link.children, node => node.textContent)), expected);
    for (const [index, link] of links.entries()) {
      trustedClick(win, link);
      assert.equal(sandbox.opened, ["balance", "usage", "keys"][index]);
    }
    win.dispatchEvent(new win.Event("blur"));
    assert.equal(shadow.querySelector(".brand-label").textContent, "Fixture");
    assert.doesNotMatch(shadow.innerHTML, /12\.34|团队 A|今日|sk-private|¥0\.00/);
    assert.match(shadow.querySelector(".link-btn").textContent, /查余额 · 充值/);
  });
}
