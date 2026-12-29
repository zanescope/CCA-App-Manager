//! Full-lifecycle application installation, update-to-localization handoff, and
//! tiered L1-L4 safe uninstallation orchestration built on `crates/engines/installer`.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::path::{Path, PathBuf};

use installer::{
    build_uninstall_plan, get_managed_install, import_local_package_controlled,
    list_managed_installs, path_contains_or_equals,
    uninstall::execute_uninstall_plan_with_shared_hook, upsert_managed_install,
    verify_managed_install_binding, CatalogAppKind, DirPublishFault, DirPublishOutcome,
    InstallerError, InstallerKind, ManagedInstallRecord, ManifestProvenance,
    UninstallExecutionReport, UninstallFault, UninstallPlan, UninstallSelection, UninstallTier,
};

use super::*;
use crate::deep_clean::roots::{profile_roots, HostDirs};

mod native_recovery;
#[cfg(test)]
mod signature_tests;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexArchiveInstallOptions {
    #[serde(default)]
    pub install_id: Option<String>,
    /// Optional selected application release or four-part MSIX package version.
    #[serde(default)]
    pub app_version: Option<String>,
    /// Optional expected SHA-256 of the local `.zip` package.
    #[serde(default)]
    pub expected_sha256: Option<String>,
    /// Automatically re-apply localization after a fresh install or version upgrade.
    #[serde(default = "default_true")]
    pub auto_relocalize: bool,
    /// The user did not opt out. Preserve the saved language for a later retry.
    #[serde(default)]
    pub defer_relocalize: bool,
    /// Explicit confirmation to accept an unverified signature upgrade as a new local initial baseline.
    #[serde(default)]
    pub accept_unverified_upgrade: bool,
    #[serde(default)]
    pub locale_options: CodexLocalizeOptions,
}

fn default_true() -> bool {
    true
}

impl Default for CodexArchiveInstallOptions {
    fn default() -> Self {
        Self {
            install_id: None,
            app_version: None,
            expected_sha256: None,
            auto_relocalize: true,
            defer_relocalize: false,
            accept_unverified_upgrade: false,
            locale_options: CodexLocalizeOptions::default(),
        }
    }
}

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum RelocalizeHandoffStatus {
    NotRequested,
    Applied,
    AwaitingBaselineConfirmation,
    SkippedIncompatibleClient,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexArchiveInstallResult {
    pub publish: DirPublishOutcome,
    pub install_root: String,
    pub asar_path: String,
    pub exe_path: String,
    pub detected_version: String,
    pub baseline_state_after_publish: InstallBaselineState,
    pub relocalize_status: RelocalizeHandoffStatus,
    pub relocalize_detail: String,
    pub localize_result: Option<CodexLocalizeResult>,
}

/// Default managed installation directory for an app (`<LocalAppData>/CCA-App-Manager/Apps/<app_id>`),
/// kept strictly separate from L4 user configuration & chat directories (such as `~/.codex`).
pub fn default_managed_app_dir(app_id: &str) -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| {
        b.data_local_dir()
            .join("CCA-App-Manager")
            .join("Apps")
            .join(app_id)
    })
}

fn normalized_cmp_key(path: &Path) -> String {
    let raw = tx_engine::checked_path(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .replace('\\', "/");
    #[cfg(windows)]
    {
        raw.trim_end_matches('/').to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        raw.trim_end_matches('/').to_string()
    }
}

/// Both Store clones may live beneath their own profile. A stale installation
/// record must never turn a session or configuration subtree into an app body.
fn allowed_profile_child(
    record: &ManagedInstallRecord,
    item: &installer::UninstallPlanItem,
    profile: &Path,
    codex_home: Option<&Path>,
) -> bool {
    let profile_key = normalized_cmp_key(profile);
    let is_codex_home = record.app_id == "codex"
        && codex_home.is_some_and(|home| normalized_cmp_key(home) == profile_key);
    if item.tier == UninstallTier::L3CachesAndTemps {
        return is_codex_home
            && normalized_cmp_key(&profile.join("Cache")) == normalized_cmp_key(&item.path);
    }
    if record.install_method != InstallerKind::PortableZip || item.path != record.install_root {
        return false;
    }
    let app = match record.app_id.as_str() {
        "codex" if is_codex_home || profile_key.ends_with("/.codex") => TargetApp::Codex,
        "claude" if profile_key.ends_with("/.claude") => TargetApp::Claude,
        _ => return false,
    };
    crate::deep_clean::portable_child(app, profile, &item.path)
}

pub(super) struct PublishRecoveryOutcome {
    pub(super) recovered_any: bool,
    pub(super) refreshed_target: Option<InstallTargetFiles>,
}

impl OperationCoordinator {
    /// Unified lock-inner recovery for BOTH M2.1 (`portable-staging.json`) and M2.2-L
    /// (`dir-publish.json`) interrupted directory publishes.
    ///
    /// Called by EVERY lock-holding Codex entry point (localize, restore, backup, conflict
    /// cleanup, etc.) so a user restarting into normal desktop operations after a publish crash
    /// finalizes the interrupted publish cleanly — even if the original `.zip` was deleted or
    /// `dest` was temporarily moved aside during an upgrade — instead of mutating the directory
    /// before `dir-publish.json` finishes!
    fn validate_published_codex_dir(
        &self,
        dest_root: &Path,
        sig_verifier: &dyn SignatureVerifier,
    ) -> Result<adapter_codex::ValidatedCodexSource, WorkbenchError> {
        let (_, state_dir) = self.shared_state.install_dir_for(dest_root)?;
        let backups_dir = self.shared_state.backups_dir_for(&state_dir);
        let trusted_bm = match electron_state::load_verified_store_blockmap_for_backups_dir(
            dest_root,
            &backups_dir,
            sig_verifier,
        ) {
            Ok(blockmap) => blockmap,
            Err(error @ electron_state::InstallStateError::SignatureUnavailable(_)) => {
                // A copied manifest does not by itself make the Store exception
                // necessary. Check the ordinary ASAR and launcher without it.
                if resolve_codex_payload_root(dest_root).is_ok_and(|root| {
                    electron_state::baseline::needs_store_blockmap(
                        &root.join("resources/app.asar"),
                        sig_verifier,
                    )
                }) {
                    return Err(error.into());
                }
                None
            }
            Err(error) => return Err(error.into()),
        };
        let trusted_bm_ref = trusted_bm
            .as_ref()
            .map(|(bm_root, bm_xml)| (bm_root.as_path(), bm_xml.as_str()));
        validate_codex_portable_source_with_trusted_blockmap(dest_root, trusted_bm_ref)
            .map_err(WorkbenchError::from)
    }

    // Old directory recovery tolerates layouts it cannot re-register. Never
    // select an earlier target while the replacement still needs a verdict.
    fn recovered_codex_dir(
        &self,
        root: &Path,
        verifier: &dyn SignatureVerifier,
    ) -> Result<Option<adapter_codex::ValidatedCodexSource>, WorkbenchError> {
        match self.validate_published_codex_dir(root, verifier) {
            Ok(source) => Ok(Some(source)),
            Err(error) if error.signature_pending => Err(error),
            Err(_) => Ok(None),
        }
    }

    pub(super) fn reconcile_all_pending_publishes_under_lock(
        &self,
        lock: &TargetLockGuard,
        app: &str,
    ) -> Result<PublishRecoveryOutcome, WorkbenchError> {
        let has_pending_marker = (app == "codex"
            && lock
                .install_state_dir()
                .join("portable-staging.json")
                .is_file())
            || lock.install_state_dir().join("dir-publish.json").is_file();
        let _recovery_phase_guard = has_pending_marker
            .then(|| {
                self.operation_tracker.try_enter(
                    format!("{app}-publish-recovery"),
                    lock.owner().tx_id.clone(),
                    OperationPhase::Committing,
                )
            })
            .transpose()?;
        let mut recovered_any = false;
        let mut refreshed_target: Option<InstallTargetFiles> = None;
        let codex_sig_verifier = (app == "codex").then(|| self.signature_verifier_for("codex"));
        if app == "codex" {
            if let Some(report) = self.reconcile_existing_portable_staging(lock)? {
                recovered_any = true;
                let dest_root = PathBuf::from(&report.dest_root);
                if dest_root.is_dir() {
                    if let Some(validated) = self
                        .recovered_codex_dir(&dest_root, codex_sig_verifier.as_deref().unwrap())?
                    {
                        refreshed_target = Some(InstallTargetFiles {
                            app: "codex".into(),
                            install_root: dest_root,
                            primary_asar: validated.payload_root.join("resources").join("app.asar"),
                            secondary_asar: None,
                            exe_path: Some(validated.exe_path),
                            explicit_app_version: None,
                        });
                    }
                }
            }
        }
        if app == "claude" && has_pending_marker {
            let report = self.recover_claude_publish(lock)?;
            return Ok(PublishRecoveryOutcome {
                recovered_any: true,
                refreshed_target: report.map(|r| InstallTargetFiles {
                    app: "claude".into(),
                    install_root: PathBuf::from(r.dest_root),
                    primary_asar: PathBuf::from(r.primary_asar_path),
                    secondary_asar: r.secondary_asar_path.map(PathBuf::from),
                    exe_path: Some(PathBuf::from(r.exe_path)),
                    explicit_app_version: Some(r.app_version),
                }),
            });
        }
        let (outcome, store_clone) = self.recover_directory_generation(lock)?;
        if let Some(report) = store_clone {
            refreshed_target = Some(InstallTargetFiles {
                app: "codex".into(),
                install_root: PathBuf::from(report.dest_root),
                primary_asar: PathBuf::from(report.asar_path),
                secondary_asar: None,
                exe_path: report.exe_path.map(PathBuf::from),
                explicit_app_version: None,
            });
        }
        if let Some(outcome) = outcome {
            recovered_any = true;
            if app == "codex" && refreshed_target.is_none() && outcome.dest_root.is_dir() {
                if let Some(validated) = self.recovered_codex_dir(
                    &outcome.dest_root,
                    codex_sig_verifier.as_deref().unwrap(),
                )? {
                    let target = InstallTargetFiles {
                        app: "codex".into(),
                        install_root: outcome.dest_root.clone(),
                        primary_asar: validated.payload_root.join("resources").join("app.asar"),
                        secondary_asar: None,
                        exe_path: Some(validated.exe_path),
                        explicit_app_version: None,
                    };
                    self.persist_registered_portable_installation(&target)?;
                    self.path_guard
                        .register_writable_installation(target.clone())?;
                    refreshed_target = Some(target);
                }
            }
        }
        Ok(PublishRecoveryOutcome {
            recovered_any,
            refreshed_target,
        })
    }

    pub(super) fn apply_recovered_target(
        original: &InstallTargetFiles,
        recovery: PublishRecoveryOutcome,
    ) -> InstallTargetFiles {
        if let Some(mut refreshed) = recovery.refreshed_target {
            if refreshed.explicit_app_version.is_none() {
                refreshed.explicit_app_version = original.explicit_app_version.clone();
            }
            refreshed
        } else {
            original.clone()
        }
    }

    /// Synthesize strictly read-only `ManagedInstallRecord` entries for pre-existing Claude
    /// portable copies recorded in `registered-installations.json` before `claude_portable.rs`
    /// began writing `managed-installs.json` directly, so Tab 2 managed uninstall discovers and
    /// safely removes them without touching unrelated legacy Codex records.
    fn synthesize_missing_claude_portable_records(
        &self,
        existing: &[ManagedInstallRecord],
    ) -> Result<Vec<ManagedInstallRecord>, WorkbenchError> {
        let mut seen_roots: std::collections::HashSet<String> = existing
            .iter()
            .map(|r| normalized_cmp_key(&r.install_root))
            .collect();
        let mut seen_ids: std::collections::HashSet<String> =
            existing.iter().map(|r| r.install_id.clone()).collect();
        let mut out = Vec::new();

        for entry in self.load_registered_portable_installations_checked()? {
            if !entry.app.eq_ignore_ascii_case("claude") {
                continue;
            }
            let root = PathBuf::from(&entry.install_root);
            if !root.is_dir() || fs_guard::is_symlink_or_reparse(&root).unwrap_or(true) {
                continue;
            }
            let Ok((canonical_root, root_id)) = tx_engine::canonical_install_root_id(&root) else {
                continue;
            };
            let root_key = normalized_cmp_key(&canonical_root);
            let install_id = format!("claude-portable-{}", &root_id[..12.min(root_id.len())]);
            if !seen_roots.insert(root_key) || !seen_ids.insert(install_id.clone()) {
                continue;
            }
            let version = crate::scan::detect_local_app_version(
                Some(&entry.primary_asar),
                Some(&entry.install_root),
            )
            .unwrap_or_else(|| "portable".into());
            let fingerprint = tx_engine::sha256_hex(
                format!(
                    "registered-claude-portable:{}:{}",
                    root_id, entry.registered_at
                )
                .as_bytes(),
            );
            out.push(ManagedInstallRecord {
                install_id,
                app_id: "claude".into(),
                kind: installer::CatalogAppKind::Desktop,
                scope: "user".into(),
                install_method: installer::InstallerKind::PortableZip,
                version,
                artifact_sha256: fingerprint.clone(),
                install_root: canonical_root.clone(),
                binary_path: None,
                system_product_id: None,
                owned_shortcuts: Vec::new(),
                owned_path_entries: Vec::new(),
                provenance: installer::ManifestProvenance::UserSuppliedLocal {
                    source_path: canonical_root,
                    manifest_sha256: fingerprint,
                },
                installed_at: entry.registered_at.clone(),
                updated_at: entry.registered_at.clone(),
            });
        }
        Ok(out)
    }

    fn resolve_managed_install_record(
        &self,
        install_id: &str,
    ) -> Result<Option<(ManagedInstallRecord, bool)>, WorkbenchError> {
        let existing = list_managed_installs(&self.shared_state)?;
        if let Some(rec) = existing.iter().find(|r| r.install_id == install_id) {
            if rec.install_method == InstallerKind::NativeInstaller {
                native_recovery::require_pending(&self.shared_state, rec)?;
            }
            #[cfg(target_os = "macos")]
            if rec.install_root.ancestors().any(|p| {
                p.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
            }) {
                return Err(WorkbenchError::precondition(
                    "请在“卸载与清理”中按应用副本移到废纸篓。无法识别的应用请在 Finder 中处理。",
                ));
            }
            return Ok(Some((rec.clone(), false)));
        }
        let synthesized = self.synthesize_missing_claude_portable_records(&existing)?;
        Ok(synthesized
            .into_iter()
            .find(|r| r.install_id == install_id)
            .map(|r| (r, true)))
    }

    /// Read-only listing of all applications and CLIs managed by this tool (`managed-installs.json`,
    /// reconciled read-only with any legacy registered Claude portable copies).
    /// Performs ZERO disk writes when the registries do not exist yet.
    pub fn list_managed_installations(&self) -> Result<Vec<ManagedInstallRecord>, WorkbenchError> {
        let mut records = list_managed_installs(&self.shared_state)?;
        records.extend(self.synthesize_missing_claude_portable_records(&records)?);
        Ok(records)
    }

    pub(super) fn legacy_codex_record(
        &self,
        dest: &Path,
        id: &str,
    ) -> Result<Option<ManagedInstallRecord>, WorkbenchError> {
        let root = tx_engine::checked_path(dest)?;
        if self
            .codex_config_path
            .as_deref()
            .and_then(Path::parent)
            .is_some_and(|home| {
                installer::path_contains_or_equals(&root, home)
                    || installer::path_contains_or_equals(home, &root)
            })
            || self
                .path_guard
                .install_root(&root)
                .is_ok_and(|d| d.read_only)
        {
            return Ok(None);
        }
        let (_, state) = self.shared_state.install_dir_for(&root)?;
        if state.join("dir-publish.json").try_exists()?
            || state.join("portable-staging.json").try_exists()?
        {
            return Ok(None);
        }
        let mut copies = self
            .load_registered_portable_installations_checked()?
            .into_iter()
            .filter(|e| {
                e.app == "codex"
                    && normalized_cmp_key(Path::new(&e.install_root)) == normalized_cmp_key(&root)
            });
        let Some(entry) = copies.next() else {
            return Ok(None);
        };
        if copies.next().is_some() {
            return Ok(None);
        }
        let Ok(payload) = adapter_codex::resolve_codex_payload_root(&root) else {
            return Ok(None);
        };
        let asar = tx_engine::checked_path(&payload.join("resources/app.asar"))?;
        if !asar.starts_with(&root)
            || tx_engine::checked_path(Path::new(&entry.primary_asar))? != asar
        {
            return Ok(None);
        }
        let Some(exe) = adapter_codex::resolve_codex_main_exe(&root, &payload) else {
            return Ok(None);
        };
        let exe = tx_engine::checked_path(&exe)?;
        if !exe.starts_with(&root)
            || entry.exe_path.as_deref().is_some_and(|p| {
                !tx_engine::checked_path(Path::new(p)).is_ok_and(|declared| declared == exe)
            })
        {
            return Ok(None);
        }
        let Ok(parsed) = asar_core::parse_asar_file(&asar) else {
            return Ok(None);
        };
        let Some(version) = parsed
            .extract_package_version()
            .filter(|v| !v.eq_ignore_ascii_case("unknown"))
        else {
            return Ok(None);
        };
        if !asar_core::integrity::read_embedded_asar_hash_file(&exe, "app.asar")
            .is_ok_and(|h| h.eq_ignore_ascii_case(&parsed.header_sha256()))
        {
            return Ok(None);
        }
        let hash = asar_core::file_sha256_hex(&asar)?;
        Ok(Some(ManagedInstallRecord {
            install_id: id.into(),
            app_id: "codex".into(),
            kind: CatalogAppKind::Desktop,
            scope: "user".into(),
            install_method: InstallerKind::PortableZip,
            version,
            artifact_sha256: hash.clone(),
            install_root: root,
            binary_path: None,
            system_product_id: None,
            owned_shortcuts: Vec::new(),
            owned_path_entries: Vec::new(),
            provenance: ManifestProvenance::UserSuppliedLocal {
                source_path: entry.install_root.into(),
                manifest_sha256: hash,
            },
            installed_at: entry.registered_at,
            updated_at: chrono::Utc::now().to_rfc3339(),
        }))
    }

    fn resolve_tier_paths_for_record(
        &self,
        record: &ManagedInstallRecord,
        extra_cache_paths: &[PathBuf],
        extra_user_data_paths: &[PathBuf],
    ) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let mut caches = extra_cache_paths.to_vec();
        let mut user_data = extra_user_data_paths.to_vec();
        if record.app_id == "codex" {
            if let Some(cfg_dir) = self
                .codex_config_path
                .as_ref()
                .and_then(|p| p.parent())
                .map(Path::to_path_buf)
            {
                if !user_data.iter().any(|p| p == &cfg_dir) {
                    user_data.push(cfg_dir.clone());
                }
                // Include known Codex cache directory under `codex_home/Cache` when present and authorized.
                let cache_candidate = cfg_dir.join("Cache");
                if cache_candidate.is_dir()
                    && self.path_guard.validate_allowed(&cache_candidate).is_ok()
                    && !caches.iter().any(|p| p == &cache_candidate)
                {
                    caches.push(cache_candidate);
                }
            }
        }
        // Avoid double-listing a cache path that already lies inside `record.install_root`.
        caches.retain(|c| !path_contains_or_equals(&record.install_root, c));
        (caches, user_data)
    }

    /// Generate a strictly read-only L1-L4 uninstall preview (`UninstallPlan`) for a managed installation.
    pub fn preview_managed_uninstall(
        &self,
        install_id: &str,
        selection: &UninstallSelection,
        extra_cache_paths: &[PathBuf],
        extra_user_data_paths: &[PathBuf],
    ) -> Result<UninstallPlan, WorkbenchError> {
        let (record, _) = self
            .resolve_managed_install_record(install_id)?
            .ok_or_else(|| {
                WorkbenchError::precondition(format!("未找到受管安装记录：{install_id}"))
            })?;
        let (caches, user_data) =
            self.resolve_tier_paths_for_record(&record, extra_cache_paths, extra_user_data_paths);
        let plan =
            build_uninstall_plan(&self.shared_state, &record, selection, &caches, &user_data)?;
        // P2-3: Only enforce coexisting-install deletion blocking when files have NOT been deleted
        // yet (`!plan.files_already_deleted`); if an interrupted uninstall already completed file
        // deletion, allow finalizing its audit, unregistration, and record cleanup without touching disk!
        if !plan.files_already_deleted {
            self.validate_uninstall_targets(&record, &plan, &caches, &user_data)?;
        }
        Ok(plan)
    }

    /// Enumerate other known installations on this machine (excluding `excluded_install_id` and
    /// `excluded_root`), covering:
    /// 1. Other managed installs in `managed-installs.json`
    /// 2. Surviving portable copies in `registered-installations.json`
    /// 3. Default Codex portable directory `<codex_home>/zh-cn-patched` if present on disk
    /// 4. Unfinished/unregistered directory publishes (`dir-publish.json` & `portable-staging.json`)
    ///    and their live staging/backup directories under `shared_state` so L4 uninstall can NEVER
    ///    delete an already-published or mid-publish custom copy before registration completes!
    fn other_known_install_roots(
        &self,
        excluded_install_id: &str,
        excluded_root: &Path,
        app_filter: Option<&str>,
    ) -> Result<Vec<PathBuf>, WorkbenchError> {
        let excluded_key = normalized_cmp_key(excluded_root);
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        let mut push_if_new = |root: PathBuf| {
            let key = normalized_cmp_key(&root);
            if key != excluded_key && seen.insert(key) {
                out.push(root);
            }
        };

        for r in list_managed_installs(&self.shared_state)? {
            if app_filter.is_some_and(|app| r.app_id != app) {
                continue;
            }
            if !(r.install_id == excluded_install_id
                && normalized_cmp_key(&r.install_root) == excluded_key)
            {
                push_if_new(r.install_root);
            }
        }

        for entry in self.load_registered_portable_installations_checked()? {
            if app_filter.is_some_and(|app| entry.app != app) {
                continue;
            }
            let root = PathBuf::from(&entry.install_root);
            if root.is_dir() {
                push_if_new(root);
            }
        }

        if app_filter.is_none() || app_filter == Some("codex") {
            if let Some(cfg_parent) = self.codex_config_path.as_deref().and_then(Path::parent) {
                let default_portable = cfg_parent.join("zh-cn-patched");
                if adapter_codex::resolve_codex_payload_root(&default_portable).is_ok()
                    || adapter_codex::find_codex_exe(&default_portable).is_some()
                {
                    push_if_new(default_portable);
                }
            }
        }

        // Source #4a: Pending M2.2-L `dir-publish.json` markers under `shared_state`
        let shared_base = self.shared_state.base_dir();
        if shared_base.is_dir() {
            for entry in fs::read_dir(shared_base).map_err(|e| {
                WorkbenchError::from(e).context("读取共享状态目录以盘点待恢复发布记录失败")
            })? {
                let state_dir = entry?.path();
                if !state_dir.is_dir() {
                    continue;
                }
                let marker = state_dir.join("dir-publish.json");
                if !marker.is_file() {
                    continue;
                }
                let raw = fs::read(&marker).map_err(|e| {
                    WorkbenchError::from(e).context(format!(
                        "读取目录发布恢复记录 {} 失败，已中止清理以保护潜在并存安装",
                        marker.display()
                    ))
                })?;
                let jrn = installer::DirPublishJournal::decode(&raw).map_err(|e| {
                    WorkbenchError::new(
                        ErrorCode::ManualReviewRequired,
                        format!(
                            "目录发布恢复记录 {} 已损坏，已中止清理以保护潜在并存安装：{e}",
                            marker.display()
                        ),
                    )
                })?;
                if app_filter.is_some_and(|app| jrn.app_id != app) {
                    continue;
                }
                let jrn_root = PathBuf::from(&jrn.dest_root);
                if jrn.install_id == excluded_install_id
                    && normalized_cmp_key(&jrn_root) == excluded_key
                {
                    continue;
                }
                push_if_new(jrn_root);
                let staging_dir = PathBuf::from(&jrn.staging_dir);
                if staging_dir.exists() {
                    push_if_new(staging_dir);
                }
                let old_backup_dir = PathBuf::from(&jrn.old_backup_dir);
                if old_backup_dir.exists() {
                    push_if_new(old_backup_dir);
                }
            }
        }

        // Source #4b: Pending M2.1 `portable-staging.json` markers under `shared_state`
        if app_filter.is_none() || app_filter == Some("codex") {
            for (dest_root, staging_dir) in self.list_pending_portable_staging_paths()? {
                push_if_new(dest_root);
                if staging_dir.exists() {
                    push_if_new(staging_dir);
                }
            }
        }

        Ok(out)
    }

    /// Determine whether ANY other Codex installation still exists on disk (another ZIP install,
    /// an M2.1 Store-cloned portable copy in `registered-installations.json`, or the default
    /// `<codex_home>/zh-cn-patched` directory) before touching shared `config.toml`.
    fn has_other_codex_installation(
        &self,
        excluded_install_id: &str,
        excluded_root: &Path,
    ) -> Result<bool, WorkbenchError> {
        Ok(!self
            .other_known_install_roots(excluded_install_id, excluded_root, Some("codex"))?
            .is_empty())
    }

    /// An interrupted uninstall uses the original plan, which may refer to a different
    /// CODEX_HOME or to cache paths no longer authorized by this installation.
    fn validate_uninstall_targets(
        &self,
        record: &ManagedInstallRecord,
        plan: &UninstallPlan,
        caches: &[PathBuf],
        user_data: &[PathBuf],
    ) -> Result<(), WorkbenchError> {
        let dirs =
            HostDirs::from_system(self.shared_state.base_dir().into(), vec![], vec![], vec![]);
        // These roots only constrain removal. Never add another client's profile to L4.
        let codex_home = self.codex_config_path.as_deref().and_then(Path::parent);
        let mut protected = profile_roots(&dirs);
        protected.extend(codex_home.map(Path::to_path_buf));
        protected.extend_from_slice(user_data);
        protected.extend_from_slice(&plan.preserved_user_data);
        let other_roots =
            self.other_known_install_roots(&record.install_id, &record.install_root, None)?;
        for item in plan.items.iter().filter(|i| i.will_remove) {
            let del = &item.path;
            let current_paths = match item.tier {
                UninstallTier::L3CachesAndTemps => Some(caches),
                UninstallTier::L4UserDataAndChats => Some(user_data),
                UninstallTier::L1AppBody => None,
                UninstallTier::L2ToolState => continue,
            };
            if let Some(paths) = current_paths {
                let key = normalized_cmp_key(del);
                // Discovery only lists existing caches. A crash after the cache was
                // deleted but before the phase was persisted must remain resumable.
                let missing_cache = plan.resuming_interrupted_tx
                    && item.tier == UninstallTier::L3CachesAndTemps
                    && record.app_id == "codex"
                    && codex_home.is_some_and(|p| normalized_cmp_key(&p.join("Cache")) == key)
                    && !del.try_exists()?;
                if !missing_cache && !paths.iter().any(|p| normalized_cmp_key(p) == key) {
                    return Err(WorkbenchError::new(
                        ErrorCode::UnsafePath,
                        "卸载事务中的缓存或用户数据路径与当前授权不符，已停止删除。",
                    ));
                }
                self.path_guard.validate_allowed(del)?;
            }
            self.path_guard.reject_read_only_overlap(del)?;
            if path_contains_or_equals(del, self.shared_state.base_dir()) {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    "不能删除含有管理器共享状态与恢复记录的目录。",
                ));
            }
            // A partially completed replay may have removed the portable directory
            // already. There is then no executable left to identify the profile child.
            if plan.resuming_interrupted_tx
                && item.tier == UninstallTier::L1AppBody
                && del == &record.install_root
                && !del.try_exists()?
            {
                continue;
            }
            for profile in &protected {
                let allow_l4 = item.tier == UninstallTier::L4UserDataAndChats;
                if (path_contains_or_equals(del, profile)
                    && !(allow_l4 && normalized_cmp_key(del) == normalized_cmp_key(profile)))
                    || (!allow_l4
                        && path_contains_or_equals(profile, del)
                        && !allowed_profile_child(record, item, profile, codex_home))
                {
                    return Err(WorkbenchError::new(
                        ErrorCode::UnsafePath,
                        format!(
                            "待卸载路径 {} 与个人配置或聊天记录重叠，已停止删除。",
                            del.display()
                        ),
                    ));
                }
            }
            for other in &other_roots {
                if path_contains_or_equals(del, other) {
                    return Err(WorkbenchError::new(ErrorCode::PreconditionFailed, format!(
                        "检测到待清理目录（{}）内包含另一处已安装的应用程序（{}）；为防止误删并存安装，已拒绝本次卸载，请先单独卸载或迁出该并存安装。",
                        del.display(),
                        other.display()
                    )));
                }
            }
        }
        Ok(())
    }

    /// Execute a previously previewed tiered L1-L4 uninstall (`expected_plan`) for a managed
    /// installation under exclusive locks, verifying exact `plan_digest` binding, finalizing any
    /// pending M1 terminal WAL journals, blocking on pending publishes, enforcing L4 second
    /// confirmation & symlink/junction escape rejection, and preserving shared Codex `config.toml`
    /// whenever another Codex installation still exists.
    pub fn execute_managed_uninstall(
        &self,
        install_id: &str,
        expected_plan: &UninstallPlan,
        selection: &UninstallSelection,
        extra_cache_paths: &[PathBuf],
        extra_user_data_paths: &[PathBuf],
        probe: &dyn ProcessProbe,
    ) -> Result<UninstallExecutionReport, WorkbenchError> {
        self.execute_managed_uninstall_with_fault(
            install_id,
            expected_plan,
            selection,
            extra_cache_paths,
            extra_user_data_paths,
            probe,
            UninstallFault::None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn execute_managed_uninstall_with_fault(
        &self,
        install_id: &str,
        expected_plan: &UninstallPlan,
        selection: &UninstallSelection,
        extra_cache_paths: &[PathBuf],
        extra_user_data_paths: &[PathBuf],
        probe: &dyn ProcessProbe,
        fault: UninstallFault,
    ) -> Result<UninstallExecutionReport, WorkbenchError> {
        self.execute_managed_uninstall_with_faults(
            install_id,
            expected_plan,
            selection,
            extra_cache_paths,
            extra_user_data_paths,
            probe,
            fault,
            CrashPoint::None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn execute_managed_uninstall_with_faults(
        &self,
        install_id: &str,
        expected_plan: &UninstallPlan,
        selection: &UninstallSelection,
        extra_cache_paths: &[PathBuf],
        extra_user_data_paths: &[PathBuf],
        probe: &dyn ProcessProbe,
        fault: UninstallFault,
        locale_revert_crash_point: CrashPoint,
    ) -> Result<UninstallExecutionReport, WorkbenchError> {
        self.execute_reviewed_uninstall(
            install_id,
            expected_plan,
            selection,
            extra_cache_paths,
            extra_user_data_paths,
            probe,
            fault,
            locale_revert_crash_point,
            native_recovery::observe,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_reviewed_uninstall(
        &self,
        install_id: &str,
        expected_plan: &UninstallPlan,
        selection: &UninstallSelection,
        extra_cache_paths: &[PathBuf],
        extra_user_data_paths: &[PathBuf],
        probe: &dyn ProcessProbe,
        fault: UninstallFault,
        locale_revert_crash_point: CrashPoint,
        observe: native_recovery::Observation,
    ) -> Result<UninstallExecutionReport, WorkbenchError> {
        let tx_id = tx_engine::next_tx_id("uninstall");
        if expected_plan.install_id != install_id {
            return Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                "提交执行的卸载预览清单与当前选中的目标安装不一致，请重新预览后再确认卸载。",
            ));
        }
        let (record, needs_registry_backfill) = self
            .resolve_managed_install_record(install_id)?
            .ok_or_else(|| {
                WorkbenchError::precondition(format!("未找到受管安装记录：{install_id}"))
            })?;

        let validate_root = || {
            if record.install_method == InstallerKind::NativeInstaller {
                // This exact native-products anchor is a lock identity only.
                // Never grant the shared state directory to a generic writer.
                native_recovery::require_pending(&self.shared_state, &record)
            } else {
                self.path_guard
                    .validate_allowed(&record.install_root)
                    .map(|_| ())
            }
        };
        validate_root()?;
        let phase_guard = self.enter_install_operation(
            &record.app_id,
            &record.install_root,
            "managed-uninstall",
            &tx_id,
        )?;
        if phase_guard.was_queued {
            let current = self.resolve_managed_install_record(install_id)?;
            if current.as_ref().map(|(entry, _)| entry) != Some(&record) {
                return Err(WorkbenchError::precondition(
                    "排队期间安装记录已变化，请重新预览后再确认卸载。",
                ));
            }
            validate_root()?;
        }
        let proc_report = check_app_processes_for_target_with_probe(
            &record.app_id,
            Some(&record.install_root),
            record.binary_path.as_deref(),
            probe,
        );
        if let Some(blocked) = proc_report.into_blocking_error() {
            return Err(blocked);
        }

        // Pre-uninstall lock-inner check: finalize any pending terminal M1 WAL journals (audit/
        // temp/backup sync) with full external-file & shared-config lock authorization, and
        // recover any pending `dir-publish.json` before uninstalling!
        {
            let pre_locks = self.acquire_install_and_shared_locks(
                &record.app_id,
                &record.install_root,
                &tx_id,
                "uninstall-precheck",
            )?;
            self.reconcile_before_install_write(
                &pre_locks,
                "uninstall-install-wal-finalize",
                Some(probe),
            )?;
            if self
                .reconcile_all_pending_publishes_under_lock(&pre_locks.install, &record.app_id)?
                .recovered_any
            {
                return Err(WorkbenchError::new(ErrorCode::PreconditionFailed, "已自动收尾上次中断的安装/更新发布，安装状态可能已变化；请重新生成卸载预览后再确认卸载。"));
            }
        }

        let (caches, user_data) =
            self.resolve_tier_paths_for_record(&record, extra_cache_paths, extra_user_data_paths);

        // P1-B & P1-E: ALWAYS verify live plan (or pending interrupted `uninstall-tx.json` plan)
        // matches BOTH `expected_plan.plan_digest` AND `selection` tiers strictly!
        let live_plan =
            build_uninstall_plan(&self.shared_state, &record, selection, &caches, &user_data)?;
        if live_plan.plan_digest != expected_plan.plan_digest
            || !selection.same_tiers(&live_plan.effective_selection)
        {
            return Err(WorkbenchError::new(ErrorCode::PreconditionFailed, "目标安装状态、版本或所选层级自上次预览以来已发生变化（或与尚未完成的历史卸载事务不一致），请重新预览卸载清单后再确认。"));
        }
        // P2-3: Only block on coexisting installations under L1/L3/L4 when files have NOT already
        // been deleted (`!live_plan.files_already_deleted`); inside `execute_uninstall_plan_with_shared_hook`,
        // `pre_delete_guard` is likewise invoked strictly when `!existing.files_deleted`!
        if !live_plan.files_already_deleted {
            self.validate_uninstall_targets(&record, &live_plan, &caches, &user_data)?;
        }

        // Re-check coexisting installations strictly INSIDE the held `install_root` + L4 locks
        // right before persisting `uninstall-tx.json` or deleting a single file!
        let pre_delete_guard = || -> installer::Result<()> {
            if record.app_id == "codex" && selection.include_l4_user_data {
                for path in &user_data {
                    let (_, state) = self.shared_state.install_dir_for(path)?;
                    ::connections::require_no_pending_switch(&state, ::connections::Client::Codex)
                        .map_err(|e| InstallerError::Hook(Box::new(WorkbenchError::from(e))))?;
                }
            }
            self.validate_uninstall_targets(&record, &live_plan, &caches, &user_data)
                .map_err(|e| InstallerError::Hook(Box::new(e)))?;
            // A client can restart while we wait for locks or inspect the journal.
            // Cache/data directories may be shared with a different running copy.
            let processes = if selection.include_l3_caches || selection.include_l4_user_data {
                if record.app_id == "codex" {
                    self.check_shared_codex_processes_with_probe(Some(&record.install_root), probe)
                } else {
                    crate::process_guard::check_app_processes_with_probe(&record.app_id, probe)
                }
            } else {
                check_app_processes_for_target_with_probe(
                    &record.app_id,
                    Some(&record.install_root),
                    record.binary_path.as_deref(),
                    probe,
                )
            };
            if let Some(blocked) = processes.into_blocking_error() {
                return Err(InstallerError::Hook(Box::new(blocked)));
            }
            Ok(())
        };

        // P1-C: Execute portable unregistration and conditional WAL-atomic Codex `localeOverride`
        // revert strictly inside the `post_audit_hook` (AFTER audit commits and BEFORE
        // `ManagedInstallRecord` and `uninstall-tx.json` are deleted), so crashes here remain
        // 100% retryable with exact single `app-uninstall` audit!
        // A non-L4 uninstall may still need to replay the shared locale WAL
        // even when another copy exists or L2 is disabled. Resolve the actual
        // profile before deleting anything, not during the post-audit hook.
        let shared_home = if record.app_id == "codex" && !selection.include_l4_user_data {
            self.codex_config_path
                .as_deref()
                .map(|cfg| self.path_guard.validate_allowed(cfg))
                .transpose()?
                .and_then(|path| path.parent().map(Path::to_owned))
        } else {
            None
        };
        let post_audit_hook = |cfg_lock: Option<&mut TargetLockGuard>| -> installer::Result<()> {
            self.remove_registered_portable_installation(&record.app_id, &record.install_root)
                .map_err(|e| InstallerError::Hook(Box::new(e)))?;
            self.path_guard
                .unregister_installation(&record.app_id, &record.install_root)
                .map_err(|e| InstallerError::Hook(Box::new(e)))?;
            if matches!(record.app_id.as_str(), "claude" | "codex") {
                let _ = self.host_integration.restore_shortcuts(
                    &self.shared_state,
                    &record.app_id,
                    Some(&record.install_root),
                );
                let _ = self.host_integration.clear_or_restore_protocol(
                    &self.shared_state,
                    &record.app_id,
                    Some(&record.install_root),
                    None,
                );
            }
            if record.app_id == "codex" && !selection.include_l4_user_data {
                let has_other_codex = self
                    .has_other_codex_installation(&record.install_id, &record.install_root)
                    .map_err(|e| InstallerError::Hook(Box::new(e)))?;
                if selection.include_l2_tool_state && !has_other_codex {
                    tx_engine::fault_injection::with(locale_revert_crash_point, || {
                        self.try_revert_codex_locale_on_l2_uninstall(
                            &record.install_root,
                            cfg_lock,
                            probe,
                        )
                    })
                    .map_err(|e| InstallerError::Hook(Box::new(e)))?;
                } else {
                    // Even when another Codex copy now exists (e.g. B was installed after A crashed
                    // mid-`uninstall-locale-revert`), NEVER skip recovering an unfinished
                    // `uninstall-locale-revert` WAL under shared `CODEX_HOME`!
                    self.reconcile_interrupted_uninstall_locale_revert(
                        &record.install_root,
                        cfg_lock,
                        probe,
                    )
                    .map_err(|e| InstallerError::Hook(Box::new(e)))?;
                }
            }
            Ok(())
        };

        if needs_registry_backfill {
            installer::upsert_managed_install(&self.shared_state, record.clone())?;
        }

        phase_guard.transition(OperationPhase::Committing)?;
        let native = native_recovery::Observer::new(&record.app_id, observe);
        let report = execute_uninstall_plan_with_shared_hook(
            &self.shared_state,
            expected_plan,
            selection,
            None,
            (record.install_method == InstallerKind::NativeInstaller)
                .then_some(&native as &dyn installer::NativeInstallerDriver),
            &tx_id,
            &self.flavor_id,
            &self.audit_store,
            Some(&pre_delete_guard),
            shared_home.as_deref(),
            post_audit_hook,
            fault,
        )?;
        phase_guard.transition(OperationPhase::Finishing)?;

        Ok(report)
    }

    fn same_lock_bucket(&self, a: &Path, b: &Path) -> bool {
        match (
            self.shared_state.install_dir_for(a),
            self.shared_state.install_dir_for(b),
        ) {
            (Ok((id_a, _)), Ok((id_b, _))) => id_a == id_b,
            _ => false,
        }
    }

    fn reconcile_interrupted_uninstall_locale_revert(
        &self,
        uninstall_root: &Path,
        cfg_lock: Option<&mut TargetLockGuard>,
        probe: &dyn ProcessProbe,
    ) -> Result<(), WorkbenchError> {
        let Some(raw_cfg) = self.codex_config_path.as_ref() else {
            return Ok(());
        };
        let cfg_path = self.path_guard.validate_allowed(raw_cfg)?;
        let patch_path = self.codex_locale_patch_path(&cfg_path)?;
        let Some(cfg_parent) = cfg_path.parent() else {
            return Ok(());
        };
        // Avoid self-deadlock when CODEX_HOME coincides with the already-locked uninstall root.
        if self.same_lock_bucket(cfg_parent, uninstall_root) {
            return Ok(());
        }
        let cfg_lock = Self::held_uninstall_profile(cfg_parent, cfg_lock)?;
        cfg_lock.allow_external_file(&cfg_path)?;
        cfg_lock.allow_external_file(&patch_path)?;
        let _ =
            self.reconcile_shared_codex_config_wal_under_lock(cfg_lock, None, true, Some(probe))?;
        Ok(())
    }

    fn held_uninstall_profile<'a>(
        parent: &Path,
        guard: Option<&'a mut TargetLockGuard>,
    ) -> Result<&'a mut TargetLockGuard, WorkbenchError> {
        let (_, id) = tx_engine::canonical_install_root_id(parent)?;
        guard
            .filter(|held| held.root_id() == id)
            .ok_or_else(|| WorkbenchError::precondition("共享配置目录与卸载锁不一致，请重新预览。"))
    }

    fn try_revert_codex_locale_on_l2_uninstall(
        &self,
        uninstall_root: &Path,
        cfg_lock: Option<&mut TargetLockGuard>,
        probe: &dyn ProcessProbe,
    ) -> Result<(), WorkbenchError> {
        let Some(raw_cfg) = self.codex_config_path.as_ref() else {
            return Ok(());
        };
        let cfg_path = self.path_guard.validate_allowed(raw_cfg)?;
        let patch_path = self.codex_locale_patch_path(&cfg_path)?;
        let Some(cfg_parent) = cfg_path.parent() else {
            return Ok(());
        };
        // Avoid self-deadlock when CODEX_HOME coincides with the already-locked uninstall root.
        if self.same_lock_bucket(cfg_parent, uninstall_root) {
            return Ok(());
        }
        let cfg_lock = Self::held_uninstall_profile(cfg_parent, cfg_lock)?;
        cfg_lock.allow_external_file(&cfg_path)?;
        cfg_lock.allow_external_file(&patch_path)?;

        let _ =
            self.reconcile_shared_codex_config_wal_under_lock(cfg_lock, None, true, Some(probe))?;

        if cfg_lock
            .install_state_dir()
            .join("active-shared-tx.json")
            .try_exists()?
        {
            return Ok(());
        }
        if !patch_path.is_file() {
            return Ok(());
        }

        let raw_patch = fs::read(&patch_path)?;
        let existing_patch: LocaleFieldPatch = serde_json::from_slice(&raw_patch).map_err(|e| {
            WorkbenchError::new(
                ErrorCode::ManualReviewRequired,
                format!("解析既有 LocaleFieldPatch 失败: {e}"),
            )
        })?;
        let current_cfg = Self::read_utf8_with_sha_if_exists(&cfg_path)?;
        let current_text = current_cfg.as_ref().map(|(t, _)| t.as_str());

        let mut writes: Vec<StagedFileWrite> = Vec::new();
        match plan_revert_locale_override(current_text, &existing_patch)? {
            LocaleRevertPlan::RevertConfig {
                new_config_bytes,
                remove_patch_state,
                ..
            } => {
                writes.push(StagedFileWrite {
                    role: "codex_config".into(),
                    target_path: cfg_path,
                    payload: new_config_bytes.map(Into::into),
                });
                if remove_patch_state && patch_path.is_file() {
                    writes.push(StagedFileWrite {
                        role: "codex_locale_patch".into(),
                        target_path: patch_path,
                        payload: None,
                    });
                }
            }
            LocaleRevertPlan::CleanAlreadyAbsent { remove_patch_state } => {
                if remove_patch_state && patch_path.is_file() {
                    writes.push(StagedFileWrite {
                        role: "codex_locale_patch".into(),
                        target_path: patch_path,
                        payload: None,
                    });
                }
            }
            LocaleRevertPlan::ConflictPreserved { .. } => {}
        }

        if !writes.is_empty() {
            let wal_tx_id = tx_engine::next_tx_id("uninst-loc");
            let _ = tx_engine::TxRequest::new(
                &wal_tx_id,
                "codex",
                "uninstall-locale-revert",
                &self.flavor_id,
                &writes,
            )
            .note("卸载最后一个 Codex 副本时原子撤销 config.toml 语言设置并清理首次基线记录")
            .execute(cfg_lock, &self.audit_store)?;
        }
        Ok(())
    }

    /// Install or upgrade a portable Codex Desktop archive (`.zip`) into an authorized writable
    /// directory and perform the Update -> Localize handoff through the 7-state baseline state machine.
    #[allow(clippy::too_many_arguments)]
    pub fn install_or_update_codex_portable_from_archive(
        &self,
        archive_path: &Path,
        dest_root: &Path,
        options: &CodexArchiveInstallOptions,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<CodexArchiveInstallResult, WorkbenchError> {
        self.install_or_update_codex_portable_from_archive_with_fault(
            archive_path,
            dest_root,
            options,
            None,
            sig_verifier,
            probe,
            DirPublishFault::None,
        )
    }

    /// Same as `install_or_update_codex_portable_from_archive`, supporting custom provenance
    /// (e.g. verified catalog download) and injectable `DirPublishFault` for crash-recovery tests.
    #[allow(clippy::too_many_arguments)]
    pub fn install_or_update_codex_portable_from_archive_with_fault(
        &self,
        archive_path: &Path,
        dest_root: &Path,
        options: &CodexArchiveInstallOptions,
        provenance_override: Option<ManifestProvenance>,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
        fault: DirPublishFault,
    ) -> Result<CodexArchiveInstallResult, WorkbenchError> {
        self.publish_codex_archive(
            archive_path,
            dest_root,
            options,
            provenance_override,
            sig_verifier,
            probe,
            fault,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn publish_codex_archive(
        &self,
        archive_path: &Path,
        dest_root: &Path,
        options: &CodexArchiveInstallOptions,
        provenance_override: Option<ManifestProvenance>,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
        fault: DirPublishFault,
        approval: Option<&super::replacement::Approval>,
    ) -> Result<CodexArchiveInstallResult, WorkbenchError> {
        let _pinned = crate::download::package_cache::pin_cached(&self.shared_state, archive_path)?;
        let publish_tx_id = tx_engine::next_tx_id("install");
        let validated_dest = self.path_guard.validate_writable_destination(dest_root)?;
        let phase_guard = self.enter_install_operation(
            "codex",
            &validated_dest,
            "codex-archive-install",
            &publish_tx_id,
        )?;

        let proc_report =
            check_app_processes_for_target_with_probe("codex", Some(&validated_dest), None, probe);
        if let Some(blocked) = proc_report.into_blocking_error() {
            return Err(blocked);
        }

        let (_, root_id) = tx_engine::canonical_install_root_id(&validated_dest)?;
        let install_id = match options.install_id.as_deref() {
            Some(explicit) if !explicit.trim().is_empty() => {
                tx_engine::validate_id(explicit)?;
                explicit.to_string()
            }
            _ => format!("codex-portable-{}", &root_id[..12.min(root_id.len())]),
        };

        // P1-2: Verify under `managed-installs.lock` that `install_id` is NOT already bound to a
        // different app, install method, or physical root before staging or touching disk!
        verify_managed_install_binding(
            &self.shared_state,
            &install_id,
            "codex",
            CatalogAppKind::Desktop,
            InstallerKind::PortableZip,
            &validated_dest,
            None,
            None,
        )?;

        // Old Store copies are eligible only after the exact same read-only
        // checks as preview. Migration remains an explicit installation write.
        if validated_dest.is_dir()
            && fs::read_dir(&validated_dest)?.next().is_some()
            && !self
                .list_managed_installations()?
                .iter()
                .any(|r| normalized_cmp_key(&r.install_root) == normalized_cmp_key(&validated_dest))
        {
            if let Some(record) = self.legacy_codex_record(&validated_dest, &install_id)? {
                phase_guard.transition(OperationPhase::Committing)?;
                upsert_managed_install(&self.shared_state, record)?;
            }
        }

        // P1-4: Finalize any pending terminal M1 WAL journals (audit/temp/backup-sync) with full
        // external-file & shared-config lock authorization, and reject unresolved journals BEFORE
        // staging/importing the new archive!
        if let Ok((_, state_dir)) = self.shared_state.install_dir_for(&validated_dest) {
            if state_dir.join("tx").is_dir() {
                let pre_tx_id = tx_engine::next_tx_id("pre-install");
                let pre_locks = self.acquire_install_and_shared_locks(
                    "codex",
                    &validated_dest,
                    &pre_tx_id,
                    "install-precheck",
                )?;
                self.reconcile_before_install_write(
                    &pre_locks,
                    "install-wal-finalize",
                    Some(probe),
                )?;
            }
        }

        let import_id = tx_engine::next_tx_id("import");
        let import_staging = self.shared_state.base_dir().join("import-staging");
        phase_guard.checkpoint()?;
        let imported = import_local_package_controlled(
            archive_path,
            None,
            options.expected_sha256.as_deref(),
            &import_staging,
            &import_id,
            phase_guard.token(),
        )?;
        let staged_zip_path = imported.path.clone();

        // Cache artifacts reached via the catalog have never been manually selected.
        // A hash supplied by the same mirror is not an independent publisher check.
        let from_catalog = archive_path.starts_with(self.shared_state.base_dir().join("downloads"));
        let provenance = if from_catalog {
            self.catalog_evidence.codex_archive(&imported.sha256)?
        } else {
            provenance_override.unwrap_or_else(|| ManifestProvenance::UserSuppliedLocal {
                source_path: archive_path.to_path_buf(),
                manifest_sha256: imported.sha256.clone(),
            })
        };
        let needs_publisher = matches!(&provenance, ManifestProvenance::UnverifiedRemote { .. });
        let declared_version = options
            .app_version
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or("unknown")
            .to_string();

        // Validate Codex payload layout, integrity AND launch readiness (including mandatory
        // bundled CLI when `codexWindowsAppContainedCore` is enabled) BEFORE swapping directories!
        // When the archive is an official signed MSIX package, cryptographically verify its
        // `AppxSignature.p7x` -> `AXBM` -> `AppxBlockMap.xml` -> `AppxManifest.xml` chain first so
        // Store-resigned PE binaries under `app.asar.unpacked/` are authenticated and recorded in
        // `store-provenance.json` upon publication.
        let rich_validator = |staging_dir: &Path| -> installer::Result<
            installer::portable_publish::StagingValidation,
        > {
            let status = sig_verifier.verify_extracted_msix_provenance(staging_dir, "OpenAI.Codex");
            status
                .require_completed()
                .map_err(|err| InstallerError::Hook(Box::new(WorkbenchError::from(err))))?;
            let verified_msix = match status {
                electron_state::CodeSignatureStatus::VerifiedOfficial { publisher } => {
                    let bm_path = staging_dir.join("AppxBlockMap.xml");
                    if !bm_path.is_file()
                        || fs_guard::is_symlink_or_reparse(&bm_path).unwrap_or(true)
                    {
                        return Err(InstallerError::PreconditionFailed(
                            "已验证的 MSIX 暂存目录缺少安全 AppxBlockMap.xml".into(),
                        ));
                    }
                    let bm_bytes = fs::read(&bm_path)?;
                    let bm_sha256 = tx_engine::sha256_hex(&bm_bytes);
                    let bm_xml = String::from_utf8(bm_bytes).map_err(|_| {
                        InstallerError::PreconditionFailed(
                            "MSIX AppxBlockMap.xml 不是有效的 UTF-8 文本".into(),
                        )
                    })?;
                    Some((
                        bm_xml,
                        installer::portable_publish::VerifiedStoreCredential {
                            blockmap_sha256: bm_sha256,
                            publisher,
                        },
                    ))
                }
                _ => None,
            };
            if needs_publisher && verified_msix.is_none() {
                return Err(InstallerError::PreconditionFailed(
                        "无法确认此便携包的发布者。已保留下载文件，请核对独立的清单摘要或手动验证后再导入。".into(),
                    ));
            }
            let trusted_bm_ref = verified_msix
                .as_ref()
                .map(|(bm_xml, _)| (staging_dir, bm_xml.as_str()));
            let validated =
                validate_codex_portable_source_with_trusted_blockmap(staging_dir, trusted_bm_ref)
                    .map_err(|e| {
                    InstallerError::PreconditionFailed(format!(
                        "安装包不是有效的 Codex 便携目录：{e}"
                    ))
                })?;
            // ZIPs may not carry an AppX manifest at all. Inspect the
            // actual selected Electron host, not a CLI or auxiliary shim.
            let abi = binary_inspect::pe_abi(&mut fs::File::open(&validated.exe_path)?).map_err(
                |_| InstallerError::IntegrityMismatch("无法核实 Codex 主程序的 PE 架构。".into()),
            )?;
            if !crate::store_upgrade::accepts_codex_host(abi) {
                return Err(InstallerError::IntegrityMismatch(
                    "Codex 主程序架构不适用于本机。".into(),
                ));
            }
            let identity = installer::archive::read_appx_manifest_identity(staging_dir);
            if let Some(identity) = identity.as_ref() {
                if !identity.name.eq_ignore_ascii_case("OpenAI.Codex")
                    || ((identity.architecture.is_some() || verified_msix.is_some())
                        && !crate::store_upgrade::matches_package_architecture(
                            identity.architecture.as_deref(),
                            crate::store_upgrade::windows_package_target(),
                        ))
                {
                    return Err(InstallerError::IntegrityMismatch(
                        "便携包的 MSIX 身份或架构与 Codex 目标不符。".into(),
                    ));
                }
            }
            if from_catalog || options.app_version.is_some() {
                let package = installer::archive::read_appx_manifest_version(staging_dir);
                if let Some(selected) = options.app_version.as_deref() {
                    crate::store_upgrade::check_codex_version(
                        selected,
                        package.as_deref(),
                        Some(&validated.app_version),
                    )
                    .map_err(|e| InstallerError::Hook(Box::new(e)))?;
                }
                if let Some(permit) = approval {
                    permit
                        .verify_portable(
                            &validated_dest,
                            &validated.app_version,
                            package.as_deref(),
                            &imported.sha256,
                        )
                        .map_err(|e| InstallerError::Hook(Box::new(e)))?;
                } else {
                    let roots = self
                        .codex_portable_roots()
                        .map_err(|e| InstallerError::Hook(Box::new(e)))?;
                    crate::store_upgrade::check_codex_portable_roots(
                        self,
                        &roots,
                        Some(&validated.app_version),
                        package.as_deref(),
                    )
                    .map_err(|e| InstallerError::PreconditionFailed(e.message))?;
                }
            }
            if approval.is_none() {
                if validated_dest.is_dir() {
                    if let Some(target_package) =
                        installer::archive::read_appx_manifest_version(staging_dir)
                    {
                        if let Some(prior) =
                            crate::scan::codex_portable_origin(self, &validated_dest)
                                .map_err(|e| InstallerError::Hook(Box::new(e)))?
                        {
                            if from_catalog
                                && crate::store_upgrade::detect_codex_app_version_in_root(
                                    &validated_dest,
                                )
                                .is_some_and(|v| {
                                    installer::compare_dotted_versions(&v, &validated.app_version)
                                        == Some(std::cmp::Ordering::Equal)
                                })
                                && installer::compare_dotted_versions(&prior, &target_package)
                                    == Some(std::cmp::Ordering::Less)
                            {
                                return Err(InstallerError::PreconditionFailed(
                                    "应用版本相同，请先核对并确认来源包修订。".into(),
                                ));
                            }
                            if !matches!(
                                installer::compare_dotted_versions(&prior, &target_package),
                                Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
                            ) {
                                return Err(InstallerError::PreconditionFailed(
                                    "便携副本的来源包较新，请先预览并确认回退。".into(),
                                ));
                            }
                        }
                    }
                }
                crate::store_upgrade::ensure_no_portable_downgrade(
                    &validated_dest,
                    &validated.app_version,
                )
                .map_err(|e| InstallerError::PreconditionFailed(e.message))?;
            }
            adapter_codex::plan_codex_portable_launch_with_process_env(staging_dir).map_err(
                |e| {
                    InstallerError::PreconditionFailed(format!(
                        "新版本安装包未满足便携启动前提（已保留旧版不动）：{e}"
                    ))
                },
            )?;
            Ok(installer::portable_publish::StagingValidation {
                version: Some(validated.app_version),
                verified_store_credential: verified_msix.map(|(_, cred)| cred),
            })
        };

        let mut protected_user_data = Vec::new();
        if let Some(cfg_dir) = self.codex_config_path.as_deref().and_then(Path::parent) {
            protected_user_data.push(cfg_dir.to_path_buf());
        }

        let finalize_store =
            |lk: &TargetLockGuard,
             jrn: &installer::DirPublishJournal,
             payload: &installer::portable_publish::StoreClonePayload| {
                self.finalize_store_publish(lk, jrn, payload)
                    .map(|_| ())
                    .map_err(|e| InstallerError::Hook(Box::new(e)))
            };
        let finalize_msix =
            |lk: &TargetLockGuard,
             jrn: &installer::DirPublishJournal,
             cred: &installer::portable_publish::VerifiedStoreCredential| {
                self.finalize_msix_provenance_publish(lk, jrn, cred)
                    .map_err(|e| InstallerError::Hook(Box::new(e)))
            };
        let finalize_legacy = |lk: &TargetLockGuard| {
            self.reconcile_existing_portable_staging(lk)
                .map(|_| ())
                .map_err(|e| InstallerError::Hook(Box::new(e)))
        };
        let begin_publication = || {
            if let Some(permit) = approval {
                permit
                    .verify_origin(self, probe)
                    .and_then(|_| permit.verify_deployment_snapshot(self))
                    .map_err(|e| InstallerError::Hook(Box::new(e)))?;
            }
            phase_guard
                .transition(OperationPhase::Committing)
                .map_err(|_| InstallerError::Cancelled)
        };
        let publish_res = installer::portable_publish::publish_portable_zip_controlled_with_hooks(
            &self.shared_state,
            &install_id,
            "codex",
            &declared_version,
            &staged_zip_path,
            &imported.sha256,
            provenance,
            &validated_dest,
            &protected_user_data,
            &publish_tx_id,
            &self.flavor_id,
            &self.audit_store,
            None,
            installer::portable_publish::PublishHooks {
                store_finalize: Some(&finalize_store),
                msix_provenance_finalize: Some(&finalize_msix),
                legacy_staging: Some(&finalize_legacy),
                rich_staging_validator: Some(&rich_validator),
                ..Default::default()
            },
            &begin_publication,
            fault,
        );
        let cleanup = tx_engine::retry_transient_fs(|| fs::remove_file(&staged_zip_path));
        let mut outcome = match publish_res {
            Err(InstallerError::Cancelled) => {
                cleanup?;
                return Err(WorkbenchError::cancelled());
            }
            other => other?,
        };
        phase_guard.transition(OperationPhase::Finishing)?;

        // Inspect published Codex installation and confirm detected version consistency
        // (honoring authenticated `store-provenance.json` written for official MSIX packages).
        let validated = self
            .validate_published_codex_dir(&outcome.dest_root, sig_verifier)
            .map_err(|e| {
                if e.signature_pending {
                    e
                } else {
                    e.context("已发布目录未通过 Codex 启动完整性校验")
                }
            })?;
        let detected_version = validated.app_version.clone();
        if outcome.version != detected_version {
            outcome.version = detected_version.clone();
            if let Ok(Some(mut rec)) = get_managed_install(&self.shared_state, &outcome.install_id)
            {
                if normalized_cmp_key(&rec.install_root) == normalized_cmp_key(&outcome.dest_root) {
                    rec.version = detected_version.clone();
                    rec.updated_at = chrono::Utc::now().to_rfc3339();
                    upsert_managed_install(&self.shared_state, rec)?;
                }
            }
        }

        let asar_path = validated.payload_root.join("resources").join("app.asar");
        let exe_path = validated.exe_path.clone();
        let target = InstallTargetFiles {
            app: "codex".into(),
            install_root: outcome.dest_root.clone(),
            primary_asar: asar_path.clone(),
            secondary_asar: None,
            exe_path: Some(exe_path.clone()),
            explicit_app_version: None,
        };

        // Persist portable registration so refreshes and restarts keep tracking this installation.
        self.persist_registered_portable_installation(&target)?;
        self.path_guard
            .register_writable_installation(target.clone())?;

        let classification = self.inspect_baseline(&target, sig_verifier)?;
        let baseline_state_after_publish = classification.state;

        let (relocalize_status, relocalize_detail, localize_result) = if options.defer_relocalize {
            (
                RelocalizeHandoffStatus::NotRequested,
                format!("版本 {detected_version} 已安装，原有的汉化和插件偏好已保留。"),
                None,
            )
        } else if !options.auto_relocalize {
            self.remember_compatibility(&target, crate::compatibility::Change::ForgetLanguage);
            (
                RelocalizeHandoffStatus::NotRequested,
                format!("已完成版本 {detected_version} 的安装与登记（未开启自动重新汉化）。"),
                None,
            )
        } else if baseline_state_after_publish == InstallBaselineState::UnverifiedVersionChange
            && !options.accept_unverified_upgrade
        {
            (
                RelocalizeHandoffStatus::AwaitingBaselineConfirmation,
                format!(
                    "已安装新版本 {detected_version}，但新版本未通过官方签名核验。旧版备份集已完整保留，请确认建立新的本地初始基线后再重新汉化。"
                ),
                None,
            )
        } else {
            phase_guard.begin_synchronous_handoff();
            if baseline_state_after_publish == InstallBaselineState::UnverifiedVersionChange
                && options.accept_unverified_upgrade
            {
                let base_id = tx_engine::next_tx_id("base");
                self.accept_unverified_version(&target, &base_id, sig_verifier, probe)?;
            }

            let loc_tx_id = tx_engine::next_tx_id("handoff-loc");
            match self.with_archive_language(&target, &options.locale_options, |locale| {
                self.execute_guarded_codex_localize(
                    &target,
                    locale,
                    &loc_tx_id,
                    sig_verifier,
                    probe,
                )
            }) {
                Ok(loc) => (
                    RelocalizeHandoffStatus::Applied,
                    match loc.language_notice() {
                        Some(notice) => format!("版本 {detected_version} 已安装。{notice}"),
                        None => format!(
                            "已完成版本 {detected_version} 的升级交接并重新应用汉化（词库 {}）。",
                            loc.pack_version
                        ),
                    },
                    Some(loc),
                ),
                Err(err) => {
                    let unresolved = self
                        .discover_pending(&target.install_root)?
                        .into_iter()
                        .any(|j| j.state.is_unresolved());
                    if unresolved {
                        return Err(err);
                    }
                    let detail = format!(
                        "新版本 {detected_version} 已安装并保持可正常启动，但自动重新汉化已安全跳过：{err}"
                    );
                    self.audit_store.try_push(AuditRecord {
                        timestamp: chrono::Utc::now().to_rfc3339(),
                        app: "codex".into(),
                        action: "handoff-relocalize-skipped".into(),
                        root_id: Some(root_id.clone()),
                        tx_id: Some(loc_tx_id),
                        target_path: target.primary_asar.display().to_string(),
                        before_sha256: None,
                        after_sha256: None,
                        backup_path: None,
                        files: vec![],
                        note: detail.clone(),
                    })?;
                    (
                        RelocalizeHandoffStatus::SkippedIncompatibleClient,
                        detail,
                        None,
                    )
                }
            }
        };

        Ok(CodexArchiveInstallResult {
            publish: outcome,
            install_root: target.install_root.display().to_string(),
            asar_path: asar_path.display().to_string(),
            exe_path: exe_path.display().to_string(),
            detected_version,
            baseline_state_after_publish,
            relocalize_status,
            relocalize_detail,
            localize_result,
        })
    }
}
