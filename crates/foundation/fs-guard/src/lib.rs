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
    fs::symlink_metadata(path).map(|metadata| metadata_is_link(&metadata))
}
