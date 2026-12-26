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
        let session = self.begin_mutation(
            target,
            InstallMutation::Localize(TargetApp::Claude),
            tx_id,
            options.override_pack_dir.as_deref(),
            sig_verifier,
            probe,
        )?;
        let lock = &session.locks.install;
        let target = &session.target;

        // Load verified i18n pack (explicit override, managed hot-update override, or builtin).
        let (pack, pack_source_kind) = self.resolve_localization_pack(
            options.override_pack_dir.as_deref(),
            session.adapter.kind,
            options.locale,
        )?;
        let choice = crate::compatibility::Change::language(
            options.locale,
            crate::BrandTitleMode::English,
            false,
            options.override_pack_dir.as_deref(),
            &pack_source_kind,
        );

        session.phase.checkpoint()?;
        let scratch = electron_state::PatchScratch::planning(lock)?;
        let primary = TranslationInput::new(lock, "claude", "primary_asar", &target.primary_asar)?;
        let secondary = target
            .secondary_asar
            .as_deref()
            .map(|path| TranslationInput::new(lock, "claude", "secondary_asar", path))
            .transpose()?;
        let mut plan = plan_claude_asar_files(
            &primary.path,
            secondary.as_ref().map(|s| s.path.as_path()),
            &pack,
            &asar_core::spooled_replacements(scratch.path()),
        )?;

        let preload = adapter_claude::CLAUDE_MAIN_VIEW_PRELOAD;
        if primary.path != target.primary_asar {
            if let Some(data) = plan.primary_spec.replacements.get(preload) {
                let planned = String::from_utf8(data.read_bytes()?)
                    .map_err(|_| WorkbenchError::precondition("Claude 界面脚本编码异常。"))?;
                let live =
                    asar_core::open_header(&target.primary_asar)?.read_entry_utf8(preload)?;
                let merged =
                    adapter_claude::portal_patch::preserve_live_preload_portal(&planned, &live)?;
                if merged != planned {
                    plan.primary_spec.replace_output(
                        preload,
                        merged.into_bytes(),
                        &asar_core::spooled_replacements(scratch.path()),
                    )?;
                }
            }
        }
        primary.bind(&target.primary_asar, &mut plan.primary_spec)?;
        if let (Some(input), Some(path), Some(spec)) =
            (&secondary, &target.secondary_asar, &mut plan.secondary_spec)
        {
            input.bind(path, spec)?;
        }
        if plan.primary_spec.is_empty() && plan.secondary_spec.as_ref().is_none_or(|s| s.is_empty())
        {
            plan.total_stats.already_localized_count += plan.total_stats.replaced_count;
            plan.total_stats.replaced_count = 0;
            plan.patched_primary_entries.clear();
            plan.patched_secondary_entries.clear();
        }
        let mut note = format!(
            "Claude Desktop 汉化（词库 {} / {}，替换 {} 处，跳过结构陷阱 {} 处，主包 {} 文件 / 前端包 {} 文件）",
            plan.pack_version,
            pack_source_kind,
            plan.total_stats.replaced_count,
            plan.total_stats.skipped_trap_count,
            plan.patched_primary_entries.len(),
            plan.patched_secondary_entries.len(),
        );

        if plan.ion_catalog_unavailable() {
            note.push_str("，未能加载前端主词库，部分界面可能仍显示英文");
        }
        let mismatches = plan
            .analysis_degradations
            .iter()
            .filter_map(|reason| reason.strip_prefix("i18n-arguments:"))
            .collect::<Vec<_>>();
        if !mismatches.is_empty() {
            let ids = mismatches
                .iter()
                .take(5)
                .map(|s| s.chars().take(80).collect::<String>())
                .collect::<Vec<_>>();
            note.push_str(&format!(
                "，{} 条消息参数不匹配，已保留原文（{}）",
                mismatches.len(),
                ids.join("、")
            ));
        }
        let secondary_spec_for_tx = plan.secondary_spec.as_ref().filter(|s| !s.is_empty());

        // True zero-rewrite idempotent fast path when both packages already match target patch
        // and baseline is verified `PatchedByCca` with intact `BackupSet`.
        if plan.primary_spec.is_empty()
            && secondary_spec_for_tx.is_none()
            && tx_engine::fault_injection::current() == CrashPoint::None
        {
            let backups_dir = lock.backups_dir();
            let classification = classify_install_baseline(target, &backups_dir, sig_verifier)
                .map_err(|e| self.baseline_error(&session.phase, lock, target, e))?;
            if classification.state == InstallBaselineState::PatchedByCca {
                let active_backup = classification.active_backup.as_ref().ok_or_else(|| {
                    WorkbenchError::new(
                        ErrorCode::ManualReviewRequired,
                        "已汉化状态缺少活动 BackupSet",
                    )
                })?;
                electron_state::baseline::verify_backup_contents(&backups_dir, active_backup)
                    .map_err(|e| self.baseline_error(&session.phase, lock, target, e))?;
                electron_state::verify_macos_bundle_sync_compatible(
                    target,
                    &classification.current_header_hashes,
                    session.adapter.bundle_sync,
                )
                .map_err(|e| self.baseline_error(&session.phase, lock, target, e))?;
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
                session.enter_finishing()?;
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
                self.remember_compatibility(&session.target, choice);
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

        let patch = execute_versioned_asar_patch_with_precommit(
            lock,
            target,
            &plan.primary_spec,
            secondary_spec_for_tx,
            &[],
            None,
            session.adapter.bundle_sync,
            tx_id,
            &self.flavor_id,
            &note,
            sig_verifier,
            &self.audit_store,
            self.bundle_signer.as_ref(),
            &mut || session.enter_wal_commit(),
        )
        .map_err(|e| self.baseline_error(&session.phase, lock, target, e))?;
        session.enter_finishing()?;

        self.remember_compatibility(&session.target, choice);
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
