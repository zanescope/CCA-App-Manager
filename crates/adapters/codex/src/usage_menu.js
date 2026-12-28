// SPDX-License-Identifier: AGPL-3.0-only
function localizeCodexUsage(labels) {
  "use strict";
  if (!process.isMainFrame || location.protocol !== "app:" || location.hostname !== "-") return;

  const menuSelector = '[role="menu"]';
  // The visible popper and its screen-reader copy can be siblings. The
  // "tooltip" role alone only covers the hidden copy on some builds.
  const tipSelector = '[role="tooltip"],.Tooltip-gfb6zR,[data-radix-popper-content-wrapper] .max-w-64.text-pretty.text-start';
  const roots = menuSelector + "," + tipSelector;
  const skip = 'pre,code,textarea,input,[contenteditable],[role="textbox"],[data-message-author-role]';
  const rows = new Map([
    ["Weekly limit", labels.weekly],
    ["Daily limit", labels.daily],
    ["Monthly limit", labels.monthly],
    ["Credits", labels.credits],
    ["Credits remaining", labels.remainingCredits],
    ["Unlimited", labels.unlimited],
  ]);

  function translate(text) {
    if (rows.has(text)) return rows.get(text);
    const source = /^(Usage source:\s*)?Your (Free|Go|Plus|Pro|Business|Team|Enterprise|Edu) plan$/.exec(text);
    if (source) {
      const plan = labels.plan.replace("{plan}", source[2]);
      return source[1] ? labels.source.replace("{source}", () => plan) : plan;
    }
    if (text === "Usage source:") return labels.source.replace("{source}", "");
    const hours = /^(\d{1,3})[- ]hour limit$/.exec(text);
    if (hours) return labels.hours.replace("{hours}", hours[1]);
    const left = /^(\d{1,3}(?:\.\d+)?\s*%) left$/.exec(text);
    if (left) return labels.left.replace("{percent}", left[1]);
    const balance = /^(\d+(?:,\d{3})*(?:\.\d+)?) credits?$/.exec(text);
    return balance ? labels.balance.replace("{count}", balance[1]) : text;
  }

  function translateHint(text) {
    const value = text.replace(/\s+/g, " ");
    if (/^Credits let you keep working after you reach a plan limit\.?$/.test(value)) {
      return labels.creditsHint;
    }
    const short = value.replace(/(\d) (days?|hours?|minutes?|seconds?)\b/g, (_, n, unit) => n + unit[0])
      .replace(/([dhms]),? (?:and )?(?=\d)/g, "$1 ");
    const match = /^Resets in (?:(\d{1,4})d ?)?(?:(\d{1,3})h ?)?(?:(\d{1,3})m ?)?(?:(\d{1,3})s)?\.?$/.exec(short);
    if (!match) return text;
    const units = [labels.days, labels.durationHours, labels.minutes, labels.seconds];
    const duration = match.slice(1).flatMap((n, i) =>
      n === undefined ? [] : [units[i].replace("{count}", n)]
    ).join(" ");
    return duration ? labels.resetsIn.replace("{duration}", duration) : text;
  }

  function usageRoots(menu) {
    if (!menu.isConnected || menu.closest(skip) || !menu.querySelector("span.tabular-nums")) return [];
    const actions = [...menu.querySelectorAll('[role="menuitem"],[data-menu-row-content]')]
      .filter(el => el.closest(menuSelector) === menu && !el.closest(skip));
    if (actions.some(el => /^(管理用量|管理使用量|管理使用情况|管理使用情況|Manage usage)$/.test(el.textContent.trim()))) return [menu];
    // The account menu has a Usage heading followed by detail rows. Only
    // translate those rows, never other account actions or workspace names.
    if (!actions.some(el => /^(用量|使用情况|使用情況|使用量|Usage)$/.test(el.textContent.trim()))) return [];
    const result = new Set();
    for (const amount of menu.querySelectorAll("span.tabular-nums")) {
      if (amount.closest(menuSelector) !== menu || amount.closest(skip)) continue;
      const row = amount.closest('[data-menu-row-content],[role="menuitem"]');
      if (!row || !menu.contains(row)) continue;
      const value = amount.textContent.trim(), text = row.textContent.trim();
      if (!value || !text.endsWith(value)) continue;
      const label = text.slice(0, -value.length).trim();
      if (rows.has(label) || [...rows.values()].includes(label) ||
          /^\d{1,3}[- ]hour limit$/.test(label) || /^\d{1,3} 小[时時]用量(?:上限|限額)$/.test(label)) result.add(row);
    }
    return [...result];
  }

  function update(root, hint) {
    if (!root.isConnected || root.closest(skip)) return;
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const node = walker.currentNode;
      if (node.parentElement.closest(skip)) continue;
      if (!hint && node.parentElement.closest(menuSelector) !== root.closest(menuSelector)) continue;
      const text = node.data.trim();
      const value = hint ? translateHint(text) : translate(text);
      if (value !== text) node.data = node.data.replace(text, () => value);
    }
  }

  function refresh(changed) {
    const tips = new Set();
    let usage = false;
    for (const root of changed) {
      if (!root.matches(menuSelector)) tips.add(root);
      else for (const scope of usageRoots(root)) {
        usage = true;
        update(scope, false);
      }
    }
    // Hover text is supplied by rows[].hover.text in a different portal.
    // Handle either mount order, including a reused popup or countdown node.
    if (usage) document.querySelectorAll(tipSelector).forEach(tip => tips.add(tip));
    if (tips.size && (usage || [...document.querySelectorAll(menuSelector)].some(menu => usageRoots(menu).length))) {
      tips.forEach(tip => update(tip, true));
    }
  }

  new MutationObserver(records => {
    const changed = new Set();
    for (const { target, addedNodes } of records) {
      const element = target.nodeType === 1 ? target : target.parentElement;
      const parent = element?.closest(roots);
      if (parent) changed.add(parent);
      for (const node of addedNodes) {
        if (node.nodeType !== 1) continue;
        if (node.matches(roots)) changed.add(node);
        node.querySelectorAll(roots).forEach(root => changed.add(root));
      }
    }
    if (changed.size) refresh(changed);
  }).observe(document, {
    childList: true, subtree: true, characterData: true,
    attributes: true, attributeFilter: ["role", "aria-describedby", "data-state", "data-menu-row-content"],
  });
  refresh(document.querySelectorAll(roots));
}
