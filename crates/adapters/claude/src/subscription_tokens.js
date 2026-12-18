// SPDX-License-Identifier: AGPL-3.0-only
function localizeClaudeTokenCounts() {
  "use strict";
  if (typeof window === "undefined" || window !== window.top || window.location.origin !== "https://claude.ai" ||
      (typeof process !== "undefined" && process.isMainFrame === false)) return;
  const protectedArea = 'script,style,pre,code,kbd,textarea,input,select,option,svg,[contenteditable]:not([contenteditable="false"]),[role="textbox"],[data-message-id],[data-testid*="user-message"],[data-testid*="assistant-message"],[data-testid*="chat-history"],[data-testid*="conversation-title"],[data-testid*="project-name"],[data-testid*="file-name"],[data-is-streaming],.prose,.font-claude-response,.font-user-message,a[href*="/chat/"],a[href*="/project/"],a[href*="/code/"],[translate="no"]';
  const ui = 'aside,nav,button,[role="dialog"],[role="tooltip"],[role="menu"],[role="status"],[role="button"]';
  // The subscription page is served remotely. Limit the fallback to a
  // context meter/readout or explicitly labelled token counts. In particular,
  // do not intercept the page's Intl.NumberFormat or rewrite arbitrary numbers.
  const compactCount = /(\d+(?:\.\d+)?)\s*([千萬万億亿]|[kKmMbB])/g;
  const scale = {千:1e3, 万:1e4, 萬:1e4, 亿:1e8, 億:1e8, K:1e3, M:1e6, B:1e9};
  const contextLabels = /(?:上下文|脈絡|內容視窗|Context window|自[动動][压壓][缩縮]|可用空[间間]|系[统統]工具|MCP\s*工具|Autocompact buffer|System tools|Free space)/i;
  function subscriptionCount(text, el) {
    const value = text.trim();
    if (value.length > 96 || !/^\d/.test(value) || !/\d\s*[千萬万億亿kKmMbB]/.test(value)) return;
    if (el.closest(protectedArea)) return;
    const explicit = /^\d+(?:\.\d+)?\s*[千萬万億亿kKmMbB]\s*(?:[个個]\s*)?(?:tokens?|令牌|權杖|詞元|词元)$/i.test(value);
    if (explicit) {
      if (!el.closest(ui)) return;
    } else {
      if (!el.closest(".tabular-nums") ||
          !/^\d[\d.,]*\s*[千萬万億亿kKmMbB]?(?:\s*\/\s*\d[\d.,]*\s*[千萬万億亿kKmMbB]?)?(?:\s*\(\d+%\))?$/.test(value)) return;
      let group = el.parentElement, found = !!el.closest("[data-rail-context-summary]");
      for (let depth = 0; !found && group && depth < 7 && group !== document.body; depth++, group = group.parentElement) {
        if (group.matches('aside,main,nav,[role="dialog"]')) break;
        if (group.matches('[data-testid^="context-"]') ||
            (group.textContent.length < 1200 && (group.querySelector("[data-rail-context-summary]") ||
              contextLabels.test(group.textContent)))) {
          found = true;
          break;
        }
      }
      if (!found) return;
    }
    return text.replace(compactCount, (part, digits, unit) => {
      const count = Math.round(Number(digits) * scale[unit.toUpperCase()]);
      return Number.isSafeInteger(count) ? ccaClaudeTokenCount(count) : part;
    });
  }


  function apply(node) {
    const el = node.parentElement;
    if (!el || !el.isConnected || node.data.length > 96) return;
    const result = subscriptionCount(node.data, el);
    if (result && result !== node.data) node.data = result;
  }
  function scan(node) {
    if (node.nodeType === 3) return apply(node);
    if (node.nodeType !== 1 || node.matches(protectedArea)) return;
    const walker = document.createTreeWalker(node, 4);
    for (let child; (child = walker.nextNode());) apply(child);
  }
  function start() {
    if (!document.body) return;
    new MutationObserver(records => {
      for (const item of records) {
        if (item.type === "characterData") apply(item.target);
        else for (const added of item.addedNodes) scan(added);
      }
    }).observe(document.body, {characterData:true, childList:true, subtree:true});
    scan(document.body);
  }
  if (document.readyState === "loading") window.addEventListener("DOMContentLoaded", start, {once:true});
  else start();
}
