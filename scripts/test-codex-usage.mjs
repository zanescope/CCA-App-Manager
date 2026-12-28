// SPDX-License-Identifier: AGPL-3.0-only
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { Window } from "happy-dom";

const read = path => readFileSync(new URL("../" + path, import.meta.url), "utf8");
const script = read("crates/adapters/codex/src/usage_menu.js");
function usageLabels(locale) {
  const pack = JSON.parse(read("crates/foundation/i18n-pack/packs/codex." + locale + ".json"));
  assert.equal(pack.locale, locale);
  return Object.fromEntries(pack.entries.filter(r => r.key.startsWith("ui.usage."))
    .map(r => [r.key.slice("ui.usage.".length), r.target]));
}
const labels = usageLabels("zh-CN");

// The visible fields come from source.heading, rows[].label and rows[].value.text.
// Preserve the renderer's menu roles, tabular spans and separate action.
const popover = `<div role="menu" class="w-65">
  <div>Usage source: Your Pro plan</div>
  <div data-menu-row-content><span>Weekly limit</span><span class="tabular-nums">47% left</span></div>
  <div data-menu-row-content><span>Credits</span><span class="tabular-nums">0 credits</span></div>
  <div role="menuitem"><div data-menu-row-content>管理用量</div></div>
</div>`;

function mount(t, { hostname = "-", isMainFrame = true, html = "", translations = labels } = {}) {
  const win = new Window();
  t.after(() => win.close());
  win.document.body.innerHTML = html;
  const run = new Function("process", "location", "document", "NodeFilter", "MutationObserver", "labels",
    "(" + script + ")(labels);");
  run({ isMainFrame }, { protocol: "app:", hostname }, win.document, win.NodeFilter, win.MutationObserver, translations);
  return win;
}

test("localize the screenshot and refresh a reused text node without replacing controls", async t => {
  const win = mount(t);
  const body = win.document.body;
  body.innerHTML = popover;
  const action = body.querySelector('[role="menuitem"]');
  const [percent, balance] = body.querySelectorAll(".tabular-nums");
  await win.happyDOM.waitUntilComplete();
  assert.match(body.textContent, /用量来源：你的 Pro 套餐/);
  assert.match(body.textContent, /每周用量上限剩余 47%/);
  assert.match(body.textContent, /可用额度0 点额度/);
  percent.firstChild.data = "  9.5% left ";
  balance.firstChild.data = "1,204.50 credits";
  await win.happyDOM.waitUntilComplete();
  assert.equal(percent.textContent, "  剩余 9.5% ");
  assert.equal(balance.textContent, "1,204.50 点额度");
  assert.equal(body.querySelector('[role="menuitem"]'), action);
  body.innerHTML = popover.replace("Weekly limit", "5-hour limit")
    .replace("0 credits", "1 credit").replace("Pro", "Plus").replace("管理用量", "Manage usage");
  await win.happyDOM.waitUntilComplete();
  assert.match(body.textContent, /你的 Plus 套餐/);
  assert.match(body.textContent, /5 小时用量上限剩余 47%/);
  assert.match(body.textContent, /可用额度1 点额度/);
});

test("leave unrelated menus, chat, code, user input and unknown plan names intact", t => {
  const extra = '<pre>Weekly limit</pre><code>Credits</code><div contenteditable="true">1 credit</div>';
  const { document } = mount(t, { html: '<p>47% left</p>' + popover.replace("管理用量", "退出")
    + popover.replace("Your Pro plan", "Your Labs plan") });
  const menus = document.querySelectorAll('[role="menu"]');
  assert.equal(document.querySelector("p").textContent, "47% left");
  assert.match(menus[0].textContent, /Weekly limit47% left/);
  assert.match(menus[1].textContent, /Usage source: Your Labs plan/);
  assert.match(menus[1].textContent, /剩余 47%/);
  const withEditor = mount(t, { html: popover.replace("Weekly limit", extra) });
  for (const el of withEditor.document.querySelectorAll("pre,code,[contenteditable]")) {
    assert.match(el.textContent, /^(Weekly limit|Credits|1 credit)$/);
  }
});

test("do not install on an unrelated page or subframe", t => {
  for (const opts of [{ hostname: "other" }, { isMainFrame: false }]) {
    const { document } = mount(t, { ...opts, html: popover });
    assert.match(document.body.textContent, /Weekly limit47% left/);
  }
});

const credits = "Credits let you keep working after you reach a plan limit.";
const tip = text => `<div data-radix-popper-content-wrapper>
  <div class="Tooltip-gfb6zR" data-side="right">
    <div class="max-w-64 text-pretty text-start">${text}</div>
    <span role="tooltip">${text}</span>
  </div></div>`;

test("translate both detached hover copies and reused countdown nodes", async t => {
  const win = mount(t, { html: popover });
  const body = win.document.body;
  for (let i = 0; i < 4; i++) {
    body.insertAdjacentHTML("beforeend", tip(credits));
    const portal = body.lastElementChild;
    await win.happyDOM.waitUntilComplete();
    const nodes = [...portal.querySelectorAll('.text-start,[role="tooltip"]')];
    assert.equal(nodes.length, 2);
    for (const node of nodes) assert.equal(node.textContent, "达到套餐用量上限后，仍可使用额度继续工作。");
    for (const [original, expected] of [
      ["Resets in 4d 19h", "4 天 19 小时后重置"],
      ["Resets in 4 days, 19 hours and 2 minutes", "4 天 19 小时 2 分钟后重置"],
      ["Resets in 3h\u00a005m", "3 小时 05 分钟后重置"],
      ["Resets in 1m 2s", "1 分钟 2 秒后重置"],
      ["Resets in 30s", "30 秒后重置"],
      ["Resets in 1h 2d", "Resets in 1h 2d"],
      ["Resets in {duration}", "Resets in {duration}"],
      ["Resets in 4d 19h for others", "Resets in 4d 19h for others"],
      [credits, "达到套餐用量上限后，仍可使用额度继续工作。"],
    ]) {
      for (const node of nodes) node.firstChild.data = original;
      await win.happyDOM.waitUntilComplete();
      for (const node of nodes) assert.equal(node.textContent, expected);
    }
    portal.remove();
  }
});

for (const [locale, plan, weekly, balance, hint] of [
  ["zh-TW", "訂閱方案", "每週用量上限", "點數餘額", "達到訂閱方案的用量上限後，仍可使用點數繼續工作。"],
  ["zh-HK", "訂閱計劃", "每週用量限額", "積分餘額", "達到訂閱計劃的用量限額後，仍可使用積分繼續工作。"],
]) {
  test(locale + " keeps regional usage labels and both hover copies after row changes", async t => {
    const win = mount(t, { html: popover, translations: usageLabels(locale) });
    const body = win.document.body;
    const menu = body.querySelector('[role="menu"]');
    assert.equal(menu.children[0].textContent, "用量來源：你的 Pro " + plan);
    assert.equal(menu.children[1].textContent, weekly + "剩餘 47%");
    assert.equal(menu.children[2].textContent, balance + "0 點");
    for (let i = 0; i < 2; i++) {
      body.insertAdjacentHTML("beforeend", tip(credits));
      const portal = body.lastElementChild;
      const nodes = portal.querySelectorAll('.text-start,[role="tooltip"]');
      assert.equal(nodes.length, 2);
      await win.happyDOM.waitUntilComplete();
      for (const node of nodes) assert.equal(node.textContent, hint);
      for (const [text, expected] of [
        ["Resets in 4d 19h", "4 天 19 小時後重設"],
        ["Resets in 5m 9s", "5 分鐘 9 秒後重設"],
        [credits, hint],
      ]) {
        for (const node of nodes) node.firstChild.data = text;
        await win.happyDOM.waitUntilComplete();
        for (const node of nodes) assert.equal(node.textContent, expected);
      }
      portal.remove();
    }
  });
}

test("account detail rows do not need Manage usage and never translate sibling actions", async t => {
  const win = mount(t, { html: tip(credits) });
  const body = win.document.body;
  for (const heading of ["Usage", "使用情况", "使用情況", "使用量", "用量"]) {
    body.insertAdjacentHTML("beforeend", '<div role="menu"><div role="menuitem">' + heading + '</div>' +
      '<div role="menuitem">Credits</div><div data-menu-row-content><span>Workspace</span>' +
      '<span class="tabular-nums">17% left</span></div></div>');
    const menu = body.lastElementChild;
    const hint = body.querySelector(".text-start");
    hint.textContent = "Resets in 2d 8h";
    await win.happyDOM.waitUntilComplete();
    assert.equal(hint.textContent, "Resets in 2d 8h");
    menu.insertAdjacentHTML("beforeend", '<div data-menu-row-content><span aria-hidden="true"></span>' +
      '<span>5-hour limit</span><span class="tabular-nums">9% left</span></div>');
    const row = menu.lastElementChild;
    await win.happyDOM.waitUntilComplete();
    assert.equal(row.textContent, "5 小时用量上限剩余 9%");
    assert.equal(hint.textContent, "2 天 8 小时后重置");
    hint.firstChild.data = "Resets in 15m";
    row.lastElementChild.firstChild.data = "8.5% left";
    await win.happyDOM.waitUntilComplete();
    assert.equal(hint.textContent, "15 分钟后重置");
    assert.equal(row.textContent, "5 小时用量上限剩余 8.5%");
    assert.equal(menu.children[1].textContent, "Credits");
    assert.equal(menu.children[2].textContent, "Workspace17% left");
    menu.remove();
  }
});

test("wait for usage rows and manage action, leave regular text and editors alone", async t => {
  const win = mount(t, { html: tip(credits) + "<p>" + credits + "</p>" +
    "<pre>" + tip(credits) + "</pre>" + '<div contenteditable="true">' + tip(credits) + '</div>' });
  const body = win.document.body;
  const visible = body.querySelector(".text-start");
  assert.equal(visible.textContent, credits);
  body.insertAdjacentHTML("beforeend", popover.replace("管理用量", "其他"));
  await win.happyDOM.waitUntilComplete();
  assert.equal(visible.textContent, credits);
  body.querySelector('[role="menuitem"]').textContent = "管理用量";
  await win.happyDOM.waitUntilComplete();
  assert.equal(visible.textContent, labels.creditsHint);
  for (const el of body.querySelectorAll("p, pre .text-start, [contenteditable] .text-start")) {
    assert.equal(el.textContent, credits);
  }
  body.querySelector('[role="menu"]').remove();
  visible.textContent = "Resets in 4d 19h";
  await win.happyDOM.waitUntilComplete();
  assert.equal(visible.textContent, "Resets in 4d 19h");
});

test("traditional manage actions identify the usage popover without changing the action", t => {
  for (const action of ["管理使用量","管理使用情況"]) {
    const { document } = mount(t, { html: popover.replace("管理用量", action), translations: usageLabels("zh-TW") });
    assert.equal(document.querySelector('[role="menuitem"]').textContent, action);
    assert.doesNotMatch(document.body.textContent, /Weekly limit|47% left/);
  }
});
