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
fn standalone_app_shape_requires_an_exact_anchor_and_uses_app_branding() {
    let (archive, _) = AsarFixtureBuilder::new()
        .add_text(
            "package.json",
            r#"{"name":"antigravity","version":"2.37.0","main":"dist/main.js"}"#,
        )
        .add_text(
            "dist/main.js",
            "new (require('electron').BrowserWindow)({webPreferences:{preload:require('path').join(__dirname,'preload.js')}})",
        )
        .add_text("dist/preload.js", "// primary App window")
        .add_text("dist/mcpAppViews.js", "// separate MCP views")
        .add_text("dist/desktopHost/main.js", "// desktop host")
        .build_bytes()
        .unwrap();

    let mode = BrandTitleMode::Translated;
    let mut pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
    assert!(matches!(
        build_antigravity_asar_patch_plan(&archive, &pack, mode),
        Err(AntigravityError::UnverifiedAppBuild)
    ));

    pack.preload_anchors = vec![PreloadAnchor {
        client_version: "2.37.0".into(),
        asar_sha256: sha256_hex(&archive),
        preload_entry_path: "dist/preload.js".into(),
    }];
    let plan = build_antigravity_asar_patch_plan(&archive, &pack, mode).unwrap();
    assert_eq!(plan.preload_entry_path, "dist/preload.js");
    assert_eq!(plan.spec.replacements.len(), 1);
    let replacement = plan.spec.replacements["dist/preload.js"]
        .read_bytes()
        .unwrap();
    let source = std::str::from_utf8(&replacement).unwrap();
    assert!(source.contains(r#"const BRAND_ZH = "\u53cd\u91cd\u529b App";"#));

    let mut changed = archive;
    changed.extend_from_slice(b"other build");
    assert!(matches!(
        build_antigravity_asar_patch_plan(&changed, &pack, mode),
        Err(AntigravityError::UnverifiedAppBuild)
    ));
}
