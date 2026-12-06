// SPDX-License-Identifier: AGPL-3.0-only
;(() => {
  "use strict";
  if (!process.isMainFrame || location.protocol !== "app:" || location.hostname !== "-") return;
  const { ipcRenderer } = require("electron");
  const channel = "cca:codex-account:read";
  const openChannel = "cca:codex-account:open";
  const routeSwitchEnabled = false;
  const windowsEntrypoints = false;
  const webActions = [];
  const balanceEnabled = true;
  const invoke = (action, ...args) => ipcRenderer.invoke(channel, action, ...args);
  const scopeLabels = {
    accountAvailable: "账户可用余额",
    wallet: "钱包余额",
    subscription: "订阅剩余额度",
    rebate: "可用返佣余额",
    keyBudget: "密钥剩余额度",
  };
  function formattedBalance(info) {
    const balance = info.balance;
    if (balance && Number.isFinite(balance.amount) &&
        ["CNY", "USD"].includes(balance.currency) && Object.hasOwn(scopeLabels, balance.scope)) {
      const value = new Intl.NumberFormat("zh-CN", {
        style: "currency",
        currency: balance.currency,
        maximumFractionDigits: balance.currency === "USD" ? 4 : 2,
      }).format(balance.amount);
      return scopeLabels[balance.scope] + " · " + value;
    }
    if (Number.isFinite(info.balanceCny)) {
      return new Intl.NumberFormat("zh-CN", { style:"currency", currency:"CNY" }).format(info.balanceCny);
    }
    return "";
  }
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
  let active, entry;
  function mount(container, trigger = null) {
    const floating = trigger !== null;
    const section = document.createElement("section");
    section.setAttribute("aria-label", "服务商账户");
    section.dataset.ccaAccountPortal = "1";
    section.style.cssText = "flex:none;margin:8px;padding:8px;border:1px solid currentColor;border-radius:8px;font-size:12px;pointer-events:auto;-webkit-app-region:no-drag";
    if (floating) {
      section.id = "cca-account-portal-panel";
      section.dataset.ccaAccountFloating = "1";
      section.style.cssText += "position:fixed;inset-inline-start:0;z-index:10000;width:min(320px,calc(100vw - 16px));max-height:calc(100vh - 64px);overflow:auto;background:var(--color-surface-elevated-primary,Canvas);color:var(--color-text,CanvasText);box-shadow:0 4px 16px #0003";
      const bounds = trigger.control.getBoundingClientRect();
      if (trigger.placement === "footer") {
        const offset = Math.max(0, Math.ceil(window.innerHeight - bounds.top));
        section.style.bottom = offset + "px";
        section.style.maxHeight = `max(0px, calc(100vh - ${offset + 64}px))`;
      } else {
        section.style.top = Math.round(bounds.bottom) + "px";
      }
      const close = document.createElement("button");
      close.type = "button";
      close.textContent = "关闭账户面板";
      close.addEventListener("click", event => { if (event.isTrusted) closeFloating(true); });
      section.append(close, document.createElement("br"));
    }
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = balanceEnabled ? "刷新余额与密钥状态" : "核验密钥状态";
    button.style.cursor = "pointer";
    const status = document.createElement("div");
    status.setAttribute("role", "status");
    status.setAttribute("aria-live", "polite");
    const amount = document.createElement("div");
    amount.dataset.ccaAccountAmount = "1";
    section.append(button, status, amount);
    let seq = 0, expiry, timer, pending = false;
    let homepage;
    for (const [id, label] of webActions) {
      const control = document.createElement("button");
      control.type = "button";
      control.textContent = label;
      control.dataset.ccaAccountWebAction = id;
      if (id === "homepage") {
        homepage = control;
        control.hidden = true;
      }
      control.addEventListener("click", async event => {
        if (!event.isTrusted || control.hidden || !section.isConnected) return;
        const current = seq;
        control.disabled = true;
        let opened = false;
        try {
          opened = await invoke("open-link", id) === true;
        } catch {} finally {
          control.disabled = false;
        }
        if (!opened && current === seq) {
          reset();
          status.textContent = "网页入口暂不可用，请刷新账户状态";
        }
      });
      section.append(control);
    }
    if (homepage) amount.after(homepage);
    container.append(section);
    const clearDisplay = () => {
      amount.textContent = "";
      if (homepage) homepage.hidden = true;
      clearTimeout(expiry);
      clearTimeout(timer);
    };
    const reset = () => {
      seq++;
      pending = false;
      clearDisplay();
      status.textContent = "状态待查询";
    };
    reset();
    function monitorDisplay(id) {
      clearTimeout(expiry);
      clearTimeout(timer);
      if (amount.textContent || (homepage && !homepage.hidden)) {
        expiry = setTimeout(reset, 1600);
        timer = setTimeout(() => void maintain(id), 750);
      }
    }
    async function maintain(id) {
      try {
        if (id !== seq) return;
        const view = await invoke("display");
        if (id !== seq) return;
        if (view?.active !== true || document.hidden || !section.isConnected) {
          reset();
        } else {
          if (view.hidden !== false && amount.textContent) {
            amount.textContent = "";
            status.textContent += " · 余额已隐藏";
          }
          monitorDisplay(id);
        }
      } catch { if (id === seq) reset(); }
    }
    async function refresh() {
      if (pending || document.hidden || !section.isConnected) return;
      clearDisplay();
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
          if (balanceEnabled && info.hidden) status.textContent += " · 余额已隐藏";
          const balance = balanceEnabled && !info.hidden ? formattedBalance(info) : "";
          const showHomepage = homepage && info.homepageAvailable === true;
          if (balance || showHomepage) {
            const view = await invoke("display");
            if (id !== seq || !section.isConnected || document.hidden) return;
            if (view?.active !== true) {
              reset();
              return;
            }
            if (view.hidden === false) amount.textContent = balance;
            else if (balanceEnabled && !info.hidden) status.textContent += " · 余额已隐藏";
            if (showHomepage) homepage.hidden = false;
            monitorDisplay(id);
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
      container, section, floating,
      focus() { button.focus(); },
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
  function clearPanel() {
    active?.destroy();
    active = null;
  }
  function closeFloating(restoreFocus) {
    if (active?.floating) clearPanel();
    entry?.control.setAttribute("aria-expanded", "false");
    if (restoreFocus) window.requestAnimationFrame(() => {
      // The host can reconcile its title bar in response to the same key event.
      if (!active?.floating) entry?.control.focus({preventScroll: true});
    });
  }
  function onEscape(event) {
    if (event.isTrusted && event.key === "Escape" && active?.floating &&
        active.section.contains(event.target)) {
      event.preventDefault();
      event.stopImmediatePropagation();
      closeFloating(true);
    }
  }
  function removeEntry() {
    if (!entry) return;
    closeFloating(false);
    entry.control.remove();
    entry = null;
  }
  function openAccount() {
    attach();
    if (!active && entry) {
      active = mount(entry.frame, entry);
      entry.control.setAttribute("aria-expanded", "true");
    }
    active?.focus();
  }
  function profileRow(sidebar) {
    const matches = [...sidebar.querySelectorAll('button[aria-label]')].filter(button =>
      /^(open (the )?(profile|account) menu|打开(个人资料|账户|账号)菜单)$/i.test(button.getAttribute("aria-label")));
    if (matches.length !== 1) return null;
    const row = matches[0].closest(".sidebar-item")?.parentElement;
    return row?.childElementCount === 1 && sidebar.contains(row.parentElement) ? row : null;
  }
  function attachEntry(frame, anchor, placement) {
    const footer = placement === "footer";
    const neighbor = footer ? anchor.previousElementSibling : anchor.nextElementSibling;
    if (entry?.anchor === anchor && entry.frame === frame && entry.control === neighbor) {
      if (active && !active.section.isConnected) closeFloating(false);
      return;
    }
    removeEntry();
    clearPanel();
    const control = document.createElement("button");
    control.type = "button";
    control.textContent = footer ? "账户" : "账户与线路";
    control.setAttribute("aria-expanded", "false");
    control.setAttribute("aria-controls", "cca-account-portal-panel");
    control.style.cssText = "flex:none;padding:2px 6px;border-radius:4px;border:1px solid currentColor;font-size:12px;cursor:pointer;pointer-events:auto;-webkit-app-region:no-drag";
    if (footer) {
      control.dataset.ccaAccountFooter = "1";
      control.setAttribute("aria-label", "账户与线路");
      control.style.cssText += ";inline-size:36px;min-block-size:32px;padding:2px";
      anchor.before(control);
    } else {
      control.dataset.ccaAccountTopbar = "1";
      anchor.after(control);
    }
    control.addEventListener("click", event => {
      if (!event.isTrusted) return;
      if (active?.floating) closeFloating(true);
      else openAccount();
    });
    entry = {anchor, frame, control, placement};
  }
  function attach() {
    const frame = document.querySelector("[data-app-shell-frame]");
    const sidebar = frame?.querySelector("#app-shell-sidebar");
    const state = frame?.getAttribute("data-app-shell-sidebar-open");
    const mode = sidebar && [...sidebar.querySelectorAll('button[aria-label]')].some(button =>
      button.textContent.trim() === "Codex" && button.getAttribute("aria-label").includes("Codex"));
    const nativeWindowsShell = windowsEntrypoints &&
      frame?.getAttribute("data-app-shell-application-menu-bar") === "true";
    if (state === "true" && mode) {
      const footer = nativeWindowsShell && profileRow(sidebar);
      if (footer) {
        attachEntry(frame, footer, "footer");
        return;
      }
      removeEntry();
      if (active?.container !== sidebar || !active.section.isConnected) {
        clearPanel();
        active = mount(sidebar);
      }
      return;
    }
    // This exact Windows shell retains the sidebar container but unmounts its controls when folded.
    const toggle = nativeWindowsShell && state === "false" && sidebar &&
      frame.querySelector('button[data-app-shell-sidebar-trigger][aria-controls="app-shell-sidebar"][aria-expanded="false"]');
    if (!toggle) {
      removeEntry();
      clearPanel();
      return;
    }
    attachEntry(frame, toggle, "topbar");
  }
  if (windowsEntrypoints) window.addEventListener("keydown", onEscape, true);
  window.addEventListener("DOMContentLoaded", () => {
    const root = document.body;
    if (!root || document.documentElement?.dataset.codexWindowType !== "electron") return;
    const observer = new MutationObserver(attach);
    observer.observe(root, {
      childList: true, subtree: true, characterData: true, attributes: true,
      attributeFilter: ["data-app-shell-sidebar-open", "data-app-shell-application-menu-bar",
        "data-app-shell-sidebar-trigger", "aria-expanded", "aria-label"],
    });
    if (windowsEntrypoints) ipcRenderer.on(openChannel, openAccount);
    attach();
    window.addEventListener("pagehide", () => {
      observer.disconnect();
      if (windowsEntrypoints) {
        window.removeEventListener("keydown", onEscape, true);
        ipcRenderer.removeListener(openChannel, openAccount);
      }
      removeEntry();
      clearPanel();
    }, { once:true });
  }, { once:true });
})();
