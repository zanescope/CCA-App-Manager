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
const MODULES_1209: &[&str] = &[
    ".vite/build/browser-page-preload.js",
    ".vite/build/early-bootstrap-573-739e31d3ac000c03.js",
    ".vite/build/early-bootstrap-687-a78bb11d9e37aa42.js",
    ".vite/build/early-bootstrap-868-c7d409e86af173dd.js",
    ".vite/build/early-bootstrap-916-5ea20aa309c77d7b.js",
    ".vite/build/mcp-annotation-runtime.js",
    ".vite/build/worker-862-2552257e795ccd53.js",
];
// 26.1209.32027 has two rebuilt bootstrap chunks. The visible menu labels
// and default messages match 26.1209.22210, as do preload and locale files.
const MODULES_1209_32027: &[&str] = &[
    MODULES_1209[0],
    MODULES_1209[1],
    MODULES_1209[2],
    ".vite/build/early-bootstrap-868-4c75b10747a2d18f.js",
    ".vite/build/early-bootstrap-916-f97620819b38773f.js",
    MODULES_1209[5],
    MODULES_1209[6],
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

// Only include reviewed keys. The scripts and module names never come from a pack.
fn preload_messages<'a>(
    prefix: &str,
    pack: &'a LocalizationPack,
    builtin: &'a LocalizationPack,
) -> Option<BTreeMap<&'a str, &'a str>> {
    let mut messages = BTreeMap::new();
    for rule in &builtin.entries {
        let Some(key) = rule.key.strip_prefix(prefix) else {
            continue;
        };
        // A managed pack can predate new usage and renderer IDs. Only inherit
        // missing keys from this reviewed locale. Still reject invalid overrides.
        let entry = pack
            .entries
            .iter()
            .find(|e| e.key == rule.key)
            .unwrap_or(rule);
        if entry.static_js
            || entry.source != rule.source
            || !i18n_pack::message_compatible(&rule.source, &entry.target)
        {
            return None;
        }
        messages.insert(key, entry.target.as_str());
    }
    (!messages.is_empty()).then_some(messages)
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
    // Re-localization plans from the verified active backup. On 26.1212 the
    // backup and the installation differ only in three CCA portal files.
    // Both share the exact same preload, native locales and reviewed modules.
    // These 26.1212 builds share all seven modules, the preload, the locale
    // dictionaries and the provider factory. The containing chunk was renamed.
    let (accepted, modules, provider_chunk): (&[&str], _, _) = match version.as_deref() {
        Some("26.1209.22210") => (
            &["69c846b9720db5bacfec65e7a2e85171ac2b972bfec9977c1fc5ccf693ec69f6"],
            MODULES_1209,
            None,
        ),
        Some("26.1209.32027") => (
            &["c22a25cc172ebd1c7d88106eba0e86ecb4f8fe9264bb64b9f3e2fda741e3a9ae"],
            MODULES_1209_32027,
            None,
        ),
        Some("26.1212.32238") => (
            &[
                "7d3be15d2ce776023127a77c5856c26540151557aba7dee9ee805e17251725e1",
                "3037e1c0b361f13e5150af8fc0d64c103a85c821971f241eaa36a46a83ef8023",
            ],
            MODULES_1212,
            Some("785732.dc176e03e0.js"),
        ),
        Some("26.1212.42035") => (
            &["3c17629d3a291dd014859ca59dab112688c67ef479586476f063a098e9084d1e"],
            MODULES_1212,
            Some("785732.d12e4064ba.js"),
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
    // On this pinned archive some command labels are looked up by constructed
    // IDs (no defaultMessage literal). Only override reviewed built-in IDs.
    for (id, original) in &catalog {
        if !builtin.json_catalog.contains_key(id) {
            continue;
        }
        if let Some(text) = pack
            .json_catalog
            .get(id)
            .filter(|text| *text != original && i18n_pack::message_compatible(original, text))
        {
            supplement.insert(id.clone(), text.clone());
        }
    }
    stats.already_localized_count = catalog.len() - supplement.len();
    stats.replaced_count = supplement.len();
    for &file in modules {
        let mut source = archive.read_entry_utf8(file)?;
        let mut edits = BTreeMap::new();
        for field in display_literals(&source) {
            let en = field.source.as_str();
            let value = match &field.message_id {
                Some(id) if builtin.json_catalog.contains_key(id) => {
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
    let mut script = String::new();
    // Dynamic usage rows have no message IDs. Only the final action is local.
    if let Some(labels) = preload_messages("ui.usage.", pack, &builtin) {
        script.push_str(&format!(
            "\n;({})({});\n",
            include_str!("usage_menu.js"),
            serde_json::to_string(&labels)?
        ));
    }
    let mut renderer_patched = false;
    if let Some(chunk) = provider_chunk {
        if let Some(labels) = preload_messages("ui.renderer.", pack, &builtin) {
            script.push_str(&format!(
                "\n;({})(\"{}\",{},\"{chunk}\");\n",
                include_str!("renderer_locale.js"),
                pack.locale.as_str(),
                serde_json::to_string(&labels)?
            ));
            renderer_patched = true;
        }
    }
    if !script.is_empty() {
        let file = ".vite/build/preload.js";
        let mut preload = archive.read_entry_utf8(file)?;
        preload.push_str(&script);
        spec.replace_output(file, preload.into_bytes(), sink)?;
        patched.push(file.into());
        stats.replaced_count += 1;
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
            status: if renderer_patched {
                I18nGateStatus::Patched
            } else {
                I18nGateStatus::Missing
            },
            changed_count: usize::from(renderer_patched),
            recognized_count: usize::from(renderer_patched),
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
    use super::*;
    use i18n_pack::{builtin_pack, PackLocale, TargetApp};

    #[test]
    fn older_packs_inherit_new_messages_without_trusting_invalid_replacements() {
        for locale in PackLocale::bundled() {
            let builtin = builtin_pack(TargetApp::Codex, *locale).unwrap();
            for (prefix, key) in [
                ("ui.usage.", "resetsIn"),
                ("ui.renderer.", "appUpdate.relaunchNotice.titleMinutes"),
            ] {
                let id = format!("{prefix}{key}");
                let mut older = builtin.clone();
                older.entries.retain(|e| e.key != id);
                assert_eq!(
                    preload_messages(prefix, &older, &builtin).unwrap(),
                    preload_messages(prefix, &builtin, &builtin).unwrap()
                );
                let mut invalid = builtin.clone();
                let entry = invalid.entries.iter_mut().find(|e| e.key == id).unwrap();
                entry.target = "无参数".to_string();
                assert!(preload_messages(prefix, &invalid, &builtin).is_none());
            }
        }
    }
}
