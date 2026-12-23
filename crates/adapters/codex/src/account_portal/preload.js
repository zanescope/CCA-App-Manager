// SPDX-License-Identifier: AGPL-3.0-only
;(() => {
  "use strict";
  if (!process.isMainFrame || location.protocol !== "app:" || location.hostname !== "-") return;
  if (globalThis.__ccaCodexPortalPreloadMounted) return;
  const { ipcRenderer } = require("electron");
  if (typeof createCcaUnifiedPortalWidget !== "function") return;
  globalThis.__ccaCodexPortalPreloadMounted = true;

  const channel = "cca:codex-account:read";
  const routeChannel = "cca:codex-route:switch";
  const routeSwitchEnabled = false;
  const windowsEntrypoints = false;
  const webActions = [];
  const balanceEnabled = true;

  const invoke = (action, ...args) => ipcRenderer.invoke(channel, action, ...args);
  const invokeSwitch = (action, id) => ipcRenderer.invoke(routeChannel, action, id);

  const scopeLabels = {
    accountAvailable: "账户可用余额",
    wallet: "钱包余额",
    subscription: "订阅剩余额度",
    rebate: "可用返佣余额",
    keyBudget: "密钥剩余额度",
  };
  function routeLabel(slot) {
    const brand = meta.brandName || "CCA";
    if (slot === "Provider") return `${brand} 网关`;
    if (slot === "Official") return "官方订阅";
    return String(slot || "");
  }

  let meta = { brandName: "CCA", badgeIconDataUrl: null, themeAccent: null };
  let accountInfo = null;
  let balanceDisplay = "";
  let savedCredit = null;
  let creditGeneration = 0;
  let creditTimer = 0;
  let creditInFlight = false;
  let focused = !document.hidden;
  let balanceReadAt = 0;
  let usageDisplay = "";
  let groupName = "";
  const hasDetails = () => Boolean(balanceDisplay || usageDisplay || groupName);
  let balanceHidden = false;
  let homepageVisible = false;
  let routeState = "unconfigured";
  let routeSlotFromSwitch = null;
  let justSwitchedTo = null;
  let offerSignInReload = false;
  let pendingTicket = null;
  let previewTarget = "";
  let switchHint = "";
  let threadInfo = null;
  let noteText = "";
  let errorText = "";
  let busy = false;
  let accountPending = false;
  let routeDirty = false;
  let routeReady = false;
  let inspectedThread;
  let threadRequest = 0;
  let checkingSlot = null;
  let seq = 0;
  let previewGeneration = 0;
  let linkRequest = 0;
  let expiryTimer = 0;
  let maintainTimer = 0;
  let closeAfterForkTimer = 0;
  let widgetApi = null;

  function currentThreadId() {
    const hash = String(location.hash || "");
    const hm = hash.match(/^#?\/local\/([0-9a-zA-Z_-]{8,128})(?:[/?#]|$)/);
    if (hm) return hm[1];
    const pathname = String(location.pathname || "");
    const pm = pathname.match(/^\/local\/([0-9a-zA-Z_-]{8,128})(?:[/?#]|$)/);
    if (pm) return pm[1];
    return undefined;
  }

  // Recent desktop builds use memory history. The active sidebar row carries
  // the raw local thread ID as well as a separate, host-qualified UI key.
  const activeRow = '[data-app-action-sidebar-thread-row][data-app-action-sidebar-thread-active="true"]';
  const inactive = '[hidden],[inert],[aria-hidden="true"],[data-app-shell-active-page="false"]';
  function blockedThreadId() {
    const rows = document.querySelectorAll(activeRow);
    const routeId = currentThreadId();
    let id;
    for (const row of rows) {
      if (row.closest(inactive)) continue;
      const data = row.dataset;
      if (data.appActionSidebarThreadKind !== "local" || data.appActionSidebarThreadHostId !== "local") return;
      const candidate = data.sidebarArchiveThreadId;
      if (!candidate || (routeId && routeId !== candidate) || (id && id !== candidate)) return;
      id = candidate;
    }
    if (id && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(id)) return id;
  }

  function installMismatchAction() {
    const alertSelector = 'aside[role="alert"]';
    // Returning to the official route removes the managed provider. Codex
    // then reports modelProviderNotConfigured instead of modelProviderMismatch.
    // Keep organization policy blocks out of this allowlist.
    const titles = [
      "模型提供商不匹配", "模型供應商不符", "Model provider mismatch",
      "模型提供商不可用", "模型供應商無法使用", "Model provider unavailable",
    ];
    const settings = ["打开提供商设置", "開啟供應商設定", "Open provider settings"];
    const actionsFor = alert => {
      if (alert.closest(inactive + ',[data-turn-key],[data-conversation-role],[contenteditable="true"]')) return;
      // Side chats need not belong to the thread selected in the main sidebar.
      if (alert.closest("[data-right-panel-composer-overlay-content]") ||
          (document.querySelector("[data-app-shell-main-pane]") && !alert.closest("[data-app-shell-main-pane]"))) return;
      if (!titles.includes(alert.querySelector("h3")?.textContent.trim())) return;
      const buttons = [...alert.querySelectorAll("button")].filter(button => !button.closest("[data-cca-thread-actions]"));
      if (buttons.length !== 2 || !settings.includes(buttons[1].textContent.trim())) return;
      if (buttons[0].parentElement === buttons[1].parentElement) return buttons[0].parentElement;
    };
    // In a tab transition the old alert may remain while the sidebar already
    // highlights the next chat. Never retarget an existing alert to a new ID.
    const owners = new WeakMap();
    const currentAlert = () => {
      const alerts = [...document.querySelectorAll(alertSelector)].filter(actionsFor);
      return alerts.length === 1 ? alerts[0] : null;
    };
    let mounted;
    function mount(alert, actions, threadId) {
      const host = document.createElement("span");
      host.dataset.ccaThreadActions = "";
      const style = document.createElement("style");
      style.textContent = [
        'aside[role="alert"] :has(> [data-cca-thread-actions]){min-width:0;max-width:100%;flex-shrink:1;flex-wrap:wrap}',
        'aside[role="alert"] [data-cca-thread-actions][data-review] ~ button{display:none}',
        '[data-cca-thread-actions]{display:inline-flex;align-items:center;flex-wrap:wrap;gap:6px;max-width:100%}',
        '[data-cca-thread-actions] button{display:inline-flex;align-items:center;justify-content:center;gap:6px;padding:5px 12px;min-height:30px;border-radius:999px;font-size:13px;line-height:20px;font-weight:500;cursor:pointer;white-space:nowrap}',
        '[data-cca-thread-actions] button[hidden]{display:none}',
        '[data-cca-thread-actions] button:first-of-type{background:var(--cca-accent,#fbbf24);color:#231a05;font-weight:600;box-shadow:inset 0 0 0 1px color-mix(in srgb,currentColor 20%,transparent)}',
        '[data-cca-thread-actions] button:hover:not(:disabled){filter:brightness(.94)}',
        '[data-cca-thread-actions] button:focus-visible{outline:2px solid currentColor;outline-offset:2px}',
        '[data-cca-thread-actions] button:disabled{cursor:progress}',
        '[data-cca-thread-actions] button[aria-busy=true]::before{content:"";width:12px;height:12px;border:2px solid #231a0540;border-top-color:currentColor;border-radius:50%;animation:cca-thread-spin .75s linear infinite}',
        '@keyframes cca-thread-spin{to{transform:rotate(1turn)}}',
        '@media(prefers-reduced-motion:reduce){[data-cca-thread-actions] button::before{animation:none}}',
        '[data-cca-thread-actions] [role=status]:empty{display:none}',
        '[data-cca-thread-actions] [role=status]:not(:empty){flex-basis:100%;font-size:13px;line-height:1.5;white-space:normal}',
      ].join("");
      const message = document.createElement("span");
      message.setAttribute("role", "status");
      const primary = document.createElement("button");
      const cancel = document.createElement("button");
      primary.type = cancel.type = "button";
      cancel.textContent = "取消";
      host.append(style, message, primary, cancel);
      const current = () => host.isConnected && currentAlert() === alert &&
        actionsFor(alert) === actions && blockedThreadId() === threadId;
      let ticket, running = false, complete = false;
      function reset(text = "") {
        if (ticket) void invokeSwitch("cancel-thread", ticket).catch(() => {});
        ticket = null;
        host.removeAttribute("data-review");
        cancel.hidden = true;
        message.textContent = text;
        primary.textContent = "迁移到当前线路";
        primary.title = "仅迁移此会话，保留原有记录";
      }
      reset();
      actions.prepend(host);
      const dismiss = () => {
        if (running || !ticket) return;
        reset();
        primary.focus();
      };
      cancel.addEventListener("click", dismiss);
      host.addEventListener("keydown", event => {
        if (event.key === "Escape" && ticket && !running) {
          event.stopPropagation();
          dismiss();
        }
      });
      primary.addEventListener("click", async event => {
        if (!event.isTrusted || running || busy || pendingTicket || document.hidden || !current()) return;
        event.preventDefault();
        event.stopPropagation();
        if (complete) {
          // Codex Desktop keeps its internal history in memory. A plain
          // reload may otherwise reopen the conversation from app startup.
          const url = new window.URL(window.location.href);
          url.searchParams.set("initialRoute", "/local/" + threadId);
          window.history.replaceState(window.history.state, "", url.href);
          window.location.reload();
          return;
        }
        const token = ticket;
        ticket = null;
        running = true;
        host.dataset.review = "";
        primary.disabled = cancel.hidden = true;
        primary.setAttribute("aria-busy", "true");
        primary.textContent = token ? "正在迁移…" : "正在核对…";
        message.textContent = "";
        try {
          const result = await invokeSwitch(token ? "confirm-thread" : "preview-thread", token || threadId);
          if (!current()) {
            if (result?.status === "preview") void invokeSwitch("cancel-thread", result.id).catch(() => {});
            return;
          }
          if (!token && result?.status === "preview" && result.id && ["Official", "Provider"].includes(result.to)) {
            ticket = result.id;
            message.textContent = "仅迁移这条会话，保留历史。续聊时将向" + routeLabel(result.to) + "发送上下文。";
            primary.textContent = "确认迁移";
            primary.title = routeLabel(result.from) + " → " + routeLabel(result.to);
            cancel.hidden = false;
          } else if (token && (result?.status === "synced" || result?.status === "recheck")) {
            complete = true;
            threadInfo = null;
            host.removeAttribute("data-review");
            message.textContent = result.status === "synced"
              ? "已迁移到" + routeLabel(result.to) + "。刷新后请确认所用模型。"
              : "迁移已写入，请刷新后核对会话线路。";
            primary.title = primary.textContent = "刷新当前窗口";
          } else {
            const errors = {
              loaded: "此会话仍在使用中，请等任务结束并关闭会话后重试。",
              stale: "会话或线路已变化，请重新打开此会话。",
              pending: "线路切换尚未完成，请稍后再试。",
              busy: "会话记录正在使用中，请稍后重试。",
            };
            reset(errors[result?.status] || "暂时无法迁移此会话，请稍后重试。");
          }
        } catch {
          if (current()) reset(token ? "未收到迁移结果，请重新打开会话核对。" : "无法核对会话线路，请稍后重试。");
        } finally {
          running = primary.disabled = false;
          primary.removeAttribute("aria-busy");
          if (current() && document.activeElement === document.body) primary.focus();
        }
      });
      return { current, remove() { reset(); host.remove(); } };
    }
    function update() {
      if (mounted?.current()) return;
      mounted?.remove();
      mounted = null;
      const alert = currentAlert();
      if (!alert) return;
      const id = blockedThreadId();
      if (!id || (owners.has(alert) && owners.get(alert) !== id)) return;
      owners.set(alert, id);
      mounted = mount(alert, actionsFor(alert), id);
    }
    // Conversation streaming is high frequency. Only reconcile provider
    // alerts and active-row changes. No background IPC, balance or SQL reads.
    const scope = alertSelector + "," + activeRow;
    const containsScope = node => node.matches?.(scope) || node.querySelector?.(scope);
    const observer = new MutationObserver(changes => {
      for (const change of changes) {
        if (change.type === "characterData") {
          if (change.target.parentElement?.closest("h3,button")?.closest(alertSelector)) return update();
          continue;
        }
        if (change.target.closest?.(alertSelector) || (change.type === "attributes"
          ? (change.attributeName.startsWith("data-") || containsScope(change.target))
          : [...change.addedNodes, ...change.removedNodes].some(containsScope))) {
          update();
          return;
        }
      }
    });
    observer.observe(document.documentElement, {
      childList: true, subtree: true, characterData: true, attributes: true,
      attributeFilter: ["hidden", "inert", "aria-hidden", "data-app-shell-active-page", "data-app-action-sidebar-thread-active",
        "data-sidebar-archive-thread-id", "data-app-action-sidebar-thread-kind", "data-app-action-sidebar-thread-host-id"],
    });
    window.addEventListener("hashchange", update);
    update();
  }

  function isViewingLocalConversation() {
    if (currentThreadId()) return true;
    return Boolean(
      document.querySelector('[data-turn-key], [data-conversation-role="assistant"], [data-conversation-role="user"]')
    );
  }

  function formattedBalance(info) {
    if (!info) return "";
    const balance = info.balance;
    if (balance && Number.isFinite(balance.amount) &&
        ["CNY", "USD"].includes(balance.currency) && Object.hasOwn(scopeLabels, balance.scope)) {
      const value = new Intl.NumberFormat("zh-CN", {
        style: "currency",
        currency: balance.currency,
        maximumFractionDigits: balance.currency === "USD" ? 4 : 2,
      }).format(balance.amount);
      return value;
    }
    if (Number.isFinite(info.balanceCny)) {
      return new Intl.NumberFormat("zh-CN", { style: "currency", currency: "CNY" }).format(info.balanceCny);
    }
    return "";
  }

  function clearDisplayTimers() {
    clearTimeout(expiryTimer);
    clearTimeout(maintainTimer);
    expiryTimer = 0;
    maintainTimer = 0;
  }

  function clearSensitiveDisplay() {
    clearDisplayTimers();
    balanceDisplay = usageDisplay = groupName = "";
    homepageVisible = false;
  }

  let watchedCreditVersion = 0;
  const savedPrivacyGuard = createCcaPortalDisplayGuard({
    intervalMs: 750,
    expiryMs: 2000,
    isActive: () => watchedCreditVersion === creditGeneration && Boolean(widgetApi?.isOpen()),
    check: async () => {
      const version = watchedCreditVersion;
      const view = await invoke("privacy").catch(() => null);
      return version === creditGeneration && view?.hidden === false && !document.hidden && focused;
    },
    onHide: () => {
      if (watchedCreditVersion !== creditGeneration) return;
      hideSavedCredit();
      scheduleSavedCredit();
      render();
    },
  });

  function hideSavedCredit() {
    creditGeneration++;
    savedPrivacyGuard.stop();
    clearTimeout(creditTimer);
    savedCredit = null;
    creditInFlight = false;
  }

  function checkSavedPrivacy(version) {
    if (version !== creditGeneration || !widgetApi?.isOpen()) return;
    watchedCreditVersion = version;
    savedPrivacyGuard.start(true);
  }

  let pendingTurn = false;
  let turnTimer;
  const balanceSchedule = createCcaPortalBalanceSchedule();
  function queueTurnRead() {
    clearTimeout(turnTimer);
    if (!pendingTurn || !focused || document.hidden || !meta.savedBalanceEnabled) return;
    turnTimer = setTimeout(() => {
      if (!pendingTurn || !focused || document.hidden) return;
      if (creditInFlight) return queueTurnRead();
      pendingTurn = false;
      void refreshSavedCredit("turn");
    }, balanceSchedule.turnDelay());
  }

  function scheduleSavedCredit() {
    clearTimeout(creditTimer);
    if (!widgetApi?.isOpen() || !focused || document.hidden || !meta.savedBalanceEnabled) return;
    creditTimer = setTimeout(() => void refreshSavedCredit(), balanceSchedule.retryDelay());
  }

  async function refreshSavedCredit(reason) {
    if (!meta.savedBalanceEnabled || !focused || document.hidden || creditInFlight) return;
    if (reason === "manual") pendingTurn = false;
    const version = creditGeneration;
    creditInFlight = true;
    clearTimeout(creditTimer);
    const latest = await invoke("saved-balance", reason, "with-schedule").catch(() => null);
    if (version !== creditGeneration) return;
    creditInFlight = false;
    balanceSchedule.record(reason, latest?.autoRetryMs);
    const credit = Number.isFinite(latest?.amountCny) && latest.amountCny >= 0 ? latest : null;
    balanceSchedule.observeResult(credit?.updatedAt);
    if (pendingTurn) queueTurnRead();
    // Startup and turn probes warm the main-process cache. Keep the amount
    // out of the closed panel until an open-panel read rechecks privacy.
    if (!widgetApi?.isOpen()) return;
    savedCredit = credit;
    render();
    if (savedCredit) checkSavedPrivacy(version);
    else savedPrivacyGuard.stop();
    scheduleSavedCredit();
  }

  function visibleWebActions() {
    const out = [];
    for (const entry of webActions) {
      if (!Array.isArray(entry) || entry.length < 2) continue;
      const [id, label] = entry;
      if (id === "homepage" && !homepageVisible) continue;
      out.push({ id, label });
    }
    return out;
  }

  function currentSlot() {
    if (accountInfo?.mode === "provider") return "Provider";
    if (accountInfo?.mode === "official") return "Official";
    return routeSlotFromSwitch;
  }

  const canSyncHistory = () => threadInfo?.status === "ok" && threadInfo.canSyncLive === true &&
    (threadInfo.totalThreads > 0 || threadInfo.mismatchedThreads > 0 || Boolean(threadInfo.threadSlot));
  const switchOnlyHint = "免重启，仅新会话使用新线路，旧会话保持原线路。";
  const reconnectNote = "切换记录已保存，等待 Codex 重连后核对。";
  const migrationWarning = () => threadInfo?.threadActive
    ? "迁移旧会话会重启后端，中断当前回复。"
    : "迁移旧会话会重启后端，可能中断正在执行的任务。";

  function render() {
    if (!widgetApi) return;
    const brand = meta.brandName || "CCA";
    // Keep the previous label during a read, without using it to verify a switch.
    const currentSlotName = currentSlot() || (accountPending ? checkingSlot : null);
    const isProvider = currentSlotName === "Provider";
    const keyStatus = accountInfo?.keyStatus || "";
    const keyLabels = {
      valid: "密钥已验证",
      invalid: "密钥已确认无效",
      missing: "密钥未配置",
      unknown: "密钥暂未核验",
    };

    let routeText = "暂不可用";
    if (accountPending && !accountInfo) {
      routeText = currentSlotName ? routeLabel(currentSlotName) : "正在查询…";
    } else if (accountInfo?.mode === "official") {
      routeText = "官方订阅";
    } else if (accountInfo?.mode === "provider") {
      const suffix = keyLabels[keyStatus] ? ` · ${keyLabels[keyStatus]}` : "";
      routeText = `${brand} 网关${suffix}`;
    } else if (routeSlotFromSwitch === "Provider") {
      routeText = `${brand} 网关`;
    } else if (routeSlotFromSwitch === "Official") {
      routeText = "官方订阅";
    }

    const amount = meta.savedBalanceEnabled
      ? (savedCredit ? formatCcaCnyAmount(savedCredit.amountCny) : "") : balanceDisplay;
    const showBalance = meta.savedBalanceEnabled ? Boolean(savedCredit) : balanceEnabled && isProvider;
    const scope = meta.savedBalanceEnabled ? null : accountInfo?.balanceScope;
    const balText = savedCredit ? "账户余额 " + amount : balanceDisplay
      ? (scope && Object.hasOwn(scopeLabels, scope) ? scopeLabels[scope] + " · " : "") + balanceDisplay
      : (balanceHidden ? "账户余额：****" : "账户余额：暂未读取");

    const confirmPending = Boolean(pendingTicket);
    const recoverPending = routeState === "pending" || routeState === "reconnect";
    const allowSwitch = routeSwitchEnabled && routeState !== "unavailable" && Boolean(currentSlotName);

    const keyInvalid = keyStatus === "invalid" || keyStatus === "missing";
    const hasConfiguredGateway = routeState === "ready" || routeState === "pending" || routeState === "reconnect";
    const gatewayState = !currentSlotName || (!isProvider && routeState === "unavailable") ? "unknown" : isProvider
      ? (keyInvalid ? "unconfigured" : "active")
      : (hasConfiguredGateway ? "standby" : "unconfigured");
    const slotBadge = gatewayState === "unknown" ? (accountPending ? "查询中" : "待核验") :
      gatewayState === "active" ? "使用中" : gatewayState === "standby" ? "未启用" : "未配置";
    const targetRouteName = routeLabel(currentSlotName);
    const { infoOk, threadSlot, mismatchedThreads, threadMismatched, canSyncLive, canMigrate } = historyActions(currentSlotName);
    const inLocalChat = isViewingLocalConversation();

    let conversationLabel = "";
    let conversationText = "";
    let conversationTone = "";
    if (infoOk) {
      if (threadMismatched) {
        conversationLabel = "当前对话";
        conversationText = `${routeLabel(threadSlot)}（旧线路）`;
        conversationTone = "warn";
      } else if (mismatchedThreads > 0) {
        conversationLabel = threadSlot ? "当前对话" : "旧会话";
        conversationText = threadSlot
          ? `已一致，另有 ${mismatchedThreads} 条旧会话`
          : `${mismatchedThreads} 条仍走另一线路`;
        conversationTone = "warn";
      } else if (threadSlot) {
        conversationLabel = "当前对话";
        conversationText = `${routeLabel(threadSlot)} · 已一致`;
        conversationTone = "ok";
      } else if (Number.isFinite(threadInfo.totalThreads) && threadInfo.totalThreads > 0) {
        conversationLabel = "历史对话";
        conversationText = `全部走${targetRouteName}`;
        conversationTone = "ok";
      }
    }

    const canOperateThreads = routeSwitchEnabled && currentSlotName && routeState === "ready" && !confirmPending;
    let secondaryActionLabel = "";
    let secondaryActionHint = "";
    let secondaryActionHighlight = false;
    let tertiaryActionLabel = "";
    let tertiaryActionHint = "";

    if (offerSignInReload && (inLocalChat || document.querySelector(activeRow) || currentSlotName !== "Provider")) {
      offerSignInReload = false;
    }
    if (offerSignInReload) {
      conversationText = "";
      secondaryActionLabel = "刷新当前窗口";
      secondaryActionHint = "如仍显示登录页，请保存草稿后刷新窗口";
      secondaryActionHighlight = true;
    } else if (canOperateThreads) {
      if (canMigrate) {
        secondaryActionLabel = mismatchedThreads > 0
          ? `迁移 ${mismatchedThreads} 条旧会话到${targetRouteName}`
          : `迁移全部旧会话到${targetRouteName}`;
        secondaryActionHint = migrationWarning();
        secondaryActionHighlight = true;
        if (inLocalChat && threadMismatched) {
          tertiaryActionLabel = `分支当前对话到${targetRouteName}（免重启）`;
          tertiaryActionHint = `保留当前上下文并按「${targetRouteName}」创建新分支续聊，不中断运行中的任务`;
        }
      } else if (inLocalChat && (threadMismatched || justSwitchedTo)) {
        if (!conversationText) {
          conversationLabel = "当前对话";
          conversationText = "可分支续聊";
        }
        secondaryActionLabel = `分支当前对话到${targetRouteName}`;
        secondaryActionHint = `保留上下文并按「${targetRouteName}」创建分支续聊`;
        secondaryActionHighlight = true;
      }
    }

    widgetApi.render({
      brandName: brand,
      badgeIconDataUrl: meta.badgeIconDataUrl || null,
      themeAccent: meta.themeAccent || null,
      activeSlot: currentSlotName?.toLowerCase() || "unknown",
      gatewayState,
      slotBadge,
      routeLabel: switchHint ? "目标线路" : "当前线路",
      routeText: switchHint ? previewTarget : routeText,
      switchHint,
      conversationLabel,
      conversationText,
      conversationTone,
      keyStatus,
      showBalance,
      balanceText: balText,
      separateBalance: Boolean(scope && scope !== "accountAvailable"),
      savedBalance: Boolean(savedCredit),
      balanceUpdatedAt: savedCredit?.updatedAt,
      remainingText: amount,
      usageDisplay,
      groupName,
      amountMasked: !hasDetails() && !savedCredit,
      canToggleMask: false,
      actions: visibleWebActions(),
      noteText: switchHint ? "" : noteText,
      errorText,
      allowSwitch,
      confirmLabel: canSyncLive ? "切换并迁移旧会话（约 2 秒）" : "确认切换",
      confirmHint: canSyncLive ? migrationWarning() : switchOnlyHint,
      confirmSecondaryLabel: canSyncLive ? "仅切换线路" : "",
      confirmSecondaryHint: canSyncLive ? switchOnlyHint : "",
      secondaryActionLabel,
      secondaryActionHint,
      secondaryActionHighlight,
      tertiaryActionLabel,
      tertiaryActionHint,
      confirmPending,
      recoverPending,
      busy: busy || accountPending,
    });
  }

  function historyActions(slot) {
    const infoOk = Boolean(slot && threadInfo?.status === "ok");
    const threadSlot = infoOk ? threadInfo.threadSlot : null;
    const mismatchedThreads = infoOk && Number.isFinite(threadInfo.mismatchedThreads) ? threadInfo.mismatchedThreads : 0;
    const threadMismatched = Boolean(threadSlot && threadSlot !== slot);
    const canSyncLive = canSyncHistory();
    const canMigrate = (threadMismatched || mismatchedThreads > 0) && canSyncLive;
    return { infoOk, threadSlot, mismatchedThreads, threadMismatched, canSyncLive, canMigrate };
  }

  function monitorDisplay(id) {
    clearDisplayTimers();
    if (hasDetails() || homepageVisible) {
      expiryTimer = setTimeout(() => {
        if (id !== seq) return;
        clearSensitiveDisplay();
        render();
      }, 1600);
      maintainTimer = setTimeout(() => void maintain(id), 750);
    }
  }

  async function maintain(id) {
    try {
      if (id !== seq) return;
      const view = await invoke("display");
      if (id !== seq) return;
      if (view?.active !== true || document.hidden) {
        clearSensitiveDisplay();
        render();
      } else {
        if (view.hidden !== false && hasDetails()) {
          balanceDisplay = usageDisplay = groupName = "";
          balanceHidden = true;
          render();
        }
        monitorDisplay(id);
      }
    } catch {
      if (id === seq) {
        clearSensitiveDisplay();
        render();
      }
    }
  }

  async function refreshRouteStatus(id) {
    if (!routeSwitchEnabled) return;
    routeSlotFromSwitch = null;
    try {
      const res = await invokeSwitch("status");
      if (id !== seq) return;
      if (res?.status === "pending") {
        routeState = "pending";
        noteText = "切换结果待核对，请点击“核对结果”。";
      } else if (res?.status === "ready" && ["Official", "Provider"].includes(res.from)) {
        // A durable route alone cannot confirm a live reconnection.
        if (routeState === "reconnect") {
          noteText = reconnectNote;
        } else {
          routeState = "ready";
          routeSlotFromSwitch = res.from;
        }
      } else if (res?.status === "unconfigured") {
        routeState = "unconfigured";
      } else {
        routeState = "unavailable";
      }
    } catch {
      if (id === seq) routeState = "unavailable";
    }
  }

  async function refreshAccount(id) {
    clearSensitiveDisplay();
    accountInfo = null;
    render();
    try {
      const info = await invoke("account");
      if (id !== seq || document.hidden) return;
      if (info?.mode === "signed-out") return "signed-out";
      if (info?.mode !== "provider" && info?.mode !== "official") return;
      balanceHidden = Boolean(info?.hidden);
      if (info?.mode === "provider") {
        const balance = balanceEnabled && !info.hidden ? formattedBalance(info) : "";
        const showHomepage = info.homepageAvailable === true && webActions.some((a) => a[0] === "homepage");
        const usage = !info.hidden && typeof info.usageDisplay === "string" ? info.usageDisplay : "";
        const group = !info.hidden && typeof info.groupName === "string" ? info.groupName : "";
        if (balance || usage || group || showHomepage) {
          const view = await invoke("display").catch(() => null);
          if (id !== seq || document.hidden) return;
          if (view?.active !== true) return "unverified-display";
          if (view.hidden === false) {
            balanceDisplay = balance;
            usageDisplay = usage;
            groupName = group;
            balanceReadAt = Date.now();
            balanceHidden = false;
          } else if (balanceEnabled) {
            balanceHidden = true;
          }
          homepageVisible = showHomepage;
          monitorDisplay(id);
        }
      }
      accountInfo = { mode: info.mode, keyStatus: info.keyStatus, balanceScope: info.balance?.scope };
    } catch { /* No verified account. The caller reports the failure after all reads finish. */ }
  }

  async function refreshThreadInfo(id) {
    if (!routeSwitchEnabled) return;
    const request = ++threadRequest;
    threadInfo = null;
    const threadId = currentThreadId();
    const thread = threadId || blockedThreadId();
    try {
      const res = await invokeSwitch("thread-info", threadId);
      if (request === threadRequest && id === seq && thread === (currentThreadId() || blockedThreadId()) &&
          res?.status === "ok") {
        inspectedThread = thread;
        threadInfo = res;
      }
    } catch {}
  }

  function checkChangedRoute() {
    if (!routeDirty || busy || accountPending || !focused || document.hidden) return;
    cancelPendingPreview();
    justSwitchedTo = null;
    if (!routeReady) errorText = "";
    void refreshAll();
  }

  async function refreshAll(reuseAccount = false) {
    if (accountPending || busy || document.hidden) return null;
    const id = reuseAccount ? seq : ++seq;
    checkingSlot = meta.savedBalanceEnabled ? currentSlot() : null;
    routeDirty = false;
    routeReady = false;
    accountPending = true;
    const reads = [refreshRouteStatus(id), refreshThreadInfo(id)];
    if (!reuseAccount) reads.push(refreshAccount(id));
    if (meta.routeWatched === false) {
      reads.push(invoke("meta").then(next => { meta.routeWatched = next?.routeWatched === true; }).catch(() => {}));
    }
    render();
    const [, , accountCheck] = await Promise.all(reads);
    if (id !== seq) return null;
    accountPending = false;
    if (routeDirty) return refreshAll();
    // The saved gateway is usable without an official login. Require the
    // separate route read to agree before offering a clean switch.
    if (accountCheck === "signed-out" && routeState === "ready" && routeSlotFromSwitch === "Official") {
      accountInfo = { mode: "official", signedOut: true };
    }
    if (accountCheck === "unverified-display") errorText = "账户详情尚未核实，已隐藏，请刷新";
    else if (!accountInfo) errorText = "账户状态暂不可用，请稍后刷新";
    else if (routeState === "unavailable") errorText = "线路状态暂不可用，请稍后刷新";
    routeReady = Boolean(meta.savedBalanceEnabled && accountInfo &&
      (!routeSwitchEnabled || routeState === "unconfigured" ||
        (routeState === "ready" && routeSlotFromSwitch === currentSlot())));
    render();
    return Boolean(accountInfo) && routeState !== "unavailable";
  }

  async function runSwitchAction(action) {
    if (!routeSwitchEnabled || busy || accountPending) return;
    const confirming = action === "confirm" || action === "confirm-sync";
    if (confirming && !pendingTicket) return;
    const fromSignIn = confirming && accountInfo?.signedOut === true;
    offerSignInReload = false;
    const generation = previewGeneration;
    const dismissedPreview = () => action === "preview" && (generation !== previewGeneration || document.hidden);
    ++linkRequest;
    busy = true;
    errorText = "";
    noteText = "";
    if (confirming || action === "recover") {
      routeReady = false;
      seq++;
      hideSavedCredit();
      clearSensitiveDisplay();
      if (confirming) {
        switchHint = action === "confirm-sync" ? "正在迁移旧会话，请勿关闭" : "仅切换新会话，请勿关闭";
      }
    }
    render();
    try {
      const res = await invokeSwitch(action, pendingTicket ?? undefined);
      if (res?.status === "preview") {
        if (dismissedPreview()) {
          void invokeSwitch("cancel", res.id).catch(() => {});
          return;
        }
        pendingTicket = res.id;
        previewTarget = routeLabel(res.to);
        justSwitchedTo = null;
        const host = res.providerHost ? ` · ${res.providerHost}` : "";
        const guidance = canSyncHistory()
          ? `${migrationWarning()}「仅切换线路」免重启，旧会话保持原线路。`
          : "本次仅切换新会话，免重启，旧会话保持原线路。";
        noteText = `${routeLabel(res.from)} → ${previewTarget}${host}。${guidance}`;
      } else if (res?.status === "committed-synced") {
        pendingTicket = null;
        accountInfo = threadInfo = null;
        routeState = "ready";
        routeSlotFromSwitch = res.to || null;
        justSwitchedTo = null;
        noteText = `已切换至${routeLabel(res.to)}并迁移全部旧会话，正在刷新界面…`;
      } else if (res?.status === "committed" || res?.status === "recovered") {
        pendingTicket = null;
        routeState = "ready";
        routeSlotFromSwitch = res.to || null;
        justSwitchedTo = res.to || null;
        const nextRouteName = routeLabel(res.to);
        noteText = `默认线路已切换至${nextRouteName}（新对话生效）`;
        await Promise.all([refreshAccount(seq), refreshThreadInfo(seq), refreshSavedCredit()]);
        routeReady = Boolean(meta.savedBalanceEnabled && accountInfo && currentSlot() === routeSlotFromSwitch);
        if (res.syncStatus) {
          errorText = migrationError(res.syncStatus);
        } else if (fromSignIn && res.to === "Provider" && !isViewingLocalConversation() && !document.querySelector(activeRow)) {
          // config/batchWrite can clear requiresOpenaiAuth without an
          // account/updated event. Keep reloading a user choice.
          noteText = "已切换至" + nextRouteName + "。若仍显示登录页，请刷新窗口。";
          offerSignInReload = true;
        } else if (canSyncHistory() && threadInfo.mismatchedThreads > 0) {
          noteText += "。展开对话详情可迁移旧会话。";
        }
      } else if (res?.status === "cancelled") {
        pendingTicket = null;
        noteText = "";
      } else if (res?.status === "pending" || res?.status === "reconnect") {
        pendingTicket = null;
        accountInfo = threadInfo = routeSlotFromSwitch = null;
        routeState = res.status;
        noteText = res.status === "reconnect"
          ? reconnectNote
          : "切换结果待核对，请点击“核对结果”。";
      } else {
        if (dismissedPreview()) return;
        pendingTicket = null;
        noteText = "";
        const map = {
          stale: "线路配置已变化，请重新尝试切换",
          endpoint: "此发行版未授权已保存的服务商线路",
          unconfigured: "尚未配置网关线路",
          busy: "旧会话库正在被其他 Codex 进程占用，请关闭后重试",
        };
        if (res?.status === "stale" || res?.status === "unconfigured") routeReady = false;
        errorText = map[res?.status] || "线路切换暂不可用";
      }
    } catch {
      if (dismissedPreview()) return;
      pendingTicket = null;
      noteText = "";
      errorText = "线路切换暂不可用";
    } finally {
      switchHint = "";
      busy = false;
      render();
      checkChangedRoute();
    }
  }

  function migrationError(status) {
    // A history sync can also be blocked by a shared workbench transaction.
    // Only a route status can establish whether live recovery is available.
    switch (status) {
      case "pending": return "旧会话尚未迁移，有操作待处理。请稍后刷新，若仍未解决请在工作台处理。";
      case "busy": return "旧会话库被其他 Codex 进程占用，请关闭占用进程后重试迁移";
      case "stop-timeout": return "后端未及时退出，旧会话尚未迁移，请稍后重试";
      case "stale": return "线路配置已变化，请先刷新状态后重试";
      default: return "旧会话迁移暂不可用，请稍后重试";
    }
  }

  async function runSyncHistory() {
    if (!routeSwitchEnabled || busy) return;
    busy = true;
    errorText = "";
    noteText = "正在迁移全部旧会话到当前线路，约 2 秒后自动刷新…";
    render();
    try {
      const res = await invokeSwitch("sync-history");
      if (res?.status === "synced") {
        justSwitchedTo = null;
        noteText = `已完成旧会话迁移（统一走${routeLabel(res.to)}），正在刷新界面…`;
      } else {
        errorText = migrationError(res?.status);
        noteText = "";
      }
    } catch {
      errorText = "旧会话迁移失败，请稍后重试";
      noteText = "";
    } finally {
      busy = false;
      render();
      checkChangedRoute();
    }
  }

  async function runForkCurrentConversation() {
    if (!routeSwitchEnabled || busy) return;
    if (!isViewingLocalConversation()) {
      errorText = "";
      noteText = "当前不在已有对话中，直接发送消息即可使用新线路";
      render();
      return;
    }
    busy = true;
    errorText = "";
    render();
    try {
      const res = await invokeSwitch("fork");
      if (res?.status === "forked") {
        justSwitchedTo = null;
        noteText = "已按当前默认线路创建分支对话，正在跳转续聊…";
        clearTimeout(closeAfterForkTimer);
        closeAfterForkTimer = setTimeout(() => {
          closeAfterForkTimer = 0;
          widgetApi?.closePopover?.();
        }, 650);
      } else {
        errorText = "未能创建分支对话，请确认 Codex 已连接或使用分支命令";
      }
    } catch {
      errorText = "未能创建分支对话，请稍后重试";
    } finally {
      busy = false;
      render();
      checkChangedRoute();
    }
  }

  function findCodexSidebarAnchor(helpers) {
    const frame = document.querySelector("[data-app-shell-frame]");
    const sidebar = frame?.querySelector("#app-shell-sidebar") || document.getElementById("app-shell-sidebar");
    const openAttr = frame?.getAttribute("data-app-shell-sidebar-open");
    const sidebarOpen = openAttr == null ? true : openAttr === "true";
    const vh = window.innerHeight || 720;

    const isExcludedControl = (el) => {
      if (!el || el.id === "cca-codex-portal-host") return true;
      return Boolean(
        el.closest && el.closest("#cca-codex-portal-host,[role='dialog'],[role='alertdialog'],[role='menu']")
      );
    };

    const matchFooterControl = (el) => {
      if (isExcludedControl(el) || !helpers.isElementVisible(el)) return false;
      const r = el.getBoundingClientRect();
      if (r.left < -4 || r.left > 360) return false;
      if (r.bottom < vh - 120 || r.top > vh) return false;
      if (r.height < 20 || r.height > 76) return false;
      const aria = (el.getAttribute("aria-label") || "").trim();
      const title = (el.getAttribute("title") || "").trim();
      const txt = (el.textContent || "").replace(/\s+/g, " ").trim();
      const href = (el.getAttribute("href") || "").trim();
      const dest = (el.getAttribute("data-sidebar-destination") || "").trim().toLowerCase();
      const testId = (el.getAttribute("data-testid") || "").trim().toLowerCase();
      if (
        /^(open (the )?(profile|account) menu|打开(个人资料|账户|账号)菜单)$/i.test(aria) ||
        testId.includes("profile-menu") ||
        testId.includes("account-menu")
      ) {
        return "profile";
      }
      if (
        /^(open settings|settings|打开设置|设置)$/i.test(aria) ||
        /^(open settings|settings|打开设置|设置)$/i.test(title) ||
        /^(settings|设置)$/i.test(txt) ||
        dest === "settings" ||
        testId.includes("settings") ||
        /^#?\/settings(\/|$)/i.test(href)
      ) {
        return "settings";
      }
      return false;
    };

    const scopeRoot = frame || document;
    const allControls = [...scopeRoot.querySelectorAll('button, a, [role="button"]')];
    let profileBtn = null;
    let settingsBtn = null;
    for (const el of allControls) {
      const kind = matchFooterControl(el);
      if (kind === "profile" && !profileBtn) profileBtn = el;
      else if (kind === "settings" && !settingsBtn) settingsBtn = el;
    }

    let chosen = profileBtn || settingsBtn;

    // Version-adaptive geometric fallback: if a newer Codex build changes the Settings/Profile
    // aria-label inside a narrow left icon rail (width <= 88px), anchor to the bottom-most compact
    // icon button inside that narrow rail—never to a wide thread-list item.
    if (!chosen) {
      let bestRailBtn = null;
      for (const el of allControls) {
        if (isExcludedControl(el) || !helpers.isElementVisible(el)) continue;
        const r = el.getBoundingClientRect();
        if (r.left < -2 || r.right > 76 || r.width < 20 || r.width > 56) continue;
        if (r.bottom < vh - 120 || r.top > vh || r.height < 20 || r.height > 56) continue;
        if (!bestRailBtn || r.bottom > bestRailBtn.rect.bottom) {
          bestRailBtn = { el, rect: r };
        }
      }
      if (bestRailBtn) chosen = bestRailBtn.el;
    }

    if (!chosen) return null;

    const rect = chosen.getBoundingClientRect();
    const inWideSidebar = Boolean(
      sidebarOpen &&
        sidebar &&
        helpers.isElementVisible(sidebar) &&
        sidebar.contains(chosen) &&
        sidebar.getBoundingClientRect().width >= 140 &&
        rect.width > 48
    );
    if (inWideSidebar) {
      const sidebarRect = sidebar.getBoundingClientRect();
      const labelEnd = helpers.measureLabelEnd(chosen, rect, sidebarRect);
      return { button: chosen, rect, sidebarEl: sidebar, sidebarRect, isCollapsedRail: false, labelEnd };
    }

    // Narrow left icon rail (Codex 26.1212+ dual-column sidebar or collapsed rail):
    // Step cleanly upward above the bottom rail icon(s) into the first collision-free slot.
    const { sidebarEl, sidebarRect, isCollapsedRail } = helpers.resolveSidebarBounds(chosen, rect);
    const isNarrowRail = isCollapsedRail || sidebarRect.width < 140 || rect.width <= 56;
    // A closing sidebar can still expose the old, full-width footer during animation.
    if (!sidebarOpen && !isNarrowRail && sidebar?.contains(chosen)) return null;
    if (isNarrowRail) {
      const railLeft = Math.max(2, Math.round(rect.left + (rect.width - 32) / 2));
      const candidates = [40, 78, 116]
        .map((offset) => ({ left: railLeft, top: Math.max(8, Math.round(rect.top - offset)), useBottom: false }));
      return {
        button: chosen,
        rect,
        sidebarEl,
        sidebarRect,
        isCollapsedRail: true,
        collapsedCandidates: candidates,
      };
    }

    const labelEnd = helpers.measureLabelEnd(chosen, rect, sidebarRect);
    return { button: chosen, rect, sidebarEl, sidebarRect, isCollapsedRail: false, labelEnd };
  }

  function cancelPendingPreview() {
    if (!pendingTicket) return;
    const id = pendingTicket;
    pendingTicket = null;
    noteText = "";
    void invokeSwitch("cancel", id).catch(() => {});
  }

  const resetOnBlur = () => {
    if (accountPending && meta.savedBalanceEnabled) routeDirty = true;
    hideSavedCredit();
    previewGeneration++;
    seq++;
    accountPending = false;
    clearSensitiveDisplay();
    cancelPendingPreview();
    render();
  };
  window.addEventListener("offline", () => { resetOnBlur(); routeDirty = Boolean(meta.savedBalanceEnabled); });
  window.addEventListener("online", checkChangedRoute);
  window.addEventListener("blur", () => { focused = false; resetOnBlur(); });
  function resumeWindow() {
    checkChangedRoute();
    void refreshSavedCredit();
  }
  window.addEventListener("focus", () => { focused = true; resumeWindow(); });
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) resetOnBlur();
    else if (focused) resumeWindow();
  });

  createCcaUnifiedPortalWidget({
    hostId: "cca-codex-portal-host",
    attrPrefix: "cca-codex",
    isHidden: () => {
      const wt = document.documentElement?.dataset?.codexWindowType;
      if (wt && wt !== "electron") return true;
      if (!wt && !document.querySelector("[data-app-shell-frame], #app-shell-sidebar")) return true;
      return false;
    },
    findAnchor: findCodexSidebarAnchor,
    onMounted: async (api) => {
      widgetApi = api;
      if (routeSwitchEnabled) installMismatchAction();
      if (windowsEntrypoints) {
        ipcRenderer.on("cca:codex-account:open", () => api.openPopover());
      }
      try {
        const m = await invoke("meta");
        if (m && typeof m.brandName === "string") meta = m;
      } catch {}
      if (meta.savedBalanceEnabled && typeof ipcRenderer.on === "function") {
        ipcRenderer.on("cca:codex-account:route-changed", (_event, watching) => {
          if (typeof watching === "boolean") meta.routeWatched = watching;
          routeDirty = true;
          checkChangedRoute();
        });
        ipcRenderer.on("cca:codex-account:turn-completed", () => {
          if (threadInfo?.threadActive) threadInfo = null;
          pendingTurn = true;
          queueTurnRead();
        });
      }
      render();
      if (!api.isOpen()) void refreshAll();
      void refreshSavedCredit();
    },
    onOpenChange: (open) => {
      if (!open) {
        ++linkRequest;
        hideSavedCredit();
        previewGeneration++;
        clearTimeout(closeAfterForkTimer);
        closeAfterForkTimer = 0;
        justSwitchedTo = null;
        if (pendingTicket && !busy) cancelPendingPreview();
        render();
      }
    },
    onOpen: () => {
      if (busy) return;
      cancelPendingPreview();
      justSwitchedTo = null;
      noteText = "";
      errorText = "";
      render();
      void refreshSavedCredit();
      // A different conversation can have its own provider without changing
      // the default route. Refresh only the conversation in that case.
      if (routeReady && !routeDirty && meta.routeWatched !== false) {
        if (routeSwitchEnabled && (!threadInfo || inspectedThread !== (currentThreadId() || blockedThreadId()))) {
          void refreshThreadInfo(seq).then(render);
        }
        return;
      }
      // A second account query during cooldown returns status only.
      void refreshAll(hasDetails() && Date.now() - balanceReadAt < 60000);
    },
    onRefresh: () => {
      noteText = "";
      errorText = "";
      return Promise.all([refreshAll(), refreshSavedCredit("manual")]).then(([ok]) => ok);
    },
    onOpenAction: async (id) => {
      const current = seq;
      const request = ++linkRequest;
      let opened = false;
      try {
        opened = await invoke("open-link", id) === true;
      } catch {}
      if (request !== linkRequest || current !== seq) return;
      const failure = "网页入口暂不可用，请刷新状态";
      if (!opened) {
        clearSensitiveDisplay();
        if (!errorText) errorText = failure;
        render();
      } else if (errorText === failure) {
        errorText = "";
        render();
      }
    },
    onSwitch: () => {
      if (routeState === "unconfigured") {
        errorText = "尚未配置网关线路";
        render();
        return;
      }
      void runSwitchAction("preview");
    },
    onConfirmSwitch: () => void runSwitchAction(canSyncHistory() ? "confirm-sync" : "confirm"),
    onConfirmSecondary: () => void runSwitchAction("confirm"),
    onCancelSwitch: () => void runSwitchAction("cancel"),
    onRecoverSwitch: () => void runSwitchAction("recover"),
    onSecondaryAction: () => {
      if (offerSignInReload) {
        if (currentSlot() === "Provider" && !isViewingLocalConversation() && !document.querySelector(activeRow)) {
          window.location.reload();
        } else render();
      } else if (historyActions(currentSlot()).canMigrate) {
        void runSyncHistory();
      } else {
        void runForkCurrentConversation();
      }
    },
    onTertiaryAction: () => void runForkCurrentConversation(),
  });
})();
