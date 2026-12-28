use super::*;
use crate::compatibility_feed::CompatibilityRule;

#[derive(Debug, Clone, Copy)]
pub(super) struct Policy {
    pub localization: bool,
    pub plugin: bool,
    pub verified: bool,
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
        let candidates = || {
            feed.restrictions()
                .filter(|r| r.applies_to(app, version, &platform))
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
                            && Some(b.app_version.as_str()) == version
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
        policy.verified =
            rule.is_some_and(|r| r.reviewed_for(&platform, target.secondary_asar.is_some()));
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
    if !feed.invalid_cache && !feed.restrictions().any(|r| r.app == target.app) {
        return Ok(());
    }
    let version = asar_core::open_header(&target.primary_asar)?.extract_package_version();
    let version = version
        .as_deref()
        .map(|v| v.trim().trim_start_matches(['v', 'V']));
    let policy = Policy::resolve(coordinator, &feed, target, version)?;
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
