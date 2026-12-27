// SPDX-License-Identifier: AGPL-3.0-only
// The host owns the shared cooldown. Reconstruct the attempt time on our
// clock after IPC, including replies with a cached amount or no amount.
function createCcaPortalBalanceSchedule() {
  const intervals = { auto: 5 * 60_000, manual: 5_000, turn: 15_000 };
  const settleMs = 1_500;
  let lastRead = -Infinity;
  let lastResult = -Infinity;
  function remaining(reason = "auto", since = lastRead) {
    const start = reason === "turn" ? Math.max(since, lastResult) : since;
    const elapsed = Date.now() - start;
    const interval = reason === "turn" || reason === "manual" ? intervals[reason] : intervals.auto;
    return elapsed < 0 ? 0 : Math.max(0, interval - elapsed);
  }
  return {
    remaining,
    record(reason, autoRetryMs) {
      if (Number.isFinite(autoRetryMs) && autoRetryMs >= 0 && autoRetryMs <= intervals.auto) {
        lastRead = Date.now() - (intervals.auto - autoRetryMs);
      } else if (reason === "manual" || reason === "turn" || !remaining()) {
        // No timing information on a masked, unavailable or older host.
        lastRead = Date.now();
      }
      return lastRead;
    },
    observeResult(time) {
      if (Number.isFinite(time) && time <= Date.now()) lastResult = time;
    },
    turnDelay: () => Math.max(settleMs, remaining("turn")),
    retryDelay: () => Math.max(1_000, remaining()),
  };
}

function ccaPortalBrokenKey(status) {
  return status === "missing" || status === "invalid";
}

function ccaPortalBadge(state) {
  return { active: "使用中", standby: "未启用", unconfigured: "未配置", invalid: "密钥无效", unknown: "线路未知" }[state];
}

// Only a live client observation identifies the current route. A saved
// profile governs switching, and a balance belongs to a separate account.
function ccaPortalRoute({ brand, slot, configured, signedOut, keyStatus, allowSwitch, conflict }) {
  const activeSlot = !conflict && (slot === "official" || slot === "provider") ? slot : "unknown";
  const provider = activeSlot === "provider";
  const broken = ccaPortalBrokenKey(keyStatus);
  let gatewayState = "unknown";
  if (provider && broken) gatewayState = "invalid";
  else if (provider && configured) gatewayState = "active";
  else if (activeSlot === "official" && configured != null) gatewayState = configured ? "standby" : "unconfigured";
  const slotBadge = ccaPortalBadge(gatewayState);
  const gatewaySuffix = gatewayState === "invalid" ? "（不可用）"
    : gatewayState === "active" && keyStatus === "valid" ? "" : "（未验证）";
  const routeText = provider
    ? brand + " 网关" + gatewaySuffix
    : activeSlot === "official" ? (signedOut ? "官方订阅（未登录）" : "官方订阅") : "—";
  return { activeSlot, gatewayState, slotBadge, routeText, keyStatus: keyStatus || "",
    // A credential authenticates requests, not the choice of route.
    allowSwitch: allowSwitch !== false && (provider || (activeSlot === "official" && configured === true)) };
}

function formatCcaCnyAmount(amount) {
  return Number.isFinite(amount) && amount >= 0 ? "¥" + amount.toFixed(2) : "";
}

function formatCcaPluginAmount(receipt) {
  if (receipt?.currency==="USD" && Number.isFinite(receipt.amount)) return "$"+receipt.amount.toFixed(2);
  if (Number.isFinite(receipt?.amountCny)) return "¥"+receipt.amountCny.toFixed(2);
  return formatCcaCnyAmount(receipt);
}

// Fail-closed local privacy/visibility monitor shared by all desktop preloads.
// Guarantees displayed balances are concealed if the host check returns false,
// throws, or stalls past `expiryMs`.
function createCcaPortalDisplayGuard(options) {
  const intervalMs = options.intervalMs || 750;
  const expiryMs = options.expiryMs || 2000;
  const setTimer = options.setTimer || ((fn, ms) => setTimeout(fn, ms));
  const clearTimer = options.clearTimer || ((id) => clearTimeout(id));
  let pollTimer = 0;
  let expiryTimer = 0;
  let token = 0;

  function stop() {
    token += 1;
    clearTimer(pollTimer);
    clearTimer(expiryTimer);
    pollTimer = 0;
    expiryTimer = 0;
  }

  function schedulePoll(currentToken, immediate = false) {
    clearTimer(pollTimer);
    clearTimer(expiryTimer);
    expiryTimer = setTimer(() => {
      if (currentToken !== token) return;
      stop();
      options.onHide();
    }, expiryMs);
    if (immediate) void runCheck(currentToken);
    else pollTimer = setTimer(() => runCheck(currentToken), intervalMs);
  }

  async function runCheck(currentToken) {
    if (currentToken !== token) return;
    if (typeof options.isActive === "function" && !options.isActive()) {
      stop();
      return;
    }
    let allowed = false;
    try {
      allowed = await options.check();
    } catch {
      allowed = false;
    }
    // A previous check may settle after a refresh, close or timeout. Only
    // the current check can renew or cancel the display deadline.
    if (currentToken !== token) return;
    if (allowed !== true) {
      stop();
      options.onHide();
      return;
    }
    schedulePoll(currentToken);
  }

  function start(immediate = false) {
    stop();
    schedulePoll(token, immediate);
  }

  return { start, stop };
}

function buildCcaPortalWidgetStyles(panelWidth, compactButtonWidth) {
  return [
    ":host{--cca-accent:#f59e0b;--cca-fg:#181a18;--cca-fg-muted:#52564f;--cca-surface:#ffffff;--cca-subtle:#f3f2ee;--cca-hover:rgba(24,26,24,0.07);--cca-active:rgba(24,26,24,0.12);--cca-border:rgba(24,26,24,0.12);--cca-border-strong:rgba(24,26,24,0.24);--cca-pill-bg:#f4f3ef;--cca-pill-hover:#e6e4de;--cca-pill-active:#dad7cf;--cca-shadow:0 10px 28px rgba(0,0,0,0.12),0 2px 6px rgba(0,0,0,0.06);--cca-chip-shadow:0 2px 8px rgba(0,0,0,0.08);--cca-ok:#10b981;--cca-off:#9ca3af;--cca-err:#dc2626;}",
    '.root[data-theme="dark"]{--cca-fg:#eef1f6;--cca-fg-muted:#9ca3af;--cca-surface:#1c1e22;--cca-subtle:rgba(255,255,255,0.07);--cca-hover:rgba(255,255,255,0.11);--cca-active:rgba(255,255,255,0.17);--cca-border:rgba(255,255,255,0.14);--cca-border-strong:rgba(255,255,255,0.26);--cca-pill-bg:rgba(255,255,255,0.07);--cca-pill-hover:rgba(255,255,255,0.15);--cca-pill-active:rgba(255,255,255,0.22);--cca-shadow:0 12px 32px rgba(0,0,0,0.48);--cca-chip-shadow:0 2px 10px rgba(0,0,0,0.34);--cca-err:#f87171;}',
    ".root{position:fixed;inset:0;pointer-events:none;color:var(--cca-fg);line-height:1.45;--cca-warning:#904600;--cca-ok-text:#08734e;}",
    '.root[data-theme="dark"]{--cca-warning:#ffc069;--cca-ok-text:#53dca3;}',
    "button:focus-visible{outline:2px solid var(--cca-fg);outline-offset:1px;}",
    ".trigger{position:fixed;pointer-events:auto;display:inline-flex;align-items:center;justify-content:center;gap:5px;height:28px;padding:0 7px;border-radius:7px;border:1px solid transparent;background:transparent;color:var(--cca-fg-muted);font-family:inherit;font-size:12px;font-weight:500;line-height:1;cursor:pointer;white-space:nowrap;user-select:none;box-sizing:border-box;overflow:hidden;-webkit-app-region:no-drag;transition:background-color 140ms ease,color 140ms ease,border-color 140ms ease,box-shadow 140ms ease;}",
    ".trigger:hover{background:var(--cca-hover);color:var(--cca-fg);}",
    '.trigger[aria-expanded="true"]{background:var(--cca-active);color:var(--cca-fg);}',
    '.trigger[data-cca-layout="expanded-compact"]{width:28px;padding:0;gap:0;}',
    '.trigger[data-cca-layout="expanded-compact"][data-cca-narrow="1"]{width:26px;}',
    '.trigger[data-cca-layout="expanded-compact"] .brand-label{display:none;}',
    '.trigger[data-cca-layout="expanded-compact"] .slot-dot{position:absolute;right:3px;bottom:3px;width:6px;height:6px;box-shadow:0 0 0 1.5px var(--cca-surface);}',
    '.trigger[data-cca-layout="collapsed"]{width:32px;height:32px;padding:0;gap:0;border-radius:8px;background:var(--cca-surface);border-color:var(--cca-border);box-shadow:var(--cca-chip-shadow);color:var(--cca-fg);}',
    '.trigger[data-cca-layout="collapsed"]:hover{background:var(--cca-subtle);}',
    '.trigger[data-cca-layout="collapsed"] .brand-label{display:none;}',
    '.trigger[data-cca-layout="collapsed"] .slot-dot{position:absolute;right:4px;bottom:4px;width:6px;height:6px;box-shadow:0 0 0 1.5px var(--cca-surface);}',
    '.trigger[data-cca-layout="hidden"]{display:none;}',
    ".brand-icon{width:15px;height:15px;border-radius:3px;object-fit:contain;flex-shrink:0;display:none;}",
    ".brand-icon.visible{display:block;}",
    ".brand-glyph{width:15px;height:15px;border-radius:4px;background:var(--cca-accent);color:#fff;font-size:9px;font-weight:700;display:inline-flex;align-items:center;justify-content:center;flex-shrink:0;}",
    ".brand-glyph.hidden{display:none;}",
    ".brand-label{max-width:96px;overflow:hidden;text-overflow:ellipsis;}",
    ".slot-dot{width:6px;height:6px;border-radius:999px;background:var(--cca-off);flex-shrink:0;}",
    '.slot-dot[data-state="active"]{background:var(--cca-ok);}',
    '.slot-dot[data-state="standby"]{background:var(--cca-accent);}',
    '.slot-dot[data-state="unconfigured"]{background:var(--cca-off);}',
    '.slot-dot[data-status="invalid"],.slot-dot[data-status="missing"]{background:var(--cca-err);}',
    `.panel{display:none;position:fixed;pointer-events:auto;width:${panelWidth}px;padding:10px 12px;border-radius:11px;background:var(--cca-surface);color:var(--cca-fg);border:1px solid var(--cca-border);box-shadow:var(--cca-shadow);font-size:12px;box-sizing:border-box;-webkit-app-region:no-drag;}`,
    ".panel.open{display:flex;flex-direction:column;gap:8px;max-width:calc(100vw - 16px);overflow-y:auto;overscroll-behavior:contain;overflow-wrap:anywhere;}",
    ".panel.with-extra-row{gap:4px;padding-block:7px;}",
    ".panel.with-extra-row .panel-head{padding-bottom:4px;}",
    ".panel.with-extra-row .actions{padding-top:3px;}",
    ".panel.with-extra-row .links{gap:2px;}",
    ".panel.with-extra-row .link-btn,.panel.with-extra-row .sub-btn{padding-block:5px;line-height:16px;}",
    ".panel>*{flex-shrink:0;min-width:0;}",
    ".panel:focus{outline:none;}",
    ".panel-head{display:flex;align-items:center;justify-content:space-between;gap:8px;padding-bottom:8px;border-bottom:1px solid var(--cca-border);}",
    ".panel-brand{margin-right:auto;display:inline-flex;align-items:center;gap:6px;border:0;padding:0;background:transparent;color:inherit;font:inherit;font-weight:600;font-size:13px;min-width:0;border-radius:4px;}",
    ".panel-brand:enabled{cursor:pointer;}",
    ".panel-brand:enabled:hover span:last-child{text-decoration:underline;text-underline-offset:2px;}",
    ".panel-brand span{overflow:hidden;text-overflow:ellipsis;white-space:nowrap;}",
    ".badge{font-family:inherit;font-size:11px;line-height:16px;font-weight:500;border:0;outline-offset:2px;padding:2px 7px;border-radius:999px;background:var(--cca-subtle);color:var(--cca-fg-muted);flex-shrink:0;}",
    ".panel-head{gap:6px;}",
    ".panel button.gear{display:grid;place-items:center;border:none;background:transparent;padding:0;flex:none;width:23px;height:20px;min-height:20px;border-radius:5px;color:var(--cca-fg-muted);cursor:pointer;}",
    ".panel button.gear:hover:enabled{background:var(--cca-hover);color:var(--cca-fg);}",
    ".gear:disabled{opacity:.45;cursor:default;}",
    ".gear svg{width:16px;height:16px;fill:none;stroke:currentColor;stroke-width:1.7;stroke-linejoin:round;}",
    ".key-notice{font-size:11px;white-space:nowrap;color:var(--cca-ok-text);font-weight:600;}",
    ".panel .pending-config{flex:none;border:0;border-radius:5px;background:var(--cca-subtle);color:var(--cca-warn-text,var(--cca-fg));padding:2px 5px;font-size:11px;cursor:pointer;}",
    ".panel .pending-config[hidden],.panel.editing .pending-config,.key-page.review>:not(.review-form),.key-page:not(.review)>.review-form{display:none!important;}",
    ".review-form{display:contents;}.review-values{display:grid;gap:5px;margin-block:auto;}.review-values div{display:flex;justify-content:space-between;gap:8px;}.review-values span{white-space:nowrap;overflow:hidden;text-overflow:ellipsis;}",
    ".key-page,.panel .gear[hidden],.panel.editing>.panel-head>:is(.gear,.key-notice),.panel.editing>:not(.panel-head,.key-page){display:none!important;}",
    ".panel.editing{gap:7px;}",
    ".panel.editing>.key-page{display:contents!important;}",
    ".key-title{display:flex;height:20px;justify-content:space-between;align-items:center;font-size:13px;}",
    ".key-title button{font:inherit;font-size:11.5px;padding:0;min-height:20px;border:none;background:none;color:var(--cca-fg-muted);cursor:pointer;}",
    ".key-title button:enabled:hover{text-decoration:underline;}",
    ".key-title button:disabled{opacity:.5;cursor:default;}",
    ".key-title .edit-models{font-size:11px;padding:0 6px;border:1px solid var(--cca-border);border-radius:5px;background:var(--cca-subtle);color:var(--cca-fg);}",
    ".key-page.models>:not(.model-form,.model-footer),.key-page:not(.models)>:is(.model-form,.model-footer){display:none!important;}",
    ".model-form{display:grid;gap:3px;margin-block:auto;}",
    ".model-form label{display:flex;gap:5px;align-items:center;font-size:11.5px;}",
    ".model-form span{width:50px;flex:none;color:var(--cca-fg-muted);}",
    ".model-form :is(input,select){width:100%;min-width:0;box-sizing:border-box;height:22px;border:1px solid var(--cca-border-strong);border-radius:5px;background:transparent;color:inherit;font:inherit;padding:0 5px;}",
    ".model-form select{cursor:pointer;}.model-form option{color:CanvasText;background:Canvas;}.model-form select[aria-invalid=true]{border-color:var(--cca-err);}",
    ".model-form input:focus{outline:1px solid var(--cca-accent);}",
    ".model-form input[aria-invalid=true]{border-color:var(--cca-err);}",
    ".model-form:has(label:only-of-type){gap:9px;}.model-form:has(label:only-of-type) :is(input,select){height:30px;}",
    ".model-footer{align-items:center;}.model-footer small{color:var(--cca-fg-muted);margin-right:auto;font-size:11px;}",
    ".model-footer small:empty{display:none;}",
    ".key-effect,.key-tip{font-size:11.5px;line-height:16.5px;white-space:pre-line;color:var(--cca-fg-muted);}",
    ".key-tip.error{color:var(--cca-err);}",
    ".key-field{display:block;border:1px solid var(--cca-border-strong);border-radius:7px;}",
    ".key-field:focus-within{border-color:var(--cca-accent);box-shadow:0 0 0 2px color-mix(in srgb,var(--cca-accent) 15%,transparent);}",
    ".key-field.error{border-color:var(--cca-err);box-shadow:none;}",
    ".key-page .primary:disabled:not(.switching){border-color:var(--cca-border);}",
    '.badge[data-state="active"]{color:var(--cca-ok-text);}',
    '.badge[data-state="standby"]{color:var(--cca-warning);}',
    '.badge[data-state="invalid"]{color:var(--cca-err);background:rgba(220,38,38,.09);}',
    '.badge[data-state="unconfigured"]{color:var(--cca-fg-muted);}',
    ".row{display:flex;justify-content:space-between;align-items:center;gap:8px;font-size:12px;}",
    ".muted{color:var(--cca-fg-muted);flex-shrink:0;}",
    ".val{font-weight:500;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;text-align:right;}",
    '.val[data-tone="ok"]{color:var(--cca-ok-text);}',
    '.val[data-tone="warn"]{color:var(--cca-warning);font-weight:600;}',
    '.val[data-tone="muted"]{color:var(--cca-fg-muted);font-weight:400;}',
    ".links{display:flex;flex-direction:column;gap:4px;}",
    ".link-btn{display:flex;align-items:center;justify-content:space-between;width:100%;padding:6px 8px;border-radius:7px;border:1px solid transparent;background:transparent;color:var(--cca-fg);font-family:inherit;font-size:12px;cursor:pointer;text-align:left;transition:background-color 120ms ease,transform 80ms ease;}",
    ".link-btn:hover:not(:disabled){background:var(--cca-hover);}",
    ".link-btn:active:not(:disabled){background:var(--cca-active);transform:scale(0.99);}",
    ".link-btn:disabled{opacity:0.55;cursor:default;}",
    ".balance-action{display:flex;align-items:center;gap:4px;}",
    ".balance-action .link-btn{min-width:0;flex:1;}",
    ".link-field{display:flex;align-items:baseline;white-space:nowrap;min-width:0;}",
    ".link-amount{font-variant-numeric:tabular-nums;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;min-width:0;}",
    ".link-caption{margin-left:auto;padding:0 6px;white-space:nowrap;flex-shrink:0;}",
    ".link-arrow{color:var(--cca-fg-muted);font-size:11px;flex-shrink:0;}",
    ".actions{display:flex;gap:6px;margin-top:auto;padding-top:6px;border-top:1px solid var(--cca-border);}",
    `.actions.choices{display:grid;grid-template-columns:minmax(0,1fr) ${compactButtonWidth}px;gap:4px 6px;}`,
    ".actions.choices .primary{grid-column:1/-1;}",
    ".actions.choices .cancel{background:transparent;border-color:transparent;color:var(--cca-fg-muted);}",
    ".panel.confirming .links,.panel.confirming .row{display:none!important;}",
    ".choice-title{font-size:13px;font-weight:600;margin-top:auto;}",
    ".panel.confirming:has(.actions.choices){gap:4px;}",
    ".conversation-toggle{display:flex;align-items:center;justify-content:space-between;gap:6px;width:100%;min-width:0;padding:0;border:0;border-radius:5px;color:inherit;font:inherit;background:none;cursor:pointer;}",
    ".conversation-toggle:hover{background:var(--cca-hover);}",
    ".conversation-toggle .val{margin-left:auto;}",
    ".conversation-toggle::after{content:'';flex:none;width:5px;height:5px;margin:0 4px 3px 0;border:solid currentColor;border-width:0 1.4px 1.4px 0;transform:rotate(45deg);}",
    '.conversation-toggle[aria-expanded="true"]::after{transform:rotate(225deg);margin-bottom:-3px;}',
    ".sub-actions{display:none;flex-direction:column;gap:4px;}",
    ".sub-btn{width:100%;padding:6px 9px;border-radius:7px;border:1px solid var(--cca-border);background:var(--cca-pill-bg);color:var(--cca-fg);font-family:inherit;font-size:11.5px;font-weight:500;cursor:pointer;text-align:center;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;transition:background-color 120ms ease,border-color 120ms ease,transform 80ms ease;}",
    ".sub-btn:hover:not(:disabled){background:var(--cca-pill-hover);border-color:var(--cca-border-strong);}",
    ".sub-btn:active:not(:disabled){background:var(--cca-pill-active);transform:translateY(0.5px) scale(0.985);}",
    ".sub-btn.highlight{border-color:var(--cca-accent);background:color-mix(in srgb,var(--cca-accent) 10%,transparent);font-weight:600;}",
    ".sub-btn.highlight:hover:not(:disabled){background:color-mix(in srgb,var(--cca-accent) 18%,transparent);border-color:var(--cca-accent);}",
    ".sub-btn:disabled{opacity:0.55;cursor:default;}",
    ".pill{flex:1;min-width:0;padding:5px 8px;border-radius:7px;border:1px solid var(--cca-border);background:var(--cca-pill-bg);color:var(--cca-fg);font-family:inherit;font-size:11.5px;font-weight:500;cursor:pointer;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;transition:background-color 120ms ease,border-color 120ms ease,transform 80ms ease,box-shadow 120ms ease;}",
    ".pill:hover:not(:disabled){background:var(--cca-pill-hover);border-color:var(--cca-border-strong);}",
    ".pill:active:not(:disabled){background:var(--cca-pill-active);border-color:var(--cca-border-strong);transform:translateY(0.5px) scale(0.985);}",
    ".pill.primary{border-color:var(--cca-accent);color:var(--cca-fg);font-weight:600;}",
    ".pill.primary:hover:not(:disabled){background:color-mix(in srgb,var(--cca-accent) 14%,transparent);border-color:var(--cca-accent);}",
    ".pill.primary:active:not(:disabled){background:color-mix(in srgb,var(--cca-accent) 22%,transparent);border-color:var(--cca-accent);transform:translateY(0.5px) scale(0.985);}",
    ".pill.compact{flex:0 0 auto;padding:5px 9px;}",
    ".pill:disabled{opacity:0.55;cursor:default;}",
    ".actions .pill:not(.compact),.sub-btn{white-space:normal;overflow-wrap:anywhere;line-height:1.4;}",
    `.actions .refresh{position:relative;box-sizing:border-box;flex:0 0 ${compactButtonWidth}px;width:${compactButtonWidth}px;padding:0;}`,
    '.refresh[data-feedback="busy"]:disabled{opacity:1;cursor:progress;}',
    '.refresh:not([data-feedback="idle"]){color:transparent;}',
    '.refresh:not([data-feedback="idle"])::after{content:"";position:absolute;inset:0;margin:auto;box-sizing:border-box;}',
    '.refresh[data-feedback="busy"]::after{width:14px;height:14px;border:2px solid var(--cca-border-strong);border-top-color:var(--cca-fg);border-radius:50%;animation:cca-refresh-spin .7s linear infinite;}',
    "@keyframes cca-refresh-spin{to{transform:rotate(360deg)}}",
    '.actions .pill.switching:disabled{display:inline-flex;align-items:center;justify-content:center;gap:6px;opacity:1;cursor:progress;border-color:var(--cca-accent);color:var(--cca-fg);background:color-mix(in srgb,var(--cca-accent) 11%,transparent);font-weight:600;white-space:nowrap;}',
    '.actions .pill.switching::before,.trigger.switching .slot-dot{content:"";flex:none;width:12px;height:12px;box-sizing:border-box;border:2px solid var(--cca-border-strong);border-top-color:var(--cca-accent);background:none;border-radius:50%;animation:cca-refresh-spin .75s linear infinite;}',
    '.trigger.switching:is([data-cca-layout="collapsed"],[data-cca-layout="expanded-compact"]) .slot-dot{inset:0;margin:auto;width:23px;height:23px;box-shadow:none;}',
    '.trigger.switching,.panel.switching .badge{color:var(--cca-warning);background:color-mix(in srgb,var(--cca-accent) 11%,transparent);}',
    ".switch-stage,.panel:not(.confirming) :is(.note-line,.error-line){position:absolute;overflow:hidden;clip-path:inset(50%);width:1px;height:1px;white-space:nowrap;}",
    '@media (prefers-reduced-motion:reduce){.actions .pill.switching::before,.trigger.switching .slot-dot,.refresh[data-feedback="busy"]::after{animation:none;}}',
    '.refresh[data-feedback="success"]::after{width:7px;height:12px;border:solid var(--cca-ok-text);border-width:0 2px 2px 0;transform:translateY(-1px) rotate(45deg);}',
    '.refresh[data-feedback="error"]::after{content:"!";width:16px;height:16px;border:1.5px solid currentColor;border-radius:50%;color:var(--cca-err);font:bold 12px/13px sans-serif;}',
    ".panel button{min-height:28px;}",
    ".panel .badge{box-sizing:border-box;height:20px;}",
    ".link-btn>span:first-child{min-width:0;}",
    ".note-line{color:var(--cca-fg-muted);font-size:11.5px;line-height:1.4;display:none;}",
    ".error-line{color:var(--cca-err);font-size:11.5px;line-height:1.4;display:none;}",
  ].join("");
}

// Shared Shadow DOM bottom-of-sidebar + bottom-left fallback config plugin widget
// used identically by Antigravity App, Claude Desktop, and Codex Desktop.
function createCcaUnifiedPortalWidget(adapter) {
  "use strict";
  if (!adapter || typeof document === "undefined" || typeof window === "undefined") return null;

  const hostId = adapter.hostId || "cca-portal-host";
  const attrPrefix = adapter.attrPrefix || "cca-portal";
  const panelWidth = 244;
  const compactButtonWidth = 44;

  let popoverOpen = false;
  let layoutRaf = 0;
  let trackUntil = 0;
  let currentLayout = "collapsed";
  let observedSidebar = null;
  let bodyRo = null;
  let sidebarRo = null;
  let mo = null;
  let destroyed = false;
  let hostEl = null;

  function isElementVisible(el) {
    if (!el || !el.isConnected) return false;
    const rect = el.getBoundingClientRect();
    if (rect.width < 8 || rect.height < 8) return false;
    const vw = window.innerWidth || 1024;
    const vh = window.innerHeight || 720;
    if (rect.right <= 4 || rect.left >= vw - 2 || rect.bottom <= 4 || rect.top >= vh - 2) {
      return false;
    }
    const cs = window.getComputedStyle(el);
    if (!cs || cs.display === "none" || cs.visibility === "hidden" || (cs.opacity !== "" && Number(cs.opacity) <= 0.05)) {
      return false;
    }
    // Check ancestor visibility and overflow clipping (catches width:0 / slide-out collapsed sidebars).
    let visLeft = rect.left;
    let visRight = rect.right;
    let visTop = rect.top;
    let visBottom = rect.bottom;
    let cur = el.parentElement;
    while (cur && cur !== document.body && cur !== document.documentElement) {
      const acs = window.getComputedStyle(cur);
      if (acs) {
        if (acs.display === "none" || acs.visibility === "hidden" || (acs.opacity !== "" && Number(acs.opacity) <= 0.05)) {
          return false;
        }
        const ox = acs.overflowX || acs.overflow || "";
        const oy = acs.overflowY || acs.overflow || "";
        const clipsX = ox === "hidden" || ox === "clip";
        const clipsY = oy === "hidden" || oy === "clip";
        if (clipsX || clipsY) {
          const ar = cur.getBoundingClientRect();
          if (ar.width > 0 || ar.height > 0 || clipsX || clipsY) {
            if (clipsX) {
              visLeft = Math.max(visLeft, ar.left);
              visRight = Math.min(visRight, ar.right);
              if (visRight - visLeft < 8 || visRight <= 4) return false;
            }
            if (clipsY) {
              visTop = Math.max(visTop, ar.top);
              visBottom = Math.min(visBottom, ar.bottom);
              if (visBottom - visTop < 8 || visBottom <= 4) return false;
            }
          }
        }
      }
      cur = cur.parentElement;
    }
    return true;
  }

  function detectDarkTheme(referenceEl) {
    const html = document.documentElement;
    if (html) {
      if (html.classList.contains("dark") || html.getAttribute("data-theme") === "dark") return true;
      if (html.classList.contains("light") || html.getAttribute("data-theme") === "light") return false;
    }
    const probes = [referenceEl, document.body, document.documentElement];
    for (const probe of probes) {
      if (!probe || typeof window.getComputedStyle !== "function") continue;
      const bg = window.getComputedStyle(probe).backgroundColor || "";
      const m = bg.match(/rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)(?:\s*,\s*([\d.]+))?/i);
      if (m && (m[4] === undefined || Number(m[4]) > 0.1)) {
        const lum = 0.2126 * Number(m[1]) + 0.7152 * Number(m[2]) + 0.0722 * Number(m[3]);
        return lum < 128;
      }
    }
    return Boolean(window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches);
  }

  function isIgnoredHostNode(el) {
    if (!el) return false;
    if (el.id === hostId) return true;
    return Boolean(el.closest && el.closest(`#${hostId}`));
  }

  function collectAnchorVisualLeaves(el, bandTop, bandBottom) {
    const boxes = [];
    if (!el || !el.isConnected) return boxes;
    const elRect = el.getBoundingClientRect();
    const minY = typeof bandTop === "number" ? bandTop : elRect.top - 4;
    const maxY = typeof bandBottom === "number" ? bandBottom : elRect.bottom + 4;
    const addBox = (r) => {
      if (!r || r.width <= 0 || r.height <= 0) return;
      if (r.bottom <= minY || r.top >= maxY) return;
      boxes.push({ left: r.left, right: r.right, top: r.top, bottom: r.bottom });
    };
    try {
      const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
      let node;
      while ((node = walker.nextNode())) {
        if (!node.nodeValue || !node.nodeValue.trim()) continue;
        const parent = node.parentElement;
        if (!parent || isIgnoredHostNode(parent) || !isElementVisible(parent)) continue;
        if (typeof document.createRange === "function") {
          const range = document.createRange();
          range.selectNodeContents(node);
          const rects = typeof range.getClientRects === "function" ? range.getClientRects() : null;
          if (rects && rects.length > 0) {
            for (const rr of rects) addBox(rr);
          } else {
            addBox(range.getBoundingClientRect());
          }
        }
      }
    } catch {}
    try {
      const media = el.querySelectorAll("svg, img, canvas, video, picture");
      for (const m of media) {
        if (!m || isIgnoredHostNode(m) || !isElementVisible(m)) continue;
        if (m.parentElement && m.parentElement.closest && m.parentElement.closest("svg")) continue;
        const r = m.getBoundingClientRect();
        if (r.width <= 72 && r.height <= 72) addBox(r);
      }
    } catch {}
    try {
      const descendants = el.querySelectorAll("*");
      for (const d of descendants) {
        if (!d || isIgnoredHostNode(d) || !isElementVisible(d)) continue;
        const tag = (d.tagName || "").toLowerCase();
        if (tag === "svg" || tag === "img" || tag === "canvas" || tag === "video" || tag === "picture") continue;
        if (d.closest && d.closest("svg")) continue;
        const r = d.getBoundingClientRect();
        if (r.width < 6 || r.height < 6 || r.width > 44 || r.height > 44) continue;
        if (r.bottom <= minY || r.top >= maxY) continue;
        const cs = window.getComputedStyle(d);
        if (!cs) continue;
        const bg = cs.backgroundColor || "";
        const hasBg = Boolean(bg && bg !== "transparent" && !/^rgba\(\s*0\s*,\s*0\s*,\s*0\s*,\s*0\s*\)$/i.test(bg));
        const hasBgImg = Boolean(cs.backgroundImage && cs.backgroundImage !== "none");
        const hasBorder = (parseFloat(cs.borderTopWidth) || 0) > 0 || (parseFloat(cs.borderLeftWidth) || 0) > 0;
        if (hasBg || hasBgImg || hasBorder) addBox(r);
      }
    } catch {}
    return boxes;
  }

  function measureLabelEnd(el, rect, sidebarRect) {
    let labelEnd = Math.min(rect.right, rect.left + 74);
    try {
      const boxes = collectAnchorVisualLeaves(el, rect.top - 4, rect.bottom + 4)
        .filter((b) => b.right > rect.left && b.left < sidebarRect.right)
        .sort((a, b) => a.left - b.left);
      if (boxes.length > 0) {
        let clusterEnd = boxes[0].right;
        for (let i = 1; i < boxes.length; i++) {
          if (boxes[i].left <= clusterEnd + 28) {
            if (boxes[i].right > clusterEnd) clusterEnd = boxes[i].right;
          } else {
            break;
          }
        }
        if (clusterEnd > rect.left + 8 && clusterEnd < sidebarRect.right - 12) {
          labelEnd = Math.ceil(clusterEnd);
        }
      }
    } catch {}
    return labelEnd;
  }

  function resolveSidebarBounds(el, rect) {
    const vh = window.innerHeight || 720;
    let sidebarEl = el.parentElement;
    let cur = el.parentElement;
    let sidebarRect = null;
    let railEl = null;
    let railRect = null;
    while (cur && cur !== document.body && cur !== document.documentElement) {
      const r = cur.getBoundingClientRect();
      if (r.left <= 10 && r.height >= vh * 0.5) {
        if (r.width >= 140 && r.width <= 460) {
          sidebarEl = cur;
          sidebarRect = r;
          break;
        }
        if (!railRect && r.width >= 32 && r.width < 140) {
          railEl = cur;
          railRect = r;
        }
      }
      cur = cur.parentElement;
    }
    if (sidebarRect) {
      return { sidebarEl, sidebarRect, isCollapsedRail: false };
    }
    if (railRect) {
      return { sidebarEl: railEl, sidebarRect: railRect, isCollapsedRail: true };
    }
    // Walk up within the footer band to capture sibling buttons in the same row.
    let footerEl = el.parentElement || el;
    let footerRect = footerEl.getBoundingClientRect();
    cur = footerEl.parentElement;
    while (cur && cur !== document.body && cur !== document.documentElement) {
      const r = cur.getBoundingClientRect();
      if (r.left <= 10 && r.width <= 460 && r.height <= 120 && r.width >= footerRect.width) {
        footerEl = cur;
        footerRect = r;
        cur = cur.parentElement;
      } else {
        break;
      }
    }
    const left = Math.max(0, Math.min(rect.left, footerRect.left));
    const right = Math.max(rect.right, footerRect.right);
    const width = Math.max(right - left, rect.width, footerRect.width);
    return {
      sidebarEl: footerEl,
      sidebarRect: { left, right, width, top: footerRect.top, bottom: footerRect.bottom, height: footerRect.height },
      isCollapsedRail: width < 140,
    };
  }

  const helpers = { isElementVisible, detectDarkTheme, measureLabelEnd, resolveSidebarBounds };

  function mount() {
    if (destroyed || !document.body || document.getElementById(hostId)) return;

    const host = document.createElement("div");
    host.id = hostId;
    host.setAttribute("data-cca-no-i18n", "1");
    host.style.cssText =
      'position:fixed;inset:0;z-index:2147483000;pointer-events:none;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI","PingFang SC","Microsoft YaHei",sans-serif;';
    const shadow = host.attachShadow({ mode: "open" });

    const style = document.createElement("style");
    style.textContent = buildCcaPortalWidgetStyles(panelWidth, compactButtonWidth);

    const root = document.createElement("div");
    root.className = "root";
    root.setAttribute("data-theme", detectDarkTheme() ? "dark" : "light");

    const panel = document.createElement("div");
    panel.className = "panel";
    panel.id = "cca-portal-panel";
    panel.tabIndex = -1;
    panel.setAttribute(`data-${attrPrefix}-panel`, "1");
    panel.setAttribute("role", "dialog");
    panel.setAttribute("aria-label", "快捷入口面板");

    const panelHead = document.createElement("div");
    panelHead.className = "panel-head";
    const panelBrand = document.createElement("button");
    panelBrand.type = "button";
    panelBrand.disabled = true;
    panelBrand.className = "panel-brand";
    const panelIcon = document.createElement("img");
    panelIcon.className = "brand-icon";
    panelIcon.alt = "";
    const panelGlyph = document.createElement("span");
    panelGlyph.className = "brand-glyph";
    panelGlyph.setAttribute("aria-hidden", "true");
    panelGlyph.textContent = "C";
    const panelBrandText = document.createElement("span");
    panelBrandText.textContent = "CCA";
    panelBrand.append(panelIcon, panelGlyph, panelBrandText);
    const slotBadge = document.createElement("span");
    slotBadge.className = "badge";
    slotBadge.setAttribute("data-state", "unknown");
    slotBadge.textContent = "线路未知";
    const settings = document.createElement("button");
    settings.className = "gear";
    settings.type = "button";
    settings.title = "设置密钥和模型";
    settings.setAttribute("aria-label", settings.title);
    settings.disabled = true;
    const svgNs = "http://www.w3.org/2000/svg";
    const gear = document.createElementNS(svgNs, "svg");
    const outline = document.createElementNS(svgNs, "path");
    const center = document.createElementNS(svgNs, "circle");
    gear.setAttribute("viewBox", "0 0 24 24");
    gear.setAttribute("aria-hidden", "true");
    outline.setAttribute("d", "M10 2.8h4l.55 2.12a8 8 0 0 1 2.45 1.4l2.1-.58 2 3.5-1.56 1.55a8 8 0 0 1 0 2.8l1.56 1.55-2 3.47-2.1-.58a8 8 0 0 1-2.45 1.4L14 21.5h-4l-.55-2.07A8 8 0 0 1 7 18.03l-2.1.58-2-3.47 1.56-1.55a8 8 0 0 1 0-2.8L2.9 9.24l2-3.5 2.1.58a8 8 0 0 1 2.45-1.4z");
    center.setAttribute("cx", "12");
    center.setAttribute("cy", "12");
    center.setAttribute("r", "3.25");
    gear.append(outline, center);
    settings.append(gear);
    const notice = document.createElement("span");
    notice.className = "key-notice";
    notice.setAttribute("role", "status");
    notice.hidden = true;
    const pendingButton = document.createElement("button");
    pendingButton.className = "pending-config";
    pendingButton.type = "button";
    pendingButton.hidden = true;
    pendingButton.textContent = "待应用";
    pendingButton.title = "查看已保存配置，重启时自动应用";
    panelHead.append(panelBrand, notice, pendingButton, settings, slotBadge);

    const routeRow = document.createElement("div");
    routeRow.className = "row";
    const routeLabel = document.createElement("span");
    routeLabel.className = "muted";
    routeLabel.textContent = "当前线路";
    const routeText = document.createElement("span");
    routeText.className = "val";
    routeText.textContent = "—";
    routeRow.append(routeLabel, routeText);

    const conversationToggle = document.createElement("button");
    conversationToggle.type = "button";
    conversationToggle.className = "conversation-toggle";
    const choiceLabel = document.createElement("span");
    const moreLabel = document.createElement("span");
    moreLabel.className = "val";
    moreLabel.textContent = "更多操作";
    conversationToggle.append(choiceLabel, moreLabel);
    conversationToggle.setAttribute("aria-expanded", "false");

    const balanceRow = document.createElement("div");
    balanceRow.className = "row balance-row";
    balanceRow.style.display = "none";
    const balanceText = document.createElement("span");
    balanceText.textContent = "剩余额度：****";
    const revealBtn = document.createElement("button");
    revealBtn.type = "button";
    revealBtn.className = "pill compact";
    revealBtn.textContent = "显示";
    balanceRow.append(balanceText, revealBtn);

    const linksBox = document.createElement("div");
    linksBox.className = "links";
    linksBox.style.display = "none";

    const choiceTitle = document.createElement("div");
    choiceTitle.className = "choice-title";
    choiceTitle.style.display = "none";
    const noteLine = document.createElement("div");
    noteLine.id = "cca-switch-note";
    noteLine.className = "note-line";
    noteLine.setAttribute("role", "status");
    const switchStage = document.createElement("span");
    switchStage.className = "switch-stage";
    switchStage.setAttribute("role", "status");
    switchStage.setAttribute("aria-atomic", "true");
    routeRow.appendChild(switchStage);

    const errorLine = document.createElement("div");
    errorLine.className = "error-line";
    errorLine.setAttribute("role", "alert");

    const subActionsBar = document.createElement("div");
    subActionsBar.className = "sub-actions";
    subActionsBar.id = "cca-conversation-actions";
    conversationToggle.setAttribute("aria-controls", subActionsBar.id);
    function expandConversation(expanded) {
      conversationToggle.setAttribute("aria-expanded", String(expanded));
      subActionsBar.style.display = expanded ? "flex" : "none";
    }
    conversationToggle.addEventListener("click", () => {
      expandConversation(conversationToggle.getAttribute("aria-expanded") !== "true");
    });
    const secondaryBtn = document.createElement("button");
    secondaryBtn.type = "button";
    secondaryBtn.className = "sub-btn";
    secondaryBtn.setAttribute(`data-${attrPrefix}-secondary`, "1");
    const tertiaryBtn = document.createElement("button");
    tertiaryBtn.type = "button";
    tertiaryBtn.className = "sub-btn";
    tertiaryBtn.style.display = "none";
    tertiaryBtn.setAttribute(`data-${attrPrefix}-tertiary`, "1");
    subActionsBar.append(secondaryBtn, tertiaryBtn);

    const actionsBar = document.createElement("div");
    actionsBar.className = "actions";
    const switchBtn = document.createElement("button");
    switchBtn.type = "button";
    switchBtn.className = "pill";
    switchBtn.textContent = "切换网关线路";
    switchBtn.style.display = "none";
    const confirmBtn = document.createElement("button");
    confirmBtn.type = "button";
    confirmBtn.className = "pill primary";
    confirmBtn.setAttribute("aria-describedby", noteLine.id);
    confirmBtn.textContent = "确认切换";
    confirmBtn.style.display = "none";
    const confirmSecondaryBtn = document.createElement("button");
    confirmSecondaryBtn.type = "button";
    confirmSecondaryBtn.className = "pill";
    confirmSecondaryBtn.setAttribute("aria-describedby", noteLine.id);
    confirmSecondaryBtn.style.display = "none";
    confirmSecondaryBtn.setAttribute(`data-${attrPrefix}-confirm-secondary`, "1");
    const cancelBtn = document.createElement("button");
    cancelBtn.type = "button";
    cancelBtn.className = "pill compact cancel";
    cancelBtn.textContent = "取消";
    cancelBtn.style.display = "none";
    const recoverBtn = document.createElement("button");
    recoverBtn.type = "button";
    recoverBtn.className = "pill primary";
    recoverBtn.textContent = "核对结果";
    recoverBtn.style.display = "none";
    const refreshBtn = document.createElement("button");
    refreshBtn.type = "button";
    refreshBtn.className = "pill compact refresh";
    refreshBtn.textContent = "刷新";
    refreshBtn.setAttribute("aria-live", "polite");
    function refreshFeedback(feedback) {
      const label = { idle: "刷新", busy: "刷新中", success: "已刷新", error: "刷新失败" }[feedback];
      refreshBtn.setAttribute("data-feedback", feedback);
      refreshBtn.setAttribute("aria-label", label);
      refreshBtn.setAttribute("aria-busy", String(feedback === "busy"));
      refreshBtn.title = label;
    }
    refreshFeedback("idle");
    actionsBar.append(switchBtn, confirmBtn, confirmSecondaryBtn, cancelBtn, recoverBtn, refreshBtn);

    const feedbackDetail = document.createElement("div");
    feedbackDetail.id = "cca-portal-feedback";
    feedbackDetail.style.cssText = "position:absolute;width:1px;height:1px;overflow:hidden;clip-path:inset(50%);";
    panel.append(feedbackDetail, panelHead, routeRow, balanceRow, linksBox, choiceTitle, noteLine, errorLine, subActionsBar, actionsBar);

    const toggleBtn = document.createElement("button");
    toggleBtn.type = "button";
    toggleBtn.className = "trigger";
    toggleBtn.setAttribute(`data-${attrPrefix}-toggle`, "1");
    toggleBtn.setAttribute(`data-${attrPrefix}-slot`, "unknown");
    toggleBtn.setAttribute(`data-${attrPrefix}-layout`, "collapsed");
    toggleBtn.setAttribute("data-cca-layout", "collapsed");
    toggleBtn.setAttribute("aria-expanded", "false");
    toggleBtn.setAttribute("aria-haspopup", "dialog");
    toggleBtn.setAttribute("aria-controls", panel.id);
    toggleBtn.setAttribute("aria-label", "账户与线路");
    const triggerIcon = document.createElement("img");
    triggerIcon.className = "brand-icon";
    triggerIcon.alt = "";
    const triggerGlyph = document.createElement("span");
    triggerGlyph.className = "brand-glyph";
    triggerGlyph.textContent = "C";
    const triggerLabel = document.createElement("span");
    triggerLabel.className = "brand-label";
    triggerLabel.textContent = "CCA";
    const triggerDot = document.createElement("span");
    triggerDot.className = "slot-dot";
    triggerDot.setAttribute("data-slot", "unknown");
    triggerDot.setAttribute("data-state", "unknown");
    toggleBtn.append(triggerIcon, triggerGlyph, triggerLabel, triggerDot);

    root.append(panel, toggleBtn);
    shadow.append(style, root);
    document.body.appendChild(host);
    hostEl = host;

    function notifyOpen(next) {
      popoverOpen = Boolean(next);
      panel.classList.toggle("open", popoverOpen);
      toggleBtn.setAttribute("aria-expanded", popoverOpen ? "true" : "false");
      if (typeof adapter.onOpenChange === "function") {
        void Promise.resolve(adapter.onOpenChange(popoverOpen)).catch(() => {});
      }
    }

    function closePopover() {
      if (!popoverOpen) return;
      if (conversationToggle.isConnected) expandConversation(false);
      notifyOpen(false);
      if (editingKey && !editingKey.saving) leaveKeyPage(false);
    }

    function openPopover() {
      if (destroyed || popoverOpen || !host.isConnected) return;
      positionLayout();
      if (currentLayout === "hidden") return;
      notifyOpen(true);
      panel.scrollTop = 0;
      panel.focus({ preventScroll: true });
      if (typeof adapter.onOpen === "function") void adapter.onOpen();
      if (typeof adapter.onPending === "function") {
        const rev = pendingRevision;
        Promise.resolve(adapter.onPending()).then(value => {
          if (!destroyed && rev === pendingRevision && typeof value === "boolean") pendingButton.hidden = !value;
        }).catch(() => {});
      }
    }

    function applyLayoutAttr(layout) {
      currentLayout = layout;
      toggleBtn.setAttribute("data-cca-layout", layout);
      toggleBtn.setAttribute(`data-${attrPrefix}-layout`, layout);
      toggleBtn.removeAttribute("data-cca-tight");
    }

    let cachedExpandedKey = "";
    let cachedExpandedWidth = 0;

    function measureExpandedWidth() {
      const key = `${triggerLabel.textContent || ""}|${toggleBtn.classList.contains("switching") ? 1 : 0}|${triggerIcon.classList.contains("visible") ? 1 : 0}`;
      if (cachedExpandedWidth > 0 && cachedExpandedKey === key) return cachedExpandedWidth;
      const prevLayout = toggleBtn.getAttribute("data-cca-layout") || "collapsed";
      const prevMaxW = toggleBtn.style.maxWidth;
      if (prevLayout !== "expanded") {
        toggleBtn.setAttribute("data-cca-layout", "expanded");
      }
      toggleBtn.style.maxWidth = "";
      const rectW = toggleBtn.getBoundingClientRect ? toggleBtn.getBoundingClientRect().width : 0;
      const measured = Math.ceil(rectW || toggleBtn.offsetWidth || 0);
      if (prevLayout !== "expanded") {
        toggleBtn.setAttribute("data-cca-layout", prevLayout);
      }
      toggleBtn.style.maxWidth = prevMaxW;
      if (measured >= 36) {
        cachedExpandedKey = key;
        cachedExpandedWidth = measured;
        return measured;
      }
      const labelLen = (triggerLabel.textContent || "").trim().length;
      return Math.max(88, 44 + labelLen * 7);
    }

    function findCollidingOfficialElement(candLeft, candTop, candW, candH, anchorBtn, vw, vh) {
      if (typeof document.elementsFromPoint !== "function") return null;
      const candRight = candLeft + candW;
      const candBottom = candTop + candH;
      const xs = [candLeft + 3, candLeft + candW / 2, candRight - 3];
      const ys = [candTop + 5, candBottom - 5];
      const seen = new Set();
      for (const y of ys) {
        if (y < 0 || y >= vh) continue;
        for (const x of xs) {
          if (x < 0 || x >= vw) continue;
          let hits;
          try {
            hits = document.elementsFromPoint(x, y);
          } catch {
            continue;
          }
          if (!Array.isArray(hits)) continue;
          for (const el of hits) {
            if (!el || seen.has(el)) continue;
            seen.add(el);
            if (el === document.documentElement || el === document.body || isIgnoredHostNode(el)) continue;
            if (!isElementVisible(el)) continue;
            const tag = (el.tagName || "").toLowerCase();
            const r = el.getBoundingClientRect();
            const isGraphic =
              tag === "svg" || tag === "img" || tag === "canvas" || tag === "video" || tag === "picture" ||
              tag === "path" || tag === "circle" || tag === "rect" || tag === "line" || tag === "polyline" || tag === "polygon";
            if (isGraphic) {
              const svgRoot = tag === "svg" ? el : (el.closest ? el.closest("svg") : null);
              const sr = svgRoot ? svgRoot.getBoundingClientRect() : r;
              if (sr.width > 0 && sr.height > 0 && sr.width < vw * 0.5 && sr.height < vh * 0.5) {
                return sr;
              }
              continue;
            }
            const role = (el.getAttribute && el.getAttribute("role")) || "";
            const isInteractive =
              tag === "button" || tag === "a" || tag === "input" || tag === "textarea" || tag === "select" ||
              role === "button" || role === "link" || role === "menuitem" || role === "tab" || role === "switch" ||
              (el.getAttribute && el.getAttribute("contenteditable") === "true");
            if (isInteractive) {
              if (anchorBtn && (el === anchorBtn || (el.contains && el.contains(anchorBtn)))) {
                continue;
              }
              if (r.width < vw * 0.7 && r.height < vh * 0.5) {
                return r;
              }
            }
            for (let child = el.firstChild; child; child = child.nextSibling) {
              if (child.nodeType === 3 && child.nodeValue && child.nodeValue.trim()) {
                if (typeof document.createRange === "function") {
                  try {
                    const range = document.createRange();
                    range.selectNodeContents(child);
                    const rr = range.getBoundingClientRect();
                    if (
                      rr && rr.width > 0 && rr.height > 0 &&
                      rr.right > candLeft - 3 && rr.left < candRight + 3 &&
                      rr.bottom > candTop - 3 && rr.top < candBottom + 3
                    ) {
                      return rr;
                    }
                  } catch {}
                }
              }
            }
          }
        }
      }
      return null;
    }

    function resolveFooterRowScope(anchor) {
      const sidebarEl = anchor.sidebarEl || document.body;
      const sidebarRect = anchor.sidebarRect;
      let footerScope = anchor.button ? anchor.button.parentElement : null;
      if (!footerScope || footerScope === document.body || footerScope === document.documentElement) {
        return sidebarEl;
      }
      const initialRect = footerScope.getBoundingClientRect();
      if (initialRect.height > 96) {
        return anchor.button;
      }
      let cur = footerScope.parentElement;
      while (cur && cur !== sidebarEl && cur !== document.body && cur !== document.documentElement) {
        const r = cur.getBoundingClientRect();
        if (r.height > 0 && r.height <= 96 && r.width <= sidebarRect.width + 12) {
          footerScope = cur;
          cur = cur.parentElement;
        } else {
          break;
        }
      }
      return footerScope;
    }

    function collectRowFreeGaps(anchor, bandTop, bandBottom, rowMinX, rowMaxX, vw, vh) {
      const scopeEl = resolveFooterRowScope(anchor);
      const sidebarRect = anchor.sidebarRect;
      const intervals = [];
      const overlapsBand = (r) =>
        Boolean(
          r &&
          r.width > 0 &&
          r.height > 0 &&
          r.bottom > bandTop &&
          r.top < bandBottom &&
          r.right > sidebarRect.left - 2 &&
          r.left < sidebarRect.right + 2
        );

      // 1. Other interactive controls in the sidebar on the same vertical row.
      // Compact controls (<= 96px, e.g. icon buttons) block their whole box;
      // wide stretched controls (> 96px) only block their visual leaves (already collected below).
      try {
        const controls = scopeEl.querySelectorAll(
          'button, a, [role="button"], [role="link"], [role="menuitem"], [role="tab"], [role="switch"], input, select, [tabindex]:not([tabindex="-1"])'
        );
        for (const el of controls) {
          if (!el || isIgnoredHostNode(el)) continue;
          if (anchor.button && (el === anchor.button || (el.contains && el.contains(anchor.button)))) continue;
          if (!isElementVisible(el)) continue;
          const r = el.getBoundingClientRect();
          if (!overlapsBand(r)) continue;
          if (r.height > 80 || r.width > sidebarRect.width * 0.82) continue;
          if (r.width <= 96) {
            intervals.push([r.left, r.right]);
          } else {
            const leaves = collectAnchorVisualLeaves(el, bandTop, bandBottom);
            if (leaves.length > 0) {
              for (const b of leaves) {
                if (overlapsBand({ ...b, width: b.right - b.left, height: b.bottom - b.top })) {
                  intervals.push([b.left, b.right]);
                }
              }
            }
          }
        }
      } catch {}

      // 2. Visible graphics/media on the same row inside sidebar (covers icons & chevrons anywhere on row).
      try {
        const graphics = scopeEl.querySelectorAll("svg, img, canvas, video, picture");
        for (const el of graphics) {
          if (!el || isIgnoredHostNode(el) || !isElementVisible(el)) continue;
          if (el.parentElement && el.parentElement.closest && el.parentElement.closest("svg")) continue;
          const r = el.getBoundingClientRect();
          if (!overlapsBand(r)) continue;
          if (r.height > 72 || r.width > sidebarRect.width * 0.82) continue;
          intervals.push([r.left, r.right]);
        }
      } catch {}

      // 3. Visible text ranges on the same row inside sidebar.
      try {
        const walker = document.createTreeWalker(scopeEl, NodeFilter.SHOW_TEXT);
        let node;
        while ((node = walker.nextNode())) {
          if (!node.nodeValue || !node.nodeValue.trim()) continue;
          const parent = node.parentElement;
          if (!parent || isIgnoredHostNode(parent) || !isElementVisible(parent)) continue;
          const pr = parent.getBoundingClientRect();
          if (!overlapsBand(pr)) continue;
          if (typeof document.createRange === "function") {
            const range = document.createRange();
            range.selectNodeContents(node);
            const rects = typeof range.getClientRects === "function" ? range.getClientRects() : null;
            if (rects && rects.length > 0) {
              for (const rr of rects) {
                if (overlapsBand(rr) && rr.width < sidebarRect.width * 0.92) {
                  intervals.push([rr.left, rr.right]);
                }
              }
            } else {
              const rr = range.getBoundingClientRect();
              if (overlapsBand(rr) && rr.width < sidebarRect.width * 0.92) {
                intervals.push([rr.left, rr.right]);
              }
            }
          }
        }
      } catch {}

      // 4. Visual leaves inside anchor.button (including CSS avatars/badges) and fallback when headless.
      const anchorLeaves = anchor.button
        ? collectAnchorVisualLeaves(anchor.button, bandTop, bandBottom)
            .filter((b) => overlapsBand({ ...b, width: b.right - b.left, height: b.bottom - b.top }))
            .sort((a, b) => a.left - b.left)
        : [];
      for (const b of anchorLeaves) {
        intervals.push([b.left, b.right]);
      }
      if (anchorLeaves.length > 0) {
        let clusterEnd = anchorLeaves[0].right;
        for (let i = 1; i < anchorLeaves.length; i++) {
          if (anchorLeaves[i].left <= clusterEnd + 28) {
            if (anchorLeaves[i].right > clusterEnd) clusterEnd = anchorLeaves[i].right;
          } else {
            break;
          }
        }
        // Protect contiguous left cluster from anchor.rect.left through clusterEnd,
        // and protect tight-wrapped anchor button right padding as well.
        const tightWrap = anchor.rect.right - clusterEnd <= 24;
        intervals.push([anchor.rect.left, tightWrap ? anchor.rect.right : clusterEnd]);
      } else {
        // Headless/DOM without text metrics fallback: protect anchor's leading label area (or whole narrow button).
        const fallbackEnd =
          anchor.rect.width <= 96
            ? anchor.rect.right
            : Math.min(anchor.rect.right, Math.max(anchor.labelEnd || anchor.rect.left + 74, anchor.rect.left + 72));
        intervals.push([anchor.rect.left, fallbackEnd]);
      }

      // 5. Visual hit-test sweep across the row to catch portals / out-of-sidebar official elements.
      if (typeof document.elementsFromPoint === "function") {
        const midY = Math.round((bandTop + bandBottom) / 2);
        if (midY >= 0 && midY < vh) {
          for (let x = rowMinX + 4; x <= rowMaxX - 4; x += 16) {
            let hits;
            try {
              hits = document.elementsFromPoint(x, midY);
            } catch {
              continue;
            }
            if (!Array.isArray(hits)) continue;
            for (const el of hits) {
              if (!el || el === document.documentElement || el === document.body || isIgnoredHostNode(el)) continue;
              // elementsFromPoint returns elements in front-to-back paint order:
              // stop once we reach the footer container itself so scrolled items behind a floating footer are ignored.
              if (el === scopeEl) break;
              if (anchor.button && (el === anchor.button || (el.contains && el.contains(anchor.button)))) continue;
              if (scopeEl && scopeEl !== document.body && !(scopeEl.contains && scopeEl.contains(el))) {
                // Only consider out-of-scope elements if they are visually above the footer (haven't passed scopeEl yet).
                const r = el.getBoundingClientRect();
                if (r.height > 96 || r.width > sidebarRect.width * 0.85) continue;
              }
              if (!isElementVisible(el)) continue;
              const tag = (el.tagName || "").toLowerCase();
              const role = (el.getAttribute && el.getAttribute("role")) || "";
              const isControl =
                tag === "button" || tag === "a" || tag === "input" || tag === "select" ||
                role === "button" || role === "link" || role === "menuitem" || role === "tab" || role === "switch";
              const svgRoot = tag === "svg" ? el : (el.closest ? el.closest("svg") : null);
              const isGraphic =
                Boolean(svgRoot) || tag === "img" || tag === "canvas" || tag === "video" || tag === "picture";
              if (!isControl && !isGraphic) continue;
              const target = !isControl && svgRoot ? svgRoot : el;
              const r = target.getBoundingClientRect();
              if (overlapsBand(r) && r.height <= 80 && r.width <= 96) {
                intervals.push([r.left, r.right]);
              }
            }
          }
        }
      }

      function computeGapsWithMargin(margin) {
        const blocked = intervals
          .map(([l, r]) => [Math.max(rowMinX, Math.floor(l - margin)), Math.min(rowMaxX, Math.ceil(r + margin))])
          .filter(([l, r]) => r > l)
          .sort((a, b) => a[0] - b[0]);

        const merged = [];
        for (const seg of blocked) {
          if (merged.length === 0 || seg[0] > merged[merged.length - 1][1]) {
            merged.push([seg[0], seg[1]]);
          } else if (seg[1] > merged[merged.length - 1][1]) {
            merged[merged.length - 1][1] = seg[1];
          }
        }

        const gaps = [];
        let cursor = rowMinX;
        for (const [bStart, bEnd] of merged) {
          if (bStart > cursor) {
            gaps.push({ start: cursor, end: bStart, width: bStart - cursor });
          }
          if (bEnd > cursor) cursor = bEnd;
        }
        if (rowMaxX > cursor) {
          gaps.push({ start: cursor, end: rowMaxX, width: rowMaxX - cursor });
        }
        return gaps;
      }

      const comfortGaps = computeGapsWithMargin(6).filter((g) => g.width >= 28);
      if (comfortGaps.length > 0) return comfortGaps;
      return computeGapsWithMargin(3).filter((g) => g.width >= 26);
    }

    // Keep the entire panel reachable even in a zoomed or very short host window.
    function placePanel(left, triggerTop, triggerBottom, vw, vh) {
      const above = triggerTop - 8;
      const below = vh - triggerBottom - 8;
      const useAbove = above >= below;
      panel.style.left = Math.max(8, Math.min(left, vw - panelWidth - 8)) + "px";
      panel.style.bottom = useAbove ? (vh - above) + "px" : "auto";
      panel.style.top = useAbove ? "auto" : (vh - below) + "px";
      panel.style.maxHeight = Math.max(0, Math.max(above, below) - 8) + "px";
    }

    function placeCollapsedChip(candidates, anchorBtn, vw, vh) {
      applyLayoutAttr("collapsed");
      toggleBtn.style.maxWidth = "";
      let chosen = candidates[0] || { left: 12, top: vh - 42, useBottom: true, bottom: 10 };
      for (const cand of candidates) {
        const left = Math.max(8, Math.min(vw - 40, Math.round(cand.left)));
        const top = Math.max(8, Math.min(vh - 40, Math.round(cand.top)));
        const hit = findCollidingOfficialElement(left, top, 32, 32, anchorBtn, vw, vh);
        if (!hit) {
          chosen = { ...cand, left, top };
          break;
        }
      }
      const leftPx = Math.max(8, Math.min(vw - 40, Math.round(chosen.left)));
      const topPx = Math.max(8, Math.min(vh - 40, Math.round(chosen.top)));
      toggleBtn.style.left = `${leftPx}px`;
      if (chosen.useBottom) {
        toggleBtn.style.bottom = `${Math.max(8, Math.round(chosen.bottom))}px`;
        toggleBtn.style.top = "auto";
      } else {
        toggleBtn.style.top = `${topPx}px`;
        toggleBtn.style.bottom = "auto";
      }
      toggleBtn.style.right = "auto";

      const top = chosen.useBottom ? vh - Math.max(8, Math.round(chosen.bottom)) - 32 : topPx;
      placePanel(leftPx, top, top + 32, vw, vh);
    }

    function positionLayoutInner() {
      if (destroyed || !host.isConnected) return;
      const vh = window.innerHeight || 720;
      const vw = window.innerWidth || 1024;
      if (typeof adapter.isHidden === "function" && adapter.isHidden(helpers)) {
        applyLayoutAttr("hidden");
        toggleBtn.removeAttribute("data-cca-narrow");
        closePopover();
        return;
      }
      const anchor = typeof adapter.findAnchor === "function" ? adapter.findAnchor(helpers) : null;
      root.setAttribute("data-theme", detectDarkTheme(anchor ? anchor.sidebarEl : null) ? "dark" : "light");

      if (anchor && anchor.rect && anchor.sidebarRect && !anchor.isCollapsedRail && anchor.sidebarRect.width >= 140) {
        if (observedSidebar !== anchor.sidebarEl && typeof ResizeObserver === "function") {
          if (sidebarRo) sidebarRo.disconnect();
          observedSidebar = anchor.sidebarEl;
          if (observedSidebar && sidebarRo) sidebarRo.observe(observedSidebar);
        }

        const triggerH = 28;
        const topPx = Math.max(4, Math.min(vh - triggerH - 4, Math.round(anchor.rect.top + (anchor.rect.height - triggerH) / 2)));
        const bandTop = Math.min(anchor.rect.top, topPx) - 3;
        const bandBottom = Math.max(anchor.rect.bottom, topPx + triggerH) + 3;
        const rowMinX = Math.max(4, Math.ceil(anchor.sidebarRect.left + 6));
        const rowMaxX = Math.min(Math.floor(anchor.sidebarRect.right - 6), vw - 10);

        const gaps = collectRowFreeGaps(anchor, bandTop, bandBottom, rowMinX, rowMaxX, vw, vh)
          .sort((a, b) => (b.width !== a.width ? b.width - a.width : b.end - a.end));
        const bestGap = gaps[0] || null;

        if (bestGap) {
          const fullBtnWidth = measureExpandedWidth();
          const canExpand = bestGap.width >= fullBtnWidth;
          if (canExpand) {
            applyLayoutAttr("expanded");
            toggleBtn.removeAttribute("data-cca-narrow");
            const btnWidth = Math.min(fullBtnWidth, bestGap.width);
            const leftPx = Math.max(bestGap.start, Math.round(bestGap.end - btnWidth));
            toggleBtn.style.maxWidth = `${bestGap.width}px`;
            toggleBtn.style.left = `${leftPx}px`;
          } else {
            applyLayoutAttr("expanded-compact");
            const compactW = bestGap.width >= 28 ? 28 : 26;
            if (compactW < 28) toggleBtn.setAttribute("data-cca-narrow", "1");
            else toggleBtn.removeAttribute("data-cca-narrow");
            const leftPx = Math.max(bestGap.start, Math.round(bestGap.end - compactW));
            toggleBtn.style.maxWidth = "";
            toggleBtn.style.left = `${leftPx}px`;
          }
          toggleBtn.style.top = `${topPx}px`;
          toggleBtn.style.bottom = "auto";
          toggleBtn.style.right = "auto";

          placePanel(Math.round(anchor.sidebarRect.left + 8), Math.min(anchor.rect.top, topPx),
            Math.max(anchor.rect.bottom, topPx + triggerH), vw, vh);
          return;
        }

        // Footer row has no unobstructed gap >= 26px: keep anchored near the sidebar without covering controls.
        toggleBtn.removeAttribute("data-cca-narrow");
        const outsideLeft = anchor.sidebarRect.right + 10;
        placeCollapsedChip(
          [
            { left: outsideLeft, top: vh - 42, useBottom: true, bottom: 10 },
            { left: anchor.sidebarRect.right - 38, top: anchor.rect.top - 38, useBottom: false },
            { left: anchor.sidebarRect.left + 10, top: anchor.rect.top - 38, useBottom: false },
          ],
          anchor.button,
          vw,
          vh
        );
        return;
      }

      toggleBtn.removeAttribute("data-cca-narrow");
      if (anchor && anchor.sidebarRect && (anchor.isCollapsedRail || anchor.sidebarRect.width < 140)) {
        // Collapsed narrow icon rail (e.g. Claude icon rail or Codex 26.1212 left rail).
        const railRight = Math.max(anchor.sidebarRect.right, anchor.rect ? anchor.rect.right : 0);
        const preferred = Array.isArray(anchor.collapsedCandidates) ? anchor.collapsedCandidates : [];
        placeCollapsedChip(
          [
            ...preferred,
            { left: railRight + 10, top: vh - 42, useBottom: true, bottom: 10 },
            { left: 12, top: (anchor.rect ? anchor.rect.top : vh - 42) - 40, useBottom: false },
          ],
          anchor.button,
          vw,
          vh
        );
        return;
      }

      // Universal fallback at bottom-left when sidebar is completely hidden; avoid any bottom-left official control.
      const baseLeft = 12;
      const baseTop = vh - 42;
      const collision = findCollidingOfficialElement(baseLeft, baseTop, 32, 32, null, vw, vh);
      if (collision) {
        placeCollapsedChip(
          [
            { left: collision.right + 10, top: vh - 42, useBottom: true, bottom: 10 },
            { left: baseLeft, top: collision.top - 40, useBottom: false },
          ],
          null,
          vw,
          vh
        );
        return;
      }

      applyLayoutAttr("collapsed");
      toggleBtn.style.maxWidth = "";
      toggleBtn.style.left = "12px";
      toggleBtn.style.bottom = "10px";
      toggleBtn.style.top = "auto";
      toggleBtn.style.right = "auto";

      placePanel(baseLeft, baseTop, baseTop + 32, vw, vh);
    }

    function positionLayout() {
      try {
        positionLayoutInner();
      } catch {}
      if (!destroyed && trackUntil > Date.now() && typeof window.requestAnimationFrame === "function") {
        scheduleLayout();
      }
    }

    function scheduleLayout() {
      if (layoutRaf || destroyed) return;
      if (typeof window.requestAnimationFrame === "function") {
        layoutRaf = window.requestAnimationFrame(() => {
          layoutRaf = 0;
          positionLayout();
        });
      } else {
        positionLayout();
      }
    }

    function trackLayoutWindow(durationMs) {
      if (destroyed) return;
      const target = Date.now() + (durationMs || 450);
      if (target > trackUntil) trackUntil = target;
      scheduleLayout();
    }

    // Feedback must not create a separate action or change the header layout.
    function showFeedback(state, inRecover) {
      const full = [state?.errorText, state?.noteText].filter(Boolean).join("\n");
      slotBadge.title = inRecover ? "" : full;
      recoverBtn.title = inRecover ? full : "";
      feedbackDetail.setAttribute("role", state?.errorText ? "alert" : "status");
      if (feedbackDetail.textContent !== full) feedbackDetail.textContent = full;
      for (const target of [slotBadge, recoverBtn]) {
        if (full && target === (inRecover ? recoverBtn : slotBadge)) target.setAttribute("aria-describedby", feedbackDetail.id);
        else target.removeAttribute("aria-describedby");
      }
    }

    function setMessage(line, text) {
      const message = text || "";
      if (line.textContent !== message) line.textContent = message;
      line.style.display = message ? "block" : "none";
    }

    function setAction(button, label, hint, disabled) {
      button.textContent = label || "";
      button.title = hint || "";
      button.disabled = disabled;
      button.style.display = label ? "" : "none";
    }

    // The brand destination is fixed by the distribution. Never pass a URL from the DOM.
    let hasWebsite = false;
    function bindWebAction(button, id) {
      let opening = false;
      button.addEventListener("click", async (event) => {
        if (!event.isTrusted || opening || button.disabled || typeof adapter.onOpenAction !== "function") return;
        opening = true;
        button.disabled = true;
        try {
          await adapter.onOpenAction(id);
        } finally {
          opening = false;
          button.disabled = button === panelBrand && !hasWebsite;
        }
      });
    }
    bindWebAction(panelBrand, "website");

    let lastThemeAccent = "";
    // The input is isolated from the host page's DOM and never populated
    // from a saved credential. Only an explicit, trusted submit sends a value.
    let editingKey = null;
    let pendingRevision = 0;
    let latestView;
    let keyMessage;
    let keyNoticeTimer;
    const keyPage = document.createElement("div");
    keyPage.className = "key-page";
    const keyTitle = document.createElement("div");
    keyTitle.className = "key-title";
    const keyHeading = document.createElement("strong");
    keyHeading.textContent = "网关配置";
    const getKey = document.createElement("button");
    getKey.type = "button";
    getKey.textContent = "获取密钥 ↗";
    const editModels = document.createElement("button");
    editModels.type = "button";
    editModels.className = "edit-models";
    editModels.textContent = "修改配置";
    const groups = document.createElement("button");
    groups.type = "button";
    groups.className = "edit-models";
    groups.textContent = "分组";
    groups.hidden = true;
    keyTitle.append(keyHeading, editModels, groups, getKey);
    const effect = document.createElement("div");
    effect.className = "key-effect";
    const field = document.createElement("span");
    field.className = "key-field";
    const privateRoot = field.attachShadow({ mode: "closed" });
    const input = document.createElement("input");
    input.type = "password";
    input.autocomplete = "off";
    input.spellcheck = false;
    input.setAttribute("aria-label", "API 密钥");
    input.setAttribute("autocapitalize", "none");
    input.style.cssText = "box-sizing:border-box;width:100%;height:31px;min-width:0;padding:0 8px;border:0;outline:none;background:transparent;color:inherit;font:inherit;";
    privateRoot.append(input);
    const tip = document.createElement("div");
    tip.className = "key-tip";
    tip.setAttribute("role", "status");
    const keyFooter = document.createElement("div");
    keyFooter.className = "actions";
    const submit = document.createElement("button");
    submit.type = "button";
    submit.className = "pill primary";
    const back = document.createElement("button");
    back.type = "button";
    back.className = "pill compact";
    back.textContent = "取消";
    keyFooter.append(submit, back);
    keyPage.append(keyTitle, effect, field, tip, keyFooter);
    const groupSelect = document.createElement("select");
    groupSelect.setAttribute("aria-label","选择密钥分组");
    groupSelect.style.cssText = "width:100%;height:26px;font:inherit;color:inherit;background:var(--cca-subtle);border:1px solid var(--cca-border);border-radius:5px;";
    const launchModel = document.createElement("select");
    launchModel.style.cssText = groupSelect.style.cssText;
    launchModel.setAttribute("aria-label","下次启动模型");
    launchModel.hidden = true;
    keyPage.insertBefore(launchModel,field);
    function refreshGroups(edit) {
      groupSelect.replaceChildren();
      launchModel.replaceChildren();
      if (edit.groups.choices?.length) {
        if (Number.isInteger(edit.groups.activeGroup) && edit.groups.choices.some(r=>r.index!==edit.groups.activeGroup)) {
          const now = document.createElement("option");
          now.value = "-2";
          now.textContent = "切换当前会话 · 跨密钥";
          groupSelect.append(now);
        }
        const option = document.createElement("option");
        option.value = "-1";
        option.textContent = "下次启动模型 · 自动匹配密钥";
        groupSelect.append(option);
        for (const choice of [{id:""},...edit.groups.choices]) {
          const model = document.createElement("option");
          model.value = choice.id;
          model.textContent = choice.id ? (choice.index ? "分组 "+choice.index : "主密钥")+" · "+choice.id : "沿用网关默认模型";
          launchModel.append(model);
        }
        launchModel.value = edit.groups.preferred || "";
      }
      ["添加附加密钥",...edit.groups.groups].forEach((name,i)=>{
        const option = document.createElement("option");
        option.value = String(i);
        option.textContent = name;
        groupSelect.append(option);
      });
      groupSelect.value = edit.groups.choices?.length && edit.groups.groups.length ? "-1" : "0";
      edit.confirmRemoval = false;
    }
    groups.addEventListener("click", event => {
      const edit = editingKey;
      if (!event.isTrusted || !edit?.groups || edit.saving || edit.groupPage || input.value || edit.modelChanged) return;
      edit.groupPage = true;
      edit.primaryError = edit.error;
      edit.error = "";
      refreshGroups(edit);
      updateKeyPage();
      if (groupSelect.value === "-1") launchModel.focus();
      else input.focus();
    });
    groupSelect.addEventListener("change", () => {
      if (!editingKey?.groupPage) return;
      if (groupSelect.value==="-2") launchModel.value="";
      else launchModel.value=editingKey.groups.preferred || "";
      input.value = "";
      editingKey.confirmRemoval = false;
      editingKey.error = "";
      updateKeyPage();
    });
    launchModel.addEventListener("change", () => {
      if (!editingKey?.groupPage) return;
      editingKey.error = "";
      updateKeyPage();
    });
    async function saveGroup(edit) {
      if (edit.saving || submit.disabled || edit.mode !== keyMode(latestView)) return;
      const index = Number(groupSelect.value)-1;
      if (index >= 0 && !edit.confirmRemoval) {
        edit.confirmRemoval = true;
        updateKeyPage();
        return;
      }
      edit.saving = true;
      updateKeyPage();
      let result;
      try {
        result = await adapter.onGroups({revision:edit.groups.revision,
          ...(index === -3 ? {op:"switch",model:launchModel.value}
            : index === -2 ? {op:"select",model:launchModel.value}
            : index < 0 ? {op:"add",key:input.value} : {op:"remove",index})});
      } catch {}
      input.value = "";
      if (editingKey !== edit) return;
      edit.saving = false;
      if (result?.changed) {
        edit.groups = result;
        refreshGroups(edit);
        edit.error = "";
      } else edit.error = result?.error || "请重新打开设置。";
      updateKeyPage();
    }
    const modelForm = document.createElement("div");
    modelForm.className = "model-form";
    const modelFooter = document.createElement("div");
    modelFooter.className = "model-footer actions";
    const modelHint = document.createElement("small");
    const saveModels = document.createElement("button");
    saveModels.type = "button";
    saveModels.className = "pill";
    const cancelModels = document.createElement("button");
    cancelModels.type = "button";
    cancelModels.className = "pill";
    cancelModels.textContent = "取消";
    modelFooter.append(modelHint, saveModels, cancelModels);
    keyPage.append(modelForm, modelFooter);
    function validateModels() {
      const edit = editingKey;
      if (!edit?.models || !keyPage.classList.contains("models")) return null;
      if (edit.loading || edit.listError) {
        saveModels.disabled = edit.loading || edit.listError !== "retry";
        saveModels.textContent = edit.loading ? "读取中…" : edit.listError === "retry" ? "重试" : "保存";
        modelHint.textContent = "";
        cancelModels.disabled = false;
        return null;
      }
      const values = {};
      let valid = true;
      for (const item of modelForm.querySelectorAll("input,select")) {
        item.disabled = edit.saving;
        const value = item.value.trim();
        const ok = (!value && item.name !== "model") ||
          (/^[a-zA-Z0-9._:/+@\[\]-]{1,256}$/.test(value) && !value.startsWith("sk-") &&
            (!edit.picker || edit.available.includes(value)));
        item.setAttribute("aria-invalid", String(!ok));
        if (!ok) valid = false;
        values[item.name] = value;
      }
      const changed = Object.keys(values).some(k => values[k] !== (edit.original[k] || ""));
      saveModels.textContent = edit.saving ? "保存中…" : "保存";
      cancelModels.disabled = edit.saving;
      saveModels.disabled = !valid || !edit.ticket || edit.saving || latestView.routeChecking || (!changed && !input.value);
      modelHint.textContent = edit.saving ? "" : !valid ? (edit.picker ? "请重选模型" : "请检查模型 ID") : input.value ? "同时保存密钥"
        : adapter.keyClient === "claude" ? "留空沿用默认" : "";
      return saveModels.disabled ? null : { values, changed };
    }
    function closeModels() {
      if (editingKey) editingKey.lookup = null;
      keyPage.classList.remove("models");
      modelForm.replaceChildren();
      editModels.focus({ preventScroll: true });
    }
    editModels.addEventListener("click", event => {
      const edit = editingKey;
      if (!event.isTrusted || !edit?.models || editModels.disabled || keyPage.classList.contains("models")) return;
      if (edit.picker && !input.value && (edit.mode === "setup" || edit.requireKey)) {
        edit.error = "请先填写密钥，再选择模型。";
        updateKeyPage();
        input.focus({ preventScroll:true });
        return;
      }
      void openModels(edit);
    });
    async function openModels(edit) {
      keyPage.classList.add("models");
      modelForm.replaceChildren();
      if (edit.picker) {
        const lookup = edit.lookup = {};
        edit.loading = true;
        edit.listError = "";
        modelForm.textContent = "正在获取可用模型…";
        validateModels();
        let result;
        try { result = await adapter.onEditKey(edit.mode, {ticket:edit.ticket, op:"models", key:input.value}); } catch {}
        if (destroyed || edit !== editingKey || edit.lookup !== lookup) return;
        edit.loading = false;
        if (!Array.isArray(result) || !result.length) {
          edit.listError = "retry";
          modelForm.textContent = result === "denied" ? "无分组权限，请返回更换密钥。" :
            result === "invalid" ? "密钥无效，请返回更换密钥。" :
            result === "privacy-blocked" ? "请先关闭隐私遮罩，再读取模型列表。" :
            result === "changed" ? "配置已变化，请重新打开设置。" : "未获取到可用模型，请重试。";
          validateModels();
          return;
        }
        edit.available = result;
        modelForm.replaceChildren();
      }
      const fields = [["model","默认模型"]];
      if (adapter.keyClient === "claude") {
        fields.push(["sonnet","Sonnet"], ["opus","Opus"], ["haiku","Haiku"], ["subagent","子代理"]);
      } else {
        const title = document.createElement("strong");
        title.textContent = "模型配置";
        modelForm.append(title);
      }
      for (const [name, caption] of fields) {
        const label = document.createElement("label");
        const text = document.createElement("span");
        text.textContent = caption;
        const item = document.createElement(edit.picker ? "select" : "input");
        if (edit.picker) {
          const value = edit.models[name] || "";
          const add = (id, title, disabled = false) => {
            const option = document.createElement("option");
            option.value = id;
            option.textContent = title;
            option.disabled = disabled;
            item.append(option);
          };
          if (name !== "model") add("", "沿用默认模型");
          if ((value || name === "model") && !edit.available.includes(value)) {
            add(value, value ? "不可用 · " + value : "请选择模型", true);
          }
          for (const id of edit.available) add(id, id);
        } else item.type = "text";
        item.name = name;
        item.autocomplete = "off";
        item.spellcheck = false;
        item.placeholder = name === "model" ? "填写模型 ID" : "沿用默认模型";
        item.value = edit.models[name] || "";
        if (edit.picker) {
          const showSelection = () => { item.title = item.selectedOptions[0]?.textContent || ""; };
          showSelection();
          item.addEventListener("change", showSelection);
        }
        label.append(text, item);
        modelForm.append(label);
      }
      validateModels();
      modelForm.querySelector("input,select").focus({ preventScroll: true });
    }
    modelForm.addEventListener("input", validateModels);
    modelForm.addEventListener("change", validateModels);
    for (const name of ["keydown","keyup","keypress","beforeinput","input","paste","drop"]) {
      modelForm.addEventListener(name, event => event.stopPropagation());
    }
    cancelModels.addEventListener("click", event => { if (event.isTrusted && !cancelModels.disabled) closeModels(); });
    saveModels.addEventListener("click", event => {
      if (!event.isTrusted || !popoverOpen || !editingKey || keyMode(latestView) !== editingKey.mode) return;
      if (editingKey.listError === "retry" && !editingKey.loading) return void openModels(editingKey);
      const models = validateModels();
      if (!models) return;
      editingKey.models = models.values;
      editingKey.modelChanged = models.changed;
      editingKey.error = "";
      updateKeyPage();
      if (submit.disabled) {
        closeModels();
        if (!input.value) editingKey.error = "请填写 API 密钥，模型尚未保存。";
        updateKeyPage();
        input.focus({ preventScroll: true });
        return;
      }
      void saveKey(true);
    });

    function keyMode(state) {
      if (!state?.canEditKey || state.busy || state.confirmPending || state.recoverPending) return null;
      if (state.activeSlot === "official") {
        if (state.gatewayState === "unconfigured") return "setup";
        if (state.gatewayState === "standby") return "standby";
      }
      return state.activeSlot === "provider" && ["active", "invalid"].includes(state.gatewayState)
        ? "replace" : null;
    }
    function updateKeyPage() {
      const edit = editingKey;
      if (edit.review) return;
      groups.hidden = !edit.groups || !!edit.groupPage;
      groups.disabled = edit.saving || !!input.value || !!edit.modelChanged;
      editModels.hidden = !!edit.groupPage;
      keyHeading.textContent = edit.groupPage ? "密钥分组" : "网关配置";
      const live = groupSelect.value==="-2";
      const selecting = !!edit.groupPage && (live || groupSelect.value === "-1");
      launchModel.hidden = !selecting;
      field.style.display = selecting ? "none" : "";
      if (edit.groupPage) {
        const remove = Number(groupSelect.value)>0;
        effect.replaceChildren(groupSelect);
        groupSelect.disabled = back.disabled = getKey.disabled = edit.saving;
        if (selecting) {
          launchModel.disabled = edit.saving;
          const choice = edit.groups.choices.find(row=>row.id===launchModel.value);
          launchModel.setAttribute("aria-label",live ? "切换当前会话模型" : "下次启动模型");
          for (const option of launchModel.options) {
            if (!option.value) option.textContent=live ? "选择其他分组的模型" : "沿用网关默认模型";
            option.hidden=live && !!option.value && edit.groups.choices.some(row=>row.id===option.value && row.index===edit.groups.activeGroup);
          }
          const info = [choice?.context && choice.context.toLocaleString()+" tokens",choice?.efforts?.join("/")].filter(Boolean).join(" · ");
          launchModel.title = info;
          tip.textContent = edit.error || (!choice && edit.groups.notice) || (live ? "重启语言服务并更新默认模型。" : edit.groups.switched ? "已切换并恢复原会话。" : edit.groups.changed && launchModel.value===edit.groups.preferred
            ? "已保存，重启后生效。" : info || "重启后自动匹配密钥。");
          tip.classList.toggle("error",Boolean(edit.error));
          submit.disabled = edit.saving || (live ? !choice || choice.index===edit.groups.activeGroup : launchModel.value===edit.groups.preferred);
          submit.textContent = edit.saving ? "处理中…" : live ? "确认切换" : "保存";
          back.textContent = "返回";
          return;
        }
        input.disabled = edit.saving || remove;
        input.placeholder = remove ? "仅移除所选附加密钥" : "粘贴附加密钥";
        submit.disabled = edit.saving || (!remove && !/^[!-~]{1,2048}$/.test(input.value));
        submit.textContent = edit.saving ? "处理中…" : remove ? edit.confirmRemoval ? "确认移除" : "移除分组" : "验证并添加";
        back.textContent = "返回";
        tip.textContent = edit.error || (edit.groups.changed ? "已保存，重启后生效。" : edit.groups.notice || "同名模型优先使用主密钥。");
        tip.classList.toggle("error",Boolean(edit.error));
        return;
      }
      back.textContent = "取消";
      const setup = edit.mode === "setup";
      const saving = edit.saving;
      const ready = Boolean(edit.ticket) && !saving;
      const reuse = edit.modelChanged && !setup && !edit.requireKey && !input.value;
      const valid = reuse || /^[!-~]{1,2048}$/.test(input.value);
      const invalid = input.value && !valid;
      input.disabled = !ready;
      input.placeholder = saving ? "••••••••••••" : !ready ? (edit.error ? "暂时无法编辑" : "正在读取配置…") : edit.error ? "请重新粘贴密钥"
        : reuse ? "留空沿用已保存的密钥" : setup ? "粘贴 API 密钥" : "粘贴新的 API 密钥";
      editModels.disabled = !ready || !edit.models;
      editModels.title = edit.models ? "修改模型配置" : "模型配置不可用或已被隐私模式隐藏";
      submit.textContent = saving ? "验证中…" : edit.keep ? "仍保留原模型并保存" : setup || edit.modelChanged || edit.mode === "replace" ? "验证并保存" : "验证并更换";
      submit.classList.toggle("switching", saving);
      submit.disabled = !ready || !valid || Boolean(latestView.routeChecking);
      submit.setAttribute("aria-busy", String(saving));
      back.disabled = saving;
      getKey.disabled = saving;
      getKey.hidden = !latestView.actions?.some(a => a.id === "keys");
      const error = invalid ? "请输入完整密钥，不要包含空格。" : edit.error;
      tip.textContent = error || (saving ? "请勿关闭客户端。" : !ready ? "正在读取网关配置…"
        : edit.modelChanged ? "模型已修改，验证后保存。" : edit.mode === "replace" ? "保存后可手动应用，或重启生效。" : setup ? "验证通过后才会保存。" : "验证通过后才会替换原密钥。");
      tip.classList.toggle("error", Boolean(error));
      field.classList.toggle("error", Boolean(error && ready));
      input.setAttribute("aria-invalid", String(Boolean(error && ready)));
      if (keyPage.classList.contains("models")) validateModels();
    }
    function leaveKeyPage(focus) {
      input.value = "";
      keyPage.classList.remove("review", "models");
      modelForm.replaceChildren();
      editingKey = null;
      render(latestView);
      if (focus && popoverOpen) settings.focus({ preventScroll: true });
    }
    function cancelEdit() {
      if (editingKey && !editingKey.saving) leaveKeyPage(true);
    }
    const reviewForm = document.createElement("div");
    reviewForm.className = "review-form";
    keyPage.append(reviewForm);
    pendingButton.addEventListener("click", async event => {
      const mode = keyMode(latestView);
      if (!event.isTrusted || !popoverOpen || !mode || editingKey || pendingButton.hidden) return;
      const edit = editingKey = {mode, review:true, saving:false};
      keyPage.classList.add("review");
      const title = document.createElement("div");
      title.className = "key-title";
      const heading = document.createElement("strong");
      heading.textContent = "应用新配置？";
      const discard = document.createElement("button");
      discard.textContent = "撤销修改";
      discard.disabled = true;
      title.append(heading, discard);
      const summary = document.createElement("div");
      summary.className = "review-values";
      const message = document.createElement("div");
      message.className = "key-effect";
      message.textContent = "正在核对配置…";
      const footer = document.createElement("div");
      footer.className = "actions";
      const apply = document.createElement("button");
      apply.className = "pill primary";
      apply.textContent = "立即应用";
      apply.disabled = true;
      const later = document.createElement("button");
      later.className = "pill";
      later.textContent = "稍后";
      later.addEventListener("click", e => { if (e.isTrusted) cancelEdit(); });
      footer.append(apply, later);
      reviewForm.replaceChildren(title, summary, message, footer);
      render(latestView);
      later.focus({ preventScroll:true });
      let info;
      try { info = await adapter.onEditKey(mode,{op:"review"}); } catch {}
      if (destroyed || editingKey !== edit) return;
      if (!info?.ticket) { message.textContent = "配置已变化，请重新打开面板。"; return; }
      if (info.current && info.next) {
        for (const [label, value] of [["当前模型",info.current],["待用模型",info.next]]) {
          const row = document.createElement("div");
          row.textContent = label;
          const text = document.createElement("span");
          text.textContent = text.title = value;
          row.append(text);
          summary.append(row);
        }
      }
      const stale = info.changed || mode !== "replace";
      discard.disabled = false;
      apply.disabled = stale;
      message.textContent = stale ? "线路或配置已变化，请撤销后重新设置。" :
        (info.keyChanged ? "同时更换密钥。" : "") +
        (adapter.keyClient === "claude" ? "将重启 Claude，请先结束对话并保存草稿。"
        : adapter.keyClient === "antigravity" ? "将重启语言服务，请先结束对话。"
        : "请先结束对话，应用后请新建对话。");
      async function commit(e, op) {
        if (!e.isTrusted || !popoverOpen || editingKey !== edit || edit.saving || e.currentTarget.disabled ||
            latestView.routeChecking || keyMode(latestView)!==mode) return;
        edit.saving = apply.disabled = discard.disabled = later.disabled = true;
        message.textContent = op === "apply" ? "正在应用…" : "正在撤销…";
        let result;
        try { result = await adapter.onEditKey(mode,{op,ticket:info.ticket}); } catch {}
        if (destroyed || editingKey !== edit) return;
        edit.saving = false;
        later.disabled = false;
        if (!["discarded","replaced","reload"].includes(result)) {
          message.textContent = "未能应用更改，请返回后重新核对。";
          if (!popoverOpen) leaveKeyPage(false);
          return;
        }
        pendingRevision++;
        pendingButton.hidden = true;
        if (result === "reload") keyMessage = {errorText:"配置已写入，请重启客户端并核对线路"};
        leaveKeyPage(true);
        if (result !== "discarded") try { await adapter.onRefresh(); } catch {}
      }
      apply.addEventListener("click", e => void commit(e,"apply"));
      discard.addEventListener("click", e => void commit(e,"discard"));
    });
    settings.addEventListener("click", async event => {
      const mode = keyMode(latestView);
      if (!event.isTrusted || !popoverOpen || !mode || settings.disabled || editingKey || refreshingLocal) return;
      const edit = editingKey = { mode, saving: false };
      keyMessage = null;
      notice.hidden = true;
      input.value = "";
      keyPage.classList.remove("models");
      modelForm.replaceChildren();
      effect.textContent = "仅修改当前客户端，接口地址已锁定。\n" +
        (mode !== "replace" ? "保存后仍使用官方订阅。"
        : "保存不会打断当前对话。");
      render(latestView);
      panel.scrollTop = 0;
      let info;
      if (mode === "replace" && adapter.onGroups) {
        adapter.onGroups({op:"status"}).then(result => {
          if (edit === editingKey && Array.isArray(result?.groups)) {
            edit.groups = result;
            updateKeyPage();
          }
        }).catch(()=>{});
      }
      try { info = await adapter.onEditKey(mode); } catch {}
      if (destroyed || editingKey !== edit) return;
      if (typeof info?.ticket === "string") {
        edit.ticket = info.ticket;
        edit.original = edit.models = info.models;
        edit.picker = info.picker === true;
      }
      else edit.error = info === "changed" ? "线路与配置不一致，请刷新线路。"
        : info === "conflict" ? "无法确定要修改的网关，请核对配置。"
        : "暂时无法读取配置，请返回后重试。";
      updateKeyPage();
      if (edit.ticket) input.focus({ preventScroll: true });
    });
    getKey.addEventListener("click", event => {
      if (event.isTrusted && !getKey.disabled && editingKey && !getKey.hidden) void adapter.onOpenAction?.("keys");
    });
    back.addEventListener("click", event => {
      if (!event.isTrusted) return;
      if (!editingKey?.groupPage) return cancelEdit();
      input.value = "";
      editingKey.groupPage = false;
      editingKey.error = editingKey.primaryError;
      effect.textContent = "仅修改当前客户端，接口地址已锁定。\n保存不会打断当前对话。";
      updateKeyPage();
    });
    input.addEventListener("input", () => {
      if (!editingKey || editingKey.saving) return;
      editingKey.error = "";
      editingKey.keep = false;
      updateKeyPage();
    });
    for (const name of ["keydown", "keyup", "keypress", "beforeinput", "input", "paste", "drop"]) {
      input.addEventListener(name, event => event.stopPropagation());
    }
    input.addEventListener("keydown", event => {
      if (event.isTrusted && event.key === "Enter" && !event.isComposing) {
        event.preventDefault();
        void saveKey();
      }
    });
    submit.addEventListener("click", event => { if (event.isTrusted) void saveKey(); });
    async function saveKey(fromModels = false) {
      const edit = editingKey;
      if (edit?.groupPage) return saveGroup(edit);
      if (!edit || edit.review || edit.saving || !edit.ticket || submit.disabled || keyPage.classList.contains("models") !== fromModels || keyMode(latestView) !== edit.mode) return;
      edit.error = "";
      edit.saving = true;
      const replacingKey = input.value !== "";
      let result;
      try {
        const pending = adapter.onEditKey(edit.mode, { ticket: edit.ticket, key: input.value,
          ...(edit.keep && !edit.modelChanged ? {keep:true} : {}),
          ...(edit.modelChanged ? { models: edit.models } : {}) });
        if (!edit.picker) input.value = "";
        updateKeyPage();
        result = await pending;
      } catch {}
      if (destroyed || edit !== editingKey) return;
      edit.saving = false;
      if (result === "not-listed") {
        if (replacingKey) edit.requireKey = true;
        if (fromModels) closeModels();
        edit.keep = !edit.modelChanged && Boolean(input.value);
        edit.error = edit.keep ? "原模型不可用，请修改配置或确认保留。" : "模型列表已变化，请重新选择。";
        updateKeyPage();
        if (!popoverOpen) leaveKeyPage(false);
        else editModels.focus({preventScroll:true});
        return;
      }
      input.value = "";
      if (result === "deferred") {
        pendingRevision++;
        pendingButton.hidden = false;
        leaveKeyPage(true);
        return;
      }
      if (!["saved","replaced","reload"].includes(result)) {
        if (fromModels) closeModels();
        if (result === "invalid" || replacingKey) edit.requireKey = true;
        edit.error = result === "privacy-blocked" ? "请先关闭隐私遮罩，再修改模型。"
          : result === "invalid-model" ? "请核对模型名称。"
          : result === "invalid" ? "密钥无效，请重新输入。"
          : result === "denied" ? "无分组权限，请核对分组或更换密钥。"
          : result === "unverified" ? (replacingKey ? "暂时无法验证，请重新输入密钥后稍后重试。" : "暂时无法验证，请稍后重试。")
          : result === "changed" ? "配置已变化，请返回并刷新。" : "未能确认结果，请返回并刷新。";
        if (!["invalid", "denied", "unverified", "invalid-model", "privacy-blocked"].includes(result)) edit.ticket = null;
        updateKeyPage();
        if (!popoverOpen) leaveKeyPage(false);
        else if (edit.ticket) input.focus({ preventScroll: true });
        return;
      }
      if (result === "reload") keyMessage = { errorText: "配置已保存，请重启客户端并核对线路" };
      else {
        notice.textContent = result === "saved" || edit.modelChanged ? "已保存" : "已更换";
        notice.hidden = false;
        clearTimeout(keyNoticeTimer);
        keyNoticeTimer = setTimeout(() => { notice.hidden = true; }, 2200);
      }
      leaveKeyPage(true);
      try { await adapter.onRefresh(); } catch {}
    }
    function render(state) {
      if (destroyed || !state) return;
      latestView = state;
      const actions = Array.isArray(state.actions) ? state.actions : [];
      const list = actions.filter(item => item.id !== "website" && item.id !== "homepage");
      hasWebsite = actions.some(item => item.id === "website") && typeof adapter.onOpenAction === "function";
      if (editingKey && !editingKey.saving && !state.routeChecking && keyMode(state) !== editingKey.mode) {
        input.value = "";
        editingKey = null;
        keyMessage = { errorText: "线路已变化，请重新打开设置" };
      }
      panel.classList.toggle("editing", Boolean(editingKey));
      if (editingKey) {
        if (!keyPage.isConnected) panel.append(keyPage);
        updateKeyPage();
      } else keyPage.remove();
      const busy = Boolean(editingKey || state.busy);
      const switching = Boolean(busy && state.switchHint);
      const inConfirm = !switching && Boolean(state.confirmPending);
      const inRecover = !switching && !inConfirm && Boolean(state.recoverPending);
      // Route updates and saved balance replies can arrive in either order.
      // A known broken credential always wins, including in compact menus.
      const brokenKey = state.gatewayState === "invalid" || ccaPortalBrokenKey(state.keyStatus);
      const showBalance = state.showBalance && !brokenKey;
      // All three clients use the same full menu height. A pending snapshot
      // may omit the links, so preserve the previous size until it resolves.
      if (list.length || (!busy && !inConfirm && !inRecover && state.activeSlot !== "unknown")) {
        panel.style.height = editingKey || list.length >= 3 ? "233px" : "";
      }
      panel.classList.toggle("with-extra-row", Boolean(panel.style.height && !editingKey && !inConfirm &&
        (state.secondaryActionLabel || (!brokenKey && state.separateBalance))));
      const brand = state.brandName || "CCA";
      const slot = state.activeSlot === "provider" || state.activeSlot === "official" ? state.activeSlot : "unknown";
      const gatewayState =
        slot === "unknown" || state.gatewayState === "unknown" ? "unknown" :
        slot === "provider" && state.gatewayState === "invalid" ? "invalid" :
        state.gatewayState === "active" || state.gatewayState === "standby" || state.gatewayState === "unconfigured"
          ? state.gatewayState
          : (slot === "provider" ? "active" : "unconfigured");
      const badgeText = ccaPortalBadge(gatewayState);
      const routeDisplay = state.routeText || (slot === "provider" ? `${brand} 网关` : slot === "official" ? "官方订阅" : "—");

      if (state.themeAccent && state.themeAccent !== lastThemeAccent) {
        lastThemeAccent = state.themeAccent;
        host.style.setProperty("--cca-accent", state.themeAccent);
      }
      if (state.badgeIconDataUrl) {
        triggerIcon.src = state.badgeIconDataUrl;
        triggerIcon.classList.add("visible");
        triggerGlyph.classList.add("hidden");
        panelIcon.src = state.badgeIconDataUrl;
        panelIcon.classList.add("visible");
        panelGlyph.classList.add("hidden");
      } else {
        triggerIcon.classList.remove("visible");
        triggerGlyph.classList.remove("hidden");
        triggerGlyph.textContent = brand.slice(0, 1).toUpperCase();
        panelIcon.classList.remove("visible");
        panelGlyph.classList.remove("hidden");
        panelGlyph.textContent = brand.slice(0, 1).toUpperCase();
      }

      // Only display explicitly supplied, unmasked account fields. Never infer usage
      // from remaining credit or the current key's group from a profile nickname.
      const canDisplay = !brokenKey && slot === "provider" && gatewayState === "active" && state.amountMasked === false;
      // Saved account credit is independent of the route. Never use this
      // exception to reveal the route's usage or key group.
      const savedBalance = showBalance && state.savedBalance === true && state.amountMasked === false;
      const updated = Number.isFinite(state.balanceUpdatedAt) && state.balanceUpdatedAt > 0
        ? "上次更新 " + new Date(state.balanceUpdatedAt).toLocaleTimeString("zh-CN", { hour12: false }) : "";
      // Legacy display strings can describe tokens or other periods, not just daily spend.
      const usage = typeof state.usageDisplay === "string" ? state.usageDisplay.trim() : "";
      const today = /^今日(?:消耗)?[ ：:]*([¥￥] *\d+(?:,\d{3})*(?:\.\d+)?)$/.exec(usage);
      const keyName = typeof state.keyName === "string" ? state.keyName.trim() : "";
      const details = new Map([
        ["balance", [showBalance && !state.separateBalance && state.remainingText,
          "充值", "剩余额度"]],
        ["usage", today ? [today[1], "记录", "今日消耗"] : [usage, "记录", "用量"]],
        ["keys", keyName ? [keyName, "密钥", "密钥名称"] : [state.groupName, "密钥", "密钥分组"]],
      ]);
      triggerLabel.textContent = switching ? "切换中" : brand;
      toggleBtn.classList.toggle("switching", switching);
      panel.classList.toggle("switching", switching);
      panelBrandText.textContent = brand;
      panelBrand.disabled = !hasWebsite;
      panelBrand.title = hasWebsite ? `打开 ${brand} 官网` : "";
      panelBrand.setAttribute("aria-label", panelBrand.title || brand);
      slotBadge.textContent = badgeText;
      settings.hidden = typeof adapter.onEditKey !== "function" || inConfirm || inRecover || switching;
      settings.disabled = !keyMode(state) || busy || refreshingLocal;
      pendingButton.disabled = settings.disabled;
      settings.title = settings.disabled ? "暂时无法修改配置" : "设置密钥和模型";
      slotBadge.setAttribute("aria-label", badgeText);
      showFeedback(inConfirm || switching ? null : (state.errorText ? state : keyMessage || state), inRecover);
      slotBadge.setAttribute("data-slot", slot);
      slotBadge.setAttribute("data-state", gatewayState);
      routeLabel.textContent = state.routeLabel || "当前线路";
      routeText.textContent = routeDisplay;
      routeText.title = routeDisplay;
      triggerDot.setAttribute("data-slot", slot);
      triggerDot.setAttribute("data-state", gatewayState);
      triggerDot.setAttribute("data-status", slot === "provider" ? state.keyStatus || "" : "");
      toggleBtn.setAttribute(`data-${attrPrefix}-slot`, slot);
      toggleBtn.setAttribute(`data-${attrPrefix}-state`, gatewayState);
      toggleBtn.title = switching ? `${brand} · ${state.switchHint}` : `${brand} · ${badgeText}（${routeDisplay}）`;
      toggleBtn.setAttribute("aria-label", brand + "（" + badgeText + "）");

      const previousFocus = shadow.activeElement;
      const actionAttr = `data-${attrPrefix}-action`;
      const focusedAction = previousFocus?.getAttribute(actionAttr);
      const inlineBalance = list.some(item => item.id === "balance") && !state.separateBalance;
      if (showBalance && !inlineBalance) {
        if (revealBtn.parentNode !== balanceRow) balanceRow.appendChild(revealBtn);
        balanceText.textContent = state.balanceText || "剩余额度：****";
        balanceText.title = updated;
        if (state.canToggleMask) {
          revealBtn.textContent = state.amountMasked ? "显示" : "隐藏";
          revealBtn.style.display = "";
        } else {
          revealBtn.style.display = "none";
        }
        balanceRow.style.display = "";
      } else {
        balanceText.textContent = "";
        balanceText.title = "";
        balanceRow.style.display = "none";
      }

      linksBox.textContent = "";
      if (list.length > 0) {
        for (const item of list) {
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "link-btn";
          btn.setAttribute(actionAttr, item.id);
          const lbl = document.createElement("span");
          const isBalance = inlineBalance && item.id === "balance";
          const [value, caption, description] = details.get(item.id) || [];
          const text = (canDisplay || (isBalance && savedBalance)) && typeof value === "string" ? value.trim() : "";
          if (text && text.length <= 100 && !/[\x00-\x1f\x7f\u202a-\u202e\u2066-\u2069]|sk-|bearer\s|:\/\//i.test(text)) {
            const field = document.createElement("span");
            field.className = "link-field";
            field.textContent = description + "：";
            lbl.className = "link-amount";
            lbl.textContent = text;
            field.appendChild(lbl);
            lbl.title = description + "：" + text;
            const suffix = document.createElement("span");
            suffix.className = "link-caption";
            suffix.textContent = caption;
            btn.setAttribute("aria-label", description + " " + text + "，" + caption);
            if (isBalance && updated) {
              lbl.title = btn.title = lbl.title + " · " + updated;
              btn.setAttribute("aria-label", btn.getAttribute("aria-label") + "，" + updated);
            }
            btn.append(field, suffix);
          } else {
            lbl.textContent = item.label;
            btn.appendChild(lbl);
          }
          const arrow = document.createElement("span");
          arrow.className = "link-arrow";
          arrow.setAttribute("aria-hidden", "true");
          arrow.textContent = "↗";
          btn.appendChild(arrow);
          bindWebAction(btn, item.id);
          if (isBalance && slot === "provider" && showBalance && state.canToggleMask) {
            const group = document.createElement("div");
            group.className = "balance-action";
            revealBtn.textContent = state.amountMasked ? "显示" : "隐藏";
            revealBtn.style.display = "";
            group.append(btn, revealBtn);
            linksBox.appendChild(group);
          } else {
            linksBox.appendChild(btn);
          }
        }
        linksBox.style.display = "";
      } else {
        linksBox.style.display = "none";
      }

      if (popoverOpen && (focusedAction || previousFocus === revealBtn)) {
        const next = focusedAction
          ? Array.from(linksBox.querySelectorAll("button")).find(btn => btn.getAttribute(actionAttr) === focusedAction)
          : revealBtn;
        (next?.isConnected && next.style.display !== "none" ? next : panel).focus({ preventScroll: true });
      }

      setMessage(noteLine, state.noteText);
      setMessage(errorLine, state.errorText);

      adapterBusy = busy;
      const canSwitch = state.allowSwitch ?? (slot === "provider" || gatewayState === "standby");

      const hasConversationMenu = inConfirm && Boolean(state.confirmAlternatives);
      const hasSubActions = !inRecover && (!inConfirm || hasConversationMenu) &&
        Boolean(state.secondaryActionLabel || state.tertiaryActionLabel);
      if (hasConversationMenu !== conversationToggle.isConnected) {
        expandConversation(false);
        if (hasConversationMenu) choiceTitle.replaceChildren(conversationToggle);
      }
      setAction(secondaryBtn, state.secondaryActionLabel, state.secondaryActionHint, busy);
      setAction(tertiaryBtn, state.tertiaryActionLabel, state.tertiaryActionHint, busy);
      secondaryBtn.classList.toggle("highlight", Boolean(state.secondaryActionHighlight));
      subActionsBar.style.display = hasSubActions && (!hasConversationMenu ||
        conversationToggle.getAttribute("aria-expanded") === "true") ? "flex" : "none";

      const hasChoices = inConfirm && Boolean(state.confirmSecondaryLabel);
      panel.classList.toggle("confirming", inConfirm);
      actionsBar.classList.toggle("choices", hasChoices);
      choiceTitle.style.display = inConfirm ? "" : "none";
      const title = inConfirm ? (hasChoices ? "如何处理旧会话？" : "确认切换线路？") : "";
      if (hasConversationMenu) choiceLabel.textContent = title;
      else choiceTitle.textContent = title;
      setAction(confirmBtn, inConfirm && (state.confirmLabel || "确认切换"), state.confirmHint, busy);
      setAction(confirmSecondaryBtn, hasChoices && state.confirmSecondaryLabel, state.confirmSecondaryHint, busy);
      cancelBtn.style.display = inConfirm ? "" : "none";
      cancelBtn.disabled = busy;
      recoverBtn.style.display = inRecover ? "" : "none";
      recoverBtn.disabled = busy;
      switchBtn.style.display = !inConfirm && !inRecover ? "" : "none";
      switchBtn.textContent = switching ? "正在切换，请勿关闭"
        : slot === "unknown" ? "切换线路" : slot === "provider" ? "切回官方订阅" : `切换至 ${brand} 网关`;
      switchBtn.disabled = busy || !canSwitch;

      switchBtn.classList.toggle("switching", switching);
      switchBtn.setAttribute("aria-busy", String(switching));
      // Announce phase changes without adding a visible row.
      const hint = switching ? state.switchHint : "";
      if (switchStage.textContent !== hint) switchStage.textContent = hint;
      if (switching) {
        switchBtn.title = hint;
        switchBtn.setAttribute("aria-label", `正在切换至${routeDisplay}，${hint}`);
      } else {
        switchBtn.removeAttribute("aria-label");
        if (!canSwitch && gatewayState === "unconfigured") switchBtn.title = "请先在设置中配置网关";
        else if (!canSwitch && gatewayState === "unknown") switchBtn.title = "请先刷新并核对线路配置";
        else switchBtn.removeAttribute("title");
      }
      refreshBtn.disabled = busy || refreshingLocal;
      refreshBtn.style.display = inConfirm ? "none" : "";
      if (popoverOpen && !busy && previousFocus && actionsBar.contains(previousFocus) && previousFocus.style.display === "none") {
        // When the set of actions changes, keep Enter from immediately committing a switch.
        (inConfirm ? cancelBtn : inRecover ? recoverBtn : canSwitch && !switchBtn.disabled ? switchBtn : panel).focus();
      }
      scheduleLayout();
    }

    toggleBtn.addEventListener("click", (e) => {
      if (e && e.isTrusted === false) return;
      if (popoverOpen) closePopover();
      else openPopover();
    });

    revealBtn.addEventListener("click", (e) => {
      if (e && e.isTrusted === false) return;
      if (typeof adapter.onToggleMask === "function") void adapter.onToggleMask();
    });

    let refreshFeedbackTimer = 0;
    let refreshingLocal = false;
    let adapterBusy = false;

    refreshBtn.addEventListener("click", async (e) => {
      if (e && e.isTrusted === false) return;
      if (refreshingLocal || adapterBusy) return;
      keyMessage = null;
      refreshingLocal = true;
      settings.disabled = true;
      clearTimeout(refreshFeedbackTimer);
      refreshBtn.disabled = true;
      refreshFeedback("busy");
      const started = Date.now();
      // A superseded request (null) should not announce success or failure.
      let result = false;
      try {
        if (typeof adapter.onRefresh === "function") {
          result = await adapter.onRefresh();
        }
      } catch {}
      const elapsed = Date.now() - started;
      if (elapsed < 180) {
        await new Promise((r) => setTimeout(r, 180 - elapsed));
      }
      if (destroyed) return;
      refreshingLocal = false;
      settings.disabled = !keyMode(latestView) || adapterBusy;
      refreshBtn.disabled = adapterBusy;
      refreshFeedback(result === null ? "idle" : result === false ? "error" : "success");
      refreshFeedbackTimer = setTimeout(() => {
        if (!destroyed && !refreshingLocal) {
          refreshFeedback("idle");
        }
      }, 900);
    });

    switchBtn.addEventListener("click", (e) => {
      if (e && e.isTrusted === false) return;
      if (switchBtn.disabled || switchBtn.style.display === "none") return;
      if (typeof adapter.onSwitch === "function") void adapter.onSwitch();
    });

    confirmBtn.addEventListener("click", (e) => {
      if (e && e.isTrusted === false) return;
      if (typeof adapter.onConfirmSwitch === "function") void adapter.onConfirmSwitch();
    });

    confirmSecondaryBtn.addEventListener("click", (e) => {
      if (e && e.isTrusted === false) return;
      if (typeof adapter.onConfirmSecondary === "function") void adapter.onConfirmSecondary();
    });

    cancelBtn.addEventListener("click", (e) => {
      if (e && e.isTrusted === false) return;
      if (typeof adapter.onCancelSwitch === "function") void adapter.onCancelSwitch();
    });

    recoverBtn.addEventListener("click", (e) => {
      if (e && e.isTrusted === false) return;
      if (typeof adapter.onRecoverSwitch === "function") void adapter.onRecoverSwitch();
    });

    secondaryBtn.addEventListener("click", (e) => {
      if (e && e.isTrusted === false) return;
      if (typeof adapter.onSecondaryAction === "function") void adapter.onSecondaryAction();
    });

    tertiaryBtn.addEventListener("click", (e) => {
      if (e && e.isTrusted === false) return;
      if (typeof adapter.onTertiaryAction === "function") void adapter.onTertiaryAction();
    });

    const onPointerDown = (e) => {
      if (popoverOpen) {
        const path = typeof e.composedPath === "function" ? e.composedPath() : [];
        if (!path.includes(host) && e.target !== host) {
          closePopover();
        }
      }
    };
    const onDocClick = () => trackLayoutWindow(480);
    const onTransition = () => trackLayoutWindow(480);
    const onKeyDown = (e) => {
      if (e && e.key === "Escape" && popoverOpen) {
        e.preventDefault();
        e.stopPropagation();
        if (editingKey) { cancelEdit(); return; }
        closePopover();
        toggleBtn.focus({ preventScroll: true });
      }
      if (e && (e.ctrlKey || e.metaKey || e.altKey)) {
        trackLayoutWindow(480);
      }
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("click", onDocClick, true);
    document.addEventListener("transitionrun", onTransition, true);
    document.addEventListener("transitionend", onTransition, true);
    document.addEventListener("transitioncancel", onTransition, true);
    document.addEventListener("animationend", onTransition, true);
    const onResize = () => {
      cachedExpandedWidth = 0;
      trackLayoutWindow(320);
    };
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("resize", onResize);

    if (typeof ResizeObserver === "function") {
      bodyRo = new ResizeObserver(() => trackLayoutWindow(320));
      bodyRo.observe(document.body);
      sidebarRo = new ResizeObserver(() => trackLayoutWindow(320));
    }
    const layoutTrackAttrs = new Set([
      "data-theme",
      "aria-expanded",
      "aria-hidden",
      "hidden",
      "inert",
      "data-state",
      "data-collapsed",
      "data-open",
      "data-sidebar",
      "data-app-shell-sidebar-open",
      "data-codex-window-type",
    ]);
    mo = new MutationObserver((records) => {
      let relevant = false;
      let needsTrack = false;
      for (const r of records) {
        if (r.target === host || (host.contains && host.contains(r.target))) continue;
        relevant = true;
        if (r.type === "attributes" && layoutTrackAttrs.has(r.attributeName)) {
          needsTrack = true;
          break;
        }
      }
      if (!relevant) return;
      if (needsTrack) trackLayoutWindow(420);
      else scheduleLayout();
    });
    mo.observe(document.documentElement || document.body, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: [
        "class",
        "style",
        "data-theme",
        "aria-expanded",
        "aria-hidden",
        "hidden",
        "inert",
        "data-state",
        "data-collapsed",
        "data-open",
        "data-sidebar",
        "data-app-shell-sidebar-open",
        "data-codex-window-type",
      ],
    });

    positionLayout();
    if (typeof adapter.onMounted === "function") {
      adapter.onMounted({ render, positionLayout, openPopover, closePopover, isOpen: () => popoverOpen, host });
    }

    return {
      render,
      positionLayout,
      openPopover,
      closePopover,
      destroy() {
        destroyed = true;
        tornDown = true;
        input.value = "";
        clearTimeout(keyNoticeTimer);
        trackUntil = 0;
        clearTimeout(refreshFeedbackTimer);
        closePopover();
        if (layoutRaf && typeof window.cancelAnimationFrame === "function") {
          window.cancelAnimationFrame(layoutRaf);
        }
        document.removeEventListener("pointerdown", onPointerDown, true);
        document.removeEventListener("click", onDocClick, true);
        document.removeEventListener("transitionrun", onTransition, true);
        document.removeEventListener("transitionend", onTransition, true);
        document.removeEventListener("transitioncancel", onTransition, true);
        document.removeEventListener("animationend", onTransition, true);
        window.removeEventListener("keydown", onKeyDown, true);
        window.removeEventListener("resize", onResize);
        if (bodyRo) bodyRo.disconnect();
        if (sidebarRo) sidebarRo.disconnect();
        if (mo) mo.disconnect();
        for (const t of startupTimers) clearTimeout(t);
        startupTimers.length = 0;
        if (hostEl) hostEl.remove();
        hostEl = null;
      },
    };
  }

  let instance = null;
  let tornDown = false;
  const startupTimers = [];
  const ensureMounted = () => {
    if (tornDown) return;
    if (!instance) instance = mount();
    else instance.positionLayout();
  };
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", ensureMounted, { once: true });
    window.addEventListener("load", ensureMounted, { once: true });
  } else {
    ensureMounted();
    window.addEventListener("load", ensureMounted, { once: true });
  }
  startupTimers.push(
    setTimeout(ensureMounted, 400),
    setTimeout(ensureMounted, 1500),
    setTimeout(ensureMounted, 3000),
  );
  return {
    getInstance: () => instance,
    ensureMounted,
  };
}
