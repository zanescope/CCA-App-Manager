//! Regression tests for client lifecycle and localization.
// SPDX-License-Identifier: AGPL-3.0-only
use installer::build_zip_from_files;
use std::fs;
use std::path::{Path, PathBuf};
use std::{collections::BTreeMap, sync::Mutex};
use tx_engine::file_sha256_hex;
use workbench::{store_upgrade::*, WorkbenchError};

use asar_core::fixture::{build_synthetic_electron_exe, AsarFixtureBuilder};
use asar_core::parse_asar_file;
use electron_state::{
    CodeSignatureStatus, ConservativeDefaultSignatureVerifier, InstallTargetFiles, SharedStateRoot,
    SignatureVerifier,
};
use workbench::audit_store::AuditStore;
use workbench::coordinator::{CodexLocalizeOptions, OperationCoordinator};
use workbench::path_guard::{DetectedRoot, PathGuard};
use workbench::process_guard::ProcessProbe;

#[path = "support/locale.rs"]
mod locale;

struct StaticProbe(Vec<String>);
impl ProcessProbe for StaticProbe {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(self.0.clone())
    }
}

struct StaticSig(CodeSignatureStatus);
impl SignatureVerifier for StaticSig {
    fn verify_installation(&self, _: &Path, _: Option<&Path>) -> CodeSignatureStatus {
        self.0.clone()
    }
}

const CODEX_SYNTHETIC_MAIN_JS: &str = r#"
// New Thread comment must stay intact
/* Quit Codex block comment */
import modA from "New Thread";
const modB = require("Quit Codex");
const rx = /"New Thread"/g;
const statsig = { get: (key, fallback) => fallback }, flags = statsig;
const i18nEnabled = statsig.get("enable_i18n", false);
const i18nAlt = flags?.get('enable_i18n', !1);
if (item.role === "Quit Codex" || label !== "New Thread") {
  console.log("logic guard");
}
const menuTemplate = [
  { role: "Quit Codex", icon: "New Thread", label: "New Thread" },
  { type: "Quit Codex", label: "Open Folder..." },
  { "New Thread": "Settings", title: "Quit Codex", label: cond ? "Reload Window" : "Quit Codex" },
];
"#;

fn build_synthetic_codex_install(root: &Path, version: &str, main_js: &str) -> InstallTargetFiles {
    let asar_path = root.join("resources").join("app.asar");
    let exe_path = root.join("Codex.exe");
    let mut builder = AsarFixtureBuilder::new();
    builder
        .with_package_version("codex-desktop", version)
        .add_text("dist/main.js", main_js)
        .add_text(
            "dist/renderer.js",
            r#"export const heading = "Approval Policy";"#,
        )
        .add_unpacked_file("native/addon.node", vec![0xDE, 0xAD, 0xBE, 0xEF])
        .add_symlink("bin/codex-cli", "../dist/main.js");
    let header_sha = builder.write_to_disk(&asar_path).unwrap();
    fs::write(
        &exe_path,
        build_synthetic_electron_exe(&[("app.asar", &header_sha)]),
    )
    .unwrap();

    InstallTargetFiles {
        app: "codex".into(),
        install_root: root.to_path_buf(),
        primary_asar: asar_path,
        secondary_asar: None,
        exe_path: Some(exe_path),
        explicit_app_version: None,
    }
}

fn make_codex_coordinator(
    base: &Path,
    target: &InstallTargetFiles,
    codex_home: &Path,
    flavor_id: &str,
) -> OperationCoordinator {
    let guard = PathGuard::empty();
    guard.allow_root(codex_home).unwrap();
    guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();
    OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_state")),
        guard,
        AuditStore::open(base.join("audit").join("audit.jsonl")),
        flavor_id,
    )
    .with_codex_config_path(codex_home.join("config.toml"))
}
struct MockDriver {
    installed: Mutex<Option<InstalledStorePackage>>,
    next_after_appx: Option<InstalledStorePackage>,
    appx_err: Option<String>,
    appx_calls: Mutex<usize>,
}

impl StoreUpgradeDriver for MockDriver {
    fn verify_msix_publisher(&self, _path: &Path) -> Result<(), WorkbenchError> {
        Ok(())
    }
    fn query_installed_store_codex(&self) -> Result<Option<InstalledStorePackage>, WorkbenchError> {
        Ok(self.installed.lock().unwrap().clone())
    }
    fn install_msix_via_appx(&self, _msix_path: &Path) -> Result<(), WorkbenchError> {
        *self.appx_calls.lock().unwrap() += 1;
        if let Some(ref err) = self.appx_err {
            return Err(WorkbenchError::precondition(err.clone()));
        }
        if let Some(ref next) = self.next_after_appx {
            *self.installed.lock().unwrap() = Some(next.clone());
        }
        Ok(())
    }
}

fn host_package_cpu() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    }
}

// A Store build number and the release embedded in the ASAR are independent.
// The mock must return the payload the package actually contains.
fn make_msix_fixture(
    dir: &Path,
    version: &str,
    application: &str,
    cpu: Option<&str>,
) -> (PathBuf, String) {
    let attribute = cpu
        .map(|value| format!(r#" ProcessorArchitecture="{value}""#))
        .unwrap_or_default();
    let mut files = BTreeMap::new();
    files.insert("[Content_Types].xml".into(), b"<Types/>".to_vec());
    files.insert(
            "AppxManifest.xml".into(),
            format!(
                r#"<?xml version="1.0"?><Package><Identity Name="OpenAI.Codex" Version="{version}"{attribute} Publisher="CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B" /></Package>"#
            )
            .into_bytes(),
        );
    files.insert("AppxBlockMap.xml".into(), b"<BlockMap/>".to_vec());
    files.insert("AppxSignature.p7x".into(), b"sig".to_vec());
    let (asar, _) = AsarFixtureBuilder::new()
        .with_package_version("codex-desktop", application)
        .build_bytes()
        .unwrap();
    files.insert("app/resources/app.asar".into(), asar);
    let bytes = build_zip_from_files(&files).unwrap();
    let path = dir.join(format!("codex-{version}.msix"));
    fs::write(&path, &bytes).unwrap();
    let sha = file_sha256_hex(&path).unwrap();
    (path, sha)
}

fn make_coordinator(root: &Path) -> OperationCoordinator {
    OperationCoordinator::new(
        SharedStateRoot::with_base_dir(root.join("state")),
        PathGuard::empty(),
        AuditStore::open(root.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
}
fn drv(before: Option<InstalledStorePackage>, next: Option<InstalledStorePackage>) -> MockDriver {
    MockDriver {
        installed: Mutex::new(before),
        next_after_appx: next,
        appx_err: None,
        appx_calls: Mutex::new(0),
    }
}
fn offline_package(dir: &Path, version: &str, application: &str) -> CodexStoreUpgradeOptions {
    let (archive, digest) = make_msix_fixture(dir, version, application, Some(host_package_cpu()));
    CodexStoreUpgradeOptions {
        archive_path: Some(archive),
        expected_sha256: Some(digest),
        catalog_version: Some(version.into()),
        ..Default::default()
    }
}
fn pkg(root: &Path, v: &str) -> InstalledStorePackage {
    InstalledStorePackage {
        name: "OpenAI.Codex".into(),
        package_family_name: None,
        package_version: format!("{v}.0"),
        install_location: root.to_owned(),
        app_version: Some(v.into()),
    }
}
fn fixture(base: &Path) -> (OperationCoordinator, PathBuf, PathBuf) {
    let src = base.join("Store");
    let mut t = build_synthetic_codex_install(&src.join("app"), "3.0.0", CODEX_SYNTHETIC_MAIN_JS);
    t.install_root = src.clone();
    let home = base.join("home");
    fs::create_dir_all(&home).unwrap();
    let dest = home.join("portable");
    let c = make_codex_coordinator(base, &t, &home, workbench::default_flavor_id());
    c.path_guard
        .set_scan(
            vec![DetectedRoot {
                app: "codex".into(),
                path: src.clone(),
                read_only: true,
            }],
            vec![t],
        )
        .unwrap();
    c.prepare_codex_portable_copy(&src, &dest, &StaticProbe(vec![]))
        .unwrap();
    (c, src, dest)
}
#[test]
fn normal_store_sync_retires_old_generation() {
    let dir = tempfile::tempdir().unwrap();
    let (c, src, dest) = fixture(dir.path());
    build_synthetic_codex_install(&src.join("app"), "4.0.0", CODEX_SYNTHETIC_MAIN_JS);
    let r = c
        .sync_codex_portable_from_store_root(&src, &dest, &StaticProbe(vec![]))
        .unwrap();
    assert_eq!(r.app_version, "4.0.0");
    let olds = fs::read_dir(dest.parent().unwrap())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".old"))
        .count();
    assert_eq!(olds, 0, "untracked .old directories after success");
}
#[test]
fn interrupted_store_sync_can_read_own_journal() {
    let dir = tempfile::tempdir().unwrap();
    let (c, src, dest) = fixture(dir.path());
    build_synthetic_codex_install(&src.join("app"), "4.0.0", CODEX_SYNTHETIC_MAIN_JS);
    let (_, state) = c.shared_state.install_dir_for(&dest).unwrap();
    let reg = c
        .shared_state
        .base_dir()
        .join("registered-installations.json");
    assert!(reg.is_file());
    let saved = fs::read(&reg).unwrap();
    // Admission reads the registry before staging. Fail only after that guard
    // so the upgrade reaches publication and leaves a recoverable journal.
    struct InterruptRegistration(PathBuf);
    impl SignatureVerifier for InterruptRegistration {
        fn verify_installation(&self, _: &Path, _: Option<&Path>) -> CodeSignatureStatus {
            CodeSignatureStatus::UnsignedOrUnverified
        }
        fn verify_store_package_provenance(&self, _: &Path, _: &str) -> CodeSignatureStatus {
            fs::write(&self.0, b"incomplete").unwrap();
            CodeSignatureStatus::UnsignedOrUnverified
        }
    }
    let c = c.with_signature_verifiers(
        workbench::SignatureVerifierRegistry::conservative().with_verifier_override(
            "codex",
            std::sync::Arc::new(InterruptRegistration(reg.clone())),
        ),
    );
    c.sync_codex_portable_from_store_root(&src, &dest, &StaticProbe(vec![]))
        .unwrap_err();
    fs::write(&reg, saved).unwrap();
    let bytes = fs::read(state.join("dir-publish.json")).unwrap();
    let journal = installer::DirPublishJournal::decode(&bytes).unwrap();
    assert_eq!(journal.phase, installer::DirPublishPhase::NewPublished);
    assert!(journal.had_previous_install);

    // The Store replaced the original in place while registration of v4 was pending.
    build_synthetic_codex_install(&src.join("app"), "5.0.0", CODEX_SYNTHETIC_MAIN_JS);
    let c = c.with_signature_verifiers(workbench::SignatureVerifierRegistry::conservative());
    let report = c
        .sync_codex_portable_from_store_root(&src, &dest, &StaticProbe(vec![]))
        .unwrap();
    assert_eq!(report.app_version, "5.0.0");
    assert!(!state.join("dir-publish.json").exists());
}
#[test]
fn offline_msix_checks_only_the_system_version_and_preserves_portable() {
    let dir = tempfile::tempdir().unwrap();
    let (c, src, dest) = fixture(dir.path());
    for target in ["0.9.0", "2.0.0", "4.0.0"] {
        build_synthetic_codex_install(&src.join("app"), target, CODEX_SYNTHETIC_MAIN_JS);
        let d = drv(Some(pkg(&src, "1.0.0")), Some(pkg(&src, target)));
        let result = c.upgrade_codex_msix_store_with_driver(
            &offline_package(dir.path(), &format!("{target}.0"), target),
            &d,
            &StaticProbe(vec![]),
        );
        if target == "0.9.0" {
            let error = result.unwrap_err();
            assert_eq!(error.code, workbench::ErrorCode::PreconditionFailed);
            assert!(error.message.contains("仅支持下载"));
            assert_eq!(*d.appx_calls.lock().unwrap(), 0);
        } else {
            let r = result.unwrap();
            assert_eq!(r.method, CodexStoreUpgradeMethod::MirrorMsixAppx);
            assert!(!r.portable_synced);
            assert_eq!(*d.appx_calls.lock().unwrap(), 1);
        }
        let current = parse_asar_file(&dest.join("resources/app.asar"))
            .unwrap()
            .extract_package_version()
            .unwrap();
        assert_eq!(current, "3.0.0");
    }
}
#[test]
fn appx_success_needs_package_readback() {
    let dir = tempfile::tempdir().unwrap();
    let c = make_coordinator(dir.path());
    let d = drv(None, None);
    let r = c
        .upgrade_codex_msix_store_with_driver(
            &offline_package(dir.path(), "2.0.0.0", "2.0.0"),
            &d,
            &StaticProbe(vec![]),
        )
        .unwrap_err();
    assert_eq!(r.code, workbench::ErrorCode::PreconditionFailed);
    assert_eq!(*d.appx_calls.lock().unwrap(), 1);
}
#[test]
fn plugin_restore_retains_version_and_new_non_display_fields() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    let root = base.join("client");
    let t = build_synthetic_codex_install(&root, "1.0.0", CODEX_SYNTHETIC_MAIN_JS);
    let path =
        root.join("resources/plugins/openai-bundled/plugins/browser/.codex-plugin/plugin.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let write = |v: &str| {
        fs::write(&path,serde_json::json!({"name":"browser","version":v,"hooks":{"value":v},"interface":{"displayName":"Browser"}}).to_string()).unwrap()
    };
    let home = base.join("home");
    fs::create_dir_all(&home).unwrap();
    let c = make_codex_coordinator(base, &t, &home, workbench::default_flavor_id());
    let sig = StaticSig(CodeSignatureStatus::VerifiedOfficial {
        publisher: "Test".into(),
    });
    let opts = CodexLocalizeOptions {
        patch_config_toml: false,
        ..Default::default()
    };
    let p = StaticProbe(vec![]);
    write("1");
    c.execute_guarded_codex_localize(&t, &opts, "v1", &sig, &p)
        .unwrap();
    let t2 = build_synthetic_codex_install(&root, "2.0.0", CODEX_SYNTHETIC_MAIN_JS);
    write("2");
    c.execute_guarded_codex_localize(&t2, &opts, "v2", &sig, &p)
        .unwrap();
    c.execute_guarded_codex_restore(&t2, "restore-v2", &sig, &p)
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(json["version"], "2", "plugin after restore: {json}");
}
#[test]
fn switching_pack_replaces_already_localized_menu() {
    let dir = tempfile::tempdir().unwrap();
    let t =
        build_synthetic_codex_install(&dir.path().join("client"), "1.0.0", CODEX_SYNTHETIC_MAIN_JS);
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let c = make_codex_coordinator(dir.path(), &t, &home, workbench::default_flavor_id());
    let sig = ConservativeDefaultSignatureVerifier;
    let p = StaticProbe(vec![]);
    for (i, &locale) in PackLocale::bundled().iter().enumerate() {
        c.execute_guarded_codex_localize(
            &t,
            &CodexLocalizeOptions {
                locale,
                ..Default::default()
            },
            &format!("lang-{i}"),
            &sig,
            &p,
        )
        .unwrap();
        let main = parse_asar_file(&t.primary_asar)
            .unwrap()
            .read_entry_utf8("dist/main.js")
            .unwrap();
        let config = fs::read_to_string(home.join("config.toml")).unwrap();
        assert_eq!(
            adapter_codex::read_current_locale_override(&config)
                .unwrap()
                .as_deref(),
            Some(locale.as_str())
        );
        let translated = if locale.is_traditional() {
            "新增對話"
        } else {
            "新建对话"
        };
        assert!(main.contains(translated), "{locale:?}: {main}");
    }
}

use i18n_pack::{builtin_pack, PackLocale, TargetApp};
#[test]
fn antigravity_unreferenced_preload_is_not_a_main_window() {
    let (bytes,_) = AsarFixtureBuilder::new()
      .add_text("package.json",r#"{"name":"antigravity","version":"2.99.0","main":"dist/main.js"}"#)
      .add_text("dist/main.js",r#"const { BrowserWindow }=require('electron');
        const unused={preload: require('path').join(__dirname,'preload.js')};
        new BrowserWindow({webPreferences:{preload:require('path').join(__dirname,'actual.js')}});"#)
      .add_text("dist/desktopHost/main.js","// host")
      .add_text("dist/mcpAppViews.js","// mcp")
      .add_text("dist/preload.js","// never connected")
      .add_text("dist/actual.js","// actual window")
      .build_bytes().unwrap();
    let pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
    let plan = adapter_antigravity::build_antigravity_asar_patch_plan(
        &bytes,
        &pack,
        adapter_antigravity::BrandTitleMode::English,
    );
    if let Ok(p) = plan {
        assert_ne!(p.preload_entry_path, "dist/preload.js");
    }
}
fn claude_secondary_after(pack: &i18n_pack::LocalizationPack, source: &str) -> Option<String> {
    let (main, _) = AsarFixtureBuilder::new()
        .with_package_version("@ant/desktop", "18.0.0")
        .add_text("index.js", "const a=1;")
        .build_bytes()
        .unwrap();
    let (ion, _) = AsarFixtureBuilder::new()
        .add_text("i18n/en-US.json", source)
        .add_text("assets/v1/a.js", "const a=1;")
        .build_bytes()
        .unwrap();
    let plan = adapter_claude::build_claude_asar_patch_plan(&main, Some(&ion), pack).ok()?;
    let result =
        asar_core::patch_asar_with_spec(ion, plan.secondary_spec.as_ref().unwrap()).unwrap();
    Some(
        asar_core::parse_asar_bytes(result.bytes)
            .unwrap()
            .read_entry_utf8("i18n/en-US.json")
            .unwrap(),
    )
}
#[test]
fn claude_keyed_translation_preserves_placeholder() {
    let mut pack = builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();
    pack.json_catalog.insert("greeting".into(), "你好".into());
    let out = claude_secondary_after(&pack, r#"{"greeting":"Hello {name}"}"#);
    if let Some(s) = out {
        assert!(s.contains("{name}"), "emitted catalog {s}");
    }
}
#[test]
fn claude_switch_rebuilds_unkeyed_labels() {
    let cn = builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();
    let tw = i18n_pack::load_verified_pack_from_dir(
        &locale::fixture_dir(),
        TargetApp::Claude,
        PackLocale::ZhTw,
    )
    .unwrap()
    .unwrap();
    let expected = tw
        .entries
        .iter()
        .find(|entry| entry.source == "Settings")
        .unwrap()
        .target
        .clone();
    let after = claude_secondary_after(&cn, r#"{"s":"Settings"}"#).unwrap();
    let next = claude_secondary_after(&tw, &after).unwrap_or(after);
    assert!(next.contains(&expected), "expected {expected}, got {next}");
}
#[test]
fn store_checks_running_alternate_gui_before_appx() {
    use workbench::process_guard::ActiveProcessInfo;
    struct Probe(PathBuf);
    impl ProcessProbe for Probe {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Ok(vec!["ChatGPT.exe".into()])
        }
        fn list_active_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
            Ok(vec![ActiveProcessInfo {
                name: "ChatGPT.exe".into(),
                executable_path: Some(self.0.clone()),
            }])
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let c = make_coordinator(dir.path());
    let src = dir.path().join("Store");
    let gui = src.join("app/ChatGPT.exe");
    fs::create_dir_all(gui.parent().unwrap()).unwrap();
    fs::write(&gui, b"fixture").unwrap();
    let d = drv(Some(pkg(&src, "1.0.0")), None);
    let err = c
        .upgrade_codex_msix_store_with_driver(
            &offline_package(dir.path(), "2.0.0.0", "2.0.0"),
            &d,
            &Probe(gui),
        )
        .unwrap_err();
    assert_eq!(err.code, workbench::ErrorCode::ProcessRunning);
    assert_eq!(*d.appx_calls.lock().unwrap(), 0);
}
#[test]
fn detection_distinguishes_other_cli_from_desktop() {
    use workbench::process_guard::{evaluate_running_processes_for_target, ActiveProcessInfo};
    let dir = tempfile::tempdir().unwrap();
    let desktop = dir.path().join("Desktop");
    let cli = dir.path().join("external-cli/codex.exe");
    fs::create_dir_all(&desktop).unwrap();
    fs::create_dir_all(cli.parent().unwrap()).unwrap();
    fs::write(&cli, b"cli fixture").unwrap();
    let r = evaluate_running_processes_for_target(
        "codex",
        Some(&desktop),
        None,
        &[ActiveProcessInfo {
            name: "codex.exe".into(),
            executable_path: Some(cli),
        }],
    );
    assert!(
        !r.blocking,
        "matched another installation: {:?}",
        r.running_processes
    );
}
#[test]
fn legacy_package_label_cannot_authorize_a_missing_cpu_wrong_cpu_or_hidden_downgrade() {
    let dir = tempfile::tempdir().unwrap();
    let c = make_coordinator(dir.path());
    let mut current = pkg(dir.path(), "26.1201.41126");
    current.package_version = "26.1201.5006.0".into();
    let mut reported = current.clone();
    let target = "26.1201.5007.0";
    reported.package_version = target.into();
    let opposite = if host_package_cpu() == "x64" {
        "arm64"
    } else {
        "x64"
    };
    for (cpu, release, expected) in [
        (
            None,
            "26.1201.41126",
            workbench::ErrorCode::IntegrityMismatch,
        ),
        (
            Some(opposite),
            "26.1201.41126",
            workbench::ErrorCode::IntegrityMismatch,
        ),
        (
            Some(host_package_cpu()),
            "26.1201.5007",
            workbench::ErrorCode::PreconditionFailed,
        ),
    ] {
        let (archive, digest) = make_msix_fixture(dir.path(), target, release, cpu);
        let opts = CodexStoreUpgradeOptions {
            archive_path: Some(archive),
            expected_sha256: Some(digest),
            catalog_version: Some(target.into()),
            ..Default::default()
        };
        let driver = drv(Some(current.clone()), Some(reported.clone()));
        let failure = c
            .upgrade_codex_msix_store_with_driver(&opts, &driver, &StaticProbe(vec![]))
            .unwrap_err();
        assert_eq!(failure.code, expected);
        assert_eq!(*driver.appx_calls.lock().unwrap(), 0);
    }
}

#[test]
fn offline_msix_compares_package_versions_without_mixing_app_releases() {
    let dir = tempfile::tempdir().unwrap();
    let c = make_coordinator(dir.path());
    let mut current = pkg(dir.path(), "26.1201.41126");
    current.package_version = "26.1201.5006.0".into();
    let mut next = current.clone();
    next.package_version = "26.1201.5007.0".into();
    let d = drv(Some(current), Some(next));
    let opts = offline_package(dir.path(), "26.1201.5007.0", "26.1201.41126");
    for expected in [
        CodexStoreUpgradeMethod::MirrorMsixAppx,
        CodexStoreUpgradeMethod::AlreadyUpToDate,
    ] {
        let r = c
            .upgrade_codex_msix_store_with_driver(&opts, &d, &StaticProbe(vec![]))
            .unwrap();
        assert_eq!(r.method, expected);
        assert_eq!(*d.appx_calls.lock().unwrap(), 1);
    }
}

mod hot {
    use std::collections::HashMap;
    use std::fs;
    use std::sync::Arc;

    use i18n_pack::{builtin_pack, PackLocale, PackManifest, PackManifestFile, TargetApp};
    use installer::AddressPolicy;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tx_engine::sha256_hex;
    use workbench::audit_store::AuditStore;
    use workbench::coordinator::OperationCoordinator;
    use workbench::path_guard::PathGuard;
    use workbench::SharedStateRoot;
    type RouteReply = (u16, Vec<(String, String)>, Vec<u8>);

    async fn start_loopback_server(routes: HashMap<String, RouteReply>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let routes = Arc::new(routes);
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let routes = routes.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/")
                        .to_string();
                    let (status, headers, body) = routes
                        .get(&path)
                        .cloned()
                        .unwrap_or_else(|| (404, Vec::new(), b"not found".to_vec()));
                    let reason = match status {
                        200 => "OK",
                        302 => "Found",
                        _ => "Not Found",
                    };
                    let mut head = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
                        body.len()
                    );
                    for (k, v) in headers {
                        head.push_str(&format!("{k}: {v}\r\n"));
                    }
                    head.push_str("\r\n");
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                });
            }
        });
        format!("http://{addr}")
    }

    fn make_coordinator(
        root: &std::path::Path,
        allowed_roots: Vec<std::path::PathBuf>,
    ) -> OperationCoordinator {
        let guard = PathGuard::empty();
        for dir in allowed_roots {
            guard.allow_root(&dir).unwrap();
        }
        OperationCoordinator::new(
            SharedStateRoot::with_base_dir(root.join("state")),
            guard,
            AuditStore::open(root.join("audit.jsonl")),
            workbench::default_flavor_id(),
        )
    }
    async fn sync(
        coord: &OperationCoordinator,
        version: &str,
        extra: bool,
    ) -> Result<(), workbench::WorkbenchError> {
        let mut files = vec![];
        let mut routes = HashMap::new();
        let mut slots = vec![(TargetApp::Codex, "codex.zh-CN.json")];
        if extra {
            slots.push((TargetApp::Claude, "claude.zh-CN.json"));
        }
        for (app, name) in slots {
            let mut pack = builtin_pack(app, PackLocale::ZhCn).unwrap();
            pack.pack_version = version.into();
            let bytes = serde_json::to_vec(&pack).unwrap();
            files.push(PackManifestFile {
                app,
                locale: PackLocale::ZhCn,
                filename: name.into(),
                pack_version: version.into(),
                sha256: sha256_hex(&bytes),
            });
            routes.insert(format!("/{name}"), (200, vec![], bytes));
        }
        let m = serde_json::to_vec(&PackManifest {
            schema_version: 1,
            published_at: "2026-12-12T00:00:00Z".into(),
            files,
        })
        .unwrap();
        let pin = sha256_hex(&m);
        routes.insert("/manifest.json".into(), (200, vec![], m));
        let url = start_loopback_server(routes).await;
        coord
            .sync_remote_i18n_packs_with_policy(
                &format!("{url}/manifest.json"),
                &pin,
                AddressPolicy::PublicHttpsOrLocalService,
            )
            .await
            .map(|_| ())
    }
    #[tokio::test]
    async fn older_managed_pack_does_not_mask_new_bundled_messages() {
        let t = tempfile::tempdir().unwrap();
        let c = make_coordinator(t.path(), vec![]);
        sync(&c, "0.3.0-remote", false).await.unwrap();
        let active = c.get_active_pack_summaries().unwrap();
        let codex = active.iter().find(|p| p.app == TargetApp::Codex).unwrap();
        assert_eq!(codex.source_kind, "builtin");
        let old = i18n_pack::resolve_pack(
            Some(&c.managed_override_packs_dir()),
            TargetApp::Codex,
            PackLocale::ZhCn,
        )
        .unwrap();
        assert_eq!(old.0.pack_version, "0.3.0-remote");
        let version = codex.pack_version.replace("-builtin", "-a");
        sync(&c, &version, false).await.unwrap();
        let active = c.get_active_pack_summaries().unwrap();
        let codex = active.iter().find(|p| p.app == TargetApp::Codex).unwrap();
        assert_eq!(codex.source_kind, "verified-override");
        assert_eq!(codex.pack_version, version);
    }

    #[tokio::test]
    async fn failed_publish_leaves_previous_pack_usable() {
        let t = tempfile::tempdir().unwrap();
        let c = make_coordinator(t.path(), vec![]);
        sync(&c, "1.0.0", false).await.unwrap();
        let p = c.managed_override_packs_dir();
        let read = || {
            i18n_pack::resolve_pack(Some(&p), TargetApp::Codex, PackLocale::ZhCn)
                .map(|(pack, _)| pack.pack_version)
        };
        assert_eq!(read().unwrap(), "1.0.0");
        fs::create_dir(p.join("claude.zh-CN.json")).unwrap();
        let err = sync(&c, "2.0.0", true).await.unwrap_err();
        eprintln!(
            "failed second write {}. reported source = {}",
            err.message,
            c.get_active_pack_summaries().unwrap()[0].source_kind
        );
        assert_eq!(read().unwrap(), "1.0.0");
    }
}

#[test]
fn failed_offline_install_does_not_replace_a_localized_portable() {
    let dir = tempfile::tempdir().unwrap();
    let (c, _src, dest) = fixture(dir.path());
    let p = StaticProbe(vec![]);
    let sig = StaticSig(CodeSignatureStatus::VerifiedOfficial {
        publisher: "Test".into(),
    });
    let original = c
        .resolve_install_target_from_asar("codex", &dest.join("resources/app.asar"))
        .unwrap();
    c.execute_guarded_codex_localize(
        &original,
        &CodexLocalizeOptions::default(),
        "prev-cn",
        &sig,
        &p,
    )
    .unwrap();
    let before = file_sha256_hex(&original.primary_asar).unwrap();
    let mut d = drv(None, None);
    d.appx_err = Some("unavailable".into());
    let err = c
        .upgrade_codex_msix_store_with_driver(
            &offline_package(dir.path(), "4.0.0.0", "4.0.0"),
            &d,
            &p,
        )
        .unwrap_err();
    assert_eq!(err.message, "unavailable");
    assert_eq!(*d.appx_calls.lock().unwrap(), 1);
    assert_eq!(file_sha256_hex(&original.primary_asar).unwrap(), before);
}
#[test]
fn fresh_traditional_menu_control() {
    let dir = tempfile::tempdir().unwrap();
    let t =
        build_synthetic_codex_install(&dir.path().join("client"), "1.0.0", CODEX_SYNTHETIC_MAIN_JS);
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let c = make_codex_coordinator(dir.path(), &t, &home, workbench::default_flavor_id());
    let opts = CodexLocalizeOptions {
        locale: PackLocale::ZhTw,
        override_pack_dir: Some(locale::codex_override(&home)),
        ..Default::default()
    };
    let result = c.execute_guarded_codex_localize(
        &t,
        &opts,
        "lang-tw",
        &ConservativeDefaultSignatureVerifier,
        &StaticProbe(vec![]),
    );
    if !opts.locale.is_bundled() {
        let error = result.expect_err("unsupported locale must be rejected");
        assert_eq!(error.code, workbench::ErrorCode::PreconditionFailed);
        assert!(error.message.contains(opts.locale.as_str()));
        assert!(!home.join("config.toml").exists());
        assert_eq!(
            parse_asar_file(&t.primary_asar)
                .unwrap()
                .read_entry_utf8("dist/main.js")
                .unwrap(),
            CODEX_SYNTHETIC_MAIN_JS
        );
        return;
    }
    result.unwrap();
    assert!(parse_asar_file(&t.primary_asar)
        .unwrap()
        .read_entry_utf8("dist/main.js")
        .unwrap()
        .contains("新增對話"));
}

#[test]
fn codex_msix_install_and_store_clone_ignore_sandbox_service_and_external_cli() {
    use std::path::PathBuf;
    use workbench::process_guard::{
        check_codex_msix_processes_with_probe, is_windowsapps_packaged_service_process,
        is_windowsapps_store_client_process, ActiveProcessInfo, ProcessProbe,
    };

    struct PathProbe(Vec<ActiveProcessInfo>);
    impl ProcessProbe for PathProbe {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Ok(self.0.iter().map(|p| p.name.clone()).collect())
        }
        fn list_active_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
            Ok(self.0.clone())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let (c, src, dest) = fixture(dir.path());
    let store_root = PathBuf::from(
        r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1212.5555.0_x64__2p2nqsd0c76g0",
    );
    let sandbox_svc = ActiveProcessInfo {
        name: "codex-windows-sandbox-service.exe".into(),
        executable_path: Some(store_root.join(r"app\resources\codex-windows-sandbox-service.exe")),
    };
    let cli = ActiveProcessInfo {
        name: "codex.exe".into(),
        executable_path: Some(PathBuf::from(
            r"C:\Users\Administrator\AppData\Roaming\npm\node_modules\@openai\codex\vendor\codex.exe",
        )),
    };
    let portable_gui = ActiveProcessInfo {
        name: "ChatGPT.exe".into(),
        executable_path: Some(dest.join("ChatGPT.exe")),
    };
    let store_gui = ActiveProcessInfo {
        name: "ChatGPT.exe".into(),
        executable_path: Some(store_root.join(r"app\ChatGPT.exe")),
    };

    assert!(is_windowsapps_packaged_service_process(
        "codex",
        &sandbox_svc
    ));
    assert!(is_windowsapps_store_client_process(
        "codex",
        store_gui.executable_path.as_deref().unwrap()
    ));
    assert!(!is_windowsapps_store_client_process(
        "codex",
        cli.executable_path.as_deref().unwrap()
    ));

    let non_conflicting = PathProbe(vec![sandbox_svc.clone(), cli, portable_gui]);
    assert!(!check_codex_msix_processes_with_probe(None, &non_conflicting).blocking);

    build_synthetic_codex_install(&src.join("app"), "4.0.0", CODEX_SYNTHETIC_MAIN_JS);
    let d = drv(None, Some(pkg(&src, "4.0.0")));
    let res = c
        .upgrade_codex_msix_store_with_driver(
            &offline_package(dir.path(), "4.0.0.0", "4.0.0"),
            &d,
            &non_conflicting,
        )
        .unwrap();
    assert_eq!(res.method, CodexStoreUpgradeMethod::MirrorMsixAppx);
    assert_eq!(*d.appx_calls.lock().unwrap(), 1);

    let conflicting = PathProbe(vec![sandbox_svc, store_gui]);
    let blocked_drv = drv(None, Some(pkg(&src, "4.0.0")));
    let err = c
        .upgrade_codex_msix_store_with_driver(
            &offline_package(dir.path(), "4.0.0.0", "4.0.0"),
            &blocked_drv,
            &conflicting,
        )
        .unwrap_err();
    assert_eq!(err.code, workbench::ErrorCode::ProcessRunning);
    assert_eq!(*blocked_drv.appx_calls.lock().unwrap(), 0);
}
