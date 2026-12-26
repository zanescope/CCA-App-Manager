//! A close request authorizes one process lifetime at one physical location.
//! A new PID or a restart requires a fresh request, even inside the same root.
use super::{normalize_path_cmp, path_is_inside_or_equal, RunningProcessEntry};
use std::path::{Path, PathBuf};

pub(super) struct ProcessCloseTicket {
    pub(super) root: PathBuf,
    pub(super) process: RunningProcessEntry,
    pub(super) started: u64,
}

impl ProcessCloseTicket {
    pub(super) fn issue(root: &Path, process: &RunningProcessEntry) -> Option<Self> {
        let started = creation_time(process.pid)?;
        let ticket = Self {
            root: root.to_owned(),
            process: process.clone(),
            started,
        };
        ticket.matches(process, Some(started)).then_some(ticket)
    }

    pub(super) fn matches(&self, current: &RunningProcessEntry, observed: Option<u64>) -> bool {
        self.started != 0
            && observed == Some(self.started)
            && &self.process == current
            && current.executable_path.as_deref().is_some_and(|image| {
                path_is_inside_or_equal(&normalize_path_cmp(image), &normalize_path_cmp(&self.root))
            })
    }

    pub(super) fn valid(&self, current: &RunningProcessEntry) -> bool {
        self.process.pid == current.pid && self.matches(current, creation_time(current.pid))
    }
}

#[cfg(any(target_os = "linux", test))]
pub(super) fn linux_start_ticks(stat: &str) -> Option<u64> {
    // comm (field 2) may contain whitespace and ')'. Starttime is field 22.
    stat.rsplit_once(')')?
        .1
        .split_ascii_whitespace()
        .nth(19)?
        .parse()
        .ok()
}

#[cfg(target_os = "linux")]
fn creation_time(pid: u32) -> Option<u64> {
    linux_start_ticks(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

#[cfg(target_os = "macos")]
fn creation_time(pid: u32) -> Option<u64> {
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
pub(super) fn handle_time(handle: isize) -> Option<u64> {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetProcessTimes};
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: the caller holds a live process handle and all four outputs are distinct.
    let ok = unsafe { GetProcessTimes(handle as _, created, exited, kernel, user) };
    (ok != 0).then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

#[cfg(windows)]
pub(super) fn creation_time(pid: u32) -> Option<u64> {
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

// Toolhelp has no creation timestamp. A protected process may deny OpenProcess,
// so read only its kernel start time and PID from the system process snapshot.
// This timestamp alone never authorizes termination. The elevated helper must
// independently validate it along with the exact expected image path.
#[cfg(windows)]
pub(super) fn protected_creation_time(pid: u32) -> Option<u64> {
    use windows_sys::Wdk::System::SystemInformation::{
        NtQuerySystemInformation, SystemProcessInformation,
    };
    use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION as Record;
    let mut capacity: usize = 1024 * 1024;
    while capacity <= 32 * 1024 * 1024 {
        let mut bytes = vec![0u8; capacity];
        let mut length = 0u32;
        // SAFETY: the buffer has capacity writable bytes. We only read scalar
        // fields from checked slices, never follow pointers in the snapshot.
        let status = unsafe {
            NtQuerySystemInformation(
                SystemProcessInformation,
                bytes.as_mut_ptr().cast(),
                capacity as u32,
                &mut length,
            )
        };
        if status as u32 == 0xc0000004 {
            capacity = (capacity * 2).max(length as usize);
            continue;
        }
        if status != 0 {
            return None;
        }
        let mut rest = bytes.get(..length as usize)?;
        loop {
            let row = rest.get(..std::mem::size_of::<Record>())?;
            let at = std::mem::offset_of!(Record, UniqueProcessId);
            let id = usize::from_le_bytes(
                row.get(at..at + std::mem::size_of::<usize>())?
                    .try_into()
                    .ok()?,
            );
            if id == pid as usize {
                // SYSTEM_PROCESS_INFORMATION.CreateTime follows the two u32
                // counters and three 64-bit counters, at byte 32 on both ABIs.
                return Some(u64::from_le_bytes(row.get(32..40)?.try_into().ok()?));
            }
            let next = u32::from_le_bytes(row[..4].try_into().ok()?) as usize;
            if next < row.len() {
                return None;
            }
            rest = rest.get(next..)?;
        }
    }
    None
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn creation_time(pid: u32) -> Option<u64> {
    let output = std::process::Command::new("ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    if !output.status.success() || output.stdout.is_empty() {
        return None;
    }
    u64::from_str_radix(&tx_engine::sha256_hex(&output.stdout)[..16], 16).ok()
}
