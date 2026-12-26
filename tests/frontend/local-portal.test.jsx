import React, { act, Profiler } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { LocalPortal } from "../../src/portal-runtime/LocalPortal";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
let element, root, handlers, renders;
const ticket = "test-only-confirmation";
const live = { mode: "live", keyStatus: "valid", balanceCny: 906.21, lowBalance: true, homepageLabel: null };
const official = { mode: "official", balanceCny: null, lowBalance: false, homepageLabel: null };
const direct = { ...official, mode: "direct" };
const plan = {
  from: "Provider", to: "Official", providerHost: null, confirmation: ticket, synchronizeHistory: true,
  files: [["config.toml", "Update"]], fields: [{ file: "config.toml", field: "model_provider" }],
};
const entry = (action = "account_status", client = "codex") => ({
  client, action, title: "Fixture", links: [{ id: "account", label: "账户中心" }],
});
const buttons = () => [...element.querySelectorAll("button")];
const button = name => buttons().find(x => x.textContent.trim() === name);
const calls = name => invoke.mock.calls.filter(([command]) => command === "local_portal_" + name);
const render = () => act(async () => root.render(<Profiler id="portal" onRender={() => renders.push(element.innerHTML)}><LocalPortal /></Profiler>));
async function click(name) {
  expect(button(name)).toBeDefined();
  await act(async () => button(name).click());
}
const focus = event => act(async () => { window.dispatchEvent(new Event(event)); });

beforeEach(() => {
  handlers = {
    context: () => entry(), privacy: () => false, status: () => official, open: () => undefined,
    preview: () => plan, discard: () => true, confirm: () => "Official",
  };
  invoke.mockReset().mockImplementation(async (cmd, args) => {
    const path = /^local_portal_(\w+)$/.exec(cmd);
    if (!path || !Object.hasOwn(handlers, path[1])) throw Error("Unexpected command");
    return handlers[path[1]](args);
  });
  element = document.createElement("div");
  document.body.append(element);
  root = createRoot(element);
  renders = [];
});
afterEach(async () => {
  await act(async () => root.unmount());
  element.remove();
  vi.useRealTimers();
  expect(invoke.mock.calls.every(([cmd]) => cmd.startsWith("local_portal_"))).toBe(true);
});

test("the native context fixes the client; official status has no provider key or homepage control", async () => {
  await render();
  expect(element.textContent).toContain("Codex Desktop");
  expect(element.textContent).toContain("当前使用官方订阅");
  expect(element.textContent).not.toContain("服务商密钥");
  expect(calls("status")).toEqual([["local_portal_status", { refresh: false }]]);
  await click("刷新状态");
  expect(calls("status").at(-1)[1]).toEqual({ refresh: true });
  expect(calls("preview")).toHaveLength(0);
});

test("Antigravity App opens the read-only account window with the configured identity", async () => {
  handlers.context = () => entry("account_status", "antigravity");
  handlers.status = () => live;
  await render();
  expect(element.textContent).toContain("Antigravity App");
  expect(element.textContent).toContain("服务商密钥已验证");
  expect(calls("preview")).toHaveLength(0);
  expect(calls("confirm")).toHaveLength(0);
});

test("an unexpected Antigravity switch context cannot enter preview", async () => {
  handlers.context = () => entry("switch_official", "antigravity");
  await render();
  expect(element.textContent).toContain("入口已失效");
  expect(calls("preview")).toHaveLength(0);
  expect(calls("confirm")).toHaveLength(0);
});

test("balance and independently verified key status are rendered separately; failures retain L1", async () => {
  handlers.status = () => live;
  await render();
  expect(element.textContent).toContain("906.21（余额较低）");
  expect(element.textContent).toContain("服务商密钥已验证");
  handlers.status = () => ({ ...direct, keyStatus: "valid", homepageLabel: "官网" });
  await click("刷新状态");
  expect(element.textContent).toContain("余额查询失败");
  expect(element.textContent).toContain("服务商密钥已验证");
  expect(button("官网")).toBeUndefined();
  handlers.status = () => { throw Error("test-secret-provider-key"); };
  await click("刷新状态");
  expect(element.textContent).toContain("服务商密钥暂未核验");
  expect(element.textContent).not.toContain("test-secret-provider-key");
  await click("账户中心");
  expect(calls("open").at(-1)[1]).toEqual({ actionId: "account" });
});

test("only confirmed invalid keys reveal the native homepage action; stale native denial removes it", async () => {
  handlers.status = () => ({ ...direct, mode: "invalidKey", keyStatus: "invalid", homepageLabel: "服务商官网" });
  handlers.context = () => ({ ...entry("account_status", "claude"), links: [...entry().links, { id: "homepage", label: "静态官网" }] });
  await render();
  expect(element.textContent).toContain("Claude Desktop");
  expect(element.textContent).toContain("服务商密钥已确认无效");
  expect(button("静态官网")).toBeUndefined();
  handlers.status = () => direct;
  handlers.open = () => { throw Error("private-url"); };
  await click("服务商官网");
  expect(calls("open").at(-1)[1]).toEqual({ actionId: "homepage" });
  expect(button("服务商官网")).toBeUndefined();
  expect(element.textContent).not.toContain("private-url");
  expect(button("账户中心")).toBeDefined();
});

test("initial and delayed privacy reads are fail-closed; late balances cannot reappear after refocus", async () => {
  const gate = Promise.withResolvers();
  handlers.privacy = () => gate.promise;
  handlers.status = () => live;
  await render();
  expect(calls("status")).toHaveLength(0);
  await act(async () => gate.resolve(true));
  expect(element.textContent).toContain("余额已隐藏");
  const stale = Promise.withResolvers();
  handlers.status = () => stale.promise;
  await click("刷新状态");
  await focus("blur");
  handlers.privacy = () => { throw Error("unavailable"); };
  handlers.status = () => official;
  await focus("focus");
  await act(async () => stale.resolve(live));
  expect(element.textContent).toContain("当前使用官方订阅");
  expect(renders.every(markup => !markup.includes("906.21") && !markup.includes("余额较低"))).toBe(true);
});

test("the post-query privacy read precedes first disclosure; an unresponsive heartbeat expires a visible amount", async () => {
  vi.useFakeTimers();
  const afterQuery = Promise.withResolvers();
  handlers.status = () => live;
  handlers.privacy = vi.fn().mockResolvedValueOnce(false).mockImplementationOnce(() => afterQuery.promise)
    .mockImplementation(() => new Promise(() => {}));
  await render();
  expect(element.innerHTML).not.toContain("906.21");
  await act(async () => afterQuery.resolve(false));
  expect(element.textContent).toContain("906.21");
  await act(async () => vi.advanceTimersByTimeAsync(3001));
  expect(element.textContent).toContain("余额已隐藏");
  expect(element.innerHTML).not.toMatch(/906\.21|余额较低/);
});

test("an official preview shows client, files and history before one explicit confirmation, even on double click", async () => {
  handlers.context = () => entry("switch_official");
  const result = Promise.withResolvers();
  handlers.confirm = () => result.promise;
  await render();
  expect(element.textContent).toContain("Codex Desktop · 第三方 API → 官方订阅");
  expect(element.textContent).toContain("model_provider");
  expect(element.textContent).toContain("将同步本机 Codex 会话");
  expect(element.innerHTML).not.toContain(ticket);
  expect(calls("confirm")).toHaveLength(0);
  const confirm = button("确认切换");
  await act(async () => { confirm.click(); confirm.click(); });
  expect(calls("confirm")).toEqual([["local_portal_confirm", { confirmation: ticket }]]);
  expect(calls("discard")).toHaveLength(0);
  await act(async () => result.resolve("Official"));
  expect(element.textContent).toContain("已切换至官方订阅");
  expect(button("确认切换")).toBeUndefined();
});

test("an authorized saved route can be explicitly confirmed under privacy with a natively redacted host", async () => {
  handlers.context = () => entry("switch_saved_provider", "claude");
  handlers.privacy = () => true;
  handlers.preview = () => ({ ...plan, from: "Official", to: "Provider", providerHost: null, synchronizeHistory: false });
  handlers.confirm = () => "Provider";
  await render();
  expect(element.textContent).toContain("Claude Desktop · 官方订阅 → 第三方 API");
  expect(element.textContent).toContain("目标主机已隐藏");
  expect(calls("confirm")).toHaveLength(0);
  await click("确认切换");
  expect(element.textContent).toContain("已切换至第三方 API");
});

test("out-of-order previews and recovery-invalidated tickets cannot apply; retry requires another click", async () => {
  handlers.context = () => entry("switch_saved_provider");
  const stale = Promise.withResolvers();
  const saved = { ...plan, from: "Official", to: "Provider", providerHost: "fixture.test", confirmation: "fresh" };
  handlers.preview = vi.fn().mockImplementationOnce(() => stale.promise).mockResolvedValue(saved);
  await render();
  await focus("blur");
  await focus("focus");
  expect(element.textContent).toContain("fixture.test");
  await act(async () => stale.resolve({ ...saved, confirmation: "old", providerHost: "stale.test" }));
  expect(calls("discard")).toContainEqual(["local_portal_discard", { confirmation: "old" }]);
  expect(element.textContent).not.toContain("stale.test");
  handlers.confirm = () => { throw { code: "manual_review_required", detail: "test-only-secret" }; };
  await click("确认切换");
  expect(button("确认切换")).toBeUndefined();
  expect(element.textContent).toContain("未决或冲突的配置");
  expect(element.textContent).not.toContain("test-only-secret");
  await click("重新预览");
  await click("取消预览");
  await focus("focus");
  expect(element.textContent).toContain("预览已取消");
  expect(calls("confirm")).toEqual([["local_portal_confirm", { confirmation: "fresh" }]]);
});

test("mismatched target or unexplained missing provider host never yields a confirmation", async () => {
  handlers.context = () => entry("switch_saved_provider");
  await render();
  expect(button("确认切换")).toBeUndefined();
  expect(calls("discard")).toContainEqual(["local_portal_discard", { confirmation: ticket }]);
  handlers.preview = () => ({ ...plan, from: "Official", to: "Provider" });
  await click("重新预览");
  expect(button("确认切换")).toBeUndefined();
  expect(calls("confirm")).toHaveLength(0);
});
