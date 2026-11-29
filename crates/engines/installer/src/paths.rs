//! Filesystem link checks shared by installation and removal.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::path::Path;

use crate::{InstallerError, Result};

pub(crate) use fs_guard::is_symlink_or_reparse;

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
