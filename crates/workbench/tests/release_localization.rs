//! Read-only smoke tests for release archives. Supply unmodified client resources.
// SPDX-License-Identifier: AGPL-3.0-only

use asar_core::spooled_replacements;
use i18n_pack::{builtin_pack, PackLocale, TargetApp};
use std::{collections::BTreeMap, path::PathBuf};

const LOCALES: [PackLocale; 2] = [PackLocale::ZhCn, PackLocale::ZhTw];

#[test]
#[ignore = "Set CCA_AG_ASAR to the original 2.40.0 standalone app.asar"]
fn antigravity_release() {
    let file = PathBuf::from(std::env::var_os("CCA_AG_ASAR").unwrap());
    let dir = tempfile::tempdir().unwrap();
    for locale in LOCALES {
        let pack = builtin_pack(TargetApp::Antigravity, locale).unwrap();
        let plan = adapter_antigravity::plan_antigravity_asar_file(
            &file,
            &pack,
            adapter_antigravity::BrandTitleMode::English,
            &spooled_replacements(dir.path()),
        )
        .unwrap();
        assert_eq!(plan.preload_entry_path, "dist/preload.js");
        assert!(plan.spec.source_archive_sha256.is_some());
        assert!(plan
            .spec
            .replacements
            .contains_key(&plan.preload_entry_path));
        assert!(plan.spec.replacements.contains_key("dist/main.js"));
        assert!(plan.spec.replacements.contains_key("dist/menu.js"));
        println!(
            "AG {locale:?}: {} entries, {} files",
            plan.entry_count,
            plan.spec.replacements.len()
        );
    }
}

#[test]
#[ignore = "Set CCA_CODEX_ASAR to the original 26.1209 app.asar"]
fn codex_release() {
    let file = PathBuf::from(std::env::var_os("CCA_CODEX_ASAR").unwrap());
    let dir = tempfile::tempdir().unwrap();
    for locale in LOCALES {
        let pack = builtin_pack(TargetApp::Codex, locale).unwrap();
        let plan =
            adapter_codex::plan_codex_asar_file(&file, &pack, &spooled_replacements(dir.path()))
                .unwrap();
        println!(
            "Codex {locale:?}: {:?}, {:?}, {} files",
            plan.i18n_gate,
            plan.menu_stats,
            plan.patched_entries.len()
        );
        assert!(plan.menu_stats.replaced_count >= 53);
        let name = format!("native-menu-locales/{}.json", locale.as_str());
        let catalog: BTreeMap<String, String> =
            serde_json::from_slice(&plan.spec.replacements[&name].read_bytes().unwrap()).unwrap();
        assert_eq!(catalog.len(), 328);
        // Renderer translations live in the preload, outside the native menu catalog.
        if let Some(preload) = plan.spec.replacements.get(".vite/build/preload.js") {
            let bytes = preload.read_bytes().unwrap();
            let script = std::str::from_utf8(&bytes).unwrap();
            assert!(script.contains("composer.contextWindowUsageTooltip"));
            assert!(script.contains("tabThumbnail.goal.tokens"));
        }
        for (k, v) in &pack.json_catalog {
            assert_eq!(catalog.get(k), Some(v), "{k}");
        }
    }
}

#[test]
#[ignore = "Set CCA_CLAUDE_DIR to 19.9903.1 resources containing both original archives"]
fn claude_release() {
    let root = PathBuf::from(std::env::var_os("CCA_CLAUDE_DIR").unwrap());
    let dir = tempfile::tempdir().unwrap();
    for locale in LOCALES {
        let pack = builtin_pack(TargetApp::Claude, locale).unwrap();
        let plan = adapter_claude::plan_claude_asar_files(
            &root.join("app.asar"),
            Some(&root.join("ion-dist.asar")),
            &pack,
            &spooled_replacements(dir.path()),
        )
        .unwrap();
        println!(
            "Claude {locale:?}: {:?}, {}+{} files",
            plan.total_stats,
            plan.patched_primary_entries.len(),
            plan.patched_secondary_entries.len()
        );
        let spec = plan.secondary_spec.unwrap();
        let tag = if locale == PackLocale::ZhCn {
            "zh-Hans"
        } else {
            "zh-Hant"
        };
        let mut gaps = Vec::new();
        for (base, count) in [("i18n", 53085), ("i18n/dynamic", 52)] {
            let path = format!("{base}/{tag}.json");
            let body = spec
                .insertions
                .get(&path)
                .or_else(|| spec.replacements.get(&path))
                .unwrap()
                .read_bytes()
                .unwrap();
            let map: BTreeMap<String, String> = serde_json::from_slice(&body).unwrap();
            assert_eq!(map.len(), count);
            for (k, s) in &map {
                if pack.json_catalog.get(k).is_some_and(|t| t != s) {
                    gaps.push(k.clone());
                }
            }
        }
        println!(
            "Skipped keyed values {} {:?}",
            gaps.len(),
            gaps.iter().take(40).collect::<Vec<_>>()
        );
        assert!(gaps.is_empty());
    }
}

#[test]
#[ignore = "Set CCA_CLAUDE_DIR to 19.9903.1 resources containing both original archives"]
fn catalog_arguments_match_original_resources() {
    let root = PathBuf::from(std::env::var_os("CCA_CLAUDE_DIR").unwrap());
    for locale in LOCALES {
        let pack = builtin_pack(TargetApp::Claude, locale).unwrap();
        for (file, path) in [
            ("app.asar", "resources/i18n/en-US.json"),
            ("ion-dist.asar", "i18n/en-US.json"),
            ("ion-dist.asar", "i18n/dynamic/en-US.json"),
        ] {
            let archive = asar_core::open_header(&root.join(file)).unwrap();
            let catalog: BTreeMap<String, String> =
                serde_json::from_slice(&archive.read_entry_bytes(path).unwrap()).unwrap();
            let mut skipped = Vec::new();
            let mut translated = 0;
            for (id, s) in &catalog {
                if let Some(t) = pack.json_catalog.get(id) {
                    if !i18n_pack::message_compatible(s, t) {
                        skipped.push(id);
                    }
                    translated += 1;
                }
            }
            println!(
                "{locale:?} {path}: {translated}/{} mapped, {} incompatible",
                catalog.len(),
                skipped.len()
            );
            assert!(
                skipped.is_empty(),
                "{:?}",
                skipped.iter().take(30).collect::<Vec<_>>()
            );
        }
    }
}
