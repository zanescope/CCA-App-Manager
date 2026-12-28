//! Version identity is a display fact, never installer or trust authorization.
use super::*;
use crate::{
    audit_store::AuditStore, coordinator::OperationCoordinator, path_guard::PathGuard,
    SharedStateRoot,
};
use asar_core::fixture::{build_synthetic_electron_exe, AsarFixtureBuilder};
use serde_json::{json, Value};
use std::fs;

#[cfg(not(target_os = "macos"))]
struct Stopped;
#[cfg(not(target_os = "macos"))]
impl crate::process_guard::ProcessProbe for Stopped {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}

fn coordinator(root: &Path) -> OperationCoordinator {
    let guard = PathGuard::empty();
    guard.allow_root(root).unwrap();
    OperationCoordinator::new(
        SharedStateRoot::with_base_dir(root.join("state")),
        guard,
        AuditStore::open(root.join("audit.jsonl")),
        "fixture",
    )
}

fn store(root: &Path, name: &str, package: &str, app: Option<&str>) {
    let resources = root.join("app/resources");
    fs::create_dir_all(&resources).unwrap();
    fs::write(root.join("AppxManifest.xml"),format!(r#"<Package><Identity Name="{name}" ProcessorArchitecture="arm64" Version="{package}"/></Package>"#)).unwrap();
    let mut builder = AsarFixtureBuilder::new();
    if let Some(version) = app {
        builder.with_package_version(name, version);
    }
    builder.add_text("dist/main.js", r#"const menu = [{label:"Quit Claude"}];"#);
    let header = builder.write_to_disk(&resources.join("app.asar")).unwrap();
    let exe = if name == "Claude" {
        "Claude.exe"
    } else {
        "Codex.exe"
    };
    fs::write(
        root.join("app").join(exe),
        build_synthetic_electron_exe(&[("app.asar", &header)]),
    )
    .unwrap();
}

fn scan(
    owner: &OperationCoordinator,
    codex: Vec<PathBuf>,
    claude: Vec<PathBuf>,
    native: Option<Value>,
) -> Value {
    let empty = json!({"detected":false,"installKind":"not-found","hasBackup":false,"cliDetected":false,
            "portableRecommended":false,"hasStaleApiKeyHelper":false,"cacheDirsFound":0,"notes":[]});
    let mut preview = None;
    let result = scan_results_inner(
        owner,
        false,
        false,
        serde_json::from_value(empty.clone()).unwrap(),
        serde_json::from_value(native.unwrap_or_else(|| empty.clone())).unwrap(),
        serde_json::from_value(empty).unwrap(),
        Vec::new(),
        None,
        Some(codex),
        Some(claude),
        |report, _| preview = Some(serde_json::to_value(report).unwrap()),
    )
    .unwrap();
    let final_view = serde_json::to_value(result).unwrap();
    assert_eq!(
        preview.unwrap()["clientVersions"],
        final_view["clientVersions"]
    );
    final_view
}

fn item<'a>(scan: &'a Value, root: &Path) -> &'a Value {
    scan["clientVersions"]
        .as_array()
        .expect("physical version inventory")
        .iter()
        .find(|entry| entry["installRoot"] == root.display().to_string())
        .expect("missing physical root")
}

#[test]
fn distinct_msix_and_inner_versions_are_retained_for_each_physical_copy_without_writes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let owner = coordinator(&root);
    let first = root.join("codex-store");
    let second = root.join("codex-older");
    let claude = root.join("claude-store");
    store(
        &first,
        "OpenAI.Codex",
        "26.1212.5555.0",
        Some("26.1212.42035"),
    );
    store(
        &second,
        "OpenAI.Codex",
        "26.1211.4242.0",
        Some("26.1211.118"),
    );
    store(&claude, "Claude", "1.85.0.0", Some("18.35363.2"));
    let before = asar_core::fixture::snapshot_dir_sha256(&root, false).unwrap();
    let view = scan(
        &owner,
        vec![second.clone(), first.clone()],
        vec![claude.clone()],
        None,
    );
    let active = item(&view, &first);
    assert_eq!(active["appVersion"], "26.1212.42035");
    assert_eq!(active["appSource"], "asar");
    assert_eq!(active["packageVersion"], "26.1212.5555.0");
    assert_eq!(active["packageArchitecture"], "arm64");
    assert_eq!(active["packageFormat"], "msix");
    assert_eq!(active["active"], true);
    assert_eq!(active["channel"], "store");
    assert_eq!(
        active["instanceId"],
        tx_engine::canonical_install_root_id(&first).unwrap().1
    );
    assert_eq!(item(&view, &second)["appVersion"], "26.1211.118");
    assert_eq!(item(&view, &second)["active"], false);
    assert_eq!(item(&view, &claude)["appVersion"], "18.35363.2");
    assert_eq!(item(&view, &claude)["packageVersion"], "1.85.0.0");
    assert_eq!(item(&view, &claude)["evidence"], "known");
    assert_eq!(view["claudeMsixPackageVersion"], "1.85.0");
    assert_eq!(
        before,
        asar_core::fixture::snapshot_dir_sha256(&root, false).unwrap()
    );
    assert!(!owner.shared_state.base_dir().exists());
}

#[test]
fn neither_package_nor_squirrel_folder_is_a_confirmed_application_version() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let owner = coordinator(&root);
    let msix = root.join("msix");
    store(&msix, "Claude", "1.19.432.0", None);
    let view = scan(&owner, vec![], vec![msix.clone()], None);
    assert!(view["claude"]["appVersion"].is_null());
    assert!(view["claudeInstallOptions"][0]["appVersion"].is_null());
    let evidence = item(&view, &msix);
    assert!(evidence["appVersion"].is_null());
    assert_eq!(evidence["evidence"], "packageOnly");
    assert_eq!(evidence["packageVersion"], "1.19.432.0");
    let folder = root.join("app-18.35363.4");
    fs::create_dir_all(folder.join("resources")).unwrap();
    fs::write(folder.join("resources/app.asar"), "unreadable").unwrap();
    let native = json!({"detected":true,"installKind":"official-installer","installRoot":folder,
        "appAsarPath":folder.join("resources/app.asar"),"exePath":folder.join("Claude.exe"),
        "hasBackup":false,"cliDetected":false,"hasStaleApiKeyHelper":false,"notes":[]});
    let view = scan(&owner, vec![], vec![], Some(native));
    assert_eq!(item(&view, &folder)["inferredVersion"], "18.35363.4");
    assert_eq!(item(&view, &folder)["evidence"], "inferred");
    assert!(view["claude"]["appVersion"].is_null());
    assert!(!owner.shared_state.base_dir().exists());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn portable_claude_keeps_its_own_package_receipt_after_store_moves_on() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let owner = coordinator(&root);
    let original = root.join("store");
    let copy = root.join("portable");
    store(&original, "Claude", "1.50.1.0", Some("18.35363.2"));
    let report = owner
        .prepare_claude_portable_copy(&original, Some(&copy), &Stopped)
        .unwrap();
    assert_eq!(report.app_version, "1.50.1.0");
    fs::remove_file(copy.join("AppxManifest.xml")).unwrap();
    store(&original, "Claude", "1.52.2.0", Some("19.1.3"));
    let owner = coordinator(&root);
    let before = asar_core::fixture::snapshot_dir_sha256(&root, false).unwrap();
    let view = scan(&owner, vec![], vec![original.clone()], None);
    let portable = item(&view, &copy);
    assert_eq!(portable["channel"], "portable");
    assert_eq!(portable["appVersion"], "18.35363.2");
    assert_eq!(portable["sourcePackageVersion"], "1.50.1.0");
    assert_eq!(portable["packageSource"], "receipt");
    assert!(
        portable["artifactSha256"].is_null(),
        "a primary ASAR hash is never the package digest"
    );
    assert_eq!(item(&view, &original)["packageVersion"], "1.52.2.0");
    assert_eq!(
        before,
        asar_core::fixture::snapshot_dir_sha256(&root, false).unwrap()
    );
    let target = owner
        .resolve_install_target_from_asar("claude", Path::new(&report.primary_asar_path))
        .unwrap();
    owner
        .execute_guarded_claude_localize(
            &target,
            &crate::coordinator::ClaudeLocalizeOptions::default(),
            "version-receipt",
            &electron_state::ConservativeDefaultSignatureVerifier,
            &Stopped,
        )
        .unwrap();
    let patched = scan(&owner, vec![], vec![], None);
    assert_eq!(item(&patched, &copy)["sourcePackageVersion"], "1.50.1.0");
    assert_eq!(item(&patched, &copy)["evidence"], "known");
    let mut other = AsarFixtureBuilder::new();
    other
        .with_package_version("claude", "18.35363.2")
        .add_text("changed.js", "const changed=true;");
    other
        .write_to_disk(Path::new(&report.primary_asar_path))
        .unwrap();
    let drifted = scan(&owner, vec![], vec![], None);
    assert!(item(&drifted, &copy)["sourcePackageVersion"].is_null());
    assert_eq!(item(&drifted, &copy)["evidence"], "conflict");
}

#[test]
fn directly_detected_msix_does_not_hide_another_registered_root() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let owner = coordinator(&root);
    let a = root.join("registered-a");
    let b = root.join("registered-b");
    store(&a, "Claude", "1.80.3.0", Some("18.0.3"));
    store(&b, "Claude", "1.80.2.0", Some("18.0.2"));
    let observed = json!({
        "detected":true,"installKind":"msix-store","installRoot":a,
        "appAsarPath":a.join("app/resources/app.asar"),"exePath":a.join("app/Claude.exe"),
        "hasBackup":false,"cliDetected":false,"hasStaleApiKeyHelper":false,"notes":[],
    });
    let view = scan(&owner, vec![], vec![a.clone(), b.clone()], Some(observed));
    assert_eq!(item(&view, &a)["appVersion"], "18.0.3");
    assert_eq!(item(&view, &b)["appVersion"], "18.0.2");
    assert_eq!(view["clientVersions"].as_array().unwrap().len(), 2);
    assert!(!owner.shared_state.base_dir().exists());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn codex_flattened_store_origin_survives_a_newer_registration_and_a_missing_manifest() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let source = root.join("WindowsApps/OpenAI.Codex_26.1212.5555.0_arm64__fixture");
    let copy = root.join("home/portable");
    let owner = coordinator(&root).with_codex_config_path(root.join("home/config.toml"));
    store(
        &source,
        "OpenAI.Codex",
        "26.1212.5555.0",
        Some("26.1212.42035"),
    );
    let original = scan(&owner, vec![source.clone()], vec![], None);
    assert_eq!(item(&original, &source)["channel"], "store");
    owner
        .prepare_codex_portable_copy(&source, &copy, &Stopped)
        .unwrap();
    assert!(copy.join("resources/app.asar").is_file());
    assert!(!copy.join("AppxManifest.xml").exists());
    store(
        &source,
        "OpenAI.Codex",
        "26.1219.1111.0",
        Some("26.1219.58001"),
    );
    let view = scan(&owner, vec![source.clone()], vec![], None);
    let portable = item(&view, &copy);
    assert_eq!(portable["sourcePackageVersion"], "26.1212.5555.0");
    assert_eq!(portable["packageArchitecture"], "arm64");
    assert_eq!(portable["appVersion"], "26.1212.42035");
    assert_eq!(item(&view, &source)["appVersion"], "26.1219.58001");
    assert!(portable["artifactSha256"].is_null());
    assert_eq!(
        codex_portable_origin(&owner, &copy).unwrap().as_deref(),
        Some("26.1212.5555.0")
    );
    let asar = copy.join("resources/app.asar");
    let original = fs::read(&asar).unwrap();
    let mut changed = original.clone();
    *changed.last_mut().unwrap() ^= 1;
    fs::write(&asar, changed).unwrap();
    assert!(codex_portable_origin(&owner, &copy).is_err());
    fs::write(&asar, original).unwrap();
    fs::write(
        copy.join("AppxManifest.xml"),
        r#"<Package><Identity Name="OpenAI.Codex" Version="26.1201.1234.0"/></Package>"#,
    )
    .unwrap();
    assert!(codex_portable_origin(&owner, &copy).is_err());
    let registry = owner
        .shared_state
        .base_dir()
        .join("registered-installations.json");
    let mut object: Value = serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap();
    object["entries"][0]["versionEvidence"]["rootId"] = json!("0".repeat(64));
    fs::write(&registry, serde_json::to_vec(&object).unwrap()).unwrap();
    fs::remove_file(copy.join("AppxManifest.xml")).unwrap();
    assert!(codex_portable_origin(&owner, &copy).is_err());
    object["entries"][0]
        .as_object_mut()
        .unwrap()
        .remove("versionEvidence");
    fs::write(&registry, serde_json::to_vec(&object).unwrap()).unwrap();
    assert_eq!(codex_portable_origin(&owner, &copy).unwrap(), None);
}

#[test]
fn linux_antigravity_tracks_report_real_host_abi_per_instance() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let owner = coordinator(&root);
    let first = root.join("opt/Antigravity");
    let second = root.join("usr/share/antigravity");
    let ag = |dir: &Path, machine: u16, version: &str| {
        let asar = dir.join("resources/app.asar");
        AsarFixtureBuilder::new()
            .with_package_version("antigravity", version)
            .write_to_disk(&asar)
            .unwrap();
        let mut elf = [0u8; 64];
        elf[..6].copy_from_slice(b"\x7fELF\x02\x01");
        elf[18..20].copy_from_slice(&machine.to_le_bytes());
        fs::write(dir.join("antigravity"), elf).unwrap();
        serde_json::from_value(
            json!({"detected":true,"installKind":"linux-portable","installRoot":dir,
            "asarPath":asar,"hasBackup":false,"cacheDirsFound":0,"notes":[]}),
        )
        .unwrap()
    };
    let empty = json!({"detected":false,"installKind":"not-found","hasBackup":false,"cliDetected":false,
        "portableRecommended":false,"hasStaleApiKeyHelper":false,"cacheDirsFound":0,"notes":[]});
    let view = serde_json::to_value(
        scan_results_inner(
            &owner,
            false,
            false,
            serde_json::from_value(empty.clone()).unwrap(),
            serde_json::from_value(empty).unwrap(),
            ag(&first, 62, "2.40.0"),
            vec![ag(&second, 183, "2.39.0")],
            None,
            Some(vec![]),
            Some(vec![]),
            |_, _| {},
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(item(&view, &first)["channel"], "native");
    assert_eq!(item(&view, &second)["channel"], "native");
    assert_eq!(item(&view, &first)["architecture"], "x64");
    assert_eq!(item(&view, &second)["architecture"], "arm64");
    assert_eq!(item(&view, &first)["appVersion"], "2.40.0");
    assert_eq!(item(&view, &second)["appVersion"], "2.39.0");
    assert!(item(&view, &second)["packageVersion"].is_null());
    assert!(!owner.shared_state.base_dir().exists());
}

#[test]
fn bundle_short_version_remains_separate_from_the_numeric_build_and_unreadable_asar() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let owner = coordinator(&root);
    let bundle = root.join("Claude.app");
    let resources = bundle.join("Contents/Resources");
    fs::create_dir_all(&resources).unwrap();
    let plist = plist::Value::Dictionary(
        [
            (
                "CFBundleIdentifier".to_owned(),
                plist::Value::String("com.anthropic.claudefordesktop".into()),
            ),
            (
                "CFBundleExecutable".to_owned(),
                plist::Value::String("Claude".into()),
            ),
            (
                "CFBundleShortVersionString".to_owned(),
                plist::Value::String("20.4.8".into()),
            ),
            (
                "CFBundleVersion".to_owned(),
                plist::Value::String("456789".into()),
            ),
        ]
        .into_iter()
        .collect(),
    );
    plist
        .to_file_binary(bundle.join("Contents/Info.plist"))
        .unwrap();
    let detected = crate::path_guard::DetectedRoot {
        app: "claude".into(),
        path: bundle.clone(),
        read_only: false,
    };
    let inspect = || {
        versions::inventory(
            &owner,
            std::slice::from_ref(&detected),
            &[],
            &[],
            &[versions::Client {
                app: crate::TargetApp::Claude,
                active: bundle.to_str(),
                kind: "macos-app",
                options: &[],
            }],
        )
        .remove(0)
    };
    let first = inspect();
    assert_eq!(first.app_version.as_deref(), Some("20.4.8"));
    assert_eq!(first.package_version.as_deref(), Some("456789"));
    assert_eq!(first.app_source, "bundle");
    AsarFixtureBuilder::new()
        .with_package_version("claude", "20.4.9")
        .write_to_disk(&resources.join("app.asar"))
        .unwrap();
    let conflicting = inspect();
    assert_eq!(conflicting.app_version.as_deref(), Some("20.4.9"));
    assert_eq!(conflicting.evidence, "conflict");
    assert!(!owner.shared_state.base_dir().exists());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn published_zip_uses_package_bytes_not_the_asar_and_keeps_the_source_wrapper_separate() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let owner = coordinator(&root).with_codex_config_path(root.join("profile/config.toml"));
    let copy = root.join("portable");
    let archive = root.join("portable.zip");
    let (asar, header) = AsarFixtureBuilder::new()
        .with_package_version("codex-desktop", "3.0.5")
        .add_text("dist/main.js", "const menu = [{ label: 'New Thread' }];")
        .build_bytes()
        .unwrap();
    let sha = tx_engine::sha256_hex(&asar);
    let bytes=installer::build_zip_from_files(&std::collections::BTreeMap::from([
        ("Codex.exe".into(),asar_core::fixture::build_synthetic_host_pe(&[("app.asar",&header)])),
        ("resources/app.asar".into(),asar),
        ("AppxManifest.xml".into(),br#"<Package><Identity Name="OpenAI.Codex" Version="3.0.9.0" ProcessorArchitecture="x64" /></Package>"#.to_vec()),
    ])).unwrap();
    fs::write(&archive, &bytes).unwrap();
    let options = crate::coordinator::CodexArchiveInstallOptions {
        app_version: Some("3.0.5".into()),
        auto_relocalize: false,
        defer_relocalize: true,
        ..Default::default()
    };
    owner
        .install_or_update_codex_portable_from_archive(
            &archive,
            &copy,
            &options,
            &electron_state::ConservativeDefaultSignatureVerifier,
            &Stopped,
        )
        .unwrap();
    fs::remove_file(archive).unwrap();
    let view = scan(&owner, vec![], vec![], None);
    let portable = item(&view, &copy);
    assert_eq!(portable["appVersion"], "3.0.5");
    assert_eq!(portable["sourcePackageVersion"], "3.0.9.0");
    assert_eq!(portable["artifactSha256"], tx_engine::sha256_hex(&bytes));
    assert_ne!(portable["artifactSha256"], sha);
    assert_eq!(portable["packageFormat"], "zip");
    assert_eq!(
        codex_portable_origin(&owner, &copy).unwrap().as_deref(),
        Some("3.0.9.0")
    );
}

#[test]
fn legacy_claude_track_snapshot_still_loads_with_no_version_inventory() {
    let legacy = json!({"claude":{"detected":false,"installKind":"not-found","hasBackup":false,
        "cliDetected":false,"hasStaleApiKeyHelper":false,"notes":[]},"claudeInstallOptions":[]});
    let snapshot: ClaudeTrackSnapshot = serde_json::from_value(legacy).unwrap();
    assert!(snapshot.client_versions.is_empty());
    assert!(serde_json::to_value(snapshot)
        .unwrap()
        .get("clientVersions")
        .is_none());
}
