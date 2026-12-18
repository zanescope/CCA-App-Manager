//! Codex 26.1209 and 26.1212 ship a native locale loader.
// SPDX-License-Identifier: AGPL-3.0-only
use super::{
    CodexAsarPatchPlan, CodexError, I18nGateResult, I18nGateStatus, JsLiteralPatchStats, Result,
};
use asar_core::{AsarPatchSpec, ParsedAsar, ReplacementSink};
use i18n_pack::{js_patch::display_literals, LocalizationPack, PROTECTED_JS_LITERALS};
use std::collections::{BTreeMap, BTreeSet};

// The compiled bootstrap routes its whole menu template through a generic dispatcher.
// On this exact archive the visible fields below have been reviewed independently.
// Unknown bundles must use the normal cross-file structural analysis.
const REVIEWED_ASAR: &str = "69c846b9720db5bacfec65e7a2e85171ac2b972bfec9977c1fc5ccf693ec69f6";
const MODULES: &[&str] = &[
    ".vite/build/browser-page-preload.js",
    ".vite/build/early-bootstrap-573-739e31d3ac000c03.js",
    ".vite/build/early-bootstrap-687-a78bb11d9e37aa42.js",
    ".vite/build/early-bootstrap-868-c7d409e86af173dd.js",
    ".vite/build/early-bootstrap-916-5ea20aa309c77d7b.js",
    ".vite/build/mcp-annotation-runtime.js",
    ".vite/build/worker-862-2552257e795ccd53.js",
];
const MODULES_1212: &[&str] = &[
    ".vite/build/browser-page-preload.js",
    ".vite/build/early-bootstrap-200-d38b3a9b9da641da.js",
    ".vite/build/early-bootstrap-573-9cc5348b176c0ec9.js",
    ".vite/build/early-bootstrap-868-32ea3ed15a4c6576.js",
    ".vite/build/early-bootstrap-916-bfeb7a0114e5adf2.js",
    ".vite/build/mcp-annotation-runtime.js",
    ".vite/build/worker-862-bc85494432b71bdf.js",
];

fn token_labels<'a>(
    pack: &'a LocalizationPack,
    builtin: &'a LocalizationPack,
) -> Option<BTreeMap<&'static str, &'a str>> {
    let mut labels = BTreeMap::new();
    for id in [
        "composer.contextWindowUsageTooltip",
        "tabThumbnail.goal.tokens",
        "chatgpt.profile.usage.tooltip.activity",
        "chatgpt.profile.usage.tooltip.cumulative",
        "chatgpt.profile.usage.tooltip.daily",
        "chatgpt.profile.usage.tooltip.summary_multiline",
        "chatgpt.profile.usage.tooltip.weekly",
        "mcp.stats.tools",
        "pages.personMention.profileTokensWithEmphasis",
        "security.scanDetail.inputTokens.cached",
        "security.scanDetail.inputTokens.value",
        "security.scanDetail.outputTokens.value",
        "security.scanDetail.tokenUsage.partial",
        "security.scanDetail.tokenUsage.total",
        "settings.automations.saveTooltip.requirement.promptTooLong",
        "settings.usage.billing.chart.tooltip.tokens",
    ] {
        let key = format!("ui.renderer.{id}");
        let rule = builtin.entries.iter().find(|e| e.key == key)?;
        // Older packs can lack some IDs. Only fall back within this locale.
        let entry = pack.entries.iter().find(|e| e.key == key).unwrap_or(rule);
        if entry.static_js
            || entry.source != rule.source
            || !i18n_pack::message_compatible(&rule.source, &entry.target)
        {
            return None;
        }
        labels.insert(id, entry.target.as_str());
    }
    Some(labels)
}

pub(super) fn native_locale(
    archive: &ParsedAsar,
    pack: &LocalizationPack,
) -> Option<(String, BTreeMap<String, String>)> {
    let path = format!("native-menu-locales/{}.json", pack.locale.as_str());
    let entry = archive.entry(&path)?;
    if entry.is_symlink || entry.unpacked || entry.offset.is_none() || entry.size > 2 * 1024 * 1024
    {
        return None;
    }
    let catalog: BTreeMap<String, String> =
        serde_json::from_slice(&archive.read_entry_bytes(&path).ok()?).ok()?;
    let known = catalog.iter().any(|(key, value)| {
        key.starts_with("codex.command")
            && value.contains(|c: char| ('\u{3400}'..='\u{9fff}').contains(&c))
    });
    known.then_some((path, catalog))
}

pub(super) fn reviewed_menu(
    archive: &ParsedAsar,
    pack: &LocalizationPack,
    dictionary: &BTreeMap<String, String>,
    sink: &ReplacementSink<'_>,
) -> Result<Option<CodexAsarPatchPlan>> {
    let version = archive.extract_package_version();
    let (accepted, modules): (&[&str], _) = match version.as_deref() {
        Some("26.1209.22210") => (&[REVIEWED_ASAR], MODULES),
        // The verified backup and the installation with the CCA portal share
        // the same locale loader, menu modules and preload entry point.
        Some("26.1212.32238") => (
            &[
                "7d3be15d2ce776023127a77c5856c26540151557aba7dee9ee805e17251725e1",
                "3037e1c0b361f13e5150af8fc0d64c103a85c821971f241eaa36a46a83ef8023",
            ],
            MODULES_1212,
        ),
        _ => return Ok(None),
    };
    let digest = archive.archive_sha256()?;
    if !accepted.contains(&digest.as_str()) {
        return Ok(None);
    }
    let Some((path, mut catalog)) = native_locale(archive, pack) else {
        return Ok(None);
    };
    let builtin = i18n_pack::builtin_pack(pack.app, pack.locale)
        .map_err(|e| CodexError::InvalidPack(e.to_string()))?;
    let allowed: BTreeSet<_> = builtin
        .entries
        .iter()
        .filter(|e| e.static_js)
        .map(|e| e.source.as_str())
        .collect();
    let mut spec = AsarPatchSpec::for_archive(archive);
    spec.source_archive_sha256 = Some(digest);
    let mut stats = JsLiteralPatchStats::default();
    let mut patched = Vec::new();
    let mut supplement = BTreeMap::new();
    for &file in modules {
        let mut source = archive.read_entry_utf8(file)?;
        let mut edits = BTreeMap::new();
        for field in display_literals(&source) {
            let en = field.source.as_str();
            let value = match &field.message_id {
                Some(id) if !catalog.contains_key(id) && builtin.json_catalog.contains_key(id) => {
                    let Some(text) = pack
                        .json_catalog
                        .get(id)
                        .filter(|s| i18n_pack::message_compatible(en, s))
                    else {
                        continue;
                    };
                    supplement.insert(id.clone(), text.clone());
                    text
                }
                None if allowed.contains(en) && !PROTECTED_JS_LITERALS.contains(&en) => {
                    let Some(text) = dictionary.get(en) else {
                        continue;
                    };
                    text
                }
                _ => continue,
            };
            if value != en {
                edits.insert((field.start, field.end), serde_json::to_string(value)?);
            }
        }
        if edits.is_empty() {
            continue;
        }
        stats.replaced_count += edits.len();
        for ((start, end), replacement) in edits.into_iter().rev() {
            source.replace_range(start..end, &replacement);
        }
        spec.replace_output(file.to_owned(), source.into_bytes(), sink)?;
        patched.push(file.to_owned());
    }
    stats.already_localized_count = catalog.len();
    if version.as_deref() == Some("26.1212.32238") {
        if let Some(labels) = token_labels(pack, &builtin) {
            let file = ".vite/build/preload.js";
            let mut preload = archive.read_entry_utf8(file)?;
            preload.push_str(&format!(
                "\n;({})(\"{}\",{});\n",
                include_str!("renderer_locale.js"),
                pack.locale.as_str(),
                serde_json::to_string(&labels)?
            ));
            spec.replace_output(file, preload.into_bytes(), sink)?;
            patched.push(file.into());
            stats.replaced_count += 1;
        }
    }
    if !supplement.is_empty() {
        catalog.extend(supplement);
        spec.replace_output(path.clone(), serde_json::to_vec(&catalog)?, sink)?;
        patched.push(path);
    }
    Ok(Some(CodexAsarPatchPlan {
        spec,
        menu_stats: stats,
        patched_entries: patched,
        i18n_gate: I18nGateResult {
            status: I18nGateStatus::Missing,
            changed_count: 0,
            recognized_count: 0,
            ambiguous_count: 0,
        },
        analysis_degradations: Vec::new(),
        conservative_export_protection: false,
        pack_version: pack.pack_version.clone(),
        pack_sha256: pack
            .fingerprint_sha256()
            .map_err(|e| CodexError::InvalidPack(e.to_string()))?,
    }))
}

#[cfg(test)]
mod tests {
    use super::token_labels;
    use i18n_pack::{builtin_pack, PackLocale, TargetApp};

    #[test]
    fn token_labels_accept_older_packs_and_keep_the_reviewed_scope() {
        for locale in [PackLocale::ZhCn, PackLocale::ZhTw, PackLocale::ZhHk] {
            let builtin = builtin_pack(TargetApp::Codex, locale).unwrap();
            let labels = token_labels(&builtin, &builtin).unwrap();
            assert_eq!(labels.len(), 16);
            assert!(labels.contains_key("mcp.stats.tools"));
            assert!(!labels.contains_key("settings.usage.surface.exec"));
            let mut older = builtin.clone();
            older
                .entries
                .retain(|e| e.key != "ui.renderer.mcp.stats.tools");
            assert_eq!(token_labels(&older, &builtin).unwrap(), labels);
        }
    }
}
