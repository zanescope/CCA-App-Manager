//! Per-user privacy preference and the running manager's permission to show a sidebar balance.
use crate::{ErrorCode, WorkbenchError};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

#[derive(PartialEq, Eq)]
enum SidebarGate {
    Hidden,
    Visible,
    // A reload must not recover an older opt-out after a save failed.
    SaveFailed,
}

pub struct PrivacyMode {
    path: PathBuf,
    gate: Mutex<SidebarGate>,
}

#[test]
fn privacy_reader_never_creates_a_guard_and_preserves_busy_or_failed_writer_masking() {
    let temp = tempfile::tempdir().unwrap();
    let privacy = PrivacyMode::new(temp.path());
    let path = temp.path().join("privacy-display.guard");
    fs::write(temp.path().join("privacy-mode.json"), b"false").unwrap();
    assert!(!privacy.read().unwrap());
    assert!(!privacy.sidebar_hidden());
    assert!(!path.exists());
    fs::write(&path, []).unwrap();
    let guard = File::open(&path).unwrap();
    guard.try_lock().unwrap();
    assert!(privacy.read().unwrap());
    drop(guard);
    assert!(!privacy.read().unwrap());
    fs::write(&path, [1]).unwrap();
    assert!(privacy.read().unwrap());
    assert_eq!(fs::read(&path).unwrap(), [1]);
}

impl PrivacyMode {
    pub fn new(state_root: &Path) -> Self {
        Self {
            path: state_root.join("privacy-mode.json"),
            gate: Mutex::new(SidebarGate::Hidden),
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, SidebarGate>, WorkbenchError> {
        self.gate
            .lock()
            .map_err(|_| WorkbenchError::unknown("隐私状态不可用，余额已隐藏。"))
    }

    fn saved(&self) -> io::Result<bool> {
        // Older releases kept this choice only in memory. An absent preference can't
        // distinguish a first install from a user who had enabled the mask.
        match fs::symlink_metadata(&self.path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
            Ok(meta) if !meta.is_file() || fs_guard::is_redirect(&self.path, &meta)? => {
                return Err(io::ErrorKind::InvalidData.into());
            }
            result => result?,
        };
        // Hold the same file across preference replacement so a new process
        // never reads an old opt-out alongside a newer writer's completion.
        let path = self.path.with_file_name("privacy-display.guard");
        let guard = match fs_guard::open_read(&path) {
            Ok(file) => {
                if file.try_lock_shared().is_err() || file.metadata()?.len() != 0 {
                    return Ok(true);
                }
                Some(file)
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(err),
        };
        let mut bytes = Vec::new();
        fs_guard::open_read(&self.path)?
            .take(65)
            .read_to_end(&mut bytes)?;
        if bytes.len() > 64 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // The first writer might have created the guard during this read.
        if guard.is_none() && path.try_exists()? {
            return Ok(true);
        }
        serde_json::from_slice(&bytes).map_err(|_| io::ErrorKind::InvalidData.into())
    }

    fn display_guard(&self) -> io::Result<File> {
        let path = self.path.with_file_name("privacy-display.guard");
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if !meta.is_file() || fs_guard::is_redirect(&path, &meta)? {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
    }

    pub fn read(&self) -> Result<bool, WorkbenchError> {
        let mut gate = self.lock()?;
        if *gate == SidebarGate::SaveFailed {
            return Err(WorkbenchError::precondition(
                "请重新保存隐私设置，余额已隐藏。",
            ));
        }
        *gate = SidebarGate::Hidden;
        let hidden = self.saved().map_err(|err| {
            let code = if err.kind() == io::ErrorKind::InvalidData {
                ErrorCode::IntegrityMismatch
            } else {
                WorkbenchError::from(err).code
            };
            WorkbenchError::new(code, "无法读取隐私设置，余额已隐藏。")
        })?;
        if !hidden {
            *gate = SidebarGate::Visible;
        }
        Ok(hidden)
    }

    pub fn set(&self, hidden: bool) -> Result<(), WorkbenchError> {
        let mut gate = self.lock()?;
        *gate = SidebarGate::SaveFailed;
        let save = || -> io::Result<()> {
            fs::create_dir_all(self.path.parent().expect("preference has a parent"))?;
            let mut guard = self.display_guard()?;
            guard.lock()?;
            guard.write_all(&[1])?;
            guard.sync_all()?;
            tx_engine::write_atomic_json(&self.path, &hidden, &tx_engine::next_tx_id("privacy"))?;
            // Only a successfully persisted preference can authorize display again.
            guard.set_len(0)?;
            guard.sync_all()
        };
        save().map_err(|err| {
            WorkbenchError::new(
                WorkbenchError::from(err).code,
                "无法保存隐私设置，余额已隐藏。",
            )
        })?;
        *gate = if hidden {
            SidebarGate::Hidden
        } else {
            SidebarGate::Visible
        };
        Ok(())
    }

    pub fn reset_sidebar(&self) {
        if let Ok(mut gate) = self.gate.lock() {
            if *gate == SidebarGate::Visible {
                *gate = SidebarGate::Hidden;
            }
        }
    }

    pub fn sidebar_hidden(&self) -> bool {
        // Reads in flight and writes/reloads never grant a transient unmask. Check the
        // shared user's opt-out again before projecting an amount from another instance.
        let Ok(mut gate) = self.gate.try_lock() else {
            return true;
        };
        if *gate != SidebarGate::Visible {
            return true;
        }
        if matches!(self.saved(), Ok(false)) {
            return false;
        }
        *gate = SidebarGate::Hidden;
        true
    }
}
