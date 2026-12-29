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
  const attach = win.Element.prototype.attachShadow;
  win.Element.prototype.attachShadow = function (options) {
    const root = attach.call(this, options);
    if (options.mode === "closed") win.__testField = root;
    return root;
  };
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

test("Shared menu fits empty and partial configurations and fixes the full height", async t => {
  const { api, panel, win } = await mountWidget(t, { onOpenAction: () => {} });
  win.happyDOM.setViewport({ width: 1200, height: 800 });
  const state = { brandName: "Fixture", activeSlot: "provider", showBalance: true, balanceText: "剩余额度 ¥12.34" };
  api.render({ ...state, actions: [] });
  api.openPopover();
  assert.equal(panel.style.height, "");
  assert.equal(panel.querySelectorAll(".link-btn").length, 0);
  assert.match(panel.textContent, /¥12\.34/);
  api.render({ ...state, actions: regularActions().slice(0, 2) });
  assert.equal(panel.style.height, "");
  api.render({ ...state, actions: regularActions() });
  assert.equal(panel.style.height, "233px");
  assert.equal(panel.querySelectorAll(".link-btn").length, 3);
  api.render({ ...state, actions: [] });
  assert.equal(panel.style.height, "");
});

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
  assert.equal(panel.querySelector(".actions button").disabled, true);
  assert.equal(panel.style.left, "8px");
  assert.equal(parseFloat(panel.style.maxHeight) + parseFloat(panel.style.bottom), win.innerHeight - 8);
  const state = { activeSlot: "official", gatewayState: "standby", actions: [{ id: "keys", label: "密钥" }] };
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

test("Regular menu preserves both buttons and only permits settled routes to switch", async t => {
  let switches = 0;
  const { api, panel, win, shadow } = await mountWidget(t, { onSwitch: () => switches++ });
  const route = vm.runInNewContext(widgetSrc + "\nccaPortalRoute");
  const switchBtn = panel.querySelector(".actions button");
  const refresh = panel.querySelector(".refresh");
  api.openPopover();
  for (const [slot, configured, keyStatus, badge, expected, enabled] of [
    ["official", false, "", "未配置", "官方订阅", false],
    ["official", true, "", "未启用", "官方订阅", true],
    ["provider", true, "valid", "使用中", "Fixture 网关", true],
    ["provider", true, "unverified", "使用中", "Fixture 网关（未验证）", true],
    ["provider", false, "missing", "密钥无效", "Fixture 网关（不可用）", true],
    ["provider", true, "invalid", "密钥无效", "Fixture 网关（不可用）", true],
    ["unknown", true, "invalid", "线路未知", "—", false],
    ["official", true, "missing", "未启用", "官方订阅", true],
    ["official", true, "invalid", "未启用", "官方订阅", true],
    ["official", false, "invalid", "未配置", "官方订阅", false],
    ["provider", false, "unverified", "线路未知", "Fixture 网关（未验证）", true],
    ["unknown", true, "", "线路未知", "—", false],
  ]) {
    const state = route({ slot, configured, keyStatus, brand: "Fixture" });
    api.render({ ...state, brandName: "Fixture", actions: regularActions(), errorText: "查看操作详情" });
    assert.equal(panel.querySelector(".badge").textContent, badge);
    assert.equal(panel.querySelector(".badge").dataset.state === "invalid", badge === "密钥无效");
    assert.equal(panel.querySelector(".badge").hidden, false);
    assert.equal(panel.querySelector(".row .val").textContent, expected);
    assert.equal(panel.style.height, "233px");
    assert.equal(switchBtn.disabled, !enabled);
    assert.equal(switchBtn.style.display, "");
    assert.equal(refresh.style.display, "");
    assert.equal(refresh.disabled, false);
    refresh.focus();
    switchBtn.focus();
    assert.equal(shadow.activeElement, enabled ? switchBtn : refresh);
    const count = switches;
    trustedClick(win, switchBtn);
    assert.equal(switches, count + Number(enabled));
  }
});

for (const client of ["codex", "claude", "antigravity"]) {
  test(client + " edits models from the key page without exposing or requiring the saved key", async t => {
    const calls = [];
    const { api, panel, win } = await mountWidget(t, {
      keyClient: client,
      onEditKey: async (mode, data) => {
        if (!data) return { ticket: "fixture", models: { model: "old" } };
        calls.push(JSON.parse(JSON.stringify(data)));
        return "replaced";
      },
      onRefresh: () => {},
    });
    win.happyDOM.setViewport({ width: 1200, height: 800 });
    api.openPopover();
    api.render({ brandName:"Fixture", activeSlot:"official", gatewayState:"standby", canEditKey:true, actions:regularActions() });
    const click = selector => trustedClick(win, panel.querySelector(selector));
    click(".gear");
    await new Promise(resolve => setImmediate(resolve));
    const key = win.__testField.querySelector("input");
    key.value = "fixture-draft";
    click(".edit-models");
    assert.equal(panel.querySelector(".model-footer small").textContent, "同时保存密钥");
    assert.equal(panel.querySelectorAll(".model-form input").length, client === "claude" ? 5 : 1);
    const model = () => panel.querySelector(".model-form input");
    assert.equal(model().value, "old");
    model().value = "unsaved";
    click(".model-footer button:last-child");
    assert.equal(key.value, "fixture-draft");
    key.value = "";
    click(".edit-models");
    assert.equal(model().value, "old");
    const save = panel.querySelector(".model-footer button");
    assert.equal(save.textContent, "保存");
    assert.doesNotMatch(panel.textContent, /返回后保存/);
    assert.equal(save.disabled, true);
    model().value = "";
    model().dispatchEvent(new win.Event("input", {bubbles:true}));
    assert.equal(panel.querySelector(".model-footer button").disabled,true);
    model().value = "new-model";
    model().dispatchEvent(new win.Event("input", {bubbles:true}));
    if (client === "claude") panel.querySelector('[name="opus"]').value = "opus-1[1m]";
    assert.equal(calls.length,0);
    assert.equal(panel.style.height,"233px");
    click(".model-footer button");
    assert.equal(save.textContent, "保存中…");
    assert.equal(save.disabled, true);
    assert.equal(model().disabled, true);
    click(".model-footer button");
    assert.equal(calls.length,1);
    assert.equal(calls[0].key,"");
    assert.equal(calls[0].models.model,"new-model");
    assert.equal(calls[0].models.opus, client === "claude" ? "opus-1[1m]" : undefined);
    assert.deepEqual(Object.keys(calls[0]).sort(),["key","models","ticket"]);
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(panel.classList.contains("editing"), false);
  });

  test(client + " available models retry, deferred save and separate review", async t => {
    const calls = [];
    let refresh = 0, lists = 0;
    const { api, panel, win } = await mountWidget(t, {
      keyClient: client,
      onEditKey: async (mode, data) => {
        if (!data) return { ticket:"fixture", picker:true, models:{model:"old"} };
        calls.push(data.op || "save");
        if (data.op === "models") return ++lists === 1 ? "unavailable" : ["old","new"];
        if (data.op === "review") return {ticket:"review",current:"old",next:"new"};
        if (data.op === "apply") return "replaced";
        assert.equal(data.models.model, "new");
        return "deferred";
      },
      onRefresh: () => { refresh++; },
    });
    const click = async selector => {
      const button = panel.querySelector(selector);
      button.focus();
      trustedClick(win, button);
      await new Promise(resolve => setImmediate(resolve));
    };
    api.openPopover();
    api.render({brandName:"Fixture",activeSlot:"provider",gatewayState:"active",canEditKey:true,actions:regularActions()});
    await click(".gear");
    await click(".edit-models");
    assert.equal(panel.querySelector(".model-form select"), null);
    assert.equal(panel.querySelector(".model-footer button").textContent, "重试");
    await click(".model-footer button");
    const fields = panel.querySelectorAll(".model-form select");
    assert.equal(fields.length, client === "claude" ? 5 : 1);
    fields[0].value = "new";
    fields[0].dispatchEvent(new win.Event("change",{bubbles:true}));
    await click(".model-footer button");
    const pending = panel.querySelector(".pending-config");
    assert.equal(pending.hidden, false);
    assert.equal(refresh, 0);
    await click(".pending-config");
    await click(".review-form button:last-child.pill");
    assert.equal(pending.hidden, false);
    assert.deepEqual(calls, ["models","models","save","review"]);
    await click(".pending-config");
    await click(".review-form .primary");
    assert.equal(pending.hidden, true);
    assert.equal(calls.at(-1), "apply");
    assert.equal(refresh, 1);
  });

  test(client + " model save retains edits when setup needs a key or verification fails", async t => {
    const calls = [];
    const { api, panel, win } = await mountWidget(t, {
      keyClient: client,
      onEditKey: async (mode, data) => {
        if (!data) return { ticket: "fixture", models: { model: "old" } };
        calls.push([mode, data.key, data.models.model]);
        return calls.length === 1 ? "invalid" : "saved";
      },
      onRefresh: () => {},
    });
    const tick = () => new Promise(resolve => setImmediate(resolve));
    const click = selector => trustedClick(win, panel.querySelector(selector));
    api.openPopover();
    api.render({ brandName:"Fixture", activeSlot:"official", gatewayState:"unconfigured", canEditKey:true, actions:regularActions() });
    click(".gear");
    await tick();
    click(".edit-models");
    const model = panel.querySelector(".model-form input");
    model.value = "new-model";
    model.dispatchEvent(new win.Event("input", { bubbles:true }));
    click(".model-footer button");
    assert.equal(calls.length, 0);
    assert.match(panel.querySelector(".key-tip").textContent, /请填写 API 密钥/);
    const key = win.__testField.querySelector("input");
    for (const value of ["bad-key", "new-key"]) {
      key.value = value;
      key.dispatchEvent(new win.Event("input", { bubbles:true }));
      click(".edit-models");
      assert.equal(panel.querySelector(".model-form input").value, "new-model");
      click(".model-footer button");
      await tick();
      if (value === "bad-key") {
        assert.match(panel.querySelector(".key-tip").textContent, /密钥无效/);
        assert.equal(key.value, "");
      }
    }
    assert.deepEqual(calls, [["setup","bad-key","new-model"], ["setup","new-key","new-model"]]);
    assert.equal(panel.classList.contains("editing"), false);
  });
}

test("not-listed with private models keeps the key and a reachable confirmation", async t => {
  const calls = [];
  const { api, panel, win } = await mountWidget(t, {
    keyClient: "codex",
    onEditKey: async (_, data) => {
      if (!data) return { ticket: "masked", picker: true };
      calls.push({ ...data });
      return calls.length === 1 ? "not-listed" : "replaced";
    },
    onRefresh: () => {},
  });
  const click = async selector => {
    trustedClick(win, panel.querySelector(selector));
    await new Promise(resolve => setImmediate(resolve));
  };
  api.openPopover();
  api.render({ activeSlot: "provider", gatewayState: "active", canEditKey: true, actions: regularActions() });
  await click(".gear");
  const key = win.__testField.querySelector("input");
  key.value = "proposed-key";
  key.dispatchEvent(new win.Event("input", { bubbles: true }));
  const submit = panel.querySelector(".key-page .primary");
  let focused = false;
  const focus = submit.focus.bind(submit);
  submit.focus = options => { focused = true; focus(options); };
  await click(".key-page .primary");
  assert.equal(key.value, "proposed-key");
  assert.equal(panel.querySelector(".edit-models").disabled, true);
  assert.equal(submit.disabled, false);
  assert.match(submit.textContent, /仍保留原模型/);
  assert.equal(focused, true);
  await click(".key-page .primary");
  assert.deepEqual(calls, [
    { ticket: "masked", key: "proposed-key" },
    { ticket: "masked", key: "proposed-key", keep: true },
  ]);
  assert.equal(key.value, "");
});

test("not-listed prevents an empty-key retry when a new key and model were submitted", async t => {
  const calls = [];
  const {api,panel,win} = await mountWidget(t, {
    keyClient:"codex",
    onEditKey:async (_, data) => {
      if (!data) return {ticket:"fixture",models:{model:"old"},picker:true};
      if (data.op === "models") return ["old","new"];
      calls.push([data.key,data.models.model]);
      return calls.length===1 ? "not-listed" : "replaced";
    },
    onRefresh:()=>{},
  });
  const click = async selector => {
    trustedClick(win,panel.querySelector(selector));
    await new Promise(resolve=>setImmediate(resolve));
  };
  api.openPopover();
  api.render({activeSlot:"provider",gatewayState:"active",canEditKey:true,actions:regularActions()});
  await click(".gear");
  const key = win.__testField.querySelector("input");
  const type = value=>{
    key.value = value;
    key.dispatchEvent(new win.Event("input",{bubbles:true}));
  };
  type("new-key");
  await click(".edit-models");
  const model = panel.querySelector(".model-form select");
  model.value = "new";
  model.dispatchEvent(new win.Event("change",{bubbles:true}));
  await click(".model-footer button");
  assert.deepEqual(calls,[["new-key","new"]]);
  type("");
  assert.equal(panel.querySelector(".key-page .primary").disabled,true);
  await click(".key-page .primary");
  assert.equal(calls.length,1);
  type("new-key");
  await click(".key-page .primary");
  assert.deepEqual(calls,[["new-key","new"],["new-key","new"]]);
});

test("failed simultaneous key and model edit never retries using the saved key", async t => {
  for (const picker of [true, false]) {
    const calls = [];
    const { api, panel, win } = await mountWidget(t, {
      keyClient: "codex",
      onEditKey: async (_, data) => {
        if (!data) return { ticket: "ticket", models: { model:"old" }, picker };
        if (data.op === "models") return ["old","new"];
        calls.push([data.key, data.models.model]);
        return calls.length === 1 ? "unverified" : "replaced";
      },
      onRefresh: () => {},
    });
    const click = async selector => {
      trustedClick(win, panel.querySelector(selector));
      await new Promise(resolve => setImmediate(resolve));
    };
    api.openPopover();
    api.render({activeSlot:"provider",gatewayState:"active",canEditKey:true,actions:regularActions()});
    await click(".gear");
    const key = win.__testField.querySelector("input");
    const type = () => {
      key.value = "fixture-new";
      key.dispatchEvent(new win.Event("input", {bubbles:true}));
    };
    type();
    await click(".edit-models");
    const model = panel.querySelector(picker ? ".model-form select" : ".model-form input");
    model.value = "new";
    model.dispatchEvent(new win.Event(picker ? "change" : "input", {bubbles:true}));
    await click(".model-footer button");
    assert.deepEqual(calls,[["fixture-new","new"]]);
    assert.equal(key.value, "");
    assert.equal(panel.querySelector(".key-page .primary").disabled, true);
    await click(".key-page .primary");
    assert.equal(calls.length, 1);
    type();
    await click(".key-page .primary");
    assert.deepEqual(calls,[["fixture-new","new"],["fixture-new","new"]]);
  }
});

test("Antigravity group picker saves a launch model without changing a live key", async t => {
  const calls=[];
  const {win,panel,api}=await mountWidget(t,{
    keyClient:"antigravity",
    onEditKey:async()=>({ticket:"mock"}),
    onGroups:async input=>{
      calls.push(input);
      return {revision:"one",groups:["分组 1"],activeGroup:0,changed:input.op==="select",preferred:input.model || "",
        choices:[{index:1,id:"gemini-4-pro",context:128000,efforts:["low","high"]}]};
    },
  });
  const route=vm.runInNewContext(widgetSrc+"\nccaPortalRoute");
  win.happyDOM.setViewport({width:1200,height:800});
  api.render({...route({slot:"provider",configured:true,keyStatus:"valid",brand:"Fixture"}),
    canEditKey:true,actions:regularActions()});
  api.openPopover();
  trustedClick(win,panel.querySelector(".gear"));
  await new Promise(resolve=>setImmediate(resolve));
  trustedClick(win,[...panel.querySelectorAll("button")].find(b=>b.textContent==="分组"));
  const select=panel.querySelector('[aria-label="下次启动模型"]');
  assert.equal(select.hidden,false);
  select.value="gemini-4-pro";
  select.dispatchEvent(new win.Event("change"));
  assert.match(panel.querySelector(".key-tip").textContent,/low\/high/);
  trustedClick(win,panel.querySelector(".key-page .primary"));
  await new Promise(resolve=>setImmediate(resolve));
  assert.deepEqual(structuredClone(calls),[{op:"status"},{op:"select",revision:"one",model:"gemini-4-pro"}]);
  assert.match(panel.querySelector(".key-tip").textContent,/重启后生效/);
  const operation=panel.querySelector('[aria-label="选择密钥分组"]');
  // Even an older main process reporting activeGroup cannot expose LS reloads.
  assert.equal([...operation.options].some(o=>o.value==="-2"),false);
  assert.equal(panel.querySelector('[aria-label="切换当前会话模型"]'),null);
  assert.equal(panel.querySelector(".key-page .primary").disabled,true);
  trustedClick(win,panel.querySelector(".key-page .compact"));
  assert.equal(select.hidden,true);
  assert.notEqual(panel.querySelector(".key-field").style.display,"none");
});

test("an offline secondary remains visible beside a valid AGY launch preference", async t => {
  const {win,panel,api}=await mountWidget(t,{
    keyClient:"antigravity", onEditKey:async()=>({ticket:"mock"}),
    onGroups:async ()=>({revision:"one",groups:["分组 1 · 无访问权限"],preferred:"gemini-4-pro",
      notice:"分组 1 无访问权限。15 秒后重新打开设置可复查。",
      choices:[{index:0,id:"gemini-4-pro",context:128000,efforts:["low","high"]}]}),
  });
  const route=vm.runInNewContext(widgetSrc+"\nccaPortalRoute");
  api.render({...route({slot:"provider",configured:true,keyStatus:"valid",brand:"Fixture"}),
    canEditKey:true,actions:regularActions()});
  api.openPopover();
  trustedClick(win,panel.querySelector(".gear"));
  await new Promise(resolve=>setImmediate(resolve));
  trustedClick(win,[...panel.querySelectorAll("button")].find(b=>b.textContent==="分组"));
  assert.equal(panel.querySelector('[aria-label="下次启动模型"]').value,"gemini-4-pro");
  assert.match(panel.querySelector(".key-tip").textContent,/分组 1.*无访问权限.*15 秒/);
  assert.match(panel.querySelector(".key-tip").textContent,/low\/high/);
  assert.equal(panel.querySelector(".key-page .primary").disabled,true);
});

test("settings use the same inline editor in each state and never submit on badge or cancel", async t => {
  const calls = [];
  let refreshes = 0;
  let response;
  const { api, panel, win } = await mountWidget(t, {
    onEditKey: async (mode, input) => {
      calls.push([mode, Boolean(input)]);
      return input ? response : { ticket: "fixture" };
    },
    onRefresh: () => { refreshes++; },
  });
  const route = vm.runInNewContext(widgetSrc + "\nccaPortalRoute");
  const badge = panel.querySelector(".badge");
  const gear = panel.querySelector(".gear");
  win.happyDOM.setViewport({ width: 1200, height: 800 });
  api.openPopover();
  const input = win.__testField.querySelector("input");
  assert.equal(input.type,"password");
  assert.equal(badge.tagName,"SPAN");
  const tick = () => new Promise(resolve => setImmediate(resolve));
  for (const [slot,configured,keyStatus,mode] of [
    ["official",false,"","setup"],["official",true,"","standby"],["provider",true,"valid","replace"],
    ["provider",true,"invalid","replace"],["provider",false,"missing","replace"],["unknown",true,"",null],
  ]) {
    const view = { ...route({slot,configured,keyStatus,brand:"Fixture"}), actions:regularActions() };
    api.render(view);
    assert.equal(gear.disabled,true);
    api.render({...view,canEditKey:true});
    assert.equal(gear.disabled,!mode);
    const count = calls.length;
    trustedClick(win, badge);
    gear.click();
    assert.equal(calls.length,count);
    trustedClick(win,gear);
    await tick();
    assert.equal(panel.classList.contains("editing"),Boolean(mode));
    if (!mode) continue;
    const submit = panel.querySelector(".key-page .primary");
    const cancel = panel.querySelector(".key-page .compact");
    assert.equal(panel.querySelector(".key-field").shadowRoot, null);
    assert.deepEqual(calls.at(-1),[mode,false]);
    assert.equal(submit.disabled,true);
    const type = () => {
      input.value = "fixture-key";
      input.dispatchEvent(new win.Event("input"));
      assert.equal(submit.disabled,false);
    };
    type();
    trustedClick(win,cancel);
    assert.equal(input.value,"");
    assert.equal(calls.length,count+1);
    trustedClick(win,gear);
    await tick();
    type();
    response = "invalid";
    submit.click();
    assert.equal(calls.length,count+2);
    trustedClick(win,submit);
    trustedClick(win,submit);
    await tick();
    assert.equal(calls.length,count+3);
    assert.equal(input.value,"");
    assert.equal(submit.disabled,true);
    assert.match(panel.querySelector(".key-tip").textContent,/密钥无效/);
    for (const [failure, expected] of [["denied", /分组权限/], ["unverified", /稍后重试/], ["privacy-blocked", /隐私遮罩/]]) {
      response = failure;
      type();
      api.render({...view, activeSlot:"unknown", busy:true, routeChecking:true});
      assert.equal(submit.disabled,true);
      assert.equal(input.value, "fixture-key");
      api.render({...view,canEditKey:true});
      trustedClick(win,submit);
      await tick();
      assert.equal(input.value,"");
      assert.match(panel.querySelector(".key-tip").textContent,expected);
    }
    response = mode === "setup" ? "saved" : "replaced";
    type();
    trustedClick(win,submit);
    await tick();
    assert.equal(panel.classList.contains("editing"),false);
    assert.equal(panel.style.height,"233px");
    assert.deepEqual(calls.at(-1),[mode,true]);
  }
  assert.equal(refreshes,5);
});

test("route watches reconcile a missed first write and ignore stale directory events", async t => {
  const { EventEmitter } = require("node:events");
  const { routeWindow } = require("./portal-main-fixture.cjs");
  const { createRouteEvents } = require("../crates/adapters/shared/portal-main-helpers.cjs");
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), "cca-route-attach-"));
  t.after(() => fs.rmSync(temp, { recursive: true, force: true }));
  const dir = path.join(temp, "profile");
  fs.mkdirSync(dir);
  const file = path.join(dir, "route.json");
  fs.writeFileSync(file, "{}");
  const events = new Map();
  const host = routeWindow(t);
  const routes = createRouteEvents({
    fs: { ...fs, watch(root, opts, receive) {
      events.set(root, receive);
      return Object.assign(new EventEmitter(), { close() { events.delete(root); } });
    } },
    path, trusted: () => true, channel: "changed",
    targets: () => [[dir, name => name === "route.json"]],
  });
  assert.equal(routes.subscribe(host.event), true);
  // No callback for this write. It happened before native event delivery started.
  fs.writeFileSync(file, '{"slot":"provider"}');
  assert.deepEqual(await host.next(), ["changed"]);
  fs.writeFileSync(path.join(dir, "history.jsonl"), "{}");
  events.get(temp)("rename", "profile");
  events.get(dir)("rename", null);
  events.get(dir)("change", "route.json");
  await new Promise(resolve => setTimeout(resolve, 260));
  assert.deepEqual(host.messages, []);
  fs.unlinkSync(file);
  events.get(dir)("rename", "route.json");
  assert.deepEqual(await host.next(), ["changed"]);
  host.event.sender.emit("destroyed");
  assert.equal(events.size, 0);
});

test("verification follows the live destination and credential, never a balance response", async () => {
  const { createRouteVerifier } = require("../crates/adapters/shared/portal-main-helpers.cjs");
  const digest = "a".repeat(64);
  const workers = [];
  const load = name => name === "node:crypto" ? require(name) : {
    Worker: class extends require("node:events").EventEmitter {
      constructor(script, { workerData }) {
        super();
        assert.equal(workerData.request.action, "verification");
        if (workerData.request.route.fingerprint) assert.equal("key" in workerData.request.route, false);
        workers.push(value => this.emit("message", value));
      }
    },
  };
  for (const client of ["claude", "codex", "antigravity"]) {
    const verifier = createRouteVerifier(client, ["C:/fixture/portal-" + digest + ".node", digest], load, "win32");
    const check = (key, url = "https://gateway.example/v1") => verifier.check(url, key);
    let commit;
    const saving = verifier.trackSave(new Promise(done => { commit = done; }));
    const a = check("key-a"), duplicate = check("key-a");
    assert.equal(workers.length, 0, "a changed profile must wait for its receipt");
    commit("replaced");
    await saving;
    assert.equal(workers.length, 1);
    workers.shift()("verified");
    assert.deepEqual(await Promise.all([a, duplicate, check("key-a")]), ["valid", "valid", "valid"]);
    const b = check("key-b");
    const moved = check("key-b", "https://gateway.example/other");
    workers.shift()("valid");
    workers.shift()({ amountCny: 1 });
    assert.equal(await b, "unverified");
    assert.equal(await moved, "unverified");
    const retried = check("key-b");
    workers.shift()("invalid");
    assert.equal(await retried, "invalid");
    verifier.reset();
    const reloaded = check("key-b");
    workers.shift()("valid");
    assert.equal(await reloaded, "valid");
    if (client === "claude") {
      const sealed = verifier.check("https://gateway.example", "b".repeat(64), true);
      workers.shift()("valid");
      assert.equal(await sealed, "valid");
    }
    assert.equal(await check(""), "unverified");
    assert.equal(workers.length, 0);
  }
});

test("native key submissions require the same window, mode and revision and do not echo secrets", async () => {
  const { createKeyEditor } = require("../crates/adapters/shared/portal-main-helpers.cjs");
  const digest = "a".repeat(64), revision = "c".repeat(64);
  const calls = [];
  let output;
  const load = name => {
    if (name === "node:crypto") return require(name);
    assert.equal(name,"node:worker_threads");
    return { Worker: class extends require("node:events").EventEmitter {
      constructor(script, {workerData}) {
        super();
        calls.push(workerData.request);
        queueMicrotask(() => this.emit("message",output));
      }
    }};
  };
  for (const client of ["codex","claude","antigravity"]) {
    const owner = {};
    const edit = createKeyEditor(client,["C:/fixture/portal-"+digest+".node",digest],load,"win32");
    const legacy = createKeyEditor(client,["C:/fixture/manager.exe",digest],load,"win32");
    const yes = () => true;
    const apply = result => result;
    const count = calls.length;
    assert.equal(await legacy("setup",yes,apply,owner),"unavailable");
    assert.equal(await edit("replace",()=>false,apply,owner),"unavailable");
    assert.equal(await edit("replace --arg",yes,apply,owner),"unavailable");
    assert.equal(calls.length,count);
    output = { revision, picker: true, models: null };
    const masked = await edit("replace",yes,apply,owner);
    assert.equal(masked.picker,true);
    assert.equal("models" in masked,false);
    const replacement = {ticket:masked.ticket,key:"proposed-key"};
    output = "not-listed";
    assert.equal(await edit("replace",yes,apply,owner,replacement),"not-listed");
    assert.equal(await edit("replace",yes,apply,owner,{...replacement,key:"",keep:true}),"invalid");
    output = "replaced";
    assert.equal(await edit("replace",yes,apply,owner,{...replacement,keep:true}),"replaced");
    assert.deepEqual(calls.at(-1).submission,{revision,key:"proposed-key",keep:true});
    for (const mode of ["setup","standby","replace"]) {
      output = { revision };
      const { ticket } = await edit(mode,yes,apply,owner);
      assert.ok(ticket);
      const data = {ticket,key:"fixture-key"};
      assert.equal(await edit(mode,yes,apply,{},data),"changed");
      assert.equal(await edit(mode,yes,apply,owner,{ticket,key:"has space"}),"invalid");
      output = "invalid";
      const pending = edit(mode,yes,apply,owner,data);
      assert.equal(await edit(mode,yes,apply,owner,data),"unavailable");
      assert.equal(await pending,"invalid");
      assert.deepEqual(calls.at(-1), {portalClient:client,action:mode,submission:{revision,key:data.key}});
      output = "denied";
      assert.equal(await edit(mode,yes,apply,owner,data),"denied");
      output = mode === "setup" ? "saved" : "replaced";
      assert.equal(await edit(mode,yes,apply,owner,data),output);
      assert.equal(await edit(mode,yes,apply,owner,data),"changed");
    }
    output = { revision, models:{model:"old", key:"not-for-renderer", baseUrl:"https://not-for-renderer.test"} };
    const opened = await edit("standby",yes,apply,owner);
    assert.equal(opened.models.model,"old");
    assert.doesNotMatch(JSON.stringify(opened),/not-for-renderer/);
    const models = {...opened.models,model:"new-model"};
    const submission = {ticket:opened.ticket,key:"",models};
    assert.equal(await edit("standby",yes,apply,owner,{...submission,models:{...models,url:"other"}}),"invalid-model");
    output = "privacy-blocked";
    assert.equal(await edit("standby",yes,apply,owner,submission),"privacy-blocked");
    output = "replaced";
    assert.equal(await edit("standby",yes,apply,owner,submission),"replaced");
    assert.equal(calls.at(-1).submission.models.model,"new-model");
    output = {key:"fixture-key"};
    assert.equal(await edit("setup",yes,apply,owner),"unavailable");
  }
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

test("A broken gateway hides cached credit, late replies, tooltips and reveal controls on every layout", async t => {
  const { api, panel } = await mountWidget(t, { onOpenAction: () => {} });
  const route = vm.runInNewContext(widgetSrc + "\nccaPortalRoute");
  for (const keyStatus of ["missing", "invalid"]) {
    api.render({ ...route({ slot: "official", configured: true, brand: "Fixture", keyStatus }),
      actions: regularActions(), showBalance: true, savedBalance: true, amountMasked: false, remainingText: "¥12.34" });
    assert.equal(panel.querySelector(".badge").textContent, "未启用");
    assert.doesNotMatch(panel.innerHTML, /12\.34/);
    for (const layout of [{ actions: regularActions() }, { actions: regularActions(), separateBalance: true }, { actions: [] }]) {
      const render = (status, amount) => api.render({
        ...layout, ...route({ slot: "provider", configured: true, brand: "Fixture", keyStatus: status }),
        showBalance: true, savedBalance: true, amountMasked: false, canToggleMask: true,
        remainingText: amount, balanceText: "剩余额度：" + amount, balanceUpdatedAt: Date.now(),
        usageDisplay: "今日 ¥3.20", keyName: "团队 A",
      });
      render("valid", "¥12.34");
      assert.match(panel.textContent, /¥12\.34/);
      for (const amount of ["¥12.34", "¥56.78"]) {
        render(keyStatus, amount);
        assert.doesNotMatch(panel.innerHTML, /¥|上次更新|团队 A|剩余额度/);
        assert.equal(panel.querySelector(".balance-action"), null);
        assert.equal(panel.querySelector(".actions button").disabled, false);
        assert.deepEqual(Array.from(panel.querySelectorAll(".link-btn"), b => b.textContent),
          layout.actions.map(item => item.label + "↗"));
        if (layout.actions.length) assert.equal(panel.style.height, "233px");
      }
      render("valid", "¥0.00");
      assert.match(panel.textContent, /¥0\.00/);
    }
  }
});

test("Shared portal labels key names separately from groups and hides sensitive details", async t => {
  const { api, panel } = await mountWidget(t, { onOpenAction: () => {} });
  const data = { activeSlot: "provider", gatewayState: "active", amountMasked: false,
    actions: regularActions(), usageDisplay: "今日 ¥3.20", keyName: "团队 A", groupName: "标准组" };
  api.render(data);
  const labels = () => Array.from(panel.querySelectorAll(".link-field"), el => el.textContent);
  assert.deepEqual(labels(), ["今日消耗：¥3.20", "密钥名称：团队 A"]);
  assert.equal(panel.style.height, "233px");
  api.render({ ...data, keyName: "  ", usageDisplay: "本月 ¥30" });
  assert.deepEqual(labels(), ["用量：本月 ¥30", "密钥分组：标准组"]);
  api.render({ ...data, keyName: "sk-private" });
  assert.doesNotMatch(panel.innerHTML, /sk-private/);
  for (const partial of [{ amountMasked: true }, { activeSlot: "official" }, { activeSlot: "unknown" }]) {
    api.render({ ...data, ...partial });
    assert.deepEqual(labels(), []);
    assert.doesNotMatch(panel.innerHTML, /团队 A|标准组|3\.20/);
  }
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
    win.happyDOM.setViewport({ width: 500, height: 600 });
    api.render(state);
    api.openPopover();
    const confirm = {
      ...state, confirmPending: true,
      ...(handoff && { confirmLabel: "复制当前对话并切换", confirmSecondaryLabel: "仅切换线路" }),
    };
    assert.equal(panel.style.height, "233px");
    api.render(confirm);
    assert.equal(panel.style.height, "233px");
    api.render({ ...confirm, noteText: "请确认目标线路" });
    assert.equal(panel.style.height, "233px");
    win.happyDOM.setViewport({ height: 180 });
    api.positionLayout();
    const limit = parseFloat(panel.style.maxHeight);
    assert.ok(limit > 0 && limit < 233);
    assert.equal(panel.style.minHeight, "");
    win.happyDOM.setViewport({ height: 600 });
    api.positionLayout();
    assert.equal(panel.style.height, "233px");
    assert.ok(parseFloat(panel.style.maxHeight) > 233);
    trustedClick(win, panel.querySelector(".actions .cancel"));
    assert.equal(panel.style.height, "233px");
  });
}

test("transient portal states keep the previous height until the regular link list returns", async t => {
  const { win, api, panel } = await mountWidget(t);
  const state = { activeSlot: "official", actions: regularActions() };
  win.happyDOM.setViewport({ width: 500, height: 600 });
  api.render(state);
  api.openPopover();
  for (const change of [
    { activeSlot: "unknown", actions: [] },
    { separateBalance: true },
    { secondaryActionLabel: "填入跨线路接力上下文" },
    { busy: true },
    { recoverPending: true },
    { errorText: "请刷新重试" },
    { noteText: "正在核对线路" },
    { busy: true, switchHint: "正在重启语言服务，请勿关闭 Antigravity。" },
  ]) {
    api.render({ ...state, ...change });
    assert.equal(panel.style.height, "233px");
    assert.equal(panel.classList.contains("with-extra-row"), Boolean(change.separateBalance || change.secondaryActionLabel));
  }
  api.render(state);
  assert.equal(panel.style.height, "233px");
});

test("header never adds feedback icons and preserves details and layout", async t => {
  const { api, panel } = await mountWidget(t);
  const base = { activeSlot: "provider", keyStatus: "valid", actions: regularActions() };
  api.render(base);
  api.openPopover();
  const head = panel.querySelector(".panel-head");
  const badge = head.querySelector(".badge");
  const detail = panel.querySelector("#cca-portal-feedback");
  const links = () => [...panel.querySelectorAll(".link-btn")].map(b => b.textContent);
  const originalLinks = links();
  assert.equal(originalLinks.length, 3);
  const original = head.textContent;
  for (const message of [
    { noteText: "已切换至网关。若仍显示登录页，请刷新窗口。" },
    { noteText: "对话已复制" },
    { noteText: "线路未保存", feedbackWarning: true },
    { errorText: "系统凭据库读取超时，请稍后重试" },
  ]) {
    api.render({ ...base, ...message });
    assert.equal(head.querySelector("button.feedback"), null);
    assert.equal(head.textContent, original);
    assert.equal(badge.title, message.noteText || message.errorText);
    assert.equal(badge.getAttribute("aria-describedby"), detail.id);
    assert.equal(detail.textContent, badge.title);
    assert.equal(detail.getAttribute("role"), message.errorText ? "alert" : "status");
    assert.deepEqual(links(), originalLinks);
  }
  const pending = { ...base, recoverPending: true, noteText: "切换结果待核对，请点击“核对结果”。" };
  api.render(pending);
  assert.equal(head.querySelector("button.feedback"), null);
  assert.equal(badge.title, "");
  const recover = [...panel.querySelectorAll("button")].find(b => b.textContent === "核对结果");
  assert.equal(recover.title, pending.noteText);
  assert.equal(recover.getAttribute("aria-describedby"), detail.id);
  api.render({ ...base, confirmPending: true, noteText: "确认前需查看这段说明" });
  assert.equal(panel.querySelector(".note-line").style.display, "block");
  api.render(base);
  assert.equal(detail.textContent, "");
  assert.equal(badge.title, "");
  assert.equal(badge.hasAttribute("aria-describedby"), false);
  assert.equal(recover.hasAttribute("aria-describedby"), false);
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
    activeSlot: "provider", confirmPending: true, confirmAlternatives: true, secondaryActionLabel: "迁移旧会话",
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
  assert.match(panel.querySelector(".choice-title").textContent, /如何处理旧会话？/);
  assert.ok(panel.classList.contains("confirming"));
  const visible = [...panel.querySelectorAll(".actions button")].filter(btn => btn.style.display !== "none");
  assert.deepEqual(visible.map(btn => btn.textContent), ["迁移并切换", "仅切换线路", "取消"]);
  api.render({ activeSlot: "provider" });
  assert.equal(tools.style.display, "none");
  assert.equal(panel.querySelector(".conversation-toggle"), null);
  api.render(state);
  assert.equal(row.getAttribute("aria-expanded"), "false");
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

    // A disabled switch keeps its place without dispatching IPC.
    assert.equal(badge.textContent, "未配置");
    assert.equal(badge.getAttribute("data-state"), "unconfigured");
    trustedClick(win, switchBtn);
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(switchBtn.style.display, "");
    assert.equal(switchBtn.disabled, true);
    assert.equal(errLine.textContent, "");
    assert.equal(confirmBtn.style.display, "none");
    assert.equal(switchPayloads.length, 0);

    // Configured on official -> badge "未启用", inline 2-step confirmation with unified Fixture 网关 wording
    saved3p = true;
    trustedClick(win, shadow.querySelector('[data-cca-claude-toggle="1"]'));
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(badge.textContent, "未启用");
    assert.equal(badge.getAttribute("data-state"), "standby");
    trustedClick(win, switchBtn);
    await new Promise(resolve => setImmediate(resolve));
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
    const toggle = shadow.querySelector('[data-cca-ag-toggle="1"]');
    const label = shadow.querySelector(".brand-label");
    const badge = shadow.querySelector(".badge");
    const switchBtn = shadow.querySelector(".actions .pill:not(.primary):not(.compact)");
    const confirmBtn = shadow.querySelector(".actions .pill.primary");
    const errLine = shadow.querySelector(".error-line");
    const noteLine = shadow.querySelector(".note-line");

    // A disabled switch keeps its place without dispatching IPC.
    assert.equal(badge.textContent, "未配置");
    assert.equal(badge.getAttribute("data-state"), "unconfigured");
    trustedClick(win, switchBtn);
    assert.equal(switchBtn.style.display, "");
    assert.equal(switchBtn.disabled, true);
    assert.equal(errLine.textContent, "");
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
    assert.equal(panel.style.height, "233px");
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
      assert.equal(badge.textContent, "未启用");
      assert.equal(progressTimers, 0);
      assert.equal(panel.style.height, "233px");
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
    assert.equal(panel.style.height, "233px");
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
        await new Promise(resolve => setImmediate(resolve));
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
  ["balance only", 12.34, [["剩余额度：¥12.34", "充值", "↗"], ["使用记录对账", "↗"], ["API 密钥与分组", "↗"]]],
  ["negative legacy CNY", -5.2, [["剩余额度：-¥5.20", "充值", "↗"], ["使用记录对账", "↗"], ["API 密钥与分组", "↗"]]],
  ["negative CNY", {amountCny:-5.2}, [["剩余额度：-¥5.20", "充值", "↗"], ["使用记录对账", "↗"], ["API 密钥与分组", "↗"]]],
  ["negative USD", {currency:"USD",amount:-5.2}, [["剩余额度：-$5.20", "充值", "↗"], ["使用记录对账", "↗"], ["API 密钥与分组", "↗"]]],
  ["all", {amountCny:0, usageDisplay:"今日 ¥0.00", groupName:"团队 A"},
    [["剩余额度：¥0.00", "充值", "↗"], ["今日消耗：¥0.00", "记录", "↗"], ["密钥分组：团队 A", "密钥", "↗"]]],
  ["group only", {groupName:"团队 A", usageDisplay:"  "},
    [["查余额 · 充值", "↗"], ["使用记录对账", "↗"], ["密钥分组：团队 A", "密钥", "↗"]]],
  ["usage only", {usageDisplay:"今日 120 tokens", groupName:"sk-private"},
    [["查余额 · 充值", "↗"], ["用量：今日 120 tokens", "记录", "↗"], ["API 密钥与分组", "↗"]]],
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
        if (ch.endsWith(":get-state")) return {mode:"3p", brandName:"Fixture", hasSaved3pProfile:true, balanceEnabled:true,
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
    assert.doesNotMatch(shadow.innerHTML, /5\.20/);
    assert.match(shadow.querySelector(".link-btn").textContent, /查余额 · 充值/);
  });
}
