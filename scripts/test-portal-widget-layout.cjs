"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const { runPortalPreload, widgetSrc } = require("./portal-preload-fixture.cjs");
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

async function mountWidget(t, options = {}) {
  const { Window } = await import("happy-dom");
  const win = new Window({ width: 224, height: 265 });
  const mount = vm.runInNewContext(widgetSrc + "\ncreateCcaUnifiedPortalWidget", {
    window: win, document: win.document, NodeFilter: win.NodeFilter,
    MutationObserver: win.MutationObserver, ResizeObserver: win.ResizeObserver,
    setTimeout: win.setTimeout.bind(win), clearTimeout: win.clearTimeout.bind(win),
  });
  let api;
  const widget = mount({ ...options, onMounted(value) { api = value; } });
  widget.ensureMounted();
  const shadow = api.host.shadowRoot;
  t.after(async () => {
    widget.getInstance().destroy();
    await win.happyDOM.close();
  });
  return { win, api, shadow, trigger: shadow.querySelector(".trigger"), panel: shadow.querySelector(".panel") };
}

test("only the panel logo and name open the configured brand website without adding a row", async t => {
  const opened = [];
  const { win, api, trigger, panel } = await mountWidget(t, {
    onOpenAction: id => opened.push(id),
  });
  const state = { brandName: "Fixture", activeSlot: "official", actions: regularActions() };
  const brand = panel.querySelector(".panel-brand");
  api.render(state);
  trustedClick(win, trigger);
  assert.equal(brand.disabled, true);
  trustedClick(win, brand);
  assert.deepEqual(opened, []);
  api.render({ ...state, actions: [...state.actions, { id: "website", label: "官网" }] });
  assert.equal(brand.getAttribute("aria-label"), "打开 Fixture 官网");
  assert.equal(panel.querySelectorAll(".link-btn").length, 3);
  brand.click();
  assert.deepEqual(opened, [], "synthetic clicks cannot open external URLs");
  trustedClick(win, brand.querySelector("img"));
  await Promise.resolve();
  trustedClick(win, brand.lastElementChild);
  assert.deepEqual(opened, ["website", "website"]);
  api.render(state);
  await Promise.resolve();
  assert.equal(brand.disabled, true);
});

test("native and keyboard opening respect hidden layouts, unknown routes and the viewport", async t => {
  let hidden = true;
  let opens = 0;
  const { win, api, shadow, trigger, panel } = await mountWidget(t, {
    isHidden: () => hidden, onOpen: () => { opens++; },
  });
  api.openPopover();
  assert.equal(opens, 0);
  hidden = false;
  api.render({ activeSlot: "unknown", noteText: "旧确认", errorText: "旧错误", conversationText: "旧对话" });
  api.openPopover();
  api.openPopover();
  assert.equal(opens, 1);
  assert.equal(trigger.getAttribute("aria-controls"), panel.id);
  assert.equal(trigger.getAttribute("data-cca-portal-slot"), "unknown");
  assert.equal(trigger.getAttribute("data-cca-portal-state"), "unknown");
  assert.equal(shadow.activeElement, panel);
  assert.equal(panel.querySelector(".actions button").style.display, "none");
  assert.equal(panel.style.left, "8px");
  assert.equal(parseFloat(panel.style.maxHeight) + parseFloat(panel.style.bottom), win.innerHeight - 8);
  const state = { activeSlot: "official", actions: [{ id: "keys", label: "密钥" }] };
  api.render(state);
  assert.doesNotMatch(panel.innerHTML, /旧确认|旧错误|旧对话/);
  panel.querySelector(".link-btn").focus();
  api.render(state);
  assert.equal(shadow.activeElement, panel.querySelector(".link-btn"));
  panel.querySelector(".actions button").focus();
  api.render({ ...state, confirmPending: true });
  assert.equal(shadow.activeElement.textContent, "取消");
  const esc = new win.KeyboardEvent("keydown", { key: "Escape", cancelable: true });
  win.dispatchEvent(esc);
  assert.ok(esc.defaultPrevented);
  assert.equal(api.isOpen(), false);
  assert.equal(shadow.activeElement, trigger);
});

test("shared balance schedule keeps its deadline on cache hits and separates manual and turn cooldowns", () => {
  let now = 0;
  const schedule = vm.runInNewContext(widgetSrc + "\ncreateCcaPortalBalanceSchedule()", {
    Date: { now: () => now },
  });
  assert.equal(schedule.remaining(), 0);
  schedule.record();
  assert.equal(schedule.remaining(), 300_000);
  assert.equal(schedule.remaining("manual"), 5_000);
  assert.equal(schedule.turnDelay(), 15_000);
  now += 5_000;
  schedule.record("auto");
  assert.equal(schedule.remaining(), 295_000);
  assert.equal(schedule.remaining("manual"), 0);
  schedule.record("manual");
  assert.equal(schedule.remaining(), 300_000);
  now += 2_000;
  schedule.observeResult(now);
  assert.equal(schedule.turnDelay(), 15_000);
  now += 15_000;
  assert.equal(schedule.remaining("turn"), 0);
  assert.equal(schedule.turnDelay(), 1_500);
  schedule.record("turn");
  now += 300_000;
  assert.equal(schedule.remaining(), 0);
  assert.equal(schedule.retryDelay(), 1_000);
});

test("an old privacy reply cannot cancel the deadline of a stalled replacement check", async () => {
  const createGuard = vm.runInNewContext(widgetSrc + "\ncreateCcaPortalDisplayGuard");
  const first = Promise.withResolvers();
  const second = Promise.withResolvers();
  const checks = [first.promise, second.promise];
  const timers = new Map();
  let concealed = 0;
  const guard = createGuard({
    setTimer: (fn, ms) => { timers.set(fn, ms); return fn; },
    clearTimer: fn => timers.delete(fn),
    check: () => checks.shift(),
    onHide: () => { concealed++; },
  });
  guard.start(true);
  guard.start(true);
  first.resolve(false);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(concealed, 0);
  assert.deepEqual([...timers.values()], [2000]);
  timers.keys().next().value();
  assert.equal(concealed, 1);
  second.resolve(true);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(timers.size, 0, "an expired check cannot restart the monitor");
});

function regularActions() {
  return [
    { id: "balance", label: "查余额 · 充值" },
    { id: "usage", label: "用量记录" },
    { id: "keys", label: "密钥管理" },
  ];
}

for (const handoff of [false, true]) {
  test(`Regular panel height is preserved during ${handoff ? "old conversation choices" : "ordinary switch confirmation"}`, async t => {
    const state = { activeSlot: "official", actions: regularActions() };
    const { win, api, panel } = await mountWidget(t, {
      onCancelSwitch: () => api.render(state),
    });
    let regularHeight = 227.5;
    panel.getBoundingClientRect = () => ({
      height: panel.classList.contains("confirming") ? 146 : regularHeight,
    });
    win.happyDOM.setViewport({ width: 500, height: 600 });
    api.render(state);
    api.openPopover();
    const confirm = {
      ...state, confirmPending: true,
      ...(handoff && { confirmLabel: "复制当前对话并切换", confirmSecondaryLabel: "仅切换线路" }),
    };
    assert.equal(panel.style.minHeight, "");
    api.render(confirm);
    assert.equal(panel.style.minHeight, "227.5px");
    api.render({ ...confirm, noteText: "请确认目标线路" });
    assert.equal(panel.style.minHeight, "227.5px", "a second render must not measure the shorter confirmation");
    win.happyDOM.setViewport({ height: 180 });
    api.positionLayout();
    const limit = parseFloat(panel.style.maxHeight);
    assert.ok(limit > 0 && limit < regularHeight);
    assert.equal(parseFloat(panel.style.minHeight), limit);
    win.happyDOM.setViewport({ height: 600 });
    api.positionLayout();
    assert.equal(panel.style.minHeight, "227.5px");
    trustedClick(win, panel.querySelector(".actions .cancel"));
    assert.equal(panel.style.minHeight, "");
    regularHeight = 203.25;
    api.render(state);
    api.render(confirm);
    assert.equal(panel.style.minHeight, "203.25px", "each new switch measures the current regular panel");
  });
}

test("transient portal states keep the previous height until the regular link list returns", async t => {
  const { win, api, panel } = await mountWidget(t);
  const state = { activeSlot: "official", actions: regularActions() };
  let height = 227.5;
  panel.getBoundingClientRect = () => ({ height });
  win.happyDOM.setViewport({ width: 500, height: 600 });
  api.render(state);
  api.openPopover();
  for (const change of [
    { actions: [] },
    { busy: true },
    { recoverPending: true },
    { errorText: "请刷新重试" },
    { noteText: "正在核对线路" },
    { busy: true, switchHint: "正在重启语言服务，请勿关闭 Antigravity。" },
  ]) {
    api.render({ ...state, ...change });
    assert.equal(panel.style.minHeight, "227.5px");
    height = 152;
  }
  api.render(state);
  assert.equal(panel.style.minHeight, "");
});

test("header feedback leaves the three actions available and discloses details without invoking a switch", async t => {
  const { win, api, panel } = await mountWidget(t);
  const base = { activeSlot: "official", actions: regularActions() };
  api.render(base);
  api.openPopover();
  const status = panel.querySelector("span.feedback");
  const more = panel.querySelector("button.feedback");
  const detail = panel.querySelector(".feedback-detail");
  const badge = panel.querySelector(".badge");
  const links = () => [...panel.querySelectorAll(".link-btn")].map(b => b.textContent);
  const originalLinks = links();
  assert.equal(originalLinks.length, 3);
  api.render({ ...base, noteText: "对话已复制" });
  assert.equal(status.hidden, false);
  assert.equal(status.textContent, "对话已复制");
  assert.equal(status.dataset.tone, "ok");
  assert.equal(more.hidden, true);
  assert.deepEqual(links(), originalLinks);
  const pending = { ...base, recoverPending: true, noteText: "切换结果待核对，请点击“核对结果”。" };
  api.render(pending);
  assert.equal(more.textContent, "切换待核对");
  assert.equal(more.dataset.tone, "warn");
  assert.equal(more.hidden, false);
  assert.equal(badge.hidden, true);
  assert.equal(detail.hidden, true);
  assert.equal(more.getAttribute("aria-controls"), detail.id);
  trustedClick(win, more);
  assert.equal(more.getAttribute("aria-expanded"), "true");
  assert.equal(detail.textContent, pending.noteText);
  assert.equal(detail.hidden, false);
  assert.deepEqual(links(), originalLinks);
  win.dispatchEvent(new win.KeyboardEvent("keydown", { key: "Escape", cancelable: true }));
  assert.equal(api.isOpen(), true);
  assert.equal(detail.hidden, true);
  assert.equal(api.host.shadowRoot.activeElement, more);
  trustedClick(win, more);
  const errorText = "系统凭据库读取超时，请稍后重试";
  api.render({ ...pending, errorText });
  assert.equal(detail.hidden, true);
  assert.equal(more.dataset.tone, "error");
  assert.equal(more.textContent, "系统凭据库读取超时");
  assert.equal(detail.textContent, errorText + "\n" + pending.noteText);
  api.render({ ...base, errorText, errorTitle: "读取密钥超时" });
  assert.equal(more.textContent, "读取密钥超时");
  assert.equal(detail.textContent, errorText);
  assert.deepEqual(links(), originalLinks);
  trustedClick(win, more);
  api.render({ ...base, confirmPending: true, noteText: "确认前需查看这段说明" });
  assert.equal(detail.hidden, true);
  assert.equal(more.hidden, true);
  assert.equal(badge.hidden, false);
  assert.equal(panel.querySelector(".note-line").style.display, "block");
  api.render(base);
  assert.doesNotMatch(panel.innerHTML, /读取超时|切换结果待核对|对话已复制|确认前需查看/);
});

test("refresh does not claim success on failure or supersession, or unlock another operation", async t => {
  const results = [false, null, new Error("private failure"), true];
  const { win, api, panel } = await mountWidget(t, {
    onRefresh: async () => {
      const result = results.shift();
      if (result instanceof Error) throw result;
      return result;
    },
  });
  api.openPopover();
  const refresh = panel.querySelector(".actions button:last-child");
  for (const [feedback, expected] of [["error", "刷新失败"], ["idle", "刷新"], ["error", "刷新失败"], ["success", "已刷新"]]) {
    api.render({ activeSlot: "provider" });
    trustedClick(win, refresh);
    trustedClick(win, refresh);
    assert.equal(refresh.textContent, "刷新");
    assert.equal(refresh.getAttribute("aria-busy"), "true");
    assert.equal(refresh.dataset.feedback, "busy");
    assert.equal(refresh.getAttribute("aria-label"), "刷新中");
    api.render({ activeSlot: "provider", busy: true });
    await new Promise(resolve => setTimeout(resolve, 210));
    assert.equal(refresh.textContent, "刷新");
    assert.equal(refresh.getAttribute("aria-label"), expected);
    assert.equal(refresh.dataset.feedback, feedback);
    assert.equal(refresh.getAttribute("aria-busy"), "false");
    assert.ok(refresh.disabled);
    assert.doesNotMatch(panel.innerHTML, /private failure/);
  }
});

test("conversation repairs are collapsed by default and separated from the switch choices", async t => {
  const { win, api, panel } = await mountWidget(t);
  const state = {
    activeSlot: "provider", conversationText: "官方订阅", secondaryActionLabel: "迁移旧会话",
    tertiaryActionLabel: "分支当前对话", confirmLabel: "迁移并切换", confirmSecondaryLabel: "仅切换线路",
  };
  api.render(state);
  api.openPopover();
  const row = panel.querySelector(".conversation-toggle");
  const tools = panel.querySelector(".sub-actions");
  assert.equal(row.getAttribute("aria-expanded"), "false");
  assert.equal(tools.style.display, "none");
  trustedClick(win, row);
  assert.equal(tools.style.display, "flex");
  api.render({ ...state, confirmPending: true });
  assert.equal(tools.style.display, "none");
  assert.equal(panel.querySelector(".choice-title").textContent, "如何处理旧会话？");
  assert.ok(panel.classList.contains("confirming"));
  const visible = [...panel.querySelectorAll(".actions button")].filter(btn => btn.style.display !== "none");
  assert.deepEqual(visible.map(btn => btn.textContent), ["迁移并切换", "仅切换线路", "取消"]);
  api.render(state);
  assert.equal(tools.style.display, "none");
  trustedClick(win, row);
  api.closePopover();
  api.openPopover();
  assert.equal(tools.style.display, "none");
});

test("Claude subscription footer avoids right-side official icon button and collapsed rail avatar", () =>
  checkClaudeFooter("https://claude.ai/new", "1p"));

test("Claude gateway footer avoids right-side official icon button and collapsed rail avatar", () =>
  checkClaudeFooter("app://localhost/new", "3p"));

async function checkClaudeFooter(url, mode) {
  const { Window } = await import("happy-dom");
  const win = new Window({ url, width: 1024, height: 682 });
  const doc = win.document;

  const nav = doc.createElement("nav");
  const footer = doc.createElement("div");
  const userBtn = doc.createElement("button");
  if (mode === "1p") userBtn.setAttribute("data-testid", "user-menu-button");
  else userBtn.setAttribute("aria-label", "Settings");
  const nameSpan = doc.createElement("span");
  nameSpan.textContent = mode === "1p" ? "Minna · Free" : "Settings";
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
    ipcRenderer: {
      invoke: async (ch, arg) => {
        ipcCalls.push([ch, arg]);
        if (ch === "cca-claude-portal:get-state") {
          return {
            brandName: "Fixture",
            mode,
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
  const reposition = runPortalPreload(claudePreloadSrc, sandbox);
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
  reposition();
  assert.equal(toggle.getAttribute("data-cca-claude-layout"), "expanded");
  const rWide = getToggleRect(toggle, 682, 93);
  assert.equal(rectsOverlap(rWide, chevronRect), false);
  assert.equal(rectsOverlap(rWide, rightBtnRect), false);

  // An initial zero-width measurement is only a fallback. Re-measure once
  // visible, then invalidate the measured width on host zoom or resize.
  let measuredWidth = 180;
  toggle.getBoundingClientRect = () => ({ width: measuredWidth });
  reposition();
  assert.equal(toggle.getAttribute("data-cca-claude-layout"), "expanded-compact");
  measuredWidth = 93;
  win.dispatchEvent(new win.Event("resize"));
  reposition();
  assert.equal(toggle.getAttribute("data-cca-claude-layout"), "expanded");

  // 3. Very narrow 150px sidebar (gap < 26px) -> never overlaps official icons, docks outside sidebar
  sidebarWidth = 150;
  rightBtnRect = { left: 120, top: 644, right: 146, bottom: 672, width: 26, height: 26 };
  reposition();
  assert.equal(toggle.getAttribute("data-cca-claude-layout"), "collapsed");
  const rNarrow = getToggleRect(toggle, 682);
  assert.equal(rectsOverlap(rNarrow, rightBtnRect), false);
  assert.ok(rNarrow.left >= sidebarWidth + 8, "must dock outside narrow sidebar instead of covering footer");

  // 4. Collapsed 52px icon rail -> docks to the right of the rail, never covers (M) avatar
  railMode = true;
  sidebarWidth = 52;
  reposition();
  assert.equal(toggle.getAttribute("data-cca-claude-layout"), "collapsed");
  const rRail = getToggleRect(toggle, 682);
  assert.equal(rectsOverlap(rRail, userBtn.getBoundingClientRect()), false);
  assert.ok(rRail.left >= 58);

  // 5. Collapsed via overflow:hidden width:0 ancestor (Claude slide/collapse animation) -> does not freeze in place
  railMode = false;
  sidebarWidth = 0;
  nav.style.overflow = "hidden";
  rightBtnRect = { left: 208, top: 644, right: 236, bottom: 672, width: 28, height: 28 };
  reposition();
  assert.equal(toggle.getAttribute("data-cca-claude-layout"), "collapsed");
  assert.equal(toggle.style.left, "12px");
  assert.equal(toggle.style.bottom, "10px");

  await win.happyDOM.close();
}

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
  const reposition = runPortalPreload(codexPreloadSrc, sandbox);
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
  reposition();
  const rB = getToggleRect(toggle, 720);
  assert.equal(rectsOverlap(rB, labelRect), false);
  assert.equal(rectsOverlap(rB, circleRect), false);
  assert.ok(rB.right <= circleRect.left - 4);

  await win.happyDOM.close();
});

test("All 3 clients share inline switch confirmation and Antigravity keeps progress visible while switching", async t => {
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
      ipcRenderer: {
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
    runPortalPreload(claudePreloadSrc, sandbox);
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
    t.after(() => win.happyDOM.close());
    const doc = win.document;
    let configured = false;
    let slot = "official";
    let finishSwitch;
    let progressTimers = 0;
    const listeners = new Map();
    const switchCalls = [];
    const sandbox = {
      window: win,
      document: doc,
      NodeFilter: win.NodeFilter,
      MutationObserver: win.MutationObserver,
      ResizeObserver: win.ResizeObserver,
      setTimeout(fn, delay, ...args) {
        if (delay === 1000) progressTimers++;
        return setTimeout(fn, delay, ...args);
      },
      clearTimeout,
      ipcRenderer: {
        on: (channel, handler) => listeners.set(channel, handler),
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
              actions: [...regularActions(), { id: "website", label: "官网" }],
            };
          }
          if (ch === "cca:ag-portal:open-action") sandbox.opened = arg;
          if (ch === "cca:ag-portal:switch-route") {
            switchCalls.push(arg);
            await new Promise(resolve => { finishSwitch = resolve; });
            slot = arg;
            return { ok: true, activeSlot: arg };
          }
          return { ok: true };
        },
      },
    };
    sandbox.globalThis = sandbox;
    runPortalPreload(agPreloadSrc, sandbox);
    await new Promise((r) => setTimeout(r, 30));

    const shadow = doc.getElementById("cca-ag-portal-host").shadowRoot;
    const panel = shadow.querySelector(".panel");
    trustedClick(win, panel.querySelector(".panel-brand"));
    assert.equal(sandbox.opened, "website");
    assert.equal(panel.querySelectorAll(".link-btn").length, 3);
    await new Promise(resolve => setTimeout(resolve, 0));
    panel.getBoundingClientRect = () => ({
      height: panel.classList.contains("confirming") ? 145 : panel.classList.contains("switching") ? 176 : 227.5,
    });
    const toggle = shadow.querySelector('[data-cca-ag-toggle="1"]');
    const label = shadow.querySelector(".brand-label");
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
    trustedClick(win, toggle);
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(badge.textContent, "未启用");
    assert.equal(badge.getAttribute("data-state"), "standby");
    trustedClick(win, switchBtn);
    assert.equal(confirmBtn.style.display, "");
    assert.match(noteLine.textContent, /^官方订阅 → Fixture 网关，/);
    assert.equal(panel.style.minHeight, "227.5px");
    assert.equal(switchCalls.length, 0);

    trustedClick(win, confirmBtn);
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(switchCalls, ["provider"]);
    const assertCompactPanel = () => {
      assert.equal(noteLine.style.display, "none");
      assert.equal(noteLine.textContent, "");
      const links = shadow.querySelector(".links");
      assert.notEqual(win.getComputedStyle(links).display, "none");
      assert.ok(links.querySelector(".link-btn"));
    };
    const assertSwitching = phase => {
      assert.equal(toggle.getAttribute("aria-expanded"), "true");
      assert.equal(badge.textContent, "切换中");
      assert.equal(progressTimers, 0);
      assert.equal(panel.style.minHeight, "227.5px");
      assert.equal(label.textContent, "切换中");
      assert.notEqual(switchBtn.style.display, "none");
      assert.equal(switchBtn.disabled, true);
      assert.equal(switchBtn.getAttribute("aria-busy"), "true");
      assert.equal(switchBtn.textContent, "正在切换，请勿关闭");
      for (const attr of ["title", "aria-label"]) {
        assert.match(switchBtn.getAttribute(attr), phase);
        assert.match(switchBtn.getAttribute(attr), /请勿关闭 Antigravity/);
      }
      assert.ok(switchBtn.classList.contains("switching"));
      // happy-dom does not paint pseudo-elements. Check the leading spinner rule.
      assert.match(shadow.querySelector("style").textContent,
        /\.pill\.switching::before[^{]*\{[^}]*animation:\s*cca-refresh-spin/);
      assertCompactPanel();
    };
    const restarting = listeners.get("cca:ag-portal:restarting");
    try {
      assertSwitching(/正在读取网关密钥/);
      assert.equal(typeof restarting, "function");
      restarting({}, "official");
      assertSwitching(/正在读取网关密钥/);
      trustedClick(win, toggle);
      assert.equal(toggle.getAttribute("aria-expanded"), "false");
      assert.equal(label.textContent, "切换中");
      restarting({}, "provider");
      trustedClick(win, toggle);
      await new Promise(resolve => setImmediate(resolve));
      assertSwitching(/正在重启语言服务/);
      assert.deepEqual(switchCalls, ["provider"]);
    } finally {
      finishSwitch();
    }
    await new Promise(resolve => setImmediate(resolve));
    restarting({}, "provider");
    assert.equal(switchBtn.disabled, false);
    assert.equal(switchBtn.getAttribute("aria-busy"), "false");
    assert.equal(switchBtn.textContent, "切回官方订阅");
    assert.equal(switchBtn.hasAttribute("title"), false);
    assert.equal(switchBtn.hasAttribute("aria-label"), false);
    assert.equal(switchBtn.classList.contains("switching"), false);
    assert.equal(progressTimers, 0);
    assert.equal(panel.style.minHeight, "");
    assert.equal(badge.textContent, "使用中");
    assertCompactPanel();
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
    assertCompactPanel();
    assert.equal(badge.textContent, "使用中");
    assert.equal(badge.getAttribute("data-state"), "active");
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
            if (ch === "cca:codex-route:switch" && action === "thread-info") return { status: "ok", canSyncLive: true, totalThreads: 1 };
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
    runPortalPreload(enabledCodexSrc, sandbox);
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
    assert.match(noteLine.textContent, /^官方订阅 → Fixture 网关 · api\.fixture\.test。迁移旧会话会重启后端/);
    assert.equal(shadow.querySelector("[data-cca-codex-confirm-secondary]").textContent, "仅切换线路");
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
        ipcRenderer: { invoke: async (channel, arg) => {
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
      runPortalPreload(claudePreloadSrc, sandbox);
      await new Promise((resolve) => setTimeout(resolve, 30));
      const shadow = doc.getElementById("cca-claude-portal-host").shadowRoot;
      if (from === mode) {
        assert.equal(shadow.querySelector(".sub-actions").style.display, "none");
        trustedClick(win, shadow.querySelector(".actions .pill:not(.primary):not(.compact)"));
        assert.equal(shadow.querySelector(".choice-title").textContent, "如何处理旧会话？");
        assert.equal(shadow.querySelector(".actions .primary").textContent, "带上当前对话并切换");
        assert.equal(shadow.querySelector("[data-cca-claude-confirm-secondary]").textContent, "仅切换线路");
        assert.deepEqual(calls, []);
      }
      const action = from === mode ? shadow.querySelector(".actions .primary")
        : [...shadow.querySelectorAll("button")].find(btn => /填入跨线路/.test(btn.textContent));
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
      ipcRenderer: { invoke: async (ch, id) => {
        if (ch.endsWith(":open-action")) sandbox.opened = id;
        if (ch.endsWith(":get-state")) return {mode:"3p", brandName:"Fixture", balanceEnabled:true,
          actions:[{id:"balance",label:"查余额 · 充值"},{id:"usage",label:"使用记录对账"},{id:"keys",label:"API 密钥与分组"},{id:"website",label:"官网"}]};
        if (ch.endsWith(":balance")) return account;
        return true;
      }},
    };
    runPortalPreload(claudePreloadSrc, sandbox);
    await new Promise(resolve => setTimeout(resolve, 40));
    const shadow = win.document.getElementById("cca-claude-portal-host").shadowRoot;
    assert.equal(shadow.querySelector(".brand-label").textContent, "Fixture");
    assert.equal(shadow.querySelector(".balance-row").style.display, "none");
    trustedClick(win, shadow.querySelector(".panel-brand"));
    assert.equal(sandbox.opened, "website");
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
