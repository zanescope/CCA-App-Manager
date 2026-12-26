//! Codex portable installation copy use case.
//!
//! Enforces lock-before-create, same-volume staging with SHA-256 & launchability verification,
//! two-phase durable publish finalization (`staging` -> `published` -> registration -> idempotent
//! audit -> marker cleanup), and persistent custom portable directory registration across refreshes
//! and restarts.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs::OpenOptions;

use super::*;
use installer::portable_publish::{
    publish_prepared_generation, recover_dir_publish_with_hooks, DirPublishFault,
    DirPublishJournal, DirPublishPhase, PublishHooks, PublishKind, StoreClonePayload,
    VerifiedStoreCredential,
};
use tx_engine::{
    checked_path, create_synced_directories, file_sha256_hex, retry_transient_fs, sync_parent,
    validate_id, write_atomic_json,
};

/// Original XML, its verified SHA-256, exact bytes and verified publisher, in wire-compatible order.
pub type VerifiedSourceBlockMap = (String, String, Vec<u8>, String);
pub type MidCopyHook<'a> = dyn Fn(&Path) -> Result<(), String> + 'a;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortableCopyFault {
    None,
    /// Simulate process crash after files have been staged into the sibling staging directory,
    /// leaving the durable staging marker behind without publishing to `dest_root`.
    AfterStagingBeforePublish,
    /// Simulate process crash immediately after renaming staging -> `dest_root`,
    /// BEFORE updating the marker phase from `staging` to `published`.
    AfterRenameBeforePublishedMarker,
    /// Simulate process crash or audit failure after `dest_root` is published and marker is in
    /// `published` phase, BEFORE registration and audit complete.
    AfterPublishBeforeAudit,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum PortableStagingPhase {
    Staging,
    Published,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PortableStagingRecord {
    pub(crate) schema_version: u32,
    pub(crate) tx_id: String,
    pub(crate) phase: PortableStagingPhase,
    pub(crate) staging_dir: String,
    pub(crate) dest_root: String,
    pub(crate) source_root: String,
    pub(crate) payload_root: String,
    pub(crate) app_version: String,
    pub(crate) copied_file_count: usize,
    #[serde(default)]
    pub(crate) expected_asar_sha256: Option<String>,
    #[serde(default)]
    pub(crate) expected_header_sha256: Option<String>,
    #[serde(default)]
    pub(crate) expected_exe_sha256: Option<String>,
    #[serde(default)]
    pub(crate) expected_unpacked_digest: Option<String>,
    #[serde(default)]
    pub(crate) expected_full_tree_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) expected_blockmap_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) verified_store_publisher: Option<String>,
    #[serde(default)]
    pub(crate) registered: bool,
    #[serde(default)]
    pub(crate) audit_committed: bool,
}

impl PortableStagingRecord {
    /// Strict validation shared by BOTH recovery (`reconcile_existing_portable_staging`) and
    /// `ConfigHealth` so any truncated/unrecoverable `portable-staging.json` is flagged as
    /// `corrupt_publish_marker` rather than a recoverable warning.
    pub(crate) fn validate_for_recovery(&self) -> Result<(), WorkbenchError> {
        if self.schema_version != 1 {
            return Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                format!(
                    "unsupported portable-staging schemaVersion {}",
                    self.schema_version
                ),
            ));
        }
        validate_id(&self.tx_id)?;
        for (field, val) in [
            ("stagingDir", self.staging_dir.as_str()),
            ("destRoot", self.dest_root.as_str()),
            ("sourceRoot", self.source_root.as_str()),
            ("payloadRoot", self.payload_root.as_str()),
            ("appVersion", self.app_version.as_str()),
        ] {
            if val.trim().is_empty() {
                return Err(WorkbenchError::new(
                    ErrorCode::PreconditionFailed,
                    format!("portable-staging.json missing required field {field}"),
                ));
            }
        }
        if self.phase == PortableStagingPhase::Published
            && (self.copied_file_count == 0 || expected_digest_from_record(self).is_none())
        {
            return Err(WorkbenchError::new(ErrorCode::PreconditionFailed, "published portable-staging.json missing required verification hashes or file count"));
        }
        Ok(())
    }
}

fn appx_manifest_confirms_codex_identity(manifest_xml: &str) -> bool {
    let lower = manifest_xml.to_ascii_lowercase();
    let Some(pos) = lower.find("<identity") else {
        return false;
    };
    let Some(end) = lower[pos..].find('>') else {
        return false;
    };
    let tag = &lower[pos..=pos + end];
    tag.contains("name=\"openai.codex\"")
}

/// Load a verified Store `AppxBlockMap.xml` from `dest_root` ONLY when `expected_blockmap_sha256`
/// was recorded from a signature-verified official Store clone AND matches disk bytes exactly.
fn load_verified_clone_blockmap(
    dest_root: &Path,
    expected_blockmap_sha256: Option<&str>,
) -> Result<Option<String>, WorkbenchError> {
    let Some(expected_sha) = expected_blockmap_sha256 else {
        return Ok(None);
    };
    let bm_path = dest_root.join("AppxBlockMap.xml");
    if !bm_path.is_file() || is_symlink_or_reparse(&bm_path).unwrap_or(true) {
        return Err(WorkbenchError::new(
            ErrorCode::PreconditionFailed,
            format!(
                "便携副本缺少与克隆记录绑定的有效 AppxBlockMap.xml: {}",
                bm_path.display()
            ),
        ));
    }
    let bm_bytes = fs::read(&bm_path)?;
    let actual_sha = sha256_hex(&bm_bytes);
    if !actual_sha.eq_ignore_ascii_case(expected_sha) {
        return Err(WorkbenchError::new(ErrorCode::IntegrityMismatch, format!(
            "便携副本 AppxBlockMap.xml 摘要与克隆记录不一致（期望 {expected_sha}，实际 {actual_sha}），已拒绝使用商店清单替代校验。"
        )));
    }
    let bm_xml = String::from_utf8(bm_bytes).map_err(|_| {
        WorkbenchError::precondition("便携副本 AppxBlockMap.xml 不是有效的 UTF-8 文本。")
    })?;
    Ok(Some(bm_xml))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RegisteredPortableEntry {
    pub app: String,
    pub install_root: String,
    pub primary_asar: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_asar: Option<String>,
    pub exe_path: Option<String>,
    pub registered_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegisteredInstallationsRegistry {
    schema_version: u32,
    entries: Vec<RegisteredPortableEntry>,
}

fn staging_marker_path(lock: &TargetLockGuard) -> PathBuf {
    lock.install_state_dir().join("portable-staging.json")
}

fn registry_file_path(shared_state: &SharedStateRoot) -> PathBuf {
    shared_state
        .base_dir()
        .join("registered-installations.json")
}

fn registry_lock_path(shared_state: &SharedStateRoot) -> PathBuf {
    shared_state
        .base_dir()
        .join("registered-installations.lock")
}

use fs_guard::is_symlink_or_reparse;

fn collect_relative_files(
    base: &Path,
    current: &Path,
    out: &mut Vec<PathBuf>,
) -> Result<(), WorkbenchError> {
    let mut entries: Vec<PathBuf> = fs::read_dir(current)?
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .map(|e| e.path())
        .collect();
    entries.sort();

    for path in entries {
        if is_symlink_or_reparse(&path)? {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                format!("拒绝复制包含符号链接或重解析点的条目: {}", path.display()),
            ));
        }
        let meta = fs::metadata(&path)?;
        if meta.is_dir() {
            collect_relative_files(base, &path, out)?;
        } else if meta.is_file() {
            let rel = path.strip_prefix(base).map_err(|_| {
                WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    format!("无法计算相对路径: {}", path.display()),
                )
            })?;
            out.push(rel.to_path_buf());
        }
    }
    Ok(())
}

pub(super) fn snapshot_files(root: &Path) -> Result<BTreeMap<PathBuf, String>, WorkbenchError> {
    let mut files = Vec::new();
    collect_relative_files(root, root, &mut files)?;
    files
        .into_iter()
        .map(|rel| {
            let hash = file_sha256_hex(&root.join(&rel))?;
            Ok((rel, hash))
        })
        .collect()
}

/// Copy from a single observed release. Check both complete trees after copying
/// so changes to auxiliary files or the set of filenames cannot go unnoticed.
pub(super) fn copy_verified_tree(
    source: &Path,
    stage: &Path,
    expected: &BTreeMap<PathBuf, String>,
    mid_copy_hook: Option<&MidCopyHook<'_>>,
) -> Result<(), WorkbenchError> {
    for (rel, expected_sha) in expected {
        let src = source.join(rel);
        let dst = stage.join(rel);
        if tx_engine::copy_synced_with_hash(&src, &dst)? != *expected_sha {
            return Err(WorkbenchError::precondition(format!(
                "复制期间源文件发生变化，已拒绝发布混版目录: {}",
                src.display()
            )));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&src)?.permissions().mode() & 0o777;
            fs::set_permissions(&dst, fs::Permissions::from_mode(mode))?;
        }
    }
    if let Some(hook) = mid_copy_hook {
        hook(source).map_err(WorkbenchError::unknown)?;
    }
    if &snapshot_files(source)? != expected {
        return Err(WorkbenchError::precondition(
            "复制期间源安装目录发生版本变更或文件改动，已中止发布以避免生成混版副本。请重试。",
        ));
    }
    if &snapshot_files(stage)? != expected {
        return Err(WorkbenchError::new(
            ErrorCode::IntegrityMismatch,
            "暂存目录完整文件摘要与源快照不一致，已中止发布。",
        ));
    }
    Ok(())
}

fn expected_digest_from_record(
    record: &PortableStagingRecord,
) -> Option<ExpectedCodexPortableDigest> {
    Some(ExpectedCodexPortableDigest {
        asar_sha256: record.expected_asar_sha256.clone()?,
        asar_header_sha256: record.expected_header_sha256.clone()?,
        exe_sha256: record.expected_exe_sha256.clone()?,
        unpacked_tree_digest: record.expected_unpacked_digest.clone(),
    })
}

fn cleanup_owned_staging(staging_dir: &Path, marker: &Path) {
    if staging_dir.exists() {
        let _ = retry_transient_fs(|| fs::remove_dir_all(staging_dir));
    }
    if marker.exists() {
        let _ = retry_transient_fs(|| fs::remove_file(marker));
    }
}

fn normalize_registry_key(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    #[cfg(windows)]
    {
        normalized.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        normalized
    }
}

impl OperationCoordinator {
    /// Strictly read-only load of persisted custom portable installations.
    /// Performs ZERO disk writes and never creates directories when the file does not exist.
    pub fn load_registered_portable_installations(&self) -> Vec<RegisteredPortableEntry> {
        self.load_registered_portable_installations_checked()
            .unwrap_or_default()
    }

    /// Strictly read-only discovery of all pending M2.1 `portable-staging.json` records under
    /// `shared_state`, returning `(dest_root, staging_dir)` pairs so L4 uninstall coexisting-install
    /// checks never delete an already-published or mid-publish portable copy before registration!
    pub(super) fn list_pending_portable_staging_paths(
        &self,
    ) -> Result<Vec<(PathBuf, PathBuf)>, WorkbenchError> {
        let base = self.shared_state.base_dir();
        if !base.is_dir() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for entry in fs::read_dir(base).map_err(|e| {
            WorkbenchError::from(e).context("读取共享状态目录以盘点待恢复便携副本失败")
        })? {
            let state_dir = entry?.path();
            if !state_dir.is_dir() {
                continue;
            }
            let marker = state_dir.join("portable-staging.json");
            if !marker.is_file() {
                continue;
            }
            let raw = fs::read(&marker).map_err(|e| {
                WorkbenchError::from(e).context(format!(
                    "读取便携副本恢复记录 {} 失败，已中止清理以保护潜在并存安装",
                    marker.display()
                ))
            })?;
            let rec: PortableStagingRecord = serde_json::from_slice(&raw).map_err(|e| {
                WorkbenchError::new(
                    ErrorCode::ManualReviewRequired,
                    format!(
                        "便携副本恢复记录 {} 已损坏，已中止清理以保护潜在并存安装：{e}",
                        marker.display()
                    ),
                )
            })?;
            out.push((PathBuf::from(rec.dest_root), PathBuf::from(rec.staging_dir)));
        }
        Ok(out)
    }

    /// Strictly read-only load that surfaces parse corruption errors instead of hiding them.
    pub fn load_registered_portable_installations_checked(
        &self,
    ) -> Result<Vec<RegisteredPortableEntry>, WorkbenchError> {
        let path = registry_file_path(&self.shared_state);
        let raw = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(WorkbenchError::from(e).context("读取受管安装清单失败")),
        };
        let reg = serde_json::from_slice::<RegisteredInstallationsRegistry>(&raw).map_err(|e| {
            WorkbenchError::new(
                ErrorCode::ManualReviewRequired,
                format!("受管安装清单 {} 已损坏：{e}", path.display()),
            )
        })?;
        Ok(reg.entries)
    }

    pub(super) fn persist_registered_portable_installation(
        &self,
        target: &InstallTargetFiles,
    ) -> Result<(), WorkbenchError> {
        self.persist_registered_portable_installation_at(target, &chrono::Utc::now().to_rfc3339())
    }

    pub(super) fn persist_registered_portable_installation_at(
        &self,
        target: &InstallTargetFiles,
        registered_at: &str,
    ) -> Result<(), WorkbenchError> {
        create_synced_directories(self.shared_state.base_dir())?;
        let lock_path = registry_lock_path(&self.shared_state);
        let lock_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| WorkbenchError::from(e).context("无法打开受管安装清单锁"))?;
        lock_file
            .lock()
            .map_err(|e| WorkbenchError::from(e).context("无法获取受管安装清单锁"))?;

        let reg_path = registry_file_path(&self.shared_state);
        let mut reg = if reg_path.is_file() {
            let raw = fs::read(&reg_path)?;
            serde_json::from_slice::<RegisteredInstallationsRegistry>(&raw).map_err(|e| {
                WorkbenchError::new(
                    ErrorCode::ManualReviewRequired,
                    format!(
                        "既有受管安装清单 {} 已损坏，已拒绝覆盖以保护历史自定义目录记录：{e}",
                        reg_path.display()
                    ),
                )
            })?
        } else {
            RegisteredInstallationsRegistry::default()
        };
        reg.schema_version = 1;

        let canonical_root = checked_path(&target.install_root)?.display().to_string();
        let canonical_asar = checked_path(&target.primary_asar)?.display().to_string();
        let canonical_secondary = match &target.secondary_asar {
            Some(p) => Some(checked_path(p)?.display().to_string()),
            None => None,
        };
        let canonical_exe = match &target.exe_path {
            Some(p) => Some(checked_path(p)?.display().to_string()),
            None => None,
        };
        let key = normalize_registry_key(&canonical_root);
        reg.entries
            .retain(|e| !(e.app == target.app && normalize_registry_key(&e.install_root) == key));
        reg.entries.push(RegisteredPortableEntry {
            app: target.app.clone(),
            install_root: canonical_root,
            primary_asar: canonical_asar,
            secondary_asar: canonical_secondary,
            exe_path: canonical_exe,
            registered_at: registered_at.to_owned(),
        });

        write_atomic_json(&reg_path, &reg, "reg-portable")?;
        drop(lock_file);
        Ok(())
    }

    pub(crate) fn remove_registered_portable_installation(
        &self,
        app: &str,
        install_root: &Path,
    ) -> Result<(), WorkbenchError> {
        let reg_path = registry_file_path(&self.shared_state);
        if !reg_path.is_file() {
            return Ok(());
        }
        create_synced_directories(self.shared_state.base_dir())?;
        let lock_path = registry_lock_path(&self.shared_state);
        let lock_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| WorkbenchError::from(e).context("无法打开受管安装清单锁"))?;
        lock_file
            .lock()
            .map_err(|e| WorkbenchError::from(e).context("无法获取受管安装清单锁"))?;

        let raw = fs::read(&reg_path)?;
        let mut reg =
            serde_json::from_slice::<RegisteredInstallationsRegistry>(&raw).map_err(|e| {
                WorkbenchError::new(
                    ErrorCode::ManualReviewRequired,
                    format!(
                        "既有受管安装清单 {} 已损坏，已拒绝修改以保护历史自定义目录记录：{e}",
                        reg_path.display()
                    ),
                )
            })?;
        reg.schema_version = 1;
        let normalized_root = checked_path(install_root)
            .unwrap_or_else(|_| install_root.to_path_buf())
            .display()
            .to_string();
        let key = normalize_registry_key(&normalized_root);
        reg.entries
            .retain(|e| !(e.app == app && normalize_registry_key(&e.install_root) == key));
        write_atomic_json(&reg_path, &reg, "reg-portable")?;
        drop(lock_file);
        Ok(())
    }

    /// Complete post-publish finalization (persistent registration + idempotent audit + marker cleanup)
    /// for an already-renamed portable copy. Safe to re-run across crashes or transient audit errors.
    fn finalize_published_portable(
        &self,
        lock: &TargetLockGuard,
        legacy_marker: Option<&Path>,
        recorded_at: &str,
        mut record: PortableStagingRecord,
    ) -> Result<CodexPortableCloneReport, WorkbenchError> {
        let canonical_dest = checked_path(lock.install_root())?;
        let expected = expected_digest_from_record(&record).ok_or_else(|| {
            WorkbenchError::new(
                ErrorCode::ManualReviewRequired,
                "便携发布记录缺少文件校验摘要，无法继续收尾；请检查目标目录后人工处理。",
            )
        })?;
        let verified_bm_xml = load_verified_clone_blockmap(
            &canonical_dest,
            record.expected_blockmap_sha256.as_deref(),
        )?;
        let trusted_bm_ref = verified_bm_xml
            .as_deref()
            .map(|xml| (canonical_dest.as_path(), xml));
        let published = verify_codex_portable_destination_with_trusted_blockmap(
            &canonical_dest,
            &expected,
            trusted_bm_ref,
        )
        .map_err(|e| {
            WorkbenchError::new(
                ErrorCode::ManualReviewRequired,
                format!(
                    "已发布的便携副本内容与发布记录不一致，已保留目标目录与恢复记录供人工核查：{e}"
                ),
            )
        })?;
        if let Some(ref expected_tree) = record.expected_full_tree_digest {
            let actual_tree = installer::compute_dir_tree_fingerprint(&canonical_dest)?;
            if &actual_tree != expected_tree {
                return Err(WorkbenchError::new(ErrorCode::ManualReviewRequired, format!(
                    "已发布的便携副本目录 {} 在收尾前发生变化，已保留目标目录与恢复记录供人工核查。",
                    canonical_dest.display()
                )));
            }
        }

        let report = CodexPortableCloneReport {
            source_root: record.source_root.clone(),
            payload_root: record.payload_root.clone(),
            dest_root: canonical_dest.display().to_string(),
            asar_path: published.asar_path.display().to_string(),
            exe_path: Some(published.exe_path.display().to_string()),
            app_version: record.app_version.clone(),
            copied_file_count: record.copied_file_count,
            asar_sha256: published.asar_sha256.clone(),
            exe_sha256: Some(published.exe_sha256.clone()),
            unpacked_tree_digest: published.unpacked_tree_digest.clone(),
        };

        let portable_target = InstallTargetFiles {
            app: "codex".into(),
            install_root: canonical_dest.clone(),
            primary_asar: published.asar_path,
            secondary_asar: None,
            exe_path: Some(published.exe_path),
            explicit_app_version: None,
        };

        let root_id = lock.root_id();
        let install_id = format!("codex-portable-{}", &root_id[..12.min(root_id.len())]);
        installer::verify_managed_install_binding(
            &self.shared_state,
            &install_id,
            "codex",
            installer::CatalogAppKind::Desktop,
            installer::InstallerKind::PortableZip,
            &canonical_dest,
            None,
            None,
        )?;
        if !record.registered {
            installer::upsert_managed_install(
                &self.shared_state,
                installer::ManagedInstallRecord {
                    install_id,
                    app_id: "codex".into(),
                    kind: installer::CatalogAppKind::Desktop,
                    scope: "user".into(),
                    install_method: installer::InstallerKind::PortableZip,
                    version: record.app_version.clone(),
                    artifact_sha256: published.asar_sha256.clone(),
                    install_root: canonical_dest.clone(),
                    binary_path: None,
                    system_product_id: None,
                    owned_shortcuts: Vec::new(),
                    owned_path_entries: Vec::new(),
                    provenance: installer::ManifestProvenance::UserSuppliedLocal {
                        source_path: PathBuf::from(&record.source_root),
                        manifest_sha256: published.asar_sha256.clone(),
                    },
                    installed_at: recorded_at.to_owned(),
                    updated_at: recorded_at.to_owned(),
                },
            )?;
            if let Some(ref bm_sha) = record.expected_blockmap_sha256 {
                electron_state::write_store_provenance(
                    lock,
                    &electron_state::StoreProvenanceRecord {
                        schema_version: 1,
                        root_id: lock.root_id().to_string(),
                        app: "codex".into(),
                        source_root: record.source_root.clone(),
                        blockmap_sha256: bm_sha.clone(),
                        verified_publisher: record
                            .verified_store_publisher
                            .clone()
                            .unwrap_or_else(|| "Verified Microsoft Store Publisher".into()),
                        recorded_at: recorded_at.to_owned(),
                    },
                )?;
            } else {
                electron_state::clear_store_provenance_in_state_dir(lock.install_state_dir())?;
            }
            self.persist_registered_portable_installation_at(&portable_target, recorded_at)?;
            let codex_exe_for_host = portable_target.exe_path.clone();
            self.path_guard
                .register_writable_installation(portable_target)?;
            let _ = self.sync_client_host_bindings_for_target(
                "codex",
                &canonical_dest,
                codex_exe_for_host.as_deref(),
                "portable",
            );
            record.registered = true;
            if let Some(marker) = legacy_marker {
                write_atomic_json(marker, &record, &record.tx_id)?;
            }
        } else {
            self.path_guard
                .register_writable_installation(portable_target)?;
        }

        if !record.audit_committed {
            let audit_files = vec![
                AuditFileRecord {
                    target_path: report.asar_path.clone(),
                    before_sha256: None,
                    after_sha256: Some(report.asar_sha256.clone()),
                },
                AuditFileRecord {
                    target_path: report.exe_path.clone().unwrap_or_default(),
                    before_sha256: None,
                    after_sha256: report.exe_sha256.clone(),
                },
            ];
            let audit_rec = AuditRecord {
                timestamp: recorded_at.to_owned(),
                app: "codex".into(),
                action: "codex-portable-clone".into(),
                root_id: Some(lock.root_id().to_string()),
                tx_id: Some(record.tx_id.clone()),
                target_path: report.dest_root.clone(),
                before_sha256: None,
                after_sha256: Some(report.asar_sha256.clone()),
                backup_path: None,
                files: audit_files,
                note: format!(
                    "已从 {} 完整复制并校验 Codex 便携副本（版本 {}，共 {} 个文件）",
                    report.source_root, report.app_version, report.copied_file_count
                ),
            };
            self.audit_store.try_push(audit_rec)?;
            record.audit_committed = true;
            if let Some(marker) = legacy_marker {
                write_atomic_json(marker, &record, &record.tx_id)?;
            }
        }

        if let Some(marker) = legacy_marker {
            retry_transient_fs(|| fs::remove_file(marker))?;
            sync_parent(marker)?;
        }
        Ok(report)
    }

    pub(super) fn finalize_store_publish(
        &self,
        lock: &TargetLockGuard,
        journal: &DirPublishJournal,
        payload: &StoreClonePayload,
    ) -> Result<CodexPortableCloneReport, WorkbenchError> {
        let expected_id = format!("codex-portable-{}", &lock.root_id()[..12]);
        if journal.app_id != "codex"
            || journal.install_id != expected_id
            || payload.copied_file_count == 0
        {
            return Err(WorkbenchError::new(
                ErrorCode::ManualReviewRequired,
                "Store 克隆的安装标识或文件计数与已验证的发布记录不一致。",
            ));
        }
        // Reuse exactly the verification and registration rules required by older clones.
        // Only the directory publisher owns the v2 marker and removes it after this succeeds.
        self.finalize_published_portable(
            lock,
            None,
            &payload.recorded_at.to_rfc3339(),
            PortableStagingRecord {
                schema_version: 1,
                tx_id: journal.tx_id.clone(),
                phase: PortableStagingPhase::Published,
                staging_dir: journal.staging_dir.clone(),
                dest_root: journal.dest_root.clone(),
                source_root: payload.source_root.clone(),
                payload_root: payload.payload_root.clone(),
                app_version: journal.version.clone(),
                copied_file_count: payload.copied_file_count,
                expected_asar_sha256: Some(journal.artifact_sha256.clone()),
                expected_header_sha256: Some(payload.header_sha256.clone()),
                expected_exe_sha256: Some(payload.exe_sha256.clone()),
                expected_unpacked_digest: payload.unpacked_tree_digest.clone(),
                // The common publisher checks the full fingerprint immediately before this callback.
                expected_full_tree_digest: None,
                expected_blockmap_sha256: payload
                    .verified_credential
                    .as_ref()
                    .map(|p| p.blockmap_sha256.clone()),
                verified_store_publisher: payload
                    .verified_credential
                    .as_ref()
                    .map(|p| p.publisher.clone()),
                registered: false,
                audit_committed: false,
            },
        )
    }

    pub(super) fn finalize_msix_provenance_publish(
        &self,
        lock: &TargetLockGuard,
        journal: &DirPublishJournal,
        cred: &VerifiedStoreCredential,
    ) -> Result<(), WorkbenchError> {
        electron_state::write_store_provenance(
            lock,
            &electron_state::StoreProvenanceRecord {
                schema_version: 1,
                root_id: lock.root_id().to_string(),
                app: journal.app_id.clone(),
                source_root: format!("msix-archive:{}", journal.artifact_sha256),
                blockmap_sha256: cred.blockmap_sha256.clone(),
                verified_publisher: cred.publisher.clone(),
                recorded_at: chrono::Utc::now().to_rfc3339(),
            },
        )?;
        Ok(())
    }

    pub(super) fn recover_directory_generation(
        &self,
        lock: &TargetLockGuard,
    ) -> Result<
        (
            Option<installer::DirPublishOutcome>,
            Option<CodexPortableCloneReport>,
        ),
        WorkbenchError,
    > {
        let report = std::cell::RefCell::new(None);
        let finish =
            |lock: &TargetLockGuard, journal: &DirPublishJournal, payload: &StoreClonePayload| {
                let value = self
                    .finalize_store_publish(lock, journal, payload)
                    .map_err(|e| installer::InstallerError::Hook(Box::new(e)))?;
                *report.borrow_mut() = Some(value);
                Ok(())
            };
        let finish_msix = |lock: &TargetLockGuard,
                           journal: &DirPublishJournal,
                           cred: &VerifiedStoreCredential| {
            self.finalize_msix_provenance_publish(lock, journal, cred)
                .map_err(|e| installer::InstallerError::Hook(Box::new(e)))
        };
        let outcome = recover_dir_publish_with_hooks(
            &self.shared_state,
            lock,
            &self.audit_store,
            PublishHooks {
                store_finalize: Some(&finish),
                msix_provenance_finalize: Some(&finish_msix),
                ..Default::default()
            },
        )?;
        Ok((outcome, report.into_inner()))
    }

    /// Reconcile any leftover `portable-staging.json` under the held `TargetLockGuard`:
    /// - If a previous attempt already renamed into `dest_root` (either `Published` phase, or
    ///   `Staging` phase where staging disappeared and `dest_root` cryptographically matches all
    ///   expected hashes), finalize registration & idempotent audit and return `Ok(Some(report))`.
    /// - Otherwise, remove ONLY our validated stale staging sibling and marker and return `Ok(None)`.
    pub(super) fn reconcile_existing_portable_staging(
        &self,
        lock: &TargetLockGuard,
    ) -> Result<Option<CodexPortableCloneReport>, WorkbenchError> {
        let marker = staging_marker_path(lock);
        if !marker.try_exists()? {
            return Ok(None);
        }
        let raw = fs::read(&marker)?;
        let mut record: PortableStagingRecord = serde_json::from_slice(&raw).map_err(|e| {
            WorkbenchError::new(
                ErrorCode::ManualReviewRequired,
                format!("无法解析残留的便携暂存记录 {}: {e}", marker.display()),
            )
        })?;
        record.validate_for_recovery()?;

        if checked_path(Path::new(&record.dest_root))? != checked_path(lock.install_root())? {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "历史便携克隆日志指向不同的安装目录。",
            ));
        }
        let expected_staging = tx_scoped_sibling_path(lock.install_root(), &record.tx_id, "stage");
        let recorded_staging = checked_path(Path::new(&record.staging_dir))?;
        let expected_checked = checked_path(&expected_staging)?;
        if recorded_staging != expected_checked {
            return Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                format!(
                    "残留的便携暂存记录路径异常，已拒绝自动清理: {}",
                    record.staging_dir
                ),
            ));
        }

        if record.phase == PortableStagingPhase::Published {
            let report = self.finalize_published_portable(
                lock,
                Some(&marker),
                &chrono::Utc::now().to_rfc3339(),
                record,
            )?;
            return Ok(Some(report));
        }

        // `Staging` phase: detect crash that occurred right after `fs::rename` before marker flip.
        let staging_exists = expected_checked.try_exists()?;
        let dest_exists = lock.install_root().try_exists()?;
        if !staging_exists && dest_exists {
            let expected = expected_digest_from_record(&record).ok_or_else(|| {
                WorkbenchError::new(ErrorCode::ManualReviewRequired, format!(
                    "检测到便携目录重命名后目标目录已存在，但恢复记录 {} 缺少文件摘要，已保留目标目录与恢复记录供人工核查。",
                    marker.display()
                ))
            })?;
            let verified_bm_xml = load_verified_clone_blockmap(
                lock.install_root(),
                record.expected_blockmap_sha256.as_deref(),
            )?;
            let trusted_bm_ref = verified_bm_xml
                .as_deref()
                .map(|xml| (lock.install_root(), xml));
            verify_codex_portable_destination_with_trusted_blockmap(
                lock.install_root(),
                &expected,
                trusted_bm_ref,
            )
            .map_err(|e| {
                WorkbenchError::new(ErrorCode::ManualReviewRequired, format!(
                    "检测到便携目录重命名后目标目录已发生变化，已保留目标目录与恢复记录供人工核查：{e}"
                ))
            })?;
            if let Some(ref expected_tree) = record.expected_full_tree_digest {
                let actual_tree = installer::compute_dir_tree_fingerprint(lock.install_root())?;
                if &actual_tree != expected_tree {
                    return Err(WorkbenchError::new(ErrorCode::ManualReviewRequired, format!(
                        "检测到便携目录重命名后目标目录 {} 的文件集合已发生变化，已保留目标目录与恢复记录供人工核查。",
                        lock.install_root().display()
                    )));
                }
            }
            record.phase = PortableStagingPhase::Published;
            write_atomic_json(&marker, &record, &format!("stage-{}", record.tx_id))?;
            let report = self.finalize_published_portable(
                lock,
                Some(&marker),
                &chrono::Utc::now().to_rfc3339(),
                record,
            )?;
            return Ok(Some(report));
        }

        if staging_exists {
            retry_transient_fs(|| fs::remove_dir_all(&expected_checked))?;
        }
        let _ = retry_transient_fs(|| fs::remove_file(&marker));
        Ok(None)
    }

    /// Validate a Codex source installation using `sig_verifier` FIRST, authorizing Store
    /// `AppxBlockMap.xml` unpacked-PE verification ONLY when `source_root` passes package-level
    /// Windows Store provenance verification (`verify_store_package_provenance` -> `VerifiedOfficial`,
    /// binding the directory to an OS-registered Store package root & Marketplace-signed catalog —
    /// NEVER trusting an arbitrary folder merely because it holds a signed EXE!) AND its
    /// non-symlink `AppxManifest.xml` confirms `OpenAI.Codex`.
    pub fn validate_codex_source_with_signature(
        &self,
        source_root: &Path,
        sig_verifier: &dyn SignatureVerifier,
    ) -> Result<
        (
            adapter_codex::ValidatedCodexSource,
            Option<VerifiedSourceBlockMap>,
        ),
        WorkbenchError,
    > {
        let canonical_source = source_root.canonicalize()?;
        let _payload_root = resolve_codex_payload_root(&canonical_source)?.canonicalize()?;
        let store_pkg_status =
            sig_verifier.verify_store_package_provenance(&canonical_source, "OpenAI.Codex");

        let verified_store_blockmap =
            if let electron_state::CodeSignatureStatus::VerifiedOfficial { publisher } =
                store_pkg_status
            {
                let manifest_path = canonical_source.join("AppxManifest.xml");
                let bm_path = canonical_source.join("AppxBlockMap.xml");
                if manifest_path.is_file()
                    && bm_path.is_file()
                    && !is_symlink_or_reparse(&manifest_path).unwrap_or(true)
                    && !is_symlink_or_reparse(&bm_path).unwrap_or(true)
                {
                    let manifest_xml = fs::read_to_string(&manifest_path)?;
                    if appx_manifest_confirms_codex_identity(&manifest_xml) {
                        let bm_bytes = fs::read(&bm_path)?;
                        let bm_sha256 = sha256_hex(&bm_bytes);
                        let bm_xml = String::from_utf8(bm_bytes.clone()).map_err(|_| {
                            WorkbenchError::precondition(
                                "商店源目录 AppxBlockMap.xml 不是有效的 UTF-8 文本。",
                            )
                        })?;
                        Some((bm_xml, bm_sha256, bm_bytes, publisher))
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };

        let trusted_bm_ref = verified_store_blockmap
            .as_ref()
            .map(|(xml, _, _, _)| (canonical_source.as_path(), xml.as_str()));
        let validated = validate_codex_portable_source_with_trusted_blockmap(
            &canonical_source,
            trusted_bm_ref,
        )?;
        Ok((validated, verified_store_blockmap))
    }

    /// Strictly read-only search for a live, package-level verified official Windows Store
    /// `OpenAI.Codex` package whose `AppxBlockMap.xml` matches `install_root/AppxBlockMap.xml`
    /// byte-for-byte. Searches BOTH `PathGuard` read-only roots AND direct OS Store roots
    /// (`adapter_codex::discover_codex_msix_store_roots()`) so a default portable copy never
    /// shadows the live official Store package. Performs ZERO disk writes.
    pub(super) fn find_verified_matching_store_blockmap_readonly(
        &self,
        install_root: &Path,
        sig_verifier: &dyn SignatureVerifier,
    ) -> Result<Option<(PathBuf, String, String, String)>, WorkbenchError> {
        let local_bm = install_root.join("AppxBlockMap.xml");
        if !local_bm.is_file() || is_symlink_or_reparse(&local_bm).unwrap_or(true) {
            return Ok(None);
        }
        let local_bm_bytes = fs::read(&local_bm)?;
        let local_bm_sha = sha256_hex(&local_bm_bytes);
        let Ok(local_bm_xml) = String::from_utf8(local_bm_bytes) else {
            return Ok(None);
        };

        let mut candidate_store_roots: Vec<PathBuf> = Vec::new();
        let mut push_candidate = |p: PathBuf| {
            if !candidate_store_roots.iter().any(|existing| existing == &p) {
                candidate_store_roots.push(p);
            }
        };
        for det in self.path_guard.snapshot_roots() {
            if det.app == "codex" && det.read_only {
                push_candidate(det.path);
            }
        }
        let default_verifier = self.signature_verifier_for("codex");
        for store_root in sig_verifier.discover_store_package_roots("OpenAI.Codex") {
            push_candidate(store_root);
        }
        for store_root in default_verifier.discover_store_package_roots("OpenAI.Codex") {
            push_candidate(store_root);
        }
        for store_root in adapter_codex::discover_codex_msix_store_roots() {
            push_candidate(store_root);
        }

        for store_root in candidate_store_roots {
            let Ok(canonical_store) = store_root.canonicalize() else {
                continue;
            };
            let store_manifest = canonical_store.join("AppxManifest.xml");
            let store_bm = canonical_store.join("AppxBlockMap.xml");
            if !store_manifest.is_file()
                || !store_bm.is_file()
                || is_symlink_or_reparse(&store_manifest).unwrap_or(true)
                || is_symlink_or_reparse(&store_bm).unwrap_or(true)
            {
                continue;
            }
            let Ok(manifest_xml) = fs::read_to_string(&store_manifest) else {
                continue;
            };
            if !appx_manifest_confirms_codex_identity(&manifest_xml) {
                continue;
            }
            let verified_pub = match sig_verifier
                .verify_store_package_provenance(&canonical_store, "OpenAI.Codex")
            {
                electron_state::CodeSignatureStatus::VerifiedOfficial { publisher } => {
                    Some(publisher)
                }
                _ => match default_verifier
                    .verify_store_package_provenance(&canonical_store, "OpenAI.Codex")
                {
                    electron_state::CodeSignatureStatus::VerifiedOfficial { publisher } => {
                        Some(publisher)
                    }
                    _ => None,
                },
            };
            let Some(publisher) = verified_pub else {
                continue;
            };
            let Ok(store_bm_bytes) = fs::read(&store_bm) else {
                continue;
            };
            if sha256_hex(&store_bm_bytes).eq_ignore_ascii_case(&local_bm_sha) {
                return Ok(Some((
                    canonical_store,
                    local_bm_xml,
                    local_bm_sha,
                    publisher,
                )));
            }
        }
        Ok(None)
    }

    /// Safely backfill `<shared_state>/<root_id>/store-provenance.json` for a legacy (pre-provenance,
    /// e.g. `287e3b8`) Store portable clone that has a copied `AppxBlockMap.xml` on disk but no
    /// out-of-band provenance record yet.
    ///
    /// Strictly refuses to trust the local `AppxBlockMap.xml` on its own: ONLY writes provenance
    /// when a live, package-level verified official Store `OpenAI.Codex` package on this machine
    /// has a byte-for-byte SHA-256 identical `AppxBlockMap.xml`!
    pub(super) fn try_backfill_legacy_store_provenance_under_lock(
        &self,
        phase_guard: &crate::operation_guard::OperationPhaseGuard<'_>,
        lock: &TargetLockGuard,
        target: &InstallTargetFiles,
        sig_verifier: &dyn SignatureVerifier,
    ) -> Result<bool, WorkbenchError> {
        if target.app != "codex" {
            return Ok(false);
        }
        let prov_path =
            electron_state::store_provenance_path_for_state_dir(lock.install_state_dir());
        if prov_path.exists() {
            return Ok(false);
        }
        let Some((canonical_store, _, local_bm_sha, publisher)) = self
            .find_verified_matching_store_blockmap_readonly(&target.install_root, sig_verifier)?
        else {
            return Ok(false);
        };
        let record = electron_state::StoreProvenanceRecord {
            schema_version: 1,
            root_id: lock.root_id().to_string(),
            app: "codex".into(),
            source_root: canonical_store.display().to_string(),
            blockmap_sha256: local_bm_sha,
            verified_publisher: publisher,
            recorded_at: chrono::Utc::now().to_rfc3339(),
        };
        phase_guard.checkpoint()?;
        // This atomic metadata repair has its own quit guard. The subsequent patch still
        // needs a cancellable Preparing phase through bundle signing and verification.
        let _backfill = self.operation_tracker.enter(
            "codex-provenance-backfill",
            &lock.owner().tx_id,
            OperationPhase::Committing,
        );
        electron_state::write_store_provenance(lock, &record)?;
        Ok(true)
    }

    /// Clone a read-only Windows MSIX / Store (or standard) Codex installation into a
    /// user-writable portable directory under `TargetLockGuard`, persisting registration in
    /// `registered-installations.json`, updating `PathGuard`, and writing an idempotent audit entry.
    pub fn prepare_codex_portable_copy(
        &self,
        source_root: &Path,
        dest_root: &Path,
        probe: &dyn ProcessProbe,
    ) -> Result<CodexPortableCloneReport, WorkbenchError> {
        let report = self.prepare_codex_portable_copy_with_fault(
            source_root,
            dest_root,
            probe,
            PortableCopyFault::None,
        )?;
        if crate::claude_protocol::read_client_track(&self.shared_state, "codex").as_deref()
            == Some("system")
        {
            crate::claude_protocol::write_client_track(&self.shared_state, "codex", "portable")?;
        }
        Ok(report)
    }

    /// Same as `prepare_codex_portable_copy`, with an injectable crash point for
    /// interrupted-staging and post-publish recovery tests.
    pub fn prepare_codex_portable_copy_with_fault(
        &self,
        source_root: &Path,
        dest_root: &Path,
        probe: &dyn ProcessProbe,
        fault: PortableCopyFault,
    ) -> Result<CodexPortableCloneReport, WorkbenchError> {
        self.prepare_codex_portable_copy_with_hooks(source_root, dest_root, probe, fault, None)
    }

    /// Upgrade an existing registered/managed Codex portable copy in-place from a verified
    /// Windows Store installation using atomic two-generation replacement (`OldMovedAside` -> `NewPublished`).
    /// Never overwrites an arbitrary unmanaged non-empty directory.
    pub fn sync_codex_portable_from_store_root(
        &self,
        source_root: &Path,
        dest_root: &Path,
        probe: &dyn ProcessProbe,
    ) -> Result<CodexPortableCloneReport, WorkbenchError> {
        self.prepare_or_sync_codex_portable_with_hooks(
            source_root,
            dest_root,
            probe,
            PortableCopyFault::None,
            None,
            true,
        )
    }

    /// Same as `prepare_codex_portable_copy_with_fault`, additionally allowing a deterministic
    /// mid-copy hook (`mid_copy_hook(payload_root)`) to test rejection of mixed-version copies
    /// when a writable source directory changes while non-core files (DLL/PAK) are being copied.
    pub fn prepare_codex_portable_copy_with_hooks(
        &self,
        source_root: &Path,
        dest_root: &Path,
        probe: &dyn ProcessProbe,
        fault: PortableCopyFault,
        mid_copy_hook: Option<&MidCopyHook<'_>>,
    ) -> Result<CodexPortableCloneReport, WorkbenchError> {
        self.prepare_or_sync_codex_portable_with_hooks(
            source_root,
            dest_root,
            probe,
            fault,
            mid_copy_hook,
            false,
        )
    }

    fn prepare_or_sync_codex_portable_with_hooks(
        &self,
        source_root: &Path,
        dest_root: &Path,
        probe: &dyn ProcessProbe,
        fault: PortableCopyFault,
        mid_copy_hook: Option<&MidCopyHook<'_>>,
        allow_managed_upgrade: bool,
    ) -> Result<CodexPortableCloneReport, WorkbenchError> {
        let detected = self.path_guard.install_root(source_root)?;
        if detected.app != "codex" {
            return Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                "便携副本复制仅支持已扫描的 Codex 安装目录。",
            ));
        }
        let validated_dest = self.path_guard.validate_writable_destination(dest_root)?;

        // 1. Acquire TargetLock on the normalized destination path BEFORE touching the filesystem!
        let tx_id = tx_engine::next_tx_id("portable");
        let phase_guard =
            self.enter_install_operation("codex", &validated_dest, "codex-portable-clone", &tx_id)?;
        let lock = self.shared_state.try_acquire_lock(
            &validated_dest,
            &self.flavor_id,
            &tx_id,
            "codex-portable-clone",
        )?;

        let _parent_locks = installer::portable_publish::lock_publish_parents(
            &self.shared_state,
            &lock,
            self.codex_config_path.as_deref().and_then(Path::parent),
        )?;
        self.finalize_terminal_journals_under_lock(&lock, "portable-install-wal-finalize")?;
        installer::portable_publish::ensure_directory_publish_ready(&lock, &|| {
            phase_guard
                .transition(OperationPhase::Committing)
                .map_err(|_| installer::InstallerError::Cancelled)
        })?;

        let proc_report_src = if detected.read_only {
            crate::process_guard::check_app_processes_for_installer_launch(
                "codex",
                Some(&detected.path),
                probe,
            )
        } else {
            check_app_processes_for_target_with_probe("codex", Some(&detected.path), None, probe)
        };
        if let Some(blocked) = proc_report_src.into_blocking_error() {
            return Err(blocked);
        }
        let proc_report_dst = check_app_processes_for_target_with_probe(
            "codex",
            Some(lock.install_root()),
            None,
            probe,
        );
        if let Some(blocked) = proc_report_dst.into_blocking_error() {
            return Err(blocked);
        }

        // Finish the previous publication even when the Store has already replaced
        // its source. Only reuse the report for the same requested payload.
        let mut recovered = None;
        if lock
            .install_state_dir()
            .join("dir-publish.json")
            .try_exists()?
        {
            phase_guard.transition(OperationPhase::Committing)?;
            recovered = self.recover_directory_generation(&lock)?.1;
        }
        if recovered.is_none() && staging_marker_path(&lock).try_exists()? {
            phase_guard.transition(OperationPhase::Committing)?;
            recovered = self.reconcile_existing_portable_staging(&lock)?;
        }
        if let Some(report) = recovered {
            // Recovery has already authenticated the published files against the
            // saved journal. The original AppxBlockMap may no longer be available.
            // Compare bytes only to decide whether this request needs a new clone.
            let root = checked_path(&detected.path)?;
            let payload = checked_path(&resolve_codex_payload_root(&root)?)?;
            let asar = checked_path(&payload.join("resources/app.asar"))?;
            let exe = adapter_codex::resolve_codex_main_exe(&root, &payload)
                .map(|path| file_sha256_hex(&checked_path(&path)?).map_err(WorkbenchError::from))
                .transpose()?;
            if checked_path(Path::new(&report.source_root))? == root
                && report.asar_sha256 == file_sha256_hex(&asar)?
                && report.exe_sha256 == exe
                && report.unpacked_tree_digest == asar_core::compute_unpacked_tree_digest(&asar)?
            {
                return Ok(report);
            }
            if !allow_managed_upgrade {
                return Err(WorkbenchError::precondition(
                    "已恢复上次 Codex 便携副本。本次来源不同，请选择其他目录或更新已登记的副本。",
                ));
            }
        }

        let canonical_dest = lock.install_root().to_path_buf();
        let mut had_previous_install = false;
        let mut previous_old_fingerprint: Option<String> = None;
        let dest_existed_empty = if canonical_dest.try_exists()? {
            if !canonical_dest.is_dir() {
                return Err(WorkbenchError::new(
                    ErrorCode::PreconditionFailed,
                    format!("目标便携路径已存在且不是目录: {}", canonical_dest.display()),
                ));
            }
            if fs::read_dir(&canonical_dest)?.next().is_some() {
                if !allow_managed_upgrade {
                    return Err(WorkbenchError::new(
                        ErrorCode::PreconditionFailed,
                        format!("目标便携目录非空，已拒绝覆盖: {}", canonical_dest.display()),
                    ));
                }
                let dest_key = normalize_registry_key(&canonical_dest.display().to_string());
                let is_managed = self.list_managed_installations()?.iter().any(|r| {
                    r.app_id.eq_ignore_ascii_case("codex")
                        && normalize_registry_key(&r.install_root.display().to_string()) == dest_key
                }) || self
                    .load_registered_portable_installations_checked()?
                    .iter()
                    .any(|r| {
                        r.app.eq_ignore_ascii_case("codex")
                            && normalize_registry_key(&r.install_root) == dest_key
                    });
                if !is_managed {
                    return Err(WorkbenchError::new(
                        ErrorCode::PreconditionFailed,
                        format!(
                            "目标便携目录非空且未登记为受管 Codex 副本，已拒绝覆盖: {}",
                            canonical_dest.display()
                        ),
                    ));
                }
                had_previous_install = true;
                previous_old_fingerprint =
                    Some(installer::compute_dir_tree_fingerprint(&canonical_dest)?);
                false
            } else {
                true
            }
        } else {
            false
        };

        // 3. Verify official Store provenance (if present) FIRST, then validate source integrity
        //    (including mandatory launchable GUI executable) and zero directory overlap.
        //    Store `AppxBlockMap.xml` unpacked-PE verification is ONLY authorized when `sig_verifier`
        //    returns `VerifiedOfficial` AND `AppxManifest.xml` confirms `OpenAI.Codex`!
        let sig_verifier = self.signature_verifier_for("codex");
        let (validated_source, verified_store_blockmap) =
            self.validate_codex_source_with_signature(&detected.path, sig_verifier.as_ref())?;
        if had_previous_install {
            crate::store_upgrade::ensure_no_portable_downgrade(
                &canonical_dest,
                &validated_source.app_version,
            )?;
        }
        let canonical_source = &validated_source.canonical_source;
        let canonical_payload = &validated_source.payload_root;
        if canonical_dest.starts_with(canonical_source)
            || canonical_source.starts_with(&canonical_dest)
            || canonical_dest.starts_with(canonical_payload)
            || canonical_payload.starts_with(&canonical_dest)
        {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "便携副本目标目录不能与源安装目录重叠或相互包含。",
            ));
        }

        // 4. Create a same-volume sibling staging directory (NEVER write partial files into dest_root).
        let dest_parent = canonical_dest.parent().ok_or_else(|| {
            WorkbenchError::new(
                ErrorCode::UnsafePath,
                format!("无法确定目标便携目录的父目录: {}", canonical_dest.display()),
            )
        })?;
        if !dest_parent.try_exists()? {
            phase_guard.transition(OperationPhase::Committing)?;
            create_synced_directories(dest_parent)?;
        }
        let canonical_dest = checked_path(&canonical_dest)?;
        let staging_dir = tx_scoped_sibling_path(&canonical_dest, &tx_id, "new");
        let marker_path = lock.install_state_dir().join("dir-publish.json");
        let expected_digest = validated_source.expected_digest();
        let payload = StoreClonePayload {
            recorded_at: chrono::Utc::now(),
            source_root: detected.path.display().to_string(),
            payload_root: canonical_payload.display().to_string(),
            header_sha256: expected_digest.asar_header_sha256.clone(),
            exe_sha256: expected_digest.exe_sha256.clone(),
            unpacked_tree_digest: expected_digest.unpacked_tree_digest.clone(),
            copied_file_count: 0,
            verified_credential: verified_store_blockmap
                .as_ref()
                .map(|(_, sha, _, publisher)| VerifiedStoreCredential {
                    blockmap_sha256: sha.clone(),
                    publisher: publisher.clone(),
                }),
        };
        let mut journal = DirPublishJournal {
            schema_version: 2,
            publish_kind: Some(PublishKind::StoreClone {
                provenance_payload: payload,
            }),
            tx_id: tx_id.clone(),
            install_id: format!("codex-portable-{}", &lock.root_id()[..12]),
            app_id: "codex".into(),
            version: validated_source.app_version.clone(),
            artifact_sha256: expected_digest.asar_sha256.clone(),
            provenance: installer::ManifestProvenance::UserSuppliedLocal {
                source_path: detected.path.clone(),
                manifest_sha256: expected_digest.asar_sha256.clone(),
            },
            phase: DirPublishPhase::Staging,
            dest_root: canonical_dest.display().to_string(),
            staging_dir: staging_dir.display().to_string(),
            old_backup_dir: tx_scoped_sibling_path(&canonical_dest, &tx_id, "old")
                .display()
                .to_string(),
            had_previous_install,
            previous_old_fingerprint,
            expected_new_fingerprint: None,
            record_persisted: false,
            audit_committed: false,
            preserved_user_files_dir: None,
            verified_store_credential: None,
        };
        phase_guard.transition(OperationPhase::Committing)?;
        installer::portable_publish::begin_directory_staging(&lock, &journal)?;

        // Snapshot EVERY regular file's SHA-256 (including DLLs, PAKs, ASAR, EXE) BEFORE copying,
        // so any concurrent source upgrade during copy is detected and rejected instead of
        // producing a mixed-version directory!
        let pre_copy_hashes = match snapshot_files(canonical_payload) {
            Ok(v) => v,
            Err(err) => {
                cleanup_owned_staging(&staging_dir, &marker_path);
                return Err(err);
            }
        };

        let copy_and_verify: Result<
            (usize, adapter_codex::VerifiedCodexDestination, String),
            WorkbenchError,
        > = (|| {
            // Verify pre-copy snapshot agrees with `validate_codex_portable_source` on core files.
            let rel_asar = PathBuf::from("resources").join("app.asar");
            if pre_copy_hashes.get(&rel_asar).map(String::as_str)
                != Some(expected_digest.asar_sha256.as_str())
            {
                return Err(WorkbenchError::new(
                    ErrorCode::PreconditionFailed,
                    "复制开始前检测到源目录 app.asar 已发生变化，已中止复制。",
                ));
            }
            let exe_rel = validated_source
                .exe_path
                .strip_prefix(canonical_payload)
                .map_err(|_| {
                    WorkbenchError::new(ErrorCode::UnsafePath, "无法定位源目录 Codex.exe 相对路径")
                })?;
            if pre_copy_hashes.get(exe_rel).map(String::as_str)
                != Some(expected_digest.exe_sha256.as_str())
            {
                return Err(WorkbenchError::new(
                    ErrorCode::PreconditionFailed,
                    "复制开始前检测到源目录 Codex.exe 已发生变化，已中止复制。",
                ));
            }

            copy_verified_tree(
                canonical_payload,
                &staging_dir,
                &pre_copy_hashes,
                mid_copy_hook,
            )?;

            // ONLY when the source passed official Windows Store verification, preserve the exact
            // verified `AppxBlockMap.xml` bytes (bound by `expected_blockmap_sha256` -> `store-provenance.json`)
            // so Store-resigned unpacked PE binaries remain cryptographically verifiable after cloning.
            if let Some((_, _, ref bm_bytes, _)) = verified_store_blockmap {
                let dst_blockmap = staging_dir.join("AppxBlockMap.xml");
                if !dst_blockmap.exists() {
                    tx_engine::write_synced_bytes(&dst_blockmap, bm_bytes)?;
                }
            }

            let trusted_stage_bm = verified_store_blockmap
                .as_ref()
                .map(|(bm_xml, _, _, _)| (staging_dir.as_path(), bm_xml.as_str()));
            let verified = verify_codex_portable_destination_with_trusted_blockmap(
                &staging_dir,
                &expected_digest,
                trusted_stage_bm,
            )?;
            adapter_codex::plan_codex_portable_launch_with_process_env(&staging_dir).map_err(
                |e| {
                    WorkbenchError::from(e)
                        .context("便携副本未满足启动前提（已中止发布并清理暂存）")
                },
            )?;

            installer::portable_publish::write_owned_files_manifest(&staging_dir)?;
            let published_tree_digest = installer::compute_dir_tree_fingerprint(&staging_dir)?;
            Ok((pre_copy_hashes.len(), verified, published_tree_digest))
        })();

        let (copied_file_count, _, published_tree_digest) = match copy_and_verify {
            Ok(v) => v,
            Err(err) => {
                cleanup_owned_staging(&staging_dir, &marker_path);
                return Err(err);
            }
        };

        if let Some(PublishKind::StoreClone { provenance_payload }) = &mut journal.publish_kind {
            provenance_payload.copied_file_count = copied_file_count;
        }
        journal.expected_new_fingerprint = Some(published_tree_digest);
        write_atomic_json(&marker_path, &journal, &tx_id)?;

        let directory_fault = match fault {
            PortableCopyFault::None => DirPublishFault::None,
            PortableCopyFault::AfterStagingBeforePublish => DirPublishFault::AfterStagingBeforeSwap,
            PortableCopyFault::AfterRenameBeforePublishedMarker => {
                DirPublishFault::AfterNewRenamedBeforeNewPublishedJournal
            }
            PortableCopyFault::AfterPublishBeforeAudit => {
                DirPublishFault::AfterNewPublishedBeforeAudit
            }
        };
        let report = std::cell::RefCell::new(None);
        let finish =
            |lk: &TargetLockGuard, jrn: &DirPublishJournal, payload: &StoreClonePayload| {
                phase_guard
                    .transition(OperationPhase::Finishing)
                    .map_err(|e| installer::InstallerError::Hook(Box::new(e)))?;
                let value = self
                    .finalize_store_publish(lk, jrn, payload)
                    .map_err(|e| installer::InstallerError::Hook(Box::new(e)))?;
                *report.borrow_mut() = Some(value);
                Ok(())
            };
        publish_prepared_generation(
            &self.shared_state,
            &lock,
            journal,
            dest_existed_empty,
            &self.audit_store,
            PublishHooks {
                store_finalize: Some(&finish),
                ..Default::default()
            },
            directory_fault,
        )?;
        report
            .into_inner()
            .ok_or_else(|| WorkbenchError::precondition("发布完成后缺少便携副本校验报告"))
    }
}
