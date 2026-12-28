//! DPAPI / Unix owner-only accelerator for read-only scans. Never persist a verdict:
//! every hit still needs a matching live stamp and (for ASAR) header.
use super::{FileFacts, ScanDigestCache, TreeStamp};
#[cfg(any(test, windows))]
use std::fs;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, OnceLock,
    },
    time::{Duration, SystemTime},
};
#[cfg(windows)]
use std::{
    io::Read,
    ptr::{null, null_mut},
};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    },
};

const LIMIT: u64 = 8 * 1024 * 1024;
// Bump the domain when the validation rules or serialization format change.
const DOMAIN: &[u8] = b"CCA/scan-digests/v1";

#[derive(Default)]
pub(super) struct Storage {
    session: OnceLock<(PathBuf, SystemTime)>,
    writer: Mutex<()>,
    pub(super) dirty: AtomicBool,
}

type Snapshot = (
    SystemTime,
    HashMap<PathBuf, FileFacts>,
    HashMap<PathBuf, (TreeStamp, String)>,
);

#[cfg(windows)]
fn crypt(bytes: &[u8], protect: bool) -> Option<Vec<u8>> {
    let blob = |data: &[u8]| CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: both bounded input slices live through the call. DPAPI owns
    // the returned allocation until we copy it and release it with LocalFree.
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &blob(bytes),
                null(),
                &blob(DOMAIN),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &blob(bytes),
                null_mut(),
                &blob(DOMAIN),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 || out.pbData.is_null() {
            return None;
        }
        let data = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Some(data)
    }
}

#[cfg(windows)]
fn decrypt(path: &Path) -> Option<Vec<u8>> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
    };
    let file = fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || fs_guard::metadata_is_link(&meta) || meta.len() > LIMIT {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != meta.len() {
        return None;
    }
    crypt(&bytes, false)
}
#[cfg(unix)]
fn decrypt(path: &Path) -> Option<Vec<u8>> {
    let dir = path.parent()?;
    if !tx_engine::private_store::directory(dir, false).ok()? {
        return None;
    }
    tx_engine::private_store::open(path, &dir.join("key"), DOMAIN, LIMIT).ok()?
}
fn read_snapshot(path: &Path) -> Option<Snapshot> {
    let snapshot: Snapshot = serde_json::from_slice(&decrypt(path)?).ok()?;
    if snapshot.0.elapsed().ok()? > Duration::from_secs(86400)
        || snapshot.1.len() > 256
        || snapshot.2.len() > 12
    {
        return None;
    }
    Some(snapshot)
}

impl ScanDigestCache {
    /// Only called after the fast preview. A missing or unreadable cache is a miss.
    pub fn load_once(&self, root: &Path) {
        self.disk.session.get_or_init(|| {
            #[cfg(unix)]
            let root = root.join("scan-cache");
            let path = root.join("scan-digests-v1.bin");
            if let Some((created, files, trees)) = read_snapshot(&path) {
                *self.files.lock().unwrap_or_else(|e| e.into_inner()) = files;
                *self.trees.lock().unwrap_or_else(|e| e.into_inner()) = trees;
                (path, created)
            } else {
                (path, SystemTime::now())
            }
        });
    }

    /// Concurrent workbenches may replace each other's hints. A lost hint
    /// only costs a rehash. Preserve the original expiry across partial updates.
    pub fn flush(&self) {
        let Some((path, created)) = self.disk.session.get() else {
            return;
        };
        let _writer = self.disk.writer.lock().unwrap_or_else(|e| e.into_inner());
        if self.disk.dirty.swap(false, Ordering::AcqRel) && self.save(path, *created).is_none() {
            self.mark_dirty();
        }
    }

    fn save(&self, path: &Path, created: SystemTime) -> Option<()> {
        let bytes = {
            let files = self.files.lock().unwrap_or_else(|e| e.into_inner());
            let trees = self.trees.lock().unwrap_or_else(|e| e.into_inner());
            serde_json::to_vec(&(created, &*files, &*trees)).ok()?
        };
        if bytes.len() as u64 > LIMIT {
            return None;
        }
        save_encrypted(path, &bytes)
    }
}
#[cfg(unix)]
fn save_encrypted(path: &Path, bytes: &[u8]) -> Option<()> {
    let dir = path.parent()?;
    if bytes.len() as u64 + 28 > LIMIT || !tx_engine::private_store::directory(dir, true).ok()? {
        return None;
    }
    tx_engine::private_store::save(path, &dir.join("key"), DOMAIN, bytes, true).ok()
}

#[cfg(windows)]
fn save_encrypted(path: &Path, bytes: &[u8]) -> Option<()> {
    let encrypted = crypt(bytes, true)?;
    if encrypted.len() as u64 > LIMIT {
        return None;
    }
    let tag = format!(
        "scan-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_micros()
    );
    let tmp = tx_engine::tx_scoped_sibling_path(path, &tag, "tmp");
    tx_engine::write_synced_bytes(&tmp, &encrypted).ok()?;
    if tx_engine::fs_retry::atomic_replace_file_with_tx_id(&tmp, path, &tag).is_err() {
        let _ = fs::remove_file(tmp);
        return None;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom, Write};

    #[test]
    fn no_storage_during_scan_and_block_proof_is_independent_of_unpacked_tree() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(tx_engine::next_tx_id("blocks"));
        let storage = root.join("cache");
        let path = root.join("app.asar");
        let mut builder = asar_core::fixture::AsarFixtureBuilder::new();
        builder.add_text("main.js", "void 0");
        builder.write_to_disk(&path).unwrap();
        let cache = ScanDigestCache::default();
        cache.load_once(&storage);
        cache.digest(&path).unwrap();
        cache.archive(&path).unwrap();
        assert!(!storage.exists());
        cache.flush();
        let dir = asar_core::parser::unpacked_sidecar_dir(&path);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("new-file.node"), b"new").unwrap();
        let next = ScanDigestCache::default();
        next.load_once(&storage);
        assert!(next.has_verified_archive(&path));
        assert!(next.trees.lock().unwrap().is_empty());
        assert!(!next.files.lock().unwrap()[&path]
            .blocks
            .as_ref()
            .unwrap()
            .spans
            .is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restart_rechecks_header_and_same_size_rewrite_even_with_preserved_mtime() {
        let root = std::env::temp_dir().join(tx_engine::next_tx_id("restart-asar"));
        let path = root.join("app.asar");
        let mut fixture = asar_core::fixture::AsarFixtureBuilder::new();
        fixture.add_text("last.js", "const v = 1;");
        fixture.write_to_disk(&path).unwrap();
        let mtime = fs::metadata(&path).unwrap().modified().unwrap();
        let cache = ScanDigestCache::default();
        cache.load_once(&root);
        let original = cache.digest(&path).unwrap();
        cache.archive(&path).unwrap();
        cache.flush();
        let next = ScanDigestCache::default();
        next.load_once(&root);
        assert!(next.has_verified_archive(&path));
        std::thread::sleep(Duration::from_millis(50));
        {
            let mut file = fs::File::options().write(true).open(&path).unwrap();
            file.seek(SeekFrom::End(-1)).unwrap();
            file.write_all(b"!").unwrap();
            file.set_times(fs::FileTimes::new().set_modified(mtime))
                .unwrap();
        }
        let changed = ScanDigestCache::default();
        changed.load_once(&root);
        assert!(!changed.has_verified_archive(&path));
        assert_ne!(changed.digest(&path).unwrap(), original);
        assert!(changed.archive(&path).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sidecar_survives_restart_but_new_files_force_reverification() {
        let root = std::env::temp_dir().join(tx_engine::next_tx_id("restart-tree"));
        let path = root.join("app.asar");
        let dir = asar_core::parser::unpacked_sidecar_dir(&path);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("lib.node"), b"one").unwrap();
        let check =
            |_: &dyn Fn(&Path) -> bool| Ok((asar_core::compute_unpacked_tree_digest(&path)?, true));
        let cache = ScanDigestCache::default();
        cache.load_once(&root);
        let first = cache
            .verified_tree(&path, "header", None, &|_| false, check)
            .unwrap();
        cache.flush();
        let next = ScanDigestCache::default();
        next.load_once(&root);
        assert_eq!(
            next.verified_tree(&path, "header", None, &|_| false, |_| panic!("miss"))
                .unwrap(),
            first
        );
        fs::write(dir.join("new"), b"two").unwrap();
        assert_ne!(
            next.verified_tree(&path, "header", None, &|_| false, check)
                .unwrap(),
            first
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn corrupt_or_expired_snapshots_are_misses_and_clean_scans_skip_writes() {
        let root = std::env::temp_dir().join(tx_engine::next_tx_id("restart-corrupt"));
        fs::create_dir_all(&root).unwrap();
        let file = root.join("example");
        fs::write(&file, b"unchanged").unwrap();
        let cache = ScanDigestCache::default();
        cache.load_once(&root);
        let hash = cache.digest(&file).unwrap();
        cache.flush();
        let path = &cache.disk.session.get().unwrap().0;
        let mut bytes = fs::read(path).unwrap();
        assert!(!bytes.windows(hash.len()).any(|w| w == hash.as_bytes()));
        let next = ScanDigestCache::default();
        next.load_once(&root);
        assert_eq!(next.digest(&file).unwrap(), hash);
        next.flush();
        assert_eq!(fs::read(path).unwrap(), bytes);
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(path, bytes).unwrap();
        assert!(read_snapshot(path).is_none());
        let recovered = ScanDigestCache::default();
        recovered.load_once(&root);
        assert!(recovered.files.lock().unwrap().is_empty());
        assert_eq!(recovered.digest(&file).unwrap(), hash);
        recovered.flush();
        assert!(read_snapshot(path).is_some());
        recovered
            .save(path, SystemTime::now() - Duration::from_secs(86401))
            .unwrap();
        assert!(read_snapshot(path).is_none());
        fs::remove_dir_all(root).unwrap();
    }
}
