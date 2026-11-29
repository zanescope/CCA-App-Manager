(() => {
  const output = document.getElementById('account-status');
  const refresh = document.getElementById('account-refresh');
  const homepage = document.getElementById('account-home');
  const focusButton = document.getElementById('account-focus');
  const fallback = '可在管理器查看账户状态。';
  const currency = new Intl.NumberFormat('zh-CN', { style: 'currency', currency: 'CNY' });
  const heartbeatMs = 1000;
  const privacyLeaseMs = 3500;
  const statusLeaseMs = 20000;
  let supported = false;
  let timer = null;
  let privacyId, privacyDeadline = 0, permittedUntil = 0;
  let privacyHidden;
  let statusId, statusDeadline = 0, validUntil = 0, nextRead = 0;

  const now = () => performance.now();
  const visible = () => document.visibilityState === 'visible' && document.hasFocus();
  function clear(message = fallback) {
    output.textContent = message;
    homepage.hidden = true;
    validUntil = 0;
  }
  function conceal(message) {
    permittedUntil = 0;
    privacyHidden = undefined;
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
  function stop() {
    if (timer !== null) window.clearInterval(timer);
    timer = null;
    privacyId = undefined;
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
      privacyId = request('privacy');
      privacyDeadline = time + 15000;
    }
  }
  function start() {
    if (!supported || !visible() || timer !== null) return;
    focusButton.hidden = true;
    timer = window.setInterval(tick, heartbeatMs);
    tick();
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
  homepage.addEventListener('click', () => {
    if (homepage.hidden || !visible() || now() >= Math.min(permittedUntil, validUntil)) { clear(); return; }
    const id = nextId++;
    pending.add(id);
    post({ id, method: 'ui/open-link', params: { url: homepage.dataset.manager } });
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
      const result = !message.error && !message.result?.isError && message.result?._meta?.['cca/portalAccount'];
      if (message.id === privacyId) {
        privacyId = undefined;
        if (typeof result?.hidden !== 'boolean') {
          conceal();
          return true;
        }
        const regained = now() >= permittedUntil || result.hidden !== privacyHidden;
        if (regained) { clear(); statusId = undefined; }
        privacyHidden = result.hidden;
        permittedUntil = now() + privacyLeaseMs;
        refresh.hidden = false;
        if (statusId === undefined && (regained || now() >= nextRead)) query('read');
        return true;
      }
      statusId = undefined;
      if (now() >= permittedUntil || typeof result?.hidden !== 'boolean') {
        conceal();
        return true;
      }
      clear();
      validUntil = now() + statusLeaseMs;
      nextRead = validUntil;
      if (result.mode === 'official') output.textContent = '当前使用官方订阅。';
      if (result.mode === 'invalidKey') {
        output.textContent = '密钥已确认失效。';
        homepage.hidden = result.homepageAvailable !== true;
      }
      if (result.mode === 'live') {
        if (privacyHidden || result.hidden) output.textContent = '已隐藏余额。';
        else if (Number.isFinite(result.balanceCny)) {
          output.textContent = '余额 ' + currency.format(result.balanceCny) + (result.lowBalance ? '（余额偏低）' : '');
        }
      }
      return true;
    },
  };
})()
