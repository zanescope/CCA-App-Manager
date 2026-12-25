//! Claude Desktop Windows Store MSIX / read-only install portable copy coordinator.
//!
//! Generalizes CCA's portable Store clone architecture from Codex to Claude Desktop:
//! - Validates `Claude.exe` + `resources/app.asar` + optional `resources/ion-dist.asar`
//!   (supporting both flat `resources/` and MSIX nested `app/resources/` layouts).
//! - Rejects symlinks/reparse points across source and destination trees.
//! - Verifies `AppxManifest.xml` Claude identity (`Name="Claude"`) and Store package
//!   provenance when cloning from a Store package root.
//! - Stages onto the same volume, verifies copied SHA-256 digests + `Claude.exe` PE ASAR
//!   integrity match, publishes atomically, registers in `registered-installations.json`
//!   with `secondary_asar` (`ion-dist.asar`), and writes a durable audit record.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use fs_guard::is_symlink_or_reparse;
use installer::portable_publish::{
    publish_prepared_generation, recover_dir_publish_with_hooks, DirPublishFault,
    DirPublishJournal, DirPublishPhase, PublishHooks, PublishKind, StoreClonePayload,
    VerifiedStoreCredential,
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use tx_engine::{checked_path, file_sha256_hex, write_atomic_json};

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ClaudePortableCloneReport {
    pub source_root: String,
    pub payload_root: String,
    pub dest_root: String,
    pub primary_asar_path: String,
    pub secondary_asar_path: Option<String>,
    pub exe_path: String,
    pub app_version: String,
    pub copied_file_count: usize,
    pub primary_asar_sha256: String,
    pub secondary_asar_sha256: Option<String>,
    pub exe_sha256: String,
    pub store_provenance_verified: bool,
}

/// Default writable portable directory for cloned Windows Store Claude Desktop copies.
pub fn default_claude_portable_dir() -> Option<PathBuf> {
    directories::UserDirs::new().map(|dirs| dirs.home_dir().join(".claude").join("portable-app"))
}

fn appx_manifest_confirms_claude_identity(manifest_xml: &str) -> bool {
    let lower = manifest_xml.to_ascii_lowercase();
    let Some(pos) = lower.find("<identity") else {
        return false;
    };
    let Some(end) = lower[pos..].find('>') else {
        return false;
    };
    let tag = &lower[pos..=pos + end];
    tag.contains("name=\"claude\"")
}

fn extract_manifest_version(manifest_xml: &str) -> Option<String> {
    let lower = manifest_xml.to_ascii_lowercase();
    let pos = lower.find("<identity")?;
    let end = lower[pos..].find('>')?;
    let tag = &manifest_xml[pos..=pos + end];
    let lower_tag = &lower[pos..=pos + end];
    let v_pos = lower_tag.find("version=\"")?;
    let rest = &tag[v_pos + "version=\"".len()..];
    let q_end = rest.find('"')?;
    let ver = rest[..q_end].trim();
    (!ver.is_empty()).then(|| ver.to_string())
}

struct ClaudeLayout {
    payload_root: PathBuf,
    exe_path: PathBuf,
    primary_asar: PathBuf,
    secondary_asar: Option<PathBuf>,
}

#[derive(PartialEq, Eq)]
struct ClaudeDigests {
    primary: String,
    secondary: Option<String>,
    exe: String,
}

impl ClaudeLayout {
    fn digests(&self) -> Result<ClaudeDigests, WorkbenchError> {
        Ok(ClaudeDigests {
            primary: file_sha256_hex(&self.primary_asar)?,
            secondary: self
                .secondary_asar
                .as_deref()
                .map(file_sha256_hex)
                .transpose()?,
            exe: file_sha256_hex(&self.exe_path)?,
        })
    }
}

fn resolve_claude_payload_layout(root: &Path) -> Result<ClaudeLayout, WorkbenchError> {
    let candidates = [root.join("app"), root.to_path_buf()];
    for payload in candidates {
        for dir in [&payload, &payload.join("resources")] {
            if dir.try_exists()? && is_symlink_or_reparse(dir)? {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    "Claude 应用或资源目录为符号链接或重解析点，已拒绝克隆。",
                ));
            }
        }
        let exe = payload.join("Claude.exe");
        let primary = payload.join("resources").join("app.asar");
        if exe.is_file()
            && primary.is_file()
            && !is_symlink_or_reparse(&exe).unwrap_or(true)
            && !is_symlink_or_reparse(&primary).unwrap_or(true)
        {
            let secondary = payload.join("resources").join("ion-dist.asar");
            let secondary_asar = if secondary.is_file() {
                if is_symlink_or_reparse(&secondary).unwrap_or(true) {
                    return Err(WorkbenchError::new(
                        ErrorCode::UnsafePath,
                        "Claude ion-dist.asar 为符号链接或重解析点，已拒绝克隆。",
                    ));
                }
                Some(secondary)
            } else {
                None
            };
            return Ok(ClaudeLayout {
                payload_root: payload,
                exe_path: exe,
                primary_asar: primary,
                secondary_asar,
            });
        }
    }
    Err(WorkbenchError::precondition(format!(
        "源目录 {} 中未找到有效的 Claude Desktop 结构（缺少 Claude.exe 或 resources/app.asar）。",
        root.display()
    )))
}

fn normalize_claude_path_key(raw: &str) -> String {
    let normalized = raw.replace('\\', "/");
    let stripped = normalized.strip_prefix("//?/").unwrap_or(&normalized);
    #[cfg(windows)]
    {
        stripped.trim_end_matches('/').to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        stripped.trim_end_matches('/').to_string()
    }
}

fn detect_claude_app_version_in_root(root: &Path) -> Option<String> {
    let layout = resolve_claude_payload_layout(root).ok()?;
    let primary_str = layout.primary_asar.to_string_lossy().into_owned();
    let root_str = root.to_string_lossy().into_owned();
    crate::scan::detect_local_app_version(Some(&primary_str), Some(&root_str))
}

use crate::download::{InstallStepStatus, PortableHandoff};

impl OperationCoordinator {
    /// Clone a read-only Windows Store MSIX (or installer) Claude Desktop directory into a
    /// writable managed portable directory, verify dual-ASAR + `Claude.exe` SHA-256 digests,
    /// register it persistently with `secondary_asar`, and write a durable audit entry.
    pub fn prepare_claude_portable_copy(
        &self,
        source_root: &Path,
        dest_root: Option<&Path>,
        probe: &dyn ProcessProbe,
    ) -> Result<ClaudePortableCloneReport, WorkbenchError> {
        self.clone_or_sync_claude_portable(source_root, dest_root, false, probe)
    }

    /// Atomically sync an existing registered Claude portable copy from an upgraded Windows Store
    /// Claude installation root, refusing downgrades or overwrites of unregistered directories.
    pub fn sync_claude_portable_from_store_root(
        &self,
        source_root: &Path,
        dest_root: &Path,
        probe: &dyn ProcessProbe,
    ) -> Result<ClaudePortableCloneReport, WorkbenchError> {
        self.clone_or_sync_claude_portable(source_root, Some(dest_root), true, probe)
    }

    /// Only an explicit portable update may synchronize a Store installation.
    /// Re-discover both endpoints here instead of trusting a path from the webview.
    pub fn sync_claude_portable_from_store(
        &self,
        expected_version: &str,
        probe: &dyn ProcessProbe,
    ) -> Result<String, WorkbenchError> {
        let (version, root) = crate::scan::discover_store_claude_msix_installation(self)
            .ok_or_else(|| {
                WorkbenchError::precondition("未找到可核对的 Claude 商店版，请重新扫描。")
            })?;
        if version != expected_version {
            return Err(WorkbenchError::precondition(
                "Claude 商店版已变化，请重新选择。",
            ));
        }
        let verifier = self.signature_verifier_for("claude");
        let result = self.sync_existing_claude_portable_after_store_upgrade(
            &root,
            &version,
            verifier.as_ref(),
            probe,
        )?;
        if result.sync != InstallStepStatus::Completed {
            return Err(WorkbenchError::precondition(result.note.unwrap_or_else(
                || "未找到可更新的 Claude 便携副本，请重新扫描。".into(),
            )));
        }
        Ok(result
            .note
            .unwrap_or_else(|| format!("Claude 便携副本已更新至 v{version}。")))
    }

    /// If the user already has a registered Claude portable copy whose version is strictly older
    /// than the newly upgraded Windows Store original, atomically sync it and re-apply
    /// localization if it was previously localized.
    pub(crate) fn sync_existing_claude_portable_after_store_upgrade(
        &self,
        new_store_root: &Path,
        new_store_version: &str,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<PortableHandoff, WorkbenchError> {
        let Some(existing_portable) = self
            .load_registered_portable_installations_checked()?
            .into_iter()
            .rev()
            .find(|e| e.app.eq_ignore_ascii_case("claude") && Path::new(&e.install_root).is_dir())
        else {
            return Ok(PortableHandoff::default());
        };
        let portable_root = PathBuf::from(&existing_portable.install_root);
        self.require_active_root("claude", &portable_root)?;
        let portable_ver = detect_claude_app_version_in_root(&portable_root);
        let needs_sync = match portable_ver.as_deref() {
            Some(pv) => matches!(
                crate::store_upgrade::compare_dotted_versions(pv, new_store_version),
                Some(std::cmp::Ordering::Less)
            ),
            None => false,
        };
        if !needs_sync {
            return Ok(PortableHandoff::default());
        }

        let portable_target_before = InstallTargetFiles {
            app: "claude".into(),
            install_root: portable_root.clone(),
            primary_asar: PathBuf::from(&existing_portable.primary_asar),
            secondary_asar: existing_portable.secondary_asar.as_ref().map(PathBuf::from),
            exe_path: existing_portable.exe_path.as_ref().map(PathBuf::from),
            explicit_app_version: None,
        };
        let language = self.handoff_language(&portable_target_before, sig_verifier);

        let _ = self
            .path_guard
            .register_read_only_root("claude", new_store_root);
        match self.sync_claude_portable_from_store_root(new_store_root, &portable_root, probe) {
            Ok(sync_report) => {
                if let Some((locale, _)) = language {
                    let synced_target = InstallTargetFiles {
                        app: "claude".into(),
                        install_root: PathBuf::from(&sync_report.dest_root),
                        primary_asar: PathBuf::from(&sync_report.primary_asar_path),
                        secondary_asar: sync_report.secondary_asar_path.map(PathBuf::from),
                        exe_path: (!sync_report.exe_path.is_empty())
                            .then(|| PathBuf::from(&sync_report.exe_path)),
                        explicit_app_version: None,
                    };
                    let loc_tx_id = tx_engine::next_tx_id("claude-store-handoff-loc");
                    match self.execute_guarded_claude_localize(
                        &synced_target,
                        &ClaudeLocalizeOptions {
                            locale,
                            override_pack_dir: None,
                        },
                        &loc_tx_id,
                        sig_verifier,
                        probe,
                    ) {
                        Ok(_) => Ok(PortableHandoff {
                            sync: InstallStepStatus::Completed,
                            localization: InstallStepStatus::Completed,
                            note: Some(
                                "同时已同步更新本机既有 Claude 便携副本并重新应用汉化增强。".into(),
                            ),
                        }),
                        Err(err) => {
                            if self
                                .discover_pending(&synced_target.install_root)?
                                .iter()
                                .any(|j| j.state.is_unresolved())
                            {
                                return Err(err);
                            }
                            Ok(PortableHandoff {
                                sync: InstallStepStatus::Completed,
                                localization: InstallStepStatus::Failed,
                                note: Some(format!(
                                "同时已同步更新本机既有 Claude 便携副本，但自动汉化未完成，可手动点击「一键汉化」重试（{}）。",
                                err.message
                            ))})
                        }
                    }
                } else {
                    Ok(PortableHandoff {
                        sync: InstallStepStatus::Completed,
                        note: Some(
                            "同时已同步更新本机既有 Claude 便携副本，保持两边版本一致。".into(),
                        ),
                        ..Default::default()
                    })
                }
            }
            Err(err) => Ok(PortableHandoff {
                sync: InstallStepStatus::Failed,
                note: Some(format!(
                    "微软商店原版已升级，但同步既有 Claude 便携副本未完成：{}",
                    err.message
                )),
                ..Default::default()
            }),
        }
    }

    fn clone_or_sync_claude_portable(
        &self,
        source_root: &Path,
        dest_root: Option<&Path>,
        allow_managed_upgrade: bool,
        probe: &dyn ProcessProbe,
    ) -> Result<ClaudePortableCloneReport, WorkbenchError> {
        if cfg!(target_os = "macos") {
            return Err(WorkbenchError::precondition(
                "macOS 不需要 MSIX 便携克隆；Claude.app 禁止重签注入以保护 Cowork 虚拟化权限。",
            ));
        }
        if is_symlink_or_reparse(source_root)? {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "Claude 源目录为符号链接或重解析点，已拒绝克隆。",
            ));
        }
        let canonical_source = source_root.canonicalize().map_err(|e| {
            WorkbenchError::precondition(format!(
                "无法访问 Claude 源目录 {}：{e}",
                source_root.display()
            ))
        })?;
        self.path_guard.validate_allowed(&canonical_source)?;
        if is_symlink_or_reparse(&canonical_source)? {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "Claude 源目录为符号链接或重解析点，已拒绝克隆。",
            ));
        }

        let src_layout = resolve_claude_payload_layout(&canonical_source)?;
        let manifest_path = canonical_source.join("AppxManifest.xml");
        let mut app_version = "portable".to_string();
        let mut store_provenance_verified = false;
        let mut verified_blockmap: Option<(String, String)> = None;
        if manifest_path.is_file() {
            if is_symlink_or_reparse(&manifest_path)? {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    "AppxManifest.xml 为符号链接或重解析点。",
                ));
            }
            let manifest_xml = fs::read_to_string(&manifest_path)?;
            if !appx_manifest_confirms_claude_identity(&manifest_xml) {
                return Err(WorkbenchError::precondition(
                    "源目录 AppxManifest.xml 身份与官方 Claude Desktop 不匹配。",
                ));
            }
            if let Some(ver) = extract_manifest_version(&manifest_xml) {
                app_version = ver;
            }
            let verifier = self.signature_verifier_for("claude");
            if let electron_state::CodeSignatureStatus::VerifiedOfficial { publisher } =
                verifier.verify_store_package_provenance(&canonical_source, "Claude")
            {
                store_provenance_verified = true;
                let bm_path = canonical_source.join("AppxBlockMap.xml");
                if bm_path.is_file() && !is_symlink_or_reparse(&bm_path)? {
                    let bm_sha = file_sha256_hex(&bm_path)?;
                    verified_blockmap = Some((bm_sha, publisher));
                }
            }
        }

        let dest = match dest_root {
            Some(p) => p.to_path_buf(),
            None => default_claude_portable_dir()
                .ok_or_else(|| WorkbenchError::precondition("无法推导默认 Claude 便携目录。"))?,
        };
        self.path_guard.validate_writable_destination(&dest)?;
        let checked_dest = checked_path(&dest)?;
        if installer::path_contains_or_equals(&checked_dest, &canonical_source)
            || installer::path_contains_or_equals(&canonical_source, &checked_dest)
        {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "Claude 源目录和便携目录不能重合或相互包含。",
            ));
        }
        let op_action = if allow_managed_upgrade {
            "claude-portable-sync"
        } else {
            "claude-portable-clone"
        };
        let tx_id = tx_engine::next_tx_id(op_action);
        let phase = self.enter_install_operation("claude", &checked_dest, op_action, &tx_id)?;
        let lock = self.shared_state.try_acquire_lock(
            &checked_dest,
            &self.flavor_id,
            &tx_id,
            op_action,
        )?;

        let protected = super::connections::claude_desktop_homes()
            .into_iter()
            .chain(super::connections::claude_code_home())
            .collect::<Vec<_>>();
        let _parents = installer::portable_publish::lock_publish_parents(
            &self.shared_state,
            &lock,
            protected.iter().map(PathBuf::as_path),
        )?;
        self.finalize_terminal_journals_under_lock(&lock, "claude-portable-wal-finalize")?;
        installer::portable_publish::ensure_directory_publish_ready(&lock, &|| {
            phase
                .transition(OperationPhase::Committing)
                .map_err(|_| installer::InstallerError::Cancelled)
        })?;
        // Refuse while target Claude user processes are running in source or destination.
        // Ignore the WindowsApps LocalSystem `CoworkVMService` on read-only Store sources since
        // reading Store files and writing into `~/.claude/portable-app` do not collide with it.
        let proc_report_src = crate::process_guard::check_app_processes_for_installer_launch(
            "claude",
            Some(&canonical_source),
            probe,
        );
        if let Some(blocked) = proc_report_src.into_blocking_error() {
            return Err(blocked);
        }
        let proc_report_dst =
            check_app_processes_for_target_with_probe("claude", Some(&checked_dest), None, probe);
        if let Some(blocked) = proc_report_dst.into_blocking_error() {
            return Err(blocked);
        }

        let marker = lock.install_state_dir().join("dir-publish.json");
        if marker.try_exists()? {
            phase.transition(OperationPhase::Committing)?;
            if let Some(report) = self.recover_claude_publish(&lock)? {
                // Completing a previous transaction does not prove that this request
                // installed its selected release, even if the source path was reused.
                let requested = src_layout.digests()?;
                if Path::new(&report.source_root) == canonical_source
                    && report.app_version == app_version
                    && report.primary_asar_sha256 == requested.primary
                    && report.secondary_asar_sha256 == requested.secondary
                    && report.exe_sha256 == requested.exe
                {
                    return Ok(report);
                }
                if !allow_managed_upgrade {
                    return Err(WorkbenchError::precondition(
                        "已恢复上次 Claude 便携副本。本次来源不同，请选择其他目录或更新已登记的副本。",
                    ));
                }
            }
        }
        let install_id = format!("claude-portable-{}", &lock.root_id()[..12]);
        installer::verify_managed_install_binding(
            &self.shared_state,
            &install_id,
            "claude",
            installer::CatalogAppKind::Desktop,
            installer::InstallerKind::PortableZip,
            &checked_dest,
            None,
            None,
        )?;
        let had_previous_install = checked_dest.try_exists()?;
        if had_previous_install {
            if !allow_managed_upgrade {
                return Err(WorkbenchError::precondition(format!(
                    "目标 Claude 便携目录 {} 已存在，请先移除或选择空目录。",
                    checked_dest.display()
                )));
            }
            if !checked_dest.is_dir() {
                return Err(WorkbenchError::precondition(format!(
                    "目标 Claude 便携路径已存在且不是目录：{}",
                    checked_dest.display()
                )));
            }
            let dest_key = normalize_claude_path_key(&checked_dest.display().to_string());
            let is_registered = self
                .load_registered_portable_installations_checked()?
                .iter()
                .any(|entry| {
                    entry.app.eq_ignore_ascii_case("claude")
                        && normalize_claude_path_key(&entry.install_root) == dest_key
                });
            if !is_registered {
                return Err(WorkbenchError::precondition(format!(
                    "目标目录 {} 未登记为受管 Claude 便携副本，已拒绝覆盖。",
                    checked_dest.display()
                )));
            }
            // Compare the Electron releases on both sides. The MSIX wrapper can have
            // an unrelated version, including one newer than a downgraded payload.
            let current = resolve_claude_payload_layout(&checked_dest)?;
            let version = |layout: &ClaudeLayout| {
                asar_core::open_header(&layout.primary_asar)
                    .ok()?
                    .extract_package_version()
            };
            let order = version(&current)
                .zip(version(&src_layout))
                .and_then(|(old, new)| installer::compare_dotted_versions(&old, &new));
            if !matches!(
                order,
                Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
            ) {
                return Err(WorkbenchError::precondition(
                    "Claude 应用版本较低或无法核对，已保留当前便携副本。",
                ));
            }
        }

        // Verify source Claude.exe embedded PE ASAR integrity hash matches app.asar (and ion-dist.asar).
        let primary_header_sha = asar_core::open_header(&src_layout.primary_asar)?.header_sha256();
        {
            let bytes = fs::read(&src_layout.exe_path)?;
            for (name, hash) in [
                ("app.asar", Some(primary_header_sha.clone())),
                (
                    "ion-dist.asar",
                    src_layout
                        .secondary_asar
                        .as_deref()
                        .map(asar_core::open_header)
                        .transpose()?
                        .map(|asar| asar.header_sha256()),
                ),
            ] {
                let Some(hash) = hash else { continue };
                if asar_core::read_embedded_asar_hash_bytes(&bytes, name)
                    .is_ok_and(|embedded| !embedded.eq_ignore_ascii_case(&hash))
                {
                    return Err(WorkbenchError::new(
                        ErrorCode::IntegrityMismatch,
                        format!("源目录 Claude.exe 内嵌 {name} 完整性哈希与当前 {name} 不一致，已中止克隆。"),
                    ));
                }
            }
        }
        let source_digests = src_layout.digests()?;

        let staging = tx_scoped_sibling_path(&checked_dest, &tx_id, "new");
        let old = tx_scoped_sibling_path(&checked_dest, &tx_id, "old");
        let mut journal = DirPublishJournal {
            schema_version: 2,
            publish_kind: Some(PublishKind::StoreClone {
                provenance_payload: StoreClonePayload {
                    recorded_at: chrono::Utc::now(),
                    source_root: canonical_source.display().to_string(),
                    payload_root: src_layout.payload_root.display().to_string(),
                    header_sha256: primary_header_sha,
                    exe_sha256: source_digests.exe.clone(),
                    unpacked_tree_digest: None,
                    copied_file_count: 0,
                    verified_credential: verified_blockmap.map(|(blockmap_sha256, publisher)| {
                        VerifiedStoreCredential {
                            blockmap_sha256,
                            publisher,
                        }
                    }),
                },
            }),
            tx_id: tx_id.clone(),
            install_id,
            app_id: "claude".into(),
            version: app_version,
            artifact_sha256: source_digests.primary.clone(),
            provenance: installer::ManifestProvenance::UserSuppliedLocal {
                source_path: canonical_source.clone(),
                manifest_sha256: source_digests.primary.clone(),
            },
            phase: DirPublishPhase::Staging,
            dest_root: checked_dest.display().to_string(),
            staging_dir: staging.display().to_string(),
            old_backup_dir: old.display().to_string(),
            had_previous_install,
            previous_old_fingerprint: had_previous_install
                .then(|| installer::compute_dir_tree_fingerprint(&checked_dest))
                .transpose()?,
            expected_new_fingerprint: None,
            record_persisted: false,
            audit_committed: false,
            preserved_user_files_dir: None,
            verified_store_credential: None,
        };
        phase.transition(OperationPhase::Committing)?;
        installer::portable_publish::begin_directory_staging(&lock, &journal)?;
        let stage = || -> Result<_, WorkbenchError> {
            let files = super::portable::snapshot_files(&canonical_source)?;
            super::portable::copy_verified_tree(&canonical_source, &staging, &files, None)?;
            let count = files.len();
            if resolve_claude_payload_layout(&staging)?.digests()? != source_digests {
                return Err(WorkbenchError::new(
                    ErrorCode::IntegrityMismatch,
                    "Claude 便携副本复制前后核心文件 SHA-256 不一致，已中止发布。",
                ));
            }
            installer::portable_publish::write_owned_files_manifest(&staging)?;
            Ok((count, installer::compute_dir_tree_fingerprint(&staging)?))
        };
        let (copied_file_count, fingerprint) = match stage() {
            Ok(result) => result,
            Err(error) => {
                // No rename has taken place. Reuse the validated Staging cleanup
                // and leave the journal intact if cleanup itself cannot complete.
                self.recover_claude_publish(&lock)?;
                return Err(error);
            }
        };
        if let Some(PublishKind::StoreClone { provenance_payload }) = &mut journal.publish_kind {
            provenance_payload.copied_file_count = copied_file_count;
        }
        journal.expected_new_fingerprint = Some(fingerprint);
        write_atomic_json(&marker, &journal, &tx_id)?;

        let report = std::cell::OnceCell::new();
        let finish =
            |lk: &TargetLockGuard, jrn: &DirPublishJournal, payload: &StoreClonePayload| {
                phase
                    .transition(OperationPhase::Finishing)
                    .map_err(|e| installer::InstallerError::Hook(Box::new(e)))?;
                let result = self
                    .finalize_claude_publish(lk, jrn, payload, store_provenance_verified)
                    .map_err(|e| installer::InstallerError::Hook(Box::new(e)))?;
                let _ = report.set(result);
                Ok(())
            };
        publish_prepared_generation(
            &self.shared_state,
            &lock,
            journal,
            false,
            &self.audit_store,
            PublishHooks {
                store_finalize: Some(&finish),
                ..Default::default()
            },
            DirPublishFault::None,
        )?;
        report
            .into_inner()
            .ok_or_else(|| WorkbenchError::precondition("发布完成后缺少 Claude 便携副本校验报告。"))
    }

    pub(super) fn recover_claude_publish(
        &self,
        lock: &TargetLockGuard,
    ) -> Result<Option<ClaudePortableCloneReport>, WorkbenchError> {
        let marker = lock.install_state_dir().join("dir-publish.json");
        let journal = DirPublishJournal::decode(&fs::read(&marker)?)?;
        if journal.app_id != "claude"
            || journal.install_id != format!("claude-portable-{}", &lock.root_id()[..12])
            || !matches!(journal.publish_kind, Some(PublishKind::StoreClone { .. }))
        {
            return Err(WorkbenchError::new(
                ErrorCode::ManualReviewRequired,
                "Claude 便携发布记录与当前安装不匹配。",
            ));
        }
        let report = std::cell::OnceCell::new();
        let finish = |lk: &TargetLockGuard,
                      jrn: &DirPublishJournal,
                      payload: &StoreClonePayload| {
            let result = self
                .finalize_claude_publish(lk, jrn, payload, payload.verified_credential.is_some())
                .map_err(|e| installer::InstallerError::Hook(Box::new(e)))?;
            let _ = report.set(result);
            Ok(())
        };
        recover_dir_publish_with_hooks(
            &self.shared_state,
            lock,
            &self.audit_store,
            PublishHooks {
                store_finalize: Some(&finish),
                ..Default::default()
            },
        )?;
        Ok(report.into_inner())
    }

    fn finalize_claude_publish(
        &self,
        lock: &TargetLockGuard,
        journal: &DirPublishJournal,
        payload: &StoreClonePayload,
        store_provenance_verified: bool,
    ) -> Result<ClaudePortableCloneReport, WorkbenchError> {
        let canonical_dest = lock.install_root().canonicalize()?;
        let final_layout = resolve_claude_payload_layout(&canonical_dest)?;
        let ClaudeDigests {
            primary: staged_primary_sha,
            secondary: staged_secondary_sha,
            exe: staged_exe_sha,
        } = final_layout.digests()?;
        if staged_primary_sha != journal.artifact_sha256
            || staged_exe_sha != payload.exe_sha256
            || payload.copied_file_count == 0
            || asar_core::open_header(&final_layout.primary_asar)?.header_sha256()
                != payload.header_sha256
        {
            return Err(WorkbenchError::new(
                ErrorCode::IntegrityMismatch,
                "Claude 发布文件与原校验记录不一致。",
            ));
        }
        let install_id = journal.install_id.clone();
        installer::verify_managed_install_binding(
            &self.shared_state,
            &install_id,
            "claude",
            installer::CatalogAppKind::Desktop,
            installer::InstallerKind::PortableZip,
            &canonical_dest,
            None,
            None,
        )?;
        let app_version = journal.version.clone();
        let had_previous_install = journal.had_previous_install;
        let op_action = if had_previous_install {
            "claude-portable-sync"
        } else {
            "claude-portable-clone"
        };
        let copied_file_count = payload.copied_file_count;
        let canonical_source = PathBuf::from(&payload.source_root);
        let tx_id = journal.tx_id.clone();
        let portable_target = InstallTargetFiles {
            app: "claude".into(),
            install_root: canonical_dest.clone(),
            primary_asar: final_layout.primary_asar.canonicalize()?,
            secondary_asar: final_layout
                .secondary_asar
                .as_deref()
                .map(fs::canonicalize)
                .transpose()?,
            exe_path: Some(final_layout.exe_path.canonicalize()?),
            explicit_app_version: Some(app_version.clone()),
        };

        let recorded_at = payload.recorded_at.to_rfc3339();
        if let Some(credential) = &payload.verified_credential {
            let dst_bm = canonical_dest.join("AppxBlockMap.xml");
            if is_symlink_or_reparse(&dst_bm)?
                || file_sha256_hex(&dst_bm)? != credential.blockmap_sha256
            {
                return Err(WorkbenchError::new(
                    ErrorCode::IntegrityMismatch,
                    "Claude 商店包校验文件已变化。",
                ));
            }
            electron_state::write_store_provenance(
                lock,
                &electron_state::StoreProvenanceRecord {
                    schema_version: 1,
                    root_id: lock.root_id().to_string(),
                    app: "claude".into(),
                    source_root: payload.source_root.clone(),
                    blockmap_sha256: credential.blockmap_sha256.clone(),
                    verified_publisher: credential.publisher.clone(),
                    recorded_at: recorded_at.clone(),
                },
            )?;
        } else {
            electron_state::clear_store_provenance_in_state_dir(lock.install_state_dir())?;
        }
        self.persist_registered_portable_installation_at(&portable_target, &recorded_at)?;
        installer::upsert_managed_install(
            &self.shared_state,
            installer::ManagedInstallRecord {
                install_id,
                app_id: "claude".into(),
                kind: installer::CatalogAppKind::Desktop,
                scope: "user".into(),
                install_method: installer::InstallerKind::PortableZip,
                version: app_version.clone(),
                artifact_sha256: staged_primary_sha.clone(),
                install_root: canonical_dest.clone(),
                binary_path: None,
                system_product_id: None,
                owned_shortcuts: Vec::new(),
                owned_path_entries: Vec::new(),
                provenance: installer::ManifestProvenance::UserSuppliedLocal {
                    source_path: canonical_source.clone(),
                    manifest_sha256: staged_primary_sha.clone(),
                },
                installed_at: recorded_at.clone(),
                updated_at: recorded_at.clone(),
            },
        )?;
        self.path_guard
            .register_writable_installation(portable_target.clone())?;
        // Updating an inactive copy must not steal the launch or callback preference.
        let preferred = crate::claude_protocol::read_preferred_claude_track(&self.shared_state);
        if !had_previous_install || !matches!(preferred.as_deref(), Some("official" | "msix")) {
            if !had_previous_install {
                let _ = crate::claude_protocol::write_preferred_claude_track(
                    &self.shared_state,
                    "store",
                );
            }
            let _ = self.sync_client_host_bindings_for_target(
                "claude",
                &canonical_dest,
                portable_target.exe_path.as_deref(),
                "portable",
            );
        }

        let report = ClaudePortableCloneReport {
            source_root: canonical_source.display().to_string(),
            payload_root: final_layout.payload_root.display().to_string(),
            dest_root: canonical_dest.display().to_string(),
            primary_asar_path: portable_target.primary_asar.display().to_string(),
            secondary_asar_path: portable_target
                .secondary_asar
                .as_ref()
                .map(|p| p.display().to_string()),
            exe_path: portable_target
                .exe_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            app_version,
            copied_file_count,
            primary_asar_sha256: staged_primary_sha.clone(),
            secondary_asar_sha256: staged_secondary_sha.clone(),
            exe_sha256: staged_exe_sha.clone(),
            store_provenance_verified,
        };

        let mut audit_files = vec![
            AuditFileRecord {
                target_path: report.primary_asar_path.clone(),
                before_sha256: None,
                after_sha256: Some(staged_primary_sha),
            },
            AuditFileRecord {
                target_path: report.exe_path.clone(),
                before_sha256: None,
                after_sha256: Some(staged_exe_sha),
            },
        ];
        if let (Some(sec_path), Some(sec_sha)) =
            (&report.secondary_asar_path, &report.secondary_asar_sha256)
        {
            audit_files.push(AuditFileRecord {
                target_path: sec_path.clone(),
                before_sha256: None,
                after_sha256: Some(sec_sha.clone()),
            });
        }
        self.audit_store.try_push(AuditRecord {
            timestamp: recorded_at,
            app: "claude".into(),
            action: op_action.into(),
            root_id: Some(lock.root_id().to_string()),
            tx_id: Some(tx_id),
            target_path: report.dest_root.clone(),
            before_sha256: None,
            after_sha256: Some(report.primary_asar_sha256.clone()),
            backup_path: None,
            files: audit_files,
            note: format!(
                "{}（{}，复制 {} 个文件，商店溯源校验={}）",
                if had_previous_install {
                    "已同步更新 Claude Desktop 便携副本"
                } else {
                    "已创建 Claude Desktop 便携副本"
                },
                report.app_version,
                report.copied_file_count,
                report.store_provenance_verified
            ),
        })?;

        Ok(report)
    }
}
