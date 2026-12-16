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
  void windowsEntrypoints;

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
  let balanceReadAt = 0;
  let usageDisplay = "";
  let groupName = "";
  const hasDetails = () => Boolean(balanceDisplay || usageDisplay || groupName);
  let balanceHidden = false;
  let homepageVisible = false;
  let routeState = "unconfigured";
  let routeSlotFromSwitch = null;
  let justSwitchedTo = null;
  let pendingTicket = null;
  let threadInfo = null;
  let noteText = "";
  let errorText = "";
  let busy = false;
  let accountPending = false;
  let seq = 0;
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

  function render() {
    if (!widgetApi) return;
    const brand = meta.brandName || "CCA";
    const isProvider = accountInfo
      ? accountInfo.mode === "provider"
      : routeSlotFromSwitch === "Provider";
    const keyStatus = accountInfo?.keyStatus || "";
    const keyLabels = {
      valid: "密钥已验证",
      invalid: "密钥已确认无效",
      missing: "密钥未配置",
      unknown: "密钥暂未核验",
    };

    let routeText = "官方订阅";
    if (accountPending && !accountInfo) {
      routeText = "正在查询…";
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

    const showBalance = balanceEnabled && isProvider;
    const scope = accountInfo?.balance?.scope;
    const balText = balanceDisplay
      ? (scope && Object.hasOwn(scopeLabels, scope) ? scopeLabels[scope] + " · " : "") + balanceDisplay
      : (balanceHidden ? "账户余额：****" : "账户余额：暂未读取");

    const confirmPending = Boolean(pendingTicket);
    const recoverPending = routeState === "pending" || routeState === "reconnect";
    const allowSwitch = routeSwitchEnabled && routeState !== "unavailable";

    const keyInvalid = keyStatus === "invalid" || keyStatus === "missing";
    const hasConfiguredGateway = routeState === "ready" || routeState === "pending" || routeState === "reconnect";
    const gatewayState = isProvider
      ? (keyInvalid ? "unconfigured" : "active")
      : (hasConfiguredGateway ? "standby" : "unconfigured");
    const slotBadge =
      gatewayState === "active" ? "使用中" : gatewayState === "standby" ? "未启用" : "未配置";
    const currentSlotName = isProvider ? "Provider" : "Official";
    const targetRouteName = isProvider ? `${brand} 网关` : "官方订阅";
    const infoOk = threadInfo?.status === "ok";
    const threadSlot = infoOk ? threadInfo.threadSlot : null;
    const mismatchedThreads = infoOk && Number.isFinite(threadInfo.mismatchedThreads) ? threadInfo.mismatchedThreads : 0;
    const totalThreads = infoOk && Number.isFinite(threadInfo.totalThreads) ? threadInfo.totalThreads : 0;
    const canSyncLive = infoOk ? threadInfo.canSyncLive !== false : true;
    const threadMismatched = Boolean(threadSlot && threadSlot !== currentSlotName);
    const hasMismatch = threadMismatched || mismatchedThreads > 0;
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
        conversationLabel = "旧对话";
        conversationText = `${mismatchedThreads} 条仍走另一线路`;
        conversationTone = "warn";
      } else if (threadSlot) {
        conversationLabel = "当前对话";
        conversationText = `${routeLabel(threadSlot)} · 已一致`;
        conversationTone = "ok";
      } else if (totalThreads > 0) {
        conversationLabel = "历史对话";
        conversationText = `全部走${targetRouteName}`;
        conversationTone = "ok";
      }
    }

    const canOperateThreads = routeSwitchEnabled && routeState === "ready" && !confirmPending && !recoverPending;
    let secondaryActionLabel = "";
    let secondaryActionHint = "";
    let secondaryActionHighlight = false;
    let tertiaryActionLabel = "";
    let tertiaryActionHint = "";

    if (canOperateThreads) {
      if (hasMismatch && canSyncLive) {
        secondaryActionLabel = mismatchedThreads > 0
          ? `让 ${mismatchedThreads} 条旧会话走${targetRouteName}`
          : `让全部旧会话走${targetRouteName}`;
        secondaryActionHint = threadInfo?.threadActive
          ? "将重启内置后端（约 2 秒）并把所有旧对话切到当前线路；当前有回复正在生成，会中断本轮"
          : "将重启内置后端（约 2 秒）并把所有旧对话切到当前线路，之后所有旧对话与新对话统一走当前线路";
        secondaryActionHighlight = true;
        if (inLocalChat && threadMismatched) {
          tertiaryActionLabel = `免重启：分支当前对话到${targetRouteName}`;
          tertiaryActionHint = `保留当前上下文并按「${targetRouteName}」创建新分支续聊，不中断运行中的任务`;
        }
      } else if (inLocalChat && threadMismatched) {
        secondaryActionLabel = `分支当前对话到${targetRouteName}`;
        secondaryActionHint = `保留当前上下文并按「${targetRouteName}」创建新分支续聊`;
        secondaryActionHighlight = true;
      } else if (inLocalChat && Boolean(justSwitchedTo)) {
        secondaryActionLabel = `分支当前对话到${targetRouteName}`;
        secondaryActionHint = `保留上下文并按「${targetRouteName}」创建分支续聊`;
        secondaryActionHighlight = true;
      }
    }

    widgetApi.render({
      brandName: brand,
      badgeIconDataUrl: meta.badgeIconDataUrl || null,
      themeAccent: meta.themeAccent || null,
      activeSlot: isProvider ? "provider" : "official",
      gatewayState,
      slotBadge,
      routeLabel: "当前线路",
      routeText,
      conversationLabel,
      conversationText,
      conversationTone,
      keyStatus,
      showBalance,
      balanceText: balText,
      separateBalance: Boolean(scope && scope !== "accountAvailable"),
      remainingText: balanceDisplay,
      usageDisplay,
      groupName,
      amountMasked: !hasDetails(),
      canToggleMask: false,
      actions: visibleWebActions(),
      noteText,
      errorText,
      allowSwitch,
      switchLabel: isProvider ? "切回官方订阅" : `切换至 ${brand} 网关`,
      confirmLabel: canSyncLive ? "切换并迁移旧会话（约 2 秒）" : "确认切换",
      confirmHint: canSyncLive ? "切换线路并把全部旧对话同步到新线路，自动重启后端并刷新" : "",
      confirmSecondaryLabel: canSyncLive ? "仅切新会话（免重启）" : "",
      confirmSecondaryHint: canSyncLive ? "免重启热切换，仅对新对话生效，旧对话可稍后随时一键迁移" : "",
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

  async function refreshRouteStatus() {
    if (!routeSwitchEnabled) return;
    try {
      const res = await invokeSwitch("status");
      if (res?.status === "pending") {
        routeState = "pending";
        noteText = "切换结果待核对，请点击“核对结果”。";
      } else if (res?.status === "ready") {
        routeState = "ready";
        routeSlotFromSwitch = res.from || null;
      } else if (res?.status === "unconfigured") {
        routeState = "unconfigured";
      } else {
        routeState = "unavailable";
      }
    } catch {
      routeState = "unavailable";
    }
  }

  async function refreshAccount() {
    if (accountPending || document.hidden) return;
    clearSensitiveDisplay();
    const id = ++seq;
    accountPending = true;
    errorText = "";
    render();
    try {
      const info = await invoke("account");
      if (id !== seq) return;
      accountInfo = info;
      balanceHidden = Boolean(info?.hidden);
      if (info?.mode === "provider") {
        const balance = balanceEnabled && !info.hidden ? formattedBalance(info) : "";
        const showHomepage = info.homepageAvailable === true && webActions.some((a) => a[0] === "homepage");
        const usage = !info.hidden && typeof info.usageDisplay === "string" ? info.usageDisplay : "";
        const group = !info.hidden && typeof info.groupName === "string" ? info.groupName : "";
        if (balance || usage || group || showHomepage) {
          const view = await invoke("display");
          if (id !== seq || document.hidden) return;
          if (view?.active === true) {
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
      }
    } catch {
      if (id === seq) errorText = "账户状态暂不可用";
    } finally {
      if (id === seq) {
        accountPending = false;
        render();
      }
    }
  }

  async function refreshThreadInfo() {
    if (!routeSwitchEnabled) return;
    try {
      const res = await invokeSwitch("thread-info", currentThreadId());
      if (res?.status === "ok") {
        threadInfo = res;
      }
    } catch {}
  }

  async function refreshAll() {
    await Promise.all([refreshRouteStatus(), refreshAccount(), refreshThreadInfo()]);
    render();
  }

  async function runSwitchAction(action) {
    if (!routeSwitchEnabled || busy) return;
    busy = true;
    errorText = "";
    if (action === "confirm" || action === "confirm-sync" || action === "recover") {
      seq++;
      clearSensitiveDisplay();
      if (action === "confirm-sync") {
        noteText = "正在切换线路并迁移旧会话，请稍候约 2 秒…";
      }
    }
    render();
    try {
      const res = await invokeSwitch(action, pendingTicket ?? undefined);
      if (res?.status === "preview") {
        pendingTicket = res.id;
        justSwitchedTo = null;
        const host = res.providerHost ? ` · ${res.providerHost}` : "";
        noteText = `${routeLabel(res.from)} → ${routeLabel(res.to)}${host}。推荐「切换并迁移旧会话」让全部旧对话统一走新线路；如有任务运行中可选「仅切新会话」。`;
      } else if (res?.status === "committed-synced") {
        pendingTicket = null;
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
        if (res.syncStatus) {
          errorText = res.syncStatus === "busy"
            ? "线路已切换，但旧会话库被其他 Codex 进程占用，请关闭后重试迁移"
            : "线路已切换，旧会话迁移暂不可用，可稍后点击下方迁移按钮";
        } else {
          noteText = `默认线路已切换至${nextRouteName}（新对话生效）；如需让旧会话也走${nextRouteName}，随时点下方一键迁移`;
        }
        await Promise.all([refreshAccount(), refreshThreadInfo()]);
      } else if (res?.status === "cancelled") {
        pendingTicket = null;
        noteText = "";
      } else if (res?.status === "pending" || res?.status === "reconnect") {
        pendingTicket = null;
        routeState = res.status;
        noteText = res.status === "reconnect"
          ? "切换记录已保存，等待 Codex 重连后核对。"
          : "切换结果待核对，请点击“核对结果”。";
      } else {
        pendingTicket = null;
        const map = {
          stale: "线路配置已变化，请重新尝试切换",
          endpoint: "此发行版未授权已保存的服务商线路",
          unconfigured: "尚未配置网关线路",
          busy: "旧会话库正在被其他 Codex 进程占用，请关闭后重试",
        };
        errorText = map[res?.status] || "线路切换暂不可用";
      }
    } catch {
      pendingTicket = null;
      errorText = "线路切换暂不可用";
    } finally {
      busy = false;
      render();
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
        const map = {
          busy: "旧会话库正被其他 Codex 进程占用，请关闭终端中的 Codex CLI 后重试",
          pending: "存在未核对的线路切换，请先点击“核对结果”",
          stale: "线路配置已变化，请先刷新状态后重试",
        };
        errorText = map[res?.status] || "当前版本暂不支持应用内迁移，请关闭 Codex 后在工作台切换";
        noteText = "";
      }
    } catch {
      errorText = "旧会话迁移失败，请稍后重试";
      noteText = "";
    } finally {
      busy = false;
      render();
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

  const resetOnBlur = () => {
    seq++;
    accountPending = false;
    clearSensitiveDisplay();
    if (pendingTicket) {
      const id = pendingTicket;
      pendingTicket = null;
      noteText = "";
      void invokeSwitch("cancel", id).catch(() => {});
    }
    render();
  };
  window.addEventListener("offline", resetOnBlur);
  window.addEventListener("blur", resetOnBlur);
  document.addEventListener("visibilitychange", resetOnBlur);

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
      globalThis.__ccaCodexPortalReposition = api.positionLayout;
      try {
        const m = await invoke("meta");
        if (m && typeof m.brandName === "string") meta = m;
      } catch {}
      render();
      void refreshAll();
    },
    onOpenChange: (open) => {
      if (!open) {
        clearTimeout(closeAfterForkTimer);
        closeAfterForkTimer = 0;
        justSwitchedTo = null;
      }
      if (!open && pendingTicket && !busy) {
        const id = pendingTicket;
        pendingTicket = null;
        noteText = "";
        void invokeSwitch("cancel", id).catch(() => {});
        render();
      }
    },
    onOpen: () => {
      if (pendingTicket && !busy) {
        const id = pendingTicket;
        pendingTicket = null;
        void invokeSwitch("cancel", id).catch(() => {});
      }
      justSwitchedTo = null;
      noteText = "";
      errorText = "";
      render();
      // A second account query during cooldown returns status only.
      if (hasDetails() && Date.now() - balanceReadAt < 60000) {
        void Promise.all([refreshRouteStatus(), refreshThreadInfo()]).then(render);
      } else {
        void refreshAll();
      }
    },
    onRefresh: () => {
      noteText = "";
      errorText = "";
      return refreshAll();
    },
    onOpenAction: async (id) => {
      const current = seq;
      let opened = false;
      try {
        opened = await invoke("open-link", id) === true;
      } catch {}
      if (!opened && current === seq) {
        clearSensitiveDisplay();
        errorText = "网页入口暂不可用，请刷新状态";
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
    onConfirmSwitch: () => {
      const canSync = threadInfo?.status === "ok" ? threadInfo.canSyncLive !== false : true;
      void runSwitchAction(canSync ? "confirm-sync" : "confirm");
    },
    onConfirmSecondary: () => void runSwitchAction("confirm"),
    onCancelSwitch: () => void runSwitchAction("cancel"),
    onRecoverSwitch: () => void runSwitchAction("recover"),
    onSecondaryAction: () => {
      const infoOk = threadInfo?.status === "ok";
      const isProvider = accountInfo ? accountInfo.mode === "provider" : routeSlotFromSwitch === "Provider";
      const currentSlotName = isProvider ? "Provider" : "Official";
      const hasMismatch = infoOk && (
        (threadInfo.threadSlot && threadInfo.threadSlot !== currentSlotName) ||
        (threadInfo.mismatchedThreads > 0)
      );
      if (hasMismatch && threadInfo.canSyncLive !== false) {
        void runSyncHistory();
      } else {
        void runForkCurrentConversation();
      }
    },
    onTertiaryAction: () => void runForkCurrentConversation(),
  });
})();
