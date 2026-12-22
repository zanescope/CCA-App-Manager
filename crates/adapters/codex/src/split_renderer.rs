//! Fallback for split webviews when the whole-archive rules no longer match.
//! Limit the change to the first-party language provider. No external dictionary,
//! usage formatter or version-specific menu patch is enabled by this probe.
use crate::{CodexAsarPatchPlan, I18nGateResult, I18nGateStatus, Result};
use asar_core::{open_header, ReplacementSink};
use i18n_pack::LocalizationPack;
use regex::Regex;
use std::{path::Path, sync::LazyLock};

const PRELOAD: &str = ".vite/build/preload.js";
const SWITCH: &str = r#"?.get("enable_i18n",!1)"#;

fn provider(source: &str) -> Option<(&str, &str)> {
    static FACTORY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?:,|\{)([a-zA-Z0-9_$]{1,32}):\(function\(\w+,\w+,(\w+)\)\{var "#).unwrap()
    });
    static CONFIG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(\w+)=(\w+)\.O\("72216192"\)"#).unwrap());
    static REQUIRE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?:var |,)(\w+)=(\w+)\("([a-zA-Z0-9_$]{1,32})"\)"#).unwrap()
    });
    let (before, after) = source.split_once(SWITCH)?;
    let before = &before[before.ceil_char_boundary(before.len().saturating_sub(4096))..];
    let factory = FACTORY.captures_iter(before).last()?;
    let body = &before[factory.get(0)?.start()..];
    let after = &after[..after.floor_char_boundary(after.len().min(1024))];
    if body.matches(":(function(").count() != 1 {
        return None;
    }
    if !body.contains(".CG.localeOverride")
        || !body.contains("initialMessages:")
        || !after.contains(".ideLocale")
        || !after.contains(".systemLocale")
    {
        return None;
    }
    let cfg = CONFIG.captures(body)?;
    if !before.ends_with(&cfg[1])
        || !after.contains(&format!(r#"{}?.get("locale_source","IDE")"#, &cfg[1]))
    {
        return None;
    }
    let dependency = REQUIRE
        .captures_iter(body)
        .find(|m| m[1] == cfg[2] && m[2] == factory[2])?;
    Some((factory.get(1)?.as_str(), dependency.get(3)?.as_str()))
}

fn discover(webview: &Path) -> Option<(String, String, String)> {
    static CHUNK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[0-9]{1,12}\.[a-f0-9]{6,32}\.js$").unwrap());
    if fs_guard::is_symlink_or_reparse(webview).ok()? {
        return None;
    }
    let parsed = open_header(webview).ok()?;
    let mut found = None;
    let mut budget = 640 * 1024 * 1024usize;
    for entry in parsed.entries() {
        let Some(name) = entry.relative_path.strip_prefix("webview/assets/async/") else {
            continue;
        };
        if !CHUNK.is_match(name) {
            continue;
        }
        if entry.is_symlink || entry.unpacked || entry.size > 48 * 1024 * 1024 {
            return None;
        }
        budget = budget.checked_sub(entry.size)?;
        let text = parsed.read_entry_utf8(&entry.relative_path).ok()?;
        if !text.contains(SWITCH) {
            continue;
        }
        if found.is_some()
            || text.matches(SWITCH).count() != 1
            || !text.contains("__webpack_modules__")
        {
            return None;
        }
        let (id, dep) = provider(&text)?;
        found = Some((name.into(), id.into(), dep.into()));
    }
    found
}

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
    if !webview.is_file() {
        return Ok(());
    }
    let app = open_header(original)?;
    let Some(entry) = app.entry(PRELOAD) else {
        return Ok(());
    };
    if entry.is_symlink
        || entry.unpacked
        || entry.size > 4 * 1024 * 1024
        || crate::native_menu::native_locale(&app, pack).is_none()
    {
        return Ok(());
    }
    let mut preload = if let Some(p) = plan.spec.replacements.get(PRELOAD) {
        let Ok(s) = String::from_utf8(p.read_bytes()?) else {
            return Ok(());
        };
        s
    } else {
        app.read_entry_utf8(PRELOAD)?
    };
    if !preload.contains(r#".contextBridge.exposeInMainWorld("electronBridge","#)
        || !preload.contains(r#".contextBridge.exposeInMainWorld("codexWindowType","#)
        || preload.contains("function localizeCodexRenderer(")
    {
        return Ok(());
    }
    let Some((chunk, id, dep)) = discover(&webview) else {
        return Ok(());
    };
    preload.push_str(&format!(
        "\n;({})(null,null,\"{chunk}\",\"{id}\",\"{dep}\");\n",
        include_str!("renderer_locale.js")
    ));
    plan.spec
        .replace_output(PRELOAD, preload.into_bytes(), sink)?;
    if !plan.patched_entries.iter().any(|s| s == PRELOAD) {
        plan.patched_entries.push(PRELOAD.into())
    }
    plan.i18n_gate = I18nGateResult {
        status: I18nGateStatus::Patched,
        changed_count: 1,
        recognized_count: 1,
        ambiguous_count: 0,
    };
    Ok(())
}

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
    fn supplied_split_webview_has_a_single_language_provider() {
        if let Some(path) = std::env::var_os("CCA_CODEX_WEBVIEW_ASAR") {
            let result = discover(Path::new(&path)).expect("recognized locale provider");
            eprintln!("split renderer {result:?}");
        }
    }
}
