//! Claude Desktop (3P API mode) dual-ASAR (`app.asar` + optional `ion-dist.asar`)
//! localization planner delegating structural JS string-literal protection to the shared
//! `i18n_pack::js_patch` token-stream engine.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeMap, HashMap, HashSet};

use asar_core::{parse_asar_bytes, AsarPatchSpec};
use i18n_pack::js_module_resolver::{
    normalize_archive_rel_path, ArchiveModuleIndex, ResolveOutcome,
};
pub use i18n_pack::js_patch::JsLiteralPatchStats;
use i18n_pack::js_patch::{
    patch_js_menu_literals_with_options, ArchiveAnalysisLimits, ArchiveJsModule, ArchiveSource,
    JsModuleBatch, JsPatchOptions, FULL_LOAD_NM_THRESHOLD,
};
use i18n_pack::{lint_pack, LocalizationPack, PackLocale, TargetApp};

use crate::{should_skip_js_replacement, ClaudeError, Result};

#[path = "reviewed/mod.rs"]
mod reviewed;
#[path = "subscription.rs"]
mod subscription;
#[path = "token_count.rs"]
mod token_count;

#[derive(Debug, Clone)]
pub struct ClaudeDualAsarPatchPlan {
    pub primary_spec: AsarPatchSpec,
    pub secondary_spec: Option<AsarPatchSpec>,
    pub primary_stats: JsLiteralPatchStats,
    pub secondary_stats: Option<JsLiteralPatchStats>,
    pub total_stats: JsLiteralPatchStats,
    pub patched_primary_entries: Vec<String>,
    pub patched_secondary_entries: Vec<String>,
    pub analysis_degradations: Vec<String>,
    pub conservative_export_protection: bool,
    pub pack_version: String,
    pub pack_sha256: String,
}

const ION_CATALOG_UNAVAILABLE: &str = "i18n-unavailable:i18n/en-US.json";

impl ClaudeDualAsarPatchPlan {
    pub fn ion_catalog_unavailable(&self) -> bool {
        self.analysis_degradations
            .iter()
            .any(|reason| reason == ION_CATALOG_UNAVAILABLE)
    }
}

fn claude_js_options() -> JsPatchOptions<'static> {
    JsPatchOptions {
        extra_structural_props: &["aria-keyshortcuts"],
        extra_skip_literal: Some(&should_skip_js_replacement),
    }
}

/// Lexically and structurally scan Claude Desktop JS bundles and replace only safe UI string
/// literals present in `dictionary`, delegating to the shared `i18n_pack::js_patch` engine.
pub fn patch_claude_js_literals(
    source: &str,
    dictionary: &BTreeMap<String, String>,
) -> (JsLiteralPatchStats, String) {
    patch_js_menu_literals_with_options(source, dictionary, &claude_js_options())
}

const MAX_I18N_JSON_BYTES: usize = 16 * 1024 * 1024;

fn read_embedded_json_object(
    parsed: &asar_core::ParsedAsar,
    rel_path: &str,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    let entry = parsed.entry(rel_path)?;
    if entry.unpacked
        || entry.is_symlink
        || entry.offset.is_none()
        || entry.size > MAX_I18N_JSON_BYTES
    {
        return None;
    }
    let raw = parsed.read_entry_utf8(rel_path).ok()?;
    match serde_json::from_str::<serde_json::Value>(&raw).ok()? {
        serde_json::Value::Object(map) => Some(map),
        _ => None,
    }
}

struct JsonCatalogTarget<'a> {
    spec: &'a mut AsarPatchSpec,
    stats: &'a mut JsLiteralPatchStats,
    patched_entries: &'a mut Vec<String>,
    diagnostics: &'a mut Vec<String>,
    sink: &'a asar_core::ReplacementSink<'a>,
}

#[path = "language.rs"]
mod language;

fn claude_runtime_locale(locale: PackLocale) -> &'static str {
    match locale {
        PackLocale::ZhCn => "zh-Hans",
        PackLocale::ZhTw | PackLocale::ZhHk => "zh-Hant",
    }
}

struct JsonCatalogPatchArgs<'a> {
    target_rel_path: &'a str,
    sibling_locale_path: Option<&'a str>,
    localize_hk_shell: bool,
    emit_locale_path: Option<&'a str>,
    pack_json_catalog: &'a BTreeMap<String, String>,
    full_dictionary: &'a BTreeMap<String, String>,
    full_targets: &'a HashSet<&'a str>,
}

fn patch_json_i18n_catalog(
    parsed: &asar_core::ParsedAsar,
    args: &JsonCatalogPatchArgs<'_>,
    target: &mut JsonCatalogTarget<'_>,
) -> Result<()> {
    let catalog = read_embedded_json_object(parsed, args.target_rel_path);
    // Some Ion builds ship the small dynamic catalog without the main English
    // messages. Never use unrelated translations as the source for replacements.
    if args.target_rel_path == "i18n/en-US.json"
        && (parsed.entry(args.target_rel_path).is_some()
            || parsed.entry("i18n/dynamic/en-US.json").is_some())
        && catalog.as_ref().is_none_or(|entries| entries.is_empty())
    {
        target.diagnostics.push(ION_CATALOG_UNAVAILABLE.to_owned());
    }
    let Some(mut catalog) = catalog else {
        return Ok(());
    };
    let mut sibling = args
        .sibling_locale_path
        .and_then(|p| read_embedded_json_object(parsed, p));
    // These repeated words originate in the official shell, which takes
    // priority over the pack. Limit edits to the reviewed IDs and wording.
    let mut corrected = false;
    if let Some(messages) = sibling.as_mut() {
        for (key, value) in messages.iter_mut() {
            let serde_json::Value::String(text) = value else {
                continue;
            };
            let fixed = match key.as_str() {
                "4T2oXhoN6K" | "4duD3GQOwb" | "Hi3O8oQmoX" | "wh1rgE0O35" => {
                    text.replace("資料資料夾", "資料目錄")
                }
                "ZGBRnVVCUF" => text
                    .replace("中斷連接連接器", "中斷與連接器的連線")
                    .replace("連接連接器", "連線至連接器")
                    .replace("连接连接器", "连接到连接器"),
                _ => continue,
            };
            if fixed != *text {
                *text = fixed;
                corrected = true;
            }
        }
        // HK emits its full merged locale below. For CN/TW keep every
        // unrelated official shell entry, including any shell-only keys.
        if corrected && args.emit_locale_path.is_none() {
            if let Some(path) = args.sibling_locale_path {
                target.spec.replace_output(
                    path.to_owned(),
                    serde_json::to_vec(messages)
                        .map_err(|e| ClaudeError::InvalidPack(e.to_string()))?,
                    target.sink,
                )?;
                target.patched_entries.push(path.to_owned());
            }
        }
    }
    // Claude shares zh-Hant between Taiwan and Hong Kong. Localize the
    // official shell as well as the English fallback on the HK path.
    let official_only = args
        .localize_hk_shell
        .then(|| {
            sibling.as_ref().map(|messages| {
                messages
                    .iter()
                    .filter(|(key, _)| !catalog.contains_key(*key))
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect::<serde_json::Map<_, _>>()
            })
        })
        .flatten();
    if args.localize_hk_shell {
        for value in sibling.iter_mut().flat_map(|m| m.values_mut()) {
            if let serde_json::Value::String(text) = value {
                if let std::borrow::Cow::Owned(hk) = i18n_pack::hong_kong_text(text) {
                    *text = hk;
                }
            }
        }
    }
    let mut replaced = 0usize;
    let mut already_localized = 0usize;

    for (key, value) in &mut catalog {
        let Some(current) = value.as_str() else {
            continue;
        };
        if let Some(sibling_str) = sibling
            .as_ref()
            .and_then(|m| m.get(key))
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty() && i18n_pack::bundled_message_compatible(current, s))
        {
            if current == sibling_str {
                already_localized += 1;
            } else {
                *value = serde_json::Value::String(sibling_str.to_owned());
                replaced += 1;
            }
            continue;
        }
        if let Some(catalog_str) = args.pack_json_catalog.get(key).map(String::as_str) {
            if catalog_str.trim().is_empty() || !i18n_pack::message_compatible(current, catalog_str)
            {
                target
                    .diagnostics
                    .push(format!("i18n-arguments:{}:{}", args.target_rel_path, key));
                continue;
            }
            if current == catalog_str {
                already_localized += 1;
            } else {
                *value = serde_json::Value::String(catalog_str.to_owned());
                replaced += 1;
            }
            continue;
        }
        if let Some(mapped) = args
            .full_dictionary
            .get(current)
            .filter(|s| i18n_pack::message_compatible(current, s))
        {
            if mapped != current {
                *value = serde_json::Value::String(mapped.clone());
                replaced += 1;
            } else {
                already_localized += 1;
            }
        } else if args.full_targets.contains(current) {
            already_localized += 1;
        }
    }

    target.stats.replaced_count += replaced;
    target.stats.already_localized_count += already_localized;
    let catalog_bytes = if replaced > 0 || args.emit_locale_path.is_some() {
        Some(serde_json::to_vec(&catalog).map_err(|e| ClaudeError::InvalidPack(e.to_string()))?)
    } else {
        None
    };
    if replaced > 0 {
        if let Some(bytes) = catalog_bytes.clone() {
            target.patched_entries.push(args.target_rel_path.to_owned());
            target
                .spec
                .replace_output(args.target_rel_path.to_owned(), bytes, target.sink)?;
        }
    }
    let locale_bytes = if let Some(extra) = official_only.filter(|m| !m.is_empty()) {
        catalog.extend(extra);
        Some(serde_json::to_vec(&catalog).map_err(|e| ClaudeError::InvalidPack(e.to_string()))?)
    } else {
        catalog_bytes
    };
    if let (Some(locale_path), Some(bytes)) = (args.emit_locale_path, locale_bytes) {
        if replaced > 0 || already_localized > 0 {
            let existing_matches = parsed
                .entry(locale_path)
                .filter(|e| !e.unpacked && !e.is_symlink && e.offset.is_some())
                .and_then(|_| parsed.read_entry_bytes(locale_path).ok())
                .is_some_and(|existing| existing == bytes);
            if !existing_matches {
                target.patched_entries.push(locale_path.to_owned());
                if parsed.entry(locale_path).is_some() {
                    target
                        .spec
                        .replace_output(locale_path.to_owned(), bytes, target.sink)?;
                } else {
                    target
                        .spec
                        .insert_output(locale_path.to_owned(), bytes, target.sink)?;
                }
            }
        }
    }
    Ok(())
}

type CombinedPatchPlan = (
    AsarPatchSpec,
    JsLiteralPatchStats,
    Vec<String>,
    Option<(AsarPatchSpec, JsLiteralPatchStats, Vec<String>)>,
    Vec<String>,
    bool,
);

fn plan_combined_asars(
    parsed_primary: asar_core::ParsedAsar,
    parsed_secondary: Option<asar_core::ParsedAsar>,
    sink: &asar_core::ReplacementSink<'_>,
    locale: PackLocale,
    dictionary: &BTreeMap<String, String>,
    full_dictionary: &BTreeMap<String, String>,
    pack_json_catalog: &BTreeMap<String, String>,
) -> Result<CombinedPatchPlan> {
    let dual = parsed_secondary.is_some();

    let mut package_jsons: BTreeMap<String, String> = BTreeMap::new();
    // Collect identities first. On a cache hit the reader can retire the
    // source of an unchanged module before reading the next one.
    let mut pending = Vec::new();
    // Parallel origin tracking: `(is_secondary, original_relative_path)`.
    let mut module_origins: Vec<(bool, String)> = Vec::new();
    // Candidate read-only `node_modules/` files: `(prefixed_path, size, is_secondary, orig_path)`.
    let mut nm_candidates: Vec<(String, usize, bool, String)> = Vec::new();
    // All remaining non-JS archive files indexed for explicit runtime `require`/`import` edges
    // (e.g. `require('./reader.txt')`, `require('./reader.css')`, `require('./README')`).
    // Map: normalized_prefixed_path -> `(prefixed_path, size, is_secondary, orig_path, unpacked, symlink)`.
    let mut other_entries: HashMap<String, (String, usize, bool, String, bool, bool)> =
        HashMap::new();
    let mut limits = ArchiveAnalysisLimits::default();

    let mut ingest_archive = |parsed: &asar_core::ParsedAsar, prefix: &str, is_secondary: bool| {
        for entry in parsed.entries() {
            let prefixed = if prefix.is_empty() {
                entry.relative_path.clone()
            } else {
                format!("{prefix}{}", entry.relative_path)
            };
            match limits.classify_source(
                &prefixed,
                entry.size,
                entry.unpacked,
                entry.is_symlink,
                || parsed.read_entry_utf8(&entry.relative_path).ok(),
            ) {
                ArchiveSource::PackageJson(raw) => {
                    package_jsons.insert(prefixed, raw);
                }
                ArchiveSource::Dependency => nm_candidates.push((
                    prefixed,
                    entry.size,
                    is_secondary,
                    entry.relative_path.clone(),
                )),
                ArchiveSource::Script { read_only } => {
                    pending.push((
                        prefixed,
                        is_secondary,
                        entry.relative_path.clone(),
                        read_only,
                    ));
                }
                ArchiveSource::Other => {
                    other_entries.insert(
                        normalize_archive_rel_path(&prefixed),
                        (
                            prefixed,
                            entry.size,
                            is_secondary,
                            entry.relative_path.clone(),
                            entry.unpacked,
                            entry.is_symlink,
                        ),
                    );
                }
                ArchiveSource::Omitted => {}
            }
        }
    };

    ingest_archive(&parsed_primary, if dual { "app.asar/" } else { "" }, false);
    if let Some(ref parsed_sec) = parsed_secondary {
        ingest_archive(parsed_sec, "ion-dist.asar/", true);
    }

    let read_nm_entry = |is_sec: bool, orig_rel: &str| -> Option<String> {
        if is_sec {
            parsed_secondary
                .as_ref()
                .and_then(|p| p.read_entry_utf8(orig_rel).ok())
        } else {
            parsed_primary.read_entry_utf8(orig_rel).ok()
        }
    };

    let js_options = claude_js_options();
    type KeepSource = fn(&ArchiveJsModule) -> bool;
    let retain: KeepSource = |m| {
        !m.read_only
            && (language::candidate(&m.source)
                || token_count::retain(&m.relative_path, &m.source)
                || m.relative_path
                    .strip_prefix("app.asar/")
                    .is_some_and(crate::syntax::preload_path))
    };
    let full = nm_candidates.len() <= FULL_LOAD_NM_THRESHOLD;
    if full {
        pending.extend(
            nm_candidates
                .drain(..)
                .map(|(path, _, sec, orig)| (path, sec, orig, true)),
        );
    }
    let mut presets = token_count::Presets::default();
    let reader = pending
        .into_iter()
        .filter_map(|(relative_path, sec, orig, read_only)| {
            let Some(source) = read_nm_entry(sec, &orig) else {
                limits.omit_unreadable_source(&relative_path);
                return None;
            };
            if sec && !read_only {
                presets.observe(&orig, &source);
            }
            module_origins.push((sec, orig));
            Some(ArchiveJsModule {
                relative_path,
                source,
                read_only,
            })
        });
    let (mut batch, mut cached_specs) = JsModuleBatch::from_reader(
        reader,
        dictionary,
        &js_options,
        full && !other_entries.is_empty(),
        retain,
    );

    // Demand-load `node_modules/` JS files as read-only analysis context, prioritizing each
    // package's `"main"`/`"exports"`/root `index.*` and recording any omitted packages/files so
    // the analyzer fails closed on app exports whenever a referenced package was truncated.
    if !full {
        let mut prioritized_keys: Vec<(String, usize)> = nm_candidates
            .iter()
            .map(|(p, sz, _, _)| (p.clone(), *sz))
            .collect();
        let nm_meta: HashMap<String, (bool, String)> = nm_candidates
            .into_iter()
            .map(|(p, _, is_sec, orig)| (p, (is_sec, orig)))
            .collect();

        let mut wanted_pkgs = HashSet::new();
        let mut dynamic = false;
        // The explicit edge pass visits the same module prefix in order.
        let mut scan = |batch: &mut JsModuleBatch<'_, KeepSource>, idx| {
            let mut hints = batch.loader_hints(idx);
            if !other_entries.is_empty() {
                cached_specs.push(std::mem::take(&mut hints.explicit_specs));
            }
            hints
        };
        for idx in 0..batch.modules().len() {
            let hints = scan(&mut batch, idx);
            dynamic |= hints.has_dynamic_loader;
            wanted_pkgs.extend(hints.packages);
        }
        limits.load_dependencies(
            &mut prioritized_keys,
            &package_jsons,
            wanted_pkgs,
            dynamic,
            |path| {
                let (is_sec, orig_rel) = nm_meta.get(path)?;
                let source = read_nm_entry(*is_sec, orig_rel)?;
                module_origins.push((*is_sec, orig_rel.clone()));
                let idx = batch.push(ArchiveJsModule {
                    relative_path: path.to_owned(),
                    source,
                    read_only: true,
                });
                Some(scan(&mut batch, idx))
            },
        );
    }

    // Explicit runtime load edges override general non-JS filename filtering: if any loaded JS
    // file explicitly `require()`s or `import`s a packed/unpacked non-JS file (e.g. `.txt`,
    // `.css`, `README`), resolve and load it as read-only context (or record omission/budget).
    if !other_entries.is_empty() {
        let explicit_index = ArchiveModuleIndex::for_explicit_imports(
            batch.modules(),
            &mut other_entries,
            &package_jsons,
        );
        if cached_specs.is_empty() {
            cached_specs = batch.prefetch_explicit_specs();
        }
        let mut cached_specs = cached_specs.into_iter();
        let mut scan_idx = 0usize;
        while scan_idx < batch.modules().len() && !other_entries.is_empty() {
            let dir = normalize_archive_rel_path(&batch.modules()[scan_idx].relative_path)
                .rsplit_once('/')
                .map(|(d, _)| d.to_owned())
                .unwrap_or_default();
            // The small-archive path and transitively loaded non-JS files
            // have not yet been scanned.
            let specs = cached_specs
                .next()
                .unwrap_or_else(|| batch.loader_hints(scan_idx).explicit_specs);
            for (spec, is_esm) in specs {
                if let ResolveOutcome::Found(target) =
                    explicit_index.resolve_specifier(&dir, &spec, is_esm)
                {
                    let norm_t = normalize_archive_rel_path(&target);
                    if let Some((prefixed, size, is_sec, orig_rel, unpacked, is_symlink)) =
                        other_entries.remove(&norm_t)
                    {
                        if let Some(source) = limits.read_explicit_source(
                            &prefixed,
                            size,
                            unpacked,
                            is_symlink,
                            || read_nm_entry(is_sec, &orig_rel),
                        ) {
                            module_origins.push((is_sec, orig_rel));
                            batch.push(ArchiveJsModule {
                                relative_path: prefixed,
                                source,
                                read_only: true,
                            });
                        }
                    }
                }
            }
            scan_idx += 1;
        }
    }

    drop(other_entries);

    let mut primary_spec = AsarPatchSpec::for_archive(&parsed_primary);
    let mut primary_stats = JsLiteralPatchStats::default();
    let mut patched_primary = Vec::new();
    let mut secondary_spec = parsed_secondary
        .as_ref()
        .map(AsarPatchSpec::for_archive)
        .unwrap_or_default();
    let mut secondary_stats = JsLiteralPatchStats::default();
    let mut patched_secondary = Vec::new();

    let runtime_locale = claude_runtime_locale(locale);
    let mut skipped = std::collections::BTreeSet::<String>::new();
    let conservative_export_protection = batch.visit_reloading(
        &package_jsons,
        &limits,
        |idx| {
            let (secondary, path) = &module_origins[idx];
            let archive = if *secondary {
                parsed_secondary.as_ref().expect("secondary source")
            } else {
                &parsed_primary
            };
            Ok(archive.read_entry_utf8(path)?)
        },
        |idx| {
            asar_core::AsarError::ValidationFailed(format!(
                "JS source changed during analysis: {}",
                module_origins[idx].1
            ))
            .into()
        },
        |idx, mut stats, updated, original| {
            let (is_sec, path) = &module_origins[idx];
            let final_body = if *is_sec {
                let current_src = updated.as_deref().or(original).unwrap_or_default();
                let (wl_rep, wl_already, wl_updated) =
                    language::patch(current_src, runtime_locale, false);
                stats.replaced_count += wl_rep;
                stats.already_localized_count += wl_already;
                let next = wl_updated.as_deref().unwrap_or(current_src);
                let mut token_stats = JsLiteralPatchStats::default();
                let formatted = token_count::apply(path, next, &mut token_stats, &presets);
                if formatted.is_some()
                    && parsed_secondary
                        .as_ref()
                        .is_some_and(|archive| crate::syntax::bytecode(archive, path))
                {
                    skipped.insert("token_count:bytecode".to_string());
                    wl_updated.or(updated)
                } else {
                    stats.add_assign(&token_stats);
                    formatted.or(wl_updated).or(updated)
                }
            } else if dual && crate::syntax::preload_path(path) {
                let source = updated.as_deref().or(original).unwrap_or_default();
                let originals = parsed_secondary
                    .as_ref()
                    .and_then(|archive| archive.read_entry_utf8("i18n/en-US.json").ok());
                if crate::syntax::bytecode(&parsed_primary, path) {
                    skipped.insert("subscription:bytecode".into());
                    updated
                } else if !subscription::supports(source, pack_json_catalog) {
                    skipped.insert("subscription:bridge".into());
                    updated
                } else {
                    subscription::align(
                        source,
                        locale,
                        pack_json_catalog,
                        originals.as_deref(),
                        &mut stats,
                    )?
                    .or(updated)
                }
            } else {
                updated
            };
            let (spec, total, entries) = if *is_sec {
                (
                    &mut secondary_spec,
                    &mut secondary_stats,
                    &mut patched_secondary,
                )
            } else {
                (&mut primary_spec, &mut primary_stats, &mut patched_primary)
            };
            total.add_assign(&stats);
            if let Some(body) = final_body {
                entries.push(path.clone());
                spec.replace_output(path.clone(), body.into_bytes(), sink)?;
            }
            Ok::<(), ClaudeError>(())
        },
    )?;

    limits.degraded_reasons.extend(skipped);
    drop(module_origins);
    drop(package_jsons);
    let full_targets: HashSet<&str> = full_dictionary.values().map(String::as_str).collect();
    let official_primary_sibling = format!("resources/i18n/{runtime_locale}.json");
    let mut primary_json_target = JsonCatalogTarget {
        spec: &mut primary_spec,
        stats: &mut primary_stats,
        patched_entries: &mut patched_primary,
        diagnostics: &mut limits.degraded_reasons,
        sink,
    };
    reviewed::apply(
        &parsed_primary,
        false,
        dictionary,
        pack_json_catalog,
        &mut primary_json_target,
    )?;
    patch_json_i18n_catalog(
        &parsed_primary,
        &JsonCatalogPatchArgs {
            target_rel_path: "resources/i18n/en-US.json",
            sibling_locale_path: Some(&official_primary_sibling),
            localize_hk_shell: locale == PackLocale::ZhHk,
            emit_locale_path: (locale == PackLocale::ZhHk).then_some(&official_primary_sibling),
            pack_json_catalog,
            full_dictionary,
            full_targets: &full_targets,
        },
        &mut primary_json_target,
    )?;
    if let Some(ref parsed_sec) = parsed_secondary {
        if let Some(entry) = parsed_sec.entry("index.html") {
            if !entry.unpacked && !entry.is_symlink && entry.offset.is_some() {
                if let Ok(index_html) = parsed_sec.read_entry_utf8("index.html") {
                    let (wl_rep, wl_already, wl_updated) =
                        language::patch(&index_html, runtime_locale, true);
                    secondary_stats.replaced_count += wl_rep;
                    secondary_stats.already_localized_count += wl_already;
                    if let Some(body) = wl_updated {
                        patched_secondary.push("index.html".to_owned());
                        secondary_spec.replace_output(
                            "index.html".to_owned(),
                            body.into_bytes(),
                            sink,
                        )?;
                    }
                }
            }
        }
        let mut secondary_json_target = JsonCatalogTarget {
            spec: &mut secondary_spec,
            stats: &mut secondary_stats,
            patched_entries: &mut patched_secondary,
            diagnostics: &mut limits.degraded_reasons,
            sink,
        };
        let ion_locale_path = format!("i18n/{runtime_locale}.json");
        reviewed::apply(
            parsed_sec,
            true,
            dictionary,
            pack_json_catalog,
            &mut secondary_json_target,
        )?;
        patch_json_i18n_catalog(
            parsed_sec,
            &JsonCatalogPatchArgs {
                target_rel_path: "i18n/en-US.json",
                sibling_locale_path: None,
                localize_hk_shell: false,
                emit_locale_path: Some(&ion_locale_path),
                pack_json_catalog,
                full_dictionary,
                full_targets: &full_targets,
            },
            &mut secondary_json_target,
        )?;
        let ion_dynamic_locale_path = format!("i18n/dynamic/{runtime_locale}.json");
        patch_json_i18n_catalog(
            parsed_sec,
            &JsonCatalogPatchArgs {
                target_rel_path: "i18n/dynamic/en-US.json",
                sibling_locale_path: None,
                localize_hk_shell: false,
                emit_locale_path: Some(&ion_dynamic_locale_path),
                pack_json_catalog,
                full_dictionary,
                full_targets: &full_targets,
            },
            &mut secondary_json_target,
        )?;
    }

    let secondary_out = if dual {
        Some((secondary_spec, secondary_stats, patched_secondary))
    } else {
        None
    };

    Ok((
        primary_spec,
        primary_stats,
        patched_primary,
        secondary_out,
        limits.degraded_reasons,
        conservative_export_protection,
    ))
}

/// Build a dual-ASAR patch plan for Claude Desktop (`app.asar` + optional `ion-dist.asar`):
/// - Verifies `pack.app == TargetApp::Claude` and `i18n_pack::lint_pack(pack)`
/// - Jointly analyzes primary (`app.asar`) and secondary (`ion-dist.asar`) archives so cross-archive
///   imports (`require("../ion-dist.asar/...")`) preserve operation keys end-to-end
/// - Lexically replaces only non-structural JS UI strings (`static_js == true`)
/// - Aborts with `ClaudeError::NoPatchTargetsFound` if neither package contains matching strings
pub fn build_claude_asar_patch_plan(
    primary_asar_bytes: &[u8],
    secondary_asar_bytes: Option<&[u8]>,
    pack: &LocalizationPack,
) -> Result<ClaudeDualAsarPatchPlan> {
    crate::syntax::worker(|| {
        plan_claude(pack, &asar_core::memory_replacement, || {
            Ok((
                parse_asar_bytes(primary_asar_bytes.to_vec())?,
                secondary_asar_bytes
                    .map(|b| parse_asar_bytes(b.to_vec()))
                    .transpose()?,
            ))
        })
    })
}

pub fn plan_claude_asar_files(
    primary: &std::path::Path,
    secondary: Option<&std::path::Path>,
    pack: &LocalizationPack,
    sink: &asar_core::ReplacementSink<'_>,
) -> Result<ClaudeDualAsarPatchPlan> {
    crate::syntax::with_sink(sink, |output| {
        plan_claude(pack, output, || {
            Ok((
                asar_core::open_header(primary)?,
                secondary.map(asar_core::open_header).transpose()?,
            ))
        })
    })
}

fn plan_claude(
    pack: &LocalizationPack,
    sink: &asar_core::ReplacementSink<'_>,
    open: impl FnOnce() -> Result<(asar_core::ParsedAsar, Option<asar_core::ParsedAsar>)>,
) -> Result<ClaudeDualAsarPatchPlan> {
    if pack.app != TargetApp::Claude {
        return Err(ClaudeError::InvalidPack(format!(
            "词库目标应用不匹配：期望 claude，实际 {}",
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
        return Err(ClaudeError::InvalidPack(format!(
            "Claude 词库质检未通过（{} 项错误）: {detail}",
            lint.error_count
        )));
    }

    let mut dictionary = BTreeMap::new();
    let mut full_dictionary = BTreeMap::new();
    for entry in &pack.entries {
        full_dictionary.insert(entry.source.clone(), entry.target.clone());
        if entry.static_js {
            dictionary.insert(entry.source.clone(), entry.target.clone());
        }
    }

    // The standalone planner can receive already translated, unkeyed labels.
    // Only reverse a built-in translation when all matching sources agree.
    let opposite = match pack.locale {
        PackLocale::ZhCn => PackLocale::ZhTw,
        PackLocale::ZhTw | PackLocale::ZhHk => PackLocale::ZhCn,
    };
    if let Ok(previous) = i18n_pack::builtin_pack(TargetApp::Claude, opposite) {
        let mut aliases = BTreeMap::<String, Option<String>>::new();
        for old in previous.entries {
            if let Some(value) = full_dictionary.get(&old.source) {
                aliases
                    .entry(old.target)
                    .and_modify(|v| {
                        if v.as_ref() != Some(value) {
                            *v = None;
                        }
                    })
                    .or_insert_with(|| Some(value.clone()));
            }
        }
        for (label, value) in aliases {
            if let Some(value) = value {
                full_dictionary.entry(label).or_insert(value);
            }
        }
    }
    let (primary, secondary) = open()?;
    let (
        primary_spec,
        primary_stats,
        patched_primary_entries,
        secondary_out,
        analysis_degradations,
        conservative_export_protection,
    ) = plan_combined_asars(
        primary,
        secondary,
        sink,
        pack.locale,
        &dictionary,
        &full_dictionary,
        &pack.json_catalog,
    )?;

    let mut total_stats = primary_stats.clone();
    let (secondary_spec, secondary_stats, patched_secondary_entries) =
        if let Some((sec_spec, sec_stats, sec_entries)) = secondary_out {
            total_stats.add_assign(&sec_stats);
            (Some(sec_spec), Some(sec_stats), sec_entries)
        } else {
            (None, None, Vec::new())
        };

    if total_stats.replaced_count == 0 && total_stats.already_localized_count == 0 {
        return Err(ClaudeError::NoPatchTargetsFound);
    }

    let pack_sha256 = pack
        .fingerprint_sha256()
        .map_err(|e| ClaudeError::InvalidPack(e.to_string()))?;

    Ok(ClaudeDualAsarPatchPlan {
        primary_spec,
        secondary_spec,
        primary_stats,
        secondary_stats,
        total_stats,
        patched_primary_entries,
        patched_secondary_entries,
        analysis_degradations,
        conservative_export_protection,
        pack_version: pack.pack_version.clone(),
        pack_sha256,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use asar_core::fixture::AsarFixtureBuilder;
    use i18n_pack::{builtin_pack, PackLocale};

    fn traditional_pack() -> LocalizationPack {
        let packs = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../foundation/i18n-pack/packs");
        i18n_pack::load_verified_pack_from_dir(&packs, TargetApp::Claude, PackLocale::ZhTw)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn subscription_from_dual_archive_keeps_live_portal() {
        let mut app = AsarFixtureBuilder::new();
        let preload = crate::CLAUDE_MAIN_VIEW_PRELOAD;
        let source = "const x = contextBridge;";
        app.add_text(preload, source);
        let (primary, _) = app.build_bytes().unwrap();
        let mut ion = AsarFixtureBuilder::new();
        ion.add_text("index.html", "<html></html>");
        let (secondary, _) = ion.build_bytes().unwrap();
        let pack = i18n_pack::builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();
        let plan = build_claude_asar_patch_plan(&primary, Some(&secondary), &pack).unwrap();
        let data = plan.primary_spec.replacements[preload]
            .read_bytes()
            .unwrap();
        let planned = std::str::from_utf8(&data).unwrap();
        assert_eq!(planned.matches("CCA_CLAUDE_SUBSCRIPTION_BEGIN").count(), 1);
        let footer = format!(
            "\n{}\nexistingWidget();\n{}",
            crate::CCA_CLAUDE_PORTAL_BEGIN,
            crate::CCA_CLAUDE_PORTAL_END
        );
        // Replay the pinned widget as the second layer, as the production
        // driver does with an authenticated portal configuration.
        let merge =
            |translated: &str, live: &str| -> std::result::Result<String, crate::ClaudeError> {
                use crate::portal_patch::{render_preload, strip_claude_portal_from_preload};
                let clean = strip_claude_portal_from_preload(translated)?;
                let enabled = strip_claude_portal_from_preload(live)? != live;
                let overlay =
                    asar_core::AsarOverlay::new(asar_core::parse_asar_bytes(primary.clone())?)
                        .apply(plan.primary_spec.clone())?;
                assert_eq!(overlay.view().read_entry_utf8(preload)?, clean);
                let mut layer = asar_core::AsarPatchSpec::for_archive(overlay.view());
                layer.replace(
                    preload,
                    render_preload(&clean, enabled.then_some("existingWidget();")).into_bytes(),
                );
                Ok(overlay.apply(layer)?.view().read_entry_utf8(preload)?)
            };
        let live = format!("{source}{footer}");
        let result = merge(planned, &live).unwrap();
        assert_eq!(result, format!("{planned}{footer}"));
        assert_eq!(merge(&result, &result).unwrap(), result);
        assert_eq!(merge(&result, source).unwrap(), planned);
        assert!(merge(planned, &format!("{live}\nother();")).is_err());
    }

    #[test]
    fn shell_corrections_are_scoped_and_preserve_official_only_labels() {
        let mut fixture = AsarFixtureBuilder::new();
        fixture.add_text(
            "resources/i18n/en-US.json",
            r#"{"4duD3GQOwb":"Choose Data Folder","ZGBRnVVCUF":"Connect connector"}"#,
        );
        fixture.add_text(
            "resources/i18n/zh-Hant.json",
            r#"{"4duD3GQOwb":"選擇資料資料夾","ZGBRnVVCUF":"連接連接器","extra":"資料資料夾"}"#,
        );
        let (original, _) = fixture.build_bytes().unwrap();
        let pack = traditional_pack();
        let plan = build_claude_asar_patch_plan(&original, None, &pack).unwrap();
        for path in ["resources/i18n/en-US.json", "resources/i18n/zh-Hant.json"] {
            let bytes = plan.primary_spec.replacements[path].read_bytes().unwrap();
            let result: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(result["4duD3GQOwb"], "選擇資料目錄");
            assert_eq!(result["ZGBRnVVCUF"], "連線至連接器");
            if path.ends_with("zh-Hant.json") {
                assert_eq!(result["extra"], "資料資料夾");
            }
        }
        let patched = asar_core::patch_asar_with_spec(original, &plan.primary_spec).unwrap();
        let again = build_claude_asar_patch_plan(&patched.bytes, None, &pack).unwrap();
        assert!(again.primary_spec.is_empty());
    }

    #[test]
    fn hong_kong_shell_localizes_both_paths_and_is_idempotent() {
        if !PackLocale::ZhHk.is_bundled() {
            return;
        }
        let mut fixture = AsarFixtureBuilder::new();
        fixture.add_text(
            "resources/i18n/en-US.json",
            r#"{"site":"User {name}","network":"Network"}"#,
        );
        fixture.add_text(
            "resources/i18n/zh-Hant.json",
            r#"{"site":"使用者 {name}","network":"網路"}"#,
        );
        let (original, _) = fixture.build_bytes().unwrap();
        let pack = builtin_pack(TargetApp::Claude, PackLocale::ZhHk).unwrap();
        let plan = build_claude_asar_patch_plan(&original, None, &pack).unwrap();
        for path in ["resources/i18n/en-US.json", "resources/i18n/zh-Hant.json"] {
            let bytes = plan.primary_spec.replacements[path].read_bytes().unwrap();
            let result: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                result,
                serde_json::json!({"site":"用戶 {name}", "network":"網絡"})
            );
        }
        let patched = asar_core::patch_asar_with_spec(original, &plan.primary_spec).unwrap();
        let again = build_claude_asar_patch_plan(&patched.bytes, None, &pack).unwrap();
        assert!(again.primary_spec.is_empty());
    }

    #[test]
    fn claude_js_scanner_protects_icons_roles_keys_comparisons_and_translates_ui_labels() {
        let mut dict = BTreeMap::new();
        dict.insert("New Conversation".into(), "新建对话".into());
        dict.insert("Quit Claude".into(), "退出 Claude".into());
        dict.insert("Copy".into(), "复制".into()); // protected structural literal
        dict.insert("tokens".into(), "令牌".into()); // pure lowercase identifier

        let src = r#"
// New Conversation comment
/* Quit Claude block comment */
import x from "New Conversation";
const m = require("Quit Claude");
const re = /"New Conversation"/g;
if (a === "Quit Claude" || "New Conversation" !== b) { log("tokens"); }
const ui = [
  { icon: "New Conversation", primaryIcon: "Quit Claude", role: "Quit Claude", label: "New Conversation" },
  { type: "Quit Claude", glyph: "New Conversation", title: cond ? "New Conversation" : "Quit Claude" },
  { "New Conversation": "Copy", caption: "Quit Claude" },
];
const jsx = <Btn icon="New Conversation" title="New Conversation" />;
"#;

        let (stats, patched) = patch_claude_js_literals(src, &dict);
        // Expected genuine replacements:
        // 1. label: "New Conversation"
        // 2. cond ? "New Conversation"
        // 3. : "Quit Claude"
        // 4. caption: "Quit Claude"
        // 5. title="New Conversation"
        assert_eq!(stats.replaced_count, 5, "patched:\n{patched}");
        assert!(stats.skipped_trap_count >= 11, "stats: {stats:?}");
        assert!(patched.contains(r#"icon: "New Conversation""#));
        assert!(patched.contains(r#"primaryIcon: "Quit Claude""#));
        assert!(patched.contains(r#"role: "Quit Claude""#));
        assert!(patched.contains(r#"label: "新建对话""#));
        assert!(patched.contains(r#"title: cond ? "新建对话" : "退出 Claude""#));
        assert!(patched.contains(r#"{ "New Conversation": "Copy", caption: "退出 Claude" }"#));
        assert!(patched.contains(r#"<Btn icon="New Conversation" title="新建对话" />"#));
        assert!(patched.contains(r#"log("tokens")"#));
    }

    #[test]
    fn claude_js_scanner_preserves_computed_subscript_and_quoted_structural_keys_at_runtime() {
        let mut dict = BTreeMap::new();
        dict.insert("Quit Claude".into(), "退出 Claude".into());
        dict.insert("New Conversation".into(), "新建对话".into());

        let js = r#"
const items = { "Quit Claude": 7 };
const val = items["Quit Claude"];
const optVal = items?.["Quit Claude"];
const parenOptVal = items?.[("Quit Claude")];
const nestedParenVal = items?.[(("Quit Claude"))];
const mapFn = () => items;
const val2 = mapFn()["Quit Claude"];
const optVal2 = mapFn()?.["Quit Claude"];
const computedDef = { ["Quit Claude"]: 7 };
const parenComputedDef = { [("Quit Claude")]: 7 };
const computedLookup = computedDef["Quit Claude"];
const parenComputedLookup = parenComputedDef[("Quit Claude")];
const { ["Quit Claude"]: destructured } = items;
class MenuActions {
  ["Quit Claude"]() { return 7; }
}
class MenuFields {
  ["Quit Claude"] = 7;
}
class UninitField {
  ["Quit Claude"];
  static [("Quit Claude")];
}
class UninitAsiField {
  ["Quit Claude"]
  other = 1
}
const methodVal = new MenuActions()["Quit Claude"]();
const fieldVal = new MenuFields()["Quit Claude"];
const uninitOwnKey = Object.keys(new UninitField())[0];
const uninitStaticKey = Object.keys(UninitField)[0];
const uninitAsiKey = Object.keys(new UninitAsiField())[0];
const uninitInCheck = "Quit Claude" in new UninitField();
const parenInCheck = ("Quit Claude") in items;
let forHeaderInCheck = false;
for (let k = 0; k < 1 && "Quit Claude" in items; k++) { forHeaderInCheck = true; }
const hasOwnCheck = Object.hasOwn(items, "Quit Claude");
const hasOwnParenCheck = (Object.hasOwn)(items, "Quit Claude");
const hasOwnCommaParenCheck = (0, Object.hasOwn)(items, "Quit Claude");
const hasOwnApplyCheck = Object.hasOwn.apply(Object, [items, "Quit Claude"]);
const hasOwnApplyArrayOfCheck = Object.hasOwn.apply(Object, Array.of(items, "Quit Claude"));
const hasOwnApplyConcatCheck = Object.hasOwn.apply(Object, [items].concat("Quit Claude"));
const hasOwnApplySliceCheck = Object.hasOwn.apply(Object, [null, items, "Quit Claude"].slice(1));
const hasOwnApplyParenSliceCheck = Object.hasOwn.apply(Object, ([null, items, "Quit Claude"]).slice(1));
const hasOwnApplyDoubleParenSliceCheck = Object.hasOwn.apply(Object, (([null, items, "Quit Claude"])).slice(1));
const hasOwnApplyCommaSliceCheck = Object.hasOwn.apply(Object, (0, [null, items, "Quit Claude"]).slice(1));
const hasOwnApplyReverseCheck = Object.hasOwn.apply(Object, ["Quit Claude", items].reverse());
const hasOwnApplyFromMapCheck = Object.hasOwn.apply(Object, Array.from([items, null], (v, i) => (i ? "Quit Claude" : v)));
const hasOwnApplyArrayLikeCheck = Object.hasOwn.apply(Object, { 0: items, 1: "Quit Claude", length: 2 });
const hasOwnSpreadRegexCommaCheck = Object.hasOwn(...[/,/.test(",") ? items : {}], "Quit Claude");
const hasOwnSpreadRegexBracketCheck = Object.hasOwn(...[/]/.test("]") ? items : {}], "Quit Claude");
const hasOwnSpreadTemplateCommaCheck = Object.hasOwn(...[`${1, 2}` ? items : {}], "Quit Claude");
const hasOwnSpreadCommaParenCheck = Object.hasOwn(...([/,/], [items, "Quit Claude"]));
const hasOwnBindSplitCheck = Object.hasOwn.bind(Object, items)("Quit Claude");
const hasOwnBindDeferredCheck = Object.hasOwn.bind(Object)(items, "Quit Claude");
const hasOwnBindFullCheck = Object.hasOwn.bind(Object, items, "Quit Claude")();
const hasOwnBindApplyCheck = Object.hasOwn.bind(Object, items).apply(null, ["Quit Claude"]);
const hasOwnBindCallCheck = Object.hasOwn.bind(Object, items).call(null, "Quit Claude");
const hasOwnDoubleBindCheck = Object.hasOwn.bind(Object).bind(null, items)("Quit Claude");
const hasOwnReflectApplyBindCheck = Reflect.apply(Object.hasOwn.bind(Object, items), null, ["Quit Claude"]);
const hasOwnSpreadArrayOfCheck = Object.hasOwn(...Array.of(items, "Quit Claude"));
const hasOwnSpreadArrayLitCheck = Object.hasOwn(...[items, "Quit Claude"]);
const hasOwnCallSpreadCheck = Object.hasOwn.call(Object, ...Array.of(items, "Quit Claude"));
const hasOwnReflectApplyCheck = Reflect.apply(Object.hasOwn, Object, [items, "Quit Claude"]);
const hasOwnReflectApplyArrayOfCheck = Reflect.apply(Object.hasOwn, Object, Array.of(items, "Quit Claude"));
const hasOwnProtoApplyCheck = Object.prototype.hasOwnProperty.apply(items, ["Quit Claude"]);
const hasOwnOptCallCheck = Object.hasOwn?.(items, "Quit Claude");
const hasOwnNestedStringCheck = Object.hasOwn(items, String("Quit Claude"));
const hasOwnOptNestedStringCheck = Object.hasOwn?.(items, String("Quit Claude"));
const hasOwnBracketOptCheck = Object["hasOwn"]?.(items, String("Quit Claude"));
const hasOwnProtoCheck = Object.prototype.hasOwnProperty.call(items, "Quit Claude");
const hasOwnProtoOptCheck = Object.prototype.hasOwnProperty?.call?.(items, String("Quit Claude"));
const hasOwnMethodCheck = items.hasOwnProperty("Quit Claude");
const reflectHasCheck = Reflect.has(items, "Quit Claude");
const reflectOptNestedCheck = Reflect.has?.(items, String("Quit Claude"));
const reflectGetVal = Reflect.get(items, "Quit Claude");
const reflectGetApplyMenuLabel = Reflect.get.apply(Reflect, [{ label: "Quit Claude" }, "label"]);
const reflectApplyGetMenuLabel = Reflect.apply(Reflect.get, Reflect, [{ label: "Quit Claude" }, "label"]);
const reflectGetSpreadMenuLabel = Reflect.get(...[{ label: "Quit Claude" }, "label"]);
const reflectSetApplyHost = {};
Reflect.set.apply(Reflect, Array.of(reflectSetApplyHost, ({ label: "Quit Claude" }).label, { label: "Quit Claude" }));
const reflectSetApplyLabel = reflectSetApplyHost["Quit Claude"].label;
const reflectSetSpreadHost = {};
Reflect.set(...[reflectSetSpreadHost, ({ label: "Quit Claude" }).label], { label: "Quit Claude" });
const reflectSetSpreadLabel = reflectSetSpreadHost["Quit Claude"].label;
const reflectSetRegexSpreadHost = {};
Reflect.set(...[/,/.test(",") ? reflectSetRegexSpreadHost : {}], "Quit Claude", { label: "Quit Claude" });
const reflectSetRegexSpreadLabel = reflectSetRegexSpreadHost["Quit Claude"].label;
const reflectSetBindHost = {};
Reflect.set.bind(Reflect, reflectSetBindHost, "Quit Claude")({ label: "Quit Claude" });
const reflectSetBindLabel = reflectSetBindHost["Quit Claude"].label;
const getterMenuHost = {};
Object.defineProperty(getterMenuHost, "Quit Claude", {
  enumerable: true,
  get() { return { label: "Quit Claude" }; },
});
const getterMenuLabel = getterMenuHost["Quit Claude"].label;
const getterApplyHost = {};
Object.defineProperty.apply(Object, [
  getterApplyHost,
  "Quit Claude",
  {
    enumerable: true,
    get() { return { label: "Quit Claude" }; },
  },
]);
const getterApplyMenuLabel = getterApplyHost["Quit Claude"].label;
const defineApplyArrayOfHost = {};
Object.defineProperty.apply(
  Object,
  Array.of(defineApplyArrayOfHost, ({ label: "Quit Claude" }).label, {
    enumerable: true,
    get() { return { label: "Quit Claude" }; },
  }),
);
const defineApplyArrayOfLabel = defineApplyArrayOfHost["Quit Claude"].label;
const flag = true;
const condLookupVal = items[flag ? "Quit Claude" : "Other"];
const condOptLookupVal = items?.[flag ? ("Quit Claude") : "Other"];
const nestedCallLookupVal = items[String("Quit Claude")];
const objLiteralSubscriptVal = items[({ label: "Quit Claude" }).label];
const condComputedDef = { [flag ? "Quit Claude" : "Other"]: 7 };
const condComputedVal = condComputedDef["Quit Claude"];
const classExprStaticVal = (class { static ["Quit Claude"] = 17 })["Quit Claude"];
const quotedObjMethodHost = { "Quit Claude"() { return { n: 17, label: "Quit Claude" }; } };
const quotedObjMethodRes = quotedObjMethodHost["Quit Claude"]();
const quotedObjMethodVal = quotedObjMethodRes.n;
const quotedObjMethodLabel = quotedObjMethodRes.label;
const quotedObjGetterHost = { get "Quit Claude"() { return { n: 17, label: "New Conversation" }; } };
const quotedObjGetterVal = quotedObjGetterHost["Quit Claude"].n;
const quotedObjGetterLabel = quotedObjGetterHost["Quit Claude"].label;
const localKey = "Quit Claude";
const localKeyObjVal = items[localKey];
const localKeyClassVal = (class { static ["Quit Claude"] = 17 })[localKey];
const tryKeyHasOwn = Object.hasOwn(items, (() => { try { return "Quit Claude"; } catch { return ""; } })());
const switchKeyHasOwn = Object.hasOwn(items, (() => { switch (flag) { case true: return "Quit Claude"; default: return ""; } })());
const tryLabelKeyHasOwn = Object.hasOwn(items, (() => { try { return ({ label: "Quit Claude" }).label; } catch { return ""; } })());
const switchLabelKeyHasOwn = Object.hasOwn(items, (() => { switch (flag) { case true: return ({ label: "Quit Claude" }).label; default: return ""; } })());
const unknownRoleVar = "Quit Claude";
const uiTernary = { label: flag ? "Quit Claude" : "New Conversation" }.label;
const uiButtons = { buttons: [flag ? "Quit Claude" : "New Conversation"] }.buttons;
const uiWrappedString = { label: String("Quit Claude") }.label;
const React = { createElement: (_t, props, child) => ({ title: props.title, role: props.role, child }) };
const uiCreatedEl = React.createElement("button", { title: "New Conversation", role: "Quit Claude" }, "Quit Claude");
const obj = { "role": "Quit Claude", "icon": "New Conversation", "label": "Quit Claude" };
obj["icon"] = "New Conversation";
obj["title"] = "New Conversation";
const cfgFlow = { label: "Quit Claude" };
const cfgFlowKey = cfgFlow.label;
const cfgFlowLookup = ({ "Quit Claude": 17 })[cfgFlowKey];
const cfgFlowHasOwn = Object.hasOwn({ "Quit Claude": 17 }, cfgFlowKey);
const cfgDestruct = { label: "Quit Claude" };
const { label: cfgDestructKey } = cfgDestruct;
const cfgDestructLookup = ({ "Quit Claude": 17 })[cfgDestructKey];
const cfgHelper = { label: "Quit Claude" };
function extractLabelKey(o) { return o?.label; }
const cfgHelperHasOwn = Object.hasOwn({ "Quit Claude": 17 }, extractLabelKey(cfgHelper));
const cfgSpread = { ...{ label: "Quit Claude" } };
const cfgSpreadLookup = ({ "Quit Claude": 17 })[cfgSpread.label];
const cfgNested = { inner: { label: "Quit Claude" } };
const cfgNestedLookup = ({ "Quit Claude": 17 })[cfgNested.inner.label];
const cfgMap = new Map([[cfgFlow.label, 17]]);
const cfgMapVal = cfgMap.get("Quit Claude");
const rows = [];
const rowCfg = { label: "Quit Claude" };
rows.push(rowCfg);
const rowsPushLookup = ({ "Quit Claude": 17 })[rows[0].label];
const rowsPushHasOwn = Object.hasOwn({ "Quit Claude": 17 }, rows[0].label);
const storeMap = new Map();
const mapCfg = { label: "Quit Claude" };
storeMap.set("main", mapCfg);
const mapGetLookup = ({ "Quit Claude": 17 })[storeMap.get("main").label];
const mapGetHasOwn = Object.hasOwn({ "Quit Claude": 17 }, storeMap.get("main").label);
const mapCtor = new Map([["main", { label: "Quit Claude" }]]);
const mapCtorLookup = ({ "Quit Claude": 17 })[mapCtor.get("main").label];
const customGetCfg = { label: "Quit Claude" };
const customGetBox = { get() { return customGetCfg; } };
const customGetLookup = ({ "Quit Claude": 17 })[customGetBox.get().label];
const customGetHasOwn = Object.hasOwn({ "Quit Claude": 17 }, customGetBox.get().label);
const customThisBox = { inner: { label: "Quit Claude" }, get() { return this.inner; } };
const customThisLookup = ({ "Quit Claude": 17 })[customThisBox.get().label];
const bigRows = [];
bigRows.push({ label: "Row 0" }); bigRows.push({ label: "Row 1" }); bigRows.push({ label: "Row 2" }); bigRows.push({ label: "Row 3" });
bigRows.push({ label: "Row 4" }); bigRows.push({ label: "Row 5" }); bigRows.push({ label: "Row 6" }); bigRows.push({ label: "Row 7" });
bigRows.push({ label: "Row 8" }); bigRows.push({ label: "Row 9" }); bigRows.push({ label: "Row 10" }); bigRows.push({ label: "Row 11" });
bigRows.push({ label: "Row 12" }); bigRows.push({ label: "Row 13" }); bigRows.push({ label: "Row 14" }); bigRows.push({ label: "Row 15" });
bigRows.push({ label: "Row 16" }); bigRows.push({ label: "Row 17" }); bigRows.push({ label: "Row 18" }); bigRows.push({ label: "Row 19" });
bigRows.push({ label: "Row 20" }); bigRows.push({ label: "Row 21" }); bigRows.push({ label: "Row 22" }); bigRows.push({ label: "Row 23" });
bigRows.push({ label: "Row 24" }); bigRows.push({ label: "Row 25" }); bigRows.push({ label: "Row 26" }); bigRows.push({ label: "Row 27" });
bigRows.push({ label: "Row 28" }); bigRows.push({ label: "Row 29" }); bigRows.push({ label: "Row 30" }); bigRows.push({ label: "Row 31" });
bigRows.push({ label: "Row 32" }); bigRows.push({ label: "Row 33" }); bigRows.push({ label: "Row 34" }); bigRows.push({ label: "Row 35" });
bigRows.push({ label: "Row 36" }); bigRows.push({ label: "Row 37" }); bigRows.push({ label: "Row 38" }); bigRows.push({ label: "Quit Claude" });
const bigRowsLookup = ({ "Quit Claude": 17 })[bigRows[39].label];
const bigRowsHasOwn = Object.hasOwn({ "Quit Claude": 17 }, bigRows[39].label);
const rows32 = [];
rows32.push({ label: "R0" }); rows32.push({ label: "R1" }); rows32.push({ label: "R2" }); rows32.push({ label: "R3" });
rows32.push({ label: "R4" }); rows32.push({ label: "R5" }); rows32.push({ label: "R6" }); rows32.push({ label: "R7" });
rows32.push({ label: "R8" }); rows32.push({ label: "R9" }); rows32.push({ label: "R10" }); rows32.push({ label: "R11" });
rows32.push({ label: "R12" }); rows32.push({ label: "R13" }); rows32.push({ label: "R14" }); rows32.push({ label: "R15" });
rows32.push({ label: "R16" }); rows32.push({ label: "R17" }); rows32.push({ label: "R18" }); rows32.push({ label: "R19" });
rows32.push({ label: "R20" }); rows32.push({ label: "R21" }); rows32.push({ label: "R22" }); rows32.push({ label: "R23" });
rows32.push({ label: "R24" }); rows32.push({ label: "R25" }); rows32.push({ label: "R26" }); rows32.push({ label: "R27" });
rows32.push({ label: "R28" }); rows32.push({ label: "R29" }); rows32.push({ label: "R30" }); rows32.push({ label: "Quit Claude" });
const rows32Lookup = ({ "Quit Claude": 17 })[rows32[31].label];
const rows32HasOwn = Object.hasOwn({ "Quit Claude": 17 }, rows32[31].label);
const protoGetCfg = { label: "Quit Claude" };
const protoGetBox = { __proto__: { get() { return protoGetCfg.label; } } };
const protoGetLookup = ({ "Quit Claude": 17 })[protoGetBox.get()];
const protoGetHasOwn = Object.hasOwn({ "Quit Claude": 17 }, protoGetBox.get());
const proxyGetCfg = { label: "Quit Claude" };
const proxyGetBox = new Proxy({ get() { return proxyGetCfg.label; } }, {});
const proxyGetLookup = ({ "Quit Claude": 17 })[proxyGetBox.get()];
const proxyGetHasOwn = Object.hasOwn({ "Quit Claude": 17 }, proxyGetBox.get());
const protoDescSingleCfg = { label: "Quit Claude" };
const protoDescSingleBox = { __proto__: { get() { return Object.getOwnPropertyDescriptor(protoDescSingleCfg, "label").value; } } };
const protoDescSingleLookup = ({ "Quit Claude": 17 })[protoDescSingleBox.get()];
const protoDescSingleHasOwn = Object.hasOwn({ "Quit Claude": 17 }, protoDescSingleBox.get());
const protoDescPluralCfg = { label: "Quit Claude" };
const protoDescPluralBox = { __proto__: { get() { return Object.getOwnPropertyDescriptors(protoDescPluralCfg).label.value; } } };
const protoDescPluralLookup = ({ "Quit Claude": 17 })[protoDescPluralBox.get()];
const protoDescPluralHasOwn = Object.hasOwn({ "Quit Claude": 17 }, protoDescPluralBox.get());
const proxyDescSingleCfg = { label: "Quit Claude" };
const proxyDescSingleBox = new Proxy({ get() { return Object.getOwnPropertyDescriptor(proxyDescSingleCfg, "label").value; } }, {});
const proxyDescSingleLookup = ({ "Quit Claude": 17 })[proxyDescSingleBox.get()];
const proxyDescSingleHasOwn = Object.hasOwn({ "Quit Claude": 17 }, proxyDescSingleBox.get());
const proxyDescPluralCfg = { label: "Quit Claude" };
const proxyDescPluralBox = new Proxy({ get() { return Object.getOwnPropertyDescriptors(proxyDescPluralCfg).label.value; } }, {});
const proxyDescPluralLookup = ({ "Quit Claude": 17 })[proxyDescPluralBox.get()];
const proxyDescPluralHasOwn = Object.hasOwn({ "Quit Claude": 17 }, proxyDescPluralBox.get());
const protoDescSpreadCfg = { label: "Quit Claude" };
const protoDescSpreadBox = { __proto__: { get() { return Object.getOwnPropertyDescriptors(...[protoDescSpreadCfg]).label.value; } } };
const protoDescSpreadLookup = ({ "Quit Claude": 17 })[protoDescSpreadBox.get()];
const protoDescSpreadHasOwn = Object.hasOwn({ "Quit Claude": 17 }, protoDescSpreadBox.get());
const proxyDescSpreadCfg = { label: "Quit Claude" };
const proxyDescSpreadBox = new Proxy({ get() { return Object.getOwnPropertyDescriptors(...[proxyDescSpreadCfg]).label.value; } }, {});
const proxyDescSpreadLookup = ({ "Quit Claude": 17 })[proxyDescSpreadBox.get()];
const proxyDescSpreadHasOwn = Object.hasOwn({ "Quit Claude": 17 }, proxyDescSpreadBox.get());
const protoCreateDescCfg = { label: "Quit Claude" };
const protoCreateDescBox = { __proto__: { get() { return Object.create(null, Object.getOwnPropertyDescriptors(protoCreateDescCfg)).label; } } };
const protoCreateDescLookup = ({ "Quit Claude": 17 })[protoCreateDescBox.get()];
const protoCreateDescHasOwn = Object.hasOwn({ "Quit Claude": 17 }, protoCreateDescBox.get());
const proxyCreateDescCfg = { label: "Quit Claude" };
const proxyCreateDescBox = new Proxy({ get() { return Object.create(null, Object.getOwnPropertyDescriptors(proxyCreateDescCfg)).label; } }, {});
const proxyCreateDescLookup = ({ "Quit Claude": 17 })[proxyCreateDescBox.get()];
const proxyCreateDescHasOwn = Object.hasOwn({ "Quit Claude": 17 }, proxyCreateDescBox.get());
const protoCreateGetterCfg = { label: "Quit Claude" };
const protoCreateGetterBox = { __proto__: { get() { return Object.create(protoCreateGetterCfg, { action: { get() { return this.label; } } }).action; } } };
const protoCreateGetterLookup = ({ "Quit Claude": 17 })[protoCreateGetterBox.get()];
const protoCreateGetterHasOwn = Object.hasOwn({ "Quit Claude": 17 }, protoCreateGetterBox.get());
const proxyCreateGetterCfg = { label: "Quit Claude" };
const proxyCreateGetterBox = new Proxy({ get() { return Object.create(proxyCreateGetterCfg, { action: { get() { return this.label; } } }).action; } }, {});
const proxyCreateGetterLookup = ({ "Quit Claude": 17 })[proxyCreateGetterBox.get()];
const proxyCreateGetterHasOwn = Object.hasOwn({ "Quit Claude": 17 }, proxyCreateGetterBox.get());
const claudeAccessorSrc = { get action() { return this.label; } };
const protoCopiedGetterCfg = { label: "Quit Claude" };
const protoCopiedGetterBox = { __proto__: { get() { return Object.create(protoCopiedGetterCfg, Object.getOwnPropertyDescriptors(claudeAccessorSrc)).action; } } };
const protoCopiedGetterLookup = ({ "Quit Claude": 17 })[protoCopiedGetterBox.get()];
const protoCopiedGetterHasOwn = Object.hasOwn({ "Quit Claude": 17 }, protoCopiedGetterBox.get());
const proxyCopiedGetterCfg = { label: "Quit Claude" };
const proxyCopiedGetterBox = new Proxy({ get() { return Object.create(proxyCopiedGetterCfg, Object.getOwnPropertyDescriptors(claudeAccessorSrc)).action; } }, {});
const proxyCopiedGetterLookup = ({ "Quit Claude": 17 })[proxyCopiedGetterBox.get()];
const proxyCopiedGetterHasOwn = Object.hasOwn({ "Quit Claude": 17 }, proxyCopiedGetterBox.get());
const describeOwn = Object.getOwnPropertyDescriptors;
const aliasDescribeCfg = { label: "Quit Claude" };
const aliasDescribeBox = new Proxy({ get() { return describeOwn(...[aliasDescribeCfg]).label.value; } }, {});
const aliasDescribeLookup = ({ "Quit Claude": 17 })[aliasDescribeBox.get()];
const aliasDescribeHasOwn = Object.hasOwn({ "Quit Claude": 17 }, aliasDescribeBox.get());
let rebindDescribe = Object.getOwnPropertyDescriptors;
const rebindDescribeCfg = { label: "Quit Claude" };
function readReboundDescribe() { return rebindDescribe(rebindDescribeCfg); }
rebindDescribe = (o) => o.label;
const rebindDescribeLookup = ({ "Quit Claude": 17 })[readReboundDescribe()];
const rebindDescribeHasOwn = Object.hasOwn({ "Quit Claude": 17 }, readReboundDescribe());
const protoCallSpreadCfg = { label: "Quit Claude" };
const protoCallSpreadArgs = [null, protoCallSpreadCfg];
const protoCallSpreadBox = { __proto__: { get() { return describeOwn.call(...protoCallSpreadArgs).label.value; } } };
const protoCallSpreadLookup = ({ "Quit Claude": 17 })[protoCallSpreadBox.get()];
const protoCallSpreadHasOwn = Object.hasOwn({ "Quit Claude": 17 }, protoCallSpreadBox.get());
const proxyCallSpreadCfg = { label: "Quit Claude" };
const proxyCallSpreadArgs = [null, proxyCallSpreadCfg];
const proxyCallSpreadBox = new Proxy({ get() { return describeOwn.call(...proxyCallSpreadArgs).label.value; } }, {});
const proxyCallSpreadLookup = ({ "Quit Claude": 17 })[proxyCallSpreadBox.get()];
const proxyCallSpreadHasOwn = Object.hasOwn({ "Quit Claude": 17 }, proxyCallSpreadBox.get());
let sepDescribe;
sepDescribe = Object.getOwnPropertyDescriptors;
const sepDescribeCfg = { label: "Quit Claude" };
const sepDescribeBox = new Proxy({ get() { return sepDescribe(...[sepDescribeCfg]).label.value; } }, {});
const sepDescribeLookup = ({ "Quit Claude": 17 })[sepDescribeBox.get()];
const sepDescribeHasOwn = Object.hasOwn({ "Quit Claude": 17 }, sepDescribeBox.get());
function forwardDescribeArgs() { return describeOwn.call(...arguments).label.value; }
const argsForwardProtoCfg = { label: "Quit Claude" };
const argsForwardProtoBox = { __proto__: { get() { return forwardDescribeArgs(null, argsForwardProtoCfg); } } };
const argsForwardProtoLookup = ({ "Quit Claude": 17 })[argsForwardProtoBox.get()];
const argsForwardProtoHasOwn = Object.hasOwn({ "Quit Claude": 17 }, argsForwardProtoBox.get());
const argsForwardProxyCfg = { label: "Quit Claude" };
const argsForwardProxyBox = new Proxy({ get() { return forwardDescribeArgs(null, argsForwardProxyCfg); } }, {});
const argsForwardProxyLookup = ({ "Quit Claude": 17 })[argsForwardProxyBox.get()];
const argsForwardProxyHasOwn = Object.hasOwn({ "Quit Claude": 17 }, argsForwardProxyBox.get());
const callDescribeBound = Function.prototype.call.bind(Object.getOwnPropertyDescriptors);
const boundCallDescribeProtoCfg = { label: "Quit Claude" };
const boundCallDescribeProtoBox = { __proto__: { get() { return callDescribeBound(null, boundCallDescribeProtoCfg).label.value; } } };
const boundCallDescribeProtoLookup = ({ "Quit Claude": 17 })[boundCallDescribeProtoBox.get()];
const boundCallDescribeProtoHasOwn = Object.hasOwn({ "Quit Claude": 17 }, boundCallDescribeProtoBox.get());
const boundCallDescribeProxyCfg = { label: "Quit Claude" };
const boundCallDescribeProxyBox = new Proxy({ get() { return callDescribeBound(null, boundCallDescribeProxyCfg).label.value; } }, {});
const boundCallDescribeProxyLookup = ({ "Quit Claude": 17 })[boundCallDescribeProxyBox.get()];
const boundCallDescribeProxyHasOwn = Object.hasOwn({ "Quit Claude": 17 }, boundCallDescribeProxyBox.get());
console.log(JSON.stringify({
  val, optVal, parenOptVal, nestedParenVal, val2, optVal2,
  computedLookup, parenComputedLookup, destructured, methodVal, fieldVal,
  uninitOwnKey, uninitStaticKey, uninitAsiKey, uninitInCheck, parenInCheck, forHeaderInCheck,
  hasOwnCheck, hasOwnParenCheck, hasOwnCommaParenCheck, hasOwnApplyCheck,
  hasOwnApplyArrayOfCheck, hasOwnApplyConcatCheck, hasOwnApplySliceCheck,
  hasOwnApplyParenSliceCheck, hasOwnApplyDoubleParenSliceCheck, hasOwnApplyCommaSliceCheck,
  hasOwnApplyReverseCheck, hasOwnApplyFromMapCheck, hasOwnApplyArrayLikeCheck,
  hasOwnSpreadRegexCommaCheck, hasOwnSpreadRegexBracketCheck, hasOwnSpreadTemplateCommaCheck,
  hasOwnSpreadCommaParenCheck, hasOwnBindSplitCheck, hasOwnBindDeferredCheck, hasOwnBindFullCheck,
  hasOwnBindApplyCheck, hasOwnBindCallCheck, hasOwnDoubleBindCheck, hasOwnReflectApplyBindCheck,
  hasOwnSpreadArrayOfCheck, hasOwnSpreadArrayLitCheck, hasOwnCallSpreadCheck,
  hasOwnReflectApplyCheck, hasOwnReflectApplyArrayOfCheck, hasOwnProtoApplyCheck,
  hasOwnOptCallCheck, hasOwnNestedStringCheck, hasOwnOptNestedStringCheck,
  hasOwnBracketOptCheck, hasOwnProtoCheck, hasOwnProtoOptCheck, hasOwnMethodCheck,
  reflectHasCheck, reflectOptNestedCheck, reflectGetVal,
  reflectGetApplyMenuLabel, reflectApplyGetMenuLabel, reflectGetSpreadMenuLabel,
  reflectSetApplyLabel, reflectSetSpreadLabel, reflectSetRegexSpreadLabel, reflectSetBindLabel,
  getterMenuLabel, getterApplyMenuLabel, defineApplyArrayOfLabel,
  condLookupVal, condOptLookupVal, nestedCallLookupVal,
  objLiteralSubscriptVal, condComputedVal,
  classExprStaticVal, quotedObjMethodVal, quotedObjMethodLabel, quotedObjGetterVal, quotedObjGetterLabel,
  localKeyObjVal, localKeyClassVal, tryKeyHasOwn, switchKeyHasOwn, tryLabelKeyHasOwn, switchLabelKeyHasOwn,
  cfgFlowLookup, cfgFlowHasOwn, cfgDestructLookup, cfgHelperHasOwn, cfgSpreadLookup, cfgNestedLookup, cfgMapVal,
  rowsPushLookup, rowsPushHasOwn, mapGetLookup, mapGetHasOwn, mapCtorLookup,
  customGetLookup, customGetHasOwn, customThisLookup, bigRowsLookup, bigRowsHasOwn,
  rows32Lookup, rows32HasOwn, protoGetLookup, protoGetHasOwn, proxyGetLookup, proxyGetHasOwn,
  protoDescSingleLookup, protoDescSingleHasOwn, protoDescPluralLookup, protoDescPluralHasOwn,
  proxyDescSingleLookup, proxyDescSingleHasOwn, proxyDescPluralLookup, proxyDescPluralHasOwn,
  protoDescSpreadLookup, protoDescSpreadHasOwn, proxyDescSpreadLookup, proxyDescSpreadHasOwn,
  protoCreateDescLookup, protoCreateDescHasOwn, proxyCreateDescLookup, proxyCreateDescHasOwn,
  protoCreateGetterLookup, protoCreateGetterHasOwn, proxyCreateGetterLookup, proxyCreateGetterHasOwn,
  protoCopiedGetterLookup, protoCopiedGetterHasOwn, proxyCopiedGetterLookup, proxyCopiedGetterHasOwn,
  aliasDescribeLookup, aliasDescribeHasOwn,
  rebindDescribeLookup, rebindDescribeHasOwn,
  protoCallSpreadLookup, protoCallSpreadHasOwn,
  proxyCallSpreadLookup, proxyCallSpreadHasOwn,
  sepDescribeLookup, sepDescribeHasOwn,
  argsForwardProtoLookup, argsForwardProtoHasOwn,
  argsForwardProxyLookup, argsForwardProxyHasOwn,
  boundCallDescribeProtoLookup, boundCallDescribeProtoHasOwn,
  boundCallDescribeProxyLookup, boundCallDescribeProxyHasOwn,
  unknownRoleVar,
  uiTernary, firstButton: uiButtons[0], uiWrappedString,
  uiCreatedTitle: uiCreatedEl.title, uiCreatedRole: uiCreatedEl.role, uiCreatedChild: uiCreatedEl.child,
  role: obj.role, icon: obj.icon, label: obj.label, assignedTitle: obj.title,
}));
"#;
        let (stats, patched) = patch_claude_js_literals(js, &dict);
        assert_eq!(stats.replaced_count, 21, "patched:\n{patched}");
        assert!(patched
            .contains(r#"Object.hasOwn.apply(Object, ([null, items, "Quit Claude"]).slice(1))"#));
        assert!(patched
            .contains(r#"Object.hasOwn.apply(Object, (([null, items, "Quit Claude"])).slice(1))"#));
        assert!(
            patched.contains(r#"Object.hasOwn(...[/,/.test(",") ? items : {}], "Quit Claude")"#)
        );
        assert!(
            patched.contains(r#"Object.hasOwn(...[/]/.test("]") ? items : {}], "Quit Claude")"#)
        );
        assert!(patched.contains(r#"Object.hasOwn(...[`${1, 2}` ? items : {}], "Quit Claude")"#));
        assert!(patched.contains(r#"Object.hasOwn(...([/,/], [items, "Quit Claude"]))"#));
        assert!(patched.contains(r#"Object.hasOwn.bind(Object, items)("Quit Claude")"#));
        assert!(patched.contains(
            r#"Reflect.set(...[/,/.test(",") ? reflectSetRegexSpreadHost : {}], "Quit Claude", { label: "退出 Claude" })"#
        ));
        assert!(patched.contains(
            r#"Reflect.set.bind(Reflect, reflectSetBindHost, "Quit Claude")({ label: "退出 Claude" })"#
        ));

        let run_node = |code: &str| -> serde_json::Value {
            let out = std::process::Command::new("node")
                .args(["-e", code])
                .output()
                .expect("node executable must be available for Claude JS runtime test");
            assert!(
                out.status.success(),
                "Node runtime execution failed:\nstderr={}\ncode:\n{code}",
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_slice(&out.stdout).expect("parse JSON output from node")
        };
        let before = run_node(js);
        let after = run_node(&patched);
        for key in [
            "val",
            "optVal",
            "parenOptVal",
            "nestedParenVal",
            "val2",
            "optVal2",
            "computedLookup",
            "parenComputedLookup",
            "destructured",
            "methodVal",
            "fieldVal",
            "reflectGetVal",
            "condLookupVal",
            "condOptLookupVal",
            "nestedCallLookupVal",
            "objLiteralSubscriptVal",
            "condComputedVal",
        ] {
            assert_eq!(before[key], 7, "unpatched {key} should be 7");
            assert_eq!(
                after[key], 7,
                "patched {key} changed runtime result! before={before}, after={after}"
            );
        }
        for prop_key in ["uninitOwnKey", "uninitStaticKey", "uninitAsiKey"] {
            assert_eq!(before[prop_key], "Quit Claude");
            assert_eq!(
                after[prop_key], "Quit Claude",
                "patched {prop_key} broke uninitialized computed class field! before={before}, after={after}"
            );
        }
        for bool_key in [
            "uninitInCheck",
            "parenInCheck",
            "forHeaderInCheck",
            "hasOwnCheck",
            "hasOwnParenCheck",
            "hasOwnCommaParenCheck",
            "hasOwnApplyCheck",
            "hasOwnApplyArrayOfCheck",
            "hasOwnApplyConcatCheck",
            "hasOwnApplySliceCheck",
            "hasOwnApplyParenSliceCheck",
            "hasOwnApplyDoubleParenSliceCheck",
            "hasOwnApplyCommaSliceCheck",
            "hasOwnApplyReverseCheck",
            "hasOwnApplyFromMapCheck",
            "hasOwnApplyArrayLikeCheck",
            "hasOwnSpreadRegexCommaCheck",
            "hasOwnSpreadRegexBracketCheck",
            "hasOwnSpreadTemplateCommaCheck",
            "hasOwnSpreadCommaParenCheck",
            "hasOwnBindSplitCheck",
            "hasOwnBindDeferredCheck",
            "hasOwnBindFullCheck",
            "hasOwnBindApplyCheck",
            "hasOwnBindCallCheck",
            "hasOwnDoubleBindCheck",
            "hasOwnReflectApplyBindCheck",
            "hasOwnSpreadArrayOfCheck",
            "hasOwnSpreadArrayLitCheck",
            "hasOwnCallSpreadCheck",
            "hasOwnReflectApplyCheck",
            "hasOwnReflectApplyArrayOfCheck",
            "hasOwnProtoApplyCheck",
            "hasOwnOptCallCheck",
            "hasOwnNestedStringCheck",
            "hasOwnOptNestedStringCheck",
            "hasOwnBracketOptCheck",
            "hasOwnProtoCheck",
            "hasOwnProtoOptCheck",
            "hasOwnMethodCheck",
            "reflectHasCheck",
            "reflectOptNestedCheck",
        ] {
            assert_eq!(before[bool_key], true);
            assert_eq!(
                after[bool_key], true,
                "patched {bool_key} broke runtime property existence check! before={before}, after={after}"
            );
        }
        assert_eq!(before["classExprStaticVal"], 17);
        assert_eq!(after["classExprStaticVal"], 17);
        assert_eq!(before["quotedObjMethodVal"], 17);
        assert_eq!(after["quotedObjMethodVal"], 17);
        assert_eq!(after["quotedObjMethodLabel"], "退出 Claude");
        assert_eq!(before["quotedObjGetterVal"], 17);
        assert_eq!(after["quotedObjGetterVal"], 17);
        assert_eq!(after["quotedObjGetterLabel"], "新建对话");
        assert_eq!(after["reflectGetApplyMenuLabel"], "退出 Claude");
        assert_eq!(after["reflectApplyGetMenuLabel"], "退出 Claude");
        assert_eq!(after["reflectGetSpreadMenuLabel"], "退出 Claude");
        assert_eq!(after["reflectSetApplyLabel"], "退出 Claude");
        assert_eq!(after["reflectSetSpreadLabel"], "退出 Claude");
        assert_eq!(after["reflectSetRegexSpreadLabel"], "退出 Claude");
        assert_eq!(after["reflectSetBindLabel"], "退出 Claude");
        assert_eq!(after["getterMenuLabel"], "退出 Claude");
        assert_eq!(after["getterApplyMenuLabel"], "退出 Claude");
        assert_eq!(after["defineApplyArrayOfLabel"], "退出 Claude");
        assert_eq!(before["localKeyObjVal"], 7);
        assert_eq!(after["localKeyObjVal"], 7);
        assert_eq!(before["localKeyClassVal"], 17);
        assert_eq!(after["localKeyClassVal"], 17);
        assert_eq!(after["tryKeyHasOwn"], true);
        assert_eq!(after["switchKeyHasOwn"], true);
        assert_eq!(after["tryLabelKeyHasOwn"], true);
        assert_eq!(after["switchLabelKeyHasOwn"], true);
        assert_eq!(before["cfgFlowLookup"], 17);
        assert_eq!(after["cfgFlowLookup"], 17);
        assert_eq!(after["cfgFlowHasOwn"], true);
        assert_eq!(before["cfgDestructLookup"], 17);
        assert_eq!(after["cfgDestructLookup"], 17);
        assert_eq!(after["cfgHelperHasOwn"], true);
        assert_eq!(before["cfgSpreadLookup"], 17);
        assert_eq!(after["cfgSpreadLookup"], 17);
        assert_eq!(before["cfgNestedLookup"], 17);
        assert_eq!(after["cfgNestedLookup"], 17);
        assert_eq!(before["cfgMapVal"], 17);
        assert_eq!(after["cfgMapVal"], 17);
        assert_eq!(before["rowsPushLookup"], 17);
        assert_eq!(after["rowsPushLookup"], 17);
        assert_eq!(after["rowsPushHasOwn"], true);
        assert_eq!(before["mapGetLookup"], 17);
        assert_eq!(after["mapGetLookup"], 17);
        assert_eq!(after["mapGetHasOwn"], true);
        assert_eq!(before["mapCtorLookup"], 17);
        assert_eq!(after["mapCtorLookup"], 17);
        assert_eq!(before["customGetLookup"], 17);
        assert_eq!(after["customGetLookup"], 17);
        assert_eq!(after["customGetHasOwn"], true);
        assert_eq!(before["customThisLookup"], 17);
        assert_eq!(after["customThisLookup"], 17);
        assert_eq!(before["bigRowsLookup"], 17);
        assert_eq!(after["bigRowsLookup"], 17);
        assert_eq!(after["bigRowsHasOwn"], true);
        assert_eq!(before["rows32Lookup"], 17);
        assert_eq!(after["rows32Lookup"], 17);
        assert_eq!(after["rows32HasOwn"], true);
        assert_eq!(before["protoGetLookup"], 17);
        assert_eq!(after["protoGetLookup"], 17);
        assert_eq!(after["protoGetHasOwn"], true);
        assert_eq!(before["proxyGetLookup"], 17);
        assert_eq!(after["proxyGetLookup"], 17);
        assert_eq!(after["proxyGetHasOwn"], true);
        assert_eq!(before["protoDescSingleLookup"], 17);
        assert_eq!(after["protoDescSingleLookup"], 17);
        assert_eq!(after["protoDescSingleHasOwn"], true);
        assert_eq!(before["protoDescPluralLookup"], 17);
        assert_eq!(after["protoDescPluralLookup"], 17);
        assert_eq!(after["protoDescPluralHasOwn"], true);
        assert_eq!(before["proxyDescSingleLookup"], 17);
        assert_eq!(after["proxyDescSingleLookup"], 17);
        assert_eq!(after["proxyDescSingleHasOwn"], true);
        assert_eq!(before["proxyDescPluralLookup"], 17);
        assert_eq!(after["proxyDescPluralLookup"], 17);
        assert_eq!(after["proxyDescPluralHasOwn"], true);
        assert_eq!(before["protoDescSpreadLookup"], 17);
        assert_eq!(after["protoDescSpreadLookup"], 17);
        assert_eq!(after["protoDescSpreadHasOwn"], true);
        assert_eq!(before["proxyDescSpreadLookup"], 17);
        assert_eq!(after["proxyDescSpreadLookup"], 17);
        assert_eq!(after["proxyDescSpreadHasOwn"], true);
        assert_eq!(before["protoCreateDescLookup"], 17);
        assert_eq!(after["protoCreateDescLookup"], 17);
        assert_eq!(after["protoCreateDescHasOwn"], true);
        assert_eq!(before["proxyCreateDescLookup"], 17);
        assert_eq!(after["proxyCreateDescLookup"], 17);
        assert_eq!(after["proxyCreateDescHasOwn"], true);
        assert_eq!(before["protoCreateGetterLookup"], 17);
        assert_eq!(after["protoCreateGetterLookup"], 17);
        assert_eq!(after["protoCreateGetterHasOwn"], true);
        assert_eq!(before["proxyCreateGetterLookup"], 17);
        assert_eq!(after["proxyCreateGetterLookup"], 17);
        assert_eq!(after["proxyCreateGetterHasOwn"], true);
        assert_eq!(before["protoCopiedGetterLookup"], 17);
        assert_eq!(after["protoCopiedGetterLookup"], 17);
        assert_eq!(after["protoCopiedGetterHasOwn"], true);
        assert_eq!(before["proxyCopiedGetterLookup"], 17);
        assert_eq!(after["proxyCopiedGetterLookup"], 17);
        assert_eq!(after["proxyCopiedGetterHasOwn"], true);
        assert_eq!(before["aliasDescribeLookup"], 17);
        assert_eq!(after["aliasDescribeLookup"], 17);
        assert_eq!(after["aliasDescribeHasOwn"], true);
        assert_eq!(before["rebindDescribeLookup"], 17);
        assert_eq!(after["rebindDescribeLookup"], 17);
        assert_eq!(after["rebindDescribeHasOwn"], true);
        assert_eq!(before["protoCallSpreadLookup"], 17);
        assert_eq!(after["protoCallSpreadLookup"], 17);
        assert_eq!(after["protoCallSpreadHasOwn"], true);
        assert_eq!(before["proxyCallSpreadLookup"], 17);
        assert_eq!(after["proxyCallSpreadLookup"], 17);
        assert_eq!(after["proxyCallSpreadHasOwn"], true);
        assert_eq!(before["sepDescribeLookup"], 17);
        assert_eq!(after["sepDescribeLookup"], 17);
        assert_eq!(after["sepDescribeHasOwn"], true);
        assert_eq!(before["argsForwardProtoLookup"], 17);
        assert_eq!(after["argsForwardProtoLookup"], 17);
        assert_eq!(after["argsForwardProtoHasOwn"], true);
        assert_eq!(before["argsForwardProxyLookup"], 17);
        assert_eq!(after["argsForwardProxyLookup"], 17);
        assert_eq!(after["argsForwardProxyHasOwn"], true);
        assert_eq!(before["boundCallDescribeProtoLookup"], 17);
        assert_eq!(after["boundCallDescribeProtoLookup"], 17);
        assert_eq!(after["boundCallDescribeProtoHasOwn"], true);
        assert_eq!(before["boundCallDescribeProxyLookup"], 17);
        assert_eq!(after["boundCallDescribeProxyLookup"], 17);
        assert_eq!(after["boundCallDescribeProxyHasOwn"], true);
        assert_eq!(after["unknownRoleVar"], "Quit Claude");
        assert_eq!(after["uiTernary"], "退出 Claude");
        assert_eq!(after["firstButton"], "退出 Claude");
        assert_eq!(after["uiWrappedString"], "退出 Claude");
        assert_eq!(after["uiCreatedTitle"], "新建对话");
        assert_eq!(after["uiCreatedRole"], "Quit Claude");
        assert_eq!(after["uiCreatedChild"], "退出 Claude");
        assert_eq!(after["role"], "Quit Claude");
        assert_eq!(after["icon"], "New Conversation");
        assert_eq!(after["label"], "退出 Claude");
        assert_eq!(after["assignedTitle"], "新建对话");
    }

    #[test]
    fn dual_asar_plan_covers_both_app_and_ion_dist_and_is_idempotent() {
        let pack = builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();

        let mut primary = AsarFixtureBuilder::new();
        primary
            .with_package_version("claude", "1.0.10")
            .add_text(
                "dist/main.js",
                r#"const m = [{ label: "Quit Claude" }, { label: "Check for Updates..." }];"#,
            )
            .add_text(
                "node_modules/pkg/index.js",
                r#"export const s = "Quit Claude";"#,
            );
        let (primary_bytes, _) = primary.build_bytes().unwrap();

        let mut secondary = AsarFixtureBuilder::new();
        secondary.add_text(
            "assets/index.js",
            r#"const ui = { title: "New Conversation", hint: "Extended thinking", icon: "New Conversation" };"#,
        );
        let (secondary_bytes, _) = secondary.build_bytes().unwrap();

        let plan =
            build_claude_asar_patch_plan(&primary_bytes, Some(&secondary_bytes), &pack).unwrap();
        assert_eq!(plan.primary_stats.replaced_count, 2);
        assert_eq!(plan.secondary_stats.as_ref().unwrap().replaced_count, 2);
        assert_eq!(plan.secondary_stats.as_ref().unwrap().skipped_trap_count, 1);
        assert_eq!(plan.total_stats.replaced_count, 4);
        assert_eq!(plan.patched_primary_entries, vec!["dist/main.js"]);
        assert_eq!(plan.patched_secondary_entries, vec!["assets/index.js"]);

        // Applying specs and re-planning must report zero new changes (idempotent!).
        let patched_primary =
            asar_core::patch_asar_with_spec(primary_bytes, &plan.primary_spec).unwrap();
        let patched_secondary =
            asar_core::patch_asar_with_spec(secondary_bytes, plan.secondary_spec.as_ref().unwrap())
                .unwrap();
        let second_plan = build_claude_asar_patch_plan(
            &patched_primary.bytes,
            Some(&patched_secondary.bytes),
            &pack,
        )
        .unwrap();
        assert!(second_plan.primary_spec.is_empty());
        assert!(second_plan.secondary_spec.as_ref().unwrap().is_empty());
        assert_eq!(second_plan.total_stats.replaced_count, 0);
        assert_eq!(second_plan.total_stats.already_localized_count, 4);
    }

    #[test]
    fn claude_public_asar_planner_handles_cross_file_cjs_esm_mapped_args_defaults_bound_fns_and_slice_call(
    ) {
        let pack = builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();

        let run_node_dir = |files: &[(&str, &str)], entry: &str| -> serde_json::Value {
            let tmp = std::env::temp_dir().join(format!(
                "cca_claude_mod_node_{}_{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&tmp).unwrap();
            for (rel, body) in files {
                let p = tmp.join(rel);
                if let Some(parent) = p.parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                std::fs::write(&p, body).unwrap();
            }
            let out = std::process::Command::new("node")
                .arg(tmp.join(entry))
                .output()
                .expect("node executable must be available");
            let _ = std::fs::remove_dir_all(&tmp);
            assert!(
                out.status.success(),
                "node {entry} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_slice(&out.stdout).expect("parse node JSON")
        };

        // 1. Cross-file CJS & ESM through public `build_claude_asar_patch_plan`.
        for (ext, defs, use_src) in [
            (
                "cjs",
                r#"module.exports = { cfg: { label: "Quit Claude" } };"#,
                r#"
const { cfg } = require("./defs.cjs");
const items = { "Quit Claude": 17 };
const menu = { label: "New Conversation" };
console.log(JSON.stringify([items[cfg.label] ?? null, menu.label]));
"#,
            ),
            (
                "mjs",
                r#"export const cfg = { label: "Quit Claude" };"#,
                r#"
import { cfg } from "./defs.mjs";
const items = { "Quit Claude": 17 };
const menu = { label: "New Conversation" };
console.log(JSON.stringify([items[cfg.label] ?? null, menu.label]));
"#,
            ),
        ] {
            let defs_rel = format!("dist/defs.{ext}");
            let use_rel = format!("dist/use.{ext}");
            let mut builder = AsarFixtureBuilder::new();
            builder
                .with_package_version("claude", "1.0.20")
                .add_text(&defs_rel, defs)
                .add_text(&use_rel, use_src);
            let (asar_bytes, _) = builder.build_bytes().unwrap();
            let plan = build_claude_asar_patch_plan(&asar_bytes, None, &pack)
                .unwrap_or_else(|e| panic!("Claude {ext} plan failed: {e:?}"));
            let patched = asar_core::patch_asar_with_spec(asar_bytes, &plan.primary_spec).unwrap();
            let parsed = asar_core::parse_asar_bytes(patched.bytes).unwrap();
            let p_defs = parsed.read_entry_utf8(&defs_rel).unwrap();
            let p_use = parsed.read_entry_utf8(&use_rel).unwrap();
            let actual = run_node_dir(&[(&defs_rel, &p_defs), (&use_rel, &p_use)], &use_rel);
            assert_eq!(
                actual,
                serde_json::json!([17, "新建对话"]),
                "Claude cross-file {ext} mismatch:\ndefs={p_defs}\nuse={p_use}"
            );
        }

        // 2. Single-file semantic cases through public `build_claude_asar_patch_plan`.
        for (name, js) in [
            (
                "mapped_param_to_args",
                r#"const items={"Quit Claude":17},desc=Object.getOwnPropertyDescriptors,cfg={label:"Quit Claude"};function f(x){x=cfg;return desc(arguments[0]).label.value;}const k=f({label:"other"});const menu={label:"New Conversation",title:"New Conversation"};console.log(JSON.stringify([items[k]??null,Object.hasOwn(items,k),menu.label,menu.title]));"#,
            ),
            (
                "mapped_args_to_param",
                r#"const items={"Quit Claude":17},desc=Object.getOwnPropertyDescriptors,cfg={label:"Quit Claude"};function f(x){arguments[0]=cfg;return desc(x).label.value;}const k=f({label:"other"});const menu={label:"New Conversation",title:"New Conversation"};console.log(JSON.stringify([items[k]??null,Object.hasOwn(items,k),menu.label,menu.title]));"#,
            ),
            (
                "default_mixed",
                r#"const items={"Quit Claude":17},desc=Object.getOwnPropertyDescriptors,cfg={label:"Quit Claude"};function f(copy=cfg){return desc(copy).label.value;}f({label:"other"});const k=f();const menu={label:"New Conversation",title:"New Conversation"};console.log(JSON.stringify([items[k]??null,Object.hasOwn(items,k),menu.label,menu.title]));"#,
            ),
            (
                "default_only_omitted",
                r#"const items={"Quit Claude":17},desc=Object.getOwnPropertyDescriptors,cfg={label:"Quit Claude"};function f(copy=cfg){return desc(copy).label.value;}const k=f();const menu={label:"New Conversation",title:"New Conversation"};console.log(JSON.stringify([items[k]??null,Object.hasOwn(items,k),menu.label,menu.title]));"#,
            ),
            (
                "bind_apply_and_reflect",
                r#"const items={"Quit Claude":17},desc=Object.getOwnPropertyDescriptors,cfg1={label:"Quit Claude"},cfg2={label:"Quit Claude"};const c1=Function.prototype.bind.apply(Function.prototype.call,[desc]);const c2=Reflect.apply(Function.prototype.bind,Function.prototype.call,[desc]);const k1=c1(null,cfg1).label.value,k2=c2(null,cfg2).label.value;const menu={label:"New Conversation",title:"New Conversation"};console.log(JSON.stringify([items[k1]&&items[k2]?17:null,Object.hasOwn(items,k1)&&Object.hasOwn(items,k2),menu.label,menu.title]));"#,
            ),
            (
                "user_partial_bind_simple",
                r#"const items={"Quit Claude":17},desc=Object.getOwnPropertyDescriptors,cfg={label:"Quit Claude"};function f(first,x){return desc(x).label.value;}const g=f.bind(null,0);const k=g(cfg);const menu={label:"New Conversation",title:"New Conversation"};console.log(JSON.stringify([items[k]??null,Object.hasOwn(items,k),menu.label,menu.title]));"#,
            ),
            (
                "user_partial_bind_mixed",
                r#"const items={"Quit Claude":17},desc=Object.getOwnPropertyDescriptors,cfg={label:"Quit Claude"};function f(first,x){return desc(x).label.value;}f(0,{label:"other"});const g=f.bind(null,0);const k=g(cfg);const menu={label:"New Conversation",title:"New Conversation"};console.log(JSON.stringify([items[k]??null,Object.hasOwn(items,k),menu.label,menu.title]));"#,
            ),
            (
                "slice_call_arguments",
                r#"const items={"Quit Claude":17},desc=Object.getOwnPropertyDescriptors,cfg={label:"Quit Claude"};function f(){return desc(Array.prototype.slice.call(arguments)[0]).label.value;}const k=f(cfg);const menu={label:"New Conversation",title:"New Conversation"};console.log(JSON.stringify([items[k]??null,Object.hasOwn(items,k),menu.label,menu.title]));"#,
            ),
            (
                "slice_prebound_arguments",
                r#"const items={"Quit Claude":17},desc=Object.getOwnPropertyDescriptors,cfg={label:"Quit Claude"};const toArr=Function.prototype.call.bind(Array.prototype.slice);function f(){return desc(toArr(arguments)[0]).label.value;}const k=f(cfg);const menu={label:"New Conversation",title:"New Conversation"};console.log(JSON.stringify([items[k]??null,Object.hasOwn(items,k),menu.label,menu.title]));"#,
            ),
        ] {
            let mut builder = AsarFixtureBuilder::new();
            builder
                .with_package_version("claude", "1.0.21")
                .add_text("dist/main.js", js);
            let (asar_bytes, _) = builder.build_bytes().unwrap();
            let plan = build_claude_asar_patch_plan(&asar_bytes, None, &pack)
                .unwrap_or_else(|e| panic!("Claude '{name}' plan failed: {e:?}"));
            let patched = asar_core::patch_asar_with_spec(asar_bytes, &plan.primary_spec).unwrap();
            let parsed = asar_core::parse_asar_bytes(patched.bytes).unwrap();
            let p_js = parsed.read_entry_utf8("dist/main.js").unwrap();
            let actual = run_node_dir(&[("dist/main.js", &p_js)], "dist/main.js");
            assert_eq!(
                actual,
                serde_json::json!([17, true, "新建对话", "新建对话"]),
                "Claude '{name}' mismatch:\n{p_js}"
            );
        }

        // 3. Archive-level module graph regressions: directory package.json "main", extension
        //    priority (`.js` before `/index.js`, never `.cjs`), `#imports`, ESM `?query#hash`,
        //    CJS-to-ESM default/namespace/`await import` interop, indirect/computed `require`,
        //    `node_modules/` read-only consumers (never written to `primary_spec`), component
        //    isolation, and `"type": "module"` strict-mode single/multi-file modules.
        let run_archive_case = |case_name: &str,
                                files: &[(&str, &str)],
                                entry: &str,
                                forbidden_patched: &[&str]| {
            let mut builder = AsarFixtureBuilder::new();
            for &(path, body) in files {
                builder.add_text(path, body);
            }
            let (asar_bytes, _) = builder.build_bytes().unwrap();
            let plan = build_claude_asar_patch_plan(&asar_bytes, None, &pack)
                .unwrap_or_else(|e| panic!("Claude archive case '{case_name}' failed: {e:?}"));
            for &ro in forbidden_patched {
                assert!(
                    !plan.primary_spec.replacements.contains_key(ro),
                    "Claude case '{case_name}' must NOT patch read-only entry {ro}"
                );
            }
            let patched = asar_core::patch_asar_with_spec(asar_bytes, &plan.primary_spec).unwrap();
            let parsed = asar_core::parse_asar_bytes(patched.bytes).unwrap();
            let rendered: Vec<(&str, String)> = files
                .iter()
                .map(|&(p, _)| (p, parsed.read_entry_utf8(p).unwrap()))
                .collect();
            let refs: Vec<(&str, &str)> = rendered.iter().map(|(p, s)| (*p, s.as_str())).collect();
            let actual = run_node_dir(&refs, entry);
            assert_eq!(
                actual,
                serde_json::json!([17, true, "新建对话", "新建对话"]),
                "Claude archive case '{case_name}' runtime mismatch:\n{rendered:?}"
            );
        };

        run_archive_case(
            "dir_package_main_and_mixed_ext",
            &[
                ("package.json", r#"{"name":"claude","version":"1.0.25"}"#),
                ("dist/pkg/package.json", r#"{"main":"entry.cjs"}"#),
                (
                    "dist/pkg/entry.cjs",
                    r#"module.exports = { label: "Quit Claude" };"#,
                ),
                (
                    "dist/pkg/index.js",
                    r#"module.exports = { label: "decoy" };"#,
                ),
                (
                    "dist/cfg.js",
                    r#"module.exports = { label: "Quit Claude" };"#,
                ),
                (
                    "dist/cfg/index.js",
                    r#"module.exports = { label: "decoy" };"#,
                ),
                (
                    "dist/onlydir.cjs",
                    r#"module.exports = { label: "decoy" };"#,
                ),
                (
                    "dist/onlydir/index.js",
                    r#"module.exports = { label: "Quit Claude" };"#,
                ),
                (
                    "dist/main.cjs",
                    r#"
const a = require("./pkg");
const b = require("./cfg");
const c = require("./onlydir");
const items = { "Quit Claude": 17 };
const ok = [a.label, b.label, c.label].every((k) => items[k] === 17 && Object.hasOwn(items, k));
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([ok ? 17 : null, ok, menu.label, menu.title]));
"#,
                ),
            ],
            "dist/main.cjs",
            &[],
        );

        run_archive_case(
            "subpath_imports_node_modules_and_interop",
            &[
                (
                    "package.json",
                    r##"{"name":"claude","version":"1.0.25","imports":{"#cfg":"./dist/sub.cjs"}}"##,
                ),
                (
                    "node_modules/ext-reader/package.json",
                    r#"{"name":"ext-reader","exports":{".":"./index.cjs"}}"#,
                ),
                (
                    "node_modules/ext-reader/index.cjs",
                    r#"module.exports = { readLabel(x) { return x.label; }, menu: { label: "New Conversation" } };"#,
                ),
                (
                    "dist/sub.cjs",
                    r#"module.exports = { label: "Quit Claude", default: { label: "dummy" } };"#,
                ),
                (
                    "dist/esm.mjs",
                    r#"export const cfg = { label: "Quit Claude" };"#,
                ),
                (
                    "dist/barrel.mjs",
                    r#"export { default as def } from "./sub.cjs";"#,
                ),
                (
                    "dist/use.mjs",
                    r##"
import * as ns from "./sub.cjs";
import { def } from "./barrel.mjs";
import { cfg as qCfg } from "./esm.mjs?v=2#h";
import { createRequire } from "node:module";
const req = createRequire(import.meta.url);
const load = req;
const ext = load("ext-reader");
const sub = req("#cfg");
const comp = req("./sub" + ".cjs");
const dyn = await import("./sub.cjs");
const local = { label: "Quit Claude" };
const items = { "Quit Claude": 17 };
const keys = [ns.default.label, def.label, dyn.default.label, qCfg.label, sub.label, comp.label, ext.readLabel(local)];
const ok = keys.every((k) => items[k] === 17 && Object.hasOwn(items, k));
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([ok ? 17 : null, ok, menu.label, menu.title]));
"##,
                ),
            ],
            "dist/use.mjs",
            &["node_modules/ext-reader/index.cjs"],
        );

        run_archive_case(
            "single_type_module_strict_and_component_isolation",
            &[
                (
                    "package.json",
                    r#"{"name":"claude","version":"1.0.25","type":"module"}"#,
                ),
                (
                    "dist/unres.cjs",
                    r#"const p = process.env.NONE || "./never.cjs"; try { require(p); } catch {}"#,
                ),
                (
                    "dist/main.js",
                    r#"
const items = { "Quit Claude": 17 };
const cfg = { label: "Quit Claude" };
function f(x) { arguments[0] = { label: "other" }; return x.label; }
const k = f(cfg);
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
                ),
            ],
            "dist/main.js",
            &[],
        );

        // 4. Round 8 archive regressions: large-archive `node_modules/` demand-loading (relative
        //    `./node_modules/reader`, constant variable `'rea'+'der'`, template `` `reader` ``),
        //    size-cap (`> 2 MiB`) and file-budget (`256+`) omission completeness with plugin
        //    reverse-`require('../../cfg.cjs')`, variable `require` merged with known object, AND
        //    Claude dual-ASAR joint planning (`app.asar/main.cjs` -> `../ion-dist.asar/cfg.cjs`).
        for (case_name, main_src, big_plugin, extra_reader_files) in [
            (
                "demand_large_relative_reverse_require",
                r#"const p=require('./node_modules/reader');const menu={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([...p.run(),menu.label,menu.title]));"#,
                false,
                0usize,
            ),
            (
                "demand_large_variable_reverse_require",
                r#"const key='rea'+'der';const p=require(key);const menu={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([...p.run(),menu.label,menu.title]));"#,
                false,
                0usize,
            ),
            (
                "demand_large_template_reverse_require",
                r#"const p=require(`reader`);const menu={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([...p.run(),menu.label,menu.title]));"#,
                false,
                0usize,
            ),
            (
                "budget_source_2m_reverse_require",
                r#"const p=require('reader');const menu={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([...p.run(),menu.label,menu.title]));"#,
                true,
                0usize,
            ),
            (
                "budget_files_256_reverse_require",
                r#"const p=require('reader');const menu={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([...p.run(),menu.label,menu.title]));"#,
                false,
                256usize,
            ),
            (
                "variable_require_merged_with_known_obj",
                r#"const spec='./cfg.cjs';const known={label:'other'};const merged=process.version?require(spec):known;const items={'Quit Claude':17};const menu={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([items[merged.label]??null,Object.hasOwn(items,merged.label),menu.label,menu.title]));"#,
                false,
                0usize,
            ),
        ] {
            let mut builder = AsarFixtureBuilder::new();
            builder.add_text("package.json", r#"{"type":"commonjs"}"#);
            builder.add_text("cfg.cjs", r#"module.exports={label:'Quit Claude'};"#);
            builder.add_text("node_modules/reader/package.json", r#"{"main":"z.cjs"}"#);
            let base_plugin = r#"const cfg=require('../../cfg.cjs');const table={'Quit Claude':17};module.exports={run(){return [table[cfg.label]??null,Object.hasOwn(table,cfg.label)]}};"#;
            let plugin_src = if big_plugin {
                format!("{base_plugin}\n/*{}*/", " ".repeat(2 * 1024 * 1024))
            } else {
                base_plugin.to_owned()
            };
            builder.add_text("node_modules/reader/z.cjs", &plugin_src);
            for i in 0..65 {
                builder.add_text(
                    format!("node_modules/noise/tool{i}.js"),
                    "module.exports={}",
                );
            }
            for i in 0..extra_reader_files {
                builder.add_text(
                    format!("node_modules/reader/a{i:03}.js"),
                    "module.exports={}",
                );
            }
            builder.add_text("main.cjs", main_src);
            let (asar_bytes, _) = builder.build_bytes().unwrap();
            let plan = build_claude_asar_patch_plan(&asar_bytes, None, &pack)
                .unwrap_or_else(|e| panic!("Claude '{case_name}' plan failed: {e:?}"));
            assert!(
                !plan
                    .primary_spec
                    .replacements
                    .contains_key("node_modules/reader/z.cjs"),
                "Claude '{case_name}' must never patch node_modules"
            );
            let patched = asar_core::patch_asar_with_spec(asar_bytes, &plan.primary_spec).unwrap();
            let parsed = asar_core::parse_asar_bytes(patched.bytes).unwrap();
            let actual = run_node_dir(
                &[
                    (
                        "package.json",
                        &parsed.read_entry_utf8("package.json").unwrap(),
                    ),
                    ("cfg.cjs", &parsed.read_entry_utf8("cfg.cjs").unwrap()),
                    (
                        "node_modules/reader/package.json",
                        &parsed
                            .read_entry_utf8("node_modules/reader/package.json")
                            .unwrap(),
                    ),
                    (
                        "node_modules/reader/z.cjs",
                        &parsed.read_entry_utf8("node_modules/reader/z.cjs").unwrap(),
                    ),
                    ("main.cjs", &parsed.read_entry_utf8("main.cjs").unwrap()),
                ],
                "main.cjs",
            );
            assert_eq!(
                actual,
                serde_json::json!([17, true, "新建对话", "新建对话"]),
                "Claude '{case_name}' runtime mismatch"
            );
        }

        // 5. Dual-ASAR joint analysis: `app.asar/main.cjs` requiring `../ion-dist.asar/cfg.cjs`
        //    must protect the cross-archive operation key while translating independent UI menus.
        let mut primary_b = AsarFixtureBuilder::new();
        primary_b.add_text(
            "main.cjs",
            r#"const cfg=require('../ion-dist.asar/cfg.cjs');const table={'Quit Claude':17};const ui={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([table[cfg.label]??null,Object.hasOwn(table,cfg.label),ui.label,ui.title]));"#,
        );
        let mut secondary_b = AsarFixtureBuilder::new();
        secondary_b.add_text("cfg.cjs", r#"module.exports={label:'Quit Claude'};"#);
        let (p_bytes, _) = primary_b.build_bytes().unwrap();
        let (s_bytes, _) = secondary_b.build_bytes().unwrap();
        let dual_plan = build_claude_asar_patch_plan(&p_bytes, Some(&s_bytes), &pack).unwrap();
        let patched_p = asar_core::patch_asar_with_spec(p_bytes, &dual_plan.primary_spec).unwrap();
        let patched_s =
            asar_core::patch_asar_with_spec(s_bytes, dual_plan.secondary_spec.as_ref().unwrap())
                .unwrap();
        let parsed_p = asar_core::parse_asar_bytes(patched_p.bytes).unwrap();
        let parsed_s = asar_core::parse_asar_bytes(patched_s.bytes).unwrap();
        let dual_actual = run_node_dir(
            &[
                (
                    "app.asar/main.cjs",
                    &parsed_p.read_entry_utf8("main.cjs").unwrap(),
                ),
                (
                    "ion-dist.asar/cfg.cjs",
                    &parsed_s.read_entry_utf8("cfg.cjs").unwrap(),
                ),
            ],
            "app.asar/main.cjs",
        );
        assert_eq!(
            dual_actual,
            serde_json::json!([17, true, "新建对话", "新建对话"]),
            "Claude dual-ASAR joint planning must preserve cross-archive operation key"
        );

        // 6. Round 9 Node.js v24 differential archive regressions: `module-sync` & `node-addons`
        //    conditions, declaration-scoped `#imports` bare target + cycle safety, single-pass
        //    ESM `%2520` URL decoding, `createRequire(new URL('./dir/.', ...).href)`, unpacked
        //    app/plugin read-only consumers, extensionless `./reader`, and CJS `require()` of
        //    ESM `export { cfg as 'module.exports' }`.
        for (case_name, entry, files) in [
            (
                "r9_module_sync_and_node_addons_conditions",
                "main.cjs",
                vec![
                    ("package.json", r#"{"type":"commonjs"}"#),
                    (
                        "node_modules/condpkg/package.json",
                        r#"{"name":"condpkg","exports":{".":{"module-sync":"./sync.cjs","require":"./decoy.cjs"},"./addon":{"node-addons":"./addon.cjs","default":"./decoy.cjs"}}}"#,
                    ),
                    (
                        "node_modules/condpkg/sync.cjs",
                        r#"module.exports={label:"Quit Claude"};"#,
                    ),
                    (
                        "node_modules/condpkg/addon.cjs",
                        r#"module.exports={label:"Quit Claude"};"#,
                    ),
                    (
                        "node_modules/condpkg/decoy.cjs",
                        r#"module.exports={label:"decoy"};"#,
                    ),
                    (
                        "main.cjs",
                        r#"const a=require("condpkg"),b=require("condpkg/addon");const items={"Quit Claude":17},menu={label:"New Conversation",title:"New Conversation"};const ok=items[a.label]===17&&Object.hasOwn(items,a.label)&&items[b.label]===17&&Object.hasOwn(items,b.label);console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"#,
                    ),
                ],
            ),
            (
                "r9_imports_bare_scope_cycle_and_single_decode_percent2520",
                "sub/main.mjs",
                vec![
                    (
                        "package.json",
                        r##"{"imports":{"#dep":"dep-pkg","#loop":"#loop"}}"##,
                    ),
                    (
                        "node_modules/dep-pkg/index.js",
                        r#"module.exports={label:"Quit Claude"};"#,
                    ),
                    (
                        "sub/node_modules/dep-pkg/index.js",
                        r#"module.exports={label:"decoy"};"#,
                    ),
                    (
                        "sub/plan%20v2.cjs",
                        r#"module.exports={label:"Quit Claude"};"#,
                    ),
                    ("sub/plan v2.cjs", r#"module.exports={label:"decoy"};"#),
                    (
                        "sub/dir/cfg.cjs",
                        r#"module.exports={label:"Quit Claude"};"#,
                    ),
                    (
                        "sub/main.mjs",
                        r##"import p from "./plan%2520v2.cjs";import {createRequire} from "node:module";const r1=createRequire(import.meta.url);const r2=createRequire(new URL("./dir/.",import.meta.url).href);const dep=r1("#dep"),dcfg=r2("./cfg.cjs");const items={"Quit Claude":17},menu={label:"New Conversation",title:"New Conversation"};const ok=[p.label,dep.label,dcfg.label].every(k=>items[k]===17&&Object.hasOwn(items,k));console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"##,
                    ),
                ],
            ),
            (
                "r9_esm_module_exports_override_and_extensionless_reader",
                "main.cjs",
                vec![
                    ("package.json", r#"{"type":"commonjs"}"#),
                    (
                        "target.mjs",
                        r#"const cfg={label:"Quit Claude"};export {cfg as "module.exports"};"#,
                    ),
                    ("cfg.cjs", r#"module.exports={label:"Quit Claude"};"#),
                    (
                        "reader",
                        r#"const cfg=require("./cfg.cjs");const t={"Quit Claude":17};module.exports=()=>[t[cfg.label]??null,Object.hasOwn(t,cfg.label)];"#,
                    ),
                    (
                        "main.cjs",
                        r#"const mod=require("./target.mjs");const read=require("./reader");const items={"Quit Claude":17},menu={label:"New Conversation",title:"New Conversation"};const r=read();const ok=items[mod.label]===17&&Object.hasOwn(items,mod.label)&&r[0]===17&&r[1]===true;console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"#,
                    ),
                ],
            ),
        ] {
            run_archive_case(case_name, &files, entry, &[]);
        }

        // Unpacked read-only consumer must protect exported operation keys while still translating local UI!
        let consumer_src = r#"const cfg=require("./cfg.cjs");const items={"Quit Claude":17};module.exports=()=>[items[cfg.label]??null,Object.hasOwn(items,cfg.label)];"#;
        let mut unpacked_b = AsarFixtureBuilder::new();
        unpacked_b.add_text("package.json", r#"{"type":"commonjs"}"#);
        unpacked_b.add_text("cfg.cjs", r#"module.exports={label:"Quit Claude"};"#);
        unpacked_b.add_unpacked_file("consumer.cjs", consumer_src.as_bytes().to_vec());
        unpacked_b.add_text(
            "main.cjs",
            r#"const run=require("./consumer.cjs");const menu={label:"New Conversation",title:"New Conversation"};console.log(JSON.stringify([...run(),menu.label,menu.title]));"#,
        );
        let (unpacked_bytes, _) = unpacked_b.build_bytes().unwrap();
        let unpacked_plan = build_claude_asar_patch_plan(&unpacked_bytes, None, &pack).unwrap();
        let unpacked_patched =
            asar_core::patch_asar_with_spec(unpacked_bytes, &unpacked_plan.primary_spec).unwrap();
        let unpacked_parsed = asar_core::parse_asar_bytes(unpacked_patched.bytes).unwrap();
        let unpacked_actual = run_node_dir(
            &[
                ("package.json", r#"{"type":"commonjs"}"#),
                (
                    "cfg.cjs",
                    &unpacked_parsed.read_entry_utf8("cfg.cjs").unwrap(),
                ),
                ("consumer.cjs", consumer_src),
                (
                    "main.cjs",
                    &unpacked_parsed.read_entry_utf8("main.cjs").unwrap(),
                ),
            ],
            "main.cjs",
        );
        assert_eq!(
            unpacked_actual,
            serde_json::json!([17, true, "新建对话", "新建对话"]),
            "Claude unpacked consumer must protect exported key while translating local menu"
        );
    }

    #[test]
    fn demand_loaded_packages_preserve_transitive_non_js_key_consumers() {
        let mut fixture = AsarFixtureBuilder::new();
        // The unrelated packages force demand loading. The only key consumer
        // is reached through a package and two explicit non-JS edges.
        for i in 0..FULL_LOAD_NM_THRESHOLD {
            fixture.add_text(format!("node_modules/unused-{i}/index.js"), "0;");
        }
        fixture.add_text(
            "main.cjs",
            "require('reader'); const menu = {label:'New Conversation'};",
        );
        fixture.add_text("cfg.cjs", "module.exports={label:'Quit Claude'};");
        fixture.add_text("node_modules/reader/index.js", "require('./bridge.html');");
        fixture.add_text("node_modules/reader/bridge.html", "require('./keys.css');");
        fixture.add_text(
            "node_modules/reader/keys.css",
            "const cfg=require('../../cfg.cjs'); const t={'Quit Claude':17}; t[cfg.label];",
        );
        let (bytes, _) = fixture.build_bytes().unwrap();
        let pack = builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();
        let plan = build_claude_asar_patch_plan(&bytes, None, &pack).unwrap();
        assert_eq!(plan.patched_primary_entries, ["main.cjs"]);
        assert_eq!(plan.primary_stats.replaced_count, 1);
        assert!(plan.primary_stats.skipped_trap_count >= 1);
    }

    #[test]
    fn r10_claude_resolver_unpacked_interop_cache_and_budget_export_regressions() {
        let pack = builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();

        let run_node_dir = |files: &[(&str, &str)], entry: &str| -> serde_json::Value {
            let tmp = std::env::temp_dir().join(format!(
                "cca_claude_r10_node_{}_{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&tmp).unwrap();
            for (rel, body) in files {
                let p = tmp.join(rel);
                if let Some(parent) = p.parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                std::fs::write(&p, body).unwrap();
            }
            let out = std::process::Command::new("node")
                .arg(tmp.join(entry))
                .output()
                .expect("node executable must be available");
            let _ = std::fs::remove_dir_all(&tmp);
            assert!(
                out.status.success(),
                "node {entry} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_slice(&out.stdout).expect("parse node JSON")
        };

        // Helper asserting BOTH unpatched baseline and patched output using mutable root app keys
        // (so mis-resolving to a decoy candidate breaks the test).
        let run_case = |name: &str,
                        packed: &[(&str, &str)],
                        unpacked: &[(&str, &str)],
                        entry: &str,
                        expected_pre: serde_json::Value,
                        expected_post: serde_json::Value| {
            let mut pre_files: Vec<(&str, &str)> = Vec::new();
            pre_files.extend_from_slice(packed);
            pre_files.extend_from_slice(unpacked);
            let pre_actual = run_node_dir(&pre_files, entry);
            assert_eq!(
                pre_actual, expected_pre,
                "Claude r10 '{name}' baseline mismatch"
            );

            let mut b = AsarFixtureBuilder::new();
            for &(p, s) in packed {
                b.add_text(p, s);
            }
            for &(p, s) in unpacked {
                b.add_unpacked_file(p, s.as_bytes().to_vec());
            }
            let (bytes, _) = b.build_bytes().unwrap();
            let plan = build_claude_asar_patch_plan(&bytes, None, &pack)
                .unwrap_or_else(|e| panic!("Claude r10 '{name}' plan failed: {e:?}"));
            let patched = asar_core::patch_asar_with_spec(bytes, &plan.primary_spec).unwrap();
            let parsed = asar_core::parse_asar_bytes(patched.bytes).unwrap();
            let mut post_owned: Vec<(&str, String)> = packed
                .iter()
                .map(|&(p, _)| (p, parsed.read_entry_utf8(p).unwrap()))
                .collect();
            for &(p, s) in unpacked {
                post_owned.push((p, s.to_owned()));
            }
            let post_refs: Vec<(&str, &str)> =
                post_owned.iter().map(|(p, s)| (*p, s.as_str())).collect();
            let post_actual = run_node_dir(&post_refs, entry);
            assert_eq!(
                post_actual, expected_post,
                "Claude r10 '{name}' patched runtime mismatch"
            );
            plan
        };

        // 1. Implicit `.jsx` vs `dir/index.js`: extensionless `./mod` resolves to `mod/index.js`,
        //    NOT `mod.jsx`; explicit `./mod.jsx` still resolves to `mod.jsx`.
        run_case(
            "implicit_dir_beats_jsx_and_explicit_jsx",
            &[
                ("package.json", r#"{"type":"commonjs"}"#),
                ("mod.jsx", r#"module.exports={label:"decoy"};"#),
                ("mod/index.js", r#"module.exports={label:"Quit Claude"};"#),
                (
                    "main.cjs",
                    r#"const cfg=require('./mod');const t={'Quit Claude':17};const menu={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([t[cfg.label]??null,Object.hasOwn(t,cfg.label),menu.label,menu.title]));"#,
                ),
            ],
            &[],
            "main.cjs",
            serde_json::json!([17, true, "New Conversation", "New Conversation"]),
            serde_json::json!([17, true, "新建对话", "新建对话"]),
        );

        // 2. CJS `#imports` percent-decodes once (`asset%20x.cjs` -> `asset x.cjs`) while direct
        //    CJS relative `require('./asset%20x.cjs')` keeps the literal filename.
        run_case(
            "cjs_imports_percent_decode_vs_direct_literal",
            &[
                (
                    "package.json",
                    r##"{"type":"commonjs","imports":{"#asset":"./asset%20x.cjs"}}"##,
                ),
                ("asset x.cjs", r#"module.exports={label:"Quit Claude"};"#),
                ("asset%20x.cjs", r#"module.exports={label:"Quit Claude"};"#),
                (
                    "main.cjs",
                    r##"const a=require('#asset'),b=require('./asset%20x.cjs');const t={'Quit Claude':17};const ok=t[a.label]===17&&Object.hasOwn(t,a.label)&&t[b.label]===17&&Object.hasOwn(t,b.label);const menu={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"##,
                ),
            ],
            &[],
            "main.cjs",
            serde_json::json!([17, true, "New Conversation", "New Conversation"]),
            serde_json::json!([17, true, "新建对话", "新建对话"]),
        );

        // 3. Unpacked `package.json` metadata + dynamic unpacked consumer (`path.join` / env fallback)
        //    + `.ts`/`.coffee` read-only consumers.
        run_case(
            "unpacked_package_json_and_dynamic_unpacked_consumer",
            &[
                ("package.json", r#"{"type":"commonjs"}"#),
                ("cfg.cjs", r#"module.exports={label:"Quit Claude"};"#),
                (
                    "node_modules/bridge/real.cjs",
                    r#"module.exports=require('../../cfg.cjs');"#,
                ),
                (
                    "main.cjs",
                    r#"const path=require('node:path');const b=require('bridge');const run=require(path.join(__dirname,'consumer.cjs'));const t={'Quit Claude':17};const r=run();const ok=t[b.label]===17&&Object.hasOwn(t,b.label)&&r[0]===17&&r[1]===true;const menu={title:'New Conversation'};console.log(JSON.stringify([ok?17:null,ok,menu.title]));"#,
                ),
            ],
            &[
                ("node_modules/bridge/package.json", r#"{"main":"real.cjs"}"#),
                (
                    "consumer.cjs",
                    r#"const cfg=require('./cfg.cjs');const t={'Quit Claude':17};module.exports=()=>[t[cfg.label]??null,Object.hasOwn(t,cfg.label)];"#,
                ),
            ],
            "main.cjs",
            serde_json::json!([17, true, "New Conversation"]),
            serde_json::json!([17, true, "新建对话"]),
        );

        // 4. ESM `export *` forwarding `'module.exports'` into CJS + `require.cache` live replace.
        run_case(
            "esm_export_star_module_exports_and_require_cache_replace",
            &[
                ("package.json", r#"{"type":"commonjs"}"#),
                (
                    "target.mjs",
                    r#"const cfg={label:"Quit Claude"};export {cfg as "module.exports"};"#,
                ),
                ("barrel.mjs", r#"export * from "./target.mjs";"#),
                ("cached.cjs", r#"module.exports={label:"decoy"};"#),
                ("fresh.cjs", r#"module.exports={label:"Quit Claude"};"#),
                (
                    "main.cjs",
                    r#"const a=require('./barrel.mjs');require('./cached.cjs');require.cache[require.resolve('./cached.cjs')].exports=require('./fresh.cjs');const b=require('./cached.cjs');const t={'Quit Claude':17};const ok=t[a.label]===17&&Object.hasOwn(t,a.label)&&t[b.label]===17&&Object.hasOwn(t,b.label);const menu={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"#,
                ),
            ],
            &[],
            "main.cjs",
            serde_json::json!([17, true, "New Conversation", "New Conversation"]),
            serde_json::json!([17, true, "新建对话", "新建对话"]),
        );

        // 5. Over-2-MiB comment-padded read-only plugin (`budget-exported-valid-large`):
        //    unrelated cross-file exported `view.menu` MUST STILL translate, `analysis_degradations`
        //    must report the over-budget entry, and `conservative_export_protection` stays false.
        let large_bounded_plugin = format!(
            "const cfg=require('../../cfg.cjs');const table={{'Quit Claude':17}};module.exports={{run(){{return [table[cfg.label]??null,Object.hasOwn(table,cfg.label)]}}}};\n/*{}*/",
            " ".repeat(2 * 1024 * 1024)
        );
        let bounded_plan = run_case(
            "budget_exported_valid_large_bounded_static_imports",
            &[
                ("package.json", r#"{"type":"commonjs"}"#),
                ("cfg.cjs", r#"module.exports={label:'Quit Claude'};"#),
                (
                    "view.cjs",
                    r#"module.exports={menu:{label:'New Conversation',title:'New Conversation'}};"#,
                ),
                ("node_modules/reader/package.json", r#"{"main":"z.cjs"}"#),
                ("node_modules/reader/z.cjs", &large_bounded_plugin),
                (
                    "main.cjs",
                    r#"const p=require('reader');const view=require('./view.cjs');const menu={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([...p.run(),menu.label,menu.title,view.menu.label,view.menu.title]));"#,
                ),
            ],
            &[],
            "main.cjs",
            serde_json::json!([
                17,
                true,
                "New Conversation",
                "New Conversation",
                "New Conversation",
                "New Conversation"
            ]),
            serde_json::json!([17, true, "新建对话", "新建对话", "新建对话", "新建对话"]),
        );
        assert!(
            !bounded_plan.analysis_degradations.is_empty(),
            "over-2MiB plugin must be surfaced in plan.analysis_degradations"
        );
        assert!(
            !bounded_plan.conservative_export_protection,
            "bounded static-import over-2MiB plugin must NOT degrade unrelated exported menus"
        );

        // Unbounded dynamic over-2-MiB plugin must degrade safely and flag `conservative_export_protection`.
        let large_unbounded_plugin = format!(
            "const spec='../../'+'cfg.cjs';const cfg=require(spec);const table={{'Quit Claude':17}};module.exports={{run(){{return [table[cfg.label]??null,Object.hasOwn(table,cfg.label)]}}}};\n/*{}*/",
            " ".repeat(2 * 1024 * 1024)
        );
        let unbounded_plan = run_case(
            "budget_exported_large_unbounded_dynamic_require",
            &[
                ("package.json", r#"{"type":"commonjs"}"#),
                ("cfg.cjs", r#"module.exports={label:'Quit Claude'};"#),
                ("node_modules/reader/package.json", r#"{"main":"z.cjs"}"#),
                ("node_modules/reader/z.cjs", &large_unbounded_plugin),
                (
                    "main.cjs",
                    r#"const p=require('reader');const menu={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([...p.run(),menu.label,menu.title]));"#,
                ),
            ],
            &[],
            "main.cjs",
            serde_json::json!([17, true, "New Conversation", "New Conversation"]),
            serde_json::json!([17, true, "新建对话", "新建对话"]),
        );
        assert!(unbounded_plan.conservative_export_protection);
        assert!(!unbounded_plan.analysis_degradations.is_empty());

        // 6. Round 11 Claude JS regressions: over-2MiB createRequire/helper/method/ESM conditional,
        //    CJS wrapper `arguments[1]`, `#imports` `?query`/`#hash`, `exports` invalid-first
        //    fallback array, `module.require` receiver forwarding, `require.resolve({ paths })`,
        //    explicit `.txt`/`.css`/`.cts`/`README` runtime load edges, and unpacked metadata.
        mod shared_js_cases {
            include!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../tests/fixtures/js_patch_boundaries.rs"
            ));
        }
        shared_js_cases::check_boundaries(
            "Quit Claude",
            "New Conversation",
            |name, files, unpacked, before, after| {
                run_case(name, files, unpacked, "main.cjs", before, after)
                    .conservative_export_protection
            },
        );

        let pad = " ".repeat(2_097_200);
        for (case_name, plugin_rel, plugin_body, main_body, expect_conservative) in [
            (
                "r11_budget_wrapper_small",
                "node_modules/plugin/index.cjs",
                "const load=arguments[1];const cfg=load('../../cfg.cjs');exports.run=()=>{const a={'Quit Claude':17};return [a[cfg.label]??null,Object.hasOwn(a,cfg.label)];};".to_owned(),
                "const plugin=require('./node_modules/plugin/index.cjs');const view=require('./view.cjs'),local={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([...plugin.run(),view.menu.label,view.menu.title,local.label,local.title]));",
                false,
            ),
            (
                "r11_budget_create_require_large",
                "node_modules/plugin/index.cjs",
                format!("const {{createRequire}}=require('node:module');const load=createRequire(__filename);const cfg=load('../../cfg.cjs');exports.run=()=>{{const a={{'Quit Claude':17}};return [a[cfg.label]??null,Object.hasOwn(a,cfg.label)];}};/*{pad}*/"),
                "const plugin=require('./node_modules/plugin/index.cjs');const view=require('./view.cjs'),local={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([...plugin.run(),view.menu.label,view.menu.title,local.label,local.title]));",
                true,
            ),
            (
                "r11_budget_return_via_helper_large",
                "node_modules/plugin/index.cjs",
                format!("const read=require('./helper.cjs');const cfg=read();exports.run=()=>{{const a={{'Quit Claude':17}};return [a[cfg.label]??null,Object.hasOwn(a,cfg.label)];}};/*{pad}*/"),
                "const plugin=require('./node_modules/plugin/index.cjs');const view=require('./view.cjs'),local={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([...plugin.run(),view.menu.label,view.menu.title,local.label,local.title]));",
                false,
            ),
            (
                "r11_budget_properties_large",
                "node_modules/plugin/index.cjs",
                format!("const read=require('./helper_obj.cjs');const cfg=read.pick();exports.run=()=>{{const a={{'Quit Claude':17}};return [a[cfg.label]??null,Object.hasOwn(a,cfg.label)];}};/*{pad}*/"),
                "const plugin=require('./node_modules/plugin/index.cjs');const view=require('./view.cjs'),local={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([...plugin.run(),view.menu.label,view.menu.title,local.label,local.title]));",
                false,
            ),
            (
                "r11_budget_esm_conditional_large",
                "node_modules/plugin/index.mjs",
                format!("import cfg from '#data';export function run(){{const a={{'Quit Claude':17}};return [a[cfg.label]??null,Object.hasOwn(a,cfg.label)];}}/*{pad}*/"),
                "const plugin=require('./node_modules/plugin/index.mjs');const view=require('./view.cjs'),local={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([...plugin.run(),view.menu.label,view.menu.title,local.label,local.title]));",
                false,
            ),
        ] {
            let expected_post = if expect_conservative {
                serde_json::json!([17, true, "New Conversation", "New Conversation", "新建对话", "新建对话"])
            } else {
                serde_json::json!([17, true, "新建对话", "新建对话", "新建对话", "新建对话"])
            };
            let plan = run_case(
                case_name,
                &[
                    ("package.json", r#"{"type":"commonjs"}"#),
                    ("cfg.cjs", r#"module.exports={label:'Quit Claude'};"#),
                    ("view.cjs", r#"exports.menu={label:'New Conversation',title:'New Conversation'};"#),
                    (
                        "node_modules/plugin/package.json",
                        r##"{"type":"commonjs","imports":{"#data":{"import":"./yes.cjs","require":"./no.cjs"}}}"##,
                    ),
                    (plugin_rel, &plugin_body),
                    ("node_modules/plugin/yes.cjs", r#"module.exports=require('../../cfg.cjs');"#),
                    ("node_modules/plugin/no.cjs", r#"module.exports={label:'unused'};"#),
                    ("node_modules/plugin/helper.cjs", r#"module.exports=()=>require('../../cfg.cjs');"#),
                    ("node_modules/plugin/helper_obj.cjs", r#"exports.pick=()=>require('../../cfg.cjs');"#),
                    ("main.cjs", main_body),
                ],
                &[],
                "main.cjs",
                serde_json::json!([17, true, "New Conversation", "New Conversation", "New Conversation", "New Conversation"]),
                expected_post,
            );
            assert_eq!(plan.conservative_export_protection, expect_conservative);
        }

        for (case_name, entry, files, unpacked) in [
            (
                "r11_imports_query_and_hash_cjs",
                "main.cjs",
                vec![
                    (
                        "package.json",
                        r##"{"type":"commonjs","imports":{"#q":"./cfg.cjs?v=1","#h":"./cfg.cjs#v=1"}}"##,
                    ),
                    ("cfg.cjs", r#"module.exports={label:'Quit Claude'};"#),
                    (
                        "main.cjs",
                        r##"const a=require('#q'),b=require('#h');const t={'Quit Claude':17},menu={label:'New Conversation',title:'New Conversation'};const ok=t[a.label]===17&&t[b.label]===17&&Object.hasOwn(t,a.label)&&Object.hasOwn(t,b.label);console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"##,
                    ),
                ],
                vec![],
            ),
            (
                "r11_imports_query_and_hash_mjs",
                "main.mjs",
                vec![
                    (
                        "package.json",
                        r##"{"type":"commonjs","imports":{"#q":"./cfg.cjs?v=1","#h":"./cfg.cjs#v=1"}}"##,
                    ),
                    ("cfg.cjs", r#"module.exports={label:'Quit Claude'};"#),
                    (
                        "main.mjs",
                        r##"import a from '#q';import b from '#h';const t={'Quit Claude':17},menu={label:'New Conversation',title:'New Conversation'};const ok=t[a.label]===17&&t[b.label]===17&&Object.hasOwn(t,a.label)&&Object.hasOwn(t,b.label);console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"##,
                    ),
                ],
                vec![],
            ),
            (
                "r11_exports_invalid_first_fallback_cjs",
                "main.cjs",
                vec![
                    ("package.json", r#"{"type":"commonjs"}"#),
                    (
                        "node_modules/pkg/package.json",
                        r#"{"type":"commonjs","exports":["wrong","./cfg.cjs"]}"#,
                    ),
                    (
                        "node_modules/pkg/cfg.cjs",
                        r#"module.exports=require('../../cfg.cjs');"#,
                    ),
                    (
                        "node_modules/pkg/index.js",
                        r#"module.exports={label:'unused'};"#,
                    ),
                    ("cfg.cjs", r#"module.exports={label:'Quit Claude'};"#),
                    (
                        "main.cjs",
                        r#"const cfg=require('pkg');const t={'Quit Claude':17},menu={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([t[cfg.label]??null,Object.hasOwn(t,cfg.label),menu.label,menu.title]));"#,
                    ),
                ],
                vec![],
            ),
            (
                "r11_module_require_receiver_and_resolve_paths",
                "main.cjs",
                vec![
                    ("package.json", r#"{"type":"commonjs"}"#),
                    ("cfg.cjs", r#"module.exports={label:'unused'};"#),
                    ("sub/cfg.cjs", r#"module.exports={label:'Quit Claude'};"#),
                    ("sub/owner.cjs", r#"module.exports=module;"#),
                    (
                        "node_modules/pkg/index.js",
                        r#"module.exports={label:'unused'};"#,
                    ),
                    (
                        "sub/node_modules/pkg/index.js",
                        r#"module.exports=require('../../cfg.cjs');"#,
                    ),
                    (
                        "main.cjs",
                        r#"const other=require('./sub/owner.cjs');const c1=other.require('./cfg.cjs');const c2=module.require.call(other,'./cfg.cjs');const c3=module.require.bind(other)('./cfg.cjs');const c4=require(require.resolve('pkg',{paths:[require('node:path').join(__dirname,'sub')]}));const t={'Quit Claude':17},menu={label:'New Conversation',title:'New Conversation'};const ok=[c1,c2,c3,c4].every(c=>t[c.label]===17&&Object.hasOwn(t,c.label));console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"#,
                    ),
                ],
                vec![],
            ),
            (
                "r11_explicit_non_js_runtime_load_edges",
                "main.cjs",
                vec![
                    ("package.json", r#"{"type":"commonjs"}"#),
                    ("cfg.cjs", r#"module.exports={label:'Quit Claude'};"#),
                    (
                        "reader.txt",
                        r#"const cfg=require('./cfg.cjs');module.exports=()=>{const a={'Quit Claude':17};return [a[cfg.label]??null,Object.hasOwn(a,cfg.label)];};"#,
                    ),
                    (
                        "reader.css",
                        r#"const cfg=require('./cfg.cjs');module.exports=()=>{const a={'Quit Claude':17};return [a[cfg.label]??null,Object.hasOwn(a,cfg.label)];};"#,
                    ),
                    (
                        "reader.cts",
                        r#"const num: number = 17;const cfg=require('./cfg.cjs');module.exports=()=>{const a={'Quit Claude':num};return [a[cfg.label]??null,Object.hasOwn(a,cfg.label)];};"#,
                    ),
                    (
                        "README",
                        r#"const cfg=require('./cfg.cjs');module.exports=()=>{const a={'Quit Claude':17};return [a[cfg.label]??null,Object.hasOwn(a,cfg.label)];};"#,
                    ),
                    (
                        "main.cjs",
                        r#"const rs=[require('./reader.txt')(),require('./reader.css')(),require('./reader.cts')(),require('./README')()];const ok=rs.every(r=>r[0]===17&&r[1]===true);const menu={label:'New Conversation',title:'New Conversation'};console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"#,
                    ),
                ],
                vec![],
            ),
            (
                "r11_unpacked_metadata_preserves_local_menu_label_and_title",
                "main.cjs",
                vec![
                    ("package.json", r#"{"type":"commonjs"}"#),
                    (
                        "node_modules/bridge/index.js",
                        r#"module.exports=require('../../decoy.cjs');"#,
                    ),
                    (
                        "node_modules/bridge/live.cjs",
                        r#"module.exports=require('../../cfg.cjs');"#,
                    ),
                    ("cfg.cjs", r#"module.exports={label:'Quit Claude'};"#),
                    ("decoy.cjs", r#"module.exports={label:'decoy'};"#),
                    (
                        "main.cjs",
                        r#"const cfg=require('bridge');const t={'Quit Claude':17},menu={label:'New Conversation',title:'New Conversation'};const k=cfg.label;console.log(JSON.stringify([t[k]??null,Object.hasOwn(t,k),menu.label,menu.title]));"#,
                    ),
                ],
                vec![(
                    "node_modules/bridge/package.json",
                    r#"{"exports":"./live.cjs"}"#,
                )],
            ),
        ] {
            run_case(
                case_name,
                &files,
                &unpacked,
                entry,
                serde_json::json!([17, true, "New Conversation", "New Conversation"]),
                serde_json::json!([17, true, "新建对话", "新建对话"]),
            );
        }
    }

    #[test]
    fn dynamic_messages_do_not_mask_an_unavailable_main_ion_catalog() {
        let mut app = AsarFixtureBuilder::new();
        app.with_package_version("@ant/desktop", "19.56994.1")
            .add_text("resources/i18n/en-US.json", r#"{"DQTgg21B7g":"Show App"}"#);
        let (app, _) = app.build_bytes().unwrap();
        let pack = builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();
        for source in [None, Some(""), Some("{"), Some("[]"), Some("{}")] {
            let mut ion = AsarFixtureBuilder::new();
            ion.add_text("i18n/ja-JP.json", r#"{"sample":"設定"}"#)
                .add_text("i18n/dynamic/en-US.json", r#"{"abc1234567":"Try again"}"#);
            if let Some(raw) = source {
                ion.add_text("i18n/en-US.json", raw);
            }
            let (ion, _) = ion.build_bytes().unwrap();
            let plan = build_claude_asar_patch_plan(&app, Some(&ion), &pack).unwrap();
            assert!(plan.ion_catalog_unavailable());
            assert!(plan
                .patched_secondary_entries
                .iter()
                .any(|x| x.starts_with("i18n/dynamic/")));
            assert!(!plan
                .patched_secondary_entries
                .iter()
                .any(|x| x == "i18n/zh-Hans.json"));
        }
    }

    #[test]
    fn merges_official_app_i18n_catalogs_and_patches_ion_json_idempotently() {
        let mut primary = AsarFixtureBuilder::new();
        primary
            .with_package_version("@ant/desktop", "18.35363.2")
            .add_text(
                "resources/i18n/en-US.json",
                r#"{"DQTgg21B7g":"Show App","7fdcqxofEs":"Exit","3KbALjoPbx":"Claude needs to fix file ownership so auto-updates can work correctly."}"#,
            )
            .add_text(
                "resources/i18n/zh-Hans.json",
                r#"{"DQTgg21B7g":"显示应用","7fdcqxofEs":"退出"}"#,
            )
            .add_text(
                "resources/i18n/zh-Hant.json",
                r#"{"DQTgg21B7g":"顯示應用程式","7fdcqxofEs":"結束"}"#,
            );
        let (primary_bytes, _) = primary.build_bytes().unwrap();

        let mut secondary = AsarFixtureBuilder::new();
        secondary
            .add_text(
                "assets/v1/main.js",
                r#"const m = { defaultMessage: "Try again", label: "Settings" };"#,
            )
            .add_text(
                "i18n/en-US.json",
                r#"{"abc1234567":"Settings","def1234567":"Cancel","ghi1234567":"Try again"}"#,
            );
        let (secondary_bytes, _) = secondary.build_bytes().unwrap();

        let zh_cn = builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();
        let plan1 =
            build_claude_asar_patch_plan(&primary_bytes, Some(&secondary_bytes), &zh_cn).unwrap();
        assert!(!plan1.ion_catalog_unavailable());
        assert_eq!(plan1.primary_stats.replaced_count, 3);
        assert_eq!(
            plan1.patched_primary_entries,
            vec!["resources/i18n/en-US.json"]
        );
        // JS replaces "Try again" (1), skips protected "Settings"; JSON replaces all 3 including protected "Settings"/"Cancel"!
        assert_eq!(plan1.secondary_stats.as_ref().unwrap().replaced_count, 4);

        let patched_primary =
            asar_core::patch_asar_with_spec(primary_bytes, &plan1.primary_spec).unwrap();
        let patched_secondary = asar_core::patch_asar_with_spec(
            secondary_bytes,
            plan1.secondary_spec.as_ref().unwrap(),
        )
        .unwrap();

        let parsed_p = parse_asar_bytes(patched_primary.bytes.clone()).unwrap();
        let en_after: serde_json::Value = serde_json::from_str(
            &parsed_p
                .read_entry_utf8("resources/i18n/en-US.json")
                .unwrap(),
        )
        .unwrap();
        assert_eq!(en_after["DQTgg21B7g"], "显示应用");
        assert_eq!(en_after["7fdcqxofEs"], "退出");
        assert_eq!(
            en_after["3KbALjoPbx"],
            "Claude 需要修复文件所有权以确保自动更新正常工作。"
        );

        let parsed_s = parse_asar_bytes(patched_secondary.bytes.clone()).unwrap();
        let js_after = parsed_s.read_entry_utf8("assets/v1/main.js").unwrap();
        assert!(js_after.contains(r#"defaultMessage: "重试""#));
        assert!(js_after.contains(r#"label: "Settings""#));
        let ion_after: serde_json::Value =
            serde_json::from_str(&parsed_s.read_entry_utf8("i18n/en-US.json").unwrap()).unwrap();
        assert_eq!(ion_after["abc1234567"], "设置");
        assert_eq!(ion_after["def1234567"], "取消");
        assert_eq!(ion_after["ghi1234567"], "重试");

        // Repeat with zh-CN is 100% zero-rewrite idempotent!
        let plan2 = build_claude_asar_patch_plan(
            &patched_primary.bytes,
            Some(&patched_secondary.bytes),
            &zh_cn,
        )
        .unwrap();
        assert!(plan2.primary_spec.is_empty());
        assert!(plan2.secondary_spec.as_ref().unwrap().is_empty());
        assert_eq!(plan2.primary_stats.replaced_count, 0);
        assert_eq!(plan2.primary_stats.already_localized_count, 3);
        assert_eq!(plan2.secondary_stats.as_ref().unwrap().replaced_count, 0);
        assert_eq!(
            plan2
                .secondary_stats
                .as_ref()
                .unwrap()
                .already_localized_count,
            4
        );

        // Switching to zh-TW cleanly merges official zh-Hant.json!
        let zh_tw = traditional_pack();
        let plan_tw = build_claude_asar_patch_plan(
            &patched_primary.bytes,
            Some(&patched_secondary.bytes),
            &zh_tw,
        )
        .unwrap();
        let patched_tw =
            asar_core::patch_asar_with_spec(patched_primary.bytes, &plan_tw.primary_spec).unwrap();
        let parsed_tw = parse_asar_bytes(patched_tw.bytes).unwrap();
        let en_tw: serde_json::Value = serde_json::from_str(
            &parsed_tw
                .read_entry_utf8("resources/i18n/en-US.json")
                .unwrap(),
        )
        .unwrap();
        assert_eq!(en_tw["DQTgg21B7g"], "顯示應用程式");
        assert_eq!(en_tw["7fdcqxofEs"], "結束");
    }

    #[test]
    fn patches_claude_language_whitelist_and_keyed_json_catalog_idempotently() {
        // Claude exposes a script-level catalog for both Traditional Chinese regions.
        assert_eq!(claude_runtime_locale(PackLocale::ZhHk), "zh-Hant");
        let mut primary = AsarFixtureBuilder::new();
        primary
            .with_package_version("@ant/desktop", "18.35363.2")
            .add_text("resources/i18n/en-US.json", r#"{"DQTgg21B7g":"Show App"}"#)
            .add_text(
                "resources/i18n/zh-Hans.json",
                r#"{"DQTgg21B7g":"显示应用"}"#,
            );
        let (primary_bytes, _) = primary.build_bytes().unwrap();

        let whitelist = r#"["en-US","de-DE","fr-FR","ko-KR","ja-JP","es-419","es-ES","it-IT","hi-IN","pt-BR","id-ID"]"#;
        let mut secondary = AsarFixtureBuilder::new();
        secondary
            .add_text(
                "index.html",
                format!(
                    r#"<!doctype html><script>const a={whitelist};const b={whitelist};</script>"#
                ),
            )
            .add_text(
                "assets/v1/shared-0.js",
                format!(r#"const langs={whitelist};const btn={{label:"Try again"}};"#),
            )
            .add_text(
                "i18n/en-US.json",
                r#"{"customKey1":"Unique frontend prompt","abc1234567":"Settings"}"#,
            );
        let (secondary_bytes, _) = secondary.build_bytes().unwrap();

        let mut zh_cn = builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();
        zh_cn
            .json_catalog
            .insert("customKey1".into(), "专属前端提示".into());

        let plan1 =
            build_claude_asar_patch_plan(&primary_bytes, Some(&secondary_bytes), &zh_cn).unwrap();
        let patched_s1 = asar_core::patch_asar_with_spec(
            secondary_bytes,
            plan1.secondary_spec.as_ref().unwrap(),
        )
        .unwrap();
        let parsed_s1 = parse_asar_bytes(patched_s1.bytes.clone()).unwrap();
        let html_after = parsed_s1.read_entry_utf8("index.html").unwrap();
        assert_eq!(html_after.matches(r#","zh-Hans"]"#).count(), 2);
        let js_after = parsed_s1.read_entry_utf8("assets/v1/shared-0.js").unwrap();
        assert!(js_after.contains(r#","zh-Hans"]"#));
        assert!(js_after.contains(r#"label:"重试""#));
        let zh_hans_json: serde_json::Value =
            serde_json::from_str(&parsed_s1.read_entry_utf8("i18n/zh-Hans.json").unwrap()).unwrap();
        assert_eq!(zh_hans_json["customKey1"], "专属前端提示");
        assert_eq!(zh_hans_json["abc1234567"], "设置");

        // Second pass must be a true zero-rewrite no-op!
        let patched_p1 =
            asar_core::patch_asar_with_spec(primary_bytes, &plan1.primary_spec).unwrap();
        let plan2 =
            build_claude_asar_patch_plan(&patched_p1.bytes, Some(&patched_s1.bytes), &zh_cn)
                .unwrap();
        assert!(plan2.primary_spec.is_empty());
        assert!(plan2.secondary_spec.as_ref().unwrap().is_empty());

        // Switching locale to zh-TW cleanly updates whitelist to zh-Hant and emits i18n/zh-Hant.json!
        let mut zh_tw = traditional_pack();
        zh_tw
            .json_catalog
            .insert("customKey1".into(), "專屬前端提示".into());
        let plan_tw =
            build_claude_asar_patch_plan(&patched_p1.bytes, Some(&patched_s1.bytes), &zh_tw)
                .unwrap();
        let patched_s_tw = asar_core::patch_asar_with_spec(
            patched_s1.bytes,
            plan_tw.secondary_spec.as_ref().unwrap(),
        )
        .unwrap();
        let parsed_s_tw = parse_asar_bytes(patched_s_tw.bytes).unwrap();
        assert_eq!(
            parsed_s_tw
                .read_entry_utf8("index.html")
                .unwrap()
                .matches(r#","zh-Hant"]"#)
                .count(),
            2
        );
        let zh_hant_json: serde_json::Value =
            serde_json::from_str(&parsed_s_tw.read_entry_utf8("i18n/zh-Hant.json").unwrap())
                .unwrap();
        assert_eq!(zh_hant_json["customKey1"], "專屬前端提示");
    }
}
