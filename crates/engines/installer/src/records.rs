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
    let path = registry_path(shared);
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let raw = fs::read(&path)?;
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
    create_synced_directories(shared.base_dir())?;
    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(registry_lock_path(shared))?;
    lock_file.lock()?;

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
    create_synced_directories(shared.base_dir())?;
    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(registry_lock_path(shared))?;
    lock_file.lock()?;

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

/// Atomically remove a managed installation record and return the remaining records.
pub fn remove_managed_install(
    shared: &SharedStateRoot,
    install_id: &str,
) -> Result<Vec<ManagedInstallRecord>> {
    create_synced_directories(shared.base_dir())?;
    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(registry_lock_path(shared))?;
    lock_file.lock()?;

    let path = registry_path(shared);
    let mut reg = if path.is_file() {
        serde_json::from_slice::<ManagedRegistryFile>(&fs::read(&path)?)?
    } else {
        ManagedRegistryFile::default()
    };
    reg.schema_version = 1;
    reg.records.retain(|r| r.install_id != install_id);
    write_atomic_json(&path, &reg, "managed-installs")?;
    let remaining = reg.records;
    drop(lock_file);
    Ok(remaining)
}
