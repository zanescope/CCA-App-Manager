//! Suite E offline regression tests for `crates/engines/installer`:
//! - ZIP security (Zip Slip, Unix symlink entry, CRC-32 corruption, zip-bomb cap)
//! - E3 & E5: Standalone CLI binary install / upgrade / uninstall & shared user PATH refcounting
//! - E4: Pre-creation target lock contention & native installer lost-exit-status reconciliation
//! - E6: Tiered L1-L4 safe uninstall preview/execution, L4 second confirmation, & symlink/junction escape rejection
//! - E7: Two-generation directory publish crash recovery (roll-forward & roll-back)
//! - E8: CatalogManifest vs download mirror trust separation
//!
//! Zero host mutation, zero network sockets (runs completely inside sandbox).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use installer::{
    build_uninstall_plan, build_zip_from_files, compute_dir_tree_fingerprint,
    execute_uninstall_plan, execute_uninstall_plan_with_fault, extract_zip_bytes_safely,
    get_managed_install, install_or_upgrade_cli_binary, list_managed_installs,
    publish_portable_zip_install, recover_interrupted_dir_publish_under_lock,
    run_or_reconcile_native_installer, uninstall_managed_cli, verify_and_parse_manifest,
    CatalogAppEntry, CatalogAppKind, CatalogManifest, CatalogSource, CatalogTrustPolicy,
    DirPublishFault, ExtractLimits, FilePathEnvStore, InstallerError, InstallerKind,
    ManifestProvenance, NativeExecOutcome, NativeInstallResolution, NativeInstallerDriver,
    NativeInstallerIntent, NativeIntentState, PathEnvStore, UninstallFault, UninstallSelection,
};
use tx_engine::{sha256_hex, AuditRecord, AuditSink, SharedStateRoot};

struct MemoryAuditSink {
    records: Mutex<Vec<AuditRecord>>,
}

impl MemoryAuditSink {
    fn new() -> Self {
        Self {
            records: Mutex::new(Vec::new()),
        }
    }
    fn snapshot(&self) -> Vec<AuditRecord> {
        self.records.lock().unwrap().clone()
    }
}

impl AuditSink for MemoryAuditSink {
    fn append_idempotent(&self, record: AuditRecord) -> std::result::Result<(), String> {
        let mut guard = self.records.lock().unwrap();
        if let Some(ref tx_id) = record.tx_id {
            if guard
                .iter()
                .any(|r| r.tx_id.as_deref() == Some(tx_id.as_str()) && r.action == record.action)
            {
                return Ok(());
            }
        }
        guard.push(record);
        Ok(())
    }
}

fn zip_from_pairs(pairs: &[(&str, &[u8])]) -> Vec<u8> {
    let mut map = BTreeMap::new();
    for (k, v) in pairs {
        map.insert((*k).to_string(), v.to_vec());
    }
    build_zip_from_files(&map).unwrap()
}

fn fresh_temp_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cca-{prefix}-{}-{}",
        std::process::id(),
        chrono::Utc::now()
            .timestamp_nanos_opt()
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis() * 1_000_000)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Craft a raw single-entry STORED ZIP with custom filename and Unix external file attributes
/// (for testing Zip Slip and Unix `S_IFLNK` symlink rejection).
fn build_raw_single_entry_zip(name: &str, payload: &[u8], unix_mode: u32) -> Vec<u8> {
    let name_bytes = name.as_bytes();
    let crc = crc32fast::hash(payload);
    let len = payload.len() as u32;
    let mut out = Vec::new();
    // Local file header
    out.extend_from_slice(&0x04034b50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // STORED
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(name_bytes);
    out.extend_from_slice(payload);

    let cd_offset = out.len() as u32;
    // Central directory header
    out.extend_from_slice(&0x02014b50u32.to_le_bytes());
    out.extend_from_slice(&((3u16 << 8) | 20u16).to_le_bytes()); // version made by: Unix (3)
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(unix_mode << 16).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(name_bytes);
    let cd_size = out.len() as u32 - cd_offset;

    // End of central directory
    out.extend_from_slice(&0x06054b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

struct MockNativeDriver {
    installed_version: Mutex<Option<String>>,
    invocations: AtomicUsize,
    fail_next_queries: Mutex<usize>,
    next_outcome: Mutex<NativeExecOutcome>,
}

impl NativeInstallerDriver for MockNativeDriver {
    fn query_installed_version(&self, _product_id: &str) -> installer::Result<Option<String>> {
        let mut fail_count = self.fail_next_queries.lock().unwrap();
        if *fail_count > 0 {
            *fail_count -= 1;
            return Err(InstallerError::PreconditionFailed(
                "simulated transient OS version query failure".into(),
            ));
        }
        Ok(self.installed_version.lock().unwrap().clone())
    }

    fn run_installer(
        &self,
        _installer_path: &Path,
        _product_id: &str,
        expected_version: &str,
    ) -> installer::Result<NativeExecOutcome> {
        self.invocations.fetch_add(1, Ordering::SeqCst);
        let outcome = *self.next_outcome.lock().unwrap();
        // Simulate installer succeeding on the OS side even when CCA crashes and loses exit status!
        if matches!(
            outcome,
            NativeExecOutcome::Succeeded | NativeExecOutcome::LostExitStatus
        ) {
            *self.installed_version.lock().unwrap() = Some(expected_version.to_string());
        }
        Ok(outcome)
    }

    fn run_uninstaller(&self, _product_id: &str) -> installer::Result<NativeExecOutcome> {
        *self.installed_version.lock().unwrap() = None;
        Ok(NativeExecOutcome::Succeeded)
    }
}

/// Append a ZIP archive comment to the End-Of-Central-Directory (EOCD) record of a ZIP buffer
/// created with a 0-byte comment, producing a distinct package SHA-256 with identical extracted files.
fn append_zip_archive_comment(zip_bytes: &[u8], comment: &[u8]) -> Vec<u8> {
    assert!(zip_bytes.len() >= 22);
    let eocd_pos = zip_bytes.len() - 22;
    assert_eq!(
        &zip_bytes[eocd_pos..eocd_pos + 4],
        &[0x50, 0x4b, 0x05, 0x06]
    );
    assert_eq!(&zip_bytes[eocd_pos + 20..eocd_pos + 22], &[0, 0]);
    let mut out = zip_bytes.to_vec();
    let len_bytes = (comment.len() as u16).to_le_bytes();
    out[eocd_pos + 20] = len_bytes[0];
    out[eocd_pos + 21] = len_bytes[1];
    out.extend_from_slice(comment);
    out
}

#[cfg(windows)]
fn spawn_one_shot_named_pipe(payload: Vec<u8>) -> (String, std::thread::JoinHandle<()>) {
    use std::ffi::c_void;
    use std::sync::mpsc;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateNamedPipeW(
            lp_name: *const u16,
            dw_open_mode: u32,
            dw_pipe_mode: u32,
            n_max_instances: u32,
            n_out_buffer_size: u32,
            n_in_buffer_size: u32,
            n_default_time_out: u32,
            lp_security_attributes: *mut c_void,
        ) -> *mut c_void;
        fn ConnectNamedPipe(h_named_pipe: *mut c_void, lp_overlapped: *mut c_void) -> i32;
        fn WriteFile(
            h_file: *mut c_void,
            lp_buffer: *const u8,
            n_number_of_bytes_to_write: u32,
            lp_number_of_bytes_written: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> i32;
        fn FlushFileBuffers(h_file: *mut c_void) -> i32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
        fn GetLastError() -> u32;
    }

    const PIPE_ACCESS_OUTBOUND: u32 = 0x0000_0002;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const INVALID_HANDLE_VALUE: *mut c_void = (-1isize) as *mut c_void;
    const ERROR_PIPE_CONNECTED: u32 = 535;

    let pipe_name = format!(
        r"\\.\pipe\cca-cli-single-read-{}-{}",
        std::process::id(),
        chrono::Utc::now()
            .timestamp_nanos_opt()
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis() * 1_000_000)
    );
    let pipe_name_bg = pipe_name.clone();
    let (ready_tx, ready_rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        let wide: Vec<u16> = pipe_name_bg
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let h = CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_OUTBOUND,
                PIPE_TYPE_BYTE | PIPE_WAIT,
                1,
                4096,
                4096,
                0,
                std::ptr::null_mut(),
            );
            assert_ne!(h, INVALID_HANDLE_VALUE, "CreateNamedPipeW failed");
            ready_tx.send(()).unwrap();
            let connected = ConnectNamedPipe(h, std::ptr::null_mut()) != 0
                || GetLastError() == ERROR_PIPE_CONNECTED;
            assert!(connected, "ConnectNamedPipe failed");
            let mut written: u32 = 0;
            let ok = WriteFile(
                h,
                payload.as_ptr(),
                payload.len() as u32,
                &mut written,
                std::ptr::null_mut(),
            );
            assert!(ok != 0 && written as usize == payload.len());
            let _ = FlushFileBuffers(h);
            // CloseHandle without DisconnectNamedPipe delivers clean EOF (ERROR_BROKEN_PIPE) to reader.
            let _ = CloseHandle(h);
        }
    });
    ready_rx.recv().unwrap();
    (pipe_name, handle)
}

#[path = "suite_e_offline/archives.rs"]
mod archives;
#[path = "suite_e_offline/cli_native.rs"]
mod cli_native;
#[path = "suite_e_offline/publication.rs"]
mod publication;
#[path = "suite_e_offline/uninstall.rs"]
mod uninstall;
