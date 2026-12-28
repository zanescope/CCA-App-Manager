//! Installation baseline, backup and restore use cases.

use super::antigravity::ReadOnlyExeFallbackVerifier;
use super::*;

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AcceptUnverifiedVersionReport {
    pub app: String,
    pub app_version: String,
    pub backup_id: String,
    pub baseline_provenance: BaselineProvenance,
    pub file_count: usize,
}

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
        let _finalize_guard = has_terminal_pending
            .then(|| {
                self.operation_tracker.try_enter(
                    operation_label,
                    lock.owner().tx_id.clone(),
                    OperationPhase::Finishing,
                )
            })
            .transpose()?;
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
        if ClientAdapter::find(&target.app).is_some_and(|adapter| adapter.handles_store_publish())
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
        let effective_target = Self::archive_target(target);
        let session = self.begin_mutation(
            &effective_target,
            InstallMutation::AcceptBaseline,
            backup_id,
            [],
            sig_verifier,
            probe,
        )?;
        let lock = &session.locks.install;
        let target = &session.target;
        let verifier = ReadOnlyExeFallbackVerifier::for_target(target, sig_verifier);
        session.enter_committing()?;
        let manifest = accept_unverified_version_as_local_baseline_with_bundle_sync(
            lock,
            target,
            &verifier,
            backup_id,
            session.adapter.bundle_sync,
        )
        .map_err(|e| self.baseline_error(&session.phase, lock, target, e))?;
        session.enter_finishing()?;
        let manifest_path = lock
            .backups_dir()
            .join(&manifest.backup_id)
            .join("backup-manifest.json");
        let primary_sha = manifest
            .files
            .iter()
            .find(|f| f.role == "primary_asar")
            .map(|f| f.original_sha256.clone());
        let rec = AuditRecord {
            timestamp: chrono::Utc::now().to_rfc3339(),
            app: target.app.clone(),
            action: "accept-local-baseline".to_string(),
            root_id: Some(lock.root_id().into()),
            tx_id: Some(manifest.backup_id.clone()),
            target_path: target.primary_asar.display().to_string(),
            before_sha256: primary_sha.clone(),
            after_sha256: primary_sha,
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
                    before_sha256: Some(f.original_sha256.clone()),
                    after_sha256: Some(f.original_sha256.clone()),
                })
                .collect(),
            note: format!(
                "用户显式接纳未验签新版本 {} 并建档为本机初始基线（备份集 {}，已封存旧基线，共 {} 个文件）",
                manifest.app_version,
                manifest.backup_id,
                manifest.files.len()
            ),
        };
        self.audit_store.try_push(rec)?;
        electron_state::collect_archived_backups(lock, &self.audit_store)?;
        Ok(manifest)
    }

    /// Resolve the authorized installation target from `asar_path` and explicitly accept an
    /// `UnverifiedVersionChange` as a new `RecordedLocalInitialBaseline` (archiving the old backup).
    pub fn execute_accept_unverified_version_by_asar_path(
        &self,
        app: &str,
        asar_path: &Path,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<AcceptUnverifiedVersionReport, WorkbenchError> {
        let target = self.resolve_install_target_from_asar(app, asar_path)?;
        let backup_id = tx_engine::next_tx_id("bak-local");
        let manifest = self.accept_unverified_version(&target, &backup_id, sig_verifier, probe)?;
        Ok(AcceptUnverifiedVersionReport {
            app: manifest.app,
            app_version: manifest.app_version,
            backup_id: manifest.backup_id,
            baseline_provenance: manifest.baseline_provenance,
            file_count: manifest.files.len(),
        })
    }
    /// Bind the requested stock overlays to the current physical installation under lock.
    #[allow(clippy::too_many_arguments)]
    pub fn execute_guarded_archives(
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
        let session = self.begin_mutation(
            target,
            InstallMutation::Patch,
            tx_id,
            extra_writes.iter().map(|w| w.target_path.as_path()),
            sig_verifier,
            probe,
        )?;
        let _shared_claim = self.claim_for_writes(&session, extra_writes)?;
        let driver = super::composition::ClientDriver::open(self, &session, sig_verifier)?;
        let layers = driver.layers(primary_spec.clone(), secondary_spec.cloned())?;
        let archives = driver.bind(layers)?;
        let result =
            self.commit_archives(&session, &archives, extra_writes, None, sig_verifier, note)?;
        session.enter_finishing()?;
        Ok(result)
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
        let session = self.begin_mutation(
            target,
            InstallMutation::Patch,
            tx_id,
            extra_writes.iter().map(|w| w.target_path.as_path()),
            sig_verifier,
            probe,
        )?;
        let lock = &session.locks.install;
        let target = &session.target;
        let _shared_claim = self.claim_for_writes(&session, extra_writes)?;
        if secondary_spec.is_some() && target.secondary_asar.is_none() {
            return Err(WorkbenchError::precondition("缺少受改副包。"));
        }
        let sibling = target
            .secondary_asar
            .as_deref()
            .map(asar_core::open_header)
            .transpose()?
            .map(|stock| (stock, secondary_spec.cloned().unwrap_or_default()));
        let (primary, secondary) = archive_guard::checked_pair(
            (
                asar_core::open_header(&target.primary_asar)?,
                primary_spec.clone(),
            ),
            sibling,
        )?;
        let primary = primary.into_spec();
        let secondary = secondary
            .filter(|_| secondary_spec.is_some())
            .map(asar_core::AsarOverlay::into_spec);
        let patch = execute_versioned_asar_patch_with_precommit(
            lock,
            target,
            &primary,
            secondary.as_ref(),
            extra_writes,
            None,
            session.adapter.bundle_sync,
            tx_id,
            &self.flavor_id,
            note,
            sig_verifier,
            &self.audit_store,
            self.bundle_signer.as_ref(),
            &mut || session.enter_wal_commit(),
        )
        .map_err(|e| self.baseline_error(&session.phase, lock, target, e))?;
        session.enter_finishing()?;
        Ok(patch)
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
        let session = self.begin_mutation(
            target,
            InstallMutation::Restore,
            tx_id,
            extra_writes.iter().map(|w| w.target_path.as_path()),
            sig_verifier,
            probe,
        )?;
        self.restore_in_session(&session, extra_writes, sig_verifier)
    }

    pub(super) fn restore_in_session(
        &self,
        session: &mutation::GuardedMutationSession<'_>,
        extra_writes: &[StagedFileWrite],
        sig_verifier: &dyn SignatureVerifier,
    ) -> Result<TxJournal, WorkbenchError> {
        let lock = &session.locks.install;
        let target = &session.target;
        let verifier = ReadOnlyExeFallbackVerifier::for_target(target, sig_verifier);
        let _shared_claim = self.claim_for_writes(session, extra_writes)?;
        let res = execute_versioned_restore_with_precommit(
            lock,
            target,
            extra_writes,
            None,
            &lock.owner().tx_id,
            &self.flavor_id,
            &verifier,
            &self.audit_store,
            &mut || session.enter_wal_commit(),
        )
        .map_err(|e| self.baseline_error(&session.phase, lock, target, e))?;
        session.enter_finishing()?;
        if target.app != "antigravity" {
            self.clear_client_code_cache(target);
        }
        self.remember_compatibility(target, crate::compatibility::Change::Reset);
        Ok(res)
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
        if ClientAdapter::find(&target.app).is_some_and(|adapter| adapter.handles_store_publish())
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
    /// Scan is read-only. Returns both backup availability and whether the current
    /// on-disk installation is actively patched (`PatchedByCca`) rather than clean/restored.
    pub fn scan_backup_status(
        &self,
        target: &InstallTargetFiles,
        verifier: &dyn SignatureVerifier,
    ) -> Result<electron_state::baseline::ScanBackupStatus, WorkbenchError> {
        let (_, dir) = self.shared_state.install_dir_for(&target.install_root)?;
        let backups = self.shared_state.backups_dir_for(&dir);
        if load_active_backup(&backups)?.is_none() {
            return Ok(electron_state::baseline::ScanBackupStatus::default());
        }
        self.validate_target_paths(target)?;
        let verifier = ReadOnlyExeFallbackVerifier::for_target(target, verifier);
        electron_state::baseline::scan_backup_status(
            target,
            &backups,
            &verifier,
            &|| self.inspection_blockmap(target, &dir, &verifier),
            &self.scan_digests,
        )
        .map_err(WorkbenchError::from)
    }
    /// Scan is read-only. The restore command repeats these checks under the target lock.
    pub fn has_compatible_backup(
        &self,
        target: &InstallTargetFiles,
        verifier: &dyn SignatureVerifier,
    ) -> Result<bool, WorkbenchError> {
        Ok(self.scan_backup_status(target, verifier)?.has_backup)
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
        let session = self.begin_mutation(
            &target,
            InstallMutation::Backup,
            &tx_id,
            [],
            sig_verifier,
            probe,
        )?;
        let lock = &session.locks.install;
        let target = &session.target;
        let backups_dir = lock.backups_dir();
        let verifier = ReadOnlyExeFallbackVerifier::for_target(target, sig_verifier);
        let bundle_sync = session.adapter.bundle_sync;
        let classification = classify_install_baseline(target, &backups_dir, &verifier)
            .map_err(|e| self.baseline_error(&session.phase, lock, target, e))?;

        session.enter_committing()?;
        let (manifest, created_new) = match classification.state {
            InstallBaselineState::UnknownModified
            | InstallBaselineState::UpgradeIncomplete
            | InstallBaselineState::UnverifiedVersionChange => {
                return Err(self.baseline_error(
                    &session.phase,
                    lock,
                    target,
                    electron_state::InstallStateError::BaselineBlocked {
                        state: classification.state,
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
            InstallBaselineState::VerifiedOfficialBaseline
            | InstallBaselineState::RecordedLocalInitialBaseline => {
                if let Some(existing) = &classification.active_backup {
                    electron_state::baseline::verify_backup_contents(&backups_dir, existing)
                        .map_err(|e| self.baseline_error(&session.phase, lock, target, e))?;
                    if electron_state::backup_needs_macos_bundle_metadata_upgrade(
                        target,
                        existing,
                        bundle_sync,
                    )
                    .map_err(|e| self.baseline_error(&session.phase, lock, target, e))?
                    {
                        (
                            create_versioned_backup_set_with_bundle_sync(
                                lock,
                                target,
                                &classification,
                                existing.baseline_provenance,
                                &tx_id,
                                true,
                                bundle_sync,
                            )
                            .map_err(|e| self.baseline_error(&session.phase, lock, target, e))?,
                            true,
                        )
                    } else {
                        (existing.clone(), false)
                    }
                } else {
                    let provenance =
                        if classification.state == InstallBaselineState::VerifiedOfficialBaseline {
                            BaselineProvenance::VerifiedOfficialBaseline
                        } else {
                            BaselineProvenance::RecordedLocalInitialBaseline
                        };
                    (
                        create_versioned_backup_set_with_bundle_sync(
                            lock,
                            target,
                            &classification,
                            provenance,
                            &tx_id,
                            false,
                            bundle_sync,
                        )
                        .map_err(|e| self.baseline_error(&session.phase, lock, target, e))?,
                        true,
                    )
                }
            }
            InstallBaselineState::VerifiedUpstreamUpgrade => (
                create_versioned_backup_set_with_bundle_sync(
                    lock,
                    target,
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
                .map_err(|e| self.baseline_error(&session.phase, lock, target, e))?;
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
        session.enter_finishing()?;
        self.audit_store.try_push(rec.clone())?;
        electron_state::collect_archived_backups(lock, &self.audit_store)?;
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
        self.execute_versioned_restore_with_gateway(app, asar_path, sig_verifier, probe, None)
    }

    pub fn execute_versioned_restore_with_gateway(
        &self,
        app: &str,
        asar_path: &Path,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
        gateway: Option<(&crate::EndpointPolicy, &dyn crate::CredentialVault)>,
    ) -> Result<AuditRecord, WorkbenchError> {
        let target = self.resolve_install_target_from_asar(app, asar_path)?;
        let tx_id = tx_engine::next_tx_id("rst");
        let (journal, extra_note) = match ClientAdapter::for_install(&target.app)?.kind {
            TargetApp::Codex => {
                let res =
                    self.execute_guarded_codex_restore(&target, &tx_id, sig_verifier, probe)?;
                let suffix = if res.locale_detail.is_empty() {
                    None
                } else {
                    Some(res.locale_detail)
                };
                (res.journal, suffix)
            }
            TargetApp::Antigravity => {
                let res = self.execute_antigravity_restore_with_gateway(
                    &target,
                    &tx_id,
                    None,
                    sig_verifier,
                    probe,
                    gateway,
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
            }
            TargetApp::Claude => {
                let j = self.execute_guarded_restore(&target, &[], &tx_id, sig_verifier, probe)?;
                (j, None)
            }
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
