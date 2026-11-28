//! Two-generation portable directory publisher with crash recovery (`dir-publish.json`).
//!
//! Safety guarantees:
//! - Acquires `TargetLockGuard` BEFORE the directory exists.
//! - Refuses to overwrite any unmanaged non-empty directory (only upgrades a directory matching an
//!   existing `ManagedInstallRecord` for the same `install_id`, `app_id`, and normalized path).
//! - Blocks if ANY WAL transaction is unresolved OR terminal-but-unfinalized (pending audit,
//!   temp cleanup, or backup state sync) OR if an interrupted uninstall is pending.
//! - Eliminates BOTH rename-to-journal crash windows (`Staging -> OldMovedAside -> NewPublished`):
//!   even if the process crashes immediately after `fs::rename(dest, old)` or `fs::rename(new, dest)`
//!   and BEFORE the phase marker is updated, restart inspects the filesystem against persisted
//!   fingerprints and rolls forward, rolls back, or blocks cleanly while preserving both target
//!   and marker.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use crate::paths::{is_symlink_or_reparse, reject_symlink_chain_within};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use tx_engine::{
    atomic_replace_file_with_tx_id, checked_path, create_synced_directories,
    discover_pending_journals_readonly, file_sha256_hex, retry_transient_fs, sha256_hex,
    sync_parent, tx_scoped_sibling_path, validate_id, write_atomic_json, write_synced_bytes,
    AuditRecord, AuditSink, SharedStateRoot, TargetLockGuard,
};

use crate::archive::{extract_zip_file_safely, ExtractLimits};
use crate::manifest::{CatalogAppKind, InstallerKind, ManifestProvenance};
use crate::records::{
    get_managed_install, normalize_path_key, upsert_managed_install,
    verify_managed_install_binding, ManagedInstallRecord,
};
use crate::uninstall::path_contains_or_equals;
use crate::{InstallerError, Result};

/// Relative-path manifest recording every file written by CCA inside a managed portable directory.
/// Used during upgrades to preserve any extra user-placed files before cleaning up the previous tree.
pub const OWNED_FILES_MANIFEST_NAME: &str = "cca-owned-files.txt";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirPublishFault {
    None,
    AfterStagingBeforeSwap,
    /// Simulates crash right after `fs::rename(dest, old)` and BEFORE writing `OldMovedAside`!
    AfterOldMovedBeforeOldMovedJournal,
    /// Simulates crash right after `OldMovedAside` is persisted and BEFORE `fs::rename(new, dest)`.
    AfterOldMovedBeforeNewPublished,
    /// Simulates crash right after `fs::rename(new, dest)` and BEFORE writing `NewPublished`!
    AfterNewRenamedBeforeNewPublishedJournal,
    AfterNewPublishedBeforeAudit,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum DirPublishPhase {
    Staging,
    OldMovedAside,
    NewPublished,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirPublishJournal {
    pub schema_version: u32,
    pub tx_id: String,
    pub install_id: String,
    pub app_id: String,
    pub version: String,
    pub artifact_sha256: String,
    pub provenance: ManifestProvenance,
    pub phase: DirPublishPhase,
    pub dest_root: String,
    pub staging_dir: String,
    pub old_backup_dir: String,
    pub had_previous_install: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_new_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_old_fingerprint: Option<String>,
    #[serde(default)]
    pub record_persisted: bool,
    #[serde(default)]
    pub audit_committed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preserved_user_files_dir: Option<String>,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DirPublishOutcome {
    pub tx_id: String,
    pub install_id: String,
    pub dest_root: PathBuf,
    pub version: String,
    pub artifact_sha256: String,
    pub new_fingerprint: String,
    pub recovered_from_interrupted_publish: bool,
    pub rolled_back_to_previous: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub preserved_user_files_dir: Option<PathBuf>,
}

fn dir_publish_marker(lock: &TargetLockGuard) -> PathBuf {
    lock.install_state_dir().join("dir-publish.json")
}

fn collect_tree_hashes(root: &Path, cur: &Path, out: &mut BTreeMap<String, String>) -> Result<()> {
    let mut entries: Vec<PathBuf> = fs::read_dir(cur)?
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .map(|e| e.path())
        .collect();
    entries.sort();

    for p in entries {
        if is_symlink_or_reparse(&p)? {
            return Err(InstallerError::UnsafePath(format!(
                "拒绝处理包含符号链接或重解析点的目录项: {}",
                p.display()
            )));
        }
        let meta = fs::metadata(&p)?;
        if meta.is_dir() {
            collect_tree_hashes(root, &p, out)?;
        } else if meta.is_file() {
            let rel = p
                .strip_prefix(root)
                .map_err(|_| InstallerError::UnsafePath(p.display().to_string()))?
                .to_string_lossy()
                .replace('\\', "/");
            out.insert(rel, file_sha256_hex(&p)?);
        }
    }
    Ok(())
}

/// Compute a deterministic SHA-256 tree fingerprint over all regular files in `dir`.
pub fn compute_dir_tree_fingerprint(dir: &Path) -> Result<String> {
    let mut map = BTreeMap::new();
    collect_tree_hashes(dir, dir, &mut map)?;
    let serialized = serde_json::to_vec(&map)?;
    Ok(sha256_hex(&serialized))
}

fn collect_relative_regular_files(root: &Path, cur: &Path, out: &mut Vec<String>) -> Result<()> {
    let mut entries: Vec<PathBuf> = fs::read_dir(cur)?
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .map(|e| e.path())
        .collect();
    entries.sort();

    for p in entries {
        if is_symlink_or_reparse(&p)? {
            return Err(InstallerError::UnsafePath(format!(
                "拒绝处理包含符号链接或重解析点的目录项: {}",
                p.display()
            )));
        }
        let meta = fs::metadata(&p)?;
        if meta.is_dir() {
            collect_relative_regular_files(root, &p, out)?;
        } else if meta.is_file() {
            let rel = p
                .strip_prefix(root)
                .map_err(|_| InstallerError::UnsafePath(p.display().to_string()))?
                .to_string_lossy()
                .replace('\\', "/");
            out.push(rel);
        }
    }
    Ok(())
}

fn normalize_manifest_key(rel: &str) -> String {
    let normalized = rel.replace('\\', "/");
    #[cfg(windows)]
    {
        normalized.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        normalized
    }
}

fn write_owned_files_manifest(staging_dir: &Path) -> Result<()> {
    let manifest_path = staging_dir.join(OWNED_FILES_MANIFEST_NAME);
    if fs::symlink_metadata(&manifest_path).is_ok() {
        if is_symlink_or_reparse(&manifest_path)? || manifest_path.is_dir() {
            return Err(InstallerError::UnsafePath(format!(
                "暂存目录中的 {OWNED_FILES_MANIFEST_NAME} 不是安全普通文件: {}",
                manifest_path.display()
            )));
        }
    }
    let mut files = Vec::new();
    collect_relative_regular_files(staging_dir, staging_dir, &mut files)?;
    files.retain(|rel| {
        normalize_manifest_key(rel) != normalize_manifest_key(OWNED_FILES_MANIFEST_NAME)
    });
    files.push(OWNED_FILES_MANIFEST_NAME.to_string());
    files.sort();
    files.dedup();
    let mut content = files.join("\n");
    content.push('\n');
    let tmp = tx_scoped_sibling_path(&manifest_path, "owned", "tmp");
    if fs::symlink_metadata(&tmp).is_ok() {
        if is_symlink_or_reparse(&tmp)? {
            return Err(InstallerError::UnsafePath(tmp.display().to_string()));
        }
        let _ = retry_transient_fs(|| fs::remove_file(&tmp));
    }
    write_synced_bytes(&tmp, content.as_bytes())?;
    atomic_replace_file_with_tx_id(&tmp, &manifest_path, "owned")?;
    Ok(())
}

fn load_owned_files_manifest(dir: &Path) -> Result<Option<BTreeSet<String>>> {
    let manifest_path = dir.join(OWNED_FILES_MANIFEST_NAME);
    if fs::symlink_metadata(&manifest_path).is_err() {
        return Ok(None);
    }
    if is_symlink_or_reparse(&manifest_path)? {
        return Err(InstallerError::UnsafePath(format!(
            "受管文件清单为符号链接，已拒绝读取: {}",
            manifest_path.display()
        )));
    }
    if !manifest_path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&manifest_path)?;
    let mut set = BTreeSet::new();
    set.insert(normalize_manifest_key(OWNED_FILES_MANIFEST_NAME));
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let normalized = trimmed.replace('\\', "/");
        if normalized.contains(':')
            || normalized.starts_with('/')
            || Path::new(&normalized)
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
        {
            continue;
        }
        set.insert(normalize_manifest_key(&normalized));
    }
    Ok(Some(set))
}

/// Before removing `old_backup_dir` after a successful upgrade, inspect `cca-owned-files.txt`
/// and copy any user-added files (not owned by the managed package) into a sibling directory
/// `<dest>-Preserved-Files-<tx_id>/` so user data placed inside a portable folder is never lost
/// and the newly published `dest` directory fingerprint remains untouched across crash recovery.
///
/// - When upgrading a legacy installation that lacks `cca-owned-files.txt`, ownership cannot be
///   proven, so ALL non-link regular files in `old_backup_dir` are conservatively preserved instead
///   of being silently deleted.
/// - Every file copy is atomic and hash-idempotent, so interruption mid-copy (e.g. file lock or
///   crash after preserving 1 of N files) recovers cleanly on subsequent retries without hitting
///   `AlreadyExists`.
fn preserve_unowned_user_files_before_cleanup(
    dest: &Path,
    old_backup_dir: &Path,
    tx_id: &str,
) -> Result<Option<PathBuf>> {
    let owned = load_owned_files_manifest(old_backup_dir)?.unwrap_or_default();
    let mut all_files = Vec::new();
    collect_relative_regular_files(old_backup_dir, old_backup_dir, &mut all_files)?;
    let to_preserve: Vec<String> = all_files
        .into_iter()
        .filter(|rel| !owned.contains(&normalize_manifest_key(rel)))
        .collect();
    if to_preserve.is_empty() {
        return Ok(None);
    }
    let parent = dest
        .parent()
        .ok_or_else(|| InstallerError::UnsafePath("无法解析目标目录父路径".into()))?;
    let dest_name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("app");
    let preserved_root = parent.join(format!("{dest_name}-Preserved-Files-{tx_id}"));
    if fs::symlink_metadata(&preserved_root).is_ok() && is_symlink_or_reparse(&preserved_root)? {
        return Err(InstallerError::UnsafePath(format!(
            "保全目录本身为符号链接或重解析点，已拒绝写入: {}",
            preserved_root.display()
        )));
    }
    create_synced_directories(&preserved_root)?;
    for rel in to_preserve {
        let src = old_backup_dir.join(&rel);
        let dst = preserved_root.join(&rel);
        reject_symlink_chain_within(&preserved_root, &dst)?;
        if let Some(dst_parent) = dst.parent() {
            create_synced_directories(dst_parent)?;
        }
        let bytes = fs::read(&src)?;
        let src_sha = sha256_hex(&bytes);
        if fs::symlink_metadata(&dst).is_ok() {
            if is_symlink_or_reparse(&dst)? || !dst.is_file() {
                return Err(InstallerError::UnsafePath(format!(
                    "保全目标路径不是安全普通文件: {}",
                    dst.display()
                )));
            }
            if file_sha256_hex(&dst)? == src_sha {
                continue;
            }
        }
        let tmp = tx_scoped_sibling_path(&dst, tx_id, "prsv.tmp");
        if fs::symlink_metadata(&tmp).is_ok() {
            if is_symlink_or_reparse(&tmp)? {
                return Err(InstallerError::UnsafePath(tmp.display().to_string()));
            }
            let _ = retry_transient_fs(|| fs::remove_file(&tmp));
        }
        write_synced_bytes(&tmp, &bytes)?;
        atomic_replace_file_with_tx_id(&tmp, &dst, tx_id)?;
    }
    Ok(Some(preserved_root))
}

fn validate_journal_paths(
    lock: &TargetLockGuard,
    jrn: &DirPublishJournal,
) -> Result<(PathBuf, PathBuf)> {
    validate_id(&jrn.tx_id)?;
    let expected_new = checked_path(&tx_scoped_sibling_path(
        lock.install_root(),
        &jrn.tx_id,
        "new",
    ))?;
    let expected_old = checked_path(&tx_scoped_sibling_path(
        lock.install_root(),
        &jrn.tx_id,
        "old",
    ))?;
    if checked_path(Path::new(&jrn.staging_dir))? != expected_new
        || checked_path(Path::new(&jrn.old_backup_dir))? != expected_old
    {
        return Err(InstallerError::UnsafePath(
            "目录发布日志中的暂存/备份路径与派生路径不匹配".into(),
        ));
    }
    Ok((expected_new, expected_old))
}

#[allow(clippy::too_many_arguments)]
fn finalize_published_generation(
    shared: &SharedStateRoot,
    lock: &TargetLockGuard,
    marker: &Path,
    mut jrn: DirPublishJournal,
    old_backup_dir: &Path,
    audit_sink: &dyn AuditSink,
    post_publish_cleanup: Option<&dyn Fn(&TargetLockGuard) -> std::result::Result<(), String>>,
    recovered: bool,
) -> Result<DirPublishOutcome> {
    let dest = checked_path(lock.install_root())?;
    let expected_fp = jrn
        .expected_new_fingerprint
        .clone()
        .ok_or_else(|| InstallerError::ManualReviewRequired("发布日志缺少新版本目录指纹".into()))?;
    let actual_fp = compute_dir_tree_fingerprint(&dest)?;
    if actual_fp != expected_fp {
        return Err(InstallerError::ManualReviewRequired(format!(
            "已发布目录 {} 的指纹与发布日志不符，已保留现场与恢复记录待人工核查",
            dest.display()
        )));
    }

    let now = Utc::now().to_rfc3339();
    if !jrn.record_persisted {
        let record = ManagedInstallRecord {
            install_id: jrn.install_id.clone(),
            app_id: jrn.app_id.clone(),
            kind: CatalogAppKind::Desktop,
            scope: "user".into(),
            install_method: InstallerKind::PortableZip,
            version: jrn.version.clone(),
            artifact_sha256: jrn.artifact_sha256.clone(),
            install_root: dest.clone(),
            binary_path: None,
            system_product_id: None,
            owned_shortcuts: Vec::new(),
            owned_path_entries: Vec::new(),
            provenance: jrn.provenance.clone(),
            installed_at: now.clone(),
            updated_at: now.clone(),
        };
        // Atomically verify under `managed-installs.lock` that `install_id` is not bound to a
        // different app/method/physical root and preserve existing `installed_at`.
        upsert_managed_install(shared, record)?;
        jrn.record_persisted = true;
        write_atomic_json(marker, &jrn, &format!("pub-{}", jrn.tx_id))?;
    } else {
        verify_managed_install_binding(
            shared,
            &jrn.install_id,
            &jrn.app_id,
            CatalogAppKind::Desktop,
            InstallerKind::PortableZip,
            &dest,
            None,
            None,
        )?;
    }

    if old_backup_dir.exists() {
        if let Some(preserved_dir) =
            preserve_unowned_user_files_before_cleanup(&dest, old_backup_dir, &jrn.tx_id)?
        {
            jrn.preserved_user_files_dir = Some(preserved_dir.display().to_string());
            write_atomic_json(marker, &jrn, &format!("pub-{}", jrn.tx_id))?;
        }
        retry_transient_fs(|| fs::remove_dir_all(old_backup_dir))?;
    }

    if !jrn.audit_committed {
        let action = if jrn.had_previous_install {
            "app-update"
        } else {
            "app-install"
        };
        let preserved_note = jrn
            .preserved_user_files_dir
            .as_deref()
            .map(|p| format!("；已保留原目录内用户新增文件至 {p}"))
            .unwrap_or_default();
        audit_sink
            .append_idempotent(AuditRecord {
                timestamp: now,
                app: jrn.app_id.clone(),
                action: action.into(),
                tx_id: Some(jrn.tx_id.clone()),
                root_id: Some(lock.root_id().to_string()),
                target_path: dest.display().to_string(),
                before_sha256: jrn.previous_old_fingerprint.clone(),
                after_sha256: Some(expected_fp.clone()),
                backup_path: None,
                files: vec![],
                note: format!(
                    "便携目录{}完成（版本 {}，安装包 SHA-256: {}）{}",
                    if jrn.had_previous_install {
                        "更新"
                    } else {
                        "安装"
                    },
                    jrn.version,
                    &jrn.artifact_sha256[..16.min(jrn.artifact_sha256.len())],
                    preserved_note
                ),
            })
            .map_err(InstallerError::PreconditionFailed)?;
        jrn.audit_committed = true;
        write_atomic_json(marker, &jrn, &format!("pub-{}", jrn.tx_id))?;
    }

    // Run caller-provided post-publish cleanup (e.g. clearing stale Store provenance after a
    // Store clone upgrades to a portable ZIP) BEFORE removing `dir-publish.json`. If cleanup
    // fails, `dir-publish.json` stays on disk so subsequent recovery deterministically retries it!
    if let Some(cleanup) = post_publish_cleanup {
        cleanup(lock).map_err(InstallerError::PreconditionFailed)?;
    }

    let preserved_user_files_dir = jrn.preserved_user_files_dir.map(PathBuf::from);
    let _ = retry_transient_fs(|| fs::remove_file(marker));
    Ok(DirPublishOutcome {
        tx_id: jrn.tx_id,
        install_id: jrn.install_id,
        dest_root: dest,
        version: jrn.version,
        artifact_sha256: jrn.artifact_sha256,
        new_fingerprint: expected_fp,
        recovered_from_interrupted_publish: recovered,
        rolled_back_to_previous: false,
        preserved_user_files_dir,
    })
}

#[allow(clippy::too_many_arguments)]
fn recover_old_moved_aside(
    shared: &SharedStateRoot,
    lock: &TargetLockGuard,
    marker: &Path,
    mut jrn: DirPublishJournal,
    staging_dir: &Path,
    old_backup_dir: &Path,
    dest: &Path,
    audit_sink: &dyn AuditSink,
    post_publish_cleanup: Option<&dyn Fn(&TargetLockGuard) -> std::result::Result<(), String>>,
) -> Result<DirPublishOutcome> {
    // P2-1: When `dest` already exists on disk while phase is still `OldMovedAside`, distinguish
    // roll-forward vs roll-back using BOTH `dest` fingerprint AND `old_backup_dir` presence!
    // In this protocol, `old_backup_dir` is ONLY deleted inside `finalize_published_generation`
    // AFTER phase flips to `NewPublished`. Therefore:
    // - Roll-forward crash (`rename(staging, dest)` succeeded before `NewPublished`):
    //   `!staging_dir.exists() && (!jrn.had_previous_install || old_backup_dir.is_dir())`
    // - Synchronous rollback crash (`rename(old, dest)` already restored old, even if `.new` was
    //   deleted and even when new & old archives have identical extracted tree fingerprints!):
    //   `!old_backup_dir.exists() && dest_fp == previous_old_fingerprint`
    if dest.is_dir() {
        let dest_fp = compute_dir_tree_fingerprint(dest).ok();
        let old_still_present = old_backup_dir.is_dir();
        if !old_still_present
            && dest_fp.as_deref().is_some()
            && dest_fp.as_deref() == jrn.previous_old_fingerprint.as_deref()
        {
            if staging_dir.exists() {
                let _ = retry_transient_fs(|| fs::remove_dir_all(staging_dir));
            }
            let _ = retry_transient_fs(|| fs::remove_file(marker));
            return Ok(DirPublishOutcome {
                tx_id: jrn.tx_id,
                install_id: jrn.install_id,
                dest_root: dest.to_path_buf(),
                version: jrn.version,
                artifact_sha256: jrn.artifact_sha256,
                new_fingerprint: dest_fp.unwrap_or_default(),
                recovered_from_interrupted_publish: true,
                rolled_back_to_previous: true,
                preserved_user_files_dir: None,
            });
        }
        if !staging_dir.exists()
            && (!jrn.had_previous_install || old_still_present)
            && dest_fp.as_deref().is_some()
            && dest_fp.as_deref() == jrn.expected_new_fingerprint.as_deref()
        {
            jrn.phase = DirPublishPhase::NewPublished;
            write_atomic_json(marker, &jrn, &format!("pub-{}", jrn.tx_id))?;
            return finalize_published_generation(
                shared,
                lock,
                marker,
                jrn,
                old_backup_dir,
                audit_sink,
                post_publish_cleanup,
                true,
            );
        }
        return Err(InstallerError::ManualReviewRequired(
            "检测到上次目录切换中断且目标目录指纹与新旧两代记录均不符，已保留现场与恢复记录等待人工处理。".into(),
        ));
    }
    // Prefer rolling forward when `staging_dir` matches recorded `expected_new_fingerprint`.
    if !dest.exists() && staging_dir.is_dir() {
        if let Some(ref exp_new) = jrn.expected_new_fingerprint {
            if compute_dir_tree_fingerprint(staging_dir).ok().as_deref() == Some(exp_new.as_str()) {
                verify_managed_install_binding(
                    shared,
                    &jrn.install_id,
                    &jrn.app_id,
                    CatalogAppKind::Desktop,
                    InstallerKind::PortableZip,
                    dest,
                    None,
                    None,
                )?;
                retry_transient_fs(|| fs::rename(staging_dir, dest))?;
                let _ = sync_parent(dest);
                jrn.phase = DirPublishPhase::NewPublished;
                write_atomic_json(marker, &jrn, &format!("pub-{}", jrn.tx_id))?;
                return finalize_published_generation(
                    shared,
                    lock,
                    marker,
                    jrn,
                    old_backup_dir,
                    audit_sink,
                    post_publish_cleanup,
                    true,
                );
            }
        }
    }
    // Otherwise, roll back to `old_backup_dir` if its fingerprint matches `previous_old_fingerprint`!
    if !dest.exists() && old_backup_dir.is_dir() {
        if let Some(ref exp_old) = jrn.previous_old_fingerprint {
            if compute_dir_tree_fingerprint(old_backup_dir).ok().as_deref()
                == Some(exp_old.as_str())
            {
                retry_transient_fs(|| fs::rename(old_backup_dir, dest))?;
                let _ = sync_parent(dest);
                if staging_dir.exists() {
                    let _ = retry_transient_fs(|| fs::remove_dir_all(staging_dir));
                }
                let _ = retry_transient_fs(|| fs::remove_file(marker));
                return Ok(DirPublishOutcome {
                    tx_id: jrn.tx_id,
                    install_id: jrn.install_id,
                    dest_root: dest.to_path_buf(),
                    version: jrn.version,
                    artifact_sha256: jrn.artifact_sha256,
                    new_fingerprint: exp_old.clone(),
                    recovered_from_interrupted_publish: true,
                    rolled_back_to_previous: true,
                    preserved_user_files_dir: None,
                });
            }
        }
    }
    Err(InstallerError::ManualReviewRequired(
        "检测到上次目录切换中断且两代目录指纹均不完整，已保留现场与恢复记录等待人工处理。".into(),
    ))
}

/// Recover or finalize an interrupted two-generation directory publish under the held `TargetLockGuard`.
/// Returns `Ok(None)` if no interrupted publish marker exists or if staging aborted before any rename.
pub fn recover_interrupted_dir_publish_under_lock(
    shared: &SharedStateRoot,
    lock: &TargetLockGuard,
    audit_sink: &dyn AuditSink,
) -> Result<Option<DirPublishOutcome>> {
    recover_interrupted_dir_publish_under_lock_with_cleanup(shared, lock, audit_sink, None)
}

/// Same as `recover_interrupted_dir_publish_under_lock`, invoking `post_publish_cleanup` on
/// roll-forward finalization BEFORE removing `dir-publish.json` so cleanup failures remain
/// safely replayable (and leaving old provenance untouched on roll-back!).
pub fn recover_interrupted_dir_publish_under_lock_with_cleanup(
    shared: &SharedStateRoot,
    lock: &TargetLockGuard,
    audit_sink: &dyn AuditSink,
    post_publish_cleanup: Option<&dyn Fn(&TargetLockGuard) -> std::result::Result<(), String>>,
) -> Result<Option<DirPublishOutcome>> {
    let marker = dir_publish_marker(lock);
    if !marker.try_exists()? {
        return Ok(None);
    }
    let mut jrn: DirPublishJournal = serde_json::from_slice(&fs::read(&marker)?)?;
    let (staging_dir, old_backup_dir) = validate_journal_paths(lock, &jrn)?;
    let dest = checked_path(lock.install_root())?;

    match jrn.phase {
        DirPublishPhase::NewPublished => {
            let outcome = finalize_published_generation(
                shared,
                lock,
                &marker,
                jrn,
                &old_backup_dir,
                audit_sink,
                post_publish_cleanup,
                true,
            )?;
            Ok(Some(outcome))
        }
        DirPublishPhase::OldMovedAside => {
            let outcome = recover_old_moved_aside(
                shared,
                lock,
                &marker,
                jrn,
                &staging_dir,
                &old_backup_dir,
                &dest,
                audit_sink,
                post_publish_cleanup,
            )?;
            Ok(Some(outcome))
        }
        DirPublishPhase::Staging => {
            let staging_exists = staging_dir.try_exists()?;
            let dest_exists = dest.try_exists()?;
            let old_exists = old_backup_dir.try_exists()?;

            // Window A (upgrade): crash right AFTER `fs::rename(dest, old_backup_dir)` and BEFORE
            // writing `OldMovedAside` to `dir-publish.json`!
            if jrn.had_previous_install && !dest_exists && old_exists {
                jrn.phase = DirPublishPhase::OldMovedAside;
                write_atomic_json(&marker, &jrn, &format!("pub-{}", jrn.tx_id))?;
                let outcome = recover_old_moved_aside(
                    shared,
                    lock,
                    &marker,
                    jrn,
                    &staging_dir,
                    &old_backup_dir,
                    &dest,
                    audit_sink,
                    post_publish_cleanup,
                )?;
                return Ok(Some(outcome));
            }

            // Window B (fresh install or upgrade): crash right AFTER `fs::rename(staging_dir, dest)`
            // and BEFORE writing `NewPublished` to `dir-publish.json`!
            // For upgrades (`had_previous_install == true`), require `old_exists` so a same-content
            // archive whose old dir was never moved (or already rolled back) is not misclassified as published.
            if !staging_exists
                && dest_exists
                && (!jrn.had_previous_install || old_exists)
                && jrn.expected_new_fingerprint.is_some()
            {
                // Only distinguish from pre-rename fresh crash where `dest` was an existing empty/old dir:
                // verify `dest` against `expected_new_fingerprint` (or if `old_exists`, we KNOW swap occurred!).
                let exp_new = jrn.expected_new_fingerprint.as_deref().unwrap_or_default();
                let matches_new =
                    compute_dir_tree_fingerprint(&dest).ok().as_deref() == Some(exp_new);
                if matches_new {
                    jrn.phase = DirPublishPhase::NewPublished;
                    write_atomic_json(&marker, &jrn, &format!("pub-{}", jrn.tx_id))?;
                    let outcome = finalize_published_generation(
                        shared,
                        lock,
                        &marker,
                        jrn,
                        &old_backup_dir,
                        audit_sink,
                        post_publish_cleanup,
                        true,
                    )?;
                    return Ok(Some(outcome));
                }
                if old_exists || !jrn.had_previous_install {
                    return Err(InstallerError::ManualReviewRequired(format!(
                        "检测到便携目录重命名后目标目录 {} 内容与发布记录不符，已保留现场与恢复记录等待人工核查。",
                        dest.display()
                    )));
                }
            }

            // Neither rename occurred yet: safe to clean up only our staging directory and marker!
            if staging_exists {
                retry_transient_fs(|| fs::remove_dir_all(&staging_dir))?;
            }
            let _ = retry_transient_fs(|| fs::remove_file(&marker));
            Ok(None)
        }
    }
}

/// Install or upgrade a portable ZIP archive into `dest_root` under a lock acquired BEFORE
/// directory creation, using a two-generation atomic publish protocol (`Staging -> OldMovedAside -> NewPublished`).
///
/// An optional `staging_validator` closure can enforce client-specific invariants (e.g., Codex
/// `app.asar` + `Codex.exe` launchability) inside `workbench` without coupling `installer` to Electron,
/// and optionally return a detected real application version string so both `ManagedInstallRecord`
/// and the `app-install`/`app-update` audit record capture the exact version immediately.
#[allow(clippy::too_many_arguments)]
pub fn publish_portable_zip_install(
    shared: &SharedStateRoot,
    install_id: &str,
    app_id: &str,
    version: &str,
    zip_path: &Path,
    expected_zip_sha256: &str,
    provenance: ManifestProvenance,
    dest_root: &Path,
    protected_user_data: &[PathBuf],
    tx_id: &str,
    flavor_id: &str,
    audit_sink: &dyn AuditSink,
    staging_validator: Option<&dyn Fn(&Path) -> Result<Option<String>>>,
    fault: DirPublishFault,
) -> Result<DirPublishOutcome> {
    publish_portable_zip_install_with_cleanup(
        shared,
        install_id,
        app_id,
        version,
        zip_path,
        expected_zip_sha256,
        provenance,
        dest_root,
        protected_user_data,
        tx_id,
        flavor_id,
        audit_sink,
        staging_validator,
        None,
        fault,
    )
}

/// Same as `publish_portable_zip_install`, additionally invoking `post_publish_cleanup` inside
/// replayable `NewPublished` finalization BEFORE removing `dir-publish.json`.
#[allow(clippy::too_many_arguments)]
pub fn publish_portable_zip_install_with_cleanup(
    shared: &SharedStateRoot,
    install_id: &str,
    app_id: &str,
    version: &str,
    zip_path: &Path,
    expected_zip_sha256: &str,
    provenance: ManifestProvenance,
    dest_root: &Path,
    protected_user_data: &[PathBuf],
    tx_id: &str,
    flavor_id: &str,
    audit_sink: &dyn AuditSink,
    staging_validator: Option<&dyn Fn(&Path) -> Result<Option<String>>>,
    post_publish_cleanup: Option<&dyn Fn(&TargetLockGuard) -> std::result::Result<(), String>>,
    fault: DirPublishFault,
) -> Result<DirPublishOutcome> {
    publish_portable_zip_controlled(
        shared,
        install_id,
        app_id,
        version,
        zip_path,
        expected_zip_sha256,
        provenance,
        dest_root,
        protected_user_data,
        tx_id,
        flavor_id,
        audit_sink,
        staging_validator,
        post_publish_cleanup,
        &|| Ok(()),
        fault,
    )
}

/// The caller closes cancellation under the destination lock before the first durable
/// publication record, or before replaying an existing interrupted publication.
#[allow(clippy::too_many_arguments)]
pub fn publish_portable_zip_controlled(
    shared: &SharedStateRoot,
    install_id: &str,
    app_id: &str,
    version: &str,
    zip_path: &Path,
    expected_zip_sha256: &str,
    provenance: ManifestProvenance,
    dest_root: &Path,
    protected_user_data: &[PathBuf],
    tx_id: &str,
    flavor_id: &str,
    audit_sink: &dyn AuditSink,
    staging_validator: Option<&dyn Fn(&Path) -> Result<Option<String>>>,
    post_publish_cleanup: Option<&dyn Fn(&TargetLockGuard) -> std::result::Result<(), String>>,
    begin_publication: &dyn Fn() -> Result<()>,
    fault: DirPublishFault,
) -> Result<DirPublishOutcome> {
    validate_id(tx_id)?;
    validate_id(install_id)?;
    let actual_zip_sha = file_sha256_hex(zip_path)?;
    if !actual_zip_sha.eq_ignore_ascii_case(expected_zip_sha256) {
        return Err(InstallerError::IntegrityMismatch(format!(
            "待安装压缩包 SHA-256 不一致：期望 {expected_zip_sha256}，实际 {actual_zip_sha}"
        )));
    }

    // Acquire TargetLock on `dest_root` BEFORE creating the directory (Suite E-#4)!
    let lock = shared.try_acquire_lock(dest_root, flavor_id, tx_id, "portable-zip-publish")?;
    let dest = checked_path(lock.install_root())?;

    // P1-A: Refuse installation or upgrade whenever ANY protected user-data directory (e.g. CODEX_HOME)
    // equals or lies inside `dest`, so upgrading can NEVER wipe user config or chat history!
    // Conversely, if `dest` lives STRICTLY INSIDE a protected parent directory (e.g. `<codex_home>/zh-cn-patched`),
    // also lock that parent container AFTER `dest` (fixed child -> parent lock order) so a concurrent L4
    // uninstall of `codex_home` can NEVER race with publishing into it!
    let mut enclosing_parents: Vec<(String, PathBuf)> = Vec::new();
    for protected in protected_user_data {
        if path_contains_or_equals(&dest, protected) {
            return Err(InstallerError::PreconditionFailed(format!(
                "检测到受保护的用户数据目录（{}）与目标安装目录（{}）重合或位于其下，为避免安装或升级清除配置与聊天记录，已拒绝执行。",
                protected.display(),
                dest.display()
            )));
        }
        if path_contains_or_equals(protected, &dest) {
            enclosing_parents.push((normalize_path_key(protected), protected.clone()));
        }
    }
    enclosing_parents.sort_by(|a, b| a.0.cmp(&b.0));
    enclosing_parents.dedup_by(|a, b| a.0 == b.0);
    let mut _enclosing_parent_locks = Vec::with_capacity(enclosing_parents.len());
    for (_, parent_dir) in enclosing_parents {
        _enclosing_parent_locks.push(shared.try_acquire_lock(
            &parent_dir,
            flavor_id,
            tx_id,
            "portable-zip-publish-parent",
        )?);
    }

    // Block on ANY unresolved OR unfinalized terminal WAL transaction (audit/temp/backup sync pending),
    // and on any genuinely unfinished uninstall transaction (cleaning up a fully finished marker)!
    let pending = discover_pending_journals_readonly(lock.install_state_dir())?;
    if let Some(jrn) = pending.iter().find(|j| j.is_blocking()) {
        return Err(InstallerError::ManualReviewRequired(format!(
            "目标目录存在尚未完成恢复或收尾的事务 {}（{:?}），请先完成恢复/收尾后再执行安装或更新。",
            jrn.tx_id, jrn.state
        )));
    }
    if crate::uninstall::has_unfinished_uninstall_tx(lock.install_state_dir(), begin_publication)? {
        return Err(InstallerError::ManualReviewRequired(
            "目标目录存在尚未完成的卸载事务，请先完成上次卸载后再执行安装或更新。".into(),
        ));
    }

    // Prior published files may already require registration and audit.
    if dir_publish_marker(&lock).try_exists()? {
        begin_publication()?;
    }
    // Recover any interrupted prior publish FIRST!
    if let Some(recovered) = recover_interrupted_dir_publish_under_lock_with_cleanup(
        shared,
        &lock,
        audit_sink,
        post_publish_cleanup,
    )? {
        if !recovered.rolled_back_to_previous
            && recovered.install_id == install_id
            && recovered
                .artifact_sha256
                .eq_ignore_ascii_case(&actual_zip_sha)
        {
            return Ok(recovered);
        }
    }

    let parent = dest
        .parent()
        .ok_or_else(|| InstallerError::UnsafePath("无法解析安装目标父目录".into()))?;
    if !parent.try_exists()? {
        begin_publication()?;
        create_synced_directories(parent)?;
    }
    let dest = checked_path(&dest)?;

    let staging_dir = tx_scoped_sibling_path(&dest, tx_id, "new");
    let old_backup_dir = tx_scoped_sibling_path(&dest, tx_id, "old");
    let marker = dir_publish_marker(&lock);

    // P1-2: Verify under `managed-installs.lock` that `install_id` is NOT already bound to another
    // app, install method, or physical root before staging or touching disk (even if `dest` does not exist yet!).
    verify_managed_install_binding(
        shared,
        install_id,
        app_id,
        CatalogAppKind::Desktop,
        InstallerKind::PortableZip,
        &dest,
        None,
        None,
    )?;
    let existing_managed = get_managed_install(shared, install_id)?;

    // P1-1 ownership guard: NEVER overwrite an unmanaged non-empty directory!
    let (had_previous_install, dest_existed_empty) = if dest.try_exists()? {
        if !dest.is_dir() {
            return Err(InstallerError::PreconditionFailed(format!(
                "安装目标已存在且不是目录: {}",
                dest.display()
            )));
        }
        let is_empty = fs::read_dir(&dest)?.next().is_none();
        if is_empty {
            (false, true)
        } else {
            let matches_managed = existing_managed.as_ref().is_some_and(|rec| {
                rec.app_id == app_id
                    && rec.install_method == InstallerKind::PortableZip
                    && normalize_path_key(&rec.install_root) == normalize_path_key(&dest)
            });
            if !matches_managed {
                return Err(InstallerError::PreconditionFailed(format!(
                    "目标目录 {} 非空且不属于当前应用（{}）的受管安装记录，已拒绝覆盖以保护目录内现有文件。",
                    dest.display(),
                    app_id
                )));
            }
            (true, false)
        }
    } else {
        (false, false)
    };

    let previous_old_fingerprint = if had_previous_install {
        Some(compute_dir_tree_fingerprint(&dest)?)
    } else {
        None
    };

    begin_publication()?;
    let mut jrn = DirPublishJournal {
        schema_version: 1,
        tx_id: tx_id.to_string(),
        install_id: install_id.to_string(),
        app_id: app_id.to_string(),
        version: version.to_string(),
        artifact_sha256: actual_zip_sha,
        provenance,
        phase: DirPublishPhase::Staging,
        dest_root: dest.display().to_string(),
        staging_dir: staging_dir.display().to_string(),
        old_backup_dir: old_backup_dir.display().to_string(),
        had_previous_install,
        expected_new_fingerprint: None,
        previous_old_fingerprint,
        record_persisted: false,
        audit_committed: false,
        preserved_user_files_dir: None,
    };
    write_atomic_json(&marker, &jrn, &format!("pub-{tx_id}"))?;

    // Extract safely into `staging_dir` and run optional client-specific validation (which may also
    // return the real detected app version so the audit record never logs a placeholder version).
    if let Err(err) = extract_zip_file_safely(zip_path, &staging_dir, ExtractLimits::default()) {
        let _ = fs::remove_dir_all(&staging_dir);
        let _ = fs::remove_file(&marker);
        return Err(err);
    }
    if let Some(validator) = staging_validator {
        match validator(&staging_dir) {
            Ok(Some(detected_ver)) if !detected_ver.trim().is_empty() => {
                jrn.version = detected_ver;
            }
            Ok(_) => {}
            Err(err) => {
                let _ = fs::remove_dir_all(&staging_dir);
                let _ = fs::remove_file(&marker);
                return Err(err);
            }
        }
    }

    // Record authoritative managed-file manifest BEFORE computing tree fingerprint so future
    // upgrades can detect and preserve any user-added files placed inside the portable folder.
    write_owned_files_manifest(&staging_dir)?;

    let new_fp = compute_dir_tree_fingerprint(&staging_dir)?;
    jrn.expected_new_fingerprint = Some(new_fp);
    write_atomic_json(&marker, &jrn, &format!("pub-{tx_id}"))?;

    if fault == DirPublishFault::AfterStagingBeforeSwap {
        return Err(InstallerError::PreconditionFailed(
            "injected fault: AfterStagingBeforeSwap".into(),
        ));
    }

    // Two-generation switch: move old aside (if upgrading) -> persist OldMovedAside -> move new in -> persist NewPublished!
    if had_previous_install {
        retry_transient_fs(|| fs::rename(&dest, &old_backup_dir))?;
        let _ = sync_parent(&dest);
        if fault == DirPublishFault::AfterOldMovedBeforeOldMovedJournal {
            return Err(InstallerError::PreconditionFailed(
                "injected fault: AfterOldMovedBeforeOldMovedJournal".into(),
            ));
        }
        jrn.phase = DirPublishPhase::OldMovedAside;
        write_atomic_json(&marker, &jrn, &format!("pub-{tx_id}"))?;
    } else if dest_existed_empty {
        if let Err(err) = retry_transient_fs(|| fs::remove_dir(&dest)) {
            let _ = fs::remove_dir_all(&staging_dir);
            let _ = fs::remove_file(&marker);
            return Err(InstallerError::PreconditionFailed(format!(
                "目标目录在发布前不再为空，已中止覆盖: {err}"
            )));
        }
    }

    if fault == DirPublishFault::AfterOldMovedBeforeNewPublished {
        return Err(InstallerError::PreconditionFailed(
            "injected fault: AfterOldMovedBeforeNewPublished".into(),
        ));
    }

    if let Err(err) = retry_transient_fs(|| fs::rename(&staging_dir, &dest)) {
        if had_previous_install && old_backup_dir.is_dir() && !dest.exists() {
            if retry_transient_fs(|| fs::rename(&old_backup_dir, &dest)).is_ok() {
                let _ = sync_parent(&dest);
                let _ = retry_transient_fs(|| fs::remove_dir_all(&staging_dir));
                let _ = retry_transient_fs(|| fs::remove_file(&marker));
            }
        } else if dest_existed_empty && !dest.exists() {
            let _ = fs::create_dir(&dest);
            let _ = retry_transient_fs(|| fs::remove_dir_all(&staging_dir));
            let _ = retry_transient_fs(|| fs::remove_file(&marker));
        } else if !had_previous_install && !dest.exists() {
            let _ = retry_transient_fs(|| fs::remove_dir_all(&staging_dir));
            let _ = retry_transient_fs(|| fs::remove_file(&marker));
        }
        return Err(err.into());
    }
    let _ = sync_parent(&dest);

    if fault == DirPublishFault::AfterNewRenamedBeforeNewPublishedJournal {
        return Err(InstallerError::PreconditionFailed(
            "injected fault: AfterNewRenamedBeforeNewPublishedJournal".into(),
        ));
    }

    jrn.phase = DirPublishPhase::NewPublished;
    write_atomic_json(&marker, &jrn, &format!("pub-{tx_id}"))?;

    if fault == DirPublishFault::AfterNewPublishedBeforeAudit {
        return Err(InstallerError::PreconditionFailed(
            "injected fault: AfterNewPublishedBeforeAudit".into(),
        ));
    }

    finalize_published_generation(
        shared,
        &lock,
        &marker,
        jrn,
        &old_backup_dir,
        audit_sink,
        post_publish_cleanup,
        false,
    )
}
