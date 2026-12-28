//! Process start times for installer handoffs and single-use close tickets.
pub fn linux_start_ticks(stat: &str) -> Option<u64> {
    // comm (field 2) may contain whitespace and ')'. Starttime is field 22.
    stat.rsplit_once(')')?
        .1
        .split_ascii_whitespace()
        .nth(19)?
        .parse()
        .ok()
}

#[cfg(target_os = "linux")]
pub fn creation_time(pid: u32) -> Option<u64> {
    linux_start_ticks(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

#[cfg(target_os = "macos")]
pub fn creation_time(pid: u32) -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let len = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: libproc receives a buffer sized for the selected BSD info flavor.
    let read = unsafe {
        libc::proc_pidinfo(
            i32::try_from(pid).ok()?,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            len,
        )
    };
    if read != len {
        return None;
    }
    // SAFETY: libproc wrote exactly one full record.
    let info = unsafe { info.assume_init() };
    if info.pbi_pid != pid {
        return None;
    }
    info.pbi_start_tvsec
        .checked_mul(1_000_000)?
        .checked_add(info.pbi_start_tvusec)
}

#[cfg(windows)]
pub fn handle_time(handle: isize) -> Option<u64> {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetProcessTimes};
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: the caller holds a live process handle and all four outputs are distinct.
    let ok = unsafe { GetProcessTimes(handle as _, created, exited, kernel, user) };
    (ok != 0).then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

#[cfg(windows)]
pub fn creation_time(pid: u32) -> Option<u64> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    // SAFETY: own and close the returned handle only on success.
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h.is_null() {
        return None;
    }
    let time = handle_time(h as isize);
    unsafe { CloseHandle(h) };
    time
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
pub fn creation_time(pid: u32) -> Option<u64> {
    let output = std::process::Command::new("ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    if !output.status.success() || output.stdout.is_empty() {
        return None;
    }
    u64::from_str_radix(&tx_engine::sha256_hex(&output.stdout)[..16], 16).ok()
}

/// Treat an inaccessible owner as live. A recycled PID is not the owner.
pub fn may_be_running(pid: u32, started: u64) -> bool {
    if let Some(time) = creation_time(pid) {
        return time == started;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, GetLastError, ERROR_INVALID_PARAMETER},
            System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        };
        // SAFETY: no input pointers, and a successful handle is closed exactly once.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return unsafe { GetLastError() } != ERROR_INVALID_PARAMETER;
        }
        unsafe { CloseHandle(handle) };
        true
    }
    #[cfg(unix)]
    {
        // Signal zero only checks existence. EPERM does not imply process exit.
        let Ok(id) = libc::pid_t::try_from(pid) else {
            return true;
        };
        id <= 0
            || unsafe { libc::kill(id, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    }
}

#[test]
fn same_process_only_owns_its_birth_timestamp() {
    let pid = std::process::id();
    let started = creation_time(pid).unwrap();
    assert!(may_be_running(pid, started));
    assert!(!may_be_running(pid, started.wrapping_sub(1)));
}
