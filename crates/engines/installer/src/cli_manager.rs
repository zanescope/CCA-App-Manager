//! Standalone CLI binary installation, upgrade, ownership verification, and crash-safe shared
//! user-PATH reference counting.
//!
//! Safety guarantees (Suite E-#3, E-#5, P1-7):
//! - Refuses to overwrite an existing same-name executable on fresh install when no matching
//!   `ManagedInstallRecord` owns it.
//! - Verifies on-disk SHA-256 matches `record.artifact_sha256` before upgrading or uninstalling,
//!   preserving any binary manually replaced by the user.
//! - Durably records CCA-added PATH directories in `cca-owned-paths.json` BEFORE writing to
//!   `PathEnvStore`, so a crash between PATH update and `ManagedInstallRecord` persistence still
//!   remembers CCA ownership on retry (`CliInstallFault::AfterPathWriteBeforeRecord`).
//! - Removes a PATH entry on uninstall ONLY when CCA originally added it AND zero remaining
//!   managed installations still reference that directory.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use tx_engine::{
    checked_path, create_synced_directories, file_sha256_hex, recover_journal_under_lock,
    reread_and_finalize_under_lock, validate_id, write_atomic_json, write_synced_bytes, AuditSink,
    CrashPoint, SharedStateRoot, StagedFileWrite,
};

use crate::manifest::{CatalogAppKind, InstallerKind, ManifestProvenance};
use crate::records::{
    get_managed_install, list_managed_installs, normalize_path_key, remove_managed_install,
    upsert_managed_install, ManagedInstallRecord, OwnedPathEntry,
};
use crate::{InstallerError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliInstallFault {
    None,
    /// Simulates crash right after replacing the target binary on disk while the WAL file
    /// transaction is still in `Committing` (BEFORE `Committed` / audit / PATH / record).
    MidFileCommitBeforeCommitted,
    /// Simulates crash right after adding `managed_bin_dir` to user PATH and BEFORE
    /// persisting `ManagedInstallRecord`!
    AfterPathWriteBeforeRecord,
}

/// Injectable abstraction over user-level PATH storage so tests never mutate host PATH/Registry.
pub trait PathEnvStore {
    fn read_entries(&self) -> Result<Vec<PathBuf>>;
    fn write_entries(&self, entries: &[PathBuf]) -> Result<()>;
}

/// File-backed `PathEnvStore` (one directory path per line) for deterministic isolated testing.
#[derive(Debug, Clone)]
pub struct FilePathEnvStore {
    path: PathBuf,
}

impl FilePathEnvStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl PathEnvStore for FilePathEnvStore {
    fn read_entries(&self) -> Result<Vec<PathBuf>> {
        if !self.path.is_file() {
            return Ok(Vec::new());
        }
        let content = fs::read_to_string(&self.path)?;
        Ok(content
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(PathBuf::from)
            .collect())
    }

    fn write_entries(&self, entries: &[PathBuf]) -> Result<()> {
        let mut content = String::new();
        for e in entries {
            content.push_str(&e.display().to_string());
            content.push('\n');
        }
        if let Some(parent) = self.path.parent() {
            create_synced_directories(parent)?;
        }
        let tmp = tx_engine::tx_scoped_sibling_path(&self.path, "path-env", "tmp");
        let _ = fs::remove_file(&tmp);
        write_synced_bytes(&tmp, content.as_bytes())?;
        tx_engine::atomic_replace_file_with_tx_id(&tmp, &self.path, "path-env")?;
        Ok(())
    }
}

pub(crate) fn path_lock_resource(shared: &SharedStateRoot) -> PathBuf {
    shared.base_dir().join("shared-user-path-resource")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CliInstallTxJournal {
    schema_version: u32,
    tx_id: String,
    install_id: String,
    app_id: String,
    binary_name: String,
    expected_sha256: String,
    version: String,
}

fn cli_install_tx_marker(bin_state_dir: &Path, install_id: &str) -> PathBuf {
    bin_state_dir.join(format!("cli-install-{install_id}.json"))
}

/// A committed binary may already own this bin directory's PATH entry
/// before its installation appears in the registry. The installing CLI
/// can finish that handoff on retry. A removal cannot settle it.
pub fn require_no_pending_cli_install(state: &Path) -> Result<()> {
    for entry in fs::read_dir(checked_path(state)?)? {
        let name = entry?.file_name();
        if name
            .to_str()
            .is_some_and(|s| s.starts_with("cli-install-") && s.ends_with(".json"))
        {
            return Err(InstallerError::PreconditionFailed(
                "命令行安装登记尚未完成，请先重试上次安装再清理。".into(),
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OwnedPathLedger {
    schema_version: u32,
    owned_keys: Vec<String>,
}

fn owned_path_ledger_file(path_state_dir: &Path) -> PathBuf {
    path_state_dir.join("cca-owned-paths.json")
}

fn load_owned_path_ledger(path_state_dir: &Path) -> Result<OwnedPathLedger> {
    let p = owned_path_ledger_file(path_state_dir);
    if !p.is_file() {
        return Ok(OwnedPathLedger {
            schema_version: 1,
            owned_keys: Vec::new(),
        });
    }
    let ledger: OwnedPathLedger = serde_json::from_slice(&fs::read(&p)?)?;
    Ok(ledger)
}

fn save_owned_path_ledger(
    path_state_dir: &Path,
    ledger: &OwnedPathLedger,
    tag: &str,
) -> Result<()> {
    write_atomic_json(&owned_path_ledger_file(path_state_dir), ledger, tag)?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliInstallOutcome {
    pub install_id: String,
    pub binary_path: PathBuf,
    pub version: String,
    pub sha256: String,
    pub added_path_entry: bool,
}

fn lock_cli_resources(
    shared: &SharedStateRoot,
    bin: &Path,
    flavor: &str,
    tx: &str,
    action: &str,
) -> Result<(tx_engine::TargetLockGuard, tx_engine::TargetLockGuard)> {
    let mut locks = shared.acquire_ordered_locks(
        &[bin.to_owned(), path_lock_resource(shared)],
        flavor,
        tx,
        action,
    )?;
    let (_, bin_id) = tx_engine::canonical_install_root_id(bin)?;
    let index = locks
        .iter()
        .position(|lock| lock.root_id() == bin_id)
        .ok_or_else(|| InstallerError::UnsafePath("CLI 安装目录在加锁期间发生变化。".into()))?;
    let bin = locks.remove(index);
    let path = locks
        .pop()
        .ok_or_else(|| InstallerError::UnsafePath("CLI 安装目录与共享 PATH 状态重合。".into()))?;
    Ok((bin, path))
}

/// Install or upgrade a verified standalone CLI binary into `managed_bin_dir` and register
/// its shared user `PATH` entry with crash-safe ownership tracking and reference counting.
#[allow(clippy::too_many_arguments)]
pub fn install_or_upgrade_cli_binary(
    shared: &SharedStateRoot,
    install_id: &str,
    app_id: &str,
    version: &str,
    binary_name: &str,
    staged_binary_path: &Path,
    expected_sha256: &str,
    provenance: ManifestProvenance,
    managed_bin_dir: &Path,
    path_store: &dyn PathEnvStore,
    tx_id: &str,
    flavor_id: &str,
    audit_sink: &dyn AuditSink,
) -> Result<CliInstallOutcome> {
    install_or_upgrade_cli_binary_with_fault(
        shared,
        install_id,
        app_id,
        version,
        binary_name,
        staged_binary_path,
        expected_sha256,
        provenance,
        managed_bin_dir,
        path_store,
        tx_id,
        flavor_id,
        audit_sink,
        CliInstallFault::None,
    )
}

const CLI_INPUTS: &str = "cli-install";

fn reconcile_cli_wal_under_lock(
    bin_lock: &tx_engine::TargetLockGuard,
    audit_sink: &dyn AuditSink,
) -> Result<()> {
    let inspection = reread_and_finalize_under_lock(bin_lock, audit_sink)?;
    for jrn in inspection.unresolved_journals {
        if matches!(
            jrn.action.as_str(),
            "cli-install" | "cli-upgrade" | "cli-uninstall"
        ) {
            let _ = recover_journal_under_lock(bin_lock, &jrn.tx_id, audit_sink, &|p| {
                bin_lock
                    .validate_target(p)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            })?;
        } else {
            return Err(InstallerError::PreconditionFailed(format!(
                "目标命令行目录存在尚未解决的非 CLI 事务 {}（{:?}），请先完成恢复后再操作。",
                jrn.tx_id, jrn.state
            )));
        }
    }
    tx_engine::LockedScratch::reclaim_abandoned(bin_lock, CLI_INPUTS)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn install_or_upgrade_cli_binary_with_fault(
    shared: &SharedStateRoot,
    install_id: &str,
    app_id: &str,
    version: &str,
    binary_name: &str,
    staged_binary_path: &Path,
    expected_sha256: &str,
    provenance: ManifestProvenance,
    managed_bin_dir: &Path,
    path_store: &dyn PathEnvStore,
    tx_id: &str,
    flavor_id: &str,
    audit_sink: &dyn AuditSink,
    fault: CliInstallFault,
) -> Result<CliInstallOutcome> {
    validate_id(install_id)?;
    validate_id(tx_id)?;
    validate_id(binary_name)?;

    let (bin_lock, path_lock) =
        lock_cli_resources(shared, managed_bin_dir, flavor_id, tx_id, "cli-install")?;
    // Accept one-shot inputs such as a pipe. Pin the bytes while streaming into
    // a private regular file that stays owned by this lock through WAL staging.
    let scratch = tx_engine::LockedScratch::new(&bin_lock, CLI_INPUTS)?;
    let snapshot = scratch.path().join("payload");
    let actual_sha = tx_engine::copy_synced_with_hash(staged_binary_path, &snapshot)?;
    if !actual_sha.eq_ignore_ascii_case(expected_sha256) {
        return Err(InstallerError::IntegrityMismatch(format!(
            "CLI 二进制 SHA-256 不一致：期望 {expected_sha256}，实际 {actual_sha}"
        )));
    }

    // P1-6b: Reconcile ALL pending/uncommitted CLI WAL journals strictly BEFORE inspecting disk or
    // writing anything! If a previous CLI write crashed mid-`Committing`, this rolls the binary
    // back to its exact pre-image and finalizes any terminal audit so disk, record, PATH, and
    // audit never diverge!
    reconcile_cli_wal_under_lock(&bin_lock, audit_sink)?;

    let canonical_bin_dir = checked_path(bin_lock.install_root())?;
    create_synced_directories(&canonical_bin_dir)?;
    let target_bin = canonical_bin_dir.join(binary_name);

    let existing_rec = get_managed_install(shared, install_id)?;
    if let Some(ref rec) = existing_rec {
        // P1-6a: Verify upgrade targets the EXACT same CLI app, install_root, and binary_path!
        let rec_root_key = normalize_path_key(&rec.install_root);
        let cur_root_key = normalize_path_key(&canonical_bin_dir);
        let rec_bin_key = rec.binary_path.as_deref().map(normalize_path_key);
        let cur_bin_key = normalize_path_key(&target_bin);
        if rec.install_method != InstallerKind::CliBinary
            || rec.app_id != app_id
            || rec_root_key != cur_root_key
            || rec_bin_key.as_deref() != Some(cur_bin_key.as_str())
        {
            return Err(InstallerError::InstallIdConflict(format!(
                "安装标识 {install_id} 已登记为其他目录或可执行文件（{}），禁止更换目标并接管 {}。",
                rec.binary_path
                    .as_deref()
                    .unwrap_or(&rec.install_root)
                    .display(),
                target_bin.display()
            )));
        }
    }

    let tx_marker = cli_install_tx_marker(bin_lock.install_state_dir(), install_id);
    let pending_cli_tx: Option<CliInstallTxJournal> = if tx_marker.is_file() {
        Some(serde_json::from_slice(&fs::read(&tx_marker)?)?)
    } else {
        None
    };

    // P1-F ownership verification BEFORE writing or overwriting `target_bin`!
    // On fresh install (`existing_rec.is_none()`), NEVER claim a pre-existing same-name binary
    // even if its bytes match `actual_sha` — ONLY allow resuming when a durable CCA transaction
    // marker (`cli-install-<install_id>.json`) binds this exact install_id, app_id, binary_name,
    // and SHA-256 (after all uncommitted WALs above have already been reconciled!).
    let mut is_resuming_committed_fresh_tx = false;
    let mut is_resuming_committed_upgrade_tx = false;
    if target_bin.try_exists()? {
        let on_disk_sha = file_sha256_hex(&target_bin)?;
        match &existing_rec {
            None => {
                let matches_pending_tx = pending_cli_tx.as_ref().is_some_and(|tx| {
                    tx.install_id == install_id
                        && tx.app_id == app_id
                        && tx.binary_name == binary_name
                        && tx.expected_sha256.eq_ignore_ascii_case(&actual_sha)
                        && on_disk_sha.eq_ignore_ascii_case(&actual_sha)
                });
                if !matches_pending_tx {
                    return Err(InstallerError::PreconditionFailed(format!(
                        "受管目录中已存在同名程序 {} 且从未由本工具安装，已拒绝接管或覆盖以保护用户原有文件。",
                        target_bin.display()
                    )));
                }
                is_resuming_committed_fresh_tx = true;
            }
            Some(rec) => {
                let matches_pending_upgrade = pending_cli_tx.as_ref().is_some_and(|tx| {
                    tx.install_id == install_id
                        && tx.app_id == app_id
                        && tx.binary_name == binary_name
                        && tx.expected_sha256.eq_ignore_ascii_case(&actual_sha)
                        && on_disk_sha.eq_ignore_ascii_case(&actual_sha)
                });
                if matches_pending_upgrade {
                    is_resuming_committed_upgrade_tx = true;
                } else if !on_disk_sha.eq_ignore_ascii_case(&rec.artifact_sha256) {
                    return Err(InstallerError::PreconditionFailed(format!(
                        "检测到受管 CLI 文件 {} 已被用户或外部程序替换，已拒绝覆盖。",
                        target_bin.display()
                    )));
                }
            }
        }
    }

    let action = if existing_rec.is_some() {
        "cli-upgrade"
    } else {
        "cli-install"
    };
    let already_committed_exact = is_resuming_committed_fresh_tx
        || is_resuming_committed_upgrade_tx
        || (existing_rec
            .as_ref()
            .is_some_and(|rec| rec.artifact_sha256.eq_ignore_ascii_case(&actual_sha))
            && target_bin.try_exists()?
            && file_sha256_hex(&target_bin)
                .ok()
                .is_some_and(|s| s.eq_ignore_ascii_case(&actual_sha)));
    if !already_committed_exact {
        tx_engine::require_new_tx_id(&bin_lock, tx_id)?;
    }

    // Persist durable CLI install intent BEFORE touching `target_bin` or user PATH!
    let cli_tx = CliInstallTxJournal {
        schema_version: 1,
        tx_id: tx_id.to_string(),
        install_id: install_id.to_string(),
        app_id: app_id.to_string(),
        binary_name: binary_name.to_string(),
        expected_sha256: actual_sha.clone(),
        version: version.to_string(),
    };
    write_atomic_json(&tx_marker, &cli_tx, &format!("cli-tx-{tx_id}"))?;

    if !already_committed_exact {
        let writes = [StagedFileWrite {
            role: "cli_binary".into(),
            target_path: target_bin.clone(),
            payload: Some(tx_engine::StagedPayload::TempFile(snapshot)),
        }];
        let note = format!("安装/更新受管 CLI {app_id}（版本 {version}）");
        let crash_point = match fault {
            CliInstallFault::MidFileCommitBeforeCommitted => CrashPoint::MidCommittingAfter(1),
            _ => CrashPoint::None,
        };
        let pins = std::collections::BTreeMap::from([("cli_binary".into(), actual_sha.clone())]);
        tx_engine::fault_injection::with(crash_point, || {
            tx_engine::TxRequest::new(tx_id, app_id, action, flavor_id, &writes)
                .note(&note)
                .expected_outputs(&pins)
                .execute(&bin_lock, audit_sink)
        })?;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&target_bin, fs::Permissions::from_mode(0o755))?;
    }

    // Update user PATH under shared PATH lock while durably recording CCA ownership BEFORE mutating PATH!
    let mut entries = path_store.read_entries()?;
    let bin_key = normalize_path_key(&canonical_bin_dir);
    let already_in_path = entries.iter().any(|e| normalize_path_key(e) == bin_key);
    let mut ledger = load_owned_path_ledger(path_lock.install_state_dir())?;
    let previously_owned_by_cca = ledger.owned_keys.iter().any(|k| k == &bin_key)
        || list_managed_installs(shared)?.iter().any(|rec| {
            rec.owned_path_entries
                .iter()
                .any(|pe| pe.added_by_cca && normalize_path_key(&pe.dir) == bin_key)
        });

    let added_now = if !already_in_path {
        // Persist ownership intent BEFORE calling `path_store.write_entries` so a crash
        // right after writing PATH never loses CCA ownership!
        if !ledger.owned_keys.iter().any(|k| k == &bin_key) {
            ledger.schema_version = 1;
            ledger.owned_keys.push(bin_key.clone());
            save_owned_path_ledger(
                path_lock.install_state_dir(),
                &ledger,
                &format!("path-own-{tx_id}"),
            )?;
        }
        entries.push(canonical_bin_dir.clone());
        path_store.write_entries(&entries)?;
        true
    } else {
        false
    };

    if fault == CliInstallFault::AfterPathWriteBeforeRecord {
        return Err(InstallerError::PreconditionFailed(
            "injected fault: AfterPathWriteBeforeRecord".into(),
        ));
    }

    let now = Utc::now().to_rfc3339();
    let record = ManagedInstallRecord {
        install_id: install_id.to_string(),
        app_id: app_id.to_string(),
        kind: CatalogAppKind::Cli,
        scope: "user".into(),
        install_method: InstallerKind::CliBinary,
        version: version.to_string(),
        artifact_sha256: actual_sha.clone(),
        install_root: canonical_bin_dir.clone(),
        binary_path: Some(target_bin.clone()),
        system_product_id: None,
        owned_shortcuts: Vec::new(),
        owned_path_entries: vec![OwnedPathEntry {
            dir: canonical_bin_dir,
            added_by_cca: added_now || previously_owned_by_cca,
        }],
        provenance,
        installed_at: existing_rec
            .map(|r| r.installed_at)
            .unwrap_or_else(|| now.clone()),
        updated_at: now,
    };
    upsert_managed_install(shared, record)?;
    let _ = tx_engine::retry_transient_fs(|| fs::remove_file(&tx_marker));

    Ok(CliInstallOutcome {
        install_id: install_id.to_string(),
        binary_path: target_bin,
        version: version.to_string(),
        sha256: actual_sha,
        added_path_entry: added_now,
    })
}

/// Remove a managed PATH entry ONLY if it was added by CCA AND zero remaining managed
/// installations still reference the same directory (Suite E-#5).
pub(crate) fn reconcile_path_entries_after_removal(
    path_lock: &tx_engine::TargetLockGuard,
    removed_entries: &[OwnedPathEntry],
    remaining_records: &[ManagedInstallRecord],
    path_store: &dyn PathEnvStore,
    tx_id: &str,
) -> Result<Vec<PathBuf>> {
    if removed_entries.is_empty() {
        return Ok(Vec::new());
    }
    let mut current = path_store.read_entries()?;
    let mut ledger = load_owned_path_ledger(path_lock.install_state_dir())?;
    let mut ledger_changed = false;
    let mut removed_from_path = Vec::new();
    for entry in removed_entries {
        let key = normalize_path_key(&entry.dir);
        let owned_by_cca = entry.added_by_cca || ledger.owned_keys.iter().any(|k| k == &key);
        if !owned_by_cca {
            continue;
        }
        let still_referenced = remaining_records.iter().any(|rec| {
            rec.owned_path_entries
                .iter()
                .any(|pe| normalize_path_key(&pe.dir) == key)
        });
        if still_referenced {
            continue;
        }
        let before_len = current.len();
        current.retain(|p| normalize_path_key(p) != key);
        if current.len() != before_len {
            removed_from_path.push(entry.dir.clone());
        }
        let before_keys = ledger.owned_keys.len();
        ledger.owned_keys.retain(|k| k != &key);
        if ledger.owned_keys.len() != before_keys {
            ledger_changed = true;
        }
    }
    if !removed_from_path.is_empty() {
        path_store.write_entries(&current)?;
    }
    if ledger_changed {
        save_owned_path_ledger(
            path_lock.install_state_dir(),
            &ledger,
            &format!("path-own-rm-{tx_id}"),
        )?;
    }
    Ok(removed_from_path)
}

/// Precisely uninstall a managed CLI binary via ownership check, WAL deletion, and refcounted
/// PATH cleanup, leaving user configs (`~/.codex`, `~/.claude`) and user-replaced binaries untouched.
pub fn uninstall_managed_cli(
    shared: &SharedStateRoot,
    install_id: &str,
    path_store: &dyn PathEnvStore,
    tx_id: &str,
    flavor_id: &str,
    audit_sink: &dyn AuditSink,
) -> Result<Vec<PathBuf>> {
    validate_id(tx_id)?;
    let record = get_managed_install(shared, install_id)?.ok_or_else(|| {
        InstallerError::PreconditionFailed(format!("未找到受管 CLI 安装记录: {install_id}"))
    })?;
    let bin_path = record.binary_path.clone().ok_or_else(|| {
        InstallerError::PreconditionFailed(format!("安装记录 {install_id} 缺少 CLI 二进制路径"))
    })?;

    let (bin_lock, path_lock) = lock_cli_resources(
        shared,
        &record.install_root,
        flavor_id,
        tx_id,
        "cli-uninstall",
    )?;
    if get_managed_install(shared, install_id)?.as_ref() != Some(&record) {
        return Err(InstallerError::PreconditionFailed(
            "CLI 安装记录已变化，请重新预览。".into(),
        ));
    }
    require_no_pending_cli_install(bin_lock.install_state_dir())?;
    reconcile_cli_wal_under_lock(&bin_lock, audit_sink)?;

    // P1-7: Verify on-disk binary still matches our installed SHA-256 before deleting!
    if bin_path.try_exists()? {
        let on_disk_sha = file_sha256_hex(&bin_path)?;
        if !on_disk_sha.eq_ignore_ascii_case(&record.artifact_sha256) {
            return Err(InstallerError::PreconditionFailed(format!(
                "检测到受管 CLI 文件 {} 已被用户或外部程序替换，已保留该文件并中止卸载。",
                bin_path.display()
            )));
        }
        let writes = [StagedFileWrite {
            role: "cli_binary".into(),
            target_path: bin_path,
            payload: None,
        }];
        let note = format!("卸载受管 CLI {}（版本 {}）", record.app_id, record.version);
        tx_engine::TxRequest::new(tx_id, &record.app_id, "cli-uninstall", flavor_id, &writes)
            .note(&note)
            .execute(&bin_lock, audit_sink)?;
    }

    // Reconcile shared PATH BEFORE removing the install record so a crash in PATH cleanup
    // remains retryable!
    let remaining: Vec<ManagedInstallRecord> = list_managed_installs(shared)?
        .into_iter()
        .filter(|r| r.install_id != install_id)
        .collect();
    let removed_entries = reconcile_path_entries_after_removal(
        &path_lock,
        &record.owned_path_entries,
        &remaining,
        path_store,
        tx_id,
    )?;
    let _ = remove_managed_install(shared, install_id)?;
    Ok(removed_entries)
}
