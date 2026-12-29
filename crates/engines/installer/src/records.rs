//! Persistent managed installation registry (`managed-installs.json`).
//!
//! Tracks exact ownership of desktop directories, CLI binaries, created shortcuts,
//! and user PATH entries written by CCA so externally discovered apps are NEVER
//! treated as uninstallable without explicit managed ownership.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tx_engine::{create_synced_directories, write_atomic_json, SharedStateRoot};

use crate::manifest::{CatalogAppKind, InstallerKind, ManifestProvenance};
use crate::{InstallerError, Result};

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OwnedPathEntry {
    pub dir: PathBuf,
    /// `true` only when CCA itself added this entry to user PATH (so CCA may remove it
    /// once no managed installation references it anymore).
    pub added_by_cca: bool,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ManagedInstallRecord {
    pub install_id: String,
    pub app_id: String,
    pub kind: CatalogAppKind,
    pub scope: String,
    pub install_method: InstallerKind,
    pub version: String,
    pub artifact_sha256: String,
    pub install_root: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub binary_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub system_product_id: Option<String>,
    #[serde(default)]
    pub owned_shortcuts: Vec<PathBuf>,
    #[serde(default)]
    pub owned_path_entries: Vec<OwnedPathEntry>,
    pub provenance: ManifestProvenance,
    pub installed_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManagedRegistryFile {
    schema_version: u32,
    records: Vec<ManagedInstallRecord>,
}

fn registry_path(shared: &SharedStateRoot) -> PathBuf {
    shared.base_dir().join("managed-installs.json")
}

fn registry_lock_path(shared: &SharedStateRoot) -> PathBuf {
    shared.base_dir().join("managed-installs.lock")
}

pub fn normalize_path_key(path: &Path) -> String {
    let raw = tx_engine::checked_path(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .replace('\\', "/");
    #[cfg(windows)]
    {
        raw.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        raw
    }
}

/// Read-only list of managed installation records (ZERO disk writes when file does not exist).
pub fn list_managed_installs(shared: &SharedStateRoot) -> Result<Vec<ManagedInstallRecord>> {
    let path = tx_engine::checked_path(&registry_path(shared))?;
    let mut file = match fs_guard::open_read(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut raw = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut raw)?;
    let reg: ManagedRegistryFile = serde_json::from_slice(&raw)?;
    Ok(reg.records)
}

pub fn get_managed_install(
    shared: &SharedStateRoot,
    install_id: &str,
) -> Result<Option<ManagedInstallRecord>> {
    Ok(list_managed_installs(shared)?
        .into_iter()
        .find(|r| r.install_id == install_id))
}

fn verify_binding_matches_existing(
    existing: &ManagedInstallRecord,
    app_id: &str,
    kind: CatalogAppKind,
    install_method: InstallerKind,
    install_root: &Path,
    binary_path: Option<&Path>,
    system_product_id: Option<&str>,
) -> Result<()> {
    let same_target = existing.app_id == app_id
        && existing.kind == kind
        && existing.install_method == install_method
        && normalize_path_key(&existing.install_root) == normalize_path_key(install_root)
        && existing.binary_path.as_deref().map(normalize_path_key)
            == binary_path.map(normalize_path_key)
        && existing.system_product_id.as_deref() == system_product_id;
    if !same_target {
        let existing_target = existing
            .binary_path
            .as_deref()
            .unwrap_or(&existing.install_root);
        let requested_target = binary_path.unwrap_or(install_root);
        return Err(InstallerError::InstallIdConflict(format!(
            "安装标识 {} 已绑定到其他安装目录或受管目标（{} / {}），拒绝在 {} 复用同一标识；已保留原有登记与恢复记录待人工核查。",
            existing.install_id,
            existing.app_id,
            existing_target.display(),
            requested_target.display()
        )));
    }
    Ok(())
}

/// The publication marker is the authority on whether a reservation is live.
/// The index is written *before* the marker while managed-installs.lock is held.
/// A crash before marker publication, or a rollback removing it, frees the ID.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reservation {
    install_id: String,
    root_id: String,
    tx_id: String,
}

fn reservation_path(shared: &SharedStateRoot, id: &str) -> Result<PathBuf> {
    tx_engine::validate_id(id)?;
    let hash = tx_engine::sha256_hex(id.as_bytes());
    Ok(tx_engine::checked_path(
        &shared.base_dir().join(format!("publish-{hash}.json")),
    )?)
}

/// Called under the registry lock. Only a missing publication marker proves
/// that an existing, validated index is free to retire on unregistration.
fn check_reservation(
    shared: &SharedStateRoot,
    id: &str,
    requested: Option<(&str, &Path)>,
) -> Result<Option<(PathBuf, String)>> {
    let index = reservation_path(shared, id)?;
    if !index.try_exists()? {
        return Ok(None);
    }
    let held: Reservation = serde_json::from_slice(&fs::read(&index)?)?;
    if held.install_id != id || !tx_engine::is_sha256_hex(&held.root_id) {
        return Err(InstallerError::ManualReviewRequired(
            "安装预约记录无效。".into(),
        ));
    }
    let marker = tx_engine::checked_path(
        &shared
            .base_dir()
            .join(&held.root_id)
            .join("dir-publish.json"),
    )?;
    if !marker.try_exists()? {
        return Ok(Some((index, held.root_id)));
    }
    let journal = crate::portable_publish::DirPublishJournal::decode(&fs::read(marker)?)?;
    if journal.install_id != id {
        // A later publish under the same physical lock superseded this marker.
        return Ok(None);
    }
    if journal.tx_id != held.tx_id
        || tx_engine::canonical_install_root_id(Path::new(&journal.dest_root))?.1 != held.root_id
    {
        return Err(InstallerError::ManualReviewRequired(
            "安装预约与恢复日志不匹配。".into(),
        ));
    }
    if let Some((app, root)) = requested {
        if app == journal.app_id && tx_engine::canonical_install_root_id(root)?.1 == held.root_id {
            return Ok(None);
        }
    }
    Err(InstallerError::InstallIdConflict(format!(
        "安装标识 {id} 已由事务 {} 预约。",
        held.tx_id
    )))
}

pub(crate) fn reserve_publication(
    lock: &tx_engine::TargetLockGuard,
    journal: &crate::portable_publish::DirPublishJournal,
) -> Result<()> {
    let parent = lock
        .install_state_dir()
        .parent()
        .ok_or_else(|| InstallerError::UnsafePath("无效的安装状态目录。".into()))?;
    let shared = SharedStateRoot::with_base_dir(parent.to_owned());
    let file = registry_lock(&shared)?;
    check_reservation(&shared, &journal.install_id, None)?;
    if let Some(existing) = get_managed_install(&shared, &journal.install_id)? {
        verify_binding_matches_existing(
            &existing,
            &journal.app_id,
            CatalogAppKind::Desktop,
            InstallerKind::PortableZip,
            lock.install_root(),
            None,
            None,
        )?;
    }
    let binding = Reservation {
        install_id: journal.install_id.clone(),
        root_id: lock.root_id().into(),
        tx_id: journal.tx_id.clone(),
    };
    write_atomic_json(
        &reservation_path(&shared, &journal.install_id)?,
        &binding,
        &journal.tx_id,
    )?;
    write_atomic_json(
        &lock.install_state_dir().join("dir-publish.json"),
        journal,
        &format!("pub-{}", journal.tx_id),
    )?;
    drop(file);
    Ok(())
}

fn registry_lock(shared: &SharedStateRoot) -> Result<fs::File> {
    let dir = tx_engine::checked_path(shared.base_dir())?;
    create_synced_directories(&dir)?;
    let path = tx_engine::checked_path(&registry_lock_path(shared))?;
    tx_engine::checked_path(&registry_path(shared))?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    tx_engine::lock_file(&file)?;
    Ok(file)
}

/// Verify under the exclusive registry lock (`managed-installs.lock`) that `install_id`
/// is NOT already bound to a different app, install kind/method, physical root, CLI binary,
/// or native system product.
#[allow(clippy::too_many_arguments)]
pub fn verify_managed_install_binding(
    shared: &SharedStateRoot,
    install_id: &str,
    app_id: &str,
    kind: CatalogAppKind,
    install_method: InstallerKind,
    install_root: &Path,
    binary_path: Option<&Path>,
    system_product_id: Option<&str>,
) -> Result<()> {
    let lock_file = registry_lock(shared)?;
    check_reservation(shared, install_id, Some((app_id, install_root)))?;

    let path = registry_path(shared);
    if path.is_file() {
        let reg = serde_json::from_slice::<ManagedRegistryFile>(&fs::read(&path)?)?;
        if let Some(existing) = reg.records.iter().find(|r| r.install_id == install_id) {
            verify_binding_matches_existing(
                existing,
                app_id,
                kind,
                install_method,
                install_root,
                binary_path,
                system_product_id,
            )?;
        }
    }
    drop(lock_file);
    Ok(())
}

/// Atomically upsert a managed installation record under a dedicated registry file lock.
///
/// Enforces strict `install_id` binding invariants inside `managed-installs.lock`:
/// an existing `install_id` can NEVER be rebound to a different app, install kind/method,
/// physical `install_root`, CLI `binary_path`, or native `system_product_id`.
/// Preserves the existing record's `installed_at` timestamp when updating in place.
pub fn upsert_managed_install(
    shared: &SharedStateRoot,
    mut record: ManagedInstallRecord,
) -> Result<()> {
    let lock_file = registry_lock(shared)?;
    check_reservation(
        shared,
        &record.install_id,
        Some((&record.app_id, &record.install_root)),
    )?;

    let path = registry_path(shared);
    let mut reg = if path.is_file() {
        serde_json::from_slice::<ManagedRegistryFile>(&fs::read(&path)?)?
    } else {
        ManagedRegistryFile::default()
    };

    if let Some(existing) = reg
        .records
        .iter()
        .find(|r| r.install_id == record.install_id)
    {
        verify_binding_matches_existing(
            existing,
            &record.app_id,
            record.kind,
            record.install_method,
            &record.install_root,
            record.binary_path.as_deref(),
            record.system_product_id.as_deref(),
        )?;
        if !existing.installed_at.is_empty() {
            record.installed_at = existing.installed_at.clone();
        }
    }

    reg.schema_version = 1;
    reg.records.retain(|r| r.install_id != record.install_id);
    reg.records.push(record);
    write_atomic_json(&path, &reg, "managed-installs")?;
    drop(lock_file);
    Ok(())
}

fn retire_index(path: &Path) -> Result<()> {
    tx_engine::retry_transient_fs(|| fs::remove_file(path))?;
    tx_engine::sync_parent(path)?;
    Ok(())
}

/// Deep cleanup has no uninstall journal. Retire only a settled reservation
/// for this locked copy while its body and registration still permit a retry.
pub fn prepare_portable_removal(
    lock: &tx_engine::TargetLockGuard,
    app: &str,
) -> Result<Option<ManagedInstallRecord>> {
    let base = lock
        .install_state_dir()
        .parent()
        .ok_or_else(|| InstallerError::UnsafePath("无法核对安装状态目录。".into()))?;
    let shared = SharedStateRoot::with_base_dir(base.to_owned());
    let _registry = registry_lock(&shared)?;
    let key = normalize_path_key(lock.install_root());
    let mut matching = list_managed_installs(&shared)?
        .into_iter()
        .filter(|record| normalize_path_key(&record.install_root) == key);
    let Some(record) = matching.next() else {
        return Ok(None);
    };
    let changed = || {
        InstallerError::ManualReviewRequired(
            "便携副本的安装登记或预约与当前目录不符，请重新核对。".into(),
        )
    };
    if matching.next().is_some()
        || !record.app_id.eq_ignore_ascii_case(app)
        || record.kind != CatalogAppKind::Desktop
        || record.install_method != InstallerKind::PortableZip
    {
        return Err(changed());
    }
    if let Some((index, root)) = check_reservation(&shared, &record.install_id, None)? {
        if root != lock.root_id() {
            return Err(changed());
        }
        retire_index(&index)?;
    }
    Ok(Some(record))
}

/// Unregister only the generation observed before removing the portable body.
pub fn finish_portable_removal(
    shared: &SharedStateRoot,
    record: &ManagedInstallRecord,
) -> Result<()> {
    remove_registration(shared, &record.install_id, Some(record)).map(|_| ())
}

/// Atomically remove a managed installation record and return the remaining records.
pub fn remove_managed_install(
    shared: &SharedStateRoot,
    install_id: &str,
) -> Result<Vec<ManagedInstallRecord>> {
    remove_registration(shared, install_id, None)
}

fn remove_registration(
    shared: &SharedStateRoot,
    install_id: &str,
    expected: Option<&ManagedInstallRecord>,
) -> Result<Vec<ManagedInstallRecord>> {
    let lock_file = registry_lock(shared)?;
    let settled = check_reservation(shared, install_id, None)?;

    let path = registry_path(shared);
    let mut reg = if path.is_file() {
        serde_json::from_slice::<ManagedRegistryFile>(&fs::read(&path)?)?
    } else {
        ManagedRegistryFile::default()
    };
    if let Some(expected) = expected {
        if settled.is_some()
            || reg.records.iter().find(|r| r.install_id == install_id) != Some(expected)
        {
            return Err(InstallerError::ManualReviewRequired(
                "卸载过程中安装登记或预约已变化，已保留新记录。".into(),
            ));
        }
    }
    reg.schema_version = 1;
    reg.records.retain(|r| r.install_id != install_id);
    // Retire the stale index before unregistering. An interrupted registry
    // replacement still leaves the managed record available for replay.
    if let Some((index, _)) = settled {
        retire_index(&index)?;
    }
    write_atomic_json(&path, &reg, "managed-installs")?;
    let remaining = reg.records;
    drop(lock_file);
    Ok(remaining)
}

#[cfg(any(unix, windows))]
#[test]
fn managed_registration_reads_reject_a_redirected_state_root_without_writing() {
    let temp = std::env::temp_dir();
    #[cfg(unix)]
    let temp = temp.canonicalize().unwrap();
    let base = temp.join(tx_engine::next_tx_id("registry-read"));
    let root = base.join("state");
    let shared = SharedStateRoot::with_base_dir(root.clone());
    assert!(list_managed_installs(&shared).unwrap().is_empty());
    assert!(!base.exists());
    let outside = base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let content = br#"{"schemaVersion":1,"records":[]}"#;
    let registry = outside.join("managed-installs.json");
    fs::write(&registry, content).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &root).unwrap();
    #[cfg(windows)]
    assert!(std::process::Command::new("cmd")
        .args(["/D", "/C", "mklink", "/J"])
        .arg(&root)
        .arg(&outside)
        .output()
        .unwrap()
        .status
        .success());
    let listed = list_managed_installs(&shared);
    assert_eq!(fs::read(&registry).unwrap(), content);
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
    fs::remove_dir_all(base).unwrap();
    assert!(matches!(
        listed,
        Err(InstallerError::Tx(tx_engine::TxError::UnsafePath(_)))
    ));
}

#[test]
fn interrupted_publication_reserves_install_id_until_the_journal_is_settled() {
    use crate::portable_publish::{
        begin_directory_staging, DirPublishJournal, DirPublishPhase, PublishKind,
    };
    let base = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(tx_engine::next_tx_id("reservation-test"));
    fs::create_dir(&base).unwrap();
    let shared = SharedStateRoot::with_base_dir(base.join("state"));
    let root = base.join("dest");
    let lock = shared
        .try_acquire_lock(&root, "first", "publish", "portable")
        .unwrap();
    let journal = DirPublishJournal {
        schema_version: 2,
        publish_kind: Some(PublishKind::PortableZipInstall),
        tx_id: "publish".into(),
        install_id: "first-copy".into(),
        app_id: "codex".into(),
        version: "1.2".into(),
        artifact_sha256: "a".repeat(64),
        provenance: ManifestProvenance::TrustedPinnedDigest {
            source_label: "fixture".into(),
            manifest_sha256: "b".repeat(64),
        },
        phase: DirPublishPhase::Staging,
        dest_root: root.display().to_string(),
        staging_dir: tx_engine::tx_scoped_sibling_path(&root, "publish", "new")
            .display()
            .to_string(),
        old_backup_dir: tx_engine::tx_scoped_sibling_path(&root, "publish", "old")
            .display()
            .to_string(),
        had_previous_install: false,
        expected_new_fingerprint: None,
        previous_old_fingerprint: None,
        record_persisted: false,
        audit_committed: false,
        preserved_user_files_dir: None,
        verified_store_credential: None,
    };
    begin_directory_staging(&lock, &journal).unwrap();
    let marker = lock.install_state_dir().join("dir-publish.json");
    let mut old: serde_json::Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    old["version"] = old
        .as_object_mut()
        .unwrap()
        .remove("clientVersion")
        .unwrap();
    let bytes = serde_json::to_vec(&old).unwrap();
    fs::write(&marker, &bytes).unwrap();
    drop(lock);
    let verify = |dest: &Path| {
        verify_managed_install_binding(
            &shared,
            "first-copy",
            "codex",
            CatalogAppKind::Desktop,
            InstallerKind::PortableZip,
            dest,
            None,
            None,
        )
    };
    assert!(matches!(
        verify(&base.join("other")),
        Err(InstallerError::InstallIdConflict(_))
    ));
    verify(&root).unwrap();
    assert_eq!(fs::read(&marker).unwrap(), bytes);
    fs::remove_file(marker).unwrap();
    verify(&base.join("other")).unwrap();
    fs::remove_dir_all(base).unwrap();
}
