//! Codex localization and conflict-aware configuration use cases.

use super::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexLocalizeOptions {
    pub locale: PackLocale,
    pub override_pack_dir: Option<PathBuf>,
    pub force_locale_override: bool,
    pub patch_config_toml: bool,
}

impl Default for CodexLocalizeOptions {
    fn default() -> Self {
        Self {
            locale: PackLocale::ZhCn,
            override_pack_dir: None,
            force_locale_override: false,
            patch_config_toml: true,
        }
    }
}

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CodexLocaleUpdateStatus {
    Applied,
    AlreadyApplied,
    SkippedUserModified,
    Disabled,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexLocalizeResult {
    pub patch: VersionedPatchResult,
    pub i18n_gate: I18nGateResult,
    pub menu_stats: JsLiteralPatchStats,
    pub pack_version: String,
    pub pack_source_kind: String,
    pub locale_status: CodexLocaleUpdateStatus,
    pub locale_detail: String,
}

impl CodexLocalizeResult {
    /// A successful file transaction does not prove the renderer uses the locale.
    pub(crate) fn language_notice(&self) -> Option<&'static str> {
        match self.locale_status {
            CodexLocaleUpdateStatus::SkippedUserModified => {
                Some("已保留手动修改的语言设置，请在 Codex 中确认界面语言。")
            }
            CodexLocaleUpdateStatus::Disabled => {
                Some("未写入语言设置，请在 Codex 中确认界面语言。")
            }
            _ if self.menu_stats.replaced_count == 0
                && self.i18n_gate.status == adapter_codex::I18nGateStatus::Missing =>
            {
                Some("已设置语言，未检测到可调整的语言开关，请重新打开 Codex 核对界面。")
            }
            _ => None,
        }
    }
}

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CodexLocaleRevertStatus {
    Reverted,
    AlreadyAbsent,
    ConflictPreserved,
    NoPatchRecorded,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexRestoreResult {
    pub journal: TxJournal,
    pub locale_status: CodexLocaleRevertStatus,
    pub locale_detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActiveSharedTxClaim {
    schema_version: u32,
    owner_root_id: String,
    owner_install_root: String,
    tx_id: String,
    app: String,
    operation: String,
}

fn shared_claim_path(state_dir: &Path) -> PathBuf {
    state_dir.join("active-shared-tx.json")
}

impl OperationCoordinator {
    /// Deterministic cross-flavor persistent path for a Codex `config.toml`'s immutable
    /// first-write `LocaleFieldPatch` record (`<shared_state>/codex-locale/<sha256>.json`).
    pub fn codex_locale_patch_path(&self, config_path: &Path) -> Result<PathBuf, WorkbenchError> {
        let normalized_cfg = self.path_guard.validate_allowed(config_path)?;
        let key = normalized_cfg.to_string_lossy().replace('\\', "/");
        #[cfg(target_os = "windows")]
        let key = key.to_ascii_lowercase();
        let cfg_id = sha256_hex(key.as_bytes());
        let base = tx_engine::checked_path(self.shared_state.base_dir())?;
        Ok(base.join("codex-locale").join(format!("{cfg_id}.json")))
    }
    /// Per-installation immutable first-write backup for localized Codex bundled plugin manifests
    /// (`<shared_state>/codex-plugins/<root_id>.json`).
    pub fn codex_plugin_backup_path(&self, root_id: &str) -> Result<PathBuf, WorkbenchError> {
        tx_engine::validate_id(root_id)?;
        let base = tx_engine::checked_path(self.shared_state.base_dir())?;
        Ok(base.join("codex-plugins").join(format!("{root_id}.json")))
    }
    pub(super) fn authorize_codex_external_files(
        &self,
        lock: &mut TargetLockGuard,
        app: &str,
    ) -> Result<Option<(PathBuf, PathBuf)>, WorkbenchError> {
        if app != "codex" {
            return Ok(None);
        }
        let plugin_backup_path = self.codex_plugin_backup_path(lock.root_id())?;
        lock.allow_external_file(&plugin_backup_path)?;
        let Some(raw_cfg) = self.codex_config_path.as_ref() else {
            return Ok(None);
        };
        let cfg = self.path_guard.validate_allowed(raw_cfg)?;
        let patch_path = self.codex_locale_patch_path(&cfg)?;
        lock.allow_external_file(&cfg)?;
        lock.allow_external_file(&patch_path)?;
        Ok(Some((cfg, patch_path)))
    }
    pub(super) fn read_utf8_with_sha_if_exists(
        path: &Path,
    ) -> Result<Option<(String, String)>, WorkbenchError> {
        if !path.try_exists()? {
            return Ok(None);
        }
        let bytes = fs::read(path)?;
        let sha = sha256_hex(&bytes);
        let text = String::from_utf8(bytes).map_err(|_| {
            WorkbenchError::precondition(format!(
                "{} 不是有效的 UTF-8 文本文件，已拒绝修改。",
                path.display()
            ))
        })?;
        Ok(Some((text, sha)))
    }
    /// Acquire the installation target lock FIRST and, for Codex operations sharing a
    /// `config.toml`, immediately acquire the shared config directory lock SECOND (even when
    /// the config parent directory does not yet exist on disk).
    pub(super) fn acquire_install_and_shared_locks(
        &self,
        app: &str,
        install_root: &Path,
        tx_id: &str,
        operation: &str,
    ) -> Result<GuardedTargetLocks, WorkbenchError> {
        let mut install =
            self.shared_state
                .try_acquire_lock(install_root, &self.flavor_id, tx_id, operation)?;
        let codex_external_files = self.authorize_codex_external_files(&mut install, app)?;
        let codex_config = if let Some((ref cfg_path, ref patch_path)) = codex_external_files {
            if let Some(mut cfg_lock) =
                self.try_acquire_codex_config_lock(install_root, cfg_path, tx_id, operation)?
            {
                cfg_lock.allow_external_file(cfg_path)?;
                cfg_lock.allow_external_file(patch_path)?;
                Some(cfg_lock)
            } else {
                None
            }
        } else {
            None
        };
        Ok(GuardedTargetLocks {
            install,
            codex_config,
            codex_external_files,
        })
    }

    /// Check whether ANY Codex process (including `Codex.exe` globally OR `ChatGPT.exe` / child
    /// processes running inside `extra_root` or any scanned/registered/managed Codex installation)
    /// is active BEFORE mutating or rolling back shared `CODEX_HOME/config.toml` WAL state.
    pub(super) fn check_shared_codex_processes_with_probe(
        &self,
        extra_root: Option<&Path>,
        probe: &dyn ProcessProbe,
    ) -> crate::process_guard::ProcessCheckReport {
        let active = match probe.list_active_processes() {
            Ok(list) => list,
            Err(err) => {
                return crate::process_guard::ProcessCheckReport {
                    app: "codex".into(),
                    running_processes: vec![],
                    blocking: true,
                    guidance: format!("无法检查目标进程，已暂停文件操作。{err}"),
                };
            }
        };

        let mut roots: Vec<PathBuf> = Vec::new();
        let mut push_root = |p: PathBuf| {
            if !roots.iter().any(|existing| existing == &p) {
                roots.push(p);
            }
        };
        if let Some(root) = extra_root {
            push_root(root.to_path_buf());
        }
        #[cfg(target_os = "macos")]
        for bundle in adapter_codex::discover_macos_codex_bundles() {
            push_root(bundle);
        }
        for det in self.path_guard.snapshot_roots() {
            if det.app == "codex" {
                push_root(det.path);
            }
        }
        for reg in self.load_registered_portable_installations() {
            if reg.app == "codex" {
                push_root(PathBuf::from(reg.install_root));
            }
        }
        if let Ok(managed) = self.list_managed_installations() {
            for rec in managed {
                if rec.app_id == "codex" {
                    push_root(rec.install_root);
                }
            }
        }

        let base = crate::process_guard::evaluate_running_processes_for_target(
            "codex", None, None, &active,
        );
        if base.blocking {
            return base;
        }
        for root in &roots {
            let rep = crate::process_guard::evaluate_running_processes_for_target(
                "codex",
                Some(root),
                None,
                &active,
            );
            if rep.blocking {
                return rep;
            }
        }
        base
    }

    /// Reconcile any terminal or interrupted `uninstall-locale-revert` WAL transaction stored
    /// directly under the shared Codex config directory lock (`CODEX_HOME`).
    ///
    /// Guarantees that if installation A crashed mid-`uninstall-locale-revert` (after reverting
    /// `config.toml` and BEFORE deleting `LocaleFieldPatch`), ANY installation (A retrying OR B
    /// reading/modifying shared `config.toml`) immediately recovers that `Committing` WAL back
    /// to a consistent state under the shared config lock — or explicitly blocks if external
    /// modification, a running Codex GUI (`Codex.exe` or `ChatGPT.exe`), or another unresolved
    /// transaction is present!
    pub(super) fn reconcile_shared_codex_config_wal_under_lock(
        &self,
        cfg_lock: &TargetLockGuard,
        allow_self_tx_id: Option<&str>,
        block_other_unresolved: bool,
        probe: Option<&dyn ProcessProbe>,
    ) -> Result<bool, WorkbenchError> {
        self.reconcile_shared_codex_config_wal_for_root_under_lock(
            cfg_lock,
            None,
            allow_self_tx_id,
            block_other_unresolved,
            probe,
        )
    }

    pub(super) fn reconcile_shared_codex_config_wal_for_root_under_lock(
        &self,
        cfg_lock: &TargetLockGuard,
        current_install_root: Option<&Path>,
        allow_self_tx_id: Option<&str>,
        block_other_unresolved: bool,
        probe: Option<&dyn ProcessProbe>,
    ) -> Result<bool, WorkbenchError> {
        // Protect terminal-but-unfinalized WAL audit/cleanup under `Finishing` quit gating
        // whenever terminal pending journals exist under the shared Codex config lock.
        ::connections::require_no_pending_switch(
            cfg_lock.install_state_dir(),
            ::connections::Client::Codex,
        )?;
        let inspection =
            self.finalize_terminal_journals_under_lock(cfg_lock, "codex-shared-wal-finalize")?;
        let mut recovered_any = false;
        for jrn in inspection.unresolved_journals {
            if allow_self_tx_id == Some(jrn.tx_id.as_str()) {
                continue;
            }
            if jrn.action == "uninstall-locale-revert" {
                // Enforce target- & multi-copy-aware ProcessGuard BEFORE ANY non-terminal WAL
                // rollback mutates `config.toml` or transitions the journal out of `Committing`!
                match probe {
                    Some(p) => {
                        let proc_report =
                            self.check_shared_codex_processes_with_probe(current_install_root, p);
                        if let Some(blocked) = proc_report.into_blocking_error() {
                            return Err(blocked);
                        }
                    }
                    None => {
                        return Err(WorkbenchError::new(ErrorCode::PreconditionFailed, format!(
                            "共享配置目录存在尚未恢复的语言配置卸载事务 {}（{:?}），请先完全退出 Codex 客户端并执行恢复或重试卸载。",
                            jrn.tx_id, jrn.state
                        )));
                    }
                }
                // Enter point-of-no-return `Committing` quit protection BEFORE `recover_journal_under_lock`
                // transitions the WAL to `RollingBack` and writes restored preimages to disk!
                let _recovery_phase_guard = self.operation_tracker.enter(
                    "codex-shared-wal-recovery",
                    jrn.tx_id.clone(),
                    OperationPhase::Committing,
                );
                let _ = tx_engine::fault_injection::with(CrashPoint::None, || {
                    recover_journal_under_lock(cfg_lock, &jrn.tx_id, &self.audit_store, &|p| {
                        self.validate_recovery_path("codex", &jrn.tx_id, p)
                            .map_err(|err| err.to_string())
                    })
                })?;
                recovered_any = true;
            } else if block_other_unresolved {
                return Err(WorkbenchError::new(ErrorCode::ManualReviewRequired, format!(
                    "共享配置目录存在尚未解决的历史事务 {}（{:?}），已阻止读取或修改共享语言配置；请先完成恢复。",
                    jrn.tx_id, jrn.state
                )));
            }
        }
        Ok(recovered_any)
    }

    /// Inspect `active-shared-tx.json` AND any WAL stored under the held shared Codex config lock
    /// so that a second Codex installation NEVER reads or modifies `config.toml` / `LocaleFieldPatch`
    /// while another installation has an unrecovered or unfinalized shared-config transaction.
    pub(super) fn check_and_reconcile_shared_codex_claim(
        &self,
        locks: &GuardedTargetLocks,
        allow_self_tx_id: Option<&str>,
        probe: Option<&dyn ProcessProbe>,
    ) -> Result<(), WorkbenchError> {
        if let Some(claim_state_dir) = locks.shared_claim_state_dir() {
            let claim_path = shared_claim_path(claim_state_dir);
            if claim_path.try_exists()? {
                let raw = fs::read(&claim_path).map_err(|e| {
                    WorkbenchError::from(e).context("读取共享配置事务记录失败，已阻止写入")
                })?;
                let claim: ActiveSharedTxClaim = serde_json::from_slice(&raw).map_err(|e| {
                    WorkbenchError::new(
                        ErrorCode::ManualReviewRequired,
                        format!("共享配置目录存在损坏的事务记录，已阻止写入：{e}"),
                    )
                })?;
                tx_engine::validate_id(&claim.owner_root_id)?;
                tx_engine::validate_id(&claim.tx_id)?;

                let same_owner = claim.owner_root_id == locks.install.root_id();
                if !(same_owner && allow_self_tx_id == Some(claim.tx_id.as_str())) {
                    let owner_state = self.shared_state.base_dir().join(&claim.owner_root_id);
                    if let Some(owner_tx_dir) =
                        tx_engine::existing_journal_dir(&owner_state, &claim.tx_id)?
                    {
                        let owner_jrn_path = owner_tx_dir.join("tx-journal.json");
                        if !owner_jrn_path.try_exists()? {
                            return Err(WorkbenchError::new(ErrorCode::ManualReviewRequired, format!(
                            "另一 Codex 安装目录（{}）存在异常未完成的共享配置事务 {}（缺少事务日志），已阻止修改共享配置；请先对该安装目录执行恢复或人工处理。",
                            claim.owner_install_root, claim.tx_id
                        )));
                        }
                        let jrn_raw = fs::read(&owner_jrn_path).map_err(|e| {
                            WorkbenchError::from(e).context(format!(
                                "无法读取关联安装目录的共享配置事务日志 {}，已阻止写入",
                                claim.tx_id
                            ))
                        })?;
                        let journal: TxJournal = serde_json::from_slice(&jrn_raw).map_err(|e| {
                            WorkbenchError::new(
                                ErrorCode::ManualReviewRequired,
                                format!(
                                    "关联安装目录的共享配置事务日志 {} 已损坏，已阻止写入：{e}",
                                    claim.tx_id
                                ),
                            )
                        })?;

                        if journal.matches_identity(&claim.owner_root_id, &claim.tx_id)
                            && !journal.is_blocking()
                        {
                            let _ = tx_engine::retry_transient_fs(|| fs::remove_file(&claim_path));
                        } else if same_owner {
                            return Err(WorkbenchError::new(ErrorCode::PreconditionFailed, format!(
                                "当前安装目录存在尚未恢复或未收尾的共享配置事务 {}（{:?}），请先执行受控恢复。",
                                claim.tx_id, journal.state
                            )));
                        } else {
                            return Err(WorkbenchError::new(ErrorCode::PreconditionFailed, format!(
                                "另一 Codex 安装目录（{}）存在尚未恢复或未收尾的共享配置事务 {}（{:?}），已阻止修改共享配置；请先对该安装目录执行受控恢复。",
                                claim.owner_install_root, claim.tx_id, journal.state
                            )));
                        }
                    } else {
                        // The writer persisted its claim but never created the WAL.
                        tx_engine::retry_transient_fs(|| fs::remove_file(&claim_path))?;
                    }
                }
            }
        }

        if let Some(ref cfg_lock) = locks.codex_config {
            let _ = self.reconcile_shared_codex_config_wal_for_root_under_lock(
                cfg_lock,
                Some(locks.install.install_root()),
                allow_self_tx_id,
                true,
                probe,
            )?;
        } else if locks.codex_external_files.is_some() {
            let _ = self.reconcile_shared_codex_config_wal_for_root_under_lock(
                &locks.install,
                Some(locks.install.install_root()),
                allow_self_tx_id,
                false,
                probe,
            )?;
        }

        Ok(())
    }

    pub(super) fn record_shared_codex_claim(
        &self,
        locks: &GuardedTargetLocks,
        tx_id: &str,
        operation: &str,
    ) -> Result<(), WorkbenchError> {
        let Some(claim_state_dir) = locks.shared_claim_state_dir() else {
            return Ok(());
        };
        let claim = ActiveSharedTxClaim {
            schema_version: 1,
            owner_root_id: locks.install.root_id().to_string(),
            owner_install_root: locks.install.install_root().display().to_string(),
            tx_id: tx_id.to_string(),
            app: "codex".into(),
            operation: operation.to_string(),
        };
        tx_engine::write_atomic_json(
            &shared_claim_path(claim_state_dir),
            &claim,
            &format!("claim-{tx_id}"),
        )
        .map_err(WorkbenchError::from)
    }

    pub(super) fn clear_shared_codex_claim_if_safe(&self, locks: &GuardedTargetLocks, tx_id: &str) {
        let Some(claim_state_dir) = locks.shared_claim_state_dir() else {
            return;
        };
        let claim_path = shared_claim_path(claim_state_dir);
        let Ok(raw) = fs::read(&claim_path) else {
            return;
        };
        let Ok(claim) = serde_json::from_slice::<ActiveSharedTxClaim>(&raw) else {
            return;
        };
        if claim.owner_root_id != locks.install.root_id() || claim.tx_id != tx_id {
            return;
        }
        let can_clear =
            match tx_engine::existing_journal_dir(locks.install.install_state_dir(), tx_id) {
                Ok(None) => true,
                Ok(Some(_)) => load_journal_under_lock(&locks.install, tx_id)
                    .map(|j| !j.is_blocking())
                    .unwrap_or(false),
                Err(_) => false,
            };
        if can_clear {
            let _ = tx_engine::retry_transient_fs(|| fs::remove_file(&claim_path));
        }
    }
    pub(super) fn try_acquire_codex_config_lock(
        &self,
        install_root: &Path,
        cfg_path: &Path,
        tx_id: &str,
        operation: &str,
    ) -> Result<Option<TargetLockGuard>, WorkbenchError> {
        let Some(cfg_parent) = cfg_path.parent() else {
            return Ok(None);
        };
        let (_, install_id) = tx_engine::canonical_install_root_id(install_root)?;
        let (_, cfg_id) = tx_engine::canonical_install_root_id(cfg_parent)?;
        if install_id == cfg_id {
            return Ok(None);
        }
        // The post-install rescan can still be refreshing the connection
        // library when localization starts. Only wait on the shared home,
        // never the install lock. Owner metadata can lag the OS lock.
        self.shared_state
            .acquire_lock_waiting_for(cfg_parent, &self.flavor_id, tx_id, operation, |owner| {
                owner.is_none_or(|owner| {
                    matches!(
                        owner.operation.as_str(),
                        "connection-library" | "connection-read"
                    )
                })
            })
            .map(Some)
            .map_err(WorkbenchError::from)
    }
    /// M2.1: Full guarded Codex Desktop localization transaction:
    /// `PathGuard` -> `TargetLock` -> lock-inner re-read -> `ProcessGuard` -> verified `i18n-pack`
    /// -> `enable_i18n` ambiguity guard + lexically safe JS menu patch -> `Codex.exe` 64B hash sync
    /// -> `toml_edit` `LocaleFieldPatch` bidirectional conflict-checked edit -> WAL commit & audit.
    #[allow(clippy::too_many_arguments)]
    pub fn execute_guarded_codex_localize(
        &self,
        target: &InstallTargetFiles,
        options: &CodexLocalizeOptions,
        tx_id: &str,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<CodexLocalizeResult, WorkbenchError> {
        let session = self.begin_mutation(
            target,
            InstallMutation::Localize(TargetApp::Codex),
            tx_id,
            options.override_pack_dir.as_deref(),
            sig_verifier,
            probe,
        )?;
        let lock = &session.locks.install;
        let target = &session.target;
        let external_codex_files = session.locks.codex_external_files.clone();

        // Load verified i18n pack (explicit override, managed hot-update override, or builtin).
        let (pack, pack_source_kind) = self.resolve_localization_pack(
            options.override_pack_dir.as_deref(),
            session.adapter.kind,
            options.locale,
        )?;
        let choice = crate::compatibility::Change::language(
            options.locale,
            crate::BrandTitleMode::English,
            options.patch_config_toml,
            options.override_pack_dir.as_deref(),
            &pack_source_kind,
        );

        session.phase.checkpoint()?;
        let scratch = electron_state::PatchScratch::planning(lock)?;
        let input = TranslationInput::new(lock, "codex", "primary_asar", &target.primary_asar)?;
        let mut plan = plan_codex_asar_file(
            &input.path,
            &pack,
            &asar_core::spooled_replacements(scratch.path()),
        )?;
        // The split renderer adapter writes a preload into app.asar. A signed
        // macOS bundle with native menus can use the external locale setting
        // without changing the preload or requiring a new signature.
        let sealed_bundle = target
            .install_root
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
        if !sealed_bundle {
            adapter_codex::adapt_split_renderer(
                &input.path,
                &target.primary_asar,
                &pack,
                &mut plan,
                &asar_core::spooled_replacements(scratch.path()),
            )?;
        }

        if input.path != target.primary_asar {
            adapter_codex::account_portal::preserve_active_codex_sidebar_in_plan(
                &target.primary_asar,
                &mut plan.spec,
                &asar_core::spooled_replacements(scratch.path()),
            )?;
        }
        input.bind(&target.primary_asar, &mut plan.spec)?;
        if plan.spec.is_empty() && input.path != target.primary_asar {
            if plan.i18n_gate.status == adapter_codex::I18nGateStatus::Patched {
                plan.i18n_gate.status = adapter_codex::I18nGateStatus::AlreadyEnabled;
                plan.i18n_gate.changed_count = 0;
            }
            plan.menu_stats.already_localized_count += plan.menu_stats.replaced_count;
            plan.menu_stats.replaced_count = 0;
        }

        // Plan semantic `toml_edit` `config.toml` update + immutable `LocaleFieldPatch` baseline,
        // binding exact pre-plan SHA-256 hashes to defeat any TOCTOU concurrent config edit!
        let mut extra_writes: Vec<StagedFileWrite> = Vec::new();
        let mut extra_expected_before: BTreeMap<String, Option<String>> = BTreeMap::new();
        let (locale_status, mut locale_detail) = if options.patch_config_toml {
            if let Some((cfg_path, patch_path)) = external_codex_files {
                let current_cfg = Self::read_utf8_with_sha_if_exists(&cfg_path)?;
                let current_text = current_cfg.as_ref().map(|(t, _)| t.as_str());
                let current_cfg_sha = current_cfg.as_ref().map(|(_, s)| s.clone());

                let (existing_patch, current_patch_sha): (
                    Option<LocaleFieldPatch>,
                    Option<String>,
                ) = if patch_path.is_file() {
                    let raw = fs::read(&patch_path)?;
                    let sha = sha256_hex(&raw);
                    let parsed = serde_json::from_slice(&raw).map_err(|e| {
                        WorkbenchError::new(
                            ErrorCode::ManualReviewRequired,
                            format!("解析既有 LocaleFieldPatch 失败: {e}"),
                        )
                    })?;
                    (Some(parsed), Some(sha))
                } else {
                    (None, None)
                };

                match plan_apply_locale_override(
                    &cfg_path,
                    current_text,
                    existing_patch.as_ref(),
                    options.locale.as_str(),
                    options.force_locale_override,
                )?
                {
                    LocaleApplyPlan::Apply {
                        new_config_bytes,
                        patch_to_persist,
                        written_value,
                        ..
                    } => {
                        extra_expected_before.insert("codex_config".into(), current_cfg_sha);
                        extra_writes.push(StagedFileWrite {
                            role: "codex_config".into(),
                            target_path: cfg_path,
                            payload: Some(new_config_bytes.into()),
                        });
                        if let Some(patch_record) = patch_to_persist {
                            let bytes = serde_json::to_vec_pretty(&patch_record)?;
                            extra_expected_before
                                .insert("codex_locale_patch".into(), current_patch_sha);
                            extra_writes.push(StagedFileWrite {
                                role: "codex_locale_patch".into(),
                                target_path: patch_path,
                                payload: Some(bytes.into()),
                            });
                        }
                        (
                            CodexLocaleUpdateStatus::Applied,
                            format!("已语义写入 config.toml desktop.localeOverride = \"{written_value}\""),
                        )
                    }
                    LocaleApplyPlan::NoOpAlreadyApplied { written_value } => (
                        CodexLocaleUpdateStatus::AlreadyApplied,
                        format!("config.toml 已设置 desktop.localeOverride = \"{written_value}\"，保持首次基线不变"),
                    ),
                    LocaleApplyPlan::SkippedUserModified {
                        current_value,
                        expected_written_value,
                    } => (
                        CodexLocaleUpdateStatus::SkippedUserModified,
                        format!(
                            "检测到用户已手动将 config.toml 中 desktop.localeOverride 修改为 {:?}（原写入值 {:?}），已跳过覆盖并保留首次基线",
                            current_value, expected_written_value
                        ),
                    ),
                }
            } else {
                (
                    CodexLocaleUpdateStatus::Disabled,
                    "未配置 config.toml 路径，已跳过语言配置写入".into(),
                )
            }
        } else {
            (
                CodexLocaleUpdateStatus::Disabled,
                "已按选项跳过 config.toml 语言配置写入".into(),
            )
        };

        let mut plugin_patched_count = 0usize;
        if sealed_bundle {
            // Sealed JSON resources cannot be supplied as generic extra writes to a signed bundle.
            locale_detail.push_str("。macOS 保留应用包内置插件清单原文。");
        } else if let Some(payload_root) = target.primary_asar.parent().and_then(Path::parent) {
            let plugin_plans = plan_codex_bundled_plugins(payload_root, &pack.plugin_metadata);
            if !plugin_plans.is_empty() {
                let plugin_backup_path = self.codex_plugin_backup_path(lock.root_id())?;
                let (mut backup_record, current_backup_sha) = if plugin_backup_path.is_file() {
                    let raw = fs::read(&plugin_backup_path)?;
                    let sha = sha256_hex(&raw);
                    let parsed: BundledPluginBackupRecord =
                        serde_json::from_slice(&raw).map_err(|e| {
                            WorkbenchError::new(
                                ErrorCode::ManualReviewRequired,
                                format!("解析既有 Codex 内置插件备份记录失败: {e}"),
                            )
                        })?;
                    (parsed, Some(sha))
                } else {
                    (BundledPluginBackupRecord::default(), None)
                };

                if backup_record
                    .primary_original_sha256
                    .as_ref()
                    .is_some_and(|sha| sha != &input.original_sha)
                    || (backup_record.primary_original_sha256.is_none()
                        && input.path == target.primary_asar)
                {
                    backup_record.entries.clear();
                }
                backup_record.primary_original_sha256 = Some(input.original_sha.clone());
                for (idx, item) in plugin_plans.into_iter().enumerate() {
                    if let Some(existing) = backup_record.entries.get(&item.rel_path) {
                        if sha256_hex(existing.original_text.as_bytes()) != existing.original_sha256
                            || (existing.last_patched_sha256 != item.current_sha256
                                && existing.original_sha256 != item.current_sha256)
                        {
                            return Err(WorkbenchError::new(
                                ErrorCode::ManualReviewRequired,
                                format!("插件清单已被外部修改，已保留当前内容：{}", item.rel_path),
                            ));
                        }
                    }
                    self.path_guard.validate_allowed(&item.target_path)?;
                    let role = format!("codex_plugin_{idx}");
                    extra_expected_before.insert(role.clone(), Some(item.current_sha256.clone()));
                    extra_writes.push(StagedFileWrite {
                        role,
                        target_path: item.target_path,
                        payload: Some(item.patched_bytes.into()),
                    });
                    if let Some(existing) = backup_record.entries.get_mut(&item.rel_path) {
                        existing.last_patched_sha256 = item.patched_sha256;
                    } else {
                        backup_record.entries.insert(
                            item.rel_path,
                            BundledPluginBackupEntry {
                                original_text: item.original_text,
                                original_sha256: item.current_sha256,
                                last_patched_sha256: item.patched_sha256,
                            },
                        );
                    }
                    plugin_patched_count += 1;
                }

                let backup_bytes = serde_json::to_vec_pretty(&backup_record)?;
                extra_expected_before.insert("codex_plugin_backup".into(), current_backup_sha);
                extra_writes.push(StagedFileWrite {
                    role: "codex_plugin_backup".into(),
                    target_path: plugin_backup_path,
                    payload: Some(backup_bytes.into()),
                });
            }
        }

        let note = if plugin_patched_count > 0 {
            format!(
                "Codex 汉化（词库 {} / {}，enable_i18n={:?}，菜单替换 {} 处，内置插件 {} 处，跳过结构陷阱 {} 处）；{}",
                plan.pack_version,
                pack_source_kind,
                plan.i18n_gate.status,
                plan.menu_stats.replaced_count,
                plugin_patched_count,
                plan.menu_stats.skipped_trap_count,
                locale_detail
            )
        } else {
            format!(
                "Codex 汉化（词库 {} / {}，enable_i18n={:?}，菜单替换 {} 处，跳过结构陷阱 {} 处）；{}",
                plan.pack_version,
                pack_source_kind,
                plan.i18n_gate.status,
                plan.menu_stats.replaced_count,
                plan.menu_stats.skipped_trap_count,
                locale_detail
            )
        };

        // True idempotent zero-rewrite fast path: when ASAR already matches target patch AND
        // config.toml needs zero writes AND baseline is already verified `PatchedByCca` with intact
        // `BackupSet`, avoid rewriting large binaries while still persisting an audited no-op record.
        if plan.spec.is_empty()
            && extra_writes.is_empty()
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
                let primary_sha = classification
                    .current_file_hashes
                    .get("primary_asar")
                    .cloned();
                let header_sha = classification
                    .current_header_hashes
                    .get("primary_asar")
                    .cloned()
                    .unwrap_or_default();
                session.enter_finishing()?;
                let now = chrono::Utc::now().to_rfc3339();
                self.audit_store.try_push(AuditRecord {
                    timestamp: now.clone(),
                    app: "codex".into(),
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
                    app: "codex".into(),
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
                return Ok(CodexLocalizeResult {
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
                    i18n_gate: plan.i18n_gate,
                    menu_stats: plan.menu_stats,
                    pack_version: plan.pack_version,
                    pack_source_kind,
                    locale_status,
                    locale_detail,
                });
            }
        }

        let _shared_claim = self.claim_for_writes(&session, &extra_writes)?;

        let patch_result = execute_versioned_asar_patch_with_precommit(
            lock,
            target,
            &plan.spec,
            None,
            &extra_writes,
            Some(&extra_expected_before),
            session.adapter.bundle_sync,
            tx_id,
            &self.flavor_id,
            &note,
            sig_verifier,
            &self.audit_store,
            self.bundle_signer.as_ref(),
            &mut || session.enter_wal_commit(),
        )
        .map_err(|e| self.baseline_error(&session.phase, lock, target, e));

        let patch = patch_result?;
        session.enter_finishing()?;

        self.remember_compatibility(&session.target, choice);
        Ok(CodexLocalizeResult {
            patch,
            i18n_gate: plan.i18n_gate,
            menu_stats: plan.menu_stats,
            pack_version: plan.pack_version,
            pack_source_kind,
            locale_status,
            locale_detail,
        })
    }
    /// M2.1: Full guarded Codex Desktop restore transaction combining:
    /// - Version-bound `BackupSet` atomic restore of `app.asar` + `Codex.exe`
    /// - Field-level conflict-checked `toml_edit` undo of `config.toml` (`LocaleFieldPatch`)
    ///   preserving 100% of user-added models/providers/projects/comments and preserving any
    ///   user-edited `desktop.localeOverride` (e.g. `"ja-JP"`) on conflict.
    pub fn execute_guarded_codex_restore(
        &self,
        target: &InstallTargetFiles,
        tx_id: &str,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<CodexRestoreResult, WorkbenchError> {
        let session = self.begin_mutation(
            target,
            InstallMutation::CodexRestore,
            tx_id,
            [],
            sig_verifier,
            probe,
        )?;
        let lock = &session.locks.install;
        let target = &session.target;
        let external_codex_files = session.locks.codex_external_files.clone();

        let mut extra_writes: Vec<StagedFileWrite> = Vec::new();
        let mut extra_expected_before: BTreeMap<String, Option<String>> = BTreeMap::new();
        let mut preserved_conflict_cfg: Option<PathBuf> = None;

        let (locale_status, locale_detail) = if let Some((cfg_path, patch_path)) =
            external_codex_files
        {
            if patch_path.is_file() {
                let raw_patch = fs::read(&patch_path)?;
                let patch_sha = sha256_hex(&raw_patch);
                let existing_patch: LocaleFieldPatch =
                    serde_json::from_slice(&raw_patch).map_err(|e| {
                        WorkbenchError::new(
                            ErrorCode::ManualReviewRequired,
                            format!("解析既有 LocaleFieldPatch 失败: {e}"),
                        )
                    })?;
                let current_cfg = Self::read_utf8_with_sha_if_exists(&cfg_path)?;
                let current_text = current_cfg.as_ref().map(|(t, _)| t.as_str());
                let current_cfg_sha = current_cfg.as_ref().map(|(_, s)| s.clone());

                match plan_revert_locale_override(current_text, &existing_patch)? {
                    LocaleRevertPlan::RevertConfig {
                        new_config_bytes,
                        remove_patch_state,
                        restored_value,
                    } => {
                        extra_expected_before.insert("codex_config".into(), current_cfg_sha);
                        extra_writes.push(StagedFileWrite {
                            role: "codex_config".into(),
                            target_path: cfg_path,
                            payload: new_config_bytes.map(Into::into),
                        });
                        if remove_patch_state {
                            extra_expected_before
                                .insert("codex_locale_patch".into(), Some(patch_sha));
                            extra_writes.push(StagedFileWrite {
                                role: "codex_locale_patch".into(),
                                target_path: patch_path,
                                payload: None,
                            });
                        }
                        let detail = match restored_value {
                            Some(v) => {
                                format!("已按字段级撤销将 desktop.localeOverride 恢复为 \"{v}\"")
                            }
                            None => "已按字段级撤销移除 desktop.localeOverride（保留用户其余配置）"
                                .into(),
                        };
                        (CodexLocaleRevertStatus::Reverted, detail)
                    }
                    LocaleRevertPlan::CleanAlreadyAbsent { remove_patch_state } => {
                        if remove_patch_state {
                            extra_expected_before
                                .insert("codex_locale_patch".into(), Some(patch_sha));
                            extra_writes.push(StagedFileWrite {
                                role: "codex_locale_patch".into(),
                                target_path: patch_path,
                                payload: None,
                            });
                        }
                        (
                            CodexLocaleRevertStatus::AlreadyAbsent,
                            "config.toml 已不存在且原本不存在，已清理 LocaleFieldPatch 状态".into(),
                        )
                    }
                    LocaleRevertPlan::ConflictPreserved { reason, .. } => {
                        preserved_conflict_cfg = Some(cfg_path);
                        (CodexLocaleRevertStatus::ConflictPreserved, reason)
                    }
                }
            } else {
                (
                    CodexLocaleRevertStatus::NoPatchRecorded,
                    "未记录 LocaleFieldPatch，仅还原版本绑定二进制文件".into(),
                )
            }
        } else {
            (
                CodexLocaleRevertStatus::NoPatchRecorded,
                "未配置 config.toml 路径，仅还原版本绑定二进制文件".into(),
            )
        };

        let plugin_backup_path = self.codex_plugin_backup_path(lock.root_id())?;
        if plugin_backup_path.is_file() {
            let raw_backup = fs::read(&plugin_backup_path)?;
            let backup_sha = sha256_hex(&raw_backup);
            let backup_record: BundledPluginBackupRecord = serde_json::from_slice(&raw_backup)
                .map_err(|e| {
                    WorkbenchError::new(
                        ErrorCode::ManualReviewRequired,
                        format!("解析既有 Codex 内置插件备份记录失败: {e}"),
                    )
                })?;
            let active = load_active_backup(&lock.backups_dir())?;
            let same_build = active
                .as_ref()
                .filter(|backup| {
                    !backup.archived && backup.app == "codex" && backup.root_id == lock.root_id()
                })
                .and_then(|backup| backup.files.iter().find(|f| f.role == "primary_asar"))
                .is_some_and(|file| {
                    backup_record
                        .primary_original_sha256
                        .as_ref()
                        .is_none_or(|sha| sha == &file.original_sha256)
                });
            if let Some(payload_root) = target
                .primary_asar
                .parent()
                .and_then(Path::parent)
                .filter(|_| same_build)
            {
                for (idx, (rel_path, entry)) in backup_record.entries.iter().enumerate() {
                    if rel_path.contains("..")
                        || rel_path.starts_with('/')
                        || rel_path.contains('\\')
                    {
                        continue;
                    }
                    let file_path = payload_root.join(rel_path);
                    if !file_path.is_file()
                        || fs_guard::is_symlink_or_reparse(&file_path).unwrap_or(true)
                        || self.path_guard.validate_allowed(&file_path).is_err()
                    {
                        continue;
                    }
                    let Ok(cur_bytes) = fs::read(&file_path) else {
                        continue;
                    };
                    let cur_sha = sha256_hex(&cur_bytes);
                    if sha256_hex(entry.original_text.as_bytes()) != entry.original_sha256 {
                        return Err(WorkbenchError::new(
                            ErrorCode::IntegrityMismatch,
                            "插件原始备份摘要不一致，已中止还原。",
                        ));
                    }
                    if cur_sha == entry.last_patched_sha256 && cur_sha != entry.original_sha256 {
                        let role = format!("codex_plugin_restore_{idx}");
                        extra_expected_before.insert(role.clone(), Some(cur_sha));
                        extra_writes.push(StagedFileWrite {
                            role,
                            target_path: file_path,
                            payload: Some(entry.original_text.as_bytes().to_vec().into()),
                        });
                    }
                }
            }
            extra_expected_before.insert("codex_plugin_backup".into(), Some(backup_sha));
            extra_writes.push(StagedFileWrite {
                role: "codex_plugin_backup".into(),
                target_path: plugin_backup_path,
                payload: None,
            });
        }

        let _shared_claim = self.claim_for_writes(&session, &extra_writes)?;

        let restore_result = execute_versioned_restore_with_precommit(
            lock,
            target,
            &extra_writes,
            Some(&extra_expected_before),
            tx_id,
            &self.flavor_id,
            sig_verifier,
            &self.audit_store,
            &mut || session.enter_wal_commit(),
        )
        .map_err(|e| self.baseline_error(&session.phase, lock, target, e));

        let journal = restore_result?;
        session.enter_finishing()?;

        if locale_status == CodexLocaleRevertStatus::ConflictPreserved {
            if let Some(cfg_path) = preserved_conflict_cfg {
                self.audit_store.try_push(AuditRecord {
                    timestamp: chrono::Utc::now().to_rfc3339(),
                    app: "codex".into(),
                    action: "codex-locale-conflict-preserved".into(),
                    root_id: Some(lock.root_id().to_string()),
                    tx_id: Some(tx_id.to_string()),
                    target_path: cfg_path.display().to_string(),
                    before_sha256: None,
                    after_sha256: None,
                    backup_path: None,
                    files: vec![],
                    note: locale_detail.clone(),
                })?;
            }
        }

        self.remember_compatibility(target, crate::compatibility::Change::Reset);
        Ok(CodexRestoreResult {
            journal,
            locale_status,
            locale_detail,
        })
    }
    /// Explicitly clear a preserved `LocaleFieldPatch` conflict after user acknowledgement,
    /// executed through the durable WAL file transaction so crashes between file deletion and
    /// audit persistence can never lose the audit trail.
    pub fn resolve_codex_locale_conflict(
        &self,
        install_root: &Path,
        resolution_note: &str,
    ) -> Result<AuditRecord, WorkbenchError> {
        let tx_id = tx_engine::next_tx_id("resolve-locale");
        self.resolve_codex_locale_conflict_with_crash_point(
            install_root,
            resolution_note,
            &tx_id,
            CrashPoint::None,
        )
    }

    pub fn resolve_codex_locale_conflict_with_crash_point(
        &self,
        install_root: &Path,
        resolution_note: &str,
        tx_id: &str,
        crash_point: CrashPoint,
    ) -> Result<AuditRecord, WorkbenchError> {
        let app = self.path_guard.writable_app(install_root)?;
        if app != "codex" {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "此安装目录不属于 Codex，无法清理 Codex 语言配置冲突状态。",
            ));
        }
        let session = self.lock_mutation_root(
            &app,
            install_root,
            tx_id,
            "codex-locale-conflict-resolve",
            "resolve-codex-locale-conflict",
        )?;
        let locks = &session.locks;
        let lock = &locks.install;
        let Some((cfg_path, patch_path)) = locks.codex_external_files.clone() else {
            return Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                "未配置 Codex config.toml 路径。",
            ));
        };
        let inspection =
            self.reconcile_before_install_write(locks, "codex-install-wal-finalize", None)?;
        let _ = self.reconcile_all_pending_publishes_under_lock(lock, "codex")?;
        if !patch_path.is_file() {
            // If an earlier conflict-resolution tx crashed after COMMITTED before audit/cleanup,
            // `reread_and_finalize_under_lock` above has just replayed the exact audit record;
            // return it idempotently so retry succeeds cleanly.
            for finalized_id in inspection.finalized_terminal_tx_ids.iter().rev() {
                if let Ok(jrn) = load_journal_under_lock(lock, finalized_id) {
                    if jrn.action == "codex-locale-conflict-resolved"
                        && jrn.state == TxState::Committed
                    {
                        session.enter_finishing()?;
                        return Ok(AuditRecord {
                            timestamp: jrn.updated_at,
                            app: "codex".into(),
                            action: jrn.action,
                            root_id: Some(jrn.root_id),
                            tx_id: Some(jrn.tx_id),
                            target_path: cfg_path.display().to_string(),
                            before_sha256: jrn
                                .files
                                .first()
                                .and_then(|f| f.expected_before_sha256.clone()),
                            after_sha256: None,
                            backup_path: Some(patch_path.display().to_string()),
                            files: jrn
                                .files
                                .iter()
                                .map(|f| AuditFileRecord {
                                    target_path: f.target_path.clone(),
                                    before_sha256: f.expected_before_sha256.clone(),
                                    after_sha256: None,
                                })
                                .collect(),
                            note: jrn.note,
                        });
                    }
                }
            }
            return Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                "当前不存在待解决的 Codex LocaleFieldPatch 记录。",
            ));
        }

        let note = if resolution_note.trim().is_empty() {
            "用户已显式确认解决 config.toml 语言配置冲突并清理首次基线记录".to_string()
        } else {
            resolution_note.to_string()
        };
        let writes = [StagedFileWrite {
            role: "codex_locale_patch".into(),
            target_path: patch_path.clone(),
            payload: None,
        }];
        let _shared_claim = self.claim_for_writes(&session, &writes)?;
        let tx_res = tx_engine::fault_injection::with(crash_point, || {
            tx_engine::TxRequest::new(
                tx_id,
                "codex",
                "codex-locale-conflict-resolved",
                &self.flavor_id,
                &writes,
            )
            .note(&note)
            .before_commit(&mut || session.enter_wal_commit())
            .execute(lock, &self.audit_store)
        })
        .map_err(WorkbenchError::from);
        let (journal, _) = tx_res?;
        session.enter_finishing()?;

        Ok(AuditRecord {
            timestamp: journal.updated_at,
            app: "codex".into(),
            action: "codex-locale-conflict-resolved".into(),
            root_id: Some(journal.root_id),
            tx_id: Some(journal.tx_id),
            target_path: cfg_path.display().to_string(),
            before_sha256: journal
                .files
                .first()
                .and_then(|f| f.expected_before_sha256.clone()),
            after_sha256: None,
            backup_path: Some(patch_path.display().to_string()),
            files: journal
                .files
                .iter()
                .map(|f| AuditFileRecord {
                    target_path: f.target_path.clone(),
                    before_sha256: f.expected_before_sha256.clone(),
                    after_sha256: None,
                })
                .collect(),
            note,
        })
    }
}
