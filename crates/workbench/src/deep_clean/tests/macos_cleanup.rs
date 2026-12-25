use super::*;

// Keep /var and /tmp aliases outside the test root. Symlinks inside the
// fixture still reach the same checks as real application paths.
fn cleanup_fixture() -> tempfile::TempDir {
    #[cfg(target_os = "macos")]
    let root = std::env::temp_dir().canonicalize().unwrap();
    #[cfg(not(target_os = "macos"))]
    let root = std::env::temp_dir();
    tempfile::tempdir_in(root).unwrap()
}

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
    let temp = cleanup_fixture();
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
    let temp = cleanup_fixture();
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
    let temp = cleanup_fixture();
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
    let temp = cleanup_fixture();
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
    let temp = cleanup_fixture();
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

// Match the macOS presets against actual filesystem candidates, not just UI flags.
#[test]
fn macos_preview_binds_each_level_to_the_reviewed_app_and_copy() {
    use DeepCleanCategory::*;
    for (app, name, id) in [
        (TargetApp::Codex, "Codex", "com.openai.codex"),
        (
            TargetApp::Claude,
            "Claude",
            "com.anthropic.claudefordesktop",
        ),
        (
            TargetApp::Antigravity,
            "Antigravity",
            "com.google.antigravity",
        ),
    ] {
        let temp = cleanup_fixture();
        let (mut dirs, coord) = host(temp.path());
        let copies = [0, 1].map(|i| bundle(&dirs.applications_dirs[i], name, id));
        for root in &copies {
            let (_, state) = coord.shared_state.install_dir_for(root).unwrap();
            seed(&state.join("backups/original"));
            dirs.l2_state_dirs.push(state);
            dirs.detected_install_roots.push(root.clone());
        }
        let library = dirs.macos_library.as_ref().unwrap();
        let home = dirs.home_dir.as_ref().unwrap();
        let profile = library.join("Application Support").join(name);
        let fixtures = [
            profile.join("personal/data"),
            library.join("Preferences").join(format!("{id}.plist")),
            library.join("Caches").join(id).join("data"),
            library.join("Application Support/Antigravity IDE/User/History/user"),
            home.join(".local/bin").join(name.to_lowercase()),
            home.join(".gemini/antigravity-cli/conversations/chat"),
        ];
        for file in &fixtures {
            seed(file);
        }
        let backend = FakeBackend::default();
        let probe = StaticProbe(vec![]);
        let preview = |s: &DeepCleanSelection| {
            build_deep_clean_plan_internal(app, s, &dirs, &backend, &probe).plan
        };
        let mut s = DeepCleanSelection {
            mode: DeepCleanMode::CleanTracesOnly,
            include_l1_app_body: false,
            include_l3_caches_and_vm: true,
            ..selection()
        };
        for tier in [L3CachesAndVm, L3SessionAndTraces, L4UserData] {
            s.include_l3_caches_and_vm = tier == L3CachesAndVm;
            s.include_l3_session_and_traces = tier == L3SessionAndTraces;
            s.include_l4_user_data = tier == L4UserData;
            let plan = preview(&s);
            assert!(
                plan.blocking_reasons.is_none(),
                "{name} {tier:?}: {:?}",
                plan.blocking_reasons
            );
            assert!(plan.remove_item_count > 0, "{name} {tier:?}");
            assert_eq!(plan.l4_confirmation_required, tier == L4UserData);
            assert!(!plan.effective_selection.confirm_l4_data_loss);
            for item in &plan.items {
                assert_ne!(item.kind, DeepCleanItemKind::Credential);
                if item.will_remove {
                    assert_eq!(item.category, tier);
                    assert!(fixtures[3..].iter().all(|p| !p.starts_with(&item.target)));
                }
            }
            if tier == L4UserData {
                assert!(coord
                    .execute_deep_clean_with_deps(
                        app,
                        &plan.plan_digest,
                        &s,
                        &dirs,
                        &backend,
                        &probe
                    )
                    .is_err());
            }
        }
        s.include_l3_credentials = true;
        assert!(preview(&s).blocking_reasons.is_some());
        s = selection();
        s.include_l2_tool_state = true;
        let groups = macos::bundles(app, &dirs);
        assert_eq!(groups.len(), 2);
        let mut prior: Option<String> = None;
        for (idx, group) in groups.iter().enumerate() {
            s.selected_l1_targets = Some(vec![group.group.clone()]);
            let plan = preview(&s);
            assert!(
                plan.blocking_reasons.is_none(),
                "{:?}",
                plan.blocking_reasons
            );
            assert_eq!(plan.remove_item_count, 2);
            for target in [&copies[idx], &dirs.l2_state_dirs[idx].join("backups")] {
                assert!(plan
                    .items
                    .iter()
                    .any(|item| item.will_remove && Path::new(&item.target) == target));
            }
            if let Some(old) = prior.as_ref() {
                assert_ne!(&plan.plan_digest, old);
                assert!(coord
                    .execute_deep_clean_with_deps(app, old, &s, &dirs, &backend, &probe)
                    .is_err());
            }
            prior = Some(plan.plan_digest);
            let mut shared = s.clone();
            shared.include_l4_user_data = true;
            assert!(preview(&shared).blocking_reasons.is_some());
        }
        for path in &fixtures {
            assert_eq!(fs::read(path).unwrap(), b"preserve me");
        }
        assert!(copies
            .iter()
            .all(|root| root.join("Contents/Info.plist").is_file()));
        assert!(dirs
            .l2_state_dirs
            .iter()
            .all(|state| state.join("backups/original").is_file()));
    }
}

// After preview, an editor may append to history without invalidating a cache-only plan.
// Keep the other app profiles present so a broad deletion cannot pass unnoticed.
#[test]
fn macos_cache_cleanup_preserves_all_client_histories_and_late_appends() {
    exercise_cache_cleanup(false);
}

// Exercise the same cleanup with the standalone history guard alive across the
// operation. The second DB is checkpointed, the first has a pending WAL writer.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "Requires Node 24 with node:sqlite"]
fn macos_cache_cleanup_with_history_guard() {
    exercise_cache_cleanup(true);
}

#[cfg(target_os = "macos")]
fn start_history_guard(home: &Path) -> impl FnOnce() {
    use std::{
        io::{BufRead, BufReader, Write},
        process::{Command, Stdio},
    };
    let codex = home.join(".codex");
    let db = codex.join("sqlite/state_5.sqlite");
    fs::create_dir_all(db.parent().unwrap()).unwrap();
    let mut secondary = open_sample_database(&db);
    verify_sample_database(&db, &mut secondary);

    let mut child = Command::new("node")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", home)
        .env("CODEX_HOME", &codex)
        .env("TMPDIR", home)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "../../scripts/check-uninstall-history.mjs",
            "--codex-sqlite",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut next = move || lines.next().expect("incomplete history report").unwrap();
    let report = |line: String| serde_json::from_str::<serde_json::Value>(&line).unwrap();
    let before = report(next());
    assert_eq!(before["app"], "codex-sqlite");
    assert_eq!(before["databases"], 2);
    assert_eq!(before["threads"], 3);
    assert_eq!(before["archived"], 1);
    for app in ["codex", "claude", "antigravity"] {
        assert_eq!(report(next())["app"], app);
    }
    assert!(next().starts_with("Baseline ready."));
    move || {
        writeln!(child.stdin.take().unwrap()).unwrap();
        let mut appended = 0;
        for app in ["codex", "claude", "antigravity"] {
            let files = report(next());
            assert_eq!(files["app"], app);
            appended += files["appended"].as_u64().unwrap();
        }
        assert_eq!(appended, 1);
        let after = report(next());
        assert!(child.wait().unwrap().success());
        assert_eq!(
            after,
            serde_json::json!({
                "app": "codex-sqlite", "databases": 2, "threads": 4, "archived": 2,
                "errors": 0, "missing": 0, "changed": 0, "added": 1,
            })
        );
    }
}

fn exercise_cache_cleanup(_with_guard: bool) {
    use std::io::Write;
    let clients = [
        (
            TargetApp::Codex,
            "com.openai.codex",
            ".codex/sessions/active.jsonl",
        ),
        (
            TargetApp::Claude,
            "com.anthropic.claudefordesktop",
            ".claude/projects/example/session.jsonl",
        ),
        (
            TargetApp::Antigravity,
            "com.google.antigravity",
            ".gemini/antigravity/conversations/active.pb",
        ),
    ];
    for (app, cache_id, active) in clients {
        let temp = cleanup_fixture();
        let (dirs, coord) = host(temp.path());
        let home = dirs.home_dir.as_ref().unwrap();
        let caches = home.join("Library/Caches");
        let backend = FakeBackend::default();
        let probe = StaticProbe(vec![]);
        let sel = DeepCleanSelection {
            mode: DeepCleanMode::CleanTracesOnly,
            include_l1_app_body: false,
            include_l3_caches_and_vm: true,
            ..selection()
        };
        let mut expected = Vec::new();
        for rel in [
            ".codex/sessions/active.jsonl",
            ".codex/archived_sessions/archive.jsonl",
            ".codex/session_index.jsonl",
            ".codex/auth.json",
            ".claude/projects/example/session.jsonl",
            ".claude/file-history/example/file",
            "Library/Application Support/Claude/claude-code-sessions/example/log",
            "Library/Application Support/Claude-3p/claude-code-sessions/example/log",
            "Library/Application Support/Claude/local-agent-mode-sessions/example/log",
            "Library/Application Support/Claude-3p/local-agent-mode-sessions/example/log",
            "Library/Application Support/Claude/vm_bundles/vm/root.img",
            "Library/Application Support/Claude-3p/claude-code-vm/vm/disk.img",
            ".gemini/antigravity/conversations/active.pb",
            ".gemini/antigravity/brain/example/task.md",
            ".gemini/antigravity/knowledge/example/note.md",
            "Library/Application Support/Antigravity IDE/User/History/entry/history",
            "projects/unrelated/code",
        ] {
            let path = home.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let bytes = format!("original {rel}\n").into_bytes();
            fs::write(&path, &bytes).unwrap();
            expected.push((path, bytes));
        }
        for (_, id, _) in clients {
            seed(&caches.join(id).join("cache"));
        }
        #[cfg(target_os = "macos")]
        let db = home.join(".codex/state_5.sqlite");
        #[cfg(target_os = "macos")]
        let mut writer = open_sample_database(&db);
        #[cfg(target_os = "macos")]
        let finish_guard = _with_guard.then(|| start_history_guard(home));
        let plan = coord.preview_deep_clean_with_deps(app, &sel, &dirs, &backend, &probe);
        let added = b"late append\n";
        fs::OpenOptions::new()
            .append(true)
            .open(home.join(active))
            .unwrap()
            .write_all(added)
            .unwrap();
        let report = coord
            .execute_deep_clean_with_deps(app, &plan.plan_digest, &sel, &dirs, &backend, &probe)
            .unwrap();
        assert!(report.failed_items.is_empty());
        for (_, id, _) in clients {
            let p = caches.join(id).join("cache");
            if id == cache_id {
                assert!(!p.exists());
            } else {
                assert_eq!(fs::read(p).unwrap(), b"preserve me");
            }
        }
        for (p, mut bytes) in expected {
            if p == home.join(active) {
                bytes.extend_from_slice(added);
            }
            assert_eq!(fs::read(&p).unwrap(), bytes, "{p:?}");
        }
        #[cfg(target_os = "macos")]
        verify_sample_database(&db, &mut writer);
        #[cfg(target_os = "macos")]
        if let Some(finish) = finish_guard {
            finish();
        }
    }
}

#[cfg(target_os = "macos")]
fn open_sample_database(db: &Path) -> std::process::Child {
    use std::{
        io::{BufRead, BufReader, Write},
        process::{Command, Stdio},
    };
    let mut child = Command::new("/usr/bin/sqlite3")
        .args(["-batch", "-bail", "-init", "/dev/null"])
        .arg(db)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // Keep the second row uncommitted until the cleanup and the first read have finished.
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(
            b"PRAGMA journal_mode=WAL;
CREATE TABLE threads(id TEXT PRIMARY KEY, title TEXT, rollout_path TEXT, archived INTEGER);
INSERT INTO threads VALUES('1','original','sessions/active.jsonl',0);
BEGIN IMMEDIATE;
INSERT INTO threads VALUES('2','late','archived_sessions/archive.jsonl',1);
.print ready
",
        )
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    assert_eq!(lines.next().unwrap().unwrap(), "wal");
    assert_eq!(lines.next().unwrap().unwrap(), "ready");
    assert!(db.with_extension("sqlite-wal").is_file());
    child
}

#[cfg(target_os = "macos")]
fn verify_sample_database(db: &Path, writer: &mut std::process::Child) {
    use std::{io::Write, process::Command};
    let read = || {
        let output = Command::new("/usr/bin/sqlite3")
            .args(["-batch", "-bail", "-readonly", "-init", "/dev/null"])
            .arg(db)
            .arg("PRAGMA integrity_check; SELECT id,title FROM threads ORDER BY id;")
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(read(), "ok\n1|original\n");
    writeln!(writer.stdin.take().unwrap(), "COMMIT;").unwrap();
    assert!(writer.wait().unwrap().success());
    assert_eq!(read(), "ok\n1|original\n2|late\n");
}

#[test]
fn macos_confirmed_l4_is_scoped_to_one_disposable_profile() {
    let profiles = [
        (
            TargetApp::Codex,
            "Library/Application Support/Codex/personal/data",
        ),
        (
            TargetApp::Claude,
            "Library/Application Support/Claude/personal/data",
        ),
        (
            TargetApp::Antigravity,
            "Library/Application Support/Antigravity/personal/data",
        ),
    ];
    let separate = [
        ".codex/sessions/test.jsonl",
        ".claude/projects/example/test.jsonl",
        ".gemini/antigravity/conversations/example.pb",
        "Library/Application Support/Antigravity IDE/User/History/entry",
    ];
    for (app, target) in profiles {
        let temp = cleanup_fixture();
        let (dirs, coord) = host(temp.path());
        let home = dirs.home_dir.as_ref().unwrap();
        let other = temp.path().join("other");
        for rel in separate {
            seed(&home.join(rel));
        }
        for (_, rel) in profiles {
            seed(&home.join(rel));
            seed(&other.join(rel));
        }
        let backend = FakeBackend::default();
        let probe = StaticProbe(vec![]);
        let mut sel = DeepCleanSelection {
            mode: DeepCleanMode::CleanTracesOnly,
            include_l1_app_body: false,
            include_l4_user_data: true,
            ..selection()
        };
        let preview = |s: &DeepCleanSelection| {
            coord.preview_deep_clean_with_deps(app, s, &dirs, &backend, &probe)
        };
        let plan = preview(&sel);
        assert!(plan.remove_item_count > 0 && plan.l4_confirmation_required);
        assert!(coord
            .execute_deep_clean_with_deps(app, &plan.plan_digest, &sel, &dirs, &backend, &probe)
            .is_err());
        assert!(home.join(target).exists());
        sel.confirm_l4_data_loss = true;
        let plan = preview(&sel);
        let report = coord
            .execute_deep_clean_with_deps(app, &plan.plan_digest, &sel, &dirs, &backend, &probe)
            .unwrap();
        assert!(report.failed_items.is_empty());
        assert!(!home.join(target).exists());
        for rel in separate {
            assert_eq!(fs::read(home.join(rel)).unwrap(), b"preserve me");
        }
        for (_, rel) in profiles {
            assert_eq!(fs::read(other.join(rel)).unwrap(), b"preserve me");
            if rel != target {
                assert_eq!(fs::read(home.join(rel)).unwrap(), b"preserve me");
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn macos_codex_cleanup_preserves_linked_archives_and_live_sessions() {
    for l4 in [false, true] {
        let temp = cleanup_fixture();
        let (dirs, coord) = host(temp.path());
        let home = dirs.home_dir.as_ref().unwrap();
        let target = home.join(if l4 {
            "Library/Application Support/Codex/personal/data"
        } else {
            "Library/Caches/com.openai.codex/cache"
        });
        let active = home.join(".codex/sessions/active.jsonl");
        let auth = home.join(".codex/auth.json");
        let outside = temp.path().join("other/archive");
        let old = outside.join("old.jsonl");
        for path in [&target, &active, &auth, &old] {
            seed(path);
        }
        let link = home.join(".codex/archived_sessions");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let backend = FakeBackend::default();
        let probe = StaticProbe(vec![]);
        let sel = DeepCleanSelection {
            mode: DeepCleanMode::CleanTracesOnly,
            include_l1_app_body: false,
            include_l3_caches_and_vm: !l4,
            include_l4_user_data: l4,
            confirm_l4_data_loss: l4,
            ..selection()
        };
        let app = TargetApp::Codex;
        let plan = coord.preview_deep_clean_with_deps(app, &sel, &dirs, &backend, &probe);
        let late = outside.join("late.jsonl");
        seed(&late);
        let report = coord
            .execute_deep_clean_with_deps(app, &plan.plan_digest, &sel, &dirs, &backend, &probe)
            .unwrap();
        assert!(report.failed_items.is_empty());
        assert!(!target.exists());
        assert_eq!(fs::read_link(link).unwrap(), outside);
        for path in [&active, &auth, &old, &late] {
            assert_eq!(fs::read(path).unwrap(), b"preserve me");
        }
    }
}
