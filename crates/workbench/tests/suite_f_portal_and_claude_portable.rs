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
#[cfg(windows)]
use workbench::coordinator::AntigravityLocalizeOptions;
#[cfg(not(target_os = "macos"))]
use workbench::coordinator::ClaudeLocalizeOptions;
use workbench::coordinator::OperationCoordinator;
use workbench::path_guard::PathGuard;
use workbench::process_guard::ProcessProbe;
#[cfg(windows)]
use workbench::BrandTitleMode;
#[cfg(not(windows))]
use workbench::ErrorCode;
#[cfg(not(target_os = "macos"))]
use workbench::PackLocale;
use workbench::{
    AntigravityGatewayRoute, AntigravityGatewayWireProtocol, InstallTargetFiles, SharedStateRoot,
    CCA_STATUSLINE_MARKER,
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

#[path = "support/antigravity_fixture.rs"]
mod antigravity_fixture;

fn antigravity_config(
    coordinator: &OperationCoordinator,
    brand: &str,
    balance: Option<&str>,
    website: Option<&str>,
) -> workbench::AntigravityPortalConfig {
    serde_json::from_value(serde_json::json!({
        "brandName":brand,
        "routeStatePath":coordinator.antigravity_portal_route_state_path(),
        "balanceEndpointUrl":balance,
        "websiteUrl":website,
        "allowRouteSwitch":true,
    }))
    .unwrap()
}

#[test]
fn antigravity_in_process_portal_coexists_with_localization_and_restores_cleanly() {
    let tmp = tempdir().unwrap();
    let app_root = tmp.path().join("Antigravity");
    let resources = app_root.join("resources");
    fs::create_dir_all(&resources).unwrap();
    let asar_path = resources.join("app.asar");
    let original_bytes = antigravity_fixture::antigravity_asar("2.38.0");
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
    )
    .with_antigravity_route_mirror(true);

    // 1. Save gateway route state (OpenAI) -> never persists API keys
    let route_file = coordinator.save_antigravity_gateway_route_state(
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
    );
    if cfg!(windows) {
        let saved_json = fs::read_to_string(route_file.unwrap()).unwrap();
        assert!(saved_json.contains("\"slot\": \"provider\""));
        assert!(saved_json.contains("https://gateway.example.com/v1"));
        assert!(saved_json.contains("vault:ag-gw-key"));
    } else {
        assert!(route_file.is_err());
        assert!(!coordinator.antigravity_portal_route_state_path().exists());
    }

    // 2. Platform gate: in-process portal is Windows-only; non-Windows must refuse cleanly.
    #[cfg(not(windows))]
    {
        let err_apply = coordinator
            .apply_antigravity_portal_config(
                &asar_path,
                antigravity_config(
                    &coordinator,
                    "Demo Portal",
                    Some("https://gateway.example.com/v1/usage"),
                    Some("https://portal.example.com"),
                ),
                &NoProcesses,
            )
            .expect_err("non-Windows must reject Antigravity in-process portal");
        assert_eq!(err_apply.code, ErrorCode::PreconditionFailed);

        let err_rm = coordinator
            .remove_antigravity_in_process_portal(&asar_path, &NoProcesses)
            .expect_err("non-Windows must reject Antigravity in-process portal removal");
        assert_eq!(err_rm.code, ErrorCode::PreconditionFailed);

        assert_eq!(fs::read(&asar_path).unwrap(), original_bytes);
        assert_eq!(
            fs::read(&exe_path).unwrap(),
            b"ORIGINAL_ANTIGRAVITY_EXE_BYTES"
        );
    }

    // 2. Install in-process portal -> idempotent re-install -> exe untouched (Windows)
    #[cfg(windows)]
    {
        let apply1 = coordinator
            .apply_antigravity_portal_config(
                &asar_path,
                antigravity_config(
                    &coordinator,
                    "Demo Portal",
                    Some("https://gateway.example.com/v1/usage"),
                    Some("https://portal.example.com"),
                ),
                &NoProcesses,
            )
            .unwrap();
        assert!(!apply1.already_up_to_date);
        assert_eq!(
            fs::read(&exe_path).unwrap(),
            b"ORIGINAL_ANTIGRAVITY_EXE_BYTES"
        );

        let apply2 = coordinator
            .apply_antigravity_portal_config(
                &asar_path,
                antigravity_config(
                    &coordinator,
                    "Demo Portal",
                    Some("https://gateway.example.com/v1/usage"),
                    Some("https://portal.example.com"),
                ),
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
            .apply_antigravity_portal_config(
                &asar_path,
                antigravity_config(&coordinator, "Demo Portal", None, None),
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
}

#[test]
fn claude_code_statusline_roundtrip_and_conflict_guard() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(root.join("state")),
        PathGuard::empty(),
        AuditStore::open(root.join("audit.jsonl")),
        workbench::default_flavor_id(),
    );
    let settings = root.join(".claude").join("settings.json");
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
        workbench::default_flavor_id(),
    )
    .with_signature_verifiers(
        workbench::SignatureVerifierRegistry::conservative()
            .with_verifier_override("claude", std::sync::Arc::new(VerifiedStoreMock)),
    );

    #[cfg(target_os = "macos")]
    {
        let err = coordinator
            .prepare_claude_portable_copy(&store_src, Some(&dest_portable), &NoProcesses)
            .expect_err("macOS must refuse Claude MSIX portable clone to protect Cowork VM");
        assert_eq!(err.code, ErrorCode::PreconditionFailed);
        assert!(err.message.contains("Cowork"), "unexpected error: {err}");
        assert!(!dest_portable.exists());
    }

    #[cfg(not(target_os = "macos"))]
    {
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
}

fn claude_portal_fixture(base: &Path) -> (OperationCoordinator, std::path::PathBuf) {
    let store_src = base.join("Claude_18.35363.2.0_x64__pzs8sxrjxfjjc");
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

    let guard = PathGuard::empty();
    guard.allow_root(base).unwrap();

    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("state")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "locked-test",
    )
    .with_signature_verifiers(
        workbench::SignatureVerifierRegistry::conservative()
            .with_verifier_override("claude", std::sync::Arc::new(VerifiedStoreMock)),
    );
    (coordinator, store_src)
}

#[cfg(windows)]
#[test]
fn claude_localization_queues_behind_portal_install_and_preserves_both() {
    use std::sync::{mpsc, Mutex};
    use std::time::Duration;
    use workbench::OperationPhase;

    let tmp = tempdir().unwrap();
    let (coordinator, store_src) = claude_portal_fixture(tmp.path());
    let report = coordinator
        .prepare_claude_portable_copy(&store_src, Some(&tmp.path().join("portable")), &NoProcesses)
        .unwrap();
    let asar = Path::new(&report.primary_asar_path);
    let target = coordinator
        .resolve_install_target_from_asar("claude", asar)
        .unwrap();
    let ion = target.secondary_asar.as_ref().unwrap();
    let original_ion = fs::read(ion).unwrap();

    // Pause inside the real commit gate with the install lock held. Never rely on
    // timing the two worker threads against each other.
    const TIMEOUT: Duration = Duration::from_secs(10);
    let (send, events) = mpsc::channel();
    let (resume, wait) = mpsc::channel();
    let wait = Mutex::new(wait);
    coordinator
        .operation_tracker
        .set_progress_observer(move |op| {
            if op.operation_kind == "claude-claude-portal-install"
                && op.phase == OperationPhase::Committing
            {
                send.send(op).unwrap();
                wait.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            } else if op.operation_kind == "claude-localize" {
                send.send(op).unwrap();
            }
        });
    std::thread::scope(|scope| {
        let portal = scope.spawn(|| {
            coordinator.apply_claude_in_process_portal(
                asar,
                "Demo Claude",
                None,
                true,
                &NoProcesses,
            )
        });
        assert_eq!(
            events.recv_timeout(TIMEOUT).unwrap().phase,
            OperationPhase::Committing
        );
        let localization = scope.spawn(|| {
            coordinator.execute_guarded_claude_localize(
                &target,
                &ClaudeLocalizeOptions::default(),
                "tx-claude-queued",
                &VerifiedStoreMock,
                &NoProcesses,
            )
        });
        let queued = events.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(queued.phase, OperationPhase::Queued);
        assert!(queued.cancellable);
        assert_eq!(
            coordinator.operation_snapshot().phase,
            OperationPhase::Committing
        );
        resume.send(()).unwrap();
        let started = events.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(started.operation_id, queued.operation_id);
        assert_eq!(started.phase, OperationPhase::Preparing);
        portal.join().unwrap().unwrap();
        localization.join().unwrap().unwrap();
    });
    assert!(!coordinator.operation_snapshot().busy);
    assert!(adapter_claude::inspect_claude_portal_installed(asar).unwrap());
    assert_ne!(fs::read(ion).unwrap(), original_ion);
}

#[test]
fn claude_in_process_portal_installs_syncs_pe_coexists_with_localization_and_restores_cleanly() {
    let tmp = tempdir().unwrap();
    let (coordinator, store_src) = claude_portal_fixture(tmp.path());
    let dest_portable = tmp.path().join("claude-portable-portal");
    let src_res = store_src.join("app").join("resources");
    #[cfg(not(target_os = "macos"))]
    let app_asar_bytes = fs::read(src_res.join("app.asar")).unwrap();
    #[cfg(not(target_os = "macos"))]
    let fake_exe = fs::read(store_src.join("app").join("Claude.exe")).unwrap();
    #[cfg(windows)]
    let ion_asar_bytes = fs::read(src_res.join("ion-dist.asar")).unwrap();
    #[cfg(windows)]
    let ion_header_sha = asar_core::open_header(&src_res.join("ion-dist.asar"))
        .unwrap()
        .header_sha256();

    #[cfg(target_os = "macos")]
    {
        let err_clone = coordinator
            .prepare_claude_portable_copy(&store_src, Some(&dest_portable), &NoProcesses)
            .expect_err("macOS must refuse Claude MSIX portable clone");
        assert_eq!(err_clone.code, ErrorCode::PreconditionFailed);

        let err_apply = coordinator
            .apply_claude_in_process_portal(
                &src_res.join("app.asar"),
                "Demo Claude",
                Some("https://portal.example.com".into()),
                true,
                &NoProcesses,
            )
            .expect_err("macOS must refuse Claude in-process portal");
        assert_eq!(err_apply.code, ErrorCode::PreconditionFailed);

        let err_rm = coordinator
            .remove_claude_in_process_portal(&src_res.join("app.asar"), &NoProcesses)
            .expect_err("macOS must refuse Claude in-process portal removal");
        assert_eq!(err_rm.code, ErrorCode::PreconditionFailed);
    }

    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let report = coordinator
            .prepare_claude_portable_copy(&store_src, Some(&dest_portable), &NoProcesses)
            .unwrap();
        let cloned_asar = Path::new(&report.primary_asar_path);
        let cloned_exe = Path::new(&report.exe_path);

        let err_apply = coordinator
            .apply_claude_in_process_portal(
                cloned_asar,
                "Demo Claude",
                Some("https://portal.example.com".into()),
                true,
                &NoProcesses,
            )
            .expect_err("non-Windows must refuse Claude in-process portal");
        assert_eq!(err_apply.code, ErrorCode::PreconditionFailed);

        let err_rm = coordinator
            .remove_claude_in_process_portal(cloned_asar, &NoProcesses)
            .expect_err("non-Windows must refuse Claude in-process portal removal");
        assert_eq!(err_rm.code, ErrorCode::PreconditionFailed);

        assert_eq!(fs::read(cloned_asar).unwrap(), app_asar_bytes);
        assert_eq!(fs::read(cloned_exe).unwrap(), fake_exe);
    }

    #[cfg(windows)]
    {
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
            asar_core::integrity::read_embedded_asar_hash_file(cloned_exe, "ion-dist.asar")
                .unwrap(),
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
        let clean = coordinator
            .remove_claude_in_process_portal(cloned_asar, &NoProcesses)
            .unwrap();
        assert!(clean.already_clean && clean.preserved_localization);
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
}

#[cfg(windows)]
fn copy_dir_recursive_isolated(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let ty = entry.file_type().unwrap();
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive_isolated(&src_path, &dst_path);
        } else if ty.is_file() {
            fs::copy(&src_path, &dst_path).unwrap();
        }
    }
}

#[cfg(windows)]
fn kill_pid_tree(pid: u32) {
    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .output();
}

#[cfg(windows)]
fn probe_cdp_targets(port: u16) -> Option<String> {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream
        .set_read_timeout(Some(std::time::Duration::from_millis(800)))
        .ok()?;
    stream
        .write_all(b"GET /json HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .ok()?;
    let mut resp = String::new();
    let _ = stream.read_to_string(&mut resp);
    resp.contains("HTTP/1.1 200").then_some(resp)
}

#[cfg(windows)]
#[test]
#[ignore = "Launches an isolated copy of Antigravity when CCA_LIVE_TEST_ANTIGRAVITY_ROOT is set"]
fn live_isolated_antigravity_238_portal_patch_boot_and_restore() {
    let stock_root = std::path::PathBuf::from(
        std::env::var("CCA_LIVE_TEST_ANTIGRAVITY_ROOT")
            .expect("set CCA_LIVE_TEST_ANTIGRAVITY_ROOT"),
    );
    let tmp = tempdir().unwrap();
    let isolated_root = tmp.path().join("Antigravity-isolated");
    copy_dir_recursive_isolated(&stock_root, &isolated_root);

    let asar_path = isolated_root.join("resources").join("app.asar");
    let exe_path = isolated_root.join("Antigravity.exe");
    let orig_asar_sha = asar_core::parser::file_sha256_hex(&asar_path).unwrap();
    let orig_exe_sha = asar_core::parser::file_sha256_hex(&exe_path).unwrap();
    let package = asar_core::open_header(&asar_path)
        .unwrap()
        .read_entry_utf8("package.json")
        .unwrap();
    let package: serde_json::Value = serde_json::from_str(&package).unwrap();
    let version = package["version"].as_str().unwrap();

    let guard = PathGuard::empty();
    guard.allow_root(tmp.path()).unwrap();
    guard
        .register_writable_installation(InstallTargetFiles {
            app: "antigravity".into(),
            install_root: isolated_root.clone(),
            primary_asar: asar_path.clone(),
            secondary_asar: None,
            exe_path: None,
            explicit_app_version: Some(version.into()),
        })
        .unwrap();

    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(tmp.path().join("state")),
        guard,
        AuditStore::open(tmp.path().join("audit.jsonl")),
        "locked-live-test",
    );

    let install = || {
        coordinator
            .apply_antigravity_portal_config(
                &asar_path,
                antigravity_config(
                    &coordinator,
                    "CCA Live Probe",
                    Some("https://gateway.example.com/api/client/balance"),
                    Some("https://portal.example.com"),
                ),
                &NoProcesses,
            )
            .expect("apply_antigravity_portal_config must succeed on the isolated client")
    };
    assert!(!install().already_up_to_date);
    let first_removal = coordinator
        .remove_antigravity_in_process_portal(&asar_path, &NoProcesses)
        .unwrap();
    assert!(!first_removal.already_clean && !first_removal.preserved_localization);
    assert_eq!(
        asar_core::parser::file_sha256_hex(&asar_path).unwrap(),
        orig_asar_sha
    );
    assert_eq!(
        asar_core::parser::file_sha256_hex(&exe_path).unwrap(),
        orig_exe_sha
    );
    let apply = install();
    println!(
        "PORTAL_REINSTALL antigravity version={} first_restore_exact=true",
        version
    );
    assert!(!apply.already_up_to_date);
    assert_eq!(
        asar_core::parser::file_sha256_hex(&exe_path).unwrap(),
        orig_exe_sha,
        "Antigravity.exe must remain 100% untouched"
    );

    let patched = asar_core::open_header(&asar_path).unwrap();
    let main = patched.read_entry_utf8("dist/main.js").unwrap();
    // The bootstrap escapes slashes in its JSON literal. Inspect the decoded policy.
    let (_, config) = main
        .split_once(
            "require('./cca-ag-portal.cjs').install({ languageServer: languageServer_1, config: ",
        )
        .unwrap();
    let policy = serde_json::Deserializer::from_str(config)
        .into_iter::<serde_json::Value>()
        .next()
        .unwrap()
        .unwrap();
    assert_eq!(
        policy["balanceEndpointUrl"],
        "https://gateway.example.com/api/client/balance"
    );
    assert_eq!(
        patched.read_entry_bytes("dist/cca-ag-portal.cjs").unwrap(),
        adapter_antigravity::portal_patch::PORTAL_MAIN_JS.as_bytes()
    );
    drop(patched);

    let userdata = tmp.path().join("ag-userdata");
    let home = tmp.path().join("ag-home");
    if let Ok(cdp_script) = std::env::var("CCA_LIVE_AG_CDP_SCRIPT") {
        let route_state_path = coordinator.antigravity_portal_route_state_path();
        let out = std::process::Command::new("node")
            .arg(&cdp_script)
            .arg(&exe_path)
            .arg(&route_state_path)
            .arg(&userdata)
            .arg(&home)
            .output()
            .expect("run live Antigravity CDP interactive script");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        println!("ANTIGRAVITY_CDP_STDOUT:\n{stdout}");
        assert!(
            out.status.success(),
            "live Antigravity CDP interactive check failed:\nSTDOUT:\n{stdout}\nSTDERR:\n{stderr}"
        );
    } else {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let cdp_port = listener.local_addr().unwrap().port();
        drop(listener);

        let appdata = tmp.path().join("ag-appdata");
        let localappdata = tmp.path().join("ag-localappdata");
        for d in [&userdata, &appdata, &localappdata, &home] {
            fs::create_dir_all(d).unwrap();
        }

        let mut child = std::process::Command::new(&exe_path)
            .arg(format!("--user-data-dir={}", userdata.display()))
            .arg(format!("--remote-debugging-port={cdp_port}"))
            .env("APPDATA", &appdata)
            .env("LOCALAPPDATA", &localappdata)
            .env("USERPROFILE", &home)
            .env("HOME", &home)
            .env("GEMINI_CLI_HOME", home.join(".gemini"))
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn isolated Antigravity.exe");
        let pid = child.id();

        let mut cdp_response = None;
        let mut exited_early = None;
        for _ in 0..24 {
            std::thread::sleep(std::time::Duration::from_millis(500));
            if let Ok(Some(status)) = child.try_wait() {
                exited_early = Some(status);
                break;
            }
            if let Some(resp) = probe_cdp_targets(cdp_port) {
                cdp_response = Some(resp);
                break;
            }
        }
        kill_pid_tree(pid);
        let _ = child.wait();

        assert!(
            exited_early.is_none(),
            "isolated Antigravity.exe exited early: {exited_early:?}"
        );
        println!(
            "ANTIGRAVITY_LIVE_OK pid={pid} cdp_ready={} orig_exe_preserved=true",
            cdp_response.is_some()
        );
    }

    // Wait briefly for OS file handles to close before byte-exact restore
    std::thread::sleep(std::time::Duration::from_millis(800));
    let removed = coordinator
        .remove_antigravity_in_process_portal(&asar_path, &NoProcesses)
        .expect("remove_antigravity_in_process_portal must succeed");
    assert!(!removed.preserved_localization);
    assert!(!removed.already_clean);
    assert_eq!(
        asar_core::parser::file_sha256_hex(&asar_path).unwrap(),
        orig_asar_sha,
        "Antigravity app.asar must restore 100% byte-exact"
    );
    assert_eq!(
        asar_core::parser::file_sha256_hex(&exe_path).unwrap(),
        orig_exe_sha
    );
}

#[cfg(windows)]
#[test]
#[ignore = "Clones stock Windows Store Claude 18.35363+, applies portal + PE sync, boots isolated Claude.exe, and restores byte-exact when CCA_LIVE_TEST_CLAUDE_STORE_ROOT is set"]
fn live_isolated_claude_18_store_clone_portal_pe_boot_and_restore() {
    let store_root = std::path::PathBuf::from(
        std::env::var("CCA_LIVE_TEST_CLAUDE_STORE_ROOT")
            .expect("set CCA_LIVE_TEST_CLAUDE_STORE_ROOT"),
    );
    let tmp = tempdir().unwrap();
    let dest_portable = tmp.path().join("claude-portable-live");

    let guard = PathGuard::empty();
    guard.allow_root(tmp.path()).unwrap();
    guard.allow_root(&store_root).unwrap();

    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(tmp.path().join("state")),
        guard,
        AuditStore::open(tmp.path().join("audit.jsonl")),
        "locked-live-test",
    )
    .with_signature_verifiers(workbench::SignatureVerifierRegistry::production());

    let clone = coordinator
        .prepare_claude_portable_copy(&store_root, Some(&dest_portable), &NoProcesses)
        .expect("prepare_claude_portable_copy must succeed on real stock Windows Store Claude");
    assert!(
        clone.store_provenance_verified,
        "hardware-verified Anthropic Developer MSIX provenance must pass for real Claude 18.35363"
    );
    assert!(clone.secondary_asar_path.is_some());
    println!(
        "CLAUDE_CLONE_OK version={} files={} store_provenance_verified={}",
        clone.app_version, clone.copied_file_count, clone.store_provenance_verified
    );

    let asar_path = std::path::PathBuf::from(&clone.primary_asar_path);
    let exe_path = std::path::PathBuf::from(&clone.exe_path);
    let orig_asar_sha = asar_core::parser::file_sha256_hex(&asar_path).unwrap();
    let orig_exe_sha = asar_core::parser::file_sha256_hex(&exe_path).unwrap();
    let orig_ion_hash =
        asar_core::integrity::read_embedded_asar_hash_file(&exe_path, "ion-dist.asar").unwrap();

    let install = || {
        coordinator
            .apply_claude_in_process_portal(
                &asar_path,
                "CCA Live Claude",
                Some("https://portal.example.com".into()),
                true,
                &NoProcesses,
            )
            .expect("apply_claude_in_process_portal must succeed on the isolated client")
    };
    assert!(!install().already_up_to_date);
    let first_removal = coordinator
        .remove_claude_in_process_portal(&asar_path, &NoProcesses)
        .unwrap();
    assert!(!first_removal.already_clean && !first_removal.preserved_localization);
    assert_eq!(
        asar_core::parser::file_sha256_hex(&asar_path).unwrap(),
        orig_asar_sha
    );
    assert_eq!(
        asar_core::parser::file_sha256_hex(&exe_path).unwrap(),
        orig_exe_sha
    );
    let apply = install();
    println!(
        "PORTAL_REINSTALL claude version={} first_restore_exact=true",
        clone.app_version
    );
    assert!(!apply.already_up_to_date);
    let patched_header = asar_core::open_header(&asar_path).unwrap().header_sha256();
    assert_eq!(
        asar_core::integrity::read_embedded_asar_hash_file(&exe_path, "app.asar").unwrap(),
        patched_header
    );
    assert_eq!(
        asar_core::integrity::read_embedded_asar_hash_file(&exe_path, "ion-dist.asar").unwrap(),
        orig_ion_hash
    );

    let userdata = tmp.path().join("claude-userdata");
    let home = tmp.path().join("claude-home");
    if let Ok(cdp_script) = std::env::var("CCA_LIVE_CLAUDE_CDP_SCRIPT") {
        let out = std::process::Command::new("node")
            .arg(&cdp_script)
            .arg(&exe_path)
            .arg(&userdata)
            .arg(&home)
            .output()
            .expect("run live Claude CDP interactive script");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        println!("CLAUDE_CDP_STDOUT:\n{stdout}");
        assert!(
            out.status.success(),
            "live Claude CDP interactive check failed:\nSTDOUT:\n{stdout}\nSTDERR:\n{stderr}"
        );
    } else {
        let appdata = tmp.path().join("claude-appdata");
        let localappdata = tmp.path().join("claude-localappdata");
        for d in [&userdata, &appdata, &localappdata, &home] {
            fs::create_dir_all(d).unwrap();
        }

        let mut child = std::process::Command::new(&exe_path)
            .arg(format!("--user-data-dir={}", userdata.display()))
            .env("CLAUDE_USER_DATA_DIR", &userdata)
            .env("APPDATA", &appdata)
            .env("LOCALAPPDATA", &localappdata)
            .env("USERPROFILE", &home)
            .env("HOME", &home)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn isolated portable Claude.exe");
        let pid = child.id();

        let mut exited_early = None;
        for _ in 0..16 {
            std::thread::sleep(std::time::Duration::from_millis(500));
            if let Ok(Some(status)) = child.try_wait() {
                exited_early = Some(status);
                break;
            }
        }
        kill_pid_tree(pid);
        let output = child.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !stderr.to_ascii_lowercase().contains("asar integrity"),
            "Electron ASAR integrity failed: {stderr}"
        );
        assert!(
            exited_early.is_none(),
            "isolated portable Claude.exe exited early ({exited_early:?}), stderr={stderr}"
        );
        let main_log = userdata.join("logs").join("main.log");
        let log_exists = main_log.is_file();
        if log_exists {
            let log_text = fs::read_to_string(&main_log).unwrap_or_default();
            assert!(
                !log_text.contains("cca-claude-portal-main.cjs"),
                "unexpected error mentioning cca-claude-portal-main.cjs in main.log"
            );
        }
        println!(
            "CLAUDE_LIVE_OK pid={pid} version={} main_chunk={} main_log_created={log_exists}",
            clone.app_version, apply.main_process_chunk
        );
    }

    std::thread::sleep(std::time::Duration::from_millis(800));
    let removed = coordinator
        .remove_claude_in_process_portal(&asar_path, &NoProcesses)
        .expect("remove_claude_in_process_portal must succeed");
    assert!(!removed.preserved_localization);
    assert!(!removed.already_clean);
    assert_eq!(
        asar_core::parser::file_sha256_hex(&asar_path).unwrap(),
        orig_asar_sha,
        "Claude app.asar must restore 100% byte-exact"
    );
    assert_eq!(
        asar_core::parser::file_sha256_hex(&exe_path).unwrap(),
        orig_exe_sha,
        "Claude.exe must restore 100% byte-exact"
    );
}

#[cfg(windows)]
#[test]
#[ignore = "Read-only live Windows host scan verifying Claude Developer MSIX discovery and hardened AppxSignature.p7x AXBM binding"]
fn live_windows_host_scan_detects_claude_developer_msix_and_verifies_p7x() {
    let dir = tempfile::tempdir().unwrap();
    let shared = SharedStateRoot::with_base_dir(dir.path().join("state"));
    // The official installer wins by default when both channels are present.
    // Select the Store channel only in this test's temporary state.
    workbench::claude_protocol::write_preferred_claude_track(&shared, "store").unwrap();
    let audit = AuditStore::open(dir.path().join("audit.jsonl"));
    let coordinator = OperationCoordinator::new(
        shared,
        PathGuard::new(),
        audit,
        workbench::default_flavor_id(),
    )
    .with_signature_verifiers(workbench::SignatureVerifierRegistry::production());

    let report = workbench::scan::scan_all_apps(&coordinator, true).unwrap();
    println!(
        "LIVE_SCAN codex=({}, {}, {:?}) claude=({}, {}, {:?}, app_asar={:?}, exe={:?}) antigravity=({}, {}, {:?})",
        report.codex.detected,
        report.codex.install_kind,
        report.codex.install_root,
        report.claude.detected,
        report.claude.install_kind,
        report.claude.install_root,
        report.claude.app_asar_path,
        report.claude.exe_path,
        report.antigravity.detected,
        report.antigravity.install_kind,
        report.antigravity.install_root,
    );
    assert!(
        report.claude.detected,
        "Claude Desktop MUST be detected on this Windows host! notes={:?}",
        report.claude.notes
    );
    assert_eq!(report.claude.install_kind, "msix-store");
    assert_eq!(report.claude.install_root, report.claude_msix_install_root);
    assert!(report.claude.app_asar_path.is_some());
    assert!(report.claude.exe_path.is_some());

    let claude_root = std::path::PathBuf::from(report.claude.install_root.as_ref().unwrap());
    let verifier = coordinator.signature_verifier_for("claude");
    let provenance = verifier.verify_store_package_provenance(&claude_root, "Claude");
    println!("LIVE_CLAUDE_PROVENANCE={provenance:?}");
    assert!(
        matches!(
            provenance,
            electron_state::baseline::CodeSignatureStatus::VerifiedOfficial { .. }
        ),
        "Hardened AppxSignature.p7x + AXBM verification must verify real Claude MSIX: {provenance:?}"
    );
}

#[cfg(not(target_os = "macos"))]
#[test]
fn claude_portable_sync_upgrades_registered_copy_and_blocks_downgrade_or_unregistered() {
    let build_store = |base: &Path, msix_ver: &str, app_ver: &str| {
        let root = base.join(format!("Claude_{msix_ver}_x64__pzs8sxrjxfjjc"));
        let res = root.join("app").join("resources");
        fs::create_dir_all(&res).unwrap();
        fs::write(
            root.join("AppxManifest.xml"),
            format!(
                r#"<?xml version="1.0"?><Package><Identity Name="Claude" Publisher="CN=Anthropic, PBC" Version="{msix_ver}" /></Package>"#
            ),
        )
        .unwrap();
        let mut app_builder = AsarFixtureBuilder::new();
        app_builder
            .with_package_version("claude", app_ver)
            .add_text(
                "dist/main.js",
                r#"const menu = [{ label: "Quit Claude" }];"#,
            );
        let (app_bytes, app_sha) = app_builder.build_bytes().unwrap();
        fs::write(res.join("app.asar"), &app_bytes).unwrap();
        let mut ion_builder = AsarFixtureBuilder::new();
        ion_builder.add_text(
            "assets/renderer.js",
            r#"const ui = [{ title: "New Conversation" }];"#,
        );
        let (ion_bytes, ion_sha) = ion_builder.build_bytes().unwrap();
        fs::write(res.join("ion-dist.asar"), &ion_bytes).unwrap();
        let exe =
            build_synthetic_electron_exe(&[("app.asar", &app_sha), ("ion-dist.asar", &ion_sha)]);
        fs::write(root.join("app").join("Claude.exe"), &exe).unwrap();
        root
    };

    let tmp = tempdir().unwrap();
    let store_v1 = build_store(tmp.path(), "18.35363.2.0", "18.35363.2");
    let store_v2 = build_store(tmp.path(), "19.100.0.0", "19.100.0");
    let dest_portable = tmp.path().join("claude-portable");
    let unregistered = tmp.path().join("unregistered-dir");
    fs::create_dir_all(&unregistered).unwrap();
    fs::write(unregistered.join("keep.txt"), b"important").unwrap();

    let guard = PathGuard::empty();
    guard.allow_root(tmp.path()).unwrap();
    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(tmp.path().join("state")),
        guard,
        AuditStore::open(tmp.path().join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_signature_verifiers(
        workbench::SignatureVerifierRegistry::conservative()
            .with_verifier_override("claude", std::sync::Arc::new(VerifiedStoreMock)),
    );

    // 1. Fresh clone creates v18.35363.2 portable copy
    let clone_report = coordinator
        .prepare_claude_portable_copy(&store_v1, Some(&dest_portable), &NoProcesses)
        .unwrap();
    assert_eq!(clone_report.app_version, "18.35363.2.0");

    // 2. Sync refuses to overwrite an unregistered non-empty directory
    let err_unreg = coordinator
        .sync_claude_portable_from_store_root(&store_v2, &unregistered, &NoProcesses)
        .expect_err("must refuse overwriting unregistered directory");
    assert_eq!(err_unreg.code, workbench::ErrorCode::PreconditionFailed);
    assert!(unregistered.join("keep.txt").is_file());

    // A higher MSIX version must not hide a downgrade of the Electron payload.
    let stale = build_store(tmp.path(), "20.0.0.0", "18.0.0");
    assert!(coordinator
        .sync_claude_portable_from_store_root(&stale, &dest_portable, &NoProcesses)
        .is_err());
    fs::write(dest_portable.join("extra.txt"), b"user data").unwrap();

    // Simulate an unavailable audit sink after both renames. Recovery must keep
    // both generations until registration and audit finish, then preserve extras.
    let guard = PathGuard::empty();
    guard.allow_root(tmp.path()).unwrap();
    let failed = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(tmp.path().join("state")),
        guard,
        AuditStore::open(tmp.path().to_path_buf()),
        workbench::default_flavor_id(),
    );
    assert!(failed
        .sync_claude_portable_from_store_root(&store_v2, &dest_portable, &NoProcesses)
        .is_err());
    let (_, state_dir) = SharedStateRoot::with_base_dir(tmp.path().join("state"))
        .install_dir_for(&dest_portable)
        .unwrap();
    let marker = state_dir.join("dir-publish.json");
    let journal = installer::DirPublishJournal::decode(&fs::read(&marker).unwrap()).unwrap();
    assert_eq!(journal.phase, installer::DirPublishPhase::NewPublished);
    let old = Path::new(&journal.old_backup_dir);
    assert_eq!(fs::read(old.join("extra.txt")).unwrap(), b"user data");

    // 3. Sync atomically upgrades registered portable copy from v18 -> v19
    let sync_report = coordinator
        .sync_claude_portable_from_store_root(&store_v2, &dest_portable, &NoProcesses)
        .expect("sync must upgrade existing registered Claude portable copy");
    assert_eq!(sync_report.app_version, "19.100.0.0");
    assert!(!marker.exists() && !old.exists());
    let preserved = tmp
        .path()
        .join(format!("claude-portable-Preserved-Files-{}", journal.tx_id));
    assert_eq!(fs::read(preserved.join("extra.txt")).unwrap(), b"user data");
    let synced_ver = asar_core::open_header(Path::new(&sync_report.primary_asar_path))
        .unwrap()
        .extract_package_version()
        .unwrap();
    assert_eq!(synced_ver, "19.100.0");

    // 4. Sync strictly refuses downgrading v19 back to v18
    let err_downgrade = coordinator
        .sync_claude_portable_from_store_root(&store_v1, &dest_portable, &NoProcesses)
        .expect_err("must refuse downgrading a newer Claude portable copy");
    assert_eq!(err_downgrade.code, workbench::ErrorCode::PreconditionFailed);

    // A different release requested during recovery must also be installed.
    let store_v3 = build_store(tmp.path(), "20.100.0.0", "20.100.0");
    let store_v4 = build_store(tmp.path(), "21.100.0.0", "21.100.0");
    assert!(failed
        .sync_claude_portable_from_store_root(&store_v3, &dest_portable, &NoProcesses)
        .is_err());
    assert!(marker.is_file());
    let latest = coordinator
        .sync_claude_portable_from_store_root(&store_v4, &dest_portable, &NoProcesses)
        .unwrap();
    assert_eq!(latest.app_version, "21.100.0.0");
    assert!(!marker.exists());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn claude_portable_clone_registers_managed_uninstall_and_reconciles_legacy_registered_copy() {
    let tmp = tempdir().unwrap();
    let store_root = tmp.path().join("store-claude");
    let res = store_root.join("app").join("resources");
    fs::create_dir_all(&res).unwrap();
    fs::write(
        store_root.join("AppxManifest.xml"),
        r#"<?xml version="1.0" encoding="utf-8"?>
<Package><Identity Name="Claude" Publisher="CN=Anthropic" Version="19.9903.1.0" /></Package>"#,
    )
    .unwrap();
    let mut app_builder = AsarFixtureBuilder::new();
    app_builder
        .with_package_version("claude", "19.9903.1")
        .add_text(
            "dist/main.js",
            r#"const menu = [{ label: "Quit Claude" }];"#,
        );
    let (app_bytes, app_sha) = app_builder.build_bytes().unwrap();
    fs::write(res.join("app.asar"), &app_bytes).unwrap();
    let exe = build_synthetic_electron_exe(&[("app.asar", &app_sha)]);
    fs::write(store_root.join("app").join("Claude.exe"), &exe).unwrap();

    let dest_portable = tmp.path().join("claude-portable");
    let shared_dir = tmp.path().join("state");
    let guard = PathGuard::empty();
    guard.allow_root(tmp.path()).unwrap();
    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(shared_dir.clone()),
        guard,
        AuditStore::open(tmp.path().join("audit.jsonl")),
        workbench::default_flavor_id(),
    );

    // 1. Fresh Claude portable clone writes owned-files manifest AND registers managed-installs.json
    let report = coordinator
        .prepare_claude_portable_copy(&store_root, Some(&dest_portable), &NoProcesses)
        .unwrap();
    assert!(
        dest_portable
            .join(workbench::OWNED_FILES_MANIFEST_NAME)
            .is_file(),
        "Claude portable clone must write cca-owned-files manifest"
    );
    let managed = coordinator.list_managed_installations().unwrap();
    assert_eq!(managed.len(), 1);
    assert_eq!(managed[0].app_id, "claude");
    assert_eq!(
        managed[0].install_method,
        installer::InstallerKind::PortableZip
    );
    assert_eq!(
        workbench::claude_protocol::read_preferred_claude_track(&SharedStateRoot::with_base_dir(
            shared_dir.clone()
        ))
        .as_deref(),
        Some("store")
    );

    // 2. Simulate a pre-existing legacy Claude portable copy present ONLY in registered-installations.json
    //    (managed-installs.json removed) and verify list -> preview -> execute uninstall all succeed cleanly!
    let managed_json = shared_dir.join("managed-installs.json");
    assert!(managed_json.is_file());
    fs::remove_file(&managed_json).unwrap();

    let reconciled = coordinator.list_managed_installations().unwrap();
    assert_eq!(
        reconciled.len(),
        1,
        "legacy registered Claude copy must appear in managed uninstall"
    );
    assert_eq!(reconciled[0].app_id, "claude");
    assert_eq!(reconciled[0].version, "19.9903.1");
    assert!(
        !managed_json.exists(),
        "list_managed_installations must remain strictly read-only"
    );

    let sel = installer::UninstallSelection::default();
    let plan = coordinator
        .preview_managed_uninstall(&reconciled[0].install_id, &sel, &[], &[])
        .unwrap();
    assert!(
        plan.items
            .iter()
            .any(|i| i.will_remove && i.path == reconciled[0].install_root),
        "uninstall plan must target Claude portable directory"
    );
    let exec = coordinator
        .execute_managed_uninstall(
            &reconciled[0].install_id,
            &plan,
            &sel,
            &[],
            &[],
            &NoProcesses,
        )
        .unwrap();
    assert!(!exec.removed_paths.is_empty());
    assert!(
        !Path::new(&report.dest_root).exists(),
        "portable copy dir must be deleted"
    );
    assert!(coordinator.list_managed_installations().unwrap().is_empty());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn claude_portable_lifecycle_syncs_and_restores_host_protocol_and_shortcuts_via_mock_integration() {
    use std::sync::{Arc, Mutex};
    use workbench::{ClientProtocolStatus, HostIntegration, ProtocolSyncRequest, ShortcutSyncSpec};

    #[derive(Default)]
    struct RecordingHost {
        events: Mutex<Vec<String>>,
    }
    impl HostIntegration for RecordingHost {
        fn probe_protocol(
            &self,
            _app: &str,
            _active_exe: Option<&str>,
        ) -> Option<ClientProtocolStatus> {
            None
        }
        fn sync_protocol(
            &self,
            _shared: &SharedStateRoot,
            req: &ProtocolSyncRequest,
        ) -> Result<(), workbench::WorkbenchError> {
            self.events.lock().unwrap().push(format!(
                "sync_protocol:{}:{}",
                req.app,
                req.target_exe.display()
            ));
            Ok(())
        }
        fn clear_or_restore_protocol(
            &self,
            _shared: &SharedStateRoot,
            app: &str,
            removed_root: Option<&Path>,
            _fallback: Option<&ProtocolSyncRequest>,
        ) -> Result<(), workbench::WorkbenchError> {
            self.events.lock().unwrap().push(format!(
                "clear_protocol:{}:{}",
                app,
                removed_root
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            ));
            Ok(())
        }
        fn open_default_apps_settings(&self) -> Result<(), workbench::WorkbenchError> {
            Ok(())
        }
        fn sync_shortcuts(
            &self,
            _shared: &SharedStateRoot,
            spec: &ShortcutSyncSpec,
        ) -> Result<(), workbench::WorkbenchError> {
            self.events.lock().unwrap().push(format!(
                "sync_shortcuts:{}:{}",
                spec.app, spec.is_portable_copy
            ));
            Ok(())
        }
        fn restore_shortcuts(
            &self,
            _shared: &SharedStateRoot,
            app: &str,
            owned_root: Option<&Path>,
        ) -> Result<(), workbench::WorkbenchError> {
            self.events.lock().unwrap().push(format!(
                "restore_shortcuts:{}:{}",
                app,
                owned_root
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            ));
            Ok(())
        }
    }

    let tmp = tempdir().unwrap();
    let store_root = tmp.path().join("store-claude");
    let res = store_root.join("app").join("resources");
    fs::create_dir_all(&res).unwrap();
    fs::write(
        store_root.join("AppxManifest.xml"),
        r#"<?xml version="1.0" encoding="utf-8"?>
<Package><Identity Name="Claude" Publisher="CN=Anthropic" Version="19.9903.1.0" /></Package>"#,
    )
    .unwrap();
    let mut app_builder = AsarFixtureBuilder::new();
    app_builder
        .with_package_version("claude", "19.9903.1")
        .add_text(
            "dist/main.js",
            r#"const menu = [{ label: "Quit Claude" }];"#,
        );
    let (app_bytes, app_sha) = app_builder.build_bytes().unwrap();
    fs::write(res.join("app.asar"), &app_bytes).unwrap();
    let exe = build_synthetic_electron_exe(&[("app.asar", &app_sha)]);
    fs::write(store_root.join("app").join("Claude.exe"), &exe).unwrap();

    let dest_portable = tmp.path().join("claude-portable");
    let shared_dir = tmp.path().join("state");
    let guard = PathGuard::empty();
    guard.allow_root(tmp.path()).unwrap();
    let host = Arc::new(RecordingHost::default());
    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(shared_dir),
        guard,
        AuditStore::open(tmp.path().join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_host_integration(host.clone());

    let report = coordinator
        .prepare_claude_portable_copy(&store_root, Some(&dest_portable), &NoProcesses)
        .unwrap();
    {
        let evs = host.events.lock().unwrap();
        assert!(
            evs.iter()
                .any(|e| e.starts_with("sync_protocol:claude:") && e.contains("Claude.exe")),
            "cloning Claude portable copy must sync protocol via HostIntegration, got: {evs:?}"
        );
        assert!(
            evs.iter().any(|e| e == "sync_shortcuts:claude:true"),
            "cloning Claude portable copy must sync shortcuts via HostIntegration, got: {evs:?}"
        );
    }

    let managed = coordinator.list_managed_installations().unwrap();
    let sel = installer::UninstallSelection::default();
    let plan = coordinator
        .preview_managed_uninstall(&managed[0].install_id, &sel, &[], &[])
        .unwrap();
    coordinator
        .execute_managed_uninstall(&managed[0].install_id, &plan, &sel, &[], &[], &NoProcesses)
        .unwrap();
    assert!(!Path::new(&report.dest_root).exists());
    let evs = host.events.lock().unwrap();
    assert!(
        evs.iter().any(|e| e.starts_with("restore_shortcuts:claude:")),
        "uninstalling Claude portable copy must restore shortcuts via HostIntegration, got: {evs:?}"
    );
    assert!(
        evs.iter().any(|e| e.starts_with("clear_protocol:claude:")),
        "uninstalling Claude portable copy must restore/clear protocol via HostIntegration, got: {evs:?}"
    );
}

#[cfg(windows)]
#[test]
fn codex_dynamic_sidebar_coexists_with_localization_in_both_orders() {
    use workbench::coordinator::CodexLocalizeOptions;
    use workbench::{AccountSidebarAssets, AccountSidebarPolicy, CodexAccountSidebarAction};

    let tmp = tempdir().unwrap();
    let portable_root = tmp.path().join("CodexPortable");
    let resources = portable_root.join("resources");
    fs::create_dir_all(&resources).unwrap();

    let orig_main_js = r#"const gate={get:(k,d)=>d};const i18n=gate.get("enable_i18n",false);this.executionHostRegistry.add("local",F),this.appServerConnectionRegistry=new tk.Qjw,this.appServerConnectionRegistry.addConnection("local",R);let e6=tm.Menu.buildFromTemplate(e5),e8=e6.getMenuItemById(tf.JzA.edit)?.submenu;console.log(i18n);"#;
    let orig_preload_js = "(()=>{module.exports={}})();\n//# sourceMappingURL=preload.js.map";

    let mut builder = AsarFixtureBuilder::new();
    builder
        .add_text(
            "package.json",
            r#"{"version":"26.1209.41427","main":".vite/build/early-bootstrap.js"}"#,
        )
        .add_text(".vite/build/early-bootstrap-916-test.js", orig_main_js)
        .add_text(".vite/build/preload.js", orig_preload_js);
    let (stock_asar_bytes, stock_hdr_sha) = builder.build_bytes().unwrap();

    let asar_path = resources.join("app.asar");
    let exe_path = portable_root.join("ChatGPT.exe");
    fs::write(&asar_path, &stock_asar_bytes).unwrap();
    let stock_exe_bytes = build_synthetic_electron_exe(&[("app.asar", &stock_hdr_sha)]);
    fs::write(&exe_path, &stock_exe_bytes).unwrap();

    let shared_dir = tmp.path().join("shared");
    fs::create_dir_all(&shared_dir).unwrap();
    let codex_home = tmp.path().join("codex-home");
    fs::create_dir_all(&codex_home).unwrap();
    let codex_cfg = codex_home.join("config.toml");

    let guard = PathGuard::empty();
    guard.allow_root(tmp.path()).unwrap();
    let target = InstallTargetFiles {
        app: "codex".into(),
        install_root: portable_root.clone(),
        primary_asar: asar_path.clone(),
        secondary_asar: None,
        exe_path: Some(exe_path.clone()),
        explicit_app_version: None,
    };
    guard
        .register_writable_installation(target.clone())
        .unwrap();

    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(shared_dir.clone()),
        guard,
        AuditStore::open(tmp.path().join("audit.jsonl")),
        "locked-test",
    )
    .with_codex_config_path(codex_cfg.clone());

    // Register as managed portable installation via shared state registry
    let reg_path = shared_dir.join("registered-installations.json");
    let reg_json = serde_json::json!({
        "schemaVersion": 1,
        "entries": [{
            "app": "codex",
            "installRoot": portable_root.display().to_string(),
            "primaryAsar": asar_path.display().to_string(),
            "exePath": exe_path.display().to_string(),
            "registeredAt": "2026-12-15T00:00:00Z"
        }]
    });
    fs::write(&reg_path, serde_json::to_vec_pretty(&reg_json).unwrap()).unwrap();

    let policy = AccountSidebarPolicy::validation_only("https://api.example.com/v1/models", 15)
        .unwrap()
        .with_windows_menu();
    let preload_template = concat!(
        "const routeSwitchEnabled = false;\n",
        "const windowsEntrypoints = false;\n",
        "const webActions = [];\n",
        "const balanceEnabled = true;\n",
    );
    let assets = AccountSidebarAssets {
        main: b"module.exports = { install() {}, withWindowsMenu(t) { return t; } };",
        preload: preload_template.as_bytes(),
        route_switch: None,
    };

    // Order A: Install sidebar FIRST on unpinned 26.1209.41427
    let preview1 = coordinator
        .preview_codex_account_sidebar(
            &asar_path,
            CodexAccountSidebarAction::Install,
            Some(&policy),
        )
        .unwrap();
    assert_eq!(preview1.version, "26.1209.41427");
    coordinator
        .apply_codex_account_sidebar(
            &asar_path,
            CodexAccountSidebarAction::Install,
            &preview1.confirmation,
            Some((&policy, assets)),
            &NoProcesses,
        )
        .unwrap();
    assert!(adapter_codex::account_portal::has_installed_sidebar_marker(
        &asar_path
    ));

    // Localize AFTER sidebar install -> must succeed AND preserve sidebar hooks!
    let verifier = coordinator.signature_verifier_for("codex");
    coordinator
        .execute_guarded_codex_localize(
            &target,
            &CodexLocalizeOptions {
                locale: PackLocale::ZhCn,
                override_pack_dir: None,
                force_locale_override: false,
                patch_config_toml: true,
            },
            "tx-codex-coexist-loc",
            verifier.as_ref(),
            &NoProcesses,
        )
        .unwrap();
    assert!(adapter_codex::account_portal::has_installed_sidebar_marker(
        &asar_path
    ));
    {
        let parsed = asar_core::open_header(&asar_path).unwrap();
        let main_js = parsed
            .read_entry_utf8(".vite/build/early-bootstrap-916-test.js")
            .unwrap();
        assert!(
            main_js.contains(r#"gate.get("enable_i18n", true)"#)
                || main_js.contains(r#"gate.get("enable_i18n",true)"#)
        );
        assert!(main_js.contains("CCA_CODEX_PORTAL_BEGIN"));
        assert!(main_js.contains("withWindowsMenu"));
    }

    // Remove sidebar -> must strip ONLY sidebar and PRESERVE localization!
    let rm_preview = coordinator
        .preview_codex_account_sidebar(&asar_path, CodexAccountSidebarAction::Remove, None)
        .unwrap();
    coordinator
        .apply_codex_account_sidebar(
            &asar_path,
            CodexAccountSidebarAction::Remove,
            &rm_preview.confirmation,
            None,
            &NoProcesses,
        )
        .unwrap();
    assert!(!adapter_codex::account_portal::has_installed_sidebar_marker(&asar_path));
    {
        let parsed = asar_core::open_header(&asar_path).unwrap();
        let main_js = parsed
            .read_entry_utf8(".vite/build/early-bootstrap-916-test.js")
            .unwrap();
        assert!(
            main_js.contains(r#"gate.get("enable_i18n", true)"#)
                || main_js.contains(r#"gate.get("enable_i18n",true)"#)
        );
        assert!(!main_js.contains("CCA_CODEX_PORTAL_BEGIN"));
        let preload_js = parsed.read_entry_utf8(".vite/build/preload.js").unwrap();
        assert_eq!(preload_js, orig_preload_js);
        assert_eq!(
            asar_core::integrity::read_embedded_asar_hash_file(&exe_path, "app.asar").unwrap(),
            parsed.header_sha256()
        );
    }

    // Order B: Re-install sidebar ON TOP OF already-localized Codex!
    let preview2 = coordinator
        .preview_codex_account_sidebar(
            &asar_path,
            CodexAccountSidebarAction::Install,
            Some(&policy),
        )
        .unwrap();
    assert_eq!(preview2.version, "26.1209.41427");
    coordinator
        .apply_codex_account_sidebar(
            &asar_path,
            CodexAccountSidebarAction::Install,
            &preview2.confirmation,
            Some((&policy, assets)),
            &NoProcesses,
        )
        .unwrap();
    assert!(adapter_codex::account_portal::has_installed_sidebar_marker(
        &asar_path
    ));

    // Full restore brings back byte-exact stock app.asar + ChatGPT.exe
    coordinator
        .execute_guarded_codex_restore(
            &target,
            "tx-codex-coexist-restore",
            verifier.as_ref(),
            &NoProcesses,
        )
        .unwrap();
    assert!(!adapter_codex::account_portal::has_installed_sidebar_marker(&asar_path));
    assert_eq!(fs::read(&asar_path).unwrap(), stock_asar_bytes);
    assert_eq!(fs::read(&exe_path).unwrap(), stock_exe_bytes);
}

#[cfg(windows)]
#[path = "support/composition.rs"]
mod composition;
