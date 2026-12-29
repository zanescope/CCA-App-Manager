//! Target-locked inputs for the two phases of an Electron archive transaction.
use tx_engine::{LockedScratch, TargetLockGuard};

pub struct PatchScratch;

const PLAN: &str = "asar-plan";
const REPACK: &str = "asar-repack";

impl PatchScratch {
    pub fn planning(lock: &TargetLockGuard) -> tx_engine::Result<LockedScratch<'_>> {
        LockedScratch::new(lock, PLAN)
    }

    pub(crate) fn repacking(lock: &TargetLockGuard) -> tx_engine::Result<LockedScratch<'_>> {
        LockedScratch::new(lock, REPACK)
    }

    pub(crate) fn reclaim_abandoned(lock: &TargetLockGuard) -> tx_engine::Result<()> {
        LockedScratch::reclaim_abandoned(lock, REPACK)?;
        LockedScratch::reclaim_abandoned(lock, PLAN)
    }
}
