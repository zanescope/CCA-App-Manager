//! File facts used exclusively by read-only installation scans. Restores and
//! mutations use the live filesystem and never read this cache.
use asar_core::ParsedAsar;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

#[cfg(any(windows, unix))]
mod persistent;

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    len: u64,
    modified: SystemTime,
    // A rename or same-size rewrite can preserve last-write time. Include the
    // filesystem's file identity and change time as well, or decline to cache.
    identity: (u64, u128),
    changed: i128,
}

impl Stamp {
    #[cfg(unix)]
    pub fn read(path: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let info = fs::symlink_metadata(path).ok()?;
        if !info.is_file() {
            return None;
        }
        Some(Self {
            len: info.len(),
            modified: info.modified().ok()?,
            identity: (info.dev(), u128::from(info.ino())),
            changed: i128::from(info.ctime()) * 1_000_000_000 + i128::from(info.ctime_nsec()),
        })
    }

    #[cfg(windows)]
    pub fn read(path: &Path) -> Option<Self> {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{
            FileBasicInfo, FileIdInfo, GetFileInformationByHandleEx, FILE_BASIC_INFO,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ,
        };
        // Probe only metadata. A writer or a redirect makes the sample ineligible.
        let file = fs::File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .ok()?;
        let info = file.metadata().ok()?;
        if !info.is_file() || fs_guard::handle_is_redirect(&file).ok()? {
            return None;
        }
        let mut basic = FILE_BASIC_INFO::default();
        let mut id = FILE_ID_INFO::default();
        // Both output buffers are initialized, correctly sized and owned here.
        unsafe {
            if GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileBasicInfo,
                (&mut basic as *mut FILE_BASIC_INFO).cast(),
                std::mem::size_of_val(&basic) as u32,
            ) == 0
                || GetFileInformationByHandleEx(
                    file.as_raw_handle(),
                    FileIdInfo,
                    (&mut id as *mut FILE_ID_INFO).cast(),
                    std::mem::size_of_val(&id) as u32,
                ) == 0
            {
                return None;
            }
        }
        if basic.ChangeTime == 0 || id.FileId.Identifier == [0; 16] {
            return None;
        }
        Some(Self {
            len: info.len(),
            modified: info.modified().ok()?,
            identity: (
                id.VolumeSerialNumber,
                u128::from_le_bytes(id.FileId.Identifier),
            ),
            changed: i128::from(basic.ChangeTime),
        })
    }
    #[cfg(not(any(unix, windows)))]
    pub fn read(_: &Path) -> Option<Self> {
        None
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct FileFacts {
    stamp: Stamp,
    digest: String,
    // Read v1 snapshots as misses until the live archive has been verified again.
    #[serde(default)]
    blocks: Option<BlockIndex>,
}

// ASAR block hashes are committed by the raw header. Keep a compact index
// of verified packed spans, never a verdict about adjacent unpacked files.
#[derive(serde::Serialize, serde::Deserialize)]
struct BlockIndex {
    header: String,
    spans: Vec<(usize, usize, usize)>,
}
impl BlockIndex {
    fn verified(archive: &ParsedAsar, header: String) -> Self {
        let mut spans = Vec::<(usize, usize, usize)>::new();
        for e in archive.entries() {
            let Some(start) = e.offset else { continue };
            let count = e.integrity.as_ref().map_or(0, |v| v.blocks.len());
            if let Some((_, end, n)) = spans.last_mut() {
                if *end == start {
                    *end += e.size;
                    *n += count;
                    continue;
                }
            }
            spans.push((start, start + e.size, count));
        }
        Self { header, spans }
    }
    fn matches(&self, archive: &ParsedAsar, header: &str) -> bool {
        self.header == header && self.spans == Self::verified(archive, String::new()).spans
    }
}

// Only cache successful, self-contained sidecar checks. A file list alone
// cannot detect same-length edits, and directory mtimes miss nested writes.
#[derive(serde::Serialize, serde::Deserialize, PartialEq, Eq)]
struct TreeStamp {
    header: String,
    blockmap: Option<(PathBuf, String)>,
    files: HashMap<PathBuf, Stamp>,
}

impl TreeStamp {
    fn read(path: &Path, header: &str, blockmap: Option<(&Path, &str)>) -> Option<Self> {
        let mut pending = vec![asar_core::parser::unpacked_sidecar_dir(path)];
        let mut files = HashMap::new();
        let mut visited = 0;
        while let Some(dir) = pending.pop() {
            if fs_guard::is_symlink_or_reparse(&dir).ok()? {
                return None;
            }
            for item in fs::read_dir(dir).ok()? {
                visited += 1;
                if visited > 8192 {
                    return None;
                }
                let item = item.ok()?;
                let meta = item.metadata().ok()?;
                let path = item.path();
                if fs_guard::is_redirect(&path, &meta).ok()? {
                    return None;
                }
                if meta.is_dir() {
                    pending.push(path);
                } else {
                    files.insert(path.clone(), Stamp::read(&path)?);
                }
            }
        }
        Some(Self {
            header: header.to_owned(),
            blockmap: blockmap
                .map(|(root, xml)| (root.to_owned(), tx_engine::sha256_hex(xml.as_bytes()))),
            files,
        })
    }
}

// Only the static byte checks are reusable. These paths are never persisted
// and every OS trust decision must be requested again on the current files.
struct SignedTree {
    stamp: TreeStamp,
    digest: String,
    files: Vec<PathBuf>,
}

impl SignedTree {
    fn matches(&self, path: &Path, verify: &dyn Fn(&Path) -> bool) -> bool {
        let sidecar = asar_core::parser::unpacked_sidecar_dir(path);
        let Ok(root) = fs::canonicalize(&sidecar) else {
            return false;
        };
        self.files.iter().all(|file| {
            let Ok(relative) = file.strip_prefix(&root) else {
                return false;
            };
            self.stamp.files.contains_key(&sidecar.join(relative)) && verify(file)
        })
    }
}

#[derive(Default)]
pub struct ScanDigestCache {
    files: Mutex<HashMap<PathBuf, FileFacts>>,
    trees: Mutex<HashMap<PathBuf, (TreeStamp, String)>>,
    signed_trees: Mutex<HashMap<PathBuf, std::sync::Arc<SignedTree>>>,
    #[cfg(any(windows, unix))]
    disk: persistent::Storage,
}
impl ScanDigestCache {
    fn mark_dirty(&self) {
        #[cfg(any(windows, unix))]
        self.disk
            .dirty
            .store(true, std::sync::atomic::Ordering::Release);
    }

    pub(crate) fn verified_tree(
        &self,
        path: &Path,
        header: &str,
        blockmap: Option<(&Path, &str)>,
        verify_pe: &dyn Fn(&Path) -> bool,
        check: impl FnOnce(&dyn Fn(&Path) -> bool) -> asar_core::Result<(Option<String>, bool)>,
    ) -> asar_core::Result<Option<String>> {
        let Some(before) = TreeStamp::read(path, header, blockmap) else {
            return check(verify_pe).map(|v| v.0);
        };
        {
            let trees = self.trees.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((stamp, digest)) = trees.get(path) {
                if stamp == &before {
                    return Ok(Some(digest.clone()));
                }
            }
        }
        let existing = self
            .signed_trees
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(path)
            .cloned();
        if let Some(tree) = existing {
            if tree.stamp == before
                && tree.matches(path, verify_pe)
                && TreeStamp::read(path, header, blockmap).as_ref() == Some(&before)
            {
                return Ok(Some(tree.digest.clone()));
            }
        }
        let signed = std::cell::RefCell::new(Vec::new());
        let (digest, reusable) = check(&|file| {
            signed.borrow_mut().push(file.to_owned());
            verify_pe(file)
        })?;
        if let Some(value) = &digest {
            if reusable && TreeStamp::read(path, header, blockmap).as_ref() == Some(&before) {
                let files = signed.into_inner();
                if !files.is_empty() {
                    let mut trees = self.signed_trees.lock().unwrap_or_else(|e| e.into_inner());
                    if trees.len() >= 12 && !trees.contains_key(path) {
                        trees.clear();
                    }
                    trees.insert(
                        path.to_owned(),
                        std::sync::Arc::new(SignedTree {
                            stamp: before,
                            digest: value.clone(),
                            files,
                        }),
                    );
                    return Ok(digest);
                }
                let mut trees = self.trees.lock().unwrap_or_else(|e| e.into_inner());
                if trees.len() >= 12 && !trees.contains_key(path) {
                    trees.clear();
                }
                trees.insert(path.to_owned(), (before, value.clone()));
                self.mark_dirty();
            }
        }
        Ok(digest)
    }

    /// Read-only display and scan evidence only. Never authorize a mutation,
    /// verify a signature or approve an installer from a cached digest.
    pub fn digest(&self, path: &Path) -> asar_core::Result<String> {
        let Some(before) = Stamp::read(path) else {
            return asar_core::file_sha256_hex(path);
        };
        if let Some(facts) = self
            .files
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(path)
        {
            if facts.stamp == before {
                return Ok(facts.digest.clone());
            }
        }
        let digest = asar_core::file_sha256_hex(path)?;
        if Stamp::read(path) == Some(before) {
            let mut files = self.files.lock().unwrap_or_else(|e| e.into_inner());
            if files.len() >= 256 && !files.contains_key(path) {
                files.clear();
            }
            files.insert(
                path.to_path_buf(),
                FileFacts {
                    stamp: before,
                    digest: digest.clone(),
                    blocks: None,
                },
            );
            self.mark_dirty();
        }
        Ok(digest)
    }

    pub(crate) fn has_verified_archive(&self, path: &Path) -> bool {
        let Some(stamp) = Stamp::read(path) else {
            return false;
        };
        self.files
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(path)
            .is_some_and(|f| f.stamp == stamp && f.blocks.is_some())
    }

    pub(crate) fn archive(&self, path: &Path) -> asar_core::Result<ParsedAsar> {
        let before = Stamp::read(path);
        let archive = asar_core::open_header(path)?;
        let header = archive.header_sha256();
        if let Some(stamp) = before {
            if self
                .files
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(path)
                .is_some_and(|f| {
                    f.stamp == stamp
                        && f.blocks
                            .as_ref()
                            .is_some_and(|b| b.matches(&archive, &header))
                })
            {
                return Ok(archive);
            }
        }
        archive.verify_integrity()?;
        if let Some(stamp) = before {
            if Stamp::read(path) == Some(stamp) {
                if let Some(facts) = self
                    .files
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get_mut(path)
                {
                    if facts.stamp == stamp {
                        facts.blocks = Some(BlockIndex::verified(&archive, header));
                        self.mark_dirty();
                    }
                }
            }
        }
        Ok(archive)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom, Write};

    #[test]
    fn signed_tree_reuses_only_static_checks_and_rechecks_trust_and_stamps() {
        use std::cell::Cell;
        let root = std::env::temp_dir().join(tx_engine::next_tx_id("cca-signed-tree"));
        let path = root.join("app.asar");
        let folder = asar_core::parser::unpacked_sidecar_dir(&path);
        fs::create_dir_all(&folder).unwrap();
        let member = folder.join("binding.node");
        fs::write(&member, b"one").unwrap();
        let canonical = fs::canonicalize(&member).unwrap();
        let cache = ScanDigestCache::default();
        let scans = Cell::new(0);
        let trust_calls = Cell::new(0);
        let verify = |valid: bool, change: bool| {
            let mutate = Cell::new(change);
            cache.verified_tree(
                &path,
                "header",
                None,
                &|p| {
                    assert_eq!(p, canonical);
                    trust_calls.set(trust_calls.get() + 1);
                    if mutate.replace(false) {
                        fs::write(&member, b"changed").unwrap();
                    }
                    valid
                },
                |check| {
                    scans.set(scans.get() + 1);
                    if !check(&canonical) {
                        return Err(asar_core::AsarError::InvalidArchive("trust denied".into()));
                    }
                    Ok((asar_core::compute_unpacked_tree_digest(&path)?, true))
                },
            )
        };
        let first = verify(true, false).unwrap();
        assert_eq!(first, verify(true, false).unwrap());
        assert_eq!((scans.get(), trust_calls.get()), (1, 2));
        assert!(verify(false, false).is_err());
        assert_eq!(scans.get(), 2);
        assert_ne!(first, verify(true, true).unwrap());
        assert_eq!(scans.get(), 3);
        assert!(cache.trees.lock().unwrap().is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn tree_cache_requires_unchanged_files_header_and_store_proof() {
        let root = std::env::temp_dir().join(tx_engine::next_tx_id("cca-tree-scan"));
        let path = root.join("app.asar");
        let dir = asar_core::parser::unpacked_sidecar_dir(&path).join("native");
        fs::create_dir_all(&dir).unwrap();
        let member = dir.join("module.node");
        fs::write(&member, b"one").unwrap();
        let cache = ScanDigestCache::default();
        let calls = std::cell::Cell::new(0);
        let verify = |header, xml, reusable| {
            cache
                .verified_tree(&path, header, Some((&root, xml)), &|_| false, |_| {
                    calls.set(calls.get() + 1);
                    Ok((asar_core::compute_unpacked_tree_digest(&path)?, reusable))
                })
                .unwrap()
        };
        let first = verify("h", "map", true);
        assert_eq!(first, verify("h", "map", true));
        let mtime = fs::metadata(&member).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(40));
        fs::write(&member, b"two").unwrap();
        fs::File::options()
            .write(true)
            .open(&member)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(mtime))
            .unwrap();
        let next = verify("h", "map", true);
        assert_ne!(first, next);
        fs::write(dir.join("extra"), b"x").unwrap();
        assert_ne!(next, verify("h", "map", true));
        fs::remove_file(dir.join("extra")).unwrap();
        assert_eq!(next, verify("h", "map", true));
        let count = calls.get();
        verify("other", "map", true);
        verify("other", "changed", true);
        verify("auth", "map", false);
        verify("auth", "map", false);
        assert_eq!(calls.get(), count + 4);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unchanged_mtime_does_not_reuse_a_tampered_asars_verified_header() {
        let root = std::env::temp_dir().join(format!(
            "cca-scan-archive-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_micros()
        ));
        let path = root.join("app.asar");
        let mut fixture = asar_core::fixture::AsarFixtureBuilder::new();
        fixture.add_text("last.js", "const v = 1;");
        fixture.write_to_disk(&path).unwrap();
        let mtime = fs::metadata(&path).unwrap().modified().unwrap();
        let cache = ScanDigestCache::default();
        let original = cache.digest(&path).unwrap();
        cache.archive(&path).unwrap();
        cache.archive(&path).unwrap();
        // Ensure coarse OS filesystem change-time ticks (e.g. 15.6 ms on virtualized Windows NTFS)
        // advance before the in-place tamper so ChangeTime reflects the rewrite even when mtime is reset.
        std::thread::sleep(std::time::Duration::from_millis(35));
        {
            let mut file = fs::File::options().write(true).open(&path).unwrap();
            file.seek(SeekFrom::End(-1)).unwrap();
            file.write_all(b"!").unwrap();
            file.set_times(fs::FileTimes::new().set_modified(mtime))
                .unwrap();
        }
        assert_ne!(cache.digest(&path).unwrap(), original);
        assert!(cache.archive(&path).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
