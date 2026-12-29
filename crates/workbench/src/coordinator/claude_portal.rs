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
use adapter_claude::{inspect_claude_portal_installed, ClaudePortalConfig};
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
            let mut reversions = None;
            for item in orig_asar.entries() {
                if item.unpacked || item.is_symlink || item.offset.is_none() {
                    continue;
                }
                let rel = item.relative_path.as_str();
                if !matches!(rel.rsplit('.').next(), Some("js" | "mjs" | "cjs" | "json"))
                    || portal_owned.contains(&rel)
                    || matches!(rel, ".vite/build/mainView.cjs" | ".vite/build/mainView.mjs")
                {
                    continue;
                }
                let Some(curr_meta) = curr_asar.entry(rel) else {
                    return true;
                };
                if curr_meta.size == item.size
                    && item.integrity.is_some()
                    && curr_meta.integrity.as_ref().map(|i| &i.hash)
                        == item.integrity.as_ref().map(|i| &i.hash)
                {
                    continue;
                }
                let Ok(original) = orig_asar.read_entry_bytes(rel) else {
                    return true;
                };
                if curr_asar
                    .read_entry_bytes(rel)
                    .is_ok_and(|bytes| bytes == original)
                {
                    continue;
                }
                let edits = reversions.get_or_insert_with(|| {
                    adapter_claude::portal_patch::model_hook_reversions(&curr_asar).ok()
                });
                if !edits.as_ref().is_some_and(|edits| {
                    edits
                        .iter()
                        .any(|(path, restored)| path == rel && restored == &original)
                }) {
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
            validation_protocol: None,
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
        let driver = ClientDriver::open(self, &session, sig_verifier.as_ref())?;
        let sink = asar_core::spooled_replacements(scratch.path());
        let languages = driver.saved_language(self, &sink)?;
        // A signed replacement can legitimately change both archives. Only
        // compare against a backup when the live generation has CCA edits.
        if languages.is_none()
            && driver.has_live_archive_edits()
            && has_coexisting_claude_localization(&lock.backups_dir(), target)
        {
            return Err(crate::compatibility::missing_pack());
        }
        let retained_language = languages.is_some();
        let layers = languages.map_or_else(|| driver.stock(), Ok)?;
        let mut plan = adapter_claude::portal_patch::plan_on_view(layers.view(), &config, &sink)?;
        let archives = driver.plugin(layers, plan.spec)?;
        let unchanged =
            archives.unchanged() && tx_engine::fault_injection::current() == CrashPoint::None;
        if unchanged {
            self.verified_noop(
                &session,
                sig_verifier.as_ref(),
                "claude-portal-install",
                "Claude Desktop 进程内入口幂等复核通过（零字节重写）",
                || "Claude Desktop 进程内入口幂等复核通过（零字节重写）".to_owned(),
            )?
            .ok_or_else(|| {
                WorkbenchError::new(
                    ErrorCode::ManualReviewRequired,
                    "检测到进程内入口但基线状态或活动备份不一致，请先检查并还原。",
                )
            })?;
            plan.touched_entries.clear();
        } else {
            let note = format!(
                "安装 Claude Desktop 进程内入口（托盘/菜单/底栏/同窗口切线，{}，修改 {} 项）",
                config.brand_name,
                plan.touched_entries.len()
            );
            self.commit_archives(&session, &archives, &[], None, sig_verifier.as_ref(), &note)?;
            session.enter_finishing()?;
            self.clear_client_code_cache(&session.target);
        }
        self.remember_compatibility(
            &session.target,
            crate::compatibility::Change::plugin(true, retained_language),
        );
        Ok(ClaudePortalApplyResult {
            tx_id,
            already_up_to_date: unchanged,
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
            let has_i18n = has_coexisting_claude_localization(&lock.backups_dir(), target);
            session.enter_finishing()?;
            self.remember_compatibility(
                &session.target,
                crate::compatibility::Change::plugin(false, has_i18n),
            );
            return Ok(ClaudePortalRemoveResult {
                tx_id,
                preserved_localization: has_i18n,
                already_clean: true,
            });
        }

        let driver = ClientDriver::open(self, &session, sig_verifier.as_ref())?;
        let scratch = electron_state::PatchScratch::planning(lock)?;
        let sink = asar_core::spooled_replacements(scratch.path());
        let language = driver.saved_language(self, &sink)?;
        if language.is_none() && has_coexisting_claude_localization(&lock.backups_dir(), target) {
            return Err(crate::compatibility::missing_pack());
        }
        if let Some(language) = language {
            let archives = driver.bind(language)?;
            self.commit_archives(
                &session,
                &archives,
                &[],
                None,
                sig_verifier.as_ref(),
                "移除 Claude Desktop 进程内入口（保留既有汉化并同步 PE 哈希）",
            )?;
            session.enter_finishing()?;
            self.clear_client_code_cache(&session.target);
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
        self.clear_client_code_cache(&session.target);
        self.remember_compatibility(
            &session.target,
            crate::compatibility::Change::PluginOnly(false),
        );
        Ok(ClaudePortalRemoveResult {
            tx_id,
            preserved_localization: false,
            already_clean: false,
        })
    }
}
