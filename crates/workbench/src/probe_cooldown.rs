//! A short-lived portal window must honor automatic probe backoff after reopening.
//! Only scheduling information survives a process. Account data stays in native memory.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub struct PortalProbeCooldown {
    _lock: File,
    record: PathBuf,
    failures: u8,
}

impl PortalProbeCooldown {
    pub fn start(root: &Path, scope: &str, manual: bool) -> io::Result<Option<Self>> {
        let dir = root.join("portal-probe-schedule");
        tx_engine::checked_path(&dir).map_err(io::Error::other)?;
        fs::create_dir_all(&dir)?;
        let name = tx_engine::sha256_hex(scope.as_bytes());
        let record = dir.join(format!("{name}.json"));
        let lock_path = dir.join(format!("{name}.lock"));
        for path in [&record, &lock_path] {
            tx_engine::checked_path(path).map_err(io::Error::other)?;
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        match lock.try_lock() {
            Ok(()) => (),
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
        let (next, failures): (u64, u8) = match File::open(&record) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take(65).read_to_end(&mut bytes)?;
                match serde_json::from_slice(&bytes) {
                    Ok(schedule) if bytes.len() <= 64 => schedule,
                    _ if manual => (0, 0),
                    _ => return Ok(None),
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (0, 0),
            Err(e) => return Err(e),
        };
        if !manual && next > now()? {
            return Ok(None);
        }
        let pending = Self {
            _lock: lock,
            record,
            failures,
        };
        // Covers a crash or cancellation while the provider is answering.
        pending.save(60, failures)?;
        Ok(Some(pending))
    }

    pub fn finish(self, seconds: u64, transient: bool) -> io::Result<()> {
        let (delay, failures) = if transient {
            (
                seconds.max((60u64 << self.failures.min(3)).min(300)),
                self.failures.saturating_add(1),
            )
        } else {
            (seconds, 0)
        };
        self.save(delay, failures)
    }

    fn save(&self, delay: u64, failures: u8) -> io::Result<()> {
        tx_engine::write_atomic_json(
            &self.record,
            &(now()?.saturating_add(delay), failures),
            &tx_engine::next_tx_id("probe"),
        )
    }
}

fn now() -> io::Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|t| t.as_secs())
        .map_err(io::Error::other)
}
