//! Shared preflight checks for preview and execution.
//! SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use tx_engine::{journal::discover_pending_journals_readonly, TargetLockGuard};

fn overlaps(a: &Path, b: &Path) -> bool {
    path_contains_or_equals(a, b) || path_contains_or_equals(b, a)
}

// Some legacy portable installations are direct children of the profile.
// Never treat nested project/session directories as portable installations.
pub(crate) fn portable_child(app: TargetApp, profile: &Path, path: &Path) -> bool {
    let names: &[&str] = match app {
        TargetApp::Codex => &["Codex.exe", "ChatGPT.exe"],
        TargetApp::Claude => &["Claude.exe"],
        TargetApp::Antigravity => return false,
    };
    // The installation record may use the long Windows path while the profile
    // uses an 8.3 alias. Check the physical parent and the expanded leaf name
    // so an alias can never bypass the protected directory list below.
    if path
        .parent()
        .is_none_or(|parent| is_symlink_or_reparse(parent).unwrap_or(true))
    {
        return false;
    }
    let (Ok(profile), Ok(path)) = (
        tx_engine::checked_path(profile),
        tx_engine::checked_path(path),
    ) else {
        return false;
    };
    if path.parent() != Some(profile.as_path()) {
        return false;
    }
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    !matches!(
        name.as_str(),
        "projects"
            | "sessions"
            | "archived_sessions"
            | "file-history"
            | "todos"
            | "session-env"
            | "skills"
            | "plugins"
            | "worktrees"
            | "memories"
            | "cache"
    ) && names.iter().any(|exe| {
        [path.join(exe), path.join("app").join(exe)]
            .iter()
            .any(|f| f.is_file() && !is_symlink_or_reparse(f).unwrap_or(true))
    })
}

fn package_has_container(dirs: &HostDirs, name: &str) -> bool {
    let Some(local) = &dirs.local_app_data else {
        return true;
    };
    let Some((package, _)) = name.split_once('_') else {
        return true;
    };
    let Some((_, publisher)) = name.rsplit_once('_') else {
        return true;
    };
    local
        .join("Packages")
        .join(format!("{package}_{publisher}"))
        .try_exists()
        .unwrap_or(true)
}

// Only protect homes covered by the actual, filtered deletion plan. An
// unrelated desktop copy or cache-only request does not consume a profile.
fn configured_claude_home(dirs: &HostDirs) -> Option<PathBuf> {
    dirs.from_system
        .then(crate::coordinator::connections::claude_code_home)
        .flatten()
}

pub(super) fn profile_targets_in(
    dirs: &HostDirs,
    items: &[DeepCleanPlanItem],
    configured: Option<&Path>,
) -> Result<Vec<PathBuf>, WorkbenchError> {
    let mut targets = Vec::new();
    let custom = configured.filter(|home| home.is_absolute());
    let contains_home =
        |root: &Path| custom.is_some_and(|home| path_contains_or_equals(root, home));
    let protected = || {
        WorkbenchError::precondition(
            "清理范围包含 Claude Code 配置目录，请取消相应项目或先迁移配置。",
        )
    };
    let covered_by_l4 = items.iter().any(|item| {
        item.will_remove
            && item.category == DeepCleanCategory::L4UserData
            && item.kind == DeepCleanItemKind::Directory
            && contains_home(Path::new(&item.target))
    });
    for item in items.iter().filter(|item| item.will_remove) {
        // Compare in one direction only: a cache inside a profile is fine,
        // but an entire profile inside a cache needs explicit L4 authority.
        let path = Path::new(&item.target);
        let directory = match item.kind {
            DeepCleanItemKind::Directory => Some(path),
            DeepCleanItemKind::NativeUninstaller => path.parent(),
            _ => None,
        };
        if directory.is_some_and(contains_home)
            && match item.category {
                DeepCleanCategory::L1AppBody | DeepCleanCategory::L2ToolState => true,
                DeepCleanCategory::L3CachesAndVm | DeepCleanCategory::L3SessionAndTraces => {
                    !covered_by_l4
                }
                DeepCleanCategory::L4UserData => false,
            }
        {
            return Err(protected());
        }
        if item.category == DeepCleanCategory::L4UserData
            && item.kind == DeepCleanItemKind::Directory
        {
            targets.push(PathBuf::from(&item.target));
        }
        // A Store wizard also removes virtualized profiles which might not
        // be among the individual filesystem candidates. Never turn these
        // extra lock targets into deletion items.
        if item.kind == DeepCleanItemKind::MsixPackage
            && platform::msix_package_matches_app(TargetApp::Claude, &item.target)
        {
            let Some(local) = dirs.local_app_data.as_ref() else {
                return Err(WorkbenchError::precondition(
                    "无法核实商店应用的配置目录，请确认本地应用数据目录可用后重新扫描。",
                ));
            };
            let Some((name, tail)) = item.target.split_once('_') else {
                continue;
            };
            let publisher = tail.rsplit('_').next().unwrap_or_default();
            if !["Claude", "Anthropic.Claude"]
                .iter()
                .any(|value| name.eq_ignore_ascii_case(value))
                || publisher.is_empty()
                || !publisher.bytes().all(|b| b.is_ascii_alphanumeric())
            {
                return Err(WorkbenchError::precondition("无法核实商店应用的配置目录。"));
            }
            let package = local.join("Packages").join(format!("{name}_{publisher}"));
            if contains_home(&package) && !covered_by_l4 {
                return Err(protected());
            }
            let cache = package.join("LocalCache");
            for scope in ["Local", "Roaming"] {
                targets.push(cache.join(scope).join("Claude-3p"));
            }
        }
    }
    // A CLAUDE_CONFIG_DIR nested inside a selected parent owns a separate
    // physical lock and recovery ledger. Its presence never authorizes
    // cleaning an additional directory.
    if let Some(custom) = custom {
        if targets
            .iter()
            .any(|root| path_contains_or_equals(root, custom))
            && !targets.iter().any(|root| root == custom)
        {
            tx_engine::checked_path(custom)?;
            targets.push(custom.to_path_buf());
        }
    }
    Ok(targets)
}

pub(super) fn check_pending_connections(state: &Path) -> Result<(), WorkbenchError> {
    use ::connections::{require_no_pending_switch, Client};
    if !tx_engine::checked_path(state)?.try_exists()? {
        return Ok(());
    }
    for client in [
        Client::ClaudeCode,
        Client::ClaudeDesktop,
        Client::Codex,
        Client::Antigravity,
    ] {
        require_no_pending_switch(state, client).map_err(|_| {
            WorkbenchError::precondition(
                "配置目录仍有待恢复的连接、档案或会话迁移，或无法确认其状态。请先完成恢复再清理。",
            )
        })?;
    }
    Ok(())
}

pub(super) fn preview_profiles_in(
    dirs: &HostDirs,
    items: &[DeepCleanPlanItem],
    configured: Option<&Path>,
) -> Result<(), WorkbenchError> {
    let shared = tx_engine::SharedStateRoot::with_base_dir(dirs.shared_state_base.clone());
    for home in profile_targets_in(dirs, items, configured)? {
        let (_, state) = shared.install_dir_for(&home)?;
        check_pending_connections(&state)?;
    }
    Ok(())
}

pub(super) fn conflicts(
    app: TargetApp,
    dirs: &HostDirs,
    selection: &DeepCleanSelection,
    items: &[DeepCleanPlanItem],
) -> Vec<String> {
    let mut reasons = Vec::new();
    if let Err(error) = preview_profiles_in(dirs, items, configured_claude_home(dirs).as_deref()) {
        reasons.push(error.message);
    }
    if dirs.is_macos() {
        if selection.include_l3_credentials {
            reasons.push(macos::KEYCHAIN_NOTICE.into());
        }
        if selection.include_l3_registry_and_shortcuts {
            reasons.push("macOS 不支持清理 Windows 注册表或快捷方式，请重新选择。".into());
        }
        if selection.mode == DeepCleanMode::UninstallAndClean {
            let selected = selection.selected_l1_targets.as_deref().unwrap_or_default();
            let bundles: Vec<_> = items
                .iter()
                .filter(|i| i.category == DeepCleanCategory::L1AppBody)
                .collect();
            if selected.is_empty()
                || selected.iter().any(|id| {
                    !id.starts_with("macos:")
                        || !bundles.iter().any(|i| {
                            i.will_remove
                                && i.kind == DeepCleanItemKind::Directory
                                && i.body_group.as_ref() == Some(id)
                        })
                })
            {
                reasons.push("请在扫描清单中逐项选择已核实的应用。无法确认身份的应用请在 Finder 中核对后手动移到废纸篓。".into());
            }
            if bundles.iter().any(|i| !i.will_remove)
                && (selection.include_l3_caches_and_vm
                    || selection.include_l3_session_and_traces
                    || selection.include_l4_user_data)
            {
                reasons.push(
                    "其他副本共用客户端数据。请取消缓存、登录状态和个人数据清理，或单独执行清理。"
                        .into(),
                );
            }
        }
    }
    let profiles = roots::profile_roots(dirs);
    let kept: Vec<_> = items
        .iter()
        .filter(|i| {
            !i.will_remove
                && i.category == DeepCleanCategory::L1AppBody
                && i.kind != DeepCleanItemKind::MsixPackage
        })
        .map(|i| Path::new(&i.target))
        .collect();
    for item in items.iter().filter(|i| i.will_remove) {
        let path = Path::new(&item.target);
        if item.kind == DeepCleanItemKind::MsixPackage {
            if !selection.include_l4_user_data && package_has_container(dirs, &item.target) {
                reasons.push("商店版卸载可能同时移除系统包内的本地对话和配置。当前无法保证保留，请取消选择商店版。".into());
            }
            continue;
        }
        if !is_filesystem_kind(item.kind) && item.kind != DeepCleanItemKind::NativeUninstaller {
            continue;
        }
        if item.category == DeepCleanCategory::L2ToolState {
            let proof = path
                .file_name()
                .is_some_and(|n| n == installer::uninstall::PROVENANCE);
            if (proof && item.kind != DeepCleanItemKind::File)
                || (!proof && item.kind != DeepCleanItemKind::Directory)
            {
                reasons.push("工具状态的文件类型已变更，请先核对备份、事务目录及来源记录。".into());
            }
        }
        if let Some(other) = kept
            .iter()
            .find(|other| path_contains_or_equals(path, other))
        {
            reasons.push(format!(
                "清理范围覆盖了要保留的程序（{}），请取消对应的清理项。",
                other.display()
            ));
        }
        if dirs.protected_roots.iter().any(|p| overlaps(path, p))
            || (item.category != DeepCleanCategory::L2ToolState
                && overlaps(path, &dirs.shared_state_base))
        {
            reasons.push(format!(
                "清理范围与其他安装、配置或管理器状态重叠，已阻止清理（{}）。",
                item.target
            ));
        }
        if item.category == DeepCleanCategory::L1AppBody {
            let portable = item
                .body_group
                .as_deref()
                .is_some_and(|g| g.starts_with("portable:"));
            let app_profile = dirs
                .home_dir
                .as_ref()
                .map(|home| home.join(format!(".{}", app_name(app))));
            if profiles.iter().any(|p| overlaps(path, p))
                && !(portable
                    && app_profile.is_some_and(|profile| portable_child(app, &profile, path)))
            {
                reasons.push(format!(
                    "应用目录与用户数据重叠，无法安全区分对话和程序（{}）。",
                    item.target
                ));
            }
            if portable && item.kind == DeepCleanItemKind::Directory {
                if let Err(err) =
                    installer::portable_publish::ensure_no_unowned_files(path, app_name(app))
                {
                    reasons.push(err.to_string());
                }
            }
        }
    }
    reasons.sort();
    reasons.dedup();
    reasons
}

fn check_state(state: &Path) -> Result<(), WorkbenchError> {
    installer::cli_manager::require_no_pending_cli_install(state)?;
    if tx_engine::has_pending_backup_work(state)? {
        return Err(WorkbenchError::precondition(
            "目标目录有未结算的备份操作，请先完成恢复再清理。",
        ));
    }
    for name in [
        "uninstall-tx.json",
        "dir-publish.json",
        "portable-staging.json",
        "active-shared-tx.json",
    ] {
        if state.join(name).try_exists()? {
            return Err(WorkbenchError::precondition(
                "存在未完成的安装、卸载或配置操作，请先恢复再清理。",
            ));
        }
    }
    if discover_pending_journals_readonly(state)?
        .iter()
        .any(|j| j.is_blocking())
    {
        return Err(WorkbenchError::precondition(
            "安装仍有待恢复的事务，请先完成恢复再清理。",
        ));
    }
    Ok(())
}

// Hold the same locks used by installation, localization and managed uninstall.
// Only reviewed tool state can be removed, never the live WAL or lock directory.
pub(super) fn lock_targets(
    coord: &OperationCoordinator,
    dirs: &HostDirs,
    plan: &DeepCleanPlan,
    tx: &str,
) -> Result<Vec<TargetLockGuard>, WorkbenchError> {
    lock_targets_in(
        coord,
        dirs,
        plan,
        tx,
        configured_claude_home(dirs).as_deref(),
    )
}

pub(super) fn lock_targets_in(
    coord: &OperationCoordinator,
    dirs: &HostDirs,
    plan: &DeepCleanPlan,
    tx: &str,
    configured: Option<&Path>,
) -> Result<Vec<TargetLockGuard>, WorkbenchError> {
    let mut targets = profile_targets_in(dirs, &plan.items, configured)?;
    // Gateway recovery is journaled under the desktop copy, including
    // when the user selected only shared traces or profile data.
    if plan.app == TargetApp::Antigravity
        && plan
            .items
            .iter()
            .any(|item| item.will_remove && item.category > DeepCleanCategory::L2ToolState)
    {
        targets.extend(
            dirs.managed_install_roots
                .iter()
                .chain(&dirs.detected_install_roots)
                .cloned(),
        );
    }
    for item in plan.items.iter().filter(|i| i.will_remove) {
        let path = Path::new(&item.target);
        match item.category {
            DeepCleanCategory::L1AppBody if item.kind == DeepCleanItemKind::Directory => {
                targets.push(path.to_owned())
            }
            DeepCleanCategory::L1AppBody if item.kind == DeepCleanItemKind::NativeUninstaller => {
                let root = path
                    .parent()
                    .ok_or_else(|| WorkbenchError::precondition("卸载程序目录无效。"))?;
                targets.push(root.to_owned());
                targets.extend(
                    dirs.detected_install_roots
                        .iter()
                        .filter(|copy| path_contains_or_equals(root, copy))
                        .cloned(),
                );
            }
            DeepCleanCategory::L2ToolState => {
                let root = dirs
                    .managed_install_roots
                    .iter()
                    .chain(&dirs.detected_install_roots)
                    .find(|root| {
                        coord
                            .shared_state
                            .install_dir_for(root)
                            .is_ok_and(|(_, state)| Some(state.as_path()) == path.parent())
                    })
                    .ok_or_else(|| {
                        WorkbenchError::precondition("无法确认工具状态对应的安装目录。")
                    })?;
                targets.push(root.clone());
            }
            _ => {}
        }
    }
    let locks =
        coord
            .shared_state
            .acquire_ordered_locks(&targets, &coord.flavor_id, tx, "deep-clean")?;
    for lock in &locks {
        check_state(lock.install_state_dir())?;
        check_pending_connections(lock.install_state_dir())?;
    }
    Ok(locks)
}
