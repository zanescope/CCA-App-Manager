//! Retirement must follow the deleted account across staging, publication and replay.
use super::*;

fn retains_active_draft_when_only_staged_row_is_removed(client: Client) {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let id = switch_with_entry(&e, &f.home, client, &profile());
    let target = e.portal_key_target(&f.home, client).unwrap();
    assert!(target.live());
    assert_eq!(target.profile_id(), Some(id.as_str()));
    let slot = format!("portal-verification-{}-pending", "3".repeat(64));
    let raw = serde_json::to_vec(&serde_json::json!({
        "home":target.home_id(), "generation":target.generation(),
        "binding":target.revision(), "id":tx_engine::sha256_hex(b"draft"),
        "owner":42, "owner_started_at":1234, "key":ROTATED_KEY, "models":null
    }))
    .unwrap();
    let digest = tx_engine::sha256_hex(&raw);
    f.vault.put(&slot, &raw).unwrap();
    let staged = ProviderProfile {
        model: "staged-model".into(),
        ..profile()
    };
    let b = save(&f, client, None, &staged, "unrelated-fixture-key", "B");
    assert!(e.status(&f.home, client).unwrap().has_staged_provider);
    e.delete_provider_with_draft(&f.home, client, &b, Some((&slot, &digest)), |_| Ok(()))
        .unwrap();
    let unchanged = e.portal_key_target(&f.home, client).unwrap();
    assert!(unchanged.live());
    assert_eq!(unchanged.profile_id(), Some(id.as_str()));
    assert!(unchanged.home_id() == target.home_id());
    assert!(unchanged.generation() == target.generation());
    assert!(unchanged.revision() == target.revision());
    assert!(
        f.vault
            .get(&slot)
            .unwrap()
            .is_some_and(|bytes| bytes.as_slice() == raw),
        "unchanged live draft lost after deleting unrelated staged row"
    );
}
#[test]
fn staged_delete_codex() {
    retains_active_draft_when_only_staged_row_is_removed(Client::Codex);
}
#[test]
fn staged_delete_claude() {
    retains_active_draft_when_only_staged_row_is_removed(Client::ClaudeDesktop);
}
#[test]
fn staged_delete_antigravity() {
    retains_active_draft_when_only_staged_row_is_removed(Client::Antigravity);
}

#[test]
fn claude_deleted_dormant_not_restored_on_other_return() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let client = Client::ClaudeDesktop;
    let e = f.engine();
    let gateway = f.home.join(DESKTOP_GATEWAY);
    let a = save(&f, client, None, &profile(), ROTATED_KEY, "dormant");
    assert!(json_file(&gateway)["inferenceGatewayApiKey"] == ROTATED_KEY);
    let b = switch_with_entry(&e, &f.home, client, &profile());
    assert!(json_file(&gateway)["inferenceGatewayApiKey"] == KEY);
    e.delete_provider_profile(&f.home, client, &a).unwrap();
    let remaining = e.list_provider_profiles(&f.home, client).unwrap();
    assert!(remaining.len() == 1 && remaining[0].id == b && remaining[0].is_active);
    assert_eq!(
        select_on(&f.engine(), &f.home, client, official()),
        Slot::Official
    );
    let restored = gateway.exists() && json_file(&gateway)["inferenceGatewayApiKey"] == ROTATED_KEY;
    assert!(
        !restored,
        "deleted dormant credential reappeared in the live managed UUID"
    );
}
#[test]
fn claude_deleting_previous_dormant_after_return() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let client = Client::ClaudeDesktop;
    let e = f.engine();
    let gateway = f.home.join(DESKTOP_GATEWAY);
    let a = save(&f, client, None, &profile(), ROTATED_KEY, "dormant");
    let b = switch_with_entry(&e, &f.home, client, &profile());
    assert!(json_file(&gateway)["inferenceGatewayApiKey"] == KEY);
    assert_eq!(
        select_on(&f.engine(), &f.home, client, official()),
        Slot::Official
    );
    e.delete_provider_profile(&f.home, client, &a).unwrap();
    let remaining = e.list_provider_profiles(&f.home, client).unwrap();
    assert!(remaining.len() == 1 && remaining[0].id == b && !remaining[0].is_active);
    let restored = gateway.exists() && json_file(&gateway)["inferenceGatewayApiKey"] == ROTATED_KEY;
    assert!(
        !restored,
        "deleted dormant credential left in the live managed UUID"
    );
}

fn deleted_staged_retry(legacy: bool, fail_publish: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let client = Client::Codex;
    let e = f.engine();
    let a = switch_with_entry(&e, &f.home, client, &profile());
    let target = e.portal_key_target(&f.home, client).unwrap();
    let slot = format!("portal-verification-{}-pending", "4".repeat(64));
    let mut value = serde_json::json!({
        "home":target.home_id(), "generation":target.generation(), "binding":target.revision(),
        "id":tx_engine::sha256_hex(b"draft"), "owner":42, "owner_started_at":1234,
        "key":ROTATED_KEY, "models":null
    });
    if legacy {
        value.as_object_mut().unwrap().remove("generation");
        value.as_object_mut().unwrap().remove("owner_started_at");
    }
    let raw = serde_json::to_vec(&value).unwrap();
    let digest = tx_engine::sha256_hex(&raw);
    f.vault.put(&slot, &raw).unwrap();
    let staged = ProviderProfile {
        model: "staged-model".into(),
        ..profile()
    };
    let b = save(&f, client, None, &staged, "unrelated-fixture-key", "B");
    if fail_publish {
        f.vault.1.lock().unwrap().fail_publish = true;
    }
    let result =
        e.delete_provider_with_draft(&f.home, client, &b, Some((&slot, &digest)), |_| Ok(()));
    if fail_publish {
        assert!(result.is_err());
        assert!(e.status(&f.home, client).unwrap().recovery_pending);
        assert!(f.vault.get(&slot).unwrap().is_some());
    } else {
        assert!(result.is_ok());
    }
    for _ in 0..2 {
        let restart = f.engine();
        assert_eq!(
            restart
                .recover_with_commit(&f.home, client, CLOSED)
                .unwrap(),
            (Slot::Provider, false)
        );
        let after = restart.portal_key_target(&f.home, client).unwrap();
        assert_eq!(after.profile_id(), Some(a.as_str()));
        assert!(
            after.live()
                && after.generation() == target.generation()
                && after.revision() == target.revision()
        );
        assert!(!f
            .vault
            .0
            .lock()
            .unwrap()
            .keys()
            .any(|k| k.ends_with("-staged")));
    }
    assert!(f.vault.get(&slot).unwrap().is_some_and(|bytes| bytes.as_slice()==raw),
        "unrelated draft removed despite same active binding, legacy={legacy}, retry={fail_publish}");
}
#[test]
fn draft_retry_after_staged_only_removal() {
    deleted_staged_retry(false, true);
}
#[test]
fn draft_legacy_without_generation() {
    deleted_staged_retry(true, false);
}
#[test]
fn draft_legacy_without_generation_retry() {
    deleted_staged_retry(true, true);
}
#[test]
fn claude_deleting_dormant_entry_removes_its_copy_from_the_other_official_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let client = Client::ClaudeDesktop;
    let e = f.engine();
    let earlier = ProviderProfile {
        model: "earlier-model".into(),
        ..profile()
    };
    let a = save(&f, client, None, &earlier, ROTATED_KEY, "dormant");
    let b = switch_with_entry(&e, &f.home, client, &profile());
    e.delete_provider_profile(&f.home, client, &a).unwrap();
    let rows = e.list_provider_profiles(&f.home, client).unwrap();
    assert!(rows.len() == 1 && rows[0].id == b && rows[0].is_active);
    let current: Vec<_> = f
        .vault
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|(id, _)| id.ends_with("-slot"))
        .map(|(_, bytes)| serde_json::from_slice::<serde_json::Value>(bytes).unwrap())
        .collect();
    assert_eq!(current.len(), 1);
    assert!(current[0]["key"] == KEY);
    let old = current[0]["official"][DESKTOP_GATEWAY]
        .as_str()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok());
    assert!(
        old.is_none_or(|v| v["inferenceGatewayApiKey"] != ROTATED_KEY),
        "B.official still references the deleted, distinct A"
    );
}
#[test]
fn claude_recovery_does_not_republish_a_deleted_dormant_gateway() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let client = Client::ClaudeDesktop;
    let e = f.engine();
    let earlier = ProviderProfile {
        model: "earlier-model".into(),
        ..profile()
    };
    let a = save(&f, client, None, &earlier, ROTATED_KEY, "dormant");
    let b = switch_with_entry(&e, &f.home, client, &profile());
    e.delete_provider_profile(&f.home, client, &a).unwrap();
    let preview = e.preview(&f.home, client, official()).unwrap();
    f.vault.1.lock().unwrap().block_intent = true;
    assert!(e
        .confirm(&f.home, client, official(), &preview.confirmation, CLOSED)
        .is_err());
    f.vault.1.lock().unwrap().block_intent = false;
    assert!(e.status(&f.home, client).unwrap().recovery_pending);
    for _ in 0..2 {
        let restart = f.engine();
        assert_eq!(
            restart.recover(&f.home, client, CLOSED).unwrap(),
            Slot::Official
        );
        let rows = restart.list_provider_profiles(&f.home, client).unwrap();
        assert!(rows.len() == 1 && rows[0].id == b && !rows[0].is_active);
    }
    let gateway = f.home.join(DESKTOP_GATEWAY);
    assert!(
        !gateway.exists() || json_file(&gateway)["inferenceGatewayApiKey"] != ROTATED_KEY,
        "return replay resurrected a deleted credential with another model"
    );
}

fn codex_recover_detached(append: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let client = Client::Codex;
    let e = f.engine();
    let a = switch_with_entry(&e, &f.home, client, &profile());
    let b = e
        .import_provider_profile(&f.home, client, &profile(), ROTATED_KEY, Some("B"))
        .unwrap();
    e.delete_provider_profile(&f.home, client, &a).unwrap();
    let preview = e.preview(&f.home, client, official()).unwrap();
    assert!(preview.synchronize_history);
    f.vault.1.lock().unwrap().block_intent = true;
    assert!(e
        .confirm(&f.home, client, official(), &preview.confirmation, CLOSED)
        .is_err());
    f.vault.1.lock().unwrap().block_intent = false;
    assert!(e.status(&f.home, client).unwrap().recovery_pending);
    let dir = f
        .shared
        .install_dir_for(&f.home)
        .unwrap()
        .1
        .join("connection-codex");
    let cursor = json_file(&dir.join("current.json"));
    assert!(cursor["provider"].is_null() && cursor["slot"] == "Official");
    let old_revision = json_file(&dir.join("pending.json"))["previous"]
        .as_str()
        .unwrap()
        .to_owned();
    let saved = || {
        f.vault
            .0
            .lock()
            .unwrap()
            .keys()
            .any(|k| k.ends_with(&format!("{old_revision}-slot")))
    };
    assert!(saved());
    if append {
        f.rollout("sessions/late.jsonl", "late", CODEX_PROVIDER_ID);
        f.db()
            .execute(
                "INSERT INTO threads VALUES ('late',?1,'later',1)",
                [CODEX_PROVIDER_ID],
            )
            .unwrap();
        fs::write(f.home.join("auth.json"), REFRESHED).unwrap();
    }
    let mut success = 0;
    for _ in 0..2 {
        let restart = f.engine();
        success += usize::from(matches!(
            restart.recover(&f.home, client, CLOSED),
            Ok(Slot::Official)
        ));
    }
    assert_eq!(success, 2, "two recoveries after a committed detached return; still pending={}, prior slot retained={}", dir.join("pending.json").exists(), saved());
    assert!(!saved());
    let rows = e.list_provider_profiles(&f.home, client).unwrap();
    assert!(rows.len() == 1 && rows[0].id == b && !rows[0].is_active);
    f.check_thread("original", "openai", "original title");
    assert_jsonl(
        &f.home.join("sessions/original.jsonl"),
        "original",
        "openai",
    );
    if append {
        f.check_thread("late", "openai", "later");
        assert_jsonl(&f.home.join("sessions/late.jsonl"), "late", "openai");
        assert!(fs::read(f.home.join("auth.json")).unwrap() == REFRESHED);
    }
}
#[test]
fn codex_detached_return_replay() {
    codex_recover_detached(false);
}
#[test]
fn codex_detached_return_replay_late_history() {
    codex_recover_detached(true);
}

#[test]
fn codex_detached_real_terminal_crash() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let client = Client::Codex;
    let e = f.engine();
    let a = switch_with_entry(&e, &f.home, client, &profile());
    let b = save(&f, client, None, &profile(), ROTATED_KEY, "B");
    e.delete_provider_profile(&f.home, client, &a).unwrap();
    let preview = e.preview(&f.home, client, official()).unwrap();
    assert!(preview.synchronize_history);
    let interrupted =
        tx_engine::fault_injection::with(tx_engine::CrashPoint::AfterTerminalBeforeAudit, || {
            e.confirm(&f.home, client, official(), &preview.confirmation, CLOSED)
        });
    assert!(interrupted.is_err());
    let dir = f
        .shared
        .install_dir_for(&f.home)
        .unwrap()
        .1
        .join("connection-codex");
    let cursor = json_file(&dir.join("current.json"));
    assert!(cursor["provider"].is_null() && cursor["slot"] == "Official");
    assert!(cursor["staged_provider"].is_string());
    let mut successes = 0;
    for _ in 0..2 {
        successes += usize::from(f.engine().recover(&f.home, client, CLOSED).is_ok());
    }
    let db_provider: String = f
        .db()
        .query_row(
            "SELECT model_provider FROM threads WHERE id='original'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let host_managed = fs::read_to_string(f.home.join("config.toml"))
        .unwrap()
        .contains("cca_managed");
    assert_eq!(
        successes,
        2,
        "pending={}, db_official={}, host_managed={}",
        dir.join("pending.json").exists(),
        db_provider == "openai",
        host_managed
    );
    let rows = e.list_provider_profiles(&f.home, client).unwrap();
    assert!(rows.len() == 1 && rows[0].id == b && !rows[0].is_active);
    assert!(e.status(&f.home, client).unwrap().has_staged_provider);
}
#[test]
fn claude_legacy_empty_library_can_reconcile_official() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let e = f.engine();
    let client = Client::ClaudeDesktop;
    switch_with_entry(&e, &f.home, client, &profile());
    select_on(&e, &f.home, client, official());
    let key = f
        .vault
        .0
        .lock()
        .unwrap()
        .keys()
        .find(|k| k.ends_with("-provider-library"))
        .unwrap()
        .clone();
    f.vault.put(&key, br#"{"entries":[]}"#).unwrap();
    assert!(e
        .list_provider_profiles(&f.home, client)
        .unwrap()
        .is_empty());
    assert!(!f.home.join(DESKTOP_GATEWAY).exists());
    assert_eq!(
        e.status(&f.home, client).unwrap().slot,
        Some(Slot::Official)
    );
    let preview = e
        .preview(&f.home, client, official())
        .expect("official with no UUID must remain available to legacy users");
    e.confirm(&f.home, client, official(), &preview.confirmation, CLOSED)
        .unwrap();
    assert!(!f
        .vault
        .0
        .lock()
        .unwrap()
        .keys()
        .any(|k| k.ends_with("-slot")));
}

#[test]
fn claude_retiring_nested_gateway_preserves_identical_remaining_entry() {
    let temp = tempfile::tempdir().unwrap();
    let f = Fixture::at(temp.path());
    let client = Client::ClaudeDesktop;
    let e = f.engine();
    let a = save(&f, client, None, &profile(), ROTATED_KEY, "dormant");
    let duplicate = e
        .save_provider_profile(&f.home, client, None, Some("same"), &profile(), ROTATED_KEY)
        .unwrap();
    let b = switch_with_entry(&e, &f.home, client, &profile());
    e.delete_provider_profile(&f.home, client, &a).unwrap();
    select_on(&e, &f.home, client, official());
    let gateway = f.home.join(DESKTOP_GATEWAY);
    assert!(json_file(&gateway)["inferenceGatewayApiKey"] == ROTATED_KEY);
    e.delete_provider_profile(&f.home, client, &duplicate)
        .unwrap();
    assert!(!gateway.exists());
    let target = e.portal_key_target(&f.home, client).unwrap();
    assert_eq!(target.profile_id(), Some(b.as_str()));
    assert!(target.saved_key() == Some(KEY));
    select_on(&e, &f.home, client, Selection::SavedProvider);
    assert!(json_file(&gateway)["inferenceGatewayApiKey"] == KEY);
}

#[test]
fn claude_retiring_nested_gateway_preserves_external_opaque_and_unrelated_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let f = Fixture::at(temp.path());
    let client = Client::ClaudeDesktop;
    let e = f.engine();
    let a = save(&f, client, None, &profile(), ROTATED_KEY, "dormant");
    switch_with_entry(&e, &f.home, client, &profile());
    let gateway = f.home.join(DESKTOP_GATEWAY);
    let cfg = f.home.join("claude_desktop_config.json");
    let meta = f.home.join("configLibrary/_meta.json");
    let mut live = json_file(&gateway);
    live["inferenceGatewayApiKey"] = "external-opaque-fixture".into();
    let opaque = serde_json::to_vec(&live).unwrap();
    fs::write(&gateway, &opaque).unwrap();
    let mut library = json_file(&meta);
    let other = serde_json::json!({"id":"other","name":"personal"});
    library["entries"]
        .as_array_mut()
        .unwrap()
        .push(other.clone());
    fs::write(&meta, serde_json::to_vec(&library).unwrap()).unwrap();
    let mut settings = json_file(&cfg);
    settings["mcpServers"] = serde_json::json!({"personal": {"command":"keep"}});
    fs::write(&cfg, serde_json::to_vec(&settings).unwrap()).unwrap();
    e.delete_provider_profile(&f.home, client, &a).unwrap();
    select_on(&e, &f.home, client, official());
    assert!(fs::read(gateway).unwrap() == opaque);
    assert!(json_file(&meta)["entries"]
        .as_array()
        .unwrap()
        .contains(&other));
    assert_eq!(json_file(&cfg)["mcpServers"], settings["mcpServers"]);
}

#[test]
fn claude_nested_retirement_retries_after_library_decision_without_replacing_other_edits() {
    struct FailingVault<'a>(&'a Vault);
    impl CredentialVault for FailingVault<'_> {
        fn get(&self, id: &str) -> Result<Option<SecretBytes>, ConnectionError> {
            self.0.get(id)
        }
        fn put(&self, id: &str, data: &[u8]) -> Result<(), ConnectionError> {
            if id.ends_with("-dormant-gateway") {
                return Err(ConnectionError::Busy);
            }
            self.0.put(id, data)
        }
        fn remove(&self, id: &str) -> Result<(), ConnectionError> {
            self.0.remove(id)
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let f = Fixture::at(temp.path());
    let client = Client::ClaudeDesktop;
    let e = f.engine();
    let a = save(&f, client, None, &profile(), ROTATED_KEY, "dormant");
    let b = switch_with_entry(&e, &f.home, client, &profile());
    select_on(&e, &f.home, client, official());
    let failing = ConnectionEngine {
        vault: &FailingVault(&f.vault),
        ..f.engine()
    };
    assert!(failing
        .delete_provider_profile(&f.home, client, &a)
        .is_err());
    assert!(e.status(&f.home, client).unwrap().recovery_pending);
    let dir = f
        .shared
        .install_dir_for(&f.home)
        .unwrap()
        .1
        .join("connection-claude-desktop");
    let public = fs::read_to_string(dir.join("library-publish.json")).unwrap();
    assert!(!public.contains(KEY) && !public.contains(ROTATED_KEY));
    let meta = f.home.join("configLibrary/_meta.json");
    let mut live = json_file(&meta);
    live["unrelated"] = true.into();
    fs::write(&meta, serde_json::to_vec(&live).unwrap()).unwrap();
    for _ in 0..2 {
        assert_eq!(e.recover(&f.home, client, CLOSED).unwrap(), Slot::Official);
        assert_eq!(json_file(&meta)["unrelated"], true);
        assert!(!f.home.join(DESKTOP_GATEWAY).exists());
        let rows = e.list_provider_profiles(&f.home, client).unwrap();
        assert!(rows.len() == 1 && rows[0].id == b);
    }
    select_on(&e, &f.home, client, Selection::SavedProvider);
    assert!(json_file(&f.home.join(DESKTOP_GATEWAY))["inferenceGatewayApiKey"] == KEY);
}

#[test]
fn deleting_a_staged_generation_retires_a_draft_bound_to_that_generation() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let client = Client::Codex;
    let active = switch_with_entry(&e, &f.home, client, &profile());
    let staged = save(&f, client, None, &profile(), ROTATED_KEY, "staged");
    let dir = f
        .shared
        .install_dir_for(&f.home)
        .unwrap()
        .1
        .join("connection-codex");
    let cursor = json_file(&dir.join("current.json"));
    let slot = format!("portal-verification-{}-pending", "5".repeat(64));
    let raw = serde_json::to_vec(&serde_json::json!({
        "home":e.portal_home_id(&f.home,client).unwrap(),
        "generation":cursor["staged_provider"],
        "id":tx_engine::sha256_hex(b"staged")
    }))
    .unwrap();
    f.vault.put(&slot, &raw).unwrap();
    e.delete_provider_with_draft(
        &f.home,
        client,
        &staged,
        Some((&slot, &tx_engine::sha256_hex(&raw))),
        |_| Ok(()),
    )
    .unwrap();
    assert!(f.vault.get(&slot).unwrap().is_none());
    assert_eq!(
        e.portal_key_target(&f.home, client).unwrap().profile_id(),
        Some(active.as_str())
    );
}

#[test]
fn codex_detached_recovery_checks_the_original_cursor_before_history_replay() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let client = Client::Codex;
    let a = switch_with_entry(&e, &f.home, client, &profile());
    let _b = save(&f, client, None, &profile(), ROTATED_KEY, "B");
    e.delete_provider_profile(&f.home, client, &a).unwrap();
    let preview = e.preview(&f.home, client, official()).unwrap();
    assert!(tx_engine::fault_injection::with(
        tx_engine::CrashPoint::AfterTerminalBeforeAudit,
        || { e.confirm(&f.home, client, official(), &preview.confirmation, CLOSED) }
    )
    .is_err());
    let path = f
        .shared
        .install_dir_for(&f.home)
        .unwrap()
        .1
        .join("connection-codex/pending.json");
    let raw = fs::read(&path).unwrap();
    let mut pending = json_file(&path);
    pending["previous"] = pending["previous_staged"].clone();
    fs::write(&path, serde_json::to_vec(&pending).unwrap()).unwrap();
    assert!(e.recover(&f.home, client, CLOSED).is_err());
    f.check_thread("original", CODEX_PROVIDER_ID, "original title");
    assert_jsonl(
        &f.home.join("sessions/original.jsonl"),
        "original",
        CODEX_PROVIDER_ID,
    );
    fs::write(&path, raw).unwrap();
    assert_eq!(e.recover(&f.home, client, CLOSED).unwrap(), Slot::Official);
    f.check_thread("original", "openai", "original title");
}

#[test]
fn rejected_claude_deletion_keeps_the_original_dormant_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let client = Client::ClaudeDesktop;
    let e = f.engine();
    let a = save(&f, client, None, &profile(), ROTATED_KEY, "A");
    switch_with_entry(&e, &f.home, client, &profile());
    f.vault.1.lock().unwrap().fail_publish = true;
    assert!(e.delete_provider_profile(&f.home, client, &a).is_err());
    assert_eq!(
        e.recover_with_commit(&f.home, client, CLOSED).unwrap(),
        (Slot::Provider, false)
    );
    assert_eq!(e.list_provider_profiles(&f.home, client).unwrap().len(), 2);
    select_on(&e, &f.home, client, official());
    assert!(json_file(&f.home.join(DESKTOP_GATEWAY))["inferenceGatewayApiKey"] == ROTATED_KEY);
}
