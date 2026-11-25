//! Antigravity Desktop pure-ASAR localization planner:
//! - Injects a self-contained, table-driven, Shadow-DOM-aware DOM localization runtime
//!   wrapped in explicit `/* CCA_I18N_BEGIN */ ... /* CCA_I18N_END */` sentinels into
//!   `app.asar`'s `preload.js` entrypoint.
//! - NEVER modifies the main binary (`Antigravity.exe` / `Electron Framework`).
//! - Strictly preserves `unpacked` files and symlinks via `asar-core`.
//! - Strictly isolates user content zones (`contentSkipSelectors`: `<pre>`, `<code>`,
//!   `.monaco-editor`, `.xterm`, `[data-message-content]`, `[data-file-tree]`, etc.).
//! - Supports idempotent updates and clean `BrandTitleMode` switching (`english` / `hidden` / `translated`).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeMap, HashMap};

use asar_core::{parse_asar_bytes, AsarPatchSpec};
use i18n_pack::js_lexer::{decode_js_string_token, tokenize_js, JsTok, JsTokKind};
use i18n_pack::{lint_pack, LocalizationPack, TargetApp};
use serde::{Deserialize, Serialize};

use crate::{AntigravityError, BrandTitleMode, Result};

pub const CCA_I18N_BEGIN: &str = "/* CCA_I18N_BEGIN */";
pub const CCA_I18N_END: &str = "/* CCA_I18N_END */";

const DEFAULT_CONTENT_SKIP_SELECTORS: &[&str] = &[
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
    "[data-file-tree]",
    "[data-breadcrumb]",
    "[data-cca-no-i18n]",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityAsarPatchPlan {
    #[serde(skip)]
    pub spec: AsarPatchSpec,
    pub preload_entry_path: String,
    pub brand_title_mode: BrandTitleMode,
    pub entry_count: usize,
    pub skip_selector_count: usize,
    pub already_up_to_date: bool,
    pub pack_version: String,
    pub pack_sha256: String,
}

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
    let mut dict = BTreeMap::new();
    for entry in &pack.entries {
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

    let dict_json =
        serde_json::to_string(&dict).map_err(|e| AntigravityError::InvalidPack(e.to_string()))?;
    let mandatory_json = serde_json::to_string(&mandatory_selectors)
        .map_err(|e| AntigravityError::InvalidPack(e.to_string()))?;
    let extra_json = serde_json::to_string(&extra_selectors)
        .map_err(|e| AntigravityError::InvalidPack(e.to_string()))?;
    let version_json = serde_json::to_string(&pack.pack_version)
        .map_err(|e| AntigravityError::InvalidPack(e.to_string()))?;
    let mode_json = serde_json::to_string(brand_mode_token(brand_title_mode))
        .map_err(|e| AntigravityError::InvalidPack(e.to_string()))?;

    let script = format!(
        r#"{begin}
;(function(){{
  "use strict";
  try {{
    const CCA_PACK_VERSION = {version_json};
    const CCA_BRAND_MODE = {mode_json};
    const CCA_DICT = {dict_json};
    const CCA_MANDATORY_SKIP_SELECTORS = {mandatory_json};
    const CCA_EXTRA_SKIP_SELECTORS = {extra_json};
    if (typeof globalThis === "undefined") return;
    if (globalThis.__CCA_AG_I18N_KEY__ === CCA_PACK_VERSION + ":" + CCA_BRAND_MODE) return;
    globalThis.__CCA_AG_I18N_KEY__ = CCA_PACK_VERSION + ":" + CCA_BRAND_MODE;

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
    const BRAND_ZH = "\u53cd\u91cd\u529b IDE";

    function isSkippedElement(el) {{
      let cur = el;
      while (cur) {{
        if (cur.nodeType === 1) {{
          try {{
            if (cur.isContentEditable === true) return true;
            if (typeof cur.getAttribute === "function") {{
              const ce = cur.getAttribute("contenteditable");
              if (ce !== null && String(ce).trim().toLowerCase() !== "false") {{
                return true;
              }}
              const role = cur.getAttribute("role");
              if (role && String(role).trim().toLowerCase() === "textbox") {{
                return true;
              }}
            }}
          }} catch (_) {{}}
          // 1. Mandatory built-in content-zone protection runs INDEPENDENTLY of external selectors.
          if (MANDATORY_SKIP_QUERY && typeof cur.closest === "function") {{
            try {{
              if (cur.closest(MANDATORY_SKIP_QUERY)) return true;
            }} catch (_) {{
              for (let i = 0; i < CCA_MANDATORY_SKIP_SELECTORS.length; i++) {{
                try {{
                  if (cur.closest(CCA_MANDATORY_SKIP_SELECTORS[i])) return true;
                }} catch (__) {{}}
              }}
            }}
          }}
          // 2. External pack selectors are queried individually so one unsupported selector can
          //    NEVER disrupt built-in isolation or other valid external selectors.
          if (typeof cur.closest === "function") {{
            for (let i = 0; i < VALID_EXTRA_SKIP_SELECTORS.length; i++) {{
              try {{
                if (cur.closest(VALID_EXTRA_SKIP_SELECTORS[i])) return true;
              }} catch (_) {{}}
            }}
          }}
        }}
        if (cur.parentElement) {{
          cur = cur.parentElement;
        }} else {{
          const root = typeof cur.getRootNode === "function" ? cur.getRootNode() : null;
          cur = root && root.host ? root.host : null;
        }}
      }}
      return false;
    }}

    function translateValue(raw) {{
      if (typeof raw !== "string") return null;
      const trimmed = raw.trim();
      if (!trimmed) return null;
      if (trimmed === BRAND_TEXT) {{
        if (CCA_BRAND_MODE === "english") return null;
        if (CCA_BRAND_MODE === "hidden") return "";
        if (CCA_BRAND_MODE === "translated") return raw.replace(BRAND_TEXT, BRAND_ZH);
      }}
      if (Object.prototype.hasOwnProperty.call(CCA_DICT, trimmed)) {{
        const mapped = CCA_DICT[trimmed];
        if (mapped && mapped !== trimmed) {{
          return raw.replace(trimmed, mapped);
        }}
      }}
      return null;
    }}

    function applyTextNode(node) {{
      if (!node || !node.parentNode) return;
      // Direct text children of an open ShadowRoot have `parentElement === null` and
      // `parentNode.host` pointing to the host element; check the host/parent skip chain!
      const ownerEl = node.parentElement || (node.parentNode && node.parentNode.host) || null;
      if (ownerEl && isSkippedElement(ownerEl)) return;
      const next = translateValue(node.nodeValue);
      if (next !== null && next !== node.nodeValue) {{
        node.nodeValue = next;
      }}
    }}

    function applyElement(el) {{
      if (!el || el.nodeType !== 1 || isSkippedElement(el)) return;
      for (const attr of ["title", "aria-label", "placeholder"]) {{
        const val = el.getAttribute && el.getAttribute(attr);
        if (val) {{
          const next = translateValue(val);
          if (next !== null && next !== val) {{
            el.setAttribute(attr, next);
          }}
        }}
      }}
      if (el.shadowRoot) {{
        observeRoot(el.shadowRoot);
      }}
    }}

    const observedRoots = typeof WeakSet !== "undefined" ? new WeakSet() : null;
    function scanSubtree(root) {{
      if (!root || typeof document === "undefined") return;
      if (root.nodeType === 3) {{
        applyTextNode(root);
        return;
      }}
      if (root.nodeType === 1) {{
        applyElement(root);
      }}
      const walker = document.createTreeWalker(root, 5);
      let node = walker.nextNode();
      while (node) {{
        if (node.nodeType === 3) applyTextNode(node);
        else if (node.nodeType === 1) applyElement(node);
        node = walker.nextNode();
      }}
    }}

    function observeRoot(root) {{
      if (!root || (observedRoots && observedRoots.has(root))) return;
      if (observedRoots) observedRoots.add(root);
      scanSubtree(root);
      if (typeof MutationObserver === "function") {{
        const obs = new MutationObserver((records) => {{
          for (const rec of records) {{
            if (rec.type === "characterData") {{
              applyTextNode(rec.target);
            }} else if (rec.addedNodes) {{
              for (const n of rec.addedNodes) scanSubtree(n);
            }}
          }}
        }});
        obs.observe(root, {{ subtree: true, childList: true, characterData: true }});
      }}
    }}

    if (typeof Element !== "undefined" && Element.prototype && Element.prototype.attachShadow && !Element.prototype.__ccaShadowHooked) {{
      const origAttachShadow = Element.prototype.attachShadow;
      Element.prototype.attachShadow = function(init) {{
        const sr = origAttachShadow.call(this, init);
        try {{ observeRoot(sr); }} catch (_) {{}}
        return sr;
      }};
      Element.prototype.__ccaShadowHooked = true;
    }}

    if (typeof window !== "undefined" && typeof document !== "undefined") {{
      const boot = () => {{
        try {{
          if (document.documentElement) observeRoot(document.documentElement);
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

fn normalize_archive_rel_path(base_dir: &str, raw_rel: &str) -> Option<String> {
    let cleaned = raw_rel.trim().replace('\\', "/");
    if cleaned.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    if !base_dir.is_empty() {
        for seg in base_dir.split('/').filter(|s| !s.is_empty()) {
            parts.push(seg.to_string());
        }
    }
    for seg in cleaned.trim_start_matches('/').split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other.to_string()),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RhsTok {
    Ident(String),
    Str(String),
    DirnameTemplate(String),
    Punct(char),
}

fn decode_js_string_literal(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next()? {
                '\\' => out.push('\\'),
                '\'' => out.push('\''),
                '"' => out.push('"'),
                '`' => out.push('`'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

fn tokenize_preload_rhs(rhs: &str) -> Option<Vec<RhsTok>> {
    let bytes = rhs.as_bytes();
    let mut i = 0usize;
    let mut toks = Vec::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b == b'\'' || b == b'"' {
            let q = b;
            let start = i + 1;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == q {
                    break;
                }
                i += 1;
            }
            if i >= bytes.len() {
                return None;
            }
            let decoded = decode_js_string_literal(&rhs[start..i])?;
            toks.push(RhsTok::Str(decoded));
            i += 1;
            continue;
        }
        if b == b'`' {
            let start = i + 1;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'`' {
                    break;
                }
                i += 1;
            }
            if i >= bytes.len() {
                return None;
            }
            let inner = &rhs[start..i];
            i += 1;
            if !inner.contains("${") {
                toks.push(RhsTok::Str(decode_js_string_literal(inner)?));
            } else if let Some(rest) = inner
                .strip_prefix("${__dirname}")
                .or_else(|| inner.strip_prefix("${import.meta.dirname}"))
            {
                if rest.contains("${") {
                    return None;
                }
                toks.push(RhsTok::DirnameTemplate(decode_js_string_literal(rest)?));
            } else {
                return None;
            }
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' || b == b'$' {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
            {
                i += 1;
            }
            toks.push(RhsTok::Ident(rhs[start..i].to_string()));
            continue;
        }
        if matches!(b, b'?' | b'|' | b'&') {
            return None;
        }
        toks.push(RhsTok::Punct(b as char));
        i += 1;
    }
    Some(toks)
}

fn is_dirname_expr(toks: &[RhsTok]) -> bool {
    matches!(toks, [RhsTok::Ident(id)] if id == "__dirname")
        || matches!(
            toks,
            [
                RhsTok::Ident(a),
                RhsTok::Punct('.'),
                RhsTok::Ident(b),
                RhsTok::Punct('.'),
                RhsTok::Ident(c)
            ] if a == "import" && b == "meta" && c == "dirname"
        )
}

fn is_import_meta_url_expr(toks: &[RhsTok]) -> bool {
    matches!(
        toks,
        [
            RhsTok::Ident(a),
            RhsTok::Punct('.'),
            RhsTok::Ident(b),
            RhsTok::Punct('.'),
            RhsTok::Ident(c)
        ] if a == "import" && b == "meta" && c == "url"
    )
}

fn split_top_level_comma_args(toks: &[RhsTok]) -> Vec<&[RhsTok]> {
    let mut args = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, tok) in toks.iter().enumerate() {
        match tok {
            RhsTok::Punct('(' | '[' | '{') => depth += 1,
            RhsTok::Punct(')' | ']' | '}') => depth = depth.saturating_sub(1),
            RhsTok::Punct(',') if depth == 0 => {
                args.push(&toks[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    if start <= toks.len() {
        args.push(&toks[start..]);
    }
    args
}

fn resolve_preload_tokens(mut toks: &[RhsTok], main_dir: &str) -> Option<String> {
    // Strip matching outer parentheses.
    while toks.len() >= 2
        && toks.first() == Some(&RhsTok::Punct('('))
        && toks.last() == Some(&RhsTok::Punct(')'))
    {
        let mut depth = 0usize;
        let mut wraps_all = true;
        for (idx, t) in toks.iter().enumerate() {
            match t {
                RhsTok::Punct('(') => depth += 1,
                RhsTok::Punct(')') => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 && idx + 1 < toks.len() {
                        wraps_all = false;
                        break;
                    }
                }
                _ => {}
            }
        }
        if wraps_all {
            toks = &toks[1..toks.len() - 1];
        } else {
            break;
        }
    }

    // Strip trailing `.pathname` (e.g. `new URL('../ui/preload.js', import.meta.url).pathname`).
    if toks.len() >= 3
        && toks[toks.len() - 2] == RhsTok::Punct('.')
        && matches!(&toks[toks.len() - 1], RhsTok::Ident(id) if id == "pathname")
    {
        return resolve_preload_tokens(&toks[..toks.len() - 2], main_dir);
    }

    // 1. Direct string literal or `` `${__dirname}/../ui/preload.js` ``
    match toks {
        [RhsTok::Str(s)] | [RhsTok::DirnameTemplate(s)] => {
            return normalize_archive_rel_path(main_dir, s);
        }
        _ => {}
    }

    // 2. `__dirname + '/../ui/preload.js'` or `import.meta.dirname + '/../ui/preload.js'`
    if let Some(plus_pos) = toks.iter().position(|t| t == &RhsTok::Punct('+')) {
        if is_dirname_expr(&toks[..plus_pos]) {
            if let [RhsTok::Str(s)] = &toks[plus_pos + 1..] {
                return normalize_archive_rel_path(main_dir, s);
            }
        }
        return None;
    }

    // 3. `new URL('../ui/preload.js', import.meta.url)`
    if toks.len() >= 4
        && matches!(&toks[0], RhsTok::Ident(k) if k == "new")
        && matches!(&toks[1], RhsTok::Ident(c) if c == "URL")
        && toks[2] == RhsTok::Punct('(')
        && toks.last() == Some(&RhsTok::Punct(')'))
    {
        let args = split_top_level_comma_args(&toks[3..toks.len() - 1]);
        if args.len() == 2 && is_import_meta_url_expr(args[1]) {
            if let [RhsTok::Str(s)] = args[0] {
                return normalize_archive_rel_path(main_dir, s);
            }
        }
        return None;
    }

    // 4. Function calls: `fileURLToPath(...)`, `require.resolve(...)`, `(path.)?(join|resolve)(...)`
    let Some(lparen) = toks.iter().position(|t| t == &RhsTok::Punct('(')) else {
        return None;
    };
    if toks.last() != Some(&RhsTok::Punct(')')) {
        return None;
    }
    let callee = &toks[..lparen];
    let inner = &toks[lparen + 1..toks.len() - 1];

    // `fileURLToPath(...)` / `url.fileURLToPath(...)`
    let callee_is_file_url_to_path = match callee {
        [RhsTok::Ident(f)] => f == "fileURLToPath",
        [RhsTok::Ident(_), RhsTok::Punct('.'), RhsTok::Ident(f)] => f == "fileURLToPath",
        _ => false,
    };
    if callee_is_file_url_to_path {
        return resolve_preload_tokens(inner, main_dir);
    }

    // `require.resolve('../ui/preload.js')`
    if matches!(
        callee,
        [RhsTok::Ident(r), RhsTok::Punct('.'), RhsTok::Ident(m)] if r == "require" && m == "resolve"
    ) {
        if let [RhsTok::Str(s)] = inner {
            return normalize_archive_rel_path(main_dir, s);
        }
        return None;
    }

    // `join(__dirname, ...)` / `resolve(__dirname, ...)` / `path.join(__dirname, ...)` / `r.resolve(__dirname, ...)`
    let callee_is_path_join = match callee {
        [RhsTok::Ident(m)] => matches!(m.as_str(), "join" | "resolve"),
        [RhsTok::Ident(_), RhsTok::Punct('.'), RhsTok::Ident(m)] => {
            matches!(m.as_str(), "join" | "resolve")
        }
        _ => false,
    };
    if callee_is_path_join {
        let args = split_top_level_comma_args(inner);
        if args.len() >= 2 && is_dirname_expr(args[0]) {
            let mut segs = Vec::with_capacity(args.len() - 1);
            for arg in &args[1..] {
                match arg {
                    [RhsTok::Str(s)] => segs.push(s.as_str()),
                    _ => return None,
                }
            }
            return normalize_archive_rel_path(main_dir, &segs.join("/"));
        }
    }

    None
}

struct MainPreloadScan {
    resolved_targets: Vec<String>,
    saw_unresolvable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ObjId(usize);

#[derive(Debug, Clone, PartialEq, Eq)]
enum PreloadValue {
    Absent,
    Known(String),
    Unknown,
}

impl PreloadValue {
    fn join(&self, other: &Self) -> Self {
        if self == other {
            self.clone()
        } else {
            PreloadValue::Unknown
        }
    }

    fn merge_strong(&mut self, src: &Self) {
        match src {
            PreloadValue::Absent => {}
            PreloadValue::Known(p) => *self = PreloadValue::Known(p.clone()),
            PreloadValue::Unknown => *self = PreloadValue::Unknown,
        }
    }

    fn merge_weak(&mut self, src: &Self) {
        match src {
            PreloadValue::Absent => {}
            PreloadValue::Known(_) | PreloadValue::Unknown => {
                *self = self.join(src);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WebPrefsVal {
    Absent,
    Obj(ObjId),
    Unknown,
}

impl WebPrefsVal {
    fn join(self, other: Self) -> Self {
        if self == other {
            self
        } else {
            WebPrefsVal::Unknown
        }
    }
}

#[derive(Debug, Clone)]
struct ObjState {
    created_region_id: usize,
    preload: PreloadValue,
    web_prefs: WebPrefsVal,
    /// When `webPreferences` was populated from an outer variable binding inside a deferred
    /// function/callback, keep `(scope_idx, var_name)` so end-of-file rebinding is also checked.
    web_prefs_var_ref: Option<(usize, String)>,
    nested_objs: Vec<ObjId>,
    escaped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Val {
    Obj(ObjId),
    WindowCtor,
    Opaque,
}

#[derive(Debug, Clone, Copy)]
struct Binding {
    val: Val,
    created_region_id: usize,
}

struct ScopeFrame {
    region_id: usize,
    is_function_boundary: bool,
    bindings: HashMap<String, Binding>,
}

#[derive(Debug, Clone)]
enum MemberProp {
    Static(String),
    Dynamic,
}

#[derive(Debug, Clone)]
enum LhsTarget {
    None,
    Ident(String),
    Member { base: Val, prop: MemberProp },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CallTarget {
    Other,
    BrowserWindow,
    ObjectAssign,
    ObjectCreate,
    ObjectDefineProperty { key_arg: usize },
    ObjectMutateFirstArg,
    ConsoleReadOnly,
}

#[derive(Debug, Clone)]
struct EvalResult {
    val: Val,
    lhs: LhsTarget,
    call_target: CallTarget,
    /// If the expression evaluated directly from a lexical variable lookup, its `(scope_idx, name)`.
    var_ref: Option<(usize, String)>,
}

impl EvalResult {
    fn opaque() -> Self {
        Self {
            val: Val::Opaque,
            lhs: LhsTarget::None,
            call_target: CallTarget::Other,
            var_ref: None,
        }
    }

    fn obj(id: ObjId) -> Self {
        Self {
            val: Val::Obj(id),
            lhs: LhsTarget::None,
            call_target: CallTarget::Other,
            var_ref: None,
        }
    }
}

#[derive(Debug, Clone)]
enum DeferredObservation {
    ObjPreload {
        obj_id: ObjId,
        snapshot: PreloadValue,
    },
    ObjWinOpts {
        obj_id: ObjId,
        snapshot: PreloadValue,
    },
    VarWinOpts {
        scope_idx: usize,
        name: String,
        snapshot: PreloadValue,
    },
    VarWebPrefs {
        scope_idx: usize,
        name: String,
        snapshot: PreloadValue,
    },
}

fn eval_preload_rhs(rhs: &str, main_dir: &str) -> PreloadValue {
    match tokenize_preload_rhs(rhs).and_then(|toks| resolve_preload_tokens(&toks, main_dir)) {
        Some(path) => PreloadValue::Known(path),
        None => PreloadValue::Unknown,
    }
}

fn is_tok_punct(tok: &JsTok, source: &str, text: &str) -> bool {
    tok.kind == JsTokKind::Punct && tok.text(source) == text
}

fn is_tok_ident(tok: &JsTok, source: &str, text: &str) -> bool {
    tok.kind == JsTokKind::Ident && tok.text(source) == text
}

fn is_assign_op(text: &str) -> bool {
    matches!(
        text,
        "=" | "??="
            | "||="
            | "&&="
            | "+="
            | "-="
            | "*="
            | "/="
            | "%="
            | "**="
            | "<<="
            | ">>="
            | ">>>="
            | "&="
            | "|="
            | "^="
    )
}

fn is_window_ctor_name(name: &str) -> bool {
    matches!(name, "BrowserWindow" | "BrowserView" | "WebContentsView")
}

/// Sound scope- and control-flow-aware abstract interpreter over the `i18n_pack::js_lexer`
/// token stream for disambiguating multi-`preload.js` Electron `main.js` bundles:
/// - Tracks lexical scopes (`const`/`let`/params/blocks/functions) and `var` hoisting so inner
///   shadowed bindings in unused functions NEVER overwrite outer window config variables.
/// - Enforces region discipline: in-place mutations (`Object.assign`, `cfg.webPreferences = ...`,
///   variable rebinding) perform strong updates ONLY in the same straight-line execution region
///   as object/binding creation, and mandatory over-approximating weak joins inside conditional
///   branches (`if`/`else`, braceless `if`, `switch`, loops, `try`/`catch`, `&&`/`||`/`??`, `? :`)
///   or deferred functions.
/// - Never falls back to loose/log-only objects: every `BrowserWindow`/`BrowserView`/
///   `WebContentsView` call (including opaque `new BrowserWindow(buildOpts())`) contributes
///   directly to `window_preloads`, and deferred windows inside functions/callbacks also check
///   end-of-file state of captured outer objects/bindings.
struct MainPreloadInterpreter<'a> {
    source: &'a str,
    tokens: &'a [JsTok],
    main_dir: &'a str,
    objects: Vec<ObjState>,
    scopes: Vec<ScopeFrame>,
    next_region_id: usize,
    function_depth: usize,
    window_preloads: Vec<PreloadValue>,
    deferred_observations: Vec<DeferredObservation>,
    saw_global_unresolvable: bool,
}

impl<'a> MainPreloadInterpreter<'a> {
    fn new(source: &'a str, tokens: &'a [JsTok], main_dir: &'a str) -> Self {
        Self {
            source,
            tokens,
            main_dir,
            objects: Vec::new(),
            scopes: vec![ScopeFrame {
                region_id: 0,
                is_function_boundary: true,
                bindings: HashMap::new(),
            }],
            next_region_id: 1,
            function_depth: 0,
            window_preloads: Vec::new(),
            deferred_observations: Vec::new(),
            saw_global_unresolvable: false,
        }
    }

    fn cur_region(&self) -> usize {
        self.scopes.last().map(|s| s.region_id).unwrap_or(0)
    }

    fn push_scope(&mut self, is_function_boundary: bool, new_region: bool) {
        let region_id = if new_region {
            let id = self.next_region_id;
            self.next_region_id += 1;
            id
        } else {
            self.cur_region()
        };
        self.scopes.push(ScopeFrame {
            region_id,
            is_function_boundary,
            bindings: HashMap::new(),
        });
    }

    fn pop_scope(&mut self) {
        if self.scopes.len() > 1 {
            self.scopes.pop();
        }
    }

    fn alloc_obj(&mut self, preload: PreloadValue, web_prefs: WebPrefsVal) -> ObjId {
        let id = ObjId(self.objects.len());
        self.objects.push(ObjState {
            created_region_id: self.cur_region(),
            preload,
            web_prefs,
            web_prefs_var_ref: None,
            nested_objs: Vec::new(),
            escaped: false,
        });
        id
    }

    fn lookup_var(&self, name: &str) -> Option<(usize, Binding)> {
        for (idx, frame) in self.scopes.iter().enumerate().rev() {
            if let Some(&b) = frame.bindings.get(name) {
                return Some((idx, b));
            }
        }
        None
    }

    fn extract_win_opts_preload(&self, win_opts_id: ObjId) -> PreloadValue {
        let obj = &self.objects[win_opts_id.0];
        match obj.web_prefs {
            WebPrefsVal::Obj(wp_id) => self.objects[wp_id.0].preload.clone(),
            WebPrefsVal::Unknown => PreloadValue::Unknown,
            WebPrefsVal::Absent => obj.preload.clone(),
        }
    }

    fn join_vals(&mut self, a: Val, b: Val) -> Val {
        if a == b {
            return a;
        }
        match (a, b) {
            (Val::Obj(id_a), Val::Obj(id_b)) => {
                let p = self.objects[id_a.0]
                    .preload
                    .join(&self.objects[id_b.0].preload);
                let wp = self.objects[id_a.0]
                    .web_prefs
                    .join(self.objects[id_b.0].web_prefs);
                Val::Obj(self.alloc_obj(p, wp))
            }
            _ => Val::Opaque,
        }
    }

    fn taint_obj_transitive(&mut self, root: ObjId) {
        let mut stack = vec![root];
        let mut visited = Vec::new();
        while let Some(id) = stack.pop() {
            if visited.contains(&id) {
                continue;
            }
            visited.push(id);
            let wp = self.objects[id.0].web_prefs;
            let nested = self.objects[id.0].nested_objs.clone();
            self.objects[id.0].preload = PreloadValue::Unknown;
            self.objects[id.0].web_prefs = WebPrefsVal::Unknown;
            if let WebPrefsVal::Obj(wp_id) = wp {
                stack.push(wp_id);
            }
            stack.extend(nested);
        }
    }

    fn mark_obj_escaped_transitive(&mut self, root: ObjId) {
        let mut stack = vec![root];
        let mut visited = Vec::new();
        while let Some(id) = stack.pop() {
            if visited.contains(&id) {
                continue;
            }
            visited.push(id);
            self.objects[id.0].escaped = true;
            if let WebPrefsVal::Obj(wp_id) = self.objects[id.0].web_prefs {
                stack.push(wp_id);
            }
            let nested = self.objects[id.0].nested_objs.clone();
            stack.extend(nested);
        }
    }

    fn taint_all_escaped(&mut self) {
        let escaped_ids: Vec<ObjId> = self
            .objects
            .iter()
            .enumerate()
            .filter(|(_, o)| o.escaped)
            .map(|(i, _)| ObjId(i))
            .collect();
        for id in escaped_ids {
            self.taint_obj_transitive(id);
        }
    }

    fn bind_lexical(&mut self, name: String, val: Val) {
        let region_id = self.cur_region();
        if let Some(frame) = self.scopes.last_mut() {
            frame.bindings.insert(
                name,
                Binding {
                    val,
                    created_region_id: region_id,
                },
            );
        }
    }

    fn bind_var_hoisted(&mut self, name: String, val: Val) {
        let cur_region = self.cur_region();
        let fn_scope_idx = self
            .scopes
            .iter()
            .rposition(|s| s.is_function_boundary)
            .unwrap_or(0);
        let fn_region = self.scopes[fn_scope_idx].region_id;
        if let Some(existing) = self.scopes[fn_scope_idx].bindings.get(&name).copied() {
            if cur_region == fn_region {
                self.scopes[fn_scope_idx].bindings.insert(
                    name,
                    Binding {
                        val,
                        created_region_id: fn_region,
                    },
                );
            } else {
                let joined = self.join_vals(existing.val, val);
                self.scopes[fn_scope_idx].bindings.insert(
                    name,
                    Binding {
                        val: joined,
                        created_region_id: existing.created_region_id,
                    },
                );
            }
        } else if cur_region == fn_region {
            self.scopes[fn_scope_idx].bindings.insert(
                name,
                Binding {
                    val,
                    created_region_id: fn_region,
                },
            );
        } else {
            // Conditional first `var` declaration: could be undefined or `val` at runtime.
            let joined = self.join_vals(Val::Opaque, val);
            self.scopes[fn_scope_idx].bindings.insert(
                name,
                Binding {
                    val: joined,
                    created_region_id: fn_region,
                },
            );
        }
    }

    fn assign_var(&mut self, name: &str, rhs_val: Val, is_simple_eq: bool) {
        let cur_region = self.cur_region();
        if let Some((scope_idx, existing)) = self.lookup_var(name) {
            if is_simple_eq && existing.created_region_id == cur_region {
                self.scopes[scope_idx].bindings.insert(
                    name.to_string(),
                    Binding {
                        val: rhs_val,
                        created_region_id: existing.created_region_id,
                    },
                );
            } else {
                let joined = self.join_vals(existing.val, rhs_val);
                self.scopes[scope_idx].bindings.insert(
                    name.to_string(),
                    Binding {
                        val: joined,
                        created_region_id: existing.created_region_id,
                    },
                );
            }
        } else if is_simple_eq && cur_region == 0 {
            self.bind_lexical(name.to_string(), rhs_val);
        }
    }

    fn bind_param_pattern(&mut self, start: usize, end: usize) {
        let mut i = start;
        while i < end {
            let t = &self.tokens[i];
            if t.kind == JsTokKind::Punct {
                if is_tok_punct(t, self.source, "=") {
                    // Default parameter expression: skip to next top-level `,` / `}` / `]`
                    i += 1;
                    while i < end {
                        let nt = &self.tokens[i];
                        if nt.kind == JsTokKind::Punct {
                            if let Some(close) = nt.match_idx {
                                if close > i && close < end {
                                    i = close + 1;
                                    continue;
                                }
                            }
                            if matches!(nt.text(self.source), "," | "}" | "]") {
                                break;
                            }
                        }
                        i += 1;
                    }
                    continue;
                }
                i += 1;
                continue;
            }
            if t.kind == JsTokKind::Ident {
                let next_is_colon =
                    i + 1 < end && is_tok_punct(&self.tokens[i + 1], self.source, ":");
                if !next_is_colon {
                    self.bind_lexical(t.text(self.source).to_string(), Val::Opaque);
                }
            }
            i += 1;
        }
    }

    fn eval_statements(&mut self, start: usize, end: usize) {
        let mut pos = start;
        while pos < end {
            let next = self.eval_stmt(pos, end);
            pos = if next > pos { next } else { pos + 1 };
        }
    }

    fn eval_stmt(&mut self, pos: usize, end: usize) -> usize {
        if pos >= end {
            return end;
        }
        let tok = &self.tokens[pos];
        if is_tok_punct(tok, self.source, ";") {
            return pos + 1;
        }

        // Block statement `{ ... }`
        if is_tok_punct(tok, self.source, "{") && tok.is_block_brace {
            if let Some(close) = tok.match_idx {
                if close < end {
                    self.push_scope(false, false);
                    self.eval_statements(pos + 1, close);
                    self.pop_scope();
                    return close + 1;
                }
            }
            return pos + 1;
        }

        if tok.kind == JsTokKind::Ident {
            match tok.text(self.source) {
                "const" | "let" | "var" => {
                    let is_var = tok.text(self.source) == "var";
                    return self.eval_var_decl(pos + 1, end, is_var);
                }
                "if" => return self.eval_if_stmt(pos + 1, end),
                "else" => {
                    self.push_scope(false, true);
                    let next = self.eval_stmt(pos + 1, end);
                    self.pop_scope();
                    return next;
                }
                "while" | "with" => {
                    let mut p = pos + 1;
                    if p < end && is_tok_punct(&self.tokens[p], self.source, "(") {
                        if let Some(rp) = self.tokens[p].match_idx {
                            if rp < end {
                                self.eval_comma_expr(p + 1, rp);
                                p = rp + 1;
                            }
                        }
                    }
                    self.push_scope(false, true);
                    let next = self.eval_stmt(p, end);
                    self.pop_scope();
                    return next;
                }
                "do" => {
                    self.push_scope(false, true);
                    let mut p = self.eval_stmt(pos + 1, end);
                    self.pop_scope();
                    if p < end && is_tok_ident(&self.tokens[p], self.source, "while") {
                        p += 1;
                        if p < end && is_tok_punct(&self.tokens[p], self.source, "(") {
                            if let Some(rp) = self.tokens[p].match_idx {
                                if rp < end {
                                    self.eval_comma_expr(p + 1, rp);
                                    p = rp + 1;
                                }
                            }
                        }
                        if p < end && is_tok_punct(&self.tokens[p], self.source, ";") {
                            p += 1;
                        }
                    }
                    return p;
                }
                "for" => return self.eval_for_stmt(pos + 1, end),
                "switch" => return self.eval_switch_stmt(pos + 1, end),
                "try" => return self.eval_try_stmt(pos + 1, end),
                "function" => return self.eval_function_decl_or_expr(pos, end, true).1,
                "async"
                    if pos + 1 < end
                        && is_tok_ident(&self.tokens[pos + 1], self.source, "function")
                        && !self.tokens[pos + 1].preceded_by_newline =>
                {
                    return self.eval_function_decl_or_expr(pos + 1, end, true).1;
                }
                "class" => return self.eval_class_decl_or_expr(pos, end).1,
                "import" => return self.eval_import_stmt(pos + 1, end),
                "export" => {
                    let mut p = pos + 1;
                    if p < end && is_tok_ident(&self.tokens[p], self.source, "default") {
                        p += 1;
                    }
                    return self.eval_stmt(p, end);
                }
                "return" | "throw" => {
                    let p = pos + 1;
                    if p >= end
                        || self.tokens[p].preceded_by_newline
                        || is_tok_punct(&self.tokens[p], self.source, ";")
                        || is_tok_punct(&self.tokens[p], self.source, "}")
                    {
                        return if p < end && is_tok_punct(&self.tokens[p], self.source, ";") {
                            p + 1
                        } else {
                            p
                        };
                    }
                    let stmt_end = self.find_expr_stmt_end(p, end);
                    self.eval_comma_expr(p, stmt_end);
                    return if stmt_end < end
                        && is_tok_punct(&self.tokens[stmt_end], self.source, ";")
                    {
                        stmt_end + 1
                    } else {
                        stmt_end
                    };
                }
                "break" | "continue" | "debugger" => {
                    let mut p = pos + 1;
                    if p < end
                        && !self.tokens[p].preceded_by_newline
                        && self.tokens[p].kind == JsTokKind::Ident
                    {
                        p += 1;
                    }
                    if p < end && is_tok_punct(&self.tokens[p], self.source, ";") {
                        p += 1;
                    }
                    return p;
                }
                "case" => {
                    // Inside switch body: skip `case <expr>:`
                    let mut p = pos + 1;
                    while p < end && !is_tok_punct(&self.tokens[p], self.source, ":") {
                        if let Some(close) = self.tokens[p].match_idx {
                            if close > p && close < end {
                                p = close + 1;
                                continue;
                            }
                        }
                        p += 1;
                    }
                    return (p + 1).min(end);
                }
                "default"
                    if pos + 1 < end && is_tok_punct(&self.tokens[pos + 1], self.source, ":") =>
                {
                    return pos + 2;
                }
                _ => {
                    // Labeled statement `label: stmt`
                    if pos + 1 < end && is_tok_punct(&self.tokens[pos + 1], self.source, ":") {
                        return self.eval_stmt(pos + 2, end);
                    }
                }
            }
        }

        // Expression statement (until `;` or ASI newline)
        let stmt_end = self.find_expr_stmt_end(pos, end);
        self.eval_comma_expr(pos, stmt_end);
        if stmt_end < end && is_tok_punct(&self.tokens[stmt_end], self.source, ";") {
            stmt_end + 1
        } else {
            stmt_end
        }
    }

    fn eval_import_stmt(&mut self, mut pos: usize, end: usize) -> usize {
        // Recognize `import { BrowserWindow, BrowserWindow as BW } from "electron";`
        let stmt_end = self.find_expr_stmt_end(pos, end);
        if pos < stmt_end && is_tok_punct(&self.tokens[pos], self.source, "{") {
            if let Some(close) = self.tokens[pos].match_idx {
                if close < stmt_end {
                    let mut i = pos + 1;
                    while i < close {
                        if self.tokens[i].kind == JsTokKind::Ident {
                            let orig = self.tokens[i].text(self.source);
                            let local = if i + 2 < close
                                && is_tok_ident(&self.tokens[i + 1], self.source, "as")
                                && self.tokens[i + 2].kind == JsTokKind::Ident
                            {
                                let l = self.tokens[i + 2].text(self.source);
                                i += 2;
                                l
                            } else {
                                orig
                            };
                            if is_window_ctor_name(orig) {
                                self.bind_lexical(local.to_string(), Val::WindowCtor);
                            }
                        }
                        i += 1;
                    }
                    pos = close + 1;
                }
            }
        }
        let _ = pos;
        if stmt_end < end && is_tok_punct(&self.tokens[stmt_end], self.source, ";") {
            stmt_end + 1
        } else {
            stmt_end
        }
    }

    fn eval_if_stmt(&mut self, mut pos: usize, end: usize) -> usize {
        if pos < end && is_tok_punct(&self.tokens[pos], self.source, "(") {
            if let Some(rp) = self.tokens[pos].match_idx {
                if rp < end {
                    self.eval_comma_expr(pos + 1, rp);
                    pos = rp + 1;
                }
            }
        }
        self.push_scope(false, true);
        pos = self.eval_stmt(pos, end);
        self.pop_scope();
        if pos < end && is_tok_ident(&self.tokens[pos], self.source, "else") {
            self.push_scope(false, true);
            pos = self.eval_stmt(pos + 1, end);
            self.pop_scope();
        }
        pos
    }

    fn eval_for_stmt(&mut self, mut pos: usize, end: usize) -> usize {
        if pos < end && is_tok_ident(&self.tokens[pos], self.source, "await") {
            pos += 1;
        }
        self.push_scope(false, true);
        if pos < end && is_tok_punct(&self.tokens[pos], self.source, "(") {
            if let Some(rp) = self.tokens[pos].match_idx {
                if rp < end {
                    self.eval_statements(pos + 1, rp);
                    pos = rp + 1;
                }
            }
        }
        pos = self.eval_stmt(pos, end);
        self.pop_scope();
        pos
    }

    fn eval_switch_stmt(&mut self, mut pos: usize, end: usize) -> usize {
        if pos < end && is_tok_punct(&self.tokens[pos], self.source, "(") {
            if let Some(rp) = self.tokens[pos].match_idx {
                if rp < end {
                    self.eval_comma_expr(pos + 1, rp);
                    pos = rp + 1;
                }
            }
        }
        if pos < end && is_tok_punct(&self.tokens[pos], self.source, "{") {
            if let Some(rb) = self.tokens[pos].match_idx {
                if rb < end {
                    self.push_scope(false, true);
                    self.eval_statements(pos + 1, rb);
                    self.pop_scope();
                    return rb + 1;
                }
            }
        }
        pos
    }

    fn eval_try_stmt(&mut self, mut pos: usize, end: usize) -> usize {
        if pos < end && is_tok_punct(&self.tokens[pos], self.source, "{") {
            if let Some(rb) = self.tokens[pos].match_idx {
                if rb < end {
                    self.push_scope(false, true);
                    self.eval_statements(pos + 1, rb);
                    self.pop_scope();
                    pos = rb + 1;
                }
            }
        }
        if pos < end && is_tok_ident(&self.tokens[pos], self.source, "catch") {
            pos += 1;
            self.push_scope(false, true);
            if pos < end && is_tok_punct(&self.tokens[pos], self.source, "(") {
                if let Some(rp) = self.tokens[pos].match_idx {
                    if rp < end {
                        self.bind_param_pattern(pos + 1, rp);
                        pos = rp + 1;
                    }
                }
            }
            if pos < end && is_tok_punct(&self.tokens[pos], self.source, "{") {
                if let Some(rb) = self.tokens[pos].match_idx {
                    if rb < end {
                        self.eval_statements(pos + 1, rb);
                        pos = rb + 1;
                    }
                }
            }
            self.pop_scope();
        }
        if pos < end && is_tok_ident(&self.tokens[pos], self.source, "finally") {
            pos += 1;
            if pos < end && is_tok_punct(&self.tokens[pos], self.source, "{") {
                if let Some(rb) = self.tokens[pos].match_idx {
                    if rb < end {
                        self.push_scope(false, true);
                        self.eval_statements(pos + 1, rb);
                        self.pop_scope();
                        pos = rb + 1;
                    }
                }
            }
        }
        pos
    }

    fn eval_function_decl_or_expr(
        &mut self,
        pos: usize,
        end: usize,
        is_decl: bool,
    ) -> (Val, usize) {
        let mut p = pos + 1; // skip `function`
        if p < end && is_tok_punct(&self.tokens[p], self.source, "*") {
            p += 1;
        }
        let mut fn_name: Option<String> = None;
        if p < end && self.tokens[p].kind == JsTokKind::Ident {
            fn_name = Some(self.tokens[p].text(self.source).to_string());
            p += 1;
        }
        if is_decl {
            if let Some(ref name) = fn_name {
                self.bind_lexical(name.clone(), Val::Opaque);
            }
        }
        let mut param_span = None;
        if p < end && is_tok_punct(&self.tokens[p], self.source, "(") {
            if let Some(rp) = self.tokens[p].match_idx {
                if rp < end {
                    param_span = Some((p + 1, rp));
                    p = rp + 1;
                }
            }
        }
        if p < end && is_tok_punct(&self.tokens[p], self.source, "{") {
            if let Some(rb) = self.tokens[p].match_idx {
                if rb < end {
                    self.push_scope(true, true);
                    self.function_depth += 1;
                    if let Some((ps, pe)) = param_span {
                        self.bind_param_pattern(ps, pe);
                    }
                    self.eval_statements(p + 1, rb);
                    self.function_depth -= 1;
                    self.pop_scope();
                    return (Val::Opaque, rb + 1);
                }
            }
        }
        (Val::Opaque, p)
    }

    fn eval_class_decl_or_expr(&mut self, pos: usize, end: usize) -> (Val, usize) {
        let mut p = pos + 1; // skip `class`
        while p < end && !is_tok_punct(&self.tokens[p], self.source, "{") {
            p += 1;
        }
        if p < end && is_tok_punct(&self.tokens[p], self.source, "{") {
            if let Some(rb) = self.tokens[p].match_idx {
                if rb < end {
                    let mut m = p + 1;
                    while m < rb {
                        let t = &self.tokens[m];
                        if is_tok_punct(t, self.source, "(") {
                            if let Some(rp) = t.match_idx {
                                if rp + 1 < rb
                                    && is_tok_punct(&self.tokens[rp + 1], self.source, "{")
                                {
                                    if let Some(mb) = self.tokens[rp + 1].match_idx {
                                        if mb < rb {
                                            self.push_scope(true, true);
                                            self.function_depth += 1;
                                            self.bind_param_pattern(m + 1, rp);
                                            self.eval_statements(rp + 2, mb);
                                            self.function_depth -= 1;
                                            self.pop_scope();
                                            m = mb + 1;
                                            continue;
                                        }
                                    }
                                }
                            }
                        } else if is_tok_punct(t, self.source, "=") {
                            let expr_end = self.find_expr_stmt_end(m + 1, rb);
                            self.eval_comma_expr(m + 1, expr_end);
                            m = expr_end;
                            continue;
                        }
                        m += 1;
                    }
                    return (Val::Opaque, rb + 1);
                }
            }
        }
        (Val::Opaque, p)
    }

    fn eval_var_decl(&mut self, mut pos: usize, end: usize, is_var: bool) -> usize {
        loop {
            if pos >= end {
                break;
            }
            let t = &self.tokens[pos];
            // Pattern: `{ ... }`, `[ ... ]`, or `ident`
            if is_tok_punct(t, self.source, "{") {
                if let Some(rb) = t.match_idx {
                    if rb < end {
                        let pat_start = pos + 1;
                        let pat_end = rb;
                        pos = rb + 1;
                        let mut init_val = Val::Opaque;
                        if pos < end && is_tok_punct(&self.tokens[pos], self.source, "=") {
                            let rhs_start = pos + 1;
                            let rhs_end = self.find_declarator_rhs_end(rhs_start, end);
                            init_val = self.eval_assign_expr(rhs_start, rhs_end).val;
                            pos = rhs_end;
                        }
                        self.apply_object_destructuring(pat_start, pat_end, init_val, is_var);
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            } else if is_tok_punct(t, self.source, "[") {
                if let Some(rb) = t.match_idx {
                    if rb < end {
                        let pat_start = pos + 1;
                        let pat_end = rb;
                        pos = rb + 1;
                        if pos < end && is_tok_punct(&self.tokens[pos], self.source, "=") {
                            let rhs_start = pos + 1;
                            let rhs_end = self.find_declarator_rhs_end(rhs_start, end);
                            let _ = self.eval_assign_expr(rhs_start, rhs_end);
                            pos = rhs_end;
                        }
                        self.bind_param_pattern(pat_start, pat_end);
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            } else if t.kind == JsTokKind::Ident {
                let name = t.text(self.source).to_string();
                pos += 1;
                let mut init_val = Val::Opaque;
                if pos < end && is_tok_punct(&self.tokens[pos], self.source, "=") {
                    let rhs_start = pos + 1;
                    let rhs_end = self.find_declarator_rhs_end(rhs_start, end);
                    init_val = self.eval_assign_expr(rhs_start, rhs_end).val;
                    pos = rhs_end;
                }
                if is_var {
                    self.bind_var_hoisted(name, init_val);
                } else {
                    self.bind_lexical(name, init_val);
                }
            } else {
                break;
            }

            if pos < end && is_tok_punct(&self.tokens[pos], self.source, ",") {
                pos += 1;
                continue;
            }
            if pos < end && is_tok_punct(&self.tokens[pos], self.source, ";") {
                pos += 1;
            }
            break;
        }
        pos
    }

    fn apply_object_destructuring(
        &mut self,
        pat_start: usize,
        pat_end: usize,
        src_val: Val,
        is_var: bool,
    ) {
        let mut i = pat_start;
        while i < pat_end {
            if is_tok_punct(&self.tokens[i], self.source, "...") {
                i += 1;
                if i < pat_end && self.tokens[i].kind == JsTokKind::Ident {
                    let name = self.tokens[i].text(self.source).to_string();
                    if is_var {
                        self.bind_var_hoisted(name, Val::Opaque);
                    } else {
                        self.bind_lexical(name, Val::Opaque);
                    }
                }
                break;
            }
            let prop_name = if self.tokens[i].kind == JsTokKind::Ident {
                Some(self.tokens[i].text(self.source).to_string())
            } else {
                decode_js_string_token(&self.tokens[i], self.source)
            };
            let Some(prop) = prop_name else {
                i += 1;
                continue;
            };
            i += 1;
            let mut local_name: Option<String> = Some(prop.clone());
            if i < pat_end && is_tok_punct(&self.tokens[i], self.source, ":") {
                i += 1;
                if i < pat_end && self.tokens[i].kind == JsTokKind::Ident {
                    local_name = Some(self.tokens[i].text(self.source).to_string());
                    i += 1;
                } else if i < pat_end
                    && (is_tok_punct(&self.tokens[i], self.source, "{")
                        || is_tok_punct(&self.tokens[i], self.source, "["))
                {
                    if let Some(close) = self.tokens[i].match_idx {
                        self.bind_param_pattern(i + 1, close.min(pat_end));
                        i = (close + 1).min(pat_end);
                    }
                    local_name = None;
                } else {
                    local_name = None;
                }
            }
            let mut has_default = false;
            if i < pat_end && is_tok_punct(&self.tokens[i], self.source, "=") {
                has_default = true;
                let def_start = i + 1;
                let mut def_end = def_start;
                while def_end < pat_end {
                    let nt = &self.tokens[def_end];
                    if nt.kind == JsTokKind::Punct {
                        if let Some(close) = nt.match_idx {
                            if close > def_end && close < pat_end {
                                def_end = close + 1;
                                continue;
                            }
                        }
                        if nt.text(self.source) == "," {
                            break;
                        }
                    }
                    def_end += 1;
                }
                self.push_scope(false, true);
                let _ = self.eval_assign_expr(def_start, def_end);
                self.pop_scope();
                i = def_end;
            }

            if let Some(local) = local_name {
                let bound_val = if has_default {
                    Val::Opaque
                } else if prop == "webPreferences" {
                    if let Val::Obj(src_id) = src_val {
                        match self.objects[src_id.0].web_prefs {
                            WebPrefsVal::Obj(wp_id) => Val::Obj(wp_id),
                            WebPrefsVal::Absent | WebPrefsVal::Unknown => Val::Opaque,
                        }
                    } else {
                        Val::Opaque
                    }
                } else if is_window_ctor_name(&prop) {
                    Val::WindowCtor
                } else {
                    Val::Opaque
                };
                if is_var {
                    self.bind_var_hoisted(local, bound_val);
                } else {
                    self.bind_lexical(local, bound_val);
                }
            }

            if i < pat_end && is_tok_punct(&self.tokens[i], self.source, ",") {
                i += 1;
            }
        }
    }

    fn find_declarator_rhs_end(&self, start: usize, end: usize) -> usize {
        let mut i = start;
        while i < end {
            let t = &self.tokens[i];
            if i > start && self.is_asi_break(i) {
                return i;
            }
            if t.kind == JsTokKind::TemplateHead {
                if let Some(close) = t.match_idx {
                    if close > i && close < end {
                        i = close + 1;
                        continue;
                    }
                }
            }
            if t.kind == JsTokKind::Punct {
                if let Some(close) = t.match_idx {
                    if close > i && close < end {
                        i = close + 1;
                        continue;
                    }
                }
                if matches!(t.text(self.source), "," | ";" | "}") {
                    return i;
                }
            }
            i += 1;
        }
        end
    }

    fn find_expr_stmt_end(&self, start: usize, end: usize) -> usize {
        let mut i = start;
        while i < end {
            let t = &self.tokens[i];
            if i > start && self.is_asi_break(i) {
                return i;
            }
            if t.kind == JsTokKind::TemplateHead {
                if let Some(close) = t.match_idx {
                    if close > i && close < end {
                        i = close + 1;
                        continue;
                    }
                }
            }
            if t.kind == JsTokKind::Punct {
                if let Some(close) = t.match_idx {
                    if close > i && close < end {
                        i = close + 1;
                        continue;
                    }
                }
                if matches!(t.text(self.source), ";" | "}") {
                    return i;
                }
            }
            i += 1;
        }
        end
    }

    fn is_asi_break(&self, idx: usize) -> bool {
        let cur = &self.tokens[idx];
        if !cur.preceded_by_newline || idx == 0 {
            return false;
        }
        let prev = &self.tokens[idx - 1];
        // Previous token ended a complete expression value (not an infix/prefix operator).
        let prev_ended_expr = match prev.kind {
            JsTokKind::Number
            | JsTokKind::String
            | JsTokKind::TemplateNoSub
            | JsTokKind::TemplateTail
            | JsTokKind::Regex => true,
            JsTokKind::Ident => !matches!(
                prev.text(self.source),
                "return"
                    | "throw"
                    | "typeof"
                    | "void"
                    | "delete"
                    | "new"
                    | "in"
                    | "of"
                    | "instanceof"
                    | "await"
                    | "yield"
                    | "case"
                    | "else"
                    | "do"
            ),
            JsTokKind::Punct => matches!(prev.text(self.source), ")" | "]" | "}" | "++" | "--"),
            JsTokKind::TemplateHead | JsTokKind::TemplateMid => false,
        };
        if !prev_ended_expr {
            return false;
        }
        // Current token does NOT continue an expression (not an operator / `.` / `?.` / `(` / `[` / `?` / `:`).
        match cur.kind {
            JsTokKind::Ident
            | JsTokKind::Number
            | JsTokKind::String
            | JsTokKind::TemplateNoSub
            | JsTokKind::TemplateHead
            | JsTokKind::Regex => true,
            JsTokKind::Punct => matches!(cur.text(self.source), "{" | ";" | "}"),
            JsTokKind::TemplateMid | JsTokKind::TemplateTail => false,
        }
    }

    fn split_top_level(&self, start: usize, end: usize, sep: &str) -> Vec<(usize, usize)> {
        let mut parts = Vec::new();
        if start >= end {
            return parts;
        }
        let mut cur = start;
        let mut i = start;
        while i < end {
            let t = &self.tokens[i];
            if t.kind == JsTokKind::TemplateHead {
                if let Some(close) = t.match_idx {
                    if close > i && close < end {
                        i = close + 1;
                        continue;
                    }
                }
            }
            if t.kind == JsTokKind::Punct {
                if let Some(close) = t.match_idx {
                    if close > i && close < end {
                        i = close + 1;
                        continue;
                    }
                }
                if t.text(self.source) == sep {
                    parts.push((cur, i));
                    cur = i + 1;
                }
            }
            i += 1;
        }
        parts.push((cur, end));
        parts
    }

    fn eval_comma_expr(&mut self, start: usize, end: usize) -> EvalResult {
        let parts = self.split_top_level(start, end, ",");
        let mut last = EvalResult::opaque();
        for (s, e) in parts {
            if s < e {
                last = self.eval_assign_expr(s, e);
            }
        }
        last
    }

    /// Find the first top-level operator matching `pred` in `tokens[start..end]`.
    fn find_top_level_punct(
        &self,
        start: usize,
        end: usize,
        pred: impl Fn(&str) -> bool,
    ) -> Option<usize> {
        let mut i = start;
        while i < end {
            let t = &self.tokens[i];
            if t.kind == JsTokKind::TemplateHead {
                if let Some(close) = t.match_idx {
                    if close > i && close < end {
                        i = close + 1;
                        continue;
                    }
                }
            }
            if t.kind == JsTokKind::Punct {
                if let Some(close) = t.match_idx {
                    if close > i && close < end {
                        i = close + 1;
                        continue;
                    }
                }
                if pred(t.text(self.source)) {
                    return Some(i);
                }
            }
            i += 1;
        }
        None
    }

    fn detect_arrow_fn_at_start(
        &self,
        start: usize,
        end: usize,
    ) -> Option<(Option<(usize, usize)>, Option<String>, usize)> {
        let mut p = start;
        if p < end && is_tok_ident(&self.tokens[p], self.source, "async") {
            p += 1;
        }
        if p >= end {
            return None;
        }
        if is_tok_punct(&self.tokens[p], self.source, "(") {
            let rp = self.tokens[p].match_idx?;
            if rp + 1 < end && is_tok_punct(&self.tokens[rp + 1], self.source, "=>") {
                return Some((Some((p + 1, rp)), None, rp + 1));
            }
        } else if self.tokens[p].kind == JsTokKind::Ident
            && p + 1 < end
            && is_tok_punct(&self.tokens[p + 1], self.source, "=>")
        {
            return Some((
                None,
                Some(self.tokens[p].text(self.source).to_string()),
                p + 1,
            ));
        }
        None
    }

    fn eval_assign_expr(&mut self, start: usize, end: usize) -> EvalResult {
        if start >= end {
            return EvalResult::opaque();
        }

        // Arrow function ONLY when `=>` immediately follows `[async] ident` or `[async] (params)`
        // at `start` (never stealing `=>` from inside a ternary `flag ? () => a : () => b` or `f = () => ...`!).
        if let Some((param_span, single_param, arrow_idx)) =
            self.detect_arrow_fn_at_start(start, end)
        {
            self.push_scope(true, true);
            self.function_depth += 1;
            if let Some((ps, pe)) = param_span {
                self.bind_param_pattern(ps, pe);
            } else if let Some(name) = single_param {
                self.bind_lexical(name, Val::Opaque);
            }
            let body_start = arrow_idx + 1;
            if body_start < end && is_tok_punct(&self.tokens[body_start], self.source, "{") {
                if let Some(rb) = self.tokens[body_start].match_idx {
                    if rb < end {
                        self.eval_statements(body_start + 1, rb);
                    }
                }
            } else {
                self.eval_assign_expr(body_start, end);
            }
            self.function_depth -= 1;
            self.pop_scope();
            return EvalResult::opaque();
        }

        // Assignment `lhs (= | ??= | ||= | &&= | ...) rhs` — ONLY when no conditional/logical
        // operator (`?`, `&&`, `||`, `??`) precedes `op_idx` (so `flag ? a = 1 : b = 2` parses
        // as a ternary with two conditional assignments!).
        if let Some(op_idx) = self.find_top_level_punct(start, end, is_assign_op) {
            let has_cond_before_assign = self
                .find_top_level_punct(start, op_idx, |op| matches!(op, "?" | "&&" | "||" | "??"))
                .is_some();
            if !has_cond_before_assign {
                let op = self.tokens[op_idx].text(self.source);
                let is_simple_eq = op == "=";
                let rhs_start = op_idx + 1;

                // Destructuring assignment `({ webPreferences: wp } = cfg)` or `{ webPreferences: wp } = cfg`
                if is_simple_eq
                    && start < op_idx
                    && is_tok_punct(&self.tokens[start], self.source, "{")
                    && self.tokens[start].match_idx == Some(op_idx - 1)
                {
                    let rhs = self.eval_assign_expr(rhs_start, end);
                    self.apply_destructuring_reassign(start + 1, op_idx - 1, rhs.val);
                    return rhs;
                }

                let lhs_res = self.eval_conditional_expr(start, op_idx);
                let rhs_res = self.eval_assign_expr(rhs_start, end);
                let rhs_src = if rhs_start < end {
                    &self.source[self.tokens[rhs_start].start..self.tokens[end - 1].end]
                } else {
                    ""
                };

                match lhs_res.lhs {
                    LhsTarget::Ident(name) => {
                        self.assign_var(&name, rhs_res.val, is_simple_eq);
                    }
                    LhsTarget::Member { base, prop } => {
                        self.apply_member_assignment(
                            base,
                            prop,
                            rhs_res.val,
                            rhs_src,
                            is_simple_eq,
                        );
                    }
                    LhsTarget::None => {}
                }
                return rhs_res;
            }
        }

        self.eval_conditional_expr(start, end)
    }

    fn apply_destructuring_reassign(&mut self, pat_start: usize, pat_end: usize, src_val: Val) {
        let mut i = pat_start;
        while i < pat_end {
            let prop_name = if self.tokens[i].kind == JsTokKind::Ident {
                Some(self.tokens[i].text(self.source).to_string())
            } else {
                decode_js_string_token(&self.tokens[i], self.source)
            };
            let Some(prop) = prop_name else {
                i += 1;
                continue;
            };
            i += 1;
            let mut local = prop.clone();
            if i < pat_end && is_tok_punct(&self.tokens[i], self.source, ":") {
                i += 1;
                if i < pat_end && self.tokens[i].kind == JsTokKind::Ident {
                    local = self.tokens[i].text(self.source).to_string();
                    i += 1;
                }
            }
            let val = if prop == "webPreferences" {
                if let Val::Obj(src_id) = src_val {
                    match self.objects[src_id.0].web_prefs {
                        WebPrefsVal::Obj(wp_id) => Val::Obj(wp_id),
                        _ => Val::Opaque,
                    }
                } else {
                    Val::Opaque
                }
            } else if is_window_ctor_name(&prop) {
                Val::WindowCtor
            } else {
                Val::Opaque
            };
            self.assign_var(&local, val, true);
            if i < pat_end && is_tok_punct(&self.tokens[i], self.source, ",") {
                i += 1;
            }
        }
    }

    fn apply_member_assignment(
        &mut self,
        base: Val,
        prop: MemberProp,
        rhs_val: Val,
        rhs_src: &str,
        is_simple_eq: bool,
    ) {
        let cur_region = self.cur_region();
        match prop {
            MemberProp::Static(ref name) if name == "preload" => {
                let rhs_preload = if is_simple_eq {
                    eval_preload_rhs(rhs_src, self.main_dir)
                } else {
                    PreloadValue::Unknown
                };
                if let Val::Obj(obj_id) = base {
                    let obj = &mut self.objects[obj_id.0];
                    if is_simple_eq
                        && obj.created_region_id == cur_region
                        && obj.preload == PreloadValue::Absent
                    {
                        obj.preload = rhs_preload;
                    } else {
                        // Overwriting an existing `.preload` via later statement or conditional
                        // mutation fails closed (join -> Unknown if values differ).
                        obj.preload = obj.preload.join(&rhs_preload);
                    }
                } else {
                    self.saw_global_unresolvable = true;
                }
            }
            MemberProp::Static(ref name) if name == "webPreferences" => {
                let new_wp = if is_simple_eq {
                    match rhs_val {
                        Val::Obj(wp_id) => WebPrefsVal::Obj(wp_id),
                        Val::Opaque | Val::WindowCtor => WebPrefsVal::Unknown,
                    }
                } else {
                    WebPrefsVal::Unknown
                };
                if let Val::Obj(obj_id) = base {
                    let obj = &mut self.objects[obj_id.0];
                    if is_simple_eq && obj.created_region_id == cur_region {
                        // Unconditional straight-line replacement `cfg.webPreferences = { preload: ui }`
                        // accurately tracks the new `webPreferences` object!
                        obj.web_prefs = new_wp;
                        obj.web_prefs_var_ref = None;
                    } else {
                        // Conditional / function / loop replacement MUST weak-join!
                        obj.web_prefs = obj.web_prefs.join(new_wp);
                    }
                } else {
                    self.saw_global_unresolvable = true;
                }
            }
            MemberProp::Static(_) => {
                if let (Val::Obj(base_id), Val::Obj(child_id)) = (base, rhs_val) {
                    self.objects[base_id.0].nested_objs.push(child_id);
                }
            }
            MemberProp::Dynamic => {
                if let Val::Obj(obj_id) = base {
                    self.objects[obj_id.0].preload = PreloadValue::Unknown;
                    self.objects[obj_id.0].web_prefs = WebPrefsVal::Unknown;
                }
            }
        }
    }

    fn eval_conditional_expr(&mut self, start: usize, end: usize) -> EvalResult {
        // Ternary `cond ? then_expr : else_expr`
        if let Some(q_idx) = self.find_top_level_punct(start, end, |op| op == "?") {
            // Find matching top-level `:` accounting for nested `? ... :`
            let mut colon_idx = None;
            let mut q_depth = 1usize;
            let mut i = q_idx + 1;
            while i < end {
                let t = &self.tokens[i];
                if t.kind == JsTokKind::TemplateHead {
                    if let Some(close) = t.match_idx {
                        if close > i && close < end {
                            i = close + 1;
                            continue;
                        }
                    }
                }
                if t.kind == JsTokKind::Punct {
                    if let Some(close) = t.match_idx {
                        if close > i && close < end {
                            i = close + 1;
                            continue;
                        }
                    }
                    match t.text(self.source) {
                        "?" => q_depth += 1,
                        ":" => {
                            q_depth -= 1;
                            if q_depth == 0 {
                                colon_idx = Some(i);
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                i += 1;
            }
            if let Some(c_idx) = colon_idx {
                let _ = self.eval_logical_expr(start, q_idx);
                self.push_scope(false, true);
                let then_v = self.eval_assign_expr(q_idx + 1, c_idx).val;
                self.pop_scope();
                self.push_scope(false, true);
                let else_v = self.eval_assign_expr(c_idx + 1, end).val;
                self.pop_scope();
                let joined = self.join_vals(then_v, else_v);
                return EvalResult {
                    val: joined,
                    lhs: LhsTarget::None,
                    call_target: CallTarget::Other,
                    var_ref: None,
                };
            }
        }
        self.eval_logical_expr(start, end)
    }

    fn eval_logical_expr(&mut self, start: usize, end: usize) -> EvalResult {
        // Short-circuit `&&`, `||`, `??`: RHS executes conditionally -> new region!
        if let Some(op_idx) =
            self.find_top_level_punct(start, end, |op| matches!(op, "&&" | "||" | "??"))
        {
            let lhs = self.eval_binary_expr(start, op_idx).val;
            self.push_scope(false, true);
            let rhs = self.eval_logical_expr(op_idx + 1, end).val;
            self.pop_scope();
            let joined = self.join_vals(lhs, rhs);
            return EvalResult {
                val: joined,
                lhs: LhsTarget::None,
                call_target: CallTarget::Other,
                var_ref: None,
            };
        }
        self.eval_binary_expr(start, end)
    }

    fn eval_binary_expr(&mut self, start: usize, end: usize) -> EvalResult {
        if let Some(op_idx) = self.find_top_level_punct(start, end, |op| {
            matches!(
                op,
                "==="
                    | "!=="
                    | "=="
                    | "!="
                    | "<="
                    | ">="
                    | "<"
                    | ">"
                    | "+"
                    | "-"
                    | "*"
                    | "/"
                    | "%"
                    | "**"
                    | "|"
                    | "&"
                    | "^"
                    | "<<"
                    | ">>"
                    | ">>>"
            )
        }) {
            if op_idx > start {
                let _ = self.eval_unary_expr(start, op_idx);
                let _ = self.eval_binary_expr(op_idx + 1, end);
                return EvalResult::opaque();
            }
        }
        self.eval_unary_expr(start, end)
    }

    fn eval_unary_expr(&mut self, start: usize, end: usize) -> EvalResult {
        if start >= end {
            return EvalResult::opaque();
        }
        let first = &self.tokens[start];
        if first.kind == JsTokKind::Ident {
            match first.text(self.source) {
                "new" => return self.eval_postfix_expr(start + 1, end),
                "delete" => {
                    let target = self.eval_unary_expr(start + 1, end);
                    if let LhsTarget::Member { base, prop } = target.lhs {
                        match prop {
                            MemberProp::Static(ref name)
                                if name == "preload" || name == "webPreferences" =>
                            {
                                if let Val::Obj(id) = base {
                                    if name == "preload" {
                                        self.objects[id.0].preload = PreloadValue::Unknown;
                                    } else {
                                        self.objects[id.0].web_prefs = WebPrefsVal::Unknown;
                                    }
                                } else {
                                    self.saw_global_unresolvable = true;
                                }
                            }
                            MemberProp::Dynamic => {
                                if let Val::Obj(id) = base {
                                    self.objects[id.0].preload = PreloadValue::Unknown;
                                    self.objects[id.0].web_prefs = WebPrefsVal::Unknown;
                                }
                            }
                            MemberProp::Static(_) => {}
                        }
                    }
                    return EvalResult::opaque();
                }
                "typeof" | "void" | "await" | "yield" => {
                    let _ = self.eval_unary_expr(start + 1, end);
                    return EvalResult::opaque();
                }
                _ => {}
            }
        }
        if first.kind == JsTokKind::Punct
            && matches!(first.text(self.source), "!" | "~" | "+" | "-" | "++" | "--")
        {
            let _ = self.eval_unary_expr(start + 1, end);
            return EvalResult::opaque();
        }
        self.eval_postfix_expr(start, end)
    }

    fn eval_postfix_expr(&mut self, start: usize, end: usize) -> EvalResult {
        if start >= end {
            return EvalResult::opaque();
        }
        let (mut res, mut pos) = self.eval_primary(start, end);
        let mut last_ident_name: Option<String> =
            if self.tokens[start].kind == JsTokKind::Ident && pos == start + 1 {
                Some(self.tokens[start].text(self.source).to_string())
            } else {
                None
            };
        let mut prev_ident_name: Option<String> = None;

        while pos < end {
            let t = &self.tokens[pos];
            // Member dot `.prop` / `?.prop`
            if t.kind == JsTokKind::Punct && matches!(t.text(self.source), "." | "?.") {
                if pos + 1 < end && self.tokens[pos + 1].kind == JsTokKind::Ident {
                    let prop_name = self.tokens[pos + 1].text(self.source).to_string();
                    let base_val = res.val;
                    let next_call_target = self.classify_member_call_target(
                        prev_ident_name.as_deref(),
                        last_ident_name.as_deref(),
                        &prop_name,
                    );
                    let next_val = if prop_name == "webPreferences" {
                        if let Val::Obj(base_id) = base_val {
                            match self.objects[base_id.0].web_prefs {
                                WebPrefsVal::Obj(wp_id) => Val::Obj(wp_id),
                                _ => Val::Opaque,
                            }
                        } else {
                            Val::Opaque
                        }
                    } else if is_window_ctor_name(&prop_name) {
                        Val::WindowCtor
                    } else {
                        Val::Opaque
                    };
                    prev_ident_name = last_ident_name.take();
                    last_ident_name = Some(prop_name.clone());
                    res = EvalResult {
                        val: next_val,
                        lhs: LhsTarget::Member {
                            base: base_val,
                            prop: MemberProp::Static(prop_name),
                        },
                        call_target: next_call_target,
                        var_ref: None,
                    };
                    pos += 2;
                    continue;
                }
                // Optional call `?.(...)` or optional subscript `?.[...]`
                pos += 1;
                continue;
            }

            // Bracket member access `base[expr]`
            if is_tok_punct(t, self.source, "[") {
                if let Some(rb) = t.match_idx {
                    if rb < end {
                        let base_val = res.val;
                        let static_key = self.extract_static_string_expr(pos + 1, rb);
                        if static_key.is_none() {
                            let _ = self.eval_comma_expr(pos + 1, rb);
                        }
                        let (prop, next_val, next_call_target) = match static_key {
                            Some(k) => {
                                let ct = self.classify_member_call_target(
                                    prev_ident_name.as_deref(),
                                    last_ident_name.as_deref(),
                                    &k,
                                );
                                let v = if k == "webPreferences" {
                                    if let Val::Obj(base_id) = base_val {
                                        match self.objects[base_id.0].web_prefs {
                                            WebPrefsVal::Obj(wp_id) => Val::Obj(wp_id),
                                            _ => Val::Opaque,
                                        }
                                    } else {
                                        Val::Opaque
                                    }
                                } else if is_window_ctor_name(&k) {
                                    Val::WindowCtor
                                } else {
                                    Val::Opaque
                                };
                                prev_ident_name = last_ident_name.take();
                                last_ident_name = Some(k.clone());
                                (MemberProp::Static(k), v, ct)
                            }
                            None => {
                                prev_ident_name = None;
                                last_ident_name = None;
                                (MemberProp::Dynamic, Val::Opaque, CallTarget::Other)
                            }
                        };
                        res = EvalResult {
                            val: next_val,
                            lhs: LhsTarget::Member {
                                base: base_val,
                                prop,
                            },
                            call_target: next_call_target,
                            var_ref: None,
                        };
                        pos = rb + 1;
                        continue;
                    }
                }
            }

            // Call `callee(args...)`
            if is_tok_punct(t, self.source, "(") {
                if let Some(rp) = t.match_idx {
                    if rp < end {
                        let effective_target = if res.val == Val::WindowCtor {
                            CallTarget::BrowserWindow
                        } else {
                            res.call_target
                        };
                        let call_val = self.eval_call(effective_target, pos + 1, rp);
                        prev_ident_name = None;
                        last_ident_name = None;
                        res = EvalResult {
                            val: call_val,
                            lhs: LhsTarget::None,
                            call_target: CallTarget::Other,
                            var_ref: None,
                        };
                        pos = rp + 1;
                        continue;
                    }
                }
            }

            // Postfix `++` / `--`
            if t.kind == JsTokKind::Punct && matches!(t.text(self.source), "++" | "--") {
                pos += 1;
                continue;
            }

            break;
        }

        res
    }

    fn classify_member_call_target(
        &self,
        prev_ident: Option<&str>,
        last_ident: Option<&str>,
        prop: &str,
    ) -> CallTarget {
        if is_window_ctor_name(prop) {
            return CallTarget::BrowserWindow;
        }
        match (prev_ident, last_ident, prop) {
            (_, Some("Object"), "assign") => CallTarget::ObjectAssign,
            (_, Some("Object"), "create") => CallTarget::ObjectCreate,
            (_, Some("Object" | "Reflect"), "defineProperty") => {
                CallTarget::ObjectDefineProperty { key_arg: 1 }
            }
            (_, Some("Reflect"), "set") => CallTarget::ObjectDefineProperty { key_arg: 1 },
            (_, Some("defineProperty"), "call") => CallTarget::ObjectDefineProperty { key_arg: 2 },
            (Some("Reflect"), Some("set"), "call") => {
                CallTarget::ObjectDefineProperty { key_arg: 2 }
            }
            (_, Some("Object"), "defineProperties" | "setPrototypeOf") => {
                CallTarget::ObjectMutateFirstArg
            }
            (_, Some("Reflect"), "setPrototypeOf") => CallTarget::ObjectMutateFirstArg,
            (_, Some("console"), "log" | "info" | "warn" | "error" | "debug" | "trace" | "dir") => {
                CallTarget::ConsoleReadOnly
            }
            _ => CallTarget::Other,
        }
    }

    fn eval_primary(&mut self, pos: usize, end: usize) -> (EvalResult, usize) {
        let tok = &self.tokens[pos];

        // Parenthesized expression `( ... )`
        if is_tok_punct(tok, self.source, "(") {
            if let Some(rp) = tok.match_idx {
                if rp < end {
                    let inner = self.eval_comma_expr(pos + 1, rp);
                    return (inner, rp + 1);
                }
            }
            return (EvalResult::opaque(), pos + 1);
        }

        // Object literal `{ ... }`
        if is_tok_punct(tok, self.source, "{") {
            if let Some(rb) = tok.match_idx {
                if rb < end {
                    let obj_id = self.eval_object_literal(pos + 1, rb);
                    return (EvalResult::obj(obj_id), rb + 1);
                }
            }
            return (EvalResult::opaque(), pos + 1);
        }

        // Array literal `[ ... ]`
        if is_tok_punct(tok, self.source, "[") {
            if let Some(rb) = tok.match_idx {
                if rb < end {
                    let elems = self.split_top_level(pos + 1, rb, ",");
                    for (es, ee) in elems {
                        if es < ee {
                            let s = if is_tok_punct(&self.tokens[es], self.source, "...") {
                                es + 1
                            } else {
                                es
                            };
                            let ev = self.eval_assign_expr(s, ee).val;
                            if let Val::Obj(id) = ev {
                                self.mark_obj_escaped_transitive(id);
                            }
                        }
                    }
                    return (EvalResult::opaque(), rb + 1);
                }
            }
            return (EvalResult::opaque(), pos + 1);
        }

        // Function expression / async function expression / class expression
        if is_tok_ident(tok, self.source, "function") {
            let (v, next) = self.eval_function_decl_or_expr(pos, end, false);
            return (
                EvalResult {
                    val: v,
                    lhs: LhsTarget::None,
                    call_target: CallTarget::Other,
                    var_ref: None,
                },
                next,
            );
        }
        if is_tok_ident(tok, self.source, "async")
            && pos + 1 < end
            && is_tok_ident(&self.tokens[pos + 1], self.source, "function")
            && !self.tokens[pos + 1].preceded_by_newline
        {
            let (v, next) = self.eval_function_decl_or_expr(pos + 1, end, false);
            return (
                EvalResult {
                    val: v,
                    lhs: LhsTarget::None,
                    call_target: CallTarget::Other,
                    var_ref: None,
                },
                next,
            );
        }
        if is_tok_ident(tok, self.source, "class") {
            let (v, next) = self.eval_class_decl_or_expr(pos, end);
            return (
                EvalResult {
                    val: v,
                    lhs: LhsTarget::None,
                    call_target: CallTarget::Other,
                    var_ref: None,
                },
                next,
            );
        }

        // Interpolated template literal: evaluate inner `${...}` expressions safely
        if tok.kind == JsTokKind::TemplateHead {
            if let Some(tail) = tok.match_idx {
                if tail < end {
                    let mut p = pos + 1;
                    let mut seg_start = p;
                    while p <= tail {
                        if matches!(
                            self.tokens[p].kind,
                            JsTokKind::TemplateMid | JsTokKind::TemplateTail
                        ) {
                            if seg_start < p {
                                let _ = self.eval_comma_expr(seg_start, p);
                            }
                            seg_start = p + 1;
                        }
                        p += 1;
                    }
                    return (EvalResult::opaque(), tail + 1);
                }
            }
            return (EvalResult::opaque(), pos + 1);
        }

        // Identifier lookup
        if tok.kind == JsTokKind::Ident {
            let name = tok.text(self.source);
            let (val, var_ref) = if let Some((scope_idx, binding)) = self.lookup_var(name) {
                (binding.val, Some((scope_idx, name.to_string())))
            } else if is_window_ctor_name(name) {
                (Val::WindowCtor, None)
            } else {
                (Val::Opaque, None)
            };
            let call_target = if val == Val::WindowCtor || is_window_ctor_name(name) {
                CallTarget::BrowserWindow
            } else {
                CallTarget::Other
            };
            return (
                EvalResult {
                    val,
                    lhs: LhsTarget::Ident(name.to_string()),
                    call_target,
                    var_ref,
                },
                pos + 1,
            );
        }

        (EvalResult::opaque(), pos + 1)
    }

    fn extract_static_string_expr(&self, mut start: usize, mut end: usize) -> Option<String> {
        while start + 1 < end
            && is_tok_punct(&self.tokens[start], self.source, "(")
            && self.tokens[start].match_idx == Some(end - 1)
        {
            start += 1;
            end -= 1;
        }
        if start + 1 == end {
            decode_js_string_token(&self.tokens[start], self.source)
        } else {
            None
        }
    }

    fn eval_object_literal(&mut self, start: usize, end: usize) -> ObjId {
        let obj_id = self.alloc_obj(PreloadValue::Absent, WebPrefsVal::Absent);
        let props = self.split_top_level(start, end, ",");
        for (ps, pe) in props {
            if ps >= pe {
                continue;
            }
            // Spread `...src`
            if is_tok_punct(&self.tokens[ps], self.source, "...") {
                let spread_val = self.eval_assign_expr(ps + 1, pe).val;
                match spread_val {
                    Val::Obj(src_id) => {
                        let src_p = self.objects[src_id.0].preload.clone();
                        let src_wp = self.objects[src_id.0].web_prefs;
                        let src_wp_ref = self.objects[src_id.0].web_prefs_var_ref.clone();
                        let src_nested = self.objects[src_id.0].nested_objs.clone();
                        self.objects[obj_id.0].preload.merge_strong(&src_p);
                        if src_wp != WebPrefsVal::Absent {
                            self.objects[obj_id.0].web_prefs = src_wp;
                            self.objects[obj_id.0].web_prefs_var_ref = src_wp_ref;
                        }
                        self.objects[obj_id.0].nested_objs.extend(src_nested);
                    }
                    Val::Opaque | Val::WindowCtor => {
                        self.objects[obj_id.0].preload = PreloadValue::Unknown;
                        self.objects[obj_id.0].web_prefs = WebPrefsVal::Unknown;
                    }
                }
                continue;
            }

            // Skip method prefixes (`async`, `get`, `set`, `*`) when followed by method header
            let mut key_pos = ps;
            if key_pos + 1 < pe
                && ((self.tokens[key_pos].kind == JsTokKind::Ident
                    && matches!(
                        self.tokens[key_pos].text(self.source),
                        "async" | "get" | "set"
                    )
                    && !is_tok_punct(&self.tokens[key_pos + 1], self.source, ":")
                    && !is_tok_punct(&self.tokens[key_pos + 1], self.source, "("))
                    || is_tok_punct(&self.tokens[key_pos], self.source, "*"))
            {
                key_pos += 1;
                if key_pos < pe && is_tok_punct(&self.tokens[key_pos], self.source, "*") {
                    key_pos += 1;
                }
            }
            if key_pos >= pe {
                continue;
            }

            // Parse key: computed `[expr]`, static string, or identifier
            let (prop_key, after_key) = if is_tok_punct(&self.tokens[key_pos], self.source, "[") {
                if let Some(rb) = self.tokens[key_pos].match_idx {
                    if rb < pe {
                        let static_k = self.extract_static_string_expr(key_pos + 1, rb);
                        if static_k.is_none() {
                            let _ = self.eval_comma_expr(key_pos + 1, rb);
                        }
                        (
                            match static_k {
                                Some(k) => MemberProp::Static(k),
                                None => MemberProp::Dynamic,
                            },
                            rb + 1,
                        )
                    } else {
                        continue;
                    }
                } else {
                    continue;
                }
            } else if let Some(s) = decode_js_string_token(&self.tokens[key_pos], self.source) {
                (MemberProp::Static(s), key_pos + 1)
            } else if self.tokens[key_pos].kind == JsTokKind::Ident {
                (
                    MemberProp::Static(self.tokens[key_pos].text(self.source).to_string()),
                    key_pos + 1,
                )
            } else {
                continue;
            };

            // Method syntax `{ foo(params) { body } }`
            if after_key < pe && is_tok_punct(&self.tokens[after_key], self.source, "(") {
                if let Some(rp) = self.tokens[after_key].match_idx {
                    if rp + 1 < pe && is_tok_punct(&self.tokens[rp + 1], self.source, "{") {
                        if let Some(mb) = self.tokens[rp + 1].match_idx {
                            if mb < pe {
                                self.push_scope(true, true);
                                self.function_depth += 1;
                                self.bind_param_pattern(after_key + 1, rp);
                                self.eval_statements(rp + 2, mb);
                                self.function_depth -= 1;
                                self.pop_scope();
                                match prop_key {
                                    MemberProp::Static(ref k) if k == "preload" => {
                                        self.objects[obj_id.0].preload = PreloadValue::Unknown;
                                    }
                                    MemberProp::Static(ref k) if k == "webPreferences" => {
                                        self.objects[obj_id.0].web_prefs = WebPrefsVal::Unknown;
                                    }
                                    MemberProp::Dynamic => {
                                        self.objects[obj_id.0].preload = PreloadValue::Unknown;
                                        self.objects[obj_id.0].web_prefs = WebPrefsVal::Unknown;
                                    }
                                    MemberProp::Static(_) => {}
                                }
                                continue;
                            }
                        }
                    }
                }
            }

            // Key-value `key: expr`
            if after_key < pe && is_tok_punct(&self.tokens[after_key], self.source, ":") {
                let val_start = after_key + 1;
                let rhs_res = self.eval_assign_expr(val_start, pe);
                match prop_key {
                    MemberProp::Static(ref k) if k == "preload" => {
                        let rhs_src = if val_start < pe {
                            &self.source[self.tokens[val_start].start..self.tokens[pe - 1].end]
                        } else {
                            ""
                        };
                        self.objects[obj_id.0].preload = eval_preload_rhs(rhs_src, self.main_dir);
                    }
                    MemberProp::Static(ref k) if k == "webPreferences" => match rhs_res.val {
                        Val::Obj(wp_id) => {
                            self.objects[obj_id.0].web_prefs = WebPrefsVal::Obj(wp_id);
                            self.objects[obj_id.0].web_prefs_var_ref = rhs_res.var_ref;
                        }
                        Val::Opaque | Val::WindowCtor => {
                            self.objects[obj_id.0].web_prefs = WebPrefsVal::Unknown;
                            self.objects[obj_id.0].web_prefs_var_ref = rhs_res.var_ref;
                        }
                    },
                    MemberProp::Static(_) => {
                        if let Val::Obj(child_id) = rhs_res.val {
                            self.objects[obj_id.0].nested_objs.push(child_id);
                        }
                    }
                    MemberProp::Dynamic => {
                        self.objects[obj_id.0].preload = PreloadValue::Unknown;
                        self.objects[obj_id.0].web_prefs = WebPrefsVal::Unknown;
                    }
                }
                continue;
            }

            // Shorthand `{ preload }` / `{ webPreferences }` / `{ other }`
            if after_key == pe {
                if let MemberProp::Static(ref k) = prop_key {
                    if k == "preload" {
                        self.objects[obj_id.0].preload = PreloadValue::Unknown;
                    } else if k == "webPreferences" {
                        if let Some((scope_idx, binding)) = self.lookup_var("webPreferences") {
                            self.objects[obj_id.0].web_prefs_var_ref =
                                Some((scope_idx, "webPreferences".to_string()));
                            match binding.val {
                                Val::Obj(wp_id) => {
                                    self.objects[obj_id.0].web_prefs = WebPrefsVal::Obj(wp_id);
                                }
                                _ => {
                                    self.objects[obj_id.0].web_prefs = WebPrefsVal::Unknown;
                                }
                            }
                        } else {
                            self.objects[obj_id.0].web_prefs = WebPrefsVal::Unknown;
                        }
                    } else if let Some((_, binding)) = self.lookup_var(k) {
                        if let Val::Obj(child_id) = binding.val {
                            self.objects[obj_id.0].nested_objs.push(child_id);
                        }
                    }
                }
            }
        }
        obj_id
    }

    fn eval_call(&mut self, target: CallTarget, args_start: usize, args_end: usize) -> Val {
        let mut raw_args = self.split_top_level(args_start, args_end, ",");
        // Drop single trailing comma empty arg (`Object.assign({}, a, b,)`)
        if raw_args.len() > 1 && raw_args.last().is_some_and(|&(s, e)| s == e) {
            raw_args.pop();
        }
        let mut arg_results: Vec<(EvalResult, bool, usize, usize)> =
            Vec::with_capacity(raw_args.len());
        let mut any_spread = false;
        for (as_, ae) in raw_args {
            if as_ >= ae {
                continue;
            }
            let is_spread = is_tok_punct(&self.tokens[as_], self.source, "...");
            if is_spread {
                any_spread = true;
            }
            let expr_s = if is_spread { as_ + 1 } else { as_ };
            let res = self.eval_assign_expr(expr_s, ae);
            arg_results.push((res, is_spread, expr_s, ae));
        }

        match target {
            CallTarget::BrowserWindow => {
                if arg_results.is_empty() {
                    return Val::Opaque;
                }
                let (ref first_res, first_spread, _, _) = arg_results[0];
                if first_spread {
                    self.window_preloads.push(PreloadValue::Unknown);
                    return Val::Opaque;
                }
                match first_res.val {
                    Val::Obj(win_opts_id) => {
                        let snap = self.extract_win_opts_preload(win_opts_id);
                        self.window_preloads.push(snap.clone());
                        // If inside a deferred function/callback, record outer dependencies so
                        // mutations or rebindings later in `main.js` are also joined!
                        if self.function_depth > 0 {
                            let cur_region = self.cur_region();
                            if self.objects[win_opts_id.0].created_region_id != cur_region {
                                self.deferred_observations
                                    .push(DeferredObservation::ObjWinOpts {
                                        obj_id: win_opts_id,
                                        snapshot: snap.clone(),
                                    });
                            }
                            if let Some((scope_idx, ref name)) = first_res.var_ref {
                                if self.scopes[scope_idx].region_id != cur_region {
                                    self.deferred_observations.push(
                                        DeferredObservation::VarWinOpts {
                                            scope_idx,
                                            name: name.clone(),
                                            snapshot: snap.clone(),
                                        },
                                    );
                                }
                            }
                            if let WebPrefsVal::Obj(wp_id) = self.objects[win_opts_id.0].web_prefs {
                                if self.objects[wp_id.0].created_region_id != cur_region {
                                    self.deferred_observations.push(
                                        DeferredObservation::ObjPreload {
                                            obj_id: wp_id,
                                            snapshot: snap.clone(),
                                        },
                                    );
                                }
                            }
                            if let Some((scope_idx, ref name)) =
                                self.objects[win_opts_id.0].web_prefs_var_ref
                            {
                                if self.scopes[scope_idx].region_id != cur_region {
                                    self.deferred_observations.push(
                                        DeferredObservation::VarWebPrefs {
                                            scope_idx,
                                            name: name.clone(),
                                            snapshot: snap,
                                        },
                                    );
                                }
                            }
                        }
                    }
                    Val::Opaque | Val::WindowCtor => {
                        // CRITICAL: An unresolvable window options argument (`new BrowserWindow(buildOpts())`)
                        // MUST record `PreloadValue::Unknown` so it NEVER silently skips to another object!
                        self.window_preloads.push(PreloadValue::Unknown);
                    }
                }
                Val::Opaque
            }
            CallTarget::ObjectAssign => {
                if arg_results.is_empty() {
                    return Val::Opaque;
                }
                if any_spread {
                    if let Val::Obj(tid) = arg_results[0].0.val {
                        self.taint_obj_transitive(tid);
                        return Val::Obj(tid);
                    }
                    self.taint_all_escaped();
                    return Val::Opaque;
                }
                match arg_results[0].0.val {
                    Val::Obj(target_id) => {
                        let is_strong =
                            self.objects[target_id.0].created_region_id == self.cur_region();
                        for (src_res, _, _, _) in &arg_results[1..] {
                            match src_res.val {
                                Val::Obj(src_id) => {
                                    let src_p = self.objects[src_id.0].preload.clone();
                                    let src_wp = self.objects[src_id.0].web_prefs;
                                    let src_nested = self.objects[src_id.0].nested_objs.clone();
                                    if is_strong {
                                        self.objects[target_id.0].preload.merge_strong(&src_p);
                                        if src_wp != WebPrefsVal::Absent {
                                            self.objects[target_id.0].web_prefs = src_wp;
                                            self.objects[target_id.0].web_prefs_var_ref = None;
                                        }
                                    } else {
                                        // Conditional / function / loop mutation -> WEAK UPDATE!
                                        self.objects[target_id.0].preload.merge_weak(&src_p);
                                        if src_wp != WebPrefsVal::Absent {
                                            let joined_wp =
                                                self.objects[target_id.0].web_prefs.join(src_wp);
                                            self.objects[target_id.0].web_prefs = joined_wp;
                                        }
                                    }
                                    self.objects[target_id.0].nested_objs.extend(src_nested);
                                }
                                Val::Opaque | Val::WindowCtor => {
                                    self.objects[target_id.0].preload = PreloadValue::Unknown;
                                    self.objects[target_id.0].web_prefs = WebPrefsVal::Unknown;
                                }
                            }
                        }
                        Val::Obj(target_id)
                    }
                    Val::Opaque | Val::WindowCtor => {
                        let touches_relevant =
                            arg_results[1..].iter().any(|(r, _, _, _)| match r.val {
                                Val::Obj(sid) => {
                                    self.objects[sid.0].preload != PreloadValue::Absent
                                        || self.objects[sid.0].web_prefs != WebPrefsVal::Absent
                                }
                                Val::Opaque | Val::WindowCtor => true,
                            });
                        if touches_relevant {
                            self.taint_all_escaped();
                        }
                        Val::Opaque
                    }
                }
            }
            CallTarget::ObjectCreate => {
                if !any_spread && arg_results.len() == 1 {
                    if let Val::Obj(proto_id) = arg_results[0].0.val {
                        let p = self.objects[proto_id.0].preload.clone();
                        let wp = self.objects[proto_id.0].web_prefs;
                        let nested = self.objects[proto_id.0].nested_objs.clone();
                        let created = self.alloc_obj(p, wp);
                        self.objects[created.0].nested_objs = nested;
                        return Val::Obj(created);
                    }
                }
                Val::Opaque
            }
            CallTarget::ObjectDefineProperty { key_arg } => {
                let key_may_hit = if any_spread {
                    true
                } else if let Some((_, _, ks, ke)) = arg_results.get(key_arg) {
                    match self.extract_static_string_expr(*ks, *ke) {
                        Some(ref k) if k != "preload" && k != "webPreferences" => false,
                        _ => true,
                    }
                } else {
                    false
                };
                if key_may_hit {
                    let target_idx = key_arg.saturating_sub(1);
                    if let Some((t_res, false, _, _)) = arg_results.get(target_idx) {
                        if let Val::Obj(tid) = t_res.val {
                            self.objects[tid.0].preload = PreloadValue::Unknown;
                            self.objects[tid.0].web_prefs = WebPrefsVal::Unknown;
                        } else {
                            self.saw_global_unresolvable = true;
                        }
                    } else {
                        self.saw_global_unresolvable = true;
                    }
                }
                Val::Opaque
            }
            CallTarget::ObjectMutateFirstArg => {
                if let Some((t_res, false, _, _)) = arg_results.first() {
                    if let Val::Obj(tid) = t_res.val {
                        self.taint_obj_transitive(tid);
                    }
                }
                Val::Opaque
            }
            CallTarget::ConsoleReadOnly => Val::Opaque,
            CallTarget::Other => {
                // Passing a tracked object into an unknown function call (`mutate(prefs)`,
                // `configure(cfg)`) may mutate it in-place -> transitively taint!
                for (r, _, _, _) in &arg_results {
                    if let Val::Obj(id) = r.val {
                        self.taint_obj_transitive(id);
                    }
                }
                Val::Opaque
            }
        }
    }

    fn finish(mut self) -> MainPreloadScan {
        // Re-check every deferred window observation against the end-of-file state of captured
        // outer objects / variable bindings so late mutations after `function createWindow()`
        // are NEVER missed!
        let mut saw_unresolvable = self.saw_global_unresolvable;
        for obs in &self.deferred_observations {
            let final_val = match obs {
                DeferredObservation::ObjPreload { obj_id, .. } => {
                    self.objects[obj_id.0].preload.clone()
                }
                DeferredObservation::ObjWinOpts { obj_id, .. } => {
                    self.extract_win_opts_preload(*obj_id)
                }
                DeferredObservation::VarWinOpts {
                    scope_idx, name, ..
                } => match self.scopes[*scope_idx].bindings.get(name).map(|b| b.val) {
                    Some(Val::Obj(id)) => self.extract_win_opts_preload(id),
                    _ => PreloadValue::Unknown,
                },
                DeferredObservation::VarWebPrefs {
                    scope_idx, name, ..
                } => match self.scopes[*scope_idx].bindings.get(name).map(|b| b.val) {
                    Some(Val::Obj(id)) => self.objects[id.0].preload.clone(),
                    _ => PreloadValue::Unknown,
                },
            };
            let snapshot = match obs {
                DeferredObservation::ObjPreload { snapshot, .. }
                | DeferredObservation::ObjWinOpts { snapshot, .. }
                | DeferredObservation::VarWinOpts { snapshot, .. }
                | DeferredObservation::VarWebPrefs { snapshot, .. } => snapshot,
            };
            if snapshot.join(&final_val) == PreloadValue::Unknown {
                saw_unresolvable = true;
            }
        }

        let mut scan = MainPreloadScan {
            resolved_targets: Vec::new(),
            saw_unresolvable,
        };
        for val in self.window_preloads.drain(..) {
            match val {
                PreloadValue::Absent => {}
                PreloadValue::Unknown => scan.saw_unresolvable = true,
                PreloadValue::Known(path) => {
                    if !scan
                        .resolved_targets
                        .iter()
                        .any(|existing| existing.eq_ignore_ascii_case(&path))
                    {
                        scan.resolved_targets.push(path);
                    }
                }
            }
        }
        scan
    }
}

fn scan_main_js_preload_references(source: &str, main_dir: &str) -> MainPreloadScan {
    let tokens = tokenize_js(source);
    let mut interp = MainPreloadInterpreter::new(source, &tokens, main_dir);
    interp.eval_statements(0, tokens.len());
    interp.finish()
}

fn resolve_main_js_entry(parsed: &asar_core::ParsedAsar) -> Option<(String, String)> {
    let declared_main = parsed
        .read_entry_utf8("package.json")
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|json| {
            json.get("main")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().trim_start_matches("./").replace('\\', "/"))
        })
        .filter(|s| !s.is_empty());

    let mut probe_paths: Vec<String> = Vec::new();
    if let Some(m) = declared_main {
        probe_paths.push(m.clone());
        if !m.ends_with(".js") && !m.ends_with(".cjs") && !m.ends_with(".mjs") {
            probe_paths.push(format!("{m}.js"));
            probe_paths.push(format!("{m}/index.js"));
        }
    } else {
        probe_paths.push("index.js".into());
    }

    for rel in probe_paths {
        if let Ok(src) = parsed.read_entry_utf8(&rel) {
            return Some((rel, src));
        }
    }
    None
}

fn find_primary_preload_entry(asar_bytes: &[u8]) -> Result<(String, String)> {
    let parsed = parse_asar_bytes(asar_bytes.to_vec())?;
    let mut candidates: Vec<String> = parsed
        .list_entries()?
        .into_iter()
        .filter(|e| !e.unpacked && !e.is_symlink)
        .map(|e| e.relative_path)
        .filter(|rel| {
            let lower = rel.to_ascii_lowercase();
            !lower.starts_with("node_modules/")
                && !lower.contains("/node_modules/")
                && (lower == "preload.js" || lower.ends_with("/preload.js"))
        })
        .collect();

    if candidates.is_empty() {
        return Err(AntigravityError::MissingPreloadEntrypoint);
    }
    candidates.sort();

    let chosen = if candidates.len() == 1 {
        candidates.remove(0)
    } else {
        // When multiple `preload.js` files exist, NEVER guess by directory name alone (e.g.
        // `dist/main.js` may open `../ui/preload.js` while an auxiliary `dist/preload.js` sits
        // alongside it). Inspect the resolved main entrypoint JS for explicit `preload:` window
        // references and require a single, statically unambiguous match among `candidates`;
        // fail closed with `AmbiguousPreloadEntrypoints` whenever uncertain!
        let Some((main_rel, main_src)) = resolve_main_js_entry(&parsed) else {
            return Err(AntigravityError::AmbiguousPreloadEntrypoints(
                candidates.join(", "),
            ));
        };
        let main_dir = main_rel.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
        let scan = scan_main_js_preload_references(&main_src, main_dir);
        if scan.saw_unresolvable || scan.resolved_targets.len() != 1 {
            return Err(AntigravityError::AmbiguousPreloadEntrypoints(
                candidates.join(", "),
            ));
        }
        let target = &scan.resolved_targets[0];
        let matched: Vec<String> = candidates
            .iter()
            .filter(|c| c.eq_ignore_ascii_case(target))
            .cloned()
            .collect();
        if matched.len() == 1 {
            matched[0].clone()
        } else {
            return Err(AntigravityError::AmbiguousPreloadEntrypoints(
                candidates.join(", "),
            ));
        }
    };

    let source = parsed.read_entry_utf8(&chosen)?;
    Ok((chosen, source))
}

/// Build a pure-ASAR localization patch plan for Antigravity Desktop:
/// - Validates `pack.app == TargetApp::Antigravity` and `lint_pack(pack)`
/// - Locates the top-level `preload.js` entrypoint inside `app.asar` (aborting cleanly if absent)
/// - Injects or idempotently updates the sentinel-wrapped DOM localization runtime
/// - Never alters main binaries (`Antigravity.exe`) and preserves all `unpacked` files & symlinks
pub fn build_antigravity_asar_patch_plan(
    asar_bytes: &[u8],
    pack: &LocalizationPack,
    brand_title_mode: BrandTitleMode,
) -> Result<AntigravityAsarPatchPlan> {
    if pack.app != TargetApp::Antigravity {
        return Err(AntigravityError::InvalidPack(format!(
            "词库目标应用不匹配：期望 antigravity，实际 {}",
            pack.app.as_str()
        )));
    }
    let lint = lint_pack(pack);
    if !lint.ok {
        let detail = lint
            .issues
            .first()
            .map(|i| i.message.clone())
            .unwrap_or_default();
        return Err(AntigravityError::InvalidPack(format!(
            "Antigravity 词库质检未通过（{} 项错误）: {detail}",
            lint.error_count
        )));
    }

    let (preload_entry_path, preload_source) = find_primary_preload_entry(asar_bytes)?;
    let (runtime_block, entry_count, skip_selector_count) =
        render_antigravity_i18n_runtime(pack, brand_title_mode)?;
    let (updated_source, changed) = upsert_sentinel_block(&preload_source, &runtime_block)?;

    let mut spec = AsarPatchSpec::new();
    if changed {
        spec.replace(preload_entry_path.clone(), updated_source.into_bytes());
    }
    let pack_sha256 = pack
        .fingerprint_sha256()
        .map_err(|e| AntigravityError::InvalidPack(e.to_string()))?;

    Ok(AntigravityAsarPatchPlan {
        spec,
        preload_entry_path,
        brand_title_mode,
        entry_count,
        skip_selector_count,
        already_up_to_date: !changed,
        pack_version: pack.pack_version.clone(),
        pack_sha256,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use asar_core::fixture::AsarFixtureBuilder;
    use i18n_pack::{builtin_pack, PackLocale};

    #[test]
    fn antigravity_plan_is_idempotent_switches_brand_mode_and_embeds_skip_selectors() {
        let pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
        let mut builder = AsarFixtureBuilder::new();
        builder
            .with_package_version("antigravity", "0.9.1")
            .add_text("dist/preload.js", "window.__boot = true;\n")
            .add_text("node_modules/foo/preload.js", "ignored\n")
            .add_unpacked_file("native/binding.node", vec![1, 2, 3]);
        let (orig_bytes, _) = builder.build_bytes().unwrap();

        // 1. Initial patch with default English brand mode
        let plan1 =
            build_antigravity_asar_patch_plan(&orig_bytes, &pack, BrandTitleMode::English).unwrap();
        assert_eq!(plan1.preload_entry_path, "dist/preload.js");
        assert!(!plan1.already_up_to_date);
        assert_eq!(plan1.entry_count, pack.entries.len());
        assert_eq!(plan1.skip_selector_count, pack.content_skip_selectors.len());

        let patched1 = asar_core::patch_asar_with_spec(orig_bytes, &plan1.spec).unwrap();
        let parsed1 = parse_asar_bytes(patched1.bytes.clone()).unwrap();
        let preload1 = parsed1.read_entry_utf8("dist/preload.js").unwrap();
        assert!(preload1.contains(CCA_I18N_BEGIN));
        assert!(preload1.contains(CCA_I18N_END));
        assert!(preload1.contains(r#"const CCA_BRAND_MODE = "english";"#));
        assert!(preload1.contains(".monaco-editor"));
        assert!(preload1.contains("[data-message-content]"));
        assert!(preload1.contains("智能体管理"));

        // 2. Re-planning with same mode must be a zero-diff no-op!
        let plan2 =
            build_antigravity_asar_patch_plan(&patched1.bytes, &pack, BrandTitleMode::English)
                .unwrap();
        assert!(plan2.already_up_to_date);
        assert!(plan2.spec.is_empty());

        // 3. Switching BrandTitleMode to Hidden cleanly replaces ONLY the sentinel block (no duplication!)
        let plan3 =
            build_antigravity_asar_patch_plan(&patched1.bytes, &pack, BrandTitleMode::Hidden)
                .unwrap();
        assert!(!plan3.already_up_to_date);
        let patched3 = asar_core::patch_asar_with_spec(patched1.bytes, &plan3.spec).unwrap();
        let parsed3 = parse_asar_bytes(patched3.bytes).unwrap();
        let preload3 = parsed3.read_entry_utf8("dist/preload.js").unwrap();
        assert_eq!(preload3.matches(CCA_I18N_BEGIN).count(), 1);
        assert_eq!(preload3.matches(CCA_I18N_END).count(), 1);
        assert!(preload3.contains(r#"const CCA_BRAND_MODE = "hidden";"#));
    }

    #[test]
    fn rejects_missing_preload_and_corrupt_sentinel_block() {
        let pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
        let mut no_preload = AsarFixtureBuilder::new();
        no_preload.add_text("index.js", "console.log('hi');");
        let (bytes, _) = no_preload.build_bytes().unwrap();
        assert!(matches!(
            build_antigravity_asar_patch_plan(&bytes, &pack, BrandTitleMode::English),
            Err(AntigravityError::MissingPreloadEntrypoint)
        ));

        let err = upsert_sentinel_block(
            "/* CCA_I18N_BEGIN */ broken",
            "/* CCA_I18N_BEGIN */\n/* CCA_I18N_END */",
        )
        .unwrap_err();
        assert!(matches!(err, AntigravityError::CorruptSentinelBlock(_)));
    }

    #[test]
    fn rejects_ambiguous_multiple_preload_entrypoints_and_disambiguates_via_package_main() {
        let pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();

        // 1. Ambiguous: two sibling preload.js files with no package.json main / main JS entry.
        let mut ambiguous = AsarFixtureBuilder::new();
        ambiguous
            .add_text("alpha/preload.js", "console.log('alpha');")
            .add_text("beta/preload.js", "console.log('beta');");
        let (ambig_bytes, _) = ambiguous.build_bytes().unwrap();
        let err = build_antigravity_asar_patch_plan(&ambig_bytes, &pack, BrandTitleMode::English)
            .unwrap_err();
        assert!(
            matches!(err, AntigravityError::AmbiguousPreloadEntrypoints(_)),
            "expected AmbiguousPreloadEntrypoints, got {err:?}"
        );

        // 2. Directory match alone (without verifying window preload reference in `dist/main.js`)
        //    MUST fail closed instead of guessing `dist/preload.js`!
        let mut dir_only_no_main_js = AsarFixtureBuilder::new();
        dir_only_no_main_js
            .add_text(
                "package.json",
                r#"{"name":"antigravity","version":"1.2.3","main":"beta/main.js"}"#,
            )
            .add_text("alpha/preload.js", "console.log('alpha');")
            .add_text("beta/preload.js", "console.log('beta');");
        let (dir_only_bytes, _) = dir_only_no_main_js.build_bytes().unwrap();
        assert!(matches!(
            build_antigravity_asar_patch_plan(&dir_only_bytes, &pack, BrandTitleMode::English),
            Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
        ));

        // 3. CRITICAL: When `dist/main.js` explicitly points its BrowserWindow to `../ui/preload.js`
        //    while an auxiliary `dist/preload.js` sits in the same directory as `dist/main.js`,
        //    the planner MUST pick `ui/preload.js` (NEVER the auxiliary `dist/preload.js`)!
        let mut cross_dir_preload = AsarFixtureBuilder::new();
        cross_dir_preload
            .add_text(
                "package.json",
                r#"{"name":"antigravity","version":"1.2.4","main":"dist/main.js"}"#,
            )
            .add_text(
                "dist/main.js",
                r#"const w = new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "../ui/preload.js") } });"#,
            )
            .add_text("dist/preload.js", "console.log('auxiliary dist helper');")
            .add_text("ui/preload.js", "console.log('real ui preload');");
        let (cross_dir_bytes, _) = cross_dir_preload.build_bytes().unwrap();
        let plan_ui =
            build_antigravity_asar_patch_plan(&cross_dir_bytes, &pack, BrandTitleMode::English)
                .unwrap();
        assert_eq!(plan_ui.preload_entry_path, "ui/preload.js");

        // 3b. Multi-segment `path.join(__dirname, '..', 'ui', 'preload.js')` resolves identically.
        let mut multi_seg = AsarFixtureBuilder::new();
        multi_seg
            .add_text(
                "package.json",
                r#"{"name":"antigravity","version":"1.2.4","main":"dist/main.js"}"#,
            )
            .add_text(
                "dist/main.js",
                r#"new BrowserWindow({ webPreferences: { preload: path.join(__dirname, '..', 'ui', 'preload.js') } });"#,
            )
            .add_text("dist/preload.js", "console.log('auxiliary dist helper');")
            .add_text("ui/preload.js", "console.log('real ui preload');");
        let (multi_seg_bytes, _) = multi_seg.build_bytes().unwrap();
        let plan_multi =
            build_antigravity_asar_patch_plan(&multi_seg_bytes, &pack, BrandTitleMode::English)
                .unwrap();
        assert_eq!(plan_multi.preload_entry_path, "ui/preload.js");

        // 4. Same-directory explicit reference (`dist/main.js` -> `./preload.js`) beats root helper.
        let mut root_and_dist = AsarFixtureBuilder::new();
        root_and_dist
            .add_text(
                "package.json",
                r#"{"name":"antigravity","version":"1.2.5","main":"dist/main.js"}"#,
            )
            .add_text(
                "dist/main.js",
                r#"new BrowserWindow({ webPreferences: { preload: path.resolve(__dirname, "./preload.js") } });"#,
            )
            .add_text("preload.js", "console.log('root helper');")
            .add_text("dist/preload.js", "console.log('real dist preload');");
        let (root_and_dist_bytes, _) = root_and_dist.build_bytes().unwrap();
        let plan_dist =
            build_antigravity_asar_patch_plan(&root_and_dist_bytes, &pack, BrandTitleMode::English)
                .unwrap();
        assert_eq!(plan_dist.preload_entry_path, "dist/preload.js");

        // 5. Dynamic/unresolvable `preload:` expression in `dist/main.js` MUST fail closed!
        let mut dynamic_preload = AsarFixtureBuilder::new();
        dynamic_preload
            .add_text(
                "package.json",
                r#"{"name":"antigravity","version":"1.2.6","main":"dist/main.js"}"#,
            )
            .add_text(
                "dist/main.js",
                r#"new BrowserWindow({ webPreferences: { preload: resolveWindowPreload() } });"#,
            )
            .add_text("dist/preload.js", "console.log('dist');")
            .add_text("ui/preload.js", "console.log('ui');");
        let (dyn_bytes, _) = dynamic_preload.build_bytes().unwrap();
        assert!(matches!(
            build_antigravity_asar_patch_plan(&dyn_bytes, &pack, BrandTitleMode::English),
            Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
        ));

        // 6. Multiple distinct `preload:` references in `dist/main.js` MUST fail closed!
        let mut two_windows = AsarFixtureBuilder::new();
        two_windows
            .add_text(
                "package.json",
                r#"{"name":"antigravity","version":"1.2.7","main":"dist/main.js"}"#,
            )
            .add_text(
                "dist/main.js",
                r#"
                new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "./preload.js") } });
                new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "../ui/preload.js") } });
                "#,
            )
            .add_text("dist/preload.js", "console.log('dist');")
            .add_text("ui/preload.js", "console.log('ui');");
        let (two_win_bytes, _) = two_windows.build_bytes().unwrap();
        assert!(matches!(
            build_antigravity_asar_patch_plan(&two_win_bytes, &pack, BrandTitleMode::English),
            Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
        ));

        // 7. Root `"main": "index.js"` (or omitted `"main"`) without a resolvable `preload:`
        //    reference MUST fail closed instead of picking root `preload.js`!
        let mut root_main_unverified = AsarFixtureBuilder::new();
        root_main_unverified
            .add_text(
                "package.json",
                r#"{"name":"antigravity","version":"1.2.8","main":"index.js"}"#,
            )
            .add_text("index.js", "require('./bootstrap');")
            .add_text("preload.js", "console.log('root helper');")
            .add_text("dist/preload.js", "console.log('real dist preload');");
        let (root_unverified_bytes, _) = root_main_unverified.build_bytes().unwrap();
        assert!(matches!(
            build_antigravity_asar_patch_plan(
                &root_unverified_bytes,
                &pack,
                BrandTitleMode::English
            ),
            Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
        ));

        // 8. When `webPreferences` starts with a default `dist/preload.js` and is subsequently
        //    reassigned (via `.preload = ...` or `["preload"] = ...`) to `ui/preload.js` before
        //    creating `BrowserWindow`, the planner MUST refuse to guess and return ambiguity!
        for reassign_stmt in [
            r#"webPreferences.preload = path.join(__dirname, "../ui/preload.js");"#,
            r#"webPreferences["preload"] = path.join(__dirname, "../ui/preload.js");"#,
            r#"webPreferences.preload = getRuntimePreload();"#,
        ] {
            let mut reassigned = AsarFixtureBuilder::new();
            reassigned
                .add_text(
                    "package.json",
                    r#"{"name":"antigravity","version":"1.2.9","main":"dist/main.js"}"#,
                )
                .add_text(
                    "dist/main.js",
                    &format!(
                        r#"
                        const webPreferences = {{ preload: path.join(__dirname, "./preload.js") }};
                        {reassign_stmt}
                        new BrowserWindow({{ webPreferences }});
                        "#
                    ),
                )
                .add_text("dist/preload.js", "console.log('default dist');")
                .add_text("ui/preload.js", "console.log('reassigned ui');");
            let (reassigned_bytes, _) = reassigned.build_bytes().unwrap();
            assert!(
                matches!(
                    build_antigravity_asar_patch_plan(
                        &reassigned_bytes,
                        &pack,
                        BrandTitleMode::English
                    ),
                    Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
                ),
                "subsequent preload reassignment `{reassign_stmt}` MUST return AmbiguousPreloadEntrypoints"
            );
        }

        // 9. Merging window preferences after a default `preload` via object spread or `Object.assign`
        //    (e.g., overriding `dist/preload.js` with `ui/preload.js` at runtime) MUST fail closed!
        for merge_script in [
            r#"
            const extra = getOverrides();
            const webPreferences = { preload: path.join(__dirname, "./preload.js"), ...extra };
            new BrowserWindow({ webPreferences });
            "#,
            r#"
            const defaults = { preload: path.join(__dirname, "./preload.js") };
            const extra = getOverrides();
            const webPreferences = { ...defaults, ...extra };
            new BrowserWindow({ webPreferences });
            "#,
            r#"
            const defaults = { preload: path.join(__dirname, "./preload.js") };
            const webPreferences = Object.assign({}, defaults, getOverrides());
            new BrowserWindow({ webPreferences });
            "#,
            r#"
            const webPreferences = { preload: path.join(__dirname, "./preload.js") };
            Object.assign(webPreferences, getOverrides());
            new BrowserWindow({ webPreferences });
            "#,
            r#"
            const webPreferences = { preload: path.join(__dirname, "./preload.js") };
            Object.defineProperty(webPreferences, "preload", { value: path.join(__dirname, "../ui/preload.js") });
            new BrowserWindow({ webPreferences });
            "#,
            r#"
            const webPreferences = { preload: path.join(__dirname, "./preload.js") };
            Object.defineProperty(webPreferences, String("preload"), { value: path.join(__dirname, "../ui/preload.js") });
            new BrowserWindow({ webPreferences });
            "#,
            r#"
            const defaults = { preload: path.join(__dirname, "./preload.js") };
            const webPreferences = Object.assign({ ...defaults }, getOverrides());
            new BrowserWindow({ webPreferences });
            "#,
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            const wp = prefs;
            Object.assign(wp, getOverrides());
            new BrowserWindow({ webPreferences: wp });
            "#,
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            let wp;
            wp = prefs;
            Object.assign(wp, getOverrides());
            new BrowserWindow({ webPreferences: wp });
            "#,
            r#"
            const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
            const { webPreferences: wp } = cfg;
            Object.assign(wp, getOverrides());
            new BrowserWindow(cfg);
            "#,
            r#"
            const prefs = {};
            const wp = prefs;
            prefs.preload = path.join(__dirname, "./preload.js");
            Object.assign(wp, getOverrides());
            new BrowserWindow({ webPreferences: wp });
            "#,
            r#"
            new BrowserWindow({
              webPreferences: Object.assign(
                {},
                { preload: path.join(__dirname, "./preload.js") },
                { [getDynamicKey()]: path.join(__dirname, "../ui/preload.js") },
              ),
            });
            "#,
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            const flag = false;
            if (flag) {
              Object.assign(prefs, { preload: path.join(__dirname, "../ui/preload.js") });
            }
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            if (flag) Object.assign(prefs, { preload: path.join(__dirname, "../ui/preload.js") });
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            flag && Object.assign(prefs, { preload: path.join(__dirname, "../ui/preload.js") });
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
            if (flag) {
              cfg.webPreferences = { preload: path.join(__dirname, "../ui/preload.js") };
            }
            new BrowserWindow(cfg);
            "#,
            r#"
            const defaults = { preload: path.join(__dirname, "./preload.js") };
            console.log(defaults);
            new BrowserWindow(buildOpts());
            "#,
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            function createWindow() {
              new BrowserWindow({ webPreferences: prefs });
            }
            Object.assign(prefs, { preload: path.join(__dirname, "../ui/preload.js") });
            createWindow();
            "#,
            r#"
            const prefs = { preload: path.join(__dirname, "./preload.js") };
            mutatePrefs(prefs);
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
            delete cfg.webPreferences;
            new BrowserWindow(cfg);
            "#,
            r#"
            const wp = flag
              ? { preload: path.join(__dirname, "./preload.js") }
              : { preload: path.join(__dirname, "../ui/preload.js") };
            new BrowserWindow({ webPreferences: wp });
            "#,
            r#"
            let prefs = { preload: path.join(__dirname, "./preload.js") };
            flag ? (prefs = { preload: path.join(__dirname, "../ui/preload.js") }) : null;
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            let prefs = { preload: path.join(__dirname, "./preload.js") };
            flag ? prefs = { preload: path.join(__dirname, "../ui/preload.js") } : null;
            new BrowserWindow({ webPreferences: prefs });
            "#,
            r#"
            let prefs = { preload: path.join(__dirname, "./preload.js") };
            let maker;
            maker = () => new BrowserWindow({ webPreferences: prefs });
            prefs = { preload: path.join(__dirname, "../ui/preload.js") };
            maker();
            "#,
        ] {
            let mut merged = AsarFixtureBuilder::new();
            merged
                .add_text(
                    "package.json",
                    r#"{"name":"antigravity","version":"1.2.10","main":"dist/main.js"}"#,
                )
                .add_text("dist/main.js", merge_script)
                .add_text("dist/preload.js", "console.log('default dist');")
                .add_text("ui/preload.js", "console.log('override ui');");
            let (merged_bytes, _) = merged.build_bytes().unwrap();
            assert!(
                matches!(
                    build_antigravity_asar_patch_plan(
                        &merged_bytes,
                        &pack,
                        BrandTitleMode::English
                    ),
                    Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
                ),
                "spread / Object.assign / alias / defineProperty preload merge MUST return AmbiguousPreloadEntrypoints:\n{merge_script}"
            );
        }

        // 10. Ordinary unrelated array `["main", "preload", "renderer"]`, unrelated `{ ...process.env }`,
        //     `Object.defineProperty(config, "channel", { value: "preload" })`, configs whose FINAL
        //     explicit `preload` (including computed `["preload"]` and overriding an earlier `defaults`
        //     with `preload: dist`) determines the window preload, AND rebinding an alias (`wp = prefs; wp = {};`)
        //     before mutating the new `wp` MUST resolve cleanly to the real loaded entrypoint!
        for (expected_preload, unambiguous_script) in [
            (
                "ui/preload.js",
                r#"
                const layers = ["main", "preload", "renderer"];
                const env = { ...process.env, NODE_ENV: "production" };
                const state = Object.assign({}, { ready: true });
                Object.defineProperty(config, "channel", { value: "preload" });
                Reflect.set(config, "role", "preload");
                new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "../ui/preload.js") } });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const settings = getBaseSettings();
                new BrowserWindow({ webPreferences: { ...settings, preload: path.join(__dirname, "../ui/preload.js") } });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const settings = getBaseSettings();
                const webPreferences = Object.assign({}, settings, { preload: path.join(__dirname, "../ui/preload.js") });
                new BrowserWindow({ webPreferences });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const settings = getBaseSettings();
                new BrowserWindow({
                  webPreferences: Object.assign({}, settings, { preload: path.join(__dirname, "../ui/preload.js") }, { contextIsolation: true }),
                });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                new BrowserWindow({
                  webPreferences: Object.assign(
                    {},
                    { preload: path.join(__dirname, "./preload.js") },
                    { ["preload"]: path.join(__dirname, "../ui/preload.js") },
                  ),
                });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const defaults = { preload: path.join(__dirname, "./preload.js") };
                new BrowserWindow({
                  webPreferences: { ...defaults, preload: path.join(__dirname, "../ui/preload.js") },
                });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const defaults = { preload: path.join(__dirname, "./preload.js") };
                const webPreferences = Object.assign(
                  {},
                  defaults,
                  { preload: path.join(__dirname, "../ui/preload.js") },
                );
                new BrowserWindow({ webPreferences });
                "#,
            ),
            (
                "dist/preload.js",
                r#"
                const prefs = { preload: path.join(__dirname, "./preload.js") };
                let wp = prefs;
                wp = {};
                Object.assign(wp, getOverrides());
                new BrowserWindow({ webPreferences: prefs });
                "#,
            ),
            (
                "dist/preload.js",
                r#"
                const prefs = { preload: path.join(__dirname, "./preload.js") };
                function unused() {
                  const prefs = { preload: path.join(__dirname, "../ui/preload.js") };
                  return prefs;
                }
                new BrowserWindow({ webPreferences: prefs });
                "#,
            ),
            (
                "dist/preload.js",
                r#"
                const prefs = { preload: path.join(__dirname, "./preload.js") };
                function helper(prefs) {
                  Object.assign(prefs, { preload: path.join(__dirname, "../ui/preload.js") });
                }
                new BrowserWindow({ webPreferences: prefs });
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
                cfg.webPreferences = { preload: path.join(__dirname, "../ui/preload.js") };
                new BrowserWindow(cfg);
                "#,
            ),
            (
                "ui/preload.js",
                r#"
                const cfg = { webPreferences: { preload: path.join(__dirname, "./preload.js") } };
                cfg["webPreferences"] = { preload: path.join(__dirname, "../ui/preload.js") };
                new BrowserWindow(cfg);
                "#,
            ),
        ] {
            let mut unambiguous = AsarFixtureBuilder::new();
            unambiguous
                .add_text(
                    "package.json",
                    r#"{"name":"antigravity","version":"1.2.11","main":"dist/main.js"}"#,
                )
                .add_text("dist/main.js", unambiguous_script)
                .add_text("dist/preload.js", "console.log('auxiliary dist');")
                .add_text("ui/preload.js", "console.log('real ui preload');");
            let (unambiguous_bytes, _) = unambiguous.build_bytes().unwrap();
            let plan_unambiguous = build_antigravity_asar_patch_plan(
                &unambiguous_bytes,
                &pack,
                BrandTitleMode::English,
            )
            .unwrap_or_else(|e| {
                panic!("unambiguous preload script should resolve to {expected_preload}, got {e:?}:\n{unambiguous_script}")
            });
            assert_eq!(plan_unambiguous.preload_entry_path, expected_preload);
        }
    }

    #[test]
    fn injected_preload_script_runs_in_real_node_dom_with_shadow_root_contenteditable_and_chat_exclusions(
    ) {
        let pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
        let mut builder = AsarFixtureBuilder::new();
        builder
            .with_package_version("antigravity", "1.4.0")
            .add_text("dist/preload.js", "/* orig preload */\n");
        let (orig_bytes, _) = builder.build_bytes().unwrap();
        // Verify mandatory exclusions cannot be weakened even when a pack empties `content_skip_selectors`.
        let mut minimal_pack = pack.clone();
        minimal_pack.content_skip_selectors.clear();
        let plan =
            build_antigravity_asar_patch_plan(&orig_bytes, &minimal_pack, BrandTitleMode::English)
                .unwrap();
        let patched = asar_core::patch_asar_with_spec(orig_bytes, &plan.spec).unwrap();
        let parsed = parse_asar_bytes(patched.bytes).unwrap();
        let preload_js = parsed.read_entry_utf8("dist/preload.js").unwrap();

        let tmp = std::env::temp_dir().join(format!(
            "cca-ag-dom-node-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let script_path = tmp.join("run_dom_test.mjs");

        let harness = format!(
            r#"import assert from "node:assert/strict";

class MockNode {{
  constructor(nodeType, tagName = null, attrs = {{}}) {{
    this.nodeType = nodeType;
    this.tagName = tagName ? tagName.toUpperCase() : null;
    this.attrs = {{ ...attrs }};
    this.childNodes = [];
    this.parentNode = null;
    this.parentElement = null;
    this.shadowRoot = null;
    this.host = null;
    this.nodeValue = null;
  }}
  appendChild(child) {{
    child.parentNode = this;
    child.parentElement = this.nodeType === 1 ? this : null;
    this.childNodes.push(child);
    return child;
  }}
  getAttribute(name) {{
    return Object.prototype.hasOwnProperty.call(this.attrs, name) ? this.attrs[name] : null;
  }}
  setAttribute(name, val) {{
    this.attrs[name] = String(val);
  }}
  get isContentEditable() {{
    const ce = this.getAttribute("contenteditable");
    return ce !== null && String(ce).trim().toLowerCase() !== "false";
  }}
  getRootNode() {{
    let cur = this;
    while (cur.parentNode) cur = cur.parentNode;
    return cur;
  }}
  matchesSingle(sel) {{
    const s = sel.trim();
    if (!s || this.nodeType !== 1) return false;
    if (s.startsWith(".")) {{
      const cls = (this.getAttribute("class") || "").split(/\s+/);
      return cls.includes(s.slice(1));
    }}
    const attrEq = s.match(/^\[([a-zA-Z0-9_-]+)=['"]([^'"]*)['"]\]$/);
    if (attrEq) {{
      return this.getAttribute(attrEq[1]) === attrEq[2];
    }}
    const attrContains = s.match(/^\[([a-zA-Z0-9_-]+)\*=['"]([^'"]*)['"]\]$/);
    if (attrContains) {{
      const v = this.getAttribute(attrContains[1]);
      return v !== null && v.includes(attrContains[2]);
    }}
    const attrHas = s.match(/^\[([a-zA-Z0-9_-]+)\]$/);
    if (attrHas) {{
      return this.getAttribute(attrHas[1]) !== null;
    }}
    if (s === "[contenteditable]:not([contenteditable='false'])") {{
      const ce = this.getAttribute("contenteditable");
      return ce !== null && ce !== "false";
    }}
    return this.tagName === s.toUpperCase();
  }}
  closest(query) {{
    const selectors = query.split(",").map((x) => x.trim()).filter(Boolean);
    let cur = this;
    while (cur && cur.nodeType === 1) {{
      if (selectors.some((sel) => cur.matchesSingle(sel))) return cur;
      cur = cur.parentElement;
    }}
    return null;
  }}
  attachShadow() {{
    const sr = new MockNode(11);
    sr.host = this;
    this.shadowRoot = sr;
    return sr;
  }}
}}

function text(val) {{
  const n = new MockNode(3);
  n.nodeValue = val;
  return n;
}}

const root = new MockNode(1, "html");
const uiButton = root.appendChild(new MockNode(1, "button", {{ title: "Agent Manager" }}));
const uiText = uiButton.appendChild(text("Agent Manager"));
const settingsBtn = root.appendChild(new MockNode(1, "button"));
const settingsBtnText = settingsBtn.appendChild(text("Settings"));

// Antigravity actual prompt / assistant response nodes (`data-testid`, tag, AND class variants)
// MUST NEVER translate "Settings"!
const userStepTestId = root.appendChild(new MockNode(1, "div", {{ "data-testid": "user-input-step" }}));
const userStepTestIdText = userStepTestId.appendChild(new MockNode(1, "p")).appendChild(text("Settings"));

const plannerTestId = root.appendChild(new MockNode(1, "div", {{ "data-testid": "planner-response-text" }}));
const plannerTestIdText = plannerTestId.appendChild(new MockNode(1, "p")).appendChild(text("Settings"));

const userStepTag = root.appendChild(new MockNode(1, "user-input-step"));
const userStepTagText = userStepTag.appendChild(new MockNode(1, "p")).appendChild(text("Settings"));

const userStepCls = root.appendChild(new MockNode(1, "div", {{ class: "user-input-step" }}));
const userStepClsText = userStepCls.appendChild(new MockNode(1, "span")).appendChild(text("Settings"));

const plannerTag = root.appendChild(new MockNode(1, "planner-response-text"));
const plannerTagText = plannerTag.appendChild(new MockNode(1, "p")).appendChild(text("Settings"));

const plannerCls = root.appendChild(new MockNode(1, "div", {{ class: "planner-response-text" }}));
const plannerClsText = plannerCls.appendChild(new MockNode(1, "span")).appendChild(text("Settings"));

// Direct Text node inside open ShadowRoot (parentElement === null, parentNode.host === hostEl)
const uiHost = root.appendChild(new MockNode(1, "x-toolbar"));
const uiShadow = uiHost.attachShadow();
const shadowDirectText = uiShadow.appendChild(text("Agent Manager"));

// Direct Text node inside open ShadowRoot whose host is a chat message container -> MUST stay untouched!
const msgHost = root.appendChild(new MockNode(1, "x-msg", {{ "data-message-role": "assistant" }}));
const msgShadow = msgHost.attachShadow();
const msgShadowText = msgShadow.appendChild(text("Agent Manager"));

// Bare `contenteditable=""` & `contenteditable="plaintext-only"` & `role="textbox"`
const ceEmpty = root.appendChild(new MockNode(1, "div", {{ contenteditable: "" }}));
const ceEmptyText = ceEmpty.appendChild(new MockNode(1, "span")).appendChild(text("Agent Manager"));

const cePlain = root.appendChild(new MockNode(1, "div", {{ contenteditable: "plaintext-only" }}));
const cePlainText = cePlain.appendChild(new MockNode(1, "span")).appendChild(text("Agent Manager"));

const roleTextbox = root.appendChild(new MockNode(1, "div", {{ role: "textbox" }}));
const roleTextboxText = roleTextbox.appendChild(new MockNode(1, "span")).appendChild(text("Agent Manager"));

// Chat message / markdown containers
const msgId = root.appendChild(new MockNode(1, "div", {{ "data-message-id": "m1" }}));
const msgIdText = msgId.appendChild(new MockNode(1, "p")).appendChild(text("Agent Manager"));

const chatMsg = root.appendChild(new MockNode(1, "div", {{ class: "chat-message prose" }}));
const chatMsgText = chatMsg.appendChild(new MockNode(1, "p")).appendChild(text("Agent Manager"));

const monaco = root.appendChild(new MockNode(1, "div", {{ class: "monaco-editor" }}));
const monacoText = monaco.appendChild(new MockNode(1, "span")).appendChild(text("Agent Manager"));

// Brand title mode = english must preserve "Antigravity"
const brandSpan = root.appendChild(new MockNode(1, "span")).appendChild(text("Antigravity"));

globalThis.Element = MockNode;
globalThis.window = globalThis;
globalThis.document = {{
  readyState: "complete",
  documentElement: root,
  createTreeWalker(start) {{
    const list = [];
    const walk = (n) => {{
      for (const c of n.childNodes) {{
        list.push(c);
        walk(c);
      }}
    }};
    walk(start);
    let idx = 0;
    return {{ nextNode: () => (idx < list.length ? list[idx++] : null) }};
  }},
}};

{preload_js}

assert.equal(uiText.nodeValue, "智能体管理", "normal UI label should translate");
assert.equal(uiButton.getAttribute("title"), "智能体管理", "normal UI title attr should translate");
assert.equal(settingsBtnText.nodeValue, "设置", "normal UI Settings button should translate");
assert.equal(userStepTestIdText.nodeValue, "Settings", "[data-testid='user-input-step'] must NEVER translate user input");
assert.equal(plannerTestIdText.nodeValue, "Settings", "[data-testid='planner-response-text'] must NEVER translate assistant response");
assert.equal(userStepTagText.nodeValue, "Settings", "<user-input-step> must NEVER translate user input");
assert.equal(userStepClsText.nodeValue, "Settings", ".user-input-step must NEVER translate user input");
assert.equal(plannerTagText.nodeValue, "Settings", "<planner-response-text> must NEVER translate response");
assert.equal(plannerClsText.nodeValue, "Settings", ".planner-response-text must NEVER translate response");
assert.equal(shadowDirectText.nodeValue, "智能体管理", "direct Text child of open ShadowRoot should translate");
assert.equal(msgShadowText.nodeValue, "Agent Manager", "ShadowRoot under data-message-role host must stay untouched");
assert.equal(ceEmptyText.nodeValue, "Agent Manager", "contenteditable='' must stay untouched");
assert.equal(cePlainText.nodeValue, "Agent Manager", "contenteditable='plaintext-only' must stay untouched");
assert.equal(roleTextboxText.nodeValue, "Agent Manager", "role='textbox' must stay untouched");
assert.equal(msgIdText.nodeValue, "Agent Manager", "data-message-id must stay untouched");
assert.equal(chatMsgText.nodeValue, "Agent Manager", "chat-message/prose must stay untouched");
assert.equal(monacoText.nodeValue, "Agent Manager", "monaco-editor must stay untouched");
assert.equal(brandSpan.nodeValue, "Antigravity", "BrandTitleMode::English must preserve Antigravity");
console.log("ANTIGRAVITY_DOM_RUNTIME_OK");
"#
        );

        std::fs::write(&script_path, harness).unwrap();
        let out = std::process::Command::new("node")
            .arg(&script_path)
            .output()
            .expect("node executable must be available for Antigravity DOM runtime test");
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(
            out.status.success(),
            "Node.js Antigravity DOM runtime check failed:\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("ANTIGRAVITY_DOM_RUNTIME_OK"));
    }

    #[test]
    fn invalid_or_unsupported_external_skip_selector_cannot_disable_builtin_message_protection() {
        let mut pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
        // 1. A syntactically broken selector MUST be rejected by `build_antigravity_asar_patch_plan` (via `lint_pack`).
        let mut broken_pack = pack.clone();
        broken_pack.content_skip_selectors.push("div[broken".into());
        let mut builder = AsarFixtureBuilder::new();
        builder
            .with_package_version("antigravity", "1.4.1")
            .add_text("dist/preload.js", "/* orig preload */\n");
        let (orig_bytes, _) = builder.build_bytes().unwrap();
        let err =
            build_antigravity_asar_patch_plan(&orig_bytes, &broken_pack, BrandTitleMode::English)
                .unwrap_err();
        assert!(
            matches!(err, AntigravityError::InvalidPack(_)),
            "malformed external CSS selector must fail pack lint, got: {err:?}"
        );

        // 2. Even when `render_antigravity_i18n_runtime` is handed BOTH a malformed selector
        //    (`div[broken`, filtered in Rust) AND a browser-unsupported pseudo selector
        //    (`:cca-unsupported-pseudo(div)`, passes static syntax lint, reaches JS `CCA_EXTRA_SKIP_SELECTORS`,
        //    and throws DOM SyntaxError at runtime) alongside a valid custom selector (`.custom-user-note`),
        //    ALL mandatory built-in message protections (`[data-testid='user-input-step']`,
        //    `[data-testid='planner-response-text']`) AND the valid custom selector MUST continue
        //    protecting user/assistant text!
        pack.content_skip_selectors.push("div[broken".into());
        pack.content_skip_selectors
            .push(":cca-unsupported-pseudo(div)".into());
        pack.content_skip_selectors.push(".custom-user-note".into());
        let (runtime_js, _, _) =
            render_antigravity_i18n_runtime(&pack, BrandTitleMode::English).unwrap();
        assert!(
            !runtime_js.contains("div[broken"),
            "malformed selector must be filtered out before JS codegen"
        );
        assert!(
            runtime_js.contains(":cca-unsupported-pseudo(div)"),
            "browser-unsupported pseudo selector must reach JS runtime to prove runtime DOM isolation"
        );

        let tmp = std::env::temp_dir().join(format!(
            "cca-ag-bad-sel-node-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let script_path = tmp.join("run_bad_sel_test.mjs");

        let harness = format!(
            r#"import assert from "node:assert/strict";

class MockNode {{
  constructor(nodeType, tagName = null, attrs = {{}}) {{
    this.nodeType = nodeType;
    this.tagName = tagName ? tagName.toUpperCase() : null;
    this.attrs = {{ ...attrs }};
    this.childNodes = [];
    this.parentNode = null;
    this.parentElement = null;
    this.nodeValue = null;
  }}
  appendChild(child) {{
    child.parentNode = this;
    child.parentElement = this.nodeType === 1 ? this : null;
    this.childNodes.push(child);
    return child;
  }}
  getAttribute(name) {{
    return Object.prototype.hasOwnProperty.call(this.attrs, name) ? this.attrs[name] : null;
  }}
  setAttribute(name, val) {{
    this.attrs[name] = String(val);
  }}
  get isContentEditable() {{
    const ce = this.getAttribute("contenteditable");
    return ce !== null && String(ce).trim().toLowerCase() !== "false";
  }}
  getRootNode() {{
    let cur = this;
    while (cur.parentNode) cur = cur.parentNode;
    return cur;
  }}
  matchesSingle(sel) {{
    const s = sel.trim();
    if (!s) throw new SyntaxError("Empty selector");
    if (s.includes("cca-unsupported-pseudo") || s.includes("[broken")) {{
      throw new SyntaxError("Failed to execute selector: " + s);
    }}
    if (this.nodeType !== 1) return false;
    if (s.startsWith(".")) {{
      const cls = (this.getAttribute("class") || "").split(/\s+/);
      return cls.includes(s.slice(1));
    }}
    const attrEq = s.match(/^\[([a-zA-Z0-9_-]+)=['"]([^'"]*)['"]\]$/);
    if (attrEq) return this.getAttribute(attrEq[1]) === attrEq[2];
    const attrContains = s.match(/^\[([a-zA-Z0-9_-]+)\*=['"]([^'"]*)['"]\]$/);
    if (attrContains) {{
      const v = this.getAttribute(attrContains[1]);
      return v !== null && v.includes(attrContains[2]);
    }}
    const attrHas = s.match(/^\[([a-zA-Z0-9_-]+)\]$/);
    if (attrHas) return this.getAttribute(attrHas[1]) !== null;
    if (s === "[contenteditable]:not([contenteditable='false'])") {{
      const ce = this.getAttribute("contenteditable");
      return ce !== null && ce !== "false";
    }}
    return this.tagName === s.toUpperCase();
  }}
  matches(query) {{
    const selectors = query.split(",").map((x) => x.trim());
    let hit = false;
    for (const sel of selectors) {{
      if (this.matchesSingle(sel)) hit = true;
    }}
    return hit;
  }}
  closest(query) {{
    const selectors = query.split(",").map((x) => x.trim());
    // Mirror real browser behavior: validate EVERY selector in a comma-separated list first;
    // a single invalid selector throws SyntaxError for the whole query!
    for (const sel of selectors) {{
      this.matchesSingle(sel);
    }}
    let cur = this;
    while (cur && cur.nodeType === 1) {{
      if (selectors.some((sel) => cur.matchesSingle(sel))) return cur;
      cur = cur.parentElement;
    }}
    return null;
  }}
}}

function text(val) {{
  const n = new MockNode(3);
  n.nodeValue = val;
  return n;
}}

const root = new MockNode(1, "html");
const uiBtnText = root.appendChild(new MockNode(1, "button")).appendChild(text("Settings"));
const userStepText = root
  .appendChild(new MockNode(1, "div", {{ "data-testid": "user-input-step" }}))
  .appendChild(new MockNode(1, "p"))
  .appendChild(text("Settings"));
const plannerText = root
  .appendChild(new MockNode(1, "div", {{ "data-testid": "planner-response-text" }}))
  .appendChild(new MockNode(1, "p"))
  .appendChild(text("Settings"));
const customSkipText = root
  .appendChild(new MockNode(1, "div", {{ class: "custom-user-note" }}))
  .appendChild(new MockNode(1, "span"))
  .appendChild(text("Settings"));

globalThis.Element = MockNode;
globalThis.window = globalThis;
globalThis.document = {{
  readyState: "complete",
  documentElement: root,
  createTreeWalker(start) {{
    const list = [];
    const walk = (n) => {{
      for (const c of n.childNodes) {{
        list.push(c);
        walk(c);
      }}
    }};
    walk(start);
    let idx = 0;
    return {{ nextNode: () => (idx < list.length ? list[idx++] : null) }};
  }},
}};

{runtime_js}

assert.equal(uiBtnText.nodeValue, "设置", "normal UI button must still translate");
assert.equal(userStepText.nodeValue, "Settings", "mandatory [data-testid='user-input-step'] must NEVER be disabled by bad external selector");
assert.equal(plannerText.nodeValue, "Settings", "mandatory [data-testid='planner-response-text'] must NEVER be disabled by bad external selector");
assert.equal(customSkipText.nodeValue, "Settings", "valid external selector must still work alongside an unsupported external selector");
console.log("ANTIGRAVITY_BAD_SELECTOR_ISOLATION_OK");
"#
        );

        std::fs::write(&script_path, harness).unwrap();
        let out = std::process::Command::new("node")
            .arg(&script_path)
            .output()
            .expect("node executable must be available");
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(
            out.status.success(),
            "Node.js selector isolation check failed:\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("ANTIGRAVITY_BAD_SELECTOR_ISOLATION_OK")
        );
    }
}
