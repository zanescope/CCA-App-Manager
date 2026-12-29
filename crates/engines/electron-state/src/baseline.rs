//! 7-state installation baseline classification and version-bound `BackupSet` management.
//!
//! Strictly distinguishes:
//! - `VerifiedOfficialBaseline` (OS official code signature verified)
//! - `RecordedLocalInitialBaseline` (self-consistent local initial state, unsigned/unverified)
//! - `PatchedByCca` (matches active BackupSet's `last_patched_files`)
//! - `VerifiedUpstreamUpgrade` (new version + internal integrity + OS official signature PASSED)
//! - `UnverifiedVersionChange` (new version + internal integrity, but OS signature failed/unverified;
//!   NEVER enters `VerifiedUpstreamUpgrade` and retains old BackupSet untouched)
//! - `UpgradeIncomplete` (missing unpacked sidecar or mismatched ASAR/EXE embedded hash)
//! - `UnknownModified` (tampered, third-party modified, or corrupted state)
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::{InstallStateError, Result};
use asar_core::integrity::{
    compute_macos_integrity_dictionary_digest, read_embedded_asar_hash_file,
    read_framework_digests_file,
};
use asar_core::parser::{compute_unpacked_tree_digest, file_sha256_hex, sha256_hex};
use tx_engine::{write_atomic_json, TargetLockGuard};

#[cfg(target_os = "macos")]
mod macos_seal;
const CODE_RESOURCES: &str = "Contents/_CodeSignature/CodeResources";

const LOCALIZATION_MARKERS: &[&str] = &[
    "CCA_I18N_BEGIN",
    "CCA_APP_MANAGER_PATCH",
    "CCA_AG_PORTAL_BEGIN",
    "CCA_CLAUDE_PORTAL_BEGIN",
    "CCA_CODEX_PORTAL_BEGIN",
];

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum BaselineProvenance {
    /// Verified against platform official code signature (Authenticode / macOS codesign).
    VerifiedOfficialBaseline,
    /// Recorded local initial state without official signature verification.
    RecordedLocalInitialBaseline,
}

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum InstallBaselineState {
    VerifiedOfficialBaseline,
    RecordedLocalInitialBaseline,
    PatchedByCca,
    VerifiedUpstreamUpgrade,
    UnverifiedVersionChange,
    UpgradeIncomplete,
    UnknownModified,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CodeSignatureStatus {
    VerifiedOfficial {
        publisher: String,
    },
    UnsignedOrUnverified,
    VerificationFailed {
        reason: String,
    },
    /// No decision was obtained. This transient observation cannot be
    /// serialized into a v1 BackupSet or establish a new baseline.
    #[serde(skip)]
    VerificationUnavailable {
        reason: String,
    },
}

impl CodeSignatureStatus {
    /// Propagate an interrupted check. Only `VerifiedOfficial` establishes
    /// publisher trust; callers must still evaluate the completed result.
    pub fn require_completed(&self) -> Result<()> {
        match self {
            Self::VerificationUnavailable { reason } => {
                Err(InstallStateError::SignatureUnavailable(reason.clone()))
            }
            _ => Ok(()),
        }
    }
}

/// Injectable platform official code-signature verifier (enables deterministic testing of
/// verified official upgrades vs failed-signature version changes).
pub trait SignatureVerifier {
    /// A pinned platform may require a host executable even for a pure ASAR transaction.
    fn requires_executable(&self) -> bool {
        false
    }

    fn verify_installation(
        &self,
        install_root: &Path,
        exe_path: Option<&Path>,
    ) -> CodeSignatureStatus;

    /// Verify package-level Windows Store / MSIX provenance authorizing `AppxBlockMap.xml`
    /// under `package_root`. MUST bind `package_root` to an OS-registered healthy Store package
    /// root and package-level Store signature (`AppxSignature.p7x` + `CodeIntegrity.cat`) —
    /// NEVER satisfied merely by a signed EXE sitting next to arbitrary XML files!
    fn verify_store_package_provenance(
        &self,
        _package_root: &Path,
        _expected_package_name: &str,
    ) -> CodeSignatureStatus {
        CodeSignatureStatus::UnsignedOrUnverified
    }

    /// Verify a standalone extracted MSIX package directory (`AppxManifest.xml` +
    /// `AppxBlockMap.xml` + `AppxSignature.p7x`) WITHOUT requiring OS registration under
    /// `WindowsApps`. MUST cryptographically verify:
    /// 1. `AppxSignature.p7x` passes platform Authenticode (`Status == Valid`) signed by the
    ///    pinned official Store/developer publisher anchor;
    /// 2. `AppxSignature.p7x` binds `AppxBlockMap.xml`'s exact SHA-256 via `AXBM` inside its
    ///    authenticated `SPC_INDIRECT_DATA_CONTENT` `APPX` digest table;
    /// 3. `AppxManifest.xml` matches `AppxBlockMap.xml` 64 KiB block hashes and confirms
    ///    `<Identity Name="<expected_package_name>">`.
    fn verify_extracted_msix_provenance(
        &self,
        _package_root: &Path,
        _expected_package_name: &str,
    ) -> CodeSignatureStatus {
        CodeSignatureStatus::UnsignedOrUnverified
    }

    /// Discover OS-registered Windows Store / MSIX `InstallLocation` roots for
    /// `expected_package_name` (e.g. via `Get-AppxPackage`) without needing directory-listing
    /// permission on the protected `WindowsApps` parent folder.
    fn discover_store_package_roots(&self, _expected_package_name: &str) -> Vec<PathBuf> {
        Vec::new()
    }

    /// Verify that a post-pack re-signed / dual-signed Windows PE binary inside
    /// `app.asar.unpacked/` carries a valid OS-trusted Authenticode signature (e.g. third-party
    /// Microsoft binaries dual-signed by the app vendor via `signtool /as` after `app.asar`
    /// packing). Conservative default returns `false` (fail-closed).
    fn verify_unpacked_pe_authenticode(&self, _pe_path: &Path) -> bool {
        false
    }
}

/// Conservative default verifier when platform Authenticode/codesign verification is not yet wired.
/// Always reports `UnsignedOrUnverified` so the tool NEVER falsely claims official provenance.
pub struct ConservativeDefaultSignatureVerifier;

impl SignatureVerifier for ConservativeDefaultSignatureVerifier {
    fn verify_installation(
        &self,
        _install_root: &Path,
        _exe_path: Option<&Path>,
    ) -> CodeSignatureStatus {
        CodeSignatureStatus::UnsignedOrUnverified
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupFileEntry {
    /// Logical key (e.g. `app.asar`, `ion-dist.asar`, `exe`).
    pub role: String,
    /// Relative path inside the installation root (POSIX slashes).
    pub relative_path: String,
    pub original_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_header_sha256: Option<String>,
    /// Stored filename under `<backups>/<backup_id>/files/`.
    pub stored_filename: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupSetManifest {
    pub schema_version: u32,
    pub backup_id: String,
    pub root_id: String,
    pub app: String,
    pub app_version: String,
    pub baseline_provenance: BaselineProvenance,
    pub signature_status: CodeSignatureStatus,
    pub created_at: String,
    pub archived: bool,
    pub unpacked_tree_digest: Option<String>,
    pub files: Vec<BackupFileEntry>,
    /// Map of logical role (`app.asar`, `exe`, ...) -> expected SHA-256 after our latest successful patch.
    pub last_patched_files: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActiveBackupPointer {
    pub active_backup_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_backup_id: Option<String>,
    pub updated_at: String,
}

/// Persisted strictly inside `<shared_state>/<root_id>/store-provenance.json` (OUTSIDE the
/// installation directory) when a verified official Microsoft Store MSIX package is cloned into
/// a writable portable copy. Binds the clone's `AppxBlockMap.xml` to its exact recorded SHA-256
/// so unverified ZIPs or tampered directories can NEVER forge Store `AppxBlockMap.xml` bypasses.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StoreProvenanceRecord {
    pub schema_version: u32,
    pub root_id: String,
    pub app: String,
    pub source_root: String,
    pub blockmap_sha256: String,
    pub verified_publisher: String,
    pub recorded_at: String,
}

pub fn store_provenance_path_for_state_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("store-provenance.json")
}

pub fn write_store_provenance(
    lock: &TargetLockGuard,
    record: &StoreProvenanceRecord,
) -> Result<()> {
    let path = store_provenance_path_for_state_dir(lock.install_state_dir());
    write_atomic_json(&path, record, &format!("store-prov-{}", lock.root_id()))?;
    Ok(())
}

pub fn clear_store_provenance_in_state_dir(state_dir: &Path) -> Result<()> {
    let path = store_provenance_path_for_state_dir(state_dir);
    if path.try_exists()? {
        tx_engine::retry_transient_fs(|| fs::remove_file(&path))?;
    }
    Ok(())
}

fn appx_manifest_confirms_identity(manifest_xml: &str, expected_name: &str) -> bool {
    asar_core::appx_identity_attribute(manifest_xml, "Name")
        .is_some_and(|value| value.eq_ignore_ascii_case(expected_name))
}

/// Load an authenticated Store `AppxBlockMap.xml` ONLY when:
/// 1. `<shared_state>/<root_id>/store-provenance.json` records a verified Store clone AND the
///    non-symlink `AppxBlockMap.xml` inside `install_root` matches `blockmap_sha256` byte-for-byte
///    (failing closed with `Err` if tampered or removed), OR
/// 2. Direct read-only inspection of an official Windows Store MSIX root that passes package-level
///    Store provenance verification (`sig_verifier.verify_store_package_provenance(...)` ->
///    `VerifiedOfficial`, binding `install_root` to the OS-registered Store package root and
///    Marketplace-signed package catalog — NEVER trusting an arbitrary directory just because it
///    contains a signed EXE!) AND non-symlink `AppxManifest.xml` confirms `OpenAI.Codex`.
///
/// Ordinary ZIP installations and unverified directories ALWAYS get `Ok(None)`.
pub fn load_verified_store_blockmap_for_backups_dir(
    install_root: &Path,
    backups_dir: &Path,
    sig_verifier: &dyn SignatureVerifier,
) -> Result<Option<(PathBuf, String)>> {
    let canonical_root = fs::canonicalize(install_root)?;
    let (_, expected_root_id) = tx_engine::canonical_install_root_id(install_root)?;

    // 1. Persisted Store clone provenance under `<shared_state>/<root_id>/store-provenance.json`.
    if let Some(state_dir) = backups_dir.parent() {
        let prov_path = store_provenance_path_for_state_dir(state_dir);
        if prov_path.try_exists()? {
            reject_linked_members(state_dir, &prov_path)?;
            let raw = fs::read(&prov_path)?;
            let prov: StoreProvenanceRecord = serde_json::from_slice(&raw).map_err(|e| {
                InstallStateError::ValidationFailed(format!(
                    "商店副本来源记录 store-provenance.json 已损坏：{e}"
                ))
            })?;
            if prov.schema_version != 1 || prov.root_id != expected_root_id {
                return Err(InstallStateError::ValidationFailed(
                    "商店副本来源记录与当前安装目录标识不匹配，已拒绝使用 AppxBlockMap.xml。"
                        .into(),
                ));
            }
            let bm_path = install_root.join("AppxBlockMap.xml");
            reject_linked_members(install_root, &bm_path)?;
            if !bm_path.is_file() {
                return Err(InstallStateError::ValidationFailed(
                    "商店便携副本缺少与来源记录绑定的 AppxBlockMap.xml，已拒绝继续操作。".into(),
                ));
            }
            let bm_bytes = fs::read(&bm_path)?;
            let actual_sha = sha256_hex(&bm_bytes);
            if !actual_sha.eq_ignore_ascii_case(&prov.blockmap_sha256) {
                return Err(InstallStateError::ValidationFailed(format!(
                    "商店便携副本 AppxBlockMap.xml 摘要与克隆记录不一致（期望 {}，实际 {}），已拒绝使用替代校验。",
                    prov.blockmap_sha256, actual_sha
                )));
            }
            let bm_xml = String::from_utf8(bm_bytes).map_err(|_| {
                InstallStateError::ValidationFailed("AppxBlockMap.xml 不是有效的 UTF-8。".into())
            })?;
            return Ok(Some((canonical_root, bm_xml)));
        }
    }

    // 2. Direct read-only inspection of a package-level verified official Windows Store MSIX root.
    let manifest_path = install_root.join("AppxManifest.xml");
    let bm_path = install_root.join("AppxBlockMap.xml");
    if manifest_path.is_file() && bm_path.is_file() {
        reject_linked_members(install_root, &manifest_path)?;
        reject_linked_members(install_root, &bm_path)?;
        let manifest_xml = fs::read_to_string(&manifest_path)?;
        for product in ["OpenAI.Codex", "Claude"] {
            if appx_manifest_confirms_identity(&manifest_xml, product) {
                let status = sig_verifier.verify_store_package_provenance(install_root, product);
                status.require_completed()?;
                if matches!(status, CodeSignatureStatus::VerifiedOfficial { .. }) {
                    let bm_xml = fs::read_to_string(&bm_path)?;
                    return Ok(Some((canonical_root, bm_xml)));
                }
            }
        }
    }

    Ok(None)
}

/// Only for reporting an interrupted Store check after independent integrity
/// validation has failed. A larger PE can need a signed block map. This
/// observation never authorizes any exception to the sidecar verifier.
pub fn needs_store_blockmap(primary_asar: &Path, verifier: &dyn SignatureVerifier) -> bool {
    if !has_store_signed_candidate(primary_asar) {
        return false;
    }
    asar_core::open_header(primary_asar).is_ok_and(|archive| {
        matches!(
            archive.verify_unpacked_sidecar_with_verifiers(
                primary_asar,
                None,
                Some(&|p| verifier.verify_unpacked_pe_authenticode(p))
            ),
            Err(asar_core::AsarError::UnpackedSidecarMissing(_))
        )
    })
}

fn has_store_signed_candidate(primary_asar: &Path) -> bool {
    use std::io::Read;
    let Ok(archive) = asar_core::open_header(primary_asar) else {
        return false;
    };
    let root = asar_core::unpacked_sidecar_dir(primary_asar);
    let mut candidate = false;
    for entry in archive
        .entries()
        .iter()
        .filter(|e| e.unpacked && !e.is_symlink)
    {
        let Ok(path) = tx_engine::checked_path(&root.join(&entry.relative_path)) else {
            return false;
        };
        let Ok(metadata) = fs::metadata(&path) else {
            return false;
        };
        if !metadata.is_file() || metadata.len() < entry.size as u64 {
            return false;
        }
        if metadata.len() > entry.size as u64 {
            let mut magic = [0; 2];
            if fs::File::open(path)
                .and_then(|mut file| file.read_exact(&mut magic))
                .is_err()
                || magic != *b"MZ"
            {
                return false;
            }
            candidate = true;
        }
    }
    candidate
}

/// Target files that define an Electron installation's build identity.
#[derive(Debug, Clone)]
pub struct InstallTargetFiles {
    pub app: String,
    pub install_root: PathBuf,
    pub primary_asar: PathBuf,
    pub secondary_asar: Option<PathBuf>,
    pub exe_path: Option<PathBuf>,
    /// Optional explicit version override (if ASAR has no root `package.json`).
    pub explicit_app_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BaselineClassification {
    pub state: InstallBaselineState,
    pub app_version: String,
    pub signature_status: CodeSignatureStatus,
    pub unpacked_tree_digest: Option<String>,
    pub current_file_hashes: BTreeMap<String, String>,
    pub current_header_hashes: BTreeMap<String, String>,
    pub active_backup: Option<BackupSetManifest>,
    pub detail: String,
}

fn relative_posix(root: &Path, path: &Path) -> Result<String> {
    let canonical = fs::canonicalize(path)?;
    let relative = canonical
        .strip_prefix(fs::canonicalize(root)?)
        .map_err(|_| InstallStateError::UnsafePath(path.display().to_string()))?;
    Ok(relative
        .to_str()
        .ok_or_else(|| InstallStateError::UnsafePath(path.display().to_string()))?
        .replace('\\', "/"))
}

pub(crate) fn reject_linked_members(base: &Path, path: &Path) -> Result<()> {
    if !path.starts_with(base) {
        return Err(InstallStateError::UnsafePath(path.display().to_string()));
    }
    for current in path.ancestors().take_while(|p| p.starts_with(base)) {
        match fs::symlink_metadata(current) {
            Ok(meta) if fs_guard::is_redirect(current, &meta)? => {
                return Err(InstallStateError::UnsafePath(current.display().to_string()))
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

fn active_pointer_path(backups_dir: &Path) -> PathBuf {
    backups_dir.join("active.json")
}

pub(crate) fn backup_manifest_path(backups_dir: &Path, backup_id: &str) -> PathBuf {
    backups_dir.join(backup_id).join("backup-manifest.json")
}

// New pointers remember the actual predecessor independently of wall-clock changes.
// Finish the old archive flag if a crash occurred immediately after the pointer swap.
pub(crate) fn complete_archive_pointer(
    backups_dir: &Path,
    active: &BackupSetManifest,
) -> Result<Option<String>> {
    let ptr_path = active_pointer_path(backups_dir);
    reject_linked_members(backups_dir, &ptr_path)?;
    let ptr: ActiveBackupPointer = serde_json::from_slice(&fs::read(ptr_path)?)?;
    if ptr.active_backup_id != active.backup_id {
        return Err(InstallStateError::IncompatibleBackup(
            "active pointer changed".into(),
        ));
    }
    let Some(previous) = ptr.previous_backup_id else {
        return Ok(None);
    };
    tx_engine::validate_id(&previous)?;
    let path = backup_manifest_path(backups_dir, &previous);
    reject_linked_members(backups_dir, &path)?;
    let mut manifest: BackupSetManifest = serde_json::from_slice(&fs::read(&path)?)?;
    if manifest.schema_version != 1
        || manifest.root_id != active.root_id
        || manifest.app != active.app
        || manifest.backup_id != previous
        || previous == active.backup_id
    {
        return Err(InstallStateError::IncompatibleBackup(
            "previous archive identity mismatch".into(),
        ));
    }
    if !manifest.archived {
        manifest.archived = true;
        write_atomic_json(&path, &manifest, "archive-predecessor")?;
    }
    Ok(Some(previous))
}

pub fn backup_stored_file_path(
    backups_dir: &Path,
    backup_id: &str,
    stored_filename: &str,
) -> PathBuf {
    backups_dir
        .join(backup_id)
        .join("files")
        .join(stored_filename)
}

pub fn load_active_backup(backups_dir: &Path) -> Result<Option<BackupSetManifest>> {
    let ptr_path = active_pointer_path(backups_dir);
    reject_linked_members(backups_dir, &ptr_path)?;
    let bytes = match fs::read(&ptr_path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let ptr: ActiveBackupPointer = serde_json::from_slice(&bytes)?;
    tx_engine::validate_id(&ptr.active_backup_id)?;
    let manifest_path = backup_manifest_path(backups_dir, &ptr.active_backup_id);
    reject_linked_members(backups_dir, &manifest_path)?;
    let manifest: BackupSetManifest = serde_json::from_slice(&fs::read(&manifest_path)?)?;
    let mut roles = BTreeSet::new();
    if manifest.schema_version != 1
        || manifest.backup_id != ptr.active_backup_id
        || manifest.files.is_empty()
    {
        return Err(InstallStateError::IncompatibleBackup(
            "invalid active backup identity".into(),
        ));
    }
    for file in &manifest.files {
        if !matches!(
            file.role.as_str(),
            "primary_asar" | "secondary_asar" | "exe" | "info_plist" | "electron_framework"
        ) && !crate::bundle_signing::matches_signing_role(&file.role, &file.relative_path)
            || !roles.insert(&file.role)
            || file.stored_filename != format!("{}.bak", file.role)
        {
            return Err(InstallStateError::IncompatibleBackup(
                "invalid backup file identity".into(),
            ));
        }
        asar_core::parser::split_relative_path(&file.relative_path)?;
        let stored =
            backup_stored_file_path(backups_dir, &manifest.backup_id, &file.stored_filename);
        reject_linked_members(backups_dir, &stored)?;
        if !stored.is_file() {
            return Err(InstallStateError::MissingBackup(
                stored.display().to_string(),
            ));
        }
    }
    Ok(Some(manifest))
}

/// Controls whether macOS `.app` bundle integrity metadata (`Contents/Info.plist`'s
/// `ElectronAsarIntegrity` and optional `Electron Framework` embedded ASAR hash slot) are
/// transactionally backed up, synced, and restored alongside ASAR archives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacosBundleSyncMode {
    /// Do not touch `.app` bundle metadata; mutations that alter ASAR header hashes when
    /// `Info.plist` publishes `ElectronAsarIntegrity` are rejected.
    Disabled,
    /// Transactionally back up and sync `Contents/Info.plist` (`ElectronAsarIntegrity`) without
    /// modifying any executable or framework binary (pure-ASAR apps such as Antigravity).
    PlistOnly,
    /// Transactionally back up and sync `Contents/Info.plist` (`ElectronAsarIntegrity`) AND
    /// in-place sync `Electron Framework` embedded ASAR hash slots when present.
    PlistAndFramework,
}

#[derive(Debug, Clone)]
pub(crate) struct MacosBundleSyncTargets {
    pub bundle_root: PathBuf,
    pub contents_dir: PathBuf,
    pub info_plist: PathBuf,
    pub electron_framework: Option<PathBuf>,
}

// The signed Codex desktop client ships the same integrity slot in a renamed framework.
// Discovery and staged signing must resolve the same object. Never guess between both.
pub(crate) fn macos_framework(bundle: &Path) -> Result<Option<PathBuf>> {
    let mut selected = None;
    for name in ["Electron Framework.framework", "Codex Framework.framework"] {
        let path = bundle.join("Contents/Frameworks").join(name);
        let meta = match fs::symlink_metadata(&path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            result => result?,
        };
        reject_linked_members(bundle, &path)?;
        if !meta.is_dir() || selected.replace(path).is_some() {
            return Err(InstallStateError::ValidationFailed(
                "无法唯一确认应用框架，已停止修改。".into(),
            ));
        }
    }
    Ok(selected)
}

/// Select the physical Framework binary. A versioned framework normally contains
/// a "Current" alias and a physical version directory, which need not be named A.
/// Do not silently skip integrity checks on an unfamiliar or ambiguous layout.
pub fn macos_framework_binary(bundle: &Path) -> Result<Option<PathBuf>> {
    let Some(framework) = macos_framework(bundle)? else {
        return Ok(None);
    };
    let name = framework.file_stem().expect("known .framework name");
    let versions = framework.join("Versions");
    let unsupported = || {
        InstallStateError::ValidationFailed(
            "无法唯一确认 Electron Framework 的实际版本和二进制文件，已停止修改。".into(),
        )
    };
    let binary = if versions.try_exists()? {
        reject_linked_members(bundle, &versions)?;
        let mut selected = None;
        let mut current = None;
        for item in fs::read_dir(&versions)? {
            let item = item?;
            if item.file_name() == "Current" && item.file_type()?.is_symlink() {
                current = Some(fs::read_link(item.path())?);
                continue;
            }
            if !item.file_type()?.is_dir() || selected.replace(item.file_name()).is_some() {
                return Err(unsupported());
            }
        }
        let version = selected.ok_or_else(unsupported)?;
        if current
            .as_ref()
            .is_some_and(|link| link.as_os_str() != version)
        {
            return Err(unsupported());
        }
        versions.join(version).join(name)
    } else {
        framework.join(name)
    };
    reject_linked_members(bundle, &binary)?;
    if !binary.is_file() {
        return Err(unsupported());
    }
    Ok(Some(binary))
}

/// Discover macOS `.app` bundle integrity targets if `target.primary_asar` resides inside a
/// `.app` bundle whose `Contents/Info.plist` declares `ElectronAsarIntegrity`.
///
/// Under `MacosBundleSyncMode::PlistOnly` (pure-ASAR mode, e.g. Antigravity), any active
/// 66-byte `IntegrityDictionaryDigestSlot` in `Electron Framework` is rejected immediately
/// BEFORE any backup or file write: mutating `Info.plist` without updating the active
/// framework slot would leave the bundle's integrity digest inconsistent and unlaunchable.
pub(crate) fn discover_macos_bundle_sync_targets(
    target: &InstallTargetFiles,
    mode: MacosBundleSyncMode,
) -> Result<Option<MacosBundleSyncTargets>> {
    if mode == MacosBundleSyncMode::Disabled {
        return Ok(None);
    }
    let physical_asar = fs::canonicalize(&target.primary_asar)?;
    let Some(bundle) = physical_asar.ancestors().find(|path| {
        path.extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case("app"))
    }) else {
        return Ok(None);
    };
    if bundle != fs::canonicalize(&target.install_root)? {
        return Err(InstallStateError::IncompatibleBackup(
            "the full .app bundle must be the installation root".into(),
        ));
    }
    let bundle_root = target.install_root.clone();
    let contents = bundle_root.join("Contents");
    let info = contents.join("Info.plist");
    reject_linked_members(&bundle_root, &info)?;
    let info_bytes = fs::read(&info)?;
    let has_plist_integrity = asar_core::integrity::plist_integrity_entries(&info_bytes)?.is_some();

    // ALWAYS inspect `Electron Framework` BEFORE returning early when `Info.plist` omits
    // `ElectronAsarIntegrity`! Otherwise an `.app` whose `Info.plist` lacks the key while its
    // `Electron Framework` carries an active 66-byte `IntegrityDictionaryDigestSlot` would bypass
    // protection on both initial and idempotent runs.
    let active_framework = if let Some(fw) = macos_framework_binary(&bundle_root)? {
        read_framework_digests_file(&fw)?.map(|active_digests| (fw, active_digests.len()))
    } else {
        None
    };

    let electron_framework = match (mode, active_framework) {
        (MacosBundleSyncMode::Disabled, _) => None,
        (MacosBundleSyncMode::PlistOnly, Some((_, slot_count))) => {
            return Err(InstallStateError::ValidationFailed(format!(
                "检测到 macOS Electron Framework 启用了活动 IntegrityDictionaryDigestSlot（共 {slot_count} 处）；当前应用采用纯 ASAR 模式，不修改框架二进制，继续写入或认定已汉化将导致应用完整性摘要不一致，已拒绝操作。"
            )));
        }
        (MacosBundleSyncMode::PlistOnly, None) => None,
        (MacosBundleSyncMode::PlistAndFramework, Some((fw_path, slot_count))) => {
            if !has_plist_integrity {
                return Err(InstallStateError::ValidationFailed(format!(
                    "检测到 macOS Electron Framework 启用了活动 IntegrityDictionaryDigestSlot（共 {slot_count} 处），但 Contents/Info.plist 缺少 ElectronAsarIntegrity，应用包完整性元数据不一致，已拒绝操作。"
                )));
            }
            Some(fw_path)
        }
        (MacosBundleSyncMode::PlistAndFramework, None) => None,
    };

    if !has_plist_integrity {
        return Ok(None);
    }

    Ok(Some(MacosBundleSyncTargets {
        bundle_root,
        contents_dir: contents,
        info_plist: info,
        electron_framework,
    }))
}

/// Returns `true` when `bundle_sync` discovers macOS `.app` bundle integrity metadata
/// (`Contents/Info.plist` and optional active `Electron Framework`) that is missing from
/// `existing` — e.g. a pre-M2.3 backup created before macOS bundle metadata sync existed.
///
/// Only callers that have confirmed the current installation is an unmodified baseline
/// (`VerifiedOfficialBaseline` / `RecordedLocalInitialBaseline`) may use this to safely
/// archive the older backup and create a complete bundle-aware backup.
pub fn backup_needs_macos_bundle_metadata_upgrade(
    target: &InstallTargetFiles,
    existing: &BackupSetManifest,
    bundle_sync: MacosBundleSyncMode,
) -> Result<bool> {
    let Some(bundle) = discover_macos_bundle_sync_targets(target, bundle_sync)? else {
        return Ok(false);
    };
    let has_plist = existing.files.iter().any(|f| f.role == "info_plist");
    let has_fw = existing
        .files
        .iter()
        .any(|f| f.role == "electron_framework");
    Ok(!has_plist || (bundle.electron_framework.is_some() && !has_fw))
}

/// Strictly read-only macOS `.app` bundle integrity check used by idempotent fast paths (before
/// reporting `Committed` or clearing caches):
/// 1. Under `PlistOnly` (pure-ASAR apps like Antigravity), rejects any active 66-byte
///    `IntegrityDictionaryDigestSlot` in `Electron Framework`!
/// 2. Verifies `Contents/Info.plist` `ElectronAsarIntegrity` matches `header_hashes`.
/// 3. Under `PlistAndFramework`, verifies any active `Electron Framework` digest slots match
///    `Contents/Info.plist`.
pub fn verify_macos_bundle_sync_compatible(
    target: &InstallTargetFiles,
    header_hashes: &BTreeMap<String, String>,
    mode: MacosBundleSyncMode,
) -> Result<()> {
    let Some(bundle) = discover_macos_bundle_sync_targets(target, mode)? else {
        return Ok(());
    };
    verify_macos_bundle_headers(target, header_hashes)?;
    if let Some(ref fw) = bundle.electron_framework {
        let info_bytes = fs::read(&bundle.info_plist)?;
        let entries =
            asar_core::integrity::plist_integrity_entries(&info_bytes)?.ok_or_else(|| {
                InstallStateError::ValidationFailed(
                    "Info.plist missing ElectronAsarIntegrity".into(),
                )
            })?;
        let expected_digest = compute_macos_integrity_dictionary_digest(&entries);
        let active = read_framework_digests_file(fw)?.ok_or_else(|| {
            InstallStateError::ValidationFailed(
                "Electron Framework missing active IntegrityDictionaryDigestSlot".into(),
            )
        })?;
        if !active.iter().all(|slot| slot == &expected_digest) {
            return Err(InstallStateError::ValidationFailed(
                "Electron Framework IntegrityDictionaryDigestSlot does not match Info.plist".into(),
            ));
        }
    }
    Ok(())
}

pub(crate) fn verify_macos_bundle_headers_from_plist_bytes(
    target: &InstallTargetFiles,
    bundle_root: &Path,
    plist_bytes: &[u8],
    header_hashes: &BTreeMap<String, String>,
) -> Result<()> {
    let Some(entries) = asar_core::integrity::plist_integrity_entries(plist_bytes)? else {
        return Ok(());
    };
    let contents = bundle_root.join("Contents");
    for (role, path) in [
        ("primary_asar", Some(&target.primary_asar)),
        ("secondary_asar", target.secondary_asar.as_ref()),
    ] {
        let Some(path) = path else { continue };
        let key = relative_posix(&contents, path)?;
        let hash = header_hashes.get(role).ok_or_else(|| {
            InstallStateError::InvalidArchive(format!("missing candidate hash for {key}"))
        })?;
        if !entries
            .get(&key)
            .is_some_and(|(_, published)| published.eq_ignore_ascii_case(hash))
        {
            return Err(InstallStateError::ValidationFailed(format!(
                "Info.plist integrity does not match {key}"
            )));
        }
    }
    Ok(())
}

/// Check candidate ASAR header hashes against the bundle's published integrity metadata.
/// A caller changing those hashes must supply an installer capable of updating and signing
/// the complete bundle. Ordinary file transactions leave that metadata intact.
pub fn verify_macos_bundle_headers(
    target: &InstallTargetFiles,
    header_hashes: &BTreeMap<String, String>,
) -> Result<()> {
    let physical_asar = fs::canonicalize(&target.primary_asar)?;
    let Some(bundle) = physical_asar.ancestors().find(|path| {
        path.extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case("app"))
    }) else {
        return Ok(());
    };
    if bundle != fs::canonicalize(&target.install_root)? {
        return Err(InstallStateError::IncompatibleBackup(
            "the full .app bundle must be the installation root".into(),
        ));
    }
    let contents = bundle.join("Contents");
    let info = contents.join("Info.plist");
    reject_linked_members(bundle, &info)?;
    let info_bytes = fs::read(&info)?;
    verify_macos_bundle_headers_from_plist_bytes(target, bundle, &info_bytes, header_hashes)
}

/// Inspect the current disk state of an installation and classify it into one of the
/// 7 canonical `InstallBaselineState` values. Strictly read-only.
pub fn classify_install_baseline(
    target: &InstallTargetFiles,
    backups_dir: &Path,
    sig_verifier: &dyn SignatureVerifier,
) -> Result<BaselineClassification> {
    classify_install_baseline_with_verified_blockmap(target, backups_dir, sig_verifier, None)
}

/// Same as `classify_install_baseline`, optionally supplying a caller-verified read-only Store
/// `AppxBlockMap.xml` `(blockmap_root, xml)` fallback (e.g. when inspecting a legacy `287e3b8`
/// Store clone whose `AppxBlockMap.xml` was verified byte-for-byte against a live official Store
/// package without writing `store-provenance.json` during read-only scans).
pub fn classify_install_baseline_with_verified_blockmap(
    target: &InstallTargetFiles,
    backups_dir: &Path,
    sig_verifier: &dyn SignatureVerifier,
    fallback_verified_blockmap: Option<(&Path, &str)>,
) -> Result<BaselineClassification> {
    classify_baseline(
        target,
        backups_dir,
        sig_verifier,
        fallback_verified_blockmap,
        Inspection::Full,
    )
}

#[derive(Clone, Copy)]
enum Inspection<'a> {
    Full,
    /// Exact recovery can rely on the already authenticated backup and
    /// matching current hashes. It must never be used to authorize a patch.
    Restore,
    Scan {
        cache: &'a crate::ScanDigestCache,
        legacy_blockmap: &'a dyn Fn() -> Option<(PathBuf, String)>,
    },
}

impl Inspection<'_> {
    fn digest(self, path: &Path) -> asar_core::Result<String> {
        match self {
            Self::Full | Self::Restore => file_sha256_hex(path),
            Self::Scan { cache, .. } => cache.digest(path),
        }
    }

    fn archive(self, path: &Path) -> asar_core::Result<asar_core::ParsedAsar> {
        match self {
            Self::Full | Self::Restore => asar_core::parse_asar_file(path),
            Self::Scan { cache, .. } => cache.archive(path),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScanBackupStatus {
    /// A compatible version-bound BackupSet exists on disk for the current installation.
    pub has_backup: bool,
    /// Current on-disk files match CCA's last patched/localized hashes (`PatchedByCca`),
    /// as opposed to the clean/restored original baseline.
    pub is_patched: bool,
}

/// Read-only UI projection. Returns whether a compatible version-bound BackupSet exists
/// AND whether the current on-disk installation is actively patched (`PatchedByCca`)
/// rather than clean/restored. Signed and unsigned upstream upgrades both disable Restore.
pub fn scan_backup_status(
    target: &InstallTargetFiles,
    backups_dir: &Path,
    verifier: &dyn SignatureVerifier,
    legacy_blockmap: &dyn Fn() -> Option<(PathBuf, String)>,
    cache: &crate::ScanDigestCache,
) -> Result<ScanBackupStatus> {
    let inspection = Inspection::Scan {
        cache,
        legacy_blockmap,
    };
    let Some(snapshot) = load_active_backup(backups_dir)? else {
        return Ok(ScanBackupStatus::default());
    };
    // Only the scan warms the digest cache. Independent large archives and
    // the backup can be read while the primary archive is being verified.
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            let _ = verify_backup_files(
                backups_dir,
                &snapshot,
                Inspection::Scan {
                    cache,
                    legacy_blockmap: &|| None,
                },
            );
        });
        if let Some(path) = &target.secondary_asar {
            if let Some(exe) = &target.exe_path {
                scope.spawn(move || {
                    let _ = cache.digest(exe);
                });
            }
            scope.spawn(move || {
                if !cache.has_verified_archive(path) && cache.digest(path).is_ok() {
                    let _ = cache.archive(path);
                }
            });
        }
        classify_baseline(target, backups_dir, verifier, None, inspection)
    })?;
    if !matches!(
        result.state,
        InstallBaselineState::PatchedByCca
            | InstallBaselineState::VerifiedOfficialBaseline
            | InstallBaselineState::RecordedLocalInitialBaseline
    ) {
        return Ok(ScanBackupStatus::default());
    }
    let Some(active) = result.active_backup else {
        return Ok(ScanBackupStatus::default());
    };
    if active != snapshot {
        return Ok(ScanBackupStatus::default());
    }
    // Recheck paths and stamps after the workers finish, including writes during prefetch.
    verify_backup_files(backups_dir, &active, inspection)?;
    // A locale-only transaction leaves every signed file at its original hash.
    // Restore clears last_patched_files, including after crash recovery.
    let locale_only = target.app == "codex"
        && active.baseline_provenance == BaselineProvenance::VerifiedOfficialBaseline
        && active
            .files
            .iter()
            .any(|f| f.relative_path == CODE_RESOURCES)
        && !active.last_patched_files.is_empty()
        && active.last_patched_files == result.current_file_hashes;
    Ok(ScanBackupStatus {
        has_backup: true,
        is_patched: result.state == InstallBaselineState::PatchedByCca || locale_only,
    })
}

/// Read-only UI projection. Restore requires a match with the active backup's
/// original or last-patched contents. Signed and unsigned upstream upgrades both
/// disable Restore. Trusted Store blockmaps still require package verification.
pub fn scan_restore_availability(
    target: &InstallTargetFiles,
    backups_dir: &Path,
    verifier: &dyn SignatureVerifier,
    legacy_blockmap: &dyn Fn() -> Option<(PathBuf, String)>,
    cache: &crate::ScanDigestCache,
) -> Result<bool> {
    Ok(scan_backup_status(target, backups_dir, verifier, legacy_blockmap, cache)?.has_backup)
}

fn classify_baseline(
    target: &InstallTargetFiles,
    backups_dir: &Path,
    sig_verifier: &dyn SignatureVerifier,
    fallback_verified_blockmap: Option<(&Path, &str)>,
    inspection: Inspection<'_>,
) -> Result<BaselineClassification> {
    let active_backup = load_active_backup(backups_dir)?;
    let sig_status = match inspection {
        Inspection::Full | Inspection::Restore => {
            sig_verifier.verify_installation(&target.install_root, target.exe_path.as_deref())
        }
        Inspection::Scan { .. } => CodeSignatureStatus::UnsignedOrUnverified,
    };
    if matches!(inspection, Inspection::Full) {
        sig_status.require_completed()?;
    }

    let mut current_file_hashes = BTreeMap::new();
    let mut current_header_hashes = BTreeMap::new();

    // 1. Parse primary ASAR & check unpacked sidecar completeness.
    let primary_sha = match inspection.digest(&target.primary_asar) {
        Ok(b) => b,
        Err(e) => {
            return Ok(BaselineClassification {
                state: InstallBaselineState::UpgradeIncomplete,
                app_version: "unknown".into(),
                signature_status: sig_status,
                unpacked_tree_digest: None,
                current_file_hashes,
                current_header_hashes,
                active_backup,
                detail: format!("无法读取主 ASAR 文件: {e}"),
            });
        }
    };

    current_file_hashes.insert("primary_asar".into(), primary_sha.clone());

    let parsed_primary = match inspection.archive(&target.primary_asar) {
        Ok(p) => p,
        Err(e) => {
            return Ok(BaselineClassification {
                state: InstallBaselineState::UnknownModified,
                app_version: "unknown".into(),
                signature_status: sig_status,
                unpacked_tree_digest: None,
                current_file_hashes,
                current_header_hashes,
                active_backup,
                detail: format!("主 ASAR 解析失败（可能已损坏）: {e}"),
            });
        }
    };
    let primary_header_sha = parsed_primary.header_sha256();
    current_header_hashes.insert("primary_asar".into(), primary_header_sha.clone());

    let app_version = target
        .explicit_app_version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| parsed_primary.extract_package_version())
        .unwrap_or_else(|| "unknown".into());

    if app_version.eq_ignore_ascii_case("unknown") {
        return Ok(BaselineClassification {
            state: InstallBaselineState::UpgradeIncomplete,
            app_version,
            signature_status: sig_status,
            unpacked_tree_digest: None,
            current_file_hashes,
            current_header_hashes,
            active_backup,
            detail: "缺少可绑定的安装版本，已阻止建档。".into(),
        });
    }

    let mut pending_store_check = None;
    let trusted_store_blockmap = match load_verified_store_blockmap_for_backups_dir(
        &target.install_root,
        backups_dir,
        sig_verifier,
    ) {
        Ok(bm) => bm,
        Err(error @ InstallStateError::SignatureUnavailable(_)) => {
            // A valid native sidecar or a separately verified legacy map
            // does not require this additional package-level exception.
            pending_store_check = Some(error);
            None
        }
        Err(e) => {
            return Ok(BaselineClassification {
                state: InstallBaselineState::UnknownModified,
                app_version,
                signature_status: sig_status,
                unpacked_tree_digest: None,
                current_file_hashes,
                current_header_hashes,
                active_backup,
                detail: format!("商店来源清单元数据校验失败: {e}"),
            });
        }
    };
    let trusted_bm_ref = trusted_store_blockmap
        .as_ref()
        .map(|(root, xml)| (root.as_path(), xml.as_str()))
        .or(fallback_verified_blockmap);

    let pe_auth_verifier = |pe_path: &Path| sig_verifier.verify_unpacked_pe_authenticode(pe_path);
    let check = |verify_pe: &dyn Fn(&Path) -> bool| {
        let mut used_legacy_map = false;
        let mut sidecar = parsed_primary.verify_unpacked_sidecar_with_verifiers(
            &target.primary_asar,
            trusted_bm_ref,
            Some(verify_pe),
        );
        // Never cache a successful exception without its authenticated seal.
        #[cfg(target_os = "macos")]
        if matches!(
            sidecar,
            Err(asar_core::AsarError::UnpackedSidecarMissing(_))
        ) {
            if let Some(seal) = macos_seal::Seal::load(
                target,
                &sig_status,
                &primary_sha,
                active_backup.as_ref(),
                backups_dir,
            ) {
                parsed_primary
                    .verify_unpacked_sidecar_with_macos_seal(&target.primary_asar, &|path| {
                        seal.matches_native(path)
                    })?;
                return Ok((compute_unpacked_tree_digest(&target.primary_asar)?, false));
            }
        }
        if sidecar.is_err() && trusted_bm_ref.is_none() {
            if let Inspection::Scan {
                legacy_blockmap, ..
            } = inspection
            {
                if let Some((root, xml)) = legacy_blockmap() {
                    used_legacy_map = true;
                    sidecar = parsed_primary.verify_unpacked_sidecar_with_verifiers(
                        &target.primary_asar,
                        Some((&root, &xml)),
                        Some(verify_pe),
                    );
                }
            }
        }
        sidecar?;
        Ok((
            compute_unpacked_tree_digest(&target.primary_asar)?,
            !used_legacy_map,
        ))
    };
    let sidecar = match inspection {
        Inspection::Full | Inspection::Restore => check(&pe_auth_verifier).map(|v| v.0),
        Inspection::Scan { cache, .. } => cache.verified_tree(
            &target.primary_asar,
            &primary_header_sha,
            trusted_bm_ref,
            &pe_auth_verifier,
            check,
        ),
    };
    let mut unpacked_tree_digest = match sidecar {
        Ok(digest) => digest,
        Err(e) => {
            if let Some(error) = pending_store_check {
                if trusted_bm_ref.is_none()
                    && matches!(e, asar_core::AsarError::UnpackedSidecarMissing(_))
                    && has_store_signed_candidate(&target.primary_asar)
                {
                    return Err(error);
                }
            }
            return Ok(BaselineClassification {
                state: InstallBaselineState::UpgradeIncomplete,
                app_version,
                signature_status: sig_status,
                unpacked_tree_digest: None,
                current_file_hashes,
                current_header_hashes,
                active_backup,
                detail: format!("外置 unpacked 目录或文件缺失/不完整: {e}"),
            });
        }
    };
    // These markers distinguish two *ineligible* upgrade states. The availability
    // projection never uses this distinction, but explicit classification needs it.
    let inspect_markers = matches!(inspection, Inspection::Full | Inspection::Restore);
    let mut has_patch_markers =
        inspect_markers && parsed_primary.contains_patch_markers(LOCALIZATION_MARKERS)?;

    // 2. Optional secondary ASAR (e.g. Claude `ion-dist.asar`).
    if let Some(sec_asar) = &target.secondary_asar {
        let secondary_sha = match inspection.digest(sec_asar) {
            Ok(b) => b,
            Err(e) => {
                return Ok(BaselineClassification {
                    state: InstallBaselineState::UpgradeIncomplete,
                    app_version,
                    signature_status: sig_status,
                    unpacked_tree_digest,
                    current_file_hashes,
                    current_header_hashes,
                    active_backup,
                    detail: format!("无法读取副 ASAR 文件: {e}"),
                });
            }
        };
        current_file_hashes.insert("secondary_asar".into(), secondary_sha);
        let parsed_sec = match inspection.archive(sec_asar) {
            Ok(p) => p,
            Err(e) => {
                return Ok(BaselineClassification {
                    state: InstallBaselineState::UnknownModified,
                    app_version,
                    signature_status: sig_status,
                    unpacked_tree_digest,
                    current_file_hashes,
                    current_header_hashes,
                    active_backup,
                    detail: format!("副 ASAR 解析失败: {e}"),
                });
            }
        };
        current_header_hashes.insert("secondary_asar".into(), parsed_sec.header_sha256());
        if let Err(e) = parsed_sec.verify_unpacked_sidecar_with_verifiers(
            sec_asar,
            None,
            Some(&pe_auth_verifier),
        ) {
            return Ok(BaselineClassification {
                state: InstallBaselineState::UpgradeIncomplete,
                app_version,
                signature_status: sig_status,
                unpacked_tree_digest,
                current_file_hashes,
                current_header_hashes,
                active_backup,
                detail: format!("副 ASAR 外置目录或文件不完整: {e}"),
            });
        }
        if let Some(secondary_digest) = compute_unpacked_tree_digest(sec_asar)? {
            let pair = format!(
                "primary={}\nsecondary={secondary_digest}",
                unpacked_tree_digest.as_deref().unwrap_or("")
            );
            unpacked_tree_digest = Some(sha256_hex(pair.as_bytes()));
        }
        if inspect_markers && parsed_sec.contains_patch_markers(LOCALIZATION_MARKERS)? {
            has_patch_markers = true;
        }
    }

    if let Err(error) = verify_macos_bundle_headers(target, &current_header_hashes) {
        return Ok(BaselineClassification {
            state: InstallBaselineState::UpgradeIncomplete,
            app_version,
            signature_status: sig_status,
            unpacked_tree_digest,
            current_file_hashes,
            current_header_hashes,
            active_backup,
            detail: format!("应用包完整性检查失败: {error}"),
        });
    }

    // 3. Optional executable hash consistency check.
    let mut exe_embedded_matches = true;
    if let Some(exe_path) = &target.exe_path {
        let exe_sha = match inspection.digest(exe_path) {
            Ok(b) => b,
            Err(e) => {
                return Ok(BaselineClassification {
                    state: InstallBaselineState::UpgradeIncomplete,
                    app_version,
                    signature_status: sig_status,
                    unpacked_tree_digest,
                    current_file_hashes,
                    current_header_hashes,
                    active_backup,
                    detail: format!("无法读取主程序可执行文件: {e}"),
                });
            }
        };
        current_file_hashes.insert("exe".into(), exe_sha);

        let primary_name = target
            .primary_asar
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("app.asar");
        exe_embedded_matches = read_embedded_asar_hash_file(exe_path, primary_name)
            .is_ok_and(|embedded| embedded.eq_ignore_ascii_case(&primary_header_sha));
        if let Some(sec_asar) = &target.secondary_asar {
            let sec_name = sec_asar
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("ion-dist.asar");
            exe_embedded_matches &=
                read_embedded_asar_hash_file(exe_path, sec_name).is_ok_and(|embedded| {
                    current_header_hashes
                        .get("secondary_asar")
                        .is_some_and(|h| h.eq_ignore_ascii_case(&embedded))
                });
        }
    }

    // 4. If an active BackupSet exists, compare against original baseline & last patched hashes FIRST.
    if let Some(bak) = &active_backup {
        if !bak.app.eq_ignore_ascii_case(&target.app)
            || bak.root_id != tx_engine::canonical_install_root_id(&target.install_root)?.1
        {
            return Err(InstallStateError::IncompatibleBackup(
                "backup belongs to a different installation".into(),
            ));
        }
        let version_strictly_changed = app_version != "unknown"
            && bak.app_version != "unknown"
            && app_version != bak.app_version;
        // Never retarget a same-version framework path on the strength of
        // a directory rename alone.
        let signed_replacement = !has_patch_markers
            && matches!(sig_status, CodeSignatureStatus::VerifiedOfficial { .. });
        let mut owned_bundle_paths = Vec::new();
        for bak_entry in &bak.files {
            let role_name = bak_entry.role.as_str();
            if matches!(role_name, "info_plist" | "electron_framework")
                || crate::bundle_signing::matches_signing_role(role_name, &bak_entry.relative_path)
            {
                let path = if signed_replacement
                    && version_strictly_changed
                    && role_name == "electron_framework"
                {
                    macos_framework_binary(&target.install_root)?.ok_or_else(|| {
                        InstallStateError::ValidationFailed(
                            "新版本缺少原有的应用框架，请等待更新完成。".into(),
                        )
                    })?
                } else {
                    target.install_root.join(&bak_entry.relative_path)
                };
                reject_linked_members(&target.install_root, &path)?;
                let member_sha = match inspection.digest(&path) {
                    Ok(b) => b,
                    Err(e) => {
                        return Ok(BaselineClassification {
                            state: InstallBaselineState::UpgradeIncomplete,
                            app_version,
                            signature_status: sig_status,
                            unpacked_tree_digest,
                            current_file_hashes,
                            current_header_hashes,
                            active_backup: active_backup.clone(),
                            detail: format!("无法读取 macOS 应用包元数据文件 {role_name}: {e}"),
                        });
                    }
                };
                if role_name == "electron_framework" {
                    let info_path = target.install_root.join("Contents").join("Info.plist");
                    let expected_digest = fs::read(&info_path)
                        .ok()
                        .and_then(|b| asar_core::integrity::plist_integrity_entries(&b).ok())
                        .flatten()
                        .map(|entries| compute_macos_integrity_dictionary_digest(&entries));
                    let fw_matches = match (expected_digest, read_framework_digests_file(&path)) {
                        (Some(expected), Ok(Some(active))) => {
                            active.iter().all(|slot| slot == &expected)
                        }
                        _ => false,
                    };
                    exe_embedded_matches &= fw_matches;
                }
                current_file_hashes.insert(role_name.into(), member_sha);
                owned_bundle_paths.push((role_name, path));
            }
        }
        let mut targets: BTreeMap<&str, &PathBuf> = [
            ("primary_asar", Some(&target.primary_asar)),
            ("secondary_asar", target.secondary_asar.as_ref()),
            ("exe", target.exe_path.as_ref()),
        ]
        .into_iter()
        .filter_map(|(role, path)| path.map(|p| (role, p)))
        .collect();
        for (role_name, path) in &owned_bundle_paths {
            targets.insert(role_name, path);
        }
        let mut same_layout = bak.files.len() == targets.len();
        for file in &bak.files {
            same_layout &= match targets.get(file.role.as_str()) {
                Some(path) => file.relative_path == relative_posix(&target.install_root, path)?,
                None => false,
            };
        }
        let unpacked_matches =
            matches_tree(target, &unpacked_tree_digest, &bak.unpacked_tree_digest)?;
        let matches_all_originals = unpacked_matches
            && same_layout
            && bak.app_version == app_version
            && bak.files.len() == current_file_hashes.len()
            && bak.files.iter().all(|f| {
                current_file_hashes
                    .get(&f.role)
                    .is_some_and(|h| h == &f.original_sha256)
            });

        if matches_all_originals && exe_embedded_matches {
            // Preserve the backup for restoration, but never inherit a historical
            // "official" label for a Mac app whose publisher is no longer verified.
            let recheck = cfg!(target_os = "macos")
                && crate::bundle_signing::executable_bundle(&target.install_root)
                && !matches!(sig_status, CodeSignatureStatus::VerifiedOfficial { .. });
            let state = match bak.baseline_provenance {
                BaselineProvenance::VerifiedOfficialBaseline if recheck => {
                    InstallBaselineState::RecordedLocalInitialBaseline
                }
                BaselineProvenance::VerifiedOfficialBaseline => {
                    InstallBaselineState::VerifiedOfficialBaseline
                }
                BaselineProvenance::RecordedLocalInitialBaseline => {
                    InstallBaselineState::RecordedLocalInitialBaseline
                }
            };
            let detail = if recheck {
                "应用与已有备份一致，但当前未确认官方签名。可还原，已暂停修改。".into()
            } else {
                format!(
                    "与已有基线备份（{} / {:?}）全部指纹完全一致，允许安全汉化。",
                    bak.app_version, bak.baseline_provenance
                )
            };
            return Ok(BaselineClassification {
                state,
                app_version,
                signature_status: sig_status,
                unpacked_tree_digest,
                current_file_hashes,
                current_header_hashes,
                active_backup,
                detail,
            });
        }

        let matches_last_patched = unpacked_matches
            && same_layout
            && bak.app_version == app_version
            && !bak.last_patched_files.is_empty()
            && bak.last_patched_files.len() == current_file_hashes.len()
            && bak
                .last_patched_files
                .iter()
                .all(|(role, expected)| current_file_hashes.get(role) == Some(expected));

        if matches_last_patched && exe_embedded_matches {
            return Ok(BaselineClassification {
                state: InstallBaselineState::PatchedByCca,
                app_version,
                signature_status: sig_status,
                unpacked_tree_digest,
                current_file_hashes,
                current_header_hashes,
                active_backup,
                detail: "当前安装与最近一次 CCA 汉化指纹一致，允许幂等更新或一键还原。".into(),
            });
        }

        // Not matching original or last_patched: check internal consistency!
        if !exe_embedded_matches {
            return Ok(BaselineClassification {
                state: InstallBaselineState::UpgradeIncomplete,
                app_version,
                signature_status: sig_status,
                unpacked_tree_digest,
                current_file_hashes,
                current_header_hashes,
                active_backup,
                detail: "检测到主程序内嵌 ASAR 哈希与当前 app.asar 不一致（可能更新未完成），已拒绝操作。".into(),
            });
        }

        // A same-version rebuild must be signed, internally consistent, and
        // different from both the original and our last committed output.
        let repack = signed_replacement
            && same_layout
            && bak.app_version == app_version
            && archive_binding(target, &current_file_hashes)?;
        if repack {
            parsed_primary.verify_integrity()?;
            if let Some(secondary) = &target.secondary_asar {
                asar_core::open_header(secondary)?.verify_integrity()?;
            }
        }
        if (version_strictly_changed || repack) && !has_patch_markers {
            return match &sig_status {
                CodeSignatureStatus::VerificationUnavailable { reason } => {
                    Err(InstallStateError::SignatureUnavailable(reason.clone()))
                }
                CodeSignatureStatus::VerifiedOfficial { publisher } => Ok(BaselineClassification {
                    state: InstallBaselineState::VerifiedUpstreamUpgrade,
                    app_version,
                    signature_status: sig_status.clone(),
                    unpacked_tree_digest,
                    current_file_hashes,
                    current_header_hashes,
                    active_backup,
                    detail: format!(
                        "检测到已通过官方签名验真（{publisher}）的上游安装，允许封存旧基线并建立新官方基线。"
                    ),
                }),
                CodeSignatureStatus::UnsignedOrUnverified
                | CodeSignatureStatus::VerificationFailed { .. } => Ok(BaselineClassification {
                    state: InstallBaselineState::UnverifiedVersionChange,
                    app_version,
                    signature_status: sig_status,
                    unpacked_tree_digest,
                    current_file_hashes,
                    current_header_hashes,
                    active_backup,
                    detail: "检测到新版本且内部结构自洽，但未通过官方来源验签；已保留旧基线并默认阻断自动升级，仅在显式接纳后可建档为本机基线。".into(),
                }),
            };
        }

        // Unverified same-version changes and patch markers remain unknown.
        return Ok(BaselineClassification {
            state: InstallBaselineState::UnknownModified,
            app_version,
            signature_status: sig_status,
            unpacked_tree_digest,
            current_file_hashes,
            current_header_hashes,
            active_backup,
            detail: "文件与已有原版基线及最近补丁均不匹配（可能被第三方工具修改或损坏），已拒绝自动建新基线。".into(),
        });
    }

    // 5. No active BackupSet yet (first-time installation).
    if !exe_embedded_matches {
        return Ok(BaselineClassification {
            state: InstallBaselineState::UpgradeIncomplete,
            app_version,
            signature_status: sig_status,
            unpacked_tree_digest,
            current_file_hashes,
            current_header_hashes,
            active_backup: None,
            detail: "首次探测发现主程序内嵌 ASAR 哈希与当前 ASAR 不一致，安装不完整。".into(),
        });
    }
    if has_patch_markers {
        return Ok(BaselineClassification {
            state: InstallBaselineState::UnknownModified,
            app_version,
            signature_status: sig_status,
            unpacked_tree_digest,
            current_file_hashes,
            current_header_hashes,
            active_backup: None,
            detail: "首次探测发现 ASAR 内已包含既有补丁标记且缺少原始备份，已拒绝建档。".into(),
        });
    }

    match &sig_status {
        CodeSignatureStatus::VerificationUnavailable { reason } => {
            Err(InstallStateError::SignatureUnavailable(reason.clone()))
        }
        CodeSignatureStatus::VerifiedOfficial { publisher } => Ok(BaselineClassification {
            state: InstallBaselineState::VerifiedOfficialBaseline,
            app_version,
            signature_status: sig_status.clone(),
            unpacked_tree_digest,
            current_file_hashes,
            current_header_hashes,
            active_backup: None,
            detail: format!("首次探测通过官方代码签名验真（{publisher}），可建立「已验证官方原版」基线。"),
        }),
        CodeSignatureStatus::UnsignedOrUnverified
        | CodeSignatureStatus::VerificationFailed { .. } => Ok(BaselineClassification {
            state: InstallBaselineState::RecordedLocalInitialBaseline,
            app_version,
            signature_status: sig_status,
            unpacked_tree_digest,
            current_file_hashes,
            current_header_hashes,
            active_backup: None,
            detail: "首次探测内部结构自洽但未通过官方签名验真，可建立「已记录本机初始状态」基线（仅承诺还原至首次操作前状态）。".into(),
        }),
    }
}

/// Create and persist a new version-bound `BackupSet` under the held `TargetLockGuard`.
/// If `archive_previous` is true and an active backup exists, marks the old backup archived
/// (kept on disk for audit history, never overwritten).
pub fn create_versioned_backup_set(
    lock: &TargetLockGuard,
    target: &InstallTargetFiles,
    classification: &BaselineClassification,
    provenance: BaselineProvenance,
    backup_id: &str,
    archive_previous: bool,
) -> Result<BackupSetManifest> {
    create_versioned_backup_set_with_bundle_sync(
        lock,
        target,
        classification,
        provenance,
        backup_id,
        archive_previous,
        MacosBundleSyncMode::Disabled,
    )
}

/// Same as `create_versioned_backup_set`, optionally including macOS `.app` bundle integrity
/// files (`Contents/Info.plist` and optional `Electron Framework`) so transactional `.app`
/// patching and byte-identical restore stay consistent.
pub fn create_versioned_backup_set_with_bundle_sync(
    lock: &TargetLockGuard,
    target: &InstallTargetFiles,
    classification: &BaselineClassification,
    provenance: BaselineProvenance,
    backup_id: &str,
    archive_previous: bool,
    bundle_sync: MacosBundleSyncMode,
) -> Result<BackupSetManifest> {
    classification.signature_status.require_completed()?;
    let backups_dir = lock.backups_dir();
    tx_engine::validate_id(backup_id)?;
    crate::backup_gc::require_settled_backups(lock)?;
    crate::bundle_signing::recover_backup_expansion(lock)?;
    verify_macos_bundle_headers(target, &classification.current_header_hashes)?;
    let bundle_targets = discover_macos_bundle_sync_targets(target, bundle_sync)?;
    if let Some(bundle) = &bundle_targets {
        if let Some(fw) = &bundle.electron_framework {
            // Verify Electron Framework active 66-byte IntegrityDictionaryDigestSlot(s) match
            // current Info.plist ElectronAsarIntegrity digest BEFORE creating any backup dir!
            let info_bytes = fs::read(&bundle.info_plist)?;
            let entries =
                asar_core::integrity::plist_integrity_entries(&info_bytes)?.ok_or_else(|| {
                    InstallStateError::ValidationFailed(
                        "Info.plist missing ElectronAsarIntegrity".into(),
                    )
                })?;
            let expected_digest = compute_macos_integrity_dictionary_digest(&entries);
            let active = read_framework_digests_file(fw)?.ok_or_else(|| {
                InstallStateError::ValidationFailed(
                    "Electron Framework missing active IntegrityDictionaryDigestSlot".into(),
                )
            })?;
            if !active.iter().all(|slot| slot == &expected_digest) {
                return Err(InstallStateError::ValidationFailed(
                    "Electron Framework IntegrityDictionaryDigestSlot does not match Info.plist"
                        .into(),
                ));
            }
        }
    }
    let allowed_provenance = match classification.state {
        InstallBaselineState::VerifiedOfficialBaseline
        | InstallBaselineState::VerifiedUpstreamUpgrade => {
            Some(BaselineProvenance::VerifiedOfficialBaseline)
        }
        InstallBaselineState::RecordedLocalInitialBaseline
        | InstallBaselineState::UnverifiedVersionChange => {
            Some(BaselineProvenance::RecordedLocalInitialBaseline)
        }
        _ => None,
    };
    if allowed_provenance != Some(provenance) {
        return Err(InstallStateError::BaselineBlocked {
            state: classification.state,
            signature_failed: matches!(
                classification.signature_status,
                crate::CodeSignatureStatus::VerificationFailed { .. }
            ),
            detail: "备份来源与基线分类不一致".into(),
        });
    }
    if lock.root_id() != tx_engine::canonical_install_root_id(&target.install_root)?.1 {
        return Err(InstallStateError::IncompatibleBackup(
            "lock is for another installation".into(),
        ));
    }
    let previous = load_active_backup(&backups_dir)?;
    if let Some(active) = &previous {
        complete_archive_pointer(&backups_dir, active)?;
    }
    if previous.is_some() != archive_previous {
        return Err(InstallStateError::IncompatibleBackup(
            "unexpected active backup during creation".into(),
        ));
    }
    fs::create_dir_all(&backups_dir)?;

    let mut entries = Vec::new();
    let mut sources = Vec::new();
    let mut store_one = |role: &str,
                         path: &Path,
                         header_sha: Option<String>,
                         require_classified_hash: bool|
     -> Result<()> {
        reject_linked_members(&target.install_root, path)?;
        let stored_filename = format!("{role}.bak");
        let sha = if let Some(expected_sha) = classification.current_file_hashes.get(role) {
            expected_sha.clone()
        } else if require_classified_hash {
            return Err(InstallStateError::ValidationFailed(format!(
                "{role} missing from baseline classification"
            )));
        } else {
            tx_engine::file_sha256_hex(path)?
        };
        sources.push(path.to_path_buf());
        entries.push(BackupFileEntry {
            role: role.to_string(),
            relative_path: relative_posix(&target.install_root, path)?,
            original_sha256: sha,
            original_header_sha256: header_sha,
            stored_filename,
        });
        Ok(())
    };

    store_one(
        "primary_asar",
        &target.primary_asar,
        classification
            .current_header_hashes
            .get("primary_asar")
            .cloned(),
        true,
    )?;
    if let Some(sec) = &target.secondary_asar {
        store_one(
            "secondary_asar",
            sec,
            classification
                .current_header_hashes
                .get("secondary_asar")
                .cloned(),
            true,
        )?;
    }
    if let Some(exe) = &target.exe_path {
        store_one("exe", exe, None, true)?;
    }
    if let Some(bundle) = &bundle_targets {
        store_one("info_plist", &bundle.info_plist, None, false)?;
        if let Some(fw) = &bundle.electron_framework {
            store_one("electron_framework", fw, None, false)?;
        }
        // Scans don't assess the live signature. Preserve the original seal
        // even if a locale-only transaction never needs to invoke the signer.
        if target.app == "codex"
            && matches!(
                classification.signature_status,
                CodeSignatureStatus::VerifiedOfficial { .. }
            )
            && target.install_root.join(CODE_RESOURCES).try_exists()?
        {
            let role = crate::bundle_signing::role_for(CODE_RESOURCES);
            store_one(
                &role,
                &target.install_root.join(CODE_RESOURCES),
                None,
                false,
            )?;
        }
    }

    let manifest = BackupSetManifest {
        schema_version: 1,
        backup_id: backup_id.to_string(),
        root_id: lock.root_id().to_string(),
        app: target.app.clone(),
        app_version: classification.app_version.clone(),
        baseline_provenance: provenance,
        signature_status: classification.signature_status.clone(),
        created_at: Utc::now().to_rfc3339(),
        archived: false,
        unpacked_tree_digest: classification.unpacked_tree_digest.clone(),
        files: entries,
        last_patched_files: BTreeMap::new(),
    };

    let receipt = crate::backup_gc::prepare(lock, &manifest)?;
    fs::create_dir(backups_dir.join(backup_id))?;
    fs::create_dir(backups_dir.join(backup_id).join("files"))?;
    for (file, path) in manifest.files.iter().zip(&sources) {
        reject_linked_members(&target.install_root, path)?;
        let dst = backup_stored_file_path(&backups_dir, backup_id, &file.stored_filename);
        let actual = tx_engine::copy_synced_with_hash(path, &dst)?;
        if file.original_sha256 != actual {
            return Err(InstallStateError::ValidationFailed(format!(
                "{} changed since baseline classification",
                file.role
            )));
        }
    }
    let manifest_path = backup_manifest_path(&backups_dir, backup_id);
    write_atomic_json(&manifest_path, &manifest, &format!("bak-{backup_id}"))?;

    let ptr = ActiveBackupPointer {
        active_backup_id: backup_id.to_string(),
        previous_backup_id: previous.as_ref().map(|manifest| manifest.backup_id.clone()),
        updated_at: Utc::now().to_rfc3339(),
    };
    write_atomic_json(
        &active_pointer_path(&backups_dir),
        &ptr,
        &format!("ptr-{backup_id}"),
    )?;
    // A crash after advancing the pointer leaves the new active backup
    // protected. The next locked collection can settle its receipt only.
    fs::remove_file(&receipt)?;
    tx_engine::sync_parent(&receipt)?;
    if let Some(mut previous) = previous {
        previous.archived = true;
        let path = backup_manifest_path(&backups_dir, &previous.backup_id);
        write_atomic_json(&path, &previous, &format!("archive-{}", previous.backup_id))?;
    }
    Ok(manifest)
}

// A detached signed launcher (notably Windows Antigravity) does not
// authenticate a rebuilt ASAR. The PE branch has already verified all
// embedded header slots. A signed Mac bundle may instead seal its resources.
fn archive_binding(target: &InstallTargetFiles, hashes: &BTreeMap<String, String>) -> Result<bool> {
    if target.exe_path.is_some() {
        return Ok(true);
    }
    #[cfg(target_os = "macos")]
    {
        if !crate::bundle_signing::executable_bundle(&target.install_root) {
            return Ok(false);
        }
        let plist = target.install_root.join("Contents/Info.plist");
        let seal = target.install_root.join(CODE_RESOURCES);
        reject_linked_members(&target.install_root, &seal)?;
        if !seal.is_file() {
            return Ok(false);
        }
        if asar_core::integrity::plist_integrity_entries(&fs::read(plist)?)?.is_some() {
            // verify_macos_bundle_headers checked both slots earlier.
            return Ok(true);
        }
        Ok(macos_seal::archives_match(target, hashes))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = hashes;
        Ok(false)
    }
}

/// Explicitly accept an `UnverifiedVersionChange` as a new `RecordedLocalInitialBaseline`
/// (NEVER `VerifiedOfficialBaseline`), archiving the old BackupSet for audit history.
pub fn accept_unverified_version_as_local_baseline(
    lock: &TargetLockGuard,
    target: &InstallTargetFiles,
    sig_verifier: &dyn SignatureVerifier,
    backup_id: &str,
) -> Result<BackupSetManifest> {
    accept_unverified_version_as_local_baseline_with_bundle_sync(
        lock,
        target,
        sig_verifier,
        backup_id,
        MacosBundleSyncMode::Disabled,
    )
}

/// Same as `accept_unverified_version_as_local_baseline`, optionally preserving macOS `.app`
/// bundle integrity metadata in the new version-bound BackupSet.
pub fn accept_unverified_version_as_local_baseline_with_bundle_sync(
    lock: &TargetLockGuard,
    target: &InstallTargetFiles,
    sig_verifier: &dyn SignatureVerifier,
    backup_id: &str,
    bundle_sync: MacosBundleSyncMode,
) -> Result<BackupSetManifest> {
    let classification = classify_install_baseline(target, &lock.backups_dir(), sig_verifier)?;
    if classification.state != InstallBaselineState::UnverifiedVersionChange {
        return Err(InstallStateError::BaselineBlocked {
            state: classification.state,
            signature_failed: matches!(
                classification.signature_status,
                crate::CodeSignatureStatus::VerificationFailed { .. }
            ),
            detail: "仅 UnverifiedVersionChange 状态允许通过显式确认建档为本机基线".into(),
        });
    }
    create_versioned_backup_set_with_bundle_sync(
        lock,
        target,
        &classification,
        BaselineProvenance::RecordedLocalInitialBaseline,
        backup_id,
        true,
        bundle_sync,
    )
}

/// Record the post-patch SHA-256 hashes on the active `BackupSet` inside `backups_dir`.
pub fn record_last_patched_hashes_in_dir(
    backups_dir: &Path,
    patched_hashes: BTreeMap<String, String>,
) -> Result<BackupSetManifest> {
    let mut manifest = load_active_backup(backups_dir)?.ok_or_else(|| {
        InstallStateError::MissingBackup(active_pointer_path(backups_dir).display().to_string())
    })?;
    manifest.last_patched_files = patched_hashes;
    let path = backup_manifest_path(backups_dir, &manifest.backup_id);
    write_atomic_json(&path, &manifest, &format!("patched-{}", manifest.backup_id))?;
    Ok(manifest)
}

/// Record the post-patch SHA-256 hashes on the active `BackupSet` after a successful commit.
pub fn record_last_patched_hashes(
    lock: &TargetLockGuard,
    patched_hashes: BTreeMap<String, String>,
) -> Result<BackupSetManifest> {
    record_last_patched_hashes_in_dir(&lock.backups_dir(), patched_hashes)
}

/// Verify that the active `BackupSet` is structurally intact and compatible with the current
/// on-disk installation (`unpacked_tree_digest` and current files match either original or last_patched).
pub fn verify_backup_compatible_for_restore(
    lock: &TargetLockGuard,
    target: &InstallTargetFiles,
    sig_verifier: &dyn SignatureVerifier,
) -> Result<BackupSetManifest> {
    verified_restore_basis(lock, target, sig_verifier).map(|(manifest, _)| manifest)
}

fn matches_tree(
    target: &InstallTargetFiles,
    current: &Option<String>,
    saved: &Option<String>,
) -> Result<bool> {
    if current == saved {
        return Ok(true);
    }
    if saved.is_none() {
        return Ok(false);
    }
    // Older manifests covered desktop metadata as well. Require an exact match
    // of that physical tree before accepting a legacy receipt.
    use asar_core::parser::legacy_unpacked_tree_digest;
    let mut old = legacy_unpacked_tree_digest(&target.primary_asar)?;
    if let Some(path) = target.secondary_asar.as_deref() {
        if let Some(secondary) = legacy_unpacked_tree_digest(path)? {
            let pair = format!(
                "primary={}\nsecondary={secondary}",
                old.as_deref().unwrap_or("")
            );
            old = Some(sha256_hex(pair.as_bytes()));
        }
    }
    Ok(&old == saved)
}

pub(crate) fn verified_restore_basis(
    lock: &TargetLockGuard,
    target: &InstallTargetFiles,
    sig_verifier: &dyn SignatureVerifier,
) -> Result<(BackupSetManifest, BaselineClassification)> {
    let backups_dir = lock.backups_dir();
    let classification = classify_baseline(
        target,
        &backups_dir,
        sig_verifier,
        None,
        Inspection::Restore,
    )?;
    let manifest = classification.active_backup.clone().ok_or_else(|| {
        InstallStateError::MissingBackup(active_pointer_path(&backups_dir).display().to_string())
    })?;

    if !matches!(
        classification.state,
        InstallBaselineState::PatchedByCca
            | InstallBaselineState::VerifiedOfficialBaseline
            | InstallBaselineState::RecordedLocalInitialBaseline
    ) {
        return Err(InstallStateError::IncompatibleBackup(format!(
            "当前安装状态为 {:?}（{}），与已存备份集（版本 {}）不兼容，已阻止盲目还原。",
            classification.state, classification.detail, manifest.app_version
        )));
    }

    if !matches_tree(
        target,
        &classification.unpacked_tree_digest,
        &manifest.unpacked_tree_digest,
    )? {
        return Err(InstallStateError::IncompatibleBackup(
            "当前 app.asar.unpacked 树摘要与备份集不一致，已阻止还原。".into(),
        ));
    }

    verify_backup_contents(&backups_dir, &manifest)?;
    Ok((manifest, classification))
}

/// Verify the files on disk before reusing an existing BackupSet.
pub fn verify_backup_contents(backups_dir: &Path, manifest: &BackupSetManifest) -> Result<()> {
    verify_backup_files(backups_dir, manifest, Inspection::Full)
}

fn verify_backup_files(
    backups_dir: &Path,
    manifest: &BackupSetManifest,
    inspection: Inspection<'_>,
) -> Result<()> {
    tx_engine::validate_id(&manifest.backup_id)?;
    for f in &manifest.files {
        asar_core::parser::validate_entry_name(&f.stored_filename)?;
        let bak_file =
            backup_stored_file_path(backups_dir, &manifest.backup_id, &f.stored_filename);
        reject_linked_members(backups_dir, &bak_file)?;
        if !bak_file.is_file() {
            return Err(InstallStateError::MissingBackup(
                bak_file.display().to_string(),
            ));
        }
        let actual = inspection.digest(&bak_file)?;
        if actual != f.original_sha256 {
            return Err(InstallStateError::BackupIntegrityMismatch {
                path: bak_file.display().to_string(),
                expected: f.original_sha256.clone(),
                actual,
            });
        }
    }

    Ok(())
}

#[test]
fn appx_identity_requires_one_direct_child_in_the_package_namespace() {
    for xml in [
        r#"<Package><!-- <Identity Name="Claude"/> --><Identity Name="Other"/></Package>"#,
        r#"<Package><Child><Identity Name="Claude"/></Child></Package>"#,
        r#"<Package><Identity Name="Claude"/><Identity Name="Other"/></Package>"#,
        r#"<Package><Identity OtherName="Claude"/></Package>"#,
        r#"<Package xmlns="urn:pkg"><Identity xmlns="urn:other" Name="Claude"/></Package>"#,
        r#"<Bundle><Identity Name="Claude"/></Bundle>"#,
        r#"<Package><Identity Name="Claude">"#,
    ] {
        assert!(!appx_manifest_confirms_identity(xml, "Claude"), "{xml}");
    }
    assert!(appx_manifest_confirms_identity(
        "<Package xmlns='urn:pkg'><Identity Name = 'Claude'/></Package>",
        "claude"
    ));
}
