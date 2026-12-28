import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { testSidebarStatusPointer } from "./test-sidebar-status-pointer.mjs";

import { checkStandaloneLabels } from "./test-antigravity-standalone-labels.mjs";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

function findBrowserBinary() {
  for (const envKey of ["CCA_BROWSER_BIN", "EDGE_BIN", "CHROME_BIN"]) {
    const candidate = process.env[envKey];
    if (candidate && fs.existsSync(candidate)) {
      return candidate;
    }
  }
  const candidates =
    process.platform === "win32"
      ? [
          "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
          "C:/Program Files/Microsoft/Edge/Application/msedge.exe",
          "C:/Program Files/Google/Chrome/Application/chrome.exe",
          "C:/Program Files (x86)/Google/Chrome/Application/chrome.exe",
        ]
      : process.platform === "darwin"
        ? [
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
          ]
        : ["microsoft-edge", "chromium", "chromium-browser", "google-chrome"];

  for (const candidate of candidates) {
    if (candidate.includes("/") && fs.existsSync(candidate)) {
      return candidate;
    }
    if (!candidate.includes("/")) {
      try {
        const resolved = execFileSync("which", [candidate], { encoding: "utf8" }).trim();
        if (resolved) return resolved;
      } catch {
        // try next candidate
      }
    }
  }
  throw new Error(
    "Headless Edge/Chromium binary not found. Set CCA_BROWSER_BIN to the browser executable path."
  );
}

function loadProductionRuntime(standaloneApp = false, region = "cn") {
  const argIndex = process.argv.indexOf(region !== "cn" ? `--${region}-app-runtime-file` : standaloneApp ? "--app-runtime-file" : "--runtime-file");
  if (argIndex !== -1 && process.argv[argIndex + 1]) {
    return fs.readFileSync(process.argv[argIndex + 1], "utf8");
  }
  const stdout = execFileSync(
    "cargo",
    [
      "run",
      "--quiet",
      "--offline",
      "-p",
      "adapter-antigravity",
      "--example",
      "dump_runtime",
      "--",
      ...(region === "cn" ? [] : [`--zh-${region}`]),
      ...(standaloneApp
        ? ["--standalone-app", "--brand-mode", "translated"]
        : ["--extra-entry", "rev.dollar|Review literal|保留 $&|menu"]),
    ],
    {
      cwd: REPO_ROOT,
      encoding: "utf8",
      maxBuffer: 4 * 1024 * 1024,
    }
  );
  assert.ok(
    stdout.includes("/* CCA_I18N_BEGIN */") && stdout.includes("/* CCA_I18N_END */"),
    "dump_runtime must emit the production CCA_I18N runtime block"
  );
  return stdout;
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function waitForCondition(fn, { timeoutMs = 4000, intervalMs = 50, label = "condition" } = {}) {
  const deadline = Date.now() + timeoutMs;
  let lastValue;
  while (Date.now() < deadline) {
    lastValue = await fn();
    if (lastValue === true) return;
    await sleep(intervalMs);
  }
  throw new Error(`Timed out waiting for ${label} (last value: ${JSON.stringify(lastValue)})`);
}

async function main() {
  const browserBin = findBrowserBinary();
  const sidebarArg = process.argv.indexOf("--sidebar-view");
  const runtime = sidebarArg === -1 ? loadProductionRuntime() : null;
  const appRuntime = sidebarArg === -1 ? loadProductionRuntime(true) : null;
  const twRuntime = sidebarArg === -1 ? loadProductionRuntime(true, "tw") : null;
  const hkRuntime = sidebarArg === -1 ? loadProductionRuntime(true, "hk") : null;
  const profileDir = fs.mkdtempSync(path.join(os.tmpdir(), "cca-ag-dom-edge-"));

  const browser = spawn(
    browserBin,
    [
      "--headless",
      "--disable-background-networking",
      "--host-resolver-rules=MAP * ~NOTFOUND",
      ...(process.platform === "darwin" ? ["--use-mock-keychain", "--password-store=basic"] : []),
      "--disable-gpu",
      "--no-first-run",
      "--disable-sync",
      "--remote-debugging-pipe",
      "--js-flags=--expose-gc",
      `--user-data-dir=${profileDir}`,
    ],
    {
      windowsHide: true,
      stdio: ["ignore", "ignore", "pipe", "pipe", "pipe"],
    }
  );

  let nextId = 0;
  const inflight = new Map();
  let buffered = Buffer.alloc(0);

  browser.stdio[4].on("data", (chunk) => {
    buffered = Buffer.concat([buffered, chunk]);
    let zeroIndex;
    while ((zeroIndex = buffered.indexOf(0)) >= 0) {
      const payload = buffered.subarray(0, zeroIndex).toString("utf8");
      buffered = buffered.subarray(zeroIndex + 1);
      if (!payload) continue;
      const msg = JSON.parse(payload);
      if (msg.id && inflight.has(msg.id)) {
        const entry = inflight.get(msg.id);
        inflight.delete(msg.id);
        if (msg.error) {
          entry.reject(new Error(`CDP ${msg.error.code}: ${msg.error.message}`));
        } else {
          entry.resolve(msg.result);
        }
      }
    }
  });

  function send(method, params = {}, sessionId) {
    const id = ++nextId;
    const promise = new Promise((resolve, reject) => inflight.set(id, { resolve, reject }));
    const frame = sessionId ? { id, method, params, sessionId } : { id, method, params };
    browser.stdio[3].write(`${JSON.stringify(frame)}\0`);
    return promise;
  }

  const guardTimer = setTimeout(() => {
    console.error("Timed out in real-browser Antigravity DOM regression suite");
    browser.kill();
    process.exit(2);
  }, 60_000);

  try {
    const { targetId } = await send("Target.createTarget", { url: "about:blank" });
    const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
    await send("Page.enable", {}, sessionId);
    await send("HeapProfiler.enable", {}, sessionId);
    const { frameTree } = await send("Page.getFrameTree", {}, sessionId);

    async function ev(expression, contextId, pageSessionId = sessionId) {
      const res = await send(
        "Runtime.evaluate",
        {
          expression,
          ...(contextId !== undefined ? { contextId } : {}),
          returnByValue: true,
          awaitPromise: true,
        },
        pageSessionId
      );
      if (res.exceptionDetails) {
        throw new Error(`Runtime.evaluate exception: ${JSON.stringify(res.exceptionDetails)}`);
      }
      return res.result?.value;
    }

    if (sidebarArg !== -1) {
      await send("Page.bringToFront", {}, sessionId);
      await send("Emulation.setFocusEmulationEnabled", { enabled: true }, sessionId);
      await testSidebarStatusPointer({
        view: fs.readFileSync(process.argv[sidebarArg + 1], "utf8"),
        ev, waitForCondition, send: (method, params) => send(method, params, sessionId),
      });
      return;
    }

    // 1. Seed initial UI + early open ShadowRoot + literal $& + 260-level deep user message
    await ev(`(() => {
      document.body.innerHTML =
        '<button id="btn" title="Settings" aria-label="Settings">Settings</button>' +
        '<input id="inp" placeholder="Settings">' +
        '<div role="toolbar"><span id="dollar">Review literal</span></div>' +
        '<div id="early"></div>' +
        '<div id="deep-root" data-message-role="user"></div>';
      const early = document.getElementById("early");
      early.attachShadow({ mode: "open" }).innerHTML = '<button id="early-btn">Settings</button>';
      let cur = document.getElementById("deep-root");
      for (let i = 0; i < 260; i++) {
        const d = document.createElement("div");
        cur.appendChild(d);
        cur = d;
      }
      const deepSpan = document.createElement("span");
      deepSpan.id = "deep-msg";
      deepSpan.title = "Settings";
      deepSpan.textContent = "Settings";
      cur.appendChild(deepSpan);
    })()`);

    // Inject production runtime inside an isolated world (mirrors Electron preload isolation)
    const { executionContextId: isolatedWorld } = await send(
      "Page.createIsolatedWorld",
      { frameId: frameTree.frame.id, worldName: "desktop-preload-isolated" },
      sessionId
    );
    await ev(runtime, isolatedWorld);

    await waitForCondition(
      async () =>
        ev(`(() => {
          const btn = document.getElementById("btn");
          const inp = document.getElementById("inp");
          const dollar = document.getElementById("dollar");
          const earlyBtn = document.getElementById("early").shadowRoot.getElementById("early-btn");
          const deep = document.getElementById("deep-msg");
          return (
            btn.textContent === "设置" &&
            btn.title === "设置" &&
            btn.getAttribute("aria-label") === "设置" &&
            inp.getAttribute("placeholder") === "Settings" &&
            dollar.textContent === "保留 $&" &&
            earlyBtn.textContent === "设置" &&
            deep.textContent === "Settings" &&
            deep.title === "Settings"
          );
        })()`),
      { label: "initial UI, literal $&, early open ShadowRoot, and 260-level deep user message" }
    );
    console.log("PASS 1/7: initial UI, literal $&, early open ShadowRoot, 260-level deep user message");

    // 2. Built-in & custom shadow-capable hosts (`div`/`section`/`span`/`x-review-card` x
    //    `closed`/`open`/`none`) fail closed uniformly outside verified UI chrome scopes, while
    //    verified UI slots translate cleanly.
    await ev(`(() => {
      globalThis.fx = { matrix: {} };
      for (const tag of ["div", "section", "span", "x-review-card"]) {
        for (const mode of ["closed", "open", "none"]) {
          const host = document.createElement(tag);
          const sr = mode === "none" ? null : host.attachShadow({ mode });
          if (sr) {
            sr.innerHTML = '<section data-message-role="user"><slot></slot></section>';
          }
          const n = document.createElement("button");
          n.textContent = "Settings";
          n.title = "Settings";
          host.append(n);
          document.body.append(host);
          fx.matrix[tag + "-" + mode] = { host, n, sr };
        }
      }
      const uiHost = document.createElement("x-ui-card");
      const uiSr = uiHost.attachShadow({ mode: "open" });
      uiSr.innerHTML = '<div role="toolbar"><slot></slot></div>';
      const uiSpan = document.createElement("span");
      uiSpan.textContent = "Settings";
      uiSpan.title = "Settings";
      uiHost.append(uiSpan);
      document.body.append(uiHost);
      fx.uiSlot = { host: uiHost, n: uiSpan, sr: uiSr };

      // Dynamic shadow-ancestor protection toggle around open <slot>
      const dynHost = document.createElement("div");
      const dynSr = dynHost.attachShadow({ mode: "open" });
      dynSr.innerHTML = "<section><slot></slot></section>";
      const dynChild = document.createElement("button");
      dynChild.textContent = "Settings";
      dynChild.title = "Settings";
      dynHost.append(dynChild);
      document.body.append(dynHost);
      fx.dynamicShadowSlot = { host: dynHost, sr: dynSr, child: dynChild };
    })()`);

    await sleep(350);
    const matrixState = await ev(`Object.fromEntries(
      Object.entries(fx.matrix).map(([k, { n, sr }]) => [
        k,
        [n.textContent, n.title, sr ? sr.querySelector("slot").assignedNodes()[0] === n : false]
      ])
    )`);
    for (const tag of ["div", "section", "span", "x-review-card"]) {
      assert.deepEqual(matrixState[`${tag}-closed`], ["Settings", "Settings", true], `${tag}-closed must fail closed`);
      assert.deepEqual(matrixState[`${tag}-open`], ["Settings", "Settings", true], `${tag}-open must stay protected`);
      assert.deepEqual(matrixState[`${tag}-none`], ["Settings", "Settings", false], `${tag}-none must fail closed uniformly`);
    }
    const uiSlotState = await ev(`[fx.uiSlot.n.textContent, fx.uiSlot.n.title, fx.uiSlot.n.assignedSlot !== null]`);
    assert.deepEqual(uiSlotState, ["设置", "设置", true]);
    // Compare the same immediate host under three outer contexts. The page retains its
    // closed root only for the assertion, just as an application component would.
    await ev(`(() => {
      const dialog = document.createElement("main");
      dialog.setAttribute("role", "dialog");
      const outer = document.createElement("div");
      const outerRoot = outer.attachShadow({ mode: "open" });
      document.body.append(dialog, outer);
      fx.scope = {};
      for (const [context, parent] of Object.entries({ ordinary: document.body, dialog, openOuter: outerRoot })) {
        for (const variant of ["closed-message", "open-message", "open-ui", "plain-ui"]) {
          const host = document.createElement("div");
          const button = document.createElement("button");
          button.textContent = button.title = "Settings";
          host.append(button);
          let slot = null;
          if (variant !== "plain-ui") {
            const shadow = host.attachShadow({ mode: variant === "closed-message" ? "closed" : "open" });
            const section = document.createElement("section");
            if (variant.endsWith("message")) section.setAttribute("data-message-role", "user");
            slot = document.createElement("slot");
            section.append(slot);
            shadow.append(section);
          }
          parent.append(host);
          fx.scope[context + "/" + variant] = { host, button, slot };
        }
      }
    })()`);
    await waitForCondition(() => ev(`fx.scope["openOuter/open-ui"].button.title === "设置"`),
      { label: "nested projection contexts scanned" });
    const scoped = await ev(`Object.entries(fx.scope).map(([key, { button, slot }]) => [
      key, button.textContent, button.title, !!slot && slot.assignedNodes()[0] === button,
      !!slot && !!slot.closest("[data-message-role]")
    ])`);
    assert.equal(scoped.length, 12);
    for (const [key, text, title, assigned, protectedSlot] of scoped) {
      const [context, variant] = key.split("/");
      const value = variant === "open-ui" || (variant === "plain-ui" && context !== "ordinary") ? "设置" : "Settings";
      assert.deepEqual([text, title, assigned, protectedSlot],
        [value, value, variant !== "plain-ui", variant.endsWith("message")], key);
    }

    // A custom element may change its projection synchronously from a translated attribute.
    const reactive = await ev(`(async () => {
      customElements.define("x-reactive-menu-label", class extends HTMLElement {
        static observedAttributes = ["title"];
        attributeChangedCallback(_, oldValue, current) {
          if (current !== "设置" || fx.reactiveSlot) return;
          const sr = this.parentElement.attachShadow({ mode: "closed" });
          sr.innerHTML = '<section data-message-role="user"><slot></slot></section>';
          fx.reactiveSlot = sr.querySelector("slot");
        }
      });
      const host = document.createElement("div");
      const sibling = document.createElement("span");
      sibling.textContent = sibling.title = "Settings";
      host.append(sibling);
      fx.scope["dialog/plain-ui"].host.parentNode.append(host);
      await Promise.resolve();
      if (sibling.textContent !== "设置" || sibling.title !== "设置") throw Error("sibling not initially localized");
      const label = document.createElement("x-reactive-menu-label");
      label.textContent = label.title = "Settings";
      label.setAttribute("aria-label", "Settings");
      host.append(label);
      await Promise.resolve();
      return [fx.reactiveSlot?.assignedNodes().includes(label),
        label.textContent, label.title, label.getAttribute("aria-label"), sibling.textContent, sibling.title];
    })()`);
    assert.deepEqual(reactive, [true, "Settings", "Settings", "Settings", "Settings", "Settings"]);

    // Framework reconciliation may replace every child of an already localized host.
    // Manual closed slots can then project every light child, including an inert marker.
    await ev(`(() => {
      const host = document.createElement("div");
      fx.scope["dialog/plain-ui"].host.parentNode.append(host);
      const makeLabel = () => {
        const label = document.createElement("span");
        label.textContent = label.title = "Settings";
        return label;
      };
      host.append(makeLabel());
      fx.manual = { host, makeLabel };
    })()`);
    await waitForCondition(() => ev('fx.manual.host.firstChild.title === "设置"'), { label: "ordinary host is localized" });
    await ev(`fx.manual.host.replaceChildren(fx.manual.makeLabel())`);
    await waitForCondition(() => ev('fx.manual.host.firstChild.title === "设置"'), { label: "replacement content is localized" });
    await ev(`(() => {
      const container = document.createElement("article");
      fx.manual.host.parentNode.append(container);
      fx.manual.open = container.attachShadow({ mode: "open" });
      fx.manual.open.append(fx.manual.host);
      fx.manual.host.firstChild.title = "Settings";
    })()`);
    await waitForCondition(() => ev('fx.manual.host.firstChild.title === "设置"'), { label: "moved plain host remains localized in an open root" });
    await ev(`fx.manual.open.adoptedStyleSheets = []; fx.manual.host.firstChild.title = "Settings"`);
    await waitForCondition(() => ev('fx.manual.host.firstChild.title === "设置"'), { label: "page stylesheet replacement preserves localization" });
    await ev(`(() => {
      const host = fx.manual.host;
      const root = host.attachShadow({ mode: "closed", slotAssignment: "manual" });
      root.innerHTML = '<section data-message-role="user"><slot></slot></section>';
      const slot = root.querySelector("slot");
      slot.assign(...host.childNodes);
      if (!slot.assignedNodes().includes(host.firstChild)) throw Error("missing manual projection");
    })()`);
    await waitForCondition(() => ev('fx.manual.host.firstChild.title === "Settings" && fx.manual.host.firstChild.textContent === "Settings"'),
      { label: "all manual closed-slot assignments restore their original message" });

    await ev(`(() => {
      const { host, button } = fx.scope["dialog/plain-ui"];
      const root = host.attachShadow({ mode: "closed" });
      root.innerHTML = '<section data-message-role="user"><slot></slot></section>';
      fx.lateClosedSlot = root.querySelector("slot");
      fx.restorations = 0;
      new MutationObserver(records => { fx.restorations += records.length; })
        .observe(button, { attributes: true, characterData: true, subtree: true });
    })()`);
    await waitForCondition(() => ev(`(() => {
      const { button } = fx.scope["dialog/plain-ui"];
      return fx.lateClosedSlot.assignedNodes()[0] === button &&
        button.textContent === "Settings" && button.title === "Settings";
    })()`), { timeoutMs: 8000, label: "restore after page attaches an opaque root without a light-DOM mutation" });
    const restorations = await ev("fx.restorations");
    assert.equal(restorations, 2, "restore the owned text and title exactly once");
    await ev(`(() => {
      fx.idleProofRecords = 0;
      const observer = new MutationObserver(records => { fx.idleProofRecords += records.length; });
      for (const {host} of Object.values(fx.scope)) observer.observe(host, { childList: true, subtree: true });
    })()`);
    await sleep(1500);
    assert.equal(await ev("fx.idleProofRecords"), 0, "idle UI and protected messages must receive zero structural writes");
    await ev(`document.body.appendChild(document.createElement("hr"))`);
    await sleep(1200);
    assert.equal(await ev("fx.restorations"), restorations, "stable message must receive no additional writes");
    assert.equal(await ev("fx.idleProofRecords"), 0, "unrelated DOM changes must leave proven hosts untouched");
    console.log("PASS 2/7: host matrix, 12 nested projection contexts, late closed attachment and stable restoration");

    // 3. Dynamic protection attribute toggled on an ancestor INSIDE an open ShadowRoot around <slot>
    const dynBefore = await ev(`[fx.dynamicShadowSlot.child.textContent, fx.dynamicShadowSlot.child.title]`);
    assert.deepEqual(dynBefore, ["设置", "设置"]);
    await ev(`fx.dynamicShadowSlot.sr.querySelector("section").setAttribute("data-message-role", "user")`);
    await waitForCondition(
      async () =>
        ev(`fx.dynamicShadowSlot.child.textContent === "Settings" && fx.dynamicShadowSlot.child.title === "Settings"`),
      { label: "restore projected light-DOM child when shadow ancestor gains data-message-role=user" }
    );
    const dynProtected = await ev(`[
      fx.dynamicShadowSlot.child.textContent,
      fx.dynamicShadowSlot.child.title,
      fx.dynamicShadowSlot.child.assignedSlot.closest("[data-message-role]") !== null
    ]`);
    assert.deepEqual(dynProtected, ["Settings", "Settings", true]);
    await ev(`(() => {
      fx.dynamicShadowSlot.child.firstChild.data = "User changed text";
      fx.dynamicShadowSlot.sr.querySelector("section").removeAttribute("data-message-role");
    })()`);
    await waitForCondition(
      async () =>
        ev(`fx.dynamicShadowSlot.child.textContent === "User changed text" && fx.dynamicShadowSlot.child.title === "设置"`),
      { label: "preserve user text edit and re-translate title after shadow ancestor protection removed" }
    );
    console.log("PASS 3/7: dynamic protection toggle on open ShadowRoot ancestor restores & preserves user edits");

    // 4. Dynamic light-DOM ancestor protection attribute mutation inside verified UI chrome
    await ev(`(() => {
      const toolbar = document.createElement("div");
      toolbar.setAttribute("role", "toolbar");
      const changing = document.createElement("section");
      changing.innerHTML = '<span title="Settings">Settings</span>';
      toolbar.append(changing);
      document.body.append(toolbar);
      fx.changing = changing;
    })()`);
    await waitForCondition(
      async () =>
        ev(`fx.changing.textContent === "设置" && fx.changing.firstChild.title === "设置"`),
      { label: "initial translation before ancestor protection mutation" }
    );
    await ev(`fx.changing.setAttribute("data-message-role", "user")`);
    await waitForCondition(
      async () =>
        ev(`fx.changing.textContent === "Settings" && fx.changing.firstChild.title === "Settings"`),
      { label: "restore text and title when ancestor gains data-message-role=user" }
    );
    await ev(`fx.changing.firstChild.firstChild.data = "My user text"`);
    await sleep(250);
    const afterUserEdit = await ev(`[fx.changing.textContent, fx.changing.firstChild.title]`);
    assert.deepEqual(afterUserEdit, ["My user text", "Settings"]);
    console.log("PASS 4/7: dynamic light-DOM ancestor protection restores text+title and preserves user edits");

    // 4. Detached-then-remounted host re-registers and discovers late nested ShadowRoots
    await ev(`(() => {
      const reuse = document.createElement("x-recycle");
      const sr = reuse.attachShadow({ mode: "open" });
      sr.innerHTML = "<button>Settings</button><x-nested></x-nested>";
      document.body.append(reuse);
      fx.reuse = reuse;
    })()`);
    await waitForCondition(
      async () => ev(`fx.reuse.shadowRoot.firstChild.textContent === "设置"`),
      { label: "initial translation of x-recycle host" }
    );
    await ev(`fx.reuse.remove()`);
    // Wait long enough for idle discovery compaction to evict the disconnected host ref
    await sleep(850);
    await ev(`(() => {
      document.body.append(fx.reuse);
      const fresh = document.createElement("x-control");
      fresh.attachShadow({ mode: "open" }).innerHTML = "<x-nested></x-nested>";
      document.body.append(fresh);
      fx.fresh = fresh;
    })()`);
    await sleep(250);
    await ev(`(() => {
      for (const h of [fx.reuse, fx.fresh]) {
        h.shadowRoot.querySelector("x-nested").attachShadow({ mode: "open" }).innerHTML =
          "<button>Settings</button>";
      }
    })()`);
    await waitForCondition(
      async () =>
        ev(`(() => {
          const vals = [fx.reuse, fx.fresh].map(
            (h) => h.shadowRoot.querySelector("x-nested").shadowRoot.firstChild.textContent
          );
          return vals[0] === "设置" && vals[1] === "设置";
        })()`),
      { timeoutMs: 3500, label: "late nested ShadowRoot discovery after host remount" }
    );
    console.log("PASS 5/7: remounted host re-registers and translates late nested ShadowRoots");

    // 5. Continuous DOM churn must NOT starve late main-world attachShadow discovery
    await ev(`(() => {
      const churnTarget = document.createElement("div");
      churnTarget.id = "churn-noise";
      document.body.append(churnTarget);
      let tick = 0;
      fx.churnTimer = setInterval(() => {
        churnTarget.setAttribute("data-tick", String(++tick));
        const p = document.createElement("span");
        p.textContent = "noise-" + tick;
        churnTarget.replaceChildren(p);
      }, 15);
      const lateHost = document.createElement("x-under-churn");
      document.body.append(lateHost);
      setTimeout(() => {
        lateHost.attachShadow({ mode: "open" }).innerHTML = "<button>Settings</button>";
      }, 80);
      fx.lateHost = lateHost;
    })()`);
    try {
      await waitForCondition(
        async () =>
          ev(`Boolean(fx.lateHost.shadowRoot && fx.lateHost.shadowRoot.firstChild.textContent === "设置")`),
        { timeoutMs: 2500, label: "ShadowRoot discovery under continuous DOM churn" }
      );
    } finally {
      await ev(`clearInterval(fx.churnTimer)`);
    }
    console.log("PASS 6/7: continuous DOM churn does not starve isolated-world ShadowRoot discovery");

    // 6. Detached observed hosts must NOT be strongly retained (GC zero-retention)
    await ev(`(() => {
      fx.hostRefs = [];
      fx.plainRefs = [];
      const container = document.createElement("div");
      container.setAttribute("role", "toolbar");
      document.body.append(container);
      for (let i = 0; i < 30; i++) {
        const host = document.createElement("x-gc-host");
        host.attachShadow({ mode: "open" }).innerHTML = "<button>Settings</button>";
        container.append(host);
        fx.hostRefs.push(new WeakRef(host));
        const plain = document.createElement("div");
        plain.textContent = "Settings";
        container.append(plain);
        fx.plainRefs.push(new WeakRef(plain));
      }
      fx.gcContainer = container;
    })()`);
    await waitForCondition(
      async () =>
        ev(`(() => {
          const hosts = fx.gcContainer.querySelectorAll("x-gc-host");
          return hosts.length === 30 && Array.from(hosts).every((h) => h.shadowRoot.firstChild.textContent === "设置");
        })()`),
      { label: "all 30 GC test hosts observed and translated" }
    );
    await ev(`(() => {
      fx.gcContainer.remove();
      fx.gcContainer = null;
    })()`);
    // Allow a discovery compaction slice to run, then force GC in both main & isolated worlds
    await sleep(300);
    for (let round = 0; round < 5; round++) {
      await send("HeapProfiler.collectGarbage", {}, sessionId);
      await ev(`typeof gc === "function" && gc()`);
      await ev(`typeof gc === "function" && gc()`, isolatedWorld);
      await sleep(120);
      const alive = await ev(`fx.hostRefs.filter((r) => r.deref() !== undefined).length`);
      if (alive === 0) break;
    }
    const gcCounts = await ev(`({
      hostsAlive: fx.hostRefs.filter((r) => r.deref() !== undefined).length,
      plainAlive: fx.plainRefs.filter((r) => r.deref() !== undefined).length
    })`);
    assert.deepEqual(gcCounts, { hostsAlive: 0, plainAlive: 0 });
    console.log("PASS 7/7: detached observed hosts GC cleanly (0/30 retained)");

    const appTarget = await send("Target.createTarget", { url: "about:blank" });
    const appSession = await send("Target.attachToTarget", { targetId: appTarget.targetId, flatten: true });
    const appSessionId = appSession.sessionId;
    await send("Page.enable", {}, appSessionId);
    const appPage = await send("Page.getFrameTree", {}, appSessionId);
    const appEval = (expression, contextId) => ev(expression, contextId, appSessionId);
    await appEval(`(() => {
      document.body.className = 'theme-standalone';
      document.body.innerHTML = '<div id="root"><div><div class="agy-shell">' +
        '<div data-testid="title-menu-bar"><div>' +
        '<button data-testid="title-menu-bar-item" id="brand">Antigravity</button>' +
        '<button data-testid="title-menu-bar-item" id="view"><span id="moving">View</span>' +
        '<span id="projector"><span id="projected">Settings</span></span></button></div></div>' +
        '<div class="agy-inset-shell"><div><button data-testid="app-icon-new-conversation-button"' +
        ' id="new" aria-label="New Conversation"></button></div>' +
        '<div role="navigation"><div><button data-testid="settings-button" id="settings">Settings</button>' +
        '<button id="conversation">Settings</button></div></div>' +
      '<section data-testid="settings-main-scroller"><span id="pin240">Pin Entire Project</span>' +
      '<input data-testid="settings-search-input" id="field240" placeholder="Settings" value="Settings">' +
      '<span data-testid="automation-name" id="user240">Pin Entire Project</span></section>' +
        '<div data-message-role="assistant" id="chat"><button data-testid="app-icon-new-conversation-button"' +
        ' id="chat-label" aria-label="New Conversation">Settings</button></div></div></div></div>' +
        '<div role="dialog" id="dlg">' +
        '<button id="dlg-ver">Version 2.39.0</button>' +
        '<button id="dlg-files">3 files changed</button>' +
        '<button id="dlg-dollar">Resets in $& min</button>' +
    '<span id="dlg-progress" aria-label="Plan, 2 of 5 steps done">Show 3 more (10 remaining)</span>' +
    '<span id="dlg-update">You have 3 conversations in progress. Updating will cancel them and you&apos;ll need to manually restart them.</span>' +
    '<span id="dlg-resume">You have 2 conversations in progress. Updating will interrupt them, and they will automatically resume once the update completes.</span>' +
    '<button id="dlg-branch">Push 2 commits to feature/$&</button>' +
        '<section data-markdown-root id="dlg-md"><span id="dlg-md-txt">Version 2.39.0</span></section>' +
        '<li class="conversation-row-sidebar" id="dlg-sidebar"><span id="dlg-sidebar-txt">3 files changed</span></li>' +
        '<li role="treeitem" id="dlg-tree"><span id="dlg-tree-txt">Settings</span></li>' +
        '</div></div>' +
        '<button data-testid="title-menu-bar-item" id="unscoped">Antigravity</button>';
      document.getElementById('projector').attachShadow({ mode: 'closed' }).innerHTML = '<slot></slot>';
    })()`);
    const { executionContextId: appWorld } = await send(
      "Page.createIsolatedWorld",
      { frameId: appPage.frameTree.frame.id, worldName: "standalone-app-preload" },
      appSessionId
    );
    await appEval(appRuntime, appWorld);
    await waitForCondition(() => appEval(`(() => {
      const byId = id => document.getElementById(id);
      return byId('pin240').textContent === '置顶整个项目' && byId('user240').textContent === 'Pin Entire Project' &&
        byId('field240').placeholder === '设置' && byId('field240').value === 'Settings' &&
        byId('brand').textContent === '反重力 App' && byId('moving').textContent === '视图' &&
        byId('settings').textContent === '设置' && byId('new').getAttribute('aria-label') === '新建对话' &&
        byId('dlg-ver').textContent === '版本 2.39.0' &&
        byId('dlg-files').textContent === '已更改 3 个文件' &&
        byId('dlg-progress').getAttribute('aria-label') === '计划，共 5 步，已完成 2 步' &&
    byId('dlg-progress').textContent === '再显示 3 项（剩余 10 项）' &&
    byId('dlg-update').textContent === '有 3 个对话正在进行。更新会取消这些对话，之后需要手动重新启动。' &&
    byId('dlg-resume').textContent === '有 2 个对话正在进行。更新会暂时中断这些对话，完成后将自动恢复。' &&
    byId('dlg-branch').textContent === '将 2 次提交推送到 feature/$&' &&
    byId('dlg-dollar').textContent === '将在 $& min 后重置';
    })()`), { label: "standalone App title menu, native buttons, and dialog dynamic patterns" });
    const protectedLabels = await appEval(`(() => {
      const byId = id => document.getElementById(id);
      return ['projected', 'conversation', 'chat-label', 'unscoped', 'dlg-md-txt', 'dlg-sidebar-txt', 'dlg-tree-txt']
        .map(id => byId(id).textContent)
        .concat(byId('chat-label').getAttribute('aria-label'));
    })()`);
    assert.deepEqual(protectedLabels, [
      "Settings",
      "Settings",
      "Settings",
      "Antigravity",
      "Version 2.39.0",
      "3 files changed",
      "Settings",
      "New Conversation",
    ]);
    await appEval("document.getElementById('chat').append(document.getElementById('moving'))");
    await waitForCondition(() => appEval("document.getElementById('moving').textContent === 'View'"),
      { label: "restore App chrome text moved into user content" });
    await appEval("document.getElementById('dlg-md').append(document.getElementById('dlg-ver'))");
    await waitForCondition(() => appEval("document.getElementById('dlg-ver').textContent === 'Version 2.39.0'"),
      { label: "restore dynamic-pattern text moved into data-markdown-root" });
    assert.equal(await appEval("document.querySelectorAll('template[slot^=cca-projection-]').length"),
      0, "projection probes cannot remain among application children");
    await appEval(`(() => {
      const root = document.getElementById('root');
      root.querySelector('.agy-shell').removeAttribute('class');
      root.insertAdjacentHTML('beforeend', '<button id="new-shell" data-testid="settings-button">Settings</button>' +
        '<pre id="new-code">Settings</pre><div data-message-role="user"><button id="new-user" data-testid="settings-button">Settings</button></div>');
    })()`);
    await waitForCondition(() => appEval("document.getElementById('new-shell').textContent === '设置'"),
      { label: "standalone root may outlive the shell class" });
    assert.deepEqual(await appEval("['new-code','new-user'].map(id=>document.getElementById(id).textContent)"),
      ["Settings", "Settings"]);
    assert.equal(await appEval("document.querySelectorAll('template[slot^=cca-projection-]').length"), 0);
    console.log("PASS standalone App: pinned chrome, dialog dynamic patterns, and new content boundaries verified");

    await checkStandaloneLabels({ send, ev, runtime: appRuntime, locale: "zh-CN" });
    await checkStandaloneLabels({ send, ev, runtime: twRuntime, locale: "zh-TW" });
    await checkStandaloneLabels({ send, ev, runtime: hkRuntime, locale: "zh-HK" });

    // A host can collapse the panel by clipping it while leaving the iframe alive.
    const visibilityPath = path.join(REPO_ROOT, "src-tauri/src/portal_package/antigravity-account-visibility.js");
    const visibilityModule = "data:text/javascript;base64," + fs.readFileSync(visibilityPath).toString("base64");
    await send("Page.bringToFront", {}, appSessionId);
    await appEval(`(async () => {
      const { watchAntigravityBalanceVisibility } = await import(${JSON.stringify(visibilityModule)});
      const clip = document.createElement("section");
      clip.style.cssText = "width:360px;height:200px;overflow:hidden";
      const frame = document.createElement("iframe");
      frame.style.cssText = "display:block;width:360px;height:200px;border:0";
      clip.append(frame);
      document.body.replaceChildren(clip);
      const view = frame.contentWindow;
      const root = view.document.documentElement;
      root.style.height = "100%";
      const amount = view.document.createElement("output");
      view.document.body.append(amount);

      let revision = 0;
      let replyRevision;
      const panel = window.accountPanel = {
        clip,
        frame,
        amount,
        view,
        reveal() {
          amount.textContent = "12.35";
          replyRevision = ++revision;
        },
        deliverDelayedReply() {
          if (replyRevision === revision) amount.textContent = "98.76";
        },
      };
      watchAntigravityBalanceVisibility(() => {
        revision++;
        amount.textContent = "";
      }, view);
      new view.IntersectionObserver(([entry]) => {
        panel.intersectionWidth = entry.intersectionRect.width;
      }, { threshold: 0.01 }).observe(root);
    })()`);
    await waitForCondition(() => appEval("accountPanel.intersectionWidth > 0"), { label: "visible account panel" });
    await appEval("accountPanel.reveal()");
    assert.equal(await appEval("accountPanel.amount.textContent"), "12.35");
    await appEval('accountPanel.clip.style.width = "0"');
    await waitForCondition(() => appEval("accountPanel.intersectionWidth === 0"), { label: "fully clipped panel" });
    assert.equal(await appEval("accountPanel.view.document.hidden"), false);
    await waitForCondition(() => appEval('accountPanel.amount.textContent === ""'), { label: "clear a fully clipped balance" });
    await appEval('accountPanel.deliverDelayedReply(); accountPanel.clip.style.width = "360px"');
    await waitForCondition(() => appEval("accountPanel.intersectionWidth > 0"), { label: "reopened account panel" });
    assert.equal(await appEval("accountPanel.amount.textContent"), "");

    for (const [dimension, viewportSize, size] of [["width", "innerWidth", 360], ["height", "innerHeight", 200]]) {
      await appEval("accountPanel.reveal()");
      assert.equal(await appEval("accountPanel.amount.textContent"), "12.35");
      await appEval(`accountPanel.frame.style.${dimension} = "0"`);
      await waitForCondition(() => appEval(`accountPanel.view.${viewportSize} === 0`), { label: `zero-${dimension} panel viewport` });
      await waitForCondition(() => appEval('accountPanel.amount.textContent === ""'), { label: `clear the zero-${dimension} panel balance` });
      await appEval(`accountPanel.deliverDelayedReply(); accountPanel.frame.style.${dimension} = "${size}px"`);
      await waitForCondition(() => appEval(`accountPanel.view.${viewportSize} === ${size}`), { label: `restored panel ${dimension}` });
      assert.equal(await appEval("accountPanel.amount.textContent"), "");
    }
    console.log("PASS standalone App account panel: collapsing clears balance and discards delayed replies");

    console.log("ALL 12 REAL-BROWSER ANTIGRAVITY DOM REGRESSION SUITES PASSED.");
  } finally {
    clearTimeout(guardTimer);
    try {
      await send("Browser.close");
    } catch {
      browser.kill();
    }
    await sleep(200);
    try {
      fs.rmSync(profileDir, { recursive: true, force: true });
    } catch {
      // best effort cleanup on Windows file locks
    }
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
