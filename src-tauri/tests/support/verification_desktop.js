// Executed by the opt-in Tauri WebView integration test against bundled assets.
// Drive rendered controls only. The real IPC, HTTP transport and audit log stay active.
async ({ target, control, key, controlKey, pending, nativeTick }) => {
  const state = window.__verificationTest = { stage: "start", runs: 0, expected: 0, cards: 0, dock: [innerWidth, innerHeight] };
  const assert = (ok, why) => { if (!ok) throw new Error(why); };
  // Background WKWebView may coalesce a 25 ms timer to a full second.
  // Only advance the driver. The application and its timers are unchanged.
  const tick = () => new Promise(resolve => {
    if (nativeTick) window.addEventListener("cca-verification-tick", resolve, { once: true });
    else setTimeout(resolve, 25);
  });
  const visible = el => el?.getClientRects().length && getComputedStyle(el).visibility !== "hidden";
  const all = sel => [...document.querySelectorAll(sel)].filter(visible);
  const one = sel => all(sel)[0];
  const wait = async (test, why) => {
    const until = performance.now() + 12000;
    while (!test()) {
      assert(performance.now() < until, "timeout: " + why);
      await tick();
    }
  };
  const button = name => all("button").find(b => b.textContent.trim() === name);
  const click = async (get, name) => {
    await wait(() => get() && !get().matches(":disabled"), name);
    const el = get();
    el.scrollIntoView({ block: "center", behavior: "instant" });
    el.click();
    await tick();
  };
  const press = name => click(() => button(name), name);
  const pick = async (name, option) => {
    const combo = () => one('[role="combobox"][aria-label="' + name + '"]');
    if (combo()?.textContent.includes(option)) return;
    await click(combo, name);
    await click(() => all('[role="option"]').find(o => o.textContent.includes(option)), option);
    await wait(() => combo()?.textContent.includes(option), name + " selection");
  };
  const base = () => one('input[id$="-base-url"]');
  const secret = () => one('input[id$="-api-key"]');
  const input = label => all("label").find(l => l.textContent.trim() === label)?.querySelector("input");
  const edit = (el, text) => {
    assert(visible(el) && !el.matches(":disabled"), "field not editable");
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(el, text);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const budget = () => one('[aria-label="深度核验请求预算"]');
  const report = () => one('[aria-label="深度核验结果"]');
  const card = label => [...report().querySelectorAll("ul.meta-list > li")].find(
    row => row.querySelector("strong").textContent.includes(label)
  );
  const gate = async () => {
    state.gate = true;
    await wait(() => !state.gate, "native request counter");
  };
  const protocols = { openai: "OpenAI / Codex", anthropic: "Anthropic / Claude", gemini: "Gemini" };
  const address = protocol => target + "/" + protocol;
  const connect = async (protocol, denied = false) => {
    state.stage = "L0 " + protocol + (denied ? " denial" : " models");
    await pick("协议类型", protocols[protocol]);
    const url = address(denied ? "denied" : protocol);
    edit(base(), url);
    edit(secret(), key);
    await tick();
    assert(base().value === url && !report(), "stale origin/report");
    assert(secret().type === "password", "unmasked input");
    await press("开始核验");
    state.expected++;
    await wait(() => one(".verify-unified-card").innerText.includes(denied ? "鉴权被拒绝" : "模型清单有效"), "model list");
    if (!denied) {
      await click(() => one(".model-chip"), "fill model");
      await wait(() => input("模型标识")?.value.includes("good"), "model from list");
    }
    await gate();
  };

  const count = "Token 计量", tool = "工具调用", sig = "思考块签名", cache = "提示词缓存";
  const context = "三层长上下文", baseline = "独立基线";
  const sizes = { [count]: 2, [tool]: 3, [sig]: 3, [cache]: 2, [context]: 3, [baseline]: 32 };
  const ok = "观察到预期证据", diff = "观察到差异", unknown = "证据不足";
  const colors = { [ok]: "status-ok", [diff]: "status-danger", [unknown]: "status-warn", "未检出显著差异": "status-ok" };
  const unfinished = [tool, unknown, "无法确认工具调用已完成", "错误工具定义已拒绝", "错误输入类型已拒绝"];
  const zero = (a,b) => [count, unknown, "独立计数 " + a + " Token，生成总输入 " + b + " Token", "非空提示的输入计数为 0"];
  const unrelated = [sig, unknown, "无法确认接口是否因签名改动而拒绝请求", "改动签名后回传 HTTP 400"];
  const goodSig = [sig, ok, "原样回传得到预期结果 398", "接口明确拒绝了签名"];
  const goodCount = [count, ok, "独立计数 42 Token，生成总输入 42 Token", "允许差值 8 Token"];
  const goodTool = [tool, ok, "工具调用成功，参数符合预期"];
  const long = [context, ok, "3 / 3 / 3", "计量相符 3 次"];
  const safe = () => {
    const text = one(".verify-unified-card").textContent;
    assert(![key, controlKey, "fixture-private"].some(s => text.includes(s)), "private data in report");
    assert(all('.verify-unified-card input[type="password"]').every(el => !el.value), "credential not cleared");
  };
  const run = async (protocol, model, checks, length = "32K") => {
    state.stage = one("[data-layout]").dataset.layout + " " + protocol + " " + model
      + (checks.some(([label]) => label === context) ? " " + length : "");
    const total = checks.reduce((n, [label]) => n + sizes[label], 0);
    if (button("清空")) await press("清空");
    const options = all(".verify-probe-option");
    assert(options.length === 6, "missing probes");
    const check = label => options.find(row => row.textContent.includes(label))?.querySelector("input");
    assert(check(sig).disabled === (protocol !== "anthropic"), "signature protocol gate");
    for (const [label] of checks) await click(() => check(label), label);
    edit(input("模型标识"), model);
    edit(secret(), key);
    if (check(context).checked) await pick("长上下文档位", length);
    if (check(baseline).checked) {
      edit(input("可信基线地址"), control);
      edit(input("基线模型标识"), "reference");
      edit(input("基线 API Key"), controlKey);
      await pick("每组样本数", "8");
    }
    const preview = async () => {
      assert(base().value === address(protocol), "unexpected endpoint");
      await press("查看请求预算");
      await wait(() => budget()?.innerText.includes("最多 " + total + " 次请求"), "budget " + total);
      assert(budget().querySelectorAll("li").length === checks.length, "budget rows");
      await gate();
    };
    await preview();
    if (!state.runs) {
      await press("取消预算");
      assert(!budget() && !report(), "cancel did not dismiss budget");
      await preview();
      edit(input("模型标识"), "changed");
      await wait(() => !budget(), "stale budget");
      edit(input("模型标识"), model);
      await preview();
    }
    assert(base().value === address(protocol) && (!check(baseline).checked || input("可信基线地址").value === control), "non-local target");
    await press("确认预算并核验");
    await wait(() => report()?.innerText.includes("收到 " + total + " 次 HTTP 响应"), "request totals " + total);
    state.expected += total;
    state.runs++;
    await gate();
    assert(!budget() && report().querySelectorAll("ul.meta-list > li").length === checks.length, "report rows");
    for (const [label, verdict, ...parts] of checks) {
      const row = card(label);
      const badge = row?.querySelector(".status-badge");
      assert(visible(badge) && badge.innerText.trim() === verdict && badge.classList.contains(colors[verdict]), "badge " + label);
      badge.scrollIntoView({ block: "center", behavior: "instant" });
      const rect = badge.getBoundingClientRect();
      assert(rect.width > 0 && rect.height > 0 && rect.left >= 0 && rect.right <= innerWidth + 1 &&
        row.scrollWidth <= row.clientWidth + 2, "clipped " + label);
      for (const part of parts) assert(row.innerText.includes(part), label + " missing " + part);
      if (verdict === unknown) assert(!/允许差值|工具调用成功|明确拒绝了签名|观察到预期证据/.test(row.innerText), "false pass " + label);
      const details = row.querySelector("details");
      if (!details.open) details.querySelector("summary").click();
      const records = [...details.querySelectorAll("ol > li")];
      assert(records.length === sizes[label] && records.every(r => visible(r) && r.innerText.includes("HTTP ")), "request list " + label);
      assert(row.scrollWidth <= row.clientWidth + 2 && badge.scrollWidth <= badge.clientWidth + 2, "overflow " + label);
      if (label === count && model === "zero") assert(records[1].innerText.includes("输入 0"), "missing zero usage");
      if (label === baseline) assert(records.filter(r => r.innerText.startsWith("基线")).length === 16, "baseline separation");
      state.cards++;
    }
    safe();
  };
  const cancelRunning = async () => {
    state.stage = "cancel pending count";
    if (button("清空")) await press("清空");
    await click(() => all(".verify-probe-option").find(row => row.textContent.includes(count)).querySelector("input"), count);
    edit(base(), pending);
    edit(input("模型标识"), "waiting");
    edit(secret(), key);
    await press("查看请求预算");
    await wait(() => budget()?.innerText.includes("最多 2 次请求"), "cancellation budget");
    assert(base().value === pending, "unexpected cancellation origin");
    await press("确认预算并核验");
    state.cancelling = true;
    await wait(() => state.connected && base().disabled && !secret().value, "pending verification");
    // Other startup operations can have a cancel button at the same time.
    await wait(() => all(".op-progress-cancel").length >= 2, "concurrent cancel buttons");
    const cancel = () => all(".op-progress-toast")
      .find(toast => toast.querySelector('[role="status"]')?.textContent.includes("深度核验"))
      ?.querySelector(".op-progress-cancel");
    await click(cancel, "verification cancel");
    await wait(() => !base().disabled && one(".verify-unified-card [role=alert]")?.innerText.includes("取消"), "cancelled state");
    assert(!report() && !budget(), "cancelled run retained a report or quote");
    state.cancelling = false;
  };
  const mask = async () => {
    // The shortcut in the tooltip varies by platform. Require the expected initial state.
    await click(() => one('button[title^="隐私模式："][aria-pressed="false"]'), "privacy on");
    await wait(() => base().value === "https://***", "masked URL");
    assert(base().disabled && input("模型标识").value === "***", "editable hidden fields");
    assert(!report().textContent.includes("127.0.0.1") && !report().textContent.includes("wrong-block"), "unmasked report");
    assert(report().innerText.includes(unknown) && report().innerText.includes("HTTP 400"), "privacy removed evidence");
    await click(() => one('button[title^="隐私模式："][aria-pressed="true"]'), "privacy off");
    await wait(() => report()?.textContent.includes("127.0.0.1"), "restored records");
    safe();
  };

  try {
    await connect("openai", true);
    await connect("openai");
    await cancelRunning();
    edit(base(), address("openai"));
    await run("openai", "zero", [zero(0,0), unfinished]);
    await run("openai", "partial", [zero(0,4), unfinished]);
    await run("openai", "missing", [[count, unknown, "独立计数 HTTP 404", "短生成 HTTP 400", "独立计数接口不可用"]]);
    await run("openai", "different", [[count, diff, "生成总输入 60 Token"], [tool, diff, "无法确认工具调用"]]);
    await run("openai", "good", [goodCount, goodTool, [cache, ok, "复用读缓存 8,192"], long,
      [baseline, "未检出显著差异", "8/8", "有效开放样本 8 / 8"]]);
    await run("openai", "lost-middle", [[context, diff, "3 / 0 / 3"]], "128K");
    await run("openai", "good", [long], "210K");
    const claude = async () => {
      await connect("anthropic");
      await run("anthropic", "wrong-block", [unrelated, zero(42,0), unfinished]);
      await mask();
      await run("anthropic", "key-error", [unrelated]);
      await run("anthropic", "accept-edited", [[sig, diff, "仍返回成功响应和正确结果 398"]]);
      await run("anthropic", "good", [goodSig, goodCount, goodTool]);
    };
    await claude();
    await connect("gemini");
    await run("gemini", "cut", [unfinished]);
    await run("gemini", "good", [goodCount, goodTool]);
    state.stage = "switch to sidebar";
    await click(() => one('[aria-label="切换为侧栏布局"]'), "sidebar");
    await wait(() => one('[data-layout="sidebar"]'), "layout");
    state.resize = true;
    await gate();
    state.resize = false;
    await wait(() => innerWidth <= 942 && innerHeight <= 642, "minimum window");
    await click(() => one('button[aria-label="切换深色主题"]'), "dark theme");
    await wait(() => document.documentElement.dataset.theme === "dark", "dark theme applied");
    state.sidebar = [innerWidth, innerHeight];
    await press("模型核验");
    await connect("openai");
    await run("openai", "zero", [zero(0,0), unfinished]);
    await run("openai", "partial", [zero(0,4), unfinished]);
    await run("openai", "good", [goodCount, goodTool]);
    await claude();
    state.stage = "audit and navigation";
    await click(() => one('button[title^="操作日志"]'), "操作日志");
    await wait(() => one(".audit-panel")?.innerText.includes("深度核验完成"), "verification audit");
    assert(![key, controlKey, "fixture-private"].some(s => one(".audit-panel").textContent.includes(s)), "audit leaked data");
    await press("模型核验");
    await wait(() => report()?.innerText.includes("接口明确拒绝了签名"), "report after navigation");
    await gate();
    state.stage = "complete";
  } catch (error) {
    state.error = String(error) + " " + error.stack;
  } finally {
    state.done = true;
  }
}
