//! Codex Desktop ASAR localization planner:
//! 1. Safe Statsig `enable_i18n` gate patching (aborts cleanly on any ambiguous occurrence)
//! 2. Shared pure-Rust JS token-stream structural string literal scanner (`i18n_pack::js_patch`)
//!    for native menu & shell strings using verified `i18n-pack` dictionaries while strictly
//!    avoiding structural traps (comments, regex literals, imports/requires, object keys,
//!    property-key lookups/calls, `icon`/`role`/`type` property values, and protected JS literals).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeMap, HashMap, HashSet};

use asar_core::{parse_asar_bytes, AsarPatchSpec, ParsedAsar};
use i18n_pack::js_module_resolver::{
    extract_imports_bare_packages, is_readonly_js_consumer_candidate, normalize_archive_rel_path,
    ArchiveModuleIndex, ResolveOutcome,
};
pub use i18n_pack::js_patch::JsLiteralPatchStats;
use i18n_pack::js_patch::{
    extract_module_loader_hints, patch_enable_i18n_gate_ast, patch_enable_i18n_gate_modules_ast,
    patch_js_menu_literals_with_options, prioritize_nm_candidates,
    scan_over_budget_readonly_imports, visit_js_module_patches, ArchiveAnalysisLimits,
    ArchiveJsModule, JsPatchOptions, OverBudgetReadonlyScan,
};
use i18n_pack::{lint_pack, LocalizationPack};
use serde::{Deserialize, Serialize};
use std::path::Path;

use crate::{CodexError, Result};

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum I18nGateStatus {
    Missing,
    AlreadyEnabled,
    Patched,
    Ambiguous,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct I18nGateResult {
    pub status: I18nGateStatus,
    pub changed_count: usize,
    pub recognized_count: usize,
    pub ambiguous_count: usize,
}

#[derive(Debug, Clone)]
pub struct CodexAsarPatchPlan {
    pub spec: AsarPatchSpec,
    pub i18n_gate: I18nGateResult,
    pub menu_stats: JsLiteralPatchStats,
    pub patched_entries: Vec<String>,
    pub analysis_degradations: Vec<String>,
    pub conservative_export_protection: bool,
    pub pack_version: String,
    pub pack_sha256: String,
}

/// Safely rewrite Statsig `get("enable_i18n", false)` / `get("enable_i18n", !1)` fallbacks via
/// standard ECMAScript AST inspection (`i18n_pack::js_patch::patch_enable_i18n_gate_ast`).
/// Rewrites a recognized boolean fallback on a verified gate receiver. Ordinary caches keep
/// their original calls. An unresolved receiver or fallback makes the plan ambiguous.
pub fn patch_i18n_gate_source(source: &str) -> (I18nGateResult, String) {
    let (scan, patched) = patch_enable_i18n_gate_ast(source);
    let status = if scan.ambiguous_count > 0 {
        I18nGateStatus::Ambiguous
    } else if scan.recognized_count == 0 {
        I18nGateStatus::Missing
    } else if scan.changed_count > 0 {
        I18nGateStatus::Patched
    } else {
        I18nGateStatus::AlreadyEnabled
    };
    (
        I18nGateResult {
            status,
            changed_count: scan.changed_count,
            recognized_count: scan.recognized_count,
            ambiguous_count: scan.ambiguous_count,
        },
        patched,
    )
}

/// Lexically and structurally scan JS source and safely replace only non-structural string
/// literals present in `dictionary`, delegating to the shared `i18n_pack::js_patch` engine.
pub fn patch_js_menu_literals(
    source: &str,
    dictionary: &BTreeMap<String, String>,
) -> (JsLiteralPatchStats, String) {
    patch_js_menu_literals_with_options(source, dictionary, &JsPatchOptions::default())
}

const MAX_READONLY_NM_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_OVER_BUDGET_SCAN_BYTES: usize = 32 * 1024 * 1024;
const FULL_LOAD_NM_THRESHOLD: usize = 64;
const MAX_DEMAND_NM_FILES: usize = 256;

fn is_js_file_path(relative_path: &str) -> bool {
    let lower = relative_path.to_ascii_lowercase();
    lower.ends_with(".js") || lower.ends_with(".mjs") || lower.ends_with(".cjs")
}

fn is_node_modules_path(relative_path: &str) -> bool {
    let lower = relative_path.to_ascii_lowercase();
    lower.starts_with("node_modules/") || lower.contains("/node_modules/")
}

fn is_package_json_path(relative_path: &str) -> bool {
    let lower = relative_path.to_ascii_lowercase();
    lower == "package.json" || lower.ends_with("/package.json")
}

fn node_modules_package_name(relative_path: &str) -> Option<String> {
    let norm = relative_path.replace('\\', "/");
    let after_nm = norm.rsplit_once("node_modules/").map(|(_, rest)| rest)?;
    let mut segs = after_nm.split('/').filter(|s| !s.is_empty());
    let first = segs.next()?;
    if first.starts_with('@') {
        let second = segs.next()?;
        Some(format!("{first}/{second}"))
    } else {
        Some(first.to_owned())
    }
}

/// Build a complete, self-checked `AsarPatchSpec` for Codex Desktop `app.asar`:
/// - Validates `pack` via `i18n_pack::lint_pack`
/// - Applies `enable_i18n` Statsig gate patching (refusing immediately on any ambiguity)
/// - Applies lexically guarded menu/UI string replacements from `pack`
pub fn build_codex_asar_patch_spec(
    asar_bytes: &[u8],
    pack: &LocalizationPack,
) -> Result<CodexAsarPatchPlan> {
    plan_codex(pack, &asar_core::memory_replacement, || {
        Ok(parse_asar_bytes(asar_bytes.to_vec())?)
    })
}

pub fn plan_codex_asar_file(
    path: &Path,
    pack: &LocalizationPack,
    sink: &asar_core::ReplacementSink<'_>,
) -> Result<CodexAsarPatchPlan> {
    plan_codex(pack, sink, || Ok(asar_core::open_header(path)?))
}

fn plan_codex(
    pack: &LocalizationPack,
    sink: &asar_core::ReplacementSink<'_>,
    open: impl FnOnce() -> Result<ParsedAsar>,
) -> Result<CodexAsarPatchPlan> {
    if pack.app != i18n_pack::TargetApp::Codex {
        return Err(CodexError::InvalidPack(format!(
            "期望 Codex 词库，实际收到 {:?}。",
            pack.app
        )));
    }
    let lint = lint_pack(pack);
    if !lint.ok {
        let detail = lint
            .issues
            .first()
            .map(|i| i.message.clone())
            .unwrap_or_default();
        return Err(CodexError::InvalidPack(format!(
            "Codex 词库质检未通过（{} 项错误）: {detail}",
            lint.error_count
        )));
    }

    let mut dictionary = BTreeMap::new();
    for entry in &pack.entries {
        if entry.static_js {
            dictionary.insert(entry.source.clone(), entry.target.clone());
        }
    }

    let parsed = open()?;
    if let Some(plan) = crate::native_menu::reviewed_menu(&parsed, pack, &dictionary, sink)? {
        return Ok(plan);
    }
    let entries = parsed.list_entries()?;

    let mut spec = AsarPatchSpec::for_archive(&parsed);
    let mut patched_entries = Vec::new();
    let mut gate_changed = 0usize;
    let mut gate_recognized = 0usize;
    let mut menu_stats = JsLiteralPatchStats::default();

    let mut package_jsons: BTreeMap<String, String> = BTreeMap::new();

    let mut after_gate_modules: Vec<ArchiveJsModule> = Vec::new();
    let mut nm_candidates: Vec<(String, usize)> = Vec::new();
    let mut other_entries: HashMap<String, (String, usize, bool, bool)> = HashMap::new();
    let mut limits = ArchiveAnalysisLimits::default();

    for entry in entries {
        let is_pkg_json = is_package_json_path(&entry.relative_path);
        let is_patchable_js = is_js_file_path(&entry.relative_path);
        let is_readonly_js =
            !is_patchable_js && is_readonly_js_consumer_candidate(&entry.relative_path);
        if entry.unpacked || entry.is_symlink {
            let kind = if entry.unpacked {
                "unpacked"
            } else {
                "symlink"
            };
            if is_pkg_json {
                limits
                    .omitted_package_jsons
                    .insert(entry.relative_path.clone());
                if let Some(pkg) = node_modules_package_name(&entry.relative_path) {
                    limits.omitted_readonly_pkgs.insert(pkg);
                }
                limits
                    .degraded_reasons
                    .push(format!("{}:{kind}_package_json", entry.relative_path));
            } else if is_patchable_js || is_readonly_js {
                if let Some(pkg) = node_modules_package_name(&entry.relative_path) {
                    limits.omitted_readonly_pkgs.insert(pkg);
                }
                limits
                    .omitted_readonly_paths
                    .insert(entry.relative_path.clone());
                limits
                    .degraded_reasons
                    .push(format!("{}:{kind}", entry.relative_path));
            } else {
                other_entries.insert(
                    normalize_archive_rel_path(&entry.relative_path),
                    (
                        entry.relative_path,
                        entry.size,
                        entry.unpacked,
                        entry.is_symlink,
                    ),
                );
            }
            continue;
        }
        if is_pkg_json {
            if let Ok(raw) = parsed.read_entry_utf8(&entry.relative_path) {
                package_jsons.insert(entry.relative_path, raw);
            } else {
                limits
                    .omitted_package_jsons
                    .insert(entry.relative_path.clone());
                if let Some(pkg) = node_modules_package_name(&entry.relative_path) {
                    limits.omitted_readonly_pkgs.insert(pkg);
                }
                limits
                    .degraded_reasons
                    .push(format!("{}:unreadable_package_json", entry.relative_path));
            }
            continue;
        }
        if !is_patchable_js && !is_readonly_js {
            other_entries.insert(
                normalize_archive_rel_path(&entry.relative_path),
                (entry.relative_path, entry.size, false, false),
            );
            continue;
        }
        if is_node_modules_path(&entry.relative_path) {
            if entry.size <= MAX_READONLY_NM_FILE_BYTES {
                nm_candidates.push((entry.relative_path, entry.size));
            } else {
                let bounded = (entry.size <= MAX_OVER_BUDGET_SCAN_BYTES)
                    .then(|| parsed.read_entry_utf8(&entry.relative_path).ok())
                    .flatten()
                    .and_then(|raw| match scan_over_budget_readonly_imports(&raw) {
                        OverBudgetReadonlyScan::BoundedStaticImports(specs) => Some(specs),
                        OverBudgetReadonlyScan::Unbounded => None,
                    });
                limits
                    .omitted_readonly_paths
                    .insert(entry.relative_path.clone());
                if let Some(specs) = bounded {
                    limits
                        .bounded_omitted_imports
                        .insert(entry.relative_path.clone(), specs);
                    limits.degraded_reasons.push(format!(
                        "{}:size_budget_bounded_imports",
                        entry.relative_path
                    ));
                } else {
                    if let Some(pkg) = node_modules_package_name(&entry.relative_path) {
                        limits.omitted_readonly_pkgs.insert(pkg);
                    }
                    limits
                        .degraded_reasons
                        .push(format!("{}:size_budget_exceeded", entry.relative_path));
                }
            }
            continue;
        }
        if is_readonly_js {
            if entry.size <= MAX_READONLY_NM_FILE_BYTES {
                if let Ok(raw) = parsed.read_entry_utf8(&entry.relative_path) {
                    after_gate_modules.push(ArchiveJsModule {
                        relative_path: entry.relative_path,
                        source: raw,
                        read_only: true,
                    });
                }
            } else {
                let bounded = (entry.size <= MAX_OVER_BUDGET_SCAN_BYTES)
                    .then(|| parsed.read_entry_utf8(&entry.relative_path).ok())
                    .flatten()
                    .and_then(|raw| match scan_over_budget_readonly_imports(&raw) {
                        OverBudgetReadonlyScan::BoundedStaticImports(specs) => Some(specs),
                        OverBudgetReadonlyScan::Unbounded => None,
                    });
                limits
                    .omitted_readonly_paths
                    .insert(entry.relative_path.clone());
                if let Some(specs) = bounded {
                    limits
                        .bounded_omitted_imports
                        .insert(entry.relative_path.clone(), specs);
                    limits.degraded_reasons.push(format!(
                        "{}:size_budget_bounded_imports",
                        entry.relative_path
                    ));
                } else {
                    limits
                        .degraded_reasons
                        .push(format!("{}:size_budget_exceeded", entry.relative_path));
                }
            }
            continue;
        }
        let Ok(raw) = parsed.read_entry_utf8(&entry.relative_path) else {
            continue;
        };

        after_gate_modules.push(ArchiveJsModule {
            relative_path: entry.relative_path,
            source: raw,
            read_only: false,
        });
    }

    // Demand-load `node_modules/` JS files as read-only analysis context, prioritizing each
    // package's `"main"`/`"exports"`/root `index.*` and recording any omitted packages/files so
    // the analyzer fails closed on app exports whenever a referenced package was truncated.
    if nm_candidates.len() <= FULL_LOAD_NM_THRESHOLD {
        for (rel_path, _) in nm_candidates {
            if let Ok(raw) = parsed.read_entry_utf8(&rel_path) {
                after_gate_modules.push(ArchiveJsModule {
                    relative_path: rel_path,
                    source: raw,
                    read_only: true,
                });
            } else {
                if let Some(pkg) = node_modules_package_name(&rel_path) {
                    limits.omitted_readonly_pkgs.insert(pkg);
                }
                limits.omitted_readonly_paths.insert(rel_path);
            }
        }
    } else {
        prioritize_nm_candidates(&mut nm_candidates, &package_jsons);
        let mut wanted_pkgs: HashSet<String> = extract_imports_bare_packages(&package_jsons)
            .into_iter()
            .collect();
        let mut any_dynamic_loader = false;
        for m in &after_gate_modules {
            let hints = extract_module_loader_hints(&m.source);
            if hints.has_dynamic_loader {
                any_dynamic_loader = true;
            }
            for pkg in hints.packages {
                wanted_pkgs.insert(pkg);
            }
        }
        let mut loaded_nm: HashSet<String> = HashSet::new();
        let mut loaded_count = 0usize;
        let mut progress = true;
        while progress && loaded_count < MAX_DEMAND_NM_FILES {
            progress = false;
            let mut next_pkgs: Vec<String> = Vec::new();
            for (rel_path, _) in &nm_candidates {
                if loaded_count >= MAX_DEMAND_NM_FILES {
                    break;
                }
                if loaded_nm.contains(rel_path) {
                    continue;
                }
                let Some(pkg) = node_modules_package_name(rel_path) else {
                    continue;
                };
                if !wanted_pkgs.contains(&pkg) {
                    continue;
                }
                loaded_nm.insert(rel_path.clone());
                if let Ok(raw) = parsed.read_entry_utf8(rel_path) {
                    let hints = extract_module_loader_hints(&raw);
                    if hints.has_dynamic_loader {
                        any_dynamic_loader = true;
                    }
                    for dep in hints.packages {
                        if !wanted_pkgs.contains(&dep) {
                            next_pkgs.push(dep);
                        }
                    }

                    after_gate_modules.push(ArchiveJsModule {
                        relative_path: rel_path.clone(),
                        source: raw,
                        read_only: true,
                    });
                    loaded_count += 1;
                    progress = true;
                } else {
                    limits.omitted_readonly_pkgs.insert(pkg);
                    limits.omitted_readonly_paths.insert(rel_path.clone());
                }
            }
            for dep in next_pkgs {
                wanted_pkgs.insert(dep);
            }
        }
        let mut any_unloaded_nm = false;
        for (rel_path, _) in &nm_candidates {
            if !loaded_nm.contains(rel_path) {
                any_unloaded_nm = true;
                if let Some(pkg) = node_modules_package_name(rel_path) {
                    if wanted_pkgs.contains(&pkg) {
                        limits.omitted_readonly_pkgs.insert(pkg);
                        limits.omitted_readonly_paths.insert(rel_path.clone());
                    }
                }
            }
        }
        if any_dynamic_loader && (any_unloaded_nm || !limits.omitted_readonly_pkgs.is_empty()) {
            limits.has_unloaded_nm_for_dynamic = true;
        }
    }

    // Explicit runtime load edges override general non-JS filename filtering (e.g. `.txt`, `.css`,
    // `README`): resolve and load any explicitly required/imported archive file as read-only context.
    if !other_entries.is_empty() {
        let mut explicit_index = ArchiveModuleIndex::new(false);
        let mut loaded_norm: HashSet<String> = HashSet::new();
        for m in &after_gate_modules {
            let norm = normalize_archive_rel_path(&m.relative_path);
            explicit_index.add_file(&norm);
            loaded_norm.insert(norm);
        }
        for norm in other_entries.keys() {
            explicit_index.add_file(norm);
        }
        for (pkg_p, raw) in &package_jsons {
            explicit_index.add_package_json(pkg_p, raw);
        }
        let mut scan_idx = 0usize;
        while scan_idx < after_gate_modules.len() {
            let dir = normalize_archive_rel_path(&after_gate_modules[scan_idx].relative_path)
                .rsplit_once('/')
                .map(|(d, _)| d.to_owned())
                .unwrap_or_default();
            let hints = extract_module_loader_hints(&after_gate_modules[scan_idx].source);
            for (spec, is_esm) in hints.explicit_specs {
                if let ResolveOutcome::Found(target) =
                    explicit_index.resolve_specifier(&dir, &spec, is_esm)
                {
                    let norm_t = normalize_archive_rel_path(&target);
                    if loaded_norm.contains(&norm_t) {
                        continue;
                    }
                    if let Some((rel_path, size, unpacked, is_symlink)) =
                        other_entries.get(&norm_t).cloned()
                    {
                        loaded_norm.insert(norm_t);
                        if unpacked || is_symlink {
                            let kind = if unpacked { "unpacked" } else { "symlink" };
                            limits.omitted_readonly_paths.insert(rel_path.clone());
                            limits.degraded_reasons.push(format!("{rel_path}:{kind}"));
                        } else if size <= MAX_READONLY_NM_FILE_BYTES {
                            if let Ok(raw) = parsed.read_entry_utf8(&rel_path) {
                                after_gate_modules.push(ArchiveJsModule {
                                    relative_path: rel_path,
                                    source: raw,
                                    read_only: true,
                                });
                            } else {
                                limits.omitted_readonly_paths.insert(rel_path);
                            }
                        } else {
                            let bounded = (size <= MAX_OVER_BUDGET_SCAN_BYTES)
                                .then(|| parsed.read_entry_utf8(&rel_path).ok())
                                .flatten()
                                .and_then(|raw| match scan_over_budget_readonly_imports(&raw) {
                                    OverBudgetReadonlyScan::BoundedStaticImports(specs) => {
                                        Some(specs)
                                    }
                                    OverBudgetReadonlyScan::Unbounded => None,
                                });
                            limits.omitted_readonly_paths.insert(rel_path.clone());
                            if let Some(specs) = bounded {
                                limits
                                    .bounded_omitted_imports
                                    .insert(rel_path.clone(), specs);
                                limits
                                    .degraded_reasons
                                    .push(format!("{rel_path}:size_budget_bounded_imports"));
                            } else {
                                limits
                                    .degraded_reasons
                                    .push(format!("{rel_path}:size_budget_exceeded"));
                            }
                        }
                    }
                }
            }
            scan_idx += 1;
        }
    }

    // Run archive-wide M2.1 Statsig `enable_i18n` gate analysis AFTER all writable + read-only
    // archive modules are loaded so cross-module receivers (e.g. `require('./read.cjs')`) and
    // escaped string literals (`"enable_\x6918n"`) are resolved accurately.
    let mut gate_changed_paths = std::collections::BTreeSet::new();
    let gate_results =
        patch_enable_i18n_gate_modules_ast(&after_gate_modules, &package_jsons, &limits);
    for (m, (gate_scan, updated)) in after_gate_modules.iter_mut().zip(gate_results) {
        if m.read_only {
            continue;
        }
        if gate_scan.ambiguous_count > 0 {
            return Err(CodexError::AmbiguousI18nGate(gate_scan.ambiguous_count));
        }
        gate_changed += gate_scan.changed_count;
        gate_recognized += gate_scan.recognized_count;
        if updated != m.source {
            gate_changed_paths.insert(m.relative_path.clone());
            m.source = updated;
        }
    }

    let conservative_export_protection = visit_js_module_patches(
        &after_gate_modules,
        &package_jsons,
        &dictionary,
        &JsPatchOptions::default(),
        &limits,
        |idx, stats, replacement| {
            let module = &after_gate_modules[idx];
            if module.read_only {
                return Ok::<(), CodexError>(());
            }
            menu_stats.replaced_count += stats.replaced_count;
            menu_stats.already_localized_count += stats.already_localized_count;
            menu_stats.skipped_trap_count += stats.skipped_trap_count;
            let changed = replacement.or_else(|| {
                gate_changed_paths
                    .contains(&module.relative_path)
                    .then(|| module.source.clone())
            });
            if let Some(body) = changed {
                patched_entries.push(module.relative_path.clone());
                spec.replace_output(module.relative_path.clone(), body.into_bytes(), sink)?;
            }
            Ok(())
        },
    )?;

    let gate_status = if gate_recognized == 0 {
        I18nGateStatus::Missing
    } else if gate_changed > 0 {
        I18nGateStatus::Patched
    } else {
        I18nGateStatus::AlreadyEnabled
    };

    if gate_status == I18nGateStatus::Missing
        && menu_stats.replaced_count == 0
        && menu_stats.already_localized_count == 0
    {
        // Gate-free clients can still use the official locale via localeOverride.
        let Some((_, native)) = crate::native_menu::native_locale(&parsed, pack) else {
            return Err(CodexError::NoPatchTargetsFound);
        };
        menu_stats.already_localized_count = native.len();
    }

    let pack_sha256 = pack
        .fingerprint_sha256()
        .map_err(|e| CodexError::InvalidPack(e.to_string()))?;

    Ok(CodexAsarPatchPlan {
        spec,
        i18n_gate: I18nGateResult {
            status: gate_status,
            changed_count: gate_changed,
            recognized_count: gate_recognized,
            ambiguous_count: 0,
        },
        menu_stats,
        patched_entries,
        analysis_degradations: limits.degraded_reasons,
        conservative_export_protection,
        pack_version: pack.pack_version.clone(),
        pack_sha256,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_lexical_scanner_translates_menu_labels_and_avoids_structural_traps() {
        let mut dict = BTreeMap::new();
        dict.insert("New Thread".into(), "新建对话".into());
        dict.insert("Quit Codex".into(), "退出 Codex".into());
        dict.insert("Settings".into(), "设置".into()); // protected structural literal!

        let src = r#"
// New Thread comment must stay intact
/* Quit Codex block comment */
import x from "New Thread";
const mod = require("Quit Codex");
const re = /"New Thread"/g;
if (item.role === "Quit Codex" || label !== "New Thread") { console.log(1); }
const menu = [
  { role: "Quit Codex", icon: "New Thread", label: "New Thread" },
  { type: "Quit Codex", label: cond ? "New Thread" : "Quit Codex" },
  { "New Thread": "Settings", title: "Quit Codex" },
];
"#;

        let (stats, patched) = patch_js_menu_literals(src, &dict);
        // Only the 4 genuine UI values should be replaced:
        // label: "New Thread", ternary "New Thread", ternary "Quit Codex", title: "Quit Codex"
        assert_eq!(stats.replaced_count, 4);
        assert!(stats.skipped_trap_count >= 7);
        assert!(patched.contains("// New Thread comment must stay intact"));
        assert!(patched.contains("/* Quit Codex block comment */"));
        assert!(patched.contains(r#"import x from "New Thread";"#));
        assert!(patched.contains(r#"require("Quit Codex")"#));
        assert!(patched.contains(r#"const re = /"New Thread"/g;"#));
        assert!(patched.contains(r#"if (item.role === "Quit Codex" || label !== "New Thread")"#));
        assert!(patched.contains(r#"role: "Quit Codex", icon: "New Thread", label: "新建对话""#));
        assert!(patched.contains(r#"type: "Quit Codex", label: cond ? "新建对话" : "退出 Codex""#));
        assert!(patched.contains(r#"{ "New Thread": "Settings", title: "退出 Codex" }"#));
    }

    #[test]
    fn codex_js_scanner_preserves_property_lookups_and_conditional_subscripts_at_runtime() {
        let mut dict = BTreeMap::new();
        dict.insert("Quit Codex".into(), "退出 Codex".into());
        dict.insert("New Thread".into(), "新建对话".into());

        let js = r#"
const items = { "Quit Codex": 7 };
const flag = true;
const val = items["Quit Codex"];
const optVal = items?.["Quit Codex"];
const parenOptVal = items?.[("Quit Codex")];
const hasOwnCheck = Object.hasOwn(items, "Quit Codex");
const hasOwnParenCheck = (Object.hasOwn)(items, "Quit Codex");
const hasOwnCommaParenCheck = (0, Object.hasOwn)(items, "Quit Codex");
const hasOwnApplyCheck = Object.hasOwn.apply(Object, [items, "Quit Codex"]);
const hasOwnApplyArrayOfCheck = Object.hasOwn.apply(Object, Array.of(items, "Quit Codex"));
const hasOwnApplyConcatCheck = Object.hasOwn.apply(Object, [items].concat("Quit Codex"));
const hasOwnApplySliceCheck = Object.hasOwn.apply(Object, [null, items, "Quit Codex"].slice(1));
const hasOwnApplyParenSliceCheck = Object.hasOwn.apply(Object, ([null, items, "Quit Codex"]).slice(1));
const hasOwnApplyDoubleParenSliceCheck = Object.hasOwn.apply(Object, (([null, items, "Quit Codex"])).slice(1));
const hasOwnApplyCommaSliceCheck = Object.hasOwn.apply(Object, (0, [null, items, "Quit Codex"]).slice(1));
const hasOwnApplyReverseCheck = Object.hasOwn.apply(Object, ["Quit Codex", items].reverse());
const hasOwnApplyFromMapCheck = Object.hasOwn.apply(Object, Array.from([items, null], (v, i) => (i ? "Quit Codex" : v)));
const hasOwnApplyArrayLikeCheck = Object.hasOwn.apply(Object, { 0: items, 1: "Quit Codex", length: 2 });
const hasOwnSpreadRegexCommaCheck = Object.hasOwn(...[/,/.test(",") ? items : {}], "Quit Codex");
const hasOwnSpreadRegexBracketCheck = Object.hasOwn(...[/]/.test("]") ? items : {}], "Quit Codex");
const hasOwnSpreadTemplateCommaCheck = Object.hasOwn(...[`${1, 2}` ? items : {}], "Quit Codex");
const hasOwnSpreadCommaParenCheck = Object.hasOwn(...([/,/], [items, "Quit Codex"]));
const hasOwnBindSplitCheck = Object.hasOwn.bind(Object, items)("Quit Codex");
const hasOwnBindDeferredCheck = Object.hasOwn.bind(Object)(items, "Quit Codex");
const hasOwnBindFullCheck = Object.hasOwn.bind(Object, items, "Quit Codex")();
const hasOwnBindApplyCheck = Object.hasOwn.bind(Object, items).apply(null, ["Quit Codex"]);
const hasOwnBindCallCheck = Object.hasOwn.bind(Object, items).call(null, "Quit Codex");
const hasOwnDoubleBindCheck = Object.hasOwn.bind(Object).bind(null, items)("Quit Codex");
const hasOwnReflectApplyBindCheck = Reflect.apply(Object.hasOwn.bind(Object, items), null, ["Quit Codex"]);
const parenInCheck = ("Quit Codex") in items;
let forHeaderInCheck = false;
for (let k = 0; k < 1 && "Quit Codex" in items; k++) { forHeaderInCheck = true; }
const hasOwnSpreadArrayOfCheck = Object.hasOwn(...Array.of(items, "Quit Codex"));
const hasOwnSpreadArrayLitCheck = Object.hasOwn(...[items, "Quit Codex"]);
const hasOwnCallSpreadCheck = Object.hasOwn.call(Object, ...Array.of(items, "Quit Codex"));
const hasOwnReflectApplyCheck = Reflect.apply(Object.hasOwn, Object, [items, "Quit Codex"]);
const hasOwnReflectApplyArrayOfCheck = Reflect.apply(Object.hasOwn, Object, Array.of(items, "Quit Codex"));
const hasOwnProtoApplyCheck = Object.prototype.hasOwnProperty.apply(items, ["Quit Codex"]);
const hasOwnOptCallCheck = Object.hasOwn?.(items, "Quit Codex");
const hasOwnNestedStringCheck = Object.hasOwn(items, String("Quit Codex"));
const hasOwnOptNestedStringCheck = Object.hasOwn?.(items, String("Quit Codex"));
const hasOwnBracketOptCheck = Object["hasOwn"]?.(items, String("Quit Codex"));
const hasOwnProtoCheck = Object.prototype.hasOwnProperty.call(items, "Quit Codex");
const hasOwnProtoOptCheck = Object.prototype.hasOwnProperty?.call?.(items, String("Quit Codex"));
const hasOwnMethodCheck = items.hasOwnProperty("Quit Codex");
const reflectHasCheck = Reflect.has(items, "Quit Codex");
const reflectOptNestedCheck = Reflect.has?.(items, String("Quit Codex"));
const reflectGetVal = Reflect.get(items, "Quit Codex");
const reflectGetApplyMenuLabel = Reflect.get.apply(Reflect, [{ label: "Quit Codex" }, "label"]);
const reflectApplyGetMenuLabel = Reflect.apply(Reflect.get, Reflect, [{ label: "Quit Codex" }, "label"]);
const reflectGetSpreadMenuLabel = Reflect.get(...[{ label: "Quit Codex" }, "label"]);
const reflectSetApplyHost = {};
Reflect.set.apply(Reflect, Array.of(reflectSetApplyHost, ({ label: "Quit Codex" }).label, { label: "Quit Codex" }));
const reflectSetApplyLabel = reflectSetApplyHost["Quit Codex"].label;
const reflectSetSpreadHost = {};
Reflect.set(...[reflectSetSpreadHost, ({ label: "Quit Codex" }).label], { label: "Quit Codex" });
const reflectSetSpreadLabel = reflectSetSpreadHost["Quit Codex"].label;
const reflectSetRegexSpreadHost = {};
Reflect.set(...[/,/.test(",") ? reflectSetRegexSpreadHost : {}], "Quit Codex", { label: "Quit Codex" });
const reflectSetRegexSpreadLabel = reflectSetRegexSpreadHost["Quit Codex"].label;
const reflectSetBindHost = {};
Reflect.set.bind(Reflect, reflectSetBindHost, "Quit Codex")({ label: "Quit Codex" });
const reflectSetBindLabel = reflectSetBindHost["Quit Codex"].label;
const getterMenuHost = {};
Object.defineProperty(getterMenuHost, "Quit Codex", {
  enumerable: true,
  get() { return { label: "Quit Codex" }; },
});
const getterMenuLabel = getterMenuHost["Quit Codex"].label;
const getterApplyHost = {};
Object.defineProperty.apply(Object, [getterApplyHost, "Quit Codex", {
  enumerable: true,
  get() { return { label: "Quit Codex" }; },
}]);
const getterApplyLabel = getterApplyHost["Quit Codex"].label;
const defineApplyArrayOfHost = {};
Object.defineProperty.apply(Object, Array.of(defineApplyArrayOfHost, ({ label: "Quit Codex" }).label, {
  enumerable: true,
  get() { return { label: "Quit Codex" }; },
}));
const defineApplyArrayOfLabel = defineApplyArrayOfHost["Quit Codex"].label;
const condLookupVal = items[flag ? "Quit Codex" : "Other"];
const condOptLookupVal = items?.[flag ? ("Quit Codex") : "Other"];
const nestedCallLookupVal = items[String("Quit Codex")];
const objExprSubscriptVal = items[({ label: "Quit Codex" }).label];
const condComputedDef = { [flag ? "Quit Codex" : "Other"]: 7 };
const condComputedVal = condComputedDef["Quit Codex"];
const classExprStaticVal = (class { static ["Quit Codex"] = 17 })["Quit Codex"];
const quotedObjMethodHost = { "Quit Codex"() { return { n: 17, label: "Quit Codex" }; } };
const quotedObjMethodRes = quotedObjMethodHost["Quit Codex"]();
const quotedObjMethodVal = quotedObjMethodRes.n;
const quotedObjMethodLabel = quotedObjMethodRes.label;
const quotedObjGetterHost = { get "Quit Codex"() { return { n: 17, label: "New Thread" }; } };
const quotedObjGetterVal = quotedObjGetterHost["Quit Codex"].n;
const quotedObjGetterLabel = quotedObjGetterHost["Quit Codex"].label;
class UninitField {
  ["Quit Codex"];
  static [("Quit Codex")];
}
const uninitOwnKey = Object.keys(new UninitField())[0];
const uninitStaticKey = Object.keys(UninitField)[0];
const localKey = "Quit Codex";
const localKeyObjVal = items[localKey];
const localKeyClassVal = (class { static ["Quit Codex"] = 17 })[localKey];
const tryKeyHasOwn = Object.hasOwn(items, (() => { try { return "Quit Codex"; } catch { return ""; } })());
const switchKeyHasOwn = Object.hasOwn(items, (() => { switch (flag) { case true: return "Quit Codex"; default: return ""; } })());
const tryLabelKeyHasOwn = Object.hasOwn(items, (() => { try { return ({ label: "Quit Codex" }).label; } catch { return ""; } })());
const switchLabelKeyHasOwn = Object.hasOwn(items, (() => { switch (flag) { case true: return ({ label: "Quit Codex" }).label; default: return ""; } })());
const unknownRoleVar = "Quit Codex";
const uiTernary = { label: flag ? "Quit Codex" : "New Thread" }.label;
const uiButtons = { buttons: [flag ? "Quit Codex" : "New Thread"] }.buttons;
const uiWrappedString = { label: String("Quit Codex") }.label;
const React = { createElement: (_t, props, child) => ({ title: props.title, role: props.role, child }) };
const uiCreatedEl = React.createElement("button", { title: "New Thread", role: "Quit Codex" }, "Quit Codex");
const obj = { "role": "Quit Codex", "icon": "New Thread", "label": "Quit Codex" };
const cfgFlow = { label: "Quit Codex" };
const cfgFlowKey = cfgFlow.label;
const cfgFlowLookup = ({ "Quit Codex": 17 })[cfgFlowKey];
const cfgFlowHasOwn = Object.hasOwn({ "Quit Codex": 17 }, cfgFlowKey);
const cfgDestruct = { label: "Quit Codex" };
const { label: cfgDestructKey } = cfgDestruct;
const cfgDestructLookup = ({ "Quit Codex": 17 })[cfgDestructKey];
const cfgHelper = { label: "Quit Codex" };
function extractLabelKey(o) { return o?.label; }
const cfgHelperHasOwn = Object.hasOwn({ "Quit Codex": 17 }, extractLabelKey(cfgHelper));
const cfgSpread = { ...{ label: "Quit Codex" } };
const cfgSpreadLookup = ({ "Quit Codex": 17 })[cfgSpread.label];
const cfgNested = { inner: { label: "Quit Codex" } };
const cfgNestedLookup = ({ "Quit Codex": 17 })[cfgNested.inner.label];
const cfgMap = new Map([[cfgFlow.label, 17]]);
const cfgMapVal = cfgMap.get("Quit Codex");
const rows = [];
const rowCfg = { label: "Quit Codex" };
rows.push(rowCfg);
const rowsPushLookup = ({ "Quit Codex": 17 })[rows[0].label];
const rowsPushHasOwn = Object.hasOwn({ "Quit Codex": 17 }, rows[0].label);
const storeMap = new Map();
const mapCfg = { label: "Quit Codex" };
storeMap.set("main", mapCfg);
const mapGetLookup = ({ "Quit Codex": 17 })[storeMap.get("main").label];
const mapGetHasOwn = Object.hasOwn({ "Quit Codex": 17 }, storeMap.get("main").label);
const mapCtor = new Map([["main", { label: "Quit Codex" }]]);
const mapCtorLookup = ({ "Quit Codex": 17 })[mapCtor.get("main").label];
const customGetCfg = { label: "Quit Codex" };
const customGetBox = { get() { return customGetCfg; } };
const customGetLookup = ({ "Quit Codex": 17 })[customGetBox.get().label];
const customGetHasOwn = Object.hasOwn({ "Quit Codex": 17 }, customGetBox.get().label);
const customThisBox = { inner: { label: "Quit Codex" }, get() { return this.inner; } };
const customThisLookup = ({ "Quit Codex": 17 })[customThisBox.get().label];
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
bigRows.push({ label: "Row 36" }); bigRows.push({ label: "Row 37" }); bigRows.push({ label: "Row 38" }); bigRows.push({ label: "Quit Codex" });
const bigRowsLookup = ({ "Quit Codex": 17 })[bigRows[39].label];
const bigRowsHasOwn = Object.hasOwn({ "Quit Codex": 17 }, bigRows[39].label);
const rows32 = [];
rows32.push({ label: "R0" }); rows32.push({ label: "R1" }); rows32.push({ label: "R2" }); rows32.push({ label: "R3" });
rows32.push({ label: "R4" }); rows32.push({ label: "R5" }); rows32.push({ label: "R6" }); rows32.push({ label: "R7" });
rows32.push({ label: "R8" }); rows32.push({ label: "R9" }); rows32.push({ label: "R10" }); rows32.push({ label: "R11" });
rows32.push({ label: "R12" }); rows32.push({ label: "R13" }); rows32.push({ label: "R14" }); rows32.push({ label: "R15" });
rows32.push({ label: "R16" }); rows32.push({ label: "R17" }); rows32.push({ label: "R18" }); rows32.push({ label: "R19" });
rows32.push({ label: "R20" }); rows32.push({ label: "R21" }); rows32.push({ label: "R22" }); rows32.push({ label: "R23" });
rows32.push({ label: "R24" }); rows32.push({ label: "R25" }); rows32.push({ label: "R26" }); rows32.push({ label: "R27" });
rows32.push({ label: "R28" }); rows32.push({ label: "R29" }); rows32.push({ label: "R30" }); rows32.push({ label: "Quit Codex" });
const rows32Lookup = ({ "Quit Codex": 17 })[rows32[31].label];
const rows32HasOwn = Object.hasOwn({ "Quit Codex": 17 }, rows32[31].label);
const protoGetCfg = { label: "Quit Codex" };
const protoGetBox = { __proto__: { get() { return protoGetCfg.label; } } };
const protoGetLookup = ({ "Quit Codex": 17 })[protoGetBox.get()];
const protoGetHasOwn = Object.hasOwn({ "Quit Codex": 17 }, protoGetBox.get());
const proxyGetCfg = { label: "Quit Codex" };
const proxyGetBox = new Proxy({ get() { return proxyGetCfg.label; } }, {});
const proxyGetLookup = ({ "Quit Codex": 17 })[proxyGetBox.get()];
const proxyGetHasOwn = Object.hasOwn({ "Quit Codex": 17 }, proxyGetBox.get());
const protoDescSingleCfg = { label: "Quit Codex" };
const protoDescSingleBox = { __proto__: { get() { return Object.getOwnPropertyDescriptor(protoDescSingleCfg, "label").value; } } };
const protoDescSingleLookup = ({ "Quit Codex": 17 })[protoDescSingleBox.get()];
const protoDescSingleHasOwn = Object.hasOwn({ "Quit Codex": 17 }, protoDescSingleBox.get());
const protoDescPluralCfg = { label: "Quit Codex" };
const protoDescPluralBox = { __proto__: { get() { return Object.getOwnPropertyDescriptors(protoDescPluralCfg).label.value; } } };
const protoDescPluralLookup = ({ "Quit Codex": 17 })[protoDescPluralBox.get()];
const protoDescPluralHasOwn = Object.hasOwn({ "Quit Codex": 17 }, protoDescPluralBox.get());
const proxyDescSingleCfg = { label: "Quit Codex" };
const proxyDescSingleBox = new Proxy({ get() { return Object.getOwnPropertyDescriptor(proxyDescSingleCfg, "label").value; } }, {});
const proxyDescSingleLookup = ({ "Quit Codex": 17 })[proxyDescSingleBox.get()];
const proxyDescSingleHasOwn = Object.hasOwn({ "Quit Codex": 17 }, proxyDescSingleBox.get());
const proxyDescPluralCfg = { label: "Quit Codex" };
const proxyDescPluralBox = new Proxy({ get() { return Object.getOwnPropertyDescriptors(proxyDescPluralCfg).label.value; } }, {});
const proxyDescPluralLookup = ({ "Quit Codex": 17 })[proxyDescPluralBox.get()];
const proxyDescPluralHasOwn = Object.hasOwn({ "Quit Codex": 17 }, proxyDescPluralBox.get());
const protoDescSpreadCfg = { label: "Quit Codex" };
const protoDescSpreadBox = { __proto__: { get() { return Object.getOwnPropertyDescriptors(...[protoDescSpreadCfg]).label.value; } } };
const protoDescSpreadLookup = ({ "Quit Codex": 17 })[protoDescSpreadBox.get()];
const protoDescSpreadHasOwn = Object.hasOwn({ "Quit Codex": 17 }, protoDescSpreadBox.get());
const proxyDescSpreadCfg = { label: "Quit Codex" };
const proxyDescSpreadBox = new Proxy({ get() { return Object.getOwnPropertyDescriptors(...[proxyDescSpreadCfg]).label.value; } }, {});
const proxyDescSpreadLookup = ({ "Quit Codex": 17 })[proxyDescSpreadBox.get()];
const proxyDescSpreadHasOwn = Object.hasOwn({ "Quit Codex": 17 }, proxyDescSpreadBox.get());
const protoCreateDescCfg = { label: "Quit Codex" };
const protoCreateDescBox = { __proto__: { get() { return Object.create(null, Object.getOwnPropertyDescriptors(protoCreateDescCfg)).label; } } };
const protoCreateDescLookup = ({ "Quit Codex": 17 })[protoCreateDescBox.get()];
const protoCreateDescHasOwn = Object.hasOwn({ "Quit Codex": 17 }, protoCreateDescBox.get());
const proxyCreateDescCfg = { label: "Quit Codex" };
const proxyCreateDescBox = new Proxy({ get() { return Object.create(null, Object.getOwnPropertyDescriptors(proxyCreateDescCfg)).label; } }, {});
const proxyCreateDescLookup = ({ "Quit Codex": 17 })[proxyCreateDescBox.get()];
const proxyCreateDescHasOwn = Object.hasOwn({ "Quit Codex": 17 }, proxyCreateDescBox.get());
const protoCreateGetterCfg = { label: "Quit Codex" };
const protoCreateGetterBox = { __proto__: { get() { return Object.create(protoCreateGetterCfg, { action: { get() { return this.label; } } }).action; } } };
const protoCreateGetterLookup = ({ "Quit Codex": 17 })[protoCreateGetterBox.get()];
const protoCreateGetterHasOwn = Object.hasOwn({ "Quit Codex": 17 }, protoCreateGetterBox.get());
const proxyCreateGetterCfg = { label: "Quit Codex" };
const proxyCreateGetterBox = new Proxy({ get() { return Object.create(proxyCreateGetterCfg, { action: { get() { return this.label; } } }).action; } }, {});
const proxyCreateGetterLookup = ({ "Quit Codex": 17 })[proxyCreateGetterBox.get()];
const proxyCreateGetterHasOwn = Object.hasOwn({ "Quit Codex": 17 }, proxyCreateGetterBox.get());
const codexAccessorSrc = { get action() { return this.label; } };
const protoCopiedGetterCfg = { label: "Quit Codex" };
const protoCopiedGetterBox = { __proto__: { get() { return Object.create(protoCopiedGetterCfg, Object.getOwnPropertyDescriptors(codexAccessorSrc)).action; } } };
const protoCopiedGetterLookup = ({ "Quit Codex": 17 })[protoCopiedGetterBox.get()];
const protoCopiedGetterHasOwn = Object.hasOwn({ "Quit Codex": 17 }, protoCopiedGetterBox.get());
const proxyCopiedGetterCfg = { label: "Quit Codex" };
const proxyCopiedGetterBox = new Proxy({ get() { return Object.create(proxyCopiedGetterCfg, Object.getOwnPropertyDescriptors(codexAccessorSrc)).action; } }, {});
const proxyCopiedGetterLookup = ({ "Quit Codex": 17 })[proxyCopiedGetterBox.get()];
const proxyCopiedGetterHasOwn = Object.hasOwn({ "Quit Codex": 17 }, proxyCopiedGetterBox.get());
const describeOwn = Object.getOwnPropertyDescriptors;
const aliasDescribeCfg = { label: "Quit Codex" };
const aliasDescribeBox = new Proxy({ get() { return describeOwn(...[aliasDescribeCfg]).label.value; } }, {});
const aliasDescribeLookup = ({ "Quit Codex": 17 })[aliasDescribeBox.get()];
const aliasDescribeHasOwn = Object.hasOwn({ "Quit Codex": 17 }, aliasDescribeBox.get());
let rebindDescribe = Object.getOwnPropertyDescriptors;
const rebindDescribeCfg = { label: "Quit Codex" };
function readReboundDescribe() { return rebindDescribe(rebindDescribeCfg); }
rebindDescribe = (o) => o.label;
const rebindDescribeLookup = ({ "Quit Codex": 17 })[readReboundDescribe()];
const rebindDescribeHasOwn = Object.hasOwn({ "Quit Codex": 17 }, readReboundDescribe());
const protoCallSpreadCfg = { label: "Quit Codex" };
const protoCallSpreadArgs = [null, protoCallSpreadCfg];
const protoCallSpreadBox = { __proto__: { get() { return describeOwn.call(...protoCallSpreadArgs).label.value; } } };
const protoCallSpreadLookup = ({ "Quit Codex": 17 })[protoCallSpreadBox.get()];
const protoCallSpreadHasOwn = Object.hasOwn({ "Quit Codex": 17 }, protoCallSpreadBox.get());
const proxyCallSpreadCfg = { label: "Quit Codex" };
const proxyCallSpreadArgs = [null, proxyCallSpreadCfg];
const proxyCallSpreadBox = new Proxy({ get() { return describeOwn.call(...proxyCallSpreadArgs).label.value; } }, {});
const proxyCallSpreadLookup = ({ "Quit Codex": 17 })[proxyCallSpreadBox.get()];
const proxyCallSpreadHasOwn = Object.hasOwn({ "Quit Codex": 17 }, proxyCallSpreadBox.get());
let sepDescribe;
sepDescribe = Object.getOwnPropertyDescriptors;
const sepDescribeCfg = { label: "Quit Codex" };
const sepDescribeBox = new Proxy({ get() { return sepDescribe(...[sepDescribeCfg]).label.value; } }, {});
const sepDescribeLookup = ({ "Quit Codex": 17 })[sepDescribeBox.get()];
const sepDescribeHasOwn = Object.hasOwn({ "Quit Codex": 17 }, sepDescribeBox.get());
function forwardDescribeArgs() { return describeOwn.call(...arguments).label.value; }
const argsForwardProtoCfg = { label: "Quit Codex" };
const argsForwardProtoBox = { __proto__: { get() { return forwardDescribeArgs(null, argsForwardProtoCfg); } } };
const argsForwardProtoLookup = ({ "Quit Codex": 17 })[argsForwardProtoBox.get()];
const argsForwardProtoHasOwn = Object.hasOwn({ "Quit Codex": 17 }, argsForwardProtoBox.get());
const argsForwardProxyCfg = { label: "Quit Codex" };
const argsForwardProxyBox = new Proxy({ get() { return forwardDescribeArgs(null, argsForwardProxyCfg); } }, {});
const argsForwardProxyLookup = ({ "Quit Codex": 17 })[argsForwardProxyBox.get()];
const argsForwardProxyHasOwn = Object.hasOwn({ "Quit Codex": 17 }, argsForwardProxyBox.get());
const callDescribeBound = Function.prototype.call.bind(Object.getOwnPropertyDescriptors);
const boundCallDescribeProtoCfg = { label: "Quit Codex" };
const boundCallDescribeProtoBox = { __proto__: { get() { return callDescribeBound(null, boundCallDescribeProtoCfg).label.value; } } };
const boundCallDescribeProtoLookup = ({ "Quit Codex": 17 })[boundCallDescribeProtoBox.get()];
const boundCallDescribeProtoHasOwn = Object.hasOwn({ "Quit Codex": 17 }, boundCallDescribeProtoBox.get());
const boundCallDescribeProxyCfg = { label: "Quit Codex" };
const boundCallDescribeProxyBox = new Proxy({ get() { return callDescribeBound(null, boundCallDescribeProxyCfg).label.value; } }, {});
const boundCallDescribeProxyLookup = ({ "Quit Codex": 17 })[boundCallDescribeProxyBox.get()];
const boundCallDescribeProxyHasOwn = Object.hasOwn({ "Quit Codex": 17 }, boundCallDescribeProxyBox.get());
console.log(JSON.stringify({
  val, optVal, parenOptVal, hasOwnCheck, hasOwnParenCheck, hasOwnCommaParenCheck,
  hasOwnApplyCheck, hasOwnApplyArrayOfCheck, hasOwnApplyConcatCheck,
  hasOwnApplySliceCheck, hasOwnApplyParenSliceCheck, hasOwnApplyDoubleParenSliceCheck,
  hasOwnApplyCommaSliceCheck, hasOwnApplyReverseCheck, hasOwnApplyFromMapCheck,
  hasOwnApplyArrayLikeCheck, hasOwnSpreadRegexCommaCheck, hasOwnSpreadRegexBracketCheck,
  hasOwnSpreadTemplateCommaCheck, hasOwnSpreadCommaParenCheck,
  hasOwnBindSplitCheck, hasOwnBindDeferredCheck, hasOwnBindFullCheck,
  hasOwnBindApplyCheck, hasOwnBindCallCheck, hasOwnDoubleBindCheck, hasOwnReflectApplyBindCheck,
  parenInCheck, forHeaderInCheck,
  hasOwnSpreadArrayOfCheck, hasOwnSpreadArrayLitCheck, hasOwnCallSpreadCheck,
  hasOwnReflectApplyCheck, hasOwnReflectApplyArrayOfCheck, hasOwnProtoApplyCheck,
  hasOwnOptCallCheck, hasOwnNestedStringCheck,
  hasOwnOptNestedStringCheck, hasOwnBracketOptCheck, hasOwnProtoCheck, hasOwnProtoOptCheck,
  hasOwnMethodCheck, reflectHasCheck, reflectOptNestedCheck, reflectGetVal,
  reflectGetApplyMenuLabel, reflectApplyGetMenuLabel, reflectGetSpreadMenuLabel,
  reflectSetApplyLabel, reflectSetSpreadLabel, reflectSetRegexSpreadLabel, reflectSetBindLabel,
  getterMenuLabel, getterApplyLabel, defineApplyArrayOfLabel,
  condLookupVal, condOptLookupVal, nestedCallLookupVal, objExprSubscriptVal, condComputedVal,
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
  uninitOwnKey, uninitStaticKey, uiTernary, firstButton: uiButtons[0],
  uiWrappedString, uiCreatedTitle: uiCreatedEl.title, uiCreatedRole: uiCreatedEl.role, uiCreatedChild: uiCreatedEl.child,
  role: obj.role, icon: obj.icon, label: obj.label,
}));
"#;
        let (stats, patched) = patch_js_menu_literals(js, &dict);
        assert_eq!(stats.replaced_count, 20, "patched:\n{patched}");
        assert!(patched
            .contains(r#"Object.hasOwn.apply(Object, ([null, items, "Quit Codex"]).slice(1))"#));
        assert!(patched
            .contains(r#"Object.hasOwn.apply(Object, (([null, items, "Quit Codex"])).slice(1))"#));
        assert!(patched.contains(r#"Object.hasOwn(...[/,/.test(",") ? items : {}], "Quit Codex")"#));
        assert!(patched.contains(r#"Object.hasOwn(...[/]/.test("]") ? items : {}], "Quit Codex")"#));
        assert!(patched.contains(r#"Object.hasOwn(...[`${1, 2}` ? items : {}], "Quit Codex")"#));
        assert!(patched.contains(r#"Object.hasOwn(...([/,/], [items, "Quit Codex"]))"#));
        assert!(patched.contains(r#"Object.hasOwn.bind(Object, items)("Quit Codex")"#));
        assert!(patched.contains(
            r#"Reflect.set(...[/,/.test(",") ? reflectSetRegexSpreadHost : {}], "Quit Codex", { label: "退出 Codex" })"#
        ));
        assert!(patched.contains(
            r#"Reflect.set.bind(Reflect, reflectSetBindHost, "Quit Codex")({ label: "退出 Codex" })"#
        ));

        let run_node = |code: &str| -> serde_json::Value {
            let out = std::process::Command::new("node")
                .args(["-e", code])
                .output()
                .expect("node executable must be available for Codex JS runtime test");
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
            "reflectGetVal",
            "condLookupVal",
            "condOptLookupVal",
            "nestedCallLookupVal",
            "objExprSubscriptVal",
            "condComputedVal",
        ] {
            assert_eq!(before[key], 7);
            assert_eq!(
                after[key], 7,
                "patched {key} changed runtime result! before={before}, after={after}"
            );
        }
        for bool_key in [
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
            "parenInCheck",
            "forHeaderInCheck",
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
        assert_eq!(after["quotedObjMethodLabel"], "退出 Codex");
        assert_eq!(before["quotedObjGetterVal"], 17);
        assert_eq!(after["quotedObjGetterVal"], 17);
        assert_eq!(after["quotedObjGetterLabel"], "新建对话");
        assert_eq!(after["reflectGetApplyMenuLabel"], "退出 Codex");
        assert_eq!(after["reflectApplyGetMenuLabel"], "退出 Codex");
        assert_eq!(after["reflectGetSpreadMenuLabel"], "退出 Codex");
        assert_eq!(after["reflectSetApplyLabel"], "退出 Codex");
        assert_eq!(after["reflectSetSpreadLabel"], "退出 Codex");
        assert_eq!(after["reflectSetRegexSpreadLabel"], "退出 Codex");
        assert_eq!(after["reflectSetBindLabel"], "退出 Codex");
        assert_eq!(after["getterMenuLabel"], "退出 Codex");
        assert_eq!(after["getterApplyLabel"], "退出 Codex");
        assert_eq!(after["defineApplyArrayOfLabel"], "退出 Codex");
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
        assert_eq!(after["unknownRoleVar"], "Quit Codex");
        assert_eq!(after["uninitOwnKey"], "Quit Codex");
        assert_eq!(after["uninitStaticKey"], "Quit Codex");
        assert_eq!(after["uiTernary"], "退出 Codex");
        assert_eq!(after["firstButton"], "退出 Codex");
        assert_eq!(after["uiWrappedString"], "退出 Codex");
        assert_eq!(after["uiCreatedTitle"], "新建对话");
        assert_eq!(after["uiCreatedRole"], "Quit Codex");
        assert_eq!(after["uiCreatedChild"], "退出 Codex");
        assert_eq!(after["role"], "Quit Codex");
        assert_eq!(after["icon"], "New Thread");
        assert_eq!(after["label"], "退出 Codex");
    }

    #[test]
    fn codex_public_asar_planner_handles_cross_file_cjs_esm_js_semantics_and_ast_gate() {
        let pack =
            i18n_pack::builtin_pack(i18n_pack::TargetApp::Codex, i18n_pack::PackLocale::ZhCn)
                .unwrap();

        let run_node_dir = |files: &[(&str, &str)], entry: &str| -> serde_json::Value {
            let tmp = std::env::temp_dir().join(format!(
                "cca_codex_mod_node_{}_{}",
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

        // 1. Cross-file CJS & ESM through public `build_codex_asar_patch_spec`.
        for (ext, defs, use_src) in [
            (
                "cjs",
                r#"module.exports = { cfg: { label: "Quit Codex" } };"#,
                r#"
const { cfg } = require("./defs.cjs");
const items = { "Quit Codex": 17 };
const menu = { label: "New Thread" };
console.log(JSON.stringify([items[cfg.label] ?? null, menu.label]));
"#,
            ),
            (
                "mjs",
                r#"export const cfg = { label: "Quit Codex" };"#,
                r#"
import { cfg } from "./defs.mjs";
const items = { "Quit Codex": 17 };
const menu = { label: "New Thread" };
console.log(JSON.stringify([items[cfg.label] ?? null, menu.label]));
"#,
            ),
        ] {
            let defs_rel = format!(".vite/build/defs.{ext}");
            let use_rel = format!(".vite/build/use.{ext}");
            let mut builder = asar_core::fixture::AsarFixtureBuilder::new();
            builder
                .with_package_version("codex", "1.0.20")
                .add_text(&defs_rel, defs)
                .add_text(&use_rel, use_src);
            let (asar_bytes, _) = builder.build_bytes().unwrap();
            let plan = build_codex_asar_patch_spec(&asar_bytes, &pack)
                .unwrap_or_else(|e| panic!("Codex {ext} plan failed: {e:?}"));
            let patched = asar_core::patch_asar_with_spec(asar_bytes, &plan.spec).unwrap();
            let parsed = asar_core::parse_asar_bytes(patched.bytes).unwrap();
            let p_defs = parsed.read_entry_utf8(&defs_rel).unwrap();
            let p_use = parsed.read_entry_utf8(&use_rel).unwrap();
            let actual = run_node_dir(&[(&defs_rel, &p_defs), (&use_rel, &p_use)], &use_rel);
            assert_eq!(
                actual,
                serde_json::json!([17, "新建对话"]),
                "Codex cross-file {ext} mismatch:\ndefs={p_defs}\nuse={p_use}"
            );
        }

        // 2. Single-file semantic matrix through public `build_codex_asar_patch_spec`.
        for (name, js) in [
            (
                "mapped_param_to_args",
                r#"const items={"Quit Codex":17},desc=Object.getOwnPropertyDescriptors,cfg={label:"Quit Codex"};function f(x){x=cfg;return desc(arguments[0]).label.value;}const k=f({label:"other"});const menu={label:"New Thread",title:"New Thread"};console.log(JSON.stringify([items[k]??null,Object.hasOwn(items,k),menu.label,menu.title]));"#,
            ),
            (
                "mapped_args_to_param",
                r#"const items={"Quit Codex":17},desc=Object.getOwnPropertyDescriptors,cfg={label:"Quit Codex"};function f(x){arguments[0]=cfg;return desc(x).label.value;}const k=f({label:"other"});const menu={label:"New Thread",title:"New Thread"};console.log(JSON.stringify([items[k]??null,Object.hasOwn(items,k),menu.label,menu.title]));"#,
            ),
            (
                "default_mixed",
                r#"const items={"Quit Codex":17},desc=Object.getOwnPropertyDescriptors,cfg={label:"Quit Codex"};function f(copy=cfg){return desc(copy).label.value;}f({label:"other"});const k=f();const menu={label:"New Thread",title:"New Thread"};console.log(JSON.stringify([items[k]??null,Object.hasOwn(items,k),menu.label,menu.title]));"#,
            ),
            (
                "default_only_omitted",
                r#"const items={"Quit Codex":17},desc=Object.getOwnPropertyDescriptors,cfg={label:"Quit Codex"};function f(copy=cfg){return desc(copy).label.value;}const k=f();const menu={label:"New Thread",title:"New Thread"};console.log(JSON.stringify([items[k]??null,Object.hasOwn(items,k),menu.label,menu.title]));"#,
            ),
            (
                "bind_apply_and_reflect",
                r#"const items={"Quit Codex":17},desc=Object.getOwnPropertyDescriptors,cfg1={label:"Quit Codex"},cfg2={label:"Quit Codex"};const c1=Function.prototype.bind.apply(Function.prototype.call,[desc]);const c2=Reflect.apply(Function.prototype.bind,Function.prototype.call,[desc]);const k1=c1(null,cfg1).label.value,k2=c2(null,cfg2).label.value;const menu={label:"New Thread",title:"New Thread"};console.log(JSON.stringify([items[k1]&&items[k2]?17:null,Object.hasOwn(items,k1)&&Object.hasOwn(items,k2),menu.label,menu.title]));"#,
            ),
            (
                "user_partial_bind_simple",
                r#"const items={"Quit Codex":17},desc=Object.getOwnPropertyDescriptors,cfg={label:"Quit Codex"};function f(first,x){return desc(x).label.value;}const g=f.bind(null,0);const k=g(cfg);const menu={label:"New Thread",title:"New Thread"};console.log(JSON.stringify([items[k]??null,Object.hasOwn(items,k),menu.label,menu.title]));"#,
            ),
            (
                "user_partial_bind_mixed",
                r#"const items={"Quit Codex":17},desc=Object.getOwnPropertyDescriptors,cfg={label:"Quit Codex"};function f(first,x){return desc(x).label.value;}f(0,{label:"other"});const g=f.bind(null,0);const k=g(cfg);const menu={label:"New Thread",title:"New Thread"};console.log(JSON.stringify([items[k]??null,Object.hasOwn(items,k),menu.label,menu.title]));"#,
            ),
            (
                "slice_call_arguments",
                r#"const items={"Quit Codex":17},desc=Object.getOwnPropertyDescriptors,cfg={label:"Quit Codex"};function f(){return desc(Array.prototype.slice.call(arguments)[0]).label.value;}const k=f(cfg);const menu={label:"New Thread",title:"New Thread"};console.log(JSON.stringify([items[k]??null,Object.hasOwn(items,k),menu.label,menu.title]));"#,
            ),
            (
                "slice_prebound_arguments",
                r#"const items={"Quit Codex":17},desc=Object.getOwnPropertyDescriptors,cfg={label:"Quit Codex"};const toArr=Function.prototype.call.bind(Array.prototype.slice);function f(){return desc(toArr(arguments)[0]).label.value;}const k=f(cfg);const menu={label:"New Thread",title:"New Thread"};console.log(JSON.stringify([items[k]??null,Object.hasOwn(items,k),menu.label,menu.title]));"#,
            ),
        ] {
            let mut builder = asar_core::fixture::AsarFixtureBuilder::new();
            builder
                .with_package_version("codex", "1.0.21")
                .add_text(".vite/build/main.js", js);
            let (asar_bytes, _) = builder.build_bytes().unwrap();
            let plan = build_codex_asar_patch_spec(&asar_bytes, &pack)
                .unwrap_or_else(|e| panic!("Codex '{name}' plan failed: {e:?}"));
            let patched = asar_core::patch_asar_with_spec(asar_bytes, &plan.spec).unwrap();
            let parsed = asar_core::parse_asar_bytes(patched.bytes).unwrap();
            let p_js = parsed.read_entry_utf8(".vite/build/main.js").unwrap();
            let actual = run_node_dir(&[(".vite/build/main.js", &p_js)], ".vite/build/main.js");
            assert_eq!(
                actual,
                serde_json::json!([17, true, "新建对话", "新建对话"]),
                "Codex '{name}' mismatch:\n{p_js}"
            );
        }

        // 3. M2.1 AST-validated `enable_i18n` gate checks through public `build_codex_asar_patch_spec`.
        let build_gate_asar = |js: &str| -> Vec<u8> {
            let mut b = asar_core::fixture::AsarFixtureBuilder::new();
            b.with_package_version("codex", "1.0.22")
                .add_text(".vite/build/main.js", js);
            b.build_bytes().unwrap().0
        };
        let comment_asar = build_gate_asar("// stats.get('enable_i18n', false)\nconst ok = 1;");
        assert!(matches!(
            build_codex_asar_patch_spec(&comment_asar, &pack),
            Err(CodexError::NoPatchTargetsFound)
        ));
        let helptext_asar = build_gate_asar(
            r#"const help = "stats.get('enable_i18n', false)"; console.log(help);"#,
        );
        assert!(matches!(
            build_codex_asar_patch_spec(&helptext_asar, &pack),
            Err(CodexError::NoPatchTargetsFound)
        ));
        let forget_asar = build_gate_asar(
            r#"function forget(k, f) { return [k, f]; } forget("enable_i18n", false);"#,
        );
        assert!(matches!(
            build_codex_asar_patch_spec(&forget_asar, &pack),
            Err(CodexError::AmbiguousI18nGate(_))
        ));
        let valid_gate_asar = build_gate_asar(
            "const stats = { get: (k, f) => f }; console.log(stats.get('enable_i18n', false));",
        );
        let gate_plan = build_codex_asar_patch_spec(&valid_gate_asar, &pack).unwrap();
        assert_eq!(gate_plan.i18n_gate.status, I18nGateStatus::Patched);
        assert_eq!(gate_plan.i18n_gate.changed_count, 1);

        // 3b. Non-gate local mutating `.get(k, arg1)` alongside real gate + UpdateExpression gate.
        let diff_get_js = r#"
const flags = { get(k, fallback) { return fallback; } };
const prefs = { enable_i18n: "keep" };
const cache = {
  get(key, evict) {
    const cur = prefs[key];
    if (evict) delete prefs[key];
    return cur;
  },
};
console.log(JSON.stringify([flags.get("enable_i18n", false), cache.get("enable_i18n", false), prefs.enable_i18n ?? null]));
"#;
        let diff_get_asar = build_gate_asar(diff_get_js);
        let diff_get_plan = build_codex_asar_patch_spec(&diff_get_asar, &pack).unwrap();
        assert_eq!(diff_get_plan.i18n_gate.status, I18nGateStatus::Patched);
        assert_eq!(diff_get_plan.i18n_gate.recognized_count, 1);
        assert_eq!(diff_get_plan.i18n_gate.changed_count, 1);
        let diff_get_patched =
            asar_core::patch_asar_with_spec(diff_get_asar, &diff_get_plan.spec).unwrap();
        let diff_get_src = asar_core::parse_asar_bytes(diff_get_patched.bytes)
            .unwrap()
            .read_entry_utf8(".vite/build/main.js")
            .unwrap();
        assert_eq!(
            run_node_dir(
                &[(".vite/build/main.js", &diff_get_src)],
                ".vite/build/main.js"
            ),
            serde_json::json!([true, "keep", "keep"])
        );

        let update_expr_js = r#"
const flags = { get(k, fallback) { return fallback; } };
const counts = { true: 0, false: 0 };
const first = flags.get("enable_i18n", false);
counts[flags.get("enable_i18n", false)]++;
console.log(JSON.stringify([first, counts]));
"#;
        let update_expr_asar = build_gate_asar(update_expr_js);
        let update_expr_plan = build_codex_asar_patch_spec(&update_expr_asar, &pack).unwrap();
        assert_eq!(update_expr_plan.i18n_gate.status, I18nGateStatus::Patched);
        assert_eq!(update_expr_plan.i18n_gate.recognized_count, 2);
        assert_eq!(update_expr_plan.i18n_gate.changed_count, 2);
        let update_patched =
            asar_core::patch_asar_with_spec(update_expr_asar, &update_expr_plan.spec).unwrap();
        let update_src = asar_core::parse_asar_bytes(update_patched.bytes)
            .unwrap()
            .read_entry_utf8(".vite/build/main.js")
            .unwrap();
        assert_eq!(
            run_node_dir(
                &[(".vite/build/main.js", &update_src)],
                ".vite/build/main.js"
            ),
            serde_json::json!([true, { "true": 1, "false": 0 }])
        );

        // 4. Archive-level module graph regressions: directory package.json "main", extension
        //    priority, `#imports`, ESM `?query#hash`, CJS-to-ESM default/namespace interop,
        //    `node_modules/` read-only consumers (never patched), component isolation, and
        //    `"type": "module"` strict-mode single-file analysis.
        let run_archive_case =
            |case_name: &str, files: &[(&str, &str)], entry: &str, forbidden_patched: &[&str]| {
                let mut builder = asar_core::fixture::AsarFixtureBuilder::new();
                for &(path, body) in files {
                    builder.add_text(path, body);
                }
                let (asar_bytes, _) = builder.build_bytes().unwrap();
                let plan = build_codex_asar_patch_spec(&asar_bytes, &pack)
                    .unwrap_or_else(|e| panic!("Codex archive case '{case_name}' failed: {e:?}"));
                for &ro in forbidden_patched {
                    assert!(
                        !plan.spec.replacements.contains_key(ro),
                        "Codex case '{case_name}' must NOT patch read-only entry {ro}"
                    );
                }
                let patched = asar_core::patch_asar_with_spec(asar_bytes, &plan.spec).unwrap();
                let parsed = asar_core::parse_asar_bytes(patched.bytes).unwrap();
                let rendered: Vec<(&str, String)> = files
                    .iter()
                    .map(|&(p, _)| (p, parsed.read_entry_utf8(p).unwrap()))
                    .collect();
                let refs: Vec<(&str, &str)> =
                    rendered.iter().map(|(p, s)| (*p, s.as_str())).collect();
                let actual = run_node_dir(&refs, entry);
                assert_eq!(
                    actual,
                    serde_json::json!([17, true, "新建对话", "新建对话"]),
                    "Codex archive case '{case_name}' runtime mismatch:\n{rendered:?}"
                );
            };

        run_archive_case(
            "dir_package_main_and_mixed_ext",
            &[
                ("package.json", r#"{"name":"codex","version":"1.0.25"}"#),
                (".vite/build/pkg/package.json", r#"{"main":"entry.cjs"}"#),
                (
                    ".vite/build/pkg/entry.cjs",
                    r#"module.exports = { label: "Quit Codex" };"#,
                ),
                (
                    ".vite/build/pkg/index.js",
                    r#"module.exports = { label: "decoy" };"#,
                ),
                (
                    ".vite/build/cfg.js",
                    r#"module.exports = { label: "Quit Codex" };"#,
                ),
                (
                    ".vite/build/cfg/index.js",
                    r#"module.exports = { label: "decoy" };"#,
                ),
                (
                    ".vite/build/onlydir.cjs",
                    r#"module.exports = { label: "decoy" };"#,
                ),
                (
                    ".vite/build/onlydir/index.js",
                    r#"module.exports = { label: "Quit Codex" };"#,
                ),
                (
                    ".vite/build/main.cjs",
                    r#"
const a = require("./pkg");
const b = require("./cfg");
const c = require("./onlydir");
const items = { "Quit Codex": 17 };
const ok = [a.label, b.label, c.label].every((k) => items[k] === 17 && Object.hasOwn(items, k));
const menu = { label: "New Thread", title: "New Thread" };
console.log(JSON.stringify([ok ? 17 : null, ok, menu.label, menu.title]));
"#,
                ),
            ],
            ".vite/build/main.cjs",
            &[],
        );

        run_archive_case(
            "subpath_imports_node_modules_and_interop",
            &[
                (
                    "package.json",
                    r##"{"name":"codex","version":"1.0.25","imports":{"#cfg":"./.vite/build/sub.cjs"}}"##,
                ),
                (
                    "node_modules/ext-reader/package.json",
                    r#"{"name":"ext-reader","exports":{".":"./index.cjs"}}"#,
                ),
                (
                    "node_modules/ext-reader/index.cjs",
                    r#"module.exports = { readLabel(x) { return x.label; }, menu: { label: "New Thread" } };"#,
                ),
                (
                    ".vite/build/sub.cjs",
                    r#"module.exports = { label: "Quit Codex", default: { label: "dummy" } };"#,
                ),
                (
                    ".vite/build/esm.mjs",
                    r#"export const cfg = { label: "Quit Codex" };"#,
                ),
                (
                    ".vite/build/barrel.mjs",
                    r#"export { default as def } from "./sub.cjs";"#,
                ),
                (
                    ".vite/build/use.mjs",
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
const local = { label: "Quit Codex" };
const items = { "Quit Codex": 17 };
const keys = [ns.default.label, def.label, dyn.default.label, qCfg.label, sub.label, comp.label, ext.readLabel(local)];
const ok = keys.every((k) => items[k] === 17 && Object.hasOwn(items, k));
const menu = { label: "New Thread", title: "New Thread" };
console.log(JSON.stringify([ok ? 17 : null, ok, menu.label, menu.title]));
"##,
                ),
            ],
            ".vite/build/use.mjs",
            &["node_modules/ext-reader/index.cjs"],
        );

        run_archive_case(
            "single_type_module_strict_and_component_isolation",
            &[
                (
                    "package.json",
                    r#"{"name":"codex","version":"1.0.25","type":"module"}"#,
                ),
                (
                    ".vite/build/unres.cjs",
                    r#"const p = process.env.NONE || "./never.cjs"; try { require(p); } catch {}"#,
                ),
                (
                    ".vite/build/main.js",
                    r#"
const items = { "Quit Codex": 17 };
const cfg = { label: "Quit Codex" };
function f(x) { arguments[0] = { label: "other" }; return x.label; }
const k = f(cfg);
const menu = { label: "New Thread", title: "New Thread" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
                ),
            ],
            ".vite/build/main.js",
            &[],
        );

        // 4. Round 8 Codex regressions: M2.1 gate parameter/spread/telemetry cases + large-archive
        //    `node_modules/` demand-loading, size/file-budget omissions with plugin reverse-`require`,
        //    and variable `require` merged with known object.
        for (gate_name, gate_src, exp_rec, exp_chg, exp_json) in [
            (
                "through_parameter",
                r#"const flags={get:(k,f)=>f};const prefs={enable_i18n:'keep'};const cache={get(k,remove){const v=prefs[k];if(remove)delete prefs[k];return v}};function read(obj){return obj.get('enable_i18n',false)}const x=flags.get('enable_i18n',false);console.log(JSON.stringify([x,read(cache),prefs.enable_i18n??null]));"#,
                1usize,
                1usize,
                serde_json::json!([true, "keep", "keep"]),
            ),
            (
                "spread_overrides",
                r#"const flags={get:(k,f)=>f};const prefs={enable_i18n:'keep'};const cache={get(k,remove){const v=prefs[k];if(remove)delete prefs[k];return v}};const target={get:(k,f)=>f,...cache};const x=flags.get('enable_i18n',false);console.log(JSON.stringify([x,target.get('enable_i18n',false),prefs.enable_i18n??null]));"#,
                1usize,
                1usize,
                serde_json::json!([true, "keep", "keep"]),
            ),
            (
                "exposure_counter",
                r#"let reads=0;const flags={get(k,fallback){reads++;return fallback}};const second={get:(k,f)=>f};const a=flags.get('enable_i18n',false),b=second.get('enable_i18n',false);console.log(JSON.stringify([a,b,reads]));"#,
                2usize,
                2usize,
                serde_json::json!([true, true, 1]),
            ),
            (
                "exposure_control",
                r#"const flags={get(k,fallback){return fallback}};const second={get:(k,f)=>f};const a=flags.get('enable_i18n',false),b=second.get('enable_i18n',false);console.log(JSON.stringify([a,b]));"#,
                2usize,
                2usize,
                serde_json::json!([true, true]),
            ),
        ] {
            let mut b = asar_core::fixture::AsarFixtureBuilder::new();
            b.add_text("main.cjs", gate_src);
            let (bytes, _) = b.build_bytes().unwrap();
            let plan = build_codex_asar_patch_spec(&bytes, &pack)
                .unwrap_or_else(|e| panic!("Codex gate '{gate_name}' failed: {e:?}"));
            assert_eq!(plan.i18n_gate.status, I18nGateStatus::Patched);
            assert_eq!(plan.i18n_gate.recognized_count, exp_rec);
            assert_eq!(plan.i18n_gate.changed_count, exp_chg);
            let patched = asar_core::patch_asar_with_spec(bytes, &plan.spec).unwrap();
            let parsed = asar_core::parse_asar_bytes(patched.bytes).unwrap();
            let p_js = parsed.read_entry_utf8("main.cjs").unwrap();
            assert_eq!(
                run_node_dir(&[("main.cjs", &p_js)], "main.cjs"),
                exp_json,
                "Codex gate '{gate_name}' runtime mismatch:\n{p_js}"
            );
        }

        for (case_name, main_src, big_plugin, extra_reader_files) in [
            (
                "demand_large_relative_reverse_require",
                r#"const p=require('./node_modules/reader');const menu={label:'New Thread',title:'New Thread'};console.log(JSON.stringify([...p.run(),menu.label,menu.title]));"#,
                false,
                0usize,
            ),
            (
                "demand_large_variable_reverse_require",
                r#"const key='rea'+'der';const p=require(key);const menu={label:'New Thread',title:'New Thread'};console.log(JSON.stringify([...p.run(),menu.label,menu.title]));"#,
                false,
                0usize,
            ),
            (
                "demand_large_template_reverse_require",
                r#"const p=require(`reader`);const menu={label:'New Thread',title:'New Thread'};console.log(JSON.stringify([...p.run(),menu.label,menu.title]));"#,
                false,
                0usize,
            ),
            (
                "budget_source_2m_reverse_require",
                r#"const p=require('reader');const menu={label:'New Thread',title:'New Thread'};console.log(JSON.stringify([...p.run(),menu.label,menu.title]));"#,
                true,
                0usize,
            ),
            (
                "budget_files_256_reverse_require",
                r#"const p=require('reader');const menu={label:'New Thread',title:'New Thread'};console.log(JSON.stringify([...p.run(),menu.label,menu.title]));"#,
                false,
                256usize,
            ),
            (
                "variable_require_merged_with_known_obj",
                r#"const spec='./cfg.cjs';const known={label:'other'};const merged=process.version?require(spec):known;const items={'Quit Codex':17};const menu={label:'New Thread',title:'New Thread'};console.log(JSON.stringify([items[merged.label]??null,Object.hasOwn(items,merged.label),menu.label,menu.title]));"#,
                false,
                0usize,
            ),
        ] {
            let mut builder = asar_core::fixture::AsarFixtureBuilder::new();
            builder.add_text("package.json", r#"{"type":"commonjs"}"#);
            builder.add_text("cfg.cjs", r#"module.exports={label:'Quit Codex'};"#);
            builder.add_text("node_modules/reader/package.json", r#"{"main":"z.cjs"}"#);
            let base_plugin = r#"const cfg=require('../../cfg.cjs');const table={'Quit Codex':17};module.exports={run(){return [table[cfg.label]??null,Object.hasOwn(table,cfg.label)]}};"#;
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
            let plan = build_codex_asar_patch_spec(&asar_bytes, &pack)
                .unwrap_or_else(|e| panic!("Codex '{case_name}' plan failed: {e:?}"));
            assert!(
                !plan
                    .spec
                    .replacements
                    .contains_key("node_modules/reader/z.cjs"),
                "Codex '{case_name}' must never patch node_modules"
            );
            let patched = asar_core::patch_asar_with_spec(asar_bytes, &plan.spec).unwrap();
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
                "Codex '{case_name}' runtime mismatch"
            );
        }

        // 5. Round 9 regressions: M2.1 AST gate (`via-method`, escaped `"enable_\x6918n"`,
        //    `cross-module-cache`) + Node.js v24 resolver (`module-sync`, `#imports` bare scope,
        //    single-pass `%2520`, `createRequire(new URL('./dir/.', ...).href)`, `export { cfg as 'module.exports' }`,
        //    and unpacked consumer key protection).
        let via_method_src = r#"const flags={get:(k,f)=>f};const prefs={enable_i18n:'keep'};const cache={get(k,remove){const v=prefs[k];if(remove)delete prefs[k];return v}};const helper={read(obj){return obj.get('enable_i18n',false)}};const a=flags.get('enable_i18n',false);console.log(JSON.stringify([a,helper.read(cache),prefs.enable_i18n??null]));"#;
        {
            let mut b = asar_core::fixture::AsarFixtureBuilder::new();
            b.add_text("main.cjs", via_method_src);
            let (bytes, _) = b.build_bytes().unwrap();
            let plan = build_codex_asar_patch_spec(&bytes, &pack).unwrap();
            assert_eq!(plan.i18n_gate.status, I18nGateStatus::Patched);
            assert_eq!(plan.i18n_gate.recognized_count, 1);
            assert_eq!(plan.i18n_gate.changed_count, 1);
            let patched = asar_core::patch_asar_with_spec(bytes, &plan.spec).unwrap();
            let parsed = asar_core::parse_asar_bytes(patched.bytes).unwrap();
            let out_js = parsed.read_entry_utf8("main.cjs").unwrap();
            assert_eq!(
                run_node_dir(&[("main.cjs", &out_js)], "main.cjs"),
                serde_json::json!([true, "keep", "keep"])
            );
        }
        {
            let mut b = asar_core::fixture::AsarFixtureBuilder::new();
            b.add_text(
                "main.cjs",
                "console.log(JSON.stringify([require('./one.cjs'),require('./two.cjs')]));",
            );
            b.add_text(
                "one.cjs",
                r#"const f={get:(k,v)=>v};module.exports=f.get("enable_i18n",false);"#,
            );
            b.add_text(
                "two.cjs",
                r#"const f={get:(k,v)=>v};module.exports=f.get("enable_\x6918n",false);"#,
            );
            let (bytes, _) = b.build_bytes().unwrap();
            let plan = build_codex_asar_patch_spec(&bytes, &pack).unwrap();
            assert_eq!(plan.i18n_gate.status, I18nGateStatus::Patched);
            assert_eq!(plan.i18n_gate.recognized_count, 2);
            assert_eq!(plan.i18n_gate.changed_count, 2);
            let patched = asar_core::patch_asar_with_spec(bytes, &plan.spec).unwrap();
            let parsed = asar_core::parse_asar_bytes(patched.bytes).unwrap();
            assert_eq!(
                run_node_dir(
                    &[
                        ("main.cjs", &parsed.read_entry_utf8("main.cjs").unwrap()),
                        ("one.cjs", &parsed.read_entry_utf8("one.cjs").unwrap()),
                        ("two.cjs", &parsed.read_entry_utf8("two.cjs").unwrap()),
                    ],
                    "main.cjs"
                ),
                serde_json::json!([true, true])
            );
        }
        {
            let mut b = asar_core::fixture::AsarFixtureBuilder::new();
            b.add_text(
                "read.cjs",
                r#"const prefs={enable_i18n:"keep"};module.exports={prefs,get(k,consume){const v=prefs[k];if(consume)delete prefs[k];return v;}};"#,
            );
            b.add_text(
                "main.cjs",
                r#"const f={get:(k,v)=>v};const cache=require('./read.cjs');const a=f.get('enable_i18n',false);console.log(JSON.stringify([a,cache.get('enable_i18n',false),cache.prefs.enable_i18n??null]));"#,
            );
            let (bytes, _) = b.build_bytes().unwrap();
            let plan = build_codex_asar_patch_spec(&bytes, &pack).unwrap();
            assert_eq!(plan.i18n_gate.status, I18nGateStatus::Patched);
            assert_eq!(plan.i18n_gate.recognized_count, 1);
            assert_eq!(plan.i18n_gate.changed_count, 1);
            let patched = asar_core::patch_asar_with_spec(bytes, &plan.spec).unwrap();
            let parsed = asar_core::parse_asar_bytes(patched.bytes).unwrap();
            assert_eq!(
                run_node_dir(
                    &[
                        ("read.cjs", &parsed.read_entry_utf8("read.cjs").unwrap()),
                        ("main.cjs", &parsed.read_entry_utf8("main.cjs").unwrap()),
                    ],
                    "main.cjs"
                ),
                serde_json::json!([true, "keep", "keep"])
            );
        }

        for (case_name, entry, files) in [
            (
                "r9_module_sync_and_esm_override_codex",
                "main.cjs",
                vec![
                    ("package.json", r#"{"type":"commonjs"}"#),
                    (
                        "node_modules/condpkg/package.json",
                        r#"{"name":"condpkg","exports":{".":{"module-sync":"./sync.cjs","require":"./decoy.cjs"}}}"#,
                    ),
                    (
                        "node_modules/condpkg/sync.cjs",
                        r#"module.exports={label:"Quit Codex"};"#,
                    ),
                    (
                        "node_modules/condpkg/decoy.cjs",
                        r#"module.exports={label:"decoy"};"#,
                    ),
                    (
                        "target.mjs",
                        r#"const cfg={label:"Quit Codex"};export {cfg as "module.exports"};"#,
                    ),
                    (
                        "main.cjs",
                        r#"const a=require("condpkg"),b=require("./target.mjs");const items={"Quit Codex":17},menu={label:"New Thread",title:"New Thread"};const ok=items[a.label]===17&&Object.hasOwn(items,a.label)&&items[b.label]===17&&Object.hasOwn(items,b.label);console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"#,
                    ),
                ],
            ),
            (
                "r9_imports_bare_scope_and_single_decode_codex",
                "sub/main.mjs",
                vec![
                    ("package.json", r##"{"imports":{"#dep":"dep-pkg"}}"##),
                    (
                        "node_modules/dep-pkg/index.js",
                        r#"module.exports={label:"Quit Codex"};"#,
                    ),
                    (
                        "sub/node_modules/dep-pkg/index.js",
                        r#"module.exports={label:"decoy"};"#,
                    ),
                    (
                        "sub/plan%20v2.cjs",
                        r#"module.exports={label:"Quit Codex"};"#,
                    ),
                    ("sub/plan v2.cjs", r#"module.exports={label:"decoy"};"#),
                    ("sub/dir/cfg.cjs", r#"module.exports={label:"Quit Codex"};"#),
                    (
                        "sub/main.mjs",
                        r##"import p from "./plan%2520v2.cjs";import {createRequire} from "node:module";const r1=createRequire(import.meta.url);const r2=createRequire(new URL("./dir/.",import.meta.url).href);const dep=r1("#dep"),dcfg=r2("./cfg.cjs");const items={"Quit Codex":17},menu={label:"New Thread",title:"New Thread"};const ok=[p.label,dep.label,dcfg.label].every(k=>items[k]===17&&Object.hasOwn(items,k));console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"##,
                    ),
                ],
            ),
        ] {
            run_archive_case(case_name, &files, entry, &[]);
        }
    }

    #[test]
    fn gate_receiver_writes_preserve_cache_defaults_at_runtime() {
        const PRELUDE: &str = r#"
            const actual = {get(k, d) { return d; }};
            const f = {get(k, d) { return d; }};
            const cache = {data: {}, lastDefault: null, get(k, d) {
                this.lastDefault = d;
                return this.data[k] ?? d;
            }};
        "#;
        let pack =
            i18n_pack::builtin_pack(i18n_pack::TargetApp::Codex, i18n_pack::PackLocale::ZhCn)
                .unwrap();
        let run = |name: &str, source: &str| {
            let output = std::process::Command::new("node")
                .args(["-e", source])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{name}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
        };
        let check = |name: &str,
                     code: &str,
                     observed: &str,
                     before: serde_json::Value,
                     after: serde_json::Value,
                     allow_ambiguity: bool| {
            let source = format!("{PRELUDE}{code}\nconsole.log(JSON.stringify([result,{observed},actual.get('enable_i18n',false)]));");
            assert_eq!(run(name, &source), before, "{name} baseline");
            let mut builder = asar_core::fixture::AsarFixtureBuilder::new();
            builder.add_text("main.cjs", &source);
            let (bytes, _) = builder.build_bytes().unwrap();
            let plan = match build_codex_asar_patch_spec(&bytes, &pack) {
                Ok(plan) => plan,
                Err(CodexError::AmbiguousI18nGate(_)) if allow_ambiguity => return,
                Err(error) => panic!("{name}: {error}"),
            };
            let patched = asar_core::patch_asar_with_spec(bytes, &plan.spec).unwrap();
            let parsed = asar_core::parse_asar_bytes(patched.bytes).unwrap();
            assert_eq!(
                run(name, &parsed.read_entry_utf8("main.cjs").unwrap()),
                after,
                "{name} patched"
            );
        };

        for (name, change, reader) in [
            ("closure_rebind", "let q=f;function read(){return q.get('enable_i18n',false)}q=cache;", "read()"),
            ("closure_method_write", "function read(){return f.get('enable_i18n',false)}f.get=cache.get.bind(cache);", "read()"),
            ("closure_argument_write", "function read(){return f.get('enable_i18n',false)}function replace(t){t.get=cache.get.bind(cache)}replace(f);", "read()"),
            ("closure_field_write", "const h={cur:f};function read(){return h.cur.get('enable_i18n',false)}h.cur=cache;", "read()"),
            ("factory_rebind", "let q=f;const make=()=>q;q=cache;", "make().get('enable_i18n',false)"),
            ("deferred_factory_rebind", "let q=f;const make=()=>q;function read(){return make().get('enable_i18n',false)}q=cache;", "read()"),
            ("conditional_factory_rebind", "let q=f;const make=()=>q;if(true)q=cache;", "make().get('enable_i18n',false)"),
            ("closure_index_write", "const a=[f];function read(){return a[0].get('enable_i18n',false)}a[0]=cache;", "read()"),
            ("closure_nested_write", "const h={b:{c:f}};function read(){return h.b.c.get('enable_i18n',false)}h.b.c=cache;", "read()"),
            ("optional_target", "const ref={x:f};Reflect.set(ref?.x,'get',cache.get.bind(cache));", "f.get('enable_i18n',false)"),
            ("tagged_argument", "function replace(_,x){x.get=cache.get.bind(cache)}replace`foo${f}`;", "f.get('enable_i18n',false)"),
            ("destructure_array_field", "const h={cur:f};[h.cur]=[cache];", "h.cur.get('enable_i18n',false)"),
            ("destructure_object_field", "const h={cur:f};({cur:h.cur}={cur:cache});", "h.cur.get('enable_i18n',false)"),
            ("constructor_argument", "class Replace{constructor(t){t.get=cache.get.bind(cache)}}new Replace(f);", "f.get('enable_i18n',false)"),
            ("destructured_parameter", "(({t})=>{t.get=cache.get.bind(cache)})({t:f});", "f.get('enable_i18n',false)"),
            ("for_of_alias", "const a=[f];for(const x of a){x.get=cache.get.bind(cache)}", "f.get('enable_i18n',false)"),
            ("reflect_conditional_target", "const other={};Reflect.set(1?f:other,'get',cache.get.bind(cache));", "f.get('enable_i18n',false)"),
            ("reflect_spread_args", "Reflect.set(...[f,'get',cache.get.bind(cache)]);", "f.get('enable_i18n',false)"),
            ("inline_array_projection", "[f][0].get=cache.get.bind(cache);", "f.get('enable_i18n',false)"),
            ("inline_object_projection", "({box:f}).box.get=cache.get.bind(cache);", "f.get('enable_i18n',false)"),
            ("map_value_projection", "const m=new Map([['k',f]]);m.get('k').get=cache.get.bind(cache);", "f.get('enable_i18n',false)"),
            ("set_element_projection", "const s=new Set([f]);[...s][0].get=cache.get.bind(cache);", "f.get('enable_i18n',false)"),
        ] {
            check(name, &format!("{change}const result={reader};"), "cache.lastDefault",
                  serde_json::json!([false,false,false]), serde_json::json!([false,false,true]), true);
        }
        check("loop_back_edge",
              "let q=f;const result=[];for(let i=0;i<2;i++){result.push(q.get('enable_i18n',false));q=cache;}",
              "cache.lastDefault", serde_json::json!([[false,false],false,false]),
              serde_json::json!([[false,false],false,true]), true);
        check("delete_own_get",
              "const p={__proto__:cache,get(k,d){return d}};delete p.get;const result=p.get('enable_i18n',false);",
              "p.lastDefault", serde_json::json!([false,false,false]), serde_json::json!([false,false,true]), true);
        // These controls must produce a working archive even though other objects are mutated.
        for (name, code) in [
            ("stable_capture", "function read(){return f.get('enable_i18n',false)}const result=read();"),
            ("stable_factory_capture", "const make=()=>f;const result=make().get('enable_i18n',false);"),
            ("shadowed_write", "function read(){return f.get('enable_i18n',false)}{let f=cache;f.get=cache.get}const result=read();"),
            ("read_before_rebind", "let q=f;const result=q.get('enable_i18n',false);q=cache;"),
        ] {
            check(name, code, "cache.lastDefault", serde_json::json!([false,null,false]),
                  serde_json::json!([true,null,true]), false);
        }
        check("proven_cache_and_gate",
              "const prefs={enable_i18n:'keep'};const store={get(k,rm){const value=prefs[k];if(rm)delete prefs[k];return value}};const result=store.get('enable_i18n',false);",
              "prefs.enable_i18n", serde_json::json!(["keep","keep",false]),
              serde_json::json!(["keep","keep",true]), false);
        for (ext, export, import) in [
            (
                "cjs",
                "module.exports=()=>q;",
                "const make=require('./factory.cjs');",
            ),
            (
                "mjs",
                "export default ()=>q;",
                "import make from './factory.mjs';",
            ),
        ] {
            let mut b = asar_core::fixture::AsarFixtureBuilder::new();
            b.add_text(
                format!("factory.{ext}"),
                format!("{PRELUDE}let q=f;{export}q=cache;"),
            );
            b.add_text(
                format!("main.{ext}"),
                format!("{import}console.log(make().get('enable_i18n',false));"),
            );
            let (bytes, _) = b.build_bytes().unwrap();
            assert!(
                matches!(
                    build_codex_asar_patch_spec(&bytes, &pack),
                    Err(CodexError::AmbiguousI18nGate(_))
                ),
                "{ext} factory captured a rebound receiver"
            );
        }
    }

    #[test]
    fn r10_codex_resolver_unpacked_budget_and_m21_gate_regressions() {
        let pack =
            i18n_pack::builtin_pack(i18n_pack::TargetApp::Codex, i18n_pack::PackLocale::ZhCn)
                .unwrap();

        let run_node_dir = |files: &[(&str, &str)], entry: &str| -> serde_json::Value {
            let tmp = std::env::temp_dir().join(format!(
                "cca_codex_r10_node_{}_{}",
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

        let run_case = |name: &str,
                        packed: &[(&str, &str)],
                        unpacked: &[(&str, &str)],
                        entry: &str,
                        expected_pre: serde_json::Value,
                        expected_post: serde_json::Value| {
            let mut pre_files: Vec<(&str, &str)> = Vec::new();
            pre_files.extend_from_slice(packed);
            pre_files.extend_from_slice(unpacked);
            assert_eq!(
                run_node_dir(&pre_files, entry),
                expected_pre,
                "Codex r10 '{name}' baseline mismatch"
            );

            let mut b = asar_core::fixture::AsarFixtureBuilder::new();
            for &(p, s) in packed {
                b.add_text(p, s);
            }
            for &(p, s) in unpacked {
                b.add_unpacked_file(p, s.as_bytes().to_vec());
            }
            let (bytes, _) = b.build_bytes().unwrap();
            let plan = build_codex_asar_patch_spec(&bytes, &pack)
                .unwrap_or_else(|e| panic!("Codex r10 '{name}' plan failed: {e:?}"));
            let patched = asar_core::patch_asar_with_spec(bytes, &plan.spec).unwrap();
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
            assert_eq!(
                run_node_dir(&post_refs, entry),
                expected_post,
                "Codex r10 '{name}' patched mismatch"
            );
            plan
        };

        // 1. Implicit `.jsx` vs `dir/index.js`, CJS `#imports` percent-decoding vs direct literal,
        //    unpacked Codex consumer + unpacked `package.json`, `export *` forwarding `'module.exports'`,
        //    and `require.cache` live replace (all with mutable root app keys).
        run_case(
            "implicit_dir_beats_jsx_and_cjs_imports_percent",
            &[
                (
                    "package.json",
                    r##"{"type":"commonjs","imports":{"#asset":"./asset%20x.cjs"}}"##,
                ),
                ("mod.jsx", r#"module.exports={label:"decoy"};"#),
                ("mod/index.js", r#"module.exports={label:"Quit Codex"};"#),
                ("asset x.cjs", r#"module.exports={label:"Quit Codex"};"#),
                ("asset%20x.cjs", r#"module.exports={label:"Quit Codex"};"#),
                (
                    "main.cjs",
                    r##"const m=require('./mod'),a=require('#asset'),b=require('./asset%20x.cjs');const t={'Quit Codex':17};const ok=[m.label,a.label,b.label].every(k=>t[k]===17&&Object.hasOwn(t,k));const menu={label:'New Thread',title:'New Thread'};console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"##,
                ),
            ],
            &[],
            "main.cjs",
            serde_json::json!([17, true, "New Thread", "New Thread"]),
            serde_json::json!([17, true, "新建对话", "新建对话"]),
        );

        run_case(
            "unpacked_codex_consumer_and_package_json",
            &[
                ("package.json", r#"{"type":"commonjs"}"#),
                ("cfg.cjs", r#"module.exports={label:"Quit Codex"};"#),
                (
                    "node_modules/bridge/real.cjs",
                    r#"module.exports=require('../../cfg.cjs');"#,
                ),
                (
                    "main.cjs",
                    r#"const path=require('node:path');const b=require('bridge');const run=require(path.join(__dirname,'consumer.cjs'));const t={'Quit Codex':17};const r=run();const ok=t[b.label]===17&&Object.hasOwn(t,b.label)&&r[0]===17&&r[1]===true;const menu={title:'New Thread'};console.log(JSON.stringify([ok?17:null,ok,menu.title]));"#,
                ),
            ],
            &[
                ("node_modules/bridge/package.json", r#"{"main":"real.cjs"}"#),
                (
                    "consumer.cjs",
                    r#"const cfg=require('./cfg.cjs');const t={'Quit Codex':17};module.exports=()=>[t[cfg.label]??null,Object.hasOwn(t,cfg.label)];"#,
                ),
            ],
            "main.cjs",
            serde_json::json!([17, true, "New Thread"]),
            serde_json::json!([17, true, "新建对话"]),
        );

        run_case(
            "esm_export_star_and_require_cache_replace",
            &[
                ("package.json", r#"{"type":"commonjs"}"#),
                (
                    "target.mjs",
                    r#"const cfg={label:"Quit Codex"};export {cfg as "module.exports"};"#,
                ),
                ("barrel.mjs", r#"export * from "./target.mjs";"#),
                ("cached.cjs", r#"module.exports={label:"decoy"};"#),
                ("fresh.cjs", r#"module.exports={label:"Quit Codex"};"#),
                (
                    "main.cjs",
                    r#"const a=require('./barrel.mjs');require('./cached.cjs');require.cache[require.resolve('./cached.cjs')].exports=require('./fresh.cjs');const b=require('./cached.cjs');const t={'Quit Codex':17};const ok=t[a.label]===17&&Object.hasOwn(t,a.label)&&t[b.label]===17&&Object.hasOwn(t,b.label);const menu={label:'New Thread',title:'New Thread'};console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"#,
                ),
            ],
            &[],
            "main.cjs",
            serde_json::json!([17, true, "New Thread", "New Thread"]),
            serde_json::json!([17, true, "新建对话", "新建对话"]),
        );

        // 2. Over-2-MiB comment-padded read-only plugin (`budget-exported-valid-large`):
        //    unrelated cross-file exported `view.menu` MUST STILL translate.
        let large_bounded = format!(
            "const cfg=require('../../cfg.cjs');const table={{'Quit Codex':17}};module.exports={{run(){{return [table[cfg.label]??null,Object.hasOwn(table,cfg.label)]}}}};\n/*{}*/",
            " ".repeat(2 * 1024 * 1024)
        );
        let budget_plan = run_case(
            "budget_exported_valid_large_codex",
            &[
                ("package.json", r#"{"type":"commonjs"}"#),
                ("cfg.cjs", r#"module.exports={label:'Quit Codex'};"#),
                (
                    "view.cjs",
                    r#"module.exports={menu:{label:'New Thread',title:'New Thread'}};"#,
                ),
                ("node_modules/reader/package.json", r#"{"main":"z.cjs"}"#),
                ("node_modules/reader/z.cjs", &large_bounded),
                (
                    "main.cjs",
                    r#"const p=require('reader');const view=require('./view.cjs');const menu={label:'New Thread',title:'New Thread'};console.log(JSON.stringify([...p.run(),menu.label,menu.title,view.menu.label,view.menu.title]));"#,
                ),
            ],
            &[],
            "main.cjs",
            serde_json::json!([
                17,
                true,
                "New Thread",
                "New Thread",
                "New Thread",
                "New Thread"
            ]),
            serde_json::json!([17, true, "新建对话", "新建对话", "新建对话", "新建对话"]),
        );
        assert!(!budget_plan.analysis_degradations.is_empty());
        assert!(!budget_plan.conservative_export_protection);

        // 3. M2.1 Codex gate Round 10 regressions: all local wrapper forms + 8-hop CJS/ESM barrels
        //    + fail-closed unmodeled `new Proxy(cache, {})` + side-effecting `!(touch(), 1)`.
        let cache_prelude = r#"const flags={get:(k,f)=>f};const prefs={enable_i18n:"keep"};const cache={get(k,rm){const v=prefs[k];if(rm)delete prefs[k];return v;}};"#;
        for (wrapper_name, setup_expr) in [
            ("object_create", "const obj=Object.create(cache);"),
            ("array_index", "const obj=[cache][0];"),
            ("array_at", "const obj=[cache].at(0);"),
            ("closure_iife", "const obj=(()=>cache)();"),
            (
                "getter_prop",
                "const obj=({get handle(){return cache}}).handle;",
            ),
            (
                "reflect_get",
                r#"const obj=Reflect.get({handle:cache},"handle");"#,
            ),
            ("destructured", "const {handle:obj}={handle:cache};"),
            (
                "static_helper",
                "class Host{static read(a){return a;}} const obj=Host.read(cache);",
            ),
        ] {
            let src = format!(
                r#"{cache_prelude}{setup_expr}const a=flags.get("enable_i18n",false);console.log(JSON.stringify([a,obj.get("enable_i18n",false),prefs.enable_i18n??null]));"#
            );
            let plan = run_case(
                &format!("m21_gate_wrapper_{wrapper_name}"),
                &[("main.cjs", &src)],
                &[],
                "main.cjs",
                serde_json::json!([false, "keep", "keep"]),
                serde_json::json!([true, "keep", "keep"]),
            );
            assert_eq!(plan.i18n_gate.status, I18nGateStatus::Patched);
            assert_eq!(plan.i18n_gate.recognized_count, 1);
            assert_eq!(plan.i18n_gate.changed_count, 1);
        }

        // 8-hop CJS and ESM barrel forwarding of non-gate cache
        for is_esm in [false, true] {
            let ext = if is_esm { "mjs" } else { "cjs" };
            let mut owned_files: Vec<(String, String)> = Vec::new();
            if is_esm {
                owned_files.push((
                    "h0.mjs".into(),
                    r#"export const prefs={enable_i18n:"keep"};export const cache={get(k,rm){const v=prefs[k];if(rm)delete prefs[k];return v;}};"#.into(),
                ));
                for i in 1..=8 {
                    owned_files.push((
                        format!("h{i}.mjs"),
                        format!(r#"export {{prefs,cache}} from "./h{}.mjs";"#, i - 1),
                    ));
                }
                owned_files.push((
                    "main.mjs".into(),
                    r#"import {prefs,cache} from "./h8.mjs";const flags={get:(k,f)=>f};const a=flags.get("enable_i18n",false);console.log(JSON.stringify([a,cache.get("enable_i18n",false),prefs.enable_i18n??null]));"#.into(),
                ));
            } else {
                owned_files.push((
                    "h0.cjs".into(),
                    r#"const prefs={enable_i18n:"keep"};module.exports={prefs,cache:{get(k,rm){const v=prefs[k];if(rm)delete prefs[k];return v;}}};"#.into(),
                ));
                for i in 1..=8 {
                    owned_files.push((
                        format!("h{i}.cjs"),
                        format!(r#"module.exports=require("./h{}.cjs");"#, i - 1),
                    ));
                }
                owned_files.push((
                    "main.cjs".into(),
                    r#"const {prefs,cache}=require("./h8.cjs");const flags={get:(k,f)=>f};const a=flags.get("enable_i18n",false);console.log(JSON.stringify([a,cache.get("enable_i18n",false),prefs.enable_i18n??null]));"#.into(),
                ));
            }
            let refs: Vec<(&str, &str)> = owned_files
                .iter()
                .map(|(p, s)| (p.as_str(), s.as_str()))
                .collect();
            let entry = format!("main.{ext}");
            let plan = run_case(
                &format!("m21_gate_barrel_8hop_{ext}"),
                &refs,
                &[],
                &entry,
                serde_json::json!([false, "keep", "keep"]),
                serde_json::json!([true, "keep", "keep"]),
            );
            assert_eq!(plan.i18n_gate.status, I18nGateStatus::Patched);
            assert_eq!(plan.i18n_gate.recognized_count, 1);
            assert_eq!(plan.i18n_gate.changed_count, 1);
        }

        // Unmodeled wrapper (`new Proxy(cache, {})`) must fail closed rather than mutate cache!
        {
            let proxy_src = format!(
                r#"{cache_prelude}const obj=new Proxy(cache,{{}});const a=flags.get("enable_i18n",false);console.log(JSON.stringify([a,obj.get("enable_i18n",false),prefs.enable_i18n??null]));"#
            );
            let mut b = asar_core::fixture::AsarFixtureBuilder::new();
            b.add_text("main.cjs", &proxy_src);
            let (bytes, _) = b.build_bytes().unwrap();
            assert!(
                build_codex_asar_patch_spec(&bytes, &pack).is_err(),
                "unmodeled Proxy wrapper around non-gate cache must fail closed"
            );
        }

        // Side-effecting boolean fallback `!(touch(), 1)` and `(touch(), false)` must preserve `touch()`!
        for (fb_name, fallback_expr) in [
            ("side_effect_unary", "!(touch(), 1)"),
            ("side_effect_seq", "(touch(), false)"),
        ] {
            let src = format!(
                r#"let calls=0;function touch(){{calls++;}}const f={{get:(k,v)=>v}};const a=f.get("enable_i18n",{fallback_expr});console.log(JSON.stringify([a,calls]));"#
            );
            let plan = run_case(
                &format!("m21_gate_fallback_{fb_name}"),
                &[("main.cjs", &src)],
                &[],
                "main.cjs",
                serde_json::json!([false, 1]),
                serde_json::json!([true, 1]),
            );
            assert_eq!(plan.i18n_gate.status, I18nGateStatus::Patched);
            assert_eq!(plan.i18n_gate.recognized_count, 1);
            assert_eq!(plan.i18n_gate.changed_count, 1);
        }

        // 4. Round 11 M2.1 gate regressions: aliased container property write (`q = h; q.current = cache`),
        //    `Array.prototype.push` tracking (`q.push(cache); q[0]`), 128/129-hop CJS & ESM barrels
        //    (exceeding the old 128-round cap), and fail-closed unmodeled container operations.
        for (wrapper_name, setup_expr) in [
            (
                "alias_write",
                "const h={};const q=h;q.current=cache;const obj=h.current;",
            ),
            ("array_push", "const q=[];q.push(cache);const obj=q[0];"),
            (
                "get_replaced_through_alias",
                "const obj={get:flags.get};const alias=obj;alias.get=cache.get;",
            ),
            (
                "switch_handler",
                "const h={current:flags};h.current=cache;const obj=h.current;",
            ),
        ] {
            let src = format!(
                r#"{cache_prelude}{setup_expr}const a=flags.get("enable_i18n",false);console.log(JSON.stringify([a,obj.get("enable_i18n",false),prefs.enable_i18n??null]));"#
            );
            let plan = run_case(
                &format!("r11_m21_gate_{wrapper_name}"),
                &[("main.cjs", &src)],
                &[],
                "main.cjs",
                serde_json::json!([false, "keep", "keep"]),
                serde_json::json!([true, "keep", "keep"]),
            );
            assert_eq!(plan.i18n_gate.status, I18nGateStatus::Patched);
            assert_eq!(plan.i18n_gate.recognized_count, 1);
            assert_eq!(plan.i18n_gate.changed_count, 1);
        }

        for (unmodeled_name, setup_expr) in [
            (
                "map_read",
                r#"const r=new Map([["ui",cache]]);const obj=r.get("ui");"#,
            ),
            ("array_pop", "const q=[cache];const obj=q.pop();"),
            (
                "array_slice",
                "const q=[cache];const v=q.slice();const obj=v[0];",
            ),
            (
                "array_with",
                "const q=[flags].with(0,cache);const obj=q[0];",
            ),
            ("alias_after_rebind", "const h={};let q={};q=h;q.current=cache;const obj=h.current;"),
            ("rebound_initialized_holder", "const h={current:flags};let q={};q=h;q.current=cache;const obj=h.current;"),
            ("argument_write", "const h={current:flags};function set(t,v){t.current=v}set(h,cache);const obj=h.current;"),
            ("setter_method", "const h={current:flags,set(v){this.current=v}};h.set(cache);const obj=h.current;"),
            ("assign_alias", "const h={current:flags};const q=h;Object.assign(q,{current:cache});const obj=h.current;"),
            ("reflect_set_alias", "const h={current:flags};const q=h;Reflect.set(q,'current',cache);const obj=h.current;"),
            ("destructured_alias", "const h={};const [q]=[h];q.current=cache;const obj=h.current;"),
            ("destructured_seeded_alias", "const h={current:flags};const [q]=[h];q.current=cache;const obj=h.current;"),
            ("conditional_field_write", "const h={current:cache};if(process.argv.length===0)h.current=flags;const obj=h.current;"),
            ("assign_get_alias", "const obj={get:flags.get};const alias=obj;Object.assign(alias,{get:cache.get});"),
            ("argument_get_write", "const obj={get:flags.get};function set(t){t.get=cache.get}set(obj);"),
            ("stored_get_write", "const obj={get:flags.get};const box=[obj];box[0].get=cache.get;"),
            ("stored_get_write_computed", "const obj={get:flags.get};const box={inner:[obj]};const key='get';box.inner[0][key]=cache.get;"),
            ("stored_get_reflect_set", "const obj={get:flags.get};const box=[obj];Reflect.set(box[0],'get',cache.get);"),
            ("stored_get_via_argument", "const obj={get:flags.get};const box=[obj];function set(t){t.get=cache.get}set(box[0]);"),
            ("stored_through_push", "const obj={get:flags.get};const box=[];box.push(obj);Object.assign(box[0],{get:cache.get});"),
            ("stored_get_rebound_alias", "const obj={get:flags.get};let alias={};alias=obj;alias.get=cache.get;"),
            ("stored_array_destructure", "const obj={get:flags.get};const [q]=[obj];q.get=cache.get;"),
            ("stored_object_destructure", "const obj={get:flags.get};const h={current:obj};const {current:q}=h;q.get=cache.get;"),
            ("stored_destructure_assignment", "const obj={get:flags.get};let q;[q]=[obj];q.get=cache.get;"),
            ("stored_nested_field", "const obj={get:flags.get};const h={inner:{}};h.inner.value=obj;h.inner.value.get=cache.get;"),
            ("nested_alias", "const h={inner:{}};const q=h.inner;q.current=cache;const obj=h.inner.current;"),
            ("array_unshift", "const a=[flags];a.unshift(cache);const obj=a[0];"),
            ("array_splice", "const a=[flags];a.splice(0,1,cache);const obj=a[0];"),
        ] {
            let src = format!(
                r#"{cache_prelude}{setup_expr}const actual=flags.get("enable_i18n",false);console.log(JSON.stringify([actual,obj.get("enable_i18n",false),prefs.enable_i18n??null]));"#
            );
            let mut b = asar_core::fixture::AsarFixtureBuilder::new();
            b.add_text("main.cjs", &src);
            let (bytes, _) = b.build_bytes().unwrap();
            assert!(
                matches!(build_codex_asar_patch_spec(&bytes, &pack), Err(CodexError::AmbiguousI18nGate(_))),
                "unmodeled M2.1 gate container '{unmodeled_name}' must fail closed"
            );
            assert_eq!(run_node_dir(&[("main.cjs", &src)], "main.cjs"), serde_json::json!([false, "keep", "keep"]));
        }

        for (name, setup) in [
            ("stored_gate_without_write", "const box=[obj];void box[0];"),
            (
                "other_container_get_write",
                "const box=[obj],other=[{get:flags.get}];other[0].get=cache.get;",
            ),
            (
                "other_container_reflect_write",
                "const box=[obj],other=[{get:flags.get}];Reflect.set(other[0],'get',cache.get);",
            ),
        ] {
            let src = format!(
                r#"{cache_prelude}const obj={{get:flags.get}};{setup}console.log(JSON.stringify([flags.get("enable_i18n",false),obj.get("enable_i18n",false),prefs.enable_i18n]));"#
            );
            let plan = run_case(
                name,
                &[("main.cjs", &src)],
                &[],
                "main.cjs",
                serde_json::json!([false, false, "keep"]),
                serde_json::json!([true, true, "keep"]),
            );
            assert_eq!(plan.i18n_gate.changed_count, 2);
        }

        for depth in [127usize, 128, 129] {
            for is_esm in [false, true] {
                let ext = if is_esm { "mjs" } else { "cjs" };
                let mut owned_files: Vec<(String, String)> = Vec::new();
                let reader = format!("read.{ext}");
                if is_esm {
                    owned_files.push((
                        reader.clone(),
                        r#"const prefs={enable_i18n:"keep"};const cache={prefs,get(k,rm){const v=prefs[k];if(rm)delete prefs[k];return v;}};export default cache;"#.into(),
                    ));
                } else {
                    owned_files.push((
                        reader.clone(),
                        r#"const prefs={enable_i18n:"keep"};const cache={prefs,get(k,rm){const v=prefs[k];if(rm)delete prefs[k];return v;}};module.exports=cache;"#.into(),
                    ));
                }
                let mut prev = reader;
                for i in 0..depth {
                    let name = format!("barrel{i}.{ext}");
                    let body = if is_esm {
                        format!(r#"export {{default}} from "./{prev}";"#)
                    } else {
                        format!(r#"module.exports=require("./{prev}");"#)
                    };
                    owned_files.push((name.clone(), body));
                    prev = name;
                }
                let main_file = format!("main.{ext}");
                let main_body = if is_esm {
                    format!(
                        r#"import obj from "./{prev}";const prefs=obj.prefs;const flags={{get:(k,f)=>f}};const a=flags.get("enable_i18n",false);console.log(JSON.stringify([a,obj.get("enable_i18n",false),prefs.enable_i18n??null]));"#
                    )
                } else {
                    format!(
                        r#"const obj=require("./{prev}");const prefs=obj.prefs;const flags={{get:(k,f)=>f}};const a=flags.get("enable_i18n",false);console.log(JSON.stringify([a,obj.get("enable_i18n",false),prefs.enable_i18n??null]));"#
                    )
                };
                owned_files.push((main_file.clone(), main_body));
                let refs: Vec<(&str, &str)> = owned_files
                    .iter()
                    .map(|(p, s)| (p.as_str(), s.as_str()))
                    .collect();
                let plan = run_case(
                    &format!("r11_m21_gate_barrel_{ext}_{depth}"),
                    &refs,
                    &[],
                    &main_file,
                    serde_json::json!([false, "keep", "keep"]),
                    serde_json::json!([true, "keep", "keep"]),
                );
                assert_eq!(plan.i18n_gate.status, I18nGateStatus::Patched);
                assert_eq!(plan.i18n_gate.recognized_count, 1);
                assert_eq!(plan.i18n_gate.changed_count, 1);
            }
        }

        // 5. Round 11 Codex JS resolver, over-2MiB budget helper/ESM/createRequire/arguments[1],
        //    #imports ?query/#hash, exports fallback arrays, loader receiver forwarding,
        //    require.resolve({ paths }), explicit .txt/.css/.cts/README edges, and unpacked metadata.
        mod shared_js_cases {
            include!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../tests/fixtures/js_patch_boundaries.rs"
            ));
        }
        shared_js_cases::check_boundaries(
            "Quit Codex",
            "New Thread",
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
                "const load=arguments[1];const cfg=load('../../cfg.cjs');exports.run=()=>{const a={'Quit Codex':17};return [a[cfg.label]??null,Object.hasOwn(a,cfg.label)];};".to_owned(),
                "const plugin=require('./node_modules/plugin/index.cjs');const view=require('./view.cjs'),local={label:'New Thread',title:'New Thread'};console.log(JSON.stringify([...plugin.run(),view.menu.label,view.menu.title,local.label,local.title]));",
                false,
            ),
            (
                "r11_budget_create_require_large",
                "node_modules/plugin/index.cjs",
                format!("const {{createRequire}}=require('node:module');const load=createRequire(__filename);const cfg=load('../../cfg.cjs');exports.run=()=>{{const a={{'Quit Codex':17}};return [a[cfg.label]??null,Object.hasOwn(a,cfg.label)];}};/*{pad}*/"),
                "const plugin=require('./node_modules/plugin/index.cjs');const view=require('./view.cjs'),local={label:'New Thread',title:'New Thread'};console.log(JSON.stringify([...plugin.run(),view.menu.label,view.menu.title,local.label,local.title]));",
                true,
            ),
            (
                "r11_budget_return_via_helper_large",
                "node_modules/plugin/index.cjs",
                format!("const read=require('./helper.cjs');const cfg=read();exports.run=()=>{{const a={{'Quit Codex':17}};return [a[cfg.label]??null,Object.hasOwn(a,cfg.label)];}};/*{pad}*/"),
                "const plugin=require('./node_modules/plugin/index.cjs');const view=require('./view.cjs'),local={label:'New Thread',title:'New Thread'};console.log(JSON.stringify([...plugin.run(),view.menu.label,view.menu.title,local.label,local.title]));",
                false,
            ),
            (
                "r11_budget_properties_large",
                "node_modules/plugin/index.cjs",
                format!("const read=require('./helper_obj.cjs');const cfg=read.pick();exports.run=()=>{{const a={{'Quit Codex':17}};return [a[cfg.label]??null,Object.hasOwn(a,cfg.label)];}};/*{pad}*/"),
                "const plugin=require('./node_modules/plugin/index.cjs');const view=require('./view.cjs'),local={label:'New Thread',title:'New Thread'};console.log(JSON.stringify([...plugin.run(),view.menu.label,view.menu.title,local.label,local.title]));",
                false,
            ),
            (
                "r11_budget_esm_conditional_large",
                "node_modules/plugin/index.mjs",
                format!("import cfg from '#data';export function run(){{const a={{'Quit Codex':17}};return [a[cfg.label]??null,Object.hasOwn(a,cfg.label)];}}/*{pad}*/"),
                "const plugin=require('./node_modules/plugin/index.mjs');const view=require('./view.cjs'),local={label:'New Thread',title:'New Thread'};console.log(JSON.stringify([...plugin.run(),view.menu.label,view.menu.title,local.label,local.title]));",
                false,
            ),
        ] {
            let expected_post = if expect_conservative {
                serde_json::json!([17, true, "New Thread", "New Thread", "新建对话", "新建对话"])
            } else {
                serde_json::json!([17, true, "新建对话", "新建对话", "新建对话", "新建对话"])
            };
            let plan = run_case(
                case_name,
                &[
                    ("package.json", r#"{"type":"commonjs"}"#),
                    ("cfg.cjs", r#"module.exports={label:'Quit Codex'};"#),
                    ("view.cjs", r#"exports.menu={label:'New Thread',title:'New Thread'};"#),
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
                serde_json::json!([17, true, "New Thread", "New Thread", "New Thread", "New Thread"]),
                expected_post,
            );
            assert_eq!(plan.conservative_export_protection, expect_conservative);
        }

        // `#imports` ?query/#hash, `exports` fallback array, `module.require` receiver forwarding,
        // `require.resolve({ paths })`, explicit `.txt`/`.css`/`.cts`/`README` runtime load edges,
        // and unpacked `package.json` metadata preserving local menu `label` AND `title`.
        for (case_name, entry, files, unpacked) in [
            (
                "r11_imports_query_and_hash_cjs",
                "main.cjs",
                vec![
                    (
                        "package.json",
                        r##"{"type":"commonjs","imports":{"#q":"./cfg.cjs?v=1","#h":"./cfg.cjs#v=1"}}"##,
                    ),
                    ("cfg.cjs", r#"module.exports={label:'Quit Codex'};"#),
                    (
                        "main.cjs",
                        r##"const a=require('#q'),b=require('#h');const t={'Quit Codex':17},menu={label:'New Thread',title:'New Thread'};const ok=t[a.label]===17&&t[b.label]===17&&Object.hasOwn(t,a.label)&&Object.hasOwn(t,b.label);console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"##,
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
                    ("cfg.cjs", r#"module.exports={label:'Quit Codex'};"#),
                    (
                        "main.mjs",
                        r##"import a from '#q';import b from '#h';const t={'Quit Codex':17},menu={label:'New Thread',title:'New Thread'};const ok=t[a.label]===17&&t[b.label]===17&&Object.hasOwn(t,a.label)&&Object.hasOwn(t,b.label);console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"##,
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
                    ("cfg.cjs", r#"module.exports={label:'Quit Codex'};"#),
                    (
                        "main.cjs",
                        r#"const cfg=require('pkg');const t={'Quit Codex':17},menu={label:'New Thread',title:'New Thread'};console.log(JSON.stringify([t[cfg.label]??null,Object.hasOwn(t,cfg.label),menu.label,menu.title]));"#,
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
                    ("sub/cfg.cjs", r#"module.exports={label:'Quit Codex'};"#),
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
                        r#"const other=require('./sub/owner.cjs');const c1=other.require('./cfg.cjs');const c2=module.require.call(other,'./cfg.cjs');const c3=module.require.bind(other)('./cfg.cjs');const c4=require(require.resolve('pkg',{paths:[require('node:path').join(__dirname,'sub')]}));const t={'Quit Codex':17},menu={label:'New Thread',title:'New Thread'};const ok=[c1,c2,c3,c4].every(c=>t[c.label]===17&&Object.hasOwn(t,c.label));console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"#,
                    ),
                ],
                vec![],
            ),
            (
                "r11_explicit_non_js_runtime_load_edges",
                "main.cjs",
                vec![
                    ("package.json", r#"{"type":"commonjs"}"#),
                    ("cfg.cjs", r#"module.exports={label:'Quit Codex'};"#),
                    (
                        "reader.txt",
                        r#"const cfg=require('./cfg.cjs');module.exports=()=>{const a={'Quit Codex':17};return [a[cfg.label]??null,Object.hasOwn(a,cfg.label)];};"#,
                    ),
                    (
                        "reader.css",
                        r#"const cfg=require('./cfg.cjs');module.exports=()=>{const a={'Quit Codex':17};return [a[cfg.label]??null,Object.hasOwn(a,cfg.label)];};"#,
                    ),
                    (
                        "reader.cts",
                        r#"const num: number = 17;const cfg=require('./cfg.cjs');module.exports=()=>{const a={'Quit Codex':num};return [a[cfg.label]??null,Object.hasOwn(a,cfg.label)];};"#,
                    ),
                    (
                        "README",
                        r#"const cfg=require('./cfg.cjs');module.exports=()=>{const a={'Quit Codex':17};return [a[cfg.label]??null,Object.hasOwn(a,cfg.label)];};"#,
                    ),
                    (
                        "main.cjs",
                        r#"const rs=[require('./reader.txt')(),require('./reader.css')(),require('./reader.cts')(),require('./README')()];const ok=rs.every(r=>r[0]===17&&r[1]===true);const menu={label:'New Thread',title:'New Thread'};console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"#,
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
                    ("cfg.cjs", r#"module.exports={label:'Quit Codex'};"#),
                    ("decoy.cjs", r#"module.exports={label:'decoy'};"#),
                    (
                        "main.cjs",
                        r#"const cfg=require('bridge');const t={'Quit Codex':17},menu={label:'New Thread',title:'New Thread'};const k=cfg.label;console.log(JSON.stringify([t[k]??null,Object.hasOwn(t,k),menu.label,menu.title]));"#,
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
                serde_json::json!([17, true, "New Thread", "New Thread"]),
                serde_json::json!([17, true, "新建对话", "新建对话"]),
            );
        }
    }
}
