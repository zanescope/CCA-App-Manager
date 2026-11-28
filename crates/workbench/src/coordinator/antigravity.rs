//! M2.3: Guarded Antigravity Desktop pure-ASAR localization, restore, and
//! allowlisted multi-level Electron cache cleanup.
//!
//! Enforces:
//! - Pure-ASAR invariant (`exe_path = None`, `secondary_asar = None` — main binary untouched)
//! - Full M1 safety pipeline (`PathGuard` -> `OperationPhaseGuard` -> `TargetLock`
//!   -> lock-inner re-read -> `ProcessGuard` -> verified `i18n-pack` -> WAL commit & audit)
//! - Post-commit allowlisted cache cleanup (`Cache`, `Code Cache`, `GPUCache`,
//!   `Partitions/hub-browser-*/*`) strictly gated by `PathGuard` and refusing symlinks/reparse points.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use adapter_antigravity::{
    default_antigravity_userdata_roots, discover_cache_dirs,
    plan_antigravity_asar_file_with_record, BrandTitleMode, RecordedAsarPatch,
    ALLOWED_CACHE_DIR_NAMES,
};

use super::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityLocalizeOptions {
    pub locale: PackLocale,
    pub brand_title_mode: BrandTitleMode,
    pub override_pack_dir: Option<PathBuf>,
    pub clear_caches: bool,
    /// Optional explicit Electron user-data roots for cache cleanup (primarily for isolated tests;
    /// defaults to `default_antigravity_userdata_roots()` when `None`).
    #[serde(default)]
    pub cache_data_roots: Option<Vec<PathBuf>>,
}

impl Default for AntigravityLocalizeOptions {
    fn default() -> Self {
        Self {
            locale: PackLocale::ZhCn,
            brand_title_mode: BrandTitleMode::English,
            override_pack_dir: None,
            clear_caches: true,
            cache_data_roots: None,
        }
    }
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityLocalizeResult {
    pub patch: VersionedPatchResult,
    pub preload_entry_path: String,
    pub brand_title_mode: BrandTitleMode,
    pub entry_count: usize,
    pub skip_selector_count: usize,
    pub cleared_cache_dirs: Vec<String>,
    pub skipped_cache_dirs: Vec<String>,
    pub pack_version: String,
    pub pack_source_kind: String,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityRestoreResult {
    pub journal: TxJournal,
    pub cleared_cache_dirs: Vec<String>,
    pub skipped_cache_dirs: Vec<String>,
}

fn is_symlink_or_reparse(path: &Path) -> std::io::Result<bool> {
    let meta = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        Ok(meta.file_attributes() & 0x400 != 0)
    }
    #[cfg(not(windows))]
    {
        Ok(meta.file_type().is_symlink())
    }
}

/// Read-only `SignatureVerifier` decorator for Antigravity Desktop:
/// preserves the pure-ASAR zero-binary-mutation invariant (`InstallTargetFiles.exe_path = None`
/// so `electron-state` NEVER touches `Antigravity.exe`), while still supplying the read-only
/// `Antigravity.exe` path to the underlying `SignatureVerifier` on Windows for Authenticode
/// official baseline & upgrade provenance verification.
pub(super) struct ReadOnlyExeFallbackVerifier<'a> {
    inner: &'a dyn SignatureVerifier,
    read_only_exe: Option<PathBuf>,
}

impl<'a> ReadOnlyExeFallbackVerifier<'a> {
    pub(super) fn for_target(
        target: &InstallTargetFiles,
        inner: &'a dyn SignatureVerifier,
    ) -> Self {
        let read_only_exe = if target.app == "antigravity" && target.exe_path.is_none() {
            discover_antigravity_read_only_exe(target)
        } else {
            None
        };
        Self {
            inner,
            read_only_exe,
        }
    }
}

impl SignatureVerifier for ReadOnlyExeFallbackVerifier<'_> {
    fn verify_installation(
        &self,
        install_root: &Path,
        exe_path: Option<&Path>,
    ) -> electron_state::CodeSignatureStatus {
        self.inner
            .verify_installation(install_root, exe_path.or(self.read_only_exe.as_deref()))
    }

    fn verify_store_package_provenance(
        &self,
        package_root: &Path,
        expected_package_name: &str,
    ) -> electron_state::CodeSignatureStatus {
        self.inner
            .verify_store_package_provenance(package_root, expected_package_name)
    }

    fn discover_store_package_roots(&self, expected_package_name: &str) -> Vec<PathBuf> {
        self.inner
            .discover_store_package_roots(expected_package_name)
    }
}

fn discover_antigravity_read_only_exe(target: &InstallTargetFiles) -> Option<PathBuf> {
    let canonical_root = fs::canonicalize(&target.install_root).ok()?;
    let mut candidates = Vec::new();
    if let Some(ref explicit) = target.exe_path {
        candidates.push(explicit.clone());
    }
    candidates.push(target.install_root.join("Antigravity.exe"));
    if let Some(app_parent) = target.primary_asar.parent().and_then(Path::parent) {
        candidates.push(app_parent.join("Antigravity.exe"));
    }
    for cand in candidates {
        if !cand.is_file() || is_symlink_or_reparse(&cand).unwrap_or(true) {
            continue;
        }
        if let Ok(canon) = fs::canonicalize(&cand) {
            if canon.starts_with(&canonical_root) {
                return Some(canon);
            }
        }
    }
    None
}

/// Recursively remove a cache directory tree while strictly refusing to traverse or delete
/// through any symlink or Windows reparse point inside it.
fn remove_dir_tree_no_links(dir: &Path) -> Result<(), WorkbenchError> {
    if is_symlink_or_reparse(dir)? {
        return Err(WorkbenchError::new(
            ErrorCode::UnsafePath,
            format!("拒绝清理符号链接或重解析点目录: {}", dir.display()),
        ));
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if is_symlink_or_reparse(&path)? {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                format!(
                    "缓存目录内发现符号链接/重解析点，已拒绝清理: {}",
                    path.display()
                ),
            ));
        }
        let meta = fs::symlink_metadata(&path)?;
        if meta.is_dir() {
            remove_dir_tree_no_links(&path)?;
        } else {
            tx_engine::retry_transient_fs(|| fs::remove_file(&path))?;
        }
    }
    tx_engine::retry_transient_fs(|| fs::remove_dir(dir)).map_err(WorkbenchError::from)
}

impl OperationCoordinator {
    fn clean_antigravity_caches_guarded(&self, roots: &[PathBuf]) -> (Vec<String>, Vec<String>) {
        let mut cleared = Vec::new();
        let mut skipped = Vec::new();

        for root in roots {
            if !root.exists() {
                continue;
            }
            if is_symlink_or_reparse(root).unwrap_or(true) {
                skipped.push(format!(
                    "{}（用户数据根目录为符号链接/重解析点）",
                    root.display()
                ));
                continue;
            }
            if self.path_guard.validate_allowed(root).is_err() {
                skipped.push(format!("{}（不在 PathGuard 授权白名单内）", root.display()));
                continue;
            }

            let candidates = discover_cache_dirs(std::slice::from_ref(root));
            for dir in candidates {
                let leaf_ok = dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| ALLOWED_CACHE_DIR_NAMES.contains(&name));
                if !leaf_ok {
                    skipped.push(format!(
                        "{}（不在允许清理的缓存目录名白名单内）",
                        dir.display()
                    ));
                    continue;
                }
                if self.path_guard.validate_allowed(&dir).is_err() {
                    skipped.push(format!("{}（未通过 PathGuard 授权校验）", dir.display()));
                    continue;
                }
                match remove_dir_tree_no_links(&dir) {
                    Ok(()) => cleared.push(dir.display().to_string()),
                    Err(reason) => skipped.push(format!("{}（{reason}）", dir.display())),
                }
            }
        }
        (cleared, skipped)
    }

    /// M2.3: Full guarded Antigravity Desktop pure-ASAR localization transaction.
    /// NEVER modifies main binary (`exe_path = None`), preserves `unpacked` files & symlinks,
    /// and runs post-commit allowlisted Electron cache cleanup.
    #[allow(clippy::too_many_arguments)]
    pub fn execute_guarded_antigravity_localize(
        &self,
        target: &InstallTargetFiles,
        options: &AntigravityLocalizeOptions,
        tx_id: &str,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<AntigravityLocalizeResult, WorkbenchError> {
        if target.app != "antigravity" {
            return Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                "execute_guarded_antigravity_localize 仅适用于 Antigravity 安装目标。",
            ));
        }
        // Enforce pure-ASAR invariant: never mutate Antigravity's main binary.
        let pure_target = InstallTargetFiles {
            app: target.app.clone(),
            install_root: target.install_root.clone(),
            primary_asar: target.primary_asar.clone(),
            secondary_asar: None,
            exe_path: None,
            explicit_app_version: target.explicit_app_version.clone(),
        };
        self.validate_target_paths(&pure_target)?;
        self.ensure_writable_installation(&pure_target)?;
        if let Some(dir) = &options.override_pack_dir {
            let _ = self.path_guard.validate_allowed(dir)?;
        }

        let phase_guard =
            self.operation_tracker
                .enter("antigravity-localize", tx_id, OperationPhase::Preparing);
        phase_guard.checkpoint()?;
        let locks = self.acquire_install_and_shared_locks(
            "antigravity",
            &pure_target.install_root,
            tx_id,
            "localize",
        )?;
        let lock = &locks.install;
        tx_engine::require_new_tx_id(lock, tx_id)?;

        let inspection =
            self.finalize_terminal_journals_under_lock(lock, "antigravity-install-wal-finalize")?;
        if let Some(blocking) = inspection.unresolved_journals.first() {
            return Err(WorkbenchError::new(
                ErrorCode::ManualReviewRequired,
                format!(
                    "存在未解决事务 {}（{:?}），已阻止 Antigravity 汉化；请先执行受控恢复。",
                    blocking.tx_id, blocking.state
                ),
            ));
        }

        let proc_report = check_app_processes_with_probe("antigravity", probe);
        if proc_report.blocking {
            return Err(WorkbenchError::new(
                ErrorCode::ProcessRunning,
                proc_report.guidance,
            ));
        }

        let (pack, pack_source_kind) = resolve_pack(
            options.override_pack_dir.as_deref(),
            TargetApp::Antigravity,
            options.locale,
        )?;

        phase_guard.checkpoint()?;
        let scratch = electron_state::PatchScratch::planning(lock)?;
        // A second localization sees a different digest. Bind it to the exact output of
        // this installation's previous committed operation before reusing its original anchor.
        let active = if pack.preload_anchors.is_empty() {
            None
        } else {
            load_active_backup(&lock.backups_dir())?
        };
        let record = active
            .as_ref()
            .filter(|b| b.root_id == lock.root_id() && b.app == pure_target.app && !b.archived)
            .and_then(|b| {
                Some(RecordedAsarPatch {
                    client_version: &b.app_version,
                    patched_sha256: b.last_patched_files.get("primary_asar")?,
                    original_sha256: &b
                        .files
                        .iter()
                        .find(|f| f.role == "primary_asar")?
                        .original_sha256,
                })
            });
        let plan = plan_antigravity_asar_file_with_record(
            &pure_target.primary_asar,
            &pack,
            options.brand_title_mode,
            &asar_core::spooled_replacements(scratch.path()),
            record,
        )?;

        let cache_roots = options
            .cache_data_roots
            .clone()
            .unwrap_or_else(default_antigravity_userdata_roots);

        let note = format!(
            "Antigravity 纯 ASAR 汉化（词库 {} / {}，入口 {}，词条 {}，内容区隔离选择器 {}，品牌标题模式 {:?}）",
            plan.pack_version,
            pack_source_kind,
            plan.preload_entry_path,
            plan.entry_count,
            plan.skip_selector_count,
            plan.brand_title_mode,
        );

        let sig_verifier_owned = ReadOnlyExeFallbackVerifier::for_target(target, sig_verifier);
        let sig_verifier: &dyn SignatureVerifier = &sig_verifier_owned;

        // True zero-rewrite idempotent fast path when preload sentinel block already matches!
        if plan.already_up_to_date && tx_engine::fault_injection::current() == CrashPoint::None {
            let backups_dir = lock.backups_dir();
            let classification =
                classify_install_baseline(&pure_target, &backups_dir, sig_verifier)
                    .map_err(|e| self.baseline_error(&phase_guard, lock, &pure_target, e))?;
            if classification.state == InstallBaselineState::PatchedByCca {
                let active_backup = classification.active_backup.as_ref().ok_or_else(|| {
                    WorkbenchError::new(
                        ErrorCode::ManualReviewRequired,
                        "已汉化状态缺少活动 BackupSet",
                    )
                })?;
                electron_state::baseline::verify_backup_contents(&backups_dir, active_backup)
                    .map_err(|e| self.baseline_error(&phase_guard, lock, &pure_target, e))?;
                // Re-verify macOS `.app` Info.plist and pure-ASAR Electron Framework constraints
                // even on the idempotent path (e.g. if an app repair swapped back an Electron
                // Framework binary with an active 66-byte digest slot) BEFORE reporting success
                // or deleting caches!
                electron_state::verify_macos_bundle_sync_compatible(
                    &pure_target,
                    &classification.current_header_hashes,
                    macos_bundle_sync_mode_for("antigravity"),
                )
                .map_err(|e| self.baseline_error(&phase_guard, lock, &pure_target, e))?;
                let (cleared_cache_dirs, skipped_cache_dirs) = if options.clear_caches {
                    self.clean_antigravity_caches_guarded(&cache_roots)
                } else {
                    (vec![], vec![])
                };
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
                    app: "antigravity".into(),
                    action: "localize".into(),
                    root_id: Some(lock.root_id().to_string()),
                    tx_id: Some(tx_id.to_string()),
                    target_path: pure_target.primary_asar.display().to_string(),
                    before_sha256: primary_sha.clone(),
                    after_sha256: primary_sha,
                    backup_path: None,
                    files: vec![],
                    note: format!(
                        "幂等复核通过（零字节重写，清理缓存 {} 处）；{note}",
                        cleared_cache_dirs.len()
                    ),
                })?;
                let noop_journal = TxJournal {
                    schema_version: tx_engine::TX_JOURNAL_VERSION,
                    tx_id: tx_id.to_string(),
                    root_id: lock.root_id().to_string(),
                    app: "antigravity".into(),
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
                return Ok(AntigravityLocalizeResult {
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
                    preload_entry_path: plan.preload_entry_path,
                    brand_title_mode: plan.brand_title_mode,
                    entry_count: plan.entry_count,
                    skip_selector_count: plan.skip_selector_count,
                    cleared_cache_dirs,
                    skipped_cache_dirs,
                    pack_version: plan.pack_version,
                    pack_source_kind,
                });
            }
        }

        phase_guard.transition(OperationPhase::Committing)?;
        let patch = execute_versioned_asar_patch_with_bundle_sync(
            lock,
            &pure_target,
            &plan.spec,
            None,
            &[],
            None,
            macos_bundle_sync_mode_for("antigravity"),
            tx_id,
            &self.flavor_id,
            &note,
            sig_verifier,
            &self.audit_store,
        )
        .map_err(|e| self.baseline_error(&phase_guard, lock, &pure_target, e))?;

        phase_guard.transition(OperationPhase::Finishing)?;
        let (cleared_cache_dirs, skipped_cache_dirs) = if options.clear_caches {
            self.clean_antigravity_caches_guarded(&cache_roots)
        } else {
            (vec![], vec![])
        };

        Ok(AntigravityLocalizeResult {
            patch,
            preload_entry_path: plan.preload_entry_path,
            brand_title_mode: plan.brand_title_mode,
            entry_count: plan.entry_count,
            skip_selector_count: plan.skip_selector_count,
            cleared_cache_dirs,
            skipped_cache_dirs,
            pack_version: plan.pack_version,
            pack_source_kind,
        })
    }

    /// M2.3: Guarded Antigravity Desktop pure-ASAR restore transaction plus optional post-restore
    /// Electron bytecode cache cleanup so stale cached UI bundles are flushed cleanly.
    #[allow(clippy::too_many_arguments)]
    pub fn execute_guarded_antigravity_restore(
        &self,
        target: &InstallTargetFiles,
        tx_id: &str,
        clear_caches: bool,
        cache_data_roots: Option<Vec<PathBuf>>,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<AntigravityRestoreResult, WorkbenchError> {
        if target.app != "antigravity" {
            return Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                "execute_guarded_antigravity_restore 仅适用于 Antigravity 安装目标。",
            ));
        }
        let pure_target = InstallTargetFiles {
            app: target.app.clone(),
            install_root: target.install_root.clone(),
            primary_asar: target.primary_asar.clone(),
            secondary_asar: None,
            exe_path: None,
            explicit_app_version: target.explicit_app_version.clone(),
        };
        let sig_verifier_owned = ReadOnlyExeFallbackVerifier::for_target(target, sig_verifier);
        let journal =
            self.execute_guarded_restore(&pure_target, &[], tx_id, &sig_verifier_owned, probe)?;
        let (cleared_cache_dirs, skipped_cache_dirs) = if clear_caches {
            let roots = cache_data_roots.unwrap_or_else(default_antigravity_userdata_roots);
            self.clean_antigravity_caches_guarded(&roots)
        } else {
            (vec![], vec![])
        };
        Ok(AntigravityRestoreResult {
            journal,
            cleared_cache_dirs,
            skipped_cache_dirs,
        })
    }
}
