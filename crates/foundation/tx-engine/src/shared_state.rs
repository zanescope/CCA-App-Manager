//! Cross-process, cross-flavor persistent coordination directory and OS-enforced
//! exclusive target lock (`TargetLockGuard`) keyed by canonical installation root.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Component, Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::fs_retry::write_atomic_json;
use crate::{sha256_hex, Result, TxError};

/// Shared coordination root (`<LocalAppData>/CCA-Shared-State` on Windows,
/// `~/Library/Application Support/CCA-Shared-State` on macOS — never `Caches`).
#[derive(Debug, Clone)]
pub struct SharedStateRoot {
    base_dir: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LockOwnerMetadata {
    pub pid: u32,
    pub flavor_id: String,
    pub tx_id: String,
    pub operation: String,
    pub acquired_at: String,
    pub install_root: String,
}

/// OS-enforced exclusive target lock for a canonical physical installation directory.
/// Automatically releases the kernel handle on drop or process crash.
pub struct TargetLockGuard {
    file: File,
    root_id: String,
    install_state_dir: PathBuf,
    owner_meta_path: PathBuf,
    install_root: PathBuf,
    external_files: Vec<PathBuf>,
    pub(crate) active_scratch: std::sync::Mutex<std::collections::HashSet<PathBuf>>,
    owner: LockOwnerMetadata,
}

/// A portable, single filesystem component used for transaction and backup identifiers.
pub fn validate_id(id: &str) -> Result<()> {
    let stem = id.split('.').next().unwrap_or("").to_ascii_uppercase();
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        || id.starts_with('.')
        || id.ends_with('.')
        || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
    {
        return Err(TxError::UnsafePath(format!(
            "Invalid transaction path component: {id}"
        )));
    }
    Ok(())
}

/// Check the complete path before resolving its longest existing prefix.
/// In particular, a real leaf under a junction does not make the path safe.
pub fn checked_path(path: &Path) -> Result<PathBuf> {
    let invalid = || TxError::UnsafePath(path.display().to_string());
    if !path.is_absolute() {
        return Err(invalid());
    }
    let mut clean = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::ParentDir => return Err(invalid()),
            Component::CurDir => continue,
            #[cfg(windows)]
            Component::Normal(name) => {
                let name = name.to_string_lossy();
                if name.ends_with(['.', ' ']) || name.contains(':') {
                    return Err(invalid());
                }
            }
            _ => {}
        }
        clean.push(comp.as_os_str());
    }
    let ancestors: Vec<_> = clean.ancestors().filter(|p| p.is_absolute()).collect();
    let mut existing = None;
    for part in ancestors.into_iter().rev() {
        match fs::symlink_metadata(part) {
            Ok(meta) if fs_guard::is_redirect(part, &meta)? => {
                return Err(TxError::UnsafePath(format!(
                    "Linked transaction path: {}",
                    part.display()
                )));
            }
            Ok(_) => existing = Some(part),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
            Err(err) => return Err(err.into()),
        }
    }
    let base = existing.ok_or_else(invalid)?;
    let mut physical = base.canonicalize()?;
    if base != clean {
        physical.push(clean.strip_prefix(base).map_err(|_| invalid())?);
    }
    Ok(physical)
}

/// A committed archive may still require its original receipt and backup
/// while the application completes a local gateway change.
pub const GATEWAY_HANDOFF_FILE: &str = "antigravity-gateway-handoff.json";

/// Read-only barrier for operations which might erase backup files or the
/// corresponding audit receipts. Only the backup owner can settle these
/// records, even if the published receipt is incomplete or malformed.
pub fn has_pending_backup_work(state: &Path) -> Result<bool> {
    for name in [
        GATEWAY_HANDOFF_FILE,
        "backup-gc.json",
        "signing-backup-plan.json",
    ] {
        if checked_path(&state.join(name))?.try_exists()? {
            return Ok(true);
        }
    }
    // A regular file named "backups" cannot contain a GC transaction.
    // Leave its type check to callers that actually selected this directory.
    let backups = checked_path(&state.join("backups"))?;
    if !backups.is_file() && checked_path(&backups.join(".gc-trash"))?.try_exists()? {
        return Ok(true);
    }
    // Publishing a backup retires its individual receipt, not the directory.
    // A .tmp sibling has not yet authorized creation of any backup members.
    let receipts = checked_path(&state.join("backup-preparing"))?;
    if receipts.try_exists()? {
        for entry in fs::read_dir(receipts)? {
            let entry = entry?;
            if entry.path().extension().is_some_and(|ext| ext == "json") {
                checked_path(&entry.path())?;
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Normalize an installation root path (including targets that do not yet exist)
/// and derive its deterministic `root_id` SHA-256.
pub fn canonical_install_root_id(install_root: &Path) -> Result<(PathBuf, String)> {
    let canonical = checked_path(install_root)?;
    let normalized = canonical.to_string_lossy().replace('\\', "/");
    #[cfg(target_os = "windows")]
    let key_input = normalized.to_ascii_lowercase();
    #[cfg(not(target_os = "windows"))]
    let key_input = normalized;

    Ok((canonical, sha256_hex(key_input.as_bytes())))
}

impl SharedStateRoot {
    /// Resolve the OS-appropriate persistent cross-flavor shared coordination directory.
    /// Never uses `~/Library/Caches` on macOS so WAL journals survive cache cleanup.
    pub fn default_persistent() -> Result<Self> {
        let base = directories::BaseDirs::new()
            .ok_or_else(|| TxError::ValidationFailed("无法确定持久化事务目录".into()))?;
        #[cfg(target_os = "macos")]
        let root = base.data_dir().join("CCA-Shared-State");
        #[cfg(not(target_os = "macos"))]
        let root = base.data_local_dir().join("CCA-Shared-State");
        Ok(Self { base_dir: root })
    }

    /// Construct an isolated shared state root (used for unit/integration tests).
    pub fn with_base_dir(base_dir: PathBuf) -> Self {
        Self { base_dir }
    }

    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }

    /// Return the per-installation persistent state directory (`<base>/<root_id>`).
    pub fn install_dir_for(&self, install_root: &Path) -> Result<(String, PathBuf)> {
        let (_, root_id) = canonical_install_root_id(install_root)?;
        let dir = self.base_dir.join(&root_id);
        Ok((root_id, dir))
    }

    pub fn tx_dir_for(&self, install_state_dir: &Path) -> PathBuf {
        install_state_dir.join("tx")
    }

    pub fn backups_dir_for(&self, install_state_dir: &Path) -> PathBuf {
        install_state_dir.join("backups")
    }

    /// Validate every resource before taking the first lock. The order is
    /// independent of the caller, the flavor, and the existence of the leaf.
    pub fn acquire_ordered_locks(
        &self,
        targets: &[PathBuf],
        flavor_id: &str,
        tx_id: &str,
        operation: &str,
    ) -> Result<Vec<TargetLockGuard>> {
        let mut resources = std::collections::BTreeMap::new();
        for target in targets {
            let (physical, id) = canonical_install_root_id(target)?;
            let key = physical.to_string_lossy().replace('\\', "/");
            #[cfg(windows)]
            let key = key.to_ascii_lowercase();
            if let Some((_, old)) = resources.insert(key, (physical, id.clone())) {
                if old != id {
                    return Err(TxError::UnsafePath(target.display().to_string()));
                }
            }
        }
        let mut guards = Vec::with_capacity(resources.len());
        for (physical, id) in resources.into_values() {
            let guard =
                self.acquire_lock_waiting_for(&physical, flavor_id, tx_id, operation, |_| true)?;
            if guard.root_id() != id {
                return Err(TxError::UnsafePath(physical.display().to_string()));
            }
            guards.push(guard);
        }
        Ok(guards)
    }

    /// Acquire an OS-level exclusive non-blocking file lock (`LockFileEx` on Windows, `flock` on Unix)
    /// for `install_root`. Shared across all processes and all build flavors targeting the same path.
    pub fn try_acquire_lock(
        &self,
        install_root: &Path,
        flavor_id: &str,
        tx_id: &str,
        operation: &str,
    ) -> Result<TargetLockGuard> {
        self.acquire_lock_waiting_for(install_root, flavor_id, tx_id, operation, |_| false)
    }

    /// Wait briefly for selected operations. Metadata only controls the wait,
    /// never ownership. No transaction or vault operation is replayed.
    pub fn acquire_lock_waiting_for(
        &self,
        install_root: &Path,
        flavor_id: &str,
        tx_id: &str,
        operation: &str,
        wait_for: impl Fn(Option<&LockOwnerMetadata>) -> bool,
    ) -> Result<TargetLockGuard> {
        validate_id(tx_id)?;
        let (canonical, root_id) = canonical_install_root_id(install_root)?;
        crate::fs_retry::create_synced_directories(&self.base_dir)?;
        let base = self.base_dir.canonicalize()?;
        let install_state_dir = checked_path(&base.join(&root_id))?;
        crate::fs_retry::create_synced_directories(&install_state_dir)?;

        let lock_file_path = install_state_dir.join("target.lock");
        let owner_meta_path = install_state_dir.join("target.lock.owner.json");

        checked_path(&lock_file_path)?;
        checked_path(&owner_meta_path)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_file_path)?;

        // A cold credential-store lookup can take longer than a few hundred ms,
        // especially during installation. Bound total sleep to two seconds and
        // re-evaluate the current owner on every attempt. Writers still fail fast.
        let mut delays = [10, 20, 40, 80, 120, 160, 220, 250, 300, 400, 400].into_iter();
        loop {
            match file.try_lock() {
                Ok(()) => {
                    let owner = LockOwnerMetadata {
                        pid: std::process::id(),
                        flavor_id: flavor_id.to_string(),
                        tx_id: tx_id.to_string(),
                        operation: operation.to_string(),
                        acquired_at: Utc::now().to_rfc3339(),
                        install_root: canonical.display().to_string(),
                    };
                    // Best-effort atomic owner metadata write for human-readable contention diagnostics.
                    let _ = write_atomic_json(&owner_meta_path, &owner, &format!("lock-{tx_id}"));
                    return Ok(TargetLockGuard {
                        file,
                        root_id,
                        install_state_dir,
                        owner_meta_path,
                        install_root: canonical,
                        external_files: Vec::new(),
                        active_scratch: Default::default(),
                        owner,
                    });
                }
                Err(TryLockError::WouldBlock) => {
                    let owner = fs::read_to_string(&owner_meta_path)
                        .ok()
                        .and_then(|s| serde_json::from_str::<LockOwnerMetadata>(&s).ok());
                    if let Some(delay) = delays.next().filter(|_| wait_for(owner.as_ref())) {
                        std::thread::sleep(std::time::Duration::from_millis(delay));
                        continue;
                    }
                    let owner_desc = owner
                        .map(|m| {
                            format!(
                                "PID {}, flavor={}, op={}, tx={}",
                                m.pid, m.flavor_id, m.operation, m.tx_id
                            )
                        })
                        .unwrap_or_else(|| "另一进程或发行版实例".to_string());
                    return Err(TxError::TargetLocked { owner: owner_desc });
                }
                Err(TryLockError::Error(err)) => return Err(TxError::Io(err)),
            }
        }
    }
}

impl TargetLockGuard {
    pub fn allow_external_file(&mut self, trusted_path: &Path) -> Result<()> {
        self.external_files.push(checked_path(trusted_path)?);
        Ok(())
    }

    pub fn validate_target(&self, path: &Path) -> Result<PathBuf> {
        let normalized = checked_path(path)?;
        if (normalized != self.install_root
            && normalized.starts_with(&self.install_root)
            && !normalized.starts_with(&self.install_state_dir))
            || self.external_files.contains(&normalized)
        {
            Ok(normalized)
        } else {
            Err(TxError::UnsafePath(format!(
                "Target outside locked installation: {}",
                path.display()
            )))
        }
    }

    pub fn root_id(&self) -> &str {
        &self.root_id
    }

    pub fn install_root(&self) -> &Path {
        &self.install_root
    }

    pub fn install_state_dir(&self) -> &Path {
        &self.install_state_dir
    }

    pub fn tx_dir(&self) -> PathBuf {
        self.install_state_dir.join("tx")
    }

    pub fn backups_dir(&self) -> PathBuf {
        self.install_state_dir.join("backups")
    }

    pub fn owner(&self) -> &LockOwnerMetadata {
        &self.owner
    }
}

impl Drop for TargetLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.owner_meta_path);
        // Retire the owner before releasing the lock. Closing this handle alone may
        // leave the next transaction blocked by a duplicated or inherited handle.
        let _ = self.file.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_set_deduplicates_sorts_and_releases_earlier_locks_on_failure() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(crate::next_tx_id("lock-test"));
        fs::create_dir(&root).unwrap();
        let state = SharedStateRoot::with_base_dir(root.join("state"));
        let a = root.join("a");
        let b = root.join("b");
        let request = || {
            state.acquire_ordered_locks(
                &[b.clone(), a.clone(), b.clone()],
                "Fixture",
                "tx",
                "install",
            )
        };
        let held = state
            .try_acquire_lock(&b, "Other", "owner", "test")
            .unwrap();
        assert!(
            matches!(request(), Err(TxError::TargetLocked { owner }) if owner.contains("Other"))
        );
        drop(
            state
                .try_acquire_lock(&a, "Other", "proof", "test")
                .unwrap(),
        );
        drop(held);
        let locks = request().unwrap();
        assert_eq!(locks.len(), 2);
        assert_eq!(locks[0].install_root(), a);
        assert_eq!(locks[1].install_root(), b);
        assert!(!a.exists() && !b.exists());
        drop(locks);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cross_flavor_target_lock_enforces_mutual_exclusion_and_releases_on_drop() {
        let base = std::env::temp_dir().join(format!("cca_target_lock_{}", uuid::Uuid::new_v4()));
        let install_root = base.join("CodexPortable");
        fs::create_dir_all(&install_root).unwrap();

        let shared = SharedStateRoot::with_base_dir(base.join("shared_state"));
        let first_guard = shared
            .try_acquire_lock(&install_root, "unlocked", "tx-1", "localize")
            .expect("first lock should succeed");

        // Second flavor targeting the exact same directory must be rejected with clear owner info.
        let err = shared
            .try_acquire_lock(&install_root, "custom-edition", "tx-2", "restore")
            .err()
            .expect("second concurrent lock must fail");
        match err {
            TxError::TargetLocked { owner } => {
                assert!(owner.contains("unlocked"));
                assert!(owner.contains("tx-1"));
            }
            other => panic!("unexpected error: {other}"),
        }

        // Simulate another descriptor outliving the transaction, e.g. during process spawn.
        let duplicate = first_guard.file.try_clone().unwrap();
        drop(first_guard);
        let guard_custom = shared
            .try_acquire_lock(&install_root, "custom-edition", "tx-2", "restore")
            .expect("lock after release should succeed");
        assert_eq!(guard_custom.owner().flavor_id, "custom-edition");

        drop(duplicate);
        drop(guard_custom);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn lock_before_directory_creation_matches_root_id_after_creation() {
        let base =
            std::env::temp_dir().join(format!("cca_lock_before_create_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let future_dir = base.join("pending-install").join("CodexPortable");
        assert!(!future_dir.exists());

        let shared = SharedStateRoot::with_base_dir(base.join("shared_state"));
        let guard_before = shared
            .try_acquire_lock(&future_dir, "unlocked", "tx-first", "install")
            .expect("lock before creation should succeed");
        let root_id_before = guard_before.root_id().to_string();

        fs::create_dir_all(&future_dir).unwrap();
        let (_, root_id_after) = canonical_install_root_id(&future_dir).unwrap();
        assert_eq!(root_id_before, root_id_after);

        // Second caller on the now-existing directory MUST hit the exact same lock!
        let err = shared
            .try_acquire_lock(&future_dir, "custom-edition", "tx-second", "install")
            .err()
            .expect("lock after creation must contend with pre-creation lock");
        assert!(matches!(err, TxError::TargetLocked { .. }));

        drop(guard_before);
        let _ = fs::remove_dir_all(&base);
    }
}
