(function initCcaAntigravityPortalPreload() {
  if (globalThis.__ccaAgPortalPreloadMounted) return;
  if (typeof process !== 'undefined' && process.isMainFrame === false) return;
  globalThis.__ccaAgPortalPreloadMounted = true;

  const electron = typeof require === 'function' ? (() => { try { return require('electron'); } catch { return null; } })() : null;
  const ipc = electron?.ipcRenderer;
  if (!ipc || typeof ipc.invoke !== 'function' || typeof document === 'undefined') return;
  if (typeof createCcaUnifiedPortalWidget !== 'function') return;

  let revealRequested = false;
  let activeSeq = 0;
  let linkSeq = 0;
  let busy = false;
  let pendingSwitch = null;
  let switchProgress = null;
  let resumeTimer;
  let watchingTurns = false;
  let noteText = '';
  let pendingModelNotice = '';
  let saveWarning = null;
  let errorText = '';
  const portalMenu = { brandName: "CCA", actions: [] };
  let lastSnap = null;
  let widgetApi = null;
  let snapshotUnavailable = false;
  let snapshotError = '';
  let refreshTimer;
  let panelOpen = false;
  let focused = true;
  let managerRequest = 0;
  const balanceSchedule = createCcaPortalBalanceSchedule();
  let lastManualRefresh = -Infinity;

  const MAX_HANDOFF_CHARS = 12000;
  const MESSAGE_SELECTOR = '[data-message-role="user"], [data-message-role="assistant"], [data-role="user"], [data-role="assistant"]';
  const EXCLUDED_SELECTOR = [
    '#cca-ag-portal-host', 'nav', 'aside', 'header', 'footer', '[role="navigation"]', '[role="dialog"]',
    '[role="menu"]', '[data-testid="settings-sidebar"]', '[data-testid="settings-main-scroller"]',
    '[data-message-role="system"]', '[data-message-role="tool"]', '[data-role="system"]', '[data-role="tool"]',
    '[contenteditable]:not([contenteditable="false"])', '[role="textbox"]', 'textarea', 'input', 'form',
    'button', 'select', 'script', 'style', 'template', '[hidden]', '[inert]', '[aria-hidden="true"]',
  ].join(', ');

  function hiddenByStyle(el) {
    const style = window.getComputedStyle(el);
    return style.display === 'none' || style.visibility === 'hidden' || style.opacity === '0';
  }

  function inspectConversation() {
    const visible=el=>el.getClientRects().length && !hiddenByStyle(el);
    const views=[...document.querySelectorAll('[data-testid="conversation-view"][data-cascade-id]')].filter(visible);
    const id=views.length===1 && views[0].dataset.cascadeId;
    if (!id || id==="conversation") return {};
    const box=views[0].querySelector('[data-testid="agent-input-box"]');
    if (!box) return {id};
    const fields=[...box.querySelectorAll('textarea,[contenteditable="true"]')];
    if (!fields.length) return {id};
    // Only the native picker label is needed. The snapshot supplies usage.
    if (pendingSwitch || busy) return {id,busy:true};
    if ([...document.querySelectorAll('[data-testid="input-cancel-button"],[data-testid="send-button-loading"],[data-testid="send-button-pending"],[data-testid="status-task-running"]')].some(visible))
      return {id,busy:true,running:true};
    const labels=[...views[0].querySelectorAll('[data-testid="model-selector-trigger-label"]')].filter(visible);
    // Effort and context suffixes are separate child elements.
    const model=labels.length===1 && [...labels[0].childNodes].filter(n=>n.nodeType===3)
      .map(n=>n.textContent).join('').trim();
    const detail=labels.length===1 && labels[0].querySelector(':scope > span')?.textContent.trim();
    const effort=({低:'low',中:'medium',高:'high',超高:'xhigh',极致:'max',極致:'max',
      Low:'low',Medium:'medium',High:'high',XHigh:'xhigh',Max:'max'})[detail];
    return {id,model,effort};
  }
  let selection, contextNote='';
  async function checkSelection() {
    const {id,model,effort}=inspectConversation();
    const previous=selection;
    if (previous?.id===id && previous?.model===model) return;
    const current=selection={id,model};
    if (contextNote) {
      contextNote='';
      renderSnapshot(lastSnap);
    }
    if (!id || !model || previous?.id!==id || !previous.model ||
        !lastSnap?.contextHints || lastSnap.activeSlot!=='provider' || lastSnap.privacyLocked) return;
    try {
      const hint=await ipc.invoke('cca:ag-portal:groups',{op:'context',cascadeId:id,model,effort});
      if (!hint || selection!==current || lastSnap?.activeSlot!=='provider' || lastSnap.privacyLocked) return;
      const visible=inspectConversation();
      if (visible.id!==id || visible.model!==model) return;
      contextNote=hint;
      renderSnapshot(lastSnap);
    } catch { /* A missing snapshot must not disturb the native picker. */ }
  }

  function isVisibleTurn(el, ancestors) {
    if (el.closest(EXCLUDED_SELECTOR)) return false;
    for (let node = el; node; node = node.parentElement) {
      if ((node !== el && ancestors?.has(node)) || hiddenByStyle(node)) return false;
    }
    return true;
  }

  function conversationTurns() {
    // A settings page or document can contain arbitrary paragraphs and lists.
    // Only offer handoff for message elements or a marked conversation log.
    const turns = document.querySelectorAll(MESSAGE_SELECTOR);
    if (turns.length) return turns;
    return document.querySelectorAll(
      '[data-testid="message"], [data-testid^="message-"], [data-testid$="-message"], ' +
      '[data-testid^="conversation-turn"], [data-testid^="turn-"], main [role="log"] article'
    );
  }

  function visibleText(el) {
    let text = '';
    for (const node of el.childNodes) {
      if (node.nodeType === 3) {
        text += node.textContent;
      } else if (node.nodeType === 1 && !node.matches(EXCLUDED_SELECTOR) && !hiddenByStyle(node)) {
        text += visibleText(node);
        if (/^(BR|DIV|P|PRE|LI|BLOCKQUOTE|H[1-6])$/.test(node.tagName)) text += '\n';
      }
    }
    return text;
  }

  function collectVisibleConversationText() {
    const candidates = conversationTurns();
    const turns = new Set(candidates);
    const blocks = [];
    let length = 0;
    for (let i = candidates.length - 1; i >= 0 && length <= MAX_HANDOFF_CHARS; --i) {
      const el = candidates[i];
      if (!isVisibleTurn(el, turns)) continue;
      const text = visibleText(el).replace(/\r\n/g, '\n').replace(/\n{3,}/g, '\n\n').trim();
      if (!text) continue;
      const roleAttr = (el.getAttribute('data-message-role') || el.getAttribute('data-role') || '').toLowerCase();
      const prefix = roleAttr === 'user' ? '【用户】' : roleAttr === 'assistant' ? '【助手】' : '';
      blocks.push(prefix ? `${prefix}\n${text}` : text);
      length += text.length;
    }
    if (blocks.length === 0) return '';
    let joined = blocks.reverse().join('\n\n---\n\n');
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
    } catch {
      return false;
    }
    const ta = document.createElement('textarea');
    try {
      ta.value = text;
      ta.setAttribute('readonly', '1');
      ta.style.cssText = 'position:fixed;left:-9999px;top:-9999px;opacity:0;';
      document.body.appendChild(ta);
      ta.select();
      const ok = typeof document.execCommand === 'function' && document.execCommand('copy');
      return Boolean(ok);
    } catch {
      return false;
    } finally {
      ta.remove();
    }
  }

  const ERROR_LABELS = {
    provider_not_configured: '尚未配置网关线路',
    secret_unavailable: '无法使用网关密钥，请在工作台检查配置',
    secret_missing: '插件尚未同步网关密钥，请在工作台更新配置插件',
    secret_timeout: '系统凭据库读取超时，请稍后重试',
    secret_read_failed: '系统凭据库读取失败，请检查 Windows 凭据管理器后重试',
    route_changed: '网关配置已变更，请刷新后重新切换',
    route_switch_disabled: '当前发行版未开启线路切换',
    switch_in_progress: '正在切换线路，请稍候',
    route_switch_failed: '线路切换暂不可用，请重试',
    language_server_not_initialized: '语言服务尚未就绪，请稍后再切换',
    language_server_timeout: '语言服务启动超时，线路切换未完成。请稍后重试。',
    gateway_restore_failed: '切换失败，网关设置已变动，请先在工作台核对当前线路',
    invalid_key: '网关拒绝了当前密钥，请在工作台核对密钥和权限',
    action_failed: '无法打开链接，请检查默认浏览器后重试',
    snapshot_failed: '无法读取当前线路，请刷新重试',
    untrusted_sender: '窗口来源校验未通过',
    query_failed: '余额查询失败',
    timeout: '查询超时，请稍后重试',
  };
  const ERROR_TITLES = {
    [ERROR_LABELS.secret_missing]: '密钥未同步',
    [ERROR_LABELS.secret_timeout]: '读取密钥超时',
    [ERROR_LABELS.secret_read_failed]: '密钥读取失败',
    [ERROR_LABELS.secret_unavailable]: '密钥不可用',
  };

  function formatError(code, fallback = 'query_failed') {
    return Object.hasOwn(ERROR_LABELS, code) ? ERROR_LABELS[code] : ERROR_LABELS[fallback];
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
        /^(?:Settings|设置|設定|設置)$/i.test(txt) ||
        /^(?:Settings|设置|設定|設置)$/i.test(aria) ||
        /^(?:Settings|设置|設定|設置)$/i.test(title);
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
    const keyInvalid = snap.keyStatus === 'invalid' || snap.keyStatus === 'missing';
    const route = ccaPortalRoute({
      brand, slot: snapshotUnavailable ? 'unknown' : snap.activeSlot, configured: snap.hasProviderConfig,
      signedOut: snap.signedOut, keyStatus: snap.keyStatus, allowSwitch: snap.allowRouteSwitch,
    });
    const list = Array.isArray(snap.actions) && snap.actions.length > 0
      ? snap.actions
      : (snap.websiteUrl ? [{ id: '__website__', label: `打开 ${brand} 控制台` }] : []);
    const amtLabel = (!snap.amountMasked && snap.amountDisplay) ? snap.amountDisplay : '****';
    const managerAmount = Boolean(snap.hasBalanceHelper && !snap.privacyLocked &&
      snap.amountMasked === false && snap.amountDisplay);
    const target = switchProgress?.targetSlot === 'provider' ? `${brand} 网关` : '官方订阅';
    const phase = switchProgress?.phase === 'credential' ? '正在读取网关密钥'
      : switchProgress?.phase === 'retry' ? '语言服务启动超时，正在重试' : '正在重启语言服务';
    const visibleError = switchProgress ? '' : errorText || snapshotError ||
      (snap.gatewayBlocked ? '网关与密钥不同步，已阻止联网。请重新填写密钥或切回官方订阅。' : '');
    const warning = !switchProgress && !pendingSwitch && saveWarning;
    widgetApi.render({
      brandName: brand,
      badgeIconDataUrl: snap.badgeIconDataUrl || null,
      themeAccent: snap.themeAccent || null,
      ...route,
      canEditKey: Boolean(snap.hasBalanceHelper && snap.allowRouteSwitch),
      routeLabel: switchProgress ? '目标线路' : '当前线路',
      routeText: switchProgress ? target : snap.localGateway ? '本机网关（余额不可用）' : route.routeText,
      switchHint: switchProgress ? `${phase}，请勿关闭 Antigravity。` : '',
      showBalance: !snapshotUnavailable && (managerAmount || (isProvider && !keyInvalid && Boolean(snap.hasBalanceEndpoint))),
      savedBalance: managerAmount,
      balanceUpdatedAt: managerAmount ? snap.balanceUpdatedAt : null,
      balanceText: `剩余额度：${amtLabel}`,
      remainingText: snap.amountDisplay,
      amountMasked: snap.amountMasked !== false,
      canToggleMask: !snap.hasBalanceHelper && !snap.privacyLocked && !busy,
      actions: list,
      confirmPending: Boolean(pendingSwitch),
      confirmLabel: pendingSwitch?.canCopy ? '复制当前对话并切换' : '确认切换',
      confirmHint: pendingSwitch?.canCopy ? '最多复制最近 1.2 万个可见字符，粘贴后请检查敏感内容再发送' : '',
      confirmSecondaryLabel: pendingSwitch?.canCopy ? '仅切换线路' : '',
      confirmSecondaryHint: '不修改剪贴板，切换后继续原对话',
      noteText: switchProgress ? ''
        : warning?.message || (isProvider && !snap.privacyLocked && contextNote) || noteText ||
          (isProvider && snap.hasBalanceEndpoint && snap.privacyLocked ? '隐私模式已开启，余额已隐藏' : ''),
      ...(warning && !visibleError && { feedbackTitle: '线路未保存', feedbackWarning: true }),
      busy,
      errorText: visibleError,
      errorTitle: ERROR_TITLES[visibleError] || '',
    });
  }

  ipc.on?.('cca:ag-portal:restarting', (_event, targetSlot, phase) => {
    if (!switchProgress || switchProgress.targetSlot !== targetSlot) return;
    switchProgress.phase = phase === 'retry' ? 'retry' : 'restart';
    renderSnapshot(lastSnap);
  });

  ipc.on?.('cca:ag-portal:route-changed', (_event, route) => {
    if (!route || !lastSnap?.hasBalanceHelper || busy) return;
    snapshotUnavailable = !['official', 'provider'].includes(route.activeSlot);
    snapshotError = snapshotUnavailable ? formatError(null, 'snapshot_failed') : '';
    if (pendingSwitch) {
      pendingSwitch = null;
      noteText = '线路配置已变化，请重新确认';
    }
    if (lastSnap.routeRestartCount !== route.routeRestartCount || lastSnap.activeSlot !== route.activeSlot) {
      concealBalance();
      scheduleManagerRefresh();
    }
    // Preserve the privacy guard's snapshot identity on a profile-only change.
    Object.assign(lastSnap, route);
    renderSnapshot(lastSnap);
  });

  function maskedSnapshot(snap) {
    return { ...snap, amountMasked: true, amountDisplay: null, balanceUpdatedAt: null };
  }

  let watchedSnap = null;
  const displayGuard = createCcaPortalDisplayGuard({
    intervalMs: 1000,
    expiryMs: 2000,
    setTimer: (fn, ms) => window.setTimeout(fn, ms),
    clearTimer: (id) => window.clearTimeout(id),
    isActive: () => Boolean(watchedSnap && watchedSnap === lastSnap && revealRequested),
    // Check only the local privacy preference and route generation, without querying the provider.
    check: async () => {
      const snap = watchedSnap;
      if (!snap) return false;
      const visible = await ipc.invoke('cca:ag-portal:can-display', snap.routeRestartCount).catch(() => false);
      return visible === true && snap === lastSnap && revealRequested;
    },
    onHide: () => {
      const snap = watchedSnap;
      if (!snap || snap !== lastSnap || !revealRequested) return;
      if (!snap.hasBalanceHelper) {
        pendingSwitch = null;
        noteText = '余额已隐藏，请刷新以核对线路和隐私设置';
      }
      concealBalance();
    },
  });

  function concealBalance() {
    watchedSnap = null;
    displayGuard.stop();
    revealRequested = false;
    ++activeSeq;
    if (lastSnap) {
      lastSnap = maskedSnapshot(lastSnap);
      renderSnapshot(lastSnap);
    }
  }

  function watchDisplayedBalance(snap) {
    watchedSnap = snap;
    displayGuard.start(false);
  }

  function scheduleManagerRefresh() {
    window.clearTimeout(refreshTimer);
    if (!panelOpen || !focused || document.hidden || !lastSnap?.hasBalanceHelper ||
        lastSnap.localGateway || lastSnap.gatewayBlocked) return;
    refreshTimer = window.setTimeout(() => {
      if (!panelOpen || !focused || document.hidden) return;
      if (busy || pendingSwitch || managerRequest) return scheduleManagerRefresh();
      void refresh(false, true, 'timer');
    }, balanceSchedule.retryDelay());
  }

  async function refresh(includeAmount, querySaved = false, reason) {
    const reqSeq = ++activeSeq;
    const autoBalance = querySaved && focused && !document.hidden;
    if (autoBalance) managerRequest = reqSeq;
    const snap = await ipc.invoke('cca:ag-portal:snapshot', {
      includeAmount: Boolean(includeAmount), autoBalance,
      ...(reason === 'manual' ? { manual: true } : reason === 'turn' ? { turnCompleted: true }
        : reason && { autoReason: reason }),
    }).catch(() => null);
    if (managerRequest === reqSeq) managerRequest = 0;
    if (reqSeq !== activeSeq) return null;
    if (autoBalance) balanceSchedule.record(reason, snap?.autoRetryMs);
    const validRoute = snap && snap.ok !== false && ['official', 'provider'].includes(snap.activeSlot);
    if (snap?.stale && snap.switchProgress && (!busy || resumeTimer)) {
      // Only a renderer that missed the original invoke needs to recheck.
      // These local snapshots request neither a balance nor the credential.
      const progress = snap.switchProgress;
      busy = true;
      pendingSwitch = null;
      switchProgress = progress;
      lastSnap = maskedSnapshot(lastSnap || {
        brandName: snap.brandName, activeSlot: progress.targetSlot === 'provider' ? 'official' : 'provider',
      });
      renderSnapshot(lastSnap);
      window.clearTimeout(resumeTimer);
      resumeTimer = window.setTimeout(() => void refresh(false), 1000);
      return null;
    }
    const resumed = Boolean(resumeTimer);
    if (resumed) {
      window.clearTimeout(resumeTimer);
      resumeTimer = null;
      busy = false;
      switchProgress = null;
    }
    if (snap?.stale) {
      concealBalance();
      scheduleManagerRefresh();
      return null;
    }
    if (!validRoute) {
      snapshotUnavailable = true;
      if (pendingSwitch) noteText = '';
      pendingSwitch = null;
      // A failed follow-up read must not replace a switch error or a save warning.
      snapshotError = formatError(snap?.error, 'snapshot_failed');
      concealBalance();
      if (!lastSnap) renderSnapshot(portalMenu);
      scheduleManagerRefresh();
      return false;
    }
    snapshotUnavailable = false;
    if (saveWarning && snap.activeSlot !== saveWarning.slot) saveWarning = null;
    if (pendingSwitch && (snap.activeSlot !== lastSnap.activeSlot || snap.allowRouteSwitch === false ||
      snap.routeRestartCount !== lastSnap.routeRestartCount ||
      (snap.activeSlot === 'official' && !snap.hasProviderConfig))) {
      pendingSwitch = null;
      noteText = '线路状态已变化，请重新确认';
    }
    const authorized = snap.hasBalanceHelper ? autoBalance && focused && !document.hidden
      : includeAmount && snap.activeSlot === 'provider';
    // Legacy snapshots also probe the balance when only the route was requested.
    // Report probe failures to the reveal action, never to an unrelated switch.
    const balanceFailure = snap.lastError === 'query_failed' || snap.lastError === 'timeout';
    const revealFailure = balanceFailure && includeAmount && authorized && !snap.privacyLocked && !pendingSwitch && !busy;
    snapshotError = snap.lastError && !balanceFailure ? formatError(snap.lastError) : '';
    if (revealFailure) errorText = formatError(snap.lastError);
    if (snap.modelNotice) {
      noteText = snap.modelNotice;
      pendingModelNotice = panelOpen ? '' : noteText;
    }
    revealRequested = Boolean(authorized && snap.amountMasked === false && snap.amountDisplay && !snap.privacyLocked && !snap.lastError);
    lastSnap = revealRequested ? snap : maskedSnapshot(snap);
    updateModelIcons();
    if ((snap.hasBalanceHelper || snap.managedModels) && !watchingTurns) {
      watchingTurns = true;
      watchTurnEnd();
    }
    if (revealRequested) watchDisplayedBalance(snap);
    renderSnapshot(lastSnap);
    scheduleManagerRefresh();
    if (resumed && snap.hasBalanceHelper && focused && !document.hidden) void refresh(false, true, 'switch');
    return !snapshotError && !revealFailure;
  }

  function hideOnFocusLoss() {
    window.clearTimeout(refreshTimer);
    if (revealRequested || managerRequest) concealBalance();
  }
  function resumeManager() {
    if (focused && !document.hidden && !busy && (!lastSnap || (panelOpen && lastSnap.hasBalanceHelper))) {
      void refresh(false, true, lastSnap ? 'focus' : 'startup');
    }
  }
  window.addEventListener('blur', () => { focused = false; hideOnFocusLoss(); });
  window.addEventListener('focus', () => { focused = true; resumeManager(); });
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) hideOnFocusLoss();
    else resumeManager();
  });

  // Decorate only managed gateway labels. Native images take precedence.
  // Pseudo-elements keep React's text, accessible names and click targets intact.
  const modelLabels='[data-testid="model-selector-trigger-label"],[data-testid="model-selector-row-label"],[data-testid="model-selector-effort-group-row"]';
  let iconStyle;
  function updateModelIcons() {
    const enabled=lastSnap?.activeSlot==='provider' && lastSnap.managedModels;
    if (!enabled && !iconStyle) return;
    if (!iconStyle) {
      iconStyle=document.createElement('style');
      iconStyle.textContent=
        '[data-cca-ag-icon]::before{content:"";display:inline-block;flex:0 0 14px;width:14px;height:14px;vertical-align:-2px;pointer-events:none}'+
        '[data-testid="model-selector-trigger-label"][data-cca-ag-icon]::before{margin-inline-end:6px}'+
        ccaAgModelIconCss();
    }
    if (!iconStyle.isConnected) document.head?.append(iconStyle);
    iconStyle.disabled=!enabled;
    if (!enabled) return;
    for (const item of document.querySelectorAll(modelLabels)) {
      const family=/^(GPT|Gemini|Claude)(?:-| )/i.exec(item.textContent.trim())?.[1].toLowerCase();
      const container=item.matches('[role="menuitem"]')?item:item.parentElement;
      if (family && !container.querySelector('img[data-icon],[data-testid="model-selector-icon"]')) {
        if (item.dataset.ccaAgIcon!==family) item.dataset.ccaAgIcon=family;
      } else if (item.dataset.ccaAgIcon) delete item.dataset.ccaAgIcon;
    }
  }

  // Follow only the main composer of a single visible conversation. The
  // observer looks at control states and never reads message text.
  function watchTurnEnd() {
    if (!window.MutationObserver) return;
    const visible = selector => [...document.querySelectorAll(selector)].filter(el =>
      !el.closest('[hidden],[inert],[aria-hidden="true"],[role="dialog"]') && el.getClientRects().length);
    const stop = '[data-testid="input-cancel-button"]';
    const send = '[data-testid="send-button"]';
    const voice = '[data-testid="voice-start-button"]';
    let running, completed, sample, timer, cancelled;
    function reset() {
      running = completed = null;
      window.clearTimeout(timer);
    }
    function inspect() {
      sample = null;
      if (!focused || document.hidden || busy || pendingSwitch || !lastSnap?.hasBalanceHelper) return reset();
      const views = visible('[data-testid="conversation-view"][data-cascade-id]');
      const id = views.length === 1 && views[0].dataset.cascadeId;
      if (!id || id === 'conversation') return reset();
      if ((running || completed) && (running || completed) !== id) reset();
      const boxes = visible('[data-testid="agent-input-box"]').filter(box =>
        box.closest('[data-testid="conversation-view"]') === views[0]);
      if (boxes.length !== 1) return reset();
      const inBox = button => button.closest('[data-testid="agent-input-box"]') === boxes[0];
      const buttons = visible(stop + ',' + send).filter(inBox);
      if (buttons.length > 1) return reset();
      if (buttons[0]?.matches(stop)) {
        reset();
        if (cancelled !== id) running = id;
        return;
      }
      cancelled = null;
      // 2.40 keeps Voice next to Stop during generation, then leaves Voice
      // alone when idle. Never let it override Stop or an enabled Send.
      if (buttons.length ? !buttons[0].disabled : visible(voice).filter(inBox).length !== 1) return reset();
      if (visible('[data-testid="agent-loading"],[data-testid="interaction-takeover-card"],[data-testid="send-button-loading"],[data-testid="send-button-pending"]').length ||
          visible('[data-testid="conversation-row-sidebar"]').some(row => row.dataset.cascadeId === id &&
            row.querySelector('[data-testid="status-loading-spinner"],[data-testid="status-task-running"]'))) {
        if (completed) reset();
        return;
      }
      if (running !== id || completed) return;
      running = null;
      completed = id;
      timer = window.setTimeout(() => {
        inspect();
        if (completed !== id) return;
        reset();
        if (!managerRequest && !balanceSchedule.remaining('turn')) void refresh(false, true, 'turn');
      }, balanceSchedule.turnDelay());
    }
    let selectionTimer,trigger;
    // React may change only the text node in the current button. Observe
    // that label alone, never character data across the conversation.
    const labelObserver=new window.MutationObserver(()=>{
      updateModelIcons();
      if (lastSnap?.contextHints) sampleSelection();
    });
    function followTrigger() {
      const next=lastSnap?.managedModels && document.querySelector('[data-testid="model-selector-trigger-label"]');
      if (trigger===next) return;
      labelObserver.disconnect();
      trigger=next;
      if (trigger) labelObserver.observe(trigger,{characterData:true,subtree:true});
    }
    const sampleSelection=()=>{
      window.clearTimeout(selectionTimer);
      selectionTimer=window.setTimeout(checkSelection,150);
    };
    followTrigger();
    if (lastSnap?.contextHints) sampleSelection();
    const observer = new window.MutationObserver(records => {
      if (trigger && !trigger.isConnected) {
        followTrigger();
        if (contextNote || lastSnap?.contextHints) sampleSelection();
      }
      if (lastSnap?.managedModels && records.some(r=>r.type==='childList' &&
          (r.target.closest?.(modelLabels) || [...r.addedNodes].some(n=>n.matches?.(modelLabels) || n.querySelector?.(modelLabels))))) {
        updateModelIcons();
        followTrigger();
        if (lastSnap.contextHints) sampleSelection();
      }
      if ((lastSnap?.contextHints || contextNote) && records.some(r=>r.attributeName==='data-cascade-id' ||
          r.target.matches?.(stop) || [...r.addedNodes].some(n=>n.matches?.(stop)))) sampleSelection();
      if (!sample) sample = window.setTimeout(inspect, 200);
    });
    observer.observe(document, { childList: true, subtree: true, attributes: true,
      attributeFilter: ['data-testid', 'data-cascade-id', 'disabled'] });
    document.addEventListener('click', e => {
      if (e.target?.closest?.(stop)) {
        cancelled = running;
        reset();
      }
    }, true);
    document.addEventListener('input', e => {
      if (e.target?.closest?.('[data-testid="agent-input-box"]')) reset();
    }, true);
    window.addEventListener('blur', reset);
    document.addEventListener('visibilitychange', reset);
  }

  async function confirmSwitch(skipCopy) {
    const action = pendingSwitch;
    if (busy || !action || !lastSnap || snapshotUnavailable || (skipCopy && !action.canCopy)) return;
    busy = true;
    errorText = '';
    concealBalance();
    const copy = action.canCopy && !skipCopy;
    try {
      if (copy) {
        const body = collectVisibleConversationText();
        if (!body) {
          pendingSwitch = null;
          noteText = '';
          errorText = '当前对话已不可见，未切换线路。请重新确认。';
          return;
        }
        noteText = '正在复制当前对话…';
        renderSnapshot(lastSnap);
        const prompt = `[跨线路续聊接力 · 原线路：${action.fromLabel}]\n请基于以下此前对话上下文继续处理，无需重复已完成步骤：\n\n${body}`;
        const copied = await copyTextToClipboard(prompt);
        // Closing the panel cancels the choice even if a clipboard request is still in flight.
        if (action !== pendingSwitch) return;
        if (!copied) {
          noteText = action.note;
          errorText = '复制失败，未切换线路。请重试。';
          return;
        }
      }
      pendingSwitch = null;
      switchProgress = { targetSlot: action.target,
        phase: action.target === 'provider' ? 'credential' : 'restart' };
      window.clearTimeout(refreshTimer);
      noteText = '';
      renderSnapshot(lastSnap);
      const res = await ipc.invoke('cca:ag-portal:switch-route', action.target).catch(() => null);
      switchProgress = null;
      if (res?.ok !== true || res.activeSlot !== action.target) {
        noteText = copy ? '当前对话已复制到剪贴板' : '';
        errorText = formatError(res?.error, 'route_switch_failed');
      } else {
        const label = action.target === 'provider' ? `已切换至 ${action.toLabel}` : '已切回官方订阅';
        // Refreshing the route is not a successful save. Keep the warning while it stays active.
        saveWarning = res.persisted === false
          ? { slot: action.target, message: `${label}，但未能保存，重启后请核对线路` } : null;
        noteText = copy && !saveWarning ? '对话已复制' : '';
      }
      await refresh(false, false, 'switch');
      if (panelOpen && focused && !document.hidden && lastSnap?.hasBalanceHelper) void refresh(false, true, 'switch');
    } finally {
      busy = false;
      switchProgress = null;
      if (lastSnap) renderSnapshot(lastSnap);
    }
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
      panelOpen = open;
      if (!open) {
        window.clearTimeout(refreshTimer);
        if (pendingSwitch) {
          pendingSwitch = null;
          noteText = '';
          errorText = '';
        }
        concealBalance();
      }
      return ipc.invoke('wcv:set-portal-overlay-open', Boolean(open));
    },
    onMounted: async (api) => {
      widgetApi = api;
      renderSnapshot(portalMenu);
      // Keep navigation and route switching available while the manager reads the balance.
      const ready = await refresh(false, false, 'startup');
      if (ready && lastSnap?.hasBalanceHelper && focused && !document.hidden && !panelOpen) {
        await refresh(false, true, 'startup');
      }
    },
    onOpen: () => {
      panelOpen = true;
      if (busy) return;
      if (!lastSnap?.hasBalanceHelper) concealBalance();
      pendingSwitch = null;
      noteText = pendingModelNotice;
      pendingModelNotice = '';
      errorText = '';
      if (lastSnap) renderSnapshot(lastSnap);
      return refresh(false, true, 'open');
    },
    keyClient: "antigravity",
    onGroups: input => ipc.invoke("cca:ag-portal:groups",input),
    onPending: () => ipc.invoke("cca:ag-portal:edit-key", "status", {op:"status"}),
    onEditKey: async (mode, input) => {
      const result = await ipc.invoke('cca:ag-portal:edit-key', mode, input);
      if (result === 'saved' || result === 'replaced' || result === 'reload') {
        managerRequest = 0;
        lastManualRefresh = -Infinity;
        concealBalance();
      }
      return result;
    },
    onRefresh: () => {
      if (busy) return null;
      if (lastSnap?.hasBalanceHelper) {
        // A manual snapshot also checks the route. Only debounce repeated clicks.
        if (!focused || document.hidden || managerRequest || balanceSchedule.remaining('manual', lastManualRefresh)) return null;
        lastManualRefresh = Date.now();
      }
      pendingSwitch = null;
      noteText = '';
      errorText = '';
      if (lastSnap) renderSnapshot(lastSnap);
      return refresh(!lastSnap?.hasBalanceHelper && revealRequested, true, 'manual');
    },
    onToggleMask: () => {
      if (busy || snapshotUnavailable || lastSnap?.hasBalanceHelper ||
        lastSnap?.activeSlot !== 'provider' || lastSnap.privacyLocked) return;
      if (revealRequested) return concealBalance();
      errorText = '';
      revealRequested = true;
      return refresh(true, false, 'manual');
    },
    onOpenAction: async (id) => {
      const request = ++linkSeq;
      const generation = activeSeq;
      const res = await (id === '__website__'
        ? ipc.invoke('cca:ag-portal:open-website')
        : ipc.invoke('cca:ag-portal:open-action', id)).catch(() => null);
      if (request !== linkSeq || generation !== activeSeq || busy || pendingSwitch) return;
      errorText = res?.ok ? '' : formatError(res?.error, 'action_failed');
      if (lastSnap) renderSnapshot(lastSnap);
    },
    onSwitch: () => {
      if (busy || !lastSnap || snapshotUnavailable || pendingSwitch) return;
      const brand = lastSnap.brandName || 'CCA';
      const target = lastSnap.activeSlot === 'provider' ? 'official' : 'provider';
      errorText = '';
      if (lastSnap.allowRouteSwitch === false) {
        noteText = '';
        errorText = ERROR_LABELS.route_switch_disabled;
        renderSnapshot(lastSnap);
        return;
      }
      if (target === 'provider' && !lastSnap.hasProviderConfig) {
        noteText = '';
        errorText = ERROR_LABELS.provider_not_configured;
        renderSnapshot(lastSnap);
        return;
      }
      const fromLabel = lastSnap.activeSlot === 'provider' ? `${brand} 网关` : '官方订阅';
      const toLabel = target === 'provider' ? `${brand} 网关` : '官方订阅';
      const canCopy = Boolean(collectVisibleConversationText());
      noteText = `${fromLabel} → ${toLabel}，会重启语言服务。` + (canCopy
        ? '通常可直接续聊。选择复制会把最近的可见对话写入剪贴板。'
        : '请等当前回复完成后再切换。');
      pendingSwitch = { target, fromLabel, toLabel, canCopy, note: noteText };
      renderSnapshot(lastSnap);
    },
    onConfirmSwitch: () => confirmSwitch(false),
    onConfirmSecondary: () => confirmSwitch(true),
    onCancelSwitch: () => {
      if (busy) return;
      pendingSwitch = null;
      noteText = '';
      errorText = '';
      if (lastSnap) renderSnapshot(lastSnap);
    },
  });
})();
