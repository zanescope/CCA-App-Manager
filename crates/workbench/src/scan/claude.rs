//! Shared Claude discovery for startup and the channel switcher.
use super::*;
use crate::coordinator::{OperationCoordinator, RegisteredPortableEntry};

#[derive(ts_rs::TS, Debug, Clone, Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeTrackSnapshot {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub client_versions: Vec<ClientVersionInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub capability: Option<ClientCapabilityDescriptor>,
    pub claude: ClaudeInstallation,
    pub claude_install_options: Vec<ClaudeInstallOption>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub claude_msix_install_root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub claude_msix_package_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub claude_msix_app_version: Option<String>,
}

pub(super) fn discover(coordinator: &OperationCoordinator) -> (ClaudeInstallation, Vec<PathBuf>) {
    let mut found = detect_claude_installation();
    let store_roots = coordinator
        .signature_verifier_for("claude")
        .discover_store_package_roots("Claude");
    if !found.detected && !store_roots.is_empty() {
        found = detect_claude_installation_with_registered_store_roots(&store_roots);
    }
    (found, store_roots)
}

pub(super) fn portable_target(
    coordinator: &OperationCoordinator,
    entry: &RegisteredPortableEntry,
) -> Option<InstallTargetFiles> {
    if entry.app != "claude" {
        return None;
    }
    let root = PathBuf::from(&entry.install_root);
    let asar = PathBuf::from(&entry.primary_asar);
    let secondary = entry.secondary_asar.as_deref().map(PathBuf::from);
    let exe = entry.exe_path.as_deref().map(PathBuf::from);
    if !root.is_dir() || !asar.is_file() || exe.as_ref().is_none_or(|p| !p.is_file()) {
        return None;
    }
    if tx_engine::checked_path(&root).is_err()
        || fs_guard::is_symlink_or_reparse(&root).unwrap_or(true)
        || coordinator
            .path_guard
            .reject_read_only_overlap(&root)
            .is_err()
    {
        return None;
    }
    Some(InstallTargetFiles {
        app: "claude".into(),
        install_root: root,
        primary_asar: asar,
        secondary_asar: secondary.filter(|p| p.is_file()),
        exe_path: exe,
        explicit_app_version: None,
    })
}

pub(super) struct Selection {
    pub snapshot: ClaudeTrackSnapshot,
    pub official: Option<InstallTargetFiles>,
    pub store_roots: Vec<PathBuf>,
}

pub(super) fn select(
    coordinator: &OperationCoordinator,
    mut claude: ClaudeInstallation,
    pre_discovered_claude_store_roots: Option<Vec<PathBuf>>,
    persisted_claude_targets: &[InstallTargetFiles],
    preferred_claude_track: Option<&str>,
) -> Selection {
    let originally_detected_claude_official = if claude.install_kind == "official-installer" {
        scan_target(
            "claude",
            claude.install_root.as_deref(),
            claude.app_asar_path.as_deref(),
            claude.frontend_asar_path.as_deref(),
            claude.exe_path.as_deref(),
        )
    } else {
        None
    };
    let originally_detected_claude_msix_root = if claude.install_kind == "msix-store" {
        claude.install_root.as_deref().map(PathBuf::from)
    } else {
        None
    };
    let discovered_claude_store_roots = pre_discovered_claude_store_roots.unwrap_or_else(|| {
        coordinator
            .signature_verifier_for("claude")
            .discover_store_package_roots("Claude")
    });
    let (best_claude_msix_root, package_version) =
        newest_store_package(originally_detected_claude_msix_root.iter().chain(
            discovered_claude_store_roots.iter().filter(|root| {
                let res = root.join("app").join("resources");
                originally_detected_claude_msix_root.is_none()
                    && (res.join("app.asar").is_file() || res.join("ion-dist.asar").is_file())
            }),
        ));
    let claude_msix_app_version = best_claude_msix_root.and_then(|root| {
        detect_local_app_version(root.join("app/resources/app.asar").to_str(), None)
    });
    let claude_msix_install_root = best_claude_msix_root.map(|p| p.display().to_string());
    // The legacy top-level field may have dropped a trailing zero. Only
    // clientVersions carries the exact AppX identity used for confirmation.
    let claude_msix_package_version = package_version
        .as_deref()
        .and_then(normalize_appx_identity_version);

    let latest_claude_portable = persisted_claude_targets.last();
    let has_official_track = originally_detected_claude_official.is_some();
    let use_store_track = match preferred_claude_track {
        Some("msix") if best_claude_msix_root.is_some() => true,
        Some("portable") if latest_claude_portable.is_some() => true,
        Some("store") if latest_claude_portable.is_some() || best_claude_msix_root.is_some() => {
            true
        }
        _ => !has_official_track,
    };
    let use_msix = use_store_track
        && best_claude_msix_root.is_some()
        && (preferred_claude_track == Some("msix") || latest_claude_portable.is_none());

    if use_store_track {
        if let Some(latest_claude_portable) = latest_claude_portable.filter(|_| !use_msix) {
            claude.detected = true;
            claude.install_kind = "portable".into();
            claude.install_root = Some(latest_claude_portable.install_root.display().to_string());
            claude.app_asar_path = Some(latest_claude_portable.primary_asar.display().to_string());
            claude.frontend_asar_path = latest_claude_portable
                .secondary_asar
                .as_ref()
                .map(|p| p.display().to_string());
            claude.exe_path = latest_claude_portable
                .exe_path
                .as_ref()
                .map(|p| p.display().to_string());
            claude
                .notes
                .retain(|n| !n.contains("WindowsApps") && !n.contains("未在本机默认目录检测到"));
            claude.notes.push(
                "已加载本机登记的 Claude Desktop 便携副本，可进行双 ASAR 汉化、进程内入口配置与一键还原。".into(),
            );
        } else if let Some(msix_root) = best_claude_msix_root {
            let resources = msix_root.join("app").join("resources");
            let app_asar = resources.join("app.asar");
            let ion_asar = resources.join("ion-dist.asar");
            let exe = msix_root.join("app").join("Claude.exe");
            claude.detected = true;
            claude.install_kind = "msix-store".into();
            claude.install_root = Some(msix_root.display().to_string());
            claude.app_asar_path = app_asar.is_file().then(|| app_asar.display().to_string());
            claude.frontend_asar_path = ion_asar.is_file().then(|| ion_asar.display().to_string());
            claude.exe_path = exe.is_file().then(|| exe.display().to_string());
            claude
                .notes
                .retain(|n| !n.contains("未在本机默认目录检测到"));
            if !claude
                .notes
                .iter()
                .any(|n| n.contains("MSIX") || n.contains("微软商店"))
            {
                claude.notes.push(
                    "检测到微软商店版 Claude Desktop（WindowsApps 受系统只读保护），点击「一键汉化」将自动创建便携副本并完成汉化。".into(),
                );
            }
        }
    }

    // The active copy is read in parallel below along with its portal markers.
    let option_version = |asar: Option<&str>, root: &str| {
        if claude.install_root.as_deref() == Some(root) {
            None
        } else {
            detect_local_app_version(asar, Some(root))
        }
    };
    let mut claude_install_options: Vec<ClaudeInstallOption> = Vec::new();
    if let Some(ref official) = originally_detected_claude_official {
        let root_str = official.install_root.display().to_string();
        let primary_str = official.primary_asar.display().to_string();
        claude_install_options.push(ClaudeInstallOption {
            track: "official".into(),
            install_kind: "official-installer".into(),
            label: "官网安装版".into(),
            install_root: root_str.clone(),
            exe_path: official.exe_path.as_ref().map(|p| p.display().to_string()),
            app_version: option_version(Some(&primary_str), &root_str),
            active: !use_store_track,
        });
    }
    if let Some(msix_root) = best_claude_msix_root {
        let exe = msix_root.join("app").join("Claude.exe");
        claude_install_options.push(ClaudeInstallOption {
            track: "msix".into(),
            install_kind: "msix-store".into(),
            label: "微软商店版".into(),
            install_root: msix_root.display().to_string(),
            exe_path: exe.is_file().then(|| exe.display().to_string()),
            app_version: claude_msix_app_version.clone(),
            active: use_msix,
        });
    }
    if let Some(portable) = latest_claude_portable {
        let root_str = portable.install_root.display().to_string();
        let primary_str = portable.primary_asar.display().to_string();
        claude_install_options.push(ClaudeInstallOption {
            track: "portable".into(),
            install_kind: "portable".into(),
            label: "便携版".into(),
            install_root: root_str.clone(),
            exe_path: portable.exe_path.as_ref().map(|p| p.display().to_string()),
            app_version: option_version(Some(&primary_str), &root_str),
            active: use_store_track && !use_msix,
        });
    }
    let mut store_roots = discovered_claude_store_roots;
    store_roots.extend(originally_detected_claude_msix_root);
    Selection {
        snapshot: ClaudeTrackSnapshot {
            capability: None,
            client_versions: Vec::new(),
            claude,
            claude_install_options,
            claude_msix_install_root,
            claude_msix_package_version,
            claude_msix_app_version,
        },
        official: originally_detected_claude_official,
        store_roots,
    }
}

pub(super) fn active_target(claude: &ClaudeInstallation) -> Option<InstallTargetFiles> {
    scan_target(
        "claude",
        claude.install_root.as_deref(),
        claude.app_asar_path.as_deref(),
        claude.frontend_asar_path.as_deref(),
        claude.exe_path.as_deref(),
    )
}

pub(super) fn attach_metadata(
    claude: &mut ClaudeInstallation,
    options: &mut [ClaudeInstallOption],
    version: Option<String>,
    portal: bool,
) {
    claude.app_version = version;
    claude.portal_installed = portal;
    claude.has_backup = false;
    claude.localized = false;
    for option in options {
        if claude.install_root.as_ref() == Some(&option.install_root) {
            option.app_version = claude
                .app_version
                .clone()
                .or_else(|| option.app_version.take());
        }
    }
}

// A channel change only changes Claude. Re-discover it from native sources,
// then apply exactly the same selection, path checks, portal and backup probes
// as the normal scan without invalidating the other clients' inventories.
pub(crate) fn scan_claude_track(
    coordinator: &OperationCoordinator,
    preferred: Option<&str>,
) -> Result<ClaudeTrackSnapshot, WorkbenchError> {
    let (found, roots) = discover(coordinator);
    let registered = coordinator.load_registered_portable_installations_checked()?;
    let persisted: Vec<_> = registered
        .iter()
        .filter_map(|e| portable_target(coordinator, e))
        .collect();
    let Selection {
        mut snapshot,
        official,
        store_roots,
    } = select(coordinator, found, Some(roots), &persisted, preferred);
    let claude = &mut snapshot.claude;
    let target = active_target(claude);
    let mut roots = Vec::new();
    if let Some(path) = &claude.install_root {
        roots.push(crate::path_guard::DetectedRoot {
            app: "claude".into(),
            path: path.into(),
            read_only: claude.install_kind == "msix-store",
        });
    }
    let mut targets: Vec<_> = target.iter().cloned().collect();
    extend_inventory(
        &mut roots,
        &mut targets,
        persisted.into_iter().chain(official),
        store_roots.into_iter().map(|p| ("claude", p)),
    );
    snapshot.client_versions = versions::inventory(
        coordinator,
        &roots,
        &targets,
        &registered,
        &[versions::Client {
            app: crate::TargetApp::Claude,
            active: claude.install_root.as_deref(),
            kind: &claude.install_kind,
            options: &snapshot.claude_install_options,
        }],
    );
    coordinator
        .path_guard
        .set_app_scan("claude", roots, targets)?;

    #[cfg(windows)]
    coordinator
        .scan_digests
        .load_once(coordinator.shared_state.base_dir());
    let ((version, portal), backup) = std::thread::scope(|scope| {
        let worker = target
            .as_ref()
            .map(|t| scope.spawn(move || probe_backup(coordinator, t)));
        let metadata = scan_metadata(
            claude
                .app_asar_path
                .as_deref()
                .or(claude.frontend_asar_path.as_deref()),
            claude.install_root.as_deref(),
            target.as_ref().map(|t| t.app.as_str()),
        );
        (
            metadata,
            worker.map(|w| w.join().expect("backup probe catches panics")),
        )
    });
    attach_metadata(
        claude,
        &mut snapshot.claude_install_options,
        version,
        portal,
    );
    if let Some(outcome) = backup {
        attach_backup(
            outcome,
            &mut claude.has_backup,
            &mut claude.localized,
            &mut claude.notes,
        );
        if portal && claude.localized {
            claude.localized = target.as_ref().is_some_and(|target| {
                coordinator.portal_has_language(target, claude.app_version.as_deref())
            });
        }
    }
    snapshot.capability = Some(capabilities::claude(
        std::env::consts::OS,
        &snapshot.claude,
        &snapshot.claude_install_options,
    ));
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coordinator(dir: &Path) -> OperationCoordinator {
        OperationCoordinator::new(
            tx_engine::SharedStateRoot::with_base_dir(dir.join("shared")),
            crate::path_guard::PathGuard::empty(),
            crate::audit_store::AuditStore::open(dir.join("audit.jsonl")),
            crate::default_flavor_id(),
        )
    }

    #[test]
    fn store_identity_keeps_four_segments_without_guessing_an_application_release() {
        let temp = tempfile::tempdir().unwrap();
        let coord = coordinator(temp.path());
        let msix = temp.path().join("store");
        std::fs::create_dir_all(msix.join("app/resources")).unwrap();
        std::fs::write(msix.join("app/resources/app.asar"), b"unrecognized").unwrap();
        std::fs::write(
            msix.join("AppxManifest.xml"),
            br#"<Package><Identity Name="Claude" Version="18.35363.2.0" /></Package>"#,
        )
        .unwrap();
        let missing = serde_json::json!({
            "detected":false,"installKind":"not-found","hasBackup":false,"cliDetected":false,
            "hasStaleApiKeyHelper":false,"portableRecommended":false,"cacheDirsFound":0,"notes":[]
        });
        let snapshot = scan_results_inner(
            &coord,
            false,
            false,
            serde_json::from_value(missing.clone()).unwrap(),
            serde_json::from_value(missing.clone()).unwrap(),
            serde_json::from_value(missing).unwrap(),
            Vec::new(),
            None,
            Some(Vec::new()),
            Some(vec![msix]),
            |_, _| {},
        )
        .unwrap();
        let evidence = snapshot
            .client_versions
            .iter()
            .find(|row| row.app == crate::TargetApp::Claude)
            .unwrap();
        assert_eq!(evidence.package_version.as_deref(), Some("18.35363.2.0"));
        assert_eq!(
            snapshot.claude_msix_package_version.as_deref(),
            Some("18.35363.2")
        );
        assert!(evidence.app_version.is_none());
        assert!(snapshot.claude_msix_app_version.is_none());
    }

    #[test]
    fn track_selection_preserves_both_anchors_and_prefers_portable_over_raw_msix() {
        let dir = tempfile::tempdir().unwrap();
        let coord = coordinator(dir.path());
        let official = dir.path().join("official");
        let msix = dir.path().join("store");
        let portable = dir.path().join("copy");
        let store_resources = msix.join("app/resources");
        for root in [&official, &store_resources, &portable] {
            std::fs::create_dir_all(root).unwrap();
            std::fs::write(root.join("app.asar"), b"").unwrap();
            std::fs::write(root.join("ion-dist.asar"), b"").unwrap();
            std::fs::write(root.join("Claude.exe"), b"").unwrap();
        }
        let native:ClaudeInstallation=serde_json::from_value(serde_json::json!({
            "detected":true,"installKind":"official-installer","installRoot":official,
            "appAsarPath":official.join("app.asar"),"frontendAsarPath":official.join("ion-dist.asar"),
            "exePath": official.join("Claude.exe"), "hasBackup":false,"cliDetected":false,
            "hasStaleApiKeyHelper":false,"notes":[]
        })).unwrap();
        let copy = InstallTargetFiles {
            app: "claude".into(),
            install_root: portable.clone(),
            primary_asar: portable.join("app.asar"),
            secondary_asar: Some(portable.join("ion-dist.asar")),
            exe_path: Some(portable.join("Claude.exe")),
            explicit_app_version: None,
        };
        for (track, has_copy, kind, root) in [
            ("store", false, "msix-store", &msix),
            ("store", true, "portable", &portable),
            ("official", true, "official-installer", &official),
            ("msix", true, "msix-store", &msix),
            ("portable", true, "portable", &portable),
        ] {
            let selection = select(
                &coord,
                native.clone(),
                Some(vec![msix.clone()]),
                if has_copy {
                    std::slice::from_ref(&copy)
                } else {
                    &[]
                },
                Some(track),
            );
            assert_eq!(selection.official.unwrap().install_root, official);
            assert_eq!(selection.store_roots, std::slice::from_ref(&msix));
            let snapshot = selection.snapshot;
            assert_eq!(snapshot.claude.install_kind, kind);
            let target = active_target(&snapshot.claude).unwrap();
            assert_eq!(&target.install_root, root);
            assert!(target.primary_asar.starts_with(root));
            assert!(target.secondary_asar.unwrap().starts_with(root));
            let active: Vec<_> = snapshot
                .claude_install_options
                .iter()
                .filter(|i| i.active)
                .collect();
            assert_eq!(active.len(), 1);
            assert_eq!(
                snapshot.claude_install_options.len(),
                if has_copy { 3 } else { 2 }
            );
            assert_eq!(
                active[0].track,
                match kind {
                    "portable" => "portable",
                    "msix-store" => "msix",
                    _ => "official",
                }
            );
            assert_eq!(active[0].install_root, root.display().to_string());
        }
    }

    #[test]
    #[ignore = "Read-only installed Claude track timing, no preference, shortcut or protocol changes"]
    fn installed_claude_track_timing() {
        use std::time::Instant;
        let dir = tempfile::tempdir().unwrap();
        let coord = OperationCoordinator::new(
            tx_engine::SharedStateRoot::default_persistent().unwrap(),
            crate::path_guard::PathGuard::new(),
            crate::audit_store::AuditStore::open(dir.path().join("audit.jsonl")),
            crate::default_flavor_id(),
        )
        .with_signature_verifiers(crate::SignatureVerifierRegistry::production());
        let saved = read_preferred_claude_track(&coord.shared_state);
        // The UI has already completed a full initial scan before showing the selector.
        let first = scan_all_apps(&coord, false).unwrap();
        let tracks: Vec<_> = first
            .claude_install_options
            .iter()
            .map(|o| o.track.as_str())
            .collect();
        assert!(
            tracks.contains(&"official") && tracks.contains(&"msix"),
            "requires both Claude channels"
        );
        let mut previous = std::collections::BTreeMap::new();
        for round in 1..=3 {
            let start = Instant::now();
            scan_all_apps_discovery_only(&coord).unwrap();
            let discovery = start.elapsed();
            let full = scan_all_apps(&coord, false).unwrap();
            let both = start.elapsed();
            eprintln!(
                "round={round} legacy_discovery_ms={} legacy_refresh_ms={} legacy_total_ms={}",
                discovery.as_millis(),
                (both - discovery).as_millis(),
                both.as_millis()
            );
            for track in ["official", "msix"] {
                let start = Instant::now();
                let snap = scan_claude_track(&coord, Some(track)).unwrap();
                let elapsed = start.elapsed();
                let active = snap
                    .claude_install_options
                    .iter()
                    .find(|o| o.active)
                    .unwrap();
                assert_eq!(active.track, track);
                assert_eq!(active.install_kind, snap.claude.install_kind);
                assert_eq!(
                    Some(&active.install_root),
                    snap.claude.install_root.as_ref()
                );
                if full.claude.install_root == snap.claude.install_root {
                    assert_eq!(snap.claude, full.claude);
                    assert_eq!(snap.claude_install_options, full.claude_install_options);
                }
                if let Some(prior) = previous.insert(track, snap.clone()) {
                    assert_eq!(snap, prior)
                }
                eprintln!("round={round} track={track} kind={} target_ms={} backup={} localized={} portal={}",active.install_kind,elapsed.as_millis(),snap.claude.has_backup,snap.claude.localized,snap.claude.portal_installed);
            }
        }
        assert_eq!(read_preferred_claude_track(&coord.shared_state), saved);
    }
}
