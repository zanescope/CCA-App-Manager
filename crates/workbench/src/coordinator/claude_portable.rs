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
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use tx_engine::{checked_path, create_synced_directories, file_sha256_hex, retry_transient_fs};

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

fn resolve_claude_payload_layout(root: &Path) -> Result<ClaudeLayout, WorkbenchError> {
    let candidates = [root.join("app"), root.to_path_buf()];
    for payload in candidates {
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

fn copy_tree_no_links(src: &Path, dst: &Path) -> Result<usize, WorkbenchError> {
    create_synced_directories(dst)?;
    let mut count = 0usize;
    let mut entries: Vec<PathBuf> = fs::read_dir(src)?
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .map(|e| e.path())
        .collect();
    entries.sort();
    for entry in entries {
        if is_symlink_or_reparse(&entry)? {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                format!("拒绝复制符号链接或重解析点：{}", entry.display()),
            ));
        }
        let name = entry
            .file_name()
            .ok_or_else(|| WorkbenchError::new(ErrorCode::UnsafePath, "无法解析源文件名"))?;
        let target = dst.join(name);
        let meta = fs::metadata(&entry)?;
        if meta.is_dir() {
            count += copy_tree_no_links(&entry, &target)?;
        } else if meta.is_file() {
            fs::copy(&entry, &target)?;
            count += 1;
        }
    }
    Ok(count)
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

    /// If the user already has a registered Claude portable copy whose version is strictly older
    /// than the newly upgraded Windows Store original, atomically sync it and re-apply
    /// localization if it was previously localized.
    pub(crate) fn sync_existing_claude_portable_after_store_upgrade(
        &self,
        new_store_root: &Path,
        new_store_version: &str,
        sig_verifier: &dyn SignatureVerifier,
        probe: &dyn ProcessProbe,
    ) -> Result<Option<String>, WorkbenchError> {
        let Some(existing_portable) = self
            .load_registered_portable_installations_checked()?
            .into_iter()
            .rev()
            .find(|e| e.app.eq_ignore_ascii_case("claude") && Path::new(&e.install_root).is_dir())
        else {
            return Ok(None);
        };
        let portable_root = PathBuf::from(&existing_portable.install_root);
        let portable_ver = detect_claude_app_version_in_root(&portable_root);
        let needs_sync = match portable_ver.as_deref() {
            Some(pv) => matches!(
                crate::store_upgrade::compare_dotted_versions(pv, new_store_version),
                Some(std::cmp::Ordering::Less)
            ),
            None => false,
        };
        if !needs_sync {
            return Ok(None);
        }

        let portable_target_before = InstallTargetFiles {
            app: "claude".into(),
            install_root: portable_root.clone(),
            primary_asar: PathBuf::from(&existing_portable.primary_asar),
            secondary_asar: existing_portable.secondary_asar.as_ref().map(PathBuf::from),
            exe_path: existing_portable.exe_path.as_ref().map(PathBuf::from),
            explicit_app_version: None,
        };
        let was_localized = portable_target_before.primary_asar.is_file()
            && self
                .scan_backup_status(&portable_target_before, sig_verifier)
                .map(|st| st.is_patched)
                .unwrap_or(false);

        let _ = self
            .path_guard
            .register_read_only_root("claude", new_store_root);
        match self.sync_claude_portable_from_store_root(new_store_root, &portable_root, probe) {
            Ok(sync_report) => {
                if was_localized {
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
                        &ClaudeLocalizeOptions::default(),
                        &loc_tx_id,
                        sig_verifier,
                        probe,
                    ) {
                        Ok(_) => Ok(Some(
                            "同时已同步更新本机既有 Claude 便携副本并重新应用汉化增强。".into(),
                        )),
                        Err(err) => {
                            if self
                                .discover_pending(&synced_target.install_root)?
                                .iter()
                                .any(|j| j.state.is_unresolved())
                            {
                                return Err(err);
                            }
                            Ok(Some(format!(
                                "同时已同步更新本机既有 Claude 便携副本，但自动汉化未完成，可手动点击「一键汉化」重试（{}）。",
                                err.message
                            )))
                        }
                    }
                } else {
                    Ok(Some(
                        "同时已同步更新本机既有 Claude 便携副本，保持两边版本一致。".into(),
                    ))
                }
            }
            Err(err) => Ok(Some(format!(
                "微软商店原版已升级，但同步既有 Claude 便携副本未完成：{}",
                err.message
            ))),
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
        if checked_dest == canonical_source || checked_dest.starts_with(&canonical_source) {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "目标便携目录不能与源目录重合或位于源目录内部。",
            ));
        }
        let mut had_previous_install = false;
        if checked_dest.exists() {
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
            if let Some(existing_ver) = detect_claude_app_version_in_root(&checked_dest) {
                if !matches!(
                    crate::store_upgrade::compare_dotted_versions(&existing_ver, &app_version),
                    Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
                ) {
                    return Err(WorkbenchError::precondition(format!(
                        "拒绝用 v{app_version} 覆盖更新版本的 Claude 便携副本 v{existing_ver}。"
                    )));
                }
            }
            had_previous_install = true;
        }

        let op_action = if had_previous_install {
            "claude-portable-sync"
        } else {
            "claude-portable-clone"
        };
        let tx_id = tx_engine::next_tx_id(op_action);
        let phase = self
            .operation_tracker
            .enter(op_action, &tx_id, OperationPhase::Preparing);
        phase.checkpoint()?;
        let lock = self.shared_state.try_acquire_lock(
            &checked_dest,
            &self.flavor_id,
            &tx_id,
            op_action,
        )?;
        if checked_dest.exists() && !allow_managed_upgrade {
            return Err(WorkbenchError::precondition(format!(
                "目标 Claude 便携目录 {} 已存在，请先移除或选择空目录。",
                checked_dest.display()
            )));
        }

        // Verify source Claude.exe embedded PE ASAR integrity hash matches app.asar (and ion-dist.asar).
        let primary_header_sha = asar_core::open_header(&src_layout.primary_asar)?.header_sha256();
        let exe_bytes = fs::read(&src_layout.exe_path).ok();
        if let Some(ref bytes) = exe_bytes {
            if let Ok(embedded_primary) =
                asar_core::read_embedded_asar_hash_bytes(bytes, "app.asar")
            {
                if !embedded_primary.eq_ignore_ascii_case(&primary_header_sha) {
                    return Err(WorkbenchError::new(
                        ErrorCode::IntegrityMismatch,
                        "源目录 Claude.exe 内嵌 app.asar 完整性哈希与当前 app.asar 不一致，已中止克隆。",
                    ));
                }
            }
            if let Some(ref sec_asar) = src_layout.secondary_asar {
                let sec_header_sha = asar_core::open_header(sec_asar)?.header_sha256();
                if let Ok(embedded_sec) =
                    asar_core::read_embedded_asar_hash_bytes(bytes, "ion-dist.asar")
                {
                    if !embedded_sec.eq_ignore_ascii_case(&sec_header_sha) {
                        return Err(WorkbenchError::new(
                            ErrorCode::IntegrityMismatch,
                            "源目录 Claude.exe 内嵌 ion-dist.asar 完整性哈希与当前 ion-dist.asar 不一致，已中止克隆。",
                        ));
                    }
                }
            }
        }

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

        let src_primary_sha = file_sha256_hex(&src_layout.primary_asar)?;
        let src_secondary_sha = src_layout
            .secondary_asar
            .as_deref()
            .map(file_sha256_hex)
            .transpose()?;
        let src_exe_sha = file_sha256_hex(&src_layout.exe_path)?;

        let staging = tx_scoped_sibling_path(&checked_dest, &tx_id, "stage");
        if staging.exists() {
            retry_transient_fs(|| fs::remove_dir_all(&staging))?;
        }
        if let Some(parent) = checked_dest.parent() {
            create_synced_directories(parent)?;
        }

        struct StagingCleanup(Option<PathBuf>);
        impl Drop for StagingCleanup {
            fn drop(&mut self) {
                if let Some(dir) = self.0.take() {
                    let _ = fs::remove_dir_all(dir);
                }
            }
        }
        let mut staging_guard = StagingCleanup(Some(staging.clone()));

        let copied_file_count = copy_tree_no_links(&canonical_source, &staging)?;

        // Verify staged critical files match source digests before atomic publish.
        let staged_layout = resolve_claude_payload_layout(&staging)?;
        let staged_primary_sha = file_sha256_hex(&staged_layout.primary_asar)?;
        let staged_secondary_sha = staged_layout
            .secondary_asar
            .as_deref()
            .map(file_sha256_hex)
            .transpose()?;
        let staged_exe_sha = file_sha256_hex(&staged_layout.exe_path)?;
        if staged_primary_sha != src_primary_sha
            || staged_secondary_sha != src_secondary_sha
            || staged_exe_sha != src_exe_sha
        {
            return Err(WorkbenchError::new(
                ErrorCode::IntegrityMismatch,
                "Claude 便携副本复制前后核心文件 SHA-256 不一致，已中止发布并清理暂存目录。",
            ));
        }

        installer::portable_publish::write_owned_files_manifest(&staging)?;

        phase.transition(OperationPhase::Committing)?;
        let old_backup =
            had_previous_install.then(|| tx_scoped_sibling_path(&checked_dest, &tx_id, "old"));
        if let Some(ref old_dir) = old_backup {
            if old_dir.exists() {
                retry_transient_fs(|| fs::remove_dir_all(old_dir))?;
            }
            retry_transient_fs(|| fs::rename(&checked_dest, old_dir))?;
        }
        if let Err(rename_err) = retry_transient_fs(|| fs::rename(&staging, &checked_dest)) {
            if let Some(ref old_dir) = old_backup {
                if old_dir.exists() && !checked_dest.exists() {
                    let _ = retry_transient_fs(|| fs::rename(old_dir, &checked_dest));
                }
            }
            return Err(rename_err.into());
        }
        staging_guard.0 = None;
        if let Some(ref old_dir) = old_backup {
            let _ = retry_transient_fs(|| fs::remove_dir_all(old_dir));
        }
        let final_layout = resolve_claude_payload_layout(&checked_dest)?;
        let canonical_dest = checked_dest.canonicalize()?;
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

        phase.transition(OperationPhase::Finishing)?;
        let recorded_at = chrono::Utc::now().to_rfc3339();
        if let Some((expected_bm_sha, publisher)) = verified_blockmap {
            let dst_bm = canonical_dest.join("AppxBlockMap.xml");
            if dst_bm.is_file() && !is_symlink_or_reparse(&dst_bm)? {
                let actual_bm_sha = file_sha256_hex(&dst_bm)?;
                if actual_bm_sha.eq_ignore_ascii_case(&expected_bm_sha) {
                    electron_state::write_store_provenance(
                        &lock,
                        &electron_state::StoreProvenanceRecord {
                            schema_version: 1,
                            root_id: lock.root_id().to_string(),
                            app: "claude".into(),
                            source_root: canonical_source.display().to_string(),
                            blockmap_sha256: expected_bm_sha,
                            verified_publisher: publisher,
                            recorded_at: recorded_at.clone(),
                        },
                    )?;
                }
            }
        }
        self.persist_registered_portable_installation_at(&portable_target, &recorded_at)?;
        let root_id = lock.root_id();
        let install_id = format!("claude-portable-{}", &root_id[..12.min(root_id.len())]);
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
        let _ = crate::claude_protocol::write_preferred_claude_track(&self.shared_state, "store");
        let _ = self.sync_client_host_bindings_for_target(
            "claude",
            &canonical_dest,
            portable_target.exe_path.as_deref(),
            "portable",
        );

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

        drop(lock);
        Ok(report)
    }
}
