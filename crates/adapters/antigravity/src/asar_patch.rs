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

use std::collections::BTreeMap;

use asar_core::{parse_asar_bytes, AsarPatchSpec};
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
    None,
    Known(String),
    Unknown,
}

#[derive(Debug, Clone)]
struct ObjState {
    preload: PreloadValue,
    web_prefs: Option<ObjId>,
    web_prefs_opaque: bool,
    is_web_prefs_target: bool,
    consumed_as_source: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExprVal {
    Obj(ObjId),
    Opaque,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MainCallKind {
    Other,
    ReflectivePropWrite { key_arg: usize },
    ObjectAssign,
    BrowserWindow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BindingKind {
    Assign,
    Prop,
}

#[derive(Debug, Clone)]
enum MainScanDelim {
    Brace {
        obj_id: ObjId,
        binding_name: Option<String>,
        binding_kind: Option<BindingKind>,
        destruct_bindings: Vec<(String, String)>,
    },
    Bracket,
    Paren {
        call_kind: MainCallKind,
        assigned_to: Option<String>,
        assigned_kind: Option<BindingKind>,
        arg_index: usize,
        arg_is_spread: bool,
        first_spread_arg: Option<usize>,
        cur_arg_val: Option<ExprVal>,
        cur_arg_saw_token: bool,
        cur_arg_member_base: Option<ObjId>,
        args: Vec<ExprVal>,
        reflective_hits_preload: bool,
    },
}

fn merge_preload(dst: &mut PreloadValue, src: &PreloadValue) {
    match src {
        PreloadValue::None => {}
        PreloadValue::Known(p) => *dst = PreloadValue::Known(p.clone()),
        PreloadValue::Unknown => *dst = PreloadValue::Unknown,
    }
}

fn eval_preload_rhs(rhs: &str, main_dir: &str) -> PreloadValue {
    match tokenize_preload_rhs(rhs).and_then(|toks| resolve_preload_tokens(&toks, main_dir)) {
        Some(path) => PreloadValue::Known(path),
        None => PreloadValue::Unknown,
    }
}

fn is_ignored_binding_ident(ident: &str) -> bool {
    matches!(
        ident,
        "true"
            | "false"
            | "null"
            | "undefined"
            | "this"
            | "super"
            | "typeof"
            | "void"
            | "await"
            | "yield"
            | "new"
            | "in"
            | "of"
            | "instanceof"
            | "return"
            | "const"
            | "let"
            | "var"
            | "if"
            | "else"
            | "function"
            | "class"
            | "Object"
            | "Reflect"
            | "Array"
            | "String"
            | "BrowserWindow"
            | "BrowserView"
            | "WebContentsView"
            | "require"
            | "module"
            | "exports"
            | "process"
            | "globalThis"
            | "window"
            | "__dirname"
            | "path"
    )
}

fn is_simple_js_ident(s: &str) -> bool {
    let bytes = s.as_bytes();
    !bytes.is_empty()
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_' || bytes[0] == b'$')
        && bytes[1..]
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$')
}

/// Resolve a simple object expression (`prefs`, `(prefs)`, `cfg.webPreferences`) against the
/// current variable environment `env` and abstract object heap `objects`.
fn resolve_simple_expr_obj(
    expr: &str,
    env: &std::collections::HashMap<String, ObjId>,
    objects: &[ObjState],
) -> Option<ObjId> {
    let mut s = expr.trim();
    while s.starts_with('(') && s.ends_with(')') && s.len() >= 2 {
        let mut depth = 0usize;
        let mut wraps_all = true;
        for (idx, b) in s.bytes().enumerate() {
            if b == b'(' {
                depth += 1;
            } else if b == b')' {
                depth = depth.saturating_sub(1);
                if depth == 0 && idx + 1 < s.len() {
                    wraps_all = false;
                    break;
                }
            }
        }
        if wraps_all {
            s = s[1..s.len() - 1].trim();
        } else {
            break;
        }
    }
    if is_simple_js_ident(s) {
        return env.get(s).copied();
    }
    if let Some((base_raw, prop_raw)) = s.rsplit_once('.') {
        let prop = prop_raw.trim();
        if prop == "webPreferences" {
            let base = base_raw.trim().trim_end_matches('?').trim();
            if let Some(base_id) = resolve_simple_expr_obj(base, env, objects) {
                return objects[base_id.0].web_prefs;
            }
        }
    }
    None
}

fn find_matching_bracket_in_main(bytes: &[u8], lbracket_idx: usize) -> Option<usize> {
    let mut i = lbracket_idx + 1;
    let limit = (lbracket_idx + 512).min(bytes.len());
    let mut depth = 1usize;
    while i < limit {
        let b = bytes[i];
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
        if b == b'\'' || b == b'"' || b == b'`' {
            let q = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if b == b'[' {
            depth += 1;
        } else if b == b']' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn decode_static_quoted_key(inner: &str) -> Option<String> {
    let mut s = inner.trim();
    while s.starts_with('(') && s.ends_with(')') && s.len() >= 2 {
        s = s[1..s.len() - 1].trim();
    }
    let bytes = s.as_bytes();
    if bytes.len() < 2 {
        return None;
    }
    let q = bytes[0];
    if !matches!(q, b'"' | b'\'' | b'`') || bytes[bytes.len() - 1] != q {
        return None;
    }
    let mut i = 1usize;
    while i + 1 < bytes.len() {
        if bytes[i] == b'\\' && i + 2 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == q {
            return None;
        }
        if q == b'`' && bytes[i] == b'$' && bytes.get(i + 1) == Some(&b'{') {
            return None;
        }
        i += 1;
    }
    decode_js_string_literal(&s[1..s.len() - 1])
}

fn expr_starts_with_object_or_assign(rhs: &str) -> bool {
    let mut s = rhs.trim();
    while s.starts_with('(') {
        s = s[1..].trim_start();
    }
    s.starts_with('{') || s.starts_with("Object.assign") || s.starts_with("Object .assign")
}

fn record_arg_value(stack: &mut [MainScanDelim], val: ExprVal) {
    if let Some(MainScanDelim::Paren {
        cur_arg_val,
        cur_arg_saw_token,
        cur_arg_member_base,
        ..
    }) = stack.last_mut()
    {
        *cur_arg_saw_token = true;
        *cur_arg_member_base = None;
        if cur_arg_val.is_none() {
            *cur_arg_val = Some(val);
        } else {
            *cur_arg_val = Some(ExprVal::Opaque);
        }
    }
}

fn apply_preload_mutation(
    recv: Option<&str>,
    rhs_val: PreloadValue,
    env: &std::collections::HashMap<String, ObjId>,
    objects: &mut [ObjState],
    saw_global_unresolvable: &mut bool,
) {
    if let Some(obj_id) = recv.and_then(|name| env.get(name).copied()) {
        let cur = &mut objects[obj_id.0].preload;
        if *cur == PreloadValue::None {
            *cur = rhs_val;
        } else if *cur != rhs_val {
            // Reassigning an already-initialized preload via a later statement (`.preload = ...`
            // or `["preload"] = ...`) could be conditional or overwrite defaults — fail closed!
            *cur = PreloadValue::Unknown;
        }
    } else {
        *saw_global_unresolvable = true;
    }
}

fn scan_main_js_preload_references(source: &str, main_dir: &str) -> MainPreloadScan {
    let bytes = source.as_bytes();
    let mut i = 0usize;
    let mut prev_non_ws: Option<u8> = None;
    let mut last_ident: Option<String> = None;
    let mut prev_ident: Option<String> = None;
    let mut prev2_ident: Option<String> = None;
    let mut last_ident_before_sep: Option<String> = None;
    let mut pending_assign_lhs: Option<String> = None;
    let mut pending_assign_kind: Option<BindingKind> = None;
    let mut stack: Vec<MainScanDelim> = Vec::new();
    let mut objects: Vec<ObjState> = Vec::new();
    let mut env: std::collections::HashMap<String, ObjId> = std::collections::HashMap::new();
    let mut window_preloads: Vec<PreloadValue> = Vec::new();
    let mut saw_global_unresolvable = false;

    let alloc_obj = |objects: &mut Vec<ObjState>, preload: PreloadValue, is_wp: bool| -> ObjId {
        let id = ObjId(objects.len());
        objects.push(ObjState {
            preload,
            web_prefs: None,
            web_prefs_opaque: false,
            is_web_prefs_target: is_wp,
            consumed_as_source: false,
        });
        id
    };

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

        // Spread operator `...expr` inside object literals or call arguments.
        if b == b'.' && i + 2 < bytes.len() && bytes[i + 1] == b'.' && bytes[i + 2] == b'.' {
            let rhs_start = i + 3;
            let rhs_end = find_js_expr_end(bytes, rhs_start);
            let spread_expr = &source[rhs_start..rhs_end];
            match stack.last_mut() {
                Some(MainScanDelim::Brace { obj_id, .. }) => {
                    let cur_id = *obj_id;
                    if let Some(src_id) = resolve_simple_expr_obj(spread_expr, &env, &objects) {
                        let src_preload = objects[src_id.0].preload.clone();
                        let src_wp = objects[src_id.0].web_prefs;
                        let src_wp_opaque = objects[src_id.0].web_prefs_opaque;
                        merge_preload(&mut objects[cur_id.0].preload, &src_preload);
                        objects[src_id.0].consumed_as_source = true;
                        if src_wp.is_some() {
                            objects[cur_id.0].web_prefs = src_wp;
                        } else if src_wp_opaque {
                            objects[cur_id.0].web_prefs_opaque = true;
                        }
                    } else {
                        merge_preload(&mut objects[cur_id.0].preload, &PreloadValue::Unknown);
                    }
                    i = rhs_end;
                    prev_non_ws = None;
                    continue;
                }
                Some(MainScanDelim::Paren {
                    arg_index,
                    arg_is_spread,
                    first_spread_arg,
                    cur_arg_val,
                    cur_arg_saw_token,
                    ..
                }) => {
                    *arg_is_spread = true;
                    if first_spread_arg.is_none() {
                        *first_spread_arg = Some(*arg_index);
                    }
                    *cur_arg_val = Some(ExprVal::Opaque);
                    *cur_arg_saw_token = true;
                }
                _ => {}
            }
            i += 3;
            prev_non_ws = Some(b'.');
            continue;
        }

        // Quoted key (`"preload": ...` / `'preload': ...`), bracket property assignment
        // (`opts["preload"] = ...`), or reflective property-key write at key_arg of
        // `defineProperty(...)` / `Reflect.set(...)`.
        if b == b'\'' || b == b'"' || b == b'`' {
            let q = b;
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            let lit = &source[start..i];
            if q != b'`' && (lit == "\"preload\"" || lit == "'preload'") {
                let mut j = i;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if bytes.get(j) == Some(&b':') && bytes.get(j + 1) != Some(&b':') {
                    let rhs_start = j + 1;
                    let rhs_end = find_js_expr_end(bytes, rhs_start);
                    let val = eval_preload_rhs(&source[rhs_start..rhs_end], main_dir);
                    if let Some(MainScanDelim::Brace { obj_id, .. }) = stack.last() {
                        objects[obj_id.0].preload = val;
                    } else {
                        let _ = alloc_obj(&mut objects, val, false);
                    }
                    i = rhs_end;
                    prev_non_ws = None;
                    continue;
                }
                if prev_non_ws == Some(b'[') && bytes.get(j) == Some(&b']') {
                    let mut k = j + 1;
                    while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                        k += 1;
                    }
                    if bytes.get(k) == Some(&b'=') && !matches!(bytes.get(k + 1), Some(b'=' | b'>'))
                    {
                        let rhs_start = k + 1;
                        let rhs_end = find_js_expr_end(bytes, rhs_start);
                        let val = eval_preload_rhs(&source[rhs_start..rhs_end], main_dir);
                        apply_preload_mutation(
                            last_ident.as_deref(),
                            val,
                            &env,
                            &mut objects,
                            &mut saw_global_unresolvable,
                        );
                        if matches!(stack.last(), Some(MainScanDelim::Bracket)) {
                            stack.pop();
                        }
                        i = rhs_end;
                        prev_non_ws = None;
                        continue;
                    }
                    if matches!(
                        (bytes.get(k), bytes.get(k + 1), bytes.get(k + 2)),
                        (Some(b'?'), Some(b'?'), Some(b'='))
                            | (Some(b'|'), Some(b'|'), Some(b'='))
                            | (Some(b'&'), Some(b'&'), Some(b'='))
                    ) {
                        apply_preload_mutation(
                            last_ident.as_deref(),
                            PreloadValue::Unknown,
                            &env,
                            &mut objects,
                            &mut saw_global_unresolvable,
                        );
                        if matches!(stack.last(), Some(MainScanDelim::Bracket)) {
                            stack.pop();
                        }
                        i = k + 3;
                        prev_non_ws = None;
                        continue;
                    }
                }
                // ONLY mark `"preload"` as a reflective property write when inside the
                // property-key argument (`arg_index == key_arg`, e.g., arg 1 of
                // `Object.defineProperty(target, "preload", desc)` or `Reflect.set(target, "preload", val)`),
                // NOT when `"preload"` appears in descriptor/value arg 2 (e.g.,
                // `Object.defineProperty(config, "channel", { value: "preload" })`) or ordinary arrays!
                for frame in stack.iter_mut() {
                    if let MainScanDelim::Paren {
                        call_kind: MainCallKind::ReflectivePropWrite { key_arg },
                        arg_index,
                        first_spread_arg,
                        reflective_hits_preload,
                        ..
                    } = frame
                    {
                        if *arg_index == *key_arg || first_spread_arg.is_some_and(|s| s <= *key_arg)
                        {
                            *reflective_hits_preload = true;
                        }
                    }
                }
            }
            record_arg_value(&mut stack, ExprVal::Opaque);
            prev_non_ws = Some(q);
            continue;
        }

        // Identifiers
        if b.is_ascii_alphabetic() || b == b'_' || b == b'$' {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
            {
                i += 1;
            }
            let ident = &source[start..i];
            let mut after_ident = i;
            while after_ident < bytes.len() && bytes[after_ident].is_ascii_whitespace() {
                after_ident += 1;
            }
            let next_after_ident = bytes.get(after_ident).copied();
            let followed_by_member_dot = next_after_ident == Some(b'.')
                || (next_after_ident == Some(b'?') && bytes.get(after_ident + 1) == Some(&b'.'));
            let followed_by_call = next_after_ident == Some(b'(');

            // Handle `preload: <rhs>`, `obj.preload = <rhs>`, `{ preload }` shorthand.
            if ident == "preload" {
                if prev_non_ws != Some(b'.')
                    && next_after_ident == Some(b':')
                    && bytes.get(after_ident + 1) != Some(&b':')
                {
                    let rhs_start = after_ident + 1;
                    let rhs_end = find_js_expr_end(bytes, rhs_start);
                    let val = eval_preload_rhs(&source[rhs_start..rhs_end], main_dir);
                    if let Some(MainScanDelim::Brace { obj_id, .. }) = stack.last() {
                        objects[obj_id.0].preload = val;
                    } else {
                        let _ = alloc_obj(&mut objects, val, false);
                    }
                    i = rhs_end;
                    prev_non_ws = None;
                    continue;
                }
                if prev_non_ws == Some(b'.') {
                    if next_after_ident == Some(b'=')
                        && !matches!(bytes.get(after_ident + 1), Some(b'=' | b'>'))
                    {
                        let rhs_start = after_ident + 1;
                        let rhs_end = find_js_expr_end(bytes, rhs_start);
                        let val = eval_preload_rhs(&source[rhs_start..rhs_end], main_dir);
                        apply_preload_mutation(
                            last_ident.as_deref(),
                            val,
                            &env,
                            &mut objects,
                            &mut saw_global_unresolvable,
                        );
                        i = rhs_end;
                        prev_non_ws = None;
                        continue;
                    }
                    if matches!(
                        (
                            bytes.get(after_ident),
                            bytes.get(after_ident + 1),
                            bytes.get(after_ident + 2)
                        ),
                        (Some(b'?'), Some(b'?'), Some(b'='))
                            | (Some(b'|'), Some(b'|'), Some(b'='))
                            | (Some(b'&'), Some(b'&'), Some(b'='))
                    ) {
                        apply_preload_mutation(
                            last_ident.as_deref(),
                            PreloadValue::Unknown,
                            &env,
                            &mut objects,
                            &mut saw_global_unresolvable,
                        );
                        i = after_ident + 3;
                        prev_non_ws = None;
                        continue;
                    }
                }
                if matches!(prev_non_ws, Some(b'{' | b','))
                    && matches!(next_after_ident, Some(b',' | b'}'))
                {
                    if let Some(MainScanDelim::Brace { obj_id, .. }) = stack.last() {
                        objects[obj_id.0].preload = PreloadValue::Unknown;
                    }
                }
            }

            // Handle `webPreferences: <expr>` and `{ webPreferences }` shorthand inside a `Brace`.
            if ident == "webPreferences" && prev_non_ws != Some(b'.') {
                if next_after_ident == Some(b':') && bytes.get(after_ident + 1) != Some(&b':') {
                    let rhs_start = after_ident + 1;
                    let rhs_end = find_js_expr_end(bytes, rhs_start);
                    let rhs = source[rhs_start..rhs_end].trim();
                    if !expr_starts_with_object_or_assign(rhs) {
                        if let Some(MainScanDelim::Brace {
                            obj_id,
                            destruct_bindings,
                            ..
                        }) = stack.last_mut()
                        {
                            let cur_id = *obj_id;
                            if is_simple_js_ident(rhs) && !is_ignored_binding_ident(rhs) {
                                destruct_bindings
                                    .push(("webPreferences".to_string(), rhs.to_string()));
                            }
                            if let Some(wp_id) = resolve_simple_expr_obj(rhs, &env, &objects) {
                                objects[cur_id.0].web_prefs = Some(wp_id);
                                objects[wp_id.0].is_web_prefs_target = true;
                            } else {
                                objects[cur_id.0].web_prefs_opaque = true;
                            }
                        }
                        i = rhs_end;
                        prev_non_ws = None;
                        continue;
                    }
                } else if matches!(prev_non_ws, Some(b'{' | b','))
                    && matches!(next_after_ident, Some(b',' | b'}'))
                {
                    if let Some(MainScanDelim::Brace {
                        obj_id,
                        destruct_bindings,
                        ..
                    }) = stack.last_mut()
                    {
                        let cur_id = *obj_id;
                        destruct_bindings
                            .push(("webPreferences".to_string(), "webPreferences".to_string()));
                        if let Some(&wp_id) = env.get("webPreferences") {
                            objects[cur_id.0].web_prefs = Some(wp_id);
                            objects[wp_id.0].is_web_prefs_target = true;
                        } else {
                            objects[cur_id.0].web_prefs_opaque = true;
                        }
                    }
                }
            }

            // Track argument expressions when directly inside a `Paren`.
            if let Some(MainScanDelim::Paren {
                cur_arg_val,
                cur_arg_saw_token,
                cur_arg_member_base,
                ..
            }) = stack.last_mut()
            {
                *cur_arg_saw_token = true;
                if followed_by_call {
                    *cur_arg_member_base = None;
                } else if followed_by_member_dot {
                    if prev_non_ws != Some(b'.') {
                        *cur_arg_member_base = env.get(ident).copied();
                    } else if ident == "webPreferences" {
                        *cur_arg_member_base =
                            cur_arg_member_base.and_then(|base_id| objects[base_id.0].web_prefs);
                    } else {
                        *cur_arg_member_base = None;
                    }
                } else if prev_non_ws == Some(b'.') {
                    let resolved = if ident == "webPreferences" {
                        cur_arg_member_base
                            .take()
                            .and_then(|base_id| objects[base_id.0].web_prefs)
                            .map(ExprVal::Obj)
                            .unwrap_or(ExprVal::Opaque)
                    } else {
                        *cur_arg_member_base = None;
                        ExprVal::Opaque
                    };
                    if cur_arg_val.is_none() {
                        *cur_arg_val = Some(resolved);
                    } else {
                        *cur_arg_val = Some(ExprVal::Opaque);
                    }
                } else if !matches!(ident, "new" | "typeof" | "void" | "await") {
                    *cur_arg_member_base = None;
                    let val = env
                        .get(ident)
                        .copied()
                        .map(ExprVal::Obj)
                        .unwrap_or(ExprVal::Opaque);
                    if cur_arg_val.is_none() {
                        *cur_arg_val = Some(val);
                    } else {
                        *cur_arg_val = Some(ExprVal::Opaque);
                    }
                }
            }

            prev2_ident = prev_ident.take();
            prev_ident = last_ident.take();
            last_ident = Some(ident.to_string());
            prev_non_ws = Some(b'a');
            continue;
        }

        match b {
            b'=' => {
                let is_simple_assign = !matches!(bytes.get(i + 1), Some(b'=' | b'>'))
                    && !matches!(
                        prev_non_ws,
                        Some(b'=' | b'!' | b'<' | b'>' | b'?' | b'|' | b'&')
                    );
                if is_simple_assign {
                    last_ident_before_sep = last_ident.clone();
                    pending_assign_lhs = last_ident.clone();
                    pending_assign_kind = Some(BindingKind::Assign);
                    if let Some(lhs) = last_ident.clone() {
                        if lhs != "preload" && !is_ignored_binding_ident(&lhs) {
                            let rhs_end = find_js_expr_end(bytes, i + 1);
                            let rhs = source[i + 1..rhs_end].trim();
                            if !expr_starts_with_object_or_assign(rhs) {
                                if let Some(obj_id) = resolve_simple_expr_obj(rhs, &env, &objects) {
                                    env.insert(lhs, obj_id);
                                } else {
                                    // Rebinding `wp = getOther()` / `wp = null` cleanly severs
                                    // any previous alias!
                                    env.remove(&lhs);
                                }
                            }
                        }
                    }
                }
            }
            b':' => {
                last_ident_before_sep = last_ident.clone();
                pending_assign_lhs = last_ident.clone();
                pending_assign_kind = Some(BindingKind::Prop);
            }
            b',' => {
                pending_assign_lhs = None;
                pending_assign_kind = None;
                if let Some(MainScanDelim::Paren {
                    arg_index,
                    arg_is_spread,
                    cur_arg_val,
                    cur_arg_saw_token,
                    cur_arg_member_base,
                    args,
                    ..
                }) = stack.last_mut()
                {
                    args.push(cur_arg_val.take().unwrap_or(ExprVal::Opaque));
                    *cur_arg_saw_token = false;
                    *cur_arg_member_base = None;
                    *arg_is_spread = false;
                    *arg_index += 1;
                }
            }
            b';' => {
                pending_assign_lhs = None;
                pending_assign_kind = None;
            }
            b'{' => {
                let (binding_name, binding_kind) = match prev_non_ws {
                    Some(b'=') => (last_ident_before_sep.clone(), Some(BindingKind::Assign)),
                    Some(b':') => (last_ident_before_sep.clone(), Some(BindingKind::Prop)),
                    Some(b'(') if pending_assign_lhs.is_some() => {
                        (pending_assign_lhs.clone(), pending_assign_kind)
                    }
                    _ => (None, None),
                };
                pending_assign_lhs = None;
                pending_assign_kind = None;
                let obj_id = alloc_obj(
                    &mut objects,
                    PreloadValue::None,
                    binding_name.as_deref() == Some("webPreferences"),
                );
                stack.push(MainScanDelim::Brace {
                    obj_id,
                    binding_name,
                    binding_kind,
                    destruct_bindings: Vec::new(),
                });
            }
            b'}' => {
                pending_assign_lhs = None;
                pending_assign_kind = None;
                if let Some(MainScanDelim::Brace {
                    obj_id,
                    binding_name,
                    binding_kind,
                    destruct_bindings,
                }) = stack.pop()
                {
                    // Check for destructuring assignment `const { webPreferences: wp } = cfg;`!
                    let mut after_brace = i + 1;
                    while after_brace < bytes.len() && bytes[after_brace].is_ascii_whitespace() {
                        after_brace += 1;
                    }
                    if bytes.get(after_brace) == Some(&b'=')
                        && !matches!(bytes.get(after_brace + 1), Some(b'=' | b'>'))
                    {
                        objects[obj_id.0].consumed_as_source = true;
                        let rhs_start = after_brace + 1;
                        let rhs_end = find_js_expr_end(bytes, rhs_start);
                        let rhs = source[rhs_start..rhs_end].trim();
                        if let Some(src_id) = resolve_simple_expr_obj(rhs, &env, &objects) {
                            for (prop, local_var) in destruct_bindings {
                                if prop == "webPreferences" {
                                    if let Some(wp_id) = objects[src_id.0].web_prefs {
                                        env.insert(local_var, wp_id);
                                    } else {
                                        env.remove(&local_var);
                                    }
                                }
                            }
                        } else {
                            for (_, local_var) in destruct_bindings {
                                env.remove(&local_var);
                            }
                        }
                        i = rhs_end;
                        prev_non_ws = None;
                        continue;
                    }

                    // Normal object literal `{ ... }` binding / propagation.
                    match binding_kind {
                        Some(BindingKind::Assign) => {
                            if let Some(name) = binding_name {
                                if !is_ignored_binding_ident(&name) {
                                    env.insert(name, obj_id);
                                }
                            }
                        }
                        Some(BindingKind::Prop) => {
                            if binding_name.as_deref() == Some("webPreferences") {
                                if let Some(MainScanDelim::Brace {
                                    obj_id: parent_id, ..
                                }) = stack.last()
                                {
                                    objects[parent_id.0].web_prefs = Some(obj_id);
                                    objects[obj_id.0].is_web_prefs_target = true;
                                }
                            }
                        }
                        None => {}
                    }
                    record_arg_value(&mut stack, ExprVal::Obj(obj_id));
                }
            }
            b'[' => {
                // Check for computed object property key `{ ["preload"]: ui }` or `{ [dynKey]: ui }`!
                if matches!(prev_non_ws, Some(b'{' | b','))
                    && matches!(stack.last(), Some(MainScanDelim::Brace { .. }))
                {
                    if let Some(rbracket) = find_matching_bracket_in_main(bytes, i) {
                        let mut k = rbracket + 1;
                        while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                            k += 1;
                        }
                        if bytes.get(k) == Some(&b':') && bytes.get(k + 1) != Some(&b':') {
                            let key_expr = &source[i + 1..rbracket];
                            let rhs_start = k + 1;
                            let rhs_end = find_js_expr_end(bytes, rhs_start);
                            if let Some(MainScanDelim::Brace { obj_id, .. }) = stack.last() {
                                match decode_static_quoted_key(key_expr) {
                                    Some(static_key) if static_key == "preload" => {
                                        objects[obj_id.0].preload =
                                            eval_preload_rhs(&source[rhs_start..rhs_end], main_dir);
                                        i = rhs_end;
                                        prev_non_ws = None;
                                        continue;
                                    }
                                    Some(_) => {
                                        // Static non-preload computed key (e.g. `["title"]: "App"`).
                                        i = rbracket + 1;
                                        prev_non_ws = Some(b']');
                                        continue;
                                    }
                                    None => {
                                        // Dynamic computed key (`[keyVar]: ...`) could overwrite `preload`!
                                        objects[obj_id.0].preload = PreloadValue::Unknown;
                                        i = rhs_end;
                                        prev_non_ws = None;
                                        continue;
                                    }
                                }
                            }
                        }
                    }
                }
                record_arg_value(&mut stack, ExprVal::Opaque);
                stack.push(MainScanDelim::Bracket);
            }
            b']' => {
                if matches!(stack.last(), Some(MainScanDelim::Bracket)) {
                    stack.pop();
                }
            }
            b'(' => {
                let call_kind = match last_ident.as_deref() {
                    Some("defineProperty") => MainCallKind::ReflectivePropWrite { key_arg: 1 },
                    Some("set") if prev_ident.as_deref() == Some("Reflect") => {
                        MainCallKind::ReflectivePropWrite { key_arg: 1 }
                    }
                    Some("call") if prev_ident.as_deref() == Some("defineProperty") => {
                        MainCallKind::ReflectivePropWrite { key_arg: 2 }
                    }
                    Some("call")
                        if prev_ident.as_deref() == Some("set")
                            && prev2_ident.as_deref() == Some("Reflect") =>
                    {
                        MainCallKind::ReflectivePropWrite { key_arg: 2 }
                    }
                    Some("assign") if prev_ident.as_deref() == Some("Object") => {
                        MainCallKind::ObjectAssign
                    }
                    Some("BrowserWindow" | "BrowserView" | "WebContentsView") => {
                        MainCallKind::BrowserWindow
                    }
                    _ => MainCallKind::Other,
                };
                let (assigned_to, assigned_kind) = if call_kind == MainCallKind::ObjectAssign {
                    (pending_assign_lhs.take(), pending_assign_kind.take())
                } else {
                    (None, None)
                };
                stack.push(MainScanDelim::Paren {
                    call_kind,
                    assigned_to,
                    assigned_kind,
                    arg_index: 0,
                    arg_is_spread: false,
                    first_spread_arg: None,
                    cur_arg_val: None,
                    cur_arg_saw_token: false,
                    cur_arg_member_base: None,
                    args: Vec::new(),
                    reflective_hits_preload: false,
                });
            }
            b')' => {
                pending_assign_lhs = None;
                pending_assign_kind = None;
                if let Some(MainScanDelim::Paren {
                    call_kind,
                    assigned_to,
                    assigned_kind,
                    mut cur_arg_val,
                    cur_arg_saw_token,
                    mut args,
                    reflective_hits_preload,
                    ..
                }) = stack.pop()
                {
                    // Ignore trailing commas (`Object.assign({}, a, b,)`) — only push a final
                    // argument when at least one token appeared after the last comma!
                    if cur_arg_saw_token || cur_arg_val.is_some() {
                        args.push(cur_arg_val.take().unwrap_or(ExprVal::Opaque));
                    }
                    match call_kind {
                        MainCallKind::ObjectAssign => {
                            if !args.is_empty() {
                                let target_id = match args[0] {
                                    ExprVal::Obj(id) => id,
                                    ExprVal::Opaque => {
                                        alloc_obj(&mut objects, PreloadValue::Unknown, false)
                                    }
                                };
                                for &src in &args[1..] {
                                    match src {
                                        ExprVal::Obj(src_id) => {
                                            let src_p = objects[src_id.0].preload.clone();
                                            let src_wp = objects[src_id.0].web_prefs;
                                            let src_wp_op = objects[src_id.0].web_prefs_opaque;
                                            merge_preload(
                                                &mut objects[target_id.0].preload,
                                                &src_p,
                                            );
                                            objects[src_id.0].consumed_as_source = true;
                                            if src_wp.is_some() {
                                                objects[target_id.0].web_prefs = src_wp;
                                            } else if src_wp_op {
                                                objects[target_id.0].web_prefs_opaque = true;
                                            }
                                        }
                                        ExprVal::Opaque => {
                                            merge_preload(
                                                &mut objects[target_id.0].preload,
                                                &PreloadValue::Unknown,
                                            );
                                        }
                                    }
                                }
                                match assigned_kind {
                                    Some(BindingKind::Assign) => {
                                        if let Some(name) = assigned_to {
                                            if !is_ignored_binding_ident(&name) {
                                                env.insert(name, target_id);
                                            }
                                        }
                                    }
                                    Some(BindingKind::Prop) => {
                                        if assigned_to.as_deref() == Some("webPreferences") {
                                            if let Some(MainScanDelim::Brace {
                                                obj_id: parent_id,
                                                ..
                                            }) = stack.last()
                                            {
                                                objects[parent_id.0].web_prefs = Some(target_id);
                                                objects[target_id.0].is_web_prefs_target = true;
                                            }
                                        }
                                    }
                                    None => {}
                                }
                                record_arg_value(&mut stack, ExprVal::Obj(target_id));
                            } else {
                                record_arg_value(&mut stack, ExprVal::Opaque);
                            }
                        }
                        MainCallKind::BrowserWindow => {
                            if let Some(ExprVal::Obj(win_opts_id)) = args.first().copied() {
                                if let Some(wp_id) = objects[win_opts_id.0].web_prefs {
                                    window_preloads.push(objects[wp_id.0].preload.clone());
                                } else if objects[win_opts_id.0].web_prefs_opaque {
                                    window_preloads.push(PreloadValue::Unknown);
                                } else if objects[win_opts_id.0].preload != PreloadValue::None {
                                    window_preloads.push(objects[win_opts_id.0].preload.clone());
                                }
                                objects[win_opts_id.0].consumed_as_source = true;
                            }
                            record_arg_value(&mut stack, ExprVal::Opaque);
                        }
                        MainCallKind::ReflectivePropWrite { key_arg } => {
                            if reflective_hits_preload {
                                let target_arg = key_arg.saturating_sub(1);
                                if let Some(ExprVal::Obj(target_id)) = args.get(target_arg).copied()
                                {
                                    objects[target_id.0].preload = PreloadValue::Unknown;
                                } else {
                                    saw_global_unresolvable = true;
                                }
                            }
                            record_arg_value(&mut stack, ExprVal::Opaque);
                        }
                        MainCallKind::Other => {
                            record_arg_value(&mut stack, ExprVal::Opaque);
                        }
                    }
                }
            }
            _ => {}
        }
        prev_non_ws = Some(b);
        i += 1;
    }

    let mut scan = MainPreloadScan {
        resolved_targets: Vec::new(),
        saw_unresolvable: saw_global_unresolvable,
    };

    let effective_preloads: Vec<PreloadValue> = if !window_preloads.is_empty() {
        window_preloads
    } else {
        objects
            .iter()
            .filter(|o| {
                o.is_web_prefs_target || (!o.consumed_as_source && o.preload != PreloadValue::None)
            })
            .map(|o| o.preload.clone())
            .collect()
    };

    for val in effective_preloads {
        match val {
            PreloadValue::None => {}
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

fn find_js_expr_end(bytes: &[u8], mut i: usize) -> usize {
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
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
        if b == b'\'' || b == b'"' || b == b'`' {
            let q = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        match b {
            b'(' => paren += 1,
            b')' => {
                if paren == 0 {
                    break;
                }
                paren -= 1;
            }
            b'[' => bracket += 1,
            b']' => {
                if bracket == 0 {
                    break;
                }
                bracket -= 1;
            }
            b'{' => brace += 1,
            b'}' => {
                if brace == 0 {
                    break;
                }
                brace -= 1;
            }
            b',' | b';' if paren == 0 && bracket == 0 && brace == 0 => break,
            _ => {}
        }
        i += 1;
    }
    i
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
