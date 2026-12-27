//! A vendor's successful exit can precede its actual uninstall, or mean that
//! the user closed the wizard. Only a proven departure permits later tiers.
use super::*;

fn unconfirmed() -> WorkbenchError {
    WorkbenchError::precondition(
        "卸载向导已退出，但仍无法确认程序已移除。可能已取消，已保留备份和用户数据。",
    )
}

// Read the physical directory identity without keeping a handle open across
// the wizard. Directory mtimes naturally change during a successful uninstall.
fn directory_id(root: &Path) -> Result<String, WorkbenchError> {
    let root = tx_engine::checked_path(root)?;
    let meta = fs::symlink_metadata(&root)?;
    if !meta.is_dir() || fs_guard::is_redirect(&root, &meta)? {
        return Err(unconfirmed());
    }
    #[cfg(windows)]
    {
        use std::os::windows::{
            fs::{MetadataExt, OpenOptionsExt},
            io::AsRawHandle,
        };
        use windows_sys::Win32::Storage::FileSystem::{
            FileIdInfo, GetFileInformationByHandleEx, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO,
        };
        let file = fs::File::options()
            .access_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(&root)?;
        let mut info = FILE_ID_INFO::default();
        // SAFETY: the handle and the initialized output buffer live for this call.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                (&mut info as *mut FILE_ID_INFO).cast(),
                std::mem::size_of_val(&info) as u32,
            )
        };
        if ok == 0 || info.FileId.Identifier == [0; 16] {
            return Err(unconfirmed());
        }
        Ok(format!(
            "{}:{}:{}",
            info.VolumeSerialNumber,
            u128::from_le_bytes(info.FileId.Identifier),
            file.metadata()?.creation_time()
        ))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(format!("{}:{}", meta.dev(), meta.ino()))
    }
    #[cfg(not(any(unix, windows)))]
    Err(unconfirmed())
}

pub(super) fn fingerprint(path: &Path) -> Result<String, WorkbenchError> {
    let id = directory_id(path.parent().ok_or_else(unconfirmed)?)?;
    let hash = tx_engine::file_sha256_hex(&tx_engine::checked_path(path)?)?;
    Ok(sha256_hex(format!("{id}:{hash}").as_bytes()))
}

fn absent(path: &Path) -> Result<bool, WorkbenchError> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
        Ok(meta) if fs_guard::is_redirect(path, &meta)? => Err(unconfirmed()),
        Ok(_) => Ok(false),
    }
}

pub(super) fn command(path: &Path, args: &[&str]) -> Result<std::process::Command, WorkbenchError> {
    use std::process::{Command, Stdio};
    let root = path.parent().ok_or_else(unconfirmed)?;
    let cwd = tx_engine::checked_path(&std::env::temp_dir().canonicalize()?)?;
    if !cwd.is_dir() || path_contains_or_equals(root, &cwd) {
        return Err(WorkbenchError::precondition(
            "无法在安装目录外启动官方卸载程序。",
        ));
    }
    let mut command = Command::new(path);
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(command)
}

// NSIS can start a temporary child and exit immediately. Keep this bounded
// wait outside all locks. Completion is rechecked after reacquisition.
pub(super) fn wait_for_wizard(root: &Path, mut pause: impl FnMut()) -> Result<(), WorkbenchError> {
    for attempt in 0..=240 {
        tx_engine::checked_path(root)?;
        if absent(root)?
            || (absent(&root.join("Antigravity.exe"))?
                && absent(&root.join("resources/app.asar"))?
                && absent(&root.join("Uninstall Antigravity.exe"))?)
        {
            return Ok(());
        }
        if attempt < 240 {
            pause();
        }
    }
    Err(unconfirmed())
}

pub(super) struct Evidence {
    app: TargetApp,
    had_payload: bool,
    directory: String,
}

pub(super) struct RetainedShell {
    pub root: PathBuf,
    directory: String,
}

impl RetainedShell {
    pub fn verify(&self) -> Result<(), WorkbenchError> {
        if directory_id(&self.root)? != self.directory {
            return Err(unconfirmed());
        }
        // No new deletion authority: leave only a recognized uninstall log
        // and an empty resources directory in place, never traverse links.
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let path = tx_engine::checked_path(&entry.path())?;
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            let meta = fs::symlink_metadata(&path)?;
            if fs_guard::is_redirect(&path, &meta)? {
                return Err(unconfirmed());
            }
            if name == "resources" && meta.is_dir() && fs::read_dir(&path)?.next().is_none() {
                continue;
            }
            if meta.is_file()
                && matches!(
                    name.as_str(),
                    "uninstall.log" | "uninstall antigravity.log" | "unins000.log"
                )
            {
                continue;
            }
            return Err(unconfirmed());
        }
        Ok(())
    }
}

impl Evidence {
    pub(super) fn capture(app: TargetApp, root: &Path) -> Result<Self, WorkbenchError> {
        let had_payload = match app {
            TargetApp::Claude => {
                let mut found = false;
                for entry in fs::read_dir(root)? {
                    let entry = entry?;
                    let name = entry.file_name();
                    let Some(version) = name.to_str().and_then(|s| s.strip_prefix("app-")) else {
                        continue;
                    };
                    if installer::compare_dotted_versions(version, version).is_none() {
                        continue;
                    }
                    let exe = tx_engine::checked_path(&entry.path().join("Claude.exe"))?;
                    found |= exe.is_file();
                }
                found
            }
            TargetApp::Antigravity => {
                tx_engine::checked_path(&root.join("Antigravity.exe"))?.is_file()
            }
            TargetApp::Codex => false,
        };
        Ok(Self {
            app,
            had_payload,
            directory: directory_id(root)?,
        })
    }

    pub(super) fn confirm(
        &self,
        root: &Path,
        uninstaller: &Path,
        digest: &str,
    ) -> Result<Option<RetainedShell>, WorkbenchError> {
        tx_engine::checked_path(root)?;
        if absent(root)? {
            return Ok(None);
        }
        if !self.had_payload || directory_id(root)? != self.directory {
            return Err(unconfirmed());
        }
        if self.app == TargetApp::Antigravity {
            let remaining = RetainedShell {
                root: root.to_owned(),
                directory: self.directory.clone(),
            };
            remaining.verify()?;
            return Ok(Some(remaining));
        }
        // Never recurse into an installation left by an external wizard.
        // A remaining Squirrel shell must contain only this exact updater and
        // its tombstone. A stale .dead alone cannot prove payload departure.
        let mut shell = Vec::new();
        for entry in fs::read_dir(root)? {
            let path = entry?.path();
            if self.app != TargetApp::Claude || !tx_engine::checked_path(&path)?.is_file() {
                return Err(unconfirmed());
            }
            if path == uninstaller {
                if fingerprint(&path)? != digest {
                    return Err(unconfirmed());
                }
            } else if path != root.join(".dead") {
                return Err(unconfirmed());
            }
            shell.push(path);
        }
        for path in shell {
            tx_engine::checked_path(&path)?;
            if directory_id(root)? != self.directory
                || (path == uninstaller && fingerprint(&path)? != digest)
            {
                return Err(unconfirmed());
            }
            retry_transient_fs(|| fs::remove_file(&path))?;
        }
        if directory_id(root)? != self.directory {
            return Err(unconfirmed());
        }
        retry_transient_fs(|| fs::remove_dir(root))?;
        if !absent(root)? {
            return Err(unconfirmed());
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_vendor_command_uses_external_cwd_and_delayed_wizard_waits_without_launching() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let uninstaller = root.join("Uninstall Antigravity.exe");
        let exe = root.join("Antigravity.exe");
        fs::write(&uninstaller, b"fixture").unwrap();
        fs::write(&exe, b"payload").unwrap();
        let command = command(&uninstaller, &[]).unwrap();
        assert!(!path_contains_or_equals(
            &root,
            command.get_current_dir().unwrap()
        ));
        assert!(wait_for_wizard(&root, || {}).is_err());
        let mut ticks = 0;
        wait_for_wizard(&root, || {
            ticks += 1;
            if ticks == 2 {
                fs::remove_file(&uninstaller).unwrap();
            } else if ticks == 5 {
                fs::remove_file(&exe).unwrap();
            }
        })
        .unwrap();
        assert_eq!(ticks, 5);
    }
}
