//! One verified stock view per archive. The three adapters still own their
//! entry points, portal policies, executable slots and external side effects.
use super::antigravity::ReadOnlyExeFallbackVerifier;
use super::*;
use asar_core::{open_header, AsarOverlay, ReplacementSink};
use electron_state::{execute_versioned_archive_plan_with_precommit, ArchivePlan};

pub(super) struct ClientDriver<'a> {
    target: &'a InstallTargetFiles,
    lock: &'a TargetLockGuard,
    pub(super) primary: TranslationInput,
    pub(super) secondary: Option<TranslationInput>,
}

pub(super) struct Layers {
    primary: AsarOverlay,
    secondary: Option<AsarOverlay>,
}

pub(super) struct Archives {
    pub(super) primary: ArchivePlan,
    pub(super) secondary: Option<ArchivePlan>,
    renderer: Option<Option<String>>,
}

impl Archives {
    pub(super) fn unchanged(&self) -> bool {
        self.primary.keeps_live() && self.secondary.as_ref().is_none_or(ArchivePlan::keeps_live)
    }
}

impl<'a> ClientDriver<'a> {
    pub(super) fn open(
        coord: &OperationCoordinator,
        session: &'a mutation::GuardedMutationSession<'_>,
        verifier: &dyn SignatureVerifier,
    ) -> Result<Self, WorkbenchError> {
        let target = &session.target;
        let lock = &session.locks.install;
        let refusal = |e| coord.baseline_error(&session.phase, lock, target, e);
        let live =
            classify_install_baseline(target, &lock.backups_dir(), verifier).map_err(refusal)?;
        match live.state {
            InstallBaselineState::UnknownModified
            | InstallBaselineState::UpgradeIncomplete
            | InstallBaselineState::UnverifiedVersionChange => {
                return Err(refusal(
                    electron_state::InstallStateError::BaselineBlocked {
                        state: live.state,
                        signature_failed: matches!(
                            live.signature_status,
                            electron_state::CodeSignatureStatus::VerificationFailed { .. }
                        ),
                        detail: live.detail,
                    },
                ));
            }
            InstallBaselineState::PatchedByCca => {
                let backup = live
                    .active_backup
                    .as_ref()
                    .ok_or_else(|| WorkbenchError::precondition("缺少活动原版备份。"))?;
                electron_state::baseline::verify_backup_contents(&lock.backups_dir(), backup)
                    .map_err(refusal)?;
            }
            InstallBaselineState::VerifiedOfficialBaseline
            | InstallBaselineState::VerifiedUpstreamUpgrade
            | InstallBaselineState::RecordedLocalInitialBaseline => {}
        }
        if let Some(exe) = &target.exe_path {
            for (path, role) in std::iter::once((&target.primary_asar, "primary_asar")).chain(
                target
                    .secondary_asar
                    .iter()
                    .map(|path| (path, "secondary_asar")),
            ) {
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| WorkbenchError::precondition("归档文件名无效。"))?;
                let hash = asar_core::integrity::read_embedded_asar_hash_file(exe, name)?;
                if !live
                    .current_header_hashes
                    .get(role)
                    .is_some_and(|value| value.eq_ignore_ascii_case(&hash))
                {
                    return Err(WorkbenchError::new(
                        ErrorCode::IntegrityMismatch,
                        "当前主程序和归档完整性摘要不符，请先还原。",
                    ));
                }
            }
        }
        let legacy = target.app == "codex"
            && adapter_codex::account_portal::needs_sidebar_stock_restore(&open_header(
                &target.primary_asar,
            )?)?;
        if legacy && live.state != InstallBaselineState::PatchedByCca {
            return Err(WorkbenchError::precondition(
                "旧版侧栏缺少可核验的原版备份。",
            ));
        }
        let input = |role: &str, path: &Path| -> Result<TranslationInput, WorkbenchError> {
            let source = TranslationInput::new(lock, &target.app, role, path)?;
            if live.current_file_hashes.get(role) != Some(&source.live_sha) {
                return Err(WorkbenchError::new(
                    ErrorCode::IntegrityMismatch,
                    "规划前安装内容已变化，请重新扫描。",
                ));
            }
            Ok(source)
        };
        let primary = input("primary_asar", &target.primary_asar)?;
        if legacy {
            coord.verify_legacy_codex_input(session, verifier, &primary)?;
        }
        Ok(Self {
            target,
            lock,
            primary,
            secondary: target
                .secondary_asar
                .as_deref()
                .map(|p| input("secondary_asar", p))
                .transpose()?,
        })
    }

    pub(super) fn layers(
        &self,
        primary: AsarPatchSpec,
        secondary: Option<AsarPatchSpec>,
    ) -> Result<Layers, WorkbenchError> {
        let make = |input: &TranslationInput,
                    spec: AsarPatchSpec|
         -> Result<AsarOverlay, WorkbenchError> {
            let source = open_header(&input.path)?;
            Ok(AsarOverlay::new(source).apply(spec)?)
        };
        if secondary.is_some() && self.secondary.is_none() {
            return Err(WorkbenchError::precondition("缺少计划所需的副包。"));
        }
        Ok(Layers {
            primary: make(&self.primary, primary)?,
            secondary: self
                .secondary
                .as_ref()
                .map(|source| make(source, secondary.unwrap_or_default()))
                .transpose()?,
        })
    }

    pub(super) fn stock(&self) -> Result<Layers, WorkbenchError> {
        self.layers(AsarPatchSpec::new(), None)
    }

    pub(super) fn bind(&self, layers: Layers) -> Result<Archives, WorkbenchError> {
        let second = match (&self.secondary, layers.secondary) {
            (Some(source), Some(layer)) => Some((open_header(&source.path)?, layer.into_spec())),
            (None, None) => None,
            _ => return Err(WorkbenchError::precondition("副包角色与当前安装不一致。")),
        };
        let (first, second) = archive_guard::checked_pair(
            (open_header(&self.primary.path)?, layers.primary.into_spec()),
            second,
        )?;
        let primary = self.primary.bind_view(&self.target.primary_asar, first)?;
        let secondary = match (&self.secondary, &self.target.secondary_asar, second) {
            (Some(source), Some(live), Some(view)) => Some(source.bind_view(live, view)?),
            (None, None, None) => None,
            _ => return Err(WorkbenchError::precondition("副包角色与当前安装不一致。")),
        };
        // Retaining one layer during removal can still generate new executable
        // bytes. Only byte-exact restores and unchanged archives are exempt.
        if std::iter::once(&primary)
            .chain(secondary.iter())
            .any(|p| matches!(p.action(), electron_state::ArchiveAction::RepackStock(_)))
        {
            archive_guard::check_host(self.target)?;
        }
        Ok(Archives {
            primary,
            secondary,
            renderer: None,
        })
    }

    pub(super) fn plugin(
        &self,
        layers: Layers,
        spec: AsarPatchSpec,
    ) -> Result<Archives, WorkbenchError> {
        self.bind(Layers {
            primary: layers.primary.apply(spec)?,
            secondary: layers.secondary,
        })
    }

    pub(super) fn keep_plugin(
        &self,
        layers: Layers,
        sink: &ReplacementSink<'_>,
    ) -> Result<(Archives, bool), WorkbenchError> {
        if let Some(plugin) = crate::compatibility::recovery_plugin() {
            use crate::compatibility::RecoveryPlugin;
            let view = layers.view();
            let mut renderer = None;
            let desired = (|| -> Result<AsarPatchSpec, WorkbenchError> {
                match (self.target.app.as_str(), plugin) {
                    ("claude", RecoveryPlugin::Claude(config)) => {
                        Ok(adapter_claude::portal_patch::plan_on_view(view, &config, sink)?.spec)
                    }
                    ("antigravity", RecoveryPlugin::Antigravity(config)) => Ok(
                        adapter_antigravity::portal_patch::plan_on_view(view, &config, sink)?.spec,
                    ),
                    ("codex", RecoveryPlugin::Codex(assets, policy)) => {
                        use adapter_codex::account_portal::{
                            plan_on_view, sidebar_webview_sha256, verified_plan_version,
                        };
                        let exe = self
                            .target
                            .exe_path
                            .as_ref()
                            .ok_or_else(|| WorkbenchError::precondition("缺少侧栏主程序。"))?;
                        let source = TranslationInput::new(self.lock, "codex", "exe", exe)?;
                        let webview = sidebar_webview_sha256(&self.target.primary_asar)?;
                        let version = verified_plan_version(
                            &self.target.primary_asar,
                            &self.primary.original_sha,
                            &source.original_sha,
                            webview.as_deref(),
                        )?;
                        renderer = Some(webview);
                        Ok(plan_on_view(view, &policy, assets, version, Some(exe))?)
                    }
                    _ => Err(WorkbenchError::precondition("恢复配置与目标客户端不一致。")),
                }
            })();
            match desired {
                Ok(spec) => {
                    let mut archives = self.plugin(layers, spec)?;
                    archives.renderer = renderer;
                    return Ok((archives, true));
                }
                Err(_) => crate::compatibility::defer_recovery_plugin(),
            }
        }
        if self.primary.path == self.target.primary_asar {
            return Ok((self.bind(layers)?, false));
        }
        let live = open_header(&self.target.primary_asar)?;
        let view = layers.primary.view();
        let portal = match self.target.app.as_str() {
            "claude" if adapter_claude::portal_patch::inspect_claude_portal_in_archive(&live)? => {
                Some(adapter_claude::portal_patch::reapply_on_view(
                    &live, view, sink,
                )?)
            }
            "antigravity" if adapter_antigravity::portal_patch::has_portal_layer(&live)? => Some(
                adapter_antigravity::portal_patch::reapply_on_view(&live, view, sink)?,
            ),
            "codex" if adapter_codex::account_portal::has_account_sidebar_in_parsed(&live)? => {
                Some(adapter_codex::account_portal::reapply_on_view(
                    &live,
                    view,
                    self.target.exe_path.as_deref(),
                )?)
            }
            _ => None,
        };
        match portal {
            Some(spec) => Ok((self.plugin(layers, spec)?, true)),
            None => Ok((self.bind(layers)?, false)),
        }
    }

    pub(super) fn has_live_archive_edits(&self) -> bool {
        self.primary.original_sha != self.primary.live_sha
            || self
                .secondary
                .as_ref()
                .is_some_and(|s| s.original_sha != s.live_sha)
    }

    /// A portal change may only replay a language previously applied to
    /// this physical copy. A custom snapshot is not a built-in fallback.
    pub(super) fn saved_language(
        &self,
        coord: &OperationCoordinator,
        sink: &ReplacementSink<'_>,
    ) -> Result<Option<Layers>, WorkbenchError> {
        // A clean reinstall, including an identical build, has no live
        // language layer. Only the reviewed language operation may add it.
        if !self.has_live_archive_edits() {
            return Ok(None);
        }
        let version = crate::scan::detect_local_app_version(
            self.target.primary_asar.to_str(),
            self.target.install_root.to_str(),
        )
        .unwrap_or_default();
        let Some((pack, brand)) = coord.active_language(self.target, &version)? else {
            return Ok(None);
        };
        let (primary, secondary) = match self.target.app.as_str() {
            "claude" => {
                let plan = i18n_pack::js_patch::with_analysis_cache_writes(|| {
                    adapter_claude::plan_claude_asar_files(
                        &self.primary.path,
                        self.secondary.as_ref().map(|s| s.path.as_path()),
                        &pack,
                        sink,
                    )
                })?;
                (plan.primary_spec, plan.secondary_spec)
            }
            "codex" => {
                let plan = i18n_pack::js_patch::with_analysis_cache_writes(|| {
                    plan_codex_for_installation(
                        &self.primary.path,
                        &self.target.primary_asar,
                        &pack,
                        sink,
                    )
                })?;
                (plan.spec, None)
            }
            "antigravity" => {
                let plan = adapter_antigravity::plan_antigravity_asar_file(
                    &self.primary.path,
                    &pack,
                    brand,
                    sink,
                )?;
                (plan.spec, None)
            }
            _ => return Err(WorkbenchError::precondition("未知客户端。")),
        };
        self.layers(primary, secondary).map(Some)
    }
}

impl Layers {
    pub(super) fn view(&self) -> &asar_core::ParsedAsar {
        self.primary.view()
    }
}

impl TranslationInput {
    fn bind_view(&self, live: &Path, overlay: AsarOverlay) -> Result<ArchivePlan, WorkbenchError> {
        if tx_engine::file_sha256_hex(&self.path)? != self.original_sha {
            return Err(WorkbenchError::new(
                ErrorCode::IntegrityMismatch,
                "规划期间原始备份已变化。",
            ));
        }
        let plan = ArchivePlan::new(live, self.original_sha.clone(), overlay)?;
        if plan.live_digest() != self.live_sha {
            return Err(WorkbenchError::new(
                ErrorCode::IntegrityMismatch,
                "规划期间安装内容已变化。",
            ));
        }
        Ok(plan)
    }
}

impl OperationCoordinator {
    pub fn disable_client_language(
        &self,
        app: TargetApp,
        asar_path: &Path,
        probe: &dyn ProcessProbe,
    ) -> Result<TxJournal, WorkbenchError> {
        let target = self.resolve_install_target_from_asar(app.as_str(), asar_path)?;
        let tx = tx_engine::next_tx_id("disable-language");
        let base = self.signature_verifier_for(app.as_str());
        if app == TargetApp::Codex {
            return self
                .restore_codex_components(&target, &tx, base.as_ref(), probe, true)
                .map(|report| report.journal);
        }
        let verifier = ReadOnlyExeFallbackVerifier::for_target(&target, base.as_ref());
        let target = Self::archive_target(&target);
        let session =
            self.begin_mutation(&target, InstallMutation::Restore, &tx, [], &verifier, probe)?;
        let result = self.disable_language_in_session(&session, &[], None, &verifier)?;
        session.enter_finishing()?;
        if app == TargetApp::Claude {
            self.clear_client_code_cache(&session.target);
        }
        self.remember_compatibility(
            &session.target,
            crate::compatibility::Change::ForgetLanguage,
        );
        if app == TargetApp::Antigravity {
            self.clean_antigravity_caches_guarded(
                &adapter_antigravity::default_antigravity_userdata_roots(),
            );
        }
        Ok(result)
    }

    pub(super) fn archive_target(target: &InstallTargetFiles) -> InstallTargetFiles {
        let mut result = target.clone();
        if result.app == "antigravity" {
            result.exe_path = None;
            result.secondary_asar = None;
        }
        result
    }

    pub(super) fn disable_language_in_session(
        &self,
        session: &mutation::GuardedMutationSession<'_>,
        extra: &[StagedFileWrite],
        expected: Option<&BTreeMap<String, Option<String>>>,
        verifier: &dyn SignatureVerifier,
    ) -> Result<TxJournal, WorkbenchError> {
        let lock = &session.locks.install;
        let target = &session.target;
        let driver = ClientDriver::open(self, session, verifier)
            .map_err(|error| error.context("关闭汉化前核对原版"))?;
        let scratch = electron_state::PatchScratch::planning(lock)?;
        let (plan, active) = driver.keep_plugin(
            driver.stock()?,
            &asar_core::spooled_replacements(scratch.path()),
        )?;
        let result = if active {
            execute_versioned_archive_plan_with_precommit(
                lock,
                target,
                &plan.primary,
                plan.secondary.as_ref(),
                extra,
                expected,
                session.adapter.bundle_sync,
                &lock.owner().tx_id,
                &self.flavor_id,
                "关闭汉化，保留已启用的配置插件",
                verifier,
                &self.audit_store,
                self.bundle_signer.as_ref(),
                &mut || session.enter_wal_commit(),
            )
            .map(|patch| patch.journal)
        } else {
            execute_versioned_restore_with_precommit(
                lock,
                target,
                extra,
                expected,
                &lock.owner().tx_id,
                &self.flavor_id,
                verifier,
                &self.audit_store,
                &mut || session.enter_wal_commit(),
            )
        };
        result.map_err(|e| self.baseline_error(&session.phase, lock, target, e))
    }
}

impl OperationCoordinator {
    /// Only a freshly verified managed baseline can produce a no-op. The
    /// audit label and the on-disk operation kind are independent of UI labels.
    pub(super) fn verified_noop(
        &self,
        session: &mutation::GuardedMutationSession<'_>,
        verifier: &dyn SignatureVerifier,
        action: &str,
        note: &str,
        audit_note: impl FnOnce() -> String,
    ) -> Result<Option<VersionedPatchResult>, WorkbenchError> {
        let target = &session.target;
        let lock = &session.locks.install;
        let tx_id = &lock.owner().tx_id;
        let report = |e| self.baseline_error(&session.phase, lock, target, e);
        let backups_dir = lock.backups_dir();
        let classification =
            classify_install_baseline(target, &backups_dir, verifier).map_err(report)?;
        if classification.state != InstallBaselineState::PatchedByCca {
            return Ok(None);
        }
        let backup = classification.active_backup.as_ref().ok_or_else(|| {
            WorkbenchError::new(
                ErrorCode::ManualReviewRequired,
                "已修改状态缺少活动 BackupSet",
            )
        })?;
        electron_state::baseline::verify_backup_contents(&backups_dir, backup).map_err(report)?;
        electron_state::verify_macos_bundle_sync_compatible(
            target,
            &classification.current_header_hashes,
            session.adapter.bundle_sync,
        )
        .map_err(report)?;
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
            app: target.app.clone(),
            action: action.into(),
            root_id: Some(lock.root_id().into()),
            tx_id: Some(tx_id.clone()),
            target_path: target.primary_asar.display().to_string(),
            before_sha256: primary_sha.clone(),
            after_sha256: primary_sha,
            backup_path: None,
            files: vec![],
            note: audit_note(),
        })?;
        Ok(Some(VersionedPatchResult {
            tx_id: tx_id.clone(),
            baseline_state_before: classification.state,
            backup_id: backup.backup_id.clone(),
            baseline_provenance: backup.baseline_provenance,
            new_primary_header_sha256: header_sha,
            replaced_count: 0,
            inserted_count: 0,
            journal: TxJournal {
                schema_version: tx_engine::TX_JOURNAL_VERSION,
                tx_id: tx_id.clone(),
                root_id: lock.root_id().into(),
                app: target.app.clone(),
                action: action.into(),
                flavor_id: self.flavor_id.clone(),
                state: TxState::Committed,
                audit_committed: true,
                temp_cleaned: true,
                post_commit_synced: true,
                post_commit_payload: None,
                created_at: now.clone(),
                updated_at: now,
                note: note.to_owned(),
                block_reason: None,
                files: vec![],
            },
        }))
    }

    pub(super) fn commit_archives(
        &self,
        session: &mutation::GuardedMutationSession<'_>,
        archives: &Archives,
        extra: &[StagedFileWrite],
        expected: Option<&BTreeMap<String, Option<String>>>,
        verifier: &dyn SignatureVerifier,
        note: &str,
    ) -> Result<VersionedPatchResult, WorkbenchError> {
        let lock = &session.locks.install;
        let target = &session.target;
        execute_versioned_archive_plan_with_precommit(
            lock,
            target,
            &archives.primary,
            archives.secondary.as_ref(),
            extra,
            expected,
            session.adapter.bundle_sync,
            &lock.owner().tx_id,
            &self.flavor_id,
            note,
            verifier,
            &self.audit_store,
            self.bundle_signer.as_ref(),
            &mut || {
                if let Some(expected) = &archives.renderer {
                    let current =
                        adapter_codex::account_portal::sidebar_webview_sha256(&target.primary_asar)
                            .map_err(WorkbenchError::from)
                            .map_err(|e| tx_engine::TxError::CommitGate(Box::new(e)))?;
                    if &current != expected {
                        return Err(tx_engine::TxError::CommitGate(Box::new(
                            WorkbenchError::precondition("侧栏渲染器在提交前已变化，请重新扫描。"),
                        )));
                    }
                }
                session.enter_wal_commit()?;
                crate::compatibility::before_archive_commit(self, &session.target, lock)
            },
        )
        .map_err(|e| self.baseline_error(&session.phase, lock, target, e))
    }
}
