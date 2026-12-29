//! Additional preconditions for synchronous, native auto-recovery. No IPC argument
//! can opt into this scope or disable normal manual-operation validation.
use super::*;
use std::cell::RefCell;

struct Expected {
    key: PathBuf,
    version: String,
    revision: u32,
    feature: Feature,
    requested_plugin: bool,
    approval: Approval,
}

#[derive(Clone, Default)]
pub(super) struct Approval {
    pub(super) expired: Option<ExpiryProof>,
    pub(super) handoff: Option<handoff::Authorization>,
}

pub(super) enum Feature {
    Language(Language),
    Plugin(Plugin),
    LegacySidebar(Box<Intent>),
    Archive(Box<Intent>),
    Composition {
        intent: Box<Intent>,
        plugin: Option<RecoveryPlugin>,
    },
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
    apply_reviewed(
        key,
        version,
        revision,
        feature,
        Approval::default(),
        operation,
    )
}

pub(super) fn apply_reviewed<T>(
    key: &Path,
    version: &str,
    revision: u32,
    feature: Feature,
    approval: Approval,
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
        requested_plugin: false,
        approval,
    }));
    let _clear = Clear;
    operation()
}

/// Called by ClientDriver only after the lock-held recovery checks and the
/// language plan have both succeeded. Never substitute a stored JS source.
pub(crate) fn recovery_plugin() -> Option<RecoveryPlugin> {
    RECOVERY.with_borrow_mut(|scope| {
        let current = scope.as_mut()?;
        let Feature::Composition {
            plugin: Some(plugin),
            ..
        } = &current.feature
        else {
            return None;
        };
        current.requested_plugin = true;
        Some(plugin.clone())
    })
}

pub(crate) fn defer_recovery_plugin() {
    RECOVERY.with_borrow_mut(|scope| {
        if let Some(current) = scope {
            current.requested_plugin = false;
        }
    })
}

pub(super) fn included_plugin() -> bool {
    RECOVERY.with_borrow(|scope| scope.as_ref().is_some_and(|e| e.requested_plugin))
}

pub(super) fn custom_snapshot() -> Option<preferences::CustomSnapshot> {
    RECOVERY.with_borrow(|scope| {
        let (Feature::Composition { intent, .. } | Feature::Archive(intent)) =
            &scope.as_ref()?.feature
        else {
            return None;
        };
        intent.custom_language.as_ref()?;
        intent.custom_snapshot.clone()
    })
}

pub(super) fn project_choices(
    history: &Path,
    before: &Intent,
    after: &Intent,
) -> Result<(), WorkbenchError> {
    RECOVERY.with_borrow(|scope| {
        if let Some(grant) = scope.as_ref().and_then(|e| e.approval.handoff.as_ref()) {
            grant.project_choices(history, before, after)?;
        }
        Ok(())
    })
}

pub(crate) fn before_archive_commit(
    coord: &OperationCoordinator,
    target: &InstallTargetFiles,
    lock: &tx_engine::TargetLockGuard,
) -> tx_engine::Result<()> {
    let check = || -> Result<(), WorkbenchError> {
        let Some(plugin) = RECOVERY.with_borrow(|scope| {
            scope
                .as_ref()
                .map(|e| matches!(e.feature, Feature::Plugin(_) | Feature::LegacySidebar(_)))
        }) else {
            return Ok(());
        };
        // Re-read consent and the signed restrictions at the last abortable
        // boundary. Manual removals and exact restores never use this scope.
        let feed = compatibility_feed::load(coord);
        policy::check_restrictions(coord, target, plugin, &feed)?;
        verify_with_gate(coord, target, plugin, &feed, Some(lock))
    };
    check().map_err(|e| tx_engine::TxError::CommitGate(Box::new(e)))
}

pub(super) fn verify_locked(
    coord: &OperationCoordinator,
    target: &InstallTargetFiles,
    plugin: bool,
    feed: &CompatibilityFeed,
) -> Result<(), WorkbenchError> {
    verify_with_gate(coord, target, plugin, feed, None)
}

fn verify_with_gate(
    coord: &OperationCoordinator,
    target: &InstallTargetFiles,
    plugin: bool,
    feed: &CompatibilityFeed,
    committing: Option<&tx_engine::TargetLockGuard>,
) -> Result<(), WorkbenchError> {
    RECOVERY.with_borrow(|expected| {
        let Some(expected) = expected else {
            return Ok(());
        };
        let invalid =
            || WorkbenchError::precondition("安装、兼容规则或用户设置已改变，自动恢复已取消。");
        if preferences::key(coord, target)? != expected.key || feed.revision != expected.revision {
            return Err(invalid());
        }
        let current = preferences::read::<Intent>(&expected.key)?;
        let same = match &expected.feature {
            Feature::Archive(intent) => {
                let version = crate::scan::detect_local_app_version(
                    target.primary_asar.to_str(),
                    target.install_root.to_str(),
                );
                return if !plugin
                    && target.app == "codex"
                    && **intent == current
                    && version.as_deref() == Some(expected.version.as_str())
                {
                    Ok(())
                } else {
                    Err(invalid())
                };
            }
            Feature::Language(l) => !plugin && current.language.as_ref() == Some(l),
            Feature::Plugin(p) => plugin && current.plugin.as_ref() == Some(p),
            Feature::LegacySidebar(intent) => {
                let policy = Policy::resolve(coord, feed, target, Some(&expected.version))?;
                plugin
                    && target.app == "codex"
                    && **intent == current
                    && current.plugin.is_some()
                    && policy.plugin
                    && (policy.localization || !current.has_language_on(&expected.version))
                    && adapter_codex::account_portal::needs_sidebar_stock_restore(
                        &asar_core::open_header(&target.primary_asar)?,
                    )?
            }
            Feature::Composition {
                intent,
                plugin: requested,
            } => {
                let policy = Policy::resolve(coord, feed, target, Some(&expected.version))?;
                !plugin
                    && **intent == current
                    && policy.localization
                    && (requested.is_none() || (policy.plugin && current.plugin.is_some()))
            }
        };
        let mut reviewed = feed.clone();
        if let Some(approved) = &expected.approval.expired {
            if ExpiryProof::read(coord, feed).as_ref() != Some(approved) {
                return Err(invalid());
            }
            reviewed.confirmed_expiry = true;
        }
        if !same
            || coord.pending_install_health(&target.app)?
            || !automatic_allowed(coord, &reviewed, preferences::settings(coord, None, None)?)
        {
            return Err(invalid());
        }
        if plugin
            || matches!(
                &expected.feature,
                Feature::Composition {
                    plugin: Some(_),
                    ..
                }
            )
        {
            let policy = Policy::resolve(coord, feed, target, Some(&expected.version))?;
            if current
                .plugin
                .as_ref()
                .is_some_and(|prior| prior.revision > policy.revision)
            {
                return Err(invalid());
            }
        }
        let verifier = coord.signature_verifier_for(&target.app);
        let baseline = coord.inspect_baseline(target, verifier.as_ref())?;
        if policy::unprefixed(&baseline.app_version) != policy::unprefixed(&expected.version)
            || !reconcile::trusted_for_recovery(&baseline)
        {
            return Err(invalid());
        }
        if let Some(authorized) = &expected.approval.handoff {
            if handoff::Authorization::resolve(
                coord,
                target,
                &expected.key,
                &expected.version,
                &current,
            )?
            .as_ref()
                != Some(authorized)
                || !authorized.matches(target, &baseline, &current)?
            {
                return Err(invalid());
            }
            if let Some(lock) = committing {
                authorized.stage(coord, target, &expected.key, lock, &baseline)?;
            }
        }
        Ok(())
    })
}
