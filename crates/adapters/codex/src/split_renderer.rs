//! Discover a unique split renderer and plan the locale hook on stock bytes.
// SPDX-License-Identifier: AGPL-3.0-only

use crate::{
    preload::Preload, CodexAsarPatchPlan, CodexError, I18nGateResult, I18nGateStatus, Result,
};
use asar_core::{open_header, ReplacementSink};
use i18n_pack::LocalizationPack;
use std::path::Path;
mod factories;
pub(super) mod inventory;

const GATE: adapter_shared::Sentinel<'static> = adapter_shared::Sentinel {
    begin: "/* CCA_I18N_BEGIN:codex-renderer:v2 */",
    end: "/* CCA_I18N_END:codex-renderer:v2 */",
};

fn requires_external_webview(app: &asar_core::ParsedAsar) -> Result<bool> {
    if !crate::native_menu::split_desktop(app)
        || app.entries().iter().any(|item| {
            let path = &item.relative_path;
            path.starts_with("webview/")
                && !item.is_symlink
                && item.size > 0
                && (path.ends_with(".html") || path.ends_with(".js") || path.ends_with(".mjs"))
        })
    {
        return Ok(false);
    }
    // These bootstraps first resolve a sibling archive, then look for an
    // embedded webview/ directory. Only the absence of both is conclusive.
    let host = app.read_entry_utf8(".vite/build/early-bootstrap.js")?;
    if !host.contains("webview.asar") {
        return Ok(false);
    }
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("codex-webview-path".into())
            .stack_size(32 * 1024 * 1024)
            .spawn_scoped(scope, || {
                let arena = oxc_allocator::Allocator::default();
                let js =
                    oxc_parser::Parser::new(&arena, &host, oxc_span::SourceType::unambiguous())
                        .with_config(oxc_parser::config::TokensParserConfig)
                        .parse();
                if js.fatal_error || !js.diagnostics.is_empty() {
                    return Err(CodexError::NoPatchTargetsFound);
                }
                let words: Vec<_> = js
                    .tokens
                    .iter()
                    .map(|tok| tok.span().source_text(&host))
                    .collect();
                Ok(words.windows(3).enumerate().any(|(i, w)| {
                    matches!(w[1], r#""webview.asar""# | "'webview.asar'")
                        && w[2] == ")"
                        && matches!(w[0], "," | "(")
                        && words[i.saturating_sub(24)..=i]
                            .iter()
                            .rev()
                            .take_while(|s| **s != ";")
                            .any(|word| matches!(*word, "join" | "resolve" | "require" | "import"))
                }))
            })?
            .join()
            .map_err(|_| CodexError::NoPatchTargetsFound)?
    })
}

/// Keep the raw market build and the backed-up stock payload separate: the
/// language tables and defaultMessages always belong to the current webview.
pub fn adapt_split_renderer(
    original: &Path,
    live: &Path,
    pack: &LocalizationPack,
    plan: &mut CodexAsarPatchPlan,
    sink: &ReplacementSink<'_>,
) -> Result<()> {
    if plan.i18n_gate.status != I18nGateStatus::Missing || plan.i18n_gate.ambiguous_count != 0 {
        return Ok(());
    }
    let webview = live.with_file_name("webview.asar");
    if live.ancestors().any(|path| {
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("app"))
    }) {
        return Ok(());
    }
    let app = open_header(original)?;
    if crate::native_menu::native_locale(&app, pack).is_none() {
        return Ok(());
    }
    if !webview.try_exists()? {
        return if requires_external_webview(&app)? {
            Err(CodexError::NoPatchTargetsFound)
        } else {
            Ok(())
        };
    }
    let entry = Preload::resolve(&app).ok_or(CodexError::NoPatchTargetsFound)?;
    let mut source = match plan.spec.replacements.get(entry.path) {
        Some(bytes) => {
            String::from_utf8(bytes.read_bytes()?).map_err(|_| CodexError::NoPatchTargetsFound)?
        }
        None => app.read_entry_utf8(entry.path)?,
    };
    if !entry.bridge(&source) || inventory::shadowed(&app, entry.path) {
        return Err(CodexError::NoPatchTargetsFound);
    }
    if GATE.contains(&source) {
        source = GATE
            .strip(&source, adapter_shared::Edges::Both)
            .map_err(|_| CodexError::NoPatchTargetsFound)?;
    }
    if source.contains("CCA_I18N_BEGIN:codex")
        || source.contains("CCA_I18N_END:codex")
        || source.contains("function localizeCodexRenderer(")
        || source.contains("function localizeCodexUsage(")
    {
        return Err(CodexError::NoPatchTargetsFound);
    }
    let builtin = i18n_pack::builtin_pack(pack.app, pack.locale)
        .map_err(|e| CodexError::InvalidPack(e.to_string()))?;
    let layout = inventory::discover(&webview, &builtin).ok_or(CodexError::NoPatchTargetsFound)?;
    let mut next = if crate::native_menu::split_desktop(&app) {
        crate::native_menu::semantic_menu(&app, pack, sink)?
            .ok_or(CodexError::NoPatchTargetsFound)?
    } else {
        plan.clone()
    };
    let mut payload = String::new();
    if let Some(usage) = crate::native_menu::preload_messages("ui.usage.", pack, &builtin) {
        payload.push_str(&format!(
            ";({})({});\n",
            include_str!("usage_menu.js"),
            serde_json::to_string(&usage)?
        ));
    } else {
        next.analysis_degradations
            .push("用量菜单的译文参数不完整，保留原版".into());
    }
    let (labels, rejected) = inventory::labels(&layout, pack, &builtin);
    if rejected != 0 {
        next.analysis_degradations.push(format!(
            "有 {rejected} 条译文与当前应用的 ICU 参数不符，已回退英文"
        ));
    }
    if !layout.loaders.contains_key(pack.locale.as_str()) || labels.is_empty() {
        next.analysis_degradations
            .push("未识别当前语言的词条加载器或英文原文，保留内置词典".into());
    }
    let policy = serde_json::json!({
        "selector":layout.provider.selector,"getter":layout.provider.getter,"english":layout.english,
        "tokens":layout.tokens,"loaders":layout.loaders
    });
    let args = serde_json::to_string(&(
        pack.locale.as_str(),
        labels,
        layout.chunk,
        layout.provider.id,
        layout.provider.dependency,
        policy,
    ))?;
    payload.push_str(&format!(
        ";({})(...{});",
        include_str!("renderer_locale.js"),
        args
    ));
    let hook = entry.hook(payload, "contextBridge", "__ccaCodexLocaleBridge");
    source.push_str(&GATE.wrap(&hook, adapter_shared::Edges::Both));
    next.spec
        .replace_output(entry.path, source.into_bytes(), sink)?;
    if !next.patched_entries.iter().any(|p| p == entry.path) {
        next.patched_entries.push(entry.path.into());
    }
    next.menu_stats.replaced_count += 1;
    next.i18n_gate = I18nGateResult {
        status: I18nGateStatus::Patched,
        changed_count: 1,
        recognized_count: 1,
        ambiguous_count: 0,
    };
    *plan = next;
    Ok(())
}

#[cfg(test)]
const PRELOAD: &str = crate::account_portal::CODEX_SIDEBAR_PRELOAD_ENTRY;
#[cfg(test)]
fn provider(source: &str) -> Option<(&str, &str)> {
    let wrapped = if source.trim_start().starts_with('{') {
        format!("var __webpack_modules__={source}")
    } else {
        source.to_owned()
    };
    let mut providers = factories::inspect(&wrapped, "")?.providers;
    if providers.len() != 1 {
        return None;
    }
    let item = providers.pop()?;
    let part = |s: &str| {
        let at = source.find(s)?;
        source.get(at..at + s.len())
    };
    Some((part(&item.id)?, part(&item.dependency)?))
}

#[cfg(test)]
fn discover(webview: &Path) -> Option<(String, String, String)> {
    let pack =
        i18n_pack::builtin_pack(i18n_pack::TargetApp::Codex, i18n_pack::PackLocale::ZhCn).ok()?;
    let inventory = inventory::discover(webview, &pack)?;
    Some((
        inventory.chunk,
        inventory.provider.id,
        inventory.provider.dependency,
    ))
}

#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod golden;
#[cfg(test)]
mod matrix;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discovers_renamed_provider_and_rejects_unrelated_flag_reads() {
        let js = r#"{NEW1:(function(a,b,z){var p=z("new2");let l=o.CG.localeOverride,{initialMessages:k}=x,D=p.O("72216192");D?.get("enable_i18n",!1),D?.get("locale_source","IDE"),x.ideLocale,x.systemLocale})}"#;
        assert_eq!(provider(js), Some(("NEW1", "new2")));
        for key in [
            "initialMessages",
            "localeOverride",
            "systemLocale",
            "locale_source",
            "72216192",
            "p=z",
        ] {
            assert!(provider(&js.replace(key, "changed")).is_none());
        }
    }
    #[test]
    fn accepts_scope_bound_provider_with_rebuilt_selector_and_rejects_text_decoys() {
        let body = r#"var __webpack_modules__ = { Hot9: (function (a,b,load) {
            var api = load('flag9'); let x = helper.Szl.localeOverride,
            {initialMessages: initial}=view, conf=(0,api.Ou)('948275218');
            conf?.get('enable_i18n', false), conf?.get('locale_source','IDE'),
            view.ideLocale, view.systemLocale;
        }) }"#;
        assert_eq!(provider(body), Some(("Hot9", "flag9")));
        let reads = "conf?.get('enable_i18n', false), conf?.get('locale_source','IDE')";
        for decoy in [
            format!("function unused(conf){{{reads}}}"),
            format!("function unused(){{const conf=cache;{reads}}}"),
            format!("(conf)=>{{{reads}}}"),
        ] {
            assert!(provider(&body.replace(reads, &format!("({decoy})"))).is_none());
        }
        assert!(provider(&body.replace("conf?.get('locale", "wrong?.get('locale")).is_none());
        assert!(provider(&body.replace("api = load", "api = unrelated")).is_none());
        assert!(provider(&format!("/*{body}*/let inert = 0;")).is_none());
    }

    #[test]
    fn supplied_split_webview_has_a_single_language_provider() {
        if let Some(path) = std::env::var_os("CCA_CODEX_WEBVIEW_ASAR") {
            let result = discover(Path::new(&path)).expect("recognized locale provider");
            eprintln!("split renderer {result:?}");
        }
    }
}
