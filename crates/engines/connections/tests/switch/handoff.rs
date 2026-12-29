//! Cross-check the live host, published library and recovered slot after independent edits.
use super::*;
const CLIENTS: [Client; 3] = [Client::Codex, Client::ClaudeDesktop, Client::Antigravity];

fn save(
    f: &Fixture,
    client: Client,
    id: Option<&str>,
    p: &ProviderProfile,
    key: &str,
    name: &str,
) -> String {
    f.engine()
        .save_provider_with_entry(
            &f.home,
            client,
            p,
            key,
            Some(connections::ProfileEntry {
                id,
                name: Some(name),
            }),
        )
        .unwrap()
        .saved_profile_id
        .unwrap()
}

#[test]
fn renaming_a_duplicate_cannot_move_a_pending_key_edit_to_its_copy() {
    for client in CLIENTS {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let e = f.engine();
        let p = profile();
        let a = switch_with_entry(&e, &f.home, client, &p);
        let b = save(&f, client, None, &p, KEY, "B");
        let edited = ProviderProfile {
            model: "draft-model".into(),
            ..p.clone()
        };
        save(&f, client, Some(&a), &edited, ROTATED_KEY, "A");
        let verify = || {
            let rows = e.list_provider_profiles(&f.home, client).unwrap();
            assert!(rows.iter().any(|r| r.id == a && r.has_pending_changes));
            assert!(rows.iter().all(|r| !r.is_active));
            assert!(e.status(&f.home, client).unwrap().has_staged_provider);
            assert!(matches!(
                e.portal_key_target(&f.home, client),
                Err(ConnectionError::Conflict)
            ));
            assert!(
                e.provider_profile_key(&f.home, client, &b, &p.base_url)
                    .unwrap()
                    .as_str()
                    == KEY
            );
        };
        verify();
        assert_eq!(save(&f, client, Some(&b), &p, KEY, "renamed"), b);
        verify();
        assert_eq!(save(&f, client, Some(&a), &p, KEY, "A"), a);
        assert!(!e.status(&f.home, client).unwrap().has_staged_provider);
        assert_eq!(
            e.portal_key_target(&f.home, client).unwrap().profile_id(),
            Some(a.as_str())
        );
    }
}

#[test]
fn deleting_the_live_account_never_lends_its_portal_to_a_different_account() {
    for client in CLIENTS {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let e = f.engine();
        let p = profile();
        let a = switch_with_entry(&e, &f.home, client, &p);
        let b = e
            .import_provider_profile(&f.home, client, &p, ROTATED_KEY, Some("B"))
            .unwrap();
        assert_eq!(
            e.portal_key_target(&f.home, client).unwrap().profile_id(),
            Some(a.as_str())
        );
        e.delete_provider_profile(&f.home, client, &a).unwrap();

        let restarted = f.engine();
        let rows = restarted.list_provider_profiles(&f.home, client).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, b);
        assert!(!rows[0].is_active);
        assert_eq!(
            restarted.status(&f.home, client).unwrap().slot,
            Some(Slot::Provider)
        );
        assert!(
            matches!(
                restarted.portal_key_target(&f.home, client),
                Err(ConnectionError::Conflict)
            ),
            "{client:?}"
        );
        assert_eq!(
            select_on(&restarted, &f.home, client, official()),
            Slot::Official
        );
        assert!(
            restarted.portal_key_target(&f.home, client).is_err(),
            "{client:?}"
        );
        if client == Client::Codex {
            assert!(restarted
                .preview_codex_live(&f.home, Slot::Provider)
                .is_err());
        }
        assert!(
            restarted
                .provider_profile_key(&f.home, client, &b, &p.base_url)
                .unwrap()
                .as_str()
                == ROTATED_KEY
        );
        // Explicitly choosing B must still establish a new, usable revision.
        let selection = Selection::Provider(&p, ROTATED_KEY);
        let preview = restarted.preview(&f.home, client, selection).unwrap();
        restarted
            .confirm_with_gate(
                &f.home,
                client,
                connections::ProfileChoice {
                    selection,
                    entry: Some(connections::ProfileEntry {
                        id: Some(&b),
                        name: Some("B"),
                    }),
                },
                &preview.confirmation,
                CLOSED,
                CLOSED,
            )
            .unwrap();
        let next = restarted.portal_key_target(&f.home, client).unwrap();
        assert!(next.live() && next.profile_id() == Some(b.as_str()));
        assert!(next.saved_key() == Some(ROTATED_KEY));
    }
}

#[test]
fn deleting_the_live_account_in_older_builds_never_authorizes_a_same_model_import() {
    for client in CLIENTS {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let e = f.engine();
        let p = profile();
        switch_with_entry(&e, &f.home, client, &p);
        let library = f
            .vault
            .0
            .lock()
            .unwrap()
            .keys()
            .find(|k| k.ends_with("-provider-library"))
            .unwrap()
            .clone();
        // Earlier releases dropped both the live row and last_applied_id.
        let old = serde_json::json!({"entries":[{"id":"other","name":"B","profile":p,"key":ROTATED_KEY}]});
        f.vault
            .put(&library, &serde_json::to_vec(&old).unwrap())
            .unwrap();
        assert!(
            matches!(
                e.portal_key_target(&f.home, client),
                Err(ConnectionError::Conflict)
            ),
            "{client:?}"
        );
        assert_eq!(select_on(&e, &f.home, client, official()), Slot::Official);
    }
}

#[test]
fn legacy_dormant_migration_does_not_republish_a_deleted_claude_account() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let e = f.engine();
    let p = profile();
    let client = Client::ClaudeDesktop;
    let a = save(&f, client, None, &p, KEY, "A");
    let (_, state) = f.shared.install_dir_for(&f.home).unwrap();
    let cursor = state.join("connection-claude-desktop/current.json");
    let mut legacy = json_file(&cursor);
    legacy["format"] = "V1".into();
    fs::write(&cursor, serde_json::to_vec(&legacy).unwrap()).unwrap();
    fs::remove_file(f.home.join(DESKTOP_GATEWAY)).unwrap();
    fs::remove_file(f.home.join("configLibrary/_meta.json")).unwrap();
    e.import_provider_profile(&f.home, client, &p, ROTATED_KEY, Some("B"))
        .unwrap();
    let old_slot = f
        .vault
        .0
        .lock()
        .unwrap()
        .iter()
        .find(|(id, _)| id.ends_with("-slot"))
        .map(|(id, bytes)| (id.clone(), bytes.clone()))
        .unwrap();
    e.delete_provider_profile(&f.home, client, &a).unwrap();
    assert!(json_file(&cursor)["provider"].is_null());
    assert!(f.vault.get(&old_slot.0).unwrap().is_none());
    // Reproduce a previous release interrupted after publishing the library,
    // while the original V1 cursor and credential were still on disk.
    f.vault.put(&old_slot.0, &old_slot.1).unwrap();
    fs::write(&cursor, serde_json::to_vec(&legacy).unwrap()).unwrap();
    for _ in 0..2 {
        assert!(!f
            .engine()
            .sync_desktop_dormant_provider(&f.home, client)
            .unwrap());
        assert_eq!(json_file(&cursor), legacy);
        assert!(!f.home.join(DESKTOP_GATEWAY).exists());
        assert!(f.engine().portal_key_target(&f.home, client).is_err());
    }
}

#[test]
fn last_profile_requires_official_and_retires_its_saved_credentials_for_all_clients() {
    for client in CLIENTS.into_iter().chain([Client::ClaudeCode]) {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let engine = f.engine();
        let id = switch_with_entry(&engine, &f.home, client, &profile());
        let before = f.vault.0.lock().unwrap().clone();
        assert!(
            engine
                .delete_provider_profile(&f.home, client, &id)
                .is_err(),
            "{client:?}"
        );
        assert!(*f.vault.0.lock().unwrap() == before);
        assert_eq!(
            engine
                .list_provider_profiles(&f.home, client)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            select_on(&engine, &f.home, client, official()),
            Slot::Official
        );
        engine
            .delete_provider_profile(&f.home, client, &id)
            .unwrap();
        assert!(engine
            .list_provider_profiles(&f.home, client)
            .unwrap()
            .is_empty());
        assert!(!engine.status(&f.home, client).unwrap().has_saved_provider);
        assert!(
            !f.vault
                .0
                .lock()
                .unwrap()
                .keys()
                .any(|k| ["-slot", "-staged", "-dormant-gateway"]
                    .iter()
                    .any(|suffix| k.ends_with(suffix))),
            "{client:?}"
        );
    }
}

#[test]
fn detached_provider_loses_its_vault_receipt_only_after_a_successful_official_return() {
    for client in CLIENTS.into_iter().chain([Client::ClaudeCode]) {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let e = f.engine();
        let a = switch_with_entry(&e, &f.home, client, &profile());
        let b = e
            .import_provider_profile(&f.home, client, &profile(), ROTATED_KEY, Some("B"))
            .unwrap();
        e.delete_provider_profile(&f.home, client, &a).unwrap();
        let has_receipt = || {
            f.vault
                .0
                .lock()
                .unwrap()
                .keys()
                .any(|k| k.ends_with("-slot"))
        };
        assert!(has_receipt());
        assert_eq!(select_on(&e, &f.home, client, official()), Slot::Official);
        assert!(!has_receipt(), "{client:?}");
        assert!(e
            .saved_provider_credentials(&f.home, client)
            .unwrap()
            .is_none());
        let entries = e.list_provider_profiles(&f.home, client).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].id == b && !entries[0].is_active);
    }
}

#[test]
fn interrupted_desktop_retirement_replays_without_restoring_a_deleted_gateway() {
    let temp = tempfile::tempdir().unwrap();
    let f = Fixture::at(temp.path());
    let client = Client::ClaudeDesktop;
    let id = save(&f, client, None, &profile(), KEY, "A");
    let gateway = f.home.join(DESKTOP_GATEWAY);
    let meta = f.home.join("configLibrary/_meta.json");
    f.vault.1.lock().unwrap().fail_publish = true;
    assert!(f
        .engine()
        .delete_provider_profile(&f.home, client, &id)
        .is_err());
    assert!(f.engine().status(&f.home, client).unwrap().recovery_pending);
    assert!(!gateway.exists());
    let mut post = json_file(&meta);
    post["personal"] = true.into();
    fs::write(&meta, serde_json::to_vec(&post).unwrap()).unwrap();
    for _ in 0..2 {
        let restarted = f.engine();
        assert_eq!(
            restarted.recover(&f.home, client, CLOSED).unwrap(),
            Slot::Official
        );
        assert!(restarted
            .list_provider_profiles(&f.home, client)
            .unwrap()
            .is_empty());
        assert!(!gateway.exists());
        assert_eq!(json_file(&meta), post);
        assert!(!f
            .vault
            .0
            .lock()
            .unwrap()
            .keys()
            .any(|k| k.ends_with("-slot") || k.ends_with("-dormant-gateway")));
    }
}

#[test]
fn deleting_a_dormant_desktop_profile_removes_only_its_verified_uuid_and_meta_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let client = Client::ClaudeDesktop;
    let a = save(&f, client, None, &profile(), KEY, "A");
    let e = f.engine();
    let b = e
        .import_provider_profile(&f.home, client, &profile(), ROTATED_KEY, Some("B"))
        .unwrap();
    let gateway = f.home.join(DESKTOP_GATEWAY);
    let meta = f.home.join("configLibrary/_meta.json");
    let cfg = f.home.join("claude_desktop_config.json");
    let mut live = json_file(&meta);
    let other = serde_json::json!({"id":"foreign","name":"personal"});
    live["entries"].as_array_mut().unwrap().push(other.clone());
    live["preferences"] = serde_json::json!({"other": true});
    fs::write(&meta, serde_json::to_vec(&live).unwrap()).unwrap();
    let mut settings = json_file(&cfg);
    settings["mcpServers"] = serde_json::json!({"mine":{}});
    fs::write(&cfg, serde_json::to_vec(&settings).unwrap()).unwrap();
    let prior = fs::read(&gateway).unwrap();
    fs::write(&gateway, br#"{"inferenceGatewayApiKey":"external"}"#).unwrap();
    assert!(e.delete_provider_profile(&f.home, client, &a).is_err());
    assert_eq!(json_file(&meta), live);
    assert_eq!(json_file(&gateway)["inferenceGatewayApiKey"], "external");
    fs::write(&gateway, &prior).unwrap();
    e.delete_provider_profile(&f.home, client, &a).unwrap();
    assert!(!gateway.exists());
    live["entries"] = serde_json::json!([other]);
    assert_eq!(json_file(&meta), live);
    assert_eq!(json_file(&cfg), settings);
    assert!(!f
        .vault
        .0
        .lock()
        .unwrap()
        .keys()
        .any(|k| k.ends_with("-slot") || k.ends_with("-dormant-gateway")));
    assert_eq!(e.list_provider_profiles(&f.home, client).unwrap()[0].id, b);
    assert!(!f
        .engine()
        .sync_desktop_dormant_provider(&f.home, client)
        .unwrap());
}

#[test]
fn unreadable_staged_credentials_are_not_selectable_but_keep_repair_and_official_available() {
    for client in CLIENTS {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let e = f.engine();
        let p = profile();
        switch_with_entry(&e, &f.home, client, &p);
        let b = save(&f, client, None, &p, ROTATED_KEY, "B");
        let staged = f
            .vault
            .0
            .lock()
            .unwrap()
            .keys()
            .find(|k| k.ends_with("-staged"))
            .unwrap()
            .clone();
        f.vault.put(&staged, b"{").unwrap();
        let status = e.status(&f.home, client).unwrap();
        assert_eq!(status.slot, Some(Slot::Provider));
        assert!(
            !status.has_staged_provider
                && !status.has_saved_provider
                && status.saved_key_hint.is_none()
        );
        assert!(e
            .preview(&f.home, client, Selection::SavedProvider)
            .is_err());
        assert!(e
            .list_provider_profiles(&f.home, client)
            .unwrap()
            .iter()
            .any(|row| row.id == b));
        assert_eq!(select_on(&e, &f.home, client, official()), Slot::Official);
        assert_eq!(save(&f, client, Some(&b), &p, ROTATED_KEY, "B"), b);
        assert_eq!(
            select_on(&e, &f.home, client, Selection::SavedProvider),
            Slot::Provider
        );
    }
}

#[test]
fn removing_only_the_staged_row_retires_its_credential_without_changing_the_live_route() {
    for client in CLIENTS.into_iter().chain([Client::ClaudeCode]) {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let e = f.engine();
        let p = profile();
        let a = switch_with_entry(&e, &f.home, client, &p);
        let edited = ProviderProfile {
            model: "stage-model".into(),
            ..p
        };
        let b = save(&f, client, None, &edited, ROTATED_KEY, "staged");
        let selection = Selection::ImportedSavedProvider;
        let preview = e.preview(&f.home, client, selection).unwrap();
        let live = e.status(&f.home, client).unwrap();
        assert!(live.has_staged_provider);
        assert_eq!(live.active_model.as_deref(), Some("third-party"));
        e.delete_provider_profile(&f.home, client, &b).unwrap();
        assert!(!e.status(&f.home, client).unwrap().has_staged_provider);
        assert!(e
            .confirm(&f.home, client, selection, &preview.confirmation, CLOSED)
            .is_err());
        assert_eq!(
            e.status(&f.home, client).unwrap().active_model,
            live.active_model
        );
        let rows = e.list_provider_profiles(&f.home, client).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, a);
        assert!(rows[0].is_active);
        assert!(!f
            .vault
            .0
            .lock()
            .unwrap()
            .keys()
            .any(|id| id.ends_with("-staged")));
        assert_eq!(select_on(&e, &f.home, client, official()), Slot::Official);
        assert_eq!(select_on(&e, &f.home, client, selection), Slot::Provider);
        assert_eq!(
            e.status(&f.home, client).unwrap().active_model,
            live.active_model
        );
        assert!(
            e.saved_provider_credentials(&f.home, client)
                .unwrap()
                .unwrap()
                .2
                .as_str()
                == KEY
        );
    }
}

#[test]
fn deleting_the_dormant_gateway_retires_its_revision_even_if_another_account_remains() {
    let client = Client::Antigravity;
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let p = profile();
    let a = save(&f, client, None, &p, KEY, "A");
    let b = e
        .import_provider_profile(&f.home, client, &p, ROTATED_KEY, Some("B"))
        .unwrap();
    let cleared = Cell::new(false);
    f.vault.1.lock().unwrap().fail_publish = true;
    assert!(e
        .delete_provider_with_cleanup(&f.home, client, &a, |slot| {
            assert_eq!(slot, Slot::Official);
            cleared.set(true);
            Ok(())
        })
        .is_err());
    assert!(cleared.get());
    assert!(e.status(&f.home, client).unwrap().recovery_pending);
    for _ in 0..2 {
        let restarted = f.engine();
        assert_eq!(
            restarted.recover(&f.home, client, CLOSED).unwrap(),
            Slot::Official
        );
        let retained = restarted.list_provider_profiles(&f.home, client).unwrap();
        assert_eq!(retained.len(), 1);
        assert_eq!(retained[0].id, b);
        assert!(!retained[0].is_active);
        assert!(
            !restarted
                .status(&f.home, client)
                .unwrap()
                .has_saved_provider
        );
        assert!(restarted.portal_key_target(&f.home, client).is_err());
        assert!(restarted
            .saved_provider_credentials(&f.home, client)
            .unwrap()
            .is_none());
        assert!(!f
            .vault
            .0
            .lock()
            .unwrap()
            .keys()
            .any(|k| k.ends_with("-slot")));
    }
}

#[test]
fn legacy_empty_library_is_not_a_pre_library_profile() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let client = Client::Antigravity;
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
    // Previous builds could stop here, between publishing the empty list and retiring current.json.
    f.vault.put(&key, br#"{"entries":[]}"#).unwrap();
    for _ in 0..2 {
        let restarted = f.engine();
        assert_eq!(
            restarted.recover(&f.home, client, CLOSED).unwrap(),
            Slot::Official
        );
        assert!(restarted
            .list_provider_profiles(&f.home, client)
            .unwrap()
            .is_empty());
        for s in [Selection::SavedProvider, Selection::ImportedSavedProvider] {
            assert!(restarted.preview(&f.home, client, s).is_err());
        }
        let status = restarted.status(&f.home, client).unwrap();
        assert!(!status.has_saved_provider && status.saved_key_hint.is_none());
        assert!(restarted
            .saved_provider_credentials(&f.home, client)
            .unwrap()
            .is_none());
    }
}

#[test]
fn draft_cleanup_requires_the_library_decision_and_never_repeats_after_publication() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let client = Client::Codex;
    // An imported-only row has no current.json transition. The durable
    // library contents distinguish a rejected edit from a committed one.
    let id = e
        .import_provider_profile(&f.home, client, &profile(), KEY, None)
        .unwrap();
    let slot = format!("portal-verification-{}-pending", "1".repeat(64));
    let home = e.portal_home_id(&f.home, client).unwrap();
    let draft =
        serde_json::to_vec(&serde_json::json!({"home":home,"generation":"old","key":"synthetic"}))
            .unwrap();
    let digest = tx_engine::sha256_hex(&draft);
    let edit = f.shared.base_dir().join("portal-edit-codex.lock");
    fs::write(&edit, b"").unwrap();
    f.vault.put(&slot, &draft).unwrap();
    let marker = f
        .shared
        .install_dir_for(&f.home)
        .unwrap()
        .1
        .join("connection-codex/library-publish.json");
    let remove =
        || e.delete_provider_with_draft(&f.home, client, &id, Some((&slot, &digest)), |_| Ok(()));
    f.vault.1.lock().unwrap().fail_publish = true;
    assert!(remove().is_err());
    assert!(marker.is_file());
    assert_eq!(
        e.recover_with_commit(&f.home, client, CLOSED).unwrap(),
        (Slot::Official, false)
    );
    assert_eq!(e.list_provider_profiles(&f.home, client).unwrap().len(), 1);
    assert_eq!(f.vault.get(&slot).unwrap().unwrap().as_slice(), draft);
    assert!(!marker.exists());

    let busy = fs::File::options()
        .read(true)
        .write(true)
        .open(&edit)
        .unwrap();
    busy.try_lock().unwrap();
    assert!(matches!(remove(), Err(ConnectionError::Busy)));
    assert_eq!(f.vault.get(&slot).unwrap().unwrap().as_slice(), draft);
    assert!(marker.is_file());
    drop(busy);
    f.vault.1.lock().unwrap().fail_cleanup = true;
    assert!(e.recover(&f.home, client, CLOSED).is_err());
    assert!(f.vault.get(&slot).unwrap().is_none());
    assert!(json_file(&marker)["published"].as_bool().unwrap());

    // Simulate interruption after the encrypted edit was removed, before
    // the final marker unlink. A replacement draft must stay untouched.
    let tx = json_file(&marker)["tx"].as_str().unwrap().to_owned();
    f.vault.remove(&format!("{home}-{tx}-library")).unwrap();
    f.vault.put(&slot, b"newer").unwrap();
    assert_eq!(
        e.recover_with_commit(&f.home, client, CLOSED).unwrap(),
        (Slot::Official, false)
    );
    assert!(!marker.exists());
    assert!(e
        .list_provider_profiles(&f.home, client)
        .unwrap()
        .is_empty());
    assert_eq!(f.vault.get(&slot).unwrap().unwrap().as_slice(), b"newer");
}

#[test]
fn absent_or_replaced_draft_needs_no_editor_lock_on_replay() {
    for replacement in [None, Some("new")] {
        let temp = tempfile::tempdir().unwrap();
        let f = Fixture::at(temp.path());
        f.initialize();
        let e = f.engine();
        let client = Client::Codex;
        let id = switch_with_entry(&e, &f.home, client, &profile());
        select_on(&e, &f.home, client, official());
        let home = e.portal_home_id(&f.home, client).unwrap();
        let slot = format!("portal-verification-{}-pending", "3".repeat(64));
        let draft = |id: &str| {
            serde_json::to_vec(&serde_json::json!({"home":home, "id":id, "generation":"same"}))
                .unwrap()
        };
        let edit = f.shared.base_dir().join("portal-edit-codex.lock");
        fs::write(&edit, b"").unwrap();
        let original = draft("first");
        f.vault.put(&slot, &original).unwrap();
        f.vault.1.lock().unwrap().fail_publish = true;
        assert!(e
            .delete_provider_with_draft(
                &f.home,
                client,
                &id,
                Some((&slot, &tx_engine::sha256_hex(&original))),
                |_| Ok(())
            )
            .is_err());
        fs::remove_file(&edit).unwrap();
        if let Some(id) = replacement {
            f.vault.put(&slot, &draft(id)).unwrap();
        } else {
            f.vault.remove(&slot).unwrap();
        }
        assert_eq!(
            e.recover_with_commit(&f.home, client, CLOSED).unwrap(),
            (Slot::Official, false)
        );
        assert!(!edit.exists());
        assert_eq!(
            f.vault.get(&slot).unwrap().map(|b| b.as_slice().to_vec()),
            replacement.map(draft)
        );
    }
}

#[test]
fn older_deletion_without_a_draft_receipt_never_claims_an_unrelated_edit() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let client = Client::Codex;
    let id = switch_with_entry(&e, &f.home, client, &profile());
    select_on(&e, &f.home, client, official());
    let slot = format!("portal-verification-{}-pending", "2".repeat(64));
    let home = e.portal_home_id(&f.home, client).unwrap();
    let draft =
        serde_json::to_vec(&serde_json::json!({"home":home,"generation":"new","key":"synthetic"}))
            .unwrap();
    f.vault.1.lock().unwrap().fail_publish = true;
    assert!(e.delete_provider_profile(&f.home, client, &id).is_err());
    f.vault.put(&slot, &draft).unwrap();
    e.recover(&f.home, client, CLOSED).unwrap();
    assert_eq!(f.vault.get(&slot).unwrap().unwrap().as_slice(), draft);
}

#[test]
fn interrupted_library_delete_replays_the_decision_before_retiring_the_credential() {
    let client = Client::Antigravity;
    for during_publish in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let e = f.engine();
        let a = switch_with_entry(&e, &f.home, client, &profile());
        select_on(&e, &f.home, client, official());
        {
            let mut fault = f.vault.1.lock().unwrap();
            fault.fail_publish = during_publish;
            fault.fail_cleanup = !during_publish;
        }
        assert!(e.delete_provider_profile(&f.home, client, &a).is_err());
        assert!(e.status(&f.home, client).unwrap().recovery_pending);
        assert!(e
            .preview(&f.home, client, Selection::SavedProvider)
            .is_err());
        for _ in 0..2 {
            let e = f.engine();
            assert_eq!(e.recover(&f.home, client, CLOSED).unwrap(), Slot::Official);
            assert!(e
                .list_provider_profiles(&f.home, client)
                .unwrap()
                .is_empty());
            assert!(!e.status(&f.home, client).unwrap().has_saved_provider);
            assert!(!f
                .vault
                .0
                .lock()
                .unwrap()
                .keys()
                .any(|id| id.ends_with("-slot")));
        }
    }
}

#[test]
fn interrupted_portal_key_and_model_merge_only_owned_fields() {
    for client in CLIENTS {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let e = f.engine();
        let p = profile();
        switch_with_entry(&e, &f.home, client, &p);
        let t = e.portal_key_target(&f.home, client).unwrap();
        let p = ProviderProfile {
            model: "portal-model".into(),
            ..p
        };
        f.vault.1.lock().unwrap().block_intent = true;
        assert!(e
            .apply_portal_key(&f.home, client, &t, &p, ROTATED_KEY)
            .is_err());
        f.vault.1.lock().unwrap().block_intent = false;
        assert!(e.status(&f.home, client).unwrap().recovery_pending);
        let (host, route) = match client {
            Client::Codex => ("config.toml", "config.toml"),
            Client::ClaudeDesktop => ("claude_desktop_config.json", DESKTOP_GATEWAY),
            _ => ("config.json", "config.json"),
        };
        let path = f.home.join(host);
        let cfg = fs::read_to_string(&path).unwrap();
        let background = if client == Client::Codex {
            fs::write(f.home.join("auth.json"), REFRESHED).unwrap();
            format!("{cfg}\r\n[mcp_servers.personal]\r\ncommand = 'keep'\r\n")
        } else {
            let mut json = json_file(&path);
            json[if client == Client::ClaudeDesktop {
                "mcpServers"
            } else {
                "plugins"
            }] = serde_json::json!({"personal":{"command":"keep"}});
            serde_json::to_string(&json).unwrap()
        };
        fs::write(&path, &background).unwrap();
        let route = f.home.join(route);
        let initial = fs::read_to_string(&route).unwrap();
        let foreign = initial.replace("gateway.fixture.test", "other.fixture.test");
        assert!(foreign != initial);
        fs::write(&route, &foreign).unwrap();
        assert!(e.recover(&f.home, client, CLOSED).is_err());
        assert_file(&route, foreign.as_bytes());
        fs::write(&route, &initial).unwrap();
        for _ in 0..2 {
            let restarted = f.engine();
            assert_eq!(
                restarted.recover(&f.home, client, CLOSED).unwrap(),
                Slot::Provider
            );
            assert!(!restarted.status(&f.home, client).unwrap().recovery_pending);
            let bytes = fs::read_to_string(&route).unwrap();
            assert!(bytes.contains(ROTATED_KEY) && bytes.contains("portal-model"));
            assert!(fs::read_to_string(&path).unwrap().contains("personal"));
        }
        assert_eq!(select_on(&e, &f.home, client, official()), Slot::Official);
        assert!(fs::read_to_string(&path).unwrap().contains("personal"));
        if client == Client::Codex {
            assert_file(&f.home.join("auth.json"), REFRESHED);
        }
    }
}

#[test]
fn code_switch_history_is_replayed_once_for_each_actual_route_transition() {
    for point in [
        tx_engine::CrashPoint::AfterTerminalBeforeAudit,
        tx_engine::CrashPoint::AfterAuditBeforeCleanup,
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let client = Client::ClaudeCode;
        let p = profile();
        let transcript = f.home.join("projects/test/test.jsonl");
        for (target, slot) in [
            (Selection::Provider(&p, KEY), Slot::Provider),
            (official(), Slot::Official),
        ] {
            fixture_file(&f.home,"projects/test/test.jsonl",br#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"thinking","thinking":"fixture","signature":"sample"},{"type":"text","text":"preserve-me"}]}}
"#);
            let preview = f.engine().preview(&f.home, client, target).unwrap();
            assert!(
                tx_engine::fault_injection::with(point, || f.engine().confirm(
                    &f.home,
                    client,
                    target,
                    &preview.confirmation,
                    CLOSED
                ))
                .is_err()
            );
            assert_eq!(f.engine().recover(&f.home, client, CLOSED).unwrap(), slot);
            let output = fs::read_to_string(&transcript).unwrap();
            assert!(output.contains("preserve-me") && !output.contains("thinking"));
            let later = format!(
                "{output}{}\n",
                r#"{"message":{"content":[{"type":"thinking","thinking":"after"}]}}"#
            );
            fs::write(&transcript, &later).unwrap();
            assert_eq!(f.engine().recover(&f.home, client, CLOSED).unwrap(), slot);
            assert_file(&transcript, later.as_bytes());
        }
    }
}

#[path = "retirement.rs"]
mod retirement;
