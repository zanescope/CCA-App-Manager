//! Public command compatibility, checked through Tauri's production invoke handler.
#[path = "support/ipc_contract.rs"]
mod contract;
#[cfg(windows)]
#[path = "support/first_install.rs"]
mod first_install;

use cca_app_manager_lib::{
    audit_store::AuditStore, configure, coordinator::OperationCoordinator, path_guard::PathGuard,
    process_guard::ProcessProbe, AppState, SharedStateRoot,
};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{
    get_ipc_response, mock_builder, mock_context, noop_assets, MockRuntime, INVOKE_KEY,
};
use tauri::webview::InvokeRequest;
use tauri::WebviewWindow;

// Slice 1B public wire names. "?" means a caller may omit that key entirely.
// Keep this independent of the generator: a Rust rename must break a real legacy invocation.
const LEGACY: &[(&str, &str)] = &[
    ("open_brand_support_link", "id"),
    ("open_repository_url", ""),
    ("activate_client_portal_action", "client actionId"),
    ("get_client_portal_status", "client refresh"),
    ("get_privacy_mode", ""),
    ("set_privacy_mode", "privacyMode"),
    ("export_client_portal_package", "client presentation?"),
    ("install_antigravity_app_plugin", ""),
    ("get_pending_connection_import", ""),
    ("preview_connection_import", "importId apiKey?"),
    ("discard_connection_import", "importId"),
    ("scan_all_apps", "manual? onDiscovery?"),
    ("inspect_config_plugin", "client asarPath"),
    ("inspect_asar_summary", "asarPath"),
    ("create_asar_backup", "app asarPath processReview?"),
    ("accept_unverified_version", "app asarPath processReview?"),
    ("prepare_codex_portable_copy", "sourceRoot destRoot?"),
    ("prepare_claude_portable_copy", "sourceRoot destRoot?"),
    (
        "sync_claude_portable_from_store",
        "expectedVersion expectedInstallRoot?",
    ),
    ("prepare_claude_runtime", "request"),
    ("preview_codex_account_sidebar", "asarPath action"),
    (
        "apply_codex_account_sidebar",
        "asarPath action confirmation",
    ),
    (
        "localize_codex",
        "asarPath locale? forceLocaleOverride? patchConfigToml? overridePackDir?",
    ),
    ("disable_client_language", "app asarPath processReview?"),
    ("restore_codex_localization", "asarPath"),
    (
        "resolve_codex_locale_conflict",
        "installRoot resolutionNote",
    ),
    ("discover_pending_transactions", "installRoot"),
    ("recover_pending_transaction", "app installRoot txId"),
    (
        "resolve_blocked_transaction",
        "installRoot txId resolutionNote",
    ),
    (
        "verify_endpoint_models",
        "baseUrl apiKey protocol allowSameOriginRedirects? profileClient? profileId? profileRevision?",
    ),
    ("get_audit_logs", "privacyMode?"),
    ("export_audit_logs", "privacyMode"),
    ("check_app_processes", "app"),
    ("close_app_processes", "app installRoot?"),
    ("get_builtin_pack_summaries", ""),
    ("get_localization_terms", "app locale?"),
    ("get_active_pack_summaries", ""),
    (
        "sync_remote_i18n_packs",
        "manifestUrl expectedManifestSha256? mirrorPrefix?",
    ),
    ("clear_override_i18n_packs", ""),
    ("list_managed_installations", ""),
    (
        "import_local_codex_archive",
        "archivePath destRoot? expectedSha256? catalogVersion? expectedInstallRoot? autoRelocalize? acceptUnverifiedUpgrade? locale? deferRelocalize?",
    ),
    ("preview_uninstall_plan", "installId selection"),
    ("execute_uninstall_plan", "installId expectedPlan selection processReview?"),
    ("preview_deep_clean", "app cleanSelection"),
    ("execute_deep_clean", "app expectedPlanDigest cleanSelection processReview?"),
    ("get_operation_snapshot", ""),
    ("cancel_operation", "operationId"),
    ("catalog_partial_bytes", "sha256 clearAt?"),
    ("control_catalog_download", "operationId action revision"),
    (
        "download_catalog_artifact",
        "catalog manifestSha256 appId version platform",
    ),
    (
        "fetch_catalog_manifest",
        "manifestUrl expectedManifestSha256? mirrorPrefix? runtimeOnly?",
    ),
    (
        "download_and_stage_catalog_artifact",
        "catalog manifestSha256 appId version platform selectedSourceUrl? mirrorPrefix? exportToDownloads? automaticRoutes? resumeMirrors?",
    ),
    ("list_cached_catalog_artifacts", "codexStoreCandidateSha256?"),
    ("reveal_downloaded_artifact", "fileName expectedSha256"),
    (
        "launch_verified_installer",
        "appId fileName expectedSha256 expectedInstallRoot? processReview?",
    ),
    (
        "upgrade_codex_msix_store",
        "archivePath? expectedSha256? catalogVersion? storeProductId? syncPortableIfPresent? autoRelocalize? acceptUnverifiedUpgrade? openStoreOnFallback? expectedInstallRoot?",
    ),
    ("launch_codex_portable", "installRoot"),
    ("launch_desktop_app", "app installRoot"),
    ("localize_claude", "asarPath locale? overridePackDir?"),
    ("restore_claude_localization", "asarPath"),
    (
        "localize_antigravity",
        "asarPath locale? brandTitleMode? overridePackDir? clearCaches? processReview?",
    ),
    ("restore_antigravity_localization", "asarPath clearCaches? processReview?"),
    (
        "apply_antigravity_in_process_portal",
        "asarPath",
    ),
    ("remove_antigravity_in_process_portal", "asarPath"),
    (
        "apply_claude_in_process_portal",
        "asarPath",
    ),
    ("remove_claude_in_process_portal", "asarPath"),
    (
        "configure_claude_protocol_handler",
        "targetTrack? openSystemSettings?",
    ),
    (
        "sync_client_protocol_handler",
        "app targetTrack? openSystemSettings?",
    ),
    ("install_codex_native_mcp_plugin", ""),
    ("get_config_health", ""),
    ("collect_diagnostics", ""),
];

#[test]
fn generated_types_and_command_signatures_match_the_checked_in_file() {
    let checked_in = std::fs::read_to_string(contract::output_path())
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(
        checked_in,
        contract::generated(),
        "Regenerate with cargo run -p cca-app-manager --example export_ipc"
    );
}

#[test]
fn provider_request_rejects_fields_outside_the_generated_contract() {
    use cca_app_manager_lib::connections::ConnectionRequestWire;

    let mut request = json!({
        "kind": "provider",
        "baseUrl": "https://provider.example",
        "model": "fixture-model",
        "apiKey": "fixture-key"
    });
    assert!(serde_json::from_value::<ConnectionRequestWire>(request.clone()).is_ok());
    request["unexpected"] = json!(true);
    assert!(serde_json::from_value::<ConnectionRequestWire>(request).is_err());
}

struct Stopped;
// Also catch an extra handler registered outside commands.rs or a removed production registration.
fn registered_commands() -> BTreeSet<String> {
    use syn::{punctuated::Punctuated, visit::Visit, Item, Macro, Token};
    struct Registration(BTreeSet<String>);
    impl<'ast> Visit<'ast> for Registration {
        fn visit_macro(&mut self, node: &'ast Macro) {
            if node
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .eq(["tauri", "generate_handler"])
            {
                let handlers = node
                    .parse_body_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)
                    .unwrap();
                for path in handlers {
                    let name = path.segments.last().unwrap().ident.to_string();
                    assert!(self.0.insert(name), "duplicate production handler");
                }
            }
        }
    }
    let source = syn::parse_file(include_str!("../src/lib.rs")).unwrap();
    let mut registered = Registration(BTreeSet::new());
    let configure = source
        .items
        .iter()
        .find_map(|i| match i {
            Item::Fn(f) if f.sig.ident == "configure_with_connections" => Some(f),
            _ => None,
        })
        .unwrap();
    registered.visit_item_fn(configure);
    registered.0
}
impl ProcessProbe for Stopped {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}

fn invoke(
    view: &WebviewWindow<MockRuntime>,
    name: &str,
    args: &Map<String, Value>,
) -> Result<Value, Value> {
    get_ipc_response(
        view,
        InvokeRequest {
            cmd: name.into(),
            callback: CallbackFn(1),
            error: CallbackFn(2),
            url: if cfg!(windows) {
                "http://tauri.localhost"
            } else {
                "tauri://localhost"
            }
            .parse()
            .unwrap(),
            body: InvokeBody::Json(Value::Object(args.clone())),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.into(),
        },
    )
    .map(|r| r.deserialize().unwrap())
}

fn legacy_value(name: &str, path: &Path) -> Value {
    let selection = json!({"includeL2ToolState":false, "includeL3Caches":false,
        "includeL4UserData":false, "confirmL4DataLoss":false});
    match name {
        "privacyMode" | "refresh" => json!(false),
        "request" => json!({"asarPath": path, "offlineOnly": true, "export": false}),
        "action" => json!("install"),
        "confirmation" => json!("unused-fixture-confirmation"),
        "app" | "client" => json!("codex"),
        "installRoot" | "asarPath" | "sourceRoot" | "archivePath" => json!(path),
        // Errors from invalid catalog/protocol/IDs stop in the application, after argument decoding.
        "selection" => selection,
        "cleanSelection" => json!({
            "mode": "clean-traces-only",
            "includeL1AppBody": false,
            "includeL2ToolState": false,
            "includeL3CachesAndVm": false,
            "includeL3SessionAndTraces": false,
            "includeL3RegistryAndShortcuts": false,
            "includeL3Credentials": false,
            "includeL4UserData": false,
            "confirmL4DataLoss": false
        }),
        "expectedPlan" => json!({
            "installId":"missing", "appId":"codex", "version":"0", "artifactSha256":"",
            "installUpdatedAt":"", "installMethod":"portable-zip", "installRoot":path,
            "items":[], "preservedUserData":[], "pathEntriesToRemove":[], "pathEntriesKeptShared":[],
            "totalRemoveBytes":0, "l4ConfirmationRequired":false,
            "planDigest":"missing"
        }),
        "revision" => json!(0),
        _ => json!("missing"),
    }
}

#[test]
fn legacy_names_required_keys_and_omitted_options_dispatch_through_tauri() {
    let temp = tempfile::tempdir().unwrap();
    let state = AppState {
        coordinator: OperationCoordinator::new(
            SharedStateRoot::with_base_dir(temp.path().join("state")),
            PathGuard::empty(),
            AuditStore::open(temp.path().join("audit.jsonl")),
            workbench::default_flavor_id(),
        ),
        process_probe: Box::new(Stopped),
    };
    let desktop = cca_app_manager_lib::portal::PortalDesktop::new(
        Some(temp.path().join("downloads")),
        |_| Ok(()),
    );
    let app = configure(mock_builder().manage(desktop), state)
        .build(mock_context(noop_assets()))
        .unwrap();
    let view = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    // Exercise every replacement command at the IPC boundary. All arguments
    // deliberately describe non-existent artifacts or refused consent.
    let auxiliary = tauri::WebviewWindowBuilder::new(&app, "auxiliary", Default::default())
        .build()
        .unwrap();
    let attempts = [
        (
            "open_manager_release_url",
            json!({"url":"https://unreviewed.example.org/releases"}),
            None,
        ),
        (
            "review_linux_process_exit",
            json!({"app":"codex","installRoot":temp.path(),"ticket":"expired"}),
            None,
        ),
        ("configure_linux_vault", json!({"action":"invalid"}), None),
        (
            "delete_downgrade_snapshot",
            json!({"app":"codex","snapshotId":"invalid","confirmed":false}),
            None,
        ),
        (
            "sync_claude_portable_release",
            json!({"expectedVersion":"1.0.0","expectedPackageVersion":"1.0.0.1","expectedInstallRoot":temp.path(),"confirmPackageRevision":true}),
            None,
        ),
        (
            "get_catalog_replacement",
            json!({"app":"codex"}),
            Some(Value::Null),
        ),
        (
            "discard_catalog_replacement",
            json!({"confirmation":"expired"}),
            Some(json!(false)),
        ),
        (
            "list_downgrade_snapshots",
            json!({"app":"codex"}),
            Some(json!([])),
        ),
        (
            "preview_catalog_replacement",
            json!({"request":{"appId":"codex-desktop","track":"portable","fileName":"unknown.zip","version":"3.0.2","sha256":"0".repeat(64),"installRoot":temp.path()}}),
            None,
        ),
        (
            "confirm_catalog_replacement",
            json!({"confirmation":"expired","confirmed":false,"acceptDataRisk":false,"confirmL1":false}),
            None,
        ),
        (
            "confirm_replacement_health",
            json!({"app":"codex","confirmation":"expired","installRoot":temp.path(),"confirmed":false}),
            None,
        ),
        (
            "preview_downgrade_restore",
            json!({"app":"codex","snapshotId":"invalid"}),
            None,
        ),
        (
            "restore_downgrade_snapshot",
            json!({"app":"codex","snapshotId":"invalid","confirmation":"expired","confirmed":false}),
            None,
        ),
        (
            "abandon_catalog_replacement",
            json!({"app":"codex","confirmation":"expired"}),
            Some(json!(false)),
        ),
        (
            "reconcile_client_compatibility",
            json!({"confirmExpiredRevision":7,"forceSync":true}),
            None,
        ),
    ];
    for (name, payload, expected) in attempts {
        let args = payload.as_object().unwrap();
        let denied = invoke(&auxiliary, name, args).expect_err(name);
        assert_eq!(denied["message"], "请在管理器主窗口操作。", "{name}");
        let result = invoke(&view, name, args);
        if let Some(value) = expected {
            assert_eq!(result.unwrap(), value, "{name}");
        } else {
            let err = result.expect_err(name);
            assert!(
                err["code"].is_string() && err["message"].is_string(),
                "{name} {err}"
            );
        }
    }
    let signatures = contract::commands();
    assert_eq!(registered_commands(), signatures.keys().cloned().collect());
    let connection_commands = [
        "review_linux_process_exit",
        "configure_linux_vault",
        "delete_downgrade_snapshot",
        "sync_claude_portable_release",
        "preview_catalog_replacement",
        "confirm_catalog_replacement",
        "discard_catalog_replacement",
        "get_catalog_replacement",
        "confirm_replacement_health",
        "abandon_catalog_replacement",
        "list_downgrade_snapshots",
        "preview_downgrade_restore",
        "restore_downgrade_snapshot",
        "get_build_flavor",
        "discover_connection_profiles",
        "import_provided_profile",
        "save_pending_connection_profile",
        "get_cc_switch_import_enabled",
        "get_cc_switch_default_status",
        "open_cc_switch_default_apps",
        "set_cc_switch_import_enabled",
        "queue_cc_switch_import",
        "get_connection_status",
        "list_connection_profiles",
        "balance_window_active",
        "reconcile_client_compatibility",
        "query_profile_balance",
        "delete_connection_profile",
        "stage_connection_provider",
        "save_connection_provider",
        "preview_claude_session_repair",
        "preview_connection_switch",
        "verify_connection_preview",
        "confirm_connection_switch",
        "discard_connection_preview",
        "recover_connection_switch",
        "apply_claude_code_statusline",
        "remove_claude_code_statusline",
        "get_manager_version",
        "check_manager_update",
        "download_manager_update",
        "launch_manager_installer",
        "open_manager_release_url",
        "clear_audit_logs",
        "save_scan_summary",
        "confirm_macos_installation",
    ];
    let legacy_names = LEGACY
        .iter()
        .map(|(name, _)| *name)
        .chain(connection_commands)
        .chain(["estimate_model_verification", "run_model_verification"])
        .collect::<BTreeSet<_>>();
    assert_eq!(
        legacy_names,
        signatures.keys().map(String::as_str).collect()
    );

    for &(name, keys) in LEGACY {
        let expected: BTreeMap<_, _> = keys
            .split_whitespace()
            .map(|k| (k.trim_end_matches('?'), k.ends_with('?')))
            .collect();
        let declared: BTreeMap<_, _> = signatures[name]
            .arguments
            .iter()
            .map(|k| (k.name.as_str(), k.optional))
            .collect();
        assert_eq!(expected, declared, "{name} changed its public keys");
        let required: Map<_, _> = expected
            .iter()
            .filter(|(_, optional)| !**optional)
            .map(|(&k, _)| (k.to_owned(), legacy_value(k, &temp.path().join("missing"))))
            .collect();
        // Valid argument envelopes must reach a real handler. Our missing target may legitimately
        // produce a structured domain failure. A string "command not found"/"invalid args" cannot pass.
        let mut safe = required.clone();
        // A missing archive may still cause a lock or a recovery check at the default
        // managed destination. Reject an unsupported locale before that destination is resolved.
        if name == "get_client_portal_status" {
            safe.insert("client".into(), json!("antigravity"));
        }
        if name == "import_local_codex_archive" {
            safe.insert("locale".into(), json!("unsupported-fixture-locale"));
        }
        if name == "upgrade_codex_msix_store" {
            safe.insert("storeProductId".into(), json!("INVALID"));
        }
        if let Err(e) = invoke(&view, name, &safe) {
            assert!(
                e["code"].is_string() && e["message"].is_string(),
                "{name}: {e}"
            );
        }
        if name == "scan_all_apps" {
            // The renderer can only request a native scan and change switches.
            // Keep this dispatch offline and read-only even for a branded build.
            let options = Map::from_iter([
                ("autoRestore".into(), json!(false)),
                ("syncEnabled".into(), json!(false)),
            ]);
            let report = invoke(&view, "reconcile_client_compatibility", &options).unwrap();
            assert_eq!(report["autoRestore"], false);
            assert_eq!(report["syncEnabled"], false);
            let clients = report["clients"].as_array().unwrap();
            assert_eq!(clients.len(), 3);
            for (client, expected) in clients.iter().zip(["codex", "claude", "antigravity"]) {
                assert_eq!(client["app"], expected);
                assert!(client.get("installRoot").is_none() && client.get("asarPath").is_none());
            }
        }
        if name == "execute_uninstall_plan" {
            let old = &required["expectedPlan"];
            let plan: workbench::UninstallPlan = serde_json::from_value(old.clone()).unwrap();
            let current = serde_json::to_value(plan).unwrap();
            for key in [
                "effectiveSelection",
                "filesAlreadyDeleted",
                "resumingInterruptedTx",
            ] {
                assert!(
                    old.get(key).is_none() && current.get(key).is_some(),
                    "{key}"
                );
            }
            // The entire selection may be omitted. A supplied object must still have all four
            // Boolean fields. Nested enums also retain their exact serialized spellings.
            for (field, invalid) in [
                ("effectiveSelection", json!({"includeL2ToolState":true})),
                (
                    "items",
                    json!([{"tier":"L1AppBody","path":"missing","description":"",
                    "bytes":0,"willRemove":false}]),
                ),
            ] {
                let mut body = required.clone();
                body.get_mut("expectedPlan").unwrap()[field] = invalid;
                assert_argument_error(invoke(&view, name, &body), name, "expectedPlan");
            }
        }
        for (&key, &optional) in &expected {
            let mut body = required.clone();
            // Numbers are valid for unsigned integer fields.
            let invalid = if matches!(key, "revision" | "clearAt") {
                json!("37")
            } else {
                json!(37)
            };
            body.insert(key.to_string(), invalid);
            assert_argument_error(invoke(&view, name, &body), name, key);
            if !optional {
                body.remove(key);
                assert_argument_error(invoke(&view, name, &body), name, key);
            }
        }
    }
}

fn assert_argument_error(result: Result<Value, Value>, command: &str, key: &str) {
    let err = result.expect_err("expected a Tauri argument decoding error");
    let prefix = format!("invalid args `{key}` for command `{command}`:");
    assert!(
        err.as_str().is_some_and(|s| s.starts_with(&prefix)),
        "{prefix} got {err}"
    );
}
