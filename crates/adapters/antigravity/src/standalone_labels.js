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
function labelScope(el, text, attr) {
  if (!el?.matches || !el.closest) return "";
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
function effortLabel(s) {
  return modelAliases(s).replace(/(^|[ (])(Extra High|XHigh|High|Medium|Low)(\)?)$/, (_, space, level, end) =>
    space + (CCA_DICT[level] || level) + end);
}
function modelAliases(s) {
  return s.replace(/\bOrchestrator \([^()]{1,46}\)/g, alias => translateValue(alias) || alias);
}
function durationLabel(s) {
  const units = { day:"天", d:"天", hour: CCA_TW?"小時":"小时", h:CCA_TW?"小時":"小时",
    minute:CCA_TW?"分鐘":"分钟", m:CCA_TW?"分鐘":"分钟", second:"秒", s:"秒", w:CCA_TW?"週":"周" };
  return s.replace(/(\d+)\s*(days?|hours?|minutes?|seconds?|[wdhms])\b(?:,?\s*(?=\d))?/g,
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
  if (normal && /^(?:You have used some of your |Resets? in )/.test(text)) {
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
  if (/(?:High|Medium|Low)\)?$/.test(text) && el.closest("[data-model],[data-testid='model-selector-orchestrator-model'],[data-testid='sidecar-model-option'],[data-testid='new-sidecar-model']")) {
    const next = effortLabel(text);
    if (next !== text) return source.replace(text, () => next);
  }
  return normal;
}
