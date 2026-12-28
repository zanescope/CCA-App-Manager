//! Read-only discovery of the active message descriptors and locale factories.
// SPDX-License-Identifier: AGPL-3.0-only
use super::factories;
use asar_core::ParsedAsar;
use i18n_pack::{js_patch::display_literals, LocalizationPack};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Clone, Debug)]
pub(super) struct Layout {
    pub chunk: String,
    pub provider: factories::Provider,
    pub loaders: BTreeMap<String, (String, String)>,
    pub english: BTreeMap<String, String>,
    pub tokens: Vec<serde_json::Value>,
}

pub(crate) fn shadowed(archive: &ParsedAsar, path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(stem, _)| archive.entry(&format!("{stem}.jsc")).is_some())
        || archive.entry(&format!("{path}.jsc")).is_some()
}

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() < 240
        && !name.starts_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'$'))
}

pub(super) fn discover(webview: &Path, pack: &LocalizationPack) -> Option<Layout> {
    // The same planner is invoked from native commands and from background
    // probes. Do not assume the caller grants Oxc more than a Windows stack.
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("codex-webview-index".into())
            .stack_size(32 * 1024 * 1024)
            .spawn_scoped(scope, move || inspect_webview(webview, pack))
            .ok()?
            .join()
            .ok()?
    })
}

fn inspect_webview(webview: &Path, pack: &LocalizationPack) -> Option<Layout> {
    if fs_guard::is_symlink_or_reparse(webview).ok()? {
        return None;
    }
    let parsed = asar_core::open_header(webview).ok()?;
    let wanted: BTreeSet<_> = pack
        .entries
        .iter()
        .filter_map(|e| e.key.strip_prefix("ui.renderer."))
        .collect();
    let filter = regex::Regex::new(
        &wanted
            .iter()
            .map(|id| regex::escape(id))
            .collect::<Vec<_>>()
            .join("|"),
    )
    .ok()?;
    let mut english = BTreeMap::new();
    let mut ambiguous = BTreeSet::new();
    let mut provider = None;
    let mut loaders = BTreeMap::new();
    let mut duplicates = BTreeSet::new();
    let mut tokens = Vec::new();
    let mut budget = 640 * 1024 * 1024usize;
    for entry in parsed.entries() {
        let Some(file) = entry.relative_path.strip_prefix("webview/assets/") else {
            continue;
        };
        let async_name = file.strip_prefix("async/").filter(|name| safe_name(name));
        if !(file.ends_with(".js") || file.ends_with(".mjs"))
            || (async_name.is_none() && !safe_name(file))
        {
            continue;
        }
        if entry.is_symlink || entry.unpacked || entry.size > 48 * 1024 * 1024 {
            return None;
        }
        budget = budget.checked_sub(entry.size)?;
        let text = parsed.read_entry_utf8(&entry.relative_path).ok()?;
        let matches = text.contains("defaultMessage") && filter.is_match(&text);
        if matches {
            for field in display_literals(&text) {
                let Some(id) = field.message_id.filter(|id| wanted.contains(id.as_str())) else {
                    continue;
                };
                if english.get(&id).is_some_and(|other| *other != field.source) {
                    ambiguous.insert(id);
                } else {
                    english.insert(id, field.source);
                }
            }
        }
        let Some(name) = async_name else {
            continue;
        };
        let potential_provider = text.contains("enable_i18n") && text.contains("locale_source");
        let potential_catalog = text.contains(".json.codex-gzip") && text.contains("/zh-");
        let potential_tokens = matches
            && [
                "pages.personMention.profileTokensWithEmphasis",
                "chatgpt.profile.usage.tooltip.summary_multiline",
                "mcp.stats.tools",
                "tabThumbnail.goal.tokens",
                "composer.contextWindowUsageTooltip",
            ]
            .iter()
            .any(|id| text.contains(id));
        if !potential_provider && !potential_catalog && !potential_tokens {
            continue;
        }
        let Some(modules) = factories::inspect(&text, name) else {
            if potential_provider {
                return None;
            }
            continue;
        };
        for gate in modules.providers {
            if provider.replace((name.to_owned(), gate)).is_some() {
                return None;
            }
        }
        for (locale, id, keys, values) in modules.loaders {
            if ![keys, values].iter().all(|key| {
                parsed.entry(key).is_some_and(|item| {
                    !item.is_symlink
                        && !item.unpacked
                        && item.size > 0
                        && item.size <= 32 * 1024 * 1024
                })
            }) {
                continue;
            }
            if loaders
                .insert(locale.clone(), (name.to_owned(), id))
                .is_some()
            {
                duplicates.insert(locale);
            }
        }
        tokens.extend(modules.tokens);
    }
    for id in ambiguous {
        english.remove(&id);
    }
    for locale in duplicates {
        loaders.remove(&locale);
    }
    let (chunk, provider) = provider?;
    Some(Layout {
        chunk,
        provider,
        loaders,
        english,
        tokens,
    })
}

pub(super) fn labels(
    layout: &Layout,
    pack: &LocalizationPack,
    builtin: &LocalizationPack,
) -> (BTreeMap<String, String>, usize) {
    let mut labels = BTreeMap::new();
    let mut rejected = 0;
    for rule in &builtin.entries {
        let Some(key) = rule.key.strip_prefix("ui.renderer.") else {
            continue;
        };
        let Some(source) = layout.english.get(key) else {
            continue;
        };
        let entry = pack
            .entries
            .iter()
            .find(|e| e.key == rule.key)
            .unwrap_or(rule);
        let target = if entry.static_js
            || entry.source != rule.source
            || !i18n_pack::message_compatible(source, &entry.target)
        {
            rejected += 1;
            source
        } else {
            &entry.target
        };
        labels.insert(key.to_owned(), target.to_owned());
    }
    (labels, rejected)
}
