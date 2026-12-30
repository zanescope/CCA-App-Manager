//! Read-only smoke tests for release archives. Supply unmodified client resources.
// SPDX-License-Identifier: AGPL-3.0-only

use asar_core::spooled_replacements;
use i18n_pack::{builtin_pack, PackLocale, TargetApp};
use std::{collections::BTreeMap, path::PathBuf};

/// The baseline measures CN + TW. Test the additional HK request separately
/// to keep both the workload and memory comparison reproducible.
fn release_locales() -> impl Iterator<Item = PackLocale> {
    let region = std::env::var("CCA_MEASURE_REGION").ok();
    PackLocale::bundled()
        .iter()
        .copied()
        .filter(move |&locale| match region.as_deref() {
            Some("baseline") => locale != PackLocale::ZhHk,
            Some("zh-HK") => locale == PackLocale::ZhHk,
            _ => true,
        })
}

/// Compare every emitted byte without writing a modified client to disk.
fn record_plan(
    client: &str,
    locale: PackLocale,
    archive: &str,
    spec: &asar_core::AsarPatchSpec,
    fixture_digest: Option<&str>,
) {
    if std::env::var_os("CCA_MEASURE_PLANS").is_none() {
        return;
    }
    let mut files = BTreeMap::new();
    for (name, data) in &spec.replacements {
        files.insert(
            format!("replace/{name}"),
            tx_engine::sha256_hex(&data.read_bytes().unwrap()),
        );
    }
    for (name, data) in &spec.insertions {
        files.insert(
            format!("insert/{name}"),
            tx_engine::sha256_hex(&data.read_bytes().unwrap()),
        );
    }
    // Offset-based plans carry their own digest. Generic macOS plans
    // use the exact fixture digest verified before and after planning.
    println!(
        "SOURCE {client} {} {archive} {}",
        locale.as_str(),
        spec.source_archive_sha256
            .as_deref()
            .or(fixture_digest)
            .unwrap()
    );
    println!(
        "PLAN {client} {} {archive} {}",
        locale.as_str(),
        serde_json::to_string(&files).unwrap()
    );
}

#[test]
#[ignore = "Set CCA_AG_ASAR to the original 2.40.0 or reviewed macOS 2.42.0/2.43.0/2.43.1 standalone app.asar"]
fn antigravity_release() {
    run_case("antigravity", check_antigravity);
}

fn check_antigravity() {
    let file = PathBuf::from(std::env::var_os("CCA_AG_ASAR").unwrap());
    // The reviewed macOS arm64 samples have no matching native menu anchor.
    // Verify its renderer-only plan independently of the pinned 2.40.0 case.
    const MAC_ARM_242: &str = "bbf8e02cfd449ce29ea0f3276dfc536150321ea5c385bf1d95a436a464961d05";
    const MAC_ARM_243: &str = "817d08c3ddaf271b6f024dab73c15f6f2b05b65a6e88f840603c5c2a3b3b850f";
    const MAC_ARM_2431: &str = "8f9bc53c9069bb8d97568f45016224e7e7b937028272543bd6f58c816e7703d2";
    let digest = asar_core::file_sha256_hex(&file).unwrap();
    let renderer_only = matches!(digest.as_str(), MAC_ARM_242 | MAC_ARM_243 | MAC_ARM_2431);
    let dir = tempfile::tempdir().unwrap();
    for locale in release_locales() {
        let pack = builtin_pack(TargetApp::Antigravity, locale).unwrap();
        let plan = adapter_antigravity::plan_antigravity_asar_file(
            &file,
            &pack,
            adapter_antigravity::BrandTitleMode::English,
            &spooled_replacements(dir.path()),
        )
        .unwrap();
        assert_eq!(plan.preload_entry_path, "dist/preload.js");
        let preload = &plan.spec.replacements[&plan.preload_entry_path];
        if renderer_only {
            assert!(plan.spec.source_archive_sha256.is_none());
            assert_eq!(plan.spec.replacements.len(), 1);
            assert!(plan.spec.insertions.is_empty());
            assert_eq!(plan.entry_count, pack.entries.len());
            let text = String::from_utf8(preload.read_bytes().unwrap()).unwrap();
            assert_eq!(text.matches(adapter_antigravity::CCA_I18N_BEGIN).count(), 1);
            assert_eq!(text.matches(adapter_antigravity::CCA_I18N_END).count(), 1);
            assert_eq!(asar_core::file_sha256_hex(&file).unwrap(), digest);
            record_plan("antigravity", locale, "app", &plan.spec, Some(&digest));
            continue;
        }
        assert_eq!(
            plan.spec.source_archive_sha256,
            Some(asar_core::file_sha256_hex(&file).unwrap())
        );
        record_plan("antigravity", locale, "app", &plan.spec, None);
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
#[ignore = "Set CCA_CODEX_ASAR to a reviewed 26.1209, 26.1212, 26.1215 or 26.1218 app.asar or primary_asar.bak"]
fn codex_release() {
    run_case("codex", check_codex);
}

fn check_codex() {
    let file = PathBuf::from(std::env::var_os("CCA_CODEX_ASAR").unwrap());
    // Only reviewed macOS arm64 archives with all three native catalogues
    // may take the no-patch branch. A version string alone is insufficient.
    const MAC_ARM_41890: &str = "2039e630e0478e900e0a8ae00306ef03118d775a2092292279ca840ebbe6f8ca";
    const MAC_ARM_46709: &str = "dad0d677fc16ed36a19b3a2ff694bc83db3964f05cff5bbd386fdc4435c03e97";
    const MAC_ARM_47485: &str = "570cb30a72896ff474fc12611ad51dbea549ceeed23e26ccd1a69ce8877bd067";
    const MAC_ARM_48034: &str = "1239f6424b6b10fccfea89d68932b626e4f9b8039e7bdb0f8f111d3e13a83c30";
    let digest = asar_core::file_sha256_hex(&file).unwrap();
    // Pin the reviewed inputs independently of the renderer planner. Other
    // releases still use the structural assertions below.
    let reviewed: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/codex-release-localization.json"
    ))
    .unwrap();
    let expected_release = reviewed.get(&digest);
    if let Some(reference) = expected_release {
        assert_eq!(
            reference["version"],
            asar_core::open_header(&file)
                .unwrap()
                .extract_package_version()
                .unwrap()
        );
        assert_eq!(
            reference["webviewSha256"],
            asar_core::file_sha256_hex(&file.with_file_name("webview.asar")).unwrap()
        );
    }
    let native_entries = match digest.as_str() {
        MAC_ARM_41890 | MAC_ARM_46709 => Some(275),
        MAC_ARM_47485 | MAC_ARM_48034 => Some(278),
        _ => None,
    };
    let dir = tempfile::tempdir().unwrap();
    for locale in release_locales() {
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
        if let Some(expected_entries) = native_entries {
            let path = format!("native-menu-locales/{}.json", locale.as_str());
            let raw = asar_core::open_header(&file)
                .unwrap()
                .read_entry_bytes(&path)
                .unwrap();
            let catalog: BTreeMap<String, String> = serde_json::from_slice(&raw).unwrap();
            assert_eq!(catalog.len(), expected_entries);
            assert!(catalog.values().all(|value| !value.trim().is_empty()));
            let new_tab = if locale.is_traditional() {
                "新增分頁"
            } else {
                "新建标签页"
            };
            assert_eq!(catalog["codex.command.newTab"], new_tab);
            assert_eq!(catalog["codex.commandMenuTitle.newTab"], new_tab);
            assert_eq!(plan.menu_stats.already_localized_count, catalog.len());
            assert_eq!(plan.menu_stats.replaced_count, 0);
            assert_eq!(plan.i18n_gate.changed_count, 0);
            assert!(plan.patched_entries.is_empty());
            assert!(plan.spec.replacements.is_empty() && plan.spec.insertions.is_empty());
            // A no-op has no patch source. Bind the measurement to the real
            // archive before and after planning without inventing a patch.
            assert!(plan.spec.source_archive_sha256.is_none());
            assert_eq!(asar_core::file_sha256_hex(&file).unwrap(), digest);
            record_plan("codex", locale, "app", &plan.spec, Some(&digest));
            continue;
        }
        assert_eq!(
            plan.spec.source_archive_sha256.as_deref(),
            Some(digest.as_str()),
            "Expected a patch tied to this archive. Review any new native macOS fixture before accepting a no-op."
        );
        assert_eq!(asar_core::file_sha256_hex(&file).unwrap(), digest);
        record_plan("codex", locale, "app", &plan.spec, None);
        assert!(plan.menu_stats.replaced_count >= 53);
        let name = format!("native-menu-locales/{}.json", locale.as_str());
        let catalog: BTreeMap<String, String> =
            serde_json::from_slice(&plan.spec.replacements[&name].read_bytes().unwrap()).unwrap();
        let stock = asar_core::open_header(&file).unwrap();
        let mut expected: BTreeMap<String, String> =
            serde_json::from_slice(&stock.read_entry_bytes(&name).unwrap()).unwrap();
        expected.extend(pack.json_catalog.clone());
        assert_eq!(catalog.len(), expected.len());
        assert_eq!(catalog, expected);
        // The context tooltip and goal thumbnail belong to the webview, not native menus.
        let preload = plan.spec.replacements[".vite/build/preload.js"]
            .read_bytes()
            .unwrap();
        let preload = std::str::from_utf8(&preload).unwrap();
        assert_eq!(preload.matches("function localizeCodexUsage(").count(), 1);
        // Use the sibling archive as the independent source for the renderer
        // and locale loaders. Upstream can change chunk IDs on every build.
        let webview = file.with_file_name("webview.asar");
        let current = webview.try_exists().unwrap();
        assert_eq!(preload.contains("function localizeCodexRenderer("), current);
        if current {
            assert_eq!(
                preload.matches("function localizeCodexRenderer(").count(),
                1
            );
            let hook = preload
                .rsplit_once(")(...")
                .unwrap()
                .1
                .split_once(");\n/* CCA_I18N_END")
                .unwrap()
                .0;
            let args: serde_json::Value = serde_json::from_str(hook).unwrap();
            assert_eq!(args[0], locale.as_str());
            let web = asar_core::open_header(&webview).unwrap();
            let chunk = args[2].as_str().unwrap();
            let provider = web
                .read_entry_utf8(&format!("webview/assets/async/{chunk}"))
                .unwrap();
            assert!(preload.contains(chunk));
            assert!(provider.contains("enable_i18n") && provider.contains("locale_source"));
            assert!(provider.contains(args[3].as_str().unwrap()));
            let loaders = args[5]["loaders"].as_object().unwrap();
            assert_eq!(loaders.len(), 3);
            for key in ["zh-CN", "zh-TW", "zh-HK"] {
                let name = loaders[key][0].as_str().unwrap();
                let loader = web
                    .read_entry_utf8(&format!("webview/assets/async/{name}"))
                    .unwrap();
                assert!(loader.contains(key) && loader.contains(".json.codex-gzip"));
            }
            assert_eq!(
                plan.i18n_gate.status,
                adapter_codex::I18nGateStatus::Patched
            );
            assert_eq!(plan.i18n_gate.ambiguous_count, 0);
            let english = args[5]["english"].as_object().unwrap();
            let translated = args[1].as_object().unwrap();
            assert!(!english.is_empty());
            assert_eq!(translated.len(), english.len());
            let mut absent = Vec::new();
            let mut fallbacks = Vec::new();
            for entry in pack
                .entries
                .iter()
                .filter(|e| e.key.starts_with("ui.renderer."))
            {
                let key = entry.key.strip_prefix("ui.renderer.").unwrap();
                if let Some(original) = english.get(key) {
                    let source = original.as_str().unwrap();
                    if i18n_pack::message_compatible(source, &entry.target) {
                        assert!(preload.contains(&entry.target), "{}", entry.key);
                        assert_eq!(args[1][key], entry.target, "{}", entry.key);
                    } else {
                        assert_ne!(entry.target, source);
                        assert_eq!(args[1][key], source, "unsafe ICU replacement: {key}");
                        fallbacks.push(key);
                    }
                } else {
                    assert!(!translated.contains_key(key), "orphan translation: {key}");
                    absent.push(format!(r#""{key}""#));
                }
            }
            if !fallbacks.is_empty() {
                assert!(plan.analysis_degradations.iter().any(|d| d.contains("ICU")));
            }
            if let Some(reference) = expected_release {
                assert_eq!(reference["nativeEntries"], catalog.len());
                assert_eq!(reference["provider"], chunk);
                assert_eq!(reference["rendererEntries"], translated.len());
                assert_eq!(reference["englishFallbacks"], serde_json::json!(fallbacks));
            }
            println!("ICU fallbacks {fallbacks:?}");
            // A missing translation is allowed only when an independent scan
            // confirms that the application no longer contains its message ID.
            if !absent.is_empty() {
                for file in web.entries() {
                    let path = &file.relative_path;
                    if path.starts_with("webview/assets/")
                        && (path.ends_with(".js") || path.ends_with(".mjs"))
                    {
                        let text = web.read_entry_utf8(path).unwrap();
                        for id in &absent {
                            assert!(
                                !text.contains(id),
                                "untranslated renderer ID {id} in {path}"
                            );
                        }
                    }
                }
            }
            println!(
                "renderer locale={} verified={} absent={}",
                locale.as_str(),
                translated.len(),
                absent.len()
            );
        }
        for entry in pack
            .entries
            .iter()
            .filter(|e| e.key.starts_with("ui.usage."))
        {
            assert!(preload.contains(&entry.target), "{}", entry.key);
        }
        let module = |prefix: &str, needle: &str| {
            let mut files = plan.spec.replacements.keys().filter(|path| {
                path.starts_with(prefix) && stock.read_entry_utf8(path).unwrap().contains(needle)
            });
            let path = files.next().expect("expected translated script");
            assert!(files.next().is_none());
            &plan.spec.replacements[path]
        };
        let menu = module(".vite/build/early-bootstrap-", "title:\"Dictation\"")
            .read_bytes()
            .unwrap();
        let menu = std::str::from_utf8(&menu).unwrap();
        assert!(menu.contains(if locale.is_traditional() {
            "複製(&C)"
        } else {
            "复制(&C)"
        }));
        assert!(menu.contains("enabled:l(\"Copy\")"));
        let dictation = if locale.is_traditional() {
            "聽寫"
        } else {
            "听写"
        };
        assert!(menu.contains(&format!("title:\"{dictation}\"")));
        assert!(menu.contains("appearance:\"globalDictation\""));
        let worker = module(
            ".vite/build/worker-",
            "label:\"Terminal\",icon:\"apps/microsoft-",
        )
        .read_bytes()
        .unwrap();
        let worker = std::str::from_utf8(&worker).unwrap();
        let terminal = if locale.is_traditional() {
            "終端機"
        } else {
            "终端"
        };
        assert!(worker.contains(&format!("label:\"{terminal}\",icon:\"apps/microsoft-")));
        assert_eq!(
            catalog["codex.command.newTab"],
            catalog["codex.commandMenuTitle.newTab"]
        );
        assert!(catalog["codex.command.showMiniOverlay"].contains("迷你"));
        assert!(!catalog.contains_key("codex.commandMenuTitle.quickChat"));
        assert!(!catalog.contains_key("codex.commandMenuTitle.closeTabOrWindow"));
        assert!(
            catalog["desktop.remoteHostedPIP.sendToPetControlTooltip"].contains(
                if locale.is_traditional() {
                    "寵物"
                } else {
                    "宠物"
                }
            )
        );
        for (k, v) in &pack.json_catalog {
            assert_eq!(catalog.get(k), Some(v), "{k}");
        }
    }
}

#[test]
#[ignore = "Set CCA_CLAUDE_BACKUP to the reviewed 19.9903.1 active backup files directory"]
fn claude_relocalization() {
    let root = PathBuf::from(std::env::var_os("CCA_CLAUDE_BACKUP").unwrap());
    let primary = root.join("primary_asar.bak");
    let secondary = root.join("secondary_asar.bak");
    let dir = tempfile::tempdir().unwrap();
    for locale in release_locales() {
        let pack = builtin_pack(TargetApp::Claude, locale).unwrap();
        let plan = adapter_claude::plan_claude_asar_files(
            &primary,
            Some(&secondary),
            &pack,
            &spooled_replacements(dir.path()),
        )
        .unwrap();
        for (spec, path) in [
            (&plan.primary_spec, &primary),
            (plan.secondary_spec.as_ref().unwrap(), &secondary),
        ] {
            assert_eq!(
                spec.source_archive_sha256,
                Some(asar_core::file_sha256_hex(path).unwrap())
            );
        }
        check_subscription_preload(&plan.primary_spec, locale);
        let secondary = plan.secondary_spec.as_ref().unwrap();
        let mut token_modules = 0;
        for (file, data) in &secondary.replacements {
            if !file.starts_with("assets/v1/") || !file.ends_with(".js") {
                continue;
            }
            let bytes = data.read_bytes().unwrap();
            let js = std::str::from_utf8(&bytes).unwrap();
            if js.contains("function ccaClaudeTokenCount(") {
                assert_eq!(js.matches("function ccaClaudeTokenCount(").count(), 1);
                assert!(js.matches("ccaClaudeTokenCount(").count() > 1, "{file}");
                token_modules += 1;
            }
        }
        assert_eq!(token_modules, 18, "Claude 19.9903.1 token formatters");
        let file = ".vite/build/index.chunk-K_OoaTDe.js";
        let js = plan.primary_spec.replacements[file].read_bytes().unwrap();
        let js = std::str::from_utf8(&js).unwrap();
        check_gated_messages(js, &pack.json_catalog);
        assert!(js.contains("\"secret:1excnuh\":\"Save exactly this text as the whole file.\""));
    }
}

#[test]
#[ignore = "Set CCA_CLAUDE_DIR to 19.9903.1 or macOS 19.39161.4 / 19.39161.7 resources containing both original archives"]
fn claude_release() {
    run_case("claude", check_claude);
}

fn check_subscription_preload(spec: &asar_core::AsarPatchSpec, locale: PackLocale) {
    let bytes = spec.replacements[".vite/build/mainView.js"]
        .read_bytes()
        .unwrap();
    let js = std::str::from_utf8(&bytes).unwrap();
    for marker in [
        "CCA_CLAUDE_SUBSCRIPTION_BEGIN",
        "CCA_CLAUDE_SUBSCRIPTION_END",
    ] {
        assert_eq!(js.matches(marker).count(), 1);
    }
    assert!(js.contains("function alignClaudeSubscription("));
    let serialized = js
        .split_once("/* CCA_CLAUDE_SUBSCRIPTION_END */")
        .unwrap()
        .0
        .rsplit_once(&format!(")(\"{}\", ", locale.as_str()))
        .unwrap()
        .1;
    let data: String = serde_json::from_str(serialized.split_once(",\n").unwrap().0).unwrap();
    let labels: BTreeMap<String, String> = serde_json::from_str(&data).unwrap();
    assert!(labels["ApZ+pPbl3l"].contains("{access, select,"));
    assert!(labels["T/mYgn/tX0"].contains("</a>"));
    assert!(labels["4Ra8/3GqME"].contains("{privacyCenter}"));
    assert!(labels["zI4J/bY/sY"].contains("</learnMoreLink>"));
    assert!(js.contains(&format!(")(\"{}\", ", locale.as_str())));
    assert!(js.contains(if locale.is_traditional() {
        "極致"
    } else {
        "极致"
    }));
}

fn check_gated_messages(js: &str, catalog: &BTreeMap<String, String>) {
    let messages: Vec<(usize, String, String)> = serde_json::from_str(include_str!(
        "../../adapters/claude/src/reviewed/gated.json"
    ))
    .unwrap();
    for (_, key, _) in messages {
        let text = serde_json::to_string(&catalog[&key]).unwrap();
        assert!(js.contains(&format!("\"{key}\":{text}")), "{key}");
    }
}

fn check_claude() {
    let root = PathBuf::from(std::env::var_os("CCA_CLAUDE_DIR").unwrap());
    // macOS uses different chunks even at the same version. Only dispatch
    // exact, independently verified pairs. Unknown inputs retain all existing
    // Windows-specific assertions, including the reviewed literal sites.
    let app = tx_engine::file_sha256_hex(&root.join("app.asar")).unwrap();
    let ion = tx_engine::file_sha256_hex(&root.join("ion-dist.asar")).unwrap();
    let mac_counts = match (app.as_str(), ion.as_str()) {
        (
            "bc01b0c628d8d6f1ccb5db623061c88107ce9c74f97787b6bb8866e117afee33",
            "252808c73214ca12b9f3cc8bd7e8f07bbcbfb2e313477b495be5ee341286dfb7",
        ) => Some((53085, 52)),
        (
            // The signed universal and arm64 builds of 19.39161.4 share ion-dist.asar.
            "1e2acbf93fa34721c37ba0c332c8837c45e785025db1960eba60520e39831172"
            | "d5ce71cc6ba57c4e12e693c7def73db57751cfe0f4b9634679b0d7824f05db7c",
            "3c1742e17faef5a55234acb80b0bdeb8d91c22d1a976d704229b53bc3ecd481a",
        )
        | (
            // Separate signed 19.39161.7 arm64 pair. Do not accept mixed archives.
            "0d5e48a8d464006724006078b1638df4381508d8266023b8071541b25a13e98d",
            "36cbbf6c51c702d4a2ebef385d252a3cc8789025b8ba8bb4112cbc14f1e0a312",
        ) => Some((62240, 42)),
        _ => None,
    };
    let dir = tempfile::tempdir().unwrap();
    for locale in release_locales() {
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
        check_subscription_preload(&plan.primary_spec, locale);
        if mac_counts.is_some() {
            // These are generic plans. The Windows digest-specific offset
            // rules must not fire. Bind each plan to the actual Mac header.
            for (name, spec) in [("app.asar", &plan.primary_spec), ("ion-dist.asar", &spec)] {
                let expected = asar_core::open_header(&root.join(name))
                    .unwrap()
                    .header_sha256();
                assert_eq!(
                    spec.source_header_sha256.as_deref(),
                    Some(expected.as_str())
                );
                assert!(spec.source_archive_sha256.is_none());
            }
            assert!(!plan
                .primary_spec
                .replacements
                .contains_key(".vite/build/index.chunk-K_OoaTDe.js"));
        } else {
            for (archive, sites) in [
                (
                    &plan.primary_spec,
                    include_str!("../../adapters/claude/src/reviewed/app.json"),
                ),
                (
                    &spec,
                    include_str!("../../adapters/claude/src/reviewed/ion.json"),
                ),
            ] {
                let reviewed: BTreeMap<String, Vec<(usize, String)>> =
                    serde_json::from_str(sites).unwrap();
                for (file, labels) in reviewed {
                    let js = archive.replacements[&file].read_bytes().unwrap();
                    let js = std::str::from_utf8(&js).unwrap();
                    for (_, source) in labels {
                        let entry = pack.entries.iter().find(|e| e.source == source).unwrap();
                        assert!(
                            js.contains(&serde_json::to_string(&entry.target).unwrap()),
                            "{file}: {source}"
                        );
                    }
                }
            }
            let gated = plan.primary_spec.replacements[".vite/build/index.chunk-K_OoaTDe.js"]
                .read_bytes()
                .unwrap();
            let gated = std::str::from_utf8(&gated).unwrap();
            check_gated_messages(gated, &pack.json_catalog);
        }
        let shell_path = if locale.is_traditional() {
            "resources/i18n/zh-Hant.json"
        } else {
            "resources/i18n/zh-Hans.json"
        };
        for path in ["resources/i18n/en-US.json", shell_path] {
            let shell = plan.primary_spec.replacements[path].read_bytes().unwrap();
            let body = std::str::from_utf8(&shell).unwrap();
            for duplicate in ["資料資料夾", "连接连接器", "連接連接器", "電子電子郵件"]
            {
                assert!(!body.contains(duplicate), "{path}: {duplicate}");
            }
            if locale == PackLocale::ZhHk {
                assert!(body.contains("網絡"));
                assert!(body.contains("數據資料夾"));
                assert!(!body.contains("網路"));
            }
        }
        record_plan(
            "claude",
            locale,
            "app",
            &plan.primary_spec,
            mac_counts.map(|_| app.as_str()),
        );
        record_plan(
            "claude",
            locale,
            "ion-dist",
            &spec,
            mac_counts.map(|_| ion.as_str()),
        );
        let tag = if locale.is_traditional() {
            "zh-Hant"
        } else {
            "zh-Hans"
        };
        let mut gaps = Vec::new();
        let (main_count, dynamic_count) = mac_counts.unwrap_or((53085, 52));
        for (base, count) in [("i18n", main_count), ("i18n/dynamic", dynamic_count)] {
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
            if base == "i18n" {
                assert_eq!(map["9SUDUxrxDf"], "Code");
                assert_eq!(map["BPoWPAUC+Q"], "Code");
                for id in [
                    "6EdxEG0tzI",
                    "8Z5Kge95xg",
                    "E/KD3+FGCG",
                    "LBE/W6OxOW",
                    "SACMjw+UYS",
                    "VTg+qYan+F",
                    "Y6VCqhATaw",
                    "cnepiIXCF5",
                    "gwOvH57M47",
                    "lelEUn+dXw",
                    "u5uiOxT/g9",
                    "wbd7PtnBAu",
                    "gP3cCy28nB",
                    "56hPEQgkbm",
                    "KvUgAu+GGB",
                    "wUV2EbNd4F",
                ] {
                    assert_eq!(map[id], pack.json_catalog[id], "{id}");
                }
                assert_eq!(map["BootstrapHdrKeyPh"], "Authorization");
                assert_eq!(map["McpBuiltinM365CaePh"], "enabled");
                if mac_counts == Some((62240, 42)) {
                    // Both reviewed macOS 19.39161 builds omit this ID.
                    assert!(!map.contains_key("xtiAZTB83A"));
                } else {
                    assert_eq!(map["xtiAZTB83A"], "Linear");
                }
                assert_eq!(map["8VYHC7fnjL"], "Control");
                assert_eq!(map["NZ9+vvlgrj"], "控制");
                assert_eq!(map["h6ir7jilEZ"], "原子");
                assert_eq!(
                    map["xX14rECk4J"],
                    if locale.is_traditional() {
                        "程式碼"
                    } else {
                        "代码"
                    }
                );
                assert_eq!(
                    map["1HhWlBNklk"],
                    match locale {
                        PackLocale::ZhCn => "电子表格",
                        PackLocale::ZhTw => "試算表",
                        PackLocale::ZhHk => "電子表格",
                    }
                );
            }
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
    if mac_counts.is_some() {
        assert_eq!(
            tx_engine::file_sha256_hex(&root.join("app.asar")).unwrap(),
            app
        );
        assert_eq!(
            tx_engine::file_sha256_hex(&root.join("ion-dist.asar")).unwrap(),
            ion
        );
    }
}

#[test]
#[ignore = "Set CCA_CLAUDE_DIR to 19.9903.1 resources containing both original archives"]
fn catalog_arguments_match_original_resources() {
    run_case("all", check_catalog_arguments);
}

fn check_catalog_arguments() {
    let root = PathBuf::from(std::env::var_os("CCA_CLAUDE_DIR").unwrap());
    for locale in release_locales() {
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

// Preserve the four original ignored tests. The measurement script selects
// exactly one entry point in a fresh process. Only the combined case includes
// the extra catalog validation, just like the ordinary four-test invocation.
fn run_case(client: &str, check: fn()) {
    if let Ok(selected) = std::env::var("CCA_MEASURE_PAIR") {
        assert_eq!(selected, client, "select one benchmark using --exact");
        #[cfg(any(windows, target_os = "macos"))]
        measurement::passes(client, check);
        #[cfg(not(any(windows, target_os = "macos")))]
        panic!("process sampling requires Windows or macOS");
    } else {
        check();
    }
}

#[cfg(any(windows, target_os = "macos"))]
mod measurement {
    use super::*;
    use i18n_pack::js_patch::analysis_cache_stats;
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc::{self, RecvTimeoutError},
        },
        thread,
        time::{Duration, Instant},
    };
    #[cfg(windows)]
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::{GetCurrentProcess, GetProcessTimes},
        },
    };

    fn check_all() {
        // Match libtest's name order and two workers. Finish the entire first
        // pass before starting the next, never mixing warm and cold samples.
        let jobs: [fn(); 4] = [
            check_antigravity,
            check_catalog_arguments,
            check_claude,
            check_codex,
        ];
        let next = AtomicUsize::new(0);
        thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                        job();
                    }
                });
            }
        });
    }

    #[cfg(target_os = "macos")]
    fn working_set() -> usize {
        // Sample the current RSS. ru_maxrss would carry the cold peak into
        // the warm pass. proc_pidinfo returns the number of bytes written.
        let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::uninit();
        let len = std::mem::size_of::<libc::proc_taskinfo>() as i32;
        // SAFETY: the buffer has the exact size requested for our own PID.
        let bytes = unsafe {
            libc::proc_pidinfo(
                libc::getpid(),
                libc::PROC_PIDTASKINFO,
                0,
                info.as_mut_ptr().cast(),
                len,
            )
        };
        assert_eq!(bytes, len, "{}", std::io::Error::last_os_error());
        // SAFETY: a full proc_taskinfo was returned.
        unsafe { info.assume_init().pti_resident_size as usize }
    }

    #[cfg(target_os = "macos")]
    fn cpu_ticks() -> u64 {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
        // SAFETY: getrusage initializes the complete buffer on success.
        let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
        assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
        // SAFETY: success checked above. Match Windows' 100 ns output units.
        let usage = unsafe { usage.assume_init() };
        let ticks = |v: libc::timeval| (v.tv_sec as u64 * 1_000_000 + v.tv_usec as u64) * 10;
        ticks(usage.ru_utime) + ticks(usage.ru_stime)
    }

    #[test]
    fn process_sampler_reports_resident_memory_and_monotonic_cpu() {
        let before = cpu_ticks();
        assert!(working_set() > 0);
        assert!(cpu_ticks() >= before);
    }

    #[cfg(windows)]
    fn working_set() -> usize {
        let len = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: len,
            ..Default::default()
        };
        // SAFETY: current-process pseudo-handle and a writable buffer of len bytes.
        let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, len) };
        assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
        // PeakWorkingSetSize would carry the cold high-water mark into the warm run.
        counters.WorkingSetSize
    }

    #[cfg(windows)]
    fn cpu_ticks() -> u64 {
        let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: the four distinct FILETIMEs outlive the current-process query.
        let ok = unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut start,
                &mut end,
                &mut kernel,
                &mut user,
            )
        };
        assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        ticks(kernel) + ticks(user)
    }

    pub(super) fn passes(client: &str, check: fn()) {
        let check = if client == "all" { check_all } else { check };
        let mut cache = std::env::var_os("CCA_MEASURE_CACHE_DIR").map(PathBuf::from);
        let phases: &[&str] = if std::env::var_os("CCA_MEASURE_RESTART").is_some() {
            assert!(cache.is_some(), "restart requires the first pass's cache");
            &["restart"]
        } else {
            &["cold", "warm"]
        };
        for &phase in phases {
            let before = analysis_cache_stats();
            let (elapsed, cpu, peak) = thread::scope(|scope| {
                let (done, stop) = mpsc::channel::<()>();
                let sampler = scope.spawn(move || {
                    let mut peak = working_set();
                    while let Err(RecvTimeoutError::Timeout) =
                        stop.recv_timeout(Duration::from_millis(20))
                    {
                        peak = peak.max(working_set());
                    }
                    peak.max(working_set())
                });
                let cpu = cpu_ticks();
                let start = Instant::now();
                // Include cache initialization and maintenance once per process.
                if let Some(root) = cache.take() {
                    assert!(
                        workbench::configure_analysis_cache(&root),
                        "cache setup failed"
                    );
                }
                i18n_pack::js_patch::with_analysis_cache_writes(check);
                let elapsed = start.elapsed();
                let cpu = cpu_ticks() - cpu;
                drop(done);
                (elapsed, cpu, sampler.join().unwrap())
            });
            let after = analysis_cache_stats();
            let graph_hits = after.graph_hits - before.graph_hits;
            let graph_disk_hits = after.graph_disk_hits - before.graph_disk_hits;
            let graph_misses = after.graph_misses - before.graph_misses;
            let module_hits = after.module_hits - before.module_hits;
            let module_disk_hits = after.module_disk_hits - before.module_disk_hits;
            let module_misses = after.module_misses - before.module_misses;
            let row = serde_json::json!({
                "client": client,
                "pid": std::process::id(),
                "elapsedMs": elapsed.as_millis(),
                "cpuMs": cpu / 10_000,
                "peakBytes": peak,
                "cache": {
                    "graph_hits": graph_hits, "graph_disk_hits": graph_disk_hits,
                    "graph_misses": graph_misses,
                    "module_hits": module_hits, "module_disk_hits": module_disk_hits,
                    "module_misses": module_misses
                }
            });
            println!("\nMEASURE {phase} {row}");
            if phase == "cold" {
                assert_eq!((graph_disk_hits, module_disk_hits), (0, 0), "{row}");
            }
            if matches!(client, "claude" | "all") && release_locales().eq([PackLocale::ZhCn]) {
                match phase {
                    "cold" => assert!(
                        graph_misses > 0 && module_misses > 0,
                        "expected fresh Claude analysis: {row}"
                    ),
                    "warm" => assert!(
                        graph_hits > 0 && graph_misses == 0 && module_hits > 0,
                        "expected graph and module reuse in memory: {row}"
                    ),
                    "restart" => assert!(
                        graph_disk_hits > 0 && graph_misses == 0 && module_disk_hits > 0,
                        "expected graph and module reuse from disk: {row}"
                    ),
                    _ => unreachable!(),
                }
            }
        }
    }
}

// The Mac 19.56994.1 pair has a dynamic dictionary but no main English source.
// Keep this negative case separate from the full-localization release checks.
#[test]
#[ignore = "Set CCA_CLAUDE_DIR to unmodified macOS 19.56994.1 resources"]
fn claude_macos_missing_primary_catalog_stays_unavailable() {
    let root = PathBuf::from(std::env::var_os("CCA_CLAUDE_DIR").unwrap());
    let primary = root.join("app.asar");
    let secondary = root.join("ion-dist.asar");
    let verify_pair = || {
        assert_eq!(
            tx_engine::file_sha256_hex(&primary).unwrap(),
            "d3d3823906ac44b8030fb2c7bd448f76fe99ce940a5bc8874396948d81d812c4"
        );
        assert_eq!(
            tx_engine::file_sha256_hex(&secondary).unwrap(),
            "87edc78c43d461bdd4b71c35e00525e8e3d20dbf0677fa671bc28660dbbff638"
        );
    };
    verify_pair();
    let header = asar_core::open_header(&secondary).unwrap();
    assert!(header.entry("i18n/en-US.json").is_none());
    for &locale in PackLocale::bundled() {
        let dir = tempfile::tempdir().unwrap();
        let pack = builtin_pack(TargetApp::Claude, locale).unwrap();
        let plan = adapter_claude::plan_claude_asar_files(
            &primary,
            Some(&secondary),
            &pack,
            &spooled_replacements(dir.path()),
        )
        .unwrap();
        assert!(plan.ion_catalog_unavailable(), "{locale:?}");
        let spec = plan.secondary_spec.unwrap();
        for name in ["i18n/zh-Hans.json", "i18n/zh-Hant.json"] {
            assert!(!spec.insertions.contains_key(name));
            assert!(!spec.replacements.contains_key(name));
        }
        let catalog = if locale.is_traditional() {
            "i18n/dynamic/zh-Hant.json"
        } else {
            "i18n/dynamic/zh-Hans.json"
        };
        let bytes = spec
            .insertions
            .get(catalog)
            .or_else(|| spec.replacements.get(catalog))
            .unwrap()
            .read_bytes()
            .unwrap();
        let labels: BTreeMap<String, String> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(labels.len(), 42, "{locale:?}");
        println!("Claude {locale:?}: main catalogue unavailable, 42 dynamic messages");
    }
    verify_pair();
}
