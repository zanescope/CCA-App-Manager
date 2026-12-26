//! Rotated JSONL segments. The ledger's sibling lock covers enumeration and publication.
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use chrono::{Datelike, Utc};
use tx_engine::{atomic_replace_file_with_tx_id, AuditRecord};

use super::parse_line;

pub(crate) struct BoundedAuditTail {
    pub bytes_read: usize,
    pub truncated: bool,
    pub starts_on_line_boundary: bool,
    pub buf: Vec<u8>,
}

impl BoundedAuditTail {
    pub(crate) fn complete_lines_slice(&self) -> Option<&[u8]> {
        if !self.truncated || self.starts_on_line_boundary {
            return Some(self.buf.as_slice());
        }
        self.buf
            .iter()
            .position(|&b| b == b'\n')
            .map(|nl| &self.buf[nl + 1..])
    }
}

const REVERSE_BLOCK: usize = 32 * 1024;

pub(super) fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Validate the entire ledger namespace, including already existing leaves.
/// An ordinary looking segment beneath a redirected audit directory is unsafe.
pub(super) fn check_path(path: &Path) -> io::Result<()> {
    tx_engine::checked_path(&std::path::absolute(path)?)
        .map(|_| ())
        .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e.to_string()))
}

/// Derive the segment namespace from the active filename, including its extension.
pub(super) fn archives(active: &Path) -> io::Result<Vec<(u32, u64, PathBuf)>> {
    check_path(active)?;
    let entries = match fs::read_dir(parent(active)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut prefix = OsString::from(active.file_stem().unwrap_or_default());
    prefix.push("-");
    let mut archives = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if path.extension() != active.extension() {
            continue;
        }
        let Some(suffix) = path
            .file_stem()
            .and_then(|s| s.as_encoded_bytes().strip_prefix(prefix.as_encoded_bytes()))
        else {
            continue;
        };
        let Some((month, seq)) = std::str::from_utf8(suffix)
            .ok()
            .and_then(|s| s.split_once('-'))
        else {
            continue;
        };
        if month.len() != 6
            || !month.bytes().all(|b| b.is_ascii_digit())
            || seq.len() < 3
            || !seq.bytes().all(|b| b.is_ascii_digit())
        {
            continue;
        }
        let month = month.parse::<u32>().map_err(io::Error::other)?;
        if seq.len() > 3 && seq.starts_with('0') {
            continue;
        }
        let seq = seq.parse::<u64>().map_err(io::Error::other)?;
        if !(1..=12).contains(&(month % 100)) || seq == 0 {
            continue;
        }
        archives.push((month, seq, path));
    }
    archives.sort_unstable();
    Ok(archives)
}

pub(super) fn rotate(active: &Path) -> io::Result<()> {
    let last = archives(active)?.pop();
    let now = Utc::now();
    let today = now.year() as u32 * 100 + now.month();
    // A clock change must not put a new segment before a previously published one.
    let (month, sequence) = match last {
        Some((month, seq, _)) if month >= today => (
            month,
            seq.checked_add(1)
                .ok_or_else(|| io::Error::other("audit sequence overflow"))?,
        ),
        _ => (today, 1),
    };
    let mut name = OsString::from(active.file_stem().unwrap_or_default());
    name.push(format!("-{month:06}-{sequence:03}"));
    if let Some(ext) = active.extension() {
        name.push(".");
        name.push(ext);
    }
    let next = active.with_file_name(name);
    atomic_replace_file_with_tx_id(active, &next, "audit-rotate")
}

/// Suppress only the torn EOF row of an active segment. Invalid terminated rows are errors.
/// Carry a single reversed line across blocks, including rows larger than a block and UTF-8.
pub(super) fn recent(
    file: &mut (impl Read + Seek),
    active: bool,
    mut visit: impl FnMut(AuditRecord) -> bool,
) -> io::Result<()> {
    let mut cursor = file.seek(SeekFrom::End(0))?;
    let mut block = [0; REVERSE_BLOCK];
    let mut line = Vec::new();
    let mut terminated = !active;
    while cursor != 0 {
        let count = cursor.min(block.len() as u64) as usize;
        cursor -= count as u64;
        file.seek(SeekFrom::Start(cursor))?;
        file.read_exact(&mut block[..count])?;
        for &byte in block[..count].iter().rev() {
            if byte == b'\n' {
                line.reverse();
                if let Some(record) = parse_line(&line, terminated)? {
                    if !visit(record) {
                        return Ok(());
                    }
                }
                line.clear();
                terminated = true;
            } else {
                line.push(byte);
            }
        }
    }
    line.reverse();
    if let Some(record) = parse_line(&line, terminated)? {
        visit(record);
    }
    Ok(())
}

pub(super) fn open_file(path: &Path) -> io::Result<File> {
    check_path(path)?;
    let meta = fs::symlink_metadata(path)?;
    let linked = fs_guard::is_redirect(path, &meta)?;
    if linked || !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected regular audit segment",
        ));
    }
    File::open(path)
}
