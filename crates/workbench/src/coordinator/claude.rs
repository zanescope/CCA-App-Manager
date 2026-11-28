//! M2.2: Guarded Claude Desktop (3P API mode) dual-ASAR localization and restore use cases.
//!
//! Enforces the complete M1 safety pipeline:
//! `PathGuard` -> `OperationPhaseGuard` -> `TargetLock` -> lock-inner journal re-read
//! -> `ProcessGuard` (blocking both `Claude.exe` and `cowork-svc.exe`) -> verified `i18n-pack`
//! -> structural-trap-safe dual-ASAR (`app.asar` + optional `ion-dist.asar`) planning
//! -> version-bound `BackupSet` + `Claude.exe` dual-hash sync + WAL commit & audit.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use adapter_claude::{plan_claude_asar_files, JsLiteralPatchStats as ClaudeJsLiteralPatchStats};

use super::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeLocalizeOptions {
    pub locale: PackLocale,
    pub override_pack_dir: Option<PathBuf>,
}

impl Default for ClaudeLocalizeOptions {
    fn default() -> Self {
        Self {
            locale: PackLocale::ZhCn,
            override_pack_dir: None,
        }
    }
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeLocalizeResult {
    pub patch: VersionedPatchResult,
    pub primary_stats: ClaudeJsLiteralPatchStats,
    pub secondary_stats: Option<ClaudeJsLiteralPatchStats>,
    pub total_stats: ClaudeJsLiteralPatchStats,
    pub patched_primary_entries: Vec<String>,
    pub patched_secondary_entries: Vec<String>,
    pub pack_version: String,
    pub pack_source_kind: String,
}

impl OperationCoordinator {
    /// M2.2: Full guarded Claude Desktop (3P API mode) dual-ASAR localization transaction.
    #[allow(clippy::too_many_arguments)]
    pub fn execute_guarded_claude_localize(
        &self,
        target: &InstallTargetFiles,
        options: &ClaudeLocalizeOptions,
        tx_id: &str,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<ClaudeLocalizeResult, WorkbenchError> {
        if target.app != "claude" {
            return Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                "execute_guarded_claude_localize 仅适用于 Claude 安装目标。",
            ));
        }
        self.validate_target_paths(target)?;
        self.ensure_writable_installation(target)?;
        if let Some(dir) = &options.override_pack_dir {
            let _ = self.path_guard.validate_allowed(dir)?;
        }

        let phase_guard =
            self.operation_tracker
                .enter("claude-localize", tx_id, OperationPhase::Preparing);
        phase_guard.checkpoint()?;
        let locks = self.acquire_install_and_shared_locks(
            "claude",
            &target.install_root,
            tx_id,
            "localize",
        )?;
        let lock = &locks.install;
        tx_engine::require_new_tx_id(lock, tx_id)?;

        // Lock-inner re-read & post-terminal finalization (under Finishing quit guard); block if unresolved.
        let inspection =
            self.finalize_terminal_journals_under_lock(lock, "claude-install-wal-finalize")?;
        if let Some(blocking) = inspection.unresolved_journals.first() {
            return Err(WorkbenchError::new(
                ErrorCode::ManualReviewRequired,
                format!(
                    "存在未解决事务 {}（{:?}），已阻止 Claude 汉化；请先执行受控恢复。",
                    blocking.tx_id, blocking.state
                ),
            ));
        }

        // Enforce ProcessGuard for BOTH `Claude.exe` and `cowork-svc.exe`!
        let proc_report = check_app_processes_with_probe("claude", probe);
        if let Some(blocked) = proc_report.into_blocking_error() {
            return Err(blocked);
        }

        // Load verified i18n pack (builtin or SHA-256 verified override + lint gate).
        let (pack, pack_source_kind) = resolve_pack(
            options.override_pack_dir.as_deref(),
            TargetApp::Claude,
            options.locale,
        )?;

        phase_guard.checkpoint()?;
        let scratch = electron_state::PatchScratch::planning(lock)?;
        let plan = plan_claude_asar_files(
            &target.primary_asar,
            target.secondary_asar.as_deref(),
            &pack,
            &asar_core::spooled_replacements(scratch.path()),
        )?;

        let note = format!(
            "Claude Desktop 汉化（词库 {} / {}，替换 {} 处，跳过结构陷阱 {} 处，主包 {} 文件 / 前端包 {} 文件）",
            plan.pack_version,
            pack_source_kind,
            plan.total_stats.replaced_count,
            plan.total_stats.skipped_trap_count,
            plan.patched_primary_entries.len(),
            plan.patched_secondary_entries.len(),
        );

        let secondary_spec_for_tx = plan.secondary_spec.as_ref().filter(|s| !s.is_empty());

        // True zero-rewrite idempotent fast path when both packages already match target patch
        // and baseline is verified `PatchedByCca` with intact `BackupSet`.
        if plan.primary_spec.is_empty()
            && secondary_spec_for_tx.is_none()
            && tx_engine::fault_injection::current() == CrashPoint::None
        {
            let backups_dir = lock.backups_dir();
            let classification = classify_install_baseline(target, &backups_dir, sig_verifier)
                .map_err(|e| self.baseline_error(&phase_guard, lock, target, e))?;
            if classification.state == InstallBaselineState::PatchedByCca {
                let active_backup = classification.active_backup.as_ref().ok_or_else(|| {
                    WorkbenchError::new(
                        ErrorCode::ManualReviewRequired,
                        "已汉化状态缺少活动 BackupSet",
                    )
                })?;
                electron_state::baseline::verify_backup_contents(&backups_dir, active_backup)
                    .map_err(|e| self.baseline_error(&phase_guard, lock, target, e))?;
                electron_state::verify_macos_bundle_sync_compatible(
                    target,
                    &classification.current_header_hashes,
                    macos_bundle_sync_mode_for("claude"),
                )
                .map_err(|e| self.baseline_error(&phase_guard, lock, target, e))?;
                let primary_sha = classification
                    .current_file_hashes
                    .get("primary_asar")
                    .cloned();
                let header_sha = classification
                    .current_header_hashes
                    .get("primary_asar")
                    .cloned()
                    .unwrap_or_default();
                let now = chrono::Utc::now().to_rfc3339();
                phase_guard.transition(OperationPhase::Finishing)?;
                self.audit_store.try_push(AuditRecord {
                    timestamp: now.clone(),
                    app: "claude".into(),
                    action: "localize".into(),
                    root_id: Some(lock.root_id().to_string()),
                    tx_id: Some(tx_id.to_string()),
                    target_path: target.primary_asar.display().to_string(),
                    before_sha256: primary_sha.clone(),
                    after_sha256: primary_sha,
                    backup_path: None,
                    files: vec![],
                    note: format!("幂等复核通过（零字节重写）；{note}"),
                })?;
                let noop_journal = TxJournal {
                    schema_version: tx_engine::TX_JOURNAL_VERSION,
                    tx_id: tx_id.to_string(),
                    root_id: lock.root_id().to_string(),
                    app: "claude".into(),
                    action: "localize".into(),
                    flavor_id: self.flavor_id.clone(),
                    state: TxState::Committed,
                    audit_committed: true,
                    temp_cleaned: true,
                    post_commit_synced: true,
                    post_commit_payload: None,
                    created_at: now.clone(),
                    updated_at: now,
                    note,
                    block_reason: None,
                    files: vec![],
                };
                return Ok(ClaudeLocalizeResult {
                    patch: VersionedPatchResult {
                        tx_id: tx_id.to_string(),
                        baseline_state_before: classification.state,
                        backup_id: active_backup.backup_id.clone(),
                        baseline_provenance: active_backup.baseline_provenance,
                        new_primary_header_sha256: header_sha,
                        replaced_count: 0,
                        inserted_count: 0,
                        journal: noop_journal,
                    },
                    primary_stats: plan.primary_stats,
                    secondary_stats: plan.secondary_stats,
                    total_stats: plan.total_stats,
                    patched_primary_entries: plan.patched_primary_entries,
                    patched_secondary_entries: plan.patched_secondary_entries,
                    pack_version: plan.pack_version,
                    pack_source_kind,
                });
            }
        }

        phase_guard.transition(OperationPhase::Committing)?;
        let patch = execute_versioned_asar_patch_with_bundle_sync(
            lock,
            target,
            &plan.primary_spec,
            secondary_spec_for_tx,
            &[],
            None,
            macos_bundle_sync_mode_for("claude"),
            tx_id,
            &self.flavor_id,
            &note,
            sig_verifier,
            &self.audit_store,
        )
        .map_err(|e| self.baseline_error(&phase_guard, lock, target, e))?;
        phase_guard.transition(OperationPhase::Finishing)?;

        Ok(ClaudeLocalizeResult {
            patch,
            primary_stats: plan.primary_stats,
            secondary_stats: plan.secondary_stats,
            total_stats: plan.total_stats,
            patched_primary_entries: plan.patched_primary_entries,
            patched_secondary_entries: plan.patched_secondary_entries,
            pack_version: plan.pack_version,
            pack_source_kind,
        })
    }

    /// M2.2: Guarded Claude Desktop restore transaction (restores both `app.asar`, optional
    /// `ion-dist.asar`, and `Claude.exe` from the version-bound `BackupSet`).
    pub fn execute_guarded_claude_restore(
        &self,
        target: &InstallTargetFiles,
        tx_id: &str,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<TxJournal, WorkbenchError> {
        if target.app != "claude" {
            return Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                "execute_guarded_claude_restore 仅适用于 Claude 安装目标。",
            ));
        }
        self.execute_guarded_restore(target, &[], tx_id, sig_verifier, probe)
    }
}
