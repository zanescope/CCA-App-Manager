//! Private producer inputs under an installation lock. A subsequent producer can
//! reclaim an interrupted preparation without consulting a WAL or deleting live files.
use std::fs;
use std::path::{Path, PathBuf};

use crate::{checked_path, validate_id, Result, TargetLockGuard, TxError};

pub struct LockedScratch<'a> {
    path: PathBuf,
    guard: &'a TargetLockGuard,
    prepared: bool,
}

fn scratch_path(guard: &TargetLockGuard, name: &str) -> Result<PathBuf> {
    validate_id(name)?;
    let root = guard.install_state_dir().join("inputs");
    let path = root.join(name);
    if checked_path(&root)? != root || checked_path(&path)? != path {
        return Err(TxError::UnsafePath(path.display().to_string()));
    }
    Ok(path)
}

impl<'a> LockedScratch<'a> {
    /// A restarted owner can discard private producer inputs after the WAL has been read.
    pub fn reclaim_abandoned(guard: &TargetLockGuard, name: &str) -> Result<()> {
        let path = scratch_path(guard, name)?;
        let active = guard.active_scratch.lock().expect("scratch registry");
        if !active.contains(&path) {
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_dir() => fs::remove_dir_all(path)?,
                Ok(_) => return Err(TxError::UnsafePath(path.display().to_string())),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
                Err(err) => return Err(err.into()),
            }
        }
        Ok(())
    }

    pub fn new(guard: &'a TargetLockGuard, name: &str) -> Result<Self> {
        let path = scratch_path(guard, name)?;
        let root = guard.install_state_dir().join("inputs");
        if !guard
            .active_scratch
            .lock()
            .expect("scratch registry")
            .insert(path.clone())
        {
            return Err(TxError::ValidationFailed(format!(
                "Workspace already in use: {name}"
            )));
        }
        let mut lease = Self {
            path,
            guard,
            prepared: false,
        };
        let path = &lease.path;
        let dir = fs::DirBuilder::new();
        #[cfg(unix)]
        let dir = {
            use std::os::unix::fs::DirBuilderExt;
            let mut private = dir;
            private.mode(0o700);
            private
        };
        if !root.try_exists()? {
            dir.create(&root)?;
        }
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() => fs::remove_dir_all(path)?,
            Ok(_) => return Err(TxError::UnsafePath(path.display().to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        dir.create(path)?;
        lease.prepared = true;
        Ok(lease)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for LockedScratch<'_> {
    fn drop(&mut self) {
        if self.prepared && checked_path(&self.path).is_ok_and(|physical| physical == self.path) {
            let _ = fs::remove_dir_all(&self.path);
        }
        self.guard
            .active_scratch
            .lock()
            .expect("scratch registry")
            .remove(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SharedStateRoot;

    #[test]
    fn scratch_reclaims_crashed_inputs_but_preserves_active_producers_and_wals() {
        let base = std::env::temp_dir().join(format!("cca-scratch-{}", std::process::id()));
        let shared = SharedStateRoot::with_base_dir(base.join("state"));
        let lock = shared
            .try_acquire_lock(&base.join("app"), "test", "prepare", "stage")
            .unwrap();
        let wal = lock.tx_dir().join("cli");
        fs::create_dir_all(&wal).unwrap();
        fs::write(wal.join("proof"), b"history").unwrap();
        let stale = lock.install_state_dir().join("inputs/cli");
        fs::create_dir_all(&stale).unwrap();
        fs::write(stale.join("old"), b"interrupted").unwrap();
        let active = LockedScratch::new(&lock, "cli").unwrap();
        assert!(!active.path().join("old").exists());
        fs::write(active.path().join("input"), b"current").unwrap();
        let neighbor = LockedScratch::new(&lock, "asar").unwrap();
        fs::write(neighbor.path().join("input"), b"second producer").unwrap();
        assert!(LockedScratch::new(&lock, "cli").is_err());
        assert_eq!(fs::read(active.path().join("input")).unwrap(), b"current");
        assert!(LockedScratch::new(&lock, "../tx").is_err());
        assert_eq!(fs::read(wal.join("proof")).unwrap(), b"history");
        drop(active);
        assert!(!stale.exists());
        let retry = LockedScratch::new(&lock, "cli").unwrap();
        fs::write(retry.path().join("input"), b"retry").unwrap();
        assert_eq!(
            fs::read(neighbor.path().join("input")).unwrap(),
            b"second producer"
        );
        drop(neighbor);
        assert_eq!(fs::read(retry.path().join("input")).unwrap(), b"retry");
        drop(retry);
        drop(lock);
        fs::remove_dir_all(base).unwrap();
    }
}
