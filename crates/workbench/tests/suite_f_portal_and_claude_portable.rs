//! End-to-end integration tests for:
//! 1. Antigravity App pure-ASAR in-process portal + localization coexistence + byte-exact restore
//! 2. Antigravity App non-secret native gateway route state persistence
//! 3. Claude Code official zero-patch `statusLine` install, conflict protection, and removal
//! 4. Claude Desktop Windows Store MSIX portable clone + dual-ASAR registration + localization/restore
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs;
use std::path::Path;

use asar_core::fixture::{build_synthetic_electron_exe, AsarFixtureBuilder};
use electron_state::{CodeSignatureStatus, SignatureVerifier};
use tempfile::tempdir;
use workbench::audit_store::AuditStore;
use workbench::coordinator::{
    AntigravityLocalizeOptions, ClaudeLocalizeOptions, OperationCoordinator,
};
use workbench::path_guard::PathGuard;
use workbench::process_guard::ProcessProbe;
use workbench::{
    AntigravityGatewayRoute, AntigravityGatewayWireProtocol, BrandTitleMode, InstallTargetFiles,
    PackLocale, SharedStateRoot, CCA_STATUSLINE_MARKER,
};

struct NoProcesses;
impl ProcessProbe for NoProcesses {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}

struct VerifiedStoreMock;
impl SignatureVerifier for VerifiedStoreMock {
    fn verify_installation(
        &self,
        _install_root: &Path,
        _exe_path: Option<&Path>,
    ) -> CodeSignatureStatus {
        CodeSignatureStatus::VerifiedOfficial {
            publisher: "CN=Anthropic, PBC".into(),
        }
    }

    fn verify_store_package_provenance(
        &self,
        _package_root: &Path,
        expected_package_name: &str,
    ) -> CodeSignatureStatus {
        if expected_package_name == "Claude" {
            CodeSignatureStatus::VerifiedOfficial {
                publisher: "CN=Anthropic, PBC".into(),
            }
        } else {
            CodeSignatureStatus::UnsignedOrUnverified
        }
    }
}

fn mock_antigravity_238_asar() -> Vec<u8> {
    let mut builder = AsarFixtureBuilder::new();
    builder
        .add_text("package.json", r#"{"main":"dist/main.js"}"#)
        .add_text(
            "dist/preload.js",
            "const electron_1 = require('electron');\nelectron_1.contextBridge.exposeInMainWorld('electronNative', {});\n",
        )
        .add_text(
            "dist/languageServer.js",
            "async function startLanguageServer() {\n    const env = { ...process.env, ...loginShellEnv };\n}\nasync function startAndMonitorLanguageServer(port, csrf, options = {}) {\n    return startLanguageServer();\n}\nasync function killLanguageServer() {}\n",
        )
        .add_text(
            "dist/main.js",
            "const electron = require('electron');\nconst path = require('path');\nconst tray_1 = require('./tray');\nconst languageServer_1 = require('./languageServer');\nnew electron.BrowserWindow({ webPreferences: { preload: path.join(__dirname, 'preload.js') } });\n    (0, updater_1.initAutoUpdater)(HEADLESS, settingsService);\n    hasStartedMainApplication = true;\n",
        )
        .add_text(
            "dist/tray.js",
            "exports.insertTrayMenuItem = insertTrayMenuItem;\nfunction insertTrayMenuItem() {}\n",
        );
    builder.build_bytes().unwrap().0
}

#[test]
fn antigravity_in_process_portal_coexists_with_localization_and_restores_cleanly() {
    let tmp = tempdir().unwrap();
    let app_root = tmp.path().join("Antigravity");
    let resources = app_root.join("resources");
    fs::create_dir_all(&resources).unwrap();
    let asar_path = resources.join("app.asar");
    let original_bytes = mock_antigravity_238_asar();
    fs::write(&asar_path, &original_bytes).unwrap();
    let exe_path = app_root.join("Antigravity.exe");
    fs::write(&exe_path, b"ORIGINAL_ANTIGRAVITY_EXE_BYTES").unwrap();

    let guard = PathGuard::empty();
    guard.allow_root(&app_root).unwrap();
    guard
        .register_writable_installation(InstallTargetFiles {
            app: "antigravity".into(),
            install_root: app_root.clone(),
            primary_asar: asar_path.clone(),
            secondary_asar: None,
            exe_path: None,
            explicit_app_version: Some("2.38.0".into()),
        })
        .unwrap();

    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(tmp.path().join("state")),
        guard,
        AuditStore::open(tmp.path().join("audit.jsonl")),
        "locked-test",
    );

    // 1. Save gateway route state (OpenAI) -> never persists API keys
    let route_file = coordinator
        .save_antigravity_gateway_route_state(
            Some(&AntigravityGatewayRoute {
                base_url: "https://gateway.example.com".into(),
                wire_protocol: AntigravityGatewayWireProtocol::OpenAi,
                models: vec!["gpt-5".into()],
                tier_pro: Some("gpt-5".into()),
                tier_flash: None,
                tier_flash_lite: None,
            }),
            "DemoGW",
            "vault:ag-gw-key",
        )
        .unwrap();
    let saved_json = fs::read_to_string(&route_file).unwrap();
    assert!(saved_json.contains("\"slot\": \"provider\""));
    assert!(saved_json.contains("https://gateway.example.com/v1"));
    assert!(saved_json.contains("vault:ag-gw-key"));

    // 2. Install in-process portal -> idempotent re-install -> exe untouched
    let apply1 = coordinator
        .apply_antigravity_in_process_portal(
            &asar_path,
            "Demo Portal",
            Some("https://gateway.example.com/v1/usage".into()),
            Some("https://portal.example.com".into()),
            true,
            &NoProcesses,
        )
        .unwrap();
    assert!(!apply1.already_up_to_date);
    assert_eq!(
        fs::read(&exe_path).unwrap(),
        b"ORIGINAL_ANTIGRAVITY_EXE_BYTES"
    );

    let apply2 = coordinator
        .apply_antigravity_in_process_portal(
            &asar_path,
            "Demo Portal",
            Some("https://gateway.example.com/v1/usage".into()),
            Some("https://portal.example.com".into()),
            true,
            &NoProcesses,
        )
        .unwrap();
    assert!(apply2.already_up_to_date);

    // 3. Remove portal when no localization installed -> restores exact original bytes!
    let rem = coordinator
        .remove_antigravity_in_process_portal(&asar_path, &NoProcesses)
        .unwrap();
    assert!(!rem.preserved_localization);
    assert!(!rem.already_clean);
    assert_eq!(fs::read(&asar_path).unwrap(), original_bytes);

    // 4. Localize first, THEN install portal, THEN remove portal -> localization preserved!
    let target = coordinator
        .resolve_install_target_from_asar("antigravity", &asar_path)
        .unwrap();
    let loc_opts = AntigravityLocalizeOptions {
        locale: PackLocale::ZhCn,
        brand_title_mode: BrandTitleMode::English,
        override_pack_dir: None,
        clear_caches: false,
        cache_data_roots: Some(vec![]),
    };
    let verifier = coordinator.signature_verifier_for("antigravity");
    coordinator
        .execute_guarded_antigravity_localize(
            &target,
            &loc_opts,
            "tx-ag-loc-1",
            verifier.as_ref(),
            &NoProcesses,
        )
        .unwrap();

    coordinator
        .apply_antigravity_in_process_portal(
            &asar_path,
            "Demo Portal",
            None,
            None,
            true,
            &NoProcesses,
        )
        .unwrap();
    let (has_portal, has_i18n) =
        adapter_antigravity::inspect_antigravity_portal_state(&asar_path).unwrap();
    assert!(has_portal && has_i18n);

    let rem_keep = coordinator
        .remove_antigravity_in_process_portal(&asar_path, &NoProcesses)
        .unwrap();
    assert!(rem_keep.preserved_localization);
    let parsed_after = asar_core::open_header(&asar_path).unwrap();
    let preload_after = parsed_after.read_entry_utf8("dist/preload.js").unwrap();
    assert!(preload_after.contains(adapter_antigravity::CCA_I18N_BEGIN));
    assert!(!preload_after.contains(adapter_antigravity::CCA_AG_PORTAL_BEGIN));
}

#[test]
fn claude_code_statusline_roundtrip_and_conflict_guard() {
    let tmp = tempdir().unwrap();
    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(tmp.path().join("state")),
        PathGuard::empty(),
        AuditStore::open(tmp.path().join("audit.jsonl")),
        "community",
    );
    let settings = tmp.path().join(".claude").join("settings.json");
    let cmd = format!("\"C:/Apps/cca.exe\" {CCA_STATUSLINE_MARKER}");

    let r1 = coordinator
        .apply_claude_code_statusline_at(&settings, &cmd)
        .unwrap();
    assert!(!r1.already_up_to_date);

    let r2 = coordinator
        .apply_claude_code_statusline_at(&settings, &cmd)
        .unwrap();
    assert!(r2.already_up_to_date);

    let rm = coordinator
        .remove_claude_code_statusline_at(&settings)
        .unwrap();
    assert!(rm.removed);

    // User installs custom statusLine -> CCA refuses to overwrite or remove
    fs::write(
        &settings,
        r#"{"statusLine":{"type":"command","command":"npx -y ccstatusline"}}"#,
    )
    .unwrap();
    assert!(coordinator
        .apply_claude_code_statusline_at(&settings, &cmd)
        .is_err());
    let rm_custom = coordinator
        .remove_claude_code_statusline_at(&settings)
        .unwrap();
    assert!(!rm_custom.removed);
}

#[test]
fn claude_store_msix_portable_clone_registers_dual_asar_and_localizes() {
    let tmp = tempdir().unwrap();
    let store_src = tmp.path().join("Claude_18.35363.2.0_x64__pzs8sxrjxfjjc");
    let src_res = store_src.join("app").join("resources");
    fs::create_dir_all(&src_res).unwrap();
    fs::write(
        store_src.join("AppxManifest.xml"),
        r#"<?xml version="1.0"?><Package><Identity Name="Claude" Publisher="CN=Anthropic, PBC" Version="18.35363.2.0" /></Package>"#,
    )
    .unwrap();

    let mut app_builder = AsarFixtureBuilder::new();
    app_builder
        .with_package_version("claude", "18.35363.2")
        .add_text(
            "dist/main.js",
            r#"const menu = [{ label: "Quit Claude" }, { label: "Check for Updates..." }];"#,
        );
    let (app_asar_bytes, app_header_sha) = app_builder.build_bytes().unwrap();
    fs::write(src_res.join("app.asar"), &app_asar_bytes).unwrap();

    let mut ion_builder = AsarFixtureBuilder::new();
    ion_builder.add_text(
        "assets/renderer.js",
        r#"const ui = [{ title: "New Conversation" }, { label: "API Settings" }];"#,
    );
    let (ion_asar_bytes, ion_header_sha) = ion_builder.build_bytes().unwrap();
    fs::write(src_res.join("ion-dist.asar"), &ion_asar_bytes).unwrap();

    let fake_exe = build_synthetic_electron_exe(&[
        ("app.asar", &app_header_sha),
        ("ion-dist.asar", &ion_header_sha),
    ]);
    fs::write(store_src.join("app").join("Claude.exe"), &fake_exe).unwrap();

    let dest_portable = tmp.path().join("claude-portable");
    let guard = PathGuard::empty();
    guard.allow_root(tmp.path()).unwrap();

    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(tmp.path().join("state")),
        guard,
        AuditStore::open(tmp.path().join("audit.jsonl")),
        "community",
    )
    .with_signature_verifiers(
        workbench::SignatureVerifierRegistry::conservative()
            .with_verifier_override("claude", std::sync::Arc::new(VerifiedStoreMock)),
    );

    let report = coordinator
        .prepare_claude_portable_copy(&store_src, Some(&dest_portable), &NoProcesses)
        .unwrap();
    assert_eq!(report.app_version, "18.35363.2.0");
    assert!(report.store_provenance_verified);
    assert!(report.secondary_asar_path.is_some());
    assert!(report.secondary_asar_sha256.is_some());

    // Persisted registry preserves secondary_asar
    let entries = coordinator
        .load_registered_portable_installations_checked()
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].app, "claude");
    assert!(entries[0].secondary_asar.is_some());

    // Localize cloned portable Claude copy (dual-ASAR + PE hash sync) -> restore byte-exact!
    let cloned_asar = Path::new(&report.primary_asar_path);
    let cloned_target = coordinator
        .resolve_install_target_from_asar("claude", cloned_asar)
        .unwrap();
    assert!(cloned_target.secondary_asar.is_some());

    let verifier = coordinator.signature_verifier_for("claude");
    let loc = coordinator
        .execute_guarded_claude_localize(
            &cloned_target,
            &ClaudeLocalizeOptions {
                locale: PackLocale::ZhCn,
                override_pack_dir: None,
            },
            "tx-claude-port-loc",
            verifier.as_ref(),
            &NoProcesses,
        )
        .unwrap();
    assert!(loc.total_stats.replaced_count > 0);

    coordinator
        .execute_guarded_claude_restore(
            &cloned_target,
            "tx-claude-port-rst",
            verifier.as_ref(),
            &NoProcesses,
        )
        .unwrap();
    assert_eq!(fs::read(cloned_asar).unwrap(), app_asar_bytes);
    assert_eq!(
        fs::read(report.secondary_asar_path.unwrap()).unwrap(),
        ion_asar_bytes
    );
    assert_eq!(fs::read(&report.exe_path).unwrap(), fake_exe);
}

#[test]
fn claude_in_process_portal_installs_syncs_pe_coexists_with_localization_and_restores_cleanly() {
    let tmp = tempdir().unwrap();
    let store_src = tmp.path().join("Claude_18.35363.2.0_x64__pzs8sxrjxfjjc");
    let src_res = store_src.join("app").join("resources");
    fs::create_dir_all(&src_res).unwrap();
    fs::write(
        store_src.join("AppxManifest.xml"),
        r#"<?xml version="1.0"?><Package><Identity Name="Claude" Publisher="CN=Anthropic, PBC" Version="18.35363.2.0" /></Package>"#,
    )
    .unwrap();

    let mut app_builder = AsarFixtureBuilder::new();
    app_builder
        .with_package_version("claude", "18.35363.2")
        .add_text(
            ".vite/build/launcher.js",
            "\"use strict\";require(\"./index.pre.js\");\n",
        )
        .add_text(
            ".vite/build/mainView.js",
            "const c=require('electron');c.contextBridge.exposeInMainWorld('electronIntl',{});",
        )
        .add_text(
            ".vite/build/index.chunk-ABCD1234.js",
            r#"function tray(){let a={defaultMessage:"Reset Window Position"};let b={defaultMessage:"Exit"};return u.Menu.buildFromTemplate([a,b])}function setM(m){u.Menu.setApplicationMenu(m)}async function sw(){await zT("1p",{skipWindowBoundsReset:!0})}const menu=[{label:"Quit Claude"}];"#,
        );
    let (app_asar_bytes, app_header_sha) = app_builder.build_bytes().unwrap();
    fs::write(src_res.join("app.asar"), &app_asar_bytes).unwrap();

    let mut ion_builder = AsarFixtureBuilder::new();
    ion_builder.add_text(
        "assets/renderer.js",
        r#"const ui = [{ title: "New Conversation" }, { label: "API Settings" }];"#,
    );
    let (ion_asar_bytes, ion_header_sha) = ion_builder.build_bytes().unwrap();
    fs::write(src_res.join("ion-dist.asar"), &ion_asar_bytes).unwrap();

    let fake_exe = build_synthetic_electron_exe(&[
        ("app.asar", &app_header_sha),
        ("ion-dist.asar", &ion_header_sha),
    ]);
    fs::write(store_src.join("app").join("Claude.exe"), &fake_exe).unwrap();

    let dest_portable = tmp.path().join("claude-portable-portal");
    let guard = PathGuard::empty();
    guard.allow_root(tmp.path()).unwrap();

    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(tmp.path().join("state")),
        guard,
        AuditStore::open(tmp.path().join("audit.jsonl")),
        "locked-test",
    )
    .with_signature_verifiers(
        workbench::SignatureVerifierRegistry::conservative()
            .with_verifier_override("claude", std::sync::Arc::new(VerifiedStoreMock)),
    );

    let report = coordinator
        .prepare_claude_portable_copy(&store_src, Some(&dest_portable), &NoProcesses)
        .unwrap();
    let cloned_asar = Path::new(&report.primary_asar_path);
    let cloned_exe = Path::new(&report.exe_path);

    // 1. Standalone portal install -> PE hash synced, ion-dist hash untouched, idempotent on 2nd call
    let apply1 = coordinator
        .apply_claude_in_process_portal(
            cloned_asar,
            "Demo Claude",
            Some("https://portal.example.com".into()),
            true,
            &NoProcesses,
        )
        .unwrap();
    assert!(!apply1.already_up_to_date);
    assert_eq!(
        apply1.main_process_chunk,
        ".vite/build/index.chunk-ABCD1234.js"
    );
    let patched_header = asar_core::open_header(cloned_asar).unwrap().header_sha256();
    assert_eq!(
        asar_core::integrity::read_embedded_asar_hash_file(cloned_exe, "app.asar").unwrap(),
        patched_header
    );
    assert_eq!(
        asar_core::integrity::read_embedded_asar_hash_file(cloned_exe, "ion-dist.asar").unwrap(),
        ion_header_sha
    );

    let apply2 = coordinator
        .apply_claude_in_process_portal(
            cloned_asar,
            "Demo Claude",
            Some("https://portal.example.com".into()),
            true,
            &NoProcesses,
        )
        .unwrap();
    assert!(apply2.already_up_to_date);

    // 2. Remove without localization -> restores byte-exact original app.asar & Claude.exe!
    let rm1 = coordinator
        .remove_claude_in_process_portal(cloned_asar, &NoProcesses)
        .unwrap();
    assert!(!rm1.preserved_localization);
    assert!(!rm1.already_clean);
    assert_eq!(fs::read(cloned_asar).unwrap(), app_asar_bytes);
    assert_eq!(fs::read(cloned_exe).unwrap(), fake_exe);

    // 3. Localize first, THEN install portal, THEN remove portal -> preserves localization + syncs PE!
    let target = coordinator
        .resolve_install_target_from_asar("claude", cloned_asar)
        .unwrap();
    let verifier = coordinator.signature_verifier_for("claude");
    coordinator
        .execute_guarded_claude_localize(
            &target,
            &ClaudeLocalizeOptions {
                locale: PackLocale::ZhCn,
                override_pack_dir: None,
            },
            "tx-claude-portal-loc",
            verifier.as_ref(),
            &NoProcesses,
        )
        .unwrap();
    let localized_ion_bytes = fs::read(report.secondary_asar_path.as_ref().unwrap()).unwrap();
    assert_ne!(localized_ion_bytes, ion_asar_bytes);

    coordinator
        .apply_claude_in_process_portal(cloned_asar, "Demo Claude", None, true, &NoProcesses)
        .unwrap();
    assert!(adapter_claude::inspect_claude_portal_installed(cloned_asar).unwrap());

    let rm_keep = coordinator
        .remove_claude_in_process_portal(cloned_asar, &NoProcesses)
        .unwrap();
    assert!(rm_keep.preserved_localization);
    assert!(!adapter_claude::inspect_claude_portal_installed(cloned_asar).unwrap());
    assert_eq!(
        fs::read(report.secondary_asar_path.as_ref().unwrap()).unwrap(),
        localized_ion_bytes
    );
    let stripped_header = asar_core::open_header(cloned_asar).unwrap().header_sha256();
    assert_eq!(
        asar_core::integrity::read_embedded_asar_hash_file(cloned_exe, "app.asar").unwrap(),
        stripped_header
    );
}
