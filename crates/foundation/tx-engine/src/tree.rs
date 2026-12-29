//! Inspect every entry before deleting a tree. Callers hold the associated target lock.
use crate::{checked_path, retry_transient_fs, Result, TxError};
use std::{fs, io, path::Path};

pub fn ensure_tree_has_no_links(path: &Path) -> Result<()> {
    let root_meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.into()),
    };
    checked_path(path)?;
    let mut entries = vec![(path.to_owned(), root_meta)];
    while let Some((member, meta)) = entries.pop() {
        if fs_guard::is_redirect(&member, &meta)? {
            return Err(TxError::UnsafePath(format!(
                "拒绝删除符号链接或重解析点: {}",
                member.display()
            )));
        }
        if meta.is_dir() {
            for child in fs::read_dir(member)? {
                let child = child?.path();
                let metadata = fs::symlink_metadata(&child)?;
                entries.push((child, metadata));
            }
        }
    }
    Ok(())
}

pub fn remove_tree_no_links(path: &Path) -> Result<()> {
    ensure_tree_has_no_links(path)?;
    match fs::symlink_metadata(path) {
        Ok(meta) if fs_guard::is_redirect(path, &meta)? => {
            Err(TxError::UnsafePath(path.display().to_string()))
        }
        Ok(meta) if meta.is_dir() => Ok(retry_transient_fs(|| fs::remove_dir_all(path))?),
        Ok(_) => Ok(retry_transient_fs(|| fs::remove_file(path))?),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}
