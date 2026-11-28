//! Target-locked inputs for the two phases of an Electron archive transaction.
use tx_engine::{LockedScratch, TargetLockGuard};

pub struct PatchScratch;

impl PatchScratch {
    pub fn planning(lock: &TargetLockGuard) -> tx_engine::Result<LockedScratch<'_>> {
        LockedScratch::new(lock, "asar-plan")
    }

    pub(crate) fn repacking(lock: &TargetLockGuard) -> tx_engine::Result<LockedScratch<'_>> {
        LockedScratch::new(lock, "asar-repack")
    }
}
