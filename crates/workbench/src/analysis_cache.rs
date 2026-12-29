//! Optional, per-user persistence for JS analysis metadata. Storage failures
//! never change patching decisions or block a manager in another process.
mod seal;
#[cfg(test)]
mod tests;

use i18n_pack::js_patch::{install_analysis_cache, AnalysisCacheStore};
use seal::Seal;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{Duration, SystemTime},
};

const MAX_ENTRY: usize = 32 * 1024 * 1024;
const MAX_SEALED: u64 = MAX_ENTRY as u64 + 1024 * 1024;
const MAX_TOTAL: u64 = 128 * 1024 * 1024;
const MAX_FILES: usize = 32;
const MAX_AGE: Duration = Duration::from_secs(30 * 86400);
const PREFIX: &str = "cca-js-v1-";

/// Configure once with a dedicated, absolute, user-private directory.
pub fn configure_analysis_cache(dir: &Path) -> bool {
    Store::open(dir).is_ok_and(|store| install_analysis_cache(Box::new(store)))
}

struct Store {
    root: PathBuf,
    seal: OnceLock<Seal>,
}

struct CacheLock(File);

impl Drop for CacheLock {
    fn drop(&mut self) {
        // A duplicate (including one inherited across fork) can keep the
        // underlying file open after this cache operation has finished.
        let _ = self.0.unlock();
    }
}

fn check_dir(path: &Path) -> io::Result<()> {
    check_parent(path)?;
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || fs_guard::is_redirect(path, &meta)? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o077 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(())
}

// Check the manager's shared-state directory before canonicalization can
// resolve a redirected parent, including when the cache already exists.
fn check_parent(path: &Path) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    match fs_guard::is_symlink_or_reparse(parent) {
        Ok(false) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err(io::ErrorKind::PermissionDenied.into()),
    }
}

fn file_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        options
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
    }
    options
}

fn regular(path: &Path, meta: &fs::Metadata) -> io::Result<bool> {
    Ok(meta.is_file() && !fs_guard::is_redirect(path, meta)?)
}

fn usable(meta: &fs::Metadata, now: SystemTime) -> bool {
    (1..=MAX_SEALED).contains(&meta.len())
        && meta
            .modified()
            .is_ok_and(|time| now.duration_since(time).is_ok_and(|age| age < MAX_AGE))
}

fn managed(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .and_then(|s| s.strip_suffix(".bin"))
        .is_some_and(tx_engine::is_sha256_hex)
}

fn staging(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .and_then(|s| s.strip_suffix(".tmp"))
        .is_some_and(|s| s.len() == 12 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
}

impl Store {
    fn open(dir: &Path) -> io::Result<Self> {
        check_parent(dir)?;
        let root = tx_engine::checked_path(dir).map_err(io::Error::other)?;
        if root.try_exists()? {
            check_dir(&root)?;
        }
        Ok(Self {
            root,
            seal: OnceLock::new(),
        })
    }

    fn path(&self, key: &[u8; 32]) -> PathBuf {
        self.root
            .join(format!("{PREFIX}{}.bin", tx_engine::sha256_hex(key)))
    }

    // Serialize short filesystem operations only. A contended or unavailable
    // lock is a miss. Retry initialization on the next access.
    fn lock(&self) -> io::Result<CacheLock> {
        check_parent(&self.root)?;
        tx_engine::checked_path(&self.root).map_err(io::Error::other)?;
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.recursive(true).create(&self.root)?;
        let lock = self.acquire(true)?;
        if self.seal.get().is_none() {
            let _ = self.seal.set(Seal::open(&self.root)?);
        }
        Ok(lock)
    }

    fn acquire(&self, write: bool) -> io::Result<CacheLock> {
        check_dir(&self.root)?;
        let path = self.root.join("cache.lock");
        match fs::symlink_metadata(&path) {
            Ok(meta) if regular(&path, &meta)? => (),
            Err(e) if write && e.kind() == io::ErrorKind::NotFound => (),
            _ => return Err(io::ErrorKind::PermissionDenied.into()),
        }
        let lock = file_options()
            .write(write)
            .create(write)
            .truncate(false)
            .open(path)?;
        if !lock.metadata()?.is_file() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        #[cfg(windows)]
        if fs_guard::handle_is_redirect(&lock)? {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if write {
            lock.try_lock().map_err(io::Error::other)?;
        } else {
            lock.try_lock_shared().map_err(io::Error::other)?;
        }
        Ok(CacheLock(lock))
    }

    // Called under cache.lock. Never recurse or remove unrecognized files.
    fn clean(&self, destination: &Path, bytes: u64) -> io::Result<()> {
        let now = SystemTime::now();
        let mut total = bytes;
        let mut entries = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let tmp = staging(name);
            if !tmp && !managed(name) {
                continue;
            }
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            if !regular(&path, &meta)? {
                continue;
            }
            if tmp || !usable(&meta, now) {
                fs::remove_file(path)?;
            } else if destination != path {
                total = total.saturating_add(meta.len());
                entries.push((meta.modified()?, meta.len(), path));
            }
        }
        entries.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.0));
        while entries.len() >= MAX_FILES || total > MAX_TOTAL {
            let (_, len, path) = entries.pop().ok_or(io::ErrorKind::InvalidData)?;
            fs::remove_file(path)?;
            total -= len;
        }
        Ok(())
    }

    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let _lock = self.lock()?;
        match fs::symlink_metadata(path) {
            Ok(meta) if regular(path, &meta)? => (),
            Err(err) if err.kind() == io::ErrorKind::NotFound => (),
            _ => return Err(io::ErrorKind::PermissionDenied.into()),
        }
        self.clean(path, bytes.len() as u64)?;
        let mut file = tempfile::Builder::new()
            .prefix(PREFIX)
            .rand_bytes(12)
            .suffix(".tmp")
            .tempfile_in(&self.root)?;
        file.write_all(bytes)?;
        file.as_file().sync_data()?;
        file.persist(path)?;
        Ok(())
    }
}

impl AnalysisCacheStore for Store {
    fn load(&self, key: &[u8; 32]) -> Option<Vec<u8>> {
        let path = self.path(key);
        let lock = self.acquire(false).ok()?;
        if !regular(&path, &fs::symlink_metadata(&path).ok()?).ok()? {
            return None;
        }
        let seal = Seal::read(&self.root).ok()?;
        #[cfg(windows)]
        let file = {
            use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
            fs_guard::open_read_shared(&path, FILE_SHARE_READ | FILE_SHARE_WRITE).ok()?
        };
        #[cfg(not(windows))]
        let file = file_options().open(&path).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || !usable(&meta, SystemTime::now()) {
            return None;
        }
        let mut data = Vec::new();
        data.try_reserve_exact(meta.len() as usize).ok()?;
        file.take(MAX_SEALED + 1).read_to_end(&mut data).ok()?;
        drop(lock);
        if data.len() as u64 != meta.len() {
            return None;
        }
        seal.unprotect(key, data).filter(|b| b.len() <= MAX_ENTRY)
    }

    fn store(&self, key: &[u8; 32], bytes: Vec<u8>) {
        if bytes.len() > MAX_ENTRY {
            return;
        }
        if self.seal.get().is_none() && self.lock().is_err() {
            return;
        }
        if let Some(data) = self.seal.get().and_then(|s| s.protect(key, bytes)) {
            if data.len() as u64 <= MAX_SEALED {
                let _ = self.write(&self.path(key), &data);
            }
        }
    }
}
