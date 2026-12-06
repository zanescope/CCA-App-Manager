(() => {
  const output = document.getElementById('account-status');
  const refresh = document.getElementById('account-refresh');
  const homepage = document.getElementById('account-home');
  const openButton = document.getElementById('account-open');
  const focusButton = document.getElementById('account-focus');
  const fallback = '可打开本机窗口查看账户状态。';
  const currency = new Intl.NumberFormat('zh-CN', { style: 'currency', currency: 'CNY' });
  const heartbeatMs = 1000;
  const privacyLeaseMs = 3500;
  const statusLeaseMs = 20000;
  let supported = false;
  let timer = null;
  let privacyId, privacyDeadline = 0, permittedUntil = 0;
  let privacyHidden, session, pendingBalance;
  let statusId, statusDeadline = 0, validUntil = 0, nextRead = 0;
  // The local server advertises its route on account replies. Before the first
  // heartbeat, keep the existing external-link behavior for other platforms.
  let statusViaTool = !/mac|linux/i.test(globalThis.navigator?.platform ?? '');

  const now = () => performance.now();
  const visible = () => document.visibilityState === 'visible' && document.hasFocus();
  function clear(message = fallback) {
    pendingBalance = undefined;
    output.textContent = message;
    homepage.hidden = true;
    validUntil = 0;
  }
  function conceal(message) {
    privacyId = undefined;
    permittedUntil = 0;
    privacyHidden = undefined;
    session = undefined;
    statusId = undefined;
    refresh.hidden = true;
    clear(message);
  }
  function request(intent) {
    const id = nextId++;
    post({ id, method: 'tools/call', params: { name: 'read_account_status', arguments: { intent } } });
    return id;
  }
  function query(intent) {
    statusId = request(intent);
    statusDeadline = now() + 37000;
    nextRead = now() + statusLeaseMs;
    clear('正在读取账户状态…');
  }
  function checkPrivacy() {
    privacyId = request('privacy');
    privacyDeadline = now() + privacyLeaseMs;
    if (pendingBalance) pendingBalance.confirmation = privacyId;
  }
  function stop() {
    if (timer !== null) window.clearInterval(timer);
    timer = null;
    nextRead = 0;
    conceal();
    focusButton.hidden = !supported;
  }
  function tick() {
    if (!visible()) { stop(); return; }
    const time = now();
    if (permittedUntil && time >= permittedUntil) conceal();
    if (validUntil && time >= validUntil) clear();
    if (statusId !== undefined && time >= statusDeadline) { statusId = undefined; clear(); }
    if (privacyId === undefined || time >= privacyDeadline) {
      checkPrivacy();
    }
  }
  function start() {
    if (!supported || !visible() || timer !== null) return;
    focusButton.hidden = true;
    timer = window.setInterval(tick, heartbeatMs);
    tick();
  }
  function openStatusPage() {
    portalNavigation.openStatusPage(statusViaTool ? undefined : homepage.dataset.manager);
  }
  window.addEventListener('focus', start);
  window.addEventListener('blur', stop);
  window.addEventListener('pagehide', stop);
  window.addEventListener('pageshow', start);
  document.addEventListener('visibilitychange', () => visible() ? start() : stop());
  focusButton.addEventListener('click', () => { window.focus(); start(); });
  refresh.addEventListener('click', () => {
    if (!visible() || now() >= permittedUntil) { conceal(); return; }
    if (statusId === undefined) query('refresh');
  });
  openButton.addEventListener('click', openStatusPage);
  homepage.addEventListener('click', () => {
    if (homepage.hidden || !visible() || now() >= Math.min(permittedUntil, validUntil)) { clear(); return; }
    openStatusPage();
  });
  return {
    initialize(capabilities) {
      supported = !!capabilities?.serverTools;
      focusButton.hidden = !supported;
      start();
    },
    receive(message) {
      if (message.id === undefined || (message.id !== privacyId && message.id !== statusId)) return false;
      if (!visible()) { stop(); return true; }
      const meta = !message.error && !message.result?.isError && message.result?._meta;
      if (typeof meta?.['cca/statusPageViaTool'] === 'boolean') statusViaTool = meta['cca/statusPageViaTool'];
      const result = meta?.['cca/portalAccount'];
      const peer = meta?.['cca/portalSession'];
      const time = now();
      if (typeof peer !== 'string' || !peer || typeof result?.hidden !== 'boolean') {
        conceal();
        return true;
      }
      if (message.id === privacyId) {
        privacyId = undefined;
        if (time >= privacyDeadline) {
          conceal();
          return true;
        }
        const regained = time >= permittedUntil || peer !== session || result.hidden !== privacyHidden;
        if (regained) { clear(); statusId = undefined; }
        session = peer;
        privacyHidden = result.hidden;
        permittedUntil = privacyDeadline;
        refresh.hidden = false;
        if (pendingBalance && message.id === pendingBalance.confirmation) {
          if (!privacyHidden && time < validUntil) {
            output.textContent = '余额 ' + currency.format(pendingBalance.amount) + (pendingBalance.low ? '（余额偏低）' : '');
          }
          pendingBalance = undefined;
        } else if (pendingBalance) {
          // This heartbeat was already in flight when the account result arrived.
          checkPrivacy();
        }
        if (statusId === undefined && (regained || time >= nextRead)) query('read');
        return true;
      }
      statusId = undefined;
      if (peer !== session || time >= permittedUntil || time >= statusDeadline) {
        conceal();
        return true;
      }
      clear();
      validUntil = time + statusLeaseMs;
      nextRead = validUntil;
      if (result.mode === 'official') output.textContent = '当前使用官方订阅。';
      if (result.mode === 'invalidKey') {
        output.textContent = '密钥已确认失效。';
        homepage.hidden = result.homepageAvailable !== true;
      }
      if (result.mode === 'live') {
        if (privacyHidden || result.hidden) output.textContent = '已隐藏余额。';
        else if (Number.isFinite(result.balanceCny)) {
          // Only a heartbeat sent after this result arrived may publish its amount.
          pendingBalance = { amount: result.balanceCny, low: result.lowBalance };
          if (privacyId === undefined) checkPrivacy();
        }
      }
      return true;
    },
  };
})()
