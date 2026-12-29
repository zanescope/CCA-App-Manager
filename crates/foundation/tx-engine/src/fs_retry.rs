//! Transient Windows filesystem lock retries (Win32 5/32/33), single-syscall atomic
//! file replacement (`ReplaceFileW` / `MoveFileExW` on Windows, `rename` on Unix),
//! and durable atomic JSON persistence.
//!
//! Inspired by `Wangnov/Codex-App-Manager` (MIT) backoff policy.
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use serde::Serialize;

/// 8-tier backoff delays (ms) for transient Windows Defender / handle locks (Win32 5/32/33).
pub const WINDOWS_FS_RETRY_DELAYS_MS: [u64; 8] = [50, 100, 200, 400, 800, 1_600, 2_500, 5_000];

/// Returns `true` when an `io::Error` represents a transient Windows sharing/access lock
/// (ERROR_ACCESS_DENIED=5, ERROR_SHARING_VIOLATION=32, ERROR_LOCK_VIOLATION=33).
pub fn is_transient_windows_fs_error(err: &io::Error) -> bool {
    matches!(err.raw_os_error(), Some(5 | 32 | 33))
}

/// Retry an I/O closure across transient Windows file-lock errors using exponential backoff.
pub fn retry_transient_fs<T, F>(mut op: F) -> io::Result<T>
where
    F: FnMut() -> io::Result<T>,
{
    retry_transient_fs_with_delays(&WINDOWS_FS_RETRY_DELAYS_MS, &mut op)
}

/// Retry helper with injectable backoff schedule (for fast deterministic tests).
pub fn retry_transient_fs_with_delays<T, F>(delays_ms: &[u64], op: F) -> io::Result<T>
where
    F: FnMut() -> io::Result<T>,
{
    retry_with_checks(delays_ms, op, is_transient_windows_fs_error, |_| true)
}

fn retry_with_checks<T>(
    delays_ms: &[u64],
    mut op: impl FnMut() -> io::Result<T>,
    retryable: impl Fn(&io::Error) -> bool,
    mut recheck: impl FnMut(&io::Error) -> bool,
) -> io::Result<T> {
    let mut attempt = 0usize;
    loop {
        match op() {
            Ok(val) => return Ok(val),
            Err(err) if retryable(&err) && attempt < delays_ms.len() => {
                if delays_ms[attempt] > 0 {
                    thread::sleep(Duration::from_millis(delays_ms[attempt]));
                }
                if !recheck(&err) {
                    return Err(err);
                }
                attempt += 1;
            }
            Err(err) => return Err(err),
        }
    }
}

/// Construct a `tx_id`-scoped sibling path (`<target>.cca.<tx_id>.<ext>`).
pub fn tx_scoped_sibling_path(target: &Path, tx_id: &str, ext: &str) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(format!(".cca.{tx_id}.{ext}"));
    PathBuf::from(os)
}

/// Write raw bytes to `path` and flush OS file buffers (`sync_all`) so power loss
/// cannot leave truncated data in a staged artifact or WAL journal.
pub fn write_synced_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = create_private_file(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    sync_parent(path)
}

fn create_private_file(path: &Path) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        create_synced_directories(parent)?;
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    retry_transient_fs(|| options.open(path))
}

/// Create a new synced file, returning the SHA-256 computed as its contents were copied.
pub fn copy_synced_with_hash(src: &Path, dst: &Path) -> io::Result<String> {
    let input = retry_transient_fs(|| File::open(src))?;
    let mut output = create_private_file(dst)?;
    let hash = crate::hash::copy_and_hash(input, &mut output)?;
    output.sync_all()?;
    sync_parent(dst)?;
    Ok(hash)
}

/// Persist every newly created directory entry in its parent before relying on children.
pub fn create_synced_directories(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        if dir.as_os_str().is_empty() || dir.is_dir() {
            return Ok(());
        }
        if let Some(parent) = dir.parent() {
            create_synced_directories(parent)?;
        }
        match fs::create_dir(dir) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => (),
            Err(e) => return Err(e),
        }
        sync_parent(dir)
    }
    #[cfg(not(unix))]
    fs::create_dir_all(dir)
}

pub fn sync_parent(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        std::fs::File::open(parent)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(target_os = "windows")]
mod win32_atomic {
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    const MOVEFILE_WRITE_THROUGH: u32 = 0x0000_0008;

    #[link(name = "kernel32")]
    extern "system" {
        fn ReplaceFileW(
            lp_replaced_file_name: *const u16,
            lp_replacement_file_name: *const u16,
            lp_backup_file_name: *const u16,
            dw_replace_flags: u32,
            lp_exclude: *mut c_void,
            lp_reserved: *mut c_void,
        ) -> i32;

        fn MoveFileExW(
            lp_existing_file_name: *const u16,
            lp_new_file_name: *const u16,
            dw_flags: u32,
        ) -> i32;
    }

    // Win32 APIs otherwise impose MAX_PATH even when Rust's filesystem APIs accept the
    // same path. Canonicalize the existing parent, without probing the destination file.
    fn to_wide_null(path: &Path) -> io::Result<Vec<u16>> {
        let absolute = std::path::absolute(path)?;
        let parent = absolute
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "file has no parent"))?;
        let name = absolute
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "file has no name"))?;
        let full = parent.canonicalize()?.join(name);
        let mut wide: Vec<_> = full.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "NUL in file path",
            ));
        }
        wide.push(0);
        Ok(wide)
    }

    /// Single-call atomic replacement on Windows NTFS without ever creating a gap where
    /// `dst` does not exist on disk:
    /// - When `dst` exists: calls `ReplaceFileW` (single kernel replacement preserving ACLs & metadata).
    /// - When the target is missing: publish without replacing a concurrent creator.
    pub fn atomic_replace(src_tmp: &Path, dst: &Path) -> io::Result<()> {
        replace_with(
            src_tmp,
            dst,
            &super::WINDOWS_FS_RETRY_DELAYS_MS,
            replace_once,
        )
    }

    pub(super) fn replace_with(
        src: &Path,
        dst: &Path,
        delays: &[u64],
        mut replace: impl FnMut(&Path, &Path) -> io::Result<()>,
    ) -> io::Result<()> {
        // ERROR_UNABLE_TO_REMOVE_REPLACED leaves both names intact.
        // 1176/1177 can have already moved one of the files and must go
        // straight to recovery. Never extend unrelated operations' retries.
        const REMOVE_FAILED: i32 = 1175;
        let observe = || {
            Some((
                fs_guard::replacement_stamp(dst).ok()?,
                fs_guard::replacement_stamp(src).ok()?,
            ))
        };
        let original = observe();
        let mut verify_pair = false;
        super::retry_with_checks(
            delays,
            || replace(src, dst),
            |err| {
                super::is_transient_windows_fs_error(err)
                    || (err.raw_os_error() == Some(REMOVE_FAILED) && original.is_some())
            },
            |err| {
                verify_pair |= err.raw_os_error() == Some(REMOVE_FAILED);
                !verify_pair || observe() == original
            },
        )
    }

    fn replace_once(src_tmp: &Path, dst: &Path) -> io::Result<()> {
        let src_w = to_wide_null(src_tmp)?;
        let dst_w = to_wide_null(dst)?;

        // SAFETY: Both pointers are valid NUL-terminated UTF-16 buffers.
        let ok = unsafe {
            ReplaceFileW(
                dst_w.as_ptr(),
                src_w.as_ptr(),
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        const ERROR_FILE_NOT_FOUND: i32 = 2;
        if error.raw_os_error() != Some(ERROR_FILE_NOT_FOUND) {
            return Err(error);
        }
        move_new(src_tmp, dst)
    }

    pub fn move_new(src_tmp: &Path, dst: &Path) -> io::Result<()> {
        let src_w = to_wide_null(src_tmp)?;
        let dst_w = to_wide_null(dst)?;
        // SAFETY: Both pointers are valid null-terminated UTF-16 buffers living across the call.
        let ok = unsafe { MoveFileExW(src_w.as_ptr(), dst_w.as_ptr(), MOVEFILE_WRITE_THROUGH) };
        if ok != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

/// Atomically replace `dst` with staged sibling `src_tmp` in a single OS operation so
/// crashing at any point NEVER leaves `dst` missing from disk.
/// - Windows: `ReplaceFileW` / `MoveFileExW(MOVEFILE_WRITE_THROUGH)`
///   with bounded retries for locks and an intact file pair on error 1175.
/// - Unix/macOS: atomic `rename(2)`.
pub fn atomic_replace_file_with_tx_id(src_tmp: &Path, dst: &Path, _tx_id: &str) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        win32_atomic::atomic_replace(src_tmp, dst)
    }

    #[cfg(not(target_os = "windows"))]
    {
        #[cfg(unix)]
        match fs::metadata(dst) {
            Ok(meta) => {
                let staged = std::fs::File::open(src_tmp)?;
                staged.set_permissions(meta.permissions())?;
                staged.sync_all()?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        retry_transient_fs(|| fs::rename(src_tmp, dst))?;
        sync_parent(dst)
    }
}

/// Publish an immutable sibling without replacing a file another caller already installed.
pub fn publish_new(src: &Path, dst: &Path) -> io::Result<()> {
    #[cfg(windows)]
    return retry_transient_fs(|| win32_atomic::move_new(src, dst));

    #[cfg(not(windows))]
    {
        fs::hard_link(src, dst)?;
        sync_parent(dst)
    }
}

/// Move a completed directory under the installation lock. Persist both directory entries.
pub(crate) fn archive_directory(src: &Path, dst: &Path) -> io::Result<()> {
    #[cfg(windows)]
    return retry_transient_fs(|| win32_atomic::move_new(src, dst));
    #[cfg(not(windows))]
    {
        retry_transient_fs(|| fs::rename(src, dst))?;
        sync_parent(dst)?;
        sync_parent(src)
    }
}

/// Durable atomic JSON writer (`write_synced_bytes` to `<path>.cca.<tag>.tmp` then single-op atomic swap).
pub fn write_atomic_json<T: Serialize>(path: &Path, value: &T, tag: &str) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let tmp = tx_scoped_sibling_path(path, tag, "tmp");
    // Unlink a previous crashed writer's staging name rather than truncating its inode.
    match retry_transient_fs(|| fs::remove_file(&tmp)) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    write_synced_bytes(&tmp, &bytes)?;
    if let Err(err) = atomic_replace_file_with_tx_id(&tmp, path, tag) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn atomic_replacement_keeps_launcher_mode_and_stages_privately() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("cca-fs-mode-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let existing = dir.join("launcher");
        let staged = dir.join("staged");
        fs::write(&existing, b"old").unwrap();
        fs::set_permissions(&existing, fs::Permissions::from_mode(0o751)).unwrap();
        write_synced_bytes(&staged, b"new").unwrap();
        assert_eq!(
            fs::metadata(&staged).unwrap().permissions().mode() & 0o077,
            0
        );
        atomic_replace_file_with_tx_id(&staged, &existing, "tx-perm").unwrap();
        assert_eq!(
            fs::metadata(&existing).unwrap().permissions().mode() & 0o777,
            0o751
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn long_windows_targets_use_the_same_create_and_replace_protocol() {
        let base = std::env::temp_dir().join(crate::next_tx_id("cca-replace"));
        let mut dir = base.clone();
        while dir.as_os_str().len() < 280 {
            dir.push("application-directory")
        }
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("file");
        for bytes in [b"first".as_slice(), b"second".as_slice()] {
            let stage = dir.join("candidate");
            write_synced_bytes(&stage, bytes).unwrap();
            atomic_replace_file_with_tx_id(&stage, &target, "test").unwrap();
            assert_eq!(fs::read(&target).unwrap(), bytes);
        }
        let missing = dir.join("missing");
        assert!(atomic_replace_file_with_tx_id(&missing, &target, "test").is_err());
        assert_eq!(fs::read(target).unwrap(), b"second");
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn retry_replacement_only_for_an_intact_pair_and_bounded_attempts() {
        let base = std::env::temp_dir().join(crate::next_tx_id("cca-win-replace-retry"));
        fs::create_dir(&base).unwrap();
        let src = base.join("staged");
        let dst = base.join("live");
        assert!(!is_transient_windows_fs_error(
            &io::Error::from_raw_os_error(1175)
        ));
        for (code, expected) in [(1176, 1), (1177, 1), (1175, 3)] {
            fs::write(&src, b"new").unwrap();
            fs::write(&dst, b"old").unwrap();
            let mut calls = 0;
            let result = win32_atomic::replace_with(&src, &dst, &[0, 0], |_, _| {
                calls += 1;
                Err(io::Error::from_raw_os_error(code))
            });
            assert_eq!(result.unwrap_err().raw_os_error(), Some(code));
            assert_eq!(calls, expected, "{code}");
            assert_eq!(fs::read(&dst).unwrap(), b"old");
            assert_eq!(fs::read(&src).unwrap(), b"new");
        }
        for target in [&src, &dst] {
            let mut calls = 0;
            let failed = win32_atomic::replace_with(&src, &dst, &[0, 0], |_, _| {
                calls += 1;
                if calls == 1 {
                    fs::rename(target, base.join("prior")).unwrap();
                    fs::write(target, b"own").unwrap();
                }
                Err(io::Error::from_raw_os_error(1175))
            });
            assert_eq!(failed.unwrap_err().raw_os_error(), Some(1175));
            assert_eq!(calls, 1);
            assert_eq!(fs::read(target).unwrap(), b"own");
            fs::remove_file(target).unwrap();
            fs::rename(base.join("prior"), target).unwrap();
        }
        let mut calls = 0;
        let error = win32_atomic::replace_with(&src, &dst, &[0], |_, _| {
            calls += 1;
            fs::write(&dst, b"edited by another writer").unwrap();
            Err(io::Error::from_raw_os_error(1175))
        })
        .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(1175));
        assert_eq!(calls, 1);
        assert_eq!(fs::read(&dst).unwrap(), b"edited by another writer");
        let mut calls = 0;
        win32_atomic::replace_with(&src, &dst, &[0], |from, to| {
            calls += 1;
            if calls == 1 {
                return Err(io::Error::from_raw_os_error(1175));
            }
            win32_atomic::atomic_replace(from, to)
        })
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(fs::read(&dst).unwrap(), b"new");
        assert!(!src.exists());
        fs::remove_file(dst).unwrap();
        fs::remove_dir(base).unwrap();
    }

    #[test]
    fn retry_succeeds_after_transient_win32_lock_errors() {
        let mut calls = 0usize;
        let result = retry_transient_fs_with_delays(&[0, 0, 0], || {
            calls += 1;
            if calls < 3 {
                Err(io::Error::from_raw_os_error(32))
            } else {
                Ok("ok")
            }
        });
        assert_eq!(result.unwrap(), "ok");
        assert_eq!(calls, 3);
    }

    #[test]
    fn atomic_replace_replaces_existing_and_creates_new_without_prev_gap() {
        let dir = std::env::temp_dir().join("cca_m1_fs_retry_atomic_win32_test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // Case 1: dst does not exist yet
        let new_dst = dir.join("brand_new.bin");
        let tmp1 = tx_scoped_sibling_path(&new_dst, "tx-1", "tmp");
        write_synced_bytes(&tmp1, b"created-content").unwrap();
        atomic_replace_file_with_tx_id(&tmp1, &new_dst, "tx-1").unwrap();
        assert_eq!(fs::read(&new_dst).unwrap(), b"created-content");
        assert!(!tmp1.exists());

        // Case 2: dst already exists (single kernel ReplaceFileW swap, no `.prev` file created)
        let tmp2 = tx_scoped_sibling_path(&new_dst, "tx-2", "tmp");
        write_synced_bytes(&tmp2, b"replaced-content").unwrap();
        atomic_replace_file_with_tx_id(&tmp2, &new_dst, "tx-2").unwrap();
        assert_eq!(fs::read(&new_dst).unwrap(), b"replaced-content");
        assert!(!tmp2.exists());
        assert!(!tx_scoped_sibling_path(&new_dst, "tx-2", "prev").exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
