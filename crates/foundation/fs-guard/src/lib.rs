//! Link-aware inspection without following the final path component.

use std::{fs, io, path::Path};

fn has_reparse_or_symlink_attr(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

pub fn is_symlink_or_reparse(path: &Path) -> io::Result<bool> {
    let metadata = fs::symlink_metadata(path)?;
    is_redirect(path, &metadata)
}

/// Metadata by itself does not expose reparse tags. Allow only known
/// non-redirecting filters, and only after opening the reparse point itself.
pub fn is_redirect(path: &Path, metadata: &fs::Metadata) -> io::Result<bool> {
    if !has_reparse_or_symlink_attr(metadata) {
        return Ok(false);
    }
    #[cfg(windows)]
    {
        let entry = windows::inspect(path)?;
        Ok(!non_redirecting_tag(windows::tag(&entry)?))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(true)
    }
}

/// Classify a tag returned for the reparse point itself. Unknown tags are unsafe.
pub fn non_redirecting_tag(tag: u32) -> bool {
    // WOF, OneDrive, and CLOUD through CLOUD_F. Never mask the name-surrogate bit.
    matches!(tag, 0x8000_0017 | 0x8000_0021) || tag & !0x0000_f000 == 0x9000_001a
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{handle_is_redirect, open_read_shared, replacement_stamp};

/// Read a regular file through its filesystem filters. Check the actual opened
/// object before consuming any data, even if a rename races the initial lookup.
pub fn open_read(path: &Path) -> io::Result<fs::File> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        open_read_shared(path, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
    }
    #[cfg(not(windows))]
    {
        let before = fs::symlink_metadata(path)?;
        if !before.is_file() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let file = fs::File::open(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let opened = file.metadata()?;
            if (before.dev(), before.ino()) != (opened.dev(), opened.ino()) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
        }
        Ok(file)
    }
}

#[test]
fn cloud_filters_do_not_authorize_redirectors_or_unknown_tags() {
    for tag in [0x8000_0017, 0x8000_0021, 0x9000_001a, 0x9000_f01a] {
        assert!(non_redirecting_tag(tag));
    }
    for tag in [0xa000_0003, 0xa000_000c, 0xb000_001a, 0x8000_1234, 0] {
        assert!(!non_redirecting_tag(tag));
    }
}
