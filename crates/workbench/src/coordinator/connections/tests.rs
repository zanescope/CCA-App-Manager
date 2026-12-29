use super::*;
use crate::{audit_store::AuditStore, path_guard::PathGuard, SharedStateRoot};
use connections::SecretBytes;
use std::{collections::BTreeMap, fs, sync::Mutex};

#[derive(Default)]
pub(crate) struct MemoryVault(
    pub(crate) Mutex<BTreeMap<String, Vec<u8>>>,
    pub(super) std::sync::atomic::AtomicBool,
);

impl CredentialVault for MemoryVault {
    fn get(&self, id: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .map(SecretBytes::new))
    }

    fn put(&self, id: &str, value: &[u8]) -> Result<(), ConnectionError> {
        self.0.lock().unwrap().insert(id.into(), value.to_vec());
        Ok(())
    }

    fn remove(&self, id: &str) -> Result<(), ConnectionError> {
        if id.ends_with("-intent") && self.1.swap(false, std::sync::atomic::Ordering::SeqCst) {
            return Err(ConnectionError::Busy);
        }
        self.0.lock().unwrap().remove(id);
        Ok(())
    }
}

struct Fixture {
    dir: PathBuf,
    home: PathBuf,
    coordinator: OperationCoordinator,
}

impl Fixture {
    fn new() -> Self {
        let temp = std::env::temp_dir();
        #[cfg(target_os = "macos")]
        let temp = temp.canonicalize().unwrap();
        let dir = temp.join(tx_engine::next_tx_id("cca-connection-workbench"));
        let home = dir.join("codex-home");
        fs::create_dir_all(&home).unwrap();
        let guard = PathGuard::empty();
        guard.allow_root(&home).unwrap();
        let coordinator = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(dir.join("state")),
            guard,
            AuditStore::open(dir.join("audit.jsonl")),
            "test",
        )
        .with_codex_config_path(home.join("config.toml"));
        Self {
            dir,
            home,
            coordinator,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn active_copy_binds_receipts_and_protects_the_selected_plugin_directory() {
    let f = Fixture::new();
    let coordinator = &f.coordinator;
    let roots: Vec<_> = ["system", "portable"]
        .iter()
        .map(|name| {
            let path = f.dir.join(name);
            fs::create_dir_all(&path).unwrap();
            crate::path_guard::DetectedRoot {
                app: "codex".into(),
                path,
                read_only: *name == "system",
            }
        })
        .collect();
    coordinator
        .path_guard
        .set_scan(roots.clone(), vec![])
        .unwrap();
    let before = coordinator.connection_binding(Client::Codex).unwrap();
    assert!(coordinator
        .require_active_root("codex", &roots[0].path)
        .is_ok());
    assert!(coordinator
        .require_active_root("codex", &roots[1].path)
        .is_err());
    let guard = coordinator.hold_selection("codex-desktop").unwrap();
    assert!(coordinator.lock_selection_change("codex").is_err());
    assert!(coordinator.lock_selection_change("claude").is_ok());
    drop(guard);
    let _switch = coordinator.lock_selection_change("codex").unwrap();
    coordinator
        .path_guard
        .set_scan(roots.iter().rev().cloned().collect(), vec![])
        .unwrap();
    assert_ne!(
        coordinator.connection_binding(Client::Codex).unwrap(),
        before
    );
    assert!(coordinator
        .require_active_root("codex", &roots[0].path)
        .is_err());
    assert!(coordinator
        .require_active_root("codex", &roots[1].path)
        .is_ok());
}

#[test]
fn claude_native_portal_never_selects_or_shares_the_store_profile() {
    let f = Fixture::new();
    let dirs = windows_desktop_homes(
        &f.dir.join("local"),
        &f.dir.join("roaming"),
        Some("Claude_example123456"),
    );
    let native = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(f.dir.join("state")),
        PathGuard::new(),
        AuditStore::open(f.dir.join("native-audit.jsonl")),
        "fixture",
    )
    .with_unpacked_claude_host();
    let bound = native.claude_packaged(native.active_root("claude").as_ref());
    assert_eq!(bound, Some(false));
    assert_eq!(f.coordinator.claude_packaged(None), None);
    fs::create_dir_all(&dirs[1]).unwrap();
    assert_eq!(
        desktop_home_for_installation(&dirs, bound)
            .unwrap()
            .as_ref(),
        Some(&dirs[0])
    );
    assert!(!dirs[0].exists());
    fs::create_dir_all(&dirs[0]).unwrap();
    assert_eq!(
        desktop_home_for_installation(&dirs, bound)
            .unwrap()
            .as_ref(),
        Some(&dirs[0])
    );
    assert_eq!(
        desktop_home_for_installation(&dirs, None).unwrap_err().code,
        ErrorCode::ManualReviewRequired
    );
    fs::create_dir_all(&dirs[2]).unwrap();
    assert!(desktop_home_for_installation(&dirs, bound).is_err());
}

#[test]
fn claude_packaged_and_normal_configuration_are_resolved_separately() {
    let f = Fixture::new();
    let dirs = windows_desktop_homes(
        &f.dir.join("local"),
        &f.dir.join("roaming"),
        Some("Claude_example123456"),
    );
    assert!(dirs[3].ends_with("Packages/Claude_example123456/LocalCache/Roaming/Claude-3p"));
    for i in [0, 3] {
        fs::create_dir_all(&dirs[i]).unwrap();
    }
    assert_eq!(
        desktop_home_for_installation(&dirs, Some(false))
            .unwrap()
            .as_ref(),
        Some(&dirs[0])
    );
    assert_eq!(
        desktop_home_for_installation(&dirs, Some(true))
            .unwrap()
            .as_ref(),
        Some(&dirs[3])
    );
    assert!(desktop_home_for_installation(&dirs, None).is_err());
    fs::create_dir_all(&dirs[2]).unwrap();
    assert!(desktop_home_for_installation(&dirs, Some(false)).is_err());
    assert!(desktop_home_for_installation(&dirs, Some(true)).is_ok());
}

#[test]
fn codex_localization_and_connection_recovery_exclude_each_others_unfinished_work() {
    let fixture = Fixture::new();
    let c = &fixture.coordinator;
    let home_lock = c
        .shared_state
        .try_acquire_lock(&fixture.home, "other", "test-home-lock", "localize")
        .unwrap();
    let state = home_lock.install_state_dir();
    let official = Selection::Official(connections::OfficialProfile);
    let policy = EndpointPolicy::default();
    fs::write(state.join("active-shared-tx.json"), b"{}").unwrap();
    assert_eq!(
        c.preview_connection_switch(Client::Codex, official, &policy)
            .unwrap_err()
            .code,
        ErrorCode::ManualReviewRequired
    );
    fs::remove_file(state.join("active-shared-tx.json")).unwrap();

    // Fail the reverse direction before any localization/uninstall reconciliation or file writes.
    let dir = state.join("connection-codex");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("pending.json"), b"{}").unwrap();
    let err = c
        .reconcile_shared_codex_config_wal_under_lock(&home_lock, None, true, None)
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ManualReviewRequired);
    assert!(!fixture.home.join("config.toml").exists());
    assert!(dir.join("pending.json").is_file());
    fs::remove_file(dir.join("pending.json")).unwrap();
    let preview = c
        .preview_connection_switch(Client::Codex, official, &policy)
        .unwrap();
    assert!(preview.files.is_empty());
    assert_eq!(preview.to, Slot::Official);
}

#[test]
fn connection_guard_blocks_native_claude_and_named_clis_and_scanned_codex_helpers() {
    let fixture = Fixture::new();
    let c = &fixture.coordinator;
    let codex = fixture.dir.join("portable");
    let gui = codex.join("app").join("ChatGPT.exe");
    fs::create_dir_all(gui.parent().unwrap()).unwrap();
    fs::write(&gui, []).unwrap();
    c.path_guard
        .set_scan(
            vec![crate::path_guard::DetectedRoot {
                app: "codex".into(),
                path: codex,
                read_only: false,
            }],
            vec![],
        )
        .unwrap();

    let named = |name: &str, path| {
        Snapshot(vec![ActiveProcessInfo {
            name: name.to_owned(),
            executable_path: path,
        }])
    };
    for probe in [
        named("claude-code.exe", None),
        named("claude", None),
        named(
            "2.1.47",
            Some(fixture.dir.join("share/claude/versions/2.1.47")),
        ),
    ] {
        assert_eq!(
            c.connection_client_closed(Client::ClaudeCode, &probe)
                .unwrap_err()
                .code,
            ErrorCode::ProcessRunning
        );
    }
    for probe in [
        named("codex", None),
        named("ChatGPT.exe", Some(gui)),
        named("ChatGPT.exe", None),
        named(
            "ChatGPT.exe",
            Some(
                fixture
                    .dir
                    .join("WindowsApps/OpenAI.Codex_1.2_x64/app/ChatGPT.exe"),
            ),
        ),
    ] {
        assert_eq!(
            c.connection_client_closed(Client::Codex, &probe)
                .unwrap_err()
                .code,
            ErrorCode::ProcessRunning
        );
    }
    c.connection_client_closed(Client::ClaudeCode, &named("node.exe", None))
        .unwrap();
    // LocalSystem CoworkVMService (`cowork-svc.exe`) stays running after Claude Desktop exits
    // and must NOT block saving Claude Desktop / Claude Code connection profiles.
    c.connection_client_closed(Client::ClaudeDesktop, &named("cowork-svc.exe", None))
        .unwrap();
    c.connection_client_closed(Client::ClaudeCode, &named("cowork-svc.exe", None))
        .unwrap();
    assert_eq!(
        c.connection_client_closed(Client::ClaudeDesktop, &named("Claude.exe", None))
            .unwrap_err()
            .code,
        ErrorCode::ProcessRunning
    );
    c.connection_client_closed(
        Client::Codex,
        &named(
            "ChatGPT.exe",
            Some(fixture.dir.join("standalone/ChatGPT.exe")),
        ),
    )
    .unwrap();
}

#[test]
fn switch_blocks_exit_before_creating_the_pending_marker_or_backups() {
    let f = Fixture::new();
    let c = &f.coordinator;
    let policy = EndpointPolicy {
        allowed_hosts: ["gateway.example".into()].into_iter().collect(),
        ..Default::default()
    };
    let vault = MemoryVault::default();
    let profile = serde_json::from_value(serde_json::json!({
        "base_url":"https://gateway.example", "model":"fixture"
    }))
    .unwrap();
    let selection = Selection::Provider(&profile, "test-provider-fixture");
    let preview = c
        .preview_connection_with_services(Client::Codex, selection, &policy, &vault)
        .unwrap();
    let (_, root) = c.shared_state.install_dir_for(&f.home).unwrap();
    let pending = root.join("connection-codex/pending.json");
    let observed = std::sync::Arc::new(Mutex::new(Vec::new()));
    let capture = observed.clone();
    c.operation_tracker.set_phase_observer(Some(
        move |snapshot: &crate::operation_guard::ActiveOperationSnapshot,
              policy: &crate::QuitPolicy| {
            if snapshot.phase == OperationPhase::Committing {
                capture.lock().unwrap().push((
                    pending.exists(),
                    matches!(policy, crate::QuitPolicy::Block { .. }),
                ));
            }
        },
    ));
    c.confirm_connection_with_services(
        Client::Codex,
        selection,
        &policy,
        &preview.confirmation,
        &vault,
        &Snapshot(Vec::new()),
    )
    .unwrap();
    assert_eq!(*observed.lock().unwrap(), vec![(false, true)]);
}

#[cfg(windows)]
#[test]
fn handoff_refuses_gateway_sync_and_keeps_the_route_and_config_absent() {
    let f = Fixture::new();
    let home = f.dir.join("config");
    let c = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(f.dir.join("state")),
        PathGuard::empty(),
        AuditStore::open(f.dir.join("gateway-audit.jsonl")),
        "fixture",
    )
    .with_antigravity_route_mirror(true)
    .with_antigravity_host(home.clone(), Box::<MemoryVault>::default());
    let profile = serde_json::from_value(serde_json::json!({
        "base_url":"https://gateway.example", "model":"fixture"
    }))
    .unwrap();
    let _reservation = c.operation_tracker.reserve_update_exit().unwrap();
    let vault = MemoryVault::default();
    let policy = EndpointPolicy::default();
    assert!(c
        .sync_antigravity_portal_route_from_profile("official", &profile, "fixture-key", false)
        .is_err());
    c.sync_installed_antigravity_portal(&policy, &vault);
    assert!(c
        .sync_antigravity_portal_from_saved_with_services(&policy, &vault, false)
        .is_err());
    assert!(c
        .sync_claude_desktop_dormant_provider_with_services(&policy, &vault)
        .is_err());
    assert!(!c.antigravity_portal_route_state_path().exists());
    assert!(!home.exists());
    assert!(!c.shared_state.base_dir().exists());
}

#[test]
fn connection_commit_gate_preserves_the_ipc_cancel_and_process_error_codes() {
    for error in [
        WorkbenchError::cancelled(),
        WorkbenchError::new(ErrorCode::ProcessRunning, "client running"),
    ] {
        let expected = error.code;
        let wrapped = ConnectionError::Transaction(tx_engine::TxError::CommitGate(Box::new(
            gate_error(error),
        )));
        assert_eq!(WorkbenchError::from(wrapped).code, expected);
    }
}

#[test]
fn windows_gateway_roots_reuse_the_only_live_location_without_shadowing_old_profiles() {
    let fixture = Fixture::new();
    let local = fixture.dir.join("Local");
    let roaming = fixture.dir.join("Roaming");
    let candidates = windows_desktop_homes(&local, &roaming, Some("Claude_example123456"));
    assert_eq!(
        select_desktop_home(&candidates).unwrap(),
        Some(local.join("Claude-3p"))
    );
    assert!(!local.exists());
    for historical in &candidates[1..] {
        fs::create_dir_all(historical).unwrap();
        assert_eq!(
            select_desktop_home(&candidates).unwrap().as_ref(),
            Some(historical)
        );
        assert!(!candidates[0].exists());
        fs::create_dir_all(&candidates[0]).unwrap();
        assert_eq!(
            select_desktop_home(&candidates).unwrap_err().code,
            ErrorCode::ManualReviewRequired
        );
        fs::remove_dir(&candidates[0]).unwrap();
        fs::remove_dir(historical).unwrap();
    }
    fs::create_dir_all(local.join("Claude")).unwrap();
    assert_eq!(
        select_desktop_home(&candidates).unwrap(),
        Some(local.join("Claude-3p"))
    );
}

#[test]
fn pending_provider_commit_recovers_only_under_an_authorizing_current_flavor_policy() {
    use std::cell::Cell;

    let fixture = Fixture::new();
    let c = &fixture.coordinator;
    let vault = MemoryVault::default();
    let stopped = Snapshot(Vec::new());
    let deny = EndpointPolicy::default();
    let allow = EndpointPolicy {
        allowed_hosts: ["gateway.example".into()].into_iter().collect(),
        ..Default::default()
    };
    let profile = connections::ProviderProfile {
        base_url: "https://gateway.example".into(),
        model: "fixture".into(),
        opus_model: None,
        sonnet_model: None,
        haiku_model: None,
        subagent_model: None,
        wire_protocol: None,
        context_window: None,
    };
    let provider = Selection::Provider(&profile, "test-provider-fixture");
    let engine = c.connection_engine(&allow, &vault);
    let preview = engine
        .preview(&fixture.home, Client::Codex, provider)
        .unwrap();
    let committed = Cell::new(false);
    let closed = || {
        if committed.get() {
            Err(ConnectionError::Busy)
        } else {
            Ok(())
        }
    };
    assert!(engine
        .confirm_with_gate(
            &fixture.home,
            Client::Codex,
            provider,
            &preview.confirmation,
            &closed,
            &|| {
                committed.set(true);
                Ok(())
            }
        )
        .is_err());
    assert!(committed.get());
    assert!(c
        .recover_connection_with_services(Client::Codex, &deny, &vault, &stopped)
        .is_err());
    assert!(!fixture.home.join("config.toml").exists());
    assert_eq!(
        c.recover_connection_with_services(Client::Codex, &allow, &vault, &stopped)
            .unwrap(),
        Slot::Provider
    );
    assert!(fs::read_to_string(fixture.home.join("config.toml"))
        .unwrap()
        .contains("gateway.example"));
}

#[test]
fn handoff_refuses_profile_mutations_but_leaves_read_only_access() {
    let fixture = Fixture::new();
    let c = &fixture.coordinator;
    let vault = MemoryVault::default();
    let allow = EndpointPolicy {
        allowed_hosts: ["gateway.example".into()].into_iter().collect(),
        ..Default::default()
    };
    let profile = connections::ProviderProfile {
        base_url: "https://gateway.example".into(),
        model: "fixture".into(),
        opus_model: None,
        sonnet_model: None,
        haiku_model: None,
        subagent_model: None,
        wire_protocol: None,
        context_window: None,
    };
    let provider = Selection::Provider(&profile, "test-provider-fixture");
    let writes = std::sync::Arc::new(Mutex::new(Vec::new()));
    let tracker = &c.operation_tracker;
    let observed = writes.clone();
    tracker.set_phase_observer(Some(
        move |snapshot: &crate::operation_guard::ActiveOperationSnapshot,
              policy: &crate::QuitPolicy| {
            if let Some(progress) = &snapshot.progress {
                assert_eq!(progress.phase, OperationPhase::Committing);
                assert!(!progress.cancellable);
                assert!(matches!(policy, crate::QuitPolicy::Block { .. }));
                observed
                    .lock()
                    .unwrap()
                    .push(progress.operation_kind.clone());
            }
        },
    ));
    let id = c
        .import_provided_profile(Client::Codex, provider, None, &allow, &vault)
        .unwrap();
    let before = vault.0.lock().unwrap().clone();
    let reservation = c.operation_tracker.reserve_update_exit().unwrap();
    let deleted = c.delete_connection_profile(Client::Codex, &id, &allow, &vault);
    let new = Selection::Provider(&profile, "other-test-provider-fixture");
    let imported = c.import_provided_profile(Client::Codex, new, None, &allow, &vault);
    let saved = c.save_connection_provider_with_services(Client::Codex, new, &allow, &vault);
    let intact = before == *vault.0.lock().unwrap();
    let rows = c
        .list_connection_profiles(Client::Codex, &allow, &vault)
        .unwrap();
    assert!(deleted.is_err());
    assert!(imported.is_err());
    assert!(saved.is_err());
    assert!(intact);
    assert_eq!(rows[0].id, id);
    drop(reservation);
    c.delete_connection_profile(Client::Codex, &id, &allow, &vault)
        .unwrap();
    assert!(c
        .list_connection_profiles(Client::Codex, &allow, &vault)
        .unwrap()
        .is_empty());
    c.save_connection_provider_with_services(Client::Codex, new, &allow, &vault)
        .unwrap();
    assert_eq!(
        *writes.lock().unwrap(),
        ["connection-import", "connection-delete", "connection-save"]
    );
    assert!(tracker.reserve_update_exit().is_ok());
}

#[test]
fn interrupted_delete_retires_the_original_draft_without_recovering_a_switch() {
    #[derive(Default)]
    struct Interrupted {
        data: MemoryVault,
        fail: std::sync::atomic::AtomicBool,
    }
    impl CredentialVault for Interrupted {
        fn get(&self, id: &str) -> Result<Option<SecretBytes>, ConnectionError> {
            self.data.get(id)
        }
        fn put(&self, id: &str, value: &[u8]) -> Result<(), ConnectionError> {
            if id.ends_with("-provider-library")
                && self.fail.swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                return Err(ConnectionError::VaultFull);
            }
            self.data.put(id, value)
        }
        fn remove(&self, id: &str) -> Result<(), ConnectionError> {
            self.data.remove(id)
        }
    }
    let f = Fixture::new();
    let c = &f.coordinator;
    let policy = EndpointPolicy {
        allowed_hosts: ["gateway.example".into()].into_iter().collect(),
        ..Default::default()
    };
    let vault = Interrupted::default();
    let profile = serde_json::from_value(serde_json::json!({
        "base_url":"https://gateway.example", "model":"fixture"
    }))
    .unwrap();
    let client = Client::Codex;
    let engine = c.connection_engine(&policy, &vault);
    let id = engine
        .save_provider_with_entry(
            &f.home,
            client,
            &profile,
            "test-provider-fixture",
            Some(connections::ProfileEntry {
                id: None,
                name: Some("fixture"),
            }),
        )
        .unwrap()
        .saved_profile_id
        .unwrap();
    let home = engine.portal_home_id(&f.home, client).unwrap();
    let check = "local-only";
    let key = format!(
        "{}-pending",
        crate::coordinator::portal_verification_slot(&c.flavor_id, "codex", check)
    );
    let state = c
        .shared_state
        .install_dir_for(&f.home)
        .unwrap()
        .1
        .join("connection-codex");
    let active: serde_json::Value =
        serde_json::from_slice(&fs::read(state.join("current.json")).unwrap()).unwrap();
    let draft = serde_json::to_vec(&serde_json::json!({
       "home":home, "generation":active["provider"], "id":tx_engine::sha256_hex(b"original"), "key":"fixture-draft"
    })).unwrap();
    fs::write(
        c.shared_state.base_dir().join("portal-edit-codex.lock"),
        b"",
    )
    .unwrap();
    vault.put(&key, &draft).unwrap();
    let captured = c
        .portal_draft_before_switch(client, check, &policy, &vault)
        .unwrap()
        .unwrap();
    vault.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(c
        .delete_connection_profile_with_draft(client, &id, &policy, &vault, Some(&captured))
        .is_err());
    drop(captured);
    assert!(state.join("library-publish.json").exists());
    assert!(!state.join("pending.json").exists());
    assert_eq!(
        c.recover_connection_with_commit(client, &policy, &vault, &Snapshot(vec![]))
            .unwrap(),
        (Slot::Official, false)
    );
    assert!(engine
        .list_provider_profiles(&f.home, client)
        .unwrap()
        .is_empty());
    assert!(vault.get(&key).unwrap().is_none());
}

#[test]
fn pending_portal_draft_protects_the_window_after_a_switch_until_retirement() {
    let fixture = Fixture::new();
    let c = &fixture.coordinator;
    let vault = MemoryVault::default();
    let policy = EndpointPolicy::default();
    let home = c
        .connection_engine(&policy, &vault)
        .portal_home_id(&fixture.home, Client::Codex)
        .unwrap();
    let path = c.shared_state.base_dir().join("portal-edit-codex.lock");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"").unwrap();
    let check = "local-only";
    let key = format!(
        "{}-pending",
        crate::coordinator::portal_verification_slot(&c.flavor_id, "codex", check)
    );
    let capture = || {
        c.portal_draft_before_switch(Client::Codex, check, &policy, &vault)
            .unwrap()
    };
    assert!(capture().is_none());
    assert!(c.operation_tracker.reserve_update_exit().is_ok());
    vault
        .put(
            &key,
            format!(r#"{{"home":"{home}","generation":1}}"#).as_bytes(),
        )
        .unwrap();
    let draft = capture().unwrap();
    let operation = c.operation_tracker.snapshot().progress.unwrap();
    assert_eq!(operation.operation_kind, "connection-draft-retirement");
    assert!(!operation.cancellable);
    assert_eq!(
        c.operation_tracker.cancel(&operation.operation_id),
        crate::operation_guard::CancelOutcome::PastBoundary
    );
    {
        let nested = c
            .operation_tracker
            .try_enter("connection-switch", "inner", OperationPhase::Preparing)
            .unwrap();
        let state = c.operation_tracker.snapshot();
        assert_eq!(state.active_count, 2);
        assert_eq!(state.phase, OperationPhase::Committing);
        assert!(matches!(
            c.evaluate_quit_policy(false, false),
            crate::QuitPolicy::Block { .. }
        ));
        let inner = state
            .operations
            .iter()
            .find(|op| op.operation_kind == "connection-switch")
            .unwrap();
        assert_eq!(
            c.operation_tracker.cancel(&inner.operation_id),
            crate::operation_guard::CancelOutcome::Accepted
        );
        assert!(nested.transition(OperationPhase::Committing).is_err());
    }
    assert_eq!(c.operation_tracker.snapshot().active_count, 1);
    assert!(fs::File::options()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap()
        .try_lock()
        .is_ok());
    assert!(c.operation_tracker.reserve_update_exit().is_err());
    drop(draft);
    assert!(c.operation_tracker.reserve_update_exit().is_ok());
    assert!(vault.get(&key).unwrap().is_some());
    capture().unwrap().retire(&vault).unwrap();
    assert!(vault.get(&key).unwrap().is_none());
    assert!(c.operation_tracker.reserve_update_exit().is_ok());
}
