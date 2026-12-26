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
        let (track, label) = if linux {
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
        if Some(track) == preferred {
            selected = Some(copy.clone());
        }
        let exe = Path::new(root).join(if linux {
            "antigravity"
        } else {
            "Antigravity.exe"
        });
        options.push(ClaudeInstallOption {
            track: track.into(),
            label: label.into(),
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
