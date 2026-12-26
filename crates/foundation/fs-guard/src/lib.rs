//! Link-aware inspection without following the final path component.

use std::{fs, io, path::Path};

pub fn metadata_is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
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
    if !metadata_is_link(metadata) {
        return Ok(false);
    }
    #[cfg(windows)]
    {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{
            FileAttributeTagInfo, GetFileInformationByHandleEx, FILE_ATTRIBUTE_TAG_INFO,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        let file = fs::OpenOptions::new()
            .access_mode(0)
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
        // SAFETY: The open handle and correctly sized output buffer outlive this call.
        if unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileAttributeTagInfo,
                (&mut info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
                std::mem::size_of_val(&info) as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(!non_redirecting_tag(info.ReparseTag))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(true)
    }
}

#[cfg(any(windows, test))]
fn non_redirecting_tag(tag: u32) -> bool {
    // WOF, OneDrive, and CLOUD through CLOUD_F. Never mask the name-surrogate bit.
    matches!(tag, 0x8000_0017 | 0x8000_0021) || tag & !0x0000_f000 == 0x9000_001a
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
