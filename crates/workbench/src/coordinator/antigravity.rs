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
    default_antigravity_userdata_roots, discover_cache_dirs, plan_antigravity_asar_file,
    BrandTitleMode, ALLOWED_CACHE_DIR_NAMES,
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

use fs_guard::is_symlink_or_reparse;

/// Read-only `SignatureVerifier` decorator for Antigravity Desktop:
/// preserves the pure-ASAR zero-binary-mutation invariant (`InstallTargetFiles.exe_path = None`
/// so `electron-state` NEVER touches `Antigravity.exe`), while still supplying the read-only
/// `Antigravity.exe` path to the underlying `SignatureVerifier` on Windows for Authenticode
/// official baseline & upgrade provenance verification.
pub(super) struct ReadOnlyExeFallbackVerifier<'a> {
    inner: &'a dyn SignatureVerifier,
    read_only_exe: Option<PathBuf>,
    host_required: bool,
}

impl<'a> ReadOnlyExeFallbackVerifier<'a> {
    pub(super) fn for_target(
        target: &InstallTargetFiles,
        inner: &'a dyn SignatureVerifier,
    ) -> Self {
        let read_only_exe = if target.app == "antigravity" {
            discover_antigravity_read_only_exe(target)
        } else {
            None
        };
        Self {
            inner,
            read_only_exe,
            host_required: target.app == "antigravity" && inner.requires_executable(),
        }
    }
}

impl SignatureVerifier for ReadOnlyExeFallbackVerifier<'_> {
    fn requires_executable(&self) -> bool {
        self.inner.requires_executable()
    }

    fn verify_installation(
        &self,
        install_root: &Path,
        exe_path: Option<&Path>,
    ) -> electron_state::CodeSignatureStatus {
        let host = exe_path.or(self.read_only_exe.as_deref());
        if self.host_required
            && host
                .is_none_or(|path| !path.is_file() || is_symlink_or_reparse(path).unwrap_or(true))
        {
            return electron_state::CodeSignatureStatus::VerificationUnavailable {
                reason: "未能读取 Antigravity 主程序".into(),
            };
        }
        self.inner.verify_installation(install_root, host)
    }

    fn verify_store_package_provenance(
        &self,
        package_root: &Path,
        expected_package_name: &str,
    ) -> electron_state::CodeSignatureStatus {
        self.inner
            .verify_store_package_provenance(package_root, expected_package_name)
    }

    fn verify_extracted_msix_provenance(
        &self,
        package_root: &Path,
        expected_package_name: &str,
    ) -> electron_state::CodeSignatureStatus {
        self.inner
            .verify_extracted_msix_provenance(package_root, expected_package_name)
    }

    fn discover_store_package_roots(&self, expected_package_name: &str) -> Vec<PathBuf> {
        self.inner
            .discover_store_package_roots(expected_package_name)
    }

    fn verify_unpacked_pe_authenticode(&self, pe_path: &Path) -> bool {
        self.inner.verify_unpacked_pe_authenticode(pe_path)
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

impl OperationCoordinator {
    pub(super) fn clean_antigravity_caches_guarded(
        &self,
        roots: &[PathBuf],
    ) -> (Vec<String>, Vec<String>) {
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
                match tx_engine::remove_tree_no_links(&dir) {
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
        // Enforce pure-ASAR invariant: never mutate Antigravity's main binary.
        let pure_target = Self::archive_target(target);
        let session = self.begin_mutation(
            &pure_target,
            InstallMutation::Localize(TargetApp::Antigravity),
            tx_id,
            options.override_pack_dir.as_deref(),
            sig_verifier,
            probe,
        )?;
        let lock = &session.locks.install;

        let (pack, pack_source_kind) = self.requested_language_pack(
            options.override_pack_dir.as_deref(),
            session.adapter.kind,
            options.locale,
        )?;
        session.phase.checkpoint()?;
        let scratch = electron_state::PatchScratch::planning(lock)?;
        let sig_verifier_owned = ReadOnlyExeFallbackVerifier::for_target(target, sig_verifier);
        let sig_verifier: &dyn SignatureVerifier = &sig_verifier_owned;
        let driver = ClientDriver::open(self, &session, sig_verifier)?;
        let sink = asar_core::spooled_replacements(scratch.path());
        let input = &driver.primary;
        let mut plan = plan_antigravity_asar_file(
            &input.path,
            &pack,
            options.brand_title_mode,
            &asar_core::spooled_replacements(scratch.path()),
        )?;
        let layers = driver.layers(std::mem::take(&mut plan.spec), None)?;
        let (archives, _) = driver.keep_plugin(layers, &sink)?;
        let choice = self.language_choice(
            &pack,
            options.brand_title_mode,
            false,
            options.override_pack_dir.as_deref(),
            &pack_source_kind,
        )?;

        plan.already_up_to_date = archives.unchanged();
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
        let mut cache_result = None;
        let clear = || {
            if options.clear_caches {
                self.clean_antigravity_caches_guarded(&cache_roots)
            } else {
                (vec![], vec![])
            }
        };
        let existing =
            if archives.unchanged() && tx_engine::fault_injection::current() == CrashPoint::None {
                self.verified_noop(&session, sig_verifier, "localize", &note, || {
                    let result = clear();
                    let count = result.0.len();
                    cache_result = Some(result);
                    format!("幂等复核通过（零字节重写，清理缓存 {count} 处）；{note}")
                })?
            } else {
                None
            };
        let patch = if let Some(patch) = existing {
            patch
        } else {
            let patch =
                self.commit_archives(&session, &archives, &[], None, sig_verifier, &note)?;
            session.enter_finishing()?;
            patch
        };
        let (cleared_cache_dirs, skipped_cache_dirs) = cache_result.unwrap_or_else(clear);
        self.remember_compatibility(&session.target, choice);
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
        self.execute_antigravity_restore_with_gateway(
            target,
            tx_id,
            if clear_caches {
                cache_data_roots
            } else {
                Some(Vec::new())
            },
            sig_verifier,
            probe,
            None,
        )
    }

    /// Both full-restore IPC entry points use the same protected gateway
    /// handoff. None selects the standard cache roots, an empty list skips GC.
    pub fn execute_antigravity_restore_with_gateway(
        &self,
        target: &InstallTargetFiles,
        tx_id: &str,
        cache_data_roots: Option<Vec<PathBuf>>,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
        gateway: Option<(&crate::EndpointPolicy, &dyn crate::CredentialVault)>,
    ) -> Result<AntigravityRestoreResult, WorkbenchError> {
        if target.app != "antigravity" {
            return Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                "execute_guarded_antigravity_restore 仅适用于 Antigravity 安装目标。",
            ));
        }
        let pure_target = Self::archive_target(target);
        let sig_verifier_owned = ReadOnlyExeFallbackVerifier::for_target(target, sig_verifier);
        let session = self.begin_mutation(
            &pure_target,
            InstallMutation::Restore,
            tx_id,
            [],
            &sig_verifier_owned,
            probe,
        )?;
        let lock = &session.locks.install;
        let gateway =
            gateway.filter(|(_, vault)| self.antigravity_route_mirror && vault.is_system_vault());
        let _selection = gateway
            .map(|_| self.hold_selection("antigravity"))
            .transpose()?;
        let handoff = if let Some((policy, vault)) = gateway {
            use adapter_antigravity::portal_patch::{
                inspect_antigravity_portal_in_archive, PORTAL_MAIN_MODULE_ENTRY,
            };
            let live = asar_core::open_header(&session.target.primary_asar)?;
            if live.entry(PORTAL_MAIN_MODULE_ENTRY).is_some()
                && inspect_antigravity_portal_in_archive(&live)?.0
            {
                self.require_active_root("antigravity", &session.target.install_root)?;
                Some(self.prepare_native_gateway_restore(lock, policy, vault)?)
            } else {
                None
            }
        } else {
            None
        };
        if handoff.is_none() {
            self.finish_native_gateway_restore(lock, &session.target, gateway, None)?;
        }
        let journal = self.restore_in_session(&session, handoff.as_slice(), &sig_verifier_owned)?;
        if handoff.is_some() {
            self.finish_native_gateway_restore(
                lock,
                &session.target,
                gateway,
                Some(&journal.tx_id),
            )
            .map_err(|error| error.context("原版已还原，Antigravity 网关配置移交未完成"))?;
        }
        let roots = cache_data_roots.unwrap_or_else(default_antigravity_userdata_roots);
        let (cleared_cache_dirs, skipped_cache_dirs) =
            self.clean_antigravity_caches_guarded(&roots);
        Ok(AntigravityRestoreResult {
            journal,
            cleared_cache_dirs,
            skipped_cache_dirs,
        })
    }
}
