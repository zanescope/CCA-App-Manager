//! Offline release matrix. Set CCA_CODEX_MATRIX to the isolated directory
//! containing one codex-desktop-*.result.json per verified extracted package.
// SPDX-License-Identifier: AGPL-3.0-only
use crate::{account_portal as portal, adapt_split_renderer, plan_codex_asar_file};
use asar_core::{
    file_sha256_hex, memory_replacement, open_header, read_embedded_asar_hash_bytes,
    sync_embedded_asar_hash_bytes, AsarOverlay,
};
use i18n_pack::{builtin_pack, PackLocale, TargetApp};
use std::{fs, path::Path};

fn check_scripts(view: &asar_core::ParsedAsar, spec: &asar_core::AsarPatchSpec) {
    for path in spec.replacements.keys().chain(spec.insertions.keys()) {
        if !(path.ends_with(".js") || path.ends_with(".cjs") || path.ends_with(".mjs")) {
            continue;
        }
        let text = view.read_entry_utf8(path).unwrap();
        let arena = oxc_allocator::Allocator::default();
        let source = if path.ends_with(".mjs") {
            oxc_span::SourceType::mjs()
        } else {
            oxc_span::SourceType::cjs()
        };
        let parsed = oxc_parser::Parser::new(&arena, &text, source).parse();
        assert!(
            !parsed.fatal_error && parsed.diagnostics.is_empty(),
            "invalid {path}"
        );
    }
}

fn release(stock: &Path, expected: &serde_json::Value) {
    let root = stock.parent().unwrap().parent().unwrap();
    let launcher = crate::find_codex_exe(root).unwrap();
    let web = stock.with_file_name("webview.asar");
    let master = file_sha256_hex(stock).unwrap();
    let web_digest = file_sha256_hex(&web).unwrap();
    let exe = fs::read(&launcher).unwrap();
    let original = open_header(stock).unwrap();
    assert_eq!(master, expected["asar"]);
    assert_eq!(web_digest, expected["webview.asar"]);
    assert_eq!(
        original.extract_package_version().unwrap(),
        expected["version"]
    );
    let hash = original.header_sha256();
    assert_eq!(
        read_embedded_asar_hash_bytes(&exe, "app.asar").unwrap(),
        hash
    );
    let pinned = portal::verified_plan_version(
        stock,
        &master,
        &asar_core::sha256_hex(&exe),
        Some(&web_digest),
    )
    .unwrap();
    let assets = portal::AccountSidebarAssets {
        main: portal::CODEX_ACCOUNT_PORTAL_MAIN_CJS,
        preload: include_bytes!("../account_portal/preload.js"),
        route_switch: None,
    };
    let policy = portal::AccountSidebarPolicy::fixture(23894)
        .unwrap()
        .with_windows_menu();
    let sidebar =
        portal::plan_on_view(&original, &policy, assets, pinned.clone(), Some(&launcher)).unwrap();
    let portal_only = AsarOverlay::new(original).apply(sidebar).unwrap();
    let portal_header = portal_only.view().header_sha256();
    assert_ne!(hash, portal_header);
    let mut previous: Option<AsarOverlay> = None;
    for locale in PackLocale::bundled() {
        let pack = builtin_pack(TargetApp::Codex, *locale).unwrap();
        let mut plan = plan_codex_asar_file(stock, &pack, &memory_replacement).unwrap();
        adapt_split_renderer(stock, stock, &pack, &mut plan, &memory_replacement).unwrap();
        assert_eq!(plan.i18n_gate.status, crate::I18nGateStatus::Patched);
        assert!(plan.menu_stats.replaced_count > 0);
        let preload = crate::preload::Preload::resolve(portal_only.view()).unwrap();
        let source =
            String::from_utf8(plan.spec.replacements[preload.path].read_bytes().unwrap()).unwrap();
        assert_eq!(source.matches("function localizeCodexRenderer(").count(), 1);
        assert_eq!(source.matches("function localizeCodexUsage(").count(), 1);
        assert!(source.contains("tabThumbnail.goal.tokens"));
        assert!(plan
            .spec
            .replacements
            .contains_key(&format!("native-menu-locales/{}.json", locale.as_str())));
        assert!(plan
            .spec
            .replacements
            .keys()
            .any(|key| key.contains("/early-bootstrap-")));
        let args = source
            .rsplit_once(")(...")
            .unwrap()
            .1
            .split_once(");\n/* CCA_I18N_END")
            .unwrap()
            .0;
        let data: serde_json::Value = serde_json::from_str(args).unwrap();
        let translations = data[1].as_object().unwrap().len();
        assert!(translations > 0);
        assert_eq!(data[5]["loaders"].as_object().unwrap().len(), 3);
        if expected["version"] == "26.1209.32027" {
            let roles = data[5]["tokens"].as_array().unwrap();
            assert!(
                roles.len() >= 4,
                "indirect Intl and card calls not recognized"
            );
            assert!(roles.iter().any(|r| r.get("composer").is_some()));
            assert!(roles.iter().any(|r| r.get("card").is_some()));
        }
        let layer = plan.spec.clone();
        let language = AsarOverlay::new(open_header(stock).unwrap())
            .apply(plan.spec)
            .unwrap();
        let localized = language.view().header_sha256();
        assert_ne!(localized, hash);
        let after_language = portal::plan_on_view(
            language.view(),
            &policy,
            assets,
            pinned.clone(),
            Some(&launcher),
        )
        .unwrap();
        let after_portal =
            portal::reapply_on_view(portal_only.view(), language.view(), Some(&launcher)).unwrap();
        let change = previous.as_ref().map(|prior| {
            portal::reapply_on_view(prior.view(), language.view(), Some(&launcher)).unwrap()
        });
        let both = language.apply(after_language).unwrap();
        let combined = both.view().header_sha256();
        let reordered = AsarOverlay::new(open_header(stock).unwrap())
            .apply(layer.clone())
            .unwrap()
            .apply(after_portal.clone())
            .unwrap();
        assert_eq!(reordered.view().header_sha256(), combined);
        assert_eq!(
            portal::strip_codex_portal_preload_sentinels(
                &both.view().read_entry_utf8(preload.path).unwrap()
            )
            .unwrap(),
            source
        );
        let projected = both.into_spec();
        let replay = AsarOverlay::new(open_header(stock).unwrap())
            .apply(projected.clone())
            .unwrap();
        check_scripts(replay.view(), &projected);
        assert_eq!(combined, replay.view().header_sha256());
        for (key, body) in &after_portal.replacements {
            assert_eq!(
                body.read_bytes().unwrap(),
                replay.view().read_entry_bytes(key).unwrap(),
                "{key}"
            );
        }
        if let Some(change) = change {
            let switched = AsarOverlay::new(open_header(stock).unwrap())
                .apply(layer)
                .unwrap()
                .apply(change.clone())
                .unwrap();
            assert_eq!(switched.view().header_sha256(), combined);
            for (key, body) in change.replacements {
                assert_eq!(
                    body.read_bytes().unwrap(),
                    replay.view().read_entry_bytes(&key).unwrap(),
                    "{key}"
                );
            }
        }
        let mut image = exe.clone();
        for state in [&portal_header, &combined, &localized, &hash] {
            sync_embedded_asar_hash_bytes(&mut image, "app.asar", state).unwrap();
            assert_eq!(
                &read_embedded_asar_hash_bytes(&image, "app.asar").unwrap(),
                state
            );
        }
        assert_eq!(image, exe);
        eprintln!(
            "CODEX_MATRIX {}",
            serde_json::json!({"app":expected["version"],"sha":master,"web":web_digest,
            "locale":locale.as_str(),"stock":hash,"portal":portal_header,"localized":localized,"combined":combined,
            "provider":data[2],"labels":translations,"tokenFactories":data[5]["tokens"].as_array().unwrap().len(),
            "menuPatches":plan.menu_stats.replaced_count,
            "restored":read_embedded_asar_hash_bytes(&image,"app.asar").unwrap(),"degraded":plan.analysis_degradations})
        );
        previous = Some(replay);
    }
    assert_eq!(file_sha256_hex(stock).unwrap(), master);
    assert_eq!(file_sha256_hex(&web).unwrap(), web_digest);
    assert_eq!(fs::read(&launcher).unwrap(), exe);
}

#[test]
fn supplied_codex_release_matrix() {
    if let Some(folder) = std::env::var_os("CCA_CODEX_MATRIX") {
        let root = fs::canonicalize(folder).unwrap();
        let mut tested = std::collections::BTreeSet::new();
        for entry in fs::read_dir(&root).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy();
            if !name.starts_with("codex-desktop-") || !name.ends_with(".result.json") {
                continue;
            }
            let row: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            let asar = fs::canonicalize(row["path"].as_str().unwrap()).unwrap();
            assert!(asar.starts_with(&root));
            if tested.insert(row["asar"].as_str().unwrap().to_owned()) {
                std::thread::Builder::new()
                    .stack_size(32 * 1024 * 1024)
                    .spawn(move || release(&asar, &row))
                    .unwrap()
                    .join()
                    .unwrap();
            }
        }
        assert!(!tested.is_empty());
        eprintln!("{} distinct stock ASARs", tested.len());
    }
}
