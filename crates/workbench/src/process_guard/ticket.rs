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

use installer::process_identity::creation_time;
#[cfg(windows)]
pub(super) use installer::process_identity::handle_time;
#[cfg(test)]
pub(super) use installer::process_identity::linux_start_ticks;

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
