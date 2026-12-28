//! Resolve a saved installation type against fresh native discovery. Never accept paths from UI.
use super::*;
use crate::coordinator::OperationCoordinator;

pub(super) fn preference(
    coordinator: &OperationCoordinator,
    app: &str,
    requested: Option<(&str, &str)>,
) -> Option<String> {
    requested
        .filter(|(key, _)| *key == app)
        .map(|(_, track)| track.to_string())
        .or_else(|| crate::claude_protocol::read_client_track(&coordinator.shared_state, app))
}

pub(super) struct PortableCopy<'a> {
    pub target: &'a InstallTargetFiles,
    pub key: String,
    pub track: String,
}

/// Keep the newest registration for a physical root, including its exact
/// executable binding. An automatically detected duplicate cannot replace it.
pub(super) fn codex_copies<'a>(
    registered: &'a [InstallTargetFiles],
    detected: Option<&'a InstallTargetFiles>,
) -> Vec<PortableCopy<'a>> {
    let mut seen = HashSet::new();
    registered
        .iter()
        .rev()
        .chain(detected)
        .filter_map(|target| {
            let key = normalized_scan_path_key(&target.install_root);
            seen.insert(key.clone()).then(|| PortableCopy {
                target,
                track: format!("portable-{}", tx_engine::sha256_hex(key.as_bytes())),
                key,
            })
        })
        .collect()
}

pub(super) fn identify_codex_copies(
    options: &mut Vec<ClaudeInstallOption>,
    mut copies: Vec<PortableCopy<'_>>,
    preferred: Option<&str>,
) {
    // A previously addressed copy keeps its private key after a sibling is
    // removed. A legacy single-copy installation keeps its old "portable" key.
    if copies.is_empty()
        || (copies.len() == 1 && !preferred.is_some_and(|track| track.starts_with("portable-")))
    {
        return;
    }
    let Some(index) = options.iter().position(|o| o.install_kind == "portable") else {
        return;
    };
    let chosen = options.remove(index);
    let active_key = normalized_scan_path_key(Path::new(&chosen.install_root));
    copies.sort_by(|a, b| a.key.cmp(&b.key));
    let multiple = copies.len() > 1;
    for (index, copy) in copies.into_iter().enumerate() {
        let label = if multiple {
            format!("便携版 {}", index + 1)
        } else {
            "便携版".into()
        };
        let target = copy.target;
        let app_version = if copy.key == active_key {
            chosen.app_version.clone()
        } else {
            detect_local_app_version(target.primary_asar.to_str(), target.install_root.to_str())
        };
        options.push(ClaudeInstallOption {
            track: copy.track,
            label,
            install_kind: "portable".into(),
            install_root: target.install_root.display().to_string(),
            exe_path: target.exe_path.as_ref().map(|p| p.display().to_string()),
            app_version,
            active: chosen.active && copy.key == active_key,
        });
    }
}

pub(super) fn select_codex(
    active: &mut CodexInstallation,
    msix: Option<&Path>,
    system_version: Option<&str>,
    preferred: Option<&str>,
    recovering: bool,
) -> Vec<ClaudeInstallOption> {
    let mut options = Vec::new();
    let portable = active.install_kind == "portable";
    let payload = msix.and_then(|root| resolve_codex_payload_root(root).ok());
    if let (Some(root), Some(payload)) = (msix, payload.as_ref()) {
        let exe = resolve_codex_main_exe(root, payload);
        options.push(ClaudeInstallOption {
            track: "system".into(),
            label: "系统版".into(),
            install_kind: "msix-store".into(),
            install_root: root.display().to_string(),
            exe_path: exe.map(|p| p.display().to_string()),
            app_version: system_version.map(str::to_owned),
            active: !portable || (!recovering && preferred == Some("system")),
        });
    }
    let system = options.first().filter(|o| o.active).cloned();
    if portable {
        if let Some(root) = &active.install_root {
            options.push(ClaudeInstallOption {
                track: "portable".into(),
                label: "便携版".into(),
                install_kind: "portable".into(),
                install_root: root.clone(),
                exe_path: active.exe_path.clone(),
                app_version: detect_local_app_version(active.asar_path.as_deref(), Some(root)),
                active: system.is_none(),
            });
        }
    }
    if let (Some(selected), Some(payload)) = (system, payload) {
        active.detected = true;
        active.install_kind = selected.install_kind;
        active.install_root = Some(selected.install_root);
        active.asar_path = Some(
            payload
                .join("resources")
                .join("app.asar")
                .display()
                .to_string(),
        );
        active.exe_path = selected.exe_path;
        active.portable_recommended = true;
        active.notes = vec!["系统版 Codex 受只读保护，汉化使用独立的便携副本。".into()];
    }
    options
}

pub(super) fn select_antigravity(
    active: &mut AntigravityInstallation,
    others: Vec<AntigravityInstallation>,
    preferred: Option<&str>,
) -> Vec<ClaudeInstallOption> {
    if !active.install_kind.starts_with("windows-") && !active.install_kind.starts_with("linux-") {
        return Vec::new();
    }
    let mut options = Vec::new();
    let mut selected = None;
    for copy in std::iter::once(&*active).chain(others.iter()) {
        let Some(root) = &copy.install_root else {
            continue;
        };
        let linux = copy.install_kind.starts_with("linux-");
        let (track, label) = if copy.install_kind == "linux-appimage" {
            ("linux-appimage", "只读 AppImage")
        } else if linux {
            match root.as_str() {
                "/opt/Antigravity" => ("linux-opt", "系统目录（opt）"),
                "/usr/share/antigravity" => ("linux-system", "系统目录（share）"),
                _ if root.ends_with("/.local/opt/Antigravity") => {
                    ("linux-user-opt", "用户目录（opt）")
                }
                _ => ("linux-user", "用户目录（share）"),
            }
        } else if copy.install_kind == "windows-system" {
            ("windows-system", "系统版")
        } else if Path::new(root)
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|name| name.eq_ignore_ascii_case("Programs"))
        {
            ("windows-user", "用户版")
        } else {
            (
                "windows-user-alt",
                if options
                    .iter()
                    .any(|o: &ClaudeInstallOption| o.track == "windows-user")
                {
                    "用户版（本地）"
                } else {
                    "用户版"
                },
            )
        };
        let (track, label) = if track == "linux-appimage" {
            let id = tx_engine::sha256_hex(root.as_bytes());
            (
                format!("linux-appimage-{id}"),
                format!("{label} · {}", &id[..8]),
            )
        } else {
            (track.to_owned(), label.to_owned())
        };
        if Some(track.as_str()) == preferred {
            selected = Some(copy.clone());
        }
        let exe = Path::new(root).join(if linux {
            "antigravity"
        } else {
            "Antigravity.exe"
        });
        options.push(ClaudeInstallOption {
            track,
            label,
            install_kind: copy.install_kind.clone(),
            install_root: root.clone(),
            exe_path: exe.is_file().then(|| exe.display().to_string()),
            app_version: detect_local_app_version(copy.asar_path.as_deref(), Some(root)),
            active: false,
        });
    }
    if let Some(copy) = selected {
        *active = copy;
    }
    for option in &mut options {
        option.active = Some(&option.install_root) == active.install_root.as_ref();
    }
    options
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude_protocol::{read_client_track, write_client_track};
    use serde_json::json;

    #[test]
    fn separate_codex_installations_select_by_root_and_keep_recovery_priority() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let state = base.join("state");
        std::fs::create_dir(&state).unwrap();
        let guard = crate::path_guard::PathGuard::empty();
        guard.allow_root(&base).unwrap();
        let coordinator = OperationCoordinator::new(
            tx_engine::SharedStateRoot::with_base_dir(state.clone()),
            guard,
            crate::audit_store::AuditStore::open(base.join("audit.jsonl")),
            "fixture",
        );
        let old = base.join("first");
        let new = base.join("second");
        let register = |root: &Path| {
            let asar = root.join("resources/app.asar");
            std::fs::create_dir_all(asar.parent().unwrap()).unwrap();
            asar_core::fixture::AsarFixtureBuilder::new()
                .with_package_version("codex", "3.1.0")
                .write_to_disk(&asar)
                .unwrap();
            let exe = root.join("Codex.exe");
            std::fs::write(&exe, b"fixture").unwrap();
            json!({"app":"codex", "installRoot":root, "primaryAsar":asar,
                "exePath":exe,"registeredAt":"2026-12-28T00:00:00Z"})
        };
        let first = register(&old);
        let second = register(&new);
        let path = state.join("registered-installations.json");
        let inventory = |entries| {
            std::fs::write(
                &path,
                json!({"schemaVersion":1,"entries":entries}).to_string(),
            )
            .unwrap()
        };
        let scan = |track: Option<&str>| {
            let empty = json!({
                "detected":false,"installKind":"not-found","hasBackup":false,"cliDetected":false,
                "portableRecommended":false,"hasStaleApiKeyHelper":false,"cacheDirsFound":0,"notes":[]
            });
            scan_results_inner(
                &coordinator,
                false,
                false,
                serde_json::from_value(empty.clone()).unwrap(),
                serde_json::from_value(empty.clone()).unwrap(),
                serde_json::from_value(empty).unwrap(),
                Vec::new(),
                track.map(|name| ("codex", name)),
                Some(Vec::new()),
                Some(Vec::new()),
                |_, _| {},
            )
        };
        write_client_track(&coordinator.shared_state, "codex", "portable").unwrap();
        inventory(json!([first]));
        assert_eq!(
            scan(None).unwrap().codex_install_options[0].track,
            "portable"
        );
        inventory(json!([first, second]));
        let original = std::fs::read(&path).unwrap();
        let options = scan(None).unwrap().codex_install_options;
        assert_eq!(options.len(), 2);
        assert_ne!(options[0].track, options[1].track);
        assert_eq!(options.iter().filter(|item| item.active).count(), 1);
        coordinator.require_active_root("codex", &new).unwrap();
        let selected = &options
            .iter()
            .find(|o| Path::new(&o.install_root) == old)
            .unwrap()
            .track;
        assert!(selected.starts_with("portable-"));
        assert!(!selected.contains("first"));
        assert!(scan(Some("portable")).is_err());
        assert!(scan(Some(&format!("portable-{}", "0".repeat(64)))).is_err());
        assert!(
            write_client_track(&coordinator.shared_state, "codex", "portable-../first").is_err()
        );
        let report = scan(Some(selected)).unwrap();
        coordinator.require_active_root("codex", &old).unwrap();
        assert!(coordinator.require_active_root("codex", &new).is_err());
        assert_eq!(
            coordinator.codex_portable_roots().unwrap().as_slice(),
            std::slice::from_ref(&old)
        );
        assert_eq!(report.codex.app_version.as_deref(), Some("3.1.0"));
        assert_eq!(std::fs::read(&path).unwrap(), original);
        write_client_track(&coordinator.shared_state, "codex", selected).unwrap();
        inventory(json!([second, first, second]));
        let report = scan(None).unwrap();
        assert_eq!(report.codex_install_options.len(), 2);
        coordinator.require_active_root("codex", &old).unwrap();
        let tx = coordinator.shared_state.install_dir_for(&new).unwrap().1;
        std::fs::create_dir_all(&tx).unwrap();
        std::fs::write(tx.join("portable-staging.json"), b"{}").unwrap();
        scan(None).unwrap();
        coordinator.require_active_root("codex", &new).unwrap();
        assert!(scan(Some(selected)).is_err());
        coordinator.require_active_root("codex", &new).unwrap();
    }

    #[test]
    fn requested_linux_track_preserves_other_client_inventory_and_inactive_anchors() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let coord = OperationCoordinator::new(
            tx_engine::SharedStateRoot::with_base_dir(base.join("state")),
            crate::path_guard::PathGuard::empty(),
            crate::audit_store::AuditStore::open(base.join("audit.jsonl")),
            "fixture",
        );
        let guard = &coord.path_guard;
        guard.allow_root(&base).unwrap();
        let claude = base.join("Claude");
        std::fs::create_dir_all(&claude).unwrap();
        let target = InstallTargetFiles {
            app: "claude".into(),
            install_root: claude.clone(),
            primary_asar: claude.join("app.asar"),
            secondary_asar: None,
            explicit_app_version: None,
            exe_path: None,
        };
        std::fs::write(&target.primary_asar, b"fixture").unwrap();
        guard.register_writable_installation(target).unwrap();
        let copy = |location: &str| {
            let root = base.join(location);
            let asar = root.join("resources/app.asar");
            std::fs::create_dir_all(asar.parent().unwrap()).unwrap();
            std::fs::write(&asar, b"fixture").unwrap();
            serde_json::from_value::<AntigravityInstallation>(json!({
                "detected":true,"installKind":"linux-portable",
                "installRoot":root.display().to_string().trim_start_matches(r"\\?\").replace('\\',"/"),
                "asarPath":asar,"hasBackup":false,"cacheDirsFound":0,"notes":[]
            })).unwrap()
        };
        let inactive = copy(".local/share/Antigravity");
        let selected = copy(".local/opt/Antigravity");
        let empty = json!({"detected":false,"installKind":"not-found","hasBackup":false,
            "cliDetected":false,"portableRecommended":false,"hasStaleApiKeyHelper":false,"notes":[]});
        let scan = |track: &str| {
            scan_results_inner(
                &coord,
                false,
                false,
                serde_json::from_value(empty.clone()).unwrap(),
                serde_json::from_value(empty.clone()).unwrap(),
                inactive.clone(),
                vec![selected.clone()],
                Some(("antigravity", track)),
                Some(Vec::new()),
                Some(Vec::new()),
                |_, _| {},
            )
        };
        let _reading_another_client = coord.hold_selection("claude").unwrap();
        scan("linux-user-opt").unwrap();
        coord.require_active_root("claude", &claude).unwrap();
        let root = base.join(".local/opt/Antigravity");
        coord.require_active_root("antigravity", &root).unwrap();
        assert!(guard
            .installation_by_asar(
                "antigravity",
                Path::new(inactive.asar_path.as_deref().unwrap())
            )
            .is_ok());
        assert!(scan("linux-system").is_err());
        coord.require_active_root("antigravity", &root).unwrap();
        assert!(!base.join("state").exists());
    }

    #[test]
    fn linux_antigravity_preview_has_one_track_per_root() {
        let app = |path: &str| -> AntigravityInstallation {
            serde_json::from_value(json!({
                "detected":true, "installKind":"linux-portable",
                "installRoot":path, "hasBackup":false, "cacheDirsFound":0, "notes":[],
            }))
            .unwrap()
        };
        let mut active = app("/opt/Antigravity");
        let options = select_antigravity(
            &mut active,
            vec![
                app("/usr/share/antigravity"),
                app("/home/test/.local/opt/Antigravity"),
            ],
            Some("linux-user-opt"),
        );
        assert_eq!(options.len(), 3);
        assert_eq!(options.iter().filter(|o| o.active).count(), 1);
        assert!(options[2].active);
        assert_eq!(options[0].track, "linux-opt");
        assert_eq!(options[1].track, "linux-system");
        assert_eq!(options[2].track, "linux-user-opt");
    }

    #[test]
    fn switches_both_clients_without_leaking_roots_or_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let state = tx_engine::SharedStateRoot::with_base_dir(dir.path().join("state"));
        let portable = dir.path().join("portable");
        let system = dir.path().join("store");
        let user = dir.path().join("Programs/Antigravity");
        let machine = dir.path().join("Program Files/Antigravity");
        for root in [&portable, &system.join("app"), &user, &machine] {
            std::fs::create_dir_all(root.join("resources")).unwrap();
            std::fs::write(root.join("resources/app.asar"), b"fixture").unwrap();
        }
        let codex: CodexInstallation = serde_json::from_value(json!({
            "detected":true,"installKind":"portable","installRoot":portable,
            "asarPath":portable.join("resources/app.asar"),"exePath":portable.join("Codex.exe"),
            "hasBackup":false,"cliDetected":false,"portableRecommended":false,"notes":[]
        }))
        .unwrap();
        let ag = |kind: &str, root: &Path| -> AntigravityInstallation {
            serde_json::from_value(json!({
                "detected":true,"installKind":kind,"installRoot":root,
                "asarPath":root.join("resources/app.asar"),"hasBackup":false,"cacheDirsFound":0,"notes":[]
            })).unwrap()
        };
        write_client_track(&state, "codex", "system").unwrap();
        write_client_track(&state, "antigravity", "windows-system").unwrap();
        write_client_track(&state, "claude", "msix").unwrap();
        assert!(write_client_track(&state, "codex", "windows-user").is_err());
        assert!(write_client_track(&state, "../other", "portable").is_err());
        for (requested, recovering, root) in [
            ("system", false, &system),
            ("system", true, &portable),
            ("portable", false, &portable),
        ] {
            assert_eq!(
                read_client_track(&state, "codex").as_deref(),
                Some(requested)
            );
            let mut active = codex.clone();
            let options = select_codex(
                &mut active,
                Some(&system),
                Some("26.12.1"),
                Some(requested),
                recovering,
            );
            assert_eq!(options.len(), 2);
            assert_eq!(options.iter().filter(|o| o.active).count(), 1);
            assert_eq!(active.install_root, Some(root.display().to_string()));
            assert!(Path::new(active.asar_path.as_deref().unwrap()).starts_with(root));
            assert_eq!(active.portable_recommended, root == &system);
            if recovering {
                write_client_track(&state, "codex", "portable").unwrap();
            }
        }
        let mut active = codex;
        assert_eq!(
            select_codex(&mut active, None, None, Some("system"), false).len(),
            1
        );
        assert_eq!(active.install_kind, "portable");
        assert_eq!(read_client_track(&state, "claude").as_deref(), Some("msix"));
        let mut current = ag("windows-user", &user);
        let options = select_antigravity(
            &mut current,
            vec![ag("windows-system", &machine)],
            read_client_track(&state, "antigravity").as_deref(),
        );
        assert_eq!(options.len(), 2);
        assert!(!options[0].active && options[1].active);
        assert_eq!(current.install_root, Some(machine.display().to_string()));
        assert!(Path::new(current.asar_path.as_deref().unwrap()).starts_with(&machine));
    }
}

#[test]
fn appimage_selection_is_bound_to_the_mount_instead_of_enumeration_order() {
    let image = |path: &str| {
        serde_json::from_value::<AntigravityInstallation>(serde_json::json!({
            "detected":true,"installKind":"linux-appimage","installRoot":path,"asarPath":null,
            "hasBackup":false,"cacheDirsFound":0,"notes":[]
        }))
        .unwrap()
    };
    let a = image("/tmp/.mount_One");
    let b = image("/tmp/.mount_Two");
    let mut current = a.clone();
    let rows = select_antigravity(&mut current, vec![b.clone()], None);
    assert_ne!(rows[0].track, rows[1].track);
    assert_ne!(rows[0].label, rows[1].label);
    let requested = rows[1].track.as_str();
    assert!(crate::claude_protocol::client_track("antigravity", requested).is_ok());
    assert!(crate::claude_protocol::client_track("codex", requested).is_err());
    assert!(crate::claude_protocol::client_track("antigravity", "linux-appimage-invalid").is_err());
    let reversed = select_antigravity(&mut current, vec![b.clone()], Some(requested));
    assert_eq!(current.install_root, b.install_root);
    assert!(reversed[1].active);
    let again = select_antigravity(&mut current, vec![a], Some(requested));
    assert_eq!(again[0].track, requested);
    assert!(again[0].active);
}
