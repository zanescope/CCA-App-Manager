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

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: SystemTime,
    // A rename or same-size rewrite can preserve last-write time. Include the
    // filesystem's file identity and change time as well, or decline to cache.
    identity: (u64, u128),
    changed: i128,
}

impl Stamp {
    #[cfg(unix)]
    fn read(path: &Path) -> Option<Self> {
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
    fn read(path: &Path) -> Option<Self> {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{
            FileBasicInfo, FileIdInfo, GetFileInformationByHandleEx, FILE_BASIC_INFO,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ,
        };
        // An existing writer or a reparse point makes this sample ineligible.
        let file = fs::File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .ok()?;
        let info = file.metadata().ok()?;
        if !info.is_file() || asar_core::parser::is_link(&info) {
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
    fn read(_: &Path) -> Option<Self> {
        None
    }
}

struct FileFacts {
    stamp: Stamp,
    digest: String,
    verified_header: Option<String>,
}

#[derive(Default)]
pub struct ScanDigestCache {
    files: Mutex<HashMap<PathBuf, FileFacts>>,
}
impl ScanDigestCache {
    pub(crate) fn digest(&self, path: &Path) -> asar_core::Result<String> {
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
                    verified_header: None,
                },
            );
        }
        Ok(digest)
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
                .is_some_and(|f| f.stamp == stamp && f.verified_header.as_ref() == Some(&header))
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
                        facts.verified_header = Some(header);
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
