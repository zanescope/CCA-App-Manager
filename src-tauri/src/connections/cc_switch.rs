//! Opt-in provider import. Only the OS can select a default.
use super::connection_import::{CcSwitchProvider, ImportDraft};
use super::ConnectionIpcState;
use std::io::{self, Read, Write};
use std::path::Path;
use workbench::{IpcError, WorkbenchError};

#[cfg(windows)]
#[path = "cc_switch_windows.rs"]
mod windows;

#[cfg(windows)]
pub(super) fn release_registration(flavor: &crate::flavor::BuildFlavor) -> io::Result<()> {
    windows::release(&windows::lock()?, flavor)
}

#[cfg(windows)]
fn registration_error(error: io::Error) -> WorkbenchError {
    if error.kind() == io::ErrorKind::AlreadyExists {
        WorkbenchError::new(
            workbench::ErrorCode::OperationBusy,
            "已有其他程序或副本使用此候选，请先在原副本撤销接管。",
        )
    } else {
        WorkbenchError::precondition("无法更新 Windows 默认应用候选，请稍后重试。")
    }
}

impl ConnectionIpcState {
    pub(crate) fn cc_switch_is_default(&self) -> Option<bool> {
        #[cfg(windows)]
        return Some(windows::is_default(&self.flavor));
        #[cfg(not(windows))]
        None
    }

    pub(crate) fn open_cc_switch_defaults(&self) -> Result<(), IpcError> {
        // A late Settings request must not re-register a revoked candidate.
        let queue = self.tickets.lock();
        #[cfg(windows)]
        let guard = windows::lock().map_err(registration_error)?;
        if !self.cc_switch_enabled() {
            #[cfg(windows)]
            drop(guard);
            drop(queue);
            return open_defaults_after_opt_out(
                self.cc_switch_is_default(),
                workbench::claude_protocol::open_windows_default_apps_settings,
            );
        }
        #[cfg(windows)]
        {
            let settings = windows::register(&guard, &self.flavor).map_err(registration_error)?;
            drop(guard);
            drop(queue);
            windows::open_settings(settings)
                .map_err(|_| WorkbenchError::precondition("无法打开 Windows 默认应用设置。").into())
        }
        #[cfg(not(windows))]
        Err(WorkbenchError::precondition("当前系统不支持在此设置默认应用。").into())
    }

    pub(crate) fn with_import_preferences(mut self, root: &Path) -> Self {
        // Editions can share a state directory, but opting in applies to just this edition.
        let id = workbench::flavor_state_id(&self.flavor.flavor_id);
        self.cc_switch_preference = Some(root.join(format!("cc-switch-import-{id}.json")));
        self
    }

    pub(crate) fn cc_switch_enabled(&self) -> bool {
        self.cc_switch_preference
            .as_deref()
            .is_some_and(|path| read_preference(path).unwrap_or(false))
    }

    pub(crate) fn set_cc_switch_enabled(&self, enabled: bool) -> Result<(), IpcError> {
        // Serialize preference changes with native delivery, including preview revocation.
        let mut queue = self.tickets.lock();
        let path = self
            .cc_switch_preference
            .as_deref()
            .ok_or_else(|| WorkbenchError::precondition("当前窗口不支持设置 CC Switch 导入。"))?;
        #[cfg(windows)]
        let guard = windows::lock().map_err(registration_error)?;
        #[cfg(windows)]
        windows::check_owner(&self.flavor).map_err(registration_error)?;
        save_preference(path, enabled)
            .map_err(|_| WorkbenchError::precondition("无法保存 CC Switch 导入设置。"))?;
        if !enabled
            && queue
                .pending
                .as_ref()
                .is_some_and(|p| p.draft.from_cc_switch)
        {
            queue.clear_pending();
        }
        #[cfg(windows)]
        if !enabled {
            windows::release(&guard, &self.flavor).map_err(|_| {
                WorkbenchError::precondition(
                    "导入已关闭，但未能清理当前工作台的 Windows 候选注册。",
                )
            })?;
        }
        Ok(())
    }

    pub(crate) fn queue_cc_switch_import(
        &self,
        provider: CcSwitchProvider,
    ) -> Result<(), IpcError> {
        let mut queue = self.tickets.lock();
        if !self.cc_switch_enabled() {
            return Err(WorkbenchError::precondition("未开启 CC Switch 配置导入。").into());
        }
        let draft = ImportDraft::from_cc_switch(provider, &self.flavor)
            .ok_or_else(|| WorkbenchError::precondition("配置无效，或此发行版不允许该接口。"))?;
        self.enqueue_draft(&mut queue, draft);
        Ok(())
    }
}

// Turning off import leaves the Windows association intact. Let the user
// change it without registering this edition again or enabling import.
fn open_defaults_after_opt_out(
    is_default: Option<bool>,
    open_settings: impl FnOnce() -> Result<(), WorkbenchError>,
) -> Result<(), IpcError> {
    if is_default != Some(true) {
        return Err(WorkbenchError::precondition("请先开启 CC Switch 配置导入。").into());
    }
    open_settings()
        .map_err(|_| WorkbenchError::precondition("无法打开 Windows 默认应用设置。").into())
}

fn read_preference(path: &Path) -> io::Result<bool> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() != 4 || workbench::is_symlink_or_reparse(path)? {
        return Ok(false);
    }
    let mut bytes = [0; 4];
    std::fs::File::open(path)?.read_exact(&mut bytes)?;
    Ok(&bytes == b"true")
}

fn save_preference(path: &Path, enabled: bool) -> io::Result<()> {
    let root = path.parent().expect("preference has a parent");
    std::fs::create_dir_all(root)?;
    if workbench::is_symlink_or_reparse(root)?
        || path.try_exists()? && workbench::is_symlink_or_reparse(path)?
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    write!(file, "{enabled}")?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt_out_opens_settings_only_for_the_current_default() {
        for status in [Some(false), None] {
            assert!(open_defaults_after_opt_out(status, || panic!("unexpected launch")).is_err());
        }
        let mut opened = false;
        open_defaults_after_opt_out(Some(true), || {
            opened = true;
            Ok(())
        })
        .unwrap();
        assert!(opened);
    }

    #[test]
    fn opt_out_hides_native_settings_errors() {
        let error = open_defaults_after_opt_out(Some(true), || {
            Err(WorkbenchError::unknown("native launch details"))
        })
        .unwrap_err();
        assert_eq!(error.message, "无法打开 Windows 默认应用设置。");
    }
}
