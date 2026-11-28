//! Real two-independent-OS-process integration test verifying:
//! 1. Kernel-enforced cross-process, cross-flavor `TargetLockGuard` mutual exclusion (`LockFileEx` / `flock`)
//!    between two distinct OS PIDs, including human-readable owner metadata diagnostics and clean release on exit.
//! 2. Cross-process crash handover: Process A (`community`) commits via `ReplaceFileW` and exits at
//!    `CrashPoint::AfterTerminalBeforeAudit`; Process B (`custom-edition`) acquires the lock, re-reads
//!    the shared journal, preserves Process A's committed files, syncs `BackupSet.last_patched_files`,
//!    writes idempotent per-file JSONL audit records, and cleans temporary artifacts.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use asar_core::AsarPatchSpec;
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use asar_core::fixture::{build_synthetic_electron_exe, snapshot_dir_sha256, AsarFixtureBuilder};
use electron_state::{
    classify_install_baseline, discover_pending_journals_readonly, execute_versioned_asar_patch,
    reread_and_finalize_under_lock, AuditRecord, AuditSink, ConservativeDefaultSignatureVerifier,
    CrashPoint, InstallBaselineState, InstallTargetFiles, SharedStateRoot, TxState,
};
use tx_engine::TxError;

struct JsonlFileAuditSink {
    path: PathBuf,
    seen: Mutex<HashSet<(String, String, String)>>,
}

impl JsonlFileAuditSink {
    fn open(path: PathBuf) -> Self {
        let mut seen = HashSet::new();
        if let Ok(content) = fs::read_to_string(&path) {
            for line in content.lines() {
                if let Ok(rec) = serde_json::from_str::<AuditRecord>(line.trim()) {
                    if let Some(tid) = rec.tx_id {
                        seen.insert((tid, rec.action, rec.target_path));
                    }
                }
            }
        }
        Self {
            path,
            seen: Mutex::new(seen),
        }
    }

    fn read_all(&self) -> Vec<AuditRecord> {
        fs::read_to_string(&self.path)
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str::<AuditRecord>(l).unwrap())
            .collect()
    }
}

impl AuditSink for JsonlFileAuditSink {
    fn append_idempotent(&self, record: AuditRecord) -> Result<(), String> {
        let mut seen = self.seen.lock().unwrap();
        if let Some(ref tid) = record.tx_id {
            let key = (
                tid.clone(),
                record.action.clone(),
                record.target_path.clone(),
            );
            if seen.contains(&key) {
                return Ok(());
            }
            seen.insert(key);
        }
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let line = serde_json::to_string(&record).map_err(|e| e.to_string())?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|e| e.to_string())?;
        writeln!(file, "{line}").map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        Ok(())
    }
}

fn setup_app(root: &Path) -> InstallTargetFiles {
    let asar_path = root.join("resources").join("app.asar");
    let exe_path = root.join("App.exe");
    let mut b = AsarFixtureBuilder::new();
    b.with_package_version("mp-demo", "1.0.0")
        .add_text("dist/main.js", "const s = 'Hello';")
        .add_unpacked_file("native/addon.node", vec![7, 8, 9]);
    let hdr = b.write_to_disk(&asar_path).unwrap();
    fs::write(
        &exe_path,
        build_synthetic_electron_exe(&[("app.asar", &hdr)]),
    )
    .unwrap();

    InstallTargetFiles {
        app: "demo".into(),
        install_root: root.to_path_buf(),
        primary_asar: asar_path,
        secondary_asar: None,
        exe_path: Some(exe_path),
        explicit_app_version: None,
    }
}

/// Child helper 1: acquires `TargetLockGuard`, publishes its OS PID, waits for parent release signal.
#[test]
#[ignore]
fn child_hold_lock_and_wait() {
    let shared_dir = PathBuf::from(std::env::var("CCA_MP_SHARED_DIR").unwrap());
    let app_root = PathBuf::from(std::env::var("CCA_MP_APP_ROOT").unwrap());
    let ready_file = PathBuf::from(std::env::var("CCA_MP_READY_FILE").unwrap());
    let release_file = PathBuf::from(std::env::var("CCA_MP_RELEASE_FILE").unwrap());

    let shared = SharedStateRoot::with_base_dir(shared_dir);
    let _guard = shared
        .try_acquire_lock(&app_root, "community", "tx-mp-hold", "localize")
        .expect("child process should acquire OS target lock");

    let ready_tmp = ready_file.with_extension("tmp");
    fs::write(&ready_tmp, std::process::id().to_string()).unwrap();
    fs::rename(&ready_tmp, &ready_file).unwrap();

    let deadline = Instant::now() + Duration::from_secs(15);
    while !release_file.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    // Lock releases automatically when `_guard` drops and child process exits.
}

/// Child helper 2: commits a real 2-file versioned ASAR+EXE patch as flavor `community`
/// and aborts immediately after persisting `COMMITTED` (before audit & temp cleanup).
#[test]
#[ignore]
fn child_commit_then_crash_before_audit() {
    let shared_dir = PathBuf::from(std::env::var("CCA_MP_SHARED_DIR").unwrap());
    let app_root = PathBuf::from(std::env::var("CCA_MP_APP_ROOT").unwrap());
    let audit_file = PathBuf::from(std::env::var("CCA_MP_AUDIT_FILE").unwrap());

    let target = InstallTargetFiles {
        app: "demo".into(),
        install_root: app_root.clone(),
        primary_asar: app_root.join("resources").join("app.asar"),
        secondary_asar: None,
        exe_path: Some(app_root.join("App.exe")),
        explicit_app_version: None,
    };
    let shared = SharedStateRoot::with_base_dir(shared_dir);
    let audit = JsonlFileAuditSink::open(audit_file.clone());
    let sig = ConservativeDefaultSignatureVerifier;

    let mut spec = AsarPatchSpec::new();
    spec.replace("dist/main.js", "const s = '你好';".as_bytes().to_vec());

    let lock = shared
        .try_acquire_lock(&app_root, "community", "tx-mp-crash-commit", "localize")
        .expect("child 2 should acquire OS lock");
    let err = tx_engine::fault_injection::with(CrashPoint::AfterTerminalBeforeAudit, || {
        execute_versioned_asar_patch(
            &lock,
            &target,
            &spec,
            None,
            &[],
            "tx-mp-crash-commit",
            "community",
            "cross-process commit crash test",
            &sig,
            &audit,
        )
    })
    .unwrap_err();
    assert!(err.to_string().contains("AfterTerminalBeforeAudit"));
    assert!(!audit_file.exists(), "child must exit BEFORE writing audit");
}

#[test]
fn two_independent_os_processes_enforce_target_lock_and_cross_process_crash_handover() {
    let base = std::env::temp_dir().join(format!(
        "cca_m1_real_multiprocess_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&base);
    let shared_dir = base.join("shared_state");
    let app_lock_root = base.join("app_lock");
    fs::create_dir_all(&app_lock_root).unwrap();

    let ready_file = base.join("child.ready");
    let release_file = base.join("child.release");
    let current_exe = std::env::current_exe().expect("locate integration test binary");

    // --- Part 1: Real OS-level cross-PID mutual exclusion ---
    let mut child = Command::new(&current_exe)
        .args([
            "--exact",
            "child_hold_lock_and_wait",
            "--ignored",
            "--nocapture",
        ])
        .env("CCA_MP_SHARED_DIR", &shared_dir)
        .env("CCA_MP_APP_ROOT", &app_lock_root)
        .env("CCA_MP_READY_FILE", &ready_file)
        .env("CCA_MP_RELEASE_FILE", &release_file)
        .spawn()
        .expect("spawn child lock holder process");

    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready_file.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        ready_file.exists(),
        "child lock holder did not signal ready in time"
    );

    let child_pid: u32 = fs::read_to_string(&ready_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_ne!(
        child_pid,
        std::process::id(),
        "test must run across two genuinely distinct OS processes"
    );

    let shared = SharedStateRoot::with_base_dir(shared_dir.clone());
    let lock_err = shared
        .try_acquire_lock(&app_lock_root, "custom-edition", "tx-parent", "restore")
        .err()
        .expect("parent OS process MUST be blocked by child's kernel TargetLock");
    match lock_err {
        TxError::TargetLocked { owner } => {
            assert!(
                owner.contains(&child_pid.to_string()),
                "owner info should include child PID {child_pid}, got: {owner}"
            );
            assert!(
                owner.contains("community"),
                "owner info should include flavor: {owner}"
            );
            assert!(
                owner.contains("tx-mp-hold"),
                "owner info should include tx_id: {owner}"
            );
        }
        other => panic!("expected TargetLocked across OS processes, got: {other}"),
    }

    // Signal child to release lock and exit -> parent MUST acquire lock cleanly afterward.
    fs::write(&release_file, b"go").unwrap();
    let status = child.wait().expect("wait for child lock holder");
    assert!(status.success(), "child lock holder exited with {status}");

    let parent_guard = shared
        .try_acquire_lock(&app_lock_root, "custom-edition", "tx-parent-ok", "restore")
        .expect("parent process should acquire OS lock once child exits");
    drop(parent_guard);

    // --- Part 2: Cross-process post-terminal crash handover (Process A -> Process B) ---
    let app_handover = base.join("app_handover");
    let target = setup_app(&app_handover);
    let orig_snap = snapshot_dir_sha256(&app_handover, false).unwrap();
    let audit_file = base.join("audit").join("audit.jsonl");

    let child2_status = Command::new(&current_exe)
        .args([
            "--exact",
            "child_commit_then_crash_before_audit",
            "--ignored",
            "--nocapture",
        ])
        .env("CCA_MP_SHARED_DIR", &shared_dir)
        .env("CCA_MP_APP_ROOT", &app_handover)
        .env("CCA_MP_AUDIT_FILE", &audit_file)
        .status()
        .expect("run child crash-commit process");
    assert!(child2_status.success(), "child crash-commit helper failed");

    // Verify child already swapped live files atomically and left an unfinalized COMMITTED journal.
    let committed_snap = snapshot_dir_sha256(&app_handover, false).unwrap();
    assert_ne!(orig_snap, committed_snap);

    let (_, state_dir) = shared.install_dir_for(&app_handover).unwrap();
    let pending = discover_pending_journals_readonly(&state_dir).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].tx_id, "tx-mp-crash-commit");
    assert_eq!(pending[0].state, TxState::Committed);
    assert!(!pending[0].audit_committed);
    assert!(!pending[0].temp_cleaned);

    // Process B (this parent process, flavor `custom-edition`) acquires OS lock and finalizes cleanly!
    let audit_sink = JsonlFileAuditSink::open(audit_file.clone());
    {
        let lock_b = shared
            .try_acquire_lock(&app_handover, "custom-edition", "boot-parent-1", "inspect")
            .unwrap();
        let summary = reread_and_finalize_under_lock(&lock_b, &audit_sink).unwrap();
        assert_eq!(
            summary.finalized_terminal_tx_ids,
            vec!["tx-mp-crash-commit"]
        );
        assert!(summary.unresolved_journals.is_empty());

        // BackupSet.last_patched_files was synced by Process B -> baseline is cleanly PatchedByCca!
        let cls = classify_install_baseline(
            &target,
            &lock_b.backups_dir(),
            &ConservativeDefaultSignatureVerifier,
        )
        .unwrap();
        assert_eq!(cls.state, InstallBaselineState::PatchedByCca);
    }

    // Live files preserved byte-for-byte; preimages cleaned; audit has one transaction record with both file hashes!
    assert_eq!(
        committed_snap,
        snapshot_dir_sha256(&app_handover, false).unwrap()
    );
    assert!(!state_dir
        .join("tx")
        .join("tx-mp-crash-commit")
        .join("preimages")
        .exists());
    let records = audit_sink.read_all();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].files.len(), 2);
    assert!(records[0]
        .files
        .iter()
        .any(|r| r.target_path.ends_with("app.asar")));
    assert!(records[0]
        .files
        .iter()
        .any(|r| r.target_path.ends_with("App.exe")));

    // Second restart under Process B -> idempotent no-op, STILL one audit record!
    let audit_sink_reopened = JsonlFileAuditSink::open(audit_file);
    {
        let lock_b2 = shared
            .try_acquire_lock(&app_handover, "custom-edition", "boot-parent-2", "inspect")
            .unwrap();
        let summary2 = reread_and_finalize_under_lock(&lock_b2, &audit_sink_reopened).unwrap();
        assert!(summary2.finalized_terminal_tx_ids.is_empty());
        assert!(summary2.unresolved_journals.is_empty());
    }
    assert_eq!(audit_sink_reopened.read_all().len(), 1);
    assert_eq!(
        committed_snap,
        snapshot_dir_sha256(&app_handover, false).unwrap()
    );

    let _ = fs::remove_dir_all(&base);
}
