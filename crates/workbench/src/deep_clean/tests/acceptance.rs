//! Windows host probes are opt-in. The live coordinator never receives an execute request.
//! SPDX-License-Identifier: AGPL-3.0-only
use super::*;

fn register_portable(coord: &OperationCoordinator, root: &Path) -> installer::ManagedInstallRecord {
    let record = installer::ManagedInstallRecord {
        install_id: "codex-portable".into(),
        app_id: "codex".into(),
        kind: installer::CatalogAppKind::Desktop,
        scope: "user".into(),
        install_method: installer::InstallerKind::PortableZip,
        version: "1.0.0".into(),
        artifact_sha256: sha256_hex(b"fixture"),
        install_root: root.to_owned(),
        binary_path: None,
        system_product_id: None,
        owned_shortcuts: vec![],
        owned_path_entries: vec![],
        provenance: installer::ManifestProvenance::UserSuppliedLocal {
            source_path: root.with_extension("fixture"),
            manifest_sha256: sha256_hex(b"fixture"),
        },
        installed_at: "fixture".into(),
        updated_at: "fixture".into(),
    };
    installer::upsert_managed_install(&coord.shared_state, record.clone()).unwrap();
    record
}

#[test]
fn managed_and_deep_clean_l2_match_on_one_portable_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let mut dirs = make_host_dirs(&base);
    let coord = coordinator(&base);
    let root = base.join("portable");
    seed(&root.join("Codex.exe"), b"fixture");
    dirs.managed_install_roots.push(root.clone());
    let state = coord.shared_state.install_dir_for(&root).unwrap().1;
    dirs.l2_state_dirs.push(state.clone());
    for child in [
        "backups/receipt",
        "tx/keep",
        "tx-archive/settled",
        "store-provenance.json",
    ] {
        seed(&state.join(child), b"fixture");
    }
    let record = register_portable(&coord, &root);
    let snapshot = || asar_core::fixture::snapshot_dir_sha256(&base, false).unwrap();
    let before = snapshot();
    let managed = installer::build_uninstall_plan(
        &coord.shared_state,
        &record,
        &installer::UninstallSelection {
            include_l2_tool_state: true,
            ..Default::default()
        },
        &[],
        &[],
    )
    .unwrap();
    let sel = DeepCleanSelection {
        mode: DeepCleanMode::UninstallAndClean,
        include_l1_app_body: true,
        include_l2_tool_state: true,
        include_l3_caches_and_vm: false,
        ..selection()
    };
    let deep = coord.preview_deep_clean_with_deps(
        TargetApp::Codex,
        &sel,
        &dirs,
        &FakeBackend::default(),
        &StaticProbe(vec![]),
    );
    assert_eq!(snapshot(), before);
    assert!(
        deep.blocking_reasons.is_none(),
        "{:?}",
        deep.blocking_reasons
    );
    let mut managed_l2 = managed
        .items
        .iter()
        .filter(|i| i.will_remove && i.tier == installer::UninstallTier::L2ToolState)
        .map(|i| i.path.file_name().unwrap().to_owned())
        .collect::<Vec<_>>();
    let mut deep_l2 = deep
        .items
        .iter()
        .filter(|i| i.will_remove && i.category == DeepCleanCategory::L2ToolState)
        .map(|i| Path::new(&i.target).file_name().unwrap().to_owned())
        .collect::<Vec<_>>();
    managed_l2.sort();
    deep_l2.sort();
    assert_eq!(deep_l2, managed_l2);
    let traces = DeepCleanSelection {
        include_l2_tool_state: true,
        ..selection()
    };
    let retained = coord.preview_deep_clean_with_deps(
        TargetApp::Codex,
        &traces,
        &dirs,
        &FakeBackend::default(),
        &StaticProbe(vec![]),
    );
    assert!(!retained
        .items
        .iter()
        .any(|i| i.will_remove && Path::new(&i.target) == state.join("store-provenance.json")));
    let report = coord
        .execute_deep_clean_with_deps(
            TargetApp::Codex,
            &deep.plan_digest,
            &sel,
            &dirs,
            &FakeBackend::default(),
            &StaticProbe(vec![]),
        )
        .unwrap();
    assert!(report.failed_items.is_empty(), "{:?}", report.failed_items);
    assert!(state.join("tx/keep").is_file());
    for child in ["backups", "tx-archive", "store-provenance.json"] {
        assert!(!state.join(child).exists());
    }
}

#[cfg(windows)]
#[test]
fn deep_clean_reports_held_reservation_and_keeps_next_tiers() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let mut dirs = make_host_dirs(&base);
    let coord = coordinator(&base);
    let root = base.join("portable");
    seed(&root.join("Codex.exe"), b"fixture");
    dirs.managed_install_roots.push(root.clone());
    let state = coord.shared_state.install_dir_for(&root).unwrap().1;
    dirs.l2_state_dirs.push(state.clone());
    seed(&state.join("backups/receipt"), b"fixture");
    let record = register_portable(&coord, &root);
    let index = coord.shared_state.base_dir().join(format!(
        "publish-{}.json",
        sha256_hex(record.install_id.as_bytes())
    ));
    let root_id = coord.shared_state.install_dir_for(&root).unwrap().0;
    let marker = serde_json::json!({"rootId": root_id, "installId": record.install_id, "txId": "create-portable"});
    seed(&index, &serde_json::to_vec(&marker).unwrap());
    assert!(state
        .join("dir-publish.json")
        .try_exists()
        .is_ok_and(|exists| !exists));
    let sel = DeepCleanSelection {
        mode: DeepCleanMode::UninstallAndClean,
        include_l1_app_body: true,
        include_l2_tool_state: true,
        include_l3_caches_and_vm: false,
        ..selection()
    };
    let backend = FakeBackend::default();
    let probe = StaticProbe(vec![]);
    let deep = coord.preview_deep_clean_with_deps(TargetApp::Codex, &sel, &dirs, &backend, &probe);
    assert!(
        deep.blocking_reasons.is_none(),
        "{:?}",
        deep.blocking_reasons
    );
    assert!(deep
        .items
        .iter()
        .any(|i| i.will_remove && i.category == DeepCleanCategory::L2ToolState));
    use std::os::windows::fs::OpenOptionsExt;
    let held = fs::File::options()
        .read(true)
        .share_mode(
            windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ
                | windows_sys::Win32::Storage::FileSystem::FILE_SHARE_WRITE,
        )
        .open(&index)
        .unwrap();
    let outcome = coord.execute_deep_clean_with_deps(
        TargetApp::Codex,
        &deep.plan_digest,
        &sel,
        &dirs,
        &backend,
        &probe,
    );
    drop(held);
    let still_managed = installer::get_managed_install(&coord.shared_state, &record.install_id)
        .unwrap()
        .is_some();
    let still_backed_up = state.join("backups/receipt").exists();
    let ok = outcome
        .as_ref()
        .is_ok_and(|report| report.failed_items.is_empty());
    assert!(
        !still_managed || (!ok && still_backed_up),
        "root {:?}, report_ok {ok}, registered {still_managed}, backup {still_backed_up}, index {}",
        root.exists(),
        index.exists()
    );
    assert_eq!(outcome.unwrap().failed_items.len(), 1);
    assert!(still_managed && still_backed_up && index.exists() && root.is_dir());
    let retry = coord.preview_deep_clean_with_deps(TargetApp::Codex, &sel, &dirs, &backend, &probe);
    assert_eq!(retry.plan_digest, deep.plan_digest);
    let report = coord
        .execute_deep_clean_with_deps(
            TargetApp::Codex,
            &retry.plan_digest,
            &sel,
            &dirs,
            &backend,
            &probe,
        )
        .unwrap();
    assert!(report.failed_items.is_empty());
    assert!(!root.exists() && !index.exists() && !state.join("backups").exists());
    assert!(
        installer::get_managed_install(&coord.shared_state, &record.install_id)
            .unwrap()
            .is_none()
    );
}

#[test]
fn pending_gateway_handoff_protects_shared_traces_without_l1_or_l2() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let mut dirs = make_host_dirs(&base);
    let coord = coordinator(&base);
    let root = base.join("portable");
    dirs.managed_install_roots.push(root.clone());
    let state = coord.shared_state.install_dir_for(&root).unwrap().1;
    let marker = state.join("antigravity-gateway-handoff.json");
    let cache = dirs
        .roaming_app_data
        .as_ref()
        .unwrap()
        .join("Antigravity/Cache/index");
    seed(&cache, b"keep");
    let sel = selection();
    let backend = FakeBackend::default();
    let probe = StaticProbe(vec![]);
    let app = TargetApp::Antigravity;
    let plan = coord.preview_deep_clean_with_deps(app, &sel, &dirs, &backend, &probe);
    assert!(plan.remove_item_count > 0);
    let clean = || {
        coord.execute_deep_clean_with_deps(app, &plan.plan_digest, &sel, &dirs, &backend, &probe)
    };
    seed(&marker, b"pending");
    assert!(clean().is_err());
    assert_eq!(fs::read(&cache).unwrap(), b"keep");
    fs::remove_file(marker).unwrap();
    assert!(clean().unwrap().failed_items.is_empty());
    assert!(!cache.exists());
}

#[test]
fn pending_gateway_handoff_keeps_its_audit_and_backup_until_retry() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let mut dirs = make_host_dirs(&base);
    let coord = coordinator(&base);
    let root = base.join("portable");
    dirs.managed_install_roots.push(root.clone());
    let state = coord.shared_state.install_dir_for(&root).unwrap().1;
    dirs.l2_state_dirs.push(state.clone());
    let backup = state.join("backups/receipt");
    let marker = state.join("antigravity-gateway-handoff.json");
    seed(&backup, b"keep");
    let sel = DeepCleanSelection {
        include_l2_tool_state: true,
        ..selection()
    };
    let app = TargetApp::Antigravity;
    let backend = FakeBackend::default();
    let probe = StaticProbe(vec![]);
    let plan = coord.preview_deep_clean_with_deps(app, &sel, &dirs, &backend, &probe);
    let clean = || {
        coord.execute_deep_clean_with_deps(app, &plan.plan_digest, &sel, &dirs, &backend, &probe)
    };
    seed(&marker, b"pending");
    assert!(coord.clear_settled_audit().is_err());
    assert!(clean().is_err());
    assert_eq!(fs::read(&backup).unwrap(), b"keep");
    assert_eq!(fs::read(&marker).unwrap(), b"pending");
    fs::remove_file(marker).unwrap();
    assert!(clean().unwrap().failed_items.is_empty());
    assert!(!backup.exists());
}

fn selection() -> DeepCleanSelection {
    DeepCleanSelection {
        mode: DeepCleanMode::CleanTracesOnly,
        include_l1_app_body: false,
        include_l2_tool_state: false,
        include_l3_caches_and_vm: true,
        include_l3_session_and_traces: false,
        include_l3_registry_and_shortcuts: false,
        include_l3_credentials: false,
        include_l4_user_data: false,
        confirm_l4_data_loss: false,
        selected_l1_targets: None,
    }
}

fn uninstall() -> DeepCleanSelection {
    DeepCleanSelection {
        mode: DeepCleanMode::UninstallAndClean,
        include_l1_app_body: true,
        include_l2_tool_state: true,
        include_l3_session_and_traces: true,
        include_l3_registry_and_shortcuts: true,
        ..selection()
    }
}

fn coordinator(root: &Path) -> OperationCoordinator {
    OperationCoordinator::new(
        SharedStateRoot::with_base_dir(root.join("state")),
        PathGuard::empty(),
        AuditStore::open(root.join("audit.jsonl")),
        crate::default_flavor_id(),
    )
}

fn seed(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

#[test]
fn joint_review_read_only_copies_are_not_deletion_targets() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let mut dirs = make_host_dirs(&base);
    let coord = coordinator(&base);
    let backend = FakeBackend::default();
    let app = TargetApp::Antigravity;
    let mounted = base.join(".mount_AGY");
    let unpacked = base.join("writable");
    for root in [&mounted, &unpacked] {
        seed(&root.join("antigravity"), b"fixture");
        // Include a pre-existing managed registration, which must not
        // override the current filesystem and package ownership.
        dirs.managed_install_roots.push(root.clone());
    }
    *backend.read_only_installation.lock().unwrap() = Some(mounted.clone());
    let select = |path: &Path| DeepCleanSelection {
        selected_l1_targets: Some(vec![roots::portable_body_group_id(path)]),
        ..uninstall()
    };
    let probe = StaticProbe(vec![]);
    let preview = |root: &Path| {
        coord.preview_deep_clean_with_deps(app, &select(root), &dirs, &backend, &probe)
    };
    assert!(preview(&mounted).blocking_reasons.is_some());
    let plan = preview(&unpacked);
    assert!(
        plan.blocking_reasons.is_none(),
        "{:?}",
        plan.blocking_reasons
    );
    let report = coord
        .execute_deep_clean_with_deps(
            app,
            &plan.plan_digest,
            &select(&unpacked),
            &dirs,
            &backend,
            &probe,
        )
        .unwrap();
    assert!(report.failed_items.is_empty());
    assert!(mounted.join("antigravity").is_file());
    assert!(!unpacked.exists());
}

#[test]
fn joint_review_failed_l1_keeps_all_other_tiers() {
    use std::cell::Cell;
    struct LateChange<'a> {
        calls: Cell<u8>,
        root: &'a Path,
        backend: &'a FakeBackend,
        remount: bool,
    }
    impl ProcessProbe for LateChange<'_> {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            self.calls.set(self.calls.get() + 1);
            if self.calls.get() == 3 {
                if self.remount {
                    *self.backend.read_only_installation.lock().unwrap() =
                        Some(self.root.to_owned());
                } else {
                    fs::remove_dir(self.root).unwrap();
                    fs::write(self.root, b"changed into a file").unwrap();
                }
            }
            Ok(vec![])
        }
    }
    for remount in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let mut dirs = make_host_dirs(&base);
        let coord = coordinator(&base);
        let backend = FakeBackend::default();
        let root = base.join("ag");
        fs::create_dir(&root).unwrap();
        dirs.managed_install_roots.push(root.clone());
        let state = coord.shared_state.install_dir_for(&root).unwrap().1;
        dirs.l2_state_dirs.push(state.clone());
        let files = [
            state.join("backups/test"),
            dirs.roaming_app_data
                .as_ref()
                .unwrap()
                .join("Antigravity/Cache/index"),
            dirs.home_dir
                .as_ref()
                .unwrap()
                .join(".gemini/antigravity/brain/conversation"),
        ];
        for file in &files {
            seed(file, b"keep");
        }
        for (list, name) in [
            (&backend.creds, "Antigravity Safe Storage"),
            (&backend.hkcu, r"Software\Google\Antigravity"),
        ] {
            list.lock().unwrap().push(SystemTraceEntry {
                target: name.into(),
                label: "mock".into(),
                detail: "mock".into(),
            });
        }
        let app = TargetApp::Antigravity;
        let sel = DeepCleanSelection {
            include_l3_credentials: true,
            include_l4_user_data: true,
            confirm_l4_data_loss: true,
            ..uninstall()
        };
        let plan =
            coord.preview_deep_clean_with_deps(app, &sel, &dirs, &backend, &StaticProbe(vec![]));
        assert!(
            plan.blocking_reasons.is_none(),
            "{:?}",
            plan.blocking_reasons
        );
        for category in [
            DeepCleanCategory::L1AppBody,
            DeepCleanCategory::L2ToolState,
            DeepCleanCategory::L3CachesAndVm,
            DeepCleanCategory::L4UserData,
        ] {
            assert!(plan
                .items
                .iter()
                .any(|i| i.category == category && i.will_remove));
        }
        let probe = LateChange {
            calls: Cell::new(0),
            root: &root,
            backend: &backend,
            remount,
        };
        let report = coord
            .execute_deep_clean_with_deps(app, &plan.plan_digest, &sel, &dirs, &backend, &probe)
            .unwrap();
        assert_eq!(report.failed_items.len(), 1);
        assert!(report.removed_items.is_empty());
        assert_eq!(report.freed_bytes, 0);
        assert!(root.exists());
        for file in &files {
            assert_eq!(fs::read(file).unwrap(), b"keep");
        }
        assert_eq!(backend.creds.lock().unwrap().len(), 1);
        assert_eq!(backend.hkcu.lock().unwrap().len(), 1);
    }
}

#[test]
fn joint_review_active_backup_retention_blocks_l2_but_an_empty_receipt_directory_does_not() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let mut dirs = make_host_dirs(&base);
    let coord = coordinator(&base);
    let root = base.join("portable");
    dirs.managed_install_roots.push(root.clone());
    let state = coord.shared_state.install_dir_for(&root).unwrap().1;
    dirs.l2_state_dirs.push(state.clone());
    let backup = state.join("backups/receipt");
    seed(&backup, b"keep");
    let sel = DeepCleanSelection {
        include_l2_tool_state: true,
        ..selection()
    };
    let app = TargetApp::Codex;
    let backend = FakeBackend::default();
    let probe = StaticProbe(vec![]);
    let run = || {
        let plan = coord.preview_deep_clean_with_deps(app, &sel, &dirs, &backend, &probe);
        coord.execute_deep_clean_with_deps(app, &plan.plan_digest, &sel, &dirs, &backend, &probe)
    };
    for marker in ["backup-gc.json", "backup-preparing/archive.json"] {
        let pending = state.join(marker);
        seed(&pending, b"{}");
        assert!(run().is_err());
        assert_eq!(fs::read(&backup).unwrap(), b"keep");
        fs::remove_file(pending).unwrap();
    }
    assert!(run().unwrap().failed_items.is_empty());
    assert!(!backup.exists());
}

#[test]
fn joint_review_scrub_and_recovery_never_replace_unowned_files() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let config = base.join(".claude.json");
    seed(
        &config,
        br#"{"oauthAccount":"fixture","mcpServers":{"keep":true}}"#,
    );
    let old_tmp = base.join(format!(
        "..claude.json.cca-scrub-{}.tmp",
        std::process::id()
    ));
    seed(&old_tmp, b"unrelated");
    let original = tx_engine::file_sha256_hex(&config).unwrap();
    scrub_claude_json_account_keys(&config, &original).unwrap();
    assert_eq!(fs::read(&old_tmp).unwrap(), b"unrelated");
    let scrubbed: serde_json::Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    assert_eq!(scrubbed, serde_json::json!({"mcpServers":{"keep":true}}));
    let backup = base.join("recovery/001-.claude.json");
    seed(&backup, b"unrelated");
    assert!(backup_file_to_recovery_dir(
        backup.parent().unwrap(),
        &config,
        1,
        "json-account-scrub",
        &mut vec![]
    )
    .is_err());
    assert_eq!(fs::read(&backup).unwrap(), b"unrelated");
}

#[test]
fn joint_review_scrub_requires_the_backed_up_generation() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let config = base.join(".claude.json");
    let old = br#"{"oauthAccount":"old","mcpServers":{"keep":true}}"#;
    let new = br#"{"oauthAccount":"new","mcpServers":{"keep":true}}"#;
    seed(&config, old);
    let mut entries = Vec::new();
    let dir = base.join("recovery");
    let hash =
        backup_file_to_recovery_dir(&dir, &config, 1, "json-account-scrub", &mut entries).unwrap();
    fs::write(&config, new).unwrap();
    assert!(scrub_claude_json_account_keys(&config, &hash).is_err());
    assert_eq!(fs::read(&config).unwrap(), new);
    assert_eq!(fs::read(dir.join(&entries[0].backup_file)).unwrap(), old);
}

#[test]
fn joint_review_sensitive_deletion_requires_the_backed_up_generation() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let config = base.join("auth.json");
    seed(&config, b"original");
    let mut entries = Vec::new();
    let dir = base.join("recovery");
    let hash = backup_file_to_recovery_dir(&dir, &config, 1, "delete-file", &mut entries).unwrap();
    fs::write(&config, b"modified").unwrap();
    assert!(remove_path_safely_no_follow(&config, DeepCleanItemKind::File, Some(&hash)).is_err());
    assert_eq!(fs::read(&config).unwrap(), b"modified");
    assert_eq!(
        fs::read(dir.join(&entries[0].backup_file)).unwrap(),
        b"original"
    );
}

#[test]
fn joint_review_missing_sensitive_source_never_authorizes_mutation() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let mut entries = Vec::new();
    let dir = base.join("recovery");
    assert!(backup_file_to_recovery_dir(
        &dir,
        &base.join("auth.json"),
        1,
        "delete-file",
        &mut entries
    )
    .is_err());
    assert!(entries.is_empty() && !dir.exists());
}

const CLIENTS: [TargetApp; 3] = [TargetApp::Codex, TargetApp::Claude, TargetApp::Antigravity];

fn protected(dirs: &HostDirs, app: TargetApp) -> Vec<PathBuf> {
    let home = dirs.home_dir.as_ref().unwrap();
    let local = dirs.local_app_data.as_ref().unwrap();
    let roaming = dirs.roaming_app_data.as_ref().unwrap();
    let mut paths = match app {
        TargetApp::Codex => vec![
            home.join(".codex/sessions"),
            home.join(".codex/archived_sessions"),
            home.join(".codex/state_5.sqlite"),
            home.join(".codex/session_index.jsonl"),
            home.join(".codex/history.jsonl"),
            home.join(".codex/history.jsonl.tmp-backup"),
            home.join(".codex/config.toml"),
            roaming.join("Codex/web"),
        ],
        TargetApp::Claude => vec![
            home.join(".claude/projects"),
            home.join(".claude/history.jsonl"),
            home.join(".claude/sessions"),
            home.join(".claude/session-env"),
            home.join(".claude/file-history"),
            home.join(".claude/todos"),
            roaming.join("Claude/claude-code-sessions"),
            roaming.join("Claude/local-agent-mode-sessions"),
            roaming.join("Claude-3p/claude-code-sessions"),
            local.join(
                "Packages/Claude_pzs8sxrjxfjjc/LocalCache/Roaming/Claude/local-agent-mode-sessions",
            ),
        ],
        TargetApp::Antigravity => vec![
            home.join(".gemini/antigravity/conversations"),
            home.join(".gemini/antigravity/brain"),
            home.join(".gemini/antigravity/knowledge"),
            roaming.join("Antigravity/app_storage.json"),
            roaming.join("Antigravity IDE/User/workspaceStorage"),
            local.join("Antigravity/User/History"),
        ],
    };
    let profile = roaming.join(match app {
        TargetApp::Codex => "Codex",
        TargetApp::Claude => "Claude",
        TargetApp::Antigravity => "Antigravity",
    });
    paths.extend(
        [
            "Local Storage",
            "IndexedDB",
            "Local State",
            "Session Storage",
            "blob_storage",
            "Service Worker",
        ]
        .map(|name| profile.join(name)),
    );
    paths
}

fn assert_preserving(plan: &DeepCleanPlan, paths: &[PathBuf]) {
    assert!(!plan.effective_selection.include_l4_user_data);
    for item in plan
        .items
        .iter()
        .filter(|item| item.will_remove && is_filesystem_kind(item.kind))
    {
        let target = Path::new(&item.target);
        assert!(paths.iter().all(|p| !path_contains_or_equals(target,p) && !path_contains_or_equals(p,target)),
            "selected item overlaps conversation storage");
    }
}

// The only writable targets are derived from a fresh temporary directory.
// Even the optional real binaries are ordinary copies, never hard links or launches.
fn exercise_copies(app: TargetApp, source: Option<&Path>) {
    let tmp = tempfile::tempdir().unwrap();
    let mut dirs = make_host_dirs(tmp.path());
    let coord = coordinator(tmp.path());
    let name = match app {
        TargetApp::Codex => "Codex",
        TargetApp::Claude => "Claude",
        TargetApp::Antigravity => "Antigravity",
    };
    let install = tmp.path().join("portable").join(name);
    let exe = source
        .and_then(Path::file_name)
        .map(|n| install.join(n))
        .unwrap_or_else(|| install.join(format!("{name}.exe")));
    fs::create_dir_all(&install).unwrap();
    if let Some(path) = source {
        assert!(path.is_file() && !is_symlink_or_reparse(path).unwrap());
        fs::create_dir(install.join("resources")).unwrap();
        let archive = path.parent().unwrap().join("resources/app.asar");
        for (src, dest) in [
            (path, exe.clone()),
            (archive.as_path(), install.join("resources/app.asar")),
        ] {
            assert!(src.is_file() && !is_symlink_or_reparse(src).unwrap());
            let copied = fs::copy(src, &dest).unwrap();
            assert!(copied > 0);
            assert_eq!(copied, fs::metadata(src).unwrap().len());
            assert_eq!(
                tx_engine::file_sha256_hex(src).unwrap(),
                tx_engine::file_sha256_hex(&dest).unwrap()
            );
            println!(
                "{name} {} copy {copied} bytes",
                src.file_name().unwrap().to_string_lossy()
            );
        }
        installer::portable_publish::write_owned_files_manifest(&install).unwrap();
    } else {
        seed(&exe, b"MZ-test");
    }
    dirs.managed_install_roots.push(install.clone());
    let (_, state) = coord.shared_state.install_dir_for(&install).unwrap();
    dirs.l2_state_dirs.push(state.clone());
    let backup = state.join("backups/test.bin");
    seed(&backup, b"tool state");
    seed(&state.join("retain.json"), b"state");
    let paths = protected(&dirs, app);
    let markers: Vec<_> = paths
        .iter()
        .map(|p| {
            let marker = if p.extension().is_some() || p.ends_with("Local State") {
                p.clone()
            } else {
                p.join("turn.jsonl")
            };
            seed(&marker, b"synthetic transcript");
            marker
        })
        .collect();
    let profile = dirs.roaming_app_data.as_ref().unwrap().join(name);
    let cache = profile.join("Cache/index");
    let cookie = profile.join("Cookies");
    seed(&cookie, b"mock");
    let backend = FakeBackend::default();
    let probe = StaticProbe(vec![]);
    for sel in [selection(), uninstall()] {
        seed(&cache, b"cache");
        let plan = coord.preview_deep_clean_with_deps(app, &sel, &dirs, &backend, &probe);
        assert!(
            plan.blocking_reasons.is_none(),
            "{:?}",
            plan.blocking_reasons
        );
        assert_preserving(&plan, &paths);
        assert!(cache.is_file() && cookie.is_file() && exe.is_file());
        assert!(plan
            .items
            .iter()
            .filter(|i| i.will_remove && is_filesystem_kind(i.kind))
            .all(|i| Path::new(&i.target)
                .canonicalize()
                .unwrap()
                .starts_with(tmp.path().canonicalize().unwrap())));
        let report = coord
            .execute_deep_clean_with_deps(app, &plan.plan_digest, &sel, &dirs, &backend, &probe)
            .unwrap();
        assert!(report.failed_items.is_empty() && !cache.exists());
        assert_eq!(exe.exists(), !sel.include_l1_app_body);
        assert_eq!(install.exists(), !sel.include_l1_app_body);
        assert_eq!(cookie.exists(), !sel.include_l3_session_and_traces);
        assert_eq!(backup.exists(), !sel.include_l2_tool_state);
        assert!(state.join("retain.json").is_file());
        for p in &markers {
            assert_eq!(fs::read(p).unwrap(), b"synthetic transcript");
        }
        let after = coord.preview_deep_clean_with_deps(app, &sel, &dirs, &backend, &probe);
        assert_eq!(after.remove_item_count, 0);
        println!(
            "{name} {:?}: removed={}, kept={}, remaining=0",
            sel.mode,
            report.removed_items.len(),
            markers.len()
        );
    }
    assert_eq!(coord.audit_store.list().unwrap().len(), 2);
    if let Some(path) = source {
        assert!(path.is_file());
    }
}

#[test]
fn three_client_cache_and_uninstall_keep_conversation_bytes() {
    for app in CLIENTS {
        exercise_copies(app, None);
    }
}

#[test]
fn l1_profile_and_l4_retained_portable_overlap_are_blocked_even_when_confirmed() {
    let tmp = tempfile::tempdir().unwrap();
    let mut dirs = make_host_dirs(tmp.path());
    let home = dirs.home_dir.clone().unwrap();
    let coord = coordinator(tmp.path());
    let backend = FakeBackend::default();
    let probe = StaticProbe(vec![]);
    let chat = home.join(".claude/projects/turn.jsonl");
    let portable = home.join(".codex/zh-cn-patched/Codex.exe");
    seed(&chat, b"keep");
    seed(&portable, b"MZ");
    dirs.managed_install_roots
        .push(home.join(".claude/projects"));
    for sel in [
        uninstall(),
        DeepCleanSelection {
            include_l4_user_data: true,
            confirm_l4_data_loss: true,
            ..selection()
        },
    ] {
        let plan =
            coord.preview_deep_clean_with_deps(TargetApp::Codex, &sel, &dirs, &backend, &probe);
        assert!(plan.blocking_reasons.is_some());
        assert!(coord
            .execute_deep_clean_with_deps(
                TargetApp::Codex,
                &plan.plan_digest,
                &sel,
                &dirs,
                &backend,
                &probe
            )
            .is_err());
        assert!(chat.is_file() && portable.is_file());
    }
}

#[test]
fn msix_container_and_separate_runtime_are_not_silent_l1_deletes() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = make_host_dirs(tmp.path());
    let coord = coordinator(tmp.path());
    let backend = FakeBackend::default();
    let probe = StaticProbe(vec![]);
    let chat = dirs
        .local_app_data
        .as_ref()
        .unwrap()
        .join("Packages/Claude_test/LocalState/turn");
    seed(&chat, b"keep");
    backend.msix.lock().unwrap().push(SystemTraceEntry {
        target: "Claude_1.2.3.0_x64__test".into(),
        label: "test".into(),
        detail: String::new(),
    });
    let plan = coord.preview_deep_clean_with_deps(
        TargetApp::Claude,
        &uninstall(),
        &dirs,
        &backend,
        &probe,
    );
    assert!(plan.blocking_reasons.is_some());
    assert!(coord
        .execute_deep_clean_with_deps(
            TargetApp::Claude,
            &plan.plan_digest,
            &uninstall(),
            &dirs,
            &backend,
            &probe
        )
        .is_err());
    assert_eq!(backend.msix.lock().unwrap().len(), 1);
    assert!(chat.is_file());
    assert!(!platform::msix_package_matches_app(
        TargetApp::Codex,
        "OpenAI.CodexPrimaryRuntime.v1_1.0_x64__test"
    ));
}

#[test]
fn launcher_recognition_requires_the_pair_and_an_owned_target() {
    use installer::portable_publish::{ensure_no_unowned_files, write_owned_files_manifest};
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    seed(&dir.join("ChatGPT.exe"), b"MZ-test");
    write_owned_files_manifest(dir).unwrap();
    let config = dir.join(adapter_codex::PORTABLE_LAUNCH_CONFIG_NAME);
    let launcher = dir.join("LaunchCodex.exe");
    seed(
        &config,
        adapter_codex::format_portable_launch_config("ChatGPT.exe", true)
            .unwrap()
            .as_bytes(),
    );
    seed(&launcher, b"MZ-unrecognized");
    assert!(ensure_no_unowned_files(dir, "codex").is_err());
    seed(
        &launcher,
        &[b"MZ".as_slice(), adapter_codex::PORTABLE_LAUNCHER_MARKER].concat(),
    );
    ensure_no_unowned_files(dir, "codex").unwrap();
    assert!(ensure_no_unowned_files(dir, "claude").is_err());
    seed(&config, b"Codex.exe\nrequire-cli=1\n");
    assert!(ensure_no_unowned_files(dir, "codex").is_err());
    seed(&config, b"ChatGPT.exe\nrequire-cli=1\ntranscript");
    assert!(ensure_no_unowned_files(dir, "codex").is_err());
}

#[test]
fn native_pending_uninstall_is_discoverable_without_authorizing_the_product_anchor() {
    struct Wizard {
        launched: std::cell::Cell<bool>,
        uncertain: bool,
    }
    impl installer::NativeInstallerDriver for Wizard {
        fn query_installed_version(&self, id: &str) -> installer::Result<Option<String>> {
            assert_eq!(id, "claude");
            if !self.launched.get() {
                return Ok(Some("1.0.0".into()));
            }
            if self.uncertain {
                return Err(installer::InstallerError::PreconditionFailed(
                    "uncertain".into(),
                ));
            }
            Ok(None)
        }
        fn run_installer(
            &self,
            _: &Path,
            _: &str,
            _: &str,
        ) -> installer::Result<installer::NativeExecOutcome> {
            panic!("preview cannot install")
        }
        fn run_uninstaller(&self, _: &str) -> installer::Result<installer::NativeExecOutcome> {
            assert!(!self.launched.replace(true));
            Ok(installer::NativeExecOutcome::Succeeded)
        }
    }
    for uncertain in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let coord = coordinator(&base);
        let dirs = make_host_dirs(&base);
        let backend = FakeBackend::default();
        let probe = StaticProbe(vec![]);
        let cache = dirs
            .roaming_app_data
            .as_ref()
            .unwrap()
            .join("Claude/Cache/entry");
        seed(&cache, b"keep");
        let app = TargetApp::Claude;
        let root = coord.shared_state.base_dir().join("native-products/claude");
        let record = installer::ManagedInstallRecord {
            install_id: "claude-native".into(),
            app_id: "claude".into(),
            kind: installer::CatalogAppKind::Desktop,
            scope: "user".into(),
            install_method: installer::InstallerKind::NativeInstaller,
            version: "1.0.0".into(),
            artifact_sha256: sha256_hex(b"fixture"),
            install_root: root.clone(),
            binary_path: None,
            system_product_id: Some("claude".into()),
            owned_shortcuts: vec![],
            owned_path_entries: vec![],
            provenance: installer::ManifestProvenance::UserSuppliedLocal {
                source_path: base.join("fixture"),
                manifest_sha256: sha256_hex(b"fixture"),
            },
            installed_at: Utc::now().to_rfc3339(),
            updated_at: Utc::now().to_rfc3339(),
        };
        installer::upsert_managed_install(&coord.shared_state, record.clone()).unwrap();
        let preview =
            |app| coord.preview_deep_clean_with_deps(app, &selection(), &dirs, &backend, &probe);
        let clean = preview(app);
        assert!(clean.interrupted_install_id.is_none());
        assert!(clean.items.iter().any(|i| i.will_remove));
        let tiers = installer::UninstallSelection::default();
        assert!(coord
            .preview_managed_uninstall(&record.install_id, &tiers, &[], &[])
            .is_err());
        let managed =
            installer::build_uninstall_plan(&coord.shared_state, &record, &tiers, &[], &[])
                .unwrap();
        let wizard = Wizard {
            launched: false.into(),
            uncertain,
        };
        assert!(installer::execute_uninstall_plan_with_fault(
            &coord.shared_state,
            &managed,
            &tiers,
            None,
            Some(&wizard),
            "native-interrupted",
            "test",
            &coord.audit_store,
            installer::UninstallFault::BeforeDeleteAfterJournal,
        )
        .is_err());
        assert!(wizard.launched.get());
        let marker = coord
            .shared_state
            .install_dir_for(&root)
            .unwrap()
            .1
            .join("uninstall-tx.json");
        let raw = fs::read(&marker).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(json.get("pendingNativeUninstall").is_some(), uncertain);
        let snapshot = || asar_core::fixture::snapshot_dir_sha256(&base, false).unwrap();
        let before = snapshot();
        let plan = preview(app);
        assert_eq!(
            plan.interrupted_install_id.as_deref(),
            Some("claude-native")
        );
        assert!(plan.blocking_reasons.is_some());
        assert!(plan
            .items
            .iter()
            .all(|item| Path::new(&item.target) != root));
        assert!(preview(TargetApp::Codex).interrupted_install_id.is_none());
        assert!(
            coord
                .preview_managed_uninstall(&record.install_id, &tiers, &[], &[])
                .unwrap()
                .resuming_interrupted_tx
        );
        assert_eq!(snapshot(), before);
        assert!(coord.path_guard.validate_allowed(&root).is_err());
        assert!(coord
            .execute_deep_clean_with_deps(
                app,
                &clean.plan_digest,
                &selection(),
                &dirs,
                &backend,
                &probe
            )
            .is_err());
        assert_eq!(fs::read(&cache).unwrap(), b"keep");
        assert_eq!(fs::read(&marker).unwrap(), raw);
        assert!(backend.ran_uninstallers.lock().unwrap().is_empty());
        fs::write(&marker, b"{}").unwrap();
        let malformed = preview(app);
        assert!(malformed.interrupted_install_id.is_none());
        assert!(malformed.blocking_reasons.is_some());
        assert_eq!(fs::read(&marker).unwrap(), b"{}");
        fs::write(&marker, &raw).unwrap();
        let mut foreign = record.clone();
        foreign.scope = "other".into();
        foreign.kind = installer::CatalogAppKind::Cli;
        installer::remove_managed_install(&coord.shared_state, &record.install_id).unwrap();
        installer::upsert_managed_install(&coord.shared_state, foreign).unwrap();
        let rejected = preview(app);
        assert!(rejected.interrupted_install_id.is_none() && rejected.blocking_reasons.is_some());
        assert!(coord.path_guard.validate_allowed(&root).is_err());
    }
}

#[test]
fn interrupted_managed_plan_blocks_cleanup_after_program_files_disappear() {
    let tmp = tempfile::tempdir().unwrap();
    let coord = coordinator(tmp.path());
    let mut dirs = make_host_dirs(tmp.path());
    let root = tmp.path().join("portable");
    let cache = dirs.home_dir.as_ref().unwrap().join(".codex/Cache/entry");
    seed(&root.join("Codex.exe"), b"MZ");
    seed(&cache, b"keep");
    coord.path_guard.allow_root(tmp.path()).unwrap();
    dirs.managed_install_roots.push(root.clone());
    let id = "codex-interrupted";
    installer::upsert_managed_install(
        &coord.shared_state,
        installer::ManagedInstallRecord {
            install_id: id.into(),
            app_id: "codex".into(),
            kind: installer::CatalogAppKind::Desktop,
            scope: "user".into(),
            install_method: installer::InstallerKind::PortableZip,
            version: "1.0.0".into(),
            artifact_sha256: sha256_hex(b"test"),
            install_root: root.clone(),
            binary_path: None,
            system_product_id: None,
            owned_shortcuts: vec![],
            owned_path_entries: vec![],
            provenance: installer::ManifestProvenance::UserSuppliedLocal {
                source_path: root.clone(),
                manifest_sha256: sha256_hex(b"test"),
            },
            installed_at: Utc::now().to_rfc3339(),
            updated_at: Utc::now().to_rfc3339(),
        },
    )
    .unwrap();
    let probe = StaticProbe(vec![]);
    let backend = FakeBackend::default();
    let tiers = installer::UninstallSelection::default();
    let managed = coord
        .preview_managed_uninstall(id, &tiers, &[], &[])
        .unwrap();
    assert!(coord
        .execute_managed_uninstall_with_fault(
            id,
            &managed,
            &tiers,
            &[],
            &[],
            &probe,
            installer::UninstallFault::AfterDeleteBeforePathCleanup
        )
        .is_err());
    assert!(!root.exists());
    let plan =
        coord.preview_deep_clean_with_deps(TargetApp::Codex, &selection(), &dirs, &backend, &probe);
    assert_eq!(plan.interrupted_install_id.as_deref(), Some(id));
    assert!(plan.blocking_reasons.is_some());
    assert!(coord
        .execute_deep_clean_with_deps(
            TargetApp::Codex,
            &plan.plan_digest,
            &selection(),
            &dirs,
            &backend,
            &probe
        )
        .is_err());
    let resumed = coord
        .preview_managed_uninstall(id, &tiers, &[], &[])
        .unwrap();
    assert!(resumed.resuming_interrupted_tx && resumed.files_already_deleted);
    coord
        .execute_managed_uninstall(id, &resumed, &tiers, &[], &[], &probe)
        .unwrap();
    assert!(cache.is_file());
    let after =
        coord.preview_deep_clean_with_deps(TargetApp::Codex, &selection(), &dirs, &backend, &probe);
    assert!(after.interrupted_install_id.is_none() && after.blocking_reasons.is_none());
}

#[test]
fn partial_uninstall_keeps_the_other_versions_tool_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let mut dirs = make_host_dirs(tmp.path());
    let coord = coordinator(tmp.path());
    let mut backups = Vec::new();
    for name in ["first", "second"] {
        let root = tmp.path().join(name);
        seed(&root.join("Codex.exe"), b"MZ");
        let (_, state) = coord.shared_state.install_dir_for(&root).unwrap();
        let backup = state.join("backups/restore.bin");
        seed(&backup, b"keep");
        backups.push(backup);
        dirs.managed_install_roots.push(root);
        dirs.l2_state_dirs.push(state);
    }
    let sel = DeepCleanSelection {
        selected_l1_targets: Some(vec![roots::portable_body_group_id(
            &dirs.managed_install_roots[0],
        )]),
        ..uninstall()
    };
    let plan = coord.preview_deep_clean_with_deps(
        TargetApp::Codex,
        &sel,
        &dirs,
        &FakeBackend::default(),
        &StaticProbe(vec![]),
    );
    for (i, backup) in backups.iter().enumerate() {
        let item = plan
            .items
            .iter()
            .find(|item| Path::new(&item.target) == backup.parent().unwrap())
            .unwrap();
        assert_eq!(item.will_remove, i == 0);
    }
}

#[test]
fn lock_and_last_process_check_block_before_any_deletion() {
    use std::cell::Cell;
    struct Restarting(Cell<u8>);
    impl ProcessProbe for Restarting {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            self.0.set(self.0.get() + 1);
            if self.0.get() == 3 {
                Ok(vec!["Codex.exe".into()])
            } else {
                Ok(vec![])
            }
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let mut dirs = make_host_dirs(tmp.path());
    let coord = coordinator(tmp.path());
    let root = tmp.path().join("portable");
    let exe = root.join("Codex.exe");
    seed(&exe, b"MZ");
    dirs.managed_install_roots.push(root.clone());
    let backend = FakeBackend::default();
    let probe = StaticProbe(vec![]);
    let sel = uninstall();
    let plan = coord.preview_deep_clean_with_deps(TargetApp::Codex, &sel, &dirs, &backend, &probe);
    let run = |p: &dyn ProcessProbe| {
        coord.execute_deep_clean_with_deps(
            TargetApp::Codex,
            &plan.plan_digest,
            &sel,
            &dirs,
            &backend,
            p,
        )
    };
    assert_eq!(
        run(&Restarting(Cell::new(0))).unwrap_err().code,
        ErrorCode::ProcessRunning
    );
    let lock = coord
        .shared_state
        .try_acquire_lock(&root, crate::default_flavor_id(), "testing", "install")
        .unwrap();
    assert!(run(&probe).is_err());
    let marker = lock.install_state_dir().join("dir-publish.json");
    seed(&marker, b"pending");
    drop(lock);
    assert!(run(&probe).is_err());
    assert!(exe.is_file() && marker.is_file());
    assert!(coord.audit_store.list().unwrap().is_empty());
}

#[test]
fn review_antigravity_leaves_inert_logs_but_rejects_replaced_or_occupied_roots() {
    fn remove_payload(exe: &Path) {
        let root = exe.parent().unwrap();
        fs::remove_file(root.join("Antigravity.exe")).unwrap();
        fs::remove_file(root.join("resources/app.asar")).unwrap();
        fs::remove_file(exe).unwrap();
        fs::write(root.join("Uninstall.log"), b"keep log").unwrap();
    }
    for mode in ["logs", "replacement", "another-exe", "unexpected"] {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let dirs = make_host_dirs(&base);
        let local = dirs.local_app_data.as_ref().unwrap();
        let root = local.join("Programs/Antigravity");
        let cache = local.join("antigravity-updater/old.zip");
        seed(&cache, b"cache");
        seed(&root.join("Uninstall Antigravity.exe"), b"MZ");
        seed(&root.join("Antigravity.exe"), b"payload");
        seed(&root.join("resources/app.asar"), b"archive");
        let backend = FakeBackend {
            simulated_exit: Some(match mode {
                "logs" => remove_payload,
                "replacement" => |exe| {
                    remove_payload(exe);
                    let root = exe.parent().unwrap();
                    fs::rename(root, root.with_file_name("retired")).unwrap();
                    seed(&root.join("Uninstall.log"), b"keep log");
                },
                "another-exe" => |exe| {
                    remove_payload(exe);
                    seed(&exe.parent().unwrap().join("resources/helper.exe"), b"new");
                },
                _ => |exe| {
                    remove_payload(exe);
                    seed(&exe.parent().unwrap().join("other.txt"), b"unknown");
                },
            }),
            ..Default::default()
        };
        let owner = coordinator(&base);
        let selection = uninstall();
        let probe = StaticProbe(Vec::new());
        let app = TargetApp::Antigravity;
        let plan = owner.preview_deep_clean_with_deps(app, &selection, &dirs, &backend, &probe);
        let report = owner
            .execute_deep_clean_with_deps(
                app,
                &plan.plan_digest,
                &selection,
                &dirs,
                &backend,
                &probe,
            )
            .unwrap();
        assert_eq!(
            report.failed_items.is_empty(),
            mode == "logs",
            "{mode}: {:?}",
            report.failed_items
        );
        assert_eq!(cache.exists(), mode != "logs");
        assert_eq!(fs::read(root.join("Uninstall.log")).unwrap(), b"keep log");
    }
}

#[test]
fn review_squirrel_only_cleans_a_verified_empty_shell_after_the_payload_leaves() {
    for mode in ["departed", "stale-dead", "replacement"] {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let dirs = make_host_dirs(&base);
        let local = dirs.local_app_data.as_ref().unwrap();
        let root = local.join("AnthropicClaude");
        let cache = local.join("Claude/logs/old.log");
        seed(&cache, b"cache");
        seed(&root.join("Update.exe"), b"MZ");
        seed(&root.join("app-1.0.0/Claude.exe"), b"client");
        let backend = FakeBackend {
            simulated_exit: Some(match mode {
                "departed" => |exe| {
                    let root = exe.parent().unwrap();
                    fs::remove_file(root.join("app-1.0.0/Claude.exe")).unwrap();
                    fs::remove_dir(root.join("app-1.0.0")).unwrap();
                    fs::write(root.join(".dead"), []).unwrap();
                },
                "replacement" => |exe| {
                    let root = exe.parent().unwrap();
                    fs::remove_file(root.join("app-1.0.0/Claude.exe")).unwrap();
                    fs::remove_dir(root.join("app-1.0.0")).unwrap();
                    fs::write(exe, b"new updater").unwrap();
                    fs::write(root.join(".dead"), []).unwrap();
                },
                _ => |exe| fs::write(exe.parent().unwrap().join(".dead"), []).unwrap(),
            }),
            ..Default::default()
        };
        let owner = coordinator(&base);
        let selection = uninstall();
        let probe = StaticProbe(Vec::new());
        let app = TargetApp::Claude;
        let plan = owner.preview_deep_clean_with_deps(app, &selection, &dirs, &backend, &probe);
        let report = owner
            .execute_deep_clean_with_deps(
                app,
                &plan.plan_digest,
                &selection,
                &dirs,
                &backend,
                &probe,
            )
            .unwrap();
        if mode == "departed" {
            assert!(report.failed_items.is_empty(), "{:?}", report.failed_items);
            assert!(!root.exists() && !cache.exists());
        } else {
            assert!(!report.failed_items.is_empty());
            assert!(root.join("Update.exe").is_file() && cache.is_file());
        }
    }
}

#[test]
fn zero_exit_cancellation_preserves_program_and_all_follow_up_data() {
    for (app, relative, cache) in [
        (
            TargetApp::Claude,
            "AnthropicClaude/Update.exe",
            "Claude/logs/old.log",
        ),
        (
            TargetApp::Antigravity,
            "Programs/Antigravity/Uninstall Antigravity.exe",
            "antigravity-updater/old.zip",
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let dirs = make_host_dirs(&base);
        let coord = coordinator(&base);
        let backend = FakeBackend {
            cancel_with_success: true,
            ..Default::default()
        };
        let probe = StaticProbe(vec![]);
        let local = dirs.local_app_data.as_ref().unwrap();
        let binary = local.join(relative);
        let cache = local.join(cache);
        seed(&binary, b"MZ");
        seed(&cache, b"retain");
        let sel = uninstall();
        let plan = coord.preview_deep_clean_with_deps(app, &sel, &dirs, &backend, &probe);
        let report = coord
            .execute_deep_clean_with_deps(app, &plan.plan_digest, &sel, &dirs, &backend, &probe)
            .unwrap();
        assert_eq!(report.failed_items.len(), 1);
        assert_eq!(report.freed_bytes, 0);
        assert!(report.removed_items.is_empty());
        assert!(binary.is_file() && cache.is_file());
    }
}

#[test]
fn antigravity_native_selection_binds_one_physical_root_and_preserves_shared_data() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let mut dirs = make_host_dirs(&base);
    let coord = coordinator(&base);
    let backend = FakeBackend::default();
    let probe = StaticProbe(vec![]);
    let local = dirs.local_app_data.as_ref().unwrap();
    let user = local.join("Programs/Antigravity");
    let system = base.join("Program Files/Antigravity");
    let cache = local.join("antigravity-updater/old.zip");
    seed(&cache, b"retain");
    for root in [&user, &system] {
        seed(&root.join("Uninstall Antigravity.exe"), b"MZ");
        dirs.detected_install_roots.push(root.clone());
        let (_, state) = coord.shared_state.install_dir_for(root).unwrap();
        seed(&state.join("backups/stock"), b"backup");
        dirs.l2_state_dirs.push(state);
    }
    let app = TargetApp::Antigravity;
    let all = coord.preview_deep_clean_with_deps(app, &uninstall(), &dirs, &backend, &probe);
    let groups: Vec<_> = all
        .items
        .iter()
        .filter(|i| i.kind == DeepCleanItemKind::NativeUninstaller)
        .collect();
    assert_eq!(groups.len(), 2);
    assert_ne!(groups[0].body_group, groups[1].body_group);
    let selected = groups
        .iter()
        .find(|i| Path::new(&i.target).starts_with(&system))
        .unwrap();
    let sel = DeepCleanSelection {
        selected_l1_targets: Some(vec![selected.body_group.clone().unwrap()]),
        ..uninstall()
    };
    let plan = coord.preview_deep_clean_with_deps(app, &sel, &dirs, &backend, &probe);
    assert!(plan
        .items
        .iter()
        .all(|i| !i.will_remove || i.category <= DeepCleanCategory::L2ToolState));
    let result = coord
        .execute_deep_clean_with_deps(app, &plan.plan_digest, &sel, &dirs, &backend, &probe)
        .unwrap();
    assert!(result.failed_items.is_empty(), "{:?}", result.failed_items);
    assert!(!system.exists() && user.is_dir() && cache.is_file());
    assert!(dirs.l2_state_dirs[0].join("backups/stock").is_file());
    assert!(!dirs.l2_state_dirs[1].join("backups/stock").exists());
}

#[test]
fn running_survivor_does_not_block_an_unrelated_native_uninstall() {
    struct Survivor(PathBuf);
    impl ProcessProbe for Survivor {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Ok(vec!["Antigravity.exe".into()])
        }
        fn list_active_processes(
            &self,
        ) -> Result<Vec<crate::process_guard::ActiveProcessInfo>, String> {
            Ok(vec![crate::process_guard::ActiveProcessInfo {
                name: "Antigravity.exe".into(),
                executable_path: Some(self.0.clone()),
            }])
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let mut dirs = make_host_dirs(&base);
    let coord = coordinator(&base);
    let backend = FakeBackend::default();
    let user = dirs
        .local_app_data
        .as_ref()
        .unwrap()
        .join("Programs/Antigravity");
    let system = base.join("Program Files/Antigravity");
    for root in [&user, &system] {
        seed(&root.join("Uninstall Antigravity.exe"), b"MZ");
        dirs.detected_install_roots.push(root.clone());
    }
    let probe = Survivor(user.join("Antigravity.exe"));
    let app = TargetApp::Antigravity;
    let all = coord.preview_deep_clean_with_deps(app, &uninstall(), &dirs, &backend, &probe);
    let selected = all
        .items
        .iter()
        .find(|i| Path::new(&i.target).starts_with(&system))
        .unwrap();
    let sel = DeepCleanSelection {
        selected_l1_targets: Some(vec![selected.body_group.clone().unwrap()]),
        ..uninstall()
    };
    let plan = coord.preview_deep_clean_with_deps(app, &sel, &dirs, &backend, &probe);
    assert!(plan.running_processes.is_empty());
    let blocked = coord.preview_deep_clean_with_deps(
        app,
        &sel,
        &dirs,
        &backend,
        &Survivor(system.join("Antigravity.exe")),
    );
    assert_eq!(blocked.running_processes, ["Antigravity.exe"]);
    assert_eq!(
        serde_json::to_value(&blocked).unwrap()["runningInstallRoot"],
        system.to_string_lossy().as_ref()
    );
    assert_eq!(
        serde_json::to_value(&all).unwrap()["runningInstallRoot"],
        user.to_string_lossy().as_ref()
    );
    assert!(serde_json::to_value(&plan)
        .unwrap()
        .get("runningInstallRoot")
        .is_none());
    let report = coord
        .execute_deep_clean_with_deps(app, &plan.plan_digest, &sel, &dirs, &backend, &probe)
        .unwrap();
    assert!(report.failed_items.is_empty(), "{:?}", report.failed_items);
    assert!(user.is_dir() && !system.exists());
}

#[test]
fn failed_native_uninstall_keeps_app_and_all_follow_up_data() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = make_host_dirs(tmp.path());
    let coord = coordinator(tmp.path());
    let backend = FakeBackend {
        reject_uninstaller: true,
        ..Default::default()
    };
    let probe = StaticProbe(vec![]);
    let updater = dirs
        .local_app_data
        .as_ref()
        .unwrap()
        .join("AnthropicClaude/Update.exe");
    let chat = dirs
        .home_dir
        .as_ref()
        .unwrap()
        .join(".claude/projects/turn.jsonl");
    seed(&updater, b"MZ");
    seed(&chat, b"keep");
    let sel = DeepCleanSelection {
        include_l4_user_data: true,
        confirm_l4_data_loss: true,
        ..uninstall()
    };
    let plan = coord.preview_deep_clean_with_deps(TargetApp::Claude, &sel, &dirs, &backend, &probe);
    let report = coord
        .execute_deep_clean_with_deps(
            TargetApp::Claude,
            &plan.plan_digest,
            &sel,
            &dirs,
            &backend,
            &probe,
        )
        .unwrap();
    assert_eq!(report.failed_items.len(), 1);
    assert_eq!(report.freed_bytes, 0);
    assert!(report.removed_items.is_empty() && updater.is_file() && chat.is_file());
}

#[test]
fn new_history_after_l4_preview_invalidates_confirmation() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = make_host_dirs(tmp.path());
    let coord = coordinator(tmp.path());
    let backend = FakeBackend::default();
    let probe = StaticProbe(vec![]);
    let sel = DeepCleanSelection {
        include_l4_user_data: true,
        confirm_l4_data_loss: true,
        ..selection()
    };
    let dir = dirs
        .home_dir
        .as_ref()
        .unwrap()
        .join(".gemini/antigravity/conversations");
    seed(&dir.join("first.pb"), b"first");
    let plan =
        coord.preview_deep_clean_with_deps(TargetApp::Antigravity, &sel, &dirs, &backend, &probe);
    seed(&dir.join("second.pb"), b"second");
    assert!(coord
        .execute_deep_clean_with_deps(
            TargetApp::Antigravity,
            &plan.plan_digest,
            &sel,
            &dirs,
            &backend,
            &probe
        )
        .is_err());
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
}

#[cfg(windows)]
#[test]
#[ignore = "read-only Windows host discovery; outputs counts only"]
fn windows_live_previews() {
    let tmp = tempfile::tempdir().unwrap();
    let mut coord = OperationCoordinator::new(
        SharedStateRoot::default_persistent().unwrap(),
        PathGuard::new(),
        AuditStore::open(tmp.path().join("audit.jsonl")),
        crate::default_flavor_id(),
    );
    if let Some(path) = crate::default_codex_config_path() {
        coord = coord.with_codex_config_path(path);
    }
    for app in CLIENTS {
        let dirs = coord.collect_host_dirs_for_app(app).unwrap();
        let paths = protected(&dirs, app);
        assert!(paths.iter().any(|p| p.exists()));
        for (mode, sel) in [
            ("cache", selection()),
            (
                "traces",
                DeepCleanSelection {
                    mode: DeepCleanMode::CleanTracesOnly,
                    include_l3_credentials: true,
                    ..uninstall()
                },
            ),
            ("uninstall", uninstall()),
            (
                "L4-preview-only",
                DeepCleanSelection {
                    include_l4_user_data: true,
                    ..uninstall()
                },
            ),
        ] {
            let plan = coord
                .preview_deep_clean(app, &sel, &crate::process_guard::SystemProcessProbe)
                .unwrap();
            assert!(plan.installed_detected && !plan.items.is_empty());
            if sel.include_l4_user_data {
                assert!(
                    plan.l4_confirmation_required && !plan.effective_selection.confirm_l4_data_loss
                );
            } else {
                assert_preserving(&plan, &paths);
            }
            if plan
                .items
                .iter()
                .any(|i| i.kind == DeepCleanItemKind::MsixPackage && i.will_remove)
                && !sel.include_l4_user_data
            {
                assert!(plan.blocking_reasons.is_some());
            }
            println!(
                "{app:?} {mode}: items={} selected={} running={} blockers={} L4={}",
                plan.items.len(),
                plan.remove_item_count,
                plan.running_processes.len(),
                plan.blocking_reasons.as_ref().map_or(0, Vec::len),
                plan.l4_confirmation_required
            );
        }
    }
    for rec in coord.list_managed_installations().unwrap() {
        let plan = coord
            .preview_managed_uninstall(
                &rec.install_id,
                &installer::UninstallSelection::default(),
                &[],
                &[],
            )
            .unwrap();
        assert!(!plan.effective_selection.include_l4_user_data);
        println!(
            "managed {} items={} resumed={}",
            rec.app_id,
            plan.items.len(),
            plan.resuming_interrupted_tx
        );
    }
    assert!(coord.audit_store.list().unwrap().is_empty());
}

#[cfg(windows)]
#[test]
#[ignore = "copies only executables and application archives into fresh temporary roots; no launching"]
fn windows_isolated_executable_copies() {
    for (app, variable) in [
        (TargetApp::Codex, "CCA_TEST_CODEX_EXE"),
        (TargetApp::Claude, "CCA_TEST_CLAUDE_EXE"),
        (TargetApp::Antigravity, "CCA_TEST_ANTIGRAVITY_EXE"),
    ] {
        let path =
            PathBuf::from(std::env::var_os(variable).expect("provide the installed executable"));
        let archive = path.parent().unwrap().join("resources/app.asar");
        let before = tx_engine::file_sha256_hex(&path).unwrap();
        let archive_before = tx_engine::file_sha256_hex(&archive).unwrap();
        exercise_copies(app, Some(&path));
        assert_eq!(before, tx_engine::file_sha256_hex(&path).unwrap());
        assert_eq!(
            archive_before,
            tx_engine::file_sha256_hex(&archive).unwrap()
        );
    }
}

#[test]
fn l4_cannot_remove_a_home_while_its_connection_or_thread_publication_is_unsettled() {
    for (app, base, client, marker) in [
        (
            TargetApp::Codex,
            ".codex",
            "connection-codex",
            "thread-sync.json",
        ),
        (
            TargetApp::Codex,
            ".codex",
            "connection-codex",
            "pending.json",
        ),
        (
            TargetApp::Codex,
            ".codex",
            "connection-codex",
            "library-publish.json",
        ),
        (
            TargetApp::Claude,
            ".claude",
            "connection-claude-code",
            "pending.json",
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_host_dirs(tmp.path());
        let coord = coordinator(tmp.path());
        let home = dirs.home_dir.as_ref().unwrap().join(base);
        let history = home.join("sessions/user.jsonl");
        seed(&history, b"keep\n");
        let selection_l4 = DeepCleanSelection {
            include_l4_user_data: true,
            confirm_l4_data_loss: true,
            ..selection()
        };
        let backend = FakeBackend::default();
        let probe = StaticProbe(vec![]);
        let preview =
            || coord.preview_deep_clean_with_deps(app, &selection_l4, &dirs, &backend, &probe);
        let plan = preview();
        assert!(plan
            .items
            .iter()
            .any(|row| row.will_remove && Path::new(&row.target) == home));
        assert!(
            plan.blocking_reasons.is_none(),
            "{:?}",
            plan.blocking_reasons
        );
        let (_, state) = coord.shared_state.install_dir_for(&home).unwrap();
        assert!(!state.exists());
        let file = state.join(client).join(marker);
        seed(&file, b"unsettled");
        let before = fs::read_dir(&state).unwrap().count();
        let blocked = preview();
        assert_eq!(fs::read_dir(&state).unwrap().count(), before);
        assert!(
            blocked.blocking_reasons.is_some(),
            "preview must stop for {marker}"
        );
        assert!(
            safety::lock_targets(&coord, &dirs, &plan, "check-l4").is_err(),
            "locked recheck must stop for {marker}"
        );
        assert!(coord
            .execute_deep_clean_with_deps(
                app,
                &plan.plan_digest,
                &selection_l4,
                &dirs,
                &backend,
                &probe
            )
            .is_err());
        assert_eq!(fs::read(&file).unwrap(), b"unsettled");
        assert_eq!(fs::read(&history).unwrap(), b"keep\n");
        let cache_only =
            coord.preview_deep_clean_with_deps(app, &selection(), &dirs, &backend, &probe);
        assert!(
            cache_only.blocking_reasons.is_none(),
            "an unrelated cache cleanup remains available"
        );
        fs::remove_file(&file).unwrap();
        assert!(preview().blocking_reasons.is_none());
    }
}

#[test]
fn l4_checks_only_the_selected_package_profiles_without_promoting_them_to_deletion_targets() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = make_host_dirs(tmp.path());
    let coord = coordinator(tmp.path());
    let selection = DeepCleanSelection {
        include_l4_user_data: true,
        confirm_l4_data_loss: true,
        ..uninstall()
    };
    let backend = FakeBackend::default();
    let probe = StaticProbe(vec![]);
    backend.msix.lock().unwrap().push(SystemTraceEntry {
        target: "Claude_1.2.3.0_x64__fixture".into(),
        label: "fixture".into(),
        detail: String::new(),
    });
    let base = dirs
        .local_app_data
        .as_ref()
        .unwrap()
        .join("Packages/Claude_fixture/LocalCache");
    let home = base.join("Roaming/Claude-3p");
    seed(&home.join("config.json"), b"{}");
    let preview = || {
        coord.preview_deep_clean_with_deps(TargetApp::Claude, &selection, &dirs, &backend, &probe)
    };
    let original = preview();
    assert!(original
        .items
        .iter()
        .any(|i| i.kind == DeepCleanItemKind::MsixPackage && i.will_remove));
    assert!(!original
        .items
        .iter()
        .any(|i| i.will_remove && Path::new(&i.target) == home));
    let marker = |root: &Path| {
        coord
            .shared_state
            .install_dir_for(root)
            .unwrap()
            .1
            .join("connection-claude-desktop/pending.json")
    };
    seed(&marker(&base.join("Roaming/other")), b"other");
    assert!(preview().blocking_reasons.is_none());
    seed(&marker(&home), b"recover");
    assert!(preview().blocking_reasons.is_some());
    assert!(safety::lock_targets(&coord, &dirs, &original, "msix-connection").is_err());
    assert_eq!(fs::read(marker(&home)).unwrap(), b"recover");
}

#[test]
fn l4_custom_claude_home_is_guarded_without_granting_additional_deletion_authority() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = make_host_dirs(tmp.path());
    let coord = coordinator(tmp.path());
    let data = dirs.home_dir.as_ref().unwrap().join(".claude");
    let nested = data.join("company");
    seed(&nested.join("settings.json"), b"{}");
    let plan = coord.preview_deep_clean_with_deps(
        TargetApp::Claude,
        &DeepCleanSelection {
            include_l4_user_data: true,
            confirm_l4_data_loss: true,
            ..selection()
        },
        &dirs,
        &FakeBackend::default(),
        &StaticProbe(vec![]),
    );
    let tracked = safety::profile_targets_in(&dirs, &plan.items, Some(&nested)).unwrap();
    assert!(tracked.contains(&nested));
    assert!(!plan
        .items
        .iter()
        .any(|item| item.will_remove && Path::new(&item.target) == nested));
    let outside = tmp.path().join("unrelated");
    assert!(
        !safety::profile_targets_in(&dirs, &plan.items, Some(&outside))
            .unwrap()
            .contains(&outside)
    );
    let (_, state) = coord.shared_state.install_dir_for(&nested).unwrap();
    assert!(!state.exists());
    seed(
        &state.join("connection-claude-code/pending.json"),
        b"pending",
    );
    assert!(safety::check_pending_connections(&state).is_err());
}

#[test]
fn selected_claude_msix_requires_local_app_data_before_preview_or_locking() {
    for package in ["Claude", "Anthropic.Claude"] {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let mut dirs = make_host_dirs(&base);
        let local = dirs.local_app_data.take().unwrap();
        let coord = coordinator(&base);
        let backend = FakeBackend::default();
        let probe = StaticProbe(vec![]);
        let app = TargetApp::Claude;
        let target = format!("{package}_1.2.3.0_x64__fixture");
        backend.msix.lock().unwrap().push(SystemTraceEntry {
            target: target.clone(),
            label: "fixture".into(),
            detail: String::new(),
        });
        let remove = DeepCleanSelection {
            include_l4_user_data: true,
            confirm_l4_data_loss: true,
            ..uninstall()
        };
        let preview = |dirs: &HostDirs, options: &DeepCleanSelection| {
            coord.preview_deep_clean_with_deps(app, options, dirs, &backend, &probe)
        };
        let plan = preview(&dirs, &remove);
        assert!(plan
            .items
            .iter()
            .any(|item| item.target == target && item.will_remove));
        assert!(plan.blocking_reasons.as_ref().is_some_and(|reasons| {
            reasons
                .iter()
                .any(|reason| reason.contains("商店应用的配置目录"))
        }));
        assert!(safety::lock_targets(&coord, &dirs, &plan, "missing-local").is_err());
        assert!(!dirs.shared_state_base.exists());
        let traces = preview(&dirs, &selection());
        assert!(traces.blocking_reasons.is_none());
        assert!(traces
            .items
            .iter()
            .all(|item| item.target != target || !item.will_remove));
        assert!(coord
            .execute_deep_clean_with_deps(app, &plan.plan_digest, &remove, &dirs, &backend, &probe)
            .is_err());
        assert_eq!(backend.msix.lock().unwrap()[0].target, target);
        assert!(!coord.audit_store.log_path().exists());

        dirs.local_app_data = Some(local.clone());
        let allowed = preview(&dirs, &remove);
        assert!(allowed.blocking_reasons.is_none());
        let profiles = safety::profile_targets_in(&dirs, &allowed.items, None).unwrap();
        for scope in ["Local", "Roaming"] {
            let path = local.join(format!(
                "Packages/{package}_fixture/LocalCache/{scope}/Claude-3p"
            ));
            assert!(profiles.contains(&path));
            assert!(!allowed
                .items
                .iter()
                .any(|item| Path::new(&item.target) == path));
        }
        assert!(safety::lock_targets(&coord, &dirs, &allowed, "known-local").is_ok());
        assert!(!local.join("Packages").exists());
    }
}

#[test]
fn lower_tier_cleanup_must_not_consume_a_nested_claude_config_home() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let dirs = make_host_dirs(&base);
    let owner = coordinator(&base);
    let default_home = dirs.home_dir.as_ref().unwrap().join(".claude");
    let cache = default_home.join("cache");
    let custom = cache.join("company");
    let file = custom.join("settings.json");
    seed(&file, b"user-owned");
    let backend = FakeBackend::default();
    let probe = StaticProbe(Vec::new());
    let preview = |options: &DeepCleanSelection| {
        owner.preview_deep_clean_with_deps(TargetApp::Claude, options, &dirs, &backend, &probe)
    };
    let plan = preview(&selection());
    let cache_item = plan
        .items
        .iter()
        .find(|item| item.will_remove && Path::new(&item.target) == cache)
        .unwrap();
    assert_eq!(cache_item.category, DeepCleanCategory::L3CachesAndVm);
    assert!(safety::profile_targets_in(&dirs, &plan.items, Some(&custom)).is_err());
    assert!(safety::profile_targets_in(&dirs, &plan.items, Some(&cache)).is_err());
    let assert_protected = |plan: &DeepCleanPlan, configured: &Path| {
        let preview = safety::preview_profiles_in(&dirs, &plan.items, Some(configured));
        assert!(preview
            .unwrap_err()
            .message
            .contains("Claude Code 配置目录"));
        let locked = safety::lock_targets_in(&owner, &dirs, plan, "overlap", Some(configured));
        assert!(locked
            .err()
            .unwrap()
            .message
            .contains("Claude Code 配置目录"));
    };
    assert_protected(&plan, &custom);
    assert_protected(&plan, &cache);
    for safe in [&default_home, &default_home.join("cache-sibling")] {
        assert!(safety::profile_targets_in(&dirs, &plan.items, Some(safe))
            .unwrap()
            .is_empty());
        safety::preview_profiles_in(&dirs, &plan.items, Some(safe)).unwrap();
        assert!(
            safety::lock_targets_in(&owner, &dirs, &plan, "ordinary-cache", Some(safe))
                .unwrap()
                .is_empty()
        );
    }
    for category in [
        DeepCleanCategory::L1AppBody,
        DeepCleanCategory::L2ToolState,
        DeepCleanCategory::L3SessionAndTraces,
    ] {
        let mut item = cache_item.clone();
        item.category = category;
        let mut lower = plan.clone();
        lower.items = vec![item.clone()];
        assert_protected(&lower, &custom);
        assert!(
            safety::profile_targets_in(&dirs, std::slice::from_ref(&item), Some(&custom)).is_err()
        );
        item.will_remove = false;
        assert!(safety::profile_targets_in(&dirs, &[item], Some(&custom))
            .unwrap()
            .is_empty());
    }
    let mut native = cache_item.clone();
    native.category = DeepCleanCategory::L1AppBody;
    native.kind = DeepCleanItemKind::NativeUninstaller;
    native.target = cache.join("Update.exe").display().to_string();
    let mut vendor = plan.clone();
    vendor.items = vec![native.clone()];
    assert_protected(&vendor, &custom);
    assert!(safety::profile_targets_in(&dirs, &[native], Some(&custom)).is_err());
    let mut package = cache_item.clone();
    package.category = DeepCleanCategory::L1AppBody;
    package.kind = DeepCleanItemKind::MsixPackage;
    package.target = "Claude_1.2.3.0_x64__fixture".into();
    vendor.items = vec![package];
    let nested = dirs
        .local_app_data
        .as_ref()
        .unwrap()
        .join("Packages/Claude_fixture/LocalCache/company");
    assert_protected(&vendor, &nested);
    assert!(!dirs.shared_state_base.exists());
    let explicit = preview(&DeepCleanSelection {
        include_l4_user_data: true,
        confirm_l4_data_loss: true,
        ..selection()
    });
    assert!(!explicit
        .items
        .iter()
        .any(|item| Path::new(&item.target) == custom));
    safety::preview_profiles_in(&dirs, &explicit.items, Some(&custom)).unwrap();
    let (id, state) = owner.shared_state.install_dir_for(&custom).unwrap();
    let locks =
        safety::lock_targets_in(&owner, &dirs, &explicit, "explicit-l4", Some(&custom)).unwrap();
    assert!(locks.iter().any(|guard| guard.root_id() == id));
    drop(locks);
    let pending = state.join("connection-claude-code/pending.json");
    seed(&pending, b"retain");
    assert!(safety::preview_profiles_in(&dirs, &explicit.items, Some(&custom)).is_err());
    assert!(
        safety::lock_targets_in(&owner, &dirs, &explicit, "pending-l4", Some(&custom)).is_err()
    );
    assert_eq!(fs::read(pending).unwrap(), b"retain");
    assert_eq!(fs::read(&file).unwrap(), b"user-owned");
}
