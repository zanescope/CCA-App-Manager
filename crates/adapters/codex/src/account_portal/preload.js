// SPDX-License-Identifier: AGPL-3.0-only
;(() => {
  "use strict";
  if (!process.isMainFrame || location.protocol !== "app:" || location.hostname !== "-") return;
  const { ipcRenderer } = require("electron");
  const channel = "cca:codex-account:read";
  const routeSwitchEnabled = false;
  const invoke = action => ipcRenderer.invoke(channel, action);
  function mountRouteSwitch(section, resetAccount) {
    const invokeSwitch = (action, id) => ipcRenderer.invoke("cca:codex-route:switch", action, id);
    const labels = { Official: "官方订阅", Provider: "已保存的 API 线路" };
    const block = document.createElement("div");
    block.hidden = true;
    block.style.marginTop = "8px";
    const button = text => {
      const control = document.createElement("button");
      control.type = "button";
      control.textContent = text;
      return control;
    };
    const preview = button("预览线路切换");
    preview.dataset.ccaRoutePreview = "1";
    const confirm = button("确认切换");
    confirm.dataset.ccaRouteConfirm = "1";
    const cancel = button("取消预览");
    cancel.dataset.ccaRouteCancel = "1";
    const recover = button("核对切换结果");
    recover.dataset.ccaRouteRecover = "1";
    const status = document.createElement("div");
    status.dataset.ccaRouteStatus = "1";
    status.setAttribute("role", "status");
    block.append(preview, confirm, cancel, recover, status);
    section.append(block);
    let ticket, running = false, disconnected = false;
    function show(result, action) {
      const review = result?.status === "preview";
      const pending = result?.status === "pending" || result?.status === "reconnect";
      ticket = review ? result.id : undefined;
      preview.hidden = review || pending;
      confirm.hidden = cancel.hidden = !review;
      recover.hidden = !pending;
      if (review) {
        const host = result.providerHost ? " · " + result.providerHost : "";
        status.textContent = labels[result.from] + " → " + labels[result.to] + host + "。新会话将使用所选线路。";
      } else if (["committed", "recovered"].includes(result?.status)) {
        status.textContent = "当前使用" + labels[result.to];
      } else if (result?.status === "ready") {
        status.textContent = "";
      } else if (result?.status !== "unconfigured" && action !== "status") {
        status.textContent = ({
          cancelled: "预览已取消",
          stale: "线路配置已变化，请重新预览",
          endpoint: "此发行版未授权已保存的服务商线路",
          pending: "切换结果待核对。若退出 Codex 后仍未完成，可在管理器恢复。",
          reconnect: "切换记录已保存，等待 Codex 重连后核对。",
        })[result?.status] ?? "线路切换暂不可用";
      } else if (result?.status === "pending") {
        status.textContent = "切换结果待核对";
      } else if (result?.status === "unavailable" && action === "status") {
        status.textContent = "线路切换暂不可用";
        preview.hidden = true;
      }
      if (["ready", "pending", "unavailable"].includes(result?.status)) block.hidden = false;
    }
    async function run(action, event) {
      if (running || disconnected || (event && !event.isTrusted)) return;
      running = true;
      for (const control of [preview, confirm, cancel, recover]) control.disabled = true;
      if (action === "confirm" || action === "recover") resetAccount();
      try {
        const result = await invokeSwitch(action, ticket);
        if (!disconnected && block.isConnected) show(result, action);
        else if (result?.status === "preview") await invokeSwitch("cancel", result.id);
      } catch {
        if (!disconnected && action !== "status") show(undefined, action);
      } finally {
        running = false;
        for (const control of [preview, confirm, cancel, recover]) control.disabled = false;
      }
    }
    for (const [control, action] of [[preview, "preview"], [confirm, "confirm"],
      [cancel, "cancel"], [recover, "recover"]]) {
      control.addEventListener("click", event => void run(action, event));
    }
    void run("status");
    return () => {
      disconnected = true;
      if (ticket) void invokeSwitch("cancel", ticket).catch(() => {});
    };
  }
  let active;
  function mount(sidebar) {
    const section = document.createElement("section");
    section.setAttribute("aria-label", "服务商账户");
    section.dataset.ccaAccountPortal = "1";
    section.style.cssText = "flex:none;margin:8px;padding:8px;border:1px solid currentColor;border-radius:8px;font-size:12px;pointer-events:auto;-webkit-app-region:no-drag";
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = "刷新余额与密钥状态";
    button.style.cursor = "pointer";
    const status = document.createElement("div");
    status.setAttribute("role", "status");
    status.setAttribute("aria-live", "polite");
    const amount = document.createElement("div");
    amount.dataset.ccaAccountAmount = "1";
    section.append(button, status, amount);
    sidebar.append(section);
    let seq = 0, expiry, timer, pending = false;
    const clearAmount = () => {
      amount.textContent = "";
      clearTimeout(expiry);
      clearTimeout(timer);
    };
    const reset = () => {
      seq++;
      pending = false;
      clearAmount();
      status.textContent = "状态待查询";
    };
    reset();
    function expireAfter() {
      clearTimeout(expiry);
      expiry = setTimeout(clearAmount, 1600);
    }
    async function maintain(id) {
      try {
        if (id !== seq || document.hidden || (await invoke("privacy"))?.hidden !== false) {
          if (id === seq) clearAmount();
          return;
        }
        if (id === seq && amount.textContent) {
          expireAfter();
          timer = setTimeout(() => void maintain(id), 750);
        }
      } catch { if (id === seq) clearAmount(); }
    }
    async function refresh() {
      if (pending || document.hidden || !section.isConnected) return;
      clearAmount();
      const id = ++seq;
      pending = true;
      status.textContent = "正在查询";
      try {
        const info = await invoke("account");
        if (id !== seq || !section.isConnected) return;
        if (info.mode === "official") status.textContent = "当前使用官方订阅";
        else if (info.mode !== "provider") status.textContent = "账户状态暂不可用";
        else {
          const key = { valid:"密钥已验证", invalid:"密钥已确认无效", missing:"密钥未配置", unknown:"密钥暂未核验" }[info.keyStatus] ?? "密钥暂未核验";
          status.textContent = key;
          if (info.hidden) status.textContent += " · 余额已隐藏";
          else if (Number.isFinite(info.balanceCny) && (await invoke("privacy"))?.hidden === false &&
                   id === seq && section.isConnected && !document.hidden) {
            amount.textContent = new Intl.NumberFormat("zh-CN", { style:"currency", currency:"CNY" }).format(info.balanceCny);
            expireAfter();
            timer = setTimeout(() => void maintain(id), 750);
          }
        }
      } catch { if (id === seq) status.textContent = "账户状态暂不可用"; }
      finally { if (id === seq) pending = false; }
    }
    const destroyRouteSwitch = routeSwitchEnabled ? mountRouteSwitch(section, reset) : null;
    button.addEventListener("click", event => {
      if (event.isTrusted) void refresh();
    });
    window.addEventListener("offline", reset);
    window.addEventListener("online", reset);
    window.addEventListener("blur", reset);
    document.addEventListener("visibilitychange", reset);
    return {
      sidebar, section,
      destroy() {
        destroyRouteSwitch?.();
        reset();
        section.remove();
        window.removeEventListener("offline", reset);
        window.removeEventListener("online", reset);
        window.removeEventListener("blur", reset);
        document.removeEventListener("visibilitychange", reset);
      },
    };
  }
  function attach() {
    const sidebar = document.querySelector('[data-app-shell-frame][data-app-shell-sidebar-open="true"] #app-shell-sidebar');
    const inCodex = sidebar && [...sidebar.querySelectorAll('button[aria-label]')].some(button =>
      button.textContent.trim() === "Codex" && button.getAttribute("aria-label").includes("Codex"));
    if (inCodex && active?.sidebar === sidebar && active.section.isConnected) return;
    if (active) active.destroy();
    active = inCodex ? mount(sidebar) : null;
  }
  window.addEventListener("DOMContentLoaded", () => {
    const root = document.body;
    if (!root || document.documentElement?.dataset.codexWindowType !== "electron") return;
    const observer = new MutationObserver(attach);
    observer.observe(root, {
      childList: true, subtree: true, characterData: true, attributes: true,
      attributeFilter: ["data-app-shell-sidebar-open", "aria-label"],
    });
    attach();
    window.addEventListener("pagehide", () => { observer.disconnect(); active?.destroy(); }, { once:true });
  }, { once:true });
})();
