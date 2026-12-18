// SPDX-License-Identifier: AGPL-3.0-only
// Injected inside the isolated preload closure. A label exemption applies to a
// single kind of ancestor, never to a whole subtree or to an editable value.
const FIELD_SELECTORS = [
  "input[data-testid='settings-search-input']", "input[data-testid='dictation-languages-search-input']",
  "input[data-testid='marketplace-search-bundles']", "input[data-testid='project-selector-search']",
  "[data-testid='project-selector-search'] input", "input[data-testid='fastpick-input']",
  "input[data-testid='customizations-search']", "[data-testid='customizations-search'] input",
  "input[data-testid='browser-url-input']",
  "input[data-testid^='new-tab-search']", "input[data-testid='new-sidecar-name']",
  "textarea[data-testid='new-sidecar-prompt']", "textarea[data-testid='schedule-editor-prompt']",
  "input[aria-label='Search shortcuts']", "input[aria-label='Find']",
].join(",");
const FEEDBACK_HINTS = new Set([
  "Describe the bug you encountered...", "Please list the steps to reproduce the issue",
  "Describe the feature you would like to see...", "Describe your auth or billing issue...",
  "Describe your Remote Control issue...", "Enter your feedback here...",
]);
// Chromium caches the name derived from a placeholder until the next focus
// event. The five forms reuse a textarea, so keep its accessible name current.
const feedbackNames = new WeakMap();
function syncFeedbackName(el) {
  const owned = feedbackNames.get(el);
  const current = el.getAttribute("aria-label");
  if (current !== null && current !== owned) {
    feedbackNames.delete(el);
    return;
  }
  const rec = translatedAttrOriginals.get(el)?.get("placeholder");
  if (rec && FEEDBACK_HINTS.has(rec.orig) && el.getAttribute("placeholder") === rec.applied &&
      !el.hasAttribute("aria-labelledby") && !el.labels?.length) {
    if (current !== rec.applied) el.setAttribute("aria-label", rec.applied);
    feedbackNames.set(el, rec.applied);
  } else if (owned !== undefined) {
    if (current === owned) el.removeAttribute("aria-label");
    feedbackNames.delete(el);
  }
}
const EXEMPTIONS = {
  field: ["input", "textarea", "[role='textbox']"],
  editorLabel: ["[contenteditable='']", "[contenteditable='true']", "[contenteditable='plaintext-only']",
    "[contenteditable]:not([contenteditable='false'])", "[role='textbox']"],
  response: ["[data-testid='agent-response']"],
  row: [".conversation-row-sidebar", "[data-testid='conversation-row-sidebar']", "[data-testid='conversation-row-history']"],
  crumb: ["[data-testid='breadcrumb-segment']", "[data-testid='breadcrumb-collapsible-label']"],
  projectAction: ["[data-project-name]"],
  answerMarker: ["[data-testid='agent-response']", ".prose", ".markdown-body", "[data-markdown-root]",
    "[data-testid='planner-response-text']", "[data-testid*='planner-response-text']"],
  builtinReadme: [".prose", ".markdown-body", "[data-markdown-root]"],
  updateNotice: [".prose", ".markdown-body", "[data-markdown-root]"],
  table: ["[data-testid='agent-response']", "[data-testid='planner-response-text']",
    "[data-testid*='planner-response-text']", ".prose", ".markdown-body", "[data-markdown-root]"],
};
const OTHER_BLOCKS = new Map();
function mayCross(el, kind, leaf) {
  const exceptions = EXEMPTIONS[kind];
  if (!exceptions || !el.matches || !el.matches(exceptions.join(","))) return false;
  if (kind === "field" || kind === "editorLabel") {
    if (el !== leaf) return false;
  }
  if (kind !== "editorLabel" && (el.isContentEditable || el.hasAttribute("contenteditable"))) return false;
  if (!OTHER_BLOCKS.has(kind)) {
    OTHER_BLOCKS.set(kind, CCA_MANDATORY_SKIP_SELECTORS.filter(s => !exceptions.includes(s)).join(","));
  }
  return !el.matches(OTHER_BLOCKS.get(kind)) && !VALID_EXTRA_SKIP_SELECTORS.some(s => el.matches(s));
}

// Read the source we still own when checking a field after an attribute change.
// React can reuse a textarea when switching between feedback categories.
function originalAttr(el, key) {
  const val = el.getAttribute(key), rec = translatedAttrOriginals?.get(el)?.get(key);
  return rec && rec.applied === val ? rec.orig : val;
}
function fieldLabel(el, attr, source) {
  if (attr === "aria-label" && /^(Message input|Ask a side question|Side question message)$/.test(source) &&
      el.matches("[contenteditable][role='textbox'],[contenteditable][role='combobox']")) return "editorLabel";
  if (!el.matches("input,textarea")) return "";
  if (attr === "aria-label" && /^(Voice volume|Chime volume|Background|Foreground|Accent|SSH host|Gemini API key)$/.test(source)) return "field";
  if (attr === "placeholder" && source === "Enter API key" && el.matches("[data-testid='gemini-api-key-input']")) return "field";
  if (el.matches("textarea") && FEEDBACK_HINTS.has(source) &&
      el.closest("[data-testid='settings-main-scroller'],[role='dialog']")) return "field";
  if (attr === "placeholder" && /^(?:Find|Search or enter a URL|Search tabs, files and more|Search customizations\.\.\.)$/.test(source)) return "field";
  if (el.matches(FIELD_SELECTORS) || ["Find","Search shortcuts"].includes(originalAttr(el,"aria-label"))) return "field";
  return "";
}
const TOOL_ROW = "[data-step-index] .group.select-none.min-h-8";
const TOOL_GROUP = "[data-testid='tool-group-collapsible']";
const WORK_HEADER = "[data-testid='worked-for-collapsible']";
const PLAN_CHIP = "[data-testid='step-plan-chip']";
const SECTION = "[data-testid='section-header']";
const SIDE_ROW = "[data-testid='conversation-row-sidebar'],[data-testid='conversation-row-history'],.conversation-row-sidebar";
const TIMESTAMP = "[data-screenshot-volatile].tabular-nums";
const DIFF_BUTTON = "button.group.relative.overflow-hidden.rounded-md";
const MORE_OPTION = "[role='option'].text-muted-foreground.cursor-pointer";
const BUILTIN_READMES = [
  "Swarm Plugin",
  "Find and organize your Google Drive. Search across your files, tidy up folders, share them with the right people, and download or export them as PDF, CSV, or Markdown.",
];
function readmeLabel(node) {
  const el = node.parentElement;
  if (!el?.closest("[data-testid='plugin-detail'] section[aria-label]")) return null;
  // Markdown soft breaks can be rendered as extra text nodes. Only translate
  // a known complete paragraph, never user-authored snippets or link text.
  const parts = Array.from(el.childNodes).filter(n => !projectionProbes.has(n));
  if (!parts.every(n => n.nodeType === 3 || n.localName === "br")) return null;
  const original = parts.map(n => n.nodeType === 3 ? originalText(n) : " ").join("");
  const normalized = original.replace(/[\u200B\uFEFF]/g, "").trim().replace(/\s+/g, " ");
  const source = BUILTIN_READMES.find(s => s === normalized);
  if (!source || !CCA_DICT[source]) return null;
  return node === parts.find(n => n.nodeType === 3 && originalText(n).trim()) ? CCA_DICT[source] : "";
}
const EXIT_LABEL = /(?:^|[·•]\s*)Exited with code -?\d+$/;
const OUTPUT_TOKENS = "[data-step-index] span.ml-1.flex.items-center.text-sm.text-gray-500";
const UPDATE_NOTICE = /^(?:Upgrade to (?:Antigravity\b|v?\d)|Antigravity (?:is now available to Google Workspace accounts\.|Backend v?\d)|today to get all of the capabilities!$)/;
function labelScope(el, text, attr) {
  if (!el?.matches || !el.closest) return "";
  if (!attr && /^(?:tokens|\d+)$/.test(text) && el.matches(OUTPUT_TOKENS) && isOutputCount(el)) return "response";
  // Only allow the release notice through the notification's Markdown wrapper.
  // Message, editor, filename and code protections still apply.
  if (!attr && UPDATE_NOTICE.test(text) && el.closest("[data-testid='toast-notification']")) return "updateNotice";
  if (attr) {
    const field = fieldLabel(el,attr,text);
    if (field) return field;
    if (attr === "aria-label" && text === "Table options" && el.matches("button[data-testid='markdown-table-menu']")) return "table";
    if (text === "Project Settings" && el.closest("[data-testid='project-selector-item-settings']")) return "projectAction";
    if (attr === "aria-label" && /^(?:Archive conversation|More options|New Conversation|Project options|Pin conversation|Unpin conversation|Snooze conversation|Wake now)$/.test(text)
        && el.matches("button,[role='button']")) return "row";
    if (attr === "aria-label" && text.startsWith("Conversation: ") && el.closest("[data-testid='breadcrumb-segment']")) return "crumb";
  }
  if (/^(Projects|Conversations|Pinned|Agents|Pinned Conversations)$/.test(text) &&
      el.closest(SECTION + " h2") && el.closest(SECTION)?.getAttribute("data-title") === text) return "section";
  if (/^\d+[smhdw]$/.test(text) && el.matches(TIMESTAMP) &&
      el.closest(SIDE_ROW + ",[data-testid^='fastpick-item-']")) return "row";
  if (text === "Customizations" && el.closest("[data-testid='breadcrumb-segment']:not([aria-current='page'])") &&
      el.ownerDocument?.querySelector("[data-testid='plugin-detail'],[data-testid='customizations-installed'],[data-testid='customizations-marketplace']")) return "crumb";
  if (text === "Google Drive" && el.closest("[data-testid='breadcrumb-segment']") &&
      el.ownerDocument?.querySelector("[data-testid='plugin-detail']")) return "crumb";
  if (!attr && el.closest("[data-testid='plugin-detail'] section[aria-label]")) return "builtinReadme";
  if (!el.closest("[data-testid='agent-response']")) return "";
  // The shadow projection probe can follow the answer. :last-child is not stable.
  if (!attr && /^\(Recommended\)(?:\s|$)/.test(text) &&
      el.closest("[data-testid='ask-question-entry-readonly'] > :nth-child(2)")) return "answerMarker";
  if (attr === "aria-label" && /^Plan, \d+ of \d+ steps? done$/.test(text) &&
      el.matches("[data-testid='step-plan'] > ol")) return "response";
  if (text === "Review" && el.closest("button[data-testid='changed-files-card-review']")) return "response";
  if (/^\d+ files? changed$/.test(text) && el.closest("[data-testid='changed-files-card-header']")) return "response";
  if (/^(Worked|Working)( for .+)?$/.test(text) && el.closest(WORK_HEADER)) return "response";
  if (/^\d+\/\d+ steps?\b/.test(text) && el.closest(PLAN_CHIP)) return "response";
  if (/^(?:Explored|Ran|Edited)\b/.test(text) && el.closest(TOOL_GROUP)) return "response";
  if (/^(\d+ questions?|questions?|s)$/.test(text) && el.matches("[data-step-index] .border-b > span") &&
      el.parentElement.parentElement?.querySelector("[data-testid='ask-question-entry-readonly']")) return "response";
  if (el.closest(TOOL_ROW)) {
    if (/^(?:Ran|Analyzed|Created|Edited|Searched|Checked task|Running|Searching|Analyzing|Creating|Editing)$/.test(text) &&
        el.matches("span.text-muted-foreground:first-child,span.text-muted-foreground:first-child *")) return "response";
    if (EXIT_LABEL.test(text) && !el.closest(".font-mono,[data-uri]")) return "response";
    if (/^(?:Notification timeout reached|Checked task .+|.+ finished|.+: Notification timeout reached)$/.test(text)
        && el.matches(".truncate,.text-muted-foreground,span,span *")) return "response";
  }
  return "";
}

function labelTemplate(key, fields) {
  const value = CCA_DICT[key];
  if (!value) return null;
  // Never re-interpret a filename, email, title or key binding as replacement syntax.
  return value.replace(/\{(\w+)\}/g, (token, name) => fields[name] ?? token);
}
// Max may also be part of a product name. Accept it as a standalone
// control or a parenthesized level, never as the last word of a name.
const EFFORT_SUFFIX = /(^|[ (])(Extra [Hh]igh|XHigh|High|Medium|Low|Minimal|Extra|Max)(\)?)$/;
function effortLabel(s) {
  return modelAliases(s).replace(EFFORT_SUFFIX, (match, space, level, end) => {
    if (level === "Max" && space && !(space === "(" && end === ")")) return match;
    return space + (CCA_DICT[level] || level) + end;
  });
}
function modelAliases(s) {
  return s.replace(/\bOrchestrator \([^()]{1,46}\)/g, alias => translateValue(alias) || alias);
}
function durationLabel(s) {
  const units = { day:"天", d:"天", hour: CCA_TW?"小時":"小时", h:CCA_TW?"小時":"小时",
    minute:CCA_TW?"分鐘":"分钟", m:CCA_TW?"分鐘":"分钟", second:"秒", s:"秒", w:CCA_TW?"週":"周" };
  return s.replace(/less than a minute/g, CCA_TW ? "不到 1 分鐘" : "不到 1 分钟")
    .replace(/(\d+)\s*(days?|hours?|minutes?|seconds?|[wdhms])\b(?:,?\s*(?:and\s+)?(?=\d))?/g,
    (token, number, unit, offset) => {
      const label = units[unit.length === 1 ? unit : unit.replace(/s$/, "")];
      return number + " " + label + (/\d/.test(s[offset + token.length] || "") ? " " : "");
    });
}
function attributeLabel(text) {
  let match;
  if ((match = /^(Remove shortcut|Shortcut) (.+?) for (.+)$/.exec(text))) {
    return labelTemplate(match[1] + " {shortcut} for {action}", {
      shortcut:match[2], action:translateValue(match[3]) || match[3],
    });
  }
  if ((match = /^Add shortcut for (.+)$/.exec(text))) {
    return labelTemplate("Add shortcut for {action}", {action:translateValue(match[1]) || match[1]});
  }
  if ((match = /^(Install|Details for|Close|Conversation:) (.+)$/.exec(text))) {
    const key = match[1] + (/^(Close|Conversation:)$/.test(match[1]) ? " {title}" : " {name}");
    const name = /^(Install|Details for)$/.test(match[1]) && match[2].startsWith('Google ') ? CCA_DICT[match[2]] || match[2] : match[2];
    return labelTemplate(key, {title:match[2],name});
  }
  if ((match = /^Select model, current: (.+)$/.exec(text))) {
    return labelTemplate("Select model, current: {model}", {model:effortLabel(match[1])});
  }
  return null;
}
function originalText(node) {
  const rec = translatedTextOriginals?.get(node);
  return rec && node.nodeValue === rec.applied ? rec.orig : node.nodeValue;
}

// The standalone renderer supplies compact K/M in the context popover, but
// plain integers (sometimes grouped) in its budget tables and tool results.
const TOKEN_NUMBER = /^(?:\d{1,3}(?:,\d{3})+|\d+)(?:(?:\.\d+)?[kKmMbB])?$/;
const TOKEN_UNITS = { K: 1e3, M: 1e6, B: 1e9 };
function tokenNumber(text) {
  if (!TOKEN_NUMBER.test(text)) return text;
  const suffix = text.slice(-1).toUpperCase();
  const scale = TOKEN_UNITS[suffix];
  const n = Math.round(Number((scale ? text.slice(0, -1) : text).replace(/,/g, "")) * (scale || 1));
  if (!Number.isSafeInteger(n)) return text;
  // The context panel rounds before rendering. Never invent an exact count
  // from a compact value such as 6.6K. Budgets and tool counts supply integers.
  if (n < 1e4) return scale ? text.slice(0, -1) + suffix : n.toLocaleString("en-US");
  // Promote rounded 1000K/1000M to the next unit as well.
  const unit = n >= 999950000 ? "B" : n >= 999950 ? "M" : "K";
  return Math.round(n / (TOKEN_UNITS[unit] / 10)) / 10 + unit;
}
function isOutputCount(el) {
  const parts = Array.from(el.childNodes).filter(n => n.nodeType === 3).map(originalText);
  return parts.length === 2 && /^\d+$/.test(parts[0]) && parts[1] === " tokens";
}
// Project and workspace settings mount the same budget card without the
// global settings ID. Limit the match to its breakdown, excluding sibling
// skill lists and other tabular numbers (e.g. file sizes and prices).
function isTokenBudget(el) {
  if (el.closest("#customizations-token-usage")) return true;
  const section = el.closest("section[aria-label]");
  if (section && originalAttr(section, "aria-label") === "Context usage") return true;
  const card = el.closest("div.mt-4 > div.flex.flex-col.gap-3");
  if (!card) return false;
  if (card.closest("[data-testid='project-customizations-content']")) return true;
  const intro = card.parentElement.previousElementSibling?.querySelector(":scope > p.text-muted-foreground");
  return !!intro && Array.from(intro.childNodes).some(n => n.nodeType === 3 &&
    originalText(n).startsWith("The breakdown below shows token usage from customizations"));
}
// The 2.40 context popover rounds 6,648 to "6.6K" before applying the
// locale. Its three breakdown rows still have the integer props. Only
// return those numbers from the page, never the component or its contents.
function contextBreakdown() {
  const lists = document.querySelectorAll("[data-testid='context-usage-panel'] > dl");
  if (lists.length !== 1) return;
  const list = lists[0];
  const key = Object.keys(list).find(k => k.startsWith("__reactProps$"));
  const rows = key && list[key]?.children;
  if (!Array.isArray(rows) || rows.length !== 3) return;
  const parts = rows.map(r => r?.props?.tokens);
  if (parts.every(n => Number.isSafeInteger(n) && n >= 0)) return parts;
}
const watchedMeters = new WeakSet();
function exactContextCount(el, node, text) {
  if (!/^(?:[1-9](?:\.\d)?|10)K$/.test(text) || typeof require !== "function") return;
  const panel = el.closest("[data-testid='context-usage-panel']");
  const dl = panel.querySelector(":scope > dl");
  if (!dl || dl.querySelectorAll(":scope > dd").length !== 3) return;
  let values;
  try {
    values = require("electron").contextBridge?.executeInMainWorld?.({func: contextBreakdown});
  } catch { return; }
  if (!Array.isArray(values) || values.length !== 3 ||
      !values.every(n => Number.isSafeInteger(n) && n >= 0)) return;
  // Two successive counts can have identical rounded labels. Their bar
  // widths change even when React leaves all the text nodes untouched.
  const bar = panel.querySelector(":scope > [role='img']");
  if (bar && !watchedMeters.has(bar)) {
    watchedMeters.add(bar);
    new MutationObserver(() => scanSubtree(panel)).observe(bar, {
      attributes:true, attributeFilter:["style"], subtree:true,
    });
  }
  const [instructions, conversation, free] = values;
  const used = instructions + conversation;
  let n;
  if (el.matches("dd")) {
    n = values[Array.from(dl.querySelectorAll(":scope > dd")).indexOf(el)];
  } else {
    const pair = Array.from(el.childNodes).filter(t => t.nodeType === 3 && TOKEN_NUMBER.test(originalText(t).trim()));
    if (pair.length !== 2) return;
    if (node === pair[0]) n = used;
    // At the limit the total could be smaller than the amount used.
    if (node === pair[1] && free > 0) n = used + free;
  }
  if (n >= 1000 && n < 10000 && (n / 1000).toFixed(1).replace(/\.0$/, "") + "K" === text) {
    return n.toLocaleString("en-US");
  }
}
function tokenLabel(el, text, attr, node) {
  // Keep the display unit even when an older verified overlay spells it out.
  if (text === "/ 1M tokens") return "/ 1M Token";
  if (attr === "title" && text.endsWith(" tokens")) {
    const label = /^(Rules|Skills|MCP [Tt]ools): ([\d,.]+[kKmMbB]?) tokens$/.exec(text);
    if (label && TOKEN_NUMBER.test(label[2])) {
      const count = tokenNumber(label[2]);
      const sample = translateValue(label[1] + ": 0 tokens");
      return sample ? sample.replace("0", count) : (CCA_DICT[label[1]] || label[1]) + "：" + count + " Token";
    }
  }
  if (attr) return null;
  if (/^(?:Exceeded the (?:rules|customization) token budget|(?:All|\d+) tools? in this MCP server)/.test(text)) {
    return text.replace(/\(([\d,]+) tokens\)/, (_,n) => "(" + tokenNumber(n) + " Token)");
  }
  if (!TOKEN_NUMBER.test(text) && !/^(?:of|tokens|Free|\d+% used)$/.test(text)) return null;
  if (el.closest("[data-testid='context-usage-panel']")) {
    if (text === "Free" && el.matches("dt")) return CCA_DICT.Remaining;
    if (text.endsWith("% used")) return "已使用 " + text.slice(0, -5);
    if (el.matches("span.text-muted-foreground,dd.tabular-nums")) {
      return text === "of" ? "/" : text === "tokens" ? "Token" :
        (exactContextCount(el, node, text) ?? tokenNumber(text));
    }
  }
  if (el.matches(OUTPUT_TOKENS) && isOutputCount(el)) return text === "tokens" ? "Token" : tokenNumber(text);
  if (!TOKEN_NUMBER.test(text) || !el.matches("span.tabular-nums,h2 > span.text-muted-foreground")) return null;
  return isTokenBudget(el) ? tokenNumber(text) : null;
}

// React renders these counters as adjacent Text nodes. Keep every node in place
// so a count or plural change remains under React's ownership.
function counterLabel(el, node, text) {
  const isDiff = el.matches(DIFF_BUTTON);
  // The closed-shadow check can insert its own <template> between visits
  // to the singular noun and its plural suffix.
  const parts = Array.from(el.childNodes).filter(n => !projectionProbes.has(n));
  if (!parts.every(n => n.nodeType === 3)) return null;
  const original = parts.map(originalText), joined = original.join("");
  const i = parts.indexOf(node);
  if (el.matches(MORE_OPTION)) {
    if (parts.length !== 3 || !/^Show [\d,]+ more\.\.\.$/.test(joined)) return null;
    const value = translateValue(joined);
    if (!value || !value.includes(original[1])) return null;
    const [prefix, suffix] = value.split(original[1]);
    return i === 0 ? prefix : i === 2 ? suffix : null;
  }
  if (isDiff) {
    const match = /^\+(\d+) more lines?$/.exec(joined);
    if (!match) return null;
    const formatted = labelTemplate("{count} more lines", {count:match[1]});
    if (parts.length === 1) return formatted;
    if (!formatted || original[0] !== "+" || !/^\d+$/.test(original[1])) return null;
    if (i === 0) return formatted.slice(0, formatted.indexOf(match[1]));
    if (i === 1) return null;
    return i === 2 ? formatted.slice(formatted.indexOf(match[1]) + match[1].length) : "";
  }
  if (parts.length < 2 || !/^\d+ questions?$/.test(joined)) return null;
  const value = translateValue(joined);
  if (!value || !value.startsWith(original[0])) return null;
  return i === 1 ? value.slice(original[0].length) : i > 1 ? "" : null;
}
function standaloneValue(node, source, attr, normal, scope) {
  const el = attr ? node : node.parentElement;
  if (!el?.matches || !el.closest) return normal;
  const text = source.trim();
  const token = tokenLabel(el, text, attr, node);
  if (token != null && token !== text) return source.replace(text, () => token);
  // An older verified overlay may translate the separate budget suffix with
  // a classifier. Keep React's spacing and punctuation as separate nodes.
  if (!attr && normal && (text === "tokens (" || text === "tokens)") &&
      el.matches("span.tabular-nums,h2 > span.text-muted-foreground") && isTokenBudget(el)) {
    return normal.replace(/[个個] (?=Token\b)/, "");
  }
  // When Markdown emphasizes the version it owns a separate element. Derive
  // both fragments from the same pack rule, leaving that element untouched.
  if (scope === "updateNotice" && !normal) {
    const tail = "today to get all of the capabilities!";
    const prefix = "Antigravity is now available to Google Workspace accounts. Upgrade to";
    if (text === "Upgrade to Antigravity" || text === prefix || text === tail) {
      const sample = text === "Upgrade to Antigravity" ? text + " 0.0.0" : prefix + " 0.0.0 " + tail;
      const parts = translateValue(sample)?.split("0.0.0");
      if (parts?.length === 2) return parts[text === tail ? 1 : 0];
    }
  }
  if (scope === "builtinReadme") return readmeLabel(node);
  if (scope === "row" && !attr && /^\d+[smhdw]$/.test(text)) return durationLabel(text).replace(" ","");
  if (scope === "answerMarker") {
    return source.replace("(Recommended)", () => CCA_DICT["(Recommended)"] || "(Recommended)");
  }
  if (scope === "response") {
    if (!attr && /^(?:question|s)$/.test(text)) return counterLabel(el,node,text);
    if (EXIT_LABEL.test(text)) return source.replace(/Exited with code -?\d+$/, exit => translateValue(exit) || exit);
    if (text === "Created") return CCA_DICT["Created item"] || normal;
    const m = /^(?:Checked task (.+)|(.+?) finished|(.+?): Notification timeout reached)$/.exec(text);
    if (m) return labelTemplate(m[1] ? "Checked task {task}" : m[2] ? "{task} finished" : "{task}: Notification timeout reached",
      {task:m[1] || m[2] || m[3]});
  }
  if (normal && text.startsWith("Models within this group:")) return modelAliases(normal).replace(/, /g,"、");
  if (normal && /^(?:You have (?:used (?:some|all) of|reached) your |Resets? in |Refreshes in )/.test(text)) {
    return durationLabel(normal).replace(/(分钟|分鐘|小时|小時|秒|天|周|週) (?=后重置|後重設)/g, "$1");
  }
  if (attr === "aria-label" && !normal) {
    if (text.endsWith(" header") && el.matches(".browser-hole-opaque[tabindex]")) {
      const panel = CCA_DICT[text.slice(0, -7)];
      if (panel) return labelTemplate("{panel} header", {panel});
    }
    if (text.startsWith("Add ") && el.closest("[data-testid='customizations-marketplace']")) {
      return labelTemplate("Add {name}", {name:text.slice(4)});
    }
    return attributeLabel(text);
  }
  if (attr) return normal;
  if ((text === "Show" || text === "more...") && el.matches(MORE_OPTION)) return counterLabel(el,node,text) ?? normal;
  if (/^(\+|more|lines?|)$/.test(text) && el.matches(DIFF_BUTTON)) return counterLabel(el,node,text) ?? normal;
  if (/^plan$/i.test(text) && !el.closest("[data-testid='settings-main-scroller']") &&
      !el.parentElement?.querySelector?.("#models-plan")) return CCA_DICT["Task plan"] || normal;
  if (/^compact$/i.test(text) && !el.closest("[data-testid='settings-main-scroller']")) return CCA_DICT["Compress conversation"] || normal;
  if (text === "New" && el.closest("[data-testid^='model-selector-'] .rounded-full")) return CCA_DICT["New model"] || normal;
  if (text === "at" && el.closest("[data-testid='automation-schedule-editor']")) return CCA_DICT["at time"] || normal;
  if (/^\d{1,2}:\d\d\s*[AP]M$/.test(text) && el.closest("[data-testid='schedule-time'],[data-testid='automation-schedule-editor'],[role='option']")) {
    return text.replace(/^(\d{1,2}):(\d\d)\s*([AP])M$/, (_,h,m,a) => String(Number(h)%12+(a==="P"?12:0)).padStart(2,"0")+":"+m);
  }
  if (EFFORT_SUFFIX.test(text) && el.closest("[data-model],[data-testid='model-selector-orchestrator-model'],[data-testid='sidecar-model-option'],[data-testid='new-sidecar-model']")) {
    const next = effortLabel(text);
    if (next !== text) return source.replace(text, () => next);
  }
  return normal;
}
