(function initCcaAntigravityPortalPreload() {
  if (globalThis.__ccaAgPortalPreloadMounted) return;
  if (typeof process !== 'undefined' && process.isMainFrame === false) return;
  globalThis.__ccaAgPortalPreloadMounted = true;

  const electron = typeof require === 'function' ? (() => { try { return require('electron'); } catch { return null; } })() : null;
  const ipc = globalThis.__ccaAgPortalTestIpc || (electron && electron.ipcRenderer);
  if (!ipc || typeof ipc.invoke !== 'function' || typeof document === 'undefined') return;

  let popoverOpen = false;
  let revealRequested = false;
  let activeSeq = 0;

  function setOverlayOpen(open) {
    popoverOpen = Boolean(open);
    return Promise.resolve(ipc.invoke('wcv:set-portal-overlay-open', popoverOpen)).catch(() => undefined);
  }

  function mountBar() {
    if (!document.body || document.getElementById('cca-ag-portal-host')) return;
    const host = document.createElement('div');
    host.id = 'cca-ag-portal-host';
    host.style.cssText = 'position:fixed;right:16px;bottom:10px;z-index:2147483000;font-family:system-ui,-apple-system,sans-serif;';
    const shadow = host.attachShadow({ mode: 'open' });

    const style = document.createElement('style');
    style.textContent = [
      '.bar{display:flex;align-items:center;gap:8px;padding:4px 10px;border-radius:999px;background:rgba(24,26,31,0.92);color:#e8ecf2;border:1px solid rgba(255,255,255,0.14);font-size:12px;box-shadow:0 4px 14px rgba(0,0,0,0.28);}',
      '.btn{background:transparent;color:inherit;border:none;cursor:pointer;padding:2px 6px;border-radius:6px;font-size:12px;}',
      '.btn:hover{background:rgba(255,255,255,0.12);}',
      '.panel{display:none;position:absolute;right:0;bottom:36px;width:248px;padding:10px 12px;border-radius:10px;background:rgba(24,26,31,0.97);color:#e8ecf2;border:1px solid rgba(255,255,255,0.16);box-shadow:0 10px 28px rgba(0,0,0,0.42);font-size:12px;}',
      '.panel.open{display:block;}',
      '.row{display:flex;justify-content:space-between;align-items:center;margin:6px 0;}',
      '.actions{display:flex;gap:6px;margin-top:8px;flex-wrap:wrap;}',
      '.pill{background:rgba(255,255,255,0.1);color:#e8ecf2;border:1px solid rgba(255,255,255,0.14);border-radius:6px;padding:4px 8px;cursor:pointer;font-size:11px;}',
    ].join('');

    const panel = document.createElement('div');
    panel.className = 'panel';
    panel.setAttribute('data-cca-ag-panel', '1');

    const routeRow = document.createElement('div');
    routeRow.className = 'row';
    const routeText = document.createElement('span');
    routeText.textContent = 'Route: Official';
    routeRow.appendChild(routeText);

    const balanceRow = document.createElement('div');
    balanceRow.className = 'row';
    const balanceText = document.createElement('span');
    balanceText.textContent = 'Balance: ****';
    const revealBtn = document.createElement('button');
    revealBtn.className = 'pill';
    revealBtn.textContent = 'Reveal';
    balanceRow.appendChild(balanceText);
    balanceRow.appendChild(revealBtn);

    const actions = document.createElement('div');
    actions.className = 'actions';
    const switchOfficialBtn = document.createElement('button');
    switchOfficialBtn.className = 'pill';
    switchOfficialBtn.textContent = 'Official';
    const switchProviderBtn = document.createElement('button');
    switchProviderBtn.className = 'pill';
    switchProviderBtn.textContent = 'Gateway';
    const refreshBtn = document.createElement('button');
    refreshBtn.className = 'pill';
    refreshBtn.textContent = 'Refresh';
    actions.appendChild(switchOfficialBtn);
    actions.appendChild(switchProviderBtn);
    actions.appendChild(refreshBtn);

    const errorLine = document.createElement('div');
    errorLine.className = 'row';
    errorLine.style.color = '#f87171';
    errorLine.style.display = 'none';

    panel.appendChild(routeRow);
    panel.appendChild(balanceRow);
    panel.appendChild(errorLine);
    panel.appendChild(actions);

    const bar = document.createElement('div');
    bar.className = 'bar';
    const toggleBtn = document.createElement('button');
    toggleBtn.className = 'btn';
    toggleBtn.setAttribute('data-cca-ag-toggle', '1');
    toggleBtn.setAttribute('data-cca-ag-slot', 'official');
    toggleBtn.textContent = 'CCA · Official · ****';
    bar.appendChild(toggleBtn);

    shadow.appendChild(style);
    shadow.appendChild(panel);
    shadow.appendChild(bar);
    document.body.appendChild(host);

    async function refresh(includeAmount) {
      const reqSeq = ++activeSeq;
      const snap = await ipc.invoke('cca:ag-portal:snapshot', { includeAmount: Boolean(includeAmount) });
      if (!snap || snap.stale || reqSeq !== activeSeq) return;
      const slotLabel = snap.activeSlot === 'provider'
        ? (snap.providerLabel || `Gateway (${snap.wireProtocol || 'openai'})`)
        : 'Official';
      const amtLabel = (!snap.amountMasked && snap.amountDisplay) ? snap.amountDisplay : '****';
      routeText.textContent = `Route: ${slotLabel}`;
      balanceText.textContent = `Balance: ${amtLabel}`;
      toggleBtn.setAttribute('data-cca-ag-slot', snap.activeSlot === 'provider' ? 'provider' : 'official');
      toggleBtn.textContent = `${snap.brandName || 'CCA'} · ${slotLabel} · ${amtLabel}`;
      revealBtn.textContent = snap.amountMasked ? 'Reveal' : 'Hide';
      const canSwitch = snap.allowRouteSwitch !== false;
      switchOfficialBtn.style.display = canSwitch ? '' : 'none';
      switchProviderBtn.style.display = canSwitch ? '' : 'none';
      if (snap.lastError) {
        errorLine.textContent = `Status: ${snap.lastError}`;
        errorLine.style.display = '';
      } else {
        errorLine.style.display = 'none';
      }
    }

    toggleBtn.addEventListener('click', (e) => {
      if (e && e.isTrusted === false) return;
      const next = !popoverOpen;
      panel.classList.toggle('open', next);
      void setOverlayOpen(next);
      if (next) {
        revealRequested = false;
        void refresh(false);
      }
    });

    revealBtn.addEventListener('click', (e) => {
      if (e && e.isTrusted === false) return;
      revealRequested = !revealRequested;
      void refresh(revealRequested);
    });

    refreshBtn.addEventListener('click', (e) => {
      if (e && e.isTrusted === false) return;
      void refresh(revealRequested);
    });

    switchOfficialBtn.addEventListener('click', async (e) => {
      if (e && e.isTrusted === false) return;
      revealRequested = false;
      const res = await ipc.invoke('cca:ag-portal:switch-route', 'official');
      if (res && res.ok === false) {
        errorLine.textContent = `Switch failed: ${res.error || 'error'}`;
        errorLine.style.display = '';
      }
      await refresh(false);
    });

    switchProviderBtn.addEventListener('click', async (e) => {
      if (e && e.isTrusted === false) return;
      revealRequested = false;
      const res = await ipc.invoke('cca:ag-portal:switch-route', 'provider');
      if (res && res.ok === false) {
        errorLine.textContent = `Switch failed: ${res.error || 'error'}`;
        errorLine.style.display = '';
      }
      await refresh(false);
    });

    void refresh(false);
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', mountBar, { once: true });
    window.addEventListener('load', mountBar, { once: true });
  } else {
    mountBar();
    window.addEventListener('load', mountBar, { once: true });
  }
})();
