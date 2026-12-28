//! Native menus and the split desktop localization strategy.
// SPDX-License-Identifier: AGPL-3.0-only
use super::{
    CodexAsarPatchPlan, CodexError, I18nGateResult, I18nGateStatus, JsLiteralPatchStats, Result,
};
use asar_core::{AsarPatchSpec, ParsedAsar, ReplacementSink};
use i18n_pack::{js_patch::display_literals, LocalizationPack, PROTECTED_JS_LITERALS};
use std::collections::{BTreeMap, BTreeSet};

// Only include reviewed keys. The scripts and module names never come from a pack.
pub(super) fn preload_messages<'a>(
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

// A native split distribution has its own catalog and a separate provider.
// Do not touch the sealed .app here. The caller chooses the per-host path.
pub(super) fn split_desktop(archive: &ParsedAsar) -> bool {
    if !archive
        .entry("package.json")
        .is_some_and(|e| !e.unpacked && !e.is_symlink && e.size <= 2 * 1024 * 1024)
    {
        return false;
    }
    archive
        .read_entry_bytes("package.json")
        .ok()
        .and_then(|data| serde_json::from_slice::<serde_json::Value>(&data).ok())
        .is_some_and(|p| {
            p["name"] == "openai-codex-electron"
                && archive.entry(".vite/build/early-bootstrap.js").is_some()
        })
}

pub(super) fn split_baseline(
    archive: &ParsedAsar,
    pack: &LocalizationPack,
) -> Result<Option<CodexAsarPatchPlan>> {
    if !split_desktop(archive) {
        return Ok(None);
    }
    let Some((_, catalog)) = native_locale(archive, pack) else {
        return Ok(None);
    };
    Ok(Some(CodexAsarPatchPlan {
        spec: AsarPatchSpec::for_archive(archive),
        menu_stats: JsLiteralPatchStats {
            already_localized_count: catalog.len(),
            ..Default::default()
        },
        patched_entries: Vec::new(),
        i18n_gate: I18nGateResult {
            status: I18nGateStatus::Missing,
            recognized_count: 0,
            changed_count: 0,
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

pub(super) fn semantic_menu(
    archive: &ParsedAsar,
    pack: &LocalizationPack,
    sink: &ReplacementSink<'_>,
) -> Result<Option<CodexAsarPatchPlan>> {
    let dictionary: BTreeMap<_, _> = pack
        .entries
        .iter()
        .filter(|e| e.static_js)
        .map(|e| (e.source.as_str(), e.target.clone()))
        .collect();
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
    spec.source_archive_sha256 = Some(archive.archive_sha256()?);
    let mut stats = JsLiteralPatchStats::default();
    let mut patched = Vec::new();
    let mut supplement = BTreeMap::new();
    // Some command labels are looked up by constructed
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
    let mut skipped = Vec::new();
    let mut forbidden = BTreeSet::new();
    for item in archive.entries() {
        let file = &item.relative_path;
        let Some(name) = file.strip_prefix(".vite/build/") else {
            continue;
        };
        if name.contains('/')
            || !(name.ends_with(".js") || name.ends_with(".cjs") || name.ends_with(".mjs"))
            || !(name.starts_with("early-bootstrap-")
                || name.starts_with("worker-")
                || matches!(
                    name,
                    "browser-page-preload.js" | "mcp-annotation-runtime.js"
                ))
        {
            continue;
        }
        if item.is_symlink || item.unpacked || item.size > 48 * 1024 * 1024 {
            skipped.push(format!("原生菜单脚本无法核验：{name}"));
            continue;
        }
        let mut source = archive.read_entry_utf8(file)?;
        if !source.contains("defaultMessage")
            && !source.contains("Bundled skill")
            && !source.contains("File Explorer")
        {
            continue;
        }
        let fields = std::thread::scope(|scope| {
            std::thread::Builder::new()
                .name("codex-menu-index".into())
                .stack_size(32 * 1024 * 1024)
                .spawn_scoped(scope, || display_literals(&source))?
                .join()
                .map_err(|_| std::io::Error::other("Codex 菜单分析未完成"))
        })?;
        let reviewed = fields.iter().any(|f| {
            f.message_id
                .as_ref()
                .is_some_and(|id| builtin.json_catalog.contains_key(id))
        }) || [
            ["Bundled plugin marketplace", "Bundled skill"],
            ["File Explorer", "File Manager"],
        ]
        .iter()
        .any(|pair| {
            pair.iter().all(|expected| {
                fields
                    .iter()
                    .any(|field| field.source == *expected && field.message_id.is_none())
            })
        });
        if !reviewed {
            continue;
        }
        if crate::split_renderer::inventory::shadowed(archive, file) {
            skipped.push(format!("原生菜单脚本存在配套字节码：{name}"));
            for id in fields.into_iter().filter_map(|f| f.message_id) {
                forbidden.insert(id);
            }
            continue;
        }
        let mut edits = BTreeMap::new();
        for field in fields {
            let en = field.source.as_str();
            let value = match &field.message_id {
                Some(id) if builtin.json_catalog.contains_key(id) => {
                    let Some(text) = pack
                        .json_catalog
                        .get(id)
                        .filter(|s| i18n_pack::message_compatible(en, s))
                    else {
                        forbidden.insert(id.clone());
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
        spec.replace_output(file.clone(), source.into_bytes(), sink)?;
        patched.push(file.clone());
    }
    supplement.retain(|id, _| !forbidden.contains(id));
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
        analysis_degradations: skipped,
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
