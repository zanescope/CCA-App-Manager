// SPDX-License-Identifier: AGPL-3.0-only
// Scoped formatter regressions for pinned Windows and macOS webviews.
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

// Frozen output of the 26.1212 factory scan. Production discovers these
// values in the signed archive instead of treating them as runtime defaults.
function reviewed1212(locale) {
  const dir = new URL("../crates/foundation/i18n-pack/packs/", import.meta.url);
  const pack = JSON.parse(fs.readFileSync(new URL("codex." + (locale ?? "zh-CN") + ".json", dir)));
  const english = Object.fromEntries(pack.entries.filter(e => e.key.startsWith("ui.renderer."))
    .map(e => [e.key.slice("ui.renderer.".length), e.source]));
  const intl = ["oe1D", "A"];
  return {
    getter: "O", selector: "72216192", english,
    loaders: { "zh-CN": ["547807.c2ea55f3e6.js", "F4or"], "zh-TW": ["635003.9bdba25cff.js", "tsNP"],
      "zh-HK": ["978739.f25b0151eb.js", "H1VU"] },
    tokens: [
      { chunk:76875, file:"76875.6671f84ec3.js", name:"z6Yf", composer:["YTz9", "AVZA"], intl },
      { chunk:529612, file:"529612.8814c7e874.js", name:"SozK", intl },
      { chunk:446288, file:"446288.32324eea37.js", name:"Adh7", card:["gqQv","e"] },
      { chunk:330499, file:"330499.26b9fbd051.js", name:"gLzt", intl },
      { chunk:584510, file:"584510.c4c1122e76.js", name:"Ab4H", stats:["YTz9","E"] },
    ],
  };
}

function runPreload(locale, labels, contextBridge) {
  new Function("process", "location", "require", "locale", "labels","layout", "(" + source + ")(locale,labels,null,'HHvo','hZax',layout)")(
    { isMainFrame: true }, { protocol: "app:", hostname: "-" }, () => ({ contextBridge }), locale, labels, reviewed1212(locale));
}

test("rebuilt loaders and selectors use only their own provider and current ICU signatures", async () => {
  const labels = {
    safe: "你好 <b>{who}</b><br/>", dropped: "错 {name}", branch: "{n, plural, other {# 次}}",
    tag: "错 {who}", quote: "''{name}''", escaped: "原样 '{x}'", unknown: "不应写入",
  };
  const english = {
    safe: "Hello <b>{who}</b><br/>", dropped: "Hi {user}", branch: "{n, plural, one {# hit} other {# hits}}",
    tag: "Hello <b>{who}</b>", quote: "Name {name}", escaped: "Text",
  };
  const layout = { getter: "Ou", selector: "975312", loaders: { "zh-HK": ["abc.rebuilt.js", "localHK"] }, english, tokens: [] };
  const provider = "data:text/javascript;base64," + Buffer.from(
    "export const __webpack_modules__={mx(e,out,n){const x=n('renamed'),s=(0,x.Ou)('975312');" +
    "out.enabled=s?.get('enable_i18n',false);out.src=s?.get('locale_source','IDE');" +
    "out.other=x.Ou('0000').get('enable_i18n',false);out.extra=x.extra;}}").toString("base64");
  const lang = "data:text/javascript;base64," + Buffer.from(
    "export const __webpack_modules__={localHK(m,o){o.default=Object.fromEntries(" +
    JSON.stringify(Object.keys(labels)) + ".map(k=>[k,'stock']))}}").toString("base64");
  let ready;
  const contextBridge = { executeInMainWorld({ func, args }) {
    assert.equal(args[0], "app://-/assets/async/abc.rebuilt.js");
    assert.equal(args[1], "localHK");
    assert.equal(args[3], "app://-/assets/async/renamed.rebuilt.js");
    args[0]=lang; args[3]=provider;
    new Function("return (" + func.toString() + ")")()(...structuredClone(args));
    ready=Promise.all([import(provider), import(lang)]);
  }};
  new Function("process","location","require","labels","layout",
    "(" + source + ")(\"zh-HK\",labels,\"renamed.rebuilt.js\",\"mx\",\"renamed\",layout)")(
      {isMainFrame:true},{protocol:"app:",hostname:"-"},()=>({contextBridge}),labels,layout);
  const [p, locale] = await ready;
  const settings = { extra: 27, Ou: () => ({get: (_, fallback) => fallback}) };
  const prefs = {}, out = {};
  p.__webpack_modules__.mx({},prefs,()=>settings);
  assert.deepEqual(prefs, {enabled:true,src:"IDE",other:false,extra:27});
  locale.__webpack_modules__.localHK({},out,{});
  assert.deepEqual(out.default, { ...english, safe: labels.safe, quote: labels.quote, escaped: labels.escaped, unknown: "stock" });
});

test("renamed split providers retain their dictionaries and non-language preferences", async () => {
  const uri = "data:text/javascript;base64," + Buffer.from(`
    export const __webpack_modules__ = {
      next: function (m, out, load) {
        const o = {CG:{localeOverride:"zh-CN"}}, p=load("nextSdk"), D=p.O("72216192");
        out.locale=o.CG.localeOverride;
        out.enabled=D?.get("enable_i18n",!1);
        out.source=D?.get("locale_source","IDE");
      },
      unrelated: function () {},
    };
  `).toString("base64");
  const { __webpack_modules__: factories } = await import(uri);
  const untouched = factories.unrelated;
  const settings = { O: () => ({ get: (_, fallback) => fallback }) };
  const render = () => {
    const out = {};
    factories.next({}, out, () => settings);
    return out;
  };
  assert.equal(render().enabled, false);
  let ready;
  runPreload(null, null, {
    executeInMainWorld({ func }) {
      func(null, null, null, uri, "next", "nextSdk", reviewed1212());
      ready = import(uri);
    },
  });
  await ready;
  assert.deepEqual(render(), { enabled: true, locale: "zh-CN", source: "IDE" });
  assert.equal(factories.unrelated, untouched);
});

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
        func(url, id, labels, null, null, null, reviewed1212(locale));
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
  const read = name => {
    const item = ("webview/" + name).split("/").reduce((dir, k) => dir?.files?.[k], tree);
    if (!item && name === "assets/348410.5c44be388a.js") return null;
    assert.ok(item && !item.unpacked && !item.link, "Missing or invalid Codex webview asset " + name);
    return bytes.subarray(start + Number(item.offset), start + Number(item.offset) + item.size);
  };
  return { read, sha256: createHash("sha256").update(bytes).digest("hex") };
}

test("composer leaves upgraded tooltip messages to the native FormatJS component", async () => {
  for (const current of [
    "Used {usedTokens}K of {contextWindow}K by {user}",
    "<b>{usedTokens}K</b> / {contextWindow}K",
  ]) {
    const runtime = makeRuntime("zh-CN");
    runtime.m.z6Yf = runtime.m.other;
    const plan = reviewed1212("zh-CN");
    plan.english[contextID] = current;
    let ready;
    runPreload("zh-CN", labelsFor("zh-CN"), {
      executeInMainWorld({ func }) {
        const url = "data:text/javascript,export const __webpack_modules__={tooltip(){}}#" + encodeURIComponent(current);
        func(url,"tooltip",{[contextID]:current},null,null,null,plan);
        ready = import(url).then(m => m.__webpack_modules__.tooltip({}, {}, runtime));
      },
    });
    await ready;
    const jsx = runtime.load("z6Yf").react;
    const View = () => jsx.jsx("span", {id:contextID, children:"native"});
    const result = renderToStaticMarkup(jsx.jsx(View, {contextUsage:{usedTokens:9322,contextWindow:20000}}));
    assert.match(result, />native<\/span>/);
    assert.doesNotMatch(result, /\{user\}|&lt;b&gt;/);
  }
});

// The Chinese value tables name a particular key table. Pin both to the
// signed archive, never run the older preload against these native builds.
// Build 48034 ships multiple key tables.
const mac1218Catalogs = {
  dictionary: "keys.9a4479b386f00385", size: 49254, usage: 481, plugins: 825,
  catalogs: { "zh-CN": "1d8f3847cbd1412d", "zh-TW": "28b42cf09ab1cb40", "zh-HK": "6edd896cbeb6d43a" },
};

const nativeMacCatalogs = new Map([
  ["51036c796595ce6506a0a378d2479fafadb730059add4150d8d5c17c250ed611", {
    build: 46709, dictionary: "keys.6d9c2159ae963ac0", size: 48791, usage: 477, plugins: 844,
    catalogs: { "zh-CN": "86a0c237ababe834", "zh-TW": "faf7b78619f6e173", "zh-HK": "1a36a5d54d9506b8" },
  }],
  ["f04021257ee168f138eaf327a37da2ec86663c97db4a6248baafbbc2e2fd2134", { build: 47485, ...mac1218Catalogs }],
  ["a41488522e51d771d7a0352c05ffe0d45a593b0532eb2ae06e48bc573faa2edd", { build: 48034, ...mac1218Catalogs }],
]);

function checkNativeMacCatalogs(read, { dictionary, size, usage, plugins, catalogs }) {
  const json = name => JSON.parse(gunzipSync(read(`assets/locales/${name}.json.codex-gzip`)));
  const keys = json(dictionary);
  assert.equal(keys.length, size);
  assert.equal(new Set(keys).size, keys.length);

  assert.deepEqual(Object.keys(catalogs).sort(), ["zh-CN", "zh-HK", "zh-TW"]);
  for (const [locale, suffix] of Object.entries(catalogs)) {
    const values = json(`${locale}.${dictionary}.${suffix}`);
    assert.equal(values.length, keys.length);
    assert.ok(values.every(value => typeof value === "string"));
    const labels = new Map(keys.map((key, i) => [key, values[i]]));
    // The signed TW/HK catalogs have one known empty subtitle outside the
    // workflow under test. Any new empty translation is a regression.
    assert.deepEqual(keys.filter(key => !labels.get(key).trim()),
      locale === "zh-CN" ? [] : ["amphora.accountBanned.banner.subtitle.v4"]);
    for (const [prefix, count] of [["settings.usage.", usage], ["plugins.", plugins], ["settings.plugins.", 5]]) {
      assert.equal(keys.filter(key => key.startsWith(prefix)).length, count, `${locale}: ${prefix}`);
    }
    for (const [key, args] of [
      [contextID, ["contextWindow", "usedTokens"]],
      ["tabThumbnail.goal.tokens", ["budget", "used"]],
      ["settings.usage.billing.chart.tooltip.tokens", ["value"]],
    ]) {
      const placeholders = [...labels.get(key).matchAll(/\{(\w+)(?=[,}])/g)].map(m => m[1]).sort();
      assert.deepEqual(placeholders, args, `${locale}: ${key}`);
    }
  }
}

test("verify the three Chinese locales of a pinned stock Codex webview", {
  skip: !process.env.CCA_CODEX_WEBVIEW_ASAR && "Set CCA_CODEX_WEBVIEW_ASAR",
}, async t => {
  const { read, sha256 } = stockReader(process.env.CCA_CODEX_WEBVIEW_ASAR);
  const native = nativeMacCatalogs.get(sha256);
  if (native) {
    t.diagnostic("macOS " + native.build + " native catalogs");
    return checkNativeMacCatalogs(read, native);
  }
  const pinnedSource = (filename, digest) => {
    const buf = read("assets/" + filename);
    assert.ok(buf, "Unrecognized Codex webview " + sha256 + ", missing pinned asset " + filename);
    assert.equal(createHash("sha256").update(buf).digest("hex"), digest);
    return buf.toString();
  };
  const newer = Boolean(read("assets/348410.5c44be388a.js"));
  // The signed macOS arm64 build 41890 has a different bootstrap. Pin the
  // exact archive and loader before evaluating any part of the new fixture.
  const bootstrap = sha256 === "235a93bc547bab5673e3a369c3ddf5c8d88f3e2315e4e980a76c7419edcd8eae"
    ? pinnedSource("348410.980597fce2.js", "9f2c910de3c61e01a5c26ecc424aa3881a89838ac3be394db642320dea905996")
    : newer
      ? pinnedSource("348410.5c44be388a.js", "d9e555ec9e53f4d423e38542388baa5b7fbc79529c14c32cdd7ec9cf655093b0")
      : pinnedSource("348410.8860f25ccb.js", "a7d5472443b6f47e230ad3e5f97c324d64a25b395b3449e3483b7e44075533e1");
  const chunk = newer
    ? pinnedSource("async/785732.d12e4064ba.js", "b7ff0e2fc025b110cbaa111af91d73d4e18a90a9e8c65d76fa960e5669c246f6")
    : pinnedSource("async/785732.dc176e03e0.js", "a9133c352e30584a54584925547cdfc452a8087781507ca031b239601c6c0b3b");
  const start = chunk.indexOf("HHvo:(function") + "HHvo:(".length;
  const factory = chunk.slice(start, chunk.indexOf("}),XMj9:", start) + 1);
  assert.equal(createHash("sha256").update(factory).digest("hex"), "af953b9f055e9e4a2b2e551eace56ed52fda18cda2c39655e4e50874b45b350d");
  const dictionaries = new Map();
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
        install(moduleURL, id, structuredClone(changes), null, null, null, reviewed1212(locale));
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
    dictionaries.set(locale, actual);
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
  await checkOfflineLocaleProvider(factory, dictionaries);
});

// Render the provider with desktop.localeOverride and no remote settings.
// Instrument only its external dependencies. The locale resolution, conditional
// loading and rendering decisions are the unmodified client factory.
async function checkOfflineLocaleProvider(factory, dictionaries) {
  const url = "data:text/javascript;base64," + Buffer.from(
    "export const __webpack_modules__={HHvo:" + factory + "}"
  ).toString("base64");
  const { __webpack_modules__: factories } = await import(url);
  const stock = factories.HHvo;
  let ready;
  runPreload("zh-CN", {}, {
    executeInMainWorld({ func }) {
      func("data:text/javascript,export{}", "unused", {}, url, "HHvo", "hZax", reviewed1212());
      ready = import(url);
    },
  });
  await ready;
  assert.notEqual(factories.HHvo, stock);
  for (const [locale, dictionary] of dictionaries) {
    const settings = { O: () => undefined };
    async function render(provider) {
      let state;
      const effects = [];
      const libs = {
        YTz9: { jsx: (view, props) => view(props) },
        yGJW: { y() {} }, WFY2: { v: { error(message) { throw Error(message); } } },
        k0sT: { c: n => Array(n).fill(Symbol("memo")) },
        fo2r: { g: () => ({}), y: () => ({ data: { ideLocale: "en-US" } }) },
        Y0tG: { CG: { localeOverride: {} } }, RxZZ: { i: () => locale },
        AVZA: {
          useState: init => [state ?? init, value => { state = value; }],
          useEffect: effect => effects.push(effect),
        },
        hZax: settings, yC2B: { b: () => "ltr" }, GrLh: { t: props => props },
        W0tK: { b: s => s, s: s => s === "en-US", U: locale => ({ locale }), d: async entry => dictionaries.get(entry.locale) },
      };
      const load = Object.assign(dep => libs[dep] ?? {}, { d: (out, _, props) => Object.assign(out, props) });
      const out = {};
      provider({}, out, load);
      assert.equal(out.M({ children: null }).messages, undefined);
      // First effect updates <html lang>. Only the second loads messages.
      assert.equal(effects.length, 2);
      effects[1]();
      await new Promise(resolve => setImmediate(resolve));
      return out.M({ children: null });
    }
    assert.equal((await render(stock)).messages, undefined);
    const localized = await render(factories.HHvo);
    assert.equal(localized.locale, locale);
    assert.ok(localized.messages === dictionary);
    assert.equal(localized.messages["codex.ambientUsage.menu.heading"], "用量");
    assert.equal(settings.O("72216192"), undefined);
  }
}
