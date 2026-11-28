//! Thread-scoped, re-entrant crash scenarios for the transaction regression suites.
//! A panic or early return restores the previous scope.
use crate::CrashPoint;
use std::cell::Cell;

thread_local! {
    static ACTIVE: Cell<CrashPoint> = const { Cell::new(CrashPoint::None) };
}

pub fn current() -> CrashPoint {
    ACTIVE.get()
}

pub fn with<T>(point: CrashPoint, action: impl FnOnce() -> T) -> T {
    struct Restore(CrashPoint);
    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE.set(self.0);
        }
    }
    let _restore = Restore(ACTIVE.replace(point));
    action()
}
