// SPDX-License-Identifier: AGPL-3.0-only
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { Window } from "happy-dom";
import vm from "node:vm";

const script = readFileSync(new URL("../crates/adapters/claude/src/subscription_tokens.js", import.meta.url), "utf8");
const formatter = readFileSync(new URL("../crates/adapters/claude/src/token_count.js", import.meta.url), "utf8");
const tick = () => new Promise(resolve => setTimeout(resolve, 25));

async function open(t, locale, options = {}) {
  const window = new Window({url:options.url || "https://claude.ai/new"});
  t.after(() => window.happyDOM.close());
  const {document, MutationObserver} = window;
  vm.runInNewContext(formatter + "\n(" + script + "\n)()", {
    window, document, MutationObserver, process: {isMainFrame:options.main !== false},
  });
  await tick();
  return {document, get: selector => document.querySelector(selector).textContent};
}

const locales = ["zh-CN", "zh-TW", "zh-HK"];
test("Claude uses the raw token count and promotes K/M/B at rounding boundaries", () => {
  const format = vm.runInNewContext(formatter + "\nccaClaudeTokenCount");
  for (const [value, label] of [[0, "0"], [9322, "9,322"], [9999, "9,999"], [10000, "10K"],
    [59000, "59K"], [58192, "58.2K"], [999949, "999.9K"], [999950, "1M"], [1000000, "1M"],
    [999950000, "1B"], [1500000000, "1.5B"]]) assert.equal(format(value), label);
});

for (const locale of locales) {
  test(locale + " limits compact numbers to subscription token readouts and handles refresh", async t => {
    const {document, get} = await open(t, locale);
    const unit = locale === "zh-CN" ? "万" : "萬";
    document.body.insertAdjacentHTML("beforeend",
      '<aside><div><span>上下文</span><div><span id="total" class="tabular-nums">5.9' + unit + ' / 100' + unit + '</span></div>' +
      '<div><span>Messages</span><span id="row" class="tabular-nums">2.6' + unit + '</span><span id="rate" class="tabular-nums">2.6%</span></div>' +
      '<span id="exact" class="tabular-nums">9,322</span></div>' +
      '<div id="money" class="tabular-nums">1.2' + unit + '</div></aside>' +
      '<button id="explicit">10億 Token</button>' +
      '<div data-message-id="fixture"><button id="chat">10億 Token</button></div>');
    await tick();
    assert.equal(get("#total"), "59K / 1M");
    assert.equal(get("#row"), "26K");
    assert.equal(get("#rate"), "2.6%");
    assert.equal(get("#exact"), "9,322");
    assert.equal(get("#money"), "1.2" + unit);
    assert.equal(get("#chat"), "10億 Token");
    assert.equal(get("#explicit"), "1B Token");
    const row = document.querySelector("#row").firstChild;
    row.data = "90.8" + unit;
    await tick();
    assert.equal(row.data, "908K");
    row.data = "3,652";
    await tick();
    assert.equal(row.data, "3,652");
  });
}
