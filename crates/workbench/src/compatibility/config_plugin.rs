//! A fresh, local inspection after a gateway change. Unlike background recovery,
//! this check never syncs a feed, scans other clients, or performs a write.
use super::*;
use crate::{
    AccountSidebarAssets, AccountSidebarPolicy, AntigravityPortalConfig, ClaudePortalConfig,
};

#[derive(Clone, Copy)]
pub enum ExpectedPlugin<'a> {
    Claude(&'a ClaudePortalConfig),
    Antigravity(&'a AntigravityPortalConfig),
    Codex(AccountSidebarAssets<'a>, &'a AccountSidebarPolicy),
}

impl ExpectedPlugin<'_> {
    /// Hash only the host's compiled module location. Never follow an
    /// installed plugin's own configuration to discover a path.
    pub(super) fn native_module(&self) -> Result<Option<(String, Option<String>)>, WorkbenchError> {
        let pin = match self {
            Self::Claude(c) => c.balance_helper.clone(),
            Self::Antigravity(c) => c.balance_helper.clone(),
            Self::Codex(_, policy) => {
                let serialized = serde_json::to_value(policy)
                    .map_err(|_| WorkbenchError::precondition("无法验证插件凭据模块。"))?;
                serialized
                    .get("balanceHelper")
                    .map(|value| serde_json::from_value(value.clone()))
                    .transpose()
                    .map_err(|_| WorkbenchError::precondition("无法验证插件凭据模块。"))?
            }
        };
        let Some((path, expected)) = pin else {
            return Ok(None);
        };
        let path = tx_engine::checked_path(Path::new(&path))?;
        let actual = if path.try_exists()? {
            Some(tx_engine::file_sha256_hex(&path)?)
        } else {
            None
        };
        Ok(Some((expected, actual)))
    }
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
    /// Check the same stock, overlay, bytecode, SRI and ABI boundaries before
    /// the host publishes any native module. Policy and content are verified
    /// again under the installation lock; this method has no write authority.
    pub fn preflight_config_plugin(
        &self,
        asar: &Path,
        expected: ExpectedPlugin<'_>,
    ) -> Result<(), WorkbenchError> {
        let app = match expected {
            ExpectedPlugin::Claude(_) => "claude",
            ExpectedPlugin::Antigravity(_) => "antigravity",
            ExpectedPlugin::Codex(..) => "codex",
        };
        self.check_plugin_target(app, asar)?;
        let target = self.resolve_install_target_from_asar(app, asar)?;
        policy::enforce(self, &target, true)?;
        crate::coordinator::archive_guard::check_host(&target)?;
        let verifier = self.signature_verifier_for(app);
        let baseline = self.inspect_baseline(&target, verifier.as_ref())?;
        use electron_state::InstallBaselineState::*;
        if matches!(
            baseline.state,
            UnknownModified | UnverifiedVersionChange | UpgradeIncomplete
        ) {
            return Err(WorkbenchError::precondition(
                "无法核验原版，请先检查当前安装。",
            ));
        }
        let inputs = probe::Inputs::read(self, &target, &baseline)?;
        let language = if baseline.state == PatchedByCca {
            self.active_language(&target, policy::unprefixed(&baseline.app_version))?
                .map(|(pack, brand)| inputs.probe_localization(&pack, brand))
                .transpose()?
        } else {
            None
        };
        inputs.probe_plugin(expected, language.as_ref().map(|(view, _)| view))?;
        Ok(())
    }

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
        let feed = compatibility_feed::load(self);
        if feed.expired || feed.pending_assets || self.pending_install_health(app.as_str())? {
            return Ok(Blocked);
        }
        let header = asar_core::open_header(path)?;
        let version = header.extract_package_version();
        let policy = Policy::resolve(self, &feed, &target, version.as_deref())?;
        if !policy.plugin {
            return Ok(Blocked);
        }
        self.preflight_config_plugin(asar, expected)?;
        let recorded = preferences::read::<Intent>(&preferences::key(self, &target)?)?
            .plugin
            .map(|p| p.revision);
        // Each adapter distinguishes a clean, uninstalled archive from an
        // incomplete plugin. A failed probe must never imply "install".
        let stale_module = expected
            .native_module()?
            .is_some_and(|(expected, current)| current.as_ref() != Some(&expected));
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
            changed || stale_module,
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
