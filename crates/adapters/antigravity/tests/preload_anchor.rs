use adapter_antigravity::{
    build_antigravity_asar_patch_plan, plan_antigravity_asar_file, AntigravityError, BrandTitleMode,
};
use asar_core::{
    fixture::AsarFixtureBuilder, memory_replacement, patch_asar_with_spec, sha256_hex,
};
use i18n_pack::{builtin_pack, lint_pack, PackLocale, PreloadAnchor, TargetApp};

fn fixture(tag: &str) -> Vec<u8> {
    let mut builder = AsarFixtureBuilder::new();
    builder
        .add_text(
            "package.json",
            r#"{"name":"antigravity","version":"1.2.3","main":"dist/main.js"}"#,
        )
        .add_text(
            "dist/main.js",
            "new (require('electron').BrowserWindow)({webPreferences:{preload:chooseAtRuntime()}})",
        )
        .add_text("dist/preload.js", "// other window\n")
        .add_text("ui/entry.abc123.cjs", "// primary window\n")
        .add_text("variant.txt", tag)
        .add_unpacked_file("external.js", b"// unpacked".to_vec())
        .add_symlink("alias.js", "ui/entry.abc123.cjs");
    builder.build_bytes().unwrap().0
}

#[test]
fn exact_anchor_selects_only_one_embedded_script_in_memory_and_on_disk() {
    let original = fixture("A");
    let other_build = fixture("B");
    // Valid packed entries and the header stay identical when unreferenced trailing data changes.
    let mut changed_digest_only = original.clone();
    changed_digest_only.extend_from_slice(b"padding");
    assert_eq!(
        asar_core::parse_asar_bytes(original.clone())
            .unwrap()
            .header_sha256(),
        asar_core::parse_asar_bytes(changed_digest_only.clone())
            .unwrap()
            .header_sha256()
    );
    let mut pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
    pack.preload_anchors.clear();
    // A missing field round trips without changing the serialized pack fingerprint.
    assert!(serde_json::to_value(&pack)
        .unwrap()
        .get("preloadAnchors")
        .is_none());
    let mode = BrandTitleMode::English;
    assert!(matches!(
        build_antigravity_asar_patch_plan(&original, &pack, mode),
        Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
    ));
    let anchor = PreloadAnchor {
        client_version: "1.2.3".into(),
        asar_sha256: sha256_hex(&original).to_ascii_uppercase(),
        preload_entry_path: "ui/entry.abc123.cjs".into(),
    };
    pack.preload_anchors.push(anchor.clone());
    let file = std::env::temp_dir().join(format!("cca-anchor-{}.asar", std::process::id()));
    std::fs::write(&file, &original).unwrap();
    let memory = build_antigravity_asar_patch_plan(&original, &pack, mode).unwrap();
    let disk = plan_antigravity_asar_file(&file, &pack, mode, &memory_replacement).unwrap();
    for plan in [&memory, &disk] {
        assert_eq!(plan.preload_entry_path, anchor.preload_entry_path);
        assert_eq!(plan.spec.replacements.len(), 1);
        assert!(plan
            .spec
            .replacements
            .contains_key(&anchor.preload_entry_path));
        assert!(patch_asar_with_spec(other_build.clone(), &plan.spec).is_err());
        assert!(patch_asar_with_spec(changed_digest_only.clone(), &plan.spec).is_err());
    }
    std::fs::remove_file(file).unwrap();
    for path in ["missing.js", "alias.js", "external.js"] {
        pack.preload_anchors[0].preload_entry_path = path.into();
        assert!(matches!(
            build_antigravity_asar_patch_plan(&original, &pack, mode),
            Err(AntigravityError::InvalidPack(_))
        ));
    }
    pack.preload_anchors[0] = anchor;
    assert!(matches!(
        build_antigravity_asar_patch_plan(&other_build, &pack, mode),
        Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
    ));
    pack.preload_anchors[0].client_version = "1.2.4".into();
    assert!(matches!(
        build_antigravity_asar_patch_plan(&original, &pack, mode),
        Err(AntigravityError::AmbiguousPreloadEntrypoints(_))
    ));
}

#[test]
fn pack_rejects_ambiguous_keys_and_unsafe_anchor_paths() {
    let mut pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
    pack.preload_anchors.clear();
    let anchor = PreloadAnchor {
        client_version: "1".into(),
        asar_sha256: "ab".repeat(32),
        preload_entry_path: "shared/window.mjs".into(),
    };
    pack.preload_anchors.push(anchor.clone());
    for path in [
        "../pre.js",
        "/pre.js",
        "c:/pre.js",
        "dist\\pre.js",
        "dir//x.js",
        "./a.js",
        "dir/NODE_MODULES/x.js",
        "data.json",
    ] {
        pack.preload_anchors[0].preload_entry_path = path.into();
        assert!(!lint_pack(&pack).ok, "{path}");
    }
    pack.preload_anchors[0] = anchor.clone();
    pack.preload_anchors[0].asar_sha256 = "ab".repeat(31);
    assert!(!lint_pack(&pack).ok);
    pack.preload_anchors[0].asar_sha256 = anchor.asar_sha256.to_ascii_uppercase();
    pack.preload_anchors.push(anchor);
    assert!(!lint_pack(&pack).ok);
}

#[test]
fn standalone_app_prefers_exact_anchor_and_falls_back_structurally_with_app_branding() {
    // 1. Realistic unanchored standalone App (e.g. older v2.30.0 or future v2.99.0) with helper
    //    windows (`catcherPreload.js`, `wizardPreload.js`, dynamic `CAPTURE_PRELOAD_PATH`) and
    //    `dist/main.js -> require('./utils') -> createWindow` referencing `dist/preload.js`.
    let (realistic_unanchored, _) = AsarFixtureBuilder::new()
        .add_text(
            "package.json",
            r#"{"name":"antigravity","productName":"Antigravity","version":"2.99.0","main":"dist/main.js"}"#,
        )
        .add_text(
            "dist/main.js",
            r#"
            const utils_1 = require("./utils");
            const wizard_1 = require("./ideInstall/wizard");
            const capture_1 = require("./browserStream/captureWindow");
            utils_1.createWindow();
            "#,
        )
        .add_text(
            "dist/utils.js",
            r#"
            const electron_1 = require("electron");
            const path_1 = { default: require("path") };
            function createWindow(options, additionalArguments = []) {
                const windowOptions = {
                    webPreferences: {
                        nodeIntegration: false,
                        contextIsolation: true,
                        preload: path_1.default.join(__dirname, 'preload.js'),
                        ...(options?.partition ? { partition: options.partition } : {}),
                        ...(additionalArguments.length > 0 ? { additionalArguments } : {}),
                    },
                };
                const catcherWcv = new electron_1.WebContentsView({
                    webPreferences: {
                        preload: path_1.default.join(__dirname, 'catcherPreload.js'),
                    },
                });
                return new electron_1.BrowserWindow(windowOptions);
            }
            exports.createWindow = createWindow;
            "#,
        )
        .add_text(
            "dist/ideInstall/wizard.js",
            r#"
            const { BrowserWindow } = require("electron");
            const path = require("path");
            exports.openWizard = () => new BrowserWindow({
                webPreferences: { preload: path.join(__dirname, "wizardPreload.js") },
            });
            "#,
        )
        .add_text(
            "dist/browserStream/captureWindow.js",
            r#"
            const { BrowserWindow } = require("electron");
            exports.openCapture = () => new BrowserWindow({
                webPreferences: { preload: exports.CAPTURE_PRELOAD_PATH },
            });
            "#,
        )
        .add_text("dist/preload.js", "// primary App window\n")
        .add_text("dist/catcherPreload.js", "// helper catcher\n")
        .add_text("dist/ideInstall/wizardPreload.js", "// helper wizard\n")
        .add_text("dist/mcpAppViews.js", "// separate MCP views\n")
        .add_text("dist/desktopHost/main.js", "// desktop host\n")
        .build_bytes()
        .unwrap();

    let mode = BrandTitleMode::Translated;
    let mut pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
    let fallback_plan =
        build_antigravity_asar_patch_plan(&realistic_unanchored, &pack, mode).unwrap();
    assert_eq!(fallback_plan.preload_entry_path, "dist/preload.js");
    assert_eq!(fallback_plan.spec.replacements.len(), 1);
    let fallback_replacement = fallback_plan.spec.replacements["dist/preload.js"]
        .read_bytes()
        .unwrap();
    let fallback_source = std::str::from_utf8(&fallback_replacement).unwrap();
    assert!(fallback_source.contains(r#"const BRAND_ZH = "\u53cd\u91cd\u529b App";"#));

    // 2. When an exact `(clientVersion, asarSha256)` anchor IS provided, it takes precedence
    //    even for a non-standard preload entry path and pins `source_archive_sha256`.
    let (anchored_archive, _) = AsarFixtureBuilder::new()
        .add_text(
            "package.json",
            r#"{"name":"antigravity","version":"2.37.0","main":"dist/main.js"}"#,
        )
        .add_text(
            "dist/main.js",
            "new (require('electron').BrowserWindow)({webPreferences:{preload:chooseAtRuntime()}})",
        )
        .add_text("dist/customEntry.cjs", "// anchored primary App window")
        .add_text("dist/mcpAppViews.js", "// separate MCP views")
        .add_text("dist/desktopHost/main.js", "// desktop host")
        .build_bytes()
        .unwrap();

    assert!(matches!(
        build_antigravity_asar_patch_plan(&anchored_archive, &pack, mode),
        Err(AntigravityError::UnverifiedAppBuild)
    ));

    pack.preload_anchors = vec![PreloadAnchor {
        client_version: "2.37.0".into(),
        asar_sha256: sha256_hex(&anchored_archive),
        preload_entry_path: "dist/customEntry.cjs".into(),
    }];
    let anchored_plan = build_antigravity_asar_patch_plan(&anchored_archive, &pack, mode).unwrap();
    assert_eq!(anchored_plan.preload_entry_path, "dist/customEntry.cjs");
    assert!(anchored_plan.spec.source_archive_sha256.is_some());

    let mut mutated_anchored = anchored_archive;
    mutated_anchored.extend_from_slice(b"other build");
    assert!(patch_asar_with_spec(mutated_anchored.clone(), &anchored_plan.spec).is_err());
    assert!(matches!(
        build_antigravity_asar_patch_plan(&mutated_anchored, &pack, mode),
        Err(AntigravityError::UnverifiedAppBuild)
    ));

    // 3. Structurally broken / ambiguous unanchored standalone builds MUST fail closed!
    pack.preload_anchors.clear();

    // 3a. Two distinct `*/preload.js` files both wired into main-process windows -> UnverifiedAppBuild
    let (ambiguous_two_main, _) = AsarFixtureBuilder::new()
        .add_text(
            "package.json",
            r#"{"name":"antigravity","version":"2.99.1","main":"dist/main.js"}"#,
        )
        .add_text(
            "dist/main.js",
            r#"
            const { BrowserWindow } = require("electron");
            const path = require("path");
            new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "preload.js") } });
            new BrowserWindow({ webPreferences: { preload: path.join(__dirname, "../ui/preload.js") } });
            "#,
        )
        .add_text("dist/preload.js", "// one")
        .add_text("ui/preload.js", "// two")
        .add_text("dist/mcpAppViews.js", "// mcp")
        .add_text("dist/desktopHost/main.js", "// host")
        .build_bytes()
        .unwrap();
    assert!(matches!(
        build_antigravity_asar_patch_plan(&ambiguous_two_main, &pack, mode),
        Err(AntigravityError::UnverifiedAppBuild)
    ));

    // 3b. `dist/preload.js` is unpacked -> NOT an embedded ASAR script -> UnverifiedAppBuild
    let (unpacked_preload, _) = AsarFixtureBuilder::new()
        .add_text(
            "package.json",
            r#"{"name":"antigravity","version":"2.99.2","main":"dist/main.js"}"#,
        )
        .add_text(
            "dist/main.js",
            "new (require('electron').BrowserWindow)({webPreferences:{preload:require('path').join(__dirname,'preload.js')}})",
        )
        .add_unpacked_file("dist/preload.js", b"// unpacked".to_vec())
        .add_text("dist/mcpAppViews.js", "// mcp")
        .add_text("dist/desktopHost/main.js", "// host")
        .build_bytes()
        .unwrap();
    assert!(matches!(
        build_antigravity_asar_patch_plan(&unpacked_preload, &pack, mode),
        Err(AntigravityError::UnverifiedAppBuild)
    ));

    // 3c. Missing BrowserWindow/WebContentsView reference -> UnverifiedAppBuild
    let (no_window_ctor, _) = AsarFixtureBuilder::new()
        .add_text(
            "package.json",
            r#"{"name":"antigravity","version":"2.99.3","main":"dist/main.js"}"#,
        )
        .add_text(
            "dist/main.js",
            "const opts = { preload: require('path').join(__dirname, 'preload.js') };",
        )
        .add_text("dist/preload.js", "// never attached to a window")
        .add_text("dist/mcpAppViews.js", "// mcp")
        .add_text("dist/desktopHost/main.js", "// host")
        .build_bytes()
        .unwrap();
    assert!(matches!(
        build_antigravity_asar_patch_plan(&no_window_ctor, &pack, mode),
        Err(AntigravityError::UnverifiedAppBuild)
    ));
}

#[test]
fn standalone_spreads_must_not_be_able_to_override_the_preload() {
    let pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
    for (preferences, window) in [
        ("...options", ""),
        ("...{ [key]: value }", ""),
        ("...{ ...options }", ""),
        ("...(flag ? { preload: other } : {})", ""),
        ("...(flag ? {} : { preload: other })", ""),
        ("", "...{ webPreferences: replacement }"),
    ] {
        let main = format!(
            r#"const path = require('path');
            new BrowserWindow({{
                webPreferences: {{ preload: path.join(__dirname, 'preload.js'), {preferences} }},
                {window}
            }});"#
        );
        let (archive, _) = AsarFixtureBuilder::new()
            .add_text(
                "package.json",
                r#"{"name":"antigravity","version":"2.99.0","main":"dist/main.js"}"#,
            )
            .add_text("dist/main.js", &main)
            .add_text("dist/preload.js", "// main")
            .add_text("dist/mcpAppViews.js", "// mcp")
            .add_text("dist/desktopHost/main.js", "// host")
            .build_bytes()
            .unwrap();
        assert!(
            matches!(
                build_antigravity_asar_patch_plan(&archive, &pack, BrandTitleMode::English),
                Err(AntigravityError::UnverifiedAppBuild)
            ),
            "{main}"
        );
    }
}
