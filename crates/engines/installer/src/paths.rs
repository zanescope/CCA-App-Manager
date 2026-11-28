//! Filesystem link checks shared by installation and removal.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs;
use std::path::Path;

use crate::{InstallerError, Result};

pub(crate) fn is_symlink_or_reparse(path: &Path) -> std::io::Result<bool> {
    let meta = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        Ok(meta.file_attributes() & 0x400 != 0)
    }
    #[cfg(not(windows))]
    {
        Ok(meta.file_type().is_symlink())
    }
}

pub(crate) fn reject_symlink_chain_within(base: &Path, target: &Path) -> Result<()> {
    for ancestor in target.ancestors().take_while(|p| p.starts_with(base)) {
        match is_symlink_or_reparse(ancestor) {
            Ok(false) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
            Ok(true) => {}
        }
        return Err(InstallerError::UnsafePath(format!(
            "路径包含符号链接或重解析点，已拒绝写入: {}",
            ancestor.display()
        )));
    }
    Ok(())
}
