//! Codex can leave its SQLite shared-memory mapping behind after the last
//! visible process exits. Only observe ownership, never open or repair SQLite.
use crate::{ErrorCode, WorkbenchError};
use std::time::Duration;

const POLL: Duration = Duration::from_millis(750);
const LIMIT: Duration = Duration::from_secs(90);

fn wait_until_released(
    mut occupied: impl FnMut() -> std::io::Result<bool>,
    mut elapsed: impl FnMut() -> Duration,
    mut pause: impl FnMut(Duration),
) -> Result<(), WorkbenchError> {
    let mut clear = false;
    loop {
        let busy = occupied().map_err(|err| {
            WorkbenchError::precondition(format!(
                "无法确认 Codex 会话文件已释放，请稍后重试。Windows 错误 {err}"
            ))
        })?;
        let remaining = LIMIT.saturating_sub(elapsed());
        if remaining.is_zero() {
            return Err(WorkbenchError::new(
                ErrorCode::Timeout,
                "等待 Codex 释放会话文件超时。请确认旧客户端已完全退出后再试。",
            ));
        }
        if clear && !busy {
            return Ok(());
        }
        clear = !busy;
        pause(POLL.min(remaining));
    }
}

/// Wait for the Windows desktop's WAL index to be released. A visible
/// window of this installation means the launch is a normal activation.
/// Test runners use None so an existing window never counts as an exit.
#[cfg(windows)]
pub fn wait_for_codex_release(
    home: &std::path::Path,
    activating: Option<&std::path::Path>,
) -> Result<(), WorkbenchError> {
    use super::{ProcessProbe, SystemProcessProbe};
    use std::io::ErrorKind;
    let file = home.join("sqlite").join("codex.db-shm");
    match file.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Ok(info) if info.is_file() => {}
        _ => return Err(WorkbenchError::precondition("无法检查 Codex 会话文件。")),
    }
    if activating.is_some()
        && SystemProcessProbe.has_visible_window_for_target("codex", activating, None) == Some(true)
    {
        return Ok(());
    }
    let start = std::time::Instant::now();
    wait_until_released(
        || file_in_use(&file),
        || start.elapsed(),
        std::thread::sleep,
    )
}

#[cfg(windows)]
fn file_in_use(file: &std::path::Path) -> std::io::Result<bool> {
    use std::{io, os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS},
        System::RestartManager::{
            RmEndSession, RmGetList, RmRegisterResources, RmStartSession, CCH_RM_SESSION_KEY,
        },
    };
    struct Session(u32);
    impl Drop for Session {
        fn drop(&mut self) {
            // SAFETY: owned handle from the successful RmStartSession below.
            unsafe { RmEndSession(self.0) };
        }
    }
    let mut handle = 0;
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    // SAFETY: both outputs have the prescribed size, including the trailing NUL.
    let status = unsafe { RmStartSession(&mut handle, 0, key.as_mut_ptr()) };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let session = Session(handle);
    let name: Vec<_> = file.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: one NUL-terminated UTF-16 path and no process or service inputs.
    let status = unsafe {
        RmRegisterResources(session.0, 1, &name.as_ptr(), 0, ptr::null(), 0, ptr::null())
    };
    // The last connection can remove the index between observations.
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let (mut needed, mut count, mut reasons) = (0, 0, 0);
    // SAFETY: zero capacity and null buffer request only the number of owners.
    let status = unsafe {
        RmGetList(
            session.0,
            &mut needed,
            &mut count,
            ptr::null_mut(),
            &mut reasons,
        )
    };
    match status {
        ERROR_FILE_NOT_FOUND => Ok(false),
        ERROR_MORE_DATA => Ok(true),
        ERROR_SUCCESS => Ok(needed != 0 || count != 0),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn helper_can_reappear_and_outlive_the_main_window() {
        let mut samples = [false, true, false, true, false, false].into_iter();
        let clock = Cell::new(Duration::ZERO);
        wait_until_released(
            || Ok(samples.next().unwrap()),
            || clock.get(),
            |d| clock.set(clock.get() + d),
        )
        .unwrap();
        assert_eq!(clock.get(), POLL * 5);
    }

    #[test]
    fn long_shutdown_is_bounded_and_errors_are_not_clear_samples() {
        let clock = Cell::new(Duration::ZERO);
        let error =
            wait_until_released(|| Ok(true), || clock.get(), |d| clock.set(clock.get() + d))
                .unwrap_err();
        assert_eq!(clock.get(), LIMIT);
        assert_eq!(error.code, ErrorCode::Timeout);
        let error = wait_until_released(
            || Err(std::io::ErrorKind::PermissionDenied.into()),
            || Duration::ZERO,
            |_| panic!("unexpected retry"),
        )
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::PreconditionFailed);
    }
}
