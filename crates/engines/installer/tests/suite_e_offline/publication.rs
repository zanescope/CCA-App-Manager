use super::*;

#[test]
fn portable_upgrade_recognizes_only_a_complete_codex_launcher_pair() {
    for (app, valid) in [("codex", true), ("codex", false), ("claude", true)] {
        let dir = fresh_temp_dir("portable-launcher");
        let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
        let root = dir.join("portable");
        let audit = MemoryAuditSink::new();
        let publish = |version: &str| {
            let bytes = zip_from_pairs(&[("ChatGPT.exe", version.as_bytes())]);
            let sha = sha256_hex(&bytes);
            let path = dir.join("fixture.zip");
            fs::write(&path, &bytes).unwrap();
            publish_portable_zip_install(
                &shared,
                "test-app",
                app,
                version,
                &path,
                &sha,
                ManifestProvenance::UserSuppliedLocal {
                    source_path: path.clone(),
                    manifest_sha256: sha.clone(),
                },
                &root,
                &[],
                &format!("install-{version}"),
                "test",
                &audit,
                None,
                DirPublishFault::None,
            )
            .unwrap()
        };
        publish("1");
        let launcher = b"MZ-CCA_PORTABLE_LAUNCHER_V1_4e7b9a21";
        let target = if valid { "ChatGPT.exe" } else { "Codex.exe" };
        fs::write(root.join("LaunchCodex.exe"), launcher).unwrap();
        fs::write(
            root.join("cca-portable-launch.txt"),
            format!("{target}\nrequire-cli=1\n"),
        )
        .unwrap();
        let outcome = publish("2");
        let preserved = outcome.preserved_user_files_dir;
        if app == "codex" && valid {
            assert!(preserved.is_none());
            assert!(!dir.join("portable-Preserved-Files-install-2").exists());
        } else {
            let saved = preserved.unwrap();
            assert_eq!(fs::read(saved.join("LaunchCodex.exe")).unwrap(), launcher);
            assert!(saved.join("cca-portable-launch.txt").is_file());
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn suite_e7_two_generation_dir_publish_crash_roll_forward_and_roll_back() {
    let dir = fresh_temp_dir("suite-e7");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("codex-portable");

    let make_zip = |name: &str, ver: &str| {
        let content = format!("payload-{ver}");
        let bytes = zip_from_pairs(&[
            ("Codex.exe", format!("exe-{ver}").as_bytes()),
            ("resources/app.asar", content.as_bytes()),
        ]);
        let path = dir.join(name);
        fs::write(&path, &bytes).unwrap();
        let sha = sha256_hex(&bytes);
        (path, sha)
    };

    let (zip_v1, sha_v1) = make_zip("v1.zip", "1.0.0");
    // Reusing an ID must not transfer ownership of an existing sibling to CCA.
    for suffix in ["new", "old"] {
        let tx = format!("collision-{suffix}");
        let existing = tx_engine::tx_scoped_sibling_path(&dest, &tx, suffix);
        fs::create_dir(&existing).unwrap();
        fs::write(existing.join("keep.txt"), b"personal").unwrap();
        publish_portable_zip_install(
            &shared,
            "codex-app",
            "codex",
            "1.0.0",
            &zip_v1,
            &sha_v1,
            ManifestProvenance::UserSuppliedLocal {
                source_path: zip_v1.clone(),
                manifest_sha256: sha_v1.clone(),
            },
            &dest,
            &[],
            &tx,
            "unlocked",
            &audit,
            None,
            DirPublishFault::None,
        )
        .unwrap_err();
        assert!(!dest.exists());
        assert_eq!(fs::read(existing.join("keep.txt")).unwrap(), b"personal");
    }

    // 1. Fresh install v1.0.0
    publish_portable_zip_install(
        &shared,
        "codex-app",
        "codex",
        "1.0.0",
        &zip_v1,
        &sha_v1,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v1.clone(),
            manifest_sha256: sha_v1.clone(),
        },
        &dest,
        &[],
        "pub-v1",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();
    assert_eq!(
        fs::read(dest.join("resources/app.asar")).unwrap(),
        b"payload-1.0.0"
    );

    // 2. Branch A (Roll-forward): Upgrade v1 -> v2 crashes right after moving v1 to `.old`
    //    and BEFORE renaming `.new` to `dest`!
    let (zip_v2, sha_v2) = make_zip("v2.zip", "2.0.0");
    let crash_err = publish_portable_zip_install(
        &shared,
        "codex-app",
        "codex",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest,
        &[],
        "pub-v2",
        "unlocked",
        &audit,
        None,
        DirPublishFault::AfterOldMovedBeforeNewPublished,
    )
    .unwrap_err();
    assert!(crash_err
        .to_string()
        .contains("AfterOldMovedBeforeNewPublished"));
    assert!(
        !dest.exists(),
        "target dir should be absent at the mid-swap crash point"
    );

    // Retry publish v2 -> detects intact `.new` fingerprint and rolls forward cleanly!
    let recovered_v2 = publish_portable_zip_install(
        &shared,
        "codex-app",
        "codex",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest,
        &[],
        "pub-v2-retry",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();
    assert!(recovered_v2.recovered_from_interrupted_publish);
    assert!(!recovered_v2.rolled_back_to_previous);
    assert_eq!(recovered_v2.version, "2.0.0");
    assert_eq!(
        fs::read(dest.join("resources/app.asar")).unwrap(),
        b"payload-2.0.0"
    );
    let v2_fp = compute_dir_tree_fingerprint(&dest).unwrap();

    // Audit recorded pub-v2 exactly once (idempotent!)
    let v2_audits: Vec<_> = audit
        .snapshot()
        .into_iter()
        .filter(|r| r.tx_id.as_deref() == Some("pub-v2"))
        .collect();
    assert_eq!(v2_audits.len(), 1);

    // 3. Branch B (Roll-back): Upgrade v2 -> v3 crashes at `AfterOldMovedBeforeNewPublished`,
    //    AND `.new` is corrupted before restart -> recovery MUST roll back cleanly to intact v2.0.0!
    let (zip_v3, sha_v3) = make_zip("v3.zip", "3.0.0");
    let _ = publish_portable_zip_install(
        &shared,
        "codex-app",
        "codex",
        "3.0.0",
        &zip_v3,
        &sha_v3,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v3.clone(),
            manifest_sha256: sha_v3.clone(),
        },
        &dest,
        &[],
        "pub-v3",
        "unlocked",
        &audit,
        None,
        DirPublishFault::AfterOldMovedBeforeNewPublished,
    )
    .unwrap_err();
    assert!(!dest.exists());

    // Tamper with `.new` staging dir so roll-forward fingerprint check fails
    let staging_v3 = tx_engine::tx_scoped_sibling_path(&dest, "pub-v3", "new");
    fs::write(staging_v3.join("resources/app.asar"), b"CORRUPTED-V3").unwrap();

    let lock = shared
        .try_acquire_lock(&dest, "unlocked", "recover-v3", "recover")
        .unwrap();
    let rolled_back = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
        .unwrap()
        .expect("should recover interrupted publish");
    drop(lock);

    assert!(rolled_back.recovered_from_interrupted_publish);
    assert!(rolled_back.rolled_back_to_previous);
    assert_eq!(
        fs::read(dest.join("resources/app.asar")).unwrap(),
        b"payload-2.0.0"
    );
    assert_eq!(compute_dir_tree_fingerprint(&dest).unwrap(), v2_fp);
    assert!(!staging_v3.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_1_first_install_refuses_unmanaged_non_empty_directory_and_wrong_app_upgrade() {
    let dir = fresh_temp_dir("p1-1-unmanaged");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();

    // 1. Pre-existing unmanaged non-empty directory with user's precious files
    let user_docs = dir.join("user-folder");
    fs::create_dir_all(user_docs.join("sub")).unwrap();
    fs::write(user_docs.join("notes.txt"), b"IMPORTANT-USER-NOTES").unwrap();
    fs::write(user_docs.join("sub/photo.bin"), b"PHOTO-BYTES").unwrap();

    let zip_bytes = zip_from_pairs(&[("App.exe", b"EXE-V1")]);
    let zip_path = dir.join("app.zip");
    fs::write(&zip_path, &zip_bytes).unwrap();
    let zip_sha = sha256_hex(&zip_bytes);

    let err = publish_portable_zip_install(
        &shared,
        "codex-app",
        "codex",
        "1.0.0",
        &zip_path,
        &zip_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: zip_sha.clone(),
        },
        &user_docs,
        &[],
        "pub-unmanaged",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap_err();
    assert!(matches!(err, InstallerError::PreconditionFailed(_)));
    assert_eq!(
        fs::read(user_docs.join("notes.txt")).unwrap(),
        b"IMPORTANT-USER-NOTES"
    );
    assert_eq!(
        fs::read(user_docs.join("sub/photo.bin")).unwrap(),
        b"PHOTO-BYTES"
    );
    assert!(!user_docs.join("App.exe").exists());

    // 2. Install `app_a` into a clean directory, then try to "upgrade" same dir as `app_b` -> REFUSED!
    let managed_dir = dir.join("managed-app");
    publish_portable_zip_install(
        &shared,
        "app-a-id",
        "codex",
        "1.0.0",
        &zip_path,
        &zip_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: zip_sha.clone(),
        },
        &managed_dir,
        &[],
        "pub-a",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    let wrong_app_err = publish_portable_zip_install(
        &shared,
        "app-a-id",
        "claude",
        "2.0.0",
        &zip_path,
        &zip_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: zip_sha.clone(),
        },
        &managed_dir,
        &[],
        "pub-wrong-app",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap_err();
    assert!(matches!(
        wrong_app_err,
        InstallerError::InstallIdConflict(_)
    ));
    assert_eq!(
        get_managed_install(&shared, "app-a-id")
            .unwrap()
            .unwrap()
            .app_id,
        "codex"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_3_rename_to_journal_crash_windows_recover_cleanly_on_restart() {
    let dir = fresh_temp_dir("p1-3-rename-windows");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();

    let make_zip = |name: &str, ver: &str| {
        let bytes = zip_from_pairs(&[
            ("Codex.exe", format!("exe-{ver}").as_bytes()),
            ("resources/app.asar", format!("asar-{ver}").as_bytes()),
        ]);
        let path = dir.join(name);
        fs::write(&path, &bytes).unwrap();
        let sha = sha256_hex(&bytes);
        (path, sha)
    };

    // Window 1 (Fresh install): crash right after `rename(staging, dest)` BEFORE `NewPublished` journal!
    let dest_fresh = dir.join("fresh-app");
    let (zip_v1, sha_v1) = make_zip("v1.zip", "1.0.0");
    let err = publish_portable_zip_install(
        &shared,
        "fresh-id",
        "codex",
        "1.0.0",
        &zip_v1,
        &sha_v1,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v1.clone(),
            manifest_sha256: sha_v1.clone(),
        },
        &dest_fresh,
        &[],
        "tx-fresh-win",
        "unlocked",
        &audit,
        None,
        DirPublishFault::AfterNewRenamedBeforeNewPublishedJournal,
    )
    .unwrap_err();
    assert!(err
        .to_string()
        .contains("AfterNewRenamedBeforeNewPublishedJournal"));
    assert!(dest_fresh.is_dir());
    assert!(get_managed_install(&shared, "fresh-id").unwrap().is_none());

    // Delete original ZIP to prove restart recovers ONLY from disk + `dir-publish.json`!
    fs::remove_file(&zip_v1).unwrap();
    let lock = shared
        .try_acquire_lock(&dest_fresh, "unlocked", "rec-fresh", "recover")
        .unwrap();
    let rec_fresh = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
        .unwrap()
        .expect("fresh rename window must recover");
    drop(lock);
    assert!(rec_fresh.recovered_from_interrupted_publish);
    assert!(!rec_fresh.rolled_back_to_previous);
    assert_eq!(
        get_managed_install(&shared, "fresh-id")
            .unwrap()
            .unwrap()
            .version,
        "1.0.0"
    );
    assert_eq!(
        audit
            .snapshot()
            .iter()
            .filter(|r| r.tx_id.as_deref() == Some("tx-fresh-win"))
            .count(),
        1
    );

    // Window 2 (Upgrade): crash right after `rename(dest, old)` BEFORE `OldMovedAside` journal!
    let (zip_v2, sha_v2) = make_zip("v2.zip", "2.0.0");
    let err = publish_portable_zip_install(
        &shared,
        "fresh-id",
        "codex",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest_fresh,
        &[],
        "tx-upg-win-a",
        "unlocked",
        &audit,
        None,
        DirPublishFault::AfterOldMovedBeforeOldMovedJournal,
    )
    .unwrap_err();
    assert!(err
        .to_string()
        .contains("AfterOldMovedBeforeOldMovedJournal"));
    assert!(
        !dest_fresh.exists(),
        "old moved aside, dest temporarily absent"
    );

    let lock = shared
        .try_acquire_lock(&dest_fresh, "unlocked", "rec-upg-a", "recover")
        .unwrap();
    let rec_upg = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
        .unwrap()
        .expect("upgrade old-moved window must roll forward cleanly");
    drop(lock);
    assert!(rec_upg.recovered_from_interrupted_publish);
    assert!(!rec_upg.rolled_back_to_previous);
    assert_eq!(
        fs::read(dest_fresh.join("resources/app.asar")).unwrap(),
        b"asar-2.0.0"
    );
    assert_eq!(
        get_managed_install(&shared, "fresh-id")
            .unwrap()
            .unwrap()
            .version,
        "2.0.0"
    );
    assert_eq!(
        audit
            .snapshot()
            .iter()
            .filter(|r| r.tx_id.as_deref() == Some("tx-upg-win-a"))
            .count(),
        1
    );

    // Window 3 (Upgrade rollback): crash at `AfterOldMovedBeforeOldMovedJournal` + corrupted `.new` -> rolls back to v2!
    let (zip_v3, sha_v3) = make_zip("v3.zip", "3.0.0");
    let _ = publish_portable_zip_install(
        &shared,
        "fresh-id",
        "codex",
        "3.0.0",
        &zip_v3,
        &sha_v3,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v3.clone(),
            manifest_sha256: sha_v3.clone(),
        },
        &dest_fresh,
        &[],
        "tx-upg-win-rb",
        "unlocked",
        &audit,
        None,
        DirPublishFault::AfterOldMovedBeforeOldMovedJournal,
    )
    .unwrap_err();
    let staged_v3 = tx_engine::tx_scoped_sibling_path(&dest_fresh, "tx-upg-win-rb", "new");
    fs::write(staged_v3.join("resources/app.asar"), b"CORRUPTED").unwrap();
    let lock = shared
        .try_acquire_lock(&dest_fresh, "unlocked", "rec-upg-rb", "recover")
        .unwrap();
    let rb = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
        .unwrap()
        .expect("damaged new in old-moved window must roll back");
    drop(lock);
    assert!(rb.rolled_back_to_previous);
    assert_eq!(
        fs::read(dest_fresh.join("resources/app.asar")).unwrap(),
        b"asar-2.0.0"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_a_upgrade_refuses_same_root_and_nested_protected_user_data() {
    let dir = fresh_temp_dir("p1-a-upgrade-protect");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("codex-app");

    let zip_v1_bytes = zip_from_pairs(&[
        ("Codex.exe", b"OLD-EXE-V1"),
        ("resources/app.asar", b"OLD-ASAR-V1"),
    ]);
    let zip_v2_bytes = zip_from_pairs(&[
        ("Codex.exe", b"NEW-EXE-V2"),
        ("resources/app.asar", b"NEW-ASAR-V2"),
    ]);
    let zip_v1 = dir.join("v1.zip");
    let zip_v2 = dir.join("v2.zip");
    fs::write(&zip_v1, &zip_v1_bytes).unwrap();
    fs::write(&zip_v2, &zip_v2_bytes).unwrap();
    let sha_v1 = sha256_hex(&zip_v1_bytes);
    let sha_v2 = sha256_hex(&zip_v2_bytes);

    // 1. Fresh install v1 into clean `dest`
    publish_portable_zip_install(
        &shared,
        "codex-app",
        "codex",
        "1.0.0",
        &zip_v1,
        &sha_v1,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v1.clone(),
            manifest_sha256: sha_v1.clone(),
        },
        &dest,
        &[],
        "pub-v1",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    // 2. Seed user config directly in `dest` (same root) AND chat DB inside `dest/user_home` (nested)
    let nested_home = dest.join("user_home");
    fs::create_dir_all(&nested_home).unwrap();
    let cfg_bytes = b"model = \"o3\"\n# keep-me\n";
    let chat_bytes = b"PRECIOUS-CHAT-DB-BYTES";
    fs::write(dest.join("config.toml"), cfg_bytes).unwrap();
    fs::write(nested_home.join("state_5.sqlite"), chat_bytes).unwrap();

    // 3. Upgrade with `protected_user_data = [dest]` (same root) MUST be refused!
    let err_same = publish_portable_zip_install(
        &shared,
        "codex-app",
        "codex",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest,
        std::slice::from_ref(&dest),
        "pub-v2-same",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap_err();
    assert!(matches!(err_same, InstallerError::PreconditionFailed(_)));

    // 4. Upgrade with `protected_user_data = [dest/user_home]` (nested) MUST be refused!
    let err_nested = publish_portable_zip_install(
        &shared,
        "codex-app",
        "codex",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest,
        std::slice::from_ref(&nested_home),
        "pub-v2-nested",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap_err();
    assert!(matches!(err_nested, InstallerError::PreconditionFailed(_)));

    // Old binary, config, and nested chat DB MUST ALL remain 100% byte-for-byte intact!
    assert_eq!(fs::read(dest.join("Codex.exe")).unwrap(), b"OLD-EXE-V1");
    assert_eq!(
        fs::read(dest.join("resources/app.asar")).unwrap(),
        b"OLD-ASAR-V1"
    );
    assert_eq!(fs::read(dest.join("config.toml")).unwrap(), cfg_bytes);
    assert_eq!(
        fs::read(nested_home.join("state_5.sqlite")).unwrap(),
        chat_bytes
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p2_1_same_content_different_zip_comment_rollback_keeps_old_record_and_zero_update_audit() {
    let dir = fresh_temp_dir("p2-1-same-content-zip");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("portable-same-content");

    let zip_a_bytes = zip_from_pairs(&[
        ("App.exe", b"IDENTICAL-EXE-CONTENT"),
        ("resources/app.asar", b"IDENTICAL-ASAR-CONTENT"),
    ]);
    let zip_b_bytes = append_zip_archive_comment(&zip_a_bytes, b"repackaged-mirror-comment-v2");
    let sha_a = sha256_hex(&zip_a_bytes);
    let sha_b = sha256_hex(&zip_b_bytes);
    assert_ne!(
        sha_a, sha_b,
        "archive comment must produce distinct ZIP SHA-256"
    );

    let zip_a = dir.join("pkg-a.zip");
    let zip_b = dir.join("pkg-b.zip");
    fs::write(&zip_a, &zip_a_bytes).unwrap();
    fs::write(&zip_b, &zip_b_bytes).unwrap();

    let prov_a = ManifestProvenance::UserSuppliedLocal {
        source_path: zip_a.clone(),
        manifest_sha256: sha_a.clone(),
    };
    let prov_b = ManifestProvenance::UserSuppliedLocal {
        source_path: zip_b.clone(),
        manifest_sha256: sha_b.clone(),
    };

    // 1. Install ZIP A (v1.0.0)
    publish_portable_zip_install(
        &shared,
        "same-content-app",
        "demo",
        "1.0.0",
        &zip_a,
        &sha_a,
        prov_a.clone(),
        &dest,
        &[],
        "pub-a",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();
    assert_eq!(
        audit
            .snapshot()
            .iter()
            .filter(|r| r.action == "app-update")
            .count(),
        0
    );

    // 2. Start upgrade with ZIP B (v2.0.0, identical extracted content!), crash at `AfterOldMovedBeforeNewPublished`
    let _ = publish_portable_zip_install(
        &shared,
        "same-content-app",
        "demo",
        "2.0.0",
        &zip_b,
        &sha_b,
        prov_b,
        &dest,
        &[],
        "pub-b",
        "unlocked",
        &audit,
        None,
        DirPublishFault::AfterOldMovedBeforeNewPublished,
    )
    .unwrap_err();
    assert!(!dest.exists());

    // 3. Simulate synchronous rollback: old restored to `dest` AND `.new` already deleted, leaving `dir-publish.json`!
    let old_backup = tx_engine::tx_scoped_sibling_path(&dest, "pub-b", "old");
    let staging_dir = tx_engine::tx_scoped_sibling_path(&dest, "pub-b", "new");
    fs::rename(&old_backup, &dest).unwrap();
    fs::remove_dir_all(&staging_dir).unwrap();
    assert!(dest.is_dir() && !old_backup.exists() && !staging_dir.exists());

    // 4. Recovery MUST recognize rollback (`rolled_back_to_previous == true`), keep ZIP A's record & provenance,
    //    and emit ZERO `app-update` audit records!
    let lock = shared
        .try_acquire_lock(&dest, "unlocked", "rec-same-content", "recover")
        .unwrap();
    let rec = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
        .unwrap()
        .expect("must recover synchronous rollback");
    assert!(
        rec.rolled_back_to_previous,
        "same-content ZIP rollback with absent .old must NEVER be misclassified as an upgrade!"
    );
    assert!(!lock.install_state_dir().join("dir-publish.json").exists());
    drop(lock);

    let saved = get_managed_install(&shared, "same-content-app")
        .unwrap()
        .unwrap();
    assert_eq!(saved.version, "1.0.0");
    assert_eq!(saved.artifact_sha256, sha_a);
    assert_eq!(saved.provenance, prov_a);
    assert_eq!(
        audit
            .snapshot()
            .iter()
            .filter(|r| r.action == "app-update")
            .count(),
        0,
        "rollback must NOT emit an app-update audit record!"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn registry_lock_upsert_and_publish_recovery_reject_cross_root_install_id_rebind() {
    let dir = fresh_temp_dir("registry-lock-rebind");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest_a = dir.join("app-a");
    let dest_b = dir.join("app-b");

    let zip_a_bytes = zip_from_pairs(&[("App.exe", b"EXE-A-1.0")]);
    let zip_b_bytes = zip_from_pairs(&[("App.exe", b"EXE-B-2.0")]);
    let zip_a = dir.join("app-a.zip");
    let zip_b = dir.join("app-b.zip");
    fs::write(&zip_a, &zip_a_bytes).unwrap();
    fs::write(&zip_b, &zip_b_bytes).unwrap();
    let sha_a = sha256_hex(&zip_a_bytes);
    let sha_b = sha256_hex(&zip_b_bytes);

    // 1. B crashes right AFTER `rename(staging, dest_b)` and BEFORE `NewPublished` journal update
    //    (Window B -> zero records in `managed-installs.json`, `dir-publish.json` still Staging).
    let crash = publish_portable_zip_install(
        &shared,
        "shared-engine-id",
        "demo",
        "2.0.0",
        &zip_b,
        &sha_b,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_b.clone(),
            manifest_sha256: sha_b.clone(),
        },
        &dest_b,
        &[],
        "pub-b-winb",
        "unlocked",
        &audit,
        None,
        DirPublishFault::AfterNewRenamedBeforeNewPublishedJournal,
    )
    .unwrap_err();
    assert!(crash
        .to_string()
        .contains("AfterNewRenamedBeforeNewPublishedJournal"));
    assert!(list_managed_installs(&shared).unwrap().is_empty());

    // New publications reserve the ID even when the process is gone.
    let competing = || {
        publish_portable_zip_install(
            &shared,
            "shared-engine-id",
            "demo",
            "1.0.0",
            &zip_a,
            &sha_a,
            ManifestProvenance::UserSuppliedLocal {
                source_path: zip_a.clone(),
                manifest_sha256: sha_a.clone(),
            },
            &dest_a,
            &[],
            "pub-a-normal",
            "unlocked",
            &audit,
            None,
            DirPublishFault::None,
        )
    };
    assert!(matches!(
        competing(),
        Err(InstallerError::InstallIdConflict(_))
    ));
    assert!(!dest_a.exists());
    assert!(list_managed_installs(&shared).unwrap().is_empty());
    assert!(audit.snapshot().is_empty());

    // Continue the original recovery regression against a pre-reservation
    // installation: its v2 journal exists, but there is no reservation index.
    let legacy_base = dir.join("legacy-shared");
    let (_, b_state) = shared.install_dir_for(&dest_b).unwrap();
    let legacy = SharedStateRoot::with_base_dir(legacy_base);
    let (_, legacy_state) = legacy.install_dir_for(&dest_b).unwrap();
    fs::create_dir_all(&legacy_state).unwrap();
    fs::copy(
        b_state.join("dir-publish.json"),
        legacy_state.join("dir-publish.json"),
    )
    .unwrap();
    let shared = legacy;

    // 2. A installs normally at `dest_a` with the SAME `install_id`.
    publish_portable_zip_install(
        &shared,
        "shared-engine-id",
        "demo",
        "1.0.0",
        &zip_a,
        &sha_a,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_a.clone(),
            manifest_sha256: sha_a.clone(),
        },
        &dest_a,
        &[],
        "pub-a-normal",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();
    let rec_a = get_managed_install(&shared, "shared-engine-id")
        .unwrap()
        .unwrap();
    assert_eq!(rec_a.version, "1.0.0");

    // 3. Direct `upsert_managed_install` attempting to rebind `"shared-engine-id"` to `dest_b`
    //    (or a different app/method/binary) MUST be rejected inside `managed-installs.lock`!
    let mut bad_rebind = rec_a.clone();
    bad_rebind.install_root = dest_b.clone();
    bad_rebind.version = "2.0.0".into();
    let upsert_err = installer::upsert_managed_install(&shared, bad_rebind).unwrap_err();
    assert!(matches!(upsert_err, InstallerError::InstallIdConflict(_)));
    assert_eq!(
        get_managed_install(&shared, "shared-engine-id")
            .unwrap()
            .unwrap(),
        rec_a
    );

    // 4. Recovering B's interrupted Window-B publish MUST fail under `managed-installs.lock`,
    //    leaving A's record intact, B's `dir-publish.json` preserved, and zero audit added for B!
    let b_lock = shared
        .try_acquire_lock(&dest_b, "unlocked", "rec-b", "recover-publish")
        .unwrap();
    let rec_err = recover_interrupted_dir_publish_under_lock(&shared, &b_lock, &audit).unwrap_err();
    assert!(matches!(rec_err, InstallerError::InstallIdConflict(_)));
    assert_eq!(
        list_managed_installs(&shared).unwrap(),
        vec![rec_a],
        "A's registration must remain untouched after B's conflicted recovery"
    );
    let b_marker = b_lock.install_state_dir().join("dir-publish.json");
    assert!(
        b_marker.is_file(),
        "B's dir-publish.json must be preserved on binding conflict"
    );
    let b_jrn: installer::DirPublishJournal =
        serde_json::from_slice(&fs::read(&b_marker).unwrap()).unwrap();
    assert!(!b_jrn.record_persisted);
    assert!(!b_jrn.audit_committed);
    assert_eq!(audit.snapshot().len(), 1);
    drop(b_lock);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p2_fast_return_requires_matching_install_id_and_rejects_foreign_id_on_recovered_dir() {
    let dir = fresh_temp_dir("p2-fast-return-id");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("app-b");

    let zip_bytes = zip_from_pairs(&[("App.exe", b"EXE-SAME-ZIP")]);
    let zip_path = dir.join("same.zip");
    fs::write(&zip_path, &zip_bytes).unwrap();
    let sha = sha256_hex(&zip_bytes);

    // 1. Install under ID `J` crashes after publish and before registration/audit.
    let err_j = publish_portable_zip_install(
        &shared,
        "id-j",
        "demo",
        "1.0.0",
        &zip_path,
        &sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: sha.clone(),
        },
        &dest,
        &[],
        "pub-j",
        "unlocked",
        &audit,
        None,
        DirPublishFault::AfterNewPublishedBeforeAudit,
    )
    .unwrap_err();
    assert!(err_j.to_string().contains("AfterNewPublishedBeforeAudit"));

    // 2. Caller invokes publish on the same `dest` and same ZIP with DIFFERENT ID `K`:
    //    must recover `J` cleanly, MUST NOT fast-return `J`'s outcome as `K`'s success,
    //    and must reject `K` because `dest` now belongs to `J`!
    let err_k = publish_portable_zip_install(
        &shared,
        "id-k",
        "demo",
        "1.0.0",
        &zip_path,
        &sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: sha.clone(),
        },
        &dest,
        &[],
        "pub-k",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap_err();
    assert!(
        matches!(err_k, InstallerError::PreconditionFailed(_)),
        "expected PreconditionFailed for foreign ID K on J's recovered dir, got: {err_k:?}"
    );

    // 3. Verify `J` is cleanly registered & audited, `K` is NOT registered, and files remain intact.
    let records = list_managed_installs(&shared).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].install_id, "id-j");
    assert!(get_managed_install(&shared, "id-k").unwrap().is_none());
    assert_eq!(fs::read(dest.join("App.exe")).unwrap(), b"EXE-SAME-ZIP");
    assert_eq!(audit.snapshot().len(), 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn portable_upgrade_preserves_unowned_user_files_via_owned_files_manifest_across_crash_recovery() {
    let dir = fresh_temp_dir("owned-files-preserve");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("codex-portable");

    let zip_v1 = dir.join("v1.zip");
    let zip_v2 = dir.join("v2.zip");
    let zip_v3 = dir.join("v3.zip");
    let v1_bytes = zip_from_pairs(&[
        ("app/Codex.exe", b"EXE-V1"),
        ("app/resources/app.asar", b"ASAR-V1"),
    ]);
    let v2_bytes = zip_from_pairs(&[
        ("app/Codex.exe", b"EXE-V2"),
        ("app/resources/app.asar", b"ASAR-V2"),
    ]);
    let v3_bytes = zip_from_pairs(&[
        ("app/Codex.exe", b"EXE-V3"),
        ("app/resources/app.asar", b"ASAR-V3"),
    ]);
    fs::write(&zip_v1, &v1_bytes).unwrap();
    fs::write(&zip_v2, &v2_bytes).unwrap();
    fs::write(&zip_v3, &v3_bytes).unwrap();
    let sha_v1 = sha256_hex(&v1_bytes);
    let sha_v2 = sha256_hex(&v2_bytes);
    let sha_v3 = sha256_hex(&v3_bytes);

    // 1. Fresh install v1 -> writes authoritative `cca-owned-files.txt`.
    let out1 = publish_portable_zip_install(
        &shared,
        "owned-demo",
        "codex",
        "1.0.0",
        &zip_v1,
        &sha_v1,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v1.clone(),
            manifest_sha256: sha_v1.clone(),
        },
        &dest,
        &[],
        "pub-v1",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();
    assert!(out1.preserved_user_files_dir.is_none());
    let manifest_text =
        fs::read_to_string(dest.join(installer::OWNED_FILES_MANIFEST_NAME)).unwrap();
    assert!(manifest_text.contains("app/Codex.exe"));
    assert!(manifest_text.contains("app/resources/app.asar"));

    // 2. User drops personal files at root and inside `app/`.
    fs::create_dir_all(dest.join("my-project")).unwrap();
    fs::write(dest.join("my-project/notes.md"), b"USER-ROOT-NOTES").unwrap();
    fs::write(dest.join("app/user-script.ps1"), b"USER-APP-SCRIPT").unwrap();

    // 3. Upgrade to v2 crashes AFTER swap and BEFORE registration/cleanup/audit.
    let err_v2 = publish_portable_zip_install(
        &shared,
        "owned-demo",
        "codex",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest,
        &[],
        "pub-v2",
        "unlocked",
        &audit,
        None,
        DirPublishFault::AfterNewPublishedBeforeAudit,
    )
    .unwrap_err();
    assert!(err_v2.to_string().contains("AfterNewPublishedBeforeAudit"));

    // 4. Restart recovery finalizes v2 -> preserves BOTH user-added files in sibling preserved dir!
    let lock = shared
        .try_acquire_lock(&dest, "unlocked", "rec-v2", "recover-publish")
        .unwrap();
    let recovered = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
        .unwrap()
        .expect("must recover interrupted v2 publish");
    drop(lock);

    let preserved = recovered
        .preserved_user_files_dir
        .expect("unowned user files MUST be preserved on upgrade");
    assert!(preserved.is_dir());
    assert_eq!(
        fs::read(preserved.join("my-project/notes.md")).unwrap(),
        b"USER-ROOT-NOTES"
    );
    assert_eq!(
        fs::read(preserved.join("app/user-script.ps1")).unwrap(),
        b"USER-APP-SCRIPT"
    );
    assert_eq!(fs::read(dest.join("app/Codex.exe")).unwrap(), b"EXE-V2");
    assert!(audit
        .snapshot()
        .iter()
        .any(|r| r.action == "app-update" && r.note.contains("用户新增文件")));

    // 5. Clean upgrade to v3 with NO extra user files -> `preserved_user_files_dir` is None!
    let out3 = publish_portable_zip_install(
        &shared,
        "owned-demo",
        "codex",
        "3.0.0",
        &zip_v3,
        &sha_v3,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v3.clone(),
            manifest_sha256: sha_v3.clone(),
        },
        &dest,
        &[],
        "pub-v3",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();
    assert!(out3.preserved_user_files_dir.is_none());
    assert_eq!(fs::read(dest.join("app/Codex.exe")).unwrap(), b"EXE-V3");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn m2_2h_p1_legacy_no_manifest_upgrade_interrupted_preservation_retry_and_preexisting_manifest_zip()
{
    let dir = fresh_temp_dir("m2_2h_p1_preserve_regressions");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("codex-legacy");

    // 1. ZIP already containing a stale `cca-owned-files.txt` must import cleanly without Win32 80!
    let zip_with_manifest = dir.join("with_manifest_v1.zip");
    let v1_bytes = zip_from_pairs(&[
        ("app/Codex.exe", b"EXE-V1" as &[u8]),
        ("app/resources/app.asar", b"ASAR-V1" as &[u8]),
        (
            installer::OWNED_FILES_MANIFEST_NAME,
            b"stale-entry\n" as &[u8],
        ),
    ]);
    let zip_v2 = dir.join("v2.zip");
    let v2_bytes = zip_from_pairs(&[
        ("app/Codex.exe", b"EXE-V2" as &[u8]),
        ("app/resources/app.asar", b"ASAR-V2" as &[u8]),
    ]);
    let zip_v3 = dir.join("v3.zip");
    let v3_bytes = zip_from_pairs(&[
        ("app/Codex.exe", b"EXE-V3" as &[u8]),
        ("app/resources/app.asar", b"ASAR-V3" as &[u8]),
    ]);
    fs::write(&zip_with_manifest, &v1_bytes).unwrap();
    fs::write(&zip_v2, &v2_bytes).unwrap();
    fs::write(&zip_v3, &v3_bytes).unwrap();
    let sha_v1 = sha256_hex(&v1_bytes);
    let sha_v2 = sha256_hex(&v2_bytes);
    let sha_v3 = sha256_hex(&v3_bytes);

    publish_portable_zip_install(
        &shared,
        "legacy-id",
        "codex",
        "1.0.0",
        &zip_with_manifest,
        &sha_v1,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_with_manifest.clone(),
            manifest_sha256: sha_v1.clone(),
        },
        &dest,
        &[],
        "pub-v1",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();
    let manifest_after =
        fs::read_to_string(dest.join(installer::OWNED_FILES_MANIFEST_NAME)).unwrap();
    assert!(manifest_after.contains("app/Codex.exe"));
    assert!(!manifest_after.contains("stale-entry"));

    // 2. Simulate legacy M2.2-L install by deleting `cca-owned-files.txt`, then add a user note.
    fs::remove_file(dest.join(installer::OWNED_FILES_MANIFEST_NAME)).unwrap();
    fs::write(dest.join("user-note.txt"), b"DO-NOT-LOSE-LEGACY-NOTE").unwrap();

    let out2 = publish_portable_zip_install(
        &shared,
        "legacy-id",
        "codex",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest,
        &[],
        "pub-v2",
        "unlocked",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();
    let legacy_preserved = out2
        .preserved_user_files_dir
        .expect("legacy install without manifest MUST preserve files instead of silently deleting");
    assert_eq!(
        fs::read(legacy_preserved.join("user-note.txt")).unwrap(),
        b"DO-NOT-LOSE-LEGACY-NOTE"
    );
    assert_eq!(fs::read(dest.join("app/Codex.exe")).unwrap(), b"EXE-V2");

    // 3. Simulate interrupted preservation copy with TWO user files:
    //    File 1 already copied (and even partially torn in another run!), File 2 locked by Windows
    //    share-mode=0 handle on first recovery attempt, then unlocked -> subsequent retries MUST succeed!
    fs::write(dest.join("note-a.txt"), b"USER-FILE-A").unwrap();
    fs::write(dest.join("note-b.txt"), b"USER-FILE-B").unwrap();

    let err_v3 = publish_portable_zip_install(
        &shared,
        "legacy-id",
        "codex",
        "3.0.0",
        &zip_v3,
        &sha_v3,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v3.clone(),
            manifest_sha256: sha_v3.clone(),
        },
        &dest,
        &[],
        "pub-v3",
        "unlocked",
        &audit,
        None,
        DirPublishFault::AfterNewPublishedBeforeAudit,
    )
    .unwrap_err();
    assert!(err_v3.to_string().contains("AfterNewPublishedBeforeAudit"));

    // Lock `note-b.txt` inside `.old` exclusively on Windows so recovery copies `note-a.txt`
    // and fails mid-preservation on `note-b.txt`!
    let old_dir = tx_engine::tx_scoped_sibling_path(&dest, "pub-v3", "old");
    assert!(old_dir.is_dir());
    let preserved_expected = dir.join("codex-legacy-Preserved-Files-pub-v3");
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let locked_file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(old_dir.join("note-b.txt"))
            .unwrap();
        let lock = shared
            .try_acquire_lock(&dest, "unlocked", "rec-v3-a", "recover-publish")
            .unwrap();
        let blocked = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit);
        assert!(
            blocked.is_err(),
            "locked second file must abort preservation before removing old dir"
        );
        drop(lock);
        assert!(
            preserved_expected.join("note-a.txt").is_file(),
            "first file was already copied before failure on second file"
        );
        assert!(
            old_dir.is_dir(),
            "old backup dir must remain until all files preserved"
        );
        drop(locked_file);
    }
    #[cfg(not(windows))]
    {
        fs::create_dir_all(&preserved_expected).unwrap();
        fs::write(preserved_expected.join("note-a.txt"), b"PARTIAL-TORN").unwrap();
    }

    // Retry recovery after unlocking -> must cleanly overwrite/skip file 1, copy file 2, remove .old,
    // clear marker, and record exactly ONE `app-update` audit for pub-v3!
    let lock = shared
        .try_acquire_lock(&dest, "unlocked", "rec-v3-b", "recover-publish")
        .unwrap();
    let rec = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
        .unwrap()
        .expect("second recovery must complete cleanly without AlreadyExists");
    // Repeated recovery call is an idempotent no-op.
    assert!(
        recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
            .unwrap()
            .is_none()
    );
    drop(lock);

    let preserved_v3 = rec.preserved_user_files_dir.unwrap();
    assert_eq!(
        fs::canonicalize(&preserved_v3).unwrap(),
        fs::canonicalize(&preserved_expected).unwrap()
    );
    assert_eq!(
        fs::read(preserved_v3.join("note-a.txt")).unwrap(),
        b"USER-FILE-A"
    );
    assert_eq!(
        fs::read(preserved_v3.join("note-b.txt")).unwrap(),
        b"USER-FILE-B"
    );
    assert!(!old_dir.exists());
    assert_eq!(
        get_managed_install(&shared, "legacy-id")
            .unwrap()
            .unwrap()
            .version,
        "3.0.0"
    );
    let v3_audits = audit
        .snapshot()
        .into_iter()
        .filter(|r| r.tx_id.as_deref() == Some("pub-v3") && r.action == "app-update")
        .count();
    assert_eq!(v3_audits, 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn slice3_v1_install_and_upgrade_resume_after_rename_without_zip_or_kind() {
    let dir = fresh_temp_dir("v1-dir-publish");
    let dest = dir.join("app");
    let store = dir.join("state");
    let audit = MemoryAuditSink::new();
    let install_id = "legacy-id";

    for (version, tx_id, had_previous, expected_action) in [
        ("1.0", "old-install", false, "app-install"),
        ("2.0", "old-upgrade", true, "app-update"),
    ] {
        let shared = SharedStateRoot::with_base_dir(store.clone());
        let bytes = zip_from_pairs(&[("app.bin", version.as_bytes())]);
        let zip = dir.join("package.zip");
        fs::write(&zip, &bytes).unwrap();
        let digest = sha256_hex(&bytes);
        let provenance = ManifestProvenance::UserSuppliedLocal {
            source_path: zip.clone(),
            manifest_sha256: digest.clone(),
        };
        let prior_fingerprint = if had_previous {
            Some(compute_dir_tree_fingerprint(&dest).unwrap())
        } else {
            None
        };
        let err = publish_portable_zip_install(
            &shared,
            install_id,
            "codex",
            version,
            &zip,
            &digest,
            provenance.clone(),
            &dest,
            &[],
            tx_id,
            "unlocked",
            &audit,
            None,
            DirPublishFault::AfterNewRenamedBeforeNewPublishedJournal,
        )
        .unwrap_err();
        assert!(err
            .to_string()
            .contains("AfterNewRenamedBeforeNewPublishedJournal"));
        let (_, state_dir) = shared.install_dir_for(&dest).unwrap();
        let marker = state_dir.join("dir-publish.json");
        let new: serde_json::Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
        assert_eq!(new["schemaVersion"], 1);
        // The earlier, ZIP-only reader requires version and ignores publishKind.
        #[derive(serde::Deserialize)]
        struct ZipOnly {
            version: String,
        }
        assert!(serde_json::from_value::<ZipOnly>(new.clone()).is_err());
        assert_eq!(new["clientVersion"], version);
        assert_eq!(
            new["publishKind"]["kind"],
            if had_previous {
                "portable-zip-upgrade"
            } else {
                "portable-zip-install"
            }
        );

        // Historical wire fixture is defined independently of the current journal serializer.
        let legacy = serde_json::json!({
            "schemaVersion": 1, "txId": tx_id, "installId": install_id,
            "appId": "codex", "version": version, "artifactSha256": digest, "provenance": provenance,
            "phase": if had_previous { "old-moved-aside" } else { "staging" },
            "destRoot": dest, "stagingDir": tx_engine::tx_scoped_sibling_path(&dest, tx_id, "new"),
            "oldBackupDir": tx_engine::tx_scoped_sibling_path(&dest, tx_id, "old"),
            "hadPreviousInstall": had_previous, "expectedNewFingerprint": compute_dir_tree_fingerprint(&dest).unwrap(),
            "previousOldFingerprint": prior_fingerprint, "recordPersisted": false, "auditCommitted": false
        });
        let mut malformed = legacy.clone();
        assert_eq!(
            serde_json::from_value::<ZipOnly>(legacy.clone())
                .unwrap()
                .version,
            version
        );
        malformed["schemaVersion"] = 2.into();
        fs::write(&marker, serde_json::to_vec(&malformed).unwrap()).unwrap();
        fs::remove_file(&zip).unwrap();
        let stale = state_dir.join("store-provenance.json");
        fs::write(&stale, b"stale credential").unwrap();
        drop(shared);

        let restarted = SharedStateRoot::with_base_dir(store.clone());
        let lock = restarted
            .try_acquire_lock(&dest, "unlocked", "restart", "recover")
            .unwrap();
        assert!(recover_interrupted_dir_publish_under_lock(&restarted, &lock, &audit).is_err());
        assert!(marker.is_file() && stale.is_file());
        let mut stripped = new.clone();
        stripped.as_object_mut().unwrap().remove("publishKind");
        assert!(
            installer::DirPublishJournal::decode(&serde_json::to_vec(&stripped).unwrap()).is_err()
        );
        let mut tagged = malformed.clone();
        tagged["publishKind"] = new["publishKind"].clone();
        let current =
            installer::DirPublishJournal::decode(&serde_json::to_vec(&tagged).unwrap()).unwrap();
        assert_eq!(current.had_previous_install, had_previous);
        let mut conflicting = tagged.clone();
        conflicting["hadPreviousInstall"] = (!had_previous).into();
        assert!(
            installer::DirPublishJournal::decode(&serde_json::to_vec(&conflicting).unwrap())
                .is_err()
        );
        let mut explicit_null = legacy.clone();
        explicit_null["publishKind"] = serde_json::Value::Null;
        assert!(
            installer::DirPublishJournal::decode(&serde_json::to_vec(&explicit_null).unwrap())
                .is_err()
        );
        tagged["schemaVersion"] = 3.into();
        assert!(
            installer::DirPublishJournal::decode(&serde_json::to_vec(&tagged).unwrap()).is_err()
        );
        fs::write(&marker, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let outcome = recover_interrupted_dir_publish_under_lock(&restarted, &lock, &audit)
            .unwrap()
            .unwrap();
        assert!(outcome.recovered_from_interrupted_publish && !outcome.rolled_back_to_previous);
        assert_eq!(fs::read(dest.join("app.bin")).unwrap(), version.as_bytes());
        assert_eq!(
            get_managed_install(&restarted, install_id)
                .unwrap()
                .unwrap()
                .version,
            version
        );
        assert!(!marker.exists() && !stale.exists());
        assert!(
            recover_interrupted_dir_publish_under_lock(&restarted, &lock, &audit)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            audit
                .snapshot()
                .iter()
                .filter(|r| r.tx_id.as_deref() == Some(tx_id) && r.action == expected_action)
                .count(),
            1
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn parent_sync_failure_leaves_published_directory_replayable_before_registration() {
    let dir = fresh_temp_dir("publish-parent-sync");
    let dest = dir.join("portable");
    let state = dir.join("state");
    let bytes = zip_from_pairs(&[("app.bin", b"new generation")]);
    let zip = dir.join("package.zip");
    fs::write(&zip, &bytes).unwrap();
    let digest = sha256_hex(&bytes);
    let audit = MemoryAuditSink::new();
    let shared = SharedStateRoot::with_base_dir(state.clone());
    let err = publish_portable_zip_install(
        &shared,
        "sync-id",
        "codex",
        "1.0",
        &zip,
        &digest,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip.clone(),
            manifest_sha256: digest.clone(),
        },
        &dest,
        &[],
        "sync-tx",
        "unlocked",
        &audit,
        None,
        DirPublishFault::NewGenerationParentSyncFailure,
    )
    .unwrap_err();
    assert!(matches!(err, installer::InstallerError::Io(_)));
    let (_, installation) = shared.install_dir_for(&dest).unwrap();
    let marker = installation.join("dir-publish.json");
    let journal: serde_json::Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    assert_eq!(journal["phase"], "staging");
    assert!(get_managed_install(&shared, "sync-id").unwrap().is_none());
    assert!(audit.snapshot().is_empty());
    assert_eq!(fs::read(dest.join("app.bin")).unwrap(), b"new generation");
    fs::remove_file(zip).unwrap();
    drop(shared);
    let shared = SharedStateRoot::with_base_dir(state);
    let lock = shared
        .try_acquire_lock(&dest, "unlocked", "restart", "recover")
        .unwrap();
    let outcome = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
        .unwrap()
        .unwrap();
    assert!(outcome.recovered_from_interrupted_publish && !outcome.rolled_back_to_previous);
    assert!(!marker.exists());
    assert!(get_managed_install(&shared, "sync-id").unwrap().is_some());
    assert_eq!(audit.snapshot().len(), 1);
    drop(lock);
    fs::remove_dir_all(dir).unwrap();
}
