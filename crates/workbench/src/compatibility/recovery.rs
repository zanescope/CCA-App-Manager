//! Additional preconditions for synchronous, native auto-recovery. No IPC argument
//! can opt into this scope or disable normal manual-operation validation.
use super::*;
use std::cell::RefCell;

struct Expected {
    key: PathBuf,
    version: String,
    revision: u32,
    feature: Feature,
}

pub(super) enum Feature {
    Language(Language),
    Plugin(Plugin),
}

// The synchronous host calls existing handlers which may perform previews
// before acquiring a lock. Keep the expectation on this worker only, through
// that final lock acquisition. A manual call on another worker is independent.
thread_local! {
    static RECOVERY: RefCell<Option<Expected>> = const { RefCell::new(None) };
}

pub(super) fn apply<T>(
    key: &Path,
    version: &str,
    revision: u32,
    feature: Feature,
    operation: impl FnOnce() -> Result<T, WorkbenchError>,
) -> Result<T, WorkbenchError> {
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            RECOVERY.set(None);
        }
    }
    if RECOVERY.with_borrow(Option::is_some) {
        return Err(WorkbenchError::precondition("不能嵌套执行自动恢复。"));
    }
    RECOVERY.set(Some(Expected {
        key: key.to_owned(),
        version: version.into(),
        revision,
        feature,
    }));
    let _clear = Clear;
    operation()
}

pub(super) fn verify_locked(
    coord: &OperationCoordinator,
    target: &InstallTargetFiles,
    plugin: bool,
    feed: &CompatibilityFeed,
) -> Result<(), WorkbenchError> {
    RECOVERY.with_borrow(|expected| {
        let Some(expected) = expected else {
            return Ok(());
        };
        let invalid =
            || WorkbenchError::precondition("安装、兼容规则或用户设置已改变，自动恢复已取消。");
        if preferences::key(coord, target)? != expected.key
            || feed.revision != expected.revision
            || !automatic_allowed(coord, feed, preferences::settings(coord, None, None)?)
        {
            return Err(invalid());
        }
        let current = preferences::read::<Intent>(&expected.key)?;
        let same = match &expected.feature {
            Feature::Language(l) => !plugin && current.language.as_ref() == Some(l),
            Feature::Plugin(p) => plugin && current.plugin.as_ref() == Some(p),
        };
        if !same {
            return Err(invalid());
        }
        let verifier = coord.signature_verifier_for(&target.app);
        let baseline = coord.inspect_baseline(target, verifier.as_ref())?;
        if baseline.app_version != expected.version || !reconcile::trusted_for_recovery(&baseline) {
            return Err(invalid());
        }
        Ok(())
    })
}
