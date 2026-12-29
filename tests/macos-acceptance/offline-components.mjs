// SPDX-License-Identifier: AGPL-3.0-only
// Launched by check_offline_components.py only after checking all input digests.
import fs from "node:fs";
import path from "node:path";
import { chromium } from "playwright-core";
import { marked } from "marked";
import { createRequire } from "node:module";
import { execFileSync } from "node:child_process";
import assert from "node:assert/strict";
const require = createRequire(import.meta.url);
const { createNavigation } = require("./codex/navigation.cjs");
const { createSession } = require("./codex/catalog.cjs");
const catalog = require("./codex/catalog.json");
// Test the client's language widget in isolation. The minified bindings are
// version-specific. Cut before the native boot routine, mount only the settings
// component and use a new browser context for its single locale preference.
function languageFixture(createLocale, settings, reactDOM, provider, widget) {
  window.exerciseLanguageControl = async function (options) {
    // Both the picker and the language service must see the same OS locale.
    Object.defineProperty(navigator, "languages", { value: options.navigatorLanguages, configurable: true });
    const service = {
      onDidChange: () => ({ dispose() {} }),
      get: (k) => (k === "agy.locale" ? localStorage.getItem(k) : null),
      store: (k, v) => {
        if (k === "agy.locale") localStorage.setItem(k, v);
      },
      remove: (k) => {
        if (k === "agy.locale") localStorage.removeItem(k);
      },
    };
    const loc = createLocale({ ...options, storageService: service });
    await loc.ready;
    const vis = settings.find((x) => x.id === "appearance-language");
    const root = reactDOM.createRoot(document.getElementById("root"));
    const h = I.createElement;
    root.render(
      h(Md.Provider, { value: { core: { storageService: service } } }, h(provider, { i18n: loc }, h(widget))),
    );
    window.readLocale = () => ({
      locale: loc.locale,
      pref: loc.preference,
      stored: service.get("agy.locale"),
      html: document.documentElement.lang,
      label: vis.label(),
      visible: [false, true].flatMap((a) =>
        [false, true].map((b) => vis.isVisible({ hasThemeCustomizer: a, showLanguage: b })),
      ),
    });
    return window.readLocale();
  };
}
async function checkLanguage(browser) {
  const base = "https://renderer.invalid";
  const bundle = fs.readFileSync("assets/main.js", "utf8");
  const main = ';(async function(a){var b=e,c=e;try{if(z3("runMain")';
  const parts = bundle.split(main);
  assert.equal(parts.length, 2);
  const bindings = new Map([
    ["2.43.0", "q7e,WFc,Dn,Tjf,$5e"],
    ["2.43.1", "p6e,ZFc,Cn,Yjf,y6e"],
  ]).get(process.env.CCA_RENDERER_VERSION);
  assert(bindings, "unreviewed language widget");
  const fixture = parts[0] + ";(" + languageFixture.toString() + ")(" + bindings + ");}).call(this);";
  const c = await browser.newContext({ offline: true, serviceWorkers: "block", locale: "zh-CN" });
  const seen = new Set();
  const blocked = new Set();
  await c.route("**/*", async (r) => {
    const u = new URL(r.request().url()),
      p = u.pathname === "/" ? "index.html" : u.pathname.slice(1);

    if (
      u.origin !== base ||
      !/^(index\.html|(?:main|prism_bundle)\.js|(?:jetbox|compiled_tailwind)\.css|i18n\/(?:en|zh-CN|zh-TW)\.json)$/.test(
        p,
      )
    ) {
      blocked.add(u.origin);
      return r.abort();
    }
    seen.add(p);
    if (p === "main.js") return r.fulfill({ body: fixture, contentType: "text/javascript" });
    return r.fulfill({ path: path.join("assets", p) });
  });
  const pg = await c.newPage();
  const faults = [];
  pg.on("pageerror", (e) => faults.push(e.message));

  await pg.addInitScript(() => {
    window.__APP_CONFIG__ = { productName: "Antigravity" };
  });
  await pg.goto(base + "/");
  pg.setDefaultTimeout(5000);

  async function boot(enabled, nav = "en") {
    await pg.reload();
    return pg.evaluate(
      ({ enabled, nav }) => window.exerciseLanguageControl({ enabled, navigatorLanguages: [nav] }),
      { enabled, nav },
    );
  }
  async function show(lang, name, state) {
    const cb = pg.getByRole("combobox");
    await cb.waitFor();
    const result = await pg.evaluate(() => window.readLocale());
    assert.deepEqual(result, {
      locale: lang,
      html: lang,
      pref: state,
      stored: state,
      label: name,
      visible: [false, false, false, true],
    });
    assert((await pg.locator("#appearance-language").innerText()).includes(name));
    const selection = state === null ? "System default" : lang === "zh-CN" ? "简体中文" : "繁體中文";
    assert.equal(await cb.innerText(), selection);
    console.log("verified", lang, name, result.stored, selection);
  }
  async function choose(name) {
    await pg.getByRole("combobox").click();
    await pg.getByRole("option", { name, exact: true }).click();
    await pg.getByRole("listbox").waitFor({ state: "hidden" });
    await pg.waitForFunction(
      (n) => window.readLocale().stored === n,
      { 简体中文: "zh-CN", 繁體中文: "zh-TW" }[name] || null,
    );
  }
  await boot(true);
  await show("en", "Language", null);
  for (const [label, code, name] of [
    ["简体中文", "zh-CN", "语言"],
    ["繁體中文", "zh-TW", "語言"],
  ]) {
    await choose(label);
    await show(code, name, code);
    await boot(true);
    await show(code, name, code);
  }
  await choose("系統預設");
  await show("en", "Language", null);
  await boot(true);
  await show("en", "Language", null);
  await boot(false, "zh-CN");
  await pg.evaluate(
    () => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve(true)))),
  );
  assert.equal(await pg.getByRole("combobox").count(), 0);
  assert.equal(await pg.evaluate(() => readLocale().locale), "en");
  console.log("hidden language: PASS");
  for (const [tag, expected] of Object.entries({
    "zh-CN": "zh-CN",
    "zh-TW": "zh-TW",
    "zh-HK": "zh-TW",
    "zh-Hans": "zh-CN",
    "zh-Hant": "zh-TW",
  })) {
    const result = await boot(true, tag);
    assert.equal(result.locale, expected);
    assert.equal(result.stored, null);
  }
  assert.equal(faults.length, 0);
  assert.equal(blocked.size, 0);
  assert.equal(seen.size, 8);
  console.log("system languages: PASS");
  await c.close();
}
async function checkLinks(browser) {
  const manifest = require("./claude/manifest.json");
  const jsonrpc = "2.0",
    modern = "2026-07-28",
    version = "2025-11-25";
  const actions = ["switch_saved_provider", "switch_official", "account_status"];
  const portal = process.env.CCA_MAC_PORTAL || "cca://portal?flavor=example&portal=example-portal";
  const origin = process.env.CCA_MAC_PORTAL_ORIGIN || "https://portal.example";
  assert.equal(new URL(origin).origin, origin);
  assert.equal(new URL(origin).protocol, "https:");
  const urls = (client) => [
    origin + "/app/topup",
    origin + "/app/usage",
    origin + "/app/keys",
    ...actions.map(
      (a) => portal + "&app=" + client + "&action=" + a,
    ),
  ];
  const prompt = manifest.prompts[0].name;
  const meta = {
    _meta: {
      "io.modelcontextprotocol/protocolVersion": modern,
      "io.modelcontextprotocol/clientCapabilities": {},
    },
  };
  const requests = [
    ["initialize", { protocolVersion: version }],
    ["notifications/initialized"],
    ["prompts/list", {}],
    ["prompts/get", { name: prompt }],
    ["server/discover", meta],
    ["prompts/list", meta],
    ["prompts/get", { ...meta, name: prompt }],
    ["prompts/get", { name: prompt, arguments: { extra: true } }],
  ];
  const wire =
    requests
      .map(([method, params], n) => JSON.stringify({ jsonrpc, method, params, id: n === 1 ? undefined : n }))
      .join("\n") + "\n";
  const raw = execFileSync(
    process.execPath,
    ["--permission", "--allow-fs-read=" + process.cwd() + "/claude", "claude/server/index.cjs"],
    { input: wire, timeout: 3500, encoding: "utf8", env: { HOME: process.env.HOME } },
  );
  const replies = Object.fromEntries(
    raw
      .trim()
      .split("\n")
      .map((s) => {
        const v = JSON.parse(s);
        return [v.id, v];
      }),
  );
  assert.equal(replies[0].result.protocolVersion, version);
  assert(replies[4].result.supportedVersions.includes(modern));
  for (const id of [2, 5]) assert.equal(replies[id].result.prompts[0].name, prompt);
  assert.equal(replies[7].error.code, -32602);
  let text = replies[3].result.messages[0].content.text;
  assert.equal(text, replies[6].result.messages[0].content.text);
  const history = [];
  const routes = createNavigation(
    catalog,
    async (url, os) => {
      assert.equal(os, "darwin");
      history.push(url);
    },
    "darwin",
  );
  assert.equal(routes.length, 3);
  // No live account handler. All OS dispatches go to the in-memory recorder.
  const invoke = createSession(undefined, null, routes);
  const call = (id, method, params) => invoke({ id, jsonrpc, method, params });
  assert.equal(call(1, "initialize", { protocolVersion: version }).result.protocolVersion, version);
  call(undefined, "notifications/initialized", {});
  const resource = call(2, "resources/list", {}).result.resources[0];
  const view = call(3, "resources/read", { uri: resource.uri }).result.contents[0].text;
  assert.equal(view, call(4, "resources/read", { uri: resource.uri, ...meta }).result.contents[0].text);
  for (const route of routes)
    assert.equal(
      call(5, "tools/call", { name: route.tool.name, arguments: { url: "invalid" } }).error.code,
      -32602,
    );
  assert.equal(
    createNavigation(
      { ...catalog, bridgeId: "other" },
      async () => {
        throw Error();
      },
      "darwin",
    ).length,
    0,
  );
  assert.equal(
    createNavigation(
      { ...catalog, accountStatusUrl: catalog.accountStatusUrl + "&extra=1" },
      async () => {
        throw Error();
      },
      "darwin",
    ).length,
    2,
  );

  const c = await browser.newContext({ offline: true, serviceWorkers: "block" });
  let net = 0;
  await c.route("**/*", (r) => {
    net++;
    return r.abort();
  });
  const page = await c.newPage();
  page.setDefaultTimeout(5000);
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.setContent("<main></main>");
  await page.evaluate((html) => {
    document.querySelector("main").innerHTML = html;
    window.links = [];
    document.addEventListener(
      "click",
      (e) => {
        e.preventDefault();
        const a = e.target.closest("a");
        if (a && e.isTrusted) window.links.push(a.href);
      },
      true,
    );
  }, marked.parse(text));
  const links = page.getByRole("link");
  assert.equal(await links.count(), 6);
  const labels = await links.allTextContents();
  assert.deepEqual(labels, [
    "查余额 · 充值",
    "使用记录对账",
    "API 密钥与分组",
    "切至 CCA-App-Manager 线路",
    "切回官方订阅",
    "在本机查看余额与密钥状态",
  ]);
  for (let i = 0; i < 6; i++) await links.nth(i).click();
  assert.deepEqual(await page.evaluate(() => window.links), urls("claude"));
  console.log("Claude MCPB stdio + 6 browser clicks: PASS");
  let mode = "ready",
    pending = null,
    attempts = 0;
  const messages = [];
  await page.exposeFunction("bridge", async (request) => {
    const { method, params, id } = request;
    if (method === "ui/initialize")
      return {
        jsonrpc,
        id,
        result: { protocolVersion: params.protocolVersion, hostCapabilities: { serverTools: {} } },
      };
    if (method === "ui/notifications/initialized") return;
    if (method === "ui/open-link") {
      if (mode === "deny") return { jsonrpc, id, error: { code: -1, message: "declined" } };
      messages.push(params.url);
      return { jsonrpc, id, result: {} };
    }
    if (method === "tools/call" && params.name === "read_account_status")
      return { jsonrpc, id, error: { code: -32601, message: "offline fixture" } };
    attempts++;
    if (mode === "deny") return { jsonrpc, id, error: { code: -1, message: "declined" } };
    if (mode === "silent") {
      pending = id;
      return;
    }
    const validated = invoke(request);
    if (!validated?.result) return validated;
    const route = routes.find((it) => it.tool.name === params.name);
    if (!route) throw Error("unexpected request");
    const result = await route.open();
    messages.push(history.at(-1));
    return {
      jsonrpc,
      id,
      result: { ...validated.result, _meta: { [route.receipt]: result }, isError: result !== "dispatched" },
    };
  });
  await page.evaluate((html) => {
    const el = document.createElement("iframe");
    el.sandbox = "allow-scripts";
    el.width = "820";
    el.height = "690";
    addEventListener("message", async (e) => {
      if (e.source !== el.contentWindow) return;
      const reply = await window.bridge(e.data);
      if (reply) e.source.postMessage(reply, "*");
      if (e.data.method === "ui/notifications/initialized") window.ready = true;
    });
    el.srcdoc = html;
    document.querySelector("main").replaceChildren(el);
  }, view);
  await page.waitForFunction(() => window.ready);
  const frame = page.frameLocator("iframe");
  const buttons = frame.locator("ul button");
  assert.equal(await buttons.count(), 6);
  assert.deepEqual(await buttons.allTextContents(), labels);
  for (let i = 0; i < 6; i++) {
    await buttons.nth(i).click();
    if (i >= 3) await frame.locator("#status").getByText("已请求打开", { exact: false }).waitFor();
  }
  assert.deepEqual(messages, urls("codex"));
  assert.deepEqual(history, urls("codex").slice(3));
  console.log("Codex packaged HTML + 6 browser clicks and navigation dispatch: PASS");

  const status = frame.locator("#status");
  mode = "deny";
  await buttons.nth(0).click();
  await status.getByText("宿主未能打开入口", { exact: false }).waitFor();
  for (let i = 3; i < 6; i++) {
    await buttons.nth(i).click();
    await status.getByText("未能打开", { exact: false }).waitFor();
  }
  assert.equal(attempts, 6);
  assert.equal(history.length, 3);
  console.log("one rejected website and three denied native requests: PASS");
  mode = "silent";
  await page.clock.install();
  await buttons.nth(3).click();
  await status.getByText("正在请求打开", { exact: false }).waitFor();
  await buttons.nth(3).click();
  await buttons.nth(4).click();
  await page.clock.fastForward(16000);
  await status.getByText("尚未收到打开回执", { exact: false }).waitFor();
  assert(pending);
  assert.equal(attempts, 7);
  await page.evaluate(
    (id) =>
      new Promise((resolve) => {
        document
          .querySelector("iframe")
          .contentWindow.postMessage(
            { jsonrpc: "2.0", id, result: { _meta: { "cca/savedProviderPreview": "dispatched" } } },
            "*",
          );
        requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
      }),
    pending,
  );
  assert.match(await status.innerText(), /尚未收到打开回执/);
  assert.equal(history.length, 3);
  console.log("duplicate / conflicting request suppressed and late receipt ignored: PASS");
  assert.equal(net, 0);
  assert.deepEqual(errors, []);
  console.log("unexpected network, page errors: 0");
  await c.close();
}
const browser = await chromium.launch({
  executablePath: process.env.CCA_BROWSER_BIN,
  headless: true,
  chromiumSandbox: true,
  args: [
    "--no-first-run",
    "--disable-gpu",
    "--use-mock-keychain",
    "--password-store=basic",
    "--no-default-browser-check",
    "--disable-background-networking",
    "--disable-sync",
    "--host-resolver-rules=MAP * ~NOTFOUND",
  ],
});
try {
  await checkLanguage(browser);
  await checkLinks(browser);
} finally {
  await browser.close();
}
