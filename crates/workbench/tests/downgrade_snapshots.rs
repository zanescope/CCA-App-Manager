//! The public downgrade boundary must remain read-only until consent.
use std::fs;

use electron_state::SharedStateRoot;
use i18n_pack::TargetApp;
use workbench::{
    audit_store::AuditStore, coordinator::OperationCoordinator, path_guard::PathGuard,
    process_guard::ProcessProbe, ErrorCode,
};

struct Probe(Vec<String>);

impl ProcessProbe for Probe {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(self.0.clone())
    }
}

#[test]
fn codex_preview_neither_opens_sqlite_nor_creates_state_and_requires_consent() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let shared = root.join("shared");
    let home = root.join("codex");
    fs::create_dir(&home).unwrap();
    fs::write(home.join("config.toml"), "private = true").unwrap();
    fs::write(home.join("auth.json"), r#"{"private":"no-echo"}"#).unwrap();
    fs::write(home.join("state_7.sqlite"), b"read-only-inventory").unwrap();
    fs::write(home.join("state_7.sqlite-wal"), b"never-open-live").unwrap();
    fs::write(home.join("other.sqlite"), b"ignored").unwrap();
    let guard = PathGuard::empty();
    guard.allow_root(&home).unwrap();
    let manager = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(shared.clone()),
        guard,
        AuditStore::open(root.join("audit.jsonl")),
        "Fixture",
    )
    .with_codex_config_path(home.join("config.toml"));
    let stopped = Probe(vec![]);
    let app = TargetApp::Codex;
    assert!(manager.list_downgrade_snapshots(app).unwrap().is_empty());
    let preview = manager
        .preview_downgrade_snapshot(app, "1.2.3", "1.2.2", &stopped)
        .unwrap();
    assert_eq!((preview.file_count, preview.database_count), (4, 1));
    let json = serde_json::to_string(&preview).unwrap();
    for private in ["private", "no-echo", "auth.json", "config.toml", "state_7"] {
        assert!(!json.contains(private));
    }
    assert!(manager
        .create_downgrade_snapshot(
            app,
            "1.2.3",
            "1.2.2",
            &preview.confirmation,
            false,
            &stopped
        )
        .is_err());
    assert!(manager
        .preview_downgrade_restore(app, "../outside", &stopped)
        .is_err());
    let err = manager
        .preview_downgrade_snapshot(app, "1.2.3", "1.2.2", &Probe(vec!["Codex.exe".into()]))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ProcessRunning);
    assert!(!home.join("state_7.sqlite-shm").exists());
    assert_eq!(
        fs::read(home.join("state_7.sqlite-wal")).unwrap(),
        b"never-open-live"
    );
    assert!(!shared.exists());
}
