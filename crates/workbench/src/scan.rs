//! Read-only installation discovery and explicit scan audit.

use crate::{ErrorCode, WorkbenchError};
use adapter_antigravity::{detect_antigravity_installation, AntigravityInstallation};
use adapter_claude::{
    detect_claude_installation, detect_claude_installation_with_registered_store_roots,
    ClaudeInstallation,
};
use adapter_codex::{
    detect_codex_installation_in_home,
    detect_codex_installation_in_home_with_registered_store_roots, resolve_codex_main_exe,
    resolve_codex_payload_root, CodexInstallation,
};
use chrono::Utc;
use electron_state::{default_backup_path, AuditRecord, InstallTargetFiles};
use serde::Serialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

fn normalize_appx_identity_version(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("unknown") {
        return None;
    }
    let parts: Vec<&str> = trimmed.split('.').collect();
    if parts.len() == 4
        && parts[3] == "0"
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return Some(parts[..3].join("."));
    }
    Some(trimmed.to_string())
}

fn read_appx_manifest_version(install_root: &Path) -> Option<String> {
    let manifest_path = install_root.join("AppxManifest.xml");
    if !manifest_path.is_file() || fs_guard::is_symlink_or_reparse(&manifest_path).unwrap_or(true) {
        return None;
    }
    let xml = std::fs::read_to_string(&manifest_path).ok()?;
    let start = xml.find("<Identity")?;
    let end = xml[start..].find('>')? + start;
    let tag = &xml[start..=end];
    let needle = "Version=\"";
    let mut from = 0usize;
    while let Some(rel) = tag[from..].find(needle) {
        let pos = from + rel;
        let ok = pos == 0
            || tag.as_bytes()[pos - 1].is_ascii_whitespace()
            || tag.as_bytes()[pos - 1] == b'<';
        if ok {
            let val_start = pos + needle.len();
            let val_end = tag[val_start..].find('"')? + val_start;
            let version = tag[val_start..val_end].trim();
            return (!version.is_empty()).then(|| version.to_string());
        }
        from = pos + 1;
    }
    None
}

/// Extract a client's authoritative installed version read-only:
/// 1. `package.json` `version` inside `app.asar` (exact match with upstream update feeds, avoiding
///    Microsoft Store MSIX wrapper version drift such as `26.1201.5006.0` vs `26.1201.41126`).
/// 2. Fallback: Windows Squirrel `app-X.Y.Z` install folder name.
/// 3. Fallback: MSIX `AppxManifest.xml` `<Identity Version="..."/>` (normalized).
pub(crate) fn detect_local_app_version(
    primary_asar: Option<&str>,
    install_root: Option<&str>,
) -> Option<String> {
    if let Some(asar) = primary_asar {
        let asar_path = Path::new(asar);
        if asar_path.is_file() {
            if let Ok(parsed) = asar_core::open_header(asar_path) {
                if let Some(ver) = parsed
                    .extract_package_version()
                    .map(|v| v.trim().trim_start_matches(['v', 'V']).to_string())
                    .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("unknown"))
                {
                    return Some(ver);
                }
            }
        }
    }
    if let Some(root) = install_root.map(Path::new) {
        if let Some(name) = root.file_name().and_then(|n| n.to_str()) {
            if let Some(suffix) = name.strip_prefix("app-") {
                let clean = suffix.trim();
                if clean.bytes().next().is_some_and(|b| b.is_ascii_digit()) {
                    return Some(clean.to_string());
                }
            }
        }
        if let Some(ver) = read_appx_manifest_version(root)
            .as_deref()
            .and_then(normalize_appx_identity_version)
        {
            return Some(ver);
        }
    }
    None
}

fn normalized_scan_path_key(path: &Path) -> String {
    let raw = tx_engine::checked_path(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .replace('\\', "/");
    #[cfg(windows)]
    {
        raw.trim_end_matches('/').to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        raw.trim_end_matches('/').to_string()
    }
}

/// Detect Codex layout inside `dir` (supporting BOTH flat `resources/app.asar` + `Codex.exe`
/// AND nested `app/resources/app.asar` + `app/Codex.exe`), returning paths relative to `dir`.
fn detect_codex_relative_layout(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    if !dir.is_dir() {
        return None;
    }
    let payload = resolve_codex_payload_root(dir).ok()?;
    let exe = resolve_codex_main_exe(dir, &payload)?;
    let asar = payload.join("resources").join("app.asar");
    if !asar.is_file() || !exe.is_file() {
        return None;
    }
    let rel_asar = asar.strip_prefix(dir).ok()?.to_path_buf();
    let rel_exe = exe.strip_prefix(dir).ok()?.to_path_buf();
    Some((rel_asar, rel_exe))
}

#[derive(ts_rs::TS, Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AllAppsScanReport {
    pub scanned_at: String,
    pub os: String,
    pub arch: String,
    pub codex: CodexInstallation,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub codex_msix_package_version: Option<String>,
    pub claude: ClaudeInstallation,
    pub antigravity: AntigravityInstallation,
}

fn scan_target(
    app: &str,
    root: Option<&str>,
    primary: Option<&str>,
    secondary: Option<&str>,
    exe: Option<&str>,
) -> Option<InstallTargetFiles> {
    let primary_path = primary.or(secondary)?;
    let secondary_path = secondary.filter(|path| *path != primary_path);
    let exe_path = exe.map(PathBuf::from);
    #[cfg(windows)]
    let exe_path = exe_path.or_else(|| {
        let binary = crate::client_adapter::ClientAdapter::find(app)?.fallback_exe?;
        Some(
            std::path::Path::new(primary_path)
                .parent()?
                .parent()?
                .join(binary),
        )
    });
    Some(InstallTargetFiles {
        app: app.into(),
        install_root: root?.into(),
        primary_asar: primary_path.into(),
        secondary_asar: secondary_path.map(PathBuf::from),
        exe_path,
        explicit_app_version: None,
    })
}

/// Discover the native or Windows Store Claude installation directly (ignoring any registered
/// portable copy override) so official installer upgrades compare and verify against the real
/// Store/native original and can sync any existing portable copy afterwards.
pub(crate) fn discover_native_claude_installation(
    coordinator: &crate::coordinator::OperationCoordinator,
) -> (Option<String>, Option<PathBuf>, bool) {
    let mut found = detect_claude_installation();
    if !found.detected {
        let roots = coordinator
            .signature_verifier_for("claude")
            .discover_store_package_roots("Claude");
        if !roots.is_empty() {
            found = detect_claude_installation_with_registered_store_roots(&roots);
        }
    }
    if !found.detected {
        return (None, None, false);
    }
    let asar = found
        .app_asar_path
        .as_deref()
        .or(found.frontend_asar_path.as_deref());
    let version = detect_local_app_version(asar, found.install_root.as_deref());
    let is_msix_store = found.install_kind == "msix-store";
    (
        version,
        found.install_root.map(PathBuf::from),
        is_msix_store,
    )
}

pub fn scan_all_apps(
    coordinator: &crate::coordinator::OperationCoordinator,
    manual: bool,
) -> Result<AllAppsScanReport, WorkbenchError> {
    scan_all_apps_with_preview(coordinator, manual, |_| {})
}

/// Report discovery immediately after the native inventory is registered.
/// Backup availability is published only in the final, fully inspected report.
pub fn scan_all_apps_with_preview(
    coordinator: &crate::coordinator::OperationCoordinator,
    manual: bool,
    preview: impl FnOnce(&AllAppsScanReport),
) -> Result<AllAppsScanReport, WorkbenchError> {
    let (codex, claude, antigravity) = std::thread::scope(|scope| {
        let claude = scope.spawn(|| {
            let mut found = detect_claude_installation();
            if !found.detected {
                let roots = coordinator
                    .signature_verifier_for("claude")
                    .discover_store_package_roots("Claude");
                if !roots.is_empty() {
                    found = detect_claude_installation_with_registered_store_roots(&roots);
                }
            }
            found
        });
        let antigravity = scope.spawn(detect_antigravity_installation);
        let codex_home = coordinator
            .codex_config_path
            .as_deref()
            .and_then(Path::parent);
        let mut codex = detect_codex_installation_in_home(codex_home);
        if !codex.detected {
            let roots = coordinator
                .signature_verifier_for("codex")
                .discover_store_package_roots("OpenAI.Codex");
            if !roots.is_empty() {
                codex = detect_codex_installation_in_home_with_registered_store_roots(
                    codex_home, &roots,
                );
            }
        }
        let claude = claude.join();
        let antigravity = antigravity.join();
        Ok::<_, WorkbenchError>((
            codex,
            claude.map_err(|_| WorkbenchError::unknown("Claude 安装探测失败"))?,
            antigravity.map_err(|_| WorkbenchError::unknown("Antigravity 安装探测失败"))?,
        ))
    })?;
    scan_results(coordinator, manual, codex, claude, antigravity, preview)
}

fn scan_results(
    coordinator: &crate::coordinator::OperationCoordinator,
    manual: bool,
    mut codex: CodexInstallation,
    mut claude: ClaudeInstallation,
    mut antigravity: AntigravityInstallation,
    preview: impl FnOnce(&AllAppsScanReport),
) -> Result<AllAppsScanReport, WorkbenchError> {
    // Merge persisted custom portable installations (strictly read-only on scan!)
    // so custom portable copies created via IPC survive refreshes and restarts.
    let mut persisted_codex_targets: Vec<InstallTargetFiles> = Vec::new();
    let mut persisted_claude_targets: Vec<InstallTargetFiles> = Vec::new();
    match coordinator.load_registered_portable_installations_checked() {
        Ok(entries) => {
            for entry in entries {
                if entry.app == "claude" {
                    let root = PathBuf::from(&entry.install_root);
                    let asar = PathBuf::from(&entry.primary_asar);
                    let secondary = entry.secondary_asar.as_deref().map(PathBuf::from);
                    let exe = entry.exe_path.as_deref().map(PathBuf::from);
                    if !root.is_dir()
                        || !asar.is_file()
                        || exe.as_ref().is_none_or(|p| !p.is_file())
                    {
                        continue;
                    }
                    if tx_engine::checked_path(&root).is_err()
                        || fs_guard::is_symlink_or_reparse(&root).unwrap_or(true)
                        || coordinator
                            .path_guard
                            .reject_read_only_overlap(&root)
                            .is_err()
                    {
                        continue;
                    }
                    persisted_claude_targets.push(InstallTargetFiles {
                        app: "claude".into(),
                        install_root: root,
                        primary_asar: asar,
                        secondary_asar: secondary.filter(|p| p.is_file()),
                        exe_path: exe,
                        explicit_app_version: None,
                    });
                    continue;
                }
                if entry.app != "codex" {
                    continue;
                }
                let root = PathBuf::from(&entry.install_root);
                let asar = PathBuf::from(&entry.primary_asar);
                // If `registered-installations.json` explicitly binds an executable (e.g. `ChatGPT.exe`),
                // NEVER silently re-resolve or fall back to an auxiliary binary like `Codex.exe` when
                // the bound executable disappears! Preserve the exact registered path so launch planning
                // and mutating flows see the drift/missing-GUI conflict and fail closed.
                let exe = match entry.exe_path.as_deref() {
                    Some(recorded) if !recorded.trim().is_empty() => Some(PathBuf::from(recorded)),
                    _ => resolve_codex_payload_root(&root)
                        .ok()
                        .and_then(|payload| resolve_codex_main_exe(&root, &payload))
                        .or_else(|| resolve_codex_main_exe(&root, &root)),
                };
                if !root.is_dir() || !asar.is_file() || exe.is_none() {
                    continue;
                }
                if tx_engine::checked_path(&root).is_err()
                    || fs_guard::is_symlink_or_reparse(&root).unwrap_or(true)
                    || coordinator
                        .path_guard
                        .reject_read_only_overlap(&root)
                        .is_err()
                {
                    continue;
                }
                persisted_codex_targets.push(InstallTargetFiles {
                    app: "codex".into(),
                    install_root: root,
                    primary_asar: asar,
                    secondary_asar: None,
                    exe_path: exe,
                    explicit_app_version: None,
                });
            }
        }
        Err(corrupt_err) => {
            codex
                .notes
                .push(format!("自定义便携目录清单读取异常：{corrupt_err}"));
        }
    }

    // Track any Codex root that currently has an unfinished publish marker (`dir-publish.json`
    // or `portable-staging.json`) so multi-install scans always surface pending recovery FIRST
    // instead of letting a later-registered healthy copy hide an interrupted install!
    let mut pending_recovery_keys: HashSet<String> = HashSet::new();
    for target in &persisted_codex_targets {
        if let Ok((_, state_dir)) = coordinator
            .shared_state
            .install_dir_for(&target.install_root)
        {
            if state_dir.join("dir-publish.json").is_file()
                || state_dir.join("portable-staging.json").is_file()
            {
                pending_recovery_keys.insert(normalized_scan_path_key(&target.install_root));
            }
        }
    }

    // Read-only discovery of any interrupted M2.2-L `dir-publish.json` for Codex — supporting
    // BOTH flat (`resources/app.asar`) and nested (`app/resources/app.asar`) layouts, AND
    // upgrade crashes where `dest` was temporarily moved aside (`OldMovedAside` /
    // `AfterOldMovedBeforeOldMovedJournal`) while `.old` or `.new` is waiting for recovery!
    let shared_base = coordinator.shared_state.base_dir();
    if shared_base.is_dir() {
        if let Ok(entries) = std::fs::read_dir(shared_base) {
            for entry in entries.flatten() {
                let state_dir = entry.path();
                if !state_dir.is_dir() {
                    continue;
                }
                let marker = state_dir.join("dir-publish.json");
                if !marker.is_file() {
                    continue;
                }
                let Ok(raw) = std::fs::read(&marker) else {
                    continue;
                };
                let Ok(jrn) = installer::DirPublishJournal::decode(&raw) else {
                    continue;
                };
                if jrn.app_id != "codex" {
                    continue;
                }
                let root = PathBuf::from(&jrn.dest_root);
                let staging_dir = PathBuf::from(&jrn.staging_dir);
                let old_backup_dir = PathBuf::from(&jrn.old_backup_dir);
                let layout = if root.is_dir() {
                    detect_codex_relative_layout(&root)
                } else if jrn.phase == installer::DirPublishPhase::OldMovedAside
                    || old_backup_dir.is_dir()
                {
                    detect_codex_relative_layout(&staging_dir)
                        .or_else(|| detect_codex_relative_layout(&old_backup_dir))
                } else {
                    None
                };
                let Some((rel_asar, rel_exe)) = layout else {
                    continue;
                };
                if coordinator.path_guard.validate_allowed(&root).is_err() {
                    continue;
                }
                let root_key = normalized_scan_path_key(&root);
                pending_recovery_keys.insert(root_key.clone());
                persisted_codex_targets
                    .retain(|t| normalized_scan_path_key(&t.install_root) != root_key);
                persisted_codex_targets.push(InstallTargetFiles {
                    app: "codex".into(),
                    primary_asar: root.join(rel_asar),
                    secondary_asar: None,
                    exe_path: Some(root.join(rel_exe)),
                    install_root: root,
                    explicit_app_version: None,
                });
            }
        }
    }

    // Preserve any originally detected portable installation (e.g. default `~/.codex/zh-cn-patched`)
    // in PathGuard, while prioritizing:
    // 1. Any installation with a pending publish recovery marker (`dir-publish.json` / `portable-staging.json`)
    // 2. Otherwise, the user's most recently registered portable directory
    let originally_detected_codex = scan_target(
        "codex",
        codex.install_root.as_deref(),
        codex.asar_path.as_deref(),
        None,
        codex.exe_path.as_deref(),
    )
    .filter(|_| codex.install_kind == "portable");

    let originally_detected_msix_root = if codex.install_kind == "msix-store" {
        codex.install_root.as_deref().map(PathBuf::from)
    } else {
        None
    };
    let discovered_codex_store_roots: Vec<PathBuf> = if codex.install_kind == "portable" {
        coordinator
            .signature_verifier_for("codex")
            .discover_store_package_roots("OpenAI.Codex")
    } else {
        Vec::new()
    };
    let codex_msix_package_version = originally_detected_msix_root
        .as_deref()
        .and_then(read_appx_manifest_version)
        .or_else(|| {
            // A preferred portable copy can mask the registered Store installation.
            discovered_codex_store_roots
                .iter()
                .filter_map(|p| read_appx_manifest_version(p))
                .max_by(|a, b| {
                    crate::store_upgrade::compare_dotted_versions(a, b)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        });

    let selected_custom = persisted_codex_targets
        .iter()
        .rev()
        .find(|t| pending_recovery_keys.contains(&normalized_scan_path_key(&t.install_root)))
        .or_else(|| persisted_codex_targets.last());

    if let Some(latest_custom) = selected_custom {
        codex.detected = true;
        codex.install_kind = "portable".into();
        codex.install_root = Some(latest_custom.install_root.display().to_string());
        codex.asar_path = Some(latest_custom.primary_asar.display().to_string());
        codex.exe_path = latest_custom
            .exe_path
            .as_ref()
            .map(|p| p.display().to_string());
        codex.portable_recommended = false;
        let bound_exe_missing = latest_custom
            .exe_path
            .as_ref()
            .is_some_and(|p| !p.is_file());
        if bound_exe_missing {
            let missing_display = latest_custom
                .exe_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            codex.notes = vec![format!(
                "已登记的 Codex 主程序 {missing_display} 缺失或被移除，已保留登记绑定并禁止回退至其他辅助可执行文件，请核查目录或重新克隆。"
            )];
        } else {
            codex.notes = vec!["已加载本机登记的便携副本目录，可直接进行汉化与一键还原。".into()];
        }
    }

    // Read-only check for any pending portable publish marker (both M2.1 and M2.2-L; ZERO disk writes!).
    if let Some(ref root_str) = codex.install_root {
        if let Ok((_, state_dir)) = coordinator
            .shared_state
            .install_dir_for(std::path::Path::new(root_str))
        {
            if state_dir.join("portable-staging.json").is_file()
                || state_dir.join("dir-publish.json").is_file()
            {
                codex.notes.push(
                    "检测到上次便携副本发布尚未完成收尾，下次执行汉化、备份、安装或卸载时将自动校验并补齐登记与审计记录。"
                        .into(),
                );
            }
        }
    }

    let originally_detected_claude_msix_root = if claude.install_kind == "msix-store" {
        claude.install_root.as_deref().map(PathBuf::from)
    } else {
        None
    };
    let discovered_claude_store_roots: Vec<PathBuf> = if claude.install_kind != "msix-store" {
        coordinator
            .signature_verifier_for("claude")
            .discover_store_package_roots("Claude")
    } else {
        Vec::new()
    };

    if let Some(latest_claude_portable) = persisted_claude_targets.last() {
        if !claude.detected || claude.install_kind == "msix-store" {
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
        }
    }

    let targets = [
        scan_target(
            "codex",
            codex.install_root.as_deref(),
            codex.asar_path.as_deref(),
            None,
            codex.exe_path.as_deref(),
        ),
        scan_target(
            "claude",
            claude.install_root.as_deref(),
            claude.app_asar_path.as_deref(),
            claude.frontend_asar_path.as_deref(),
            claude.exe_path.as_deref(),
        ),
        scan_target(
            "antigravity",
            antigravity.install_root.as_deref(),
            antigravity.asar_path.as_deref(),
            None,
            None,
        ),
    ];
    let mut roots: Vec<crate::path_guard::DetectedRoot> = [
        ("codex", &codex.install_root, &codex.install_kind),
        ("claude", &claude.install_root, &claude.install_kind),
        (
            "antigravity",
            &antigravity.install_root,
            &antigravity.install_kind,
        ),
    ]
    .into_iter()
    .filter_map(|(app, path, kind)| {
        Some(crate::path_guard::DetectedRoot {
            app: app.into(),
            path: path.as_ref()?.into(),
            read_only: kind == "msix-store",
        })
    })
    .collect();
    let mut all_targets: Vec<InstallTargetFiles> = targets.iter().flatten().cloned().collect();

    // Ensure every valid persisted custom portable copy stays registered in PathGuard even if
    // another Codex installation also exists on the host.
    let mut seen_roots: HashSet<String> = roots
        .iter()
        .map(|r| {
            let p = tx_engine::checked_path(&r.path)
                .unwrap_or_else(|_| r.path.clone())
                .to_string_lossy()
                .replace('\\', "/");
            #[cfg(windows)]
            let p = p.to_ascii_lowercase();
            format!("{}::{p}", r.app)
        })
        .collect();
    for custom in persisted_codex_targets
        .into_iter()
        .chain(persisted_claude_targets)
        .chain(originally_detected_codex)
    {
        let p = tx_engine::checked_path(&custom.install_root)
            .unwrap_or_else(|_| custom.install_root.clone())
            .to_string_lossy()
            .replace('\\', "/");
        #[cfg(windows)]
        let p = p.to_ascii_lowercase();
        let key = format!("{}::{p}", custom.app);
        if seen_roots.insert(key) {
            roots.push(crate::path_guard::DetectedRoot {
                app: custom.app.clone(),
                path: custom.install_root.clone(),
                read_only: false,
            });
            all_targets.push(custom);
        }
    }
    for (msix_app, msix_root) in [
        ("codex", originally_detected_msix_root),
        ("claude", originally_detected_claude_msix_root),
    ]
    .into_iter()
    .chain(
        discovered_codex_store_roots
            .into_iter()
            .map(|root| ("codex", Some(root))),
    )
    .chain(
        discovered_claude_store_roots
            .into_iter()
            .map(|root| ("claude", Some(root))),
    ) {
        if let Some(msix_root) = msix_root {
            let p = tx_engine::checked_path(&msix_root)
                .unwrap_or_else(|_| msix_root.clone())
                .to_string_lossy()
                .replace('\\', "/");
            #[cfg(windows)]
            let p = p.to_ascii_lowercase();
            let key = format!("{msix_app}::{p}");
            if seen_roots.insert(key) {
                roots.push(crate::path_guard::DetectedRoot {
                    app: msix_app.into(),
                    path: msix_root,
                    read_only: true,
                });
            }
        }
    }

    coordinator.path_guard.set_scan(roots, all_targets)?;
    let (codex_version, claude_version, ag_version) = std::thread::scope(|scope| {
        let c_asar = codex.asar_path.as_deref();
        let c_root = codex.install_root.as_deref();
        let cl_asar = claude
            .app_asar_path
            .as_deref()
            .or(claude.frontend_asar_path.as_deref());
        let cl_root = claude.install_root.as_deref();
        let ag_asar = antigravity.asar_path.as_deref();
        let ag_root = antigravity.install_root.as_deref();

        let t_codex = scope.spawn(move || detect_local_app_version(c_asar, c_root));
        let t_claude = scope.spawn(move || detect_local_app_version(cl_asar, cl_root));
        let t_ag = scope.spawn(move || detect_local_app_version(ag_asar, ag_root));
        (
            t_codex.join().ok().flatten(),
            t_claude.join().ok().flatten(),
            t_ag.join().ok().flatten(),
        )
    });
    codex.app_version = codex_version;
    claude.app_version = claude_version;
    antigravity.app_version = ag_version;
    codex.has_backup = false;
    codex.localized = false;
    claude.has_backup = false;
    claude.localized = false;
    antigravity.has_backup = false;
    antigravity.localized = false;
    let mut report = AllAppsScanReport {
        scanned_at: Utc::now().to_rfc3339(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        codex,
        codex_msix_package_version,
        claude,
        antigravity,
    };
    preview(&report);
    let results = std::thread::scope(|scope| {
        let probes = targets.each_ref().map(|target| {
            scope.spawn(move || {
                let Some(target) = target else {
                    return (
                        false,
                        Ok(electron_state::baseline::ScanBackupStatus::default()),
                    );
                };
                let legacy = default_backup_path(&target.primary_asar).exists()
                    || target
                        .secondary_asar
                        .as_ref()
                        .is_some_and(|p| default_backup_path(p).exists());
                let status = if target.primary_asar.is_file() {
                    let verifier = coordinator.signature_verifier_for(&target.app);
                    coordinator.scan_backup_status(target, verifier.as_ref())
                } else {
                    Ok(electron_state::baseline::ScanBackupStatus::default())
                };
                (legacy, status)
            })
        });
        probes.map(|probe| {
            probe.join().unwrap_or_else(|_| {
                (
                    false,
                    Err(WorkbenchError::new(
                        ErrorCode::PreconditionFailed,
                        "版本绑定备份探测异常",
                    )),
                )
            })
        })
    });
    for ((available, localized, notes), (legacy, result)) in [
        (
            &mut report.codex.has_backup,
            &mut report.codex.localized,
            &mut report.codex.notes,
        ),
        (
            &mut report.claude.has_backup,
            &mut report.claude.localized,
            &mut report.claude.notes,
        ),
        (
            &mut report.antigravity.has_backup,
            &mut report.antigravity.localized,
            &mut report.antigravity.notes,
        ),
    ]
    .into_iter()
    .zip(results)
    {
        match result {
            Ok(status) => {
                *available = status.has_backup;
                *localized = status.is_patched;
            }
            Err(err) => notes.push(format!("版本绑定备份校验失败：{err}")),
        }
        if legacy && !*available {
            notes.push("旧版 .cca.bak 无法用于版本绑定还原。".into());
        }
    }

    if manual {
        coordinator.audit_store.try_push(AuditRecord {
            timestamp: Utc::now().to_rfc3339(),
            app: "system".into(),
            action: "scan".into(),
            root_id: None,
            tx_id: None,
            target_path: "local-default-install-paths".into(),
            before_sha256: None,
            after_sha256: None,
            backup_path: None,
            files: vec![],
            note: format!(
                "只读扫描完成：Codex={} / Claude={} / Antigravity={}",
                report.codex.detected, report.claude.detected, report.antigravity.detected
            ),
        })?;
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_scan_is_read_only_and_manual_refresh_is_audited() {
        let base = std::env::temp_dir().join(format!(
            "cca-startup-scan-{}-{}",
            std::process::id(),
            Utc::now().timestamp_micros()
        ));
        let coordinator = crate::coordinator::OperationCoordinator::new(
            tx_engine::SharedStateRoot::with_base_dir(base.join("shared")),
            crate::path_guard::PathGuard::empty(),
            crate::audit_store::AuditStore::open(base.join("audit.jsonl")),
            "community",
        );
        let empty = serde_json::json!({
            "detected": false, "installKind":"not-found", "hasBackup":false, "cliDetected":false,
            "portableRecommended":false, "hasStaleApiKeyHelper":false, "cacheDirsFound":0, "notes":[]
        });
        let run_scan = |manual| {
            scan_results(
                &coordinator,
                manual,
                serde_json::from_value(empty.clone()).unwrap(),
                serde_json::from_value(empty.clone()).unwrap(),
                serde_json::from_value(empty.clone()).unwrap(),
                |_| {},
            )
            .unwrap()
        };
        run_scan(false);
        assert!(coordinator.audit_store.list().unwrap().is_empty());
        assert!(!base.exists());
        run_scan(true);
        assert_eq!(coordinator.audit_store.list().unwrap()[0].action, "scan");
        assert!(!base.join("shared").exists());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn detect_local_app_version_prefers_asar_package_json_with_squirrel_and_appx_fallbacks() {
        let base = std::env::temp_dir().join(format!(
            "cca-ver-detect-{}-{}",
            std::process::id(),
            Utc::now().timestamp_micros()
        ));
        let msix_root = base.join("OpenAI.Codex_26.1201.5006.0_x64");
        let asar_path = msix_root.join("app/resources/app.asar");
        std::fs::create_dir_all(asar_path.parent().unwrap()).unwrap();
        std::fs::write(
            msix_root.join("AppxManifest.xml"),
            r#"<Package><Identity Name="OpenAI.Codex" Version="26.1201.5006.0" /></Package>"#,
        )
        .unwrap();
        assert_eq!(
            read_appx_manifest_version(&msix_root).as_deref(),
            Some("26.1201.5006.0")
        );
        let mut builder = asar_core::fixture::AsarFixtureBuilder::new();
        builder.with_package_version("openai-codex-electron", "26.1201.41126");
        builder.write_to_disk(&asar_path).unwrap();

        // Prefers app.asar package.json over MSIX wrapper version
        assert_eq!(
            detect_local_app_version(
                Some(&asar_path.display().to_string()),
                Some(&msix_root.display().to_string())
            ),
            Some("26.1201.41126".into())
        );
        // Falls back to normalized AppxManifest.xml when app.asar is missing
        assert_eq!(
            detect_local_app_version(None, Some(&msix_root.display().to_string())),
            Some("26.1201.5006".into())
        );
        // Falls back to Squirrel app-X.Y.Z folder name
        let sq_root = base.join("app-18.35363.2");
        std::fs::create_dir_all(&sq_root).unwrap();
        assert_eq!(
            detect_local_app_version(None, Some(&sq_root.display().to_string())),
            Some("18.35363.2".into())
        );
        std::fs::remove_dir_all(base).unwrap();
    }
}
