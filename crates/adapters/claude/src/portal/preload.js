// SPDX-License-Identifier: AGPL-3.0-only
(function initCcaClaudePortalPreload() {
  if (globalThis.__ccaClaudePortalPreloadMounted) return;
  if (typeof process !== "undefined" && process.isMainFrame === false) return;
  if (typeof document === "undefined" || typeof window === "undefined") return;

  const loc = window.location;
  const proto = loc && loc.protocol;
  const hostName = String((loc && loc.hostname) || "").toLowerCase();
  const isLocal3p = proto === "app:" || proto === "file:";
  const isClaude1p = proto === "https:" && (hostName === "claude.ai" || hostName.endsWith(".claude.ai"));
  if (!isLocal3p && !isClaude1p) return;

  const electron = typeof require === "function" ? (() => { try { return require("electron"); } catch { return null; } })() : null;
  const ipc = globalThis.__ccaClaudePortalTestIpc || (electron && electron.ipcRenderer);
  if (!ipc || typeof ipc.invoke !== "function") return;
  if (typeof createCcaUnifiedPortalWidget !== "function") return;
  globalThis.__ccaClaudePortalPreloadMounted = true;

  let busy = false;
  let confirmPending = false;
  let noteText = "";
  let errorText = "";
  let lastState = null;
  let widgetApi = null;
  let remaining = "";
  let usageDisplay = "";
  let groupName = "";
  const hasDetails = () => Boolean(remaining || usageDisplay || groupName);
  let refreshedAt = 0;
  let generation = 0;
  let monitor = 0;
  let expiry = 0;
  let focused = !document.hidden;
  let querying = false;
  let retry = 0;
  let attempted = 0;

  function conceal() {
    ++generation;
    clearTimeout(retry);
    clearTimeout(monitor);
    clearTimeout(expiry);
    remaining = usageDisplay = groupName = "";
    querying = false;
    if (lastState) renderState(lastState);
  }

  function watchDisplay(id) {
    clearTimeout(expiry);
    expiry = setTimeout(() => { if (id === generation) conceal(); }, 2000);
    monitor = setTimeout(async () => {
      if (id !== generation) return;
      const allowed = await ipc.invoke("cca-claude-portal:display").catch(() => false);
      if (id !== generation) return;
      if (allowed !== true || document.hidden || !focused) return conceal();
      if (Date.now() - refreshedAt >= 60000) return void refresh(false, true);
      watchDisplay(id);
    }, 750);
  }

  window.addEventListener("blur", () => { focused = false; conceal(); });
  window.addEventListener("focus", () => {
    focused = true;
    if (lastState?.balanceEnabled) void refresh(false);
  });
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) conceal();
    else if (focused && lastState?.balanceEnabled) void refresh(false);
  });

  const ERROR_LABELS = {
    "no-saved-3p-profile": "尚未配置网关线路",
    "relaunch-disabled": "当前发行版未开启线路切换",
    "untrusted-sender": "窗口来源校验未通过",
    "empty-handoff": "当前页面未检测到可接力的对话正文",
    "handoff-save-failed": "暂存接力上下文失败",
  };

  const MAX_CHAT_HANDOFF_CHARS = 12000;

  function formatError(code) {
    if (!code || code === "cancelled") return "";
    return ERROR_LABELS[code] || String(code);
  }

  function extractVisibleChatTurns() {
    if (typeof document === "undefined" || !document.body) return "";
    const isIgnored = (el) => {
      if (!el || el.id === "cca-claude-portal-host") return true;
      return Boolean(
        el.closest &&
          el.closest(
            "#cca-claude-portal-host, nav, aside, header, footer, [role='navigation'], [role='dialog'], [role='menu'], [contenteditable='true'], textarea, input, button, [role='button'], [hidden], [aria-hidden='true'], .sr-only",
          ),
      );
    };
    const preferred = [
      ...document.querySelectorAll(
        '[data-testid="user-message"], [data-testid*="assistant-message"], [data-testid*="message"], .font-user-message, .font-claude-response, .font-claude-message, article',
      ),
    ].filter((el) => !isIgnored(el));
    const blocks = [];
    const seen = new Set();
    const candidates =
      preferred.length > 0 ? preferred : [...document.querySelectorAll("main p, main pre, main li")];
    for (const el of candidates) {
      if (isIgnored(el)) continue;
      if (preferred.length > 0 && preferred.some((other) => other !== el && other.contains(el))) continue;
      // Desktop wraps the body in an article with a duplicate screen-reader
      // heading and a toolbar. Never modify the live transcript.
      const chrome = "button, [role='button'], [role='toolbar'], time, svg, [hidden], [aria-hidden='true'], .sr-only, [data-testid*='message-actions'], [data-testid*='timestamp']";
      let body = el;
      if (el.querySelector?.(chrome)) {
        body = el.cloneNode(true);
        body.querySelectorAll(chrome).forEach((node) => node.remove());
        // Detached innerText falls back to textContent in Chromium.
        body.querySelectorAll("p, div, li, pre, br, blockquote, h1, h2, h3").forEach((node) => node.after("\n"));
      }
      const text = (body.innerText || body.textContent || "").replace(/\r\n/g, "\n").replace(/\n{3,}/g, "\n\n").trim();
      if (text.length < 2 || seen.has(text)) continue;
      seen.add(text);
      const testId = (el.getAttribute("data-testid") || "").toLowerCase();
      const cls = String(el.className || "").toLowerCase();
      const isUser = testId.includes("user") || cls.includes("user-message") || body.querySelector?.('[data-testid="user-message"], .font-user-message');
      const isAssistant = testId.includes("assistant") || cls.includes("claude-response") || cls.includes("claude-message") || body.querySelector?.('[data-testid*="assistant-message"], .font-claude-response, .font-claude-message');
      const prefix = isUser ? "【用户】" : isAssistant ? "【Claude】" : "";
      blocks.push(prefix ? `${prefix}\n${text}` : text);
    }
    if (blocks.length === 0) return "";
    let joined = blocks.join("\n\n---\n\n");
    if (joined.length > MAX_CHAT_HANDOFF_CHARS) {
      joined = `…（已保留最近对话内容）…\n\n${joined.slice(joined.length - MAX_CHAT_HANDOFF_CHARS)}`;
    }
    return joined;
  }

  function findChatComposer() {
    if (typeof document === "undefined") return null;
    const selectors = [
      'div.ProseMirror[contenteditable="true"]',
      '[data-testid="chat-input"][contenteditable="true"]',
      '[contenteditable="true"][role="textbox"]',
      'textarea[aria-label]',
      "textarea",
    ];
    for (const sel of selectors) {
      for (const el of document.querySelectorAll(sel)) {
        if (!el || (el.closest && el.closest("#cca-claude-portal-host"))) continue;
        const r = el.getBoundingClientRect ? el.getBoundingClientRect() : null;
        if (r && r.width > 40 && r.height > 16) return el;
      }
    }
    return null;
  }

  function insertTextIntoComposer(el, text) {
    if (!el) return false;
    try {
      el.focus();
      if (el.tagName === "TEXTAREA" || el.tagName === "INPUT") {
        const setter = Object.getOwnPropertyDescriptor(
          el.tagName === "TEXTAREA" ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype,
          "value",
        )?.set;
        if (setter) setter.call(el, text);
        else el.value = text;
        el.dispatchEvent(new Event("input", { bubbles: true }));
        return true;
      }
      if (typeof document.execCommand === "function") {
        const sel = window.getSelection ? window.getSelection() : null;
        if (sel) {
          const range = document.createRange();
          range.selectNodeContents(el);
          range.collapse(false);
          sel.removeAllRanges();
          sel.addRange(range);
        }
        if (document.execCommand("insertText", false, text)) {
          el.dispatchEvent(new Event("input", { bubbles: true }));
          return true;
        }
      }
      el.textContent = text;
      el.dispatchEvent(new Event("input", { bubbles: true }));
      return true;
    } catch {
      return false;
    }
  }

  async function copyToClipboard(text) {
    try {
      if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
        await navigator.clipboard.writeText(text);
        return true;
      }
    } catch {}
    try {
      const ta = document.createElement("textarea");
      ta.value = text;
      ta.setAttribute("readonly", "1");
      ta.style.cssText = "position:fixed;left:-9999px;top:-9999px;opacity:0;";
      document.body.appendChild(ta);
      ta.select();
      const ok = typeof document.execCommand === "function" && document.execCommand("copy");
      ta.remove();
      return Boolean(ok);
    } catch {
      return false;
    }
  }

  function findClaudeSidebarAnchor(helpers) {
    const vh = window.innerHeight || 720;
    const prefer = document.querySelector('[data-testid="user-menu-button"]');
    if (prefer && helpers.isElementVisible(prefer)) {
      const rect = prefer.getBoundingClientRect();
      if (rect.left >= -4 && rect.left <= 110 && rect.bottom >= vh - 120 && rect.top <= vh && rect.height >= 20 && rect.height <= 76) {
        const { sidebarEl, sidebarRect, isCollapsedRail } = helpers.resolveSidebarBounds(prefer, rect);
        const labelEnd = helpers.measureLabelEnd(prefer, rect, sidebarRect);
        return { button: prefer, rect, sidebarEl, sidebarRect, isCollapsedRail, labelEnd };
      }
    }

    const navs = [...document.querySelectorAll("nav, aside")].filter((el) => {
      if (!helpers.isElementVisible(el)) return false;
      const r = el.getBoundingClientRect();
      return r.left <= 10 && r.width >= 32 && r.width <= 460 && r.height >= vh * 0.5;
    });
    const scope = navs[0] || document;
    const candidates = scope.querySelectorAll('button, [role="button"], a');
    let labeledBest = null;
    let bottomBest = null;
    for (const el of candidates) {
      if (!el || el.id === "cca-claude-portal-host") continue;
      if (el.closest && el.closest("#cca-claude-portal-host,[role='dialog'],[role='alertdialog'],[role='menu']")) {
        continue;
      }
      if (!helpers.isElementVisible(el)) continue;
      const rect = el.getBoundingClientRect();
      if (rect.left < -4 || rect.left > 110) continue;
      if (rect.bottom < vh - 110 || rect.top > vh) continue;
      if (rect.height < 20 || rect.height > 76) continue;
      const txt = (el.textContent || "").replace(/\s+/g, " ").trim();
      const aria = (el.getAttribute("aria-label") || "").trim();
      const title = (el.getAttribute("title") || "").trim();
      const matchesLabel =
        /^(?:Settings|设置|Account|账户|Profile|个人资料)$/i.test(txt) ||
        /^(?:Settings|设置|Open settings|打开设置|Account|账户|Profile|个人资料)/i.test(aria) ||
        /^(?:Settings|设置)/i.test(title);
      if (matchesLabel && (!labeledBest || rect.bottom > labeledBest.rect.bottom)) {
        labeledBest = { el, rect };
      }
      const isBetterBottom =
        !bottomBest ||
        rect.bottom > bottomBest.rect.bottom + 6 ||
        (Math.abs(rect.bottom - bottomBest.rect.bottom) <= 6 && rect.left < bottomBest.rect.left);
      if (scope !== document && isBetterBottom) {
        bottomBest = { el, rect };
      }
    }
    const chosen = labeledBest || bottomBest;
    if (!chosen) return null;
    const { sidebarEl, sidebarRect, isCollapsedRail } = helpers.resolveSidebarBounds(chosen.el, chosen.rect);
    const labelEnd = helpers.measureLabelEnd(chosen.el, chosen.rect, sidebarRect);
    return { button: chosen.el, rect: chosen.rect, sidebarEl, sidebarRect, isCollapsedRail, labelEnd };
  }

  function renderState(st) {
    if (!widgetApi || !st) return;
    const brand = st.brandName || "CCA";
    const isProvider = st.mode === "3p";
    const hasConfig = Boolean(st.hasSaved3pProfile);
    const gatewayState = isProvider ? "active" : (hasConfig ? "standby" : "unconfigured");
    const slotBadge =
      gatewayState === "active" ? "使用中" : gatewayState === "standby" ? "未启用" : "未配置";
    const list = Array.isArray(st.actions) && st.actions.length > 0
      ? st.actions
      : (st.hasWebsiteUrl ? [{ id: "__website__", label: `打开 ${brand} 控制台` }] : []);
    const canSwitchNow =
      st.allowModeRelaunch !== false && (isProvider || hasConfig);
    const hasPendingHandoff = Boolean(st.hasPendingHandoff);
    const hasVisibleChat = Boolean(extractVisibleChatTurns());
    let secondaryActionLabel = "";
    let secondaryActionHint = "";
    let secondaryActionHighlight = false;
    if (hasPendingHandoff) {
      secondaryActionLabel = "填入跨线路接力上下文";
      secondaryActionHint =
        st.pendingHandoffFrom === "3p"
          ? "将网关期间的对话进展填入当前输入框（打开原 1P 对话后点击即可续接）"
          : "将官方订阅对话上下文填入当前输入框，在网关线路继续处理";
      secondaryActionHighlight = true;
    } else if (canSwitchNow && hasVisibleChat) {
      secondaryActionLabel = isProvider
        ? "打包进展并切回官方订阅"
        : `打包对话并切至 ${brand} 网关`;
      secondaryActionHint =
        "提取当前可见 Chat 对话并同窗切换模式（Code 会话切换时自动双向同步）";
    }
    const effectiveNote =
      noteText ||
      (hasPendingHandoff
        ? st.pendingHandoffFrom === "3p"
          ? "已携带网关期间对话接力：打开原官方对话后点下方填入即可续聊"
          : "已携带官方对话接力：点下方按钮即可填入输入框在网关续聊"
        : "");
    widgetApi.render({
      brandName: brand,
      badgeIconDataUrl: st.badgeIconDataUrl || null,
      themeAccent: st.themeAccent || null,
      activeSlot: isProvider ? "provider" : "official",
      gatewayState,
      slotBadge,
      routeText: isProvider ? `${brand} 网关` : "官方订阅",
      keyStatus: "",
      showBalance: isProvider && Boolean(remaining),
      balanceText: remaining ? "剩余额度 " + remaining : "",
      remainingText: remaining,
      usageDisplay,
      groupName,
      amountMasked: !hasDetails(),
      actions: list,
      allowSwitch: st.allowModeRelaunch !== false,
      switchLabel: isProvider ? "切回官方订阅" : `切换至 ${brand} 网关`,
      secondaryActionLabel,
      secondaryActionHint,
      secondaryActionHighlight,
      confirmPending,
      noteText: effectiveNote,
      busy,
      errorText,
    });
  }

  async function refresh(reportMount, force = false) {
    const before = generation;
    const payload = reportMount
      ? { footerMounted: true, protocol: String(proto || "") }
      : undefined;
    const st = await ipc.invoke("cca-claude-portal:get-state", payload).catch(() => null);
    if (before !== generation && lastState) return;
    if (!st || st.ok === false || typeof st.mode !== "string") return conceal();
    lastState = st;
    if (st.mode !== "3p" || !st.balanceEnabled || !isLocal3p || !focused || document.hidden) return conceal();
    renderState(st);
    if (querying || (hasDetails() && Date.now() - refreshedAt < (force ? 3000 : 60000))) return;
    // Refocusing within the main process cooldown must not leave a blank label.
    clearTimeout(retry);
    const delay = 3200 - (Date.now() - attempted);
    if (delay > 0) {
      retry = setTimeout(() => void refresh(false, force), delay);
      return;
    }
    attempted = Date.now();
    querying = true;
    const id = ++generation;
    clearTimeout(monitor);
    clearTimeout(expiry);
    if (hasDetails()) {
      remaining = usageDisplay = groupName = "";
      renderState(st);
    }
    const account = await ipc.invoke("cca-claude-portal:balance").catch(() => null);
    if (id !== generation) return;
    querying = false;
    if (!focused || document.hidden) return;
    const amount = typeof account === "number" ? account : account?.amountCny;
    if (Number.isFinite(amount) && amount >= 0) remaining = "¥" + amount.toFixed(2);
    if (typeof account?.usageDisplay === "string") usageDisplay = account.usageDisplay;
    if (typeof account?.groupName === "string") groupName = account.groupName;
    if (!hasDetails()) return;
    refreshedAt = Date.now();
    renderState(lastState);
    watchDisplay(id);
  }

  createCcaUnifiedPortalWidget({
    hostId: "cca-claude-portal-host",
    attrPrefix: "cca-claude",
    isHidden: () => (window.innerWidth || 0) < 460 && !document.querySelector("nav, aside"),
    findAnchor: findClaudeSidebarAnchor,
    onMounted: (api) => {
      widgetApi = api;
      globalThis.__ccaClaudePortalReposition = api.positionLayout;
      void refresh(true);
    },
    onOpenChange: (open) => {
      if (!open && confirmPending && !busy) {
        confirmPending = false;
        noteText = "";
        if (lastState) renderState(lastState);
      }
    },
    onOpen: () => {
      confirmPending = false;
      noteText = "";
      errorText = "";
      if (lastState) renderState(lastState);
      void refresh(false);
    },
    onRefresh: () => {
      confirmPending = false;
      noteText = "";
      errorText = "";
      if (lastState) renderState(lastState);
      return refresh(false, true);
    },
    onOpenAction: async (id) => {
      if (id === "__website__") {
        await ipc.invoke("cca-claude-portal:open-website");
      } else {
        await ipc.invoke("cca-claude-portal:open-action", id);
      }
    },
    onSwitch: () => {
      if (busy || !lastState) return;
      const brand = lastState.brandName || "CCA";
      const targetMode = lastState.mode === "3p" ? "1p" : "3p";
      errorText = "";
      if (lastState.allowModeRelaunch === false) {
        confirmPending = false;
        noteText = "";
        errorText = ERROR_LABELS["relaunch-disabled"];
        renderState(lastState);
        return;
      }
      if (targetMode === "3p" && lastState.hasSaved3pProfile === false) {
        confirmPending = false;
        noteText = "";
        errorText = ERROR_LABELS["no-saved-3p-profile"];
        renderState(lastState);
        return;
      }
      const fromLabel = lastState.mode === "3p" ? `${brand} 网关` : "官方订阅";
      const toLabel = targetMode === "3p" ? `${brand} 网关` : "官方订阅";
      confirmPending = true;
      noteText = `${fromLabel} → ${toLabel}，原窗口重启；Code 会话自动双向同步，Chat 对话可用下方按钮接力`;
      renderState(lastState);
    },
    onConfirmSwitch: async () => {
      if (busy || !lastState) return;
      const targetMode = lastState.mode === "3p" ? "1p" : "3p";
      busy = true;
      confirmPending = false;
      errorText = "";
      noteText = "正在切换并重启…";
      renderState(lastState);
      try {
        const res = await ipc.invoke("cca-claude-portal:switch-mode", { targetMode, confirmed: true });
        if (res && res.ok === false) {
          noteText = "";
          errorText = formatError(res.reason);
        }
      } catch (err) {
        noteText = "";
        errorText = err instanceof Error ? err.message : "线路切换暂不可用";
      } finally {
        busy = false;
        if (lastState) renderState(lastState);
      }
    },
    onCancelSwitch: () => {
      if (busy) return;
      confirmPending = false;
      noteText = "";
      errorText = "";
      if (lastState) renderState(lastState);
    },
    onSecondaryAction: async () => {
      if (busy || !lastState) return;
      busy = true;
      errorText = "";
      renderState(lastState);
      try {
        if (lastState.hasPendingHandoff) {
          const taken = await ipc.invoke("cca-claude-portal:take-handoff");
          const handoff = taken && taken.handoff;
          if (!handoff || !handoff.content) {
            noteText = "接力上下文已过期或已被使用";
            await refresh(false);
            return;
          }
          const header =
            handoff.fromMode === "3p"
              ? "[跨线路接力 · 来自网关线路进展]\n以下是在网关线路继续处理后的最新进展，请在此对话基础上接着处理：\n\n"
              : "[跨线路接力 · 来自官方订阅对话]\n以下是此前在官方订阅中的对话上下文，请基于此继续处理，无需重复已完成步骤：\n\n";
          const fullText = `${header}${handoff.content}`;
          const composer = findChatComposer();
          const inserted = insertTextIntoComposer(composer, fullText);
          await copyToClipboard(fullText);
          await ipc.invoke("cca-claude-portal:clear-handoff").catch(() => {});
          lastState = { ...lastState, hasPendingHandoff: false, pendingHandoffFrom: null };
          noteText = inserted
            ? "已填入接力上下文（并备份至剪贴板），确认后即可直接发送"
            : "已复制到剪贴板：打开目标对话后按 Ctrl+V 粘贴发送即可续聊";
          return;
        }
        const turns = extractVisibleChatTurns();
        if (!turns) {
          errorText = ERROR_LABELS["empty-handoff"];
          return;
        }
        const targetMode = lastState.mode === "3p" ? "1p" : "3p";
        noteText = "正在打包对话并切换线路…";
        renderState(lastState);
        const saved = await ipc.invoke("cca-claude-portal:save-handoff", {
          fromMode: lastState.mode === "3p" ? "3p" : "1p",
          title: document.title || "",
          content: turns,
        });
        if (!saved || saved.ok === false) {
          noteText = "";
          errorText = formatError(saved && saved.reason);
          return;
        }
        const res = await ipc.invoke("cca-claude-portal:switch-mode", {
          targetMode,
          confirmed: true,
        });
        if (res && res.ok === false) {
          noteText = "";
          errorText = formatError(res.reason);
        }
      } catch (err) {
        noteText = "";
        errorText = err instanceof Error ? err.message : "接力操作失败，请重试";
      } finally {
        busy = false;
        if (lastState) renderState(lastState);
      }
    },
  });
})();
