//! All profiles, SQLite databases and credentials in these tests are synthetic.
use super::*;
use crate::coordinator::connections::tests::MemoryVault;
use homes::Home;
use rusqlite::Connection;
use std::cell::Cell;

const APP: TargetApp = TargetApp::Codex;
const FROM: &str = "2.1.4";
const TO: &str = "2.1.3";

struct ChangeAtFinalProbe {
    probes: Cell<u32>,
    path: PathBuf,
    bytes: Vec<u8>,
}
impl ProcessProbe for ChangeAtFinalProbe {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        self.probes.set(self.probes.get() + 1);
        if self.probes.get() == 4 {
            fs::write(&self.path, &self.bytes).unwrap();
        }
        Ok(Vec::new())
    }
}

struct Closed;
impl ProcessProbe for Closed {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    manager: OperationCoordinator,
    vault: MemoryVault,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("home");
        fs::create_dir(&home).unwrap();
        let guard = PathGuard::empty();
        guard.allow_root(&home).unwrap();
        let manager = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(root.join("shared")),
            guard,
            AuditStore::open(root.join("audit.jsonl")),
            "Fixture",
        )
        .with_codex_config_path(home.join("config.toml"));
        Self {
            _temp: temp,
            root,
            home,
            manager,
            vault: MemoryVault::default(),
        }
    }

    fn preview(&self) -> DowngradeSnapshotPreview {
        self.manager
            .preview_downgrade_snapshot(APP, FROM, TO, &Closed)
            .unwrap()
    }
    fn capture(
        &self,
        preview: &DowngradeSnapshotPreview,
    ) -> Result<DowngradeSnapshot, WorkbenchError> {
        self.manager.create_downgrade_snapshot_with_vault(
            APP,
            FROM,
            TO,
            &preview.confirmation,
            true,
            &|| Ok(()),
            &self.vault,
        )
    }
    fn restore(&self, id: &str) -> Result<DowngradeSnapshot, WorkbenchError> {
        let plan = self.manager.preview_downgrade_restore(APP, id, &Closed)?;
        self.manager.restore_downgrade_snapshot_with_vault(
            APP,
            id,
            &plan.confirmation,
            true,
            &Closed,
            &self.vault,
        )
    }
    fn saved(&self) -> Vec<DowngradeSnapshot> {
        self.manager.list_downgrade_snapshots(APP).unwrap()
    }
    fn path(&self, id: &str) -> PathBuf {
        snapshot_root(&self.manager).unwrap().join(id)
    }
}

fn sql(path: &Path) -> Connection {
    #[cfg(windows)]
    {
        Connection::open_with_flags_and_vfs(path, rusqlite::OpenFlags::default(), "win32-longpath")
            .unwrap()
    }
    #[cfg(not(windows))]
    Connection::open(path).unwrap()
}

#[test]
fn encrypted_capture_and_restore_keep_uncheckpointed_wal_rows_and_other_user_files() {
    let f = Fixture::new();
    let seed = f.root.join("seed");
    fs::create_dir(&seed).unwrap();
    let source = sql(&seed.join("state_6.sqlite"));
    source.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE history(value TEXT); INSERT INTO history VALUES('wal-only');").unwrap();
    for suffix in ["", "-wal", "-shm"] {
        let name = format!("state_6.sqlite{suffix}");
        fs::copy(seed.join(&name), f.home.join(&name)).unwrap();
    }
    let nested = f.home.join("sqlite");
    fs::create_dir(&nested).unwrap();
    let clean = sql(&nested.join("state_7.sqlite"));
    clean
        .execute_batch("CREATE TABLE test(x INTEGER);")
        .unwrap();
    drop(clean);
    fs::write(f.home.join("auth.json"), "private-synthetic-credential").unwrap();
    fs::write(f.home.join("config.toml"), "mode = 'stock'").unwrap();
    let preview = f.preview();
    assert_eq!((preview.file_count, preview.database_count), (6, 2));
    let snapshot = f.capture(&preview).unwrap();
    assert_eq!(f.saved(), vec![snapshot.clone()]);
    for member in fs::read_dir(f.path(&snapshot.id)).unwrap() {
        let data = fs::read(member.unwrap().path()).unwrap();
        assert!(!String::from_utf8_lossy(&data).contains("private-synthetic-credential"));
        assert!(!data.starts_with(b"SQLite format 3"));
    }
    for suffix in ["", "-wal", "-shm"] {
        let name = format!("state_6.sqlite{suffix}");
        assert_eq!(
            fs::read(f.home.join(&name)).unwrap(),
            fs::read(seed.join(&name)).unwrap()
        );
        fs::remove_file(f.home.join(name)).unwrap();
    }
    drop(source);
    fs::write(f.home.join("auth.json"), "new").unwrap();
    fs::write(f.home.join("unmanaged"), "untouched").unwrap();
    fs::write(nested.join("state_7.sqlite-wal"), "outdated").unwrap();
    fs::write(nested.join("state_7.sqlite-shm"), "outdated").unwrap();
    f.restore(&snapshot.id).unwrap();
    assert_eq!(
        fs::read_to_string(f.home.join("auth.json")).unwrap(),
        "private-synthetic-credential"
    );
    assert_eq!(
        fs::read_to_string(f.home.join("unmanaged")).unwrap(),
        "untouched"
    );
    assert!(!nested.join("state_7.sqlite-wal").exists());
    assert!(!nested.join("state_7.sqlite-shm").exists());
    let live = sql(&f.home.join("state_6.sqlite"));
    assert_eq!(
        live.query_row("select value from history", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        "wal-only"
    );
}

#[test]
fn stale_auth_and_confirmation_mismatch_never_touch_profile_or_credential_store() {
    let f = Fixture::new();
    fs::write(f.home.join("auth.json"), "first").unwrap();
    let stale = f.preview();
    fs::write(f.home.join("auth.json"), "second").unwrap();
    assert!(f.capture(&stale).is_err());
    assert!(f.vault.0.lock().unwrap().is_empty());
    let snapshot = f.capture(&f.preview()).unwrap();
    let plan = f
        .manager
        .preview_downgrade_restore(APP, &snapshot.id, &Closed)
        .unwrap();
    fs::write(f.home.join("auth.json"), "third").unwrap();
    assert!(f
        .manager
        .restore_downgrade_snapshot_with_vault(
            APP,
            &snapshot.id,
            &plan.confirmation,
            true,
            &Closed,
            &f.vault
        )
        .is_err());
    let current = f
        .manager
        .preview_downgrade_restore(APP, &snapshot.id, &Closed)
        .unwrap();
    assert!(f
        .manager
        .restore_downgrade_snapshot_with_vault(
            APP,
            &snapshot.id,
            &current.confirmation,
            false,
            &Closed,
            &f.vault
        )
        .is_err());
    fs::write(f.path(&snapshot.id).join("0.bin"), "corrupt").unwrap();
    assert!(f.restore(&snapshot.id).is_err());
    assert_eq!(
        fs::read_to_string(f.home.join("auth.json")).unwrap(),
        "third"
    );
}

#[test]
fn closure_race_and_malformed_databases_abort_publication_and_reclaim_the_key() {
    let f = Fixture::new();
    fs::write(f.home.join("config.toml"), "first").unwrap();
    let plan = f.preview();
    let count = Cell::new(0);
    let race = || {
        count.set(count.get() + 1);
        if count.get() == 3 {
            return Err(WorkbenchError::new(ErrorCode::ProcessRunning, "reopened"));
        }
        Ok(())
    };
    assert_eq!(
        f.manager
            .create_downgrade_snapshot_with_vault(
                APP,
                FROM,
                TO,
                &plan.confirmation,
                true,
                &race,
                &f.vault
            )
            .unwrap_err()
            .code,
        ErrorCode::ProcessRunning
    );
    assert!(f.saved().is_empty());
    assert!(f.vault.0.lock().unwrap().is_empty());
    fs::write(f.home.join("state_8.sqlite"), [0xffu8; 4096]).unwrap();
    assert_eq!(
        f.capture(&f.preview()).unwrap_err().code,
        ErrorCode::IntegrityMismatch
    );
    assert!(f.saved().is_empty());
    assert!(f.vault.0.lock().unwrap().is_empty());
}

#[test]
fn pending_restore_rolls_back_once_then_requires_fresh_consent_and_terminal_commit_only_finalizes()
{
    for point in [
        CrashPoint::MidCommittingAfter(1),
        CrashPoint::AfterTerminalBeforeAudit,
    ] {
        let f = Fixture::new();
        for name in ["auth.json", "config.toml"] {
            fs::write(f.home.join(name), "snapshot").unwrap();
        }
        let snapshot = f.capture(&f.preview()).unwrap();
        for name in ["auth.json", "config.toml"] {
            fs::write(f.home.join(name), "newer").unwrap();
        }
        assert!(tx_engine::fault_injection::with(point, || f.restore(&snapshot.id)).is_err());
        assert!(f.saved()[0].restore_pending);
        assert!(f
            .manager
            .preview_downgrade_snapshot(APP, FROM, TO, &Closed)
            .is_err());
        if point == CrashPoint::AfterTerminalBeforeAudit {
            fs::write(f.home.join("auth.json"), "after-commit").unwrap();
            f.restore(&snapshot.id).unwrap();
            assert_eq!(
                fs::read_to_string(f.home.join("auth.json")).unwrap(),
                "after-commit"
            );
        } else {
            assert!(f
                .restore(&snapshot.id)
                .unwrap_err()
                .message
                .contains("已回滚"));
            for name in ["auth.json", "config.toml"] {
                assert_eq!(fs::read_to_string(f.home.join(name)).unwrap(), "newer");
            }
            f.restore(&snapshot.id).unwrap();
            for name in ["auth.json", "config.toml"] {
                assert_eq!(fs::read_to_string(f.home.join(name)).unwrap(), "snapshot");
            }
        }
        assert!(!f.saved()[0].restore_pending);
    }
}

#[test]
fn profiles_do_not_absorb_caches_and_pending_connection_or_route_changes_block_restore() {
    let f = Fixture::new();
    let desktop = f.root.join("Claude");
    let profile = f.root.join("Claude-3p");
    fs::create_dir_all(profile.join("configLibrary/sub")).unwrap();
    fs::create_dir_all(desktop.join("Cache")).unwrap();
    fs::write(desktop.join("Cache/data"), "cache").unwrap();
    fs::write(desktop.join("claude_desktop_config.json"), "settings").unwrap();
    fs::write(
        profile.join("configLibrary/sub/managed.json"),
        "third-party",
    )
    .unwrap();
    let scope = Scope::from_homes(
        &f.manager,
        TargetApp::Claude,
        BTreeMap::from([
            (Home::Desktop, desktop),
            (Home::DesktopLocal3p, profile.clone()),
        ]),
    )
    .unwrap();
    assert_eq!(scope.inventory(&f.manager).unwrap().files.len(), 2);
    let (_, state) = f.manager.shared_state.install_dir_for(&profile).unwrap();
    fs::create_dir_all(state.join("connection-claude-desktop")).unwrap();
    fs::write(
        state.join("connection-claude-desktop/pending.json"),
        "pending",
    )
    .unwrap();
    assert!(capture_plan(&f.manager, &scope, FROM, TO).is_err());
    let ag = f.root.join(".gemini/config");
    fs::create_dir_all(ag.join("antigravity/brain")).unwrap();
    fs::write(ag.join("antigravity/brain/history"), "protected").unwrap();
    fs::write(ag.join("config.json"), "user").unwrap();
    let scope = Scope::from_homes(
        &f.manager,
        TargetApp::Antigravity,
        BTreeMap::from([(Home::Antigravity, ag.clone())]),
    )
    .unwrap();
    let first = scope.inventory(&f.manager).unwrap();
    assert_eq!(first.files.len(), 1);
    let route = f.manager.antigravity_portal_route_state_path();
    fs::create_dir_all(route.parent().unwrap()).unwrap();
    fs::write(route, "generation-2").unwrap();
    assert_ne!(scope.generation(&f.manager).unwrap(), first.generation);
    fs::write(ag.join("cca-ag-startup-models.json"), "pending").unwrap();
    assert!(scope.inventory(&f.manager).is_err());
}

#[test]
fn pending_switch_and_wrong_generation_or_flavor_reject_before_replay() {
    let mut f = Fixture::new();
    fs::write(f.home.join("config.toml"), "source").unwrap();
    let snapshot = f.capture(&f.preview()).unwrap();
    fs::write(f.home.join("config.toml"), "later").unwrap();
    let (_, state) = f.manager.shared_state.install_dir_for(&f.home).unwrap();
    let slot = state.join("connection-codex");
    fs::create_dir_all(&slot).unwrap();
    for marker in [
        slot.join("pending.json"),
        slot.join("thread-sync.json"),
        state.join("active-shared-tx.json"),
    ] {
        fs::write(&marker, "pending").unwrap();
        assert!(f.restore(&snapshot.id).is_err());
        assert!(f
            .manager
            .preview_downgrade_snapshot(APP, FROM, TO, &Closed)
            .is_err());
        fs::remove_file(marker).unwrap();
    }
    fs::write(slot.join("current.json"), "new-generation").unwrap();
    assert!(f.restore(&snapshot.id).is_err());
    fs::remove_file(slot.join("current.json")).unwrap();
    f.manager.flavor_id = "fixture".into();
    assert!(f.saved().is_empty());
    assert!(f.restore(&snapshot.id).is_err());
    f.manager.flavor_id = "Fixture".into();
    f.vault.0.lock().unwrap().clear();
    assert_eq!(
        f.restore(&snapshot.id).unwrap_err().code,
        ErrorCode::CredentialStoreUnavailable
    );
    assert_eq!(
        fs::read_to_string(f.home.join("config.toml")).unwrap(),
        "later"
    );
}

#[test]
fn signals_at_precommit_roll_back_staged_bytes_and_leave_no_unsettled_journal() {
    struct Restart(Cell<u32>);
    impl ProcessProbe for Restart {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            self.0.set(self.0.get() + 1);
            if self.0.get() >= 4 {
                Ok(vec!["Codex".into()])
            } else {
                Ok(Vec::new())
            }
        }
    }
    let f = Fixture::new();
    fs::write(f.home.join("auth.json"), "original").unwrap();
    let snapshot = f.capture(&f.preview()).unwrap();
    fs::write(f.home.join("auth.json"), "edited").unwrap();
    let plan = f
        .manager
        .preview_downgrade_restore(APP, &snapshot.id, &Closed)
        .unwrap();
    let error = f
        .manager
        .restore_downgrade_snapshot_with_vault(
            APP,
            &snapshot.id,
            &plan.confirmation,
            true,
            &Restart(Cell::new(0)),
            &f.vault,
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::ProcessRunning);
    assert!(!f.saved()[0].restore_pending);
    assert_eq!(
        fs::read_to_string(f.home.join("auth.json")).unwrap(),
        "edited"
    );
    assert_eq!(fs::read_dir(&f.home).unwrap().count(), 1);
}

#[test]
fn altered_inventory_cannot_redirect_or_rebind_an_authenticated_snapshot() {
    let f = Fixture::new();
    fs::write(f.home.join("auth.json"), "protected").unwrap();
    let snapshot = f.capture(&f.preview()).unwrap();
    let path = f.path(&snapshot.id).join("manifest.json");
    let mut manifest = archive::read(&snapshot_root(&f.manager).unwrap(), &snapshot.id).unwrap();
    for name in [
        "config.toml",
        "../escape.toml",
        "sqlite/../../outside",
        "config.toml:other",
    ] {
        manifest.inventory.files[0].name = name.into();
        fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(f.restore(&snapshot.id).is_err());
    }
    assert!(!f.home.join("config.toml").exists());
    assert!(!f.root.join("escape.toml").exists());
    assert!(!f.root.join("outside").exists());
}

#[test]
fn wal_backup_rejects_lost_committed_frames_even_when_the_base_database_is_valid() {
    let f = Fixture::new();
    let source = sql(&f.root.join("seed.sqlite"));
    source.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE saved(v INTEGER); PRAGMA wal_checkpoint(TRUNCATE); INSERT INTO saved VALUES(123);").unwrap();
    fs::copy(f.root.join("seed.sqlite"), f.home.join("state_9.sqlite")).unwrap();
    let mut wal = fs::read(f.root.join("seed.sqlite-wal")).unwrap();
    assert!(wal.len() > 64);
    *wal.last_mut().unwrap() ^= 1;
    fs::write(f.home.join("state_9.sqlite-wal"), wal).unwrap();
    drop(source);
    assert_eq!(
        f.capture(&f.preview()).unwrap_err().code,
        ErrorCode::IntegrityMismatch
    );
    assert!(f.saved().is_empty());
    assert!(f.vault.0.lock().unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn refuses_linked_config_and_library_ancestors() {
    let f = Fixture::new();
    let outside = f.root.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("private.json"), "sentinel").unwrap();
    std::os::unix::fs::symlink(outside.join("private.json"), f.home.join("auth.json")).unwrap();
    assert!(f
        .manager
        .preview_downgrade_snapshot(APP, FROM, TO, &Closed)
        .is_err());
    std::os::unix::fs::symlink(&outside, f.home.join("configLibrary")).unwrap();
    let scope = Scope::from_homes(
        &f.manager,
        TargetApp::Claude,
        BTreeMap::from([(Home::Desktop, f.home.clone())]),
    )
    .unwrap();
    assert!(scope.inventory(&f.manager).is_err());
    assert_eq!(
        fs::read_to_string(outside.join("private.json")).unwrap(),
        "sentinel"
    );
}

#[test]
fn a_connection_revision_changed_during_the_last_probe_blocks_the_restore() {
    let f = Fixture::new();
    fs::write(f.home.join("auth.json"), "old").unwrap();
    let snapshot = f.capture(&f.preview()).unwrap();
    let (_, state) = f.manager.shared_state.install_dir_for(&f.home).unwrap();
    let slot = state.join("connection-codex");
    fs::create_dir_all(&slot).unwrap();
    fs::write(f.home.join("auth.json"), "user").unwrap();
    let plan = f
        .manager
        .preview_downgrade_restore(APP, &snapshot.id, &Closed)
        .unwrap();
    let probe = ChangeAtFinalProbe {
        bytes: b"new revision".to_vec(),
        probes: Cell::new(0),
        path: slot.join("current.json"),
    };
    assert!(f
        .manager
        .restore_downgrade_snapshot_with_vault(
            APP,
            &snapshot.id,
            &plan.confirmation,
            true,
            &probe,
            &f.vault
        )
        .is_err());
    assert_eq!(
        fs::read_to_string(f.home.join("auth.json")).unwrap(),
        "user"
    );
    assert!(!f.saved()[0].restore_pending);
}

#[test]
fn an_edit_during_the_last_capture_probe_must_not_publish_stale_bytes() {
    let f = Fixture::new();
    fs::write(f.home.join("config.toml"), "old").unwrap();
    let plan = f.preview();
    let probes = Cell::new(0);
    let probe = || {
        probes.set(probes.get() + 1);
        if probes.get() == 3 {
            fs::write(f.home.join("config.toml"), "user").unwrap();
        }
        Ok(())
    };
    assert!(f
        .manager
        .create_downgrade_snapshot_with_vault(
            APP,
            FROM,
            TO,
            &plan.confirmation,
            true,
            &probe,
            &f.vault
        )
        .is_err());
    assert!(f.saved().is_empty());
    assert!(f.vault.0.lock().unwrap().is_empty());
}

#[test]
fn credentials_and_configuration_cannot_be_recombined_across_restore_generations() {
    for (old, new) in [("auth.json", "config.toml"), ("config.toml", "auth.json")] {
        let f = Fixture::new();
        fs::write(f.home.join(old), "snapshot").unwrap();
        let snapshot = f.capture(&f.preview()).unwrap();
        fs::write(f.home.join(old), "edited").unwrap();
        fs::write(f.home.join(new), "added").unwrap();
        assert!(f.restore(&snapshot.id).is_err());
        assert_eq!(fs::read_to_string(f.home.join(old)).unwrap(), "edited");
        assert_eq!(fs::read_to_string(f.home.join(new)).unwrap(), "added");
    }
}

#[test]
fn cancellation_at_publication_never_leaves_a_visible_snapshot_or_a_vault_entry() {
    let f = Fixture::new();
    fs::write(f.home.join("auth.json"), "synthetic").unwrap();
    let plan = f.preview();
    let gate = || Err(WorkbenchError::cancelled());
    let error = f
        .manager
        .create_downgrade_snapshot_with_commit_gate(
            CaptureRequest {
                app: APP,
                from_version: FROM,
                to_version: TO,
                confirmation: &plan.confirmation,
                confirmed: true,
            },
            &|| Ok(()),
            &f.vault,
            &gate,
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::OperationCancelled);
    assert!(f.saved().is_empty());
    assert!(f.vault.0.lock().unwrap().is_empty());
    assert_eq!(
        fs::read_to_string(f.home.join("auth.json")).unwrap(),
        "synthetic"
    );
}

#[test]
fn a_database_only_snapshot_preserves_a_later_user_created_profile() {
    let f = Fixture::new();
    let source = sql(&f.home.join("state_9.sqlite"));
    source
        .execute_batch("create table local(value integer);")
        .unwrap();
    drop(source);
    let snapshot = f.capture(&f.preview()).unwrap();
    for name in ["auth.json", "config.toml"] {
        fs::write(f.home.join(name), "user").unwrap();
    }
    f.restore(&snapshot.id).unwrap();
    for name in ["auth.json", "config.toml"] {
        assert_eq!(fs::read_to_string(f.home.join(name)).unwrap(), "user");
    }
}

#[test]
fn the_last_profile_fingerprint_must_follow_the_fourth_capture_probe() {
    let f = Fixture::new();
    let path = f.home.join("auth.json");
    fs::write(&path, "before").unwrap();
    let plan = f.preview();
    let calls = Cell::new(0u32);
    let probe = || {
        calls.set(calls.get() + 1);
        if calls.get() == 4 {
            fs::write(&path, "after").unwrap();
        }
        Ok(())
    };
    let result = f.manager.create_downgrade_snapshot_with_vault(
        APP,
        FROM,
        TO,
        &plan.confirmation,
        true,
        &probe,
        &f.vault,
    );
    assert_eq!(calls.get(), 4);
    assert!(result.is_err());
    assert!(f.saved().is_empty());
    assert!(f.vault.0.lock().unwrap().is_empty());
    assert_eq!(fs::read_to_string(path).unwrap(), "after");
}

#[test]
fn a_hot_rollback_journal_created_inside_the_final_probe_prevents_sqlite_swaps() {
    let f = Fixture::new();
    let path = f.home.join("state_6.sqlite");
    let source = sql(&path);
    source
        .execute_batch("create table live(v integer);")
        .unwrap();
    drop(source);
    let snapshot = f.capture(&f.preview()).unwrap();
    let changed = sql(&path);
    changed
        .execute_batch("insert into live values(4);")
        .unwrap();
    drop(changed);
    let actual = tx_engine::file_sha256_hex(&path).unwrap();
    let plan = f
        .manager
        .preview_downgrade_restore(APP, &snapshot.id, &Closed)
        .unwrap();
    let probe = ChangeAtFinalProbe {
        bytes: vec![0x55u8; 1024],
        probes: Cell::new(0),
        path: f.home.join("state_6.sqlite-journal"),
    };
    let result = f.manager.restore_downgrade_snapshot_with_vault(
        APP,
        &snapshot.id,
        &plan.confirmation,
        true,
        &probe,
        &f.vault,
    );
    assert_eq!(probe.probes.get(), 4);
    assert!(result.is_err());
    assert_eq!(tx_engine::file_sha256_hex(&path).unwrap(), actual);
    assert_eq!(fs::read(probe.path).unwrap(), vec![0x55u8; 1024]);
    assert!(!f.saved()[0].restore_pending);
}

#[test]
fn isolated_corrupt_record_does_not_hide_a_verified_snapshot() {
    let f = Fixture::new();
    fs::write(f.home.join("config.toml"), "desired").unwrap();
    let snapshot = f.capture(&f.preview()).unwrap();
    let damaged = format!("downgrade-{}", uuid::Uuid::new_v4().simple());
    let dir = f.path(&damaged);
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("manifest.json"), "{broken").unwrap();
    assert!(f.restore(&damaged).is_err());
    let visible = f.saved();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].id, snapshot.id);
    assert_eq!(visible[0].damaged_count, Some(1));
    fs::write(f.home.join("config.toml"), "current").unwrap();
    f.restore(&snapshot.id).unwrap();
    assert_eq!(
        fs::read_to_string(f.home.join("config.toml")).unwrap(),
        "desired"
    );
    assert_eq!(fs::read(dir.join("manifest.json")).unwrap(), b"{broken");
}

#[test]
fn vault_prompts_never_hold_profile_locks_during_capture_or_restore() {
    struct AssertingVault<'a>(&'a Fixture);
    impl AssertingVault<'_> {
        fn check(&self) {
            let _guard = self
                .0
                .manager
                .shared_state
                .try_acquire_lock(&self.0.home, "other", "check", "probe")
                .expect("vault access must be outside the profile lock");
        }
    }
    impl CredentialVault for AssertingVault<'_> {
        fn get(
            &self,
            id: &str,
        ) -> Result<Option<::connections::SecretBytes>, ::connections::ConnectionError> {
            self.check();
            self.0.vault.get(id)
        }
        fn put(&self, id: &str, bytes: &[u8]) -> Result<(), ::connections::ConnectionError> {
            self.check();
            self.0.vault.put(id, bytes)
        }
        fn remove(&self, id: &str) -> Result<(), ::connections::ConnectionError> {
            self.check();
            self.0.vault.remove(id)
        }
    }
    let f = Fixture::new();
    fs::write(f.home.join("config.toml"), "before").unwrap();
    let vault = AssertingVault(&f);
    let snapshot = f
        .manager
        .create_downgrade_snapshot_with_vault(
            APP,
            FROM,
            TO,
            &f.preview().confirmation,
            true,
            &|| Ok(()),
            &vault,
        )
        .unwrap();
    fs::write(f.home.join("config.toml"), "after").unwrap();
    let restore = f
        .manager
        .preview_downgrade_restore(APP, &snapshot.id, &Closed)
        .unwrap();
    f.manager
        .restore_downgrade_snapshot_with_vault(
            APP,
            &snapshot.id,
            &restore.confirmation,
            true,
            &Closed,
            &vault,
        )
        .unwrap();
    assert_eq!(
        fs::read_to_string(f.home.join("config.toml")).unwrap(),
        "before"
    );
}

#[test]
fn empty_sqlite_files_and_clean_persist_journals_roundtrip_without_opening_the_live_db() {
    let f = Fixture::new();
    let database = f.home.join("state_12.sqlite");
    fs::write(&database, []).unwrap();
    let empty = f.capture(&f.preview()).unwrap();
    assert_eq!(empty.database_count, 1);
    fs::write(&database, "edited").unwrap();
    f.restore(&empty.id).unwrap();
    assert_eq!(fs::metadata(&database).unwrap().len(), 0);
    let source = sql(&database);
    source.execute_batch("PRAGMA journal_mode=PERSIST; CREATE TABLE records(v); INSERT INTO records VALUES('persist');").unwrap();
    drop(source);
    let journal = f.home.join("state_12.sqlite-journal");
    if !journal.exists() {
        fs::write(&journal, [0u8; 512]).unwrap();
    }
    let bytes = fs::read(&journal).unwrap();
    assert!(!bytes.is_empty() && bytes.iter().take(28).all(|b| *b == 0));
    let snap = f.capture(&f.preview()).unwrap();
    assert_eq!(snap.database_count, 1);
    assert_eq!(fs::read(journal).unwrap(), bytes);
}

#[test]
fn foreign_corrupt_manifests_never_change_this_clients_inventory_or_health() {
    let f = Fixture::new();
    let snapshot = f.capture(&f.preview()).unwrap();
    let manifest = f.path(&snapshot.id).join("manifest.json");
    let baseline = fs::read(&manifest).unwrap();
    for foreign in ["claude", "antigravity", "other-flavor"] {
        let broken = format!("downgrade-{}", uuid::Uuid::new_v4().simple());
        let dir = f.path(&broken);
        fs::create_dir(&dir).unwrap();
        let mut value: serde_json::Value = serde_json::from_slice(&baseline).unwrap();
        value["snapshot"]["id"] = broken.clone().into();
        if foreign == "other-flavor" {
            value["flavor_digest"] = sha256_hex(b"other").into();
        } else {
            value["snapshot"]["app"] = foreign.into();
        }
        value["snapshot"]["databaseCount"] = 9000.into();
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec(&value).unwrap(),
        )
        .unwrap();
        assert_eq!(f.saved(), vec![snapshot.clone()]);
        assert!(f.restore(&broken).is_err());
    }
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_different_disk_case_for_a_known_leaf_is_not_an_escape() {
    let f = Fixture::new();
    fs::write(f.home.join("AUTH.JSON"), "synthetic").unwrap();
    if f.home.join("auth.json").exists() {
        let preview = f.preview();
        assert_eq!(preview.file_count, 1);
        let snapshot = f.capture(&preview).unwrap();
        fs::write(f.home.join("AUTH.JSON"), "newer").unwrap();
        f.restore(&snapshot.id).unwrap();
        assert_eq!(
            fs::read_to_string(f.home.join("AUTH.JSON")).unwrap(),
            "synthetic"
        );
    }
}

#[test]
fn deleting_one_snapshot_needs_explicit_consent_exact_identity_and_verified_payloads() {
    let f = Fixture::new();
    fs::write(f.home.join("auth.json"), "live").unwrap();
    let a = f.capture(&f.preview()).unwrap();
    let b = f.capture(&f.preview()).unwrap();
    let remove = |id: &str, yes: bool| {
        f.manager
            .delete_downgrade_snapshot_with_vault(APP, id, yes, &f.vault)
    };
    assert!(remove(&a.id, false).is_err());
    assert!(remove("../outside", true).is_err());
    assert_eq!(f.vault.0.lock().unwrap().len(), 2);
    let marker = f.path(&a.id).join("unexpected");
    fs::write(&marker, "user").unwrap();
    assert!(remove(&a.id, true).is_err());
    assert_eq!(fs::read_to_string(&marker).unwrap(), "user");
    fs::remove_file(marker).unwrap();
    let db = f.path(&a.id).join("0.bin");
    let original = fs::read(&db).unwrap();
    fs::write(&db, "tampered").unwrap();
    assert!(remove(&a.id, true).is_err());
    assert_eq!(f.vault.0.lock().unwrap().len(), 2);
    fs::write(&db, original).unwrap();
    let (_, state) = f.manager.shared_state.install_dir_for(&f.home).unwrap();
    let busy = state.join("active-shared-tx.json");
    fs::write(&busy, "pending").unwrap();
    assert!(remove(&a.id, true).is_err());
    fs::remove_file(busy).unwrap();
    let health = f
        .manager
        .shared_state
        .base_dir()
        .join("installation-health/codex.json");
    fs::create_dir_all(health.parent().unwrap()).unwrap();
    fs::write(&health, "pending").unwrap();
    assert!(remove(&a.id, true).is_err());
    fs::remove_file(health).unwrap();
    let slot = state.join("connection-codex/current.json");
    fs::create_dir_all(slot.parent().unwrap()).unwrap();
    fs::write(&slot, "changed generation").unwrap();
    assert!(f.restore(&a.id).is_err());
    remove(&a.id, true).unwrap();
    assert!(!f.path(&a.id).exists());
    assert_eq!(f.saved(), vec![b.clone()]);
    assert_eq!(f.vault.0.lock().unwrap().len(), 1);
    assert_eq!(
        fs::read_to_string(f.home.join("auth.json")).unwrap(),
        "live"
    );
    assert!(remove(&a.id, true).is_err());
    fs::remove_file(slot).unwrap();
    f.restore(&b.id).unwrap();
}

#[test]
fn an_interrupted_restore_keeps_its_only_recovery_material() {
    let f = Fixture::new();
    fs::write(f.home.join("config.toml"), "before").unwrap();
    let snap = f.capture(&f.preview()).unwrap();
    fs::write(f.home.join("config.toml"), "after").unwrap();
    assert!(
        tx_engine::fault_injection::with(CrashPoint::MidCommittingAfter(1), || f.restore(&snap.id))
            .is_err()
    );
    assert!(f
        .manager
        .delete_downgrade_snapshot_with_vault(APP, &snap.id, true, &f.vault)
        .is_err());
    assert!(f.saved()[0].restore_pending);
    assert_eq!(f.vault.0.lock().unwrap().len(), 1);
}

#[test]
fn delete_resumes_only_an_authenticated_receipt_after_losing_the_vault_response() {
    struct Lost<'a>(&'a MemoryVault);
    impl CredentialVault for Lost<'_> {
        fn get(
            &self,
            id: &str,
        ) -> Result<Option<::connections::SecretBytes>, ::connections::ConnectionError> {
            self.0.get(id)
        }
        fn put(&self, _: &str, _: &[u8]) -> Result<(), ::connections::ConnectionError> {
            panic!("deletion must never issue a new key")
        }
        fn remove(&self, id: &str) -> Result<(), ::connections::ConnectionError> {
            self.0.remove(id)?;
            Err(::connections::ConnectionError::Vault(
                "lost response".into(),
            ))
        }
    }
    let f = Fixture::new();
    fs::write(f.home.join("auth.json"), "kept").unwrap();
    let snapshot = f.capture(&f.preview()).unwrap();
    let delete = |vault: &dyn CredentialVault| {
        f.manager
            .delete_downgrade_snapshot_with_vault(APP, &snapshot.id, true, vault)
    };
    let dir = f.path(&snapshot.id);
    assert!(delete(&Lost(&f.vault)).is_err());
    assert!(f.vault.0.lock().unwrap().is_empty());
    assert!(dir.join("delete-intent.json").exists());
    assert!(f.restore(&snapshot.id).is_err());
    let file = dir.join("0.bin");
    let saved = fs::read(&file).unwrap();
    fs::write(&file, "unexpected replacement").unwrap();
    assert!(delete(&f.vault).is_err());
    assert_eq!(fs::read(&file).unwrap(), b"unexpected replacement");
    fs::write(&file, &saved).unwrap();
    // The user-facing tail is bounded. The approval may be older than it.
    let log = f.manager.audit_store.log_path();
    let mut row = f
        .manager
        .audit_store
        .list()
        .unwrap()
        .into_iter()
        .find(|row| row.action == "approve-downgrade-snapshot-deletion")
        .unwrap();
    fs::rename(log, log.with_file_name("audit-202612-001.jsonl")).unwrap();
    row.action = "scan".into();
    row.tx_id = None;
    fs::write(
        log,
        format!("{}\n", serde_json::to_string(&row).unwrap()).repeat(501),
    )
    .unwrap();
    assert!(f
        .manager
        .audit_store
        .list()
        .unwrap()
        .iter()
        .all(|r| r.action == "scan"));
    delete(&f.vault).unwrap();
    assert!(!dir.exists());
    assert_eq!(fs::read(f.home.join("auth.json")).unwrap(), b"kept");
}

#[test]
fn installation_health_cannot_publish_a_deleted_retiring_or_stale_snapshot() {
    let f = Fixture::new();
    fs::write(f.home.join("config.toml"), "before").unwrap();
    let snap = f.capture(&f.preview()).unwrap();
    let check = || f.manager.require_available_snapshot(APP, &snap.id);
    let health = f
        .manager
        .shared_state
        .base_dir()
        .join("installation-health/codex.json");
    let guard = f
        .manager
        .shared_state
        .try_acquire_lock(&health, "test", "fixture", "health")
        .unwrap();
    check().unwrap();
    let marker = f.path(&snap.id).join("delete-intent.json");
    fs::write(&marker, "pending").unwrap();
    assert!(check().is_err());
    fs::remove_file(marker).unwrap();
    let (_, state) = f.manager.shared_state.install_dir_for(&f.home).unwrap();
    let current = state.join("connection-codex/current.json");
    fs::create_dir_all(current.parent().unwrap()).unwrap();
    fs::write(&current, "unrelated generation").unwrap();
    assert!(check().is_err());
    fs::remove_file(current).unwrap();
    check().unwrap();
    drop(guard);
    f.manager
        .delete_downgrade_snapshot_with_vault(APP, &snap.id, true, &f.vault)
        .unwrap();
    assert!(check().is_err());
    assert!(!health.exists());
}

#[test]
fn unfinished_snapshot_deletion_keeps_its_audit_evidence() {
    let f = Fixture::new();
    fs::write(f.home.join("auth.json"), "kept").unwrap();
    let snap = f.capture(&f.preview()).unwrap();
    let marker = f.path(&snap.id).join("delete-intent.json");
    let log = f.manager.audit_store.log_path();
    let before = fs::read(log).unwrap();
    fs::write(&marker, b"interrupted").unwrap();
    assert!(f.manager.clear_settled_audit().is_err());
    assert_eq!(fs::read(log).unwrap(), before);
    fs::remove_file(marker).unwrap();
    assert!(f.manager.clear_settled_audit().unwrap() > 0);
}

#[test]
fn mismatched_old_approval_never_authorizes_retiring_a_live_snapshot_key() {
    let f = Fixture::new();
    fs::write(f.home.join("auth.json"), "unchanged").unwrap();
    let snapshot = f.capture(&f.preview()).unwrap();
    let mut row = f
        .manager
        .audit_store
        .list()
        .unwrap()
        .into_iter()
        .find(|r| r.action == CREATE)
        .unwrap();
    row.tx_id = Some(format!("delete-{}", snapshot.id));
    row.action = "approve-downgrade-snapshot-deletion".into();
    row.before_sha256 = Some("0".repeat(64));
    row.target_path = snapshot.id.clone();
    row.root_id = Some(f.manager.shared_state.install_dir_for(&f.home).unwrap().0);
    f.manager.audit_store.try_push(row).unwrap();
    let count = f.vault.0.lock().unwrap().len();
    assert!(count > 0);
    assert!(f
        .manager
        .delete_downgrade_snapshot_with_vault(APP, &snapshot.id, true, &f.vault)
        .is_err());
    assert_eq!(f.vault.0.lock().unwrap().len(), count);
    assert!(!f.path(&snapshot.id).join("delete-intent.json").exists());
    assert!(f.path(&snapshot.id).join("0.bin").is_file());
}

#[test]
fn chain_damaged_ciphertext_cannot_back_the_installation() {
    let f = Fixture::new();
    fs::write(f.home.join("config.toml"), "before").unwrap();
    let snap = f.capture(&f.preview()).unwrap();
    let member = f.path(&snap.id).join("0.bin");
    fs::rename(&member, f.root.join("quarantine")).unwrap();
    let check = f.manager.require_available_snapshot(APP, &snap.id);
    assert!(f.restore(&snap.id).is_err());
    fs::copy(f.root.join("quarantine"), &member).unwrap();
    let mut data = fs::read(&member).unwrap();
    data[0] ^= 1;
    fs::write(&member, data).unwrap();
    assert!(f.manager.require_available_snapshot(APP, &snap.id).is_err());

    assert!(check.is_err());
}

#[test]
fn chain_recovery_must_not_recombine_an_active_sqlite_rollback_journal() {
    let f = Fixture::new();
    let main = f.home.join("state_6.sqlite");
    sql(&main).execute_batch("CREATE TABLE a(id INT);").unwrap();
    let snap = f.capture(&f.preview()).unwrap();
    sql(&main)
        .execute_batch("INSERT INTO a(id) VALUES (4);")
        .unwrap();
    let before = fs::read(&main).unwrap();
    assert!(
        tx_engine::fault_injection::with(CrashPoint::MidCommittingAfter(1), || f.restore(&snap.id))
            .is_err()
    );
    let torn = fs::read(&main).unwrap();
    assert_ne!(torn, before);
    let hot = f.home.join("state_6.sqlite-journal");
    fs::write(&hot, [1u8; 1024]).unwrap();
    assert!(f.restore(&snap.id).is_err());

    assert!(fs::read(&main).unwrap() == torn);
    assert!(f.saved()[0].restore_pending);
    fs::remove_file(hot).unwrap();
    assert!(f.restore(&snap.id).unwrap_err().message.contains("已回滚"));
    assert_eq!(fs::read(&main).unwrap(), before);
}

#[test]
fn chain_marker_only_retirement_retries_after_last_manifest() {
    let f = Fixture::new();
    fs::write(f.home.join("config.toml"), "synthetic").unwrap();
    let snap = f.capture(&f.preview()).unwrap();
    let other = f.capture(&f.preview()).unwrap();
    let path = f.path(&snap.id);
    let approval = serde_json::to_vec(&serde_json::json!({
        "manifest":tx_engine::file_sha256_hex(&path.join("manifest.json")).unwrap(),
        "ciphertext":[tx_engine::file_sha256_hex(&path.join("0.bin")).unwrap()]
    }))
    .unwrap();
    let remove = || {
        f.manager
            .delete_downgrade_snapshot_with_vault(APP, &snap.id, true, &f.vault)
    };
    remove().unwrap();
    fs::create_dir(&path).unwrap();
    fs::write(path.join("delete-intent.json"), approval).unwrap();
    let shown = f.saved();
    assert!(path.join("delete-intent.json").exists());
    assert_eq!(shown, f.saved());
    let retry = remove();

    assert_eq!(shown, vec![other]);
    assert!(retry.is_ok());
    assert!(!path.exists());
}

#[test]
fn chain_mixed_case_wal_is_an_authenticated_part_of_its_database() {
    let f = Fixture::new();
    let seed = f.root.join("seed");
    fs::create_dir(&seed).unwrap();
    let source = sql(&seed.join("state_6.sqlite"));
    source.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;CREATE TABLE history(v);INSERT INTO history VALUES(8);").unwrap();
    for suffix in ["", "-wal", "-shm"] {
        fs::copy(
            seed.join(format!("state_6.sqlite{suffix}")),
            f.home
                .join(format!("state_6.sqlite{}", suffix.to_uppercase())),
        )
        .unwrap();
    }
    drop(source);
    let alias = f.home.join("state_6.sqlite-wal").exists();
    let preview = f.preview();
    let snap = f.capture(&preview).unwrap();
    for suffix in ["", "-wal", "-shm"] {
        fs::remove_file(
            f.home
                .join(format!("state_6.sqlite{}", suffix.to_uppercase())),
        )
        .unwrap();
    }
    f.restore(&snap.id).unwrap();
    let live = sql(&f.home.join("state_6.sqlite"));
    let row = live.query_row("select v from history", [], |row| row.get::<_, i64>(0));

    if alias {
        assert_eq!(row.unwrap(), 8);
        assert_eq!(snap.file_count, 3);
    } else {
        assert_eq!(snap.file_count, 1);
        assert!(row.is_err());
    }
}

#[test]
fn chain_claude_profile_quiescence_during_an_interrupted_restore() {
    interrupted_claude_restore(false);
}

#[test]
fn chain_claude_1p_only_restore_preserves_the_bound_empty_3p_generation() {
    interrupted_claude_restore(true);
}

fn interrupted_claude_restore(first_party_only: bool) {
    use ::connections::{ConnectionEngine, EndpointPolicy, ProviderProfile};
    let f = Fixture::new();
    let desktop = f.root.join("Claude");
    let gateway = f.root.join("Claude-3p");
    fs::create_dir(&desktop).unwrap();
    fs::create_dir(&gateway).unwrap();
    let scope = Scope::from_homes(
        &f.manager,
        TargetApp::Claude,
        BTreeMap::from([
            (Home::Desktop, desktop.clone()),
            (Home::DesktopLocal3p, gateway.clone()),
        ]),
    )
    .unwrap();
    let initial = scope.generation(&f.manager).unwrap();
    let restore_id = "downgrade-12345678901234567890123456789011";
    let tx = format!("restore-{restore_id}-12345678901234567890123456789012");
    let config = "claude_desktop_config.json";
    let content = br#"{"deploymentMode":"1p"}"#;
    let snapshot_vault = MemoryVault::default();
    let target_path = if first_party_only {
        let path = desktop.join(config);
        fs::write(&path, content).unwrap();
        let manifest = Manifest {
            schema_version: 1,
            flavor_digest: sha256_hex(f.manager.flavor_id.as_bytes()),
            inventory: scope.inventory(&f.manager).unwrap(),
            snapshot: DowngradeSnapshot {
                id: restore_id.into(),
                app: TargetApp::Claude,
                from_version: FROM.into(),
                to_version: TO.into(),
                created_at: chrono::Utc::now().to_rfc3339(),
                file_count: 1,
                database_count: 0,
                total_bytes: content.len() as u64,
                restore_pending: false,
                damaged_count: None,
            },
        };
        archive::with_key(&f.manager, &manifest, &snapshot_vault, |key| {
            let lock = f
                .manager
                .shared_state
                .try_acquire_lock(&desktop, "Fixture", restore_id, CREATE)?;
            archive::publish(&f.manager, &scope, &manifest, &lock, key, &|| Ok(()))
        })
        .unwrap();
        f.manager.available_snapshot(&scope, restore_id).unwrap();
        fs::write(&path, b"latest").unwrap();
        path
    } else {
        gateway.join(config)
    };
    let writes = vec![StagedFileWrite {
        target_path,
        role: "profile-0".into(),
        payload: Some(tx_engine::StagedPayload::Bytes(content.to_vec())),
    }];
    {
        let mut lock = f
            .manager
            .shared_state
            .try_acquire_lock(scope.primary().unwrap(), "Fixture", &tx, RESTORE)
            .unwrap();
        if !first_party_only {
            lock.allow_external_file(&writes[0].target_path).unwrap();
        }
        let result = tx_engine::fault_injection::with(CrashPoint::MidCommittingAfter(1), || {
            tx_engine::TxRequest::new(&tx, "claude", RESTORE, "Fixture", &writes)
                .execute(&lock, &f.manager.audit_store)
        });
        assert!(result.is_err());
    }
    assert!(scope
        .check_pending(&f.manager, Some(restore_id))
        .unwrap()
        .is_some());
    let policy = EndpointPolicy {
        allowed_hosts: ["gateway.example".into()].into_iter().collect(),
        ..Default::default()
    };
    let engine = ConnectionEngine {
        shared: &f.manager.shared_state,
        vault: &f.vault,
        audit: &f.manager.audit_store,
        flavor: "Fixture",
        endpoints: &policy,
    };
    let profile = ProviderProfile {
        base_url: "https://gateway.example".into(),
        model: "fixture".into(),
        opus_model: None,
        sonnet_model: None,
        haiku_model: None,
        subagent_model: None,
        wire_protocol: None,
        context_window: None,
    };
    let res = engine.save_provider(&gateway, Client::ClaudeDesktop, &profile, "synthetic-test");

    assert!(res.is_err());
    assert_eq!(initial, scope.generation(&f.manager).unwrap());
    assert!(f.vault.0.lock().unwrap().is_empty());
    if first_party_only {
        let manifest = f.manager.available_snapshot(&scope, restore_id).unwrap();
        archive::ArchiveKey::load(&manifest, &snapshot_vault).unwrap();
        let other = f.root.join("unrelated/Claude-3p");
        fs::create_dir_all(&other).unwrap();
        engine
            .save_provider(&other, Client::ClaudeDesktop, &profile, "synthetic-test")
            .unwrap();
    }
    let mut lock = f
        .manager
        .shared_state
        .try_acquire_lock(scope.primary().unwrap(), "Fixture", "settle", RESTORE)
        .unwrap();
    if !first_party_only {
        lock.allow_external_file(&writes[0].target_path).unwrap();
    }
    recover_journal_under_lock(&lock, &tx, &f.manager.audit_store, &|_| Ok(())).unwrap();
    drop(lock);
    if first_party_only {
        assert_eq!(fs::read(desktop.join(config)).unwrap(), b"latest");
    }
    engine
        .save_provider(&gateway, Client::ClaudeDesktop, &profile, "synthetic-test")
        .unwrap();
    assert_ne!(initial, scope.generation(&f.manager).unwrap());
}

#[test]
fn chain_completed_deletion_recovers_an_empty_holder_only_with_its_receipt() {
    let f = Fixture::new();
    fs::write(f.home.join("config.toml"), "synthetic").unwrap();
    let a = f.capture(&f.preview()).unwrap();
    let b = f.capture(&f.preview()).unwrap();
    let remove = |id: &str| {
        f.manager
            .delete_downgrade_snapshot_with_vault(APP, id, true, &f.vault)
    };
    remove(&a.id).unwrap();
    assert_eq!(f.saved(), vec![b.clone()]);
    let dir = f.path(&a.id);
    fs::create_dir(&dir).unwrap();
    assert_eq!(f.saved(), vec![b.clone()]);
    assert!(dir.exists());
    fs::write(dir.join("foreign"), b"keep").unwrap();
    assert!(remove(&a.id).is_err());
    assert_eq!(fs::read(dir.join("foreign")).unwrap(), b"keep");
    fs::remove_file(dir.join("foreign")).unwrap();
    remove(&a.id).unwrap();
    assert!(!dir.exists());
    assert!(remove(&a.id).is_err());
    let orphan = format!("downgrade-{}", uuid::Uuid::new_v4().simple());
    let unknown = f.path(&orphan);
    fs::create_dir(&unknown).unwrap();
    assert!(remove(&orphan).is_err());
    assert!(unknown.exists());
    assert_eq!(f.saved()[0].damaged_count, Some(1));
    assert_eq!(f.saved()[0].id, b.id);
    f.restore(&b.id).unwrap();
}

#[test]
fn chain_audit_clear_settles_only_completed_deletions_before_erasing_receipts() {
    let f = Fixture::new();
    fs::write(f.home.join("config.toml"), "profile").unwrap();
    let removed = f.capture(&f.preview()).unwrap();
    let saved = f.capture(&f.preview()).unwrap();
    f.manager
        .delete_downgrade_snapshot_with_vault(APP, &removed.id, true, &f.vault)
        .unwrap();
    let dir = f.path(&removed.id);
    fs::create_dir(&dir).unwrap();
    let foreign = f.path(&format!("downgrade-{}", uuid::Uuid::new_v4().simple()));
    fs::create_dir(&foreign).unwrap();
    assert!(f.manager.clear_settled_audit().unwrap() > 0);
    assert!(foreign.exists());
    assert!(!dir.exists());
    f.restore(&saved.id).unwrap();
}

#[test]
fn chain_library_writes_respect_an_interrupted_desktop_restore_across_homes() {
    use ::connections::{ConnectionEngine, ConnectionError, EndpointPolicy, ProviderProfile};
    let f = Fixture::new();
    let desktop = f.root.join("Claude");
    let gateway = f.root.join("Claude-3p");
    fs::create_dir(&desktop).unwrap();
    fs::create_dir(&gateway).unwrap();
    let policy = EndpointPolicy {
        allowed_hosts: ["gateway.example".into()].into_iter().collect(),
        ..Default::default()
    };
    let engine = ConnectionEngine {
        shared: &f.manager.shared_state,
        vault: &f.vault,
        audit: &f.manager.audit_store,
        flavor: "Fixture",
        endpoints: &policy,
    };
    let profile = ProviderProfile {
        base_url: "https://gateway.example".into(),
        model: "fixture".into(),
        opus_model: None,
        sonnet_model: None,
        haiku_model: None,
        subagent_model: None,
        wire_protocol: None,
        context_window: None,
    };
    let app = Client::ClaudeDesktop;
    let id = engine
        .save_provider_profile(
            &gateway,
            app,
            None,
            Some("first"),
            &profile,
            "synthetic-first",
        )
        .unwrap();
    let before = f.vault.0.lock().unwrap().clone();
    let tx = "restore-downgrade-12345678901234567890123456789011-12345678901234567890123456789012";
    let writes = [StagedFileWrite {
        target_path: gateway.join("claude_desktop_config.json"),
        role: "profile-0".into(),
        payload: Some(tx_engine::StagedPayload::Bytes(
            br#"{"deploymentMode":"1p"}"#.to_vec(),
        )),
    }];
    {
        let mut lock = f
            .manager
            .shared_state
            .try_acquire_lock(&desktop, "Fixture", tx, RESTORE)
            .unwrap();
        lock.allow_external_file(&writes[0].target_path).unwrap();
        let result = tx_engine::fault_injection::with(CrashPoint::MidCommittingAfter(1), || {
            tx_engine::TxRequest::new(tx, "claude", RESTORE, "Fixture", &writes)
                .execute(&lock, &f.manager.audit_store)
        });
        assert!(result.is_err());
    }
    let alias = f.root.join("CLAUDE-3P");
    let live = if alias.exists() { &alias } else { &gateway };
    let delete = engine.delete_provider_profile(live, app, &id);
    let edit = engine.save_provider_profile(
        live,
        app,
        None,
        Some("second"),
        &profile,
        "synthetic-second",
    );
    let import =
        engine.import_provider_profile(live, app, &profile, "synthetic-third", Some("third"));
    assert!(
        matches!(
            (&delete, &edit, &import),
            (
                Err(ConnectionError::Pending),
                Err(ConnectionError::Pending),
                Err(ConnectionError::Pending)
            )
        ),
        "delete={delete:?}, edit={edit:?}, import={import:?}"
    );
    assert!(*f.vault.0.lock().unwrap() == before);
    let other = f.root.join("unrelated").join("Claude-3p");
    fs::create_dir_all(&other).unwrap();
    let malformed = f.manager.shared_state.base_dir().join("f".repeat(64));
    fs::create_dir_all(&malformed).unwrap();
    fs::write(malformed.join("tx"), b"unrelated").unwrap();
    engine
        .save_provider(&other, app, &profile, "synthetic-control")
        .unwrap();
    let mut lock = f
        .manager
        .shared_state
        .try_acquire_lock(&desktop, "Fixture", "settle", RESTORE)
        .unwrap();
    lock.allow_external_file(&writes[0].target_path).unwrap();
    recover_journal_under_lock(&lock, tx, &f.manager.audit_store, &|_| Ok(())).unwrap();
    drop(lock);
    engine.delete_provider_profile(live, app, &id).unwrap();
    assert!(engine.list_provider_profiles(live, app).unwrap().is_empty());
}
