use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// Generate a transaction ID for a short, application-defined operation prefix.
/// The sequence disambiguates calls in one process even if its clock moves back.
/// Fresh OS randomness covers process-ID reuse and restarts.
pub fn next_tx_id(prefix: &str) -> String {
    let epoch_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let pid = std::process::id();
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    assemble(prefix, epoch_ms, pid, sequence)
}

fn assemble(prefix: &str, epoch_ms: u128, pid: u32, sequence: u64) -> String {
    let nonce = uuid::Uuid::new_v4().simple();
    format!("{prefix}-{epoch_ms}-{pid}-{sequence}-{nonce}")
}

#[cfg(test)]
mod tests {
    use super::assemble;
    use std::collections::HashSet;

    #[test]
    fn restarted_process_reusing_the_pid_clock_and_sequence_gets_fresh_ids() {
        let ids: HashSet<_> = (0..1024).map(|_| assemble("install", 42, 101, 0)).collect();
        assert_eq!(ids.len(), 1024);
        assert!(ids.iter().all(|id| id.starts_with("install-42-101-0-")));
    }
}
