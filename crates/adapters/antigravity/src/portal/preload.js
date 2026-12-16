(function initCcaAntigravityPortalPreload() {
  if (globalThis.__ccaAgPortalPreloadMounted) return;
  if (typeof process !== 'undefined' && process.isMainFrame === false) return;
  globalThis.__ccaAgPortalPreloadMounted = true;

  const electron = typeof require === 'function' ? (() => { try { return require('electron'); } catch { return null; } })() : null;
  const ipc = globalThis.__ccaAgPortalTestIpc || (electron && electron.ipcRenderer);
  if (!ipc || typeof ipc.invoke !== 'function' || typeof document === 'undefined') return;
  if (typeof createCcaUnifiedPortalWidget !== 'function') return;

  let revealRequested = false;
  let activeSeq = 0;
  let busy = false;
  let confirmPending = false;
  let justSwitchedSlot = null;
  let noteText = '';
  let errorText = '';
  let lastSnap = null;
  let widgetApi = null;

  const MAX_HANDOFF_CHARS = 12000;

  function collectVisibleConversationText() {
    if (typeof document === 'undefined' || !document.body) return '';
    const isIgnored = (el) => {
      if (!el || el.id === 'cca-ag-portal-host') return true;
      return Boolean(
        el.closest &&
          el.closest(
            "#cca-ag-portal-host, nav, aside, header, footer, [role='navigation'], [role='dialog'], [role='menu'], [data-testid='settings-sidebar'], [contenteditable='true'], textarea, input"
          )
      );
    };
    const preferred = [
      ...document.querySelectorAll(
        '[data-message-role], [data-role="user"], [data-role="assistant"], [data-testid*="message"], [data-testid*="turn"], article'
      ),
    ].filter((el) => !isIgnored(el));
    const blocks = [];
    const seen = new Set();
    const candidates = preferred.length > 0 ? preferred : [...document.querySelectorAll('main p, main pre, main li')];
    for (const el of candidates) {
      if (isIgnored(el)) continue;
      if (preferred.length > 0 && preferred.some((other) => other !== el && other.contains(el))) continue;
      const text = (el.innerText || el.textContent || '').replace(/\r\n/g, '\n').replace(/\n{3,}/g, '\n\n').trim();
      if (text.length < 2 || seen.has(text)) continue;
      seen.add(text);
      const roleAttr = (el.getAttribute('data-message-role') || el.getAttribute('data-role') || '').toLowerCase();
      const prefix = roleAttr === 'user' ? '【用户】' : roleAttr === 'assistant' ? '【助手】' : '';
      blocks.push(prefix ? `${prefix}\n${text}` : text);
    }
    if (blocks.length === 0) return '';
    let joined = blocks.join('\n\n---\n\n');
    if (joined.length > MAX_HANDOFF_CHARS) {
      joined = `…（已保留最近对话内容）…\n\n${joined.slice(joined.length - MAX_HANDOFF_CHARS)}`;
    }
    return joined;
  }

  async function copyTextToClipboard(text) {
    try {
      if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
        await navigator.clipboard.writeText(text);
        return true;
      }
    } catch {}
    try {
      const ta = document.createElement('textarea');
      ta.value = text;
      ta.setAttribute('readonly', '1');
      ta.style.cssText = 'position:fixed;left:-9999px;top:-9999px;opacity:0;';
      document.body.appendChild(ta);
      ta.select();
      const ok = typeof document.execCommand === 'function' && document.execCommand('copy');
      ta.remove();
      return Boolean(ok);
    } catch {
      return false;
    }
  }

  const ERROR_LABELS = {
    provider_not_configured: '尚未配置网关线路',
    secret_unavailable: '未读取到系统凭据库中的 API 密钥，请在工作台重新保存配置',
    route_switch_disabled: '当前发行版未开启线路切换',
    switch_in_progress: '正在切换线路，请稍候',
    route_switch_failed: '线路切换暂不可用，请重试',
    untrusted_sender: '窗口来源校验未通过',
    query_failed: '余额暂不可查询',
    timeout: '查询超时，请稍后重试',
  };

  function formatError(code) {
    if (!code) return '';
    return ERROR_LABELS[code] || String(code);
  }

  function findSettingsAnchor(helpers) {
    const vh = window.innerHeight || 720;
    const candidates = document.querySelectorAll('button, [role="button"], a');
    let best = null;
    for (const el of candidates) {
      if (!el || el.id === 'cca-ag-portal-host') continue;
      if (
        el.closest &&
        el.closest(
          "#cca-ag-portal-host,[data-testid='settings-sidebar'],[data-testid='settings-main-scroller'],[role='dialog'],[role='alertdialog'],[role='menu']"
        )
      ) {
        continue;
      }
      const txt = (el.textContent || '').replace(/\s+/g, ' ').trim();
      const aria = (el.getAttribute('aria-label') || '').trim();
      const title = (el.getAttribute('title') || '').trim();
      const matchesLabel =
        /^(?:Settings|设置)$/i.test(txt) ||
        /^(?:Settings|设置)$/i.test(aria) ||
        /^(?:Settings|设置)$/i.test(title);
      if (!matchesLabel) continue;
      if (!helpers.isElementVisible(el)) continue;
      const rect = el.getBoundingClientRect();
      if (rect.left < -4 || rect.left > 110) continue;
      if (rect.bottom < vh - 96 || rect.top > vh) continue;
      if (rect.height < 20 || rect.height > 68) continue;
      if (!best || rect.bottom > best.rect.bottom) {
        best = { el, rect };
      }
    }
    if (!best) return null;
    const { sidebarEl, sidebarRect, isCollapsedRail } = helpers.resolveSidebarBounds(best.el, best.rect);
    const labelEnd = helpers.measureLabelEnd(best.el, best.rect, sidebarRect);
    return { button: best.el, rect: best.rect, sidebarEl, sidebarRect, isCollapsedRail, labelEnd };
  }

  function renderSnapshot(snap) {
    if (!widgetApi || !snap) return;
    const brand = snap.brandName || 'CCA';
    const isProvider = snap.activeSlot === 'provider';
    const hasConfig = Boolean(snap.hasProviderConfig);
    const keyInvalid = snap.keyStatus === 'invalid' || snap.keyStatus === 'missing';
    const gatewayState = isProvider
      ? (keyInvalid ? 'unconfigured' : 'active')
      : (hasConfig ? 'standby' : 'unconfigured');
    const slotBadge =
      gatewayState === 'active' ? '使用中' : gatewayState === 'standby' ? '未启用' : '未配置';
    const slotName = isProvider ? (snap.providerLabel || `${brand} 网关`) : '官方订阅';
    const list = Array.isArray(snap.actions) && snap.actions.length > 0
      ? snap.actions
      : (snap.websiteUrl ? [{ id: '__website__', label: `打开 ${brand} 控制台` }] : []);
    const amtLabel = (!snap.amountMasked && snap.amountDisplay) ? snap.amountDisplay : '****';
    const hasConversation = Boolean(collectVisibleConversationText());
    const secondaryActionLabel = hasConversation ? '复制当前对话接力上下文' : '';
    const secondaryActionHint = hasConversation
      ? 'Antigravity 切换后原对话可直接继续；若遇模型或 thinking 签名兼容报错，复制上下文后新开对话粘贴即可无缝续聊'
      : '';
    widgetApi.render({
      brandName: brand,
      badgeIconDataUrl: snap.badgeIconDataUrl || null,
      themeAccent: snap.themeAccent || null,
      activeSlot: isProvider ? 'provider' : 'official',
      gatewayState,
      slotBadge,
      routeText: slotName,
      keyStatus: snap.keyStatus || '',
      showBalance: Boolean(snap.hasBalanceEndpoint),
      balanceText: `账户余额：${amtLabel}`,
      remainingText: snap.amountDisplay,
      usageDisplay: snap.usageDisplay,
      groupName: snap.groupName,
      amountMasked: snap.amountMasked !== false,
      canToggleMask: true,
      actions: list,
      allowSwitch: snap.allowRouteSwitch !== false,
      switchLabel: isProvider ? '切回官方订阅' : `切换至 ${brand} 网关`,
      secondaryActionLabel,
      secondaryActionHint,
      secondaryActionHighlight: Boolean(justSwitchedSlot && hasConversation),
      confirmPending,
      noteText,
      busy,
      errorText: errorText || (snap.lastError ? formatError(snap.lastError) : ''),
    });
  }

  function concealBalance() {
    revealRequested = false;
    ++activeSeq;
    if (lastSnap) {
      lastSnap = { ...lastSnap, amountMasked: true, amountDisplay: null, usageDisplay: null, groupName: null };
      renderSnapshot(lastSnap);
    }
  }

  async function refresh(includeAmount) {
    const reqSeq = ++activeSeq;
    const snap = await ipc.invoke('cca:ag-portal:snapshot', { includeAmount: Boolean(includeAmount) });
    if (!snap || snap.stale || snap.ok === false || reqSeq !== activeSeq) return;
    lastSnap = snap;
    renderSnapshot(snap);
  }

  createCcaUnifiedPortalWidget({
    hostId: 'cca-ag-portal-host',
    attrPrefix: 'cca-ag',
    isHidden: (helpers) => {
      const settingsSidebar = document.querySelector("[data-testid='settings-sidebar']");
      return Boolean(settingsSidebar && helpers.isElementVisible(settingsSidebar));
    },
    findAnchor: findSettingsAnchor,
    onOpenChange: (open) => {
      if (!open) {
        concealBalance();
        justSwitchedSlot = null;
      }
      if (!open && confirmPending && !busy) {
        confirmPending = false;
        noteText = '';
        if (lastSnap) renderSnapshot(lastSnap);
      }
      return ipc.invoke('wcv:set-portal-overlay-open', Boolean(open));
    },
    onMounted: (api) => {
      widgetApi = api;
      globalThis.__ccaAgPortalReposition = api.positionLayout;
      void refresh(false);
    },
    onOpen: () => {
      concealBalance();
      confirmPending = false;
      justSwitchedSlot = null;
      noteText = '';
      errorText = '';
      if (lastSnap) renderSnapshot(lastSnap);
      void refresh(false);
    },
    onRefresh: () => {
      confirmPending = false;
      noteText = '';
      errorText = '';
      if (lastSnap) renderSnapshot(lastSnap);
      return refresh(revealRequested);
    },
    onToggleMask: () => {
      if (revealRequested) return concealBalance();
      revealRequested = true;
      void refresh(true);
    },
    onOpenAction: async (id) => {
      if (id === '__website__') {
        await ipc.invoke('cca:ag-portal:open-website');
      } else {
        await ipc.invoke('cca:ag-portal:open-action', id);
      }
    },
    onSwitch: () => {
      if (busy || !lastSnap) return;
      const brand = lastSnap.brandName || 'CCA';
      const target = lastSnap.activeSlot === 'provider' ? 'official' : 'provider';
      errorText = '';
      if (lastSnap.allowRouteSwitch === false) {
        confirmPending = false;
        noteText = '';
        errorText = ERROR_LABELS.route_switch_disabled;
        renderSnapshot(lastSnap);
        return;
      }
      if (target === 'provider' && lastSnap.hasProviderConfig === false) {
        confirmPending = false;
        noteText = '';
        errorText = ERROR_LABELS.provider_not_configured;
        renderSnapshot(lastSnap);
        return;
      }
      const fromLabel = lastSnap.activeSlot === 'provider' ? `${brand} 网关` : '官方订阅';
      const toLabel = target === 'provider' ? `${brand} 网关` : '官方订阅';
      confirmPending = true;
      noteText = `${fromLabel} → ${toLabel}，将热重载语言服务并立即生效`;
      renderSnapshot(lastSnap);
    },
    onConfirmSwitch: async () => {
      if (busy || !lastSnap) return;
      const brand = lastSnap.brandName || 'CCA';
      const target = lastSnap.activeSlot === 'provider' ? 'official' : 'provider';
      busy = true;
      confirmPending = false;
      concealBalance();
      errorText = '';
      noteText = '正在切换线路…';
      renderSnapshot(lastSnap);
      try {
        const res = await ipc.invoke('cca:ag-portal:switch-route', target);
        if (res && res.ok === false) {
          noteText = '';
          errorText = formatError(res.error);
        } else {
          justSwitchedSlot = target;
          noteText = target === 'provider'
            ? `已切换至 ${brand} 网关：原对话可直接发下一轮；若遇模型/签名兼容报错，可点下方复制上下文新开续聊`
            : '已切回官方订阅：原对话可直接发下一轮；若遇模型/签名兼容报错，可点下方复制上下文新开续聊';
        }
        await refresh(false);
      } catch (err) {
        noteText = '';
        errorText = err instanceof Error ? err.message : ERROR_LABELS.route_switch_failed;
      } finally {
        busy = false;
        if (lastSnap) renderSnapshot(lastSnap);
      }
    },
    onCancelSwitch: () => {
      if (busy) return;
      confirmPending = false;
      noteText = '';
      errorText = '';
      if (lastSnap) renderSnapshot(lastSnap);
    },
    onSecondaryAction: async () => {
      if (busy) return;
      const body = collectVisibleConversationText();
      if (!body) {
        errorText = '';
        noteText = '当前未检测到对话内容，可直接发送消息';
        if (lastSnap) renderSnapshot(lastSnap);
        return;
      }
      const routeLabel = lastSnap && lastSnap.activeSlot === 'provider'
        ? `${lastSnap.brandName || 'CCA'} 网关`
        : '官方订阅';
      const prompt = `[跨线路续聊接力 · 当前线路：${routeLabel}]\n请基于以下此前对话上下文继续处理，无需重复已完成步骤：\n\n${body}`;
      const ok = await copyTextToClipboard(prompt);
      justSwitchedSlot = null;
      if (ok) {
        errorText = '';
        noteText = '已复制当前对话接力上下文：如需新开会话续聊，粘贴发送即可';
      } else {
        errorText = '复制接力上下文失败，请手动复制当前对话';
      }
      if (lastSnap) renderSnapshot(lastSnap);
    },
  });
})();
