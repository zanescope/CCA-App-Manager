// SPDX-License-Identifier: AGPL-3.0-only
// Scoped formatter regressions and optional checks against the stock Codex 26.1212.32238 webview.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { gunzipSync } from "node:zlib";
import React from "react";
import * as jsxRuntime from "react/jsx-runtime";
import { renderToStaticMarkup } from "react-dom/server";

const source = fs.readFileSync(new URL("../crates/adapters/codex/src/renderer_locale.js", import.meta.url), "utf8");
const modules = {
  "zh-CN": "71f1d95e9ece57fee120a255af3e346e65953927548f56bc7f1d0aeb0264964f",
  "zh-TW": "6b4ac8cc5f943814f6382853833e3ade9aeabefc8a3205503a83d9ce0486fbc4",
  "zh-HK": "49e1e84d5d744a32db1867fc7ea56f3fc866d31cb0d6180992cf5a9bc72eb1ef",
};

const contextID = "composer.contextWindowUsageTooltip";
const tokenLabelIDs = [
  contextID, "tabThumbnail.goal.tokens",
  "chatgpt.profile.usage.tooltip.activity",
  "chatgpt.profile.usage.tooltip.cumulative",
  "chatgpt.profile.usage.tooltip.daily",
  "chatgpt.profile.usage.tooltip.summary_multiline",
  "chatgpt.profile.usage.tooltip.weekly",
  "mcp.stats.tools",
  "pages.personMention.profileTokensWithEmphasis",
  "security.scanDetail.inputTokens.cached",
  "security.scanDetail.inputTokens.value",
  "security.scanDetail.outputTokens.value",
  "security.scanDetail.tokenUsage.partial",
  "security.scanDetail.tokenUsage.total",
  "settings.automations.saveTooltip.requirement.promptTooLong",
  "settings.usage.billing.chart.tooltip.tokens",
];

function labelsFor(locale) {
  const dir = process.env.CCA_PACK_DIR ?? new URL("../crates/foundation/i18n-pack/packs/", import.meta.url);
  const name = "codex." + locale + ".json";
  const pack = JSON.parse(fs.readFileSync(typeof dir === "string" ? path.join(dir, name) : new URL(name, dir)));
  const prefix = "ui.renderer.";
  return Object.fromEntries(pack.entries.filter(e => e.key.startsWith(prefix))
    .map(e => [e.key.slice(prefix.length), e.target]));
}

function runPreload(locale, labels, contextBridge) {
  new Function("process", "location", "require", "locale", "labels", "(" + source + ")(locale,labels)")(
    { isMainFrame: true }, { protocol: "app:", hostname: "-" }, () => ({ contextBridge }), locale, labels);
}

function makeRuntime(locale) {
  const intl = {
    locale, formatNumber: (n, opts) => new Intl.NumberFormat(locale, opts).format(n),
    formatMessage: descriptor => descriptor.id,
  };
  const libs = {
    AVZA: React, YTz9: jsxRuntime, oe1D: { A: () => intl },
    gqQv: { e: (ctx, n) => ctx.formatNumber(n, { notation: "compact", maximumFractionDigits: 1 }) },
  };
  const example = (_m, out, load) => {
    out.intl = load("oe1D").A();
    out.react = load("YTz9");
    out.card = load("gqQv").e;
  };
  const runtime = dep => libs[dep];
  return Object.assign(runtime, {
    f: { j() {} }, c: {},
    m: {
      SozK: example, Adh7: example, gLzt: example, other: example,
      Ab4H(_m, out, load) {
        load.d(out, { E: () => props => props.intl.formatNumber(props.tokens, { notation: "compact" }) });
      },
    },
    d(out, getters) {
      for (const [key, get] of Object.entries(getters)) Object.defineProperty(out, key, { get, enumerable: true });
    },
    u: id => "assets/async/" + id + "." +
      ({ 76875: "6671f84ec3", 529612: "8814c7e874", 446288: "32324eea37",
        330499: "26b9fbd051", 584510: "c4c1122e76" })[id] + ".js",
    load(name) {
      const out = {};
      runtime.m[name]({}, out, runtime);
      return out;
    },
  });
}

test("all localized token amounts omit classifiers without changing the tool count", () => {
  for (const locale of Object.keys(modules)) {
    const labels = labelsFor(locale);
    for (const id of tokenLabelIDs) {
      assert.match(labels[id], /\bToken\b/, locale + " " + id);
      assert.doesNotMatch(labels[id], /[个個]\s*(?:tokens?|令牌|權杖|詞元|词元)|\{limit, number\}\s*[个個]/i, id);
    }
    assert.match(labels["mcp.stats.tools"], /# [个個]工具/);
    assert.match(labels["pages.personMention.profileTokensWithEmphasis"], /<value>\{tokens\}<\/value> Token/);
    assert.match(labels[contextID], /\{usedTokens\}K \/ \{contextWindow\}K Token$/);
    assert.equal(labels["tabThumbnail.goal.tokens"], "{used} / {budget} Token");
  }
});

test("token counts use K/M/B only inside vetted Codex components", async () => {
  for (const locale of Object.keys(modules)) {
    const runtime = makeRuntime(locale);
    let ready;
    runPreload(locale, labelsFor(locale), {
      executeInMainWorld({ func, args: [, id, labels] }) {
        const url = "data:text/javascript,export const __webpack_modules__={" + id + "() {}}";
        func(url, id, labels);
        ready = import(url).then(m => m.__webpack_modules__[id]({}, {}, runtime));
      },
    });
    await ready;
    const stock = runtime.load("other").intl;
    const goal = runtime.load("SozK").intl;
    const card = runtime.load("Adh7").card;
    const Stats = runtime.load("Ab4H").E;
    assert.equal(renderToStaticMarkup(React.createElement(Stats, { intl: stock, tokens: 1200000 })), "1.2M");
    assert.equal(runtime.load("gLzt").intl.formatNumber(26100, { notation: "compact" }), "26.1K");
    assert.equal(stock, runtime("oe1D").A());
    assert.equal(runtime.load("other").react, jsxRuntime);
    for (const [n, expected] of [[0, "0"], [9322, "9,322"], [9999, "9,999"], [10000, "10K"],
      [59112, "59.1K"], [999949, "999.9K"], [999950, "1M"], [1000000, "1M"],
      [999950000, "1B"], [1200000000, "1.2B"]]) {
      assert.equal(goal.formatNumber(n, { notation: "compact" }), expected);
      assert.equal(card(stock, n), expected);
      for (const opts of [undefined, { style: "currency", currency: "HKD", notation: "compact" },
        { style: "percent" }]) assert.equal(goal.formatNumber(n, opts), stock.formatNumber(n, opts));
    }
    assert.equal(goal.formatNumber(59112.5, { notation: "compact" }), stock.formatNumber(59112.5, { notation: "compact" }));
    assert.equal(stock.formatNumber(59000, { notation: "compact" }),
      new Intl.NumberFormat(locale, { notation: "compact" }).format(59000));
    const pending = [Promise.resolve().then(() => { runtime.m.z6Yf = runtime.m.other; })];
    runtime.f.ccaTokenCounts(76875, pending);
    await Promise.all(pending);
    const composer = runtime.load("z6Yf");
    assert.equal(composer.intl, goal);
    const original = jsxRuntime.jsx("span", { id: contextID, children: "1000K" });
    const orphan = composer.react.jsx("span", original.props);
    assert.equal(renderToStaticMarkup(orphan), renderToStaticMarkup(original));
  }
});

function stockReader(file) {
  const bytes = fs.readFileSync(file);
  const start = 8 + bytes.readUInt32LE(4);
  const tree = JSON.parse(bytes.subarray(16, 16 + bytes.readUInt32LE(12)));
  return name => {
    const item = ("webview/" + name).split("/").reduce((dir, k) => dir.files[k], tree);
    assert.ok(item && !item.unpacked && !item.link);
    return bytes.subarray(start + Number(item.offset), start + Number(item.offset) + item.size);
  };
}

test("exercise the three stock locale modules with their actual compressed keys and values", {
  skip: !process.env.CCA_CODEX_WEBVIEW_ASAR && "Set CCA_CODEX_WEBVIEW_ASAR",
}, async t => {
  const read = stockReader(process.env.CCA_CODEX_WEBVIEW_ASAR);
  const pinnedSource = (filename, digest) => {
    const buf = read("assets/" + filename);
    assert.equal(createHash("sha256").update(buf).digest("hex"), digest);
    return buf.toString();
  };
  const bootstrap = pinnedSource("348410.8860f25ccb.js", "a7d5472443b6f47e230ad3e5f97c324d64a25b395b3449e3483b7e44075533e1");
  const composer = pinnedSource("async/76875.6671f84ec3.js", "5ad42dbd06c398032ff390d8e2082cd5d864b182f58790860ddee58bccadceba");
  const loader = bootstrap.slice(bootstrap.indexOf("u.f={}"), bootstrap.indexOf(",u.miniCssF="));
  const component = composer.slice(composer.indexOf("function l_(e)"), composer.indexOf("var lD=n(\"ze0a\")"));
  assert.match(component, /Math\.round\(f\.usedTokens\/1e3\)/);
  assert.ok(composer.includes("(0,o.jsx)(l_,{contextUsage:D})"));
  const keys = JSON.parse(gunzipSync(read("assets/locales/keys.71a9de011b4456bd.json.codex-gzip")));
  assert.equal(keys.filter(k => k.startsWith("quickChat.")).length, 43);
  assert.ok(!keys.includes("codex.commandMenuTitle.quickChat"));
  t.mock.method(globalThis, "fetch", async name => {
    assert.match(name, /^assets\/locales\/[\w.-]+\.json\.codex-gzip$/);
    return new Response(read(name));
  });

  for (const [locale, digest] of Object.entries(modules)) {
    const labels = labelsFor(locale);
    assert.equal(Object.keys(labels).length, 101);
    let moduleURL, id;
    const contextBridge = {
      executeInMainWorld({ func, args: [url, key, changes] }) {
        assert.ok(url.startsWith("app://-/assets/async/"));
        const bytes = read(url.slice("app://-/".length));
        // Never evaluate a different module from a user-supplied archive.
        assert.equal(createHash("sha256").update(bytes).digest("hex"), digest);
        moduleURL = "data:text/javascript;base64," + bytes.toString("base64");
        id = key;
        const install = new Function("return (" + func.toString() + ")")();
        install(moduleURL, id, structuredClone(changes));
      },
    };
    runPreload(locale, labels, contextBridge);
    const { __webpack_modules__: factories } = await import(moduleURL);
    const exports = {};
    const runtime = makeRuntime(locale);
    new Function("u", loader.replace("if(u.u=", "u.u="))(runtime);
    runtime.f.j = (chunk, pending) => {
      if (chunk === 76875) pending.push(Promise.resolve().then(() => {
        // Render the real memoized context tooltip. Only the external number,
        // icon and overlay components are substituted in the offline harness.
        runtime.m.z6Yf = new Function("module", "exports", "n", `
          const o=n("YTz9"), h=n("oe1D"), a={c:sz=>Array(sz).fill(Symbol.for("react.memo_cache_sentinel"))},
            Y={A:({id})=>id}, Q={G:({value})=>value}, lE={G:()=>null}, eR={m:({content})=>content};
          ${component}
          exports.View=({usage:D})=>(0,o.jsx)(l_,{contextUsage:D});
        `);
      }));
    };
    await new Promise((resolve, reject) => {
      factories[id]({}, exports, Object.assign(runtime, {
        p: "", r() {},
        a(module, load) { load(null, error => error ? reject(error) : resolve()); },
      }));
    });
    await runtime.e(76875);
    const { View } = runtime.load("z6Yf");
    for (const [usedTokens, contextWindow, text] of [[59000, 1000000, "59K / 1M Token"],
      [811, 20000, "811 / 20K Token"], [6648, 20000, "6,648 / 20K Token"],
      [9999, 10000, "9,999 / 10K Token"], [97000, 258000, "97K / 258K Token"],
      [9322, 1000000, "9,322 / 1M Token"], [58221, 1500000000, "58.2K / 1.5B Token"]]) {
      const html = renderToStaticMarkup(React.createElement(View, { usage: { usedTokens, contextWindow, percent: 6 } }));
      assert.ok(html.includes(text), html);
    }
    const actual = exports.default;
    assert.equal(Object.keys(actual).length, keys.length);
    for (const [key, value] of Object.entries(labels)) assert.equal(actual[key], value, key);
    assert.equal(actual["settings.usage.surface.exec"], "Exec");
    assert.equal(actual["codex.ambientUsage.menu.heading"], "用量");
    assert.match(actual["appUpdate.relaunchNotice.titleMinutes"], /# (分钟|分鐘)/);
    assert.ok(!Object.values(actual).some(t => /點點數|点点数|資料資料夾|電子電子郵件|細節細節|系統系統匣/.test(t)));
    for (const k of keys.filter(k => k.startsWith("quickChat."))) assert.match(actual[k], /[一-鿿]/u, k);
    assert.equal(actual["composer.mode.local.reasoning.pro.label"], "Pro");
    assert.equal(actual["composer.mode.local.reasoning.ultra.label.fixed"], "Ultra");
    assert.equal(actual["composer.mode.local.reasoning.persistent.label.fixed"], "Persistent");
  }
});
