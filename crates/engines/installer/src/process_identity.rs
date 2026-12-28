//! Process identity for installer handoffs and single-use close tickets.
//! A dead owner and an inaccessible owner have different recovery policies.
enum Observation {
    Running(u64),
    Exited,
    Unknown,
}

impl Observation {
    fn birth(self) -> Option<u64> {
        match self {
            Self::Running(started) => Some(started),
            Self::Exited | Self::Unknown => None,
        }
    }
}

fn linux_observation(stat: &str) -> Observation {
    // comm (field 2) may contain whitespace and ')'. State is field 3,
    // starttime is field 22. Zombies still have a PID and starttime.
    let Some((_, rest)) = stat.rsplit_once(')') else {
        return Observation::Unknown;
    };
    let mut fields = rest.split_ascii_whitespace();
    if matches!(fields.next(), Some("Z" | "X" | "x")) {
        return Observation::Exited;
    }
    fields
        .nth(18)
        .and_then(|s| s.parse().ok())
        .map_or(Observation::Unknown, Observation::Running)
}

pub fn linux_start_ticks(stat: &str) -> Option<u64> {
    linux_observation(stat).birth()
}

#[cfg(target_os = "linux")]
fn observe(pid: u32) -> Observation {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => linux_observation(&stat),
        Err(_) => Observation::Unknown,
    }
}

#[cfg(target_os = "macos")]
fn observe(pid: u32) -> Observation {
    let Ok(id) = i32::try_from(pid) else {
        return Observation::Unknown;
    };
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let len = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: libproc receives a writable buffer sized for PROC_PIDTBSDINFO.
    let read =
        unsafe { libc::proc_pidinfo(id, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), len) };
    if read != len {
        return Observation::Unknown;
    }
    // SAFETY: the exact-sized write above initialized the selected record.
    let info = unsafe { info.assume_init() };
    if info.pbi_pid != pid {
        return Observation::Unknown;
    }
    if info.pbi_status == libc::SZOMB {
        return Observation::Exited;
    }
    info.pbi_start_tvsec
        .checked_mul(1_000_000)
        .and_then(|sec| sec.checked_add(info.pbi_start_tvusec))
        .map_or(Observation::Unknown, Observation::Running)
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
fn observe(pid: u32) -> Observation {
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, GetLastError, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        System::Threading::{
            OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE,
        },
    };
    // SAFETY: own the handle until both the birth stamp and nonblocking
    // process-object state have been sampled from that same handle.
    let h = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    if h.is_null() {
        return if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER {
            Observation::Exited
        } else {
            Observation::Unknown
        };
    }
    let time = handle_time(h as isize);
    let wait = unsafe { WaitForSingleObject(h, 0) };
    unsafe { CloseHandle(h) };
    match wait {
        WAIT_OBJECT_0 => Observation::Exited,
        WAIT_TIMEOUT => time.map_or(Observation::Unknown, Observation::Running),
        _ => Observation::Unknown,
    }
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn observe(pid: u32) -> Observation {
    let result = std::process::Command::new("ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .output();
    match result {
        Ok(output) if output.status.success() && !output.stdout.is_empty() => {
            u64::from_str_radix(&tx_engine::sha256_hex(&output.stdout)[..16], 16)
                .map_or(Observation::Unknown, Observation::Running)
        }
        _ => Observation::Unknown,
    }
}

pub fn creation_time(pid: u32) -> Option<u64> {
    observe(pid).birth()
}

/// Treat an inaccessible owner as live. A recycled PID is not the owner.
pub fn may_be_running(pid: u32, started: u64) -> bool {
    match observe(pid) {
        Observation::Running(time) => time == started,
        Observation::Exited => false,
        Observation::Unknown => {
            #[cfg(windows)]
            {
                true
            }
            #[cfg(unix)]
            {
                // Signal zero only checks existence. EPERM does not imply exit.
                let Ok(id) = libc::pid_t::try_from(pid) else {
                    return true;
                };
                id <= 0
                    || unsafe { libc::kill(id, 0) } == 0
                    || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
            }
        }
    }
}

#[test]
fn same_process_only_owns_its_birth_timestamp() {
    let pid = std::process::id();
    let started = creation_time(pid).unwrap();
    assert!(may_be_running(pid, started));
    assert!(!may_be_running(pid, started.wrapping_sub(1)));
}

#[test]
fn exited_or_zombie_linux_records_have_no_live_birth_timestamp() {
    for state in ["Z", "X", "x"] {
        let sample = format!("434 (worker ) pool) {state} {} 98127 10 0", "0 ".repeat(18));
        assert_eq!(linux_start_ticks(&sample), None);
    }
    let valid = format!("434 (worker ) pool) S {} 98127 10 0", "0 ".repeat(18));
    assert_eq!(linux_start_ticks(&valid), Some(98127));
}

#[cfg(windows)]
#[test]
fn exited_windows_owner_is_not_alive_while_its_process_handle_is_open() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetProcessTimes};
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "process_identity::same_process_only_owns_its_birth_timestamp",
        ])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    assert!(child.wait().unwrap().success());
    let mut times = [FILETIME::default(); 4];
    let [start, exit, kernel, user] = &mut times;
    // SAFETY: child owns the process handle, all four output buffers are distinct.
    assert_ne!(
        unsafe { GetProcessTimes(child.as_raw_handle() as _, start, exit, kernel, user) },
        0
    );
    let created = (u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime);
    assert!(!may_be_running(pid, created));
    assert!(creation_time(pid).is_none());
    drop(child);
}
