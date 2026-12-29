use super::*;
use connections::PortalProbeContext;

const BALANCE: &str = "https://gateway.fixture.test/balance";
const MODELS: &str = "https://gateway.fixture.test/v1/models";
const FOREIGN: &str = "https://gateway.fixture.test.other/balance";
const PORT: &str = "https://gateway.fixture.test:444/balance";

#[test]
fn concurrent_profile_reads_wait_for_short_contention_without_changing_the_route() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    let client = Client::Codex;
    let id = switch_with_entry(&engine, &f.home, client, &profile());
    let before = f.vault.0.lock().unwrap().clone();
    let hold_briefly = || {
        let guard = f
            .shared
            .try_acquire_lock(&f.home, "other", "refresh", "connection-read")
            .unwrap();
        // Do not charge thread startup on a busy CI host to the reader's retry window.
        let (ready, started) = std::sync::mpsc::sync_channel(0);
        let holder = std::thread::spawn(move || {
            ready.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(55));
            drop(guard);
        });
        started.recv().unwrap();
        holder
    };
    let holder = hold_briefly();
    let rows = engine.list_provider_profiles(&f.home, client).unwrap();
    holder.join().unwrap();
    assert!(rows.iter().any(|row| row.id == id && row.is_active));
    let holder = hold_briefly();
    let credential = engine
        .profile_balance_credential(&f.home, client, Some(&id), BALANCE)
        .unwrap()
        .unwrap();
    holder.join().unwrap();
    assert!(credential.key() == KEY);
    let holder = hold_briefly();
    let context = engine
        .portal_probe_context(&f.home, client, &[BALANCE])
        .unwrap();
    holder.join().unwrap();
    assert!(matches!(context, PortalProbeContext::Ready(_)));
    assert_eq!(
        engine.status(&f.home, client).unwrap().slot,
        Some(Slot::Provider)
    );
    assert!(*f.vault.0.lock().unwrap() == before);
}

#[test]
fn persistent_profile_lock_returns_contention_without_accessing_the_vault() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = ConnectionEngine {
        vault: &NoVaultReads,
        ..f.engine()
    };
    let _held = f
        .shared
        .try_acquire_lock(&f.home, "other", "switch", "connection-switch")
        .unwrap();
    assert!(matches!(
        engine.profile_balance_credential(&f.home, Client::Codex, None, BALANCE),
        Err(ConnectionError::Transaction(
            tx_engine::TxError::TargetLocked { .. }
        ))
    ));
}

#[test]
fn profile_balance_on_official_uses_only_an_eligible_library_row_in_list_order() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    let client = Client::Codex;
    let query = |id: Option<&str>| {
        engine
            .profile_balance_credential(&f.home, client, id, BALANCE)
            .unwrap()
    };
    assert!(query(None).is_none());
    // The legacy row is synthesized for the list. It must not be migrated on read.
    engine
        .save_provider(&f.home, client, &profile(), KEY)
        .unwrap();
    let rows = engine.list_provider_profiles(&f.home, client).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "profile-imported");
    let before = f.vault.0.lock().unwrap().clone();
    let imported = query(Some(&rows[0].id)).unwrap();
    assert!(imported.key() == KEY);
    assert_eq!(imported.identity(), query(None).unwrap().identity());
    assert!(query(Some("unknown")).is_none());
    assert!(engine
        .profile_balance_credential(&f.home, client, None, PORT)
        .unwrap()
        .is_none());
    assert!(*f.vault.0.lock().unwrap() == before);
    engine
        .save_provider(&f.home, client, &profile(), "fixture-rotated")
        .unwrap();
    assert_ne!(imported.identity(), query(None).unwrap().identity());
    engine
        .delete_provider_profile(&f.home, client, &rows[0].id)
        .unwrap();
    assert!(query(None).is_none());
    assert!(query(Some(&rows[0].id)).is_none());
    let mut foreign = profile();
    foreign.base_url = "https://gateway.fixture.test:444/v1".into();
    let save = |id: Option<&str>, p: &ProviderProfile, key: &str| {
        engine
            .save_provider_profile(&f.home, client, id, None, p, key)
            .unwrap()
    };
    let other = save(None, &foreign, "fixture-other");
    let a = save(None, &profile(), KEY);
    let b = save(None, &profile(), "fixture-new");
    assert!(query(Some(&other)).is_none());
    assert!(query(Some("unknown")).is_none());
    let first = query(None).unwrap();
    assert!(first.key() == KEY && first.permits_endpoint(BALANCE));
    assert_eq!(first.identity(), query(Some(&a)).unwrap().identity());
    assert!(query(Some(&b)).unwrap().key() == "fixture-new");
    save(Some(&a), &profile(), "fixture-new");
    let rotated = query(None).unwrap();
    assert_ne!(first.identity(), rotated.identity());
    assert_ne!(rotated.identity(), query(Some(&b)).unwrap().identity());
    engine.delete_provider_profile(&f.home, client, &a).unwrap();
    assert!(query(Some(&a)).is_none());
    assert_eq!(
        query(None).unwrap().identity(),
        query(Some(&b)).unwrap().identity()
    );
    assert_file(&f.home.join("config.toml"), CONFIG);
    assert_file(&f.home.join("auth.json"), AUTH);
}

#[test]
fn antigravity_portal_mirrors_the_latest_official_save_but_never_a_deleted_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    let client = Client::Antigravity;
    let mirror = |expected: &ProviderProfile, expected_key: &str| {
        engine
            .with_antigravity_portal_profile(&f.home, |slot, profile, key| {
                assert_eq!(slot, Slot::Official);
                assert!(profile == expected && key == expected_key);
            })
            .unwrap()
    };
    let first = profile();
    assert!(mirror(&first, KEY).is_none());
    let save = |profile: &ProviderProfile, key: &str| {
        engine
            .save_provider_with_entry(
                &f.home,
                client,
                profile,
                key,
                Some(connections::ProfileEntry {
                    id: None,
                    name: None,
                }),
            )
            .unwrap()
            .saved_profile_id
            .unwrap()
    };
    save(&first, KEY);
    assert!(mirror(&first, KEY).is_some());
    let second = ProviderProfile {
        model: "other-model".into(),
        ..first.clone()
    };
    let id = save(&second, "fixture-second");
    assert!(mirror(&second, "fixture-second").is_some());
    engine
        .delete_provider_profile(&f.home, client, &id)
        .unwrap();
    assert!(mirror(&second, "fixture-second").is_none());
}

#[test]
fn antigravity_portal_uses_the_applied_revision_during_a_pending_edit() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    let client = Client::Antigravity;
    let applied = profile();
    let id = switch_with_entry(&engine, &f.home, client, &applied);
    let mirror = || {
        engine
            .with_antigravity_portal_profile(&f.home, |slot, profile, key| {
                assert_eq!(slot, Slot::Provider);
                assert!(profile == &applied && key == KEY);
            })
            .unwrap()
    };
    assert!(mirror().is_some());
    for entry_id in [None, Some(id.as_str())] {
        let mut edited = applied.clone();
        edited.model = "draft-model".into();
        engine
            .save_provider_with_entry(
                &f.home,
                client,
                &edited,
                "fixture-draft",
                Some(connections::ProfileEntry {
                    id: entry_id,
                    name: Some("edit"),
                }),
            )
            .unwrap();
        assert!(mirror().is_some());
    }
    engine
        .delete_provider_profile(&f.home, client, &id)
        .unwrap();
    assert!(mirror().is_none());
}

#[test]
fn profile_balance_on_gateway_uses_the_applied_revision_even_after_an_edit() {
    for client in [Client::Codex, Client::ClaudeDesktop, Client::Antigravity] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let engine = f.engine();
        let p = profile();
        let id = switch_with_entry(&engine, &f.home, client, &p);
        let query = |id: Option<&str>, endpoint: &str| {
            engine
                .profile_balance_credential(&f.home, client, id, endpoint)
                .unwrap()
        };
        let applied = query(None, BALANCE).unwrap();
        assert!(applied.key() == KEY);
        assert_eq!(
            query(Some(&id), BALANCE).unwrap().identity(),
            applied.identity()
        );
        let duplicate = engine
            .save_provider_profile(&f.home, client, None, Some("copy"), &p, KEY)
            .unwrap();
        assert!(query(Some(&duplicate), BALANCE).is_none());
        let mut edited = p.clone();
        edited.base_url = "https://gateway.fixture.test:444/v1".into();
        let entry = Some(connections::ProfileEntry {
            id: Some(&id),
            name: Some("A"),
        });
        engine
            .save_provider_with_entry(&f.home, client, &edited, "fixture-new", entry)
            .unwrap();
        assert!(query(Some(&id), PORT).is_none());
        assert!(query(Some(&duplicate), BALANCE).is_none());
        assert!(query(Some(&id), BALANCE).unwrap().key() == KEY);
        assert_eq!(query(None, BALANCE).unwrap().identity(), applied.identity());
        engine
            .delete_provider_profile(&f.home, client, &duplicate)
            .unwrap();
        assert!(engine
            .delete_provider_profile(&f.home, client, &id)
            .is_err());
        assert!(query(Some(&id), BALANCE).unwrap().key() == KEY);
        assert_eq!(
            select_on(&engine, &f.home, client, official()),
            Slot::Official
        );
        engine
            .delete_provider_profile(&f.home, client, &id)
            .unwrap();
        assert!(query(None, BALANCE).is_none());
        assert!(query(Some(&id), BALANCE).is_none());
    }
}

struct NoVaultReads;
impl CredentialVault for NoVaultReads {
    fn get(&self, _: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        panic!("unexpected vault read")
    }
    fn put(&self, _: &str, _: &[u8]) -> Result<(), ConnectionError> {
        panic!("unexpected vault write")
    }
    fn remove(&self, _: &str) -> Result<(), ConnectionError> {
        panic!("unexpected vault removal")
    }
}

#[test]
fn codex_probes_bind_live_slot_authority_key_and_revision_without_leaking_them() {
    use PortalProbeContext::*;
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    let no_vault = ConnectionEngine {
        vault: &NoVaultReads,
        ..f.engine()
    };
    let never_read = |urls: &[&str]| {
        no_vault
            .portal_probe_context(&f.home, Client::Codex, urls)
            .unwrap()
    };
    let context = || {
        engine
            .portal_probe_context(&f.home, Client::Codex, &[BALANCE, MODELS, FOREIGN, PORT])
            .unwrap()
    };
    assert!(matches!(never_read(&[BALANCE]), Official));
    let config = f.home.join("config.toml");
    fs::write(&config, "model_provider = 'external'\n[model_providers.external]\nbase_url = 'https://gateway.fixture.test/v1'\nexperimental_bearer_token = 'unmanaged-fixture'\n").unwrap();
    assert!(matches!(never_read(&[BALANCE]), Unavailable));
    fs::write(&config, CONFIG).unwrap();
    assert!(!f.shared.base_dir().exists());
    f.select(Selection::Provider(&profile(), KEY));
    assert!(matches!(never_read(&[]), Unavailable));
    assert!(matches!(
        never_read(&[FOREIGN, PORT, "http://gateway.fixture.test/v1"]),
        Unavailable
    ));
    assert!(matches!(
        no_vault
            .portal_probe_context(&f.home, Client::ClaudeCode, &[BALANCE])
            .unwrap(),
        Unavailable
    ));
    let Ready(first) = context() else {
        panic!("expected a managed provider")
    };
    assert!(first.key() == KEY);
    assert!(first.permits_endpoint(BALANCE) && first.permits_endpoint(MODELS));
    assert!(!first.permits_endpoint(FOREIGN) && !first.permits_endpoint(PORT));
    assert!(!first.permits_endpoint("https://gateway.fixture.test/other"));
    let debug = format!("{first:?}");
    assert!(
        !debug.contains(KEY)
            && !debug.contains(first.identity())
            && !debug.contains("fixture.test")
    );

    let applied = fs::read_to_string(&config).unwrap();
    // A settled provider probe has no dependency on a readable subscription auth file.
    let auth = f.home.join("auth.json");
    let previous_auth = f.home.join("fixture-auth-backup");
    fs::rename(&auth, &previous_auth).unwrap();
    fs::create_dir(&auth).unwrap();
    assert!(matches!(context(), Ready(_)));
    fs::remove_dir(&auth).unwrap();
    fs::rename(previous_auth, auth).unwrap();
    // Missing is a positive observation on an otherwise intact CCA route.
    fs::write(&config, applied.replace(KEY, "")).unwrap();
    assert!(matches!(context(), MissingKey));
    fs::write(&config, applied.replace(KEY, "unknown-replacement")).unwrap();
    assert!(matches!(context(), Unavailable));
    fs::write(
        &config,
        applied.replace("gateway.fixture.test", "different.example"),
    )
    .unwrap();
    assert!(matches!(never_read(&[BALANCE]), Unavailable));
    fs::write(&config, applied.replace("/v1", "/other-tenant/v1")).unwrap();
    assert!(matches!(context(), Unavailable));
    fs::write(
        &config,
        format!("profile=\"other\"\n{applied}\n[profiles.other]\nmodel_provider=\"openai\""),
    )
    .unwrap();
    assert!(engine
        .portal_probe_context(&f.home, Client::Codex, &[BALANCE])
        .is_err());
    fs::write(&config, &applied).unwrap();
    let held = f
        .shared
        .try_acquire_lock(&f.home, "other", "p1", "switch")
        .unwrap();
    assert!(no_vault
        .portal_probe_context(&f.home, Client::Codex, &[BALANCE])
        .is_err());
    drop(held);
    let audit_count = f.audit.0.borrow().len();
    let pending = f
        .shared
        .install_dir_for(&f.home)
        .unwrap()
        .1
        .join("connection-codex/pending.json");
    fs::write(&pending, b"{}").unwrap();
    assert!(matches!(never_read(&[BALANCE]), Unavailable));
    fs::remove_file(pending).unwrap();
    assert_eq!(f.audit.0.borrow().len(), audit_count);
    assert_file(&f.home.join("auth.json"), AUTH);
    f.select(official());
    assert!(matches!(never_read(&[BALANCE]), Official));
    f.select(Selection::SavedProvider);
    let Ready(reopened) = context() else {
        panic!("expected reopened provider")
    };
    assert_ne!(first.identity(), reopened.identity());
    let backup = std::mem::take(&mut *f.vault.0.lock().unwrap());
    assert!(engine
        .portal_probe_context(&f.home, Client::Codex, &[BALANCE])
        .is_err());
    *f.vault.0.lock().unwrap() = backup;
    f.select(Selection::Provider(&profile(), "fixture-replacement"));
    let Ready(rotated) = context() else {
        panic!("expected rotated provider")
    };
    assert_ne!(reopened.identity(), rotated.identity());
    assert!(rotated.key() == "fixture-replacement");
}

#[test]
fn claude_probes_require_a_selected_static_gateway_and_never_forward_an_opaque_token() {
    use PortalProbeContext::*;
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    fs::create_dir(&f.home).unwrap();
    let engine = f.engine();
    let client = Client::ClaudeDesktop;
    let select = |selection| {
        let preview = engine.preview(&f.home, client, selection).unwrap();
        engine
            .confirm(&f.home, client, selection, &preview.confirmation, CLOSED)
            .unwrap()
    };
    let context = || {
        engine
            .portal_probe_context(&f.home, client, &[BALANCE, PORT])
            .unwrap()
    };
    assert!(matches!(context(), Official));
    let provider = profile();
    select(Selection::Provider(&provider, KEY));
    let Ready(credential) = context() else {
        panic!("expected owned desktop route")
    };
    assert!(credential.key() == KEY && !credential.permits_endpoint(PORT));
    let gateway = f.home.join(connections::profiles::paths(client)[0]);
    let meta = f.home.join("configLibrary/_meta.json");
    let settings = f.home.join("claude_desktop_config.json");
    let applied: serde_json::Value = serde_json::from_slice(&fs::read(&gateway).unwrap()).unwrap();
    let write = |path: &Path, value| fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
    for (field, value) in [
        ("inferenceGatewayApiKey", "native-opaque-value"),
        ("inferenceGatewayAuthScheme", "other-scheme"),
        ("inferenceGatewayBaseUrl", "https://unrelated.example"),
    ] {
        let mut changed = applied.clone();
        changed[field] = value.into();
        write(&gateway, changed);
        assert!(matches!(context(), Unavailable));
    }
    let mut empty = applied.clone();
    empty
        .as_object_mut()
        .unwrap()
        .remove("inferenceGatewayApiKey");
    write(&gateway, empty);
    assert!(matches!(context(), MissingKey));
    write(&gateway, applied);
    let active = fs::read(&meta).unwrap();
    fs::write(&meta, br#"{"appliedId":"other","entries":[]}"#).unwrap();
    assert!(matches!(context(), Unavailable));
    fs::write(&meta, active).unwrap();
    let old_settings = fs::read(&settings).unwrap();
    fs::write(&settings, br#"{"deploymentMode":"1p"}"#).unwrap();
    assert!(matches!(context(), Unavailable));
    fs::write(settings, old_settings).unwrap();
    select(official());
    assert!(matches!(context(), Official));
}
