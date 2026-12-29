//! Read-only installation discovery and explicit scan audit.

mod capabilities;
pub use capabilities::{ClientCapabilityDescriptor, LaunchRoute, LocalizationRoute};
mod claude;
pub(crate) mod macos;
mod tracks;
pub(crate) mod versions;
pub(crate) use versions::codex_portable_origin;
pub use versions::ClientVersionInfo;
#[cfg(test)]
#[path = "scan/version_tests.rs"]
mod version_tests;
pub(crate) use claude::scan_claude_track;
pub use claude::ClaudeTrackSnapshot;

use crate::claude_protocol::{
    read_preferred_claude_track, ClaudeInstallOption, ClaudeProtocolStatus, ClientProtocolStatus,
};
use crate::{ErrorCode, WorkbenchError};
use adapter_antigravity::{detect_antigravity_installations, AntigravityInstallation};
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
use installer::archive::read_appx_manifest_version;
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

// Read each candidate once. An unreadable manifest can still identify an
// installation, but must never displace one with a known version.
fn newest_store_package<'a>(
    roots: impl Iterator<Item = &'a PathBuf>,
) -> (Option<&'a Path>, Option<String>) {
    let system = crate::installer_trust::system_architecture();
    let rank = |p: &Path| {
        adapter_shared::package_arch_priority(
            p.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default(),
            system,
        )
    };
    roots
        .map(|root| (root.as_path(), read_appx_manifest_version(root)))
        .max_by(|(left, a), (right, b)| match (a, b) {
            (Some(a), Some(b)) => installer::compare_dotted_versions(a, b)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| rank(left).cmp(&rank(right))),
            _ => a.cmp(b),
        })
        .map(|(path, version)| (Some(path), version))
        .unwrap_or_default()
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
    let version = scan_metadata(primary_asar, install_root, None).0;
    // Preserve the old root-only display reader. An absent or unreadable
    // application's package number must never fill a live appVersion.
    if primary_asar.is_none() {
        version.or_else(|| fallback_version(install_root))
    } else {
        version
    }
}

// The discovery event must already carry the real portal state. Parse the
// header once for the version and the small set of portal marker entries.
fn scan_metadata(
    asar: Option<&str>,
    root: Option<&str>,
    app: Option<&str>,
) -> (Option<String>, bool) {
    let parsed = asar.and_then(|path| asar_core::open_header(Path::new(path)).ok());
    let installed = match (app, parsed.as_ref()) {
        (Some("codex"), Some(p)) => {
            adapter_codex::account_portal::has_account_sidebar_in_parsed(p).unwrap_or(false)
        }
        (Some("claude"), Some(p)) => {
            adapter_claude::portal_patch::inspect_claude_portal_in_archive(p).unwrap_or(false)
        }
        (Some("antigravity"), Some(p)) => {
            adapter_antigravity::portal_patch::inspect_antigravity_portal_in_archive(p)
                .is_ok_and(|v| v.0)
        }
        _ => false,
    };
    let version = parsed
        .filter(|_| {
            !asar.is_some_and(|s| {
                Path::new(s)
                    .file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("ion-dist.asar"))
            })
        })
        .and_then(|p| p.extract_package_version())
        .and_then(|v| versions::release(&v))
        .or_else(|| {
            root.filter(|p| cfg!(target_os = "macos") && p.ends_with(".app"))
                .and_then(|path| fallback_version(Some(path)))
        });
    (version, installed)
}

fn fallback_version(install_root: Option<&str>) -> Option<String> {
    if let Some(root) = install_root.map(Path::new) {
        if cfg!(target_os = "macos") && root.extension().is_some_and(|ext| ext == "app") {
            let (_, info) = macos::read_info(root)?;
            return macos::release_version(&info);
        }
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub client_versions: Vec<ClientVersionInfo>,
    pub capabilities: Vec<ClientCapabilityDescriptor>,
    pub scanned_at: String,
    pub os: String,
    pub arch: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub macos_pending_handoffs: Vec<String>,
    pub codex: CodexInstallation,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codex_install_options: Vec<ClaudeInstallOption>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub codex_msix_package_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub codex_msix_app_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub codex_portable_package_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub codex_msix_install_root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub codex_protocol_status: Option<ClientProtocolStatus>,
    pub claude: ClaudeInstallation,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub claude_msix_package_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub claude_msix_app_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub claude_msix_install_root: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub claude_install_options: Vec<ClaudeInstallOption>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub claude_protocol_status: Option<ClaudeProtocolStatus>,
    pub antigravity: AntigravityInstallation,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub antigravity_install_options: Vec<ClaudeInstallOption>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub antigravity_protocol_status: Option<ClientProtocolStatus>,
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
    let version = scan_metadata(asar, found.install_root.as_deref(), None).0;
    let is_msix_store = found.install_kind == "msix-store";
    (
        version,
        found.install_root.map(PathBuf::from),
        is_msix_store,
    )
}

/// Directly inspect the Windows Store / MSIX Claude installation regardless of whether an
/// official Squirrel installation also coexists on the host.
pub(crate) fn discover_store_claude_msix_installation(
    coordinator: &crate::coordinator::OperationCoordinator,
) -> Option<(String, PathBuf)> {
    let roots = coordinator
        .signature_verifier_for("claude")
        .discover_store_package_roots("Claude");
    if roots.is_empty() {
        return None;
    }
    let found = detect_claude_installation_with_registered_store_roots(&roots);
    if !found.detected || found.install_kind != "msix-store" {
        return None;
    }
    let root = PathBuf::from(found.install_root.as_deref()?);
    let asar = found
        .app_asar_path
        .as_deref()
        .or(found.frontend_asar_path.as_deref());
    let version = scan_metadata(asar, found.install_root.as_deref(), None).0?;
    Some((version, root))
}

pub fn scan_all_apps(
    coordinator: &crate::coordinator::OperationCoordinator,
    manual: bool,
) -> Result<AllAppsScanReport, WorkbenchError> {
    scan_all_apps_with_preview(coordinator, manual, |_| {})
}

/// Discovery and protocol status without inspecting backups or portal markers.
pub(crate) fn scan_all_apps_discovery_only(
    coordinator: &crate::coordinator::OperationCoordinator,
) -> Result<AllAppsScanReport, WorkbenchError> {
    scan_all_apps_inner(coordinator, false, false, None, |_, _| {})
}

/// Report discovery immediately after the native inventory is registered.
/// Backup availability is published only in the final, fully inspected report.
pub fn scan_all_apps_with_preview(
    coordinator: &crate::coordinator::OperationCoordinator,
    manual: bool,
    preview: impl FnOnce(&AllAppsScanReport),
) -> Result<AllAppsScanReport, WorkbenchError> {
    let mut first = Some(preview);
    scan_all_apps_with_progress(coordinator, manual, |report, _| {
        if let Some(send) = first.take() {
            send(report)
        }
    })
}

/// Publish completed clients without waiting for the slowest backup.
/// The final result is returned normally, not sent a second time.
pub fn scan_all_apps_with_progress(
    coordinator: &crate::coordinator::OperationCoordinator,
    manual: bool,
    progress: impl FnMut(&AllAppsScanReport, &[&str]),
) -> Result<AllAppsScanReport, WorkbenchError> {
    scan_all_apps_inner(coordinator, manual, true, None, progress)
}

pub(crate) fn scan_for_track(
    coordinator: &crate::coordinator::OperationCoordinator,
    app: &str,
    track: &str,
) -> Result<AllAppsScanReport, WorkbenchError> {
    scan_all_apps_inner(coordinator, false, false, Some((app, track)), |_, _| {})
}

fn scan_all_apps_inner(
    coordinator: &crate::coordinator::OperationCoordinator,
    manual: bool,
    inspect_backups: bool,
    requested: Option<(&str, &str)>,
    preview: impl FnMut(&AllAppsScanReport, &[&str]),
) -> Result<AllAppsScanReport, WorkbenchError> {
    let ((codex, codex_store_roots), (claude, claude_store_roots), antigravity) =
        std::thread::scope(|scope| {
            let claude = scope.spawn(|| claude::discover(coordinator));
            let antigravity = scope.spawn(detect_antigravity_installations);
            let codex_home = coordinator
                .codex_config_path
                .as_deref()
                .and_then(Path::parent);
            let mut codex = detect_codex_installation_in_home(codex_home);
            let codex_store_roots = coordinator
                .signature_verifier_for("codex")
                .discover_store_package_roots("OpenAI.Codex");
            if !codex.detected && !codex_store_roots.is_empty() {
                codex = detect_codex_installation_in_home_with_registered_store_roots(
                    codex_home,
                    &codex_store_roots,
                );
            }
            let claude = claude.join();
            let antigravity = antigravity.join();
            Ok::<_, WorkbenchError>((
                (codex, codex_store_roots),
                claude.map_err(|_| WorkbenchError::unknown("Claude 安装探测失败"))?,
                antigravity.map_err(|_| WorkbenchError::unknown("Antigravity 安装探测失败"))?,
            ))
        })?;
    scan_results_inner(
        coordinator,
        manual,
        inspect_backups,
        codex,
        claude,
        antigravity.0,
        antigravity.1,
        requested,
        Some(codex_store_roots),
        Some(claude_store_roots),
        preview,
    )
}

#[cfg(test)]
pub(crate) fn scan_results(
    coordinator: &crate::coordinator::OperationCoordinator,
    manual: bool,
    codex: CodexInstallation,
    claude: ClaudeInstallation,
    antigravity: AntigravityInstallation,
    preview: impl FnOnce(&AllAppsScanReport),
) -> Result<AllAppsScanReport, WorkbenchError> {
    let mut first = Some(preview);
    scan_results_inner(
        coordinator,
        manual,
        true,
        codex,
        claude,
        antigravity,
        Vec::new(),
        None,
        Some(Vec::new()),
        Some(Vec::new()),
        |report, _| {
            if let Some(send) = first.take() {
                send(report)
            }
        },
    )
}

fn extend_inventory<'a>(
    roots: &mut Vec<crate::path_guard::DetectedRoot>,
    all_targets: &mut Vec<InstallTargetFiles>,
    custom: impl Iterator<Item = InstallTargetFiles>,
    store: impl Iterator<Item = (&'a str, PathBuf)>,
) {
    let mut seen: HashSet<_> = roots
        .iter()
        .map(|r| (r.app.clone(), normalized_scan_path_key(&r.path)))
        .collect();
    for target in custom {
        if seen.insert((
            target.app.clone(),
            normalized_scan_path_key(&target.install_root),
        )) {
            roots.push(crate::path_guard::DetectedRoot {
                app: target.app.clone(),
                path: target.install_root.clone(),
                read_only: false,
            });
            all_targets.push(target);
        }
    }
    for (app, path) in store {
        if seen.insert((app.to_owned(), normalized_scan_path_key(&path))) {
            roots.push(crate::path_guard::DetectedRoot {
                app: app.into(),
                path,
                read_only: true,
            });
        }
    }
}

type BackupProbe = (
    bool,
    Result<electron_state::baseline::ScanBackupStatus, WorkbenchError>,
);

fn probe_backup(
    coordinator: &crate::coordinator::OperationCoordinator,
    target: &InstallTargetFiles,
) -> BackupProbe {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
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
    }))
    .unwrap_or_else(|_| {
        (
            false,
            Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                "版本绑定备份探测异常",
            )),
        )
    })
}

fn attach_backup(
    (legacy, result): BackupProbe,
    available: &mut bool,
    localized: &mut bool,
    notes: &mut Vec<String>,
) {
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

#[allow(clippy::too_many_arguments)]
fn scan_results_inner(
    coordinator: &crate::coordinator::OperationCoordinator,
    manual: bool,
    inspect_backups: bool,
    mut codex: CodexInstallation,
    claude: ClaudeInstallation,
    mut antigravity: AntigravityInstallation,
    other_antigravity: Vec<AntigravityInstallation>,
    requested: Option<(&str, &str)>,
    pre_discovered_codex_store_roots: Option<Vec<PathBuf>>,
    pre_discovered_claude_store_roots: Option<Vec<PathBuf>>,
    mut preview: impl FnMut(&AllAppsScanReport, &[&str]),
) -> Result<AllAppsScanReport, WorkbenchError> {
    // Public scans and background compatibility scans resolve preferences
    // under the same non-blocking leases as publication. A track change
    // already owns its client's write guard, and never takes these reads.
    let selections = if inspect_backups && requested.is_none() {
        Some([
            coordinator.hold_selection("codex")?,
            coordinator.hold_selection("claude")?,
            coordinator.hold_selection("antigravity")?,
        ])
    } else {
        None
    };
    // Merge persisted custom portable installations (strictly read-only on scan!)
    // so custom portable copies created via IPC survive refreshes and restarts.
    let mut persisted_codex_targets: Vec<InstallTargetFiles> = Vec::new();
    let mut persisted_claude_targets: Vec<InstallTargetFiles> = Vec::new();
    let registered = coordinator
        .load_registered_portable_installations_checked()
        .unwrap_or_else(|err| {
            codex
                .notes
                .push(format!("自定义便携目录清单读取异常：{err}"));
            Vec::new()
        });
    for entry in &registered {
        if entry.app == "claude" {
            if let Some(target) = claude::portable_target(coordinator, entry) {
                persisted_claude_targets.push(target);
            }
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
    // 2. The selected physical copy, or the latest registered portable by default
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
    let discovered_codex_store_roots = pre_discovered_codex_store_roots.unwrap_or_else(|| {
        coordinator
            .signature_verifier_for("codex")
            .discover_store_package_roots("OpenAI.Codex")
    });
    let (best_codex_msix_root, codex_msix_package_version) = newest_store_package(
        originally_detected_msix_root.iter().chain(
            discovered_codex_store_roots
                .iter()
                .filter(|_| originally_detected_msix_root.is_none()),
        ),
    );
    let codex_msix_install_root = best_codex_msix_root.map(|p| p.display().to_string());
    // A registered portable copy can take precedence below. Preserve the
    // system app's own release separately from that copy and the package ID.
    let codex_msix_app_version =
        best_codex_msix_root.and_then(crate::store_upgrade::codex_msix_app_version);

    let codex_preference = tracks::preference(coordinator, "codex", requested);
    let copies = tracks::codex_copies(&persisted_codex_targets, originally_detected_codex.as_ref());
    let selected_custom = copies
        .iter()
        .find(|copy| pending_recovery_keys.contains(&copy.key))
        .or_else(|| {
            copies
                .iter()
                .find(|copy| codex_preference.as_ref() == Some(&copy.track))
        })
        .map(|copy| copy.target)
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

    let mut codex_install_options = tracks::select_codex(
        &mut codex,
        best_codex_msix_root,
        codex_msix_app_version.as_deref(),
        codex_preference.as_deref(),
        !pending_recovery_keys.is_empty(),
    );
    tracks::identify_codex_copies(
        &mut codex_install_options,
        copies,
        codex_preference.as_deref(),
    );
    let codex_portable_package_version = codex_install_options
        .iter()
        .filter(|option| option.install_kind == "portable")
        .min_by_key(|option| !option.active)
        .and_then(|option| read_appx_manifest_version(Path::new(&option.install_root)));
    if let Some(("codex", track)) = requested {
        let macos_bundle = cfg!(target_os = "macos") && track.starts_with("macos-");
        if !macos_bundle
            && !codex_install_options.iter().any(|option| {
                option.active
                    && option.track == track
                    && (option.install_kind == "msix-store"
                        || option
                            .exe_path
                            .as_deref()
                            .is_some_and(|path| Path::new(path).is_file()))
            })
        {
            // A stale or ambiguous picker must not even change PathGuard's
            // active inventory before the caller rejects the switch.
            return Err(WorkbenchError::precondition(
                "所选副本不可用或正在恢复，请重新扫描。",
            ));
        }
    }
    // Selection moves the chosen copy into the active slot. Keep the original
    // identities for WAL recovery, including the formerly active installation.
    let other_targets = std::iter::once(&antigravity)
        .chain(&other_antigravity)
        .filter(|copy| {
            copy.detected
                && (copy.install_kind.starts_with("windows-")
                    || copy.install_kind.starts_with("linux-"))
        })
        .filter_map(|copy| {
            scan_target(
                "antigravity",
                copy.install_root.as_deref(),
                copy.asar_path.as_deref(),
                None,
                None,
            )
        })
        .collect::<Vec<_>>();
    let mut antigravity_install_options = tracks::select_antigravity(
        &mut antigravity,
        other_antigravity,
        tracks::preference(coordinator, "antigravity", requested).as_deref(),
    );

    let claude::Selection {
        snapshot:
            ClaudeTrackSnapshot {
                mut claude,
                capability: _,
                client_versions: _,
                mut claude_install_options,
                claude_msix_install_root,
                claude_msix_package_version,
                claude_msix_app_version,
            },
        official: originally_detected_claude_official,
        store_roots: claude_store_roots,
    } = claude::select(
        coordinator,
        claude,
        pre_discovered_claude_store_roots,
        &persisted_claude_targets,
        read_preferred_claude_track(&coordinator.shared_state).as_deref(),
    );

    if cfg!(target_os = "macos") {
        // Resolve the physical copy before registering writable roots or
        // inspecting backups. The two Applications folders share preferences.
        for (app, kind, root, asar, options) in [
            (
                "codex",
                &codex.install_kind,
                &mut codex.install_root,
                &mut codex.asar_path,
                &mut codex_install_options,
            ),
            (
                "claude",
                &claude.install_kind,
                &mut claude.install_root,
                &mut claude.app_asar_path,
                &mut claude_install_options,
            ),
            (
                "antigravity",
                &antigravity.install_kind,
                &mut antigravity.install_root,
                &mut antigravity.asar_path,
                &mut antigravity_install_options,
            ),
        ] {
            if kind != "macos-app" {
                continue;
            }
            *options = macos::options(
                app,
                tracks::preference(coordinator, app, requested).as_deref(),
            );
            if let Some(active) = options.iter().find(|option| option.active) {
                *root = Some(active.install_root.clone());
                *asar = Some(
                    Path::new(&active.install_root)
                        .join("Contents/Resources/app.asar")
                        .display()
                        .to_string(),
                );
            }
        }
        if claude.install_kind == "macos-app" {
            claude.frontend_asar_path = claude
                .install_root
                .as_deref()
                .map(|root| Path::new(root).join("Contents/Resources/ion-dist.asar"))
                .filter(|path| {
                    path.is_file() && !fs_guard::is_symlink_or_reparse(path).unwrap_or(true)
                })
                .map(|path| path.display().to_string());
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
        claude::active_target(&claude),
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
            read_only: matches!(
                kind.as_str(),
                "msix-store" | "linux-system" | "linux-appimage"
            ),
        })
    })
    .collect();
    let mut all_targets: Vec<InstallTargetFiles> = targets.iter().flatten().cloned().collect();

    extend_inventory(
        &mut roots,
        &mut all_targets,
        persisted_codex_targets
            .into_iter()
            .chain(persisted_claude_targets)
            .chain(originally_detected_codex)
            .chain(originally_detected_claude_official)
            .chain(other_targets)
            .chain(macos::inactive_targets("codex", &codex_install_options))
            .chain(macos::inactive_targets("claude", &claude_install_options))
            .chain(macos::inactive_targets(
                "antigravity",
                &antigravity_install_options,
            )),
        originally_detected_msix_root
            .into_iter()
            .chain(discovered_codex_store_roots)
            .map(|p| ("codex", p))
            .chain(claude_store_roots.into_iter().map(|p| ("claude", p))),
    );

    #[cfg(target_os = "linux")]
    for root in roots.iter_mut().filter(|r| r.app == "antigravity") {
        root.read_only |= adapter_antigravity::linux_install::kind(&root.path) != "linux-portable";
    }
    let client_versions = versions::inventory(
        coordinator,
        &roots,
        &all_targets,
        &registered,
        &[
            versions::Client {
                app: crate::TargetApp::Codex,
                active: codex.install_root.as_deref(),
                kind: &codex.install_kind,
                options: &codex_install_options,
            },
            versions::Client {
                app: crate::TargetApp::Claude,
                active: claude.install_root.as_deref(),
                kind: &claude.install_kind,
                options: &claude_install_options,
            },
            versions::Client {
                app: crate::TargetApp::Antigravity,
                active: antigravity.install_root.as_deref(),
                kind: &antigravity.install_kind,
                options: &antigravity_install_options,
            },
        ],
    );
    if let Some((app, track)) = requested {
        let options = match app {
            "codex" => &codex_install_options,
            "claude" => &claude_install_options,
            "antigravity" => &antigravity_install_options,
            _ => return Err(WorkbenchError::precondition("未知客户端。")),
        };
        if !options.iter().any(|o| o.active && o.track == track) {
            return Err(WorkbenchError::precondition(
                "所选安装位置已变化，请重新扫描。",
            ));
        }
        // A switch is not authorized to republish any other client's roots.
        roots.retain(|root| root.app == app);
        all_targets.retain(|target| target.app == app);
        coordinator
            .path_guard
            .set_app_scan(app, roots, all_targets)?;
    } else {
        coordinator.path_guard.set_scan(roots, all_targets)?;
    }
    // A slow backup probe or a progress callback must not block selection.
    drop(selections);
    let [(cv, cp), (lv, lp), (av, ap)] = std::thread::scope(|scope| {
        let inputs = [
            (codex.asar_path.as_deref(), codex.install_root.as_deref()),
            (
                claude
                    .app_asar_path
                    .as_deref()
                    .or(claude.frontend_asar_path.as_deref()),
                claude.install_root.as_deref(),
            ),
            (
                antigravity.asar_path.as_deref(),
                antigravity.install_root.as_deref(),
            ),
        ];
        let probes = [0, 1, 2].map(|i| {
            let (asar, root) = inputs[i];
            let app = targets[i]
                .as_ref()
                .filter(|_| inspect_backups)
                .map(|t| t.app.as_str());
            scope.spawn(move || scan_metadata(asar, root, app))
        });
        probes.map(|p| p.join().unwrap_or_default())
    });
    codex.app_version = cv;
    claude::attach_metadata(&mut claude, &mut claude_install_options, lv, lp);
    antigravity.app_version = av;
    codex.has_backup = false;
    codex.localized = false;
    codex.portal_installed = cp;
    antigravity.has_backup = false;
    antigravity.localized = false;
    antigravity.portal_installed = ap;
    let codex_protocol_exe = if codex.install_kind == "portable" {
        codex
            .install_root
            .as_deref()
            .map(|r| Path::new(r).join(crate::CODEX_LAUNCHER_EXE_NAME))
            .filter(|p| p.is_file())
            .map(|p| p.display().to_string())
            .or_else(|| codex.exe_path.clone())
    } else {
        codex.exe_path.clone()
    };
    let codex_protocol_status = if codex.detected {
        coordinator
            .host_integration
            .probe_protocol("codex", codex_protocol_exe.as_deref())
    } else {
        None
    };
    let claude_protocol_status = if claude.detected {
        coordinator
            .host_integration
            .probe_protocol("claude", claude.exe_path.as_deref())
            .map(|s| ClaudeProtocolStatus::from(&s))
    } else {
        None
    };
    let ag_exe_for_protocol = antigravity
        .install_root
        .as_deref()
        .map(|r| Path::new(r).join("Antigravity.exe"))
        .filter(|p| p.is_file())
        .map(|p| p.display().to_string());
    let antigravity_protocol_status = if antigravity.detected {
        coordinator
            .host_integration
            .probe_protocol("antigravity", ag_exe_for_protocol.as_deref())
    } else {
        None
    };
    let mut report = AllAppsScanReport {
        capabilities: Vec::new(),
        client_versions,
        scanned_at: Utc::now().to_rfc3339(),
        os: std::env::consts::OS.to_string(),
        arch: crate::installer_trust::system_architecture().to_string(),
        macos_pending_handoffs: if cfg!(target_os = "macos") {
            ["codex", "claude", "antigravity"]
                .into_iter()
                .filter(|client| {
                    installer::native_installer::pending_desktop_handoff(
                        &coordinator.shared_state,
                        client,
                    )
                    .unwrap_or(false)
                })
                .map(str::to_owned)
                .collect()
        } else {
            Vec::new()
        },
        codex,
        codex_install_options,
        codex_msix_package_version,
        codex_msix_app_version,
        codex_portable_package_version,
        codex_msix_install_root,
        codex_protocol_status,
        claude,
        claude_msix_package_version,
        claude_msix_app_version,
        claude_msix_install_root,
        claude_install_options,
        claude_protocol_status,
        antigravity,
        antigravity_install_options,
        antigravity_protocol_status,
    };
    let names = ["codex", "claude", "antigravity"];
    let mut pending: Vec<_> = names
        .iter()
        .copied()
        .zip(&targets)
        .filter_map(|(name, t)| t.as_ref().map(|_| name))
        .collect();
    report.capabilities = capabilities::for_scan(&report);
    preview(&report, &pending);
    if !inspect_backups {
        return Ok(report);
    }
    #[cfg(any(windows, unix))]
    coordinator
        .scan_digests
        .load_once(coordinator.shared_state.base_dir());
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::channel();
        for (i, target) in targets.iter().enumerate() {
            let Some(target) = target else { continue };
            let tx = tx.clone();
            scope.spawn(move || {
                let _ = tx.send((i, probe_backup(coordinator, target)));
            });
        }
        drop(tx);
        for (i, outcome) in rx {
            let (portal, version) = match i {
                0 => (
                    report.codex.portal_installed,
                    report.codex.app_version.as_deref(),
                ),
                1 => (
                    report.claude.portal_installed,
                    report.claude.app_version.as_deref(),
                ),
                _ => (
                    report.antigravity.portal_installed,
                    report.antigravity.app_version.as_deref(),
                ),
            };
            let (available, localized, notes) = match i {
                0 => (
                    &mut report.codex.has_backup,
                    &mut report.codex.localized,
                    &mut report.codex.notes,
                ),
                1 => (
                    &mut report.claude.has_backup,
                    &mut report.claude.localized,
                    &mut report.claude.notes,
                ),
                _ => (
                    &mut report.antigravity.has_backup,
                    &mut report.antigravity.localized,
                    &mut report.antigravity.notes,
                ),
            };
            attach_backup(outcome, available, localized, notes);
            if portal && *localized {
                *localized = targets[i]
                    .as_ref()
                    .is_some_and(|target| coordinator.portal_has_language(target, version));
            }

            pending.retain(|name| *name != names[i]);
            report.capabilities = capabilities::for_scan(&report);
            if !pending.is_empty() {
                preview(&report, &pending);
            }
        }
    });

    // Keep only a public summary in memory. A scan (including a manual
    // refresh) has no authority to create a state directory or audit file.
    *coordinator
        .last_scan_summary
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(AuditRecord {
        timestamp: report.scanned_at.clone(),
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
            "{}扫描完成，Codex={} / Claude={} / Antigravity={}",
            if manual { "手动" } else { "自动" },
            report.codex.detected,
            report.claude.detected,
            report.antigravity.detected
        ),
    });

    Ok(report)
}

pub fn save_scan_summary(
    coordinator: &crate::coordinator::OperationCoordinator,
) -> Result<(), WorkbenchError> {
    let record = coordinator
        .last_scan_summary
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or_else(|| WorkbenchError::precondition("请先完成一次扫描。"))?;
    coordinator.audit_store.try_push(record)?;
    #[cfg(any(windows, unix))]
    coordinator.scan_digests.flush();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_antigravity_inventory_retains_nonselected_asar_and_plugin_only_restore() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let guard = crate::path_guard::PathGuard::empty();
        guard.allow_root(&base).unwrap();
        let coordinator = crate::coordinator::OperationCoordinator::new(
            tx_engine::SharedStateRoot::with_base_dir(base.join("state")),
            guard,
            crate::audit_store::AuditStore::open(base.join("audit.jsonl")),
            "fixture",
        );
        let empty = serde_json::json!({
            "detected":false,"installKind":"not-found","hasBackup":false,"cliDetected":false,
            "portableRecommended":false,"hasStaleApiKeyHelper":false,"cacheDirsFound":0,"notes":[]
        });
        let copy = |kind: &str, root: &Path| -> AntigravityInstallation {
            std::fs::create_dir_all(root.join("resources")).unwrap();
            let asar = root.join("resources/app.asar");
            let mut builder = asar_core::fixture::AsarFixtureBuilder::new();
            builder.with_package_version("antigravity", "2.38.0");
            builder.write_to_disk(&asar).unwrap();
            serde_json::from_value(serde_json::json!({
                "detected":true,"installKind":kind,"installRoot":root,
                "asarPath":asar,"hasBackup":false,"cacheDirsFound":0,"notes":[]
            }))
            .unwrap()
        };
        let user = base.join("Programs/Antigravity");
        let system = base.join("Program Files/Antigravity");
        let mut report = scan_results_inner(
            &coordinator,
            false,
            false,
            serde_json::from_value(empty.clone()).unwrap(),
            serde_json::from_value(empty).unwrap(),
            copy("windows-user", &user),
            vec![copy("windows-system", &system)],
            Some(("antigravity", "windows-system")),
            Some(Vec::new()),
            Some(Vec::new()),
            |_, _| {},
        )
        .unwrap();
        assert_eq!(report.antigravity_install_options.len(), 2);
        coordinator
            .require_active_root("antigravity", &system)
            .unwrap();
        assert!(coordinator
            .path_guard
            .installation_by_asar("antigravity", &user.join("resources/app.asar"))
            .is_ok());
        assert!(coordinator
            .require_active_root("antigravity", &user)
            .is_err());
        assert!(!base.join("state").exists());
        report.antigravity.has_backup = true;
        report.antigravity.portal_installed = true;
        report.antigravity.localized = false;
        let capabilities = capabilities::for_scan(&report);
        let ag = capabilities
            .iter()
            .find(|c| c.app == crate::TargetApp::Antigravity)
            .unwrap();
        assert!(ag.can_restore && !ag.can_disable_language);
    }

    #[test]
    fn startup_and_manual_scans_are_read_only_until_the_user_records_a_summary() {
        let base = std::env::temp_dir().join(format!(
            "cca-startup-scan-{}-{}",
            std::process::id(),
            Utc::now().timestamp_micros()
        ));
        let coordinator = crate::coordinator::OperationCoordinator::new(
            tx_engine::SharedStateRoot::with_base_dir(base.join("shared")),
            crate::path_guard::PathGuard::empty(),
            crate::audit_store::AuditStore::open(base.join("audit.jsonl")),
            crate::default_flavor_id(),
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
        assert!(coordinator.audit_store.list().unwrap().is_empty());
        assert!(!base.exists());
        save_scan_summary(&coordinator).unwrap();
        assert_eq!(coordinator.audit_store.list().unwrap()[0].action, "scan");
        assert!(!base.join("shared").exists());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn store_scan_prefers_known_numeric_versions_and_keeps_unversioned_fallback() {
        let temp = tempfile::tempdir().unwrap();
        let write = |name: &str, version: &str| {
            let root = temp.path().join(name);
            std::fs::create_dir(&root).unwrap();
            std::fs::write(
                root.join("AppxManifest.xml"),
                format!("<Package><Identity Version = '{version}'/></Package>"),
            )
            .unwrap();
            root
        };
        let latest = write("latest", "1.10.0.0");
        let older = write("older", "1.9.0.0");
        let invalid = write("invalid", "unknown");
        let missing = temp.path().join("missing");
        assert_eq!(
            newest_store_package([&latest, &missing, &older, &invalid].into_iter()),
            (Some(latest.as_path()), Some("1.10.0.0".into()))
        );
        assert_eq!(
            newest_store_package([&invalid, &missing].into_iter()),
            (Some(missing.as_path()), None)
        );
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

#[test]
fn native_msix_tie_break_is_independent_of_input_and_preserves_version_priority() {
    let tmp = tempfile::tempdir().unwrap();
    let make = |arch: &str, ver: &str| {
        let path = tmp.path().join(format!("Claude_{ver}_{arch}__fixture"));
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("AppxManifest.xml"),format!(r#"<Package><Identity Name="Claude" Version="{ver}" ProcessorArchitecture="{arch}"/></Package>"#)).unwrap();
        path
    };
    let x = make("x64", "8.0.0.0");
    let a = make("arm64", "8.0.0.0");
    let newer = make("arm64", "9.0.0.0");
    let expected = if crate::installer_trust::system_architecture() == "aarch64" {
        &a
    } else {
        &x
    };
    for candidates in [[&x, &a], [&a, &x]] {
        assert_eq!(
            newest_store_package(candidates.into_iter()).0,
            Some(expected.as_path())
        );
    }
    assert_eq!(
        newest_store_package([&x, &newer].into_iter()).0,
        Some(newer.as_path())
    );
}
