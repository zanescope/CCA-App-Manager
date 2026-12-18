use super::*;

fn host(root: &Path) -> (HostDirs, OperationCoordinator) {
    let mut dirs = make_host_dirs(root);
    let home = dirs.home_dir.as_ref().unwrap();
    dirs.macos_library = Some(home.join("Library"));
    dirs.applications_dirs = vec![root.join("Applications"), home.join("Applications")];
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(root.join("state")),
        PathGuard::empty(),
        AuditStore::open(root.join("audit.jsonl")),
        crate::default_flavor_id(),
    );
    (dirs, coord)
}

fn seed(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, b"preserve me").unwrap();
}

fn bundle(dir: &Path, name: &str, id: &str) -> PathBuf {
    let root = dir.join(format!("{name}.app"));
    seed(&root.join("Contents/MacOS").join(name));
    fs::create_dir_all(root.join("Contents/Resources")).unwrap();
    asar_core::fixture::AsarFixtureBuilder::new()
        .with_package_version(name, "1.0")
        .write_to_disk(&root.join("Contents/Resources/app.asar"))
        .unwrap();
    fs::write(root.join("Contents/Info.plist"), format!(
        r#"<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>{id}</string><key>CFBundleExecutable</key><string>{name}</string></dict></plist>"#
    )).unwrap();
    root
}

fn selection() -> DeepCleanSelection {
    DeepCleanSelection {
        mode: DeepCleanMode::UninstallAndClean,
        include_l1_app_body: true,
        selected_l1_targets: Some(Vec::new()),
        include_l2_tool_state: false,
        include_l3_caches_and_vm: false,
        include_l3_session_and_traces: false,
        include_l3_registry_and_shortcuts: false,
        include_l3_credentials: false,
        include_l4_user_data: false,
        confirm_l4_data_loss: false,
    }
}

#[test]
fn macos_requires_per_copy_approval_and_moves_only_the_selected_bundle_to_trash() {
    let temp = tempfile::tempdir().unwrap();
    let (mut dirs, coord) = host(temp.path());
    let sys = &dirs.applications_dirs[0];
    let user = &dirs.applications_dirs[1];
    let legacy = bundle(sys, "Codex", "com.openai.codex");
    let classic = bundle(sys, "ChatGPT", "com.openai.chat");
    let latest = bundle(user, "ChatGPT", "com.openai.codex");
    let unrelated = bundle(user, "Codex", "com.example.other");
    let mut states = Vec::new();
    for root in [&legacy, &latest] {
        let (_, state) = coord.shared_state.install_dir_for(root).unwrap();
        seed(&state.join("backups/original"));
        dirs.l2_state_dirs.push(state.clone());
        dirs.detected_install_roots.push(root.clone());
        states.push(state);
    }
    let backend = FakeBackend {
        trash: Some(temp.path().join("Trash")),
        ..Default::default()
    };
    let app = TargetApp::Codex;
    let probe = StaticProbe(vec![]);
    let preview = |s: &DeepCleanSelection| {
        build_deep_clean_plan_internal(app, s, &dirs, &backend, &probe).plan
    };
    let mut s = selection();
    for invalid in [None, Some(vec!["official".into()]), Some(vec![])] {
        s.selected_l1_targets = invalid;
        let plan = preview(&s);
        assert!(plan.blocking_reasons.is_some());
        assert_eq!(plan.remove_item_count, 0);
        assert!(coord
            .execute_deep_clean_with_deps(app, &plan.plan_digest, &s, &dirs, &backend, &probe)
            .is_err());
    }
    let plan = preview(&s);
    let bodies: Vec<_> = plan
        .items
        .iter()
        .filter(|i| i.category == DeepCleanCategory::L1AppBody)
        .collect();
    assert_eq!(bodies.len(), 2);
    assert_ne!(bodies[0].body_group, bodies[1].body_group);
    let current = bodies
        .iter()
        .find(|i| Path::new(&i.target) == latest)
        .unwrap();
    s.selected_l1_targets = Some(vec![current.body_group.clone().unwrap()]);
    s.include_l3_caches_and_vm = true;
    assert!(preview(&s).blocking_reasons.is_some());
    s.include_l3_caches_and_vm = false;
    s.include_l2_tool_state = true;
    let with_backups = preview(&s);
    assert!(with_backups
        .items
        .iter()
        .any(|i| i.will_remove && Path::new(&i.target) == states[1].join("backups")));
    assert!(!with_backups
        .items
        .iter()
        .any(|i| i.will_remove && Path::new(&i.target).starts_with(&states[0])));
    s.include_l2_tool_state = false;
    let plan = preview(&s);
    assert_eq!(plan.remove_item_count, 1);
    assert_eq!(plan.total_remove_bytes, 0);
    let report = coord
        .execute_deep_clean_with_deps(app, &plan.plan_digest, &s, &dirs, &backend, &probe)
        .unwrap();
    assert_eq!(report.freed_bytes, 0);
    assert_eq!(report.removed_items, vec![latest.display().to_string()]);
    assert!(!latest.exists());
    assert!(temp
        .path()
        .join("Trash/ChatGPT.app/Contents/Resources/app.asar")
        .is_file());
    assert!(legacy.is_dir() && classic.is_dir() && unrelated.is_dir());
    assert!(states.iter().all(|s| s.join("backups/original").is_file()));
}

#[test]
fn macos_excludes_ide_windows_cli_and_keychain_and_keeps_cowork_disks() {
    let temp = tempfile::tempdir().unwrap();
    let (dirs, coord) = host(temp.path());
    let root = &dirs.applications_dirs[0];
    bundle(root, "Antigravity", "com.google.antigravity.ide");
    bundle(root, "Claude", "com.anthropic.claudefordesktop");
    let support = dirs
        .macos_library
        .as_ref()
        .unwrap()
        .join("Application Support");
    let cache = support.join("Claude/Cache/data");
    let second = support.join("Claude-3p/Cache/data");
    let preserved = [
        support.join("Claude/vm_bundles/user"),
        support.join("Claude-3p/claude-code-vm/user"),
        support.join("Claude-3p/claude-code-sessions/log"),
        support.join("Antigravity IDE/Cache/log"),
        dirs.home_dir.as_ref().unwrap().join(".local/bin/claude"),
        dirs.local_app_data
            .as_ref()
            .unwrap()
            .join("AnthropicClaude/Update.exe"),
    ];
    for path in preserved.iter().chain([&cache, &second]) {
        seed(path);
    }
    let backend = FakeBackend::default();
    backend.creds.lock().unwrap().push(SystemTraceEntry {
        label: "login".into(),
        detail: "test".into(),
        target: "Claude Safe Storage".into(),
    });
    let probe = StaticProbe(vec![]);
    let ag = discover_filesystem_candidates(TargetApp::Antigravity, &dirs);
    assert!(ag.is_empty());
    let app = TargetApp::Claude;
    let mut s = DeepCleanSelection {
        mode: DeepCleanMode::CleanTracesOnly,
        include_l1_app_body: false,
        include_l3_credentials: true,
        include_l3_caches_and_vm: true,
        ..selection()
    };
    let plan = build_deep_clean_plan_internal(app, &s, &dirs, &backend, &probe).plan;
    assert!(plan.blocking_reasons.is_some());
    assert!(plan
        .items
        .iter()
        .all(|i| i.kind != DeepCleanItemKind::Credential));
    assert_eq!(
        plan.items
            .iter()
            .filter(|i| i.category == DeepCleanCategory::L1AppBody)
            .count(),
        1
    );
    assert!(coord
        .execute_deep_clean_with_deps(app, &plan.plan_digest, &s, &dirs, &backend, &probe)
        .is_err());
    assert!(cache.is_file());
    s.include_l3_credentials = false;
    let plan = build_deep_clean_plan_internal(app, &s, &dirs, &backend, &probe).plan;
    coord
        .execute_deep_clean_with_deps(app, &plan.plan_digest, &s, &dirs, &backend, &probe)
        .unwrap();
    assert!(!cache.exists() && !second.exists());
    assert!(preserved.iter().all(|p| p.is_file()));
    assert_eq!(backend.creds.lock().unwrap().len(), 1);
}

#[test]
fn macos_cancel_or_same_size_replacement_stops_cleanup_without_recursive_fallback() {
    let temp = tempfile::tempdir().unwrap();
    let (dirs, coord) = host(temp.path());
    let root = &dirs.applications_dirs[0];
    let app = TargetApp::Antigravity;
    let path = bundle(root, "Antigravity", "com.google.antigravity");
    let cache = dirs
        .macos_library
        .as_ref()
        .unwrap()
        .join("Caches/com.google.antigravity/file");
    seed(&cache);
    let probe = StaticProbe(vec![]);
    let backend = FakeBackend::default();
    let mut s = selection();
    s.include_l3_caches_and_vm = true;
    s.selected_l1_targets = Some(vec![macos::bundles(app, &dirs).pop().unwrap().group]);
    let plan = build_deep_clean_plan_internal(app, &s, &dirs, &backend, &probe).plan;
    let report = coord
        .execute_deep_clean_with_deps(app, &plan.plan_digest, &s, &dirs, &backend, &probe)
        .unwrap();
    assert_eq!(report.failed_items.len(), 1);
    assert!(report.removed_items.is_empty() && cache.is_file() && path.is_dir());
    let original = plan
        .items
        .iter()
        .find(|i| i.category == DeepCleanCategory::L1AppBody)
        .unwrap();
    let plist = path.join("Contents/Info.plist");
    let text = fs::read_to_string(&plist).unwrap();
    fs::write(
        &plist,
        text.replace("com.google.antigravity", "com.google.antigravitx"),
    )
    .unwrap();
    let backend = FakeBackend {
        trash: Some(temp.path().join("Trash")),
        ..Default::default()
    };
    assert!(macos::move_to_trash(app, &dirs, original, &backend).is_err());
    assert!(coord
        .execute_deep_clean_with_deps(app, &plan.plan_digest, &s, &dirs, &backend, &probe)
        .is_err());
    assert!(path.is_dir() && cache.is_file());
}

#[test]
fn macos_rechecks_identity_after_target_lock_before_trash() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct ReplaceAtFinalProbe {
        count: AtomicUsize,
        plist: PathBuf,
    }
    impl ProcessProbe for ReplaceAtFinalProbe {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            if self.count.fetch_add(1, Ordering::SeqCst) == 2 {
                let text = fs::read_to_string(&self.plist).unwrap();
                // Same bundle ID, path and length, but the reviewed plist changed.
                fs::write(&self.plist, text.replace("1.0", "1.1")).unwrap();
            }
            Ok(Vec::new())
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let (dirs, coord) = host(temp.path());
    let app = TargetApp::Claude;
    let path = bundle(
        &dirs.applications_dirs[0],
        "Claude",
        "com.anthropic.claudefordesktop",
    );
    let backend = FakeBackend {
        trash: Some(temp.path().join("Trash")),
        ..Default::default()
    };
    let mut s = selection();
    s.selected_l1_targets = Some(vec![macos::bundles(app, &dirs).pop().unwrap().group]);
    let plan = build_deep_clean_plan_internal(app, &s, &dirs, &backend, &StaticProbe(vec![])).plan;
    let probe = ReplaceAtFinalProbe {
        count: AtomicUsize::new(0),
        plist: path.join("Contents/Info.plist"),
    };
    let report = coord
        .execute_deep_clean_with_deps(app, &plan.plan_digest, &s, &dirs, &backend, &probe)
        .unwrap();
    assert_eq!(report.failed_items.len(), 1);
    assert!(report.removed_items.is_empty() && path.is_dir());
}

#[cfg(unix)]
#[test]
fn macos_excludes_symlinked_install_and_linked_archive_even_with_a_real_secondary() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let (dirs, _) = host(temp.path());
    let bundle = bundle(
        &dirs.applications_dirs[0],
        "Claude",
        "com.anthropic.claudefordesktop",
    );
    let user = &dirs.applications_dirs[1];
    fs::create_dir_all(user).unwrap();
    symlink(&bundle, user.join("Claude.app")).unwrap();
    assert_eq!(macos::bundles(TargetApp::Claude, &dirs).len(), 1);
    let resources = bundle.join("Contents/Resources");
    symlink(resources.join("app.asar"), resources.join("ion-dist.asar")).unwrap();
    assert!(macos::bundles(TargetApp::Claude, &dirs).is_empty());
}
