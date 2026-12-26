//! Guarded Windows coordinator for Claude Desktop (`18.35363+`) in-process portal hooks
//! (system tray, application menu, 3P sidebar footer, and same-window-bounds 1P <-> 3P relaunch).
//!
//! Enforces:
//! - Windows ONLY (refuses macOS `.app` because ad-hoc re-signing breaks Cowork virtualization
//!   entitlements & Keychain access groups).
//! - Writable Squirrel or MSIX portable clone (`PathGuard` + `Claude.exe` PE Integrity hash sync).
//! - `Claude.exe` + `cowork-svc.exe` process guard via `begin_mutation`.
//! - Clean coexistence with Claude dual-ASAR localization: removing the portal strips ONLY
//!   `CCA_CLAUDE_PORTAL` hooks when localization is present (re-syncing `Claude.exe` PE hash),
//!   or restores byte-exact original `app.asar` + `Claude.exe` when localization is absent.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

pub use adapter_claude::ClaudePortalWebAction;
use adapter_claude::{
    inspect_claude_portal_installed, plan_claude_portal_file, plan_claude_portal_strip_file,
    ClaudePortalConfig,
};
use asar_core::parser::file_sha256_hex;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClaudePortalApplyResult {
    pub tx_id: String,
    pub already_up_to_date: bool,
    pub main_process_chunk: String,
    pub touched_entries: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClaudePortalRemoveResult {
    pub tx_id: String,
    pub preserved_localization: bool,
    pub already_clean: bool,
}

/// Optional brand visuals and allowlisted web links compiled from the build flavor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClaudePortalExtras {
    pub balance_helper: Option<(String, String)>,
    pub badge_icon_data_url: Option<String>,
    pub theme_accent: Option<String>,
    pub actions: Vec<ClaudePortalWebAction>,
}

pub(crate) fn has_coexisting_claude_localization(
    backups_dir: &Path,
    target: &InstallTargetFiles,
) -> bool {
    let Ok(Some(backup)) = load_active_backup(backups_dir) else {
        return false;
    };
    if let Some(sec_path) = &target.secondary_asar {
        if let Some(entry) = backup
            .files
            .iter()
            .find(|f| f.role == "secondary_asar" || f.relative_path.ends_with("ion-dist.asar"))
        {
            if let Ok(curr_sha) = file_sha256_hex(sec_path) {
                if !curr_sha.eq_ignore_ascii_case(&entry.original_sha256) {
                    return true;
                }
            }
        }
    }
    if let Some(entry) = backup
        .files
        .iter()
        .find(|f| f.role == "primary_asar" || f.relative_path.ends_with("app.asar"))
    {
        let backup_primary = backups_dir
            .join(&backup.backup_id)
            .join("files")
            .join(&entry.stored_filename);
        if let (Ok(orig_asar), Ok(curr_asar)) = (
            asar_core::open_header(&backup_primary),
            asar_core::open_header(&target.primary_asar),
        ) {
            let portal_owned = [
                adapter_claude::CLAUDE_LAUNCHER_ENTRY,
                adapter_claude::CLAUDE_MAIN_VIEW_PRELOAD,
                adapter_claude::CLAUDE_PORTAL_MAIN_MODULE_ENTRY,
                adapter_claude::CLAUDE_PORTAL_CONFIG_ENTRY,
            ];
            for item in orig_asar.entries() {
                if item.unpacked || item.is_symlink || item.offset.is_none() {
                    continue;
                }
                let rel = item.relative_path.as_str();
                if !rel.ends_with(".js") || portal_owned.contains(&rel) {
                    continue;
                }
                let Some(curr_meta) = curr_asar.entry(rel) else {
                    return true;
                };
                if curr_meta.size != item.size
                    || curr_meta.integrity.as_ref().map(|i| &i.hash)
                        != item.integrity.as_ref().map(|i| &i.hash)
                {
                    return true;
                }
                if item.integrity.is_none() {
                    if let (Ok(a), Ok(b)) = (
                        orig_asar.read_entry_bytes(rel),
                        curr_asar.read_entry_bytes(rel),
                    ) {
                        if a != b {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

impl OperationCoordinator {
    /// Install or idempotently update Claude Desktop's Windows-only in-process portal
    /// (system tray, application menu, 3P bottom footer, and same-window-bounds 1P <-> 3P
    /// relaunch) with atomic `app.asar` + `Claude.exe` PE Integrity hash synchronization.
    pub fn apply_claude_in_process_portal(
        &self,
        asar_path: &Path,
        brand_name: &str,
        website_url: Option<String>,
        allow_mode_relaunch: bool,
        probe: &dyn ProcessProbe,
    ) -> Result<ClaudePortalApplyResult, WorkbenchError> {
        self.apply_claude_in_process_portal_with_extras(
            asar_path,
            brand_name,
            website_url,
            allow_mode_relaunch,
            ClaudePortalExtras::default(),
            probe,
        )
    }

    /// Install or idempotently update Claude Desktop's Windows-only unified in-process portal
    /// with brand logo, accent color, and allowlisted quick links from the build flavor.
    pub fn apply_claude_in_process_portal_with_extras(
        &self,
        asar_path: &Path,
        brand_name: &str,
        website_url: Option<String>,
        allow_mode_relaunch: bool,
        extras: ClaudePortalExtras,
        probe: &dyn ProcessProbe,
    ) -> Result<ClaudePortalApplyResult, WorkbenchError> {
        let config = ClaudePortalConfig {
            balance_helper: extras.balance_helper,
            model_endpoint: None,
            allow_custom_endpoints: false,
            brand_name: brand_name.trim().to_string(),
            website_url,
            allow_mode_relaunch,
            badge_icon_data_url: extras.badge_icon_data_url,
            theme_accent: extras.theme_accent,
            actions: extras.actions,
        };

        self.apply_claude_portal_config(asar_path, config, probe)
    }

    /// Use the same distribution configuration as the read-only plugin check.
    pub fn apply_claude_portal_config(
        &self,
        asar_path: &Path,
        config: ClaudePortalConfig,
        probe: &dyn ProcessProbe,
    ) -> Result<ClaudePortalApplyResult, WorkbenchError> {
        if self
            .flavor_id
            .eq_ignore_ascii_case(crate::default_flavor_id())
        {
            return Err(WorkbenchError::precondition(
                "当前构建配置未启用进程内客户端入口。",
            ));
        }
        if !cfg!(windows) {
            return Err(WorkbenchError::precondition(
                "Claude Desktop 进程内入口仅支持 Windows（macOS 请使用 Remote MCP 与 macOS 服务菜单以保留 Cowork 虚拟化权限）。",
            ));
        }
        let target = self.resolve_install_target_from_asar("claude", asar_path)?;
        if target.exe_path.is_none() {
            return Err(WorkbenchError::precondition(
                "未定位到与 app.asar 同级的 Claude.exe，已中止以防 PE 完整性哈希失配。",
            ));
        }
        let tx_id = tx_engine::next_tx_id("claude-portal-install");
        let sig_verifier = self.signature_verifier_for("claude");

        let session = self.begin_mutation(
            &target,
            InstallMutation::ClaudePortalInstall,
            &tx_id,
            [],
            sig_verifier.as_ref(),
            probe,
        )?;
        let lock = &session.locks.install;
        let target = &session.target;

        session.phase.checkpoint()?;
        let scratch = electron_state::PatchScratch::planning(lock)?;
        let plan = plan_claude_portal_file(
            &target.primary_asar,
            &config,
            &asar_core::spooled_replacements(scratch.path()),
        )?;

        if plan.already_up_to_date && tx_engine::fault_injection::current() == CrashPoint::None {
            let backups_dir = lock.backups_dir();
            let classification =
                classify_install_baseline(target, &backups_dir, sig_verifier.as_ref())
                    .map_err(|e| self.baseline_error(&session.phase, lock, target, e))?;
            if classification.state == InstallBaselineState::PatchedByCca {
                let active_backup = classification.active_backup.as_ref().ok_or_else(|| {
                    WorkbenchError::new(
                        ErrorCode::ManualReviewRequired,
                        "已修改状态缺少活动 BackupSet",
                    )
                })?;
                electron_state::baseline::verify_backup_contents(&backups_dir, active_backup)
                    .map_err(|e| self.baseline_error(&session.phase, lock, target, e))?;
                if let Some(ref exe_path) = target.exe_path {
                    if let (Ok(exe_bytes), Some(curr_hdr)) = (
                        fs::read(exe_path),
                        classification.current_header_hashes.get("primary_asar"),
                    ) {
                        if let Ok(embedded) =
                            asar_core::read_embedded_asar_hash_bytes(&exe_bytes, "app.asar")
                        {
                            if !embedded.eq_ignore_ascii_case(curr_hdr) {
                                return Err(WorkbenchError::new(
                                    ErrorCode::IntegrityMismatch,
                                    "Claude.exe 内嵌 app.asar 完整性哈希与当前 app.asar 不一致，请先还原后重试。",
                                ));
                            }
                        }
                    }
                }
                session.enter_finishing()?;
                self.audit_store.try_push(AuditRecord {
                    timestamp: chrono::Utc::now().to_rfc3339(),
                    app: "claude".into(),
                    action: "claude-portal-install".into(),
                    root_id: Some(lock.root_id().to_string()),
                    tx_id: Some(tx_id.clone()),
                    target_path: target.primary_asar.display().to_string(),
                    before_sha256: classification
                        .current_file_hashes
                        .get("primary_asar")
                        .cloned(),
                    after_sha256: classification
                        .current_file_hashes
                        .get("primary_asar")
                        .cloned(),
                    backup_path: None,
                    files: vec![],
                    note: "Claude Desktop 进程内入口幂等复核通过（零字节重写）".into(),
                })?;
                self.remember_compatibility(
                    &session.target,
                    crate::compatibility::Change::Plugin(true),
                );
                return Ok(ClaudePortalApplyResult {
                    tx_id,
                    already_up_to_date: true,
                    main_process_chunk: plan.report.main_process_chunk,
                    touched_entries: plan.touched_entries,
                });
            }
            return Err(WorkbenchError::new(
                ErrorCode::ManualReviewRequired,
                "检测到进程内入口但基线状态或活动备份不一致，请先检查并还原。",
            ));
        }

        let note = format!(
            "安装 Claude Desktop 进程内入口（托盘/菜单/底栏/同窗口切线，{}，修改 {} 项）",
            config.brand_name,
            plan.touched_entries.len()
        );
        let _patch = execute_versioned_asar_patch_with_precommit(
            lock,
            target,
            &plan.spec,
            None,
            &[],
            None,
            session.adapter.bundle_sync,
            &tx_id,
            &self.flavor_id,
            &note,
            sig_verifier.as_ref(),
            &self.audit_store,
            self.bundle_signer.as_ref(),
            &mut || session.enter_wal_commit(),
        )
        .map_err(|e| self.baseline_error(&session.phase, lock, target, e))?;

        session.enter_finishing()?;
        self.remember_compatibility(&session.target, crate::compatibility::Change::Plugin(true));
        Ok(ClaudePortalApplyResult {
            tx_id,
            already_up_to_date: false,
            main_process_chunk: plan.report.main_process_chunk,
            touched_entries: plan.touched_entries,
        })
    }

    /// Remove Claude Desktop's in-process portal cleanly:
    /// - If localization is also installed, strips ONLY `CCA_CLAUDE_PORTAL` hooks and re-syncs
    ///   `Claude.exe` PE Integrity hash so localization remains intact.
    /// - Otherwise restores byte-exact stock `app.asar` and `Claude.exe` from the versioned backup.
    pub fn remove_claude_in_process_portal(
        &self,
        asar_path: &Path,
        probe: &dyn ProcessProbe,
    ) -> Result<ClaudePortalRemoveResult, WorkbenchError> {
        if !cfg!(windows) {
            return Err(WorkbenchError::precondition(
                "Claude Desktop 进程内入口移除仅支持 Windows。",
            ));
        }
        let target = self.resolve_install_target_from_asar("claude", asar_path)?;
        if target.exe_path.is_none() {
            return Err(WorkbenchError::precondition(
                "未定位到与 app.asar 同级的 Claude.exe，已中止移除以防 PE 完整性哈希失配。",
            ));
        }
        let tx_id = tx_engine::next_tx_id("claude-portal-remove");
        let sig_verifier = self.signature_verifier_for("claude");

        let session = self.begin_mutation(
            &target,
            InstallMutation::ClaudePortalRemove,
            &tx_id,
            [],
            sig_verifier.as_ref(),
            probe,
        )?;
        let lock = &session.locks.install;
        let target = &session.target;

        if !inspect_claude_portal_installed(&target.primary_asar)? {
            session.enter_finishing()?;
            self.remember_compatibility(
                &session.target,
                crate::compatibility::Change::Plugin(false),
            );
            return Ok(ClaudePortalRemoveResult {
                tx_id,
                preserved_localization: false,
                already_clean: true,
            });
        }

        let scratch = electron_state::PatchScratch::planning(lock)?;
        let strip_plan = plan_claude_portal_strip_file(
            &target.primary_asar,
            &asar_core::spooled_replacements(scratch.path()),
        )?;
        let keep_localization = has_coexisting_claude_localization(&lock.backups_dir(), target);

        if keep_localization {
            if !strip_plan.already_up_to_date {
                let _patch = execute_versioned_asar_patch_with_precommit(
                    lock,
                    target,
                    &strip_plan.spec,
                    None,
                    &[],
                    None,
                    session.adapter.bundle_sync,
                    &tx_id,
                    &self.flavor_id,
                    "移除 Claude Desktop 进程内入口（保留既有汉化并同步 PE 哈希）",
                    sig_verifier.as_ref(),
                    &self.audit_store,
                    self.bundle_signer.as_ref(),
                    &mut || session.enter_wal_commit(),
                )
                .map_err(|e| self.baseline_error(&session.phase, lock, target, e))?;
            }
            session.enter_finishing()?;
            self.remember_compatibility(
                &session.target,
                crate::compatibility::Change::Plugin(false),
            );
            return Ok(ClaudePortalRemoveResult {
                tx_id,
                preserved_localization: true,
                already_clean: false,
            });
        }

        let _journal = execute_versioned_restore_with_precommit(
            lock,
            target,
            &[],
            None,
            &tx_id,
            &self.flavor_id,
            sig_verifier.as_ref(),
            &self.audit_store,
            &mut || session.enter_wal_commit(),
        )
        .map_err(|e| self.baseline_error(&session.phase, lock, target, e))?;

        session.enter_finishing()?;
        self.remember_compatibility(&session.target, crate::compatibility::Change::Plugin(false));
        Ok(ClaudePortalRemoveResult {
            tx_id,
            preserved_localization: false,
            already_clean: false,
        })
    }
}
