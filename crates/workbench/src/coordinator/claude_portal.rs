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

fn has_coexisting_claude_localization(
    lock: &TargetLockGuard,
    target: &InstallTargetFiles,
    main_process_chunk: &str,
) -> bool {
    let backups_dir = lock.backups_dir();
    let Ok(Some(backup)) = load_active_backup(&backups_dir) else {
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
            if let (Ok(orig_chunk), Ok(curr_chunk)) = (
                orig_asar.read_entry_bytes(main_process_chunk),
                curr_asar.read_entry_bytes(main_process_chunk),
            ) {
                if orig_chunk != curr_chunk {
                    return true;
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
        if !cfg!(any(windows, test)) {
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

        let config = ClaudePortalConfig {
            brand_name: brand_name.trim().to_string(),
            website_url,
            allow_mode_relaunch,
        };

        session.phase.checkpoint()?;
        let scratch = electron_state::PatchScratch::planning(lock)?;
        let plan = plan_claude_portal_file(
            &target.primary_asar,
            &config,
            &asar_core::spooled_replacements(scratch.path()),
        )?;

        if plan.already_up_to_date && tx_engine::fault_injection::current() == CrashPoint::None {
            session.enter_finishing()?;
            self.audit_store.try_push(AuditRecord {
                timestamp: chrono::Utc::now().to_rfc3339(),
                app: "claude".into(),
                action: "claude-portal-install".into(),
                root_id: Some(lock.root_id().to_string()),
                tx_id: Some(tx_id.clone()),
                target_path: target.primary_asar.display().to_string(),
                before_sha256: None,
                after_sha256: None,
                backup_path: None,
                files: vec![],
                note: "Claude Desktop 进程内入口幂等复核通过（零字节重写）".into(),
            })?;
            return Ok(ClaudePortalApplyResult {
                tx_id,
                already_up_to_date: true,
                main_process_chunk: plan.report.main_process_chunk,
                touched_entries: plan.touched_entries,
            });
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
        let target = self.resolve_install_target_from_asar("claude", asar_path)?;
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
        let keep_localization =
            has_coexisting_claude_localization(lock, target, &strip_plan.report.main_process_chunk);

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
        Ok(ClaudePortalRemoveResult {
            tx_id,
            preserved_localization: false,
            already_clean: false,
        })
    }
}
