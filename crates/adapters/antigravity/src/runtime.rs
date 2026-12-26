//! Antigravity Desktop DOM localization runtime codegen and sentinel block management.
//!
//! Renders the self-contained, Shadow-DOM-aware DOM localization script wrapped in
//! `/* CCA_I18N_BEGIN */ ... /* CCA_I18N_END */` markers for injection into `preload.js`.
//! Strictly isolates mandatory user-content zones (`<pre>`, `<code>`, `.monaco-editor`,
//! `[data-testid='user-input-step']`, `[data-testid='planner-response-text']`, etc.) from
//! optional external pack selectors.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;

use i18n_pack::LocalizationPack;

use crate::{AntigravityError, BrandTitleMode, Result};

pub const CCA_I18N_BEGIN: &str = "/* CCA_I18N_BEGIN */";
pub const CCA_I18N_END: &str = "/* CCA_I18N_END */";

// Full standalone App UI shell plus Base UI / Radix portals mounted on `body.theme-standalone`,
// relying on `DEFAULT_CONTENT_SKIP_SELECTORS` (which isolates user messages, planner responses,
// sidebar conversation rows, project names, breadcrumbs, code/diff/file viewers, and terminals)
// to keep user content strictly untouched while translating all application chrome.
const STANDALONE_APP_CHROME_SELECTORS: &[&str] = &[
    "body.theme-standalone > #root .agy-shell",
    "body.theme-standalone [data-testid='settings-main-scroller']",
    "body.theme-standalone [data-testid='settings-sidebar']",
    "body.theme-standalone [data-testid='settings-search-results']",
    "body.theme-standalone [data-testid='settings-search-empty']",
    "body.theme-standalone [data-base-ui-portal]",
    "body.theme-standalone [data-radix-popper-content-wrapper]",
    "body.theme-standalone [data-slot$='-overlay']",
    "body.theme-standalone [role='dialog']",
    "body.theme-standalone [role='alertdialog']",
    "body.theme-standalone [role='menu']",
    "body.theme-standalone [role='menubar']",
    "body.theme-standalone [role='listbox']",
    "body.theme-standalone [role='tooltip']",
    "body.theme-standalone [data-testid='toast-notification']",
    "body.theme-standalone [data-testid='toast-permission']",
    "body.theme-standalone [data-cca-i18n-scope]",
    "body.theme-standalone [data-testid^='window-control-']",
];

pub(crate) const DEFAULT_CONTENT_SKIP_SELECTORS: &[&str] = &[
    "script",
    "style",
    "noscript",
    "[data-testid='automation-instructions-text']",
    "[data-testid='automation-command-text']",
    "[data-testid='automation-name']",
    "[data-testid='sidebar-agent-hover-card-title']",
    "[data-testid='sidebar-agent-hover-card-description']",
    "[data-testid='chat-composer-context-files']",
    "[data-testid='chat-composer-attachment']",
    "pre",
    "code",
    "kbd",
    "samp",
    "textarea",
    "input",
    "[contenteditable='']",
    "[contenteditable='true']",
    "[contenteditable='plaintext-only']",
    "[contenteditable]:not([contenteditable='false'])",
    "[role='textbox']",
    ".monaco-editor",
    ".xterm",
    ".cm-editor",
    "[data-message-content]",
    "[data-message-id]",
    "[data-message-role]",
    "user-input-step",
    ".user-input-step",
    "[data-user-input-step]",
    "[data-testid='user-input-step']",
    "[data-testid*='user-input-step']",
    ".user-message-content",
    "planner-response-text",
    ".planner-response-text",
    "[data-planner-response-text]",
    "[data-testid='planner-response-text']",
    "[data-testid*='planner-response-text']",
    "user-message",
    ".user-message",
    "assistant-message",
    ".assistant-message",
    ".message-content",
    ".chat-message",
    ".prose",
    ".markdown-body",
    "[data-markdown-root]",
    "[data-file-tree]",
    "[role='tree']",
    "[role='treeitem']",
    "[data-breadcrumb]",
    ".breadcrumb-segment",
    "[data-project-label]",
    ".conversation-row-sidebar",
    "[data-uri][data-quotable-inline]",
    "[data-cca-no-i18n]",
    "[data-testid='conversation-row-sidebar']",
    "[data-testid='conversation-row-history']",
    "[data-project-name]",
    "[data-testid='project-header-name']",
    "[data-testid='project-header-machine']",
    "[data-testid='user-message']",
    "[data-testid='user-message-bubble']",
    "[data-testid='user-message-content']",
    ".agy-user-bubble",
    "[data-testid='agent-message-bubble']",
    "[data-testid='agent-response']",
    "[data-testid='progress-update-response-text']",
    "[data-testid='teammate-message-bubble']",
    "[data-testid='voice-transcript-card']",
    "[data-testid='topic-route-thought-summary']",
    "[data-testid='breadcrumb-segment']",
    "[data-testid='breadcrumb-collapsible-label']",
    "[data-testid='standalone-terminal-view']",
    "[data-testid='terminal-tab-surface']",
    "[data-testid='csv-file-viewer']",
    "[data-testid='code-gutter-diff']",
    "[data-testid='file-title-name']",
    "[data-testid='doc-row-title']",
    "[data-testid='inline-artifact-comment-quote']",
    "[data-testid='inline-artifact-comment-body']",
    "[data-testid='vcs-commit-message']",
    "[data-testid='automation-instructions-markdown']",
];

fn brand_mode_token(mode: BrandTitleMode) -> &'static str {
    match mode {
        BrandTitleMode::English => "english",
        BrandTitleMode::Hidden => "hidden",
        BrandTitleMode::Translated => "translated",
    }
}

/// Render the self-contained, sentinel-wrapped JS runtime injected into Antigravity's `preload.js`.
/// Uses `serde_json` encoding for all dictionaries and selector lists so no raw unescaped strings
/// can corrupt JS syntax.
pub fn render_antigravity_i18n_runtime(
    pack: &LocalizationPack,
    brand_title_mode: BrandTitleMode,
) -> Result<(String, usize, usize)> {
    render_antigravity_i18n_runtime_for_shell(pack, brand_title_mode, false)
}

pub(crate) fn render_antigravity_i18n_runtime_for_shell(
    pack: &LocalizationPack,
    brand_title_mode: BrandTitleMode,
    standalone_app: bool,
) -> Result<(String, usize, usize)> {
    let mut dict = BTreeMap::new();
    let mut seen_scopes: BTreeMap<String, (String, String)> = BTreeMap::new();
    for entry in &pack.entries {
        let trimmed_source = entry.source.trim().to_owned();
        if let Some((prev_scope, prev_target)) = seen_scopes.get(&trimmed_source) {
            if prev_target != &entry.target {
                return Err(AntigravityError::InvalidPack(format!(
                    "Antigravity 扁平 DOM 词典不支持跨作用域同源异译：源文 '{}' 在作用域 '{}' ('{}') 与 '{}' ('{}') 存在冲突译文",
                    entry.source, prev_scope, prev_target, entry.scope, entry.target
                )));
            }
        } else {
            seen_scopes.insert(trimmed_source, (entry.scope.clone(), entry.target.clone()));
        }
        dict.insert(entry.source.clone(), entry.target.clone());
    }
    // Keep mandatory built-in user-content exclusions (including `[data-testid='user-input-step']`
    // and `[data-testid='planner-response-text']`) STRICTLY SEPARATE from external pack selectors!
    // Even if an external pack passes or bypasses syntax checks with a browser-unsupported selector,
    // mandatory built-in protection ALWAYS executes independently and can NEVER be broken.
    let mandatory_selectors: Vec<String> = DEFAULT_CONTENT_SKIP_SELECTORS
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let mut extra_selectors: Vec<String> = Vec::new();
    for sel in &pack.content_skip_selectors {
        let trimmed = sel.trim();
        if trimmed.is_empty()
            || !i18n_pack::is_valid_css_selector(trimmed)
            || mandatory_selectors
                .iter()
                .any(|existing| existing == trimmed)
            || extra_selectors.iter().any(|existing| existing == trimmed)
        {
            continue;
        }
        extra_selectors.push(trimmed.to_string());
    }
    let total_skip_count = mandatory_selectors.len() + extra_selectors.len();

    let pattern_defs: Vec<(&str, &str)> = pack
        .dynamic_patterns
        .iter()
        .map(|p| (p.pattern.as_str(), p.replacement.as_str()))
        .collect();
    let dict_json =
        serde_json::to_string(&dict).map_err(|e| AntigravityError::InvalidPack(e.to_string()))?;
    let patterns_json = serde_json::to_string(&pattern_defs)
        .map_err(|e| AntigravityError::InvalidPack(e.to_string()))?;
    let mandatory_json = serde_json::to_string(&mandatory_selectors)
        .map_err(|e| AntigravityError::InvalidPack(e.to_string()))?;
    let extra_json = serde_json::to_string(&extra_selectors)
        .map_err(|e| AntigravityError::InvalidPack(e.to_string()))?;
    let version_json = serde_json::to_string(&pack.pack_version)
        .map_err(|e| AntigravityError::InvalidPack(e.to_string()))?;
    let mode_json = serde_json::to_string(brand_mode_token(brand_title_mode))
        .map_err(|e| AntigravityError::InvalidPack(e.to_string()))?;
    let brand_suffix = if standalone_app { "App" } else { "IDE" };
    let app_chrome_query = if standalone_app {
        STANDALONE_APP_CHROME_SELECTORS.join(",")
    } else {
        String::new()
    };
    let app_chrome_json = serde_json::to_string(&app_chrome_query)
        .map_err(|e| AntigravityError::InvalidPack(e.to_string()))?;

    let standalone_labels = if standalone_app {
        include_str!("standalone_labels.js")
    } else {
        ""
    };
    let traditional = pack.locale.is_traditional();
    let script = format!(
        r#"{begin}
;(function(){{
  "use strict";
  try {{
    const CCA_TW = {traditional};
    const CCA_PACK_VERSION = {version_json};
    const CCA_BRAND_MODE = {mode_json};
    const CCA_DICT = {dict_json};
    const CCA_PATTERN_DEFS = {patterns_json};
    const CCA_MANDATORY_SKIP_SELECTORS = {mandatory_json};
    const CCA_EXTRA_SKIP_SELECTORS = {extra_json};
    if (typeof globalThis === "undefined") return;
    if (globalThis.__CCA_AG_I18N_KEY__ === CCA_PACK_VERSION + ":" + CCA_BRAND_MODE) return;
    globalThis.__CCA_AG_I18N_KEY__ = CCA_PACK_VERSION + ":" + CCA_BRAND_MODE;

    const CCA_PATTERNS = [];
    for (let i = 0; i < CCA_PATTERN_DEFS.length; i++) {{
      try {{
        const def = CCA_PATTERN_DEFS[i];
        if (Array.isArray(def) && typeof def[0] === "string" && typeof def[1] === "string") {{
          CCA_PATTERNS.push({{ re: new RegExp(def[0]), rep: def[1] }});
        }}
      }} catch (_) {{}}
    }}

    const MANDATORY_SKIP_QUERY = CCA_MANDATORY_SKIP_SELECTORS.join(",");
    const VALID_EXTRA_SKIP_SELECTORS = CCA_EXTRA_SKIP_SELECTORS.filter((sel) => {{
      if (typeof sel !== "string" || !sel.trim()) return false;
      try {{
        if (typeof document !== "undefined" && document.documentElement) {{
          if (typeof document.documentElement.matches === "function") {{
            document.documentElement.matches(sel);
          }} else if (typeof document.documentElement.closest === "function") {{
            document.documentElement.closest(sel);
          }}
        }}
        return true;
      }} catch (_) {{
        return false;
      }}
    }});
    const BRAND_TEXT = "Antigravity";
    const BRAND_ZH = "\u53cd\u91cd\u529b {brand_suffix}";
    const APP_CHROME_QUERY = {app_chrome_json};
    const closedShadowRoots = typeof WeakMap !== "undefined" ? new WeakMap() : null;
    // All HTML elements permitted by DOM §4.8 to host a ShadowRoot (plus autonomous custom
    // elements containing `-`). Because a main-world `attachShadow({{ mode: "closed" }})` root
    // is unobservable from an isolated preload world (`host.shadowRoot === null` and
    // `child.assignedSlot === null`), light-DOM children of these tags can only be rewritten
    // when the immediate projection is verified.
    const SHADOW_CAPABLE_BUILTIN_TAGS = new Set([
      "article",
      "aside",
      "blockquote",
      "body",
      "div",
      "footer",
      "h1",
      "h2",
      "h3",
      "h4",
      "h5",
      "h6",
      "header",
      "main",
      "nav",
      "p",
      "section",
      "span",
    ]);
    const CCA_VERIFIED_UI_SCOPE_SELECTORS = [
      "[data-cca-i18n-scope]",
      "[role='menubar']",
      "[role='menu']",
      "[role='toolbar']",
      "[role='tablist']",
      "[role='dialog']",
      "[role='alertdialog']",
      "[role='navigation']",
      "[role='status']",
      "menu",
      "dialog",
      ".part.titlebar",
      ".part.activitybar",
      ".part.statusbar",
      ".menubar",
      ".monaco-menu",
      ".context-view",
      ".quick-input-widget",
      ".monaco-dialog-box",
      ".notifications-toasts",
      ".notifications-center",
      ".settings-editor",
      ".composite.title",
      ".tabs-and-actions-container",
    ];
    const VERIFIED_UI_SCOPE_QUERY = CCA_VERIFIED_UI_SCOPE_SELECTORS.join(",");

    function findClosedAssignedSlot(host, child) {{
      if (!closedShadowRoots || !host || !child) return null;
      const sr = closedShadowRoots.get(host);
      if (!sr || typeof sr.querySelectorAll !== "function") return null;
      try {{
        const slots = sr.querySelectorAll("slot");
        for (let i = 0; i < slots.length; i++) {{
          const s = slots[i];
          if (typeof s.assignedNodes === "function") {{
            const assigned = s.assignedNodes();
            for (let j = 0; j < assigned.length; j++) {{
              if (assigned[j] === child) return s;
            }}
          }}
        }}
      }} catch (_) {{}}
      return null;
    }}

    function isShadowCapableHostTag(el) {{
      if (!el || el.nodeType !== 1) return false;
      const name = (typeof el.localName === "string"
        ? el.localName
        : (typeof el.tagName === "string" ? el.tagName : "")).toLowerCase();
      if (!name) return false;
      return name.indexOf("-") !== -1 || SHADOW_CAPABLE_BUILTIN_TAGS.has(name);
    }}

    function isInsideVerifiedUiScope(el) {{
      if (!el || el.nodeType !== 1) return false;
      let cur = el;
      let steps = 0;
      while (cur && steps < 128) {{
        steps++;
        if (cur.nodeType === 1) {{
          if (matchesSkipSelectorSelf(cur)) return false;
          try {{
            if (typeof cur.matches === "function" && cur.matches(VERIFIED_UI_SCOPE_QUERY)) {{
              return true;
            }}
            if (typeof cur.getAttribute === "function") {{
              if (cur.getAttribute("data-cca-i18n-scope") !== null) return true;
              const role = cur.getAttribute("role");
              if (role) {{
                const r = String(role).trim().toLowerCase();
                if (
                  r === "menubar" || r === "menu" || r === "toolbar" || r === "tablist" ||
                  r === "dialog" || r === "alertdialog" || r === "navigation" || r === "status"
                ) {{
                  return true;
                }}
              }}
            }}
          }} catch (_) {{}}
        }}
        cur = getComposedParent(cur);
      }}
      return false;
    }}

    // A document-scoped, non-inheriting size distinguishes a direct light child
    // from a marker projected through an opaque slot. ResizeObserver reports the change
    // even when a different JavaScript world attaches a closed root without a
    // light-DOM mutation. Idle discovery neither inserts nodes nor measures layout.
    const projectionProbes = new WeakSet();
    const hostWitnesses = new WeakMap();
    let witnessSheet, witnessSize, witnessSlotPrefix;
    let scanProofs = null;
    function installWitnessStyle(host) {{
      const doc = host.ownerDocument;
      if (!witnessSheet) {{
        const nonce = new Uint32Array(4);
        doc.defaultView.crypto.getRandomValues(nonce);
        const id = nonce.join("-");
        witnessSlotPrefix = "cca-projection-" + id + "-";
        witnessSize = "--cca-projection-" + id;
        doc.defaultView.CSS.registerProperty({{ name: witnessSize, syntax: "<length>", inherits: false, initialValue: "0px" }});
        const sheet = new doc.defaultView.CSSStyleSheet();
        sheet.replaceSync(':has(>template[slot^="' + witnessSlotPrefix + '"]) {{' + witnessSize + ':1px!important}}');
        witnessSheet = sheet;
      }}
      const root = host.getRootNode();
      const scope = root && root.host ? root : doc;
      if (!scope.adoptedStyleSheets.includes(witnessSheet)) {{
        scope.adoptedStyleSheets = [...scope.adoptedStyleSheets, witnessSheet];
      }}
    }}
    function readPlainWitness(host, witness) {{
      if (witness.probe.parentNode !== host || host.isConnected === false || host.ownerDocument !== document) return false;
      try {{
        // The page can move this host into a different open shadow tree or
        // replace that tree's adopted sheets without replacing its children.
        installWitnessStyle(host);
        const computed = host.ownerDocument.defaultView.getComputedStyle(witness.probe);
        return computed.width === "1px" && witness.probe.getClientRects().length !== 0;
      }} catch (_) {{
        return false;
      }}
    }}

    function provesPlainHost(host) {{
      let witness = hostWitnesses.get(host);
      if (!witness) {{
        const doc = host.ownerDocument;
        let probe;
        try {{
          installWitnessStyle(host);
          const nonce = new Uint32Array(4);
          doc.defaultView.crypto.getRandomValues(nonce);
          const stamp = nonce.join("-");
          probe = doc.createElement("template");
          probe.setAttribute("slot", witnessSlotPrefix + stamp);
          probe.setAttribute("aria-hidden", "true");
          probe.style.cssText = "all:initial!important;display:block!important;position:fixed!important;" +
            "left:0!important;top:0!important;width:var(" + witnessSize + ")!important;height:1px!important;" +
            "visibility:hidden!important;pointer-events:none!important;contain:strict!important";
          // Inherit from the actual flat parent. A manually assigned marker inherits
          // zero from the closed slot, even when the page projects every child.
          probe.style.setProperty(witnessSize, "inherit", "important");
          projectionProbes.add(probe);
          const observer = new ResizeObserver(() => {{
            if (hostWitnesses.get(host) !== witness) return;
            const plain = readPlainWitness(host, witness);
            if (witness.plain !== plain) {{
              witness.plain = plain;
              scanSubtree(host);
            }}
          }});
          witness = {{ probe, observer, plain: false }};
          hostWitnesses.set(host, witness);
          host.appendChild(probe);
          observer.observe(probe);
          witness.plain = readPlainWitness(host, witness);
          return witness.plain;
        }} catch (_) {{
          if (probe && probe.parentNode === host) host.removeChild(probe);
          return false;
        }}
      }}
      // Synchronous custom-element reactions may redistribute siblings before an
      // observer delivery. The first read in each write pass must see the current tree.
      return readPlainWitness(host, witness);
    }}

    function hasUnverifiableShadowProjection(node, verifiedAppChrome) {{
      if (!node) return false;
      if (node.assignedSlot) return false;
      // An element explicitly targeting a named slot whose `assignedSlot` cannot be read
      // is either unslotted or projected into a closed ShadowRoot: fail closed.
      if (node.nodeType === 1 && typeof node.hasAttribute === "function" && node.hasAttribute("slot")) {{
        const p = node.parentElement;
        if (!p || !findClosedAssignedSlot(p, node)) return true;
      }}
      const parent = node.parentElement;
      if (!parent || parent.nodeType !== 1) return false;
      // Direct light-DOM child of a known closed ShadowRoot host: if unassigned, skip.
      if (closedShadowRoots && closedShadowRoots.has(parent)) {{
        return !findClosedAssignedSlot(parent, node);
      }}
      // Direct light-DOM child of an open ShadowRoot host that is NOT assigned to any slot
      // is unrendered light DOM: skip rewriting.
      if (parent.shadowRoot) {{
        return true;
      }}
      if (isShadowCapableHostTag(parent)) {{
        const root = parent.getRootNode ? parent.getRootNode() : null;
        if (!verifiedAppChrome && parent !== document.body && !(root && root.host) &&
            !isInsideVerifiedUiScope(parent)) return true;
        if (!scanProofs || !scanProofs.has(parent)) {{
          if (!provesPlainHost(parent)) return true;
          if (scanProofs) scanProofs.add(parent);
        }}
      }}
      return false;
    }}

    function getComposedParent(node) {{
      if (!node) return null;
      if (node.assignedSlot) return node.assignedSlot;
      if (node.parentElement) {{
        const closedSlot = findClosedAssignedSlot(node.parentElement, node);
        if (closedSlot) return closedSlot;
        return node.parentElement;
      }}
      if (node.parentNode) {{
        if (node.parentNode.nodeType === 1) return node.parentNode;
        if (node.parentNode.host) return node.parentNode.host;
      }}
      const root = typeof node.getRootNode === "function" ? node.getRootNode() : null;
      if (root && root !== node && root.host) return root.host;
      return null;
    }}

    function matchesSkipSelectorSelf(el) {{
      if (!el || el.nodeType !== 1) return false;
      try {{
        if (el.isContentEditable === true) return true;
        if (typeof el.getAttribute === "function") {{
          const ce = el.getAttribute("contenteditable");
          if (ce !== null && String(ce).trim().toLowerCase() !== "false") {{
            return true;
          }}
          const role = el.getAttribute("role");
          if (role && String(role).trim().toLowerCase() === "textbox") {{
            return true;
          }}
        }}
      }} catch (_) {{}}
      if (typeof el.matches === "function") {{
        if (MANDATORY_SKIP_QUERY) {{
          try {{
            if (el.matches(MANDATORY_SKIP_QUERY)) return true;
          }} catch (_) {{
            for (let i = 0; i < CCA_MANDATORY_SKIP_SELECTORS.length; i++) {{
              try {{
                if (el.matches(CCA_MANDATORY_SKIP_SELECTORS[i])) return true;
              }} catch (__) {{}}
            }}
          }}
        }}
        for (let i = 0; i < VALID_EXTRA_SKIP_SELECTORS.length; i++) {{
          try {{
            if (el.matches(VALID_EXTRA_SKIP_SELECTORS[i])) return true;
          }} catch (_) {{}}
        }}
        return false;
      }}
      // Fallback for mock DOMs implementing `closest` without `matches`.
      if (MANDATORY_SKIP_QUERY && typeof el.closest === "function") {{
        try {{
          if (el.closest(MANDATORY_SKIP_QUERY)) return true;
        }} catch (_) {{
          for (let i = 0; i < CCA_MANDATORY_SKIP_SELECTORS.length; i++) {{
            try {{
              if (el.closest(CCA_MANDATORY_SKIP_SELECTORS[i])) return true;
            }} catch (__) {{}}
          }}
        }}
      }}
      if (typeof el.closest === "function") {{
        for (let i = 0; i < VALID_EXTRA_SKIP_SELECTORS.length; i++) {{
          try {{
            if (el.closest(VALID_EXTRA_SKIP_SELECTORS[i])) return true;
          }} catch (_) {{}}
        }}
      }}
      return false;
    }}

    const MAX_COMPOSED_ANCESTOR_STEPS = 4096;
    {standalone_labels}
    function isSkippedNode(startNode, scope = "") {{
      if (!startNode) return true;
      if (startNode.isConnected === false) return true;
      const el = startNode.nodeType === 1 ? startNode : startNode.parentElement;
      const verifiedAppChrome = Boolean(APP_CHROME_QUERY && el && el.closest(APP_CHROME_QUERY));
      if (APP_CHROME_QUERY && !verifiedAppChrome) return true;
      // An unmarked navigation button can contain a user-supplied conversation title.
      if (verifiedAppChrome && scope !== "section" && scope !== "row" && el.closest("[role='navigation'] button:not([data-testid]),[role='navigation'] [role='button']:not([data-testid])")) return true;
      let cur = startNode;
      const path = [];
      while (cur) {{
        if (path.length >= MAX_COMPOSED_ANCESTOR_STEPS ||
            (cur.nodeType === 1 && matchesSkipSelectorSelf(cur) &&
             !(APP_CHROME_QUERY && scope && mayCross(cur, scope, el)))) return true;
        path.push(cur);
        cur = getComposedParent(cur);
      }}
      // Verify the outside boundary before touching any candidate within it.
      for (let i = path.length - 1; i >= 0; i--) {{
        if (hasUnverifiableShadowProjection(path[i], verifiedAppChrome)) return true;
      }}
      return false;
    }}

    function isSkippedElement(el) {{
      return isSkippedNode(el);
    }}

    function applyPatternReplacement(template, match) {{
      return template.replace(/\$([1-9$])/g, (_, token) => {{
        if (token === "$") return "$";
        const idx = Number(token);
        return match[idx] !== undefined ? match[idx] : "";
      }});
    }}

    // UI components alternate typography and inject line breaks between words. Do not
    // guess when two differently written keys normalize to different translations.
    const normalizeLabel = s => s.replace(/[‘’]/g, "'").replace(/[“”]/g, '"')
      .replace(/…/g, "...").replace(/\s+/g, " ").toLowerCase();
    const variants = new Map();
    for (const [source, target] of Object.entries(CCA_DICT)) {{
      const k = normalizeLabel(source.trim());
      variants.set(k, variants.has(k) && variants.get(k) !== target ? null : target);
    }}
    function translateValue(raw) {{
      if (typeof raw !== "string") return null;
      const trimmed = raw.trim();
      if (!trimmed) return null;
      if (trimmed === BRAND_TEXT) {{
        if (CCA_BRAND_MODE === "english") return null;
        if (CCA_BRAND_MODE === "hidden") return "";
        if (CCA_BRAND_MODE === "translated") return raw.replace(BRAND_TEXT, () => BRAND_ZH);
      }}
      if (Object.prototype.hasOwnProperty.call(CCA_DICT, trimmed)) {{
        const mapped = CCA_DICT[trimmed];
        if (mapped && mapped !== trimmed) {{
          return raw.replace(trimmed, () => mapped);
        }}
      }}
      if (APP_CHROME_QUERY && trimmed.length <= 1600 && trimmed.length > 2) {{
        const mapped = variants.get(normalizeLabel(trimmed));
        if (mapped && mapped !== trimmed) return raw.replace(trimmed, () => mapped);
      }}
      if (CCA_PATTERNS.length > 0 && trimmed.length <= 240) {{
        for (let i = 0; i < CCA_PATTERNS.length; i++) {{
          const rule = CCA_PATTERNS[i];
          const m = rule.re.exec(trimmed);
          if (m) {{
            const mapped = applyPatternReplacement(rule.rep, m);
            if (mapped && mapped !== trimmed) {{
              return raw.replace(trimmed, () => mapped);
            }}
          }}
        }}
      }}
      return null;
    }}

    const translatedTextOriginals = typeof WeakMap !== "undefined" ? new WeakMap() : null;
    const translatedAttrOriginals = typeof WeakMap !== "undefined" ? new WeakMap() : null;

    function restoreTextNodeIfOwned(node) {{
      if (!translatedTextOriginals || !node) return;
      const rec = translatedTextOriginals.get(node);
      if (rec && node.nodeValue === rec.applied) {{
        node.nodeValue = rec.orig;
      }}
      if (rec) translatedTextOriginals.delete(node);
    }}

    function restoreElementAttrsIfOwned(el) {{
      if (!translatedAttrOriginals || !el || el.nodeType !== 1) return;
      const map = translatedAttrOriginals.get(el);
      if (!map) return;
      for (const [attr, rec] of map.entries()) {{
        if (el.getAttribute && el.getAttribute(attr) === rec.applied) {{
          if (scanProofs) scanProofs = new WeakSet();
          el.setAttribute(attr, rec.orig);
        }}
      }}
      translatedAttrOriginals.delete(el);
    }}

    function applyTextNode(node) {{
      if (!node || !node.parentNode) return;
      const prev = node.nodeValue;
      const raw = APP_CHROME_QUERY ? originalText(node) : prev;
      const normal = translateValue(raw);
      const scope = APP_CHROME_QUERY && labelScope(node.parentElement, raw.trim(), "");
      const next = APP_CHROME_QUERY ? standaloneValue(node, raw, "", normal, scope) : normal;
      if (next === null && !translatedTextOriginals.has(node)) return;
      // Walk the full composed tree (including `<slot>` projection via `assignedSlot` and
      // ShadowRoot hosts) so user messages slotted into a protected Web Component zone are
      // NEVER translated — and previously translated UI nodes moved into a protected slot
      // safely restore their original text when still owned by this runtime.
      if (isSkippedNode(node, scope) || (APP_CHROME_QUERY && next === null)) {{
        restoreTextNodeIfOwned(node);
        return;
      }}
      if (next !== null && next !== prev) {{
        node.nodeValue = next;
        if (translatedTextOriginals) {{
          translatedTextOriginals.set(node, {{ orig: raw, applied: next }});
        }}
      }}
    }}

    function applyElement(el) {{
      if (!el || el.nodeType !== 1) return;
      const attrs = ["title", "aria-label", "placeholder"];
      if (!el.shadowRoot && !closedShadowRoots.has(el) && !translatedAttrOriginals.has(el) &&
          !attrs.some(attr => el.getAttribute?.(attr))) return;
      const canReact = (el.localName || "").includes("-") || (el.hasAttribute && el.hasAttribute("is"));
      for (const attr of attrs) {{
        const val = el.getAttribute && el.getAttribute(attr);
        if (val) {{
          const raw = APP_CHROME_QUERY ? originalAttr(el, attr) : val;
          const normal = translateValue(raw);
          const scope = APP_CHROME_QUERY && labelScope(el, raw.trim(), attr);
          const next = APP_CHROME_QUERY ? standaloneValue(el, raw, attr, normal, scope) : normal;
          const map = translatedAttrOriginals?.get(el);
          if (next === null && !map?.has(attr)) continue;
          if (isSkippedNode(el, scope) || (APP_CHROME_QUERY && next === null)) {{
            const rec = map?.get(attr);
            if (rec && val === rec.applied) el.setAttribute(attr, rec.orig);
            map?.delete(attr);
            continue;
          }}
          if (next !== null && next !== val) {{
            // A custom element can synchronously attach a closed root or reparent itself
            // from attributeChangedCallback. Drop earlier proofs before the application runs.
            const previousParent = canReact && el.parentNode;
            if (canReact && scanProofs) scanProofs = new WeakSet();
            el.setAttribute(attr, next);
            if (translatedAttrOriginals) {{
              let map = translatedAttrOriginals.get(el);
              if (!map) {{
                map = new Map();
                translatedAttrOriginals.set(el, map);
              }}
              map.set(attr, {{ orig: raw, applied: next }});
            }}
            if (canReact && isSkippedElement(el)) {{
              restoreElementAttrsIfOwned(el);
              if (previousParent) scanSubtree(previousParent);
              break;
            }}
          }}
        }}
      }}
      if (APP_CHROME_QUERY && el.localName === "textarea" && !canReact) syncFeedbackName(el);
      if (el.shadowRoot) {{
        trackObservedRoot(el.shadowRoot);
        if (!observedRoots || !observedRoots.has(el.shadowRoot)) {{
          observeRoot(el.shadowRoot);
        }} else {{
          // Re-scan already-observed ShadowRoot when its host is reparented out of a
          // protected zone or re-attached after detach.
          scanSubtree(el.shadowRoot);
        }}
      }}
      if (closedShadowRoots && closedShadowRoots.has(el)) {{
        const csr = closedShadowRoots.get(el);
        if (csr) {{
          trackObservedRoot(csr);
          if (!observedRoots || !observedRoots.has(csr)) {{
            observeRoot(csr);
          }} else {{
            scanSubtree(csr);
          }}
        }}
      }}
    }}

    const observedRoots = typeof WeakSet !== "undefined" ? new WeakSet() : null;
    const trackedShadowRefs = [];
    const trackedShadowSet = typeof WeakSet !== "undefined" ? new WeakSet() : null;
    function trackObservedRoot(root) {{
      if (!root || typeof WeakRef === "undefined") return;
      if (trackedShadowSet && trackedShadowSet.has(root)) return;
      if (trackedShadowSet) trackedShadowSet.add(root);
      trackedShadowRefs.push(new WeakRef(root));
    }}

    // Share proofs across a synchronous subtree walk, never across scans or observer turns.
    function scanSubtree(root, seen) {{
      if (scanProofs) return scanNodes(root, seen);
      scanProofs = new WeakSet();
      try {{
        scanNodes(root, seen);
      }} finally {{
        scanProofs = null;
      }}
    }}

    function scanNodes(root, seen) {{
      if (!root || typeof document === "undefined") return;
      const visited = seen || (typeof Set !== "undefined" ? new Set() : null);
      if (visited) {{
        if (visited.has(root)) return;
        visited.add(root);
      }}
      if (root.nodeType === 3) {{
        applyTextNode(root);
        return;
      }}
      const scanSlotted = (el) => {{
        if (!el || el.nodeType !== 1 || typeof el.assignedNodes !== "function") return;
        const tag = (typeof el.localName === "string" ? el.localName : (el.tagName || "")).toLowerCase();
        if (tag !== "slot") return;
        try {{
          const assigned = el.assignedNodes({{ flatten: true }});
          for (let i = 0; i < assigned.length; i++) {{
            scanSubtree(assigned[i], visited);
          }}
        }} catch (_) {{}}
      }};
      if (root.nodeType === 1) {{
        applyElement(root);
        scanSlotted(root);
      }}
      const walker = document.createTreeWalker(root, 5);
      let node = walker.nextNode();
      while (node) {{
        if (node.nodeType === 3) applyTextNode(node);
        else if (node.nodeType === 1) {{
          applyElement(node);
          scanSlotted(node);
        }}
        node = walker.nextNode();
      }}
    }}

    // Incremental, time-sliced, starvation-free adaptive-backoff open ShadowRoot discovery:
    // keeps isolated-world main-world `attachShadow` responsive (~40 ms after boot or DOM
    // activity, even under continuous DOM churn) while bounding idle CPU cost on large static
    // DOMs and holding only WeakRefs so detached hosts are garbage-collected promptly.
    let discoveryTimer = null;
    let discoveryDueAt = 0;
    let discoveryActiveWalker = null;
    let discoveryRootQueue = [];
    let discoveryFoundNew = false;
    let discoveryDirty = true;
    let discoveryIdlePasses = 0;
    const CHUNK_ELEMENT_BUDGET = 256;
    const CHUNK_TIME_BUDGET_MS = 1.5;

    function nowMs() {{
      return typeof performance !== "undefined" && typeof performance.now === "function"
        ? performance.now()
        : Date.now();
    }}

    function inspectHostShadow(el) {{
      if (!el || el.nodeType !== 1) return false;
      const sr = el.shadowRoot || (closedShadowRoots ? closedShadowRoots.get(el) : null);
      if (!sr) return false;
      const wasTracked = trackedShadowSet ? trackedShadowSet.has(sr) : true;
      if (wasTracked && observedRoots && observedRoots.has(sr)) return false;
      if (isSkippedElement(el)) return false;
      trackObservedRoot(sr);
      if (!observedRoots || !observedRoots.has(sr)) {{
        observeRoot(sr);
        discoveryRootQueue.push(sr);
        return true;
      }}
      if (!wasTracked) {{
        discoveryRootQueue.push(sr);
        return true;
      }}
      return false;
    }}

    function scheduleDiscovery(delayMs) {{
      if (typeof setTimeout !== "function") return;
      const targetDue = nowMs() + delayMs;
      if (discoveryTimer !== null) {{
        // Never cancel and push out an already-imminent timer (prevents starvation under churn).
        if (discoveryDueAt <= targetDue + 5) return;
        if (typeof clearTimeout === "function") {{
          clearTimeout(discoveryTimer);
          discoveryTimer = null;
        }}
      }}
      discoveryDueAt = targetDue;
      discoveryTimer = setTimeout(() => {{
        discoveryTimer = null;
        discoveryDueAt = 0;
        runDiscoverySlice();
      }}, delayMs);
      if (discoveryTimer && typeof discoveryTimer.unref === "function") {{
        discoveryTimer.unref();
      }}
      if (typeof window !== "undefined") {{
        window.__ccaShadowDiscoveryTimer = discoveryTimer;
      }}
    }}

    function wakeDiscoverySoon() {{
      discoveryDirty = true;
      discoveryIdlePasses = 0;
      scheduleDiscovery(40);
    }}

    function startDiscoveryPass() {{
      discoveryRootQueue = [];
      discoveryActiveWalker = null;
      discoveryFoundNew = false;
      discoveryDirty = false;
      if (typeof document !== "undefined" && document.documentElement) {{
        discoveryRootQueue.push(document.documentElement);
      }}
      let writeIdx = 0;
      for (let i = 0; i < trackedShadowRefs.length; i++) {{
        const ref = trackedShadowRefs[i];
        const sr = ref.deref();
        if (sr && sr.host && sr.host.isConnected !== false) {{
          trackedShadowRefs[writeIdx++] = ref;
          discoveryRootQueue.push(sr);
        }} else if (sr && trackedShadowSet) {{
          // Allow remounted hosts to re-register their ShadowRoot on subsequent attachment.
          trackedShadowSet.delete(sr);
        }}
      }}
      trackedShadowRefs.length = writeIdx;
    }}

    function runDiscoverySlice() {{
      try {{
        if (typeof document === "undefined" || !document.documentElement) return;
        if (!discoveryActiveWalker && discoveryRootQueue.length === 0) {{
          startDiscoveryPass();
        }}
        const started = nowMs();
        let visited = 0;
        while (visited < CHUNK_ELEMENT_BUDGET && (nowMs() - started) < CHUNK_TIME_BUDGET_MS) {{
          if (!discoveryActiveWalker) {{
            if (discoveryRootQueue.length === 0) break;
            const nextRoot = discoveryRootQueue.shift();
            if (!nextRoot) continue;
            if (nextRoot.nodeType === 1 && inspectHostShadow(nextRoot)) {{
              discoveryFoundNew = true;
            }}
            discoveryActiveWalker = document.createTreeWalker(nextRoot, 1);
          }}
          const el = discoveryActiveWalker.nextNode();
          if (!el) {{
            discoveryActiveWalker = null;
            continue;
          }}
          visited++;
          if (inspectHostShadow(el)) {{
            discoveryFoundNew = true;
          }}
        }}
        if (discoveryActiveWalker || discoveryRootQueue.length > 0) {{
          // Continue current pass in small non-blocking slices; yield longer when page is idle.
          scheduleDiscovery(discoveryDirty || discoveryFoundNew ? 16 : 64);
        }} else {{
          // Ensure no strong refs remain queued between passes.
          discoveryRootQueue = [];
          discoveryActiveWalker = null;
          if (discoveryFoundNew || discoveryDirty) {{
            discoveryIdlePasses = 0;
            scheduleDiscovery(40);
          }} else {{
            discoveryIdlePasses = Math.min(discoveryIdlePasses + 1, 6);
            const backoff = Math.min(40 * Math.pow(2, discoveryIdlePasses), 2500);
            scheduleDiscovery(backoff);
          }}
        }}
      }} catch (_) {{}}
    }}

    const OBSERVED_ATTR_FILTER = (() => {{
      const set = new Set([
        "title",
        "aria-label",
        "placeholder",
        "slot",
        "class",
        "id",
        "role",
        "contenteditable",
        "data-title",
        "data-step-index",
        "data-screenshot-volatile",
        "data-model",
        "aria-current",
        "aria-labelledby",
      ]);
      // Frameworks can reuse a node and change only its scope attributes.
      // Observe the built-in selectors too, even when a pack adds no extra ones.
      const attrRe = /\[([a-zA-Z][a-zA-Z0-9_-]*)/g;
      for (const selector of [MANDATORY_SKIP_QUERY, APP_CHROME_QUERY, VERIFIED_UI_SCOPE_QUERY, ...VALID_EXTRA_SKIP_SELECTORS]) {{
        let m;
        while ((m = attrRe.exec(selector)) !== null) {{
          set.add(m[1].toLowerCase());
        }}
      }}
      return Array.from(set);
    }})();

    function observeRoot(root) {{
      if (!root || (observedRoots && observedRoots.has(root))) return;
      if (observedRoots) observedRoots.add(root);
      if (root.host) trackObservedRoot(root);
      if (typeof root.addEventListener === "function") {{
        root.addEventListener("slotchange", (ev) => {{
          try {{
            const slot = ev && ev.target;
            if (slot && typeof slot.assignedNodes === "function") {{
              const assigned = slot.assignedNodes({{ flatten: true }});
              for (let i = 0; i < assigned.length; i++) {{
                scanSubtree(assigned[i]);
              }}
            }}
          }} catch (_) {{}}
        }}, true);
      }}
      scanSubtree(root);
      if (typeof MutationObserver === "function") {{
        const obs = new MutationObserver((records) => {{
          let sawStructural = false;
          for (const rec of records) {{
            if (rec.type === "characterData") {{
              applyTextNode(rec.target);
            }} else if (rec.type === "attributes") {{
              if (
                rec.attributeName === "title" ||
                rec.attributeName === "aria-label" ||
                rec.attributeName === "placeholder"
              ) {{
                applyElement(rec.target);
              }} else {{
                // Protection/slot/role/class attributes affect the entire descendant subtree
                // (restoring owned translations when entering a protected zone, or translating
                // when leaving one).
                scanSubtree(rec.target);
              }}
              sawStructural = true;
            }} else if (rec.addedNodes) {{
              const witness = hostWitnesses.get(rec.target);
              if (witness && witness.probe.parentNode !== rec.target) {{
                witness.observer.disconnect();
                // Recover after framework reconciliation. A page that removes just
                // our marker opts this host out until it supplies fresh content.
                if (Array.from(rec.addedNodes).some(n => !projectionProbes.has(n))) {{
                  hostWitnesses.delete(rec.target);
                }}
                scanSubtree(rec.target);
              }}
              // Our own structural changes must not wake discovery.
              if (Array.from(rec.addedNodes).every(n => projectionProbes.has(n)) &&
                  Array.from(rec.removedNodes || []).every(n => projectionProbes.has(n))) continue;
              sawStructural = true;
              for (const n of rec.addedNodes) scanSubtree(n);
            }}
          }}
          if (sawStructural) {{
            wakeDiscoverySoon();
          }}
        }});
        obs.observe(root, {{
          subtree: true,
          childList: true,
          characterData: true,
          attributes: true,
          attributeFilter: OBSERVED_ATTR_FILTER,
        }});
      }}
    }}

    if (typeof Element !== "undefined" && Element.prototype && Element.prototype.attachShadow && !Element.prototype.__ccaShadowHooked) {{
      const origAttachShadow = Element.prototype.attachShadow;
      Element.prototype.attachShadow = function(init) {{
        const sr = origAttachShadow.call(this, init);
        try {{
          if (closedShadowRoots && init && init.mode === "closed") {{
            closedShadowRoots.set(this, sr);
          }}
          observeRoot(sr);
        }} catch (_) {{}}
        return sr;
      }};
      Element.prototype.__ccaShadowHooked = true;
    }}

    if (typeof window !== "undefined" && typeof document !== "undefined") {{
      const boot = () => {{
        try {{
          if (document.documentElement) {{
            observeRoot(document.documentElement);
            wakeDiscoverySoon();
          }}
        }} catch (_) {{}}
      }};
      if (document.readyState === "loading") {{
        window.addEventListener("DOMContentLoaded", boot, {{ once: true }});
      }} else {{
        boot();
      }}
    }}
  }} catch (_) {{}}
}})();
{end}"#,
        begin = CCA_I18N_BEGIN,
        end = CCA_I18N_END,
    );

    Ok((script, dict.len(), total_skip_count))
}

/// Idempotently insert or replace the sentinel-delimited runtime block in `preload_source`.
/// Rejects malformed or unbalanced sentinel markers instead of duplicating code.
pub fn upsert_sentinel_block(preload_source: &str, runtime_block: &str) -> Result<(String, bool)> {
    let begin_count = preload_source.matches(CCA_I18N_BEGIN).count();
    let end_count = preload_source.matches(CCA_I18N_END).count();

    if begin_count == 0 && end_count == 0 {
        let mut updated = preload_source.to_string();
        if !updated.is_empty() && !updated.ends_with('\n') {
            updated.push('\n');
        }
        updated.push_str(runtime_block);
        updated.push('\n');
        return Ok((updated, true));
    }

    if begin_count != 1 || end_count != 1 {
        return Err(AntigravityError::CorruptSentinelBlock(format!(
            "检测到异常的汉化哨兵标记数量（begin={begin_count}, end={end_count}），已中止写入以避免重复注入。"
        )));
    }

    let begin_idx = preload_source.find(CCA_I18N_BEGIN).unwrap();
    let end_idx = preload_source.find(CCA_I18N_END).unwrap();
    if end_idx < begin_idx {
        return Err(AntigravityError::CorruptSentinelBlock(
            "汉化哨兵结束标记位于开始标记之前，已中止写入。".into(),
        ));
    }
    let end_after = end_idx + CCA_I18N_END.len();
    let mut updated = String::with_capacity(preload_source.len() + runtime_block.len());
    updated.push_str(&preload_source[..begin_idx]);
    updated.push_str(runtime_block);
    updated.push_str(&preload_source[end_after..]);

    let changed = updated != preload_source;
    Ok((updated, changed))
}

#[test]
fn standalone_runtime_uses_traditional_labels_for_both_regions() {
    use i18n_pack::{builtin_pack, PackLocale, TargetApp};

    for &locale in PackLocale::bundled() {
        let pack = builtin_pack(TargetApp::Antigravity, locale).unwrap();
        let (runtime, _, _) =
            render_antigravity_i18n_runtime_for_shell(&pack, BrandTitleMode::English, true)
                .unwrap();
        let expected = match locale {
            PackLocale::ZhCn => "const CCA_TW = false;",
            PackLocale::ZhTw | PackLocale::ZhHk => "const CCA_TW = true;",
        };
        assert!(runtime.contains(expected), "{locale:?}");
    }
}
