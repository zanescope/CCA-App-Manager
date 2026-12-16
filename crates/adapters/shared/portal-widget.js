// SPDX-License-Identifier: AGPL-3.0-only
// Shared Shadow DOM bottom-of-sidebar + bottom-left fallback config plugin widget
// used identically by Antigravity App, Claude Desktop, and Codex Desktop.
function createCcaUnifiedPortalWidget(adapter) {
  "use strict";
  if (!adapter || typeof document === "undefined" || typeof window === "undefined") return null;

  const hostId = adapter.hostId || "cca-portal-host";
  const attrPrefix = adapter.attrPrefix || "cca-portal";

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
    style.textContent = [
      ":host{--cca-accent:#f59e0b;--cca-fg:#181a18;--cca-fg-muted:#52564f;--cca-surface:#ffffff;--cca-subtle:#f3f2ee;--cca-hover:rgba(24,26,24,0.07);--cca-active:rgba(24,26,24,0.12);--cca-border:rgba(24,26,24,0.12);--cca-border-strong:rgba(24,26,24,0.24);--cca-pill-bg:#f4f3ef;--cca-pill-hover:#e6e4de;--cca-pill-active:#dad7cf;--cca-shadow:0 10px 28px rgba(0,0,0,0.12),0 2px 6px rgba(0,0,0,0.06);--cca-chip-shadow:0 2px 8px rgba(0,0,0,0.08);--cca-ok:#10b981;--cca-off:#9ca3af;--cca-err:#dc2626;}",
      '.root[data-theme="dark"]{--cca-fg:#eef1f6;--cca-fg-muted:#9ca3af;--cca-surface:#1c1e22;--cca-subtle:rgba(255,255,255,0.07);--cca-hover:rgba(255,255,255,0.11);--cca-active:rgba(255,255,255,0.17);--cca-border:rgba(255,255,255,0.14);--cca-border-strong:rgba(255,255,255,0.26);--cca-pill-bg:rgba(255,255,255,0.07);--cca-pill-hover:rgba(255,255,255,0.15);--cca-pill-active:rgba(255,255,255,0.22);--cca-shadow:0 12px 32px rgba(0,0,0,0.48);--cca-chip-shadow:0 2px 10px rgba(0,0,0,0.34);--cca-err:#f87171;}',
      ".root{position:fixed;inset:0;pointer-events:none;color:var(--cca-fg);}",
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
      ".panel{display:none;position:fixed;pointer-events:auto;width:244px;padding:10px 12px;border-radius:11px;background:var(--cca-surface);color:var(--cca-fg);border:1px solid var(--cca-border);box-shadow:var(--cca-shadow);font-size:12px;box-sizing:border-box;-webkit-app-region:no-drag;}",
      ".panel.open{display:flex;flex-direction:column;gap:8px;}",
      ".panel-head{display:flex;align-items:center;justify-content:space-between;gap:8px;padding-bottom:8px;border-bottom:1px solid var(--cca-border);}",
      ".panel-brand{display:inline-flex;align-items:center;gap:6px;font-weight:600;font-size:13px;min-width:0;}",
      ".panel-brand span{overflow:hidden;text-overflow:ellipsis;white-space:nowrap;}",
      ".badge{font-size:11px;font-weight:500;padding:2px 7px;border-radius:999px;background:var(--cca-subtle);color:var(--cca-fg-muted);flex-shrink:0;}",
      '.badge[data-state="active"]{color:var(--cca-ok);}',
      '.badge[data-state="standby"]{color:var(--cca-accent);}',
      '.badge[data-state="unconfigured"]{color:var(--cca-fg-muted);}',
      ".row{display:flex;justify-content:space-between;align-items:center;gap:8px;font-size:12px;}",
      ".muted{color:var(--cca-fg-muted);flex-shrink:0;}",
      ".val{font-weight:500;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;text-align:right;}",
      '.val[data-tone="ok"]{color:var(--cca-ok);}',
      '.val[data-tone="warn"]{color:var(--cca-accent);font-weight:600;}',
      '.val[data-tone="muted"]{color:var(--cca-fg-muted);font-weight:400;}',
      ".links{display:flex;flex-direction:column;gap:4px;}",
      ".link-btn{display:flex;align-items:center;justify-content:space-between;width:100%;padding:6px 8px;border-radius:7px;border:1px solid transparent;background:transparent;color:var(--cca-fg);font-family:inherit;font-size:12px;cursor:pointer;text-align:left;transition:background-color 120ms ease,transform 80ms ease;}",
      ".link-btn:hover:not(:disabled){background:var(--cca-hover);}",
      ".link-btn:active:not(:disabled){background:var(--cca-active);transform:scale(0.99);}",
      ".link-btn:disabled{opacity:0.55;cursor:default;}",
      ".balance-action{display:flex;align-items:center;gap:4px;}",
      ".balance-action .link-btn{min-width:0;flex:1;}",
      ".link-amount{font-variant-numeric:tabular-nums;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;min-width:0;}",
      ".link-caption{margin-left:auto;padding:0 6px;white-space:nowrap;flex-shrink:0;}",
      ".link-arrow{color:var(--cca-fg-muted);font-size:11px;flex-shrink:0;}",
      ".actions{display:flex;flex-wrap:wrap;gap:6px;padding-top:6px;border-top:1px solid var(--cca-border);}",
      ".sub-actions{display:none;flex-direction:column;gap:4px;}",
      ".sub-btn{width:100%;padding:6px 9px;border-radius:7px;border:1px solid var(--cca-border);background:var(--cca-pill-bg);color:var(--cca-fg);font-family:inherit;font-size:11.5px;font-weight:500;cursor:pointer;text-align:center;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;transition:background-color 120ms ease,border-color 120ms ease,transform 80ms ease;}",
      ".sub-btn:hover:not(:disabled){background:var(--cca-pill-hover);border-color:var(--cca-border-strong);}",
      ".sub-btn:active:not(:disabled){background:var(--cca-pill-active);transform:translateY(0.5px) scale(0.985);}",
      ".sub-btn.highlight{border-color:var(--cca-accent);background:rgba(245,158,11,0.1);font-weight:600;}",
      ".sub-btn.highlight:hover:not(:disabled){background:rgba(245,158,11,0.18);border-color:var(--cca-accent);}",
      ".sub-btn:disabled{opacity:0.55;cursor:default;}",
      ".pill{flex:1;min-width:0;padding:5px 8px;border-radius:7px;border:1px solid var(--cca-border);background:var(--cca-pill-bg);color:var(--cca-fg);font-family:inherit;font-size:11.5px;font-weight:500;cursor:pointer;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;transition:background-color 120ms ease,border-color 120ms ease,transform 80ms ease,box-shadow 120ms ease;}",
      ".pill:hover:not(:disabled){background:var(--cca-pill-hover);border-color:var(--cca-border-strong);}",
      ".pill:active:not(:disabled){background:var(--cca-pill-active);border-color:var(--cca-border-strong);transform:translateY(0.5px) scale(0.985);}",
      ".pill.primary{border-color:var(--cca-accent);color:var(--cca-fg);font-weight:600;}",
      ".pill.primary:hover:not(:disabled){background:rgba(245,158,11,0.14);border-color:var(--cca-accent);}",
      ".pill.primary:active:not(:disabled){background:rgba(245,158,11,0.22);border-color:var(--cca-accent);transform:translateY(0.5px) scale(0.985);}",
      ".pill.full{flex:1 1 100%;}",
      ".pill.compact{flex:0 0 auto;padding:5px 9px;}",
      ".pill:disabled{opacity:0.55;cursor:default;}",
      ".note-line{color:var(--cca-fg-muted);font-size:11.5px;line-height:1.4;display:none;}",
      ".error-line{color:var(--cca-err);font-size:11.5px;line-height:1.4;display:none;}",
    ].join("");

    const root = document.createElement("div");
    root.className = "root";
    root.setAttribute("data-theme", detectDarkTheme() ? "dark" : "light");

    const panel = document.createElement("div");
    panel.className = "panel";
    panel.setAttribute(`data-${attrPrefix}-panel`, "1");
    panel.setAttribute("role", "dialog");
    panel.setAttribute("aria-label", "快捷入口面板");

    const panelHead = document.createElement("div");
    panelHead.className = "panel-head";
    const panelBrand = document.createElement("div");
    panelBrand.className = "panel-brand";
    const panelIcon = document.createElement("img");
    panelIcon.className = "brand-icon";
    panelIcon.alt = "";
    const panelGlyph = document.createElement("span");
    panelGlyph.className = "brand-glyph";
    panelGlyph.textContent = "C";
    const panelBrandText = document.createElement("span");
    panelBrandText.textContent = "CCA";
    panelBrand.append(panelIcon, panelGlyph, panelBrandText);
    const slotBadge = document.createElement("span");
    slotBadge.className = "badge";
    slotBadge.setAttribute("data-state", "unconfigured");
    slotBadge.textContent = "未配置";
    panelHead.append(panelBrand, slotBadge);

    const routeRow = document.createElement("div");
    routeRow.className = "row";
    const routeLabel = document.createElement("span");
    routeLabel.className = "muted";
    routeLabel.textContent = "当前线路";
    const routeText = document.createElement("span");
    routeText.className = "val";
    routeText.textContent = "官方订阅";
    routeRow.append(routeLabel, routeText);

    const conversationRow = document.createElement("div");
    conversationRow.className = "row";
    conversationRow.style.display = "none";
    conversationRow.setAttribute(`data-${attrPrefix}-conversation`, "1");
    const conversationLabel = document.createElement("span");
    conversationLabel.className = "muted";
    conversationLabel.textContent = "当前对话";
    const conversationText = document.createElement("span");
    conversationText.className = "val";
    conversationRow.append(conversationLabel, conversationText);

    const balanceRow = document.createElement("div");
    balanceRow.className = "row balance-row";
    balanceRow.style.display = "none";
    const balanceText = document.createElement("span");
    balanceText.textContent = "账户余额：****";
    const revealBtn = document.createElement("button");
    revealBtn.type = "button";
    revealBtn.className = "pill compact";
    revealBtn.textContent = "显示";
    balanceRow.append(balanceText, revealBtn);

    const linksBox = document.createElement("div");
    linksBox.className = "links";
    linksBox.style.display = "none";

    const noteLine = document.createElement("div");
    noteLine.className = "note-line";
    noteLine.setAttribute("role", "status");

    const errorLine = document.createElement("div");
    errorLine.className = "error-line";

    const subActionsBar = document.createElement("div");
    subActionsBar.className = "sub-actions";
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
    const confirmBtn = document.createElement("button");
    confirmBtn.type = "button";
    confirmBtn.className = "pill primary";
    confirmBtn.textContent = "确认切换";
    confirmBtn.style.display = "none";
    const confirmSecondaryBtn = document.createElement("button");
    confirmSecondaryBtn.type = "button";
    confirmSecondaryBtn.className = "pill compact";
    confirmSecondaryBtn.textContent = "";
    confirmSecondaryBtn.style.display = "none";
    confirmSecondaryBtn.setAttribute(`data-${attrPrefix}-confirm-secondary`, "1");
    const cancelBtn = document.createElement("button");
    cancelBtn.type = "button";
    cancelBtn.className = "pill compact";
    cancelBtn.textContent = "取消";
    cancelBtn.style.display = "none";
    const recoverBtn = document.createElement("button");
    recoverBtn.type = "button";
    recoverBtn.className = "pill primary";
    recoverBtn.textContent = "核对结果";
    recoverBtn.style.display = "none";
    const refreshBtn = document.createElement("button");
    refreshBtn.type = "button";
    refreshBtn.className = "pill compact";
    refreshBtn.textContent = "刷新";
    actionsBar.append(switchBtn, confirmBtn, confirmSecondaryBtn, cancelBtn, recoverBtn, refreshBtn);

    panel.append(panelHead, routeRow, conversationRow, balanceRow, linksBox, noteLine, errorLine, subActionsBar, actionsBar);

    const toggleBtn = document.createElement("button");
    toggleBtn.type = "button";
    toggleBtn.className = "trigger";
    toggleBtn.setAttribute(`data-${attrPrefix}-toggle`, "1");
    toggleBtn.setAttribute(`data-${attrPrefix}-slot`, "official");
    toggleBtn.setAttribute(`data-${attrPrefix}-layout`, "collapsed");
    toggleBtn.setAttribute("data-cca-layout", "collapsed");
    toggleBtn.setAttribute("aria-expanded", "false");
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
    triggerDot.setAttribute("data-slot", "official");
    triggerDot.setAttribute("data-state", "unconfigured");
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
      notifyOpen(false);
    }

    function applyLayoutAttr(layout) {
      currentLayout = layout;
      toggleBtn.setAttribute("data-cca-layout", layout);
      toggleBtn.setAttribute(`data-${attrPrefix}-layout`, layout);
      toggleBtn.removeAttribute("data-cca-tight");
    }

    function measureExpandedWidth() {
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
      if (measured >= 36) return measured;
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

      const panelLeft = Math.max(8, Math.min(leftPx, Math.max(8, vw - 252)));
      const panelBottom = chosen.useBottom
        ? Math.max(48, Math.round(chosen.bottom + 38))
        : Math.max(48, Math.round(vh - topPx + 8));
      panel.style.left = `${panelLeft}px`;
      panel.style.bottom = `${panelBottom}px`;
      panel.style.top = "auto";
      panel.style.right = "auto";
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

          const panelLeft = Math.max(8, Math.round(anchor.sidebarRect.left + 8));
          const panelBottom = Math.max(44, Math.round(vh - Math.min(anchor.rect.top, topPx) + 8));
          panel.style.left = `${Math.min(panelLeft, Math.max(8, vw - 252))}px`;
          panel.style.bottom = `${panelBottom}px`;
          panel.style.top = "auto";
          panel.style.right = "auto";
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

      panel.style.left = "12px";
      panel.style.bottom = "48px";
      panel.style.top = "auto";
      panel.style.right = "auto";
    }

    function positionLayout() {
      layoutRaf = 0;
      try {
        positionLayoutInner();
      } catch {}
      if (!destroyed && trackUntil > Date.now() && typeof window.requestAnimationFrame === "function") {
        layoutRaf = window.requestAnimationFrame(positionLayout);
      }
    }

    function scheduleLayout() {
      if (layoutRaf || destroyed) return;
      if (typeof window.requestAnimationFrame === "function") {
        layoutRaf = window.requestAnimationFrame(positionLayout);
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

    function render(state) {
      if (destroyed || !state) return;
      const brand = state.brandName || "CCA";
      const slot = state.activeSlot === "provider" ? "provider" : "official";
      const gatewayState =
        state.gatewayState === "active" || state.gatewayState === "standby" || state.gatewayState === "unconfigured"
          ? state.gatewayState
          : (slot === "provider" ? "active" : "unconfigured");
      const defaultBadge =
        gatewayState === "active" ? "使用中" : gatewayState === "standby" ? "未启用" : "未配置";
      const badgeText = state.slotBadge || defaultBadge;
      const routeDisplay = state.routeText || (slot === "provider" ? `${brand} 网关` : "官方订阅");

      if (state.themeAccent) {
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
      const canDisplay = slot === "provider" && gatewayState === "active" && state.amountMasked === false;
      const details = new Map([
        ["balance", [state.showBalance && !state.separateBalance && state.remainingText, "充值", "剩余额度"]],
        ["usage", [state.usageDisplay, "记录", "用量"]],
        ["keys", [state.groupName, "密钥", "当前分组"]],
      ]);
      triggerLabel.textContent = brand;
      panelBrandText.textContent = brand;
      slotBadge.textContent = badgeText;
      slotBadge.setAttribute("data-slot", slot);
      slotBadge.setAttribute("data-state", gatewayState);
      routeLabel.textContent = state.routeLabel || "当前线路";
      routeText.textContent = routeDisplay;
      triggerDot.setAttribute("data-slot", slot);
      triggerDot.setAttribute("data-state", gatewayState);
      triggerDot.setAttribute("data-status", state.keyStatus || "");
      toggleBtn.setAttribute(`data-${attrPrefix}-slot`, slot);
      toggleBtn.setAttribute(`data-${attrPrefix}-state`, gatewayState);
      toggleBtn.title = `${brand} · ${badgeText}（${routeDisplay}）`;
      toggleBtn.setAttribute("aria-label", brand + "（" + badgeText + "）");

      const list = Array.isArray(state.actions) ? state.actions : [];
      const inlineBalance = list.some(item => item.id === "balance") && !state.separateBalance;
      if (state.showBalance && !inlineBalance) {
        if (revealBtn.parentNode !== balanceRow) balanceRow.appendChild(revealBtn);
        balanceText.textContent = state.balanceText || "账户余额：****";
        if (state.canToggleMask) {
          revealBtn.textContent = state.amountMasked ? "显示" : "隐藏";
          revealBtn.style.display = "";
        } else {
          revealBtn.style.display = "none";
        }
        balanceRow.style.display = "";
      } else {
        balanceText.textContent = "";
        balanceRow.style.display = "none";
      }

      linksBox.textContent = "";
      if (list.length > 0) {
        for (const item of list) {
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "link-btn";
          btn.setAttribute(`data-${attrPrefix}-action`, item.id);
          const lbl = document.createElement("span");
          const isBalance = inlineBalance && item.id === "balance";
          const [value, caption, description] = details.get(item.id) || [];
          const text = canDisplay && typeof value === "string" ? value.trim() : "";
          if (text && text.length <= 100 && !/[\x00-\x1f\x7f\u202a-\u202e\u2066-\u2069]|sk-|bearer\s|:\/\//i.test(text)) {
            lbl.className = "link-amount";
            lbl.textContent = text;
            lbl.title = text;
            const suffix = document.createElement("span");
            suffix.className = "link-caption";
            suffix.textContent = caption;
            btn.setAttribute("aria-label", description + " " + text + "，" + caption);
            btn.append(lbl, suffix);
          } else {
            lbl.textContent = item.label;
            btn.appendChild(lbl);
          }
          const arrow = document.createElement("span");
          arrow.className = "link-arrow";
          arrow.textContent = "↗";
          btn.appendChild(arrow);
          btn.addEventListener("click", async (e) => {
            if (e && e.isTrusted === false) return;
            if (typeof adapter.onOpenAction === "function") {
              btn.disabled = true;
              try {
                await adapter.onOpenAction(item.id);
              } finally {
                btn.disabled = false;
              }
            }
          });
          if (isBalance && slot === "provider" && state.showBalance && state.canToggleMask) {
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

      if (state.noteText) {
        noteLine.textContent = state.noteText;
        noteLine.style.display = "block";
      } else {
        noteLine.style.display = "none";
      }

      if (state.conversationText) {
        conversationLabel.textContent = state.conversationLabel || "当前对话";
        conversationText.textContent = state.conversationText;
        conversationText.setAttribute("data-tone", state.conversationTone || "");
        conversationRow.style.display = "flex";
      } else {
        conversationRow.style.display = "none";
      }

      if (state.errorText) {
        errorLine.textContent = state.errorText;
        errorLine.style.display = "block";
      } else {
        errorLine.style.display = "none";
      }

      const busy = Boolean(state.busy);
      const inConfirm = Boolean(state.confirmPending);
      const inRecover = Boolean(state.recoverPending);
      const canSwitch = state.allowSwitch !== false;

      if (!inConfirm && !inRecover && (state.secondaryActionLabel || state.tertiaryActionLabel)) {
        if (state.secondaryActionLabel) {
          secondaryBtn.textContent = state.secondaryActionLabel;
          secondaryBtn.title = state.secondaryActionHint || "";
          secondaryBtn.classList.toggle("highlight", Boolean(state.secondaryActionHighlight));
          secondaryBtn.disabled = busy || Boolean(state.secondaryActionDisabled);
          secondaryBtn.style.display = "";
        } else {
          secondaryBtn.style.display = "none";
        }
        if (state.tertiaryActionLabel) {
          tertiaryBtn.textContent = state.tertiaryActionLabel;
          tertiaryBtn.title = state.tertiaryActionHint || "";
          tertiaryBtn.disabled = busy || Boolean(state.tertiaryActionDisabled);
          tertiaryBtn.style.display = "";
        } else {
          tertiaryBtn.style.display = "none";
        }
        subActionsBar.style.display = "flex";
      } else {
        subActionsBar.style.display = "none";
      }

      if (inConfirm) {
        switchBtn.style.display = "none";
        recoverBtn.style.display = "none";
        confirmBtn.style.display = "";
        confirmBtn.textContent = state.confirmLabel || "确认切换";
        confirmBtn.title = state.confirmHint || "";
        confirmBtn.disabled = busy;
        if (state.confirmSecondaryLabel) {
          confirmBtn.classList.add("full");
          confirmSecondaryBtn.textContent = state.confirmSecondaryLabel;
          confirmSecondaryBtn.title = state.confirmSecondaryHint || "";
          confirmSecondaryBtn.classList.remove("compact");
          confirmSecondaryBtn.style.display = "";
          confirmSecondaryBtn.disabled = busy;
        } else {
          confirmBtn.classList.remove("full");
          confirmSecondaryBtn.style.display = "none";
        }
        cancelBtn.style.display = "";
        cancelBtn.disabled = busy;
      } else if (inRecover) {
        switchBtn.style.display = "none";
        confirmBtn.style.display = "none";
        confirmSecondaryBtn.style.display = "none";
        cancelBtn.style.display = "none";
        recoverBtn.style.display = "";
        recoverBtn.disabled = busy;
      } else {
        confirmBtn.style.display = "none";
        confirmSecondaryBtn.style.display = "none";
        cancelBtn.style.display = "none";
        recoverBtn.style.display = "none";
        switchBtn.style.display = canSwitch ? "" : "none";
        switchBtn.textContent = state.switchLabel || (slot === "provider" ? "切回官方订阅" : `切换至 ${brand} 网关`);
        switchBtn.disabled = busy || Boolean(state.switchDisabled);
      }

      refreshBtn.disabled = busy || refreshingLocal;
      refreshBtn.style.display = inConfirm ? "none" : "";
      scheduleLayout();
    }

    toggleBtn.addEventListener("click", (e) => {
      if (e && e.isTrusted === false) return;
      const next = !popoverOpen;
      notifyOpen(next);
      if (next) {
        positionLayout();
        if (typeof adapter.onOpen === "function") void adapter.onOpen();
      }
    });

    revealBtn.addEventListener("click", (e) => {
      if (e && e.isTrusted === false) return;
      if (typeof adapter.onToggleMask === "function") void adapter.onToggleMask();
    });

    let refreshFeedbackTimer = 0;
    let refreshingLocal = false;

    refreshBtn.addEventListener("click", async (e) => {
      if (e && e.isTrusted === false) return;
      if (refreshingLocal) return;
      refreshingLocal = true;
      clearTimeout(refreshFeedbackTimer);
      refreshBtn.disabled = true;
      refreshBtn.textContent = "刷新中…";
      const started = Date.now();
      try {
        if (typeof adapter.onRefresh === "function") {
          await Promise.resolve(adapter.onRefresh());
        }
      } catch {}
      const elapsed = Date.now() - started;
      if (elapsed < 180) {
        await new Promise((r) => setTimeout(r, 180 - elapsed));
      }
      if (destroyed) return;
      refreshingLocal = false;
      refreshBtn.disabled = false;
      refreshBtn.textContent = "已刷新";
      refreshFeedbackTimer = setTimeout(() => {
        if (!destroyed && !refreshingLocal) {
          refreshBtn.textContent = "刷新";
        }
      }, 900);
    });

    switchBtn.addEventListener("click", (e) => {
      if (e && e.isTrusted === false) return;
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
        closePopover();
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
    const onResize = () => trackLayoutWindow(320);
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("resize", onResize);

    if (typeof ResizeObserver === "function") {
      bodyRo = new ResizeObserver(() => trackLayoutWindow(320));
      bodyRo.observe(document.body);
      sidebarRo = new ResizeObserver(() => trackLayoutWindow(320));
    }
    mo = new MutationObserver(() => trackLayoutWindow(420));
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
      adapter.onMounted({ render, positionLayout, closePopover, isOpen: () => popoverOpen, host });
    }

    return {
      render,
      positionLayout,
      closePopover,
      destroy() {
        destroyed = true;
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
        if (hostEl) hostEl.remove();
        hostEl = null;
      },
    };
  }

  let instance = null;
  const ensureMounted = () => {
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
  setTimeout(ensureMounted, 400);
  setTimeout(ensureMounted, 1500);
  setTimeout(ensureMounted, 3000);
  return {
    getInstance: () => instance,
    ensureMounted,
  };
}
