//! Installation baseline, backup and restore use cases.

use super::antigravity::ReadOnlyExeFallbackVerifier;
use super::*;

impl OperationCoordinator {
    /// Re-read & finalize any terminal WAL journals (`Committed` / `RolledBack` with pending
    /// audit, temp cleanup, or backup state sync) under `OperationPhase::Finishing` quit
    /// protection so closing the app can NEVER interrupt install-root audit replay!
    pub(super) fn finalize_terminal_journals_under_lock(
        &self,
        lock: &TargetLockGuard,
        operation_label: &str,
    ) -> Result<electron_state::LockInspectionSummary, WorkbenchError> {
        let has_terminal_pending = discover_pending_journals_readonly(lock.install_state_dir())
            .map(|list| list.iter().any(|j| j.state.is_terminal()))
            .unwrap_or(false);
        let _finalize_guard = has_terminal_pending.then(|| {
            self.operation_tracker.enter(
                operation_label,
                lock.owner().tx_id.clone(),
                OperationPhase::Finishing,
            )
        });
        reread_and_finalize_under_lock(lock, &self.audit_store).map_err(WorkbenchError::from)
    }

    /// Read-only 7-state baseline inspection for `target` (ZERO disk writes).
    /// For legacy `287e3b8` Codex Store clones lacking `store-provenance.json`, performs a
    /// strictly read-only byte-for-byte SHA-256 check against live package-level verified
    /// official Store packages so `has_compatible_backup` accurately enables the Restore button.
    pub fn inspect_baseline(
        &self,
        target: &InstallTargetFiles,
        sig_verifier: &dyn SignatureVerifier,
    ) -> Result<BaselineClassification, WorkbenchError> {
        self.validate_target_paths(target)?;
        let (_, state_dir) = self.shared_state.install_dir_for(&target.install_root)?;
        let verifier = ReadOnlyExeFallbackVerifier::for_target(target, sig_verifier);
        let fallback_store_bm = self.inspection_blockmap(target, &state_dir, &verifier);
        let fallback_ref = fallback_store_bm
            .as_ref()
            .map(|(root, xml)| (root.as_path(), xml.as_str()));
        electron_state::classify_install_baseline_with_verified_blockmap(
            target,
            &self.shared_state.backups_dir_for(&state_dir),
            &verifier,
            fallback_ref,
        )
        .map_err(WorkbenchError::from)
    }
    fn inspection_blockmap(
        &self,
        target: &InstallTargetFiles,
        state_dir: &Path,
        verifier: &dyn SignatureVerifier,
    ) -> Option<(PathBuf, String)> {
        if target.app == "codex"
            && !electron_state::store_provenance_path_for_state_dir(state_dir).exists()
        {
            self.find_verified_matching_store_blockmap_readonly(&target.install_root, verifier)
                .ok()
                .flatten()
                .map(|(_, xml, _, _)| (target.install_root.clone(), xml))
        } else {
            None
        }
    }
    /// Explicitly accept an `UnverifiedVersionChange` as a `RecordedLocalInitialBaseline`.
    pub fn accept_unverified_version(
        &self,
        target: &InstallTargetFiles,
        backup_id: &str,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<BackupSetManifest, WorkbenchError> {
        let phase_guard = self.operation_tracker.enter(
            "accept-local-baseline",
            backup_id,
            OperationPhase::Preparing,
        );
        phase_guard.checkpoint()?;
        self.validate_target_paths(target)?;
        self.ensure_writable_installation(target)?;
        let locks = self.acquire_install_and_shared_locks(
            &target.app,
            &target.install_root,
            backup_id,
            "accept-local-baseline",
        )?;
        let lock = &locks.install;

        let inspection =
            self.finalize_terminal_journals_under_lock(lock, "install-wal-finalize")?;
        self.check_and_reconcile_shared_codex_claim(&locks, None, Some(probe))?;
        if let Some(blocking) = inspection.unresolved_journals.first() {
            return Err(WorkbenchError::new(
                ErrorCode::ManualReviewRequired,
                format!(
                    "存在未解决事务 {}（{:?}），请先完成恢复或人工处理后再更新基线。",
                    blocking.tx_id, blocking.state
                ),
            ));
        }

        let proc_report = check_app_processes_for_target_with_probe(
            &target.app,
            Some(&target.install_root),
            target.exe_path.as_deref(),
            probe,
        );
        if let Some(blocked) = proc_report.into_blocking_error() {
            return Err(blocked);
        }
        let target_owned = if target.app == "codex" {
            let recovery = self.reconcile_all_pending_publishes_under_lock(lock, "codex")?;
            Self::apply_recovered_codex_target(target, recovery)
        } else {
            target.clone()
        };
        let target = &target_owned;

        let verifier = ReadOnlyExeFallbackVerifier::for_target(target, sig_verifier);
        phase_guard.transition(OperationPhase::Committing)?;
        accept_unverified_version_as_local_baseline_with_bundle_sync(
            lock,
            target,
            &verifier,
            backup_id,
            macos_bundle_sync_mode_for(&target.app),
        )
        .map_err(|e| self.baseline_error(&phase_guard, lock, target, e))
    }
    /// Execute a guarded versioned ASAR + EXE patch through the full unified safety pipeline.
    #[allow(clippy::too_many_arguments)]
    pub fn execute_guarded_patch(
        &self,
        target: &InstallTargetFiles,
        primary_spec: &AsarPatchSpec,
        secondary_spec: Option<&AsarPatchSpec>,
        extra_writes: &[StagedFileWrite],
        tx_id: &str,
        note: &str,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<VersionedPatchResult, WorkbenchError> {
        let phase_guard =
            self.operation_tracker
                .enter("localize", tx_id, OperationPhase::Preparing);
        phase_guard.checkpoint()?;
        self.validate_target_paths(target)?;
        self.ensure_writable_installation(target)?;
        for w in extra_writes {
            let _ = self.path_guard.validate_allowed(&w.target_path)?;
        }

        let locks = self.acquire_install_and_shared_locks(
            &target.app,
            &target.install_root,
            tx_id,
            "localize",
        )?;
        let lock = &locks.install;

        // Lock-inner re-read & post-terminal finalization; block immediately if unresolved journals exist!
        let inspection =
            self.finalize_terminal_journals_under_lock(lock, "install-wal-finalize")?;
        self.check_and_reconcile_shared_codex_claim(&locks, None, Some(probe))?;
        if let Some(blocking) = inspection.unresolved_journals.first() {
            return Err(WorkbenchError::new(
                ErrorCode::ManualReviewRequired,
                format!(
                    "存在未解决事务 {}（{:?}），已阻止新写入；请先执行受控恢复。",
                    blocking.tx_id, blocking.state
                ),
            ));
        }

        let proc_report = check_app_processes_for_target_with_probe(
            &target.app,
            Some(&target.install_root),
            target.exe_path.as_deref(),
            probe,
        );
        if let Some(blocked) = proc_report.into_blocking_error() {
            return Err(blocked);
        }
        let target_owned = if target.app == "codex" {
            let recovery = self.reconcile_all_pending_publishes_under_lock(lock, "codex")?;
            Self::apply_recovered_codex_target(target, recovery)
        } else {
            target.clone()
        };
        let target = &target_owned;

        phase_guard.transition(OperationPhase::Committing)?;
        execute_versioned_asar_patch(
            lock,
            target,
            primary_spec,
            secondary_spec,
            extra_writes,
            tx_id,
            &self.flavor_id,
            note,
            sig_verifier,
            &self.audit_store,
        )
        .map_err(|e| self.baseline_error(&phase_guard, lock, target, e))
    }
    /// Execute a guarded versioned restore through the full unified safety pipeline.
    #[allow(clippy::too_many_arguments)]
    pub fn execute_guarded_restore(
        &self,
        target: &InstallTargetFiles,
        extra_writes: &[StagedFileWrite],
        tx_id: &str,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<TxJournal, WorkbenchError> {
        self.validate_target_paths(target)?;
        self.ensure_writable_installation(target)?;
        for w in extra_writes {
            let _ = self.path_guard.validate_allowed(&w.target_path)?;
        }

        let phase_guard = self.operation_tracker.enter(
            format!("{}-restore", target.app),
            tx_id,
            OperationPhase::Preparing,
        );
        phase_guard.checkpoint()?;
        let locks = self.acquire_install_and_shared_locks(
            &target.app,
            &target.install_root,
            tx_id,
            "restore",
        )?;
        let lock = &locks.install;

        let inspection =
            self.finalize_terminal_journals_under_lock(lock, "install-wal-finalize")?;
        self.check_and_reconcile_shared_codex_claim(&locks, None, Some(probe))?;
        if let Some(blocking) = inspection.unresolved_journals.first() {
            return Err(WorkbenchError::new(
                ErrorCode::ManualReviewRequired,
                format!(
                    "存在未解决事务 {}（{:?}），已阻止还原；请先执行受控恢复。",
                    blocking.tx_id, blocking.state
                ),
            ));
        }

        let proc_report = check_app_processes_for_target_with_probe(
            &target.app,
            Some(&target.install_root),
            target.exe_path.as_deref(),
            probe,
        );
        if let Some(blocked) = proc_report.into_blocking_error() {
            return Err(blocked);
        }
        let target_owned = if target.app == "codex" {
            let recovery = self.reconcile_all_pending_publishes_under_lock(lock, "codex")?;
            let refreshed = Self::apply_recovered_codex_target(target, recovery);
            let _ = self.try_backfill_legacy_store_provenance_under_lock(
                &phase_guard,
                lock,
                &refreshed,
                sig_verifier,
            )?;
            refreshed
        } else {
            target.clone()
        };
        let target = &target_owned;

        let verifier = ReadOnlyExeFallbackVerifier::for_target(target, sig_verifier);
        phase_guard.transition(OperationPhase::Committing)?;
        let res = execute_versioned_restore(
            lock,
            target,
            extra_writes,
            tx_id,
            &self.flavor_id,
            &verifier,
            &self.audit_store,
        )
        .map_err(|e| self.baseline_error(&phase_guard, lock, target, e));
        phase_guard.transition(OperationPhase::Finishing)?;
        res
    }
    /// A baseline refusal precedes creating a WAL for this attempt. Later failures belong
    /// to the journal/recovery pipeline and must not be reported as rejected writes.
    pub(super) fn baseline_error(
        &self,
        phase_guard: &crate::operation_guard::OperationPhaseGuard<'_>,
        lock: &electron_state::TargetLockGuard,
        target: &InstallTargetFiles,
        error: electron_state::InstallStateError,
    ) -> WorkbenchError {
        let code = crate::error::state_code(&error);
        if let Err(cancelled) = phase_guard.checkpoint() {
            return cancelled;
        }
        let mut reason = error.to_string();
        if target.app == "codex"
            && matches!(
                error,
                electron_state::InstallStateError::BaselineBlocked {
                    state: InstallBaselineState::UpgradeIncomplete,
                    ..
                }
            )
            && target.install_root.join("AppxBlockMap.xml").is_file()
            && !electron_state::store_provenance_path_for_state_dir(lock.install_state_dir())
                .exists()
        {
            reason.push_str(
                "（检测到旧版商店便携副本缺少可信商店来源记录，且无法与本机已验真的官方商店包核对一致；请从最新官方商店包重新克隆便携副本，或使用新版便携压缩包原地升级。）",
            );
        }
        if !matches!(
            error,
            electron_state::InstallStateError::BaselineBlocked { .. }
                | electron_state::InstallStateError::IncompatibleBackup(_)
                | electron_state::InstallStateError::MissingBackup(_)
                | electron_state::InstallStateError::BackupIntegrityMismatch { .. }
        ) {
            return WorkbenchError::new(code, reason);
        }
        let owner = lock.owner();
        match tx_engine::existing_journal_dir(lock.install_state_dir(), &owner.tx_id) {
            Ok(None) => {}
            Ok(Some(_)) => return WorkbenchError::new(code, reason),
            Err(err) => {
                return WorkbenchError::new(code, format!("{reason}；无法核对事务状态：{err}"))
            }
        }
        if let Err(cancelled) = phase_guard.transition(OperationPhase::Finishing) {
            return cancelled;
        }
        let refusal = AuditRecord {
            timestamp: chrono::Utc::now().to_rfc3339(),
            app: target.app.clone(),
            action: format!("{}-refused", owner.operation),
            root_id: Some(lock.root_id().into()),
            tx_id: Some(owner.tx_id.clone()),
            target_path: target.primary_asar.display().to_string(),
            before_sha256: None,
            after_sha256: None,
            backup_path: None,
            note: reason.clone(),
            files: vec![],
        };
        match self.audit_store.try_push(refusal) {
            Ok(()) => WorkbenchError::new(code, reason),
            Err(err) => WorkbenchError::new(code, format!("{reason}；拒止审计未能持久化：{err}")),
        }
    }
    /// Scan is read-only. The restore command repeats these checks under the target lock.
    pub fn has_compatible_backup(
        &self,
        target: &InstallTargetFiles,
        verifier: &dyn SignatureVerifier,
    ) -> Result<bool, WorkbenchError> {
        let (_, dir) = self.shared_state.install_dir_for(&target.install_root)?;
        let backups = self.shared_state.backups_dir_for(&dir);
        if load_active_backup(&backups)?.is_none() {
            return Ok(false);
        }
        self.validate_target_paths(target)?;
        electron_state::baseline::scan_restore_availability(
            target,
            &backups,
            verifier,
            &|| self.inspection_blockmap(target, &dir, verifier),
            &self.scan_digests,
        )
        .map_err(WorkbenchError::from)
    }
    /// Guarded version-bound backup routed through:
    /// `PathGuard` -> `TargetLock` -> lock-inner journal re-read -> `ProcessGuard`
    /// -> 7-state baseline classification -> version-bound `BackupSet` -> `AuditStore`.
    pub fn execute_guarded_versioned_backup(
        &self,
        app: &str,
        asar_path: &Path,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<AuditRecord, WorkbenchError> {
        let target = self.resolve_install_target_from_asar(app, asar_path)?;
        let tx_id = tx_engine::next_tx_id("bak");
        let phase_guard = self.operation_tracker.enter(
            format!("{app}-backup"),
            &tx_id,
            OperationPhase::Preparing,
        );
        phase_guard.checkpoint()?;
        let locks = self.acquire_install_and_shared_locks(
            &target.app,
            &target.install_root,
            &tx_id,
            "backup",
        )?;
        let lock = &locks.install;

        let inspection =
            self.finalize_terminal_journals_under_lock(lock, "install-wal-finalize")?;
        self.check_and_reconcile_shared_codex_claim(&locks, None, Some(probe))?;
        if let Some(blocking) = inspection.unresolved_journals.first() {
            return Err(WorkbenchError::new(
                ErrorCode::ManualReviewRequired,
                format!(
                    "存在未解决事务 {}（{:?}），已阻止备份操作；请先执行受控恢复。",
                    blocking.tx_id, blocking.state
                ),
            ));
        }

        let proc_report = check_app_processes_for_target_with_probe(
            app,
            Some(&target.install_root),
            target.exe_path.as_deref(),
            probe,
        );
        if let Some(blocked) = proc_report.into_blocking_error() {
            return Err(blocked);
        }
        let target = if app == "codex" {
            let recovery = self.reconcile_all_pending_publishes_under_lock(lock, "codex")?;
            let refreshed = Self::apply_recovered_codex_target(&target, recovery);
            let _ = self.try_backfill_legacy_store_provenance_under_lock(
                &phase_guard,
                lock,
                &refreshed,
                sig_verifier,
            )?;
            refreshed
        } else {
            target
        };

        let backups_dir = lock.backups_dir();
        let verifier = ReadOnlyExeFallbackVerifier::for_target(&target, sig_verifier);
        let bundle_sync = macos_bundle_sync_mode_for(&target.app);
        let classification = classify_install_baseline(&target, &backups_dir, &verifier)
            .map_err(|e| self.baseline_error(&phase_guard, lock, &target, e))?;

        phase_guard.transition(OperationPhase::Committing)?;
        let (manifest, created_new) = match classification.state {
            InstallBaselineState::UnknownModified
            | InstallBaselineState::UpgradeIncomplete
            | InstallBaselineState::UnverifiedVersionChange => {
                return Err(self.baseline_error(
                    &phase_guard,
                    lock,
                    &target,
                    electron_state::InstallStateError::BaselineBlocked {
                        state: classification.state.clone(),
                        signature_failed: matches!(
                            classification.signature_status,
                            electron_state::CodeSignatureStatus::VerificationFailed { .. }
                        ),
                        detail: classification.detail,
                    },
                ));
            }
            InstallBaselineState::PatchedByCca => {
                let existing = classification.active_backup.clone().ok_or_else(|| {
                    WorkbenchError::new(
                        ErrorCode::ManualReviewRequired,
                        "已汉化状态缺少活动 BackupSet",
                    )
                })?;
                (existing, false)
            }
            InstallBaselineState::VerifiedOfficialBaseline => match &classification.active_backup {
                Some(existing) => {
                    electron_state::baseline::verify_backup_contents(&backups_dir, existing)
                        .map_err(|e| self.baseline_error(&phase_guard, lock, &target, e))?;
                    if electron_state::backup_needs_macos_bundle_metadata_upgrade(
                        &target,
                        existing,
                        bundle_sync,
                    )
                    .map_err(|e| self.baseline_error(&phase_guard, lock, &target, e))?
                    {
                        (
                            create_versioned_backup_set_with_bundle_sync(
                                lock,
                                &target,
                                &classification,
                                existing.baseline_provenance,
                                &tx_id,
                                true,
                                bundle_sync,
                            )
                            .map_err(|e| self.baseline_error(&phase_guard, lock, &target, e))?,
                            true,
                        )
                    } else {
                        (existing.clone(), false)
                    }
                }
                None => (
                    create_versioned_backup_set_with_bundle_sync(
                        lock,
                        &target,
                        &classification,
                        BaselineProvenance::VerifiedOfficialBaseline,
                        &tx_id,
                        false,
                        bundle_sync,
                    )
                    .map_err(|e| self.baseline_error(&phase_guard, lock, &target, e))?,
                    true,
                ),
            },
            InstallBaselineState::RecordedLocalInitialBaseline => {
                match &classification.active_backup {
                    Some(existing) => {
                        electron_state::baseline::verify_backup_contents(&backups_dir, existing)
                            .map_err(|e| self.baseline_error(&phase_guard, lock, &target, e))?;
                        if electron_state::backup_needs_macos_bundle_metadata_upgrade(
                            &target,
                            existing,
                            bundle_sync,
                        )
                        .map_err(|e| self.baseline_error(&phase_guard, lock, &target, e))?
                        {
                            (
                                create_versioned_backup_set_with_bundle_sync(
                                    lock,
                                    &target,
                                    &classification,
                                    existing.baseline_provenance,
                                    &tx_id,
                                    true,
                                    bundle_sync,
                                )
                                .map_err(|e| self.baseline_error(&phase_guard, lock, &target, e))?,
                                true,
                            )
                        } else {
                            (existing.clone(), false)
                        }
                    }
                    None => (
                        create_versioned_backup_set_with_bundle_sync(
                            lock,
                            &target,
                            &classification,
                            BaselineProvenance::RecordedLocalInitialBaseline,
                            &tx_id,
                            false,
                            bundle_sync,
                        )
                        .map_err(|e| self.baseline_error(&phase_guard, lock, &target, e))?,
                        true,
                    ),
                }
            }
            InstallBaselineState::VerifiedUpstreamUpgrade => (
                create_versioned_backup_set_with_bundle_sync(
                    lock,
                    &target,
                    &classification,
                    BaselineProvenance::VerifiedOfficialBaseline,
                    &tx_id,
                    true,
                    bundle_sync,
                )?,
                true,
            ),
        };

        if !created_new {
            electron_state::baseline::verify_backup_contents(&backups_dir, &manifest)
                .map_err(|e| self.baseline_error(&phase_guard, lock, &target, e))?;
        }
        let primary_sha = classification
            .current_file_hashes
            .get("primary_asar")
            .cloned();
        let manifest_path = backups_dir
            .join(&manifest.backup_id)
            .join("backup-manifest.json");
        let note = if created_new {
            format!(
                "已建立版本绑定备份集 {}（版本 {} / {:?}，共 {} 个文件）",
                manifest.backup_id,
                manifest.app_version,
                manifest.baseline_provenance,
                manifest.files.len()
            )
        } else {
            format!(
                "版本绑定原版备份集 {}（版本 {} / {:?}）已存在且完好，保持原版备份未被覆盖",
                manifest.backup_id, manifest.app_version, manifest.baseline_provenance
            )
        };

        let rec = AuditRecord {
            timestamp: chrono::Utc::now().to_rfc3339(),
            app: app.to_string(),
            action: "backup".to_string(),
            root_id: Some(lock.root_id().into()),
            tx_id: Some(tx_id),
            target_path: target.primary_asar.display().to_string(),
            before_sha256: primary_sha.clone(),
            after_sha256: manifest
                .files
                .iter()
                .find(|f| f.role == "primary_asar")
                .map(|f| f.original_sha256.clone())
                .or(primary_sha),
            backup_path: Some(manifest_path.display().to_string()),
            files: manifest
                .files
                .iter()
                .map(|f| AuditFileRecord {
                    target_path: target
                        .install_root
                        .join(&f.relative_path)
                        .display()
                        .to_string(),
                    before_sha256: classification.current_file_hashes.get(&f.role).cloned(),
                    after_sha256: Some(f.original_sha256.clone()),
                })
                .collect(),
            note,
        };
        phase_guard.transition(OperationPhase::Finishing)?;
        self.audit_store.try_push(rec.clone())?;
        Ok(rec)
    }
    /// Guarded version-bound restore for the UI 「一键还原」 entry point.
    /// Strictly resolves the full installation target and delegates to `execute_guarded_restore`
    /// (or `execute_guarded_codex_restore` for Codex so `LocaleFieldPatch` conflict-checked undo
    /// runs atomically alongside ASAR + EXE restore).
    /// NEVER reads or restores unversioned legacy `.cca.bak` files.
    pub fn execute_guarded_versioned_restore_by_asar_path(
        &self,
        app: &str,
        asar_path: &Path,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<AuditRecord, WorkbenchError> {
        let target = self.resolve_install_target_from_asar(app, asar_path)?;
        let tx_id = tx_engine::next_tx_id("rst");
        let (journal, extra_note) = if target.app == "codex" {
            let res = self.execute_guarded_codex_restore(&target, &tx_id, sig_verifier, probe)?;
            let suffix = if res.locale_detail.is_empty() {
                None
            } else {
                Some(res.locale_detail)
            };
            (res.journal, suffix)
        } else if target.app == "antigravity" {
            let res = self.execute_guarded_antigravity_restore(
                &target,
                &tx_id,
                true,
                None,
                sig_verifier,
                probe,
            )?;
            let suffix = if res.cleared_cache_dirs.is_empty() {
                None
            } else {
                Some(format!(
                    "已清理字节码缓存 {} 处",
                    res.cleared_cache_dirs.len()
                ))
            };
            (res.journal, suffix)
        } else {
            let j = self.execute_guarded_restore(&target, &[], &tx_id, sig_verifier, probe)?;
            (j, None)
        };

        let primary = journal
            .files
            .iter()
            .find(|f| f.role == "primary_asar")
            .or_else(|| journal.files.first());

        let note = match extra_note {
            Some(detail) => format!("{}；{}", journal.note, detail),
            None => journal.note,
        };

        Ok(AuditRecord {
            timestamp: journal.updated_at.clone(),
            app: journal.app.clone(),
            action: "restore".to_string(),
            root_id: Some(journal.root_id),
            tx_id: Some(journal.tx_id),
            target_path: primary
                .map(|f| f.target_path.clone())
                .unwrap_or_else(|| target.primary_asar.display().to_string()),
            before_sha256: primary.and_then(|f| f.expected_before_sha256.clone()),
            after_sha256: primary.and_then(|f| f.expected_after_sha256.clone()),
            backup_path: None,
            files: journal
                .files
                .iter()
                .map(|f| AuditFileRecord {
                    target_path: f.target_path.clone(),
                    before_sha256: f.expected_before_sha256.clone(),
                    after_sha256: f.expected_after_sha256.clone(),
                })
                .collect(),
            note,
        })
    }
}
