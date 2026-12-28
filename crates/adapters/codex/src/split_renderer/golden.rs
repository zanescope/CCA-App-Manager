//! Optional local release fixtures. Only read the supplied archives.
// SPDX-License-Identifier: AGPL-3.0-only
use asar_core::{memory_replacement, open_header, sha256_hex, AsarOverlay};
use i18n_pack::{builtin_pack, PackLocale, TargetApp};
use std::{collections::BTreeMap, path::Path};

#[test]
fn phase3_codex_release_golden() {
    let Some(path) = std::env::var_os("CCA_CODEX_GOLDEN_ASAR") else {
        return;
    };
    let path = Path::new(&path);
    let before = asar_core::file_sha256_hex(path).unwrap();
    let web = std::env::var_os("CCA_CODEX_WEBVIEW_ASAR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| path.with_file_name("webview.asar"));
    let sibling = web.with_file_name("app.asar");
    let web_hash = asar_core::file_sha256_hex(&web).unwrap();
    let known: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("26.1212.golden.json")).unwrap();
    let reference = super::inventory::discover(
        &web,
        &builtin_pack(TargetApp::Codex, PackLocale::ZhCn).unwrap(),
    )
    .expect("one semantic provider");
    eprintln!(
        "identified {:?} {:?} {:?} {:?}",
        reference.chunk, reference.provider, reference.loaders, reference.tokens
    );
    for locale in PackLocale::bundled() {
        let pack = builtin_pack(TargetApp::Codex, *locale).unwrap();
        let mut plan = crate::plan_codex_asar_file(path, &pack, &memory_replacement).unwrap();
        crate::adapt_split_renderer(path, &sibling, &pack, &mut plan, &memory_replacement).unwrap();
        if let Some(row) = known.iter().find(|row| {
            row["source"] == before && row["web"] == web_hash && row["locale"] == locale.as_str()
        }) {
            assert_eq!(reference.loaders.len(), 3);
            assert_eq!(reference.provider.id, "HHvo");
            assert_eq!(reference.provider.dependency, "hZax");
            assert_eq!(reference.provider.selector, "72216192");
            assert_eq!(reference.provider.getter, "O");
            assert_eq!(reference.tokens.len(), 10, "{:?}", reference.tokens);
            assert!(reference
                .tokens
                .iter()
                .any(|role| role["composer"] == serde_json::json!(["YTz9", "AVZA"])));
            assert!(reference
                .tokens
                .iter()
                .any(|role| role["stats"] == serde_json::json!(["YTz9", "E"])));
            let (messages, skipped) = super::inventory::labels(&reference, &pack, &pack);
            assert_eq!(skipped, 0);
            assert_eq!(messages.len(), 101);
            let stock = open_header(path).unwrap();
            let structural = crate::native_menu::semantic_menu(&stock, &pack, &memory_replacement)
                .unwrap()
                .unwrap();
            for (key, data) in &structural.spec.replacements {
                assert_eq!(
                    sha256_hex(&data.read_bytes().unwrap()),
                    row["entries"][key],
                    "menu {key}"
                );
            }
            assert_eq!(
                structural.spec.replacements.len() + 1,
                row["entries"].as_object().unwrap().len()
            );
            assert!(!super::inventory::shadowed(&stock, super::PRELOAD));
            let mut preload = stock.read_entry_utf8(super::PRELOAD).unwrap();
            let usage = crate::native_menu::preload_messages("ui.usage.", &pack, &pack).unwrap();
            // The reference archive predates the additional regional action
            // names. Normalize only this reviewed literal, retaining the
            // original preload, whole header and all entry hash assertions.
            let today = include_str!("../usage_menu.js");
            let extended = "管理用量|管理使用量|管理使用情况|管理使用情況|Manage usage";
            assert_eq!(today.matches(extended).count(), 1);
            let archived = today.replacen(extended, "管理用量|Manage usage", 1);
            preload.push_str(&format!(
                "\n;({})({});\n",
                archived,
                serde_json::to_string(&usage).unwrap()
            ));
            preload.push_str(&format!(
                "\n;({})(\"{}\",{},\"{}\");\n",
                include_str!("26.1212.renderer.golden.txt"),
                locale.as_str(),
                serde_json::to_string(&messages).unwrap(),
                reference.chunk
            ));
            assert_eq!(
                sha256_hex(preload.as_bytes()),
                row["entries"][super::PRELOAD]
            );
            plan.spec.replace(super::PRELOAD, preload.into_bytes());
            let overlay = AsarOverlay::new(stock).apply(plan.spec.clone()).unwrap();
            assert_eq!(overlay.view().header_sha256(), row["header"]);
            assert_eq!(
                plan.spec.replacements.len(),
                row["entries"].as_object().unwrap().len()
            );
            for (name, bytes) in &plan.spec.replacements {
                assert_eq!(
                    sha256_hex(&bytes.read_bytes().unwrap()),
                    row["entries"][name]
                );
            }
        }
        let entries: BTreeMap<_, _> = plan
            .spec
            .replacements
            .iter()
            .map(|(key, data)| (key.clone(), sha256_hex(&data.read_bytes().unwrap())))
            .collect();
        let staged = AsarOverlay::new(open_header(path).unwrap())
            .apply(plan.spec)
            .unwrap();
        eprintln!(
            "GOLDEN {}",
            serde_json::json!({"source":before,"web":web_hash,"locale":locale.as_str(),
            "entries":entries,"header":staged.view().header_sha256(),"skipped":plan.analysis_degradations})
        );
    }
    assert_eq!(asar_core::file_sha256_hex(path).unwrap(), before);
    assert_eq!(asar_core::file_sha256_hex(&web).unwrap(), web_hash);
}
