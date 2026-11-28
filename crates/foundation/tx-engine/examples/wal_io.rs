//! Measure full WAL transactions on Windows with 32, 16 and 4 MiB targets.
//! Run each mode in a fresh process, e.g.
//! `cargo run --release -p tx-engine --example wal_io -- bytes` or `-- tempfile`.
//! GetProcessIoCounters measures logical process I/O, including WAL metadata.
//! Setup, input hashing, lock acquisition and fixture cleanup are outside the counters.
//! SPDX-License-Identifier: AGPL-3.0-only

#[cfg(windows)]
mod windows {
    use std::{
        collections::BTreeMap, error::Error, ffi::c_void, fs, io, path::Path, time::SystemTime,
    };
    use tx_engine::{
        sha256_hex, AuditRecord, AuditSink, SharedStateRoot, StagedFileWrite, StagedPayload,
        TxRequest,
    };

    #[derive(Default)]
    #[repr(C)]
    struct IoCounters {
        read_ops: u64,
        write_ops: u64,
        other_ops: u64,
        read_bytes: u64,
        write_bytes: u64,
        other_bytes: u64,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetProcessIoCounters(process: *mut c_void, counters: *mut IoCounters) -> i32;
    }

    fn counters() -> io::Result<IoCounters> {
        let mut counters = IoCounters::default();
        // SAFETY: The pseudo-handle is valid for this process and the caller
        // provides a writable IO_COUNTERS with the Win32 field order and sizes.
        if unsafe { GetProcessIoCounters(GetCurrentProcess(), &mut counters) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(counters)
    }

    struct Audit;
    impl AuditSink for Audit {
        fn append_idempotent(&self, _: AuditRecord) -> Result<(), String> {
            Ok(())
        }
    }

    fn measure(root: &Path, mode: &str) -> Result<(), Box<dyn Error>> {
        let install = root.join("app");
        fs::create_dir(&install)?;
        let shared = SharedStateRoot::with_base_dir(root.join("state"));
        let guard = shared.try_acquire_lock(&install, "bench", "io", "patch")?;
        let mut writes = Vec::new();
        let mut pins = BTreeMap::new();
        for (i, mib) in [32, 16, 4].into_iter().enumerate() {
            let role = format!("role{i}");
            let target_path = install.join(&role);
            fs::write(&target_path, vec![b'A'; mib * 1024 * 1024])?;
            let data = vec![b'B'; mib * 1024 * 1024];
            pins.insert(role.clone(), sha256_hex(&data));
            let payload = if mode == "tempfile" {
                let input = root.join(format!("input{i}"));
                fs::write(&input, data)?;
                StagedPayload::TempFile(input)
            } else {
                StagedPayload::Bytes(data)
            };
            writes.push(StagedFileWrite {
                role,
                target_path,
                payload: Some(payload),
            });
        }
        let before = counters()?;
        TxRequest::new("io", "demo", "localize", "bench", &writes)
            .expected_outputs(&pins)
            .execute(&guard, &Audit)?;
        let after = counters()?;
        println!(
            "{}",
            serde_json::json!({
                "mode": mode,
                "fixtureMiB": 52,
                "readBytes": after.read_bytes - before.read_bytes,
                "writeBytes": after.write_bytes - before.write_bytes,
                "readOps": after.read_ops - before.read_ops,
                "writeOps": after.write_ops - before.write_ops,
            })
        );
        Ok(())
    }

    pub fn run() -> Result<(), Box<dyn Error>> {
        let mode = std::env::args().nth(1).unwrap_or_default();
        if !matches!(mode.as_str(), "bytes" | "tempfile") {
            return Err("expected one argument: bytes or tempfile".into());
        }
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_nanos();
        let root = std::env::temp_dir().join(format!("cca-wal-io-{}-{stamp}", std::process::id()));
        fs::create_dir(&root)?;
        let measured = measure(&root, &mode);
        let cleanup = fs::remove_dir_all(&root);
        measured?;
        cleanup?;
        Ok(())
    }
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    windows::run()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("wal_io requires Windows GetProcessIoCounters");
    std::process::exit(2);
}
