//! A fresh, local inspection after a gateway change. Unlike background recovery,
//! this check never syncs a feed, scans other clients, or performs a write.
use super::*;
use crate::{
    AccountSidebarAssets, AccountSidebarPolicy, AntigravityPortalConfig, ClaudePortalConfig,
};

pub enum ExpectedPlugin<'a> {
    Claude(&'a ClaudePortalConfig),
    Antigravity(&'a AntigravityPortalConfig),
    Codex(AccountSidebarAssets<'a>, &'a AccountSidebarPolicy),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub enum ConfigPluginAction {
    Install,
    Update,
    Current,
    Blocked,
}

impl ConfigPluginAction {
    fn decide(installed: bool, changed: bool, recorded: Option<u32>, revision: u32) -> Self {
        if !installed {
            Self::Install
        } else if recorded.is_some_and(|saved| saved > revision) {
            // A manager with an older compatibility catalogue must not downgrade it.
            Self::Blocked
        } else if changed || recorded.is_some_and(|saved| saved < revision) {
            Self::Update
        } else {
            Self::Current
        }
    }
}

impl OperationCoordinator {
    pub fn inspect_config_plugin(
        &self,
        asar: &Path,
        expected: ExpectedPlugin<'_>,
    ) -> Result<ConfigPluginAction, WorkbenchError> {
        use ConfigPluginAction::Blocked;
        if !cfg!(windows)
            || self
                .flavor_id
                .eq_ignore_ascii_case(crate::default_flavor_id())
        {
            return Ok(Blocked);
        }
        let app = match expected {
            ExpectedPlugin::Claude(_) => TargetApp::Claude,
            ExpectedPlugin::Antigravity(_) => TargetApp::Antigravity,
            ExpectedPlugin::Codex(..) => TargetApp::Codex,
        };
        let target = self.resolve_install_target_from_asar(app.as_str(), asar)?;
        let path = &target.primary_asar;
        let header = asar_core::open_header(path)?;
        let version = header.extract_package_version();
        let policy = Policy::resolve(
            self,
            &compatibility_feed::load(self),
            &target,
            version
                .as_deref()
                .map(|v| v.trim().trim_start_matches(['v', 'V'])),
        )?;
        if !policy.plugin {
            return Ok(Blocked);
        }
        let recorded = preferences::read::<Intent>(&preferences::key(self, &target)?)?
            .plugin
            .map(|p| p.revision);
        // Each adapter distinguishes a clean, uninstalled archive from an
        // incomplete plugin. A failed probe must never imply "install".
        let (installed, changed) = match expected {
            ExpectedPlugin::Claude(config) => {
                let p = adapter_claude::portal_patch::probe_plugin_for_config(path, config)?;
                (p.installed, p.outdated)
            }
            ExpectedPlugin::Antigravity(config) => {
                let p = adapter_antigravity::portal_patch::probe_plugin_for_config(path, config)?;
                (p.installed, p.outdated)
            }
            ExpectedPlugin::Codex(assets, policy) => {
                let p =
                    adapter_codex::account_portal::probe_plugin_for_policy(path, assets, policy)
                        .map_err(|_| {
                            WorkbenchError::precondition("无法确认 Codex 配置插件版本。")
                        })?;
                (p.installed, p.outdated)
            }
        };
        if header.header_sha256() != asar_core::open_header(path)?.header_sha256() {
            return Err(WorkbenchError::precondition(
                "检查期间客户端已变化，请重新扫描。",
            ));
        }
        Ok(ConfigPluginAction::decide(
            installed,
            changed,
            recorded,
            policy.revision,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::ConfigPluginAction::{self as Action, *};

    #[test]
    fn config_plugin_only_writes_for_missing_or_stale_plugins() {
        assert_eq!(Action::decide(false, false, None, 1), Install);
        assert_eq!(Action::decide(true, false, None, 1), Current);
        assert_eq!(Action::decide(true, false, Some(2), 2), Current);
        assert_eq!(Action::decide(true, true, Some(2), 2), Update);
        assert_eq!(Action::decide(true, false, Some(1), 2), Update);
        assert_eq!(Action::decide(true, true, Some(3), 2), Blocked);
    }
}
