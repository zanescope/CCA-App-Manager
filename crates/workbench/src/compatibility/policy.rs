use super::*;
use crate::compatibility_feed::CompatibilityRule;

pub(super) fn unprefixed(raw: &str) -> &str {
    raw.trim().strip_prefix(['v', 'V']).unwrap_or(raw.trim())
}

fn exact_package(rule: &CompatibilityRule) -> Option<&str> {
    let version = unprefixed(rule.version.as_deref()?);
    (rule.min_version.is_none()
        && rule.max_version.is_none()
        && version.split('.').count() == 4
        && version
            .split('.')
            .all(|n| n.bytes().all(|b| b.is_ascii_digit()) && n.parse::<u16>().is_ok()))
    .then_some(version)
}

enum CodexPackage {
    Unbound,
    Verified(String),
    Damaged,
}

impl CodexPackage {
    fn may_match(&self, rule: &CompatibilityRule) -> bool {
        exact_package(rule).is_some_and(|expected| match self {
            Self::Unbound => false,
            Self::Verified(actual) => actual == expected,
            Self::Damaged => true,
        })
    }
}

fn codex_package(coordinator: &OperationCoordinator, target: &InstallTargetFiles) -> CodexPackage {
    let root = &target.install_root;
    let Ok(registered) = coordinator.path_guard.install_root(root) else {
        return CodexPackage::Unbound;
    };
    if registered.app != "codex" {
        return CodexPackage::Unbound;
    }
    if registered.read_only {
        return crate::scan::versions::package_identity(root, "codex")
            .map_or(CodexPackage::Damaged, |identity| {
                CodexPackage::Verified(identity.version)
            });
    }
    match crate::scan::codex_portable_origin(coordinator, root) {
        Ok(Some(version)) => CodexPackage::Verified(version),
        Ok(None) => CodexPackage::Unbound,
        Err(_) => {
            // Damaged evidence cannot prove a package veto irrelevant. Scope
            // this fallback to a known MSIX source at this exact root. A
            // plain ZIP never inherits another copy's Store restrictions.
            let recorded = coordinator
                .load_registered_portable_installations_checked()
                .is_ok_and(|entries| {
                    entries.iter().any(|entry| {
                        entry.app == "codex"
                            && tx_engine::checked_path(Path::new(&entry.install_root))
                                .is_ok_and(|path| path == registered.path)
                            && entry.version_evidence.as_ref().is_some_and(|value| {
                                value["format"] == "msix" || value["packageVersion"].is_string()
                            })
                    })
                });
            if recorded || crate::scan::versions::package_identity(root, "codex").is_some() {
                CodexPackage::Damaged
            } else {
                CodexPackage::Unbound
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Policy {
    pub localization: bool,
    pub plugin: bool,
    pub verified: bool,
    pub exact: bool,
    pub revision: u32,
    pub upgrade_manager: bool,
}

impl Policy {
    fn for_rule(rule: Option<&CompatibilityRule>) -> Self {
        let upgrade_manager = rule
            .and_then(|r| r.minimum_manager_version.as_deref())
            .is_some_and(|min| {
                !matches!(
                    compare_dotted_versions(env!("CARGO_PKG_VERSION"), min),
                    Some(Ordering::Greater | Ordering::Equal)
                )
            });
        Self {
            localization: !upgrade_manager && rule.is_none_or(|r| r.localization),
            plugin: !upgrade_manager && rule.is_none_or(|r| r.plugin),
            verified: rule.is_some_and(|r| r.verified),
            exact: false,
            revision: rule.and_then(|r| r.plugin_revision).unwrap_or(1),
            upgrade_manager,
        }
    }

    pub fn resolve(
        coordinator: &OperationCoordinator,
        feed: &CompatibilityFeed,
        target: &InstallTargetFiles,
        version: Option<&str>,
    ) -> Result<Self, WorkbenchError> {
        let app = &target.app;
        if feed.invalid_cache {
            return Err(WorkbenchError::precondition(
                "兼容缓存校验失败，请重新同步后再试。",
            ));
        }
        let platform = crate::installer_trust::host_platform();
        let version = version.filter(|v| compare_dotted_versions(v, v).is_some());
        let relevant_veto = |rule: &CompatibilityRule| {
            rule.app == *app
                && rule.platform.as_deref().is_none_or(|p| p == platform)
                && (!rule.plugin || !rule.localization || rule.minimum_manager_version.is_some())
        };
        let package = if cfg!(windows)
            && app == "codex"
            && version.is_some()
            && feed
                .restrictions()
                .any(|rule| relevant_veto(rule) && exact_package(rule).is_some())
        {
            codex_package(coordinator, target)
        } else {
            CodexPackage::Unbound
        };
        // Missing version evidence must not bypass a possible veto. An exact
        // Store identity may only add restrictions. It is never a release
        // range, review approval, or a trigger to install a newer plugin.
        let extra_veto = |rule: &CompatibilityRule| {
            relevant_veto(rule) && (version.is_none() || package.may_match(rule))
        };
        let candidates = || {
            feed.restrictions()
                .filter(|r| r.applies_to(app, version, &platform) || extra_veto(r))
        };
        // No large-file reads for a feed consisting only of app/version rules.
        let (primary, secondary) = if candidates().any(|r| r.asar_sha256.is_some()) {
            let (_, dir) = coordinator
                .shared_state
                .install_dir_for(&target.install_root)?;
            let backup = electron_state::load_active_backup(
                &coordinator.shared_state.backups_dir_for(&dir),
            )?;
            // A CCA patch changes the archive hash. Bind to the original only if this
            // exact file is still the last committed output of that version.
            let digest = |path: &Path, role: &str| -> Result<String, WorkbenchError> {
                let live = tx_engine::file_sha256_hex(path)?;
                let original = backup
                    .as_ref()
                    .filter(|b| {
                        b.app == *app
                            && version.is_some_and(|v| unprefixed(&b.app_version) == unprefixed(v))
                            && b.last_patched_files.get(role) == Some(&live)
                    })
                    .and_then(|b| b.files.iter().find(|f| f.role == role))
                    .map(|f| f.original_sha256.clone());
                Ok(original.unwrap_or(live))
            };
            let primary = digest(&target.primary_asar, "primary_asar")?;
            let secondary = if candidates().any(|r| r.secondary_asar_sha256.is_some()) {
                target
                    .secondary_asar
                    .as_deref()
                    .map(|p| digest(p, "secondary_asar"))
                    .transpose()?
            } else {
                None
            };
            (Some(primary), secondary)
        } else {
            (None, None)
        };
        let rule = feed.rule_for_platform(
            app,
            version,
            &platform,
            primary.as_deref(),
            secondary.as_deref(),
        );
        let mut policy = Self::for_rule(rule.as_ref());
        policy.verified = rule
            .as_ref()
            .is_some_and(|r| r.reviewed_for(&platform, target.secondary_asar.is_some()));
        policy.exact = policy.verified
            && !feed.expired
            && !feed.pending_assets
            && feed.revision > 0
            && rule.as_ref().is_some_and(|r| {
                r.asar_sha256.is_some()
                    && (target.secondary_asar.is_none() || r.secondary_asar_sha256.is_some())
            });
        let matches = |expected: Option<&str>, actual: Option<&str>| {
            expected.is_none_or(|hash| actual.is_some_and(|value| value.eq_ignore_ascii_case(hash)))
        };
        for veto in feed.restrictions().filter(|r| {
            extra_veto(r)
                && matches(r.asar_sha256.as_deref(), primary.as_deref())
                && matches(r.secondary_asar_sha256.as_deref(), secondary.as_deref())
        }) {
            let limits = Self::for_rule(Some(veto));
            policy.localization &= limits.localization;
            policy.plugin &= limits.plugin;
            policy.upgrade_manager |= limits.upgrade_manager;
        }
        Ok(policy)
    }

    pub fn blocked_message(self) -> &'static str {
        if self.upgrade_manager {
            "当前客户端需要新版管理器，已暂停写入。"
        } else {
            "已根据兼容性规则暂停不兼容的功能，可继续还原或移除插件。"
        }
    }
}

pub(crate) fn enforce(
    coordinator: &OperationCoordinator,
    target: &InstallTargetFiles,
    plugin: bool,
) -> Result<(), WorkbenchError> {
    let feed = compatibility_feed::load(coordinator);
    recovery::verify_locked(coordinator, target, plugin, &feed)?;
    check_restrictions(coordinator, target, plugin, &feed)
}

pub(super) fn check_restrictions(
    coordinator: &OperationCoordinator,
    target: &InstallTargetFiles,
    plugin: bool,
    feed: &CompatibilityFeed,
) -> Result<(), WorkbenchError> {
    if !feed.invalid_cache && !feed.restrictions().any(|r| r.app == target.app) {
        return Ok(());
    }
    let version = asar_core::open_header(&target.primary_asar)?.extract_package_version();
    let policy = Policy::resolve(coordinator, feed, target, version.as_deref())?;
    let allowed = if plugin {
        policy.plugin
    } else {
        policy.localization
    };
    if !allowed {
        return Err(WorkbenchError::precondition(policy.blocked_message()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn minimum_manager_version_and_feature_blocks_are_independent() {
        let mut r: CompatibilityRule =
            serde_json::from_str(r#"{"app":"claude","plugin":false}"#).unwrap();
        let p = Policy::for_rule(Some(&r));
        assert!(p.localization && !p.plugin);
        r.minimum_manager_version = Some("9999.5.0".into());
        let p = Policy::for_rule(Some(&r));
        assert!(!p.localization && !p.plugin && p.upgrade_manager);
        r.minimum_manager_version = Some(env!("CARGO_PKG_VERSION").into());
        assert!(Policy::for_rule(Some(&r)).localization);
    }
}
