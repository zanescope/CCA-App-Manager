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
        // When multiple `preload.js` files exist (including root `preload.js` + `dist/preload.js`),
        // ALWAYS disambiguate using `package.json` `"main"` entrypoint directory FIRST so a root
        // helper file never shadows `dist/preload.js` when `"main"` is `"dist/main.js"`.
        let main_field = parsed
            .read_entry_utf8("package.json")
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|json| {
                json.get("main")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().trim_start_matches("./").replace('\\', "/"))
            })
            .filter(|s| !s.is_empty());

        // Only disambiguate when `package.json` `"main"` lives inside a dedicated non-root
        // subdirectory (e.g. `"main": "dist/main.js"` -> `dist/preload.js`). Root `"main": "index.js"`
        // carries no stronger signal than omitting `"main"` (it commonly opens `dist/preload.js`
        // while keeping an auxiliary root `preload.js`), so multiple candidates MUST fail closed
        // as `AmbiguousPreloadEntrypoints` instead of guessing the root file!
        let expected_from_main = main_field.as_deref().and_then(|main_rel| {
            main_rel.rsplit_once('/').and_then(|(dir, _)| {
                (!dir.is_empty()).then(|| format!("{}/preload.js", dir.to_ascii_lowercase()))
            })
        });

        let matched: Vec<String> = if let Some(ref expected) = expected_from_main {
            candidates
                .iter()
                .filter(|c| c.to_ascii_lowercase() == *expected)
                .cloned()
                .collect()
        } else {
            Vec::new()
        };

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

        // Ambiguous: two sibling preload.js files with no root preload.js and no package.json main.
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

        // Disambiguated via package.json `"main": "beta/main.js"`.
        let mut disambiguated = AsarFixtureBuilder::new();
        disambiguated
            .add_text(
                "package.json",
                r#"{"name":"antigravity","version":"1.2.3","main":"beta/main.js"}"#,
            )
            .add_text("alpha/preload.js", "console.log('alpha');")
            .add_text("beta/preload.js", "console.log('beta');");
        let (disambig_bytes, _) = disambiguated.build_bytes().unwrap();
        let plan =
            build_antigravity_asar_patch_plan(&disambig_bytes, &pack, BrandTitleMode::English)
                .unwrap();
        assert_eq!(plan.preload_entry_path, "beta/preload.js");

        // When BOTH root `preload.js` AND `dist/preload.js` exist and package.json declares
        // `"main": "dist/main.js"`, `dist/preload.js` MUST win over the root helper!
        let mut root_and_dist = AsarFixtureBuilder::new();
        root_and_dist
            .add_text(
                "package.json",
                r#"{"name":"antigravity","version":"1.2.4","main":"dist/main.js"}"#,
            )
            .add_text("preload.js", "console.log('root helper');")
            .add_text("dist/preload.js", "console.log('real dist preload');");
        let (root_and_dist_bytes, _) = root_and_dist.build_bytes().unwrap();
        let plan_dist =
            build_antigravity_asar_patch_plan(&root_and_dist_bytes, &pack, BrandTitleMode::English)
                .unwrap();
        assert_eq!(plan_dist.preload_entry_path, "dist/preload.js");

        // When `package.json` OMITS `"main"` (e.g. default `index.js` loads `dist/preload.js`)
        // AND both root `preload.js` and `dist/preload.js` exist, there is insufficient entrypoint
        // evidence — MUST fail closed with `AmbiguousPreloadEntrypoints` instead of guessing root!
        let mut no_main_ambig = AsarFixtureBuilder::new();
        no_main_ambig
            .add_text(
                "package.json",
                r#"{"name":"antigravity","version":"1.2.5"}"#,
            )
            .add_text(
                "index.js",
                "new BrowserWindow({ webPreferences: { preload: path.join(__dirname, 'dist/preload.js') } });",
            )
            .add_text("preload.js", "console.log('root helper');")
            .add_text("dist/preload.js", "console.log('real dist preload');");
        let (no_main_bytes, _) = no_main_ambig.build_bytes().unwrap();
        let no_main_err =
            build_antigravity_asar_patch_plan(&no_main_bytes, &pack, BrandTitleMode::English)
                .unwrap_err();
        assert!(
            matches!(no_main_err, AntigravityError::AmbiguousPreloadEntrypoints(_)),
            "missing package.json main with multiple preload.js must return AmbiguousPreloadEntrypoints, got: {no_main_err:?}"
        );

        // Explicitly declaring `"main": "index.js"` (in archive root, identical to omitting `"main"`)
        // when `index.js` loads `dist/preload.js` and an auxiliary root `preload.js` also exists
        // MUST ALSO fail closed with `AmbiguousPreloadEntrypoints` instead of picking root `preload.js`!
        let mut root_main_ambig = AsarFixtureBuilder::new();
        root_main_ambig
            .add_text(
                "package.json",
                r#"{"name":"antigravity","version":"1.2.6","main":"index.js"}"#,
            )
            .add_text(
                "index.js",
                "new BrowserWindow({ webPreferences: { preload: path.join(__dirname, 'dist/preload.js') } });",
            )
            .add_text("preload.js", "console.log('root helper');")
            .add_text("dist/preload.js", "console.log('real dist preload');");
        let (root_main_bytes, _) = root_main_ambig.build_bytes().unwrap();
        let root_main_err =
            build_antigravity_asar_patch_plan(&root_main_bytes, &pack, BrandTitleMode::English)
                .unwrap_err();
        assert!(
            matches!(
                root_main_err,
                AntigravityError::AmbiguousPreloadEntrypoints(_)
            ),
            "root package.json main='index.js' with multiple preload.js must return AmbiguousPreloadEntrypoints, got: {root_main_err:?}"
        );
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
