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
  const ipc = electron?.ipcRenderer;
  if (!ipc || typeof ipc.invoke !== "function") return;
  if (typeof createCcaUnifiedPortalWidget !== "function") return;
  globalThis.__ccaClaudePortalPreloadMounted = true;

  let busy = false;
  let pendingSwitch = null;
  let switchTarget = "";
  let noteText = "";
  let errorText = "";
  const portalMenu = { brandName: "CCA", actions: [] };
  const routeReadError = "无法读取线路状态，请刷新后重试";
  let lastState = null;
  let widgetApi = null;
  let remaining = "";
  let usageDisplay = "";
  let groupName = "";
  const hasDetails = () => Boolean(remaining || usageDisplay || groupName);
  const balanceSchedule = createCcaPortalBalanceSchedule();
  let balanceUpdatedAt = 0;
  let rejectedKey = false;
  let generation = 0;
  let stateRequest = 0;
  let routeDirty = true;
  let readingState = false;
  let turnWatcher;
  let linkRequest = 0;
  let focused = !document.hidden;
  let querying = false;
  let retry = 0;
  let watchedGeneration = 0;

  const displayGuard = createCcaPortalDisplayGuard({
    intervalMs: 750,
    expiryMs: 2000,
    isActive: () => watchedGeneration === generation,
    check: async () => {
      const id = watchedGeneration;
      const allowed = await ipc.invoke("cca-claude-portal:display").catch(() => false);
      return id === generation && allowed === true && !document.hidden && focused;
    },
    onHide: () => {
      if (watchedGeneration === generation) {
        conceal();
        scheduleBalance();
      }
    },
  });

  function clearError() {
    ++linkRequest;
    errorText = "";
  }

  function conceal() {
    ++generation;
    turnWatcher?.reset();
    clearTimeout(retry);
    displayGuard.stop();
    remaining = usageDisplay = groupName = "";
    querying = false;
    if (lastState) renderState(lastState);
  }

  function watchDisplay(id) {
    watchedGeneration = id;
    displayGuard.start(false);
  }

  function leaveWindow() {
    ++stateRequest;
    if (readingState) routeDirty = true;
    readingState = false;
    conceal();
  }
  function resumeWindow() {
    // Focus and visibility events can arrive together, even before mount.
    if (!widgetApi || !focused || document.hidden || readingState || busy) return;
    if (!lastState || routeDirty) void refresh({ reason: "focus" });
    else void readBalance("focus");
  }
  window.addEventListener("blur", () => { focused = false; leaveWindow(); });
  window.addEventListener("focus", () => {
    focused = true;
    resumeWindow();
  });
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) leaveWindow();
    else resumeWindow();
  });

  const ERROR_LABELS = {
    "no-saved-3p-profile": "尚未配置网关线路",
    "relaunch-disabled": "当前发行版未开启线路切换",
    "untrusted-sender": "窗口来源校验未通过",
    "empty-handoff": "当前页面未检测到可接力的对话正文",
    "handoff-save-failed": "暂存接力上下文失败",
    "switch-failed": "切换失败，请检查 Claude 配置文件和配置库是否可读写后重试",
  };

  const MAX_CHAT_HANDOFF_CHARS = 12000;

  function formatError(code) {
    if (!code || code === "cancelled") return "";
    return ERROR_LABELS[code] || String(code);
  }

  function extractVisibleChatTurns(checkOnly = false) {
    if (typeof document === "undefined" || !document.body) return "";
    const chrome = "#cca-claude-portal-host, nav, aside, header, footer, [role='navigation'], [role='dialog'], [role='menu'], [contenteditable='true'], textarea, input, button, [role='button'], [hidden], [aria-hidden='true'], .sr-only, [role='toolbar'], time, svg, [data-testid*='message-actions'], [data-testid*='timestamp']";
    const messages = '[data-testid="user-message"], [data-testid*="assistant-message"], [data-testid="message"], .font-user-message, .font-claude-response, .font-claude-message, article';
    const fallback = "main p, main pre, main li";
    let selector = messages;
    let candidates = document.querySelectorAll(selector);
    if (![...candidates].some((el) => !el.closest(chrome))) {
      // Welcome and settings pages also contain paragraphs and lists.
      if (!/\/chat\/[^/]+/.test(loc.pathname + loc.hash)) return "";
      selector = fallback;
      candidates = document.querySelectorAll(selector);
    }
    const blocks = [];
    for (const el of candidates) {
      if (el.closest(chrome) || el.parentElement?.closest(selector)) continue;
      // Desktop wraps the body in an article with a duplicate screen-reader
      // heading and a toolbar. Never modify the live transcript.
      let body = el;
      if (el.querySelector?.(chrome)) {
        body = el.cloneNode(true);
        body.querySelectorAll(chrome).forEach((node) => node.remove());
        // Detached innerText falls back to textContent in Chromium.
        body.querySelectorAll("p, div, li, pre, br, blockquote, h1, h2, h3").forEach((node) => node.after("\n"));
      }
      const text = (body.innerText || body.textContent || "").replace(/\r\n/g, "\n").replace(/\n{3,}/g, "\n\n").trim();
      if (!text) continue;
      if (checkOnly) return true;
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
        if (el.disabled || el.readOnly || el.closest("#cca-claude-portal-host, aside, nav, [role='dialog'], [role='search'], [hidden], [aria-hidden='true']")) continue;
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
        const next = el.value ? el.value + "\n\n" + text : text;
        const setter = Object.getOwnPropertyDescriptor(
          el.tagName === "TEXTAREA" ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype,
          "value",
        )?.set;
        if (setter) setter.call(el, next);
        else el.value = next;
        el.dispatchEvent(new Event("input", { bubbles: true }));
        return el.value === next;
      }
      const sel = window.getSelection?.();
      if (sel && typeof document.execCommand === "function") {
        const range = document.createRange();
        range.selectNodeContents(el);
        range.collapse(false);
        sel.removeAllRanges();
        sel.addRange(range);
        const before = el.textContent;
        if (!document.execCommand("insertText", false, before ? "\n\n" + text : text)) return false;
        // Chromium dispatches the editor's own input event. A handled command
        // can still have been cancelled or ignored by the host.
        const flat = value => value.replace(/\s+/g, "");
        return el.textContent !== before && flat(el.textContent).endsWith(flat(text));
      }
      return false;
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
    let ta;
    try {
      ta = document.createElement("textarea");
      ta.value = text;
      ta.setAttribute("readonly", "1");
      ta.style.cssText = "position:fixed;left:-9999px;top:-9999px;opacity:0;";
      document.body.appendChild(ta);
      ta.select();
      const ok = typeof document.execCommand === "function" && document.execCommand("copy");
      return Boolean(ok);
    } catch {
      return false;
    } finally {
      ta?.remove();
    }
  }

  // The official landing page and the local sign-in screen have no account
  // footer. Use the floating trigger even in a narrow window. Read the current
  // path each time because the host can navigate without loading a new page.
  function isSignInView(requireEvidence = false) {
    const official = loc.origin === "https://claude.ai";
    const local = loc.protocol === "app:" && loc.host === "localhost";
    if ((official || local) && /^\/login(?:\/|$)/.test(loc.pathname)) return true;
    if (!official || loc.pathname !== "/" || document.querySelector('nav, aside, [data-testid="user-menu-button"]')) return false;
    // A missing sidebar during hydration is sufficient for layout only.
    return !requireEvidence || Boolean(document.querySelector('form input[type="email"]'));
  }

  let showingSignIn = false;
  function updateSignInView() {
    if (lastState?.mode === "1p" && showingSignIn !== isSignInView(true)) renderState(lastState);
  }

  function findClaudeSidebarAnchor(helpers) {
    if (isSignInView()) return null;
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
        /^(?:Settings|设置|設定|設置|Account|账户|帳戶|帳號|Profile|个人资料|個人資料)$/i.test(txt) ||
        /^(?:Settings|设置|設定|設置|Open settings|打开设置|開啟設定|打開設置|Account|账户|帳戶|帳號|Profile|个人资料|個人資料)/i.test(aria) ||
        /^(?:Settings|设置|設定|設置)/i.test(title);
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
    showingSignIn = st.mode === "1p" && isSignInView(true);
    const route = ccaPortalRoute({
      brand, slot: isProvider ? "provider" : st.mode === "1p" ? "official" : "unknown",
      configured: st.hasSaved3pProfile, keyStatus: rejectedKey && isProvider ? "invalid" : st.keyStatus,
      signedOut: st.signedOut || showingSignIn,
      allowSwitch: st.allowModeRelaunch,
    });
    const list = Array.isArray(st.actions) && st.actions.length > 0
      ? st.actions
      : (st.hasWebsiteUrl ? [{ id: "__website__", label: `打开 ${brand} 控制台` }] : []);
    const hasPendingHandoff = Boolean(st.hasPendingHandoff);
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
      ...route,
      canEditKey: Boolean(st.balanceEnabled && st.allowModeRelaunch),
      routeLabel: switchTarget ? "目标线路" : "当前线路",
      routeText: switchTarget || (st.localGateway ? "本机网关（余额不可用）" : route.routeText),
      switchHint: switchTarget ? "Claude 将重启，请勿关闭" : "",
      showBalance: Boolean(remaining),
      savedBalance: Boolean(remaining),
      balanceUpdatedAt,
      balanceText: remaining ? "剩余额度：" + remaining : "",
      remainingText: remaining,
      usageDisplay,
      groupName,
      amountMasked: !hasDetails(),
      actions: list,
      secondaryActionLabel,
      secondaryActionHint,
      secondaryActionHighlight,
      confirmPending: Boolean(pendingSwitch),
      confirmLabel: pendingSwitch?.chat ? "带上当前对话并切换"
        : pendingSwitch?.code ? "带上任务进展并切换" : "确认切换",
      confirmSecondaryLabel: pendingSwitch?.chat || pendingSwitch?.code ? "仅切换线路" : "",
      confirmSecondaryHint: "不暂存当前对话，也不同步 Code 会话",
      noteText: switchTarget ? "" : effectiveNote,
      busy,
      errorText,
    });
  }

  function checkChangedRoute() {
    if (routeDirty && !busy && !readingState && focused && !document.hidden) return refresh({ routeOnly: true });
  }

  async function refresh({ reportMount = false, reason = "auto", routeOnly = false } = {}) {
    // Balance visibility can stay unchanged across overlapping state reads.
    const request = ++stateRequest;
    const before = generation;
    const payload = reportMount
      ? { footerMounted: true, protocol: String(proto || "") }
      : undefined;
    readingState = true;
    routeDirty = false;
    const st = await ipc.invoke("cca-claude-portal:get-state", payload).catch(() => null);
    if (request === stateRequest) readingState = false;
    if (request !== stateRequest) return null;
    if (routeDirty) return refresh({ reason, routeOnly });
    if (!routeOnly && before !== generation) { routeDirty = true; return null; }
    if (!st || st.ok === false || !["1p", "3p"].includes(st.mode)) {
      pendingSwitch = null;
      noteText = "";
      clearError();
      lastState = null;
      conceal();
      errorText = routeReadError;
      renderState(portalMenu);
      return false;
    }
    if (errorText === routeReadError) clearError();
    if (pendingSwitch && (st.mode !== lastState?.mode || !st.allowModeRelaunch ||
        (st.mode === "1p" && !st.hasSaved3pProfile) ||
        (pendingSwitch.chat && st.hasPendingHandoff) || (pendingSwitch.code && !st.hasCodeSessions))) {
      pendingSwitch = null;
      noteText = "";
    }
    const modeChanged = lastState && st.mode !== lastState.mode;
    if (modeChanged) conceal();
    lastState = st;
    if (st.balanceEnabled && !turnWatcher) turnWatcher = watchClaudeTurns();
    if (!st.balanceEnabled || st.localGateway || !focused || document.hidden) {
      conceal();
      return true;
    }
    renderState(st);
    if (routeOnly) {
      if (modeChanged) scheduleBalance();
      return true;
    }
    return readBalance(reason);
  }

  async function readBalance(reason) {
    if (!lastState?.balanceEnabled || lastState.localGateway || !focused || document.hidden) return null;
    if (querying) return null;
    if (hasDetails() && balanceSchedule.remaining(reason)) {
      scheduleBalance();
      return null;
    }
    clearTimeout(retry);
    querying = true;
    // Leave the previous amount and its privacy monitor intact during the read.
    const id = generation;
    const account = await ipc.invoke("cca-claude-portal:balance", reason, "with-schedule").catch(() => null);
    if (id !== generation) return null;
    querying = false;
    if (!focused || document.hidden) return null;
    // A cache read on focus must not postpone a scheduled refresh.
    const refreshedAt = balanceSchedule.record(reason, account?.autoRetryMs);
    balanceSchedule.observeResult(account?.updatedAt);
    scheduleBalance();
    remaining = usageDisplay = groupName = "";
    rejectedKey = account?.keyStatus === "invalid";
    remaining = formatCcaPluginAmount(account);
    if (typeof account?.usageDisplay === "string") usageDisplay = account.usageDisplay.trim();
    if (typeof account?.groupName === "string") groupName = account.groupName.trim();
    balanceUpdatedAt = account?.updatedAt || refreshedAt;
    renderState(lastState);
    if (!hasDetails()) {
      displayGuard.stop();
      return true;
    }
    watchDisplay(id);
    return true;
  }

  function scheduleBalance() {
    clearTimeout(retry);
    if (!widgetApi?.isOpen?.() || !focused || document.hidden || !lastState?.balanceEnabled || lastState.localGateway) return;
    retry = setTimeout(() => void readBalance("timer"), balanceSchedule.retryDelay());
  }

  // A stopped or failed request also returns the composer to idle. Require
  // a new, finished reply in the same conversation, without reading its text.
  function watchClaudeTurns() {
    if (!window.MutationObserver || !document.body) return;
    const chatInput = '[data-testid="chat-input"]';
    const codeInput = '[data-testid="code-prompt-input"]';
    const input = chatInput + "," + codeInput;
    const stop = '[data-testid="chat-input-stop"],[data-testid="code-prompt-stop"]';
    const send = '[data-testid="chat-input-send"],[data-testid="code-prompt-send"]';
    const codeCell = '[data-testid="code-prompt-send-cell"]';
    const tailActions = '[data-testid="transcript-tail-actions"] [data-testid="message-actions"]';
    const assistant = '[data-testid="assistant-message"]';
    const actions = '[data-testid="message-actions"]';
    const failure = '[data-testid="session-error-banner"],[data-testid="chat-error"]';
    const inactive = '[hidden],[inert],[aria-hidden="true"],[role="dialog"],aside,nav';
    const visible = el => !el.closest(inactive) && el.getClientRects().length > 0;
    let running, timer, cancelledPage;
    function reset() {
      clearTimeout(timer);
      timer = running = null;
    }
    function cancel() {
      cancelledPage = loc.pathname + loc.hash;
      reset();
    }
    function inspect(settled = false) {
      if (!focused || document.hidden || busy || pendingSwitch || !lastState?.balanceEnabled) return reset();
      const page = loc.pathname + loc.hash;
      if (running && running.page !== page) reset();
      const code = /\/epitaxy\/local_[^/?#]+/.test(page);
      if (!code && !/\/(chat|cowork)\/[^/?#]+/.test(page)) return reset();
      const inputs = [...document.querySelectorAll(input)].filter(visible);
      const composer = inputs.length === 1 && inputs[0].matches(code ? codeInput : chatInput) &&
        inputs[0].closest('[data-cds="ChatComposer"]');
      if (!composer) return reset();
      const buttons = [...composer.querySelectorAll(stop + "," + send)].filter(visible);
      // Code removes the send button entirely when its draft is empty. Require
      // the still-mounted send cell so a disappearing composer cannot finish a turn.
      if (code ? !composer.querySelector(codeCell) || buttons.length > 1 : buttons.length !== 1) return reset();
      const working = buttons[0]?.matches(stop);
      if (!working) cancelledPage = null;
      if (!working && !running) return;
      const pane = composer.closest('[data-testid="primary-pane"]') || document;
      if (cancelledPage === page || pane.querySelector(failure)) return reset();
      const replies = pane.querySelectorAll(assistant);
      const reply = replies[replies.length - 1];
      const key = reply?.dataset.turnKey;
      const streaming = reply?.dataset.isStreaming === "true" || reply?.hasAttribute("data-busy");
      if (working) {
        if (!running || timer) {
          reset();
          running = { page, previous: streaming ? null : key };
        }
        if (key && streaming) running.key = key;
        return;
      }
      if (composer.hasAttribute("data-busy") || streaming) {
        if (timer) reset();
        return;
      }
      const empty = code ? !buttons.length && inputs[0].dataset.docEmpty === "true"
        : buttons[0].disabled && inputs[0].dataset.docEmpty !== "false";
      if (!empty || !key || key === running.previous || (running.key && key !== running.key)) {
        return reset();
      }
      if (settled) {
        reset();
        if (reply.dataset.isStreaming !== "false" || !visible(reply)) return;
        // The Code transcript renders its final toolbar below the virtualized rows.
        if (code ? [...pane.querySelectorAll(tailActions)].filter(visible).length !== 1 : !reply.querySelector(actions)) return;
        if (!querying && !balanceSchedule.remaining("turn")) void readBalance("turn");
      } else if (!timer) {
        running.key = key;
        timer = setTimeout(() => inspect(true), balanceSchedule.turnDelay());
      }
    }
    const controls = [input, stop, send, codeCell, assistant, actions, failure, '[data-cds="ChatComposer"]'].join(",");
    const relevant = node => node.nodeType === 1 && (node.matches(controls) || node.querySelector(controls));
    const observer = new window.MutationObserver(records => {
      if (records.some(r => r.type === "attributes" ? r.target.matches(controls)
          : [...r.addedNodes, ...r.removedNodes].some(relevant))) inspect();
    });
    observer.observe(document.body, { childList: true, subtree: true, attributes: true,
      attributeFilter: ["data-testid", "data-busy", "data-is-streaming", "data-turn-key", "data-doc-empty", "disabled"] });
    document.addEventListener("click", e => {
      if (e.target?.closest?.(stop)) cancel();
    }, true);
    document.addEventListener("keydown", e => {
      if (e.key === "Escape" && document.querySelector(stop)) cancel();
    }, true);
    document.addEventListener("input", e => {
      if (running && e.target?.closest?.(input)) cancel();
    }, true);
    return { reset };
  }

  async function confirmSwitch(carry) {
    if (busy || !lastState || !pendingSwitch) return;
    const { chat, code, page } = pendingSwitch;
    if (!carry && !chat && !code) return;
    const fromMode = lastState.mode;
    const targetMode = fromMode === "3p" ? "1p" : "3p";
    busy = true;
    ++stateRequest;
    readingState = false;
    routeDirty = true;
    turnWatcher?.reset();
    switchTarget = pendingSwitch.toLabel;
    pendingSwitch = null;
    noteText = "";
    clearError();
    renderState(lastState);
    try {
      if (carry && chat) {
        const content = loc.href === page ? extractVisibleChatTurns() : "";
        if (!content) {
          noteText = "";
          errorText = "当前对话已变化或没有可用内容，请重新选择切换方式";
          return;
        }
        const saved = await ipc.invoke("cca-claude-portal:save-handoff", {
          fromMode, title: document.title || "", content,
        });
        if (!saved?.ok) {
          noteText = "";
          errorText = formatError(saved?.reason || "handoff-save-failed");
          return;
        }
      }
      const payload = { targetMode, confirmed: true };
      if (carry && code) payload.syncCode = true;
      const res = await ipc.invoke("cca-claude-portal:switch-mode", payload);
      if (!res?.ok) {
        noteText = "";
        errorText = formatError(res?.reason || "switch-failed");
      }
    } catch {
      noteText = "";
      errorText = "线路切换暂不可用，请重试";
    } finally {
      switchTarget = "";
      busy = false;
      if (lastState) renderState(lastState);
      await checkChangedRoute();
    }
  }

  createCcaUnifiedPortalWidget({
    hostId: "cca-claude-portal-host",
    attrPrefix: "cca-claude",
    isHidden: () => (window.innerWidth || 0) < 460 && !isSignInView() && !document.querySelector("nav, aside"),
    findAnchor: findClaudeSidebarAnchor,
    onMounted: (api) => {
      widgetApi = api;
      renderState(portalMenu);
      window.navigation?.addEventListener("currententrychange", updateSignInView);
      window.addEventListener("popstate", updateSignInView);
      if (window.MutationObserver && document.body) {
        new window.MutationObserver(() => {
          if (loc.pathname === "/") updateSignInView();
        }).observe(document.body, { childList: true, subtree: true });
      }
      ipc.on?.("cca-claude-portal:route-changed", () => {
        routeDirty = true;
        if (pendingSwitch) {
          pendingSwitch = null;
          noteText = "线路配置已变化，请重新确认";
          if (lastState) renderState(lastState);
        }
        void checkChangedRoute();
      });
      void refresh({ reportMount: true, reason: "startup" });
    },
    onOpenChange: (open) => {
      if (!open) {
        ++linkRequest;
        clearTimeout(retry);
      }
      if (!open && pendingSwitch && !busy) {
        pendingSwitch = null;
        noteText = "";
        if (lastState) renderState(lastState);
      }
    },
    onOpen: () => {
      pendingSwitch = null;
      noteText = "";
      clearError();
      if (lastState) renderState(lastState);
      if (busy || readingState) return;
      if (lastState && !routeDirty && lastState.routeWatched !== false && typeof ipc.on === "function" &&
          !(lastState.handoffExpiresAt && Date.now() > lastState.handoffExpiresAt)) {
        void readBalance("open");
        return;
      }
      void refresh({ reason: "open" });
    },
    keyClient: "claude",
    onGroups: async input => lastState?.modelGroupsEnabled === true
      ? ipc.invoke("cca-claude-portal:groups",input) : undefined,
    onPending: () => ipc.invoke("cca-claude-portal:edit-key", "status", {op:"status"}),
    onEditKey: async (mode, input) => {
      const result = await ipc.invoke("cca-claude-portal:edit-key", mode, input);
      if (result === "saved" || result === "replaced" || result === "reload") {
        rejectedKey = false;
        routeDirty = true;
        conceal();
      }
      return result;
    },
    onRefresh: () => {
      pendingSwitch = null;
      noteText = "";
      clearError();
      if (lastState) renderState(lastState);
      return refresh({ reason: "manual" });
    },
    onOpenAction: async (id) => {
      const request = ++linkRequest;
      const result = await (id === "__website__"
        ? ipc.invoke("cca-claude-portal:open-website")
        : ipc.invoke("cca-claude-portal:open-action", id)).catch(() => null);
      const failure = "无法打开链接，请检查默认浏览器后重试";
      if (request !== linkRequest || (errorText && errorText !== failure)) return;
      errorText = result?.ok ? "" : failure;
      if (lastState) renderState(lastState);
    },
    onSwitch: async () => {
      if (busy || !lastState || readingState) return;
      turnWatcher?.reset();
      // Code sessions and handoffs can change while the default route stays
      // the same. Recheck them when the user requests a switch preview.
      const intent = ++linkRequest;
      if (!await refresh({ routeOnly: true }) || intent !== linkRequest || busy || !lastState) return;
      const brand = lastState.brandName || "CCA";
      const targetMode = lastState.mode === "3p" ? "1p" : "3p";
      clearError();
      if (lastState.allowModeRelaunch === false) {
        pendingSwitch = null;
        noteText = "";
        errorText = ERROR_LABELS["relaunch-disabled"];
        renderState(lastState);
        return;
      }
      if (targetMode === "3p" && !lastState.hasSaved3pProfile) {
        pendingSwitch = null;
        noteText = "";
        errorText = ERROR_LABELS["no-saved-3p-profile"];
        renderState(lastState);
        return;
      }
      const fromLabel = lastState.mode === "3p" ? `${brand} 网关` : "官方订阅";
      const toLabel = targetMode === "3p" ? `${brand} 网关` : "官方订阅";
      const chat = !lastState.hasPendingHandoff && Boolean(extractVisibleChatTurns(true));
      const code = Boolean(lastState.hasCodeSessions);
      pendingSwitch = { chat, code, page: loc.href, toLabel };
      noteText = `${fromLabel} → ${toLabel}，Claude 将重启。`;
      if (chat) noteText += "带上对话会在本机暂存最近的可见内容，重启后可填入输入框，不会自动发送。";
      if (code) noteText += chat ? "同时会尝试同步 Code 历史会话。" : "带上任务进展会尝试将 Code 历史会话同步到目标线路。";
      renderState(lastState);
    },
    onConfirmSwitch: () => confirmSwitch(true),
    onConfirmSecondary: () => confirmSwitch(false),
    onCancelSwitch: () => {
      if (busy) return;
      pendingSwitch = null;
      noteText = "";
      clearError();
      if (lastState) renderState(lastState);
    },
    onSecondaryAction: async () => {
      if (busy || pendingSwitch || !lastState?.hasPendingHandoff) return;
      busy = true;
      clearError();
      renderState(lastState);
      try {
        const taken = await ipc.invoke("cca-claude-portal:take-handoff");
        const handoff = taken && taken.handoff;
        if (!handoff || !handoff.content) {
          noteText = "接力上下文已过期或已被使用";
          await refresh();
          return;
        }
        const header =
          handoff.fromMode === "3p"
            ? "[跨线路接力 · 来自网关线路进展]\n以下是在网关线路继续处理后的最新进展，请在此对话基础上接着处理：\n\n"
            : "[跨线路接力 · 来自官方订阅对话]\n以下是此前在官方订阅中的对话上下文，请基于此继续处理，无需重复已完成步骤：\n\n";
        const fullText = `${header}${handoff.content}`;
        const composer = findChatComposer();
        const inserted = insertTextIntoComposer(composer, fullText);
        const copied = await copyToClipboard(fullText);
        if (!inserted) {
          if (copied) noteText = "已复制到剪贴板，接力内容已保留。请打开目标对话后粘贴或重试";
          else errorText = "无法填入或复制，接力内容已保留。请打开目标对话后重试";
          return;
        }
        const cleared = await ipc.invoke("cca-claude-portal:clear-handoff", taken.revision).catch(() => null);
        if (!cleared || cleared.ok === false) {
          noteText = "已填入接力上下文，暂存内容已变化，请核对后发送";
          return;
        }
        lastState = { ...lastState, hasPendingHandoff: false, pendingHandoffFrom: null };
        noteText = copied ? "已填入接力上下文并备份至剪贴板，请核对后发送" : "已填入接力上下文，未能备份到剪贴板，请核对后发送";
      } catch (err) {
        noteText = "";
        errorText = err instanceof Error ? err.message : "接力操作失败，请重试";
      } finally {
        busy = false;
        if (lastState) renderState(lastState);
        checkChangedRoute();
      }
    },
  });
})();
