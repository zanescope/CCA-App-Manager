//! Offline checksums for a user-supplied, unmodified Antigravity app.asar.
//! Only write the generated entries into a new comparison directory.
//! `cargo run -p adapter-antigravity --features i18n-pack/traditional --release --locked --example compare_plans -- <new directory> <app.asar>...`
use adapter_antigravity::portal_patch::{
    inspect_antigravity_portal_in_archive, plan_on_view, reapply_on_view,
};
use adapter_antigravity::{
    build_antigravity_asar_patch_plan, build_antigravity_portal_patch_plan,
    AntigravityPortalConfig, BrandTitleMode,
};
use asar_core::{
    memory_replacement, parse_asar_bytes, patch_asar_with_spec, sha256_hex, AsarOverlay,
    AsarPatchSpec,
};
use i18n_pack::{builtin_pack, PackLocale, TargetApp};
use serde_json::json;
use std::{collections::BTreeMap, fs, path::Path};

fn measure(bytes: &[u8], spec: &AsarPatchSpec, dir: &Path) -> serde_json::Value {
    fs::create_dir(dir).unwrap();
    let patched = patch_asar_with_spec(bytes.to_vec(), spec).unwrap();
    let view = parse_asar_bytes(patched.bytes).unwrap();
    view.verify_integrity().unwrap();
    let mut scripts = BTreeMap::new();
    for (path, payload) in spec.replacements.iter().chain(spec.insertions.iter()) {
        let content = payload.read_bytes().unwrap();
        assert_eq!(view.read_entry_bytes(path).unwrap(), content);
        let name = sha256_hex(&content);
        fs::write(dir.join(&name), content).unwrap();
        scripts.insert(path, name);
    }
    json!({"scripts":scripts,"header":patched.header_sha256,"archive":patched.archive_sha256,
        "replaced":spec.replacements.len(),"inserted":spec.insertions.len()})
}

fn check_legacy(old: &serde_json::Value, current: &mut serde_json::Value) {
    assert_eq!(old["version"], current["version"]);
    assert_eq!(old["header"], current["header"]);
    for tag in ["cn", "tw", "hk", "portal"] {
        let mut unchanged = 0;
        let mut differences = Vec::new();
        for (path, before) in old[tag]["scripts"].as_object().unwrap() {
            let new = &current[tag]["scripts"][path];
            assert!(new.is_string(), "Missing {tag} patch for {path}");
            if before == new {
                unchanged += 1;
                continue;
            }
            // Runtime shadow probes, Traditional Chinese Settings labels and
            // forwarding all restart arguments are the only intentional deltas.
            assert!(
                path == "dist/preload.js" || (tag == "portal" && path == "dist/languageServer.js"),
                "Unreviewed legacy difference for {tag} in {path}"
            );
            differences.push(path);
        }
        current[tag]["legacyScriptsUnchanged"] = json!(unchanged);
        current[tag]["legacyScriptsChanged"] = json!(differences);
    }
}

fn compare() {
    let golden: serde_json::Value =
        serde_json::from_str(include_str!("../tests/fixtures/pre-phase3-checksums.json")).unwrap();
    let mut args = std::env::args_os().skip(1);
    let output = std::path::PathBuf::from(args.next().expect("new output directory"));
    fs::create_dir(&output).unwrap();
    let mut results = BTreeMap::new();
    for source in args {
        let bytes = fs::read(source).unwrap();
        let view = parse_asar_bytes(bytes.clone()).unwrap();
        view.verify_integrity().unwrap();
        let version = view.extract_package_version().unwrap();
        let digest = sha256_hex(&bytes);
        if results.contains_key(&digest) {
            eprintln!("{version} {digest} identical package content");
            continue;
        }
        let dir = output.join(&digest);
        fs::create_dir(&dir).unwrap();
        let config = AntigravityPortalConfig {
            brand_name: "CCA-App-Manager".into(),
            model_endpoint: None,
            validation_protocol: None,
            allow_custom_endpoints: false,
            route_state_path: "/fixture/route.json".into(),
            balance_endpoint_url: None,
            balance_helper: None,
            website_url: None,
            allow_route_switch: true,
            badge_icon_data_url: None,
            theme_accent: None,
            actions: vec![],
        };
        let portal = build_antigravity_portal_patch_plan(&bytes, &config).unwrap();
        let mut report = json!({"version":version,"header":view.header_sha256(),
            "portal":measure(&bytes,&portal.spec,&dir.join("portal"))});
        let portal_only = patch_asar_with_spec(bytes.clone(), &portal.spec).unwrap();
        let inspected = parse_asar_bytes(portal_only.bytes.clone()).unwrap();
        assert_eq!(
            inspect_antigravity_portal_in_archive(&inspected).unwrap(),
            (true, false)
        );
        assert!(
            plan_on_view(&inspected, &config, &memory_replacement)
                .unwrap()
                .already_up_to_date
        );
        for (tag, locale) in [
            ("cn", PackLocale::ZhCn),
            ("tw", PackLocale::ZhTw),
            ("hk", PackLocale::ZhHk),
        ] {
            let pack = builtin_pack(TargetApp::Antigravity, locale).unwrap();
            let plan =
                build_antigravity_asar_patch_plan(&bytes, &pack, BrandTitleMode::English).unwrap();
            report[tag] = measure(&bytes, &plan.spec, &dir.join(tag));
            report[tag]["skipped"] = json!(plan.skipped_enhancements);
            let path = plan.preload_entry_path;
            report[tag]["preload"] = json!(path);
            let language = AsarOverlay::new(view.clone()).apply(plan.spec).unwrap();
            let layer = plan_on_view(language.view(), &config, &memory_replacement).unwrap();
            let combo = patch_asar_with_spec(
                bytes.clone(),
                &language.apply(layer.spec).unwrap().into_spec(),
            )
            .unwrap();
            report[tag]["combined"] = json!(combo.archive_sha256);
            let combined = parse_asar_bytes(combo.bytes).unwrap();
            combined.verify_integrity().unwrap();
            assert_eq!(
                inspect_antigravity_portal_in_archive(&combined).unwrap(),
                (true, true)
            );
            let rebuilt = reapply_on_view(&combined, &view, &memory_replacement).unwrap();
            let no_language = patch_asar_with_spec(bytes.clone(), &rebuilt).unwrap();
            assert_eq!(no_language.archive_sha256, portal_only.archive_sha256);
            let plain = adapter_antigravity::strip_antigravity_portal_from_sources(
                &combined.read_entry_utf8(&path).unwrap(),
                &combined.read_entry_utf8("dist/languageServer.js").unwrap(),
                &combined.read_entry_utf8("dist/main.js").unwrap(),
            )
            .unwrap();
            assert_eq!(
                sha256_hex(plain.0.as_bytes()),
                report[tag]["scripts"][&path]
            );
            assert_eq!(
                sha256_hex(plain.1.as_bytes()),
                sha256_hex(&view.read_entry_bytes("dist/languageServer.js").unwrap())
            );
            let main_hash = report[tag]["scripts"]["dist/main.js"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| sha256_hex(&view.read_entry_bytes("dist/main.js").unwrap()));
            assert_eq!(sha256_hex(plain.2.as_bytes()), main_hash);
        }
        if let Some(previous) = golden.get(&digest) {
            check_legacy(previous, &mut report);
        }
        eprintln!("{version} {digest} verified");
        results.insert(digest, report);
    }
    assert!(!results.is_empty(), "Supply one or more archive files");
    let result = serde_json::to_string_pretty(&results).unwrap();
    fs::write(output.join("checksums.json"), &result).unwrap();
    println!("{result}");
}

fn main() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(compare)
        .unwrap()
        .join()
        .unwrap();
}
