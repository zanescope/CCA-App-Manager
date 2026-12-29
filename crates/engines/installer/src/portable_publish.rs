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
    discover_pending_journals_readonly, file_sha256_hex, is_sha256_hex, retry_transient_fs,
    sha256_hex, sync_parent, tx_scoped_sibling_path, validate_id, write_atomic_json,
    write_synced_bytes, AuditRecord, AuditSink, SharedStateRoot, TargetLockGuard,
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
    /// The destination rename succeeded but its parent directory could not be flushed.
    NewGenerationParentSyncFailure,
    AfterNewPublishedBeforeAudit,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum DirPublishPhase {
    Staging,
    OldMovedAside,
    NewPublished,
}

/// Only a signature-verified source may supply a block map credential.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedStoreCredential {
    pub blockmap_sha256: String,
    pub publisher: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreClonePayload {
    pub recorded_at: chrono::DateTime<Utc>,
    pub source_root: String,
    pub payload_root: String,
    pub header_sha256: String,
    pub exe_sha256: String,
    pub unpacked_tree_digest: Option<String>,
    pub copied_file_count: usize,
    pub verified_credential: Option<VerifiedStoreCredential>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum PublishKind {
    StoreClone {
        provenance_payload: StoreClonePayload,
    },
    PortableZipInstall,
    PortableZipUpgrade,
}

#[derive(Debug, Clone, Default)]
pub struct StagingValidation {
    pub version: Option<String>,
    pub verified_store_credential: Option<VerifiedStoreCredential>,
}

pub type LegacyStagingFinalizer<'a> = dyn Fn(&TargetLockGuard) -> Result<()> + 'a;
pub type ZipCleanup<'a> = dyn Fn(&TargetLockGuard) -> std::result::Result<(), String> + 'a;
pub type StoreFinalizer<'a> =
    dyn Fn(&TargetLockGuard, &DirPublishJournal, &StoreClonePayload) -> Result<()> + 'a;
pub type MsixProvenanceFinalizer<'a> =
    dyn Fn(&TargetLockGuard, &DirPublishJournal, &VerifiedStoreCredential) -> Result<()> + 'a;
pub type StagingValidator<'a> = dyn Fn(&Path) -> Result<Option<String>> + 'a;
pub type RichStagingValidator<'a> = dyn Fn(&Path) -> Result<StagingValidation> + 'a;

#[derive(Default, Clone, Copy)]
pub struct PublishHooks<'a> {
    pub zip_cleanup: Option<&'a ZipCleanup<'a>>,
    pub legacy_staging: Option<&'a LegacyStagingFinalizer<'a>>,
    pub store_finalize: Option<&'a StoreFinalizer<'a>>,
    pub msix_provenance_finalize: Option<&'a MsixProvenanceFinalizer<'a>>,
    pub rich_staging_validator: Option<&'a RichStagingValidator<'a>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirPublishJournal {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publish_kind: Option<PublishKind>,
    pub tx_id: String,
    pub install_id: String,
    pub app_id: String,
    // Earlier ZIP-only readers require "version". Do not let them treat
    // a modern Store clone as an ordinary ZIP after a downgrade.
    #[serde(rename = "clientVersion", alias = "version")]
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_store_credential: Option<VerifiedStoreCredential>,
}

impl VerifiedStoreCredential {
    fn is_well_formed(&self) -> bool {
        !self.publisher.trim().is_empty() && is_sha256_hex(&self.blockmap_sha256)
    }
}

impl DirPublishJournal {
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut jrn: Self = serde_json::from_slice(bytes)?;
        validate_id(&jrn.tx_id)?;
        validate_id(&jrn.install_id)?;
        if [
            &jrn.app_id,
            &jrn.version,
            &jrn.artifact_sha256,
            &jrn.dest_root,
            &jrn.staging_dir,
            &jrn.old_backup_dir,
        ]
        .iter()
        .any(|s| s.trim().is_empty())
            || (jrn.phase != DirPublishPhase::Staging
                && jrn
                    .expected_new_fingerprint
                    .as_deref()
                    .is_none_or(str::is_empty))
        {
            return Err(InstallerError::ManualReviewRequired(
                "目录发布日志缺少必需的目标、版本或摘要，已保留恢复记录。".into(),
            ));
        }
        // Original v1 used hadPreviousInstall as its only discriminator.
        // Normalize in memory only. Both later layouts must carry a kind.
        if jrn.schema_version == 1
            && jrn.publish_kind.is_none()
            && jrn.verified_store_credential.is_none()
        {
            // Only the original wire shape can omit the kind. A stripped
            // modern journal or an explicit null is not a historical ZIP.
            let raw: serde_json::Value = serde_json::from_slice(bytes)?;
            if raw.get("version").is_none() || raw.get("publishKind").is_some() {
                return Err(InstallerError::ManualReviewRequired(
                    "目录发布日志缺少发布类型，已保留恢复记录。".into(),
                ));
            }
            jrn.publish_kind = Some(if jrn.had_previous_install {
                PublishKind::PortableZipUpgrade
            } else {
                PublishKind::PortableZipInstall
            });
        }
        match (
            jrn.schema_version,
            &jrn.publish_kind,
            jrn.had_previous_install,
        ) {
            (1 | 2, Some(PublishKind::PortableZipInstall), false)
            | (1 | 2, Some(PublishKind::PortableZipUpgrade), true)
                if jrn
                    .verified_store_credential
                    .as_ref()
                    .is_none_or(VerifiedStoreCredential::is_well_formed) => {}
            (1 | 2, Some(PublishKind::StoreClone { provenance_payload }), previous)
                if matches!(jrn.app_id.as_str(), "codex" | "claude")
                    && (previous || jrn.phase != DirPublishPhase::OldMovedAside)
                    && match (&jrn.previous_old_fingerprint, previous) {
                        (Some(fp), true) => is_sha256_hex(fp),
                        (None, false) => true,
                        _ => false,
                    }
                    && !provenance_payload.source_root.is_empty()
                    && !provenance_payload.payload_root.is_empty()
                    && !provenance_payload.header_sha256.is_empty()
                    && !provenance_payload.exe_sha256.is_empty()
                    && provenance_payload
                        .verified_credential
                        .as_ref()
                        .is_none_or(VerifiedStoreCredential::is_well_formed) => {}
            _ => {
                return Err(InstallerError::ManualReviewRequired(
                    "目录发布日志的 schemaVersion、publishKind 或安装代际不一致，已保留恢复记录。"
                        .into(),
                ))
            }
        }
        jrn.schema_version = 1;
        Ok(jrn)
    }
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

fn remove_marker(path: &Path) -> Result<()> {
    retry_transient_fs(|| fs::remove_file(path))?;
    sync_parent(path)?;
    Ok(())
}

fn remove_if_present(path: &Path) -> Result<()> {
    match retry_transient_fs(|| fs::remove_file(path)) {
        Ok(()) => {
            sync_parent(path)?;
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Discard our unpublished stage before retiring the only recovery marker.
fn discard_stage(staging_dir: &Path, marker: &Path) -> Result<()> {
    match retry_transient_fs(|| fs::remove_dir_all(staging_dir)) {
        Ok(()) => (),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
        Err(err) => return Err(err.into()),
    }
    sync_parent(staging_dir)?;
    remove_marker(marker)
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

pub fn write_owned_files_manifest(staging_dir: &Path) -> Result<()> {
    let manifest_path = staging_dir.join(OWNED_FILES_MANIFEST_NAME);
    if fs::symlink_metadata(&manifest_path).is_ok()
        && (is_symlink_or_reparse(&manifest_path)? || manifest_path.is_dir())
    {
        return Err(InstallerError::UnsafePath(format!(
            "暂存目录中的 {OWNED_FILES_MANIFEST_NAME} 不是安全普通文件: {}",
            manifest_path.display()
        )));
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
    match fs::symlink_metadata(&manifest_path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(_) => {}
    }
    if is_symlink_or_reparse(&manifest_path)? {
        return Err(InstallerError::UnsafePath(format!(
            "受管文件清单为符号链接，已拒绝读取: {}",
            manifest_path.display()
        )));
    }
    if !manifest_path.is_file() {
        return Err(InstallerError::UnsafePath(
            manifest_path.display().to_string(),
        ));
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

// Windows shortcuts install this pair *after* the ZIP ownership manifest is sealed.
// Recognize only the CCA wrapper and its two-line descriptor pointing at an owned GUI.
// The filenames alone are insufficient and a preview must never rewrite the manifest.
fn has_codex_launcher_pair(dir: &Path, owned: &BTreeSet<String>) -> Result<bool> {
    const MARKER: &[u8] = b"CCA_PORTABLE_LAUNCHER_V1_4e7b9a21";
    let launcher = dir.join("LaunchCodex.exe");
    let config = dir.join("cca-portable-launch.txt");
    for (path, limit) in [(&launcher, 2 * 1024 * 1024), (&config, 128)] {
        let Ok(meta) = fs::symlink_metadata(path) else {
            return Ok(false);
        };
        if !meta.is_file() || meta.len() > limit || is_symlink_or_reparse(path)? {
            return Ok(false);
        }
    }
    let config = fs::read(config)?;
    let Ok(text) = std::str::from_utf8(&config) else {
        return Ok(false);
    };
    let Some((target, flag)) = text.split_once('\n') else {
        return Ok(false);
    };
    if !matches!(flag, "require-cli=0\n" | "require-cli=1\n")
        || !matches!(
            target.to_ascii_lowercase().as_str(),
            "codex.exe" | "chatgpt.exe" | "app/codex.exe" | "app/chatgpt.exe"
        )
        || !owned.contains(&normalize_manifest_key(target))
    {
        return Ok(false);
    }
    let bytes = fs::read(launcher)?;
    Ok(bytes.starts_with(b"MZ") && bytes.windows(MARKER.len()).any(|w| w == MARKER))
}

fn owned_with_launcher(dir: &Path, app_id: &str) -> Result<Option<BTreeSet<String>>> {
    let Some(mut owned) = load_owned_files_manifest(dir)? else {
        return Ok(None);
    };
    if app_id == "codex" && has_codex_launcher_pair(dir, &owned)? {
        owned.insert(normalize_manifest_key("LaunchCodex.exe"));
        owned.insert(normalize_manifest_key("cca-portable-launch.txt"));
    }
    Ok(Some(owned))
}

/// Uninstall has no replacement tree or user-file migration step. For packages
/// carrying an ownership manifest, fail before removing any newly added files.
/// Legacy copies predate the manifest and still rely on the install-root guards.
pub fn ensure_no_unowned_files(dir: &Path, app_id: &str) -> Result<()> {
    checked_path(dir)?;
    let Some(owned) = owned_with_launcher(dir, app_id)? else {
        return Ok(());
    };
    let mut files = Vec::new();
    collect_relative_regular_files(dir, dir, &mut files)?;
    let extra = files
        .iter()
        .filter(|rel| !owned.contains(&normalize_manifest_key(rel)))
        .count();
    if extra > 0 {
        return Err(InstallerError::PreconditionFailed(format!(
            "便携应用目录 {} 内有 {extra} 个文件未列入安装清单。为保护个人文件，已中止卸载，请将这些文件移出后重新预览。",
            dir.display()
        )));
    }
    Ok(())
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
    app_id: &str,
    tx_id: &str,
) -> Result<Option<PathBuf>> {
    let owned = owned_with_launcher(old_backup_dir, app_id)?.unwrap_or_default();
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

        if fs::symlink_metadata(&dst).is_ok() {
            if is_symlink_or_reparse(&dst)? || !dst.is_file() {
                return Err(InstallerError::UnsafePath(format!(
                    "保全目标路径不是安全普通文件: {}",
                    dst.display()
                )));
            }
            if file_sha256_hex(&dst)? == file_sha256_hex(&src)? {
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
        tx_engine::copy_synced_with_hash(&src, &tmp)?;
        atomic_replace_file_with_tx_id(&tmp, &dst, tx_id)?;
    }
    Ok(Some(preserved_root))
}

fn validate_journal_paths(
    lock: &TargetLockGuard,
    jrn: &DirPublishJournal,
) -> Result<(PathBuf, PathBuf)> {
    validate_id(&jrn.tx_id)?;
    if checked_path(Path::new(&jrn.dest_root))? != checked_path(lock.install_root())? {
        return Err(InstallerError::UnsafePath(
            "目录发布日志的目标与持有的锁不一致".into(),
        ));
    }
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

/// Reserve only a fresh staging sibling. Never adopt an existing directory
/// as transaction-owned, even if the caller reused a transaction ID.
pub fn begin_directory_staging(lock: &TargetLockGuard, journal: &DirPublishJournal) -> Result<()> {
    require_settled_handoff(lock)?;
    let (stage, old) = validate_journal_paths(lock, journal)?;
    let marker = dir_publish_marker(lock);
    if journal.phase != DirPublishPhase::Staging
        || marker.try_exists()?
        || stage.try_exists()?
        || old.try_exists()?
    {
        return Err(InstallerError::PreconditionFailed(
            "发布记录或暂存、备份目录已存在，已停止以保留原文件。".into(),
        ));
    }
    if let Some(parent) = stage.parent() {
        create_synced_directories(parent)?;
    }
    crate::records::reserve_publication(lock, journal)?;
    if let Err(err) = fs::create_dir(&stage) {
        // Creation failed. This operation does not own anything at this path.
        remove_marker(&marker)?;
        return Err(err.into());
    }
    sync_parent(&stage)?;
    Ok(())
}

fn retire_previous_generation(
    dest: &Path,
    old_backup_dir: &Path,
    jrn: &mut DirPublishJournal,
    marker: &Path,
) -> Result<()> {
    if old_backup_dir.try_exists()? {
        if !jrn.had_previous_install {
            return Err(InstallerError::ManualReviewRequired(
                "首次安装发现意外的旧目录，已保留。".into(),
            ));
        }
        if let Some(preserved) = preserve_unowned_user_files_before_cleanup(
            dest,
            old_backup_dir,
            &jrn.app_id,
            &jrn.tx_id,
        )? {
            jrn.preserved_user_files_dir = Some(preserved.display().to_string());
            write_atomic_json(marker, jrn, &format!("pub-{}", jrn.tx_id))?;
        }
        retry_transient_fs(|| fs::remove_dir_all(old_backup_dir))?;
        sync_parent(old_backup_dir)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn finalize_published_generation(
    shared: &SharedStateRoot,
    lock: &TargetLockGuard,
    marker: &Path,
    mut jrn: DirPublishJournal,
    old_backup_dir: &Path,
    audit_sink: &dyn AuditSink,
    hooks: PublishHooks<'_>,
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
            "已发布目录 {} 的指纹与发布日志不符，已保留目标目录与恢复记录待人工核查",
            dest.display()
        )));
    }

    if let Some(PublishKind::StoreClone { provenance_payload }) = &jrn.publish_kind {
        let finalize = hooks.store_finalize.ok_or_else(|| {
            InstallerError::ManualReviewRequired(
                "Store 克隆需要工作台校验并写入来源凭据；已保留恢复日志。".into(),
            )
        })?;
        if old_backup_dir.try_exists()?
            && (!jrn.had_previous_install
                || Some(compute_dir_tree_fingerprint(old_backup_dir)?)
                    != jrn.previous_old_fingerprint)
        {
            return Err(InstallerError::ManualReviewRequired(
                "商店同步的旧目录已变化，保留两代目录和恢复记录以供核对。".into(),
            ));
        }
        finalize(lock, &jrn, provenance_payload)?;
        retire_previous_generation(&dest, old_backup_dir, &mut jrn, marker)?;
        remove_marker(marker)?;
        return Ok(DirPublishOutcome {
            tx_id: jrn.tx_id,
            install_id: jrn.install_id,
            dest_root: dest,
            version: jrn.version,
            artifact_sha256: jrn.artifact_sha256,
            new_fingerprint: expected_fp,
            recovered_from_interrupted_publish: recovered,
            rolled_back_to_previous: false,
            preserved_user_files_dir: jrn.preserved_user_files_dir.map(PathBuf::from),
        });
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

    retire_previous_generation(&dest, old_backup_dir, &mut jrn, marker)?;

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

    // Run caller-provided post-publish provenance persistence (for authenticated MSIX archives)
    // OR cleanup (clearing stale Store provenance when upgrading to a non-MSIX portable ZIP)
    // BEFORE removing `dir-publish.json`, so crash recovery deterministically replays it!
    if let Some(ref cred) = jrn.verified_store_credential {
        let bm_path = dest.join("AppxBlockMap.xml");
        if !bm_path.is_file() || is_symlink_or_reparse(&bm_path)? {
            return Err(InstallerError::ManualReviewRequired(
                "已发布的 MSIX 目录缺少与来源凭据绑定的 AppxBlockMap.xml，已保留恢复记录。".into(),
            ));
        }
        let actual_bm_sha = file_sha256_hex(&bm_path)?;
        if !actual_bm_sha.eq_ignore_ascii_case(&cred.blockmap_sha256) {
            return Err(InstallerError::ManualReviewRequired(format!(
                "已发布的 MSIX 目录 AppxBlockMap.xml 摘要与发布日志不一致（期望 {}，实际 {}），已保留恢复记录。",
                cred.blockmap_sha256, actual_bm_sha
            )));
        }
        let finalize_msix = hooks.msix_provenance_finalize.ok_or_else(|| {
            InstallerError::ManualReviewRequired(
                "MSIX 便携发布需要工作台写入来源凭据 store-provenance.json；已保留恢复日志。"
                    .into(),
            )
        })?;
        finalize_msix(lock, &jrn, cred)?;
    } else {
        if let Some(cleanup) = hooks.zip_cleanup {
            cleanup(lock).map_err(InstallerError::PreconditionFailed)?;
        }
        // This invariant also applies to callers using the standalone installer API.
        remove_if_present(&lock.install_state_dir().join("store-provenance.json"))?;
    }
    let preserved_user_files_dir = jrn.preserved_user_files_dir.map(PathBuf::from);
    remove_marker(marker)?;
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
    hooks: PublishHooks<'_>,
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
                retry_transient_fs(|| fs::remove_dir_all(staging_dir))?;
                sync_parent(staging_dir)?;
            }
            remove_marker(marker)?;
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
                hooks,
                true,
            );
        }
        return Err(InstallerError::ManualReviewRequired(
            "检测到上次目录切换中断且目标目录指纹与新旧两代记录均不符，已保留目标目录与恢复记录等待人工处理。".into(),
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
                sync_parent(dest)?;
                jrn.phase = DirPublishPhase::NewPublished;
                write_atomic_json(marker, &jrn, &format!("pub-{}", jrn.tx_id))?;
                return finalize_published_generation(
                    shared,
                    lock,
                    marker,
                    jrn,
                    old_backup_dir,
                    audit_sink,
                    hooks,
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
                sync_parent(dest)?;
                if staging_dir.exists() {
                    retry_transient_fs(|| fs::remove_dir_all(staging_dir))?;
                    sync_parent(staging_dir)?;
                }
                remove_marker(marker)?;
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
        "检测到上次目录切换中断且两代目录指纹均不完整，已保留目标目录与恢复记录等待人工处理。"
            .into(),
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
    post_publish_cleanup: Option<&ZipCleanup<'_>>,
) -> Result<Option<DirPublishOutcome>> {
    recover_dir_publish_with_hooks(
        shared,
        lock,
        audit_sink,
        PublishHooks {
            zip_cleanup: post_publish_cleanup,
            ..Default::default()
        },
    )
}

pub fn recover_dir_publish_with_hooks(
    shared: &SharedStateRoot,
    lock: &TargetLockGuard,
    audit_sink: &dyn AuditSink,
    hooks: PublishHooks<'_>,
) -> Result<Option<DirPublishOutcome>> {
    let marker = dir_publish_marker(lock);
    if !marker.try_exists()? {
        return Ok(None);
    }
    require_settled_handoff(lock)?;
    let mut jrn: DirPublishJournal = DirPublishJournal::decode(&fs::read(&marker)?)?;
    let (staging_dir, old_backup_dir) = validate_journal_paths(lock, &jrn)?;
    let dest = checked_path(lock.install_root())?;

    // A previous rename can be visible after a failed directory flush. Make its
    // directory entry durable before using that observation to advance the journal.
    match sync_parent(&dest) {
        Ok(()) => (),
        // A first installation can lose its whole uncommitted staging parent.
        Err(err)
            if err.kind() == std::io::ErrorKind::NotFound
                && jrn.phase == DirPublishPhase::Staging
                && !jrn.had_previous_install => {}
        Err(err) => return Err(err.into()),
    }
    match jrn.phase {
        DirPublishPhase::NewPublished => {
            let outcome = finalize_published_generation(
                shared,
                lock,
                &marker,
                jrn,
                &old_backup_dir,
                audit_sink,
                hooks,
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
                hooks,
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
                    hooks,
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
                        hooks,
                        true,
                    )?;
                    return Ok(Some(outcome));
                }
                if old_exists || !jrn.had_previous_install {
                    return Err(InstallerError::ManualReviewRequired(format!(
                        "检测到便携目录重命名后目标目录 {} 内容与发布记录不符，已保留目标目录与恢复记录等待人工核查。",
                        dest.display()
                    )));
                }
            }

            // Neither rename occurred yet: safe to clean up only our staging directory and marker!
            if staging_exists {
                retry_transient_fs(|| fs::remove_dir_all(&staging_dir))?;
                sync_parent(&staging_dir)?;
            }
            remove_marker(&marker)?;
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
    staging_validator: Option<&StagingValidator<'_>>,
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
    staging_validator: Option<&StagingValidator<'_>>,
    post_publish_cleanup: Option<&ZipCleanup<'_>>,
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

/// Resolve the destination and every enclosing protected directory as a set.
/// All publication paths use the same acquisition order as localization and cleanup.
pub fn lock_publish_parents<'a>(
    shared: &SharedStateRoot,
    dest: &Path,
    flavor_id: &str,
    tx_id: &str,
    action: &str,
    protected_user_data: impl IntoIterator<Item = &'a Path>,
) -> Result<(TargetLockGuard, Vec<TargetLockGuard>)> {
    let (physical, id) = tx_engine::canonical_install_root_id(dest)?;
    let mut resources = vec![physical.clone()];
    let dest = physical.as_path();
    for protected in protected_user_data {
        if path_contains_or_equals(dest, protected) {
            return Err(InstallerError::PreconditionFailed(format!(
                "检测到受保护的用户数据目录（{}）与目标安装目录（{}）重合或位于其下，为避免安装或升级清除配置与聊天记录，已拒绝执行。",
                protected.display(),
                dest.display()
            )));
        }
        if path_contains_or_equals(protected, dest) {
            resources.push(protected.to_path_buf());
        }
    }
    let mut locks = shared.acquire_ordered_locks(&resources, flavor_id, tx_id, action)?;
    let index = locks
        .iter()
        .position(|l| l.root_id() == id)
        .ok_or_else(|| InstallerError::UnsafePath("安装目标在获取锁期间发生变化。".into()))?;
    Ok((locks.remove(index), locks))
}

fn require_settled_handoff(lock: &TargetLockGuard) -> Result<()> {
    let path = lock
        .install_state_dir()
        .join(tx_engine::shared_state::GATEWAY_HANDOFF_FILE);
    if checked_path(&path)?.try_exists()? {
        return Err(InstallerError::ManualReviewRequired(
            "网关配置尚未完成恢复，请先完成上次操作再更新应用。".into(),
        ));
    }
    Ok(())
}

/// Both clone and archive publication must respect an interrupted uninstall or WAL.
pub fn ensure_directory_publish_ready(
    lock: &TargetLockGuard,
    begin_publication: &dyn Fn() -> Result<()>,
) -> Result<()> {
    require_settled_handoff(lock)?;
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

    Ok(())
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
    staging_validator: Option<&StagingValidator<'_>>,
    post_publish_cleanup: Option<&ZipCleanup<'_>>,
    begin_publication: &dyn Fn() -> Result<()>,
    fault: DirPublishFault,
) -> Result<DirPublishOutcome> {
    publish_portable_zip_controlled_with_hooks(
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
        PublishHooks {
            zip_cleanup: post_publish_cleanup,
            ..Default::default()
        },
        begin_publication,
        fault,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn publish_portable_zip_controlled_with_hooks(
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
    staging_validator: Option<&StagingValidator<'_>>,
    hooks: PublishHooks<'_>,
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
    let (lock, _parent_locks) = lock_publish_parents(
        shared,
        dest_root,
        flavor_id,
        tx_id,
        "portable-zip-publish",
        protected_user_data.iter().map(PathBuf::as_path),
    )?;
    let dest = checked_path(lock.install_root())?;
    ensure_directory_publish_ready(&lock, begin_publication)?;
    if lock
        .install_state_dir()
        .join("portable-staging.json")
        .try_exists()?
    {
        begin_publication()?;
        hooks.legacy_staging.ok_or_else(|| {
            InstallerError::ManualReviewRequired(
                "请使用工作台收尾历史便携克隆记录，再继续发布。".into(),
            )
        })?(&lock)?;
    }
    // Prior published files may already require registration and audit.
    if dir_publish_marker(&lock).try_exists()? {
        begin_publication()?;
    }
    // Recover any interrupted prior publish FIRST!
    if let Some(recovered) = recover_dir_publish_with_hooks(shared, &lock, audit_sink, hooks)? {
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
        publish_kind: Some(if had_previous_install {
            PublishKind::PortableZipUpgrade
        } else {
            PublishKind::PortableZipInstall
        }),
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
        verified_store_credential: None,
    };
    begin_directory_staging(&lock, &jrn)?;

    // Extract safely into `staging_dir` and run optional client-specific validation (which may also
    // return the real detected app version and any cryptographically verified MSIX Store credential
    // so both the audit record and `store-provenance.json` capture authoritative facts immediately).
    if let Err(err) = extract_zip_file_safely(zip_path, &staging_dir, ExtractLimits::default()) {
        discard_stage(&staging_dir, &marker)?;
        return Err(err);
    }
    if let Some(rich_validator) = hooks.rich_staging_validator {
        match rich_validator(&staging_dir) {
            Ok(validated) => {
                if let Some(detected_ver) = validated.version.filter(|v| !v.trim().is_empty()) {
                    jrn.version = detected_ver;
                }
                jrn.verified_store_credential = validated.verified_store_credential;
            }
            Err(err) => {
                discard_stage(&staging_dir, &marker)?;
                return Err(err);
            }
        }
    } else if let Some(validator) = staging_validator {
        match validator(&staging_dir) {
            Ok(Some(detected_ver)) if !detected_ver.trim().is_empty() => {
                jrn.version = detected_ver;
            }
            Ok(_) => {}
            Err(err) => {
                discard_stage(&staging_dir, &marker)?;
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

    publish_prepared_generation(
        shared,
        &lock,
        jrn,
        dest_existed_empty,
        audit_sink,
        hooks,
        fault,
    )
}

/// Commit a fully validated same-volume staging tree using the same journal and rename protocol
/// for client clones, ZIP installs and in-place upgrades. The caller retains all guards.
pub fn publish_prepared_generation(
    shared: &SharedStateRoot,
    lock: &TargetLockGuard,
    mut jrn: DirPublishJournal,
    dest_existed_empty: bool,
    audit_sink: &dyn AuditSink,
    hooks: PublishHooks<'_>,
    fault: DirPublishFault,
) -> Result<DirPublishOutcome> {
    require_settled_handoff(lock)?;
    let dest = checked_path(lock.install_root())?;
    let (staging_dir, old_backup_dir) = validate_journal_paths(lock, &jrn)?;
    let marker = dir_publish_marker(lock);
    let tx_id = jrn.tx_id.clone();
    let had_previous_install = jrn.had_previous_install;
    if fault == DirPublishFault::AfterStagingBeforeSwap {
        return Err(InstallerError::PreconditionFailed(
            "injected fault: AfterStagingBeforeSwap".into(),
        ));
    }

    // Two-generation switch: move old aside (if upgrading) -> persist OldMovedAside -> move new in -> persist NewPublished!
    if had_previous_install {
        retry_transient_fs(|| fs::rename(&dest, &old_backup_dir))?;
        sync_parent(&dest)?;
        if fault == DirPublishFault::AfterOldMovedBeforeOldMovedJournal {
            return Err(InstallerError::PreconditionFailed(
                "injected fault: AfterOldMovedBeforeOldMovedJournal".into(),
            ));
        }
        jrn.phase = DirPublishPhase::OldMovedAside;
        write_atomic_json(&marker, &jrn, &format!("pub-{tx_id}"))?;
    } else if dest_existed_empty {
        if let Err(err) = retry_transient_fs(|| fs::remove_dir(&dest)) {
            discard_stage(&staging_dir, &marker)?;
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
                sync_parent(&dest)?;
                discard_stage(&staging_dir, &marker)?;
            }
        } else if dest_existed_empty && !dest.exists() {
            fs::create_dir(&dest)?;
            discard_stage(&staging_dir, &marker)?;
        } else if !had_previous_install && !dest.exists() {
            discard_stage(&staging_dir, &marker)?;
        }
        return Err(err.into());
    }
    let parent_sync = if fault == DirPublishFault::NewGenerationParentSyncFailure {
        Err(std::io::Error::other(
            "injected publish parent sync failure",
        ))
    } else {
        sync_parent(&dest)
    };
    parent_sync?;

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
        lock,
        &marker,
        jrn,
        &old_backup_dir,
        audit_sink,
        hooks,
        false,
    )
}
