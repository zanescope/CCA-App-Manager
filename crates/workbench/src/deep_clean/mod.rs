//! Unified tri-client (Claude / Codex / Antigravity) deep uninstaller & residual trace cleaner.
//!
//! Supports BOTH:
//! - `UninstallAndClean`: invokes official/MSIX/managed uninstallers (L1) plus selected trace tiers.
//! - `CleanTracesOnly`: preserves app binaries while safely purging caches/VM bundles (L3),
//!   session/cookie/identity/HKCU/shortcut/credential traces (L3+), or full user data (L4).
//!
//! Security guarantees:
//! - Strictly read-only dry-run preview with deterministic SHA-256 `plan_digest` binding.
//! - Zero arbitrary frontend paths: every candidate is derived exclusively by the backend from
//!   fixed OS user-profile roots and exact per-client allowlists.
//! - Mandatory running-process blocking guard before touching any file, registry key, or uninstaller.
//! - Non-following symlink/reparse cleanup (`remove_path_safely_no_follow`) so external symlink
//!   targets (e.g. shared skills folders) can NEVER be traversed or deleted.
//! - Explicit second confirmation required for L4 user data (`confirm_l4_data_loss`).
//! - Durable audit log entry (`deep_clean_execute`) persisted for every run.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

mod macos;
mod native;
pub mod platform;
pub mod roots;
mod safety;
pub(crate) use safety::portable_child;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use fs_guard::is_symlink_or_reparse;
use i18n_pack::TargetApp;
use installer::{list_managed_installs, path_contains_or_equals};
use serde::{Deserialize, Serialize};
use tx_engine::{next_tx_id, retry_transient_fs, sha256_hex, AuditRecord};

use crate::coordinator::OperationCoordinator;
use crate::operation_guard::OperationPhase;
use crate::process_guard::{
    evaluate_running_processes_for_target, ActiveProcessInfo, ProcessCheckReport, ProcessProbe,
};
use crate::{ErrorCode, WorkbenchError};

use platform::{RealSystemTraceBackend, SystemTraceBackend};
use roots::{
    collect_protected_summaries, discover_filesystem_candidates, DiscoveredFsCandidate, HostDirs,
    CLAUDE_ACCOUNT_SCRUB_KEYS,
};

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum DeepCleanMode {
    UninstallAndClean,
    CleanTracesOnly,
}

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum DeepCleanCategory {
    L1AppBody,
    L2ToolState,
    L3CachesAndVm,
    L3SessionAndTraces,
    L4UserData,
}

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum DeepCleanItemKind {
    NativeUninstaller,
    MsixPackage,
    Directory,
    File,
    JsonAccountScrub,
    Shortcut,
    RegistryHkcu,
    Credential,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeepCleanProtectedSummary {
    pub label: String,
    pub detail: String,
    pub present: bool,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeepCleanSelection {
    pub mode: DeepCleanMode,
    pub include_l1_app_body: bool,
    pub include_l2_tool_state: bool,
    pub include_l3_caches_and_vm: bool,
    pub include_l3_session_and_traces: bool,
    pub include_l3_registry_and_shortcuts: bool,
    pub include_l3_credentials: bool,
    pub include_l4_user_data: bool,
    /// Mandatory explicit second-confirmation flag whenever `include_l4_user_data == true`.
    pub confirm_l4_data_loss: bool,
    /// Optional explicit allowlist of L1 app-body group IDs (e.g. `"official"`, `"store-msix"`,
    /// `"native:<path>"`, `"portable:<norm-path>"`, `"cli"`). Legacy clients may omit it for
    /// a single desktop installation. CLI and macOS always require explicit identities.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub selected_l1_targets: Option<Vec<String>>,
}

impl DeepCleanSelection {
    pub fn normalized_for_preview(&self) -> Self {
        let include_l1 = match self.mode {
            DeepCleanMode::CleanTracesOnly => false,
            DeepCleanMode::UninstallAndClean => self.include_l1_app_body,
        };
        let normalized_l1_targets = if include_l1 {
            self.selected_l1_targets.as_ref().map(|items| {
                let mut cleaned: Vec<String> = items
                    .iter()
                    .map(|s| body_group_key(s))
                    .filter(|s| !s.is_empty())
                    .collect();
                cleaned.sort();
                cleaned.dedup();
                cleaned
            })
        } else {
            None
        };
        Self {
            mode: self.mode,
            include_l1_app_body: include_l1,
            include_l2_tool_state: self.include_l2_tool_state,
            include_l3_caches_and_vm: self.include_l3_caches_and_vm,
            include_l3_session_and_traces: self.include_l3_session_and_traces,
            include_l3_registry_and_shortcuts: self.include_l3_registry_and_shortcuts,
            include_l3_credentials: self.include_l3_credentials,
            include_l4_user_data: self.include_l4_user_data,
            confirm_l4_data_loss: false,
            selected_l1_targets: normalized_l1_targets,
        }
    }

    fn selects(
        &self,
        category: DeepCleanCategory,
        kind: DeepCleanItemKind,
        body_group: Option<&str>,
    ) -> bool {
        match category {
            DeepCleanCategory::L1AppBody => {
                if self.mode != DeepCleanMode::UninstallAndClean || !self.include_l1_app_body {
                    return false;
                }
                match &self.selected_l1_targets {
                    None => body_group != Some("cli"),
                    Some(allowed) => body_group.is_some_and(|group| {
                        let needle = body_group_key(group);
                        allowed.iter().any(|entry| entry == &needle)
                    }),
                }
            }
            DeepCleanCategory::L2ToolState => self.include_l2_tool_state,
            DeepCleanCategory::L3CachesAndVm => self.include_l3_caches_and_vm,
            DeepCleanCategory::L3SessionAndTraces => match kind {
                DeepCleanItemKind::RegistryHkcu | DeepCleanItemKind::Shortcut => {
                    self.include_l3_registry_and_shortcuts
                }
                DeepCleanItemKind::Credential => self.include_l3_credentials,
                _ => self.include_l3_session_and_traces,
            },
            DeepCleanCategory::L4UserData => self.include_l4_user_data,
        }
    }
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeepCleanPlanItem {
    pub id: String,
    pub category: DeepCleanCategory,
    pub kind: DeepCleanItemKind,
    pub target: String,
    pub label: String,
    pub detail: String,
    pub bytes: u64,
    pub will_remove: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub body_group: Option<String>,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeepCleanPlan {
    pub app: TargetApp,
    pub mode: DeepCleanMode,
    pub effective_selection: DeepCleanSelection,
    pub installed_detected: bool,
    pub running_processes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub running_install_root: Option<String>,
    pub items: Vec<DeepCleanPlanItem>,
    pub protected_items: Vec<DeepCleanProtectedSummary>,
    pub advisories: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub blocking_reasons: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub interrupted_install_id: Option<String>,
    pub total_discovered_bytes: u64,
    pub total_remove_bytes: u64,
    pub remove_item_count: usize,
    pub l4_confirmation_required: bool,
    pub plan_digest: String,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeepCleanFailure {
    pub target: String,
    pub kind: DeepCleanItemKind,
    pub reason: String,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeepCleanExecutionReport {
    pub app: TargetApp,
    pub mode: DeepCleanMode,
    pub tx_id: String,
    pub removed_items: Vec<String>,
    pub launched_uninstallers: Vec<String>,
    pub failed_items: Vec<DeepCleanFailure>,
    pub preserved_l4_count: usize,
    pub freed_bytes: u64,
    pub backup_dir: Option<String>,
}

fn app_name(app: TargetApp) -> &'static str {
    match app {
        TargetApp::Codex => "codex",
        TargetApp::Claude => "claude",
        TargetApp::Antigravity => "antigravity",
    }
}

fn body_group_key(group: &str) -> String {
    if cfg!(unix) && group.starts_with("native:/") {
        group.to_owned()
    } else {
        group.trim().to_ascii_lowercase()
    }
}

fn normalized_key(target: &str) -> String {
    let stripped = if let Some(unc) = target.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(v) = target.strip_prefix(r"\\?\") {
        v.to_string()
    } else {
        target.to_string()
    };
    let raw = stripped.replace('\\', "/");
    #[cfg(windows)]
    {
        raw.trim_end_matches('/').to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        raw.trim_end_matches('/').to_string()
    }
}

fn is_filesystem_kind(kind: DeepCleanItemKind) -> bool {
    matches!(
        kind,
        DeepCleanItemKind::File | DeepCleanItemKind::Directory | DeepCleanItemKind::Shortcut
    )
}

fn compute_deduped_bytes(items: &[DeepCleanPlanItem], only_will_remove: bool) -> u64 {
    let fs_dirs: Vec<PathBuf> = items
        .iter()
        .filter(|i| (!only_will_remove || i.will_remove) && i.kind == DeepCleanItemKind::Directory)
        .map(|i| PathBuf::from(&i.target))
        .collect();

    let mut total = 0u64;
    for item in items {
        if only_will_remove && !item.will_remove {
            continue;
        }
        if !is_filesystem_kind(item.kind)
            || (only_will_remove
                && item
                    .body_group
                    .as_deref()
                    .is_some_and(|g| g.starts_with("macos:")))
        {
            // Moving a bundle to the Trash does not release disk space.
            continue;
        }
        let item_path = PathBuf::from(&item.target);
        let shadowed_by_parent = fs_dirs.iter().any(|dir| {
            normalized_key(&dir.to_string_lossy()) != normalized_key(&item.target)
                && path_contains_or_equals(dir, &item_path)
        });
        if !shadowed_by_parent {
            total = total.saturating_add(item.bytes);
        }
    }
    total
}

#[derive(Serialize)]
struct PlanDigestInput<'a> {
    app: TargetApp,
    selection: &'a DeepCleanSelection,
    items: Vec<(DeepCleanCategory, DeepCleanItemKind, String, bool, u64)>,
    uninstallers: &'a std::collections::BTreeMap<String, String>,
}

fn compute_plan_digest(
    app: TargetApp,
    selection: &DeepCleanSelection,
    items: &[DeepCleanPlanItem],
    uninstallers: &std::collections::BTreeMap<String, String>,
) -> String {
    let input = PlanDigestInput {
        app,
        selection,
        uninstallers,
        items: items
            .iter()
            .map(|i| {
                (
                    i.category,
                    i.kind,
                    normalized_key(&i.target),
                    i.will_remove,
                    if i.will_remove { i.bytes } else { 0 },
                )
            })
            .collect(),
    };
    let bytes = serde_json::to_vec(&input).unwrap_or_default();
    sha256_hex(&bytes)
}

struct PlannedInternal {
    plan: DeepCleanPlan,
    fs_candidates: Vec<DiscoveredFsCandidate>,
    process_error: Option<WorkbenchError>,
    uninstallers: std::collections::BTreeMap<String, String>,
}

fn desktop_root(item: &DeepCleanPlanItem) -> Option<&Path> {
    if item.category != DeepCleanCategory::L1AppBody || item.body_group.as_deref() == Some("cli") {
        return None;
    }
    let path = Path::new(&item.target);
    match item.kind {
        DeepCleanItemKind::NativeUninstaller => path.parent(),
        DeepCleanItemKind::Directory => Some(path),
        _ => None,
    }
}

fn check_processes(
    app: TargetApp,
    dirs: &HostDirs,
    probe: &dyn ProcessProbe,
    items: &[DeepCleanPlanItem],
) -> ProcessCheckReport {
    inspect_processes(app, dirs, probe, items, None).0
}

fn inspect_processes(
    app: TargetApp,
    dirs: &HostDirs,
    probe: &dyn ProcessProbe,
    items: &[DeepCleanPlanItem],
    guard: Option<&crate::path_guard::PathGuard>,
) -> (ProcessCheckReport, Option<String>) {
    let name = app_name(app);
    let active = match probe.list_active_processes() {
        Ok(active) => active,
        Err(err) => {
            return (
                ProcessCheckReport {
                    app: name.into(),
                    running_processes: Vec::new(),
                    blocking: true,
                    guidance: format!("无法检查目标进程，已暂停清理。{err}"),
                },
                None,
            )
        }
    };
    let report = evaluate_processes(name, dirs, items, &active);
    let root =
        guard.and_then(|guard| blocking_install_root(app, dirs, items, &report, &active, guard));
    (report, root)
}

// A blocking process can belong to an inactive copy. Resolve one real
// executable from the same observation as the report and rescan after
// closing it. A pathless process can block deletion, never nominate a copy.
fn blocking_install_root(
    app: TargetApp,
    dirs: &HostDirs,
    items: &[DeepCleanPlanItem],
    report: &ProcessCheckReport,
    active: &[ActiveProcessInfo],
    guard: &crate::path_guard::PathGuard,
) -> Option<String> {
    if dirs.is_macos() || report.running_processes.is_empty() {
        return None;
    }
    let removing: Vec<_> = items
        .iter()
        .filter(|item| {
            item.will_remove
                && item.category == DeepCleanCategory::L1AppBody
                && item.body_group.as_deref() != Some("cli")
        })
        .collect();
    let selected = |root: &Path| {
        removing.is_empty()
            || removing.iter().any(|item| {
                if item.kind == DeepCleanItemKind::MsixPackage {
                    return root.components().any(|part| {
                        part.as_os_str()
                            .eq_ignore_ascii_case(std::ffi::OsStr::new(&item.target))
                    }) && crate::process_guard::is_windowsapps_store_client_process(
                        app_name(app),
                        root,
                    );
                }
                desktop_root(item).is_some_and(|parent| path_contains_or_equals(parent, root))
            })
    };
    let inventory = guard.snapshot_roots();
    let mut roots: Vec<_> = inventory
        .iter()
        .filter(|entry| entry.app == app_name(app))
        .map(|entry| entry.path.as_path())
        .filter(|root| selected(root))
        .collect();
    // Discovery can precede registration. The close command still requires
    // an exact scanned root and will refuse stale or unregistered paths.
    if roots.is_empty() {
        roots.extend(
            dirs.detected_install_roots
                .iter()
                .chain(&dirs.managed_install_roots)
                .map(PathBuf::as_path)
                .filter(|root| selected(root)),
        );
    }
    roots.sort_by_key(|root| std::cmp::Reverse(root.components().count()));
    let observed: Vec<_> = active
        .iter()
        .filter(|process| {
            process.executable_path.is_some()
                && report
                    .running_processes
                    .iter()
                    .any(|name| process.name.eq_ignore_ascii_case(name))
        })
        .cloned()
        .collect();
    roots
        .into_iter()
        .find(|root| {
            evaluate_running_processes_for_target(app_name(app), Some(root), None, &observed)
                .blocking
        })
        .map(|root| root.display().to_string())
}

fn evaluate_processes(
    name: &str,
    dirs: &HostDirs,
    items: &[DeepCleanPlanItem],
    active: &[ActiveProcessInfo],
) -> ProcessCheckReport {
    let scoped = items.iter().filter(|item| item.will_remove).all(|item| {
        item.category == DeepCleanCategory::L2ToolState || desktop_root(item).is_some()
    });
    if scoped && !dirs.is_macos() {
        let mut selected = items
            .iter()
            .filter(|item| item.will_remove)
            .filter_map(desktop_root)
            .map(|root| evaluate_running_processes_for_target(name, Some(root), None, active));
        if let Some(first) = selected.next() {
            return if first.blocking {
                first
            } else {
                selected.find(|report| report.blocking).unwrap_or(first)
            };
        }
    }
    let global = evaluate_running_processes_for_target(name, None, None, active);
    if global.blocking {
        return global;
    }
    // Also cover renamed launchers and helper processes under a known installation.
    dirs.managed_install_roots
        .iter()
        .chain(&dirs.detected_install_roots)
        .map(|root| evaluate_running_processes_for_target(name, Some(root), None, active))
        .find(|report| report.blocking)
        .unwrap_or(global)
}

fn build_deep_clean_plan_internal(
    app: TargetApp,
    selection: &DeepCleanSelection,
    dirs: &HostDirs,
    backend: &dyn SystemTraceBackend,
    probe: &dyn ProcessProbe,
) -> PlannedInternal {
    build_plan_with_process_scope(app, selection, dirs, backend, probe, None)
}

fn build_plan_with_process_scope(
    app: TargetApp,
    selection: &DeepCleanSelection,
    dirs: &HostDirs,
    backend: &dyn SystemTraceBackend,
    probe: &dyn ProcessProbe,
    guard: Option<&crate::path_guard::PathGuard>,
) -> PlannedInternal {
    let effective = selection.normalized_for_preview();
    let fs_candidates = discover_filesystem_candidates(app, dirs);
    let (msix_pkgs, hkcu_keys, credentials) = if dirs.is_macos() {
        (Vec::new(), Vec::new(), Vec::new())
    } else {
        (
            backend.list_msix_packages(app),
            backend.list_hkcu_keys(app),
            backend.list_credentials(app),
        )
    };
    let mut advisories = backend.inspect_advisories(app);
    if dirs.is_macos() {
        advisories.push(macos::KEYCHAIN_NOTICE.into());
        advisories.push("仅处理已核对的桌面应用和 Library 中列出的项目。保留独立 CLI、IDE 和主目录中的项目与历史。".into());
    }

    let mut items: Vec<DeepCleanPlanItem> = Vec::new();
    let mut seq = 0usize;
    let mut push_item = |category: DeepCleanCategory,
                         kind: DeepCleanItemKind,
                         target: String,
                         label: String,
                         detail: String,
                         bytes: u64,
                         body_group: Option<String>| {
        seq += 1;
        let will_remove = effective.selects(category, kind, body_group.as_deref())
            && !(dirs.is_macos()
                && category == DeepCleanCategory::L1AppBody
                && effective.selected_l1_targets.is_none());
        items.push(DeepCleanPlanItem {
            id: format!("dc-{}-{seq}", app_name(app)),
            category,
            kind,
            target,
            label,
            detail,
            bytes,
            will_remove,
            body_group,
        });
    };

    // MSIX Store packages (L1)
    for pkg in msix_pkgs {
        push_item(
            DeepCleanCategory::L1AppBody,
            DeepCleanItemKind::MsixPackage,
            pkg.target,
            pkg.label,
            pkg.detail,
            0,
            Some("store-msix".into()),
        );
    }

    // Filesystem candidates (L1 / L2 / L3 / L3+ / L4)
    for cand in &fs_candidates {
        push_item(
            cand.category,
            cand.kind,
            cand.path.display().to_string(),
            cand.label.clone(),
            cand.detail.clone(),
            cand.bytes,
            cand.body_group.clone(),
        );
    }

    // HKCU Registry keys (L3+)
    for reg in hkcu_keys {
        push_item(
            DeepCleanCategory::L3SessionAndTraces,
            DeepCleanItemKind::RegistryHkcu,
            reg.target,
            reg.label,
            reg.detail,
            0,
            None,
        );
    }

    // OS Credential Manager / Keychain entries (L3+)
    for cred in credentials {
        push_item(
            DeepCleanCategory::L3SessionAndTraces,
            DeepCleanItemKind::Credential,
            cred.target,
            cred.label,
            cred.detail,
            0,
            None,
        );
    }

    // Partial desktop uninstall safety guard: when another desktop body of this client remains
    // installed, never wipe shared desktop shortcuts or protocol registry keys; instead re-bind
    // them automatically to the surviving installation after uninstall finishes.
    let has_surviving_desktop_body = items.iter().any(|i| {
        i.category == DeepCleanCategory::L1AppBody
            && i.body_group.as_deref() != Some("cli")
            && !i.will_remove
    });
    let has_removing_desktop_body = items.iter().any(|i| {
        i.category == DeepCleanCategory::L1AppBody
            && i.body_group.as_deref() != Some("cli")
            && i.will_remove
    });
    if effective.include_l2_tool_state {
        // An L2 entry belongs to a physical installation, not to every version of this app.
        let shared = tx_engine::SharedStateRoot::with_base_dir(dirs.shared_state_base.clone());
        let selected_states: Vec<_> = dirs
            .managed_install_roots
            .iter()
            .chain(&dirs.detected_install_roots)
            .filter(|root| {
                items.iter().any(|item| {
                    item.will_remove
                        && item.category == DeepCleanCategory::L1AppBody
                        && desktop_root(item)
                            .is_some_and(|physical| path_contains_or_equals(physical, root))
                })
            })
            .filter_map(|root| shared.install_dir_for(root).ok().map(|(_, state)| state))
            .collect();
        for item in items
            .iter_mut()
            .filter(|i| i.category == DeepCleanCategory::L2ToolState)
        {
            // A retained copy still needs its Store proof, even when
            // the user selected backup cleanup without app removal.
            let target = Path::new(&item.target);
            let proof = target
                .file_name()
                .is_some_and(|n| n == installer::uninstall::PROVENANCE);
            let scoped =
                effective.include_l1_app_body && (has_surviving_desktop_body || dirs.is_macos());
            if (proof || scoped)
                && !selected_states
                    .iter()
                    .any(|state| Some(state.as_path()) == target.parent())
            {
                item.will_remove = false;
                item.detail = "保留未选中或无法确认归属的安装记录。".into();
            }
        }
    }
    if effective.mode == DeepCleanMode::UninstallAndClean
        && effective.include_l1_app_body
        && has_surviving_desktop_body
        && !dirs.is_macos()
    {
        let mut protected_shared_bindings = false;
        for item in &mut items {
            if matches!(
                item.kind,
                DeepCleanItemKind::RegistryHkcu | DeepCleanItemKind::Shortcut
            ) && item.will_remove
            {
                item.will_remove = false;
                protected_shared_bindings = true;
            }
            if item.category > DeepCleanCategory::L2ToolState && item.will_remove {
                item.will_remove = false;
                item.detail = "保留其他桌面副本共用的缓存、登录状态和个人配置。".into();
            }
        }
        if !has_removing_desktop_body {
            advisories.insert(
                0,
                "未选择桌面程序，已保留桌面版的快捷方式、协议注册和工具备份。".into(),
            );
        } else if protected_shared_bindings {
            advisories.insert(
                0,
                "检测到仍有其他桌面版本保留：已自动跳过删除全局快捷方式与协议注册表，卸载完成后会把桌面快捷方式与登录回调切回保留版本。"
                    .into(),
            );
        } else {
            advisories.insert(
                0,
                "检测到仍有其他桌面版本保留：卸载完成后将自动把桌面快捷方式与登录回调同步至保留版本。"
                    .into(),
            );
        }
        if effective.include_l3_caches_and_vm
            || effective.include_l3_session_and_traces
            || effective.include_l3_credentials
            || effective.include_l4_user_data
        {
            advisories.insert(
                1,
                "本次仅卸载部分版本。共用的缓存、登录态、凭据和个人数据已保留，如需清理请单独预览。"
                    .into(),
            );
        }
    }

    if effective.include_l1_app_body && !dirs.is_macos() {
        let remove_cli = items
            .iter()
            .any(|i| i.will_remove && i.body_group.as_deref() == Some("cli"));
        for item in items
            .iter_mut()
            .filter(|item| item.will_remove && item.category > DeepCleanCategory::L2ToolState)
        {
            let path = Path::new(&item.target);
            let independent = match app {
                TargetApp::Antigravity => dirs
                    .roaming_app_data
                    .as_ref()
                    .is_some_and(|dir| path.starts_with(dir.join("Antigravity IDE"))),
                TargetApp::Claude if !remove_cli => dirs.home_dir.as_ref().is_some_and(|home| {
                    path.starts_with(home.join(".claude"))
                        || path.starts_with(home.join(".cache/claude"))
                        || path.starts_with(home.join(".local/state/claude"))
                        || path
                            .strip_prefix(home)
                            .ok()
                            .and_then(|relative| relative.to_str())
                            .is_some_and(|name| name.starts_with(".claude.json"))
                }),
                _ => false,
            };
            if independent {
                item.will_remove = false;
                item.detail = "保留独立 CLI 或 IDE 的配置与用户数据。".into();
            }
        }
    }
    let (proc_report, running_install_root) = inspect_processes(app, dirs, probe, &items, guard);
    items.sort_by(|a, b| {
        a.category
            .cmp(&b.category)
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.target.cmp(&b.target))
    });

    let installed_detected = !dirs.detected_install_roots.is_empty()
        || !dirs.managed_install_roots.is_empty()
        || items
            .iter()
            .any(|i| i.category == DeepCleanCategory::L1AppBody);

    let total_discovered_bytes = compute_deduped_bytes(&items, false);
    let total_remove_bytes = compute_deduped_bytes(&items, true);
    let remove_item_count = items.iter().filter(|i| i.will_remove).count();
    let mut uninstallers = std::collections::BTreeMap::new();
    for item in items
        .iter()
        .filter(|i| i.will_remove && i.kind == DeepCleanItemKind::NativeUninstaller)
    {
        let hash = native::fingerprint(Path::new(&item.target)).unwrap_or_default();
        uninstallers.insert(item.target.clone(), hash);
    }
    let plan_digest = compute_plan_digest(app, &effective, &items, &uninstallers);
    let protected_items = collect_protected_summaries(app, dirs, &effective);
    let mut blockers = safety::conflicts(app, dirs, &effective, &items);
    if uninstallers.values().any(String::is_empty) {
        blockers.push("无法核验卸载程序，请确认文件可读后重新扫描。".into());
    }
    if effective.include_l1_app_body && !dirs.is_macos() {
        let desktop_groups: HashSet<_> = items
            .iter()
            .filter(|item| item.category == DeepCleanCategory::L1AppBody)
            .filter_map(|item| item.body_group.as_deref())
            .filter(|id| *id != "cli")
            .collect();
        if effective
            .selected_l1_targets
            .as_ref()
            .is_some_and(|selected| {
                selected.is_empty()
                    || selected.iter().any(|id| {
                        !items.iter().any(|item| {
                            item.category == DeepCleanCategory::L1AppBody
                                && item.will_remove
                                && item.body_group.as_deref() == Some(id.as_str())
                        })
                    })
            })
            || (effective.selected_l1_targets.is_none() && desktop_groups.len() > 1)
        {
            blockers.push("请按当前扫描结果逐项选择要卸载的应用副本。".into());
        }
        for item in items
            .iter()
            .filter(|item| item.will_remove && item.category == DeepCleanCategory::L1AppBody)
        {
            if item.kind == DeepCleanItemKind::Directory
                && backend.installation_is_read_only(app, Path::new(&item.target))
            {
                blockers.push(
                    "所选副本位于只读挂载或系统包目录。请先卸载挂载卷或通过系统包管理器卸载。"
                        .into(),
                );
            }
            if item.kind == DeepCleanItemKind::Directory
                && item
                    .body_group
                    .as_deref()
                    .is_some_and(|group| group.starts_with("native:"))
            {
                let path = Path::new(&item.target);
                if path.starts_with("/opt") || path.starts_with("/usr") || cfg!(windows) {
                    blockers.push("该安装目录没有可核对的卸载程序，请通过系统应用设置或包管理器卸载后重新扫描。".into());
                }
            }
        }
    }
    // An interrupted managed uninstall must be resumed through its original
    // plan, even after the app directory itself has already disappeared.
    let mut interrupted_install_id = None;
    let shared = tx_engine::SharedStateRoot::with_base_dir(dirs.shared_state_base.clone());
    for root in &dirs.managed_install_roots {
        match installer::inspect_pending_uninstall_plan(&shared, root) {
            Ok(None) => continue,
            Ok(Some((pending, _))) if pending.app_id.eq_ignore_ascii_case(app_name(app)) => {
                interrupted_install_id = Some(pending.install_id);
                blockers
                    .push("检测到中断的受管卸载，请先核对原计划并完成恢复，再重新扫描。".into());
            }
            _ => blockers.push("无法核对受管卸载恢复记录，已停止本次清理并保留现场。".into()),
        }
        break;
    }
    if proc_report.blocking && proc_report.running_processes.is_empty() {
        blockers.push(proc_report.guidance.clone());
    }
    if effective.include_l4_user_data
        && items
            .iter()
            .any(|i| i.will_remove && i.kind == DeepCleanItemKind::MsixPackage)
    {
        advisories.insert(
            0,
            "商店版卸载还可能移除系统包容器内的对话、附件和配置。".into(),
        );
    }

    let plan = DeepCleanPlan {
        app,
        mode: effective.mode,
        effective_selection: effective.clone(),
        installed_detected,
        running_processes: proc_report.running_processes.clone(),
        running_install_root,
        items,
        protected_items,
        advisories,
        blocking_reasons: (!blockers.is_empty()).then_some(blockers),
        interrupted_install_id,
        total_discovered_bytes,
        total_remove_bytes,
        remove_item_count,
        l4_confirmation_required: effective.include_l4_user_data,
        plan_digest,
    };

    PlannedInternal {
        uninstallers,
        plan,
        fs_candidates,
        process_error: proc_report.into_blocking_error(),
    }
}

/// Check every existing ancestor component of `target` (never accepting symlink or Windows
/// junction/reparse ancestors, inspired by Claude Cage & claude-local-cleanup path hardening).
fn has_symlink_or_reparse_ancestor(target: &Path) -> bool {
    for ancestor in target.ancestors().skip(1) {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        // Skip drive roots like `C:\` or `/`
        if ancestor.parent().is_none() {
            continue;
        }
        // On macOS, `/var`, `/tmp`, and `/etc` are immutable OS symlinks to `/private/*`.
        #[cfg(target_os = "macos")]
        if matches!(ancestor.to_str(), Some("/var" | "/tmp" | "/etc")) {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(ancestor) {
            if meta.file_type().is_symlink() || is_symlink_or_reparse(ancestor).unwrap_or(true) {
                return true;
            }
        }
    }
    false
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecoveryManifestEntry {
    original_path: String,
    backup_file: String,
    sha256: String,
    action: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecoveryManifest {
    tx_id: String,
    app: String,
    created_at: String,
    entries: Vec<RecoveryManifestEntry>,
}

fn should_backup_before_removal(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower == ".credentials.json"
        || lower == "config.json.journal"
        || lower == "auth.json"
        || lower == "ant-did"
        || lower == "ant-device-registry.json"
}

fn backup_file_to_recovery_dir(
    recovery_dir: &Path,
    source: &Path,
    seq: usize,
    action: &str,
    manifest: &mut Vec<RecoveryManifestEntry>,
) -> Result<String, WorkbenchError> {
    // A vanished file cannot authorize deleting a later replacement.
    let meta = fs::symlink_metadata(source)?;
    if !meta.is_file()
        || meta.file_type().is_symlink()
        || is_symlink_or_reparse(source)?
        || has_symlink_or_reparse_ancestor(source)
    {
        return Err(WorkbenchError::new(
            ErrorCode::UnsafePath,
            format!("拒绝备份并修改符号链接或重解析点文件：{}", source.display()),
        ));
    }
    let bytes = fs::read(source)?;
    let before_hash = sha256_hex(&bytes);
    let base_name = source
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>();
    let backup_name = format!("{seq:03}-{base_name}");
    let backup_path = tx_engine::checked_path(&recovery_dir.join(&backup_name))?;
    tx_engine::write_synced_bytes(&backup_path, &bytes)?;
    let verified = fs::read(&backup_path)?;
    if sha256_hex(&verified) != before_hash {
        return Err(WorkbenchError::new(
            ErrorCode::Unknown,
            format!(
                "恢复备份 SHA-256 校验失败，已中止清理：{}",
                source.display()
            ),
        ));
    }
    manifest.push(RecoveryManifestEntry {
        original_path: source.display().to_string(),
        backup_file: backup_name,
        sha256: before_hash.clone(),
        action: action.to_string(),
    });
    Ok(before_hash)
}

/// Surgically strip ONLY the known top-level Claude OAuth/account keys from a JSON config file,
/// preserving `mcpServers`, `projects`, and every other key untouched via atomic temp-file swap.
fn scrub_claude_json_account_keys(
    target: &Path,
    backed_up: &str,
) -> Result<Vec<&'static str>, WorkbenchError> {
    let meta = fs::symlink_metadata(target)?;
    if !meta.is_file()
        || meta.file_type().is_symlink()
        || is_symlink_or_reparse(target)?
        || has_symlink_or_reparse_ancestor(target)
    {
        return Err(WorkbenchError::new(
            ErrorCode::UnsafePath,
            format!(
                "目标 JSON 为符号链接或处于重解析路径中，已拒绝改写：{}",
                target.display()
            ),
        ));
    }
    let raw = fs::read(target)?;
    if sha256_hex(&raw) != backed_up {
        return Err(WorkbenchError::precondition(
            "备份后配置已变化，已保留当前文件，请重新扫描。",
        ));
    }
    let mut doc: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| {
        WorkbenchError::precondition(format!(
            "无法解析 JSON 文件 {}，已跳过字段清洗：{e}",
            target.display()
        ))
    })?;
    let Some(obj) = doc.as_object_mut() else {
        return Ok(Vec::new());
    };
    let mut removed = Vec::new();
    for &key in CLAUDE_ACCOUNT_SCRUB_KEYS {
        if obj.remove(key).is_some() {
            removed.push(key);
        }
    }
    if removed.is_empty() {
        return Ok(removed);
    }
    let mut serialized = serde_json::to_vec_pretty(&doc)
        .map_err(|e| WorkbenchError::new(ErrorCode::Unknown, format!("序列化 JSON 失败：{e}")))?;
    serialized.push(b'\n');

    let tx = next_tx_id("scrub");
    let tmp_path = tx_engine::checked_path(&tx_engine::tx_scoped_sibling_path(target, &tx, "tmp"))?;
    tx_engine::write_synced_bytes(&tmp_path, &serialized)?;
    let published = (|| -> Result<(), WorkbenchError> {
        if fs::read(tx_engine::checked_path(target)?)? != raw {
            return Err(WorkbenchError::precondition(
                "配置在清理期间已变化，请重新扫描。",
            ));
        }
        #[cfg(windows)]
        clear_readonly_if_needed(target);
        tx_engine::atomic_replace_file_with_tx_id(&tmp_path, target, &tx)?;
        Ok(())
    })();
    if let Err(err) = published {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(removed)
}

fn remove_planned_path(
    item: &DeepCleanPlanItem,
    recovery_dir: &Path,
    backup_seq: &mut usize,
    recovery_entries: &mut Vec<RecoveryManifestEntry>,
) -> Result<(), WorkbenchError> {
    let path = Path::new(&item.target);
    let backed_up = if item.kind == DeepCleanItemKind::File && should_backup_before_removal(path) {
        *backup_seq += 1;
        Some(backup_file_to_recovery_dir(
            recovery_dir,
            path,
            *backup_seq,
            "delete-file",
            recovery_entries,
        )?)
    } else {
        None
    };
    remove_path_safely_no_follow(path, item.kind, backed_up.as_deref())
}

/// Remove a file or directory tree WITHOUT ever descending into any symlink or Windows reparse point.
/// - If `target` itself or any ancestor is a symlink/reparse point, refuses immediately (`UnsafePath`).
/// - Inside a non-symlink directory, if a child entry is a symlink/reparse point (e.g. a shared
///   skills symlink), removes ONLY the link stub itself without touching the external target.
fn remove_path_safely_no_follow(
    target: &Path,
    kind: DeepCleanItemKind,
    backed_up: Option<&str>,
) -> Result<(), WorkbenchError> {
    let meta = match fs::symlink_metadata(target) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound && backed_up.is_none() => {
            return Ok(())
        }
        Err(err) => return Err(err.into()),
    };
    if meta.is_dir() != (kind == DeepCleanItemKind::Directory)
        || (backed_up.is_some() && !meta.is_file())
    {
        return Err(WorkbenchError::precondition(
            "清理对象的文件类型已变更，请重新扫描。",
        ));
    }
    if meta.file_type().is_symlink()
        || is_symlink_or_reparse(target)?
        || has_symlink_or_reparse_ancestor(target)
    {
        return Err(WorkbenchError::new(
            ErrorCode::UnsafePath,
            format!(
                "目标路径或其父目录为符号链接/重解析点，已拒绝删除：{}",
                target.display()
            ),
        ));
    }
    if meta.is_file() {
        retry_transient_fs(|| {
            // Revalidate after every sharing-violation backoff. The same
            // filename may now refer to an entirely different login.
            if let Some(hash) = backed_up {
                let path = tx_engine::checked_path(target).map_err(std::io::Error::other)?;
                if !fs::symlink_metadata(&path)?.is_file()
                    || tx_engine::hash::reader_sha256_hex(fs::File::open(path)?)? != hash
                {
                    return Err(std::io::Error::other(
                        "备份后凭据已变化，已保留当前文件，请重新扫描。",
                    ));
                }
            }
            clear_readonly_if_needed(target);
            fs::remove_file(target)
        })?;
        return Ok(());
    }
    if meta.is_dir() {
        remove_dir_contents_no_follow(target)?;
        clear_readonly_if_needed(target);
        retry_transient_fs(|| fs::remove_dir(target))?;
    }
    Ok(())
}

fn clear_readonly_if_needed(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path) {
        let mut perms = meta.permissions();
        if perms.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = fs::set_permissions(path, perms);
        }
    }
}

fn remove_dir_contents_no_follow(dir: &Path) -> Result<(), WorkbenchError> {
    let entries = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let Ok(meta) = fs::symlink_metadata(&p) else {
            continue;
        };
        let is_link = meta.file_type().is_symlink() || is_symlink_or_reparse(&p).unwrap_or(true);
        if is_link {
            // Remove ONLY the link/junction stub itself — NEVER recurse into link targets!
            #[cfg(windows)]
            {
                use std::os::windows::fs::{FileTypeExt, MetadataExt};
                const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
                let is_dir_link = meta.file_type().is_symlink_dir()
                    || (meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY) != 0;
                if is_dir_link {
                    let _ = retry_transient_fs(|| fs::remove_dir(&p));
                } else {
                    let _ = retry_transient_fs(|| fs::remove_file(&p));
                }
            }
            #[cfg(not(windows))]
            {
                let _ = retry_transient_fs(|| fs::remove_file(&p));
            }
            continue;
        }
        if meta.is_dir() {
            remove_dir_contents_no_follow(&p)?;
            clear_readonly_if_needed(&p);
            retry_transient_fs(|| fs::remove_dir(&p))?;
        } else {
            clear_readonly_if_needed(&p);
            retry_transient_fs(|| fs::remove_file(&p))?;
        }
    }
    Ok(())
}

impl OperationCoordinator {
    fn collect_host_dirs_for_app(&self, app: TargetApp) -> Result<HostDirs, WorkbenchError> {
        let name = app_name(app);
        let mut all_known_roots = Vec::new();
        let mut protected_roots = Vec::new();
        for rec in list_managed_installs(&self.shared_state)? {
            if !rec.app_id.eq_ignore_ascii_case(name) {
                protected_roots.push(rec.binary_path.unwrap_or(rec.install_root));
            } else if rec.install_method == installer::InstallerKind::PortableZip {
                all_known_roots.push(rec.install_root);
            }
        }
        for entry in self.load_registered_portable_installations_checked()? {
            let root = PathBuf::from(entry.install_root);
            if !entry.app.eq_ignore_ascii_case(name) {
                protected_roots.push(root);
            } else if !all_known_roots.iter().any(|e| {
                normalized_key(&e.to_string_lossy()) == normalized_key(&root.to_string_lossy())
            }) {
                all_known_roots.push(root);
            }
        }

        // Also include currently detected install roots from read-only adapters so L2 tool state dirs are discovered.
        let mut detected_roots = Vec::new();
        match app {
            TargetApp::Codex => {
                let det = adapter_codex::detect_codex_installation_in_home(
                    self.codex_config_path.as_deref().and_then(Path::parent),
                );
                if let Some(root) = det.install_root {
                    detected_roots.push(PathBuf::from(root));
                }
            }
            TargetApp::Claude => {
                let det = adapter_claude::detect_claude_installation();
                if let Some(root) = det.install_root {
                    detected_roots.push(PathBuf::from(root));
                }
            }
            TargetApp::Antigravity => {
                let (first, others) = adapter_antigravity::detect_antigravity_installations();
                detected_roots.extend(
                    std::iter::once(first)
                        .chain(others)
                        .filter_map(|copy| copy.install_root.map(PathBuf::from)),
                );
            }
        }

        let mut dirs = HostDirs::from_system(
            self.shared_state.base_dir().to_path_buf(),
            all_known_roots,
            detected_roots,
            Vec::new(),
        );
        if dirs.is_macos() {
            dirs.detected_install_roots = macos::bundles(app, &dirs)
                .into_iter()
                .map(|bundle| bundle.path)
                .collect();
        }
        let mut seen_state = HashSet::new();
        for root in dirs
            .managed_install_roots
            .iter()
            .chain(&dirs.detected_install_roots)
        {
            if let Ok((_, state_dir)) = self.shared_state.install_dir_for(root) {
                if state_dir.is_dir()
                    && seen_state.insert(normalized_key(&state_dir.to_string_lossy()))
                {
                    dirs.l2_state_dirs.push(state_dir);
                }
            }
        }
        if let Some(custom) = self.codex_config_path.as_deref().and_then(Path::parent) {
            if !dirs.home_dir.as_ref().is_some_and(|home| {
                normalized_key(&home.join(".codex").to_string_lossy())
                    == normalized_key(&custom.to_string_lossy())
            }) {
                protected_roots.push(custom.to_owned());
            }
        }
        dirs.protected_roots = protected_roots;
        Ok(dirs)
    }

    /// Strictly read-only dry-run preview of all uninstall & residual trace cleanup candidates
    /// for `app` (Claude, Codex, or Antigravity).
    pub fn preview_deep_clean(
        &self,
        app: TargetApp,
        selection: &DeepCleanSelection,
        probe: &dyn ProcessProbe,
    ) -> Result<DeepCleanPlan, WorkbenchError> {
        let dirs = self.collect_host_dirs_for_app(app)?;
        Ok(
            self.preview_deep_clean_with_deps(
                app,
                selection,
                &dirs,
                &RealSystemTraceBackend,
                probe,
            ),
        )
    }

    // The native product anchor is only a journal identity. Never add it to
    // the portable root collection, PathGuard allowlist or L1 deletion plan.
    fn pending_native_uninstall(&self, app: TargetApp) -> Result<Option<String>, WorkbenchError> {
        let name = app_name(app);
        let anchor = self
            .shared_state
            .base_dir()
            .join("native-products")
            .join(name);
        tx_engine::checked_path(&anchor)?;
        let Some((pending, _)) =
            installer::inspect_pending_uninstall_plan(&self.shared_state, &anchor)?
        else {
            return Ok(None);
        };
        let id = format!("{name}-native");
        if pending.install_id != id
            || pending.app_id != name
            || pending.install_root != anchor
            || pending.install_method != installer::InstallerKind::NativeInstaller
        {
            return Err(WorkbenchError::precondition(
                "系统安装版的卸载记录与应用不符。",
            ));
        }
        // Reuse the recovery-only policy, including the product id, record
        // type, owned-path exclusions and current profile authorization.
        let reviewed = self.preview_managed_uninstall(
            &id,
            &installer::UninstallSelection::default(),
            &[],
            &[],
        )?;
        if !reviewed.resuming_interrupted_tx || reviewed.plan_digest != pending.plan_digest {
            return Err(WorkbenchError::precondition("系统安装版的卸载记录已变化。"));
        }
        Ok(Some(id))
    }

    fn require_no_native_uninstall(&self, app: TargetApp) -> Result<(), WorkbenchError> {
        if self.pending_native_uninstall(app)?.is_some() {
            return Err(WorkbenchError::precondition(
                "系统安装版有中断的卸载记录，请先核对原计划。",
            ));
        }
        Ok(())
    }

    pub(crate) fn preview_deep_clean_with_deps(
        &self,
        app: TargetApp,
        selection: &DeepCleanSelection,
        dirs: &HostDirs,
        backend: &dyn SystemTraceBackend,
        probe: &dyn ProcessProbe,
    ) -> DeepCleanPlan {
        let mut plan = build_plan_with_process_scope(
            app,
            selection,
            dirs,
            backend,
            probe,
            Some(&self.path_guard),
        )
        .plan;
        match self.pending_native_uninstall(app) {
            Ok(None) => {}
            Ok(Some(id)) => {
                plan.interrupted_install_id = Some(id);
                plan.blocking_reasons.get_or_insert_default().push(
                    "系统安装版有中断的卸载记录，请先核对原计划。恢复时不会重新启动卸载程序。"
                        .into(),
                );
            }
            Err(_) => plan
                .blocking_reasons
                .get_or_insert_default()
                .push("无法核对系统安装版的卸载记录，已停止清理并保留现场。".into()),
        }
        plan
    }

    /// Execute a previously reviewed `DeepCleanPlan`, verifying exact `plan_digest`, running-process
    /// isolation, L4 second confirmation, and writing a durable audit record.
    pub fn execute_deep_clean(
        &self,
        app: TargetApp,
        expected_plan_digest: &str,
        selection: &DeepCleanSelection,
        probe: &dyn ProcessProbe,
    ) -> Result<DeepCleanExecutionReport, WorkbenchError> {
        let dirs = self.collect_host_dirs_for_app(app)?;
        self.execute_deep_clean_with_deps(
            app,
            expected_plan_digest,
            selection,
            &dirs,
            &RealSystemTraceBackend,
            probe,
        )
    }

    pub(crate) fn execute_deep_clean_with_deps(
        &self,
        app: TargetApp,
        expected_plan_digest: &str,
        selection: &DeepCleanSelection,
        dirs: &HostDirs,
        backend: &dyn SystemTraceBackend,
        probe: &dyn ProcessProbe,
    ) -> Result<DeepCleanExecutionReport, WorkbenchError> {
        let tx_id = next_tx_id("deep-clean");
        let phase_guard =
            self.operation_tracker
                .try_enter("deep-clean", &tx_id, OperationPhase::Preparing)?;
        phase_guard.checkpoint()?;

        if selection.include_l4_user_data && !selection.confirm_l4_data_loss {
            return Err(WorkbenchError::new(
                ErrorCode::L4ConfirmationRequired,
                "勾选了 L4 个人配置与聊天记录清理，请先勾选二次确认后再执行。",
            ));
        }

        self.require_no_native_uninstall(app)?;
        let preflight = build_deep_clean_plan_internal(app, selection, dirs, backend, probe);
        if let Some(blocked) = preflight.process_error {
            return Err(blocked);
        }

        let lock_key_path = self
            .shared_state
            .base_dir()
            .join(format!("deep-clean-{}", app_name(app)));
        let lock_app = || {
            self.shared_state.try_acquire_lock(
                &lock_key_path,
                &self.flavor_id,
                &tx_id,
                "deep-clean",
            )
        };
        let lock = lock_app()?;

        let live = build_deep_clean_plan_internal(app, selection, dirs, backend, probe);
        if let Some(err) = live.process_error {
            return Err(err);
        }
        if let Some(reasons) = &live.plan.blocking_reasons {
            return Err(WorkbenchError::precondition(reasons.join(" ")));
        }
        if live.plan.plan_digest != expected_plan_digest.trim() {
            return Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                "扫描结果或勾选范围自上次预览以来已发生变化，请重新点击「扫描并预览」后再执行。",
            ));
        }
        if live.plan.remove_item_count == 0 {
            return Err(WorkbenchError::precondition(
                "当前勾选范围下没有需要清理或卸载的项目。",
            ));
        }

        let lock_targets = || -> Result<_, WorkbenchError> {
            let locks = safety::lock_targets(self, dirs, &live.plan, &tx_id)?;
            self.require_no_native_uninstall(app)?;
            Ok(locks)
        };
        let mut held_locks = Some((lock, lock_targets()?));
        if let Some(err) = check_processes(app, dirs, probe, &live.plan.items).into_blocking_error()
        {
            return Err(err);
        }
        phase_guard.transition(OperationPhase::Committing)?;

        let mut removed_items = Vec::new();
        let mut launched_uninstallers = Vec::new();
        let mut retained_shells = Vec::new();
        let mut failed_items = Vec::new();
        let mut removed_desktop_groups: HashSet<String> = HashSet::new();
        let mut removed_portable_roots: Vec<PathBuf> = Vec::new();
        let recovery_dir = self
            .shared_state
            .base_dir()
            .join("deep-clean-recovery")
            .join(&tx_id);
        let mut recovery_entries: Vec<RecoveryManifestEntry> = Vec::new();
        let mut backup_seq = 0usize;

        // Revalidate after locking, immediately before each Trash operation.
        // macOS app bundles must never enter the recursive deletion loop below.
        if dirs.is_macos() {
            for item in live
                .plan
                .items
                .iter()
                .filter(|i| i.will_remove && i.category == DeepCleanCategory::L1AppBody)
            {
                let result = match check_processes(app, dirs, probe, &live.plan.items)
                    .into_blocking_error()
                {
                    Some(err) => Err(err),
                    None => macos::move_to_trash(app, dirs, item, backend),
                };
                match result {
                    Ok(()) => {
                        removed_items.push(item.target.clone());
                        let _ = self
                            .path_guard
                            .unregister_installation(app_name(app), Path::new(&item.target));
                    }
                    Err(err) => {
                        failed_items.push(DeepCleanFailure {
                            target: item.target.clone(),
                            kind: item.kind,
                            reason: err.message,
                        });
                        break;
                    }
                }
            }
            if cfg!(target_os = "macos") && !removed_items.is_empty() && failed_items.is_empty() {
                let client = app_name(app);
                let result = installer::native_installer::forget_removed_desktop(
                    &self.shared_state,
                    client,
                    &self.flavor_id,
                    || {
                        crate::scan::macos::all_absent(client)
                            .map_err(|err| installer::InstallerError::Hook(Box::new(err)))
                    },
                );
                if result.is_err() {
                    failed_items.push(DeepCleanFailure {
                        target: client.into(),
                        kind: DeepCleanItemKind::Directory,
                        reason: "应用已移到废纸篓，受管记录尚未确认。请重新扫描并核对其他副本。"
                            .into(),
                    });
                }
            }
        }

        // 1. Native uninstallers & MSIX Store packages first (when L1 selected)
        for item in live
            .plan
            .items
            .iter()
            .filter(|i| i.will_remove && i.kind == DeepCleanItemKind::NativeUninstaller)
        {
            let args: Vec<&str> = live
                .fs_candidates
                .iter()
                .find(|c| {
                    c.kind == DeepCleanItemKind::NativeUninstaller
                        && normalized_key(&c.path.to_string_lossy()) == normalized_key(&item.target)
                })
                .map(|c| c.uninstaller_args.iter().map(String::as_str).collect())
                .unwrap_or_default();
            if !failed_items.is_empty() {
                break;
            }
            let path = Path::new(&item.target);
            let root = path
                .parent()
                .ok_or_else(|| WorkbenchError::precondition("卸载程序目录无效。"))?;
            tx_engine::checked_path(path)?;
            let digest = live
                .uninstallers
                .get(&item.target)
                .filter(|digest| native::fingerprint(path).is_ok_and(|hash| &hash == *digest))
                .ok_or_else(|| WorkbenchError::precondition("卸载程序已变更，请重新预览。"))?;
            let evidence = native::Evidence::capture(app, root)?;
            // UAC and interactive vendor wizards must never run while a local
            // filesystem lock is held. Re-enter the same guarded set afterwards.
            drop(held_locks.take());
            let result = backend.run_native_uninstaller(path, &args);
            held_locks = Some((lock_app()?, lock_targets()?));
            match result.and_then(|()| {
                if let Some(err) =
                    check_processes(app, dirs, probe, &live.plan.items).into_blocking_error()
                {
                    return Err(err);
                }
                evidence.confirm(root, path, digest)
            }) {
                Ok(remaining) => {
                    retained_shells.extend(remaining);
                    launched_uninstallers.push(item.target.clone());
                    if let Some(ref g) = item.body_group {
                        if g != "cli" {
                            removed_desktop_groups.insert(g.clone());
                        }
                    }
                }
                Err(err) => failed_items.push(DeepCleanFailure {
                    target: item.target.clone(),
                    kind: item.kind,
                    reason: err.message,
                }),
            }
        }

        for item in live
            .plan
            .items
            .iter()
            .filter(|i| i.will_remove && i.kind == DeepCleanItemKind::MsixPackage)
        {
            if !failed_items.is_empty() {
                break;
            }
            drop(held_locks.take());
            let result = backend.remove_msix_package(app, &item.target);
            held_locks = Some((lock_app()?, lock_targets()?));
            match result.and_then(|()| {
                if backend
                    .list_msix_packages(app)
                    .iter()
                    .any(|pkg| pkg.target.eq_ignore_ascii_case(&item.target))
                {
                    Err(WorkbenchError::precondition(
                        "系统仍登记该安装包，已停止后续清理。",
                    ))
                } else {
                    Ok(())
                }
            }) {
                Ok(()) => {
                    launched_uninstallers.push(format!("msix:{}", item.target));
                    if let Some(ref g) = item.body_group {
                        if g != "cli" {
                            removed_desktop_groups.insert(g.clone());
                        }
                    }
                }
                Err(err) => failed_items.push(DeepCleanFailure {
                    target: item.target.clone(),
                    kind: item.kind,
                    reason: err.message,
                }),
            }
        }

        // Never fall back to recursive deletion after a cancelled/failed uninstaller.
        // An external uninstaller can also start the app again while we wait for it.
        if failed_items.is_empty() && !launched_uninstallers.is_empty() {
            if let Some(err) =
                check_processes(app, dirs, probe, &live.plan.items).into_blocking_error()
            {
                failed_items.push(DeepCleanFailure {
                    target: app_name(app).into(),
                    kind: DeepCleanItemKind::NativeUninstaller,
                    reason: err.message,
                });
            }
        }
        if failed_items.is_empty() && !launched_uninstallers.is_empty() {
            // An OS wizard runs outside our file locks. A newly installed copy
            // or a changed cleanup target must never inherit an earlier consent.
            let refreshed;
            let current = if dirs.from_system {
                refreshed = self.collect_host_dirs_for_app(app)?;
                &refreshed
            } else {
                dirs
            };
            let after = build_deep_clean_plan_internal(app, selection, current, backend, probe);
            let changed = retained_shells.iter().any(|shell| shell.verify().is_err())
                || after.plan.items.iter().any(|now| {
                    if now.category == DeepCleanCategory::L1AppBody
                        && now.kind == DeepCleanItemKind::Directory
                        && retained_shells
                            .iter()
                            .any(|shell| shell.root == Path::new(&now.target))
                    {
                        return false;
                    }
                    (now.category == DeepCleanCategory::L1AppBody || now.will_remove)
                        && !live.plan.items.iter().any(|before| {
                            now.target == before.target
                                && now.kind == before.kind
                                && now.body_group == before.body_group
                                && (!now.will_remove
                                    || (before.will_remove && before.bytes == now.bytes))
                        })
                });
            // A vanished selected root is no reason to broaden the process
            // guard to the surviving copy. Keep the reviewed physical scope.
            if changed
                || check_processes(app, current, probe, &live.plan.items).blocking
                || !safety::conflicts(
                    app,
                    current,
                    &live.plan.effective_selection,
                    &live.plan.items,
                )
                .is_empty()
            {
                failed_items.push(DeepCleanFailure {
                    target: app_name(app).into(),
                    kind: DeepCleanItemKind::NativeUninstaller,
                    reason: "卸载期间安装副本、运行状态或清理范围已变更，请重新预览。".into(),
                });
            }
        }
        // Finish every selected filesystem body before scrubbing a profile,
        // retiring its backups or touching credentials. A failed uninstall
        // must stop those operations even when their paths are longer.
        if !dirs.is_macos() && failed_items.is_empty() {
            let mut bodies: Vec<_> = live.plan.items.iter().filter(|item| {
                item.will_remove && item.category == DeepCleanCategory::L1AppBody
                    && is_filesystem_kind(item.kind)
                    // A vendor-owned root was already confirmed absent. Never
                    // remove a replacement that appears after that check.
                    && !live.uninstallers.keys().any(|exe| Path::new(exe).parent() == Some(Path::new(&item.target)))
            }).collect();
            bodies.sort_by_key(|item| std::cmp::Reverse(item.target.len()));
            for item in bodies {
                let path = Path::new(&item.target);
                let mut registration = None;
                let result = (|| -> Result<(), WorkbenchError> {
                    if item.kind == DeepCleanItemKind::Directory {
                        if backend.installation_is_read_only(app, path) {
                            return Err(WorkbenchError::precondition(
                                "所选副本已切换到只读挂载或系统包目录。",
                            ));
                        }
                        if item
                            .body_group
                            .as_deref()
                            .is_some_and(|g| g.starts_with("portable:"))
                        {
                            installer::portable_publish::ensure_no_unowned_files(
                                path,
                                app_name(app),
                            )?;
                            let (_, root_id) = tx_engine::canonical_install_root_id(path)?;
                            let guard = held_locks
                                .as_ref()
                                .and_then(|(_, locks)| {
                                    locks.iter().find(|lock| lock.root_id() == root_id)
                                })
                                .ok_or_else(|| {
                                    WorkbenchError::precondition("无法复核便携副本的目录锁。")
                                })?;
                            registration =
                                installer::records::prepare_portable_removal(guard, app_name(app))?;
                        }
                    }
                    remove_planned_path(
                        item,
                        &recovery_dir,
                        &mut backup_seq,
                        &mut recovery_entries,
                    )?;
                    if path.try_exists()? {
                        return Err(WorkbenchError::precondition(
                            "程序目录仍存在，已保留后续清理项目。",
                        ));
                    }
                    Ok(())
                })();
                if let Err(err) = result {
                    failed_items.push(DeepCleanFailure {
                        target: item.target.clone(),
                        kind: item.kind,
                        reason: err.message,
                    });
                    break;
                }
                removed_items.push(item.target.clone());
                if let Some(ref g) = item.body_group {
                    if g != "cli" {
                        removed_desktop_groups.insert(g.clone());
                    }
                    if g.starts_with("portable:") {
                        removed_portable_roots.push(path.to_path_buf());
                    }
                }
                let retire = || -> Result<(), WorkbenchError> {
                    self.remove_registered_portable_installation(app_name(app), path)?;
                    self.path_guard
                        .unregister_installation(app_name(app), path)?;
                    if let Some(record) = &registration {
                        installer::records::finish_portable_removal(&self.shared_state, record)?;
                    }
                    Ok(())
                };
                if let Err(err) = retire() {
                    failed_items.push(DeepCleanFailure {
                        target: item.target.clone(),
                        kind: item.kind,
                        reason: format!("程序已移除，安装登记尚未清理完成。{}", err.message),
                    });
                    break;
                }
            }
        }
        let cleanup = if let Some(failure) = failed_items.first_mut() {
            failure.reason.push_str(" 后续清理已停止，请重新扫描。");
            &[][..]
        } else {
            live.plan.items.as_slice()
        };
        // 1.5 Surgical JSON account-field scrub (ONLY when the file is NOT already scheduled for L4 full delete)
        let full_delete_keys: HashSet<String> = cleanup
            .iter()
            .filter(|i| i.will_remove && is_filesystem_kind(i.kind))
            .map(|i| normalized_key(&i.target))
            .collect();
        for item in cleanup
            .iter()
            .filter(|i| i.will_remove && i.kind == DeepCleanItemKind::JsonAccountScrub)
        {
            if full_delete_keys.contains(&normalized_key(&item.target)) {
                continue;
            }
            let path = Path::new(&item.target);
            backup_seq += 1;
            let result = backup_file_to_recovery_dir(
                &recovery_dir,
                path,
                backup_seq,
                "json-account-scrub",
                &mut recovery_entries,
            )
            .and_then(|hash| scrub_claude_json_account_keys(path, &hash));
            match result {
                Ok(keys) if !keys.is_empty() => {
                    removed_items.push(format!("scrub:{} ({})", item.target, keys.join(", ")))
                }
                Ok(_) => {}
                Err(err) => failed_items.push(DeepCleanFailure {
                    target: item.target.clone(),
                    kind: item.kind,
                    reason: err.message,
                }),
            }
        }

        // 2. Filesystem items (delete children before parent dirs so partial failures stay clean)
        let mut fs_items: Vec<&DeepCleanPlanItem> = cleanup
            .iter()
            .filter(|i| i.will_remove && is_filesystem_kind(i.kind))
            .filter(|i| i.category != DeepCleanCategory::L1AppBody)
            .collect();
        fs_items.sort_by_key(|a| std::cmp::Reverse(a.target.len()));

        for item in fs_items {
            let path = Path::new(&item.target);
            // A failed child backup must not be bypassed by recursive parent removal.
            if failed_items
                .iter()
                .any(|f| path_contains_or_equals(path, Path::new(&f.target)))
            {
                failed_items.push(DeepCleanFailure {
                    target: item.target.clone(),
                    kind: item.kind,
                    reason: "子项未成功处理，已保留上级目录。".into(),
                });
                continue;
            }
            match remove_planned_path(item, &recovery_dir, &mut backup_seq, &mut recovery_entries) {
                Ok(()) => removed_items.push(item.target.clone()),
                Err(err) => failed_items.push(DeepCleanFailure {
                    target: item.target.clone(),
                    kind: item.kind,
                    reason: err.message,
                }),
            }
        }

        // 3. HKCU Registry keys
        for item in cleanup
            .iter()
            .filter(|i| i.will_remove && i.kind == DeepCleanItemKind::RegistryHkcu)
        {
            match backend.delete_hkcu_key(app, &item.target) {
                Ok(()) => removed_items.push(format!("HKCU\\{}", item.target)),
                Err(err) => failed_items.push(DeepCleanFailure {
                    target: format!("HKCU\\{}", item.target),
                    kind: item.kind,
                    reason: err.message,
                }),
            }
        }

        // 4. OS Credential Manager / Keychain items
        for item in cleanup
            .iter()
            .filter(|i| i.will_remove && i.kind == DeepCleanItemKind::Credential)
        {
            match backend.delete_credential(app, &item.target) {
                Ok(()) => removed_items.push(format!("credential:{}", item.target)),
                Err(err) => failed_items.push(DeepCleanFailure {
                    target: item.target.clone(),
                    kind: item.kind,
                    reason: err.message,
                }),
            }
        }

        // 4.5 Automatic host-binding handoff (protocol + shortcuts + Claude track) after L1 desktop removal
        if selection.mode == DeepCleanMode::UninstallAndClean
            && selection.include_l1_app_body
            && !removed_desktop_groups.is_empty()
            && !cleanup.is_empty()
        {
            let has_surviving_desktop_body = live.plan.items.iter().any(|i| {
                i.category == DeepCleanCategory::L1AppBody
                    && i.body_group.as_deref() != Some("cli")
                    && !i.will_remove
            });
            if app == TargetApp::Claude {
                let official_survived = live.plan.items.iter().any(|i| {
                    i.category == DeepCleanCategory::L1AppBody
                        && i.body_group.as_deref() == Some("official")
                        && !i.will_remove
                });
                let store_survived = live.plan.items.iter().any(|i| {
                    i.category == DeepCleanCategory::L1AppBody
                        && i.body_group
                            .as_deref()
                            .is_some_and(|g| g == "store-msix" || g.starts_with("portable:"))
                        && !i.will_remove
                });
                if removed_desktop_groups.contains("official")
                    && !official_survived
                    && store_survived
                {
                    let _ = crate::claude_protocol::write_preferred_claude_track(
                        &self.shared_state,
                        "store",
                    );
                } else if !store_survived && official_survived {
                    let _ = crate::claude_protocol::write_preferred_claude_track(
                        &self.shared_state,
                        "official",
                    );
                }
            }
            if has_surviving_desktop_body {
                if let Ok(scan_report) = crate::scan::scan_all_apps_discovery_only(self) {
                    let (root_opt, exe_opt, kind) = match app {
                        TargetApp::Claude => (
                            scan_report
                                .claude
                                .install_root
                                .as_deref()
                                .map(PathBuf::from),
                            scan_report.claude.exe_path.as_deref().map(PathBuf::from),
                            scan_report.claude.install_kind.as_str(),
                        ),
                        TargetApp::Codex => (
                            scan_report.codex.install_root.as_deref().map(PathBuf::from),
                            scan_report.codex.exe_path.as_deref().map(PathBuf::from),
                            scan_report.codex.install_kind.as_str(),
                        ),
                        TargetApp::Antigravity => {
                            let root = scan_report
                                .antigravity
                                .install_root
                                .as_deref()
                                .map(PathBuf::from);
                            let exe = root
                                .as_deref()
                                .map(|r| r.join("Antigravity.exe"))
                                .filter(|p| p.is_file());
                            (root, exe, scan_report.antigravity.install_kind.as_str())
                        }
                    };
                    if let Some(root) = root_opt {
                        let _ = self.sync_client_host_bindings_for_target(
                            app_name(app),
                            &root,
                            exe_opt.as_deref(),
                            kind,
                        );
                    }
                }
            } else if !removed_portable_roots.is_empty() {
                for removed_root in &removed_portable_roots {
                    let _ = self.host_integration.clear_or_restore_protocol(
                        &self.shared_state,
                        app_name(app),
                        Some(removed_root),
                        None,
                    );
                    let _ = self.host_integration.restore_shortcuts(
                        &self.shared_state,
                        app_name(app),
                        Some(removed_root),
                    );
                }
            } else {
                let _ = self.host_integration.clear_or_restore_protocol(
                    &self.shared_state,
                    app_name(app),
                    None,
                    None,
                );
                let _ = self.host_integration.restore_shortcuts(
                    &self.shared_state,
                    app_name(app),
                    None,
                );
            }
        }

        drop(held_locks);
        let preserved_l4_count = live
            .plan
            .items
            .iter()
            .filter(|i| i.category == DeepCleanCategory::L4UserData && !i.will_remove)
            .count();

        let failed_targets: HashSet<String> = failed_items
            .iter()
            .map(|f| normalized_key(&f.target))
            .collect();
        let succeeded_items: Vec<DeepCleanPlanItem> = cleanup
            .iter()
            .filter(|i| i.will_remove && !failed_targets.contains(&normalized_key(&i.target)))
            .cloned()
            .collect();
        let freed_bytes = compute_deduped_bytes(&succeeded_items, true);

        let backup_dir_str = if !recovery_entries.is_empty() {
            let manifest = RecoveryManifest {
                tx_id: tx_id.clone(),
                app: app_name(app).into(),
                created_at: Utc::now().to_rfc3339(),
                entries: recovery_entries,
            };
            let bytes = serde_json::to_vec_pretty(&manifest)
                .map_err(|e| WorkbenchError::precondition(format!("生成恢复清单失败。{e}")))?;
            let manifest_path = tx_engine::checked_path(&recovery_dir.join("manifest.json"))?;
            tx_engine::write_synced_bytes(&manifest_path, &bytes)?;
            Some(recovery_dir.display().to_string())
        } else {
            None
        };

        let mode_label = match live.plan.mode {
            DeepCleanMode::UninstallAndClean => "卸载并深度清痕",
            DeepCleanMode::CleanTracesOnly => "仅深度清痕/瘦身",
        };
        self.audit_store.try_push(AuditRecord {
            timestamp: Utc::now().to_rfc3339(),
            app: app_name(app).into(),
            action: "deep_clean_execute".into(),
            root_id: None,
            tx_id: Some(tx_id.clone()),
            target_path: format!("deep-clean:{}", app_name(app)),
            before_sha256: Some(live.plan.plan_digest.clone()),
            after_sha256: None,
            backup_path: backup_dir_str.clone(),
            note: format!(
                "{mode_label}（{}）：清理 {} 项，唤起卸载 {} 项，失败 {} 项，保全 {} 项 L4 数据，释放 {} 字节",
                app_name(app),
                removed_items.len(),
                launched_uninstallers.len(),
                failed_items.len(),
                preserved_l4_count,
                freed_bytes
            ),
            files: Vec::new(),
        })?;

        phase_guard.transition(OperationPhase::Finishing)?;

        Ok(DeepCleanExecutionReport {
            app,
            mode: live.plan.mode,
            tx_id,
            removed_items,
            launched_uninstallers,
            failed_items,
            preserved_l4_count,
            freed_bytes,
            backup_dir: backup_dir_str,
        })
    }
}

#[cfg(test)]
mod tests {
    mod acceptance;
    mod macos_cleanup;
    use super::*;
    use crate::audit_store::AuditStore;
    use crate::path_guard::PathGuard;
    use crate::SharedStateRoot;
    use platform::{credential_target_matches_app, is_allowlisted_hkcu_subkey, SystemTraceEntry};
    use std::sync::Mutex;

    struct StaticProbe(Vec<String>);
    impl ProcessProbe for StaticProbe {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Ok(self.0.clone())
        }
    }

    #[derive(Default)]
    struct FakeBackend {
        read_only_installation: Mutex<Option<PathBuf>>,
        trash: Option<PathBuf>,
        hkcu: Mutex<Vec<SystemTraceEntry>>,
        creds: Mutex<Vec<SystemTraceEntry>>,
        msix: Mutex<Vec<SystemTraceEntry>>,
        ran_uninstallers: Mutex<Vec<(PathBuf, Vec<String>)>>,
        reject_uninstaller: bool,
        cancel_with_success: bool,
        simulated_exit: Option<fn(&Path)>,
    }

    impl SystemTraceBackend for FakeBackend {
        fn installation_is_read_only(&self, _: TargetApp, path: &Path) -> bool {
            self.read_only_installation.lock().unwrap().as_deref() == Some(path)
        }

        fn trash_bundle(&self, _: TargetApp, path: &Path, _: &str) -> Result<(), WorkbenchError> {
            let trash = self
                .trash
                .as_ref()
                .ok_or_else(|| WorkbenchError::precondition("用户取消"))?;
            fs::create_dir_all(trash)?;
            fs::rename(path, trash.join(path.file_name().unwrap()))?;
            Ok(())
        }

        fn list_hkcu_keys(&self, _: TargetApp) -> Vec<SystemTraceEntry> {
            self.hkcu.lock().unwrap().clone()
        }
        fn delete_hkcu_key(&self, app: TargetApp, subkey: &str) -> Result<(), WorkbenchError> {
            assert!(is_allowlisted_hkcu_subkey(app, subkey));
            self.hkcu.lock().unwrap().retain(|k| k.target != subkey);
            Ok(())
        }
        fn list_credentials(&self, _: TargetApp) -> Vec<SystemTraceEntry> {
            self.creds.lock().unwrap().clone()
        }
        fn delete_credential(&self, app: TargetApp, target: &str) -> Result<(), WorkbenchError> {
            assert!(credential_target_matches_app(app, target));
            self.creds.lock().unwrap().retain(|k| k.target != target);
            Ok(())
        }
        fn list_msix_packages(&self, _: TargetApp) -> Vec<SystemTraceEntry> {
            self.msix.lock().unwrap().clone()
        }
        fn remove_msix_package(&self, _: TargetApp, full_name: &str) -> Result<(), WorkbenchError> {
            self.msix.lock().unwrap().retain(|k| k.target != full_name);
            Ok(())
        }
        fn run_native_uninstaller(&self, path: &Path, args: &[&str]) -> Result<(), WorkbenchError> {
            if self.reject_uninstaller {
                return Err(WorkbenchError::precondition("用户取消"));
            }
            self.ran_uninstallers.lock().unwrap().push((
                path.to_path_buf(),
                args.iter().map(|s| (*s).to_string()).collect(),
            ));
            if let Some(simulate) = self.simulated_exit {
                simulate(path);
            } else if !self.cancel_with_success {
                // Simulate the official uninstaller removing this fixture.
                // Never run a host binary or recursively delete a supplied path.
                fs::remove_file(path)?;
                fs::remove_dir(path.parent().unwrap())?;
            }
            Ok(())
        }
        fn inspect_advisories(&self, _: TargetApp) -> Vec<String> {
            vec!["Mock CoworkVMService advisory".into()]
        }
    }

    fn make_host_dirs(root: &Path) -> HostDirs {
        let home = root.join("home");
        let roaming = root.join("roaming");
        let local = root.join("local");
        let desktop = home.join("Desktop");
        let start_menu = roaming.join("Microsoft/Windows/Start Menu/Programs");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&roaming).unwrap();
        fs::create_dir_all(&local).unwrap();
        fs::create_dir_all(&desktop).unwrap();
        fs::create_dir_all(&start_menu).unwrap();
        HostDirs {
            from_system: false,
            home_dir: Some(home),
            roaming_app_data: Some(roaming),
            local_app_data: Some(local),
            desktop_dir: Some(desktop),
            start_menu_programs: Some(start_menu),
            macos_library: None,
            applications_dirs: Vec::new(),
            shared_state_base: root.join("state"),
            managed_install_roots: Vec::new(),
            detected_install_roots: Vec::new(),
            l2_state_dirs: Vec::new(),
            protected_roots: Vec::new(),
        }
    }

    #[test]
    fn credential_allowlist_protects_cca_vault_and_matches_claude_targets() {
        assert!(credential_target_matches_app(
            TargetApp::Claude,
            "Claude Code-credentials"
        ));
        assert!(credential_target_matches_app(
            TargetApp::Claude,
            "Claude Safe Storage"
        ));
        assert!(!credential_target_matches_app(
            TargetApp::Claude,
            "org.cca-app-manager.connections/claude-desktop"
        ));
        assert!(!credential_target_matches_app(
            TargetApp::Claude,
            "WindowsLive:target=virtualapp/didlogical"
        ));
        assert!(credential_target_matches_app(
            TargetApp::Codex,
            "Codex Safe Storage"
        ));
        assert!(credential_target_matches_app(
            TargetApp::Antigravity,
            "Antigravity Safe Storage"
        ));
    }

    #[test]
    fn claude_trace_clean_only_purges_vm_caches_session_ids_hkcu_creds_while_preserving_l4() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_host_dirs(tmp.path());
        let roaming = dirs.roaming_app_data.as_ref().unwrap();
        let local = dirs.local_app_data.as_ref().unwrap();
        let home = dirs.home_dir.as_ref().unwrap();

        // Populate realistic Claude footprint (MSIX LocalCache + AppData + VM + Claude Code)
        let msix_roaming = local.join("Packages/Claude_pzs8sxrjxfjjc/LocalCache/Roaming");
        fs::create_dir_all(msix_roaming.join("Claude/vm_bundles")).unwrap();
        fs::write(
            msix_roaming.join("Claude/vm_bundles/rootfs.vhdx"),
            vec![0xAB; 4096],
        )
        .unwrap();
        fs::write(
            msix_roaming.join(".user-data-ids.claude_pzs8sxrjxfjjc"),
            b"device-id-trace",
        )
        .unwrap();
        fs::write(msix_roaming.join("Claude/Cookies"), b"session-cookie").unwrap();
        fs::write(
            msix_roaming.join("Claude/claude_desktop_config.json"),
            b"{\"mcpServers\":{}}",
        )
        .unwrap();

        fs::create_dir_all(roaming.join("Claude/Cache")).unwrap();
        fs::write(roaming.join("Claude/Cache/data_0"), vec![1u8; 2048]).unwrap();
        fs::write(roaming.join("Claude/Local State"), b"{\"os_crypt\":{}}").unwrap();
        fs::write(roaming.join("Claude/config.json"), b"{\"preserve\":true}").unwrap();

        fs::create_dir_all(home.join(".claude/telemetry")).unwrap();
        fs::write(home.join(".claude/telemetry/events.json"), b"[]").unwrap();
        fs::write(home.join(".claude/.credentials.json"), b"{\"token\":\"x\"}").unwrap();
        fs::write(home.join(".claude/settings.json"), b"{\"model\":\"opus\"}").unwrap();
        fs::write(home.join(".claude.json"), b"{\"projects\":{}}").unwrap();
        fs::write(
            dirs.desktop_dir.as_ref().unwrap().join("Claude.lnk"),
            b"lnk",
        )
        .unwrap();

        let backend = FakeBackend::default();
        backend.hkcu.lock().unwrap().push(SystemTraceEntry {
            target: r"Software\Classes\claude".into(),
            label: r"HKCU\Software\Classes\claude".into(),
            detail: "Claude URL".into(),
        });
        backend.creds.lock().unwrap().push(SystemTraceEntry {
            target: "Claude Code-credentials".into(),
            label: "Claude Code-credentials".into(),
            detail: "OAuth".into(),
        });
        backend.msix.lock().unwrap().push(SystemTraceEntry {
            target: "Claude_18.35363.2.0_x64__pzs8sxrjxfjjc".into(),
            label: "Claude MSIX".into(),
            detail: "MSIX".into(),
        });

        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(tmp.path().join("state")),
            PathGuard::empty(),
            AuditStore::open(tmp.path().join("audit.jsonl")),
            crate::default_flavor_id(),
        );

        let selection = DeepCleanSelection {
            mode: DeepCleanMode::CleanTracesOnly,
            include_l1_app_body: true, // MUST be forced false in CleanTracesOnly mode!
            include_l2_tool_state: false,
            include_l3_caches_and_vm: true,
            include_l3_session_and_traces: true,
            include_l3_registry_and_shortcuts: true,
            include_l3_credentials: true,
            include_l4_user_data: false,
            confirm_l4_data_loss: false,
            selected_l1_targets: None,
        };

        let probe_stopped = StaticProbe(vec![]);
        let plan = coord.preview_deep_clean_with_deps(
            TargetApp::Claude,
            &selection,
            &dirs,
            &backend,
            &probe_stopped,
        );
        assert!(!plan.effective_selection.include_l1_app_body);
        assert!(plan
            .items
            .iter()
            .any(|i| i.target.contains("vm_bundles") && i.will_remove));
        assert!(plan
            .items
            .iter()
            .any(|i| i.target.contains(".user-data-ids") && i.will_remove));
        assert!(plan
            .items
            .iter()
            .any(|i| i.kind == DeepCleanItemKind::RegistryHkcu && i.will_remove));
        assert!(plan
            .items
            .iter()
            .any(|i| i.kind == DeepCleanItemKind::Credential && i.will_remove));
        assert!(plan
            .items
            .iter()
            .any(|i| i.kind == DeepCleanItemKind::MsixPackage && !i.will_remove));
        assert!(plan
            .items
            .iter()
            .any(|i| i.category == DeepCleanCategory::L4UserData && !i.will_remove));

        // Running process must block execution
        let probe_running = StaticProbe(vec!["Claude.exe".into()]);
        let blocked = coord
            .execute_deep_clean_with_deps(
                TargetApp::Claude,
                &plan.plan_digest,
                &selection,
                &dirs,
                &backend,
                &probe_running,
            )
            .unwrap_err();
        assert_eq!(blocked.code, ErrorCode::ProcessRunning);

        // Stale plan digest must be rejected
        let stale = coord
            .execute_deep_clean_with_deps(
                TargetApp::Claude,
                &"0".repeat(64),
                &selection,
                &dirs,
                &backend,
                &probe_stopped,
            )
            .unwrap_err();
        assert_eq!(stale.code, ErrorCode::PreconditionFailed);

        // Execute with exact plan_digest
        let report = coord
            .execute_deep_clean_with_deps(
                TargetApp::Claude,
                &plan.plan_digest,
                &selection,
                &dirs,
                &backend,
                &probe_stopped,
            )
            .unwrap();
        assert!(report.failed_items.is_empty());
        assert!(report.launched_uninstallers.is_empty());
        assert!(report.preserved_l4_count >= 3);
        assert!(report.freed_bytes >= 6144);

        // Traces, VM bundles, cookies, user-data-ids, HKCU, shortcuts, credentials are ALL GONE
        assert!(!msix_roaming.join("Claude/vm_bundles").exists());
        assert!(!msix_roaming
            .join(".user-data-ids.claude_pzs8sxrjxfjjc")
            .exists());
        assert!(!msix_roaming.join("Claude/Cookies").exists());
        assert!(!roaming.join("Claude/Cache").exists());
        assert_eq!(
            fs::read(roaming.join("Claude/Local State")).unwrap(),
            br#"{"os_crypt":{}}"#
        );
        assert!(!home.join(".claude/telemetry").exists());
        assert!(!home.join(".claude/.credentials.json").exists());
        assert!(!dirs
            .desktop_dir
            .as_ref()
            .unwrap()
            .join("Claude.lnk")
            .exists());
        assert!(backend.hkcu.lock().unwrap().is_empty());
        assert!(backend.creds.lock().unwrap().is_empty());
        // MSIX package NOT uninstalled in CleanTracesOnly mode
        assert_eq!(backend.msix.lock().unwrap().len(), 1);
        // L4 configs & MCP files 100% PRESERVED!
        assert!(msix_roaming
            .join("Claude/claude_desktop_config.json")
            .is_file());
        assert!(roaming.join("Claude/config.json").is_file());
        assert!(home.join(".claude/settings.json").is_file());
        assert!(home.join(".claude.json").is_file());

        // Audit record persisted
        let records = coord.audit_store.list().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].action, "deep_clean_execute");
    }

    #[test]
    fn uninstall_and_clean_enforces_l4_confirmation_and_invokes_native_uninstaller() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_host_dirs(tmp.path());
        let local = dirs.local_app_data.as_ref().unwrap();
        let home = dirs.home_dir.as_ref().unwrap();

        let ag_prog = local.join("Programs/Antigravity");
        fs::create_dir_all(&ag_prog).unwrap();
        let uninst = ag_prog.join("Uninstall Antigravity.exe");
        fs::write(&uninst, b"MZ-dummy-uninstaller").unwrap();
        fs::create_dir_all(local.join("antigravity-updater")).unwrap();
        fs::write(
            local.join("antigravity-updater/installer.exe"),
            vec![0u8; 1024],
        )
        .unwrap();
        fs::create_dir_all(home.join(".gemini/antigravity")).unwrap();
        fs::write(home.join(".gemini/antigravity/installation_id"), b"id-123").unwrap();
        fs::write(home.join(".gemini/antigravity/state.pb"), b"user-chat").unwrap();

        let backend = FakeBackend::default();
        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(tmp.path().join("state")),
            PathGuard::empty(),
            AuditStore::open(tmp.path().join("audit.jsonl")),
            crate::default_flavor_id(),
        );
        let probe = StaticProbe(vec![]);

        let l4_unconfirmed = DeepCleanSelection {
            mode: DeepCleanMode::UninstallAndClean,
            include_l1_app_body: true,
            include_l2_tool_state: true,
            include_l3_caches_and_vm: true,
            include_l3_session_and_traces: true,
            include_l3_registry_and_shortcuts: true,
            include_l3_credentials: false,
            include_l4_user_data: true,
            confirm_l4_data_loss: false,
            selected_l1_targets: None,
        };
        let plan = coord.preview_deep_clean_with_deps(
            TargetApp::Antigravity,
            &l4_unconfirmed,
            &dirs,
            &backend,
            &probe,
        );
        assert!(plan.l4_confirmation_required);

        // Must refuse L4 without confirm_l4_data_loss
        let err = coord
            .execute_deep_clean_with_deps(
                TargetApp::Antigravity,
                &plan.plan_digest,
                &l4_unconfirmed,
                &dirs,
                &backend,
                &probe,
            )
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::L4ConfirmationRequired);

        // Confirm L4 -> runs native uninstaller & removes updater + L4 directory cleanly
        let l4_confirmed = DeepCleanSelection {
            confirm_l4_data_loss: true,
            ..l4_unconfirmed
        };
        let report = coord
            .execute_deep_clean_with_deps(
                TargetApp::Antigravity,
                &plan.plan_digest,
                &l4_confirmed,
                &dirs,
                &backend,
                &probe,
            )
            .unwrap();
        assert!(report.failed_items.is_empty());
        assert_eq!(report.launched_uninstallers.len(), 1);
        assert_eq!(backend.ran_uninstallers.lock().unwrap().len(), 1);
        assert!(!local.join("antigravity-updater").exists());
        assert!(!home.join(".gemini/antigravity").exists());
    }

    #[test]
    fn codex_scanner_detects_orphaned_tmp_leaks_and_safe_remover_never_follows_symlink() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_host_dirs(tmp.path());
        let home = dirs.home_dir.as_ref().unwrap();

        let dot_codex = home.join(".codex");
        fs::create_dir_all(&dot_codex).unwrap();
        fs::write(
            dot_codex.join("..codex-global-state.json.tmp-1788496457085-abc"),
            b"orphan-tmp",
        )
        .unwrap();
        fs::write(dot_codex.join("config.toml"), b"model = \"gpt-5\"\n").unwrap();

        // Create external directory + symlink inside a cache folder to verify non-following deletion
        let external_precious = tmp.path().join("external-precious-data");
        fs::create_dir_all(&external_precious).unwrap();
        fs::write(external_precious.join("keep.txt"), b"DO-NOT-DELETE").unwrap();
        let cache_dir = dot_codex.join("Cache");
        fs::create_dir_all(&cache_dir).unwrap();
        fs::write(cache_dir.join("junk.bin"), b"junk").unwrap();
        #[cfg(windows)]
        let linked = {
            let link_path = cache_dir.join("linked");
            if std::os::windows::fs::symlink_dir(&external_precious, &link_path).is_ok() {
                true
            } else {
                // Non-elevated Windows without Developer Mode still allows NTFS directory junctions.
                std::process::Command::new("cmd")
                    .args(["/C", "mklink", "/J"])
                    .arg(&link_path)
                    .arg(&external_precious)
                    .output()
                    .is_ok_and(|o| o.status.success())
            }
        };
        #[cfg(unix)]
        let linked =
            std::os::unix::fs::symlink(&external_precious, cache_dir.join("linked")).is_ok();

        let backend = FakeBackend::default();
        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(tmp.path().join("state")),
            PathGuard::empty(),
            AuditStore::open(tmp.path().join("audit.jsonl")),
            crate::default_flavor_id(),
        );
        let probe = StaticProbe(vec![]);
        let sel = DeepCleanSelection {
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
        };
        let plan =
            coord.preview_deep_clean_with_deps(TargetApp::Codex, &sel, &dirs, &backend, &probe);
        assert!(plan
            .items
            .iter()
            .any(|i| i.target.contains(".tmp-") && i.will_remove));
        let report = coord
            .execute_deep_clean_with_deps(
                TargetApp::Codex,
                &plan.plan_digest,
                &sel,
                &dirs,
                &backend,
                &probe,
            )
            .unwrap();
        assert!(report.failed_items.is_empty());
        assert!(!dot_codex
            .join("..codex-global-state.json.tmp-1788496457085-abc")
            .exists());
        assert!(!cache_dir.exists());
        assert!(dot_codex.join("config.toml").is_file());
        // External symlink target MUST remain 100% intact!
        if linked {
            assert_eq!(
                fs::read(external_precious.join("keep.txt")).unwrap(),
                b"DO-NOT-DELETE"
            );
        }
    }

    #[test]
    fn claude_cleanup_findings_scrubs_json_account_keys_ant_did_and_backs_up_with_sha256() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = make_host_dirs(tmp.path());
        let local = dirs.local_app_data.as_ref().unwrap();
        let roaming = dirs.roaming_app_data.as_ref().unwrap();
        let home = dirs.home_dir.as_ref().unwrap();

        // Populate Claude-Data/ant-did + ant-device-registry.json + MSIX secondary ant-did
        fs::create_dir_all(local.join("Claude-Data")).unwrap();
        fs::write(local.join("Claude-Data/ant-did"), b"did-uuid-1").unwrap();
        fs::write(
            local.join("Claude-Data/ant-device-registry.json"),
            b"{\"device\":\"x\"}",
        )
        .unwrap();

        let msix_local_state = local.join("Packages/Claude_pzs8sxrjxfjjc/LocalState");
        fs::create_dir_all(&msix_local_state).unwrap();
        fs::write(msix_local_state.join("ant-did"), b"did-uuid-msix-2").unwrap();

        // Populate Roaming\Claude with LevelCache, config.json.corrupt-*, config.json.journal, config.json
        let roaming_claude = roaming.join("Claude");
        fs::create_dir_all(roaming_claude.join("LevelCache")).unwrap();
        fs::write(roaming_claude.join("LevelCache/000001.ldb"), b"index").unwrap();
        fs::write(
            roaming_claude.join("config.json.corrupt-1700000000"),
            b"corrupt",
        )
        .unwrap();
        fs::write(
            roaming_claude.join("config.json.journal"),
            b"journal-old-login",
        )
        .unwrap();
        fs::write(
            roaming_claude.join("claude_desktop_config.json"),
            b"{\"mcpServers\":{\"my-mcp\":{}}}",
        )
        .unwrap();

        // Populate ~/.claude.json with BOTH OAuth fields (must be scrubbed) AND MCP/projects (must survive!)
        fs::write(
            home.join(".claude.json"),
            r#"{
  "oauthAccount": { "accountUuid": "secret-uuid", "emailAddress": "a@example.com" },
  "accountUuid": "secret-uuid",
  "oauth:tokenCache": "secret-token",
  "mcpServers": { "my-mcp": { "command": "node" } },
  "projects": { "/workspace/demo": { "hasTrustDialogAccepted": true } },
  "customUserFlag": 42
}"#,
        )
        .unwrap();

        // Also test HKCU Run value allowlist check
        assert!(is_allowlisted_hkcu_subkey(
            TargetApp::Claude,
            r"Software\Microsoft\Windows\CurrentVersion\Run::Claude"
        ));
        assert!(is_allowlisted_hkcu_subkey(
            TargetApp::Claude,
            r"Software\Policies\Claude"
        ));
        assert!(!is_allowlisted_hkcu_subkey(
            TargetApp::Claude,
            r"Software\Microsoft\Windows\CurrentVersion\Run::OneDrive"
        ));

        let backend = FakeBackend::default();
        backend.hkcu.lock().unwrap().push(SystemTraceEntry {
            target: r"Software\Microsoft\Windows\CurrentVersion\Run::Claude".into(),
            label: "HKCU\\...\\Run 自启值：Claude".into(),
            detail: "Run".into(),
        });

        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(tmp.path().join("state")),
            PathGuard::empty(),
            AuditStore::open(tmp.path().join("audit.jsonl")),
            crate::default_flavor_id(),
        );
        let probe = StaticProbe(vec![]);
        let sel = DeepCleanSelection {
            mode: DeepCleanMode::CleanTracesOnly,
            include_l1_app_body: false,
            include_l2_tool_state: false,
            include_l3_caches_and_vm: true,
            include_l3_session_and_traces: true,
            include_l3_registry_and_shortcuts: true,
            include_l3_credentials: false,
            include_l4_user_data: false,
            confirm_l4_data_loss: false,
            selected_l1_targets: None,
        };

        let plan =
            coord.preview_deep_clean_with_deps(TargetApp::Claude, &sel, &dirs, &backend, &probe);
        // Protected items summary must highlight CCA vault + MCP + projects
        assert!(plan
            .protected_items
            .iter()
            .any(|p| p.label.contains("CCA-App-Manager") && p.present));
        assert!(plan
            .protected_items
            .iter()
            .any(|p| p.label.contains("claude_desktop_config.json") && p.present));
        // Preview must never leak secret token values, only key names
        let scrub_item = plan
            .items
            .iter()
            .find(|i| {
                i.kind == DeepCleanItemKind::JsonAccountScrub && i.target.ends_with(".claude.json")
            })
            .expect("should detect ~/.claude.json account scrub");
        assert!(scrub_item.will_remove);
        assert!(scrub_item.detail.contains("oauthAccount"));
        assert!(!scrub_item.detail.contains("secret-token"));
        assert!(!scrub_item.detail.contains("a@example.com"));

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
        assert!(report.failed_items.is_empty());

        // Recovery backup directory with manifest.json MUST have been created!
        let backup_dir =
            PathBuf::from(report.backup_dir.expect("recovery backup dir should exist"));
        assert!(backup_dir.join("manifest.json").is_file());

        // ant-did, ant-device-registry.json, MSIX ant-did, LevelCache, corrupt-*, journal ALL GONE
        assert!(!local.join("Claude-Data/ant-did").exists());
        assert!(!local.join("Claude-Data/ant-device-registry.json").exists());
        assert!(!msix_local_state.join("ant-did").exists());
        assert!(!roaming_claude.join("LevelCache").exists());
        assert!(!roaming_claude
            .join("config.json.corrupt-1700000000")
            .exists());
        assert!(!roaming_claude.join("config.json.journal").exists());
        assert!(backend.hkcu.lock().unwrap().is_empty());

        // ~/.claude.json SURVIVED with MCP, projects, and customUserFlag 100% intact, while login keys were scrubbed!
        let scrubbed_raw = fs::read_to_string(home.join(".claude.json")).unwrap();
        let scrubbed_json: serde_json::Value = serde_json::from_str(&scrubbed_raw).unwrap();
        assert!(scrubbed_json.get("oauthAccount").is_none());
        assert!(scrubbed_json.get("accountUuid").is_none());
        assert!(scrubbed_json.get("oauth:tokenCache").is_none());
        assert_eq!(scrubbed_json["mcpServers"]["my-mcp"]["command"], "node");
        assert_eq!(
            scrubbed_json["projects"]["/workspace/demo"]["hasTrustDialogAccepted"],
            true
        );
        assert_eq!(scrubbed_json["customUserFlag"], 42);
        assert!(roaming_claude.join("claude_desktop_config.json").is_file());
    }

    #[test]
    fn selective_l1_uninstall_removes_only_chosen_body_protects_surviving_shortcuts_and_preserves_cli(
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let mut dirs = make_host_dirs(tmp.path());
        let local = dirs.local_app_data.clone().unwrap();
        let home = dirs.home_dir.clone().unwrap();
        let desktop = dirs.desktop_dir.clone().unwrap();

        // 1. Official Squirrel Claude
        let squirrel = local.join("AnthropicClaude");
        fs::create_dir_all(&squirrel).unwrap();
        fs::write(squirrel.join("Update.exe"), b"MZ-squirrel").unwrap();
        // 2. Managed portable copy
        let portable = home.join(".claude/portable-app");
        fs::create_dir_all(&portable).unwrap();
        fs::write(portable.join("Claude.exe"), b"MZ-portable").unwrap();
        dirs.managed_install_roots.push(portable.clone());
        // 3. Native Claude Code CLI
        fs::create_dir_all(home.join(".local/bin")).unwrap();
        fs::write(home.join(".local/bin/claude.exe"), b"MZ-cli").unwrap();
        // 4. Shared Desktop shortcut + HKCU protocol + MSIX Store package
        fs::write(desktop.join("Claude.lnk"), b"lnk").unwrap();

        let backend = FakeBackend::default();
        backend.msix.lock().unwrap().push(SystemTraceEntry {
            target: "Claude_19.9903.1.0_x64__pzs8sxrjxfjjc".into(),
            label: "MSIX 商店包：Claude".into(),
            detail: "MSIX".into(),
        });
        backend.hkcu.lock().unwrap().push(SystemTraceEntry {
            target: r"Software\Classes\claude".into(),
            label: "HKCU\\Software\\Classes\\claude".into(),
            detail: "proto".into(),
        });

        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(tmp.path().join("state")),
            PathGuard::empty(),
            AuditStore::open(tmp.path().join("audit.jsonl")),
            crate::default_flavor_id(),
        );
        let probe = StaticProbe(vec![]);
        let portable_group = roots::portable_body_group_id(&portable);

        // Select ONLY portable copy (keeping Official, Store MSIX, and Claude Code CLI intact)
        let partial_sel = DeepCleanSelection {
            mode: DeepCleanMode::UninstallAndClean,
            include_l1_app_body: true,
            include_l2_tool_state: false,
            include_l3_caches_and_vm: false,
            include_l3_session_and_traces: false,
            include_l3_registry_and_shortcuts: true,
            include_l3_credentials: false,
            include_l4_user_data: false,
            confirm_l4_data_loss: false,
            selected_l1_targets: Some(vec![portable_group.clone()]),
        };

        let plan = coord.preview_deep_clean_with_deps(
            TargetApp::Claude,
            &partial_sel,
            &dirs,
            &backend,
            &probe,
        );
        // Only portable copy is scheduled for removal; official, store-msix, cli, shortcut, and HKCU are protected!
        assert!(plan
            .items
            .iter()
            .any(|i| i.body_group.as_deref() == Some(portable_group.as_str()) && i.will_remove));
        assert!(plan
            .items
            .iter()
            .filter(|i| i.body_group.as_deref() == Some("official"))
            .all(|i| !i.will_remove));
        assert!(plan
            .items
            .iter()
            .filter(|i| i.body_group.as_deref() == Some("store-msix"))
            .all(|i| !i.will_remove));
        assert!(plan
            .items
            .iter()
            .filter(|i| i.body_group.as_deref() == Some("cli"))
            .all(|i| !i.will_remove));
        assert!(plan
            .items
            .iter()
            .filter(|i| matches!(
                i.kind,
                DeepCleanItemKind::RegistryHkcu | DeepCleanItemKind::Shortcut
            ))
            .all(|i| !i.will_remove));
        assert!(plan
            .advisories
            .iter()
            .any(|a| a.contains("检测到仍有其他桌面版本保留")));

        // Tampering with selected_l1_targets against old plan_digest MUST fail closed!
        let tampered_sel = DeepCleanSelection {
            selected_l1_targets: Some(vec!["store-msix".into()]),
            ..partial_sel.clone()
        };
        let tamper_err = coord
            .execute_deep_clean_with_deps(
                TargetApp::Claude,
                &plan.plan_digest,
                &tampered_sel,
                &dirs,
                &backend,
                &probe,
            )
            .unwrap_err();
        assert_eq!(tamper_err.code, ErrorCode::PreconditionFailed);

        // Execute the exact previewed partial uninstall
        let report = coord
            .execute_deep_clean_with_deps(
                TargetApp::Claude,
                &plan.plan_digest,
                &partial_sel,
                &dirs,
                &backend,
                &probe,
            )
            .unwrap();
        assert!(report.failed_items.is_empty());
        assert!(!portable.exists());
        assert!(squirrel.exists());
        assert_eq!(backend.msix.lock().unwrap().len(), 1);
        assert!(home.join(".local/bin/claude.exe").is_file());
        assert!(desktop.join("Claude.lnk").is_file());
        assert_eq!(backend.hkcu.lock().unwrap().len(), 1);

        // Now uninstall ALL remaining desktop bodies ("official" + "store-msix") while keeping "cli" unchecked!
        let full_desktop_sel = DeepCleanSelection {
            selected_l1_targets: Some(vec!["official".into(), "store-msix".into()]),
            ..partial_sel
        };
        let plan2 = coord.preview_deep_clean_with_deps(
            TargetApp::Claude,
            &full_desktop_sel,
            &dirs,
            &backend,
            &probe,
        );
        // No desktop body survives -> shortcut & HKCU ARE scheduled for removal, while CLI stays untouched!
        assert!(plan2
            .items
            .iter()
            .any(|i| i.kind == DeepCleanItemKind::Shortcut && i.will_remove));
        assert!(plan2
            .items
            .iter()
            .any(|i| i.kind == DeepCleanItemKind::RegistryHkcu && i.will_remove));
        assert!(plan2
            .items
            .iter()
            .filter(|i| i.body_group.as_deref() == Some("cli"))
            .all(|i| !i.will_remove));

        let report2 = coord
            .execute_deep_clean_with_deps(
                TargetApp::Claude,
                &plan2.plan_digest,
                &full_desktop_sel,
                &dirs,
                &backend,
                &probe,
            )
            .unwrap();
        assert!(report2.failed_items.is_empty());
        assert!(!squirrel.exists());
        assert!(backend.msix.lock().unwrap().is_empty());
        assert!(!desktop.join("Claude.lnk").exists());
        assert!(backend.hkcu.lock().unwrap().is_empty());
        // Claude Code CLI SURVIVED!
        assert!(home.join(".local/bin/claude.exe").is_file());
    }
}
