//! Native callers select a client, never a filesystem path or credential-store record.
use std::path::{Path, PathBuf};

use connections::{
    vault::{CredentialVault, SystemVault},
    Client, ConnectionEngine, ConnectionError, EndpointPolicy, Selection, Slot, SwitchPreview,
};

use super::{antigravity_portal::GatewayPublication, OperationCoordinator};
mod gateway;
#[cfg(all(test, windows))]
mod gateway_refresh;
mod portal_draft;
pub use portal_draft::{portal_draft_endpoint, PortalDraft};
#[cfg(any(windows, test))]
mod session_buckets;
use crate::{
    operation_guard::OperationPhase,
    process_guard::{
        evaluate_running_processes, ActiveProcessInfo, ProcessProbe, SystemProcessProbe,
    },
    ErrorCode, WorkbenchError,
};

pub(crate) fn claude_code_home() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| directories::UserDirs::new().map(|dirs| dirs.home_dir().join(".claude")))
}

pub(crate) fn antigravity_config_home() -> Option<PathBuf> {
    directories::UserDirs::new().map(|dirs| dirs.home_dir().join(".gemini").join("config"))
}

#[cfg(any(windows, test))]
pub(super) fn windows_desktop_homes(
    local: &Path,
    roaming: &Path,
    family: Option<&str>,
) -> Vec<PathBuf> {
    let Some(family) = family else {
        return vec![local.join("Claude-3p"), roaming.join("Claude-3p")];
    };
    let package = local.join("Packages").join(family).join("LocalCache");
    vec![
        local.join("Claude-3p"),
        package.join("Local/Claude-3p"),
        roaming.join("Claude-3p"),
        package.join("Roaming/Claude-3p"),
    ]
}

pub(crate) fn claude_desktop_homes() -> Result<Vec<PathBuf>, WorkbenchError> {
    let Some(dirs) = directories::BaseDirs::new() else {
        return Ok(Vec::new());
    };
    #[cfg(windows)]
    {
        let family = crate::store_family::claude_family(None)?;
        Ok(windows_desktop_homes(
            dirs.data_local_dir(),
            dirs.data_dir(),
            family.as_deref(),
        ))
    }
    #[cfg(target_os = "macos")]
    {
        Ok(vec![dirs.data_dir().join("Claude-3p")])
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Ok(vec![dirs.config_dir().join("Claude-3p")])
    }
}

// A packaged Claude process sees the redirected LocalCache directories.
// The website and writable portable builds share the normal user profile.
fn desktop_home_for_installation(
    candidates: &[PathBuf],
    packaged: Option<bool>,
) -> Result<Option<PathBuf>, WorkbenchError> {
    if let Some(packaged) = packaged.filter(|_| candidates.len() == 4) {
        let scoped: Vec<_> = candidates
            .iter()
            .skip(usize::from(packaged))
            .step_by(2)
            .cloned()
            .collect();
        return select_desktop_home(&scoped);
    }
    select_desktop_home(candidates)
}

pub(super) fn select_desktop_home(
    candidates: &[PathBuf],
) -> Result<Option<PathBuf>, WorkbenchError> {
    let mut existing = None;
    for path in candidates {
        match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() && !fs_guard::is_redirect(path, &meta)? => {
                if existing.replace(path.clone()).is_some() {
                    return Err(WorkbenchError::new(
                        ErrorCode::ManualReviewRequired,
                        "检测到多个 Claude Desktop 第三方配置目录，请先核对应用正在使用的位置。",
                    ));
                }
            }
            Ok(_) => {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    "第三方配置目录无效或指向链接。",
                ))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
            Err(err) => return Err(err.into()),
        }
    }
    Ok(existing.or_else(|| candidates.first().cloned()))
}

struct Snapshot(Vec<ActiveProcessInfo>);
impl ProcessProbe for Snapshot {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(self.0.iter().map(|p| p.name.clone()).collect())
    }
    fn list_active_processes(&self) -> Result<Vec<ActiveProcessInfo>, String> {
        Ok(self.0.clone())
    }
}

fn check_native_cli(process: &ActiveProcessInfo) -> bool {
    if matches!(
        process.name.to_ascii_lowercase().as_str(),
        "claude-code" | "claude-code.exe"
    ) {
        return true;
    }
    // A native installation may execute its versioned binary through ~/.local/bin/claude.
    process.executable_path.as_deref().is_some_and(|exe| {
        exe.parent()
            .is_some_and(|p| p.ends_with(Path::new("claude").join("versions")))
    })
}

fn check_antigravity_cli_or_ls(process: &ActiveProcessInfo) -> bool {
    let lower = process.name.to_ascii_lowercase();
    if matches!(lower.as_str(), "agy" | "agy.exe") {
        return true;
    }
    if matches!(lower.as_str(), "language_server" | "language_server.exe") {
        return process.executable_path.as_deref().is_some_and(|exe| {
            exe.to_string_lossy()
                .to_ascii_lowercase()
                .contains("antigravity")
        });
    }
    false
}

fn possible_store_codex(process: &ActiveProcessInfo) -> bool {
    process.name.eq_ignore_ascii_case("ChatGPT.exe")
        && process.executable_path.as_ref().is_none_or(|path| {
            path.ancestors().any(|ancestor| {
                ancestor.file_name().is_some_and(|name| {
                    name.to_string_lossy()
                        .to_ascii_lowercase()
                        .starts_with("openai.codex_")
                }) && ancestor
                    .parent()
                    .and_then(Path::file_name)
                    .is_some_and(|name| name.eq_ignore_ascii_case("WindowsApps"))
            })
        })
}

fn gate_error(error: WorkbenchError) -> ConnectionError {
    ConnectionError::Transaction(tx_engine::TxError::CommitGate(Box::new(error)))
}

impl OperationCoordinator {
    /// In-process Claude has no installation scan. Only its trusted native
    /// entry point can supply this hint, after verifying the host identity.
    #[cfg(any(windows, test))]
    pub fn with_unpacked_claude_host(mut self) -> Self {
        self.unpackaged_claude_host = true;
        self
    }

    fn claude_packaged(&self, root: Option<&crate::path_guard::DetectedRoot>) -> Option<bool> {
        #[cfg(any(windows, test))]
        if self.unpackaged_claude_host && root.is_none() {
            return Some(false);
        }
        root.map(|selected| selected.read_only)
    }

    pub fn connection_binding(&self, client: Client) -> Result<String, WorkbenchError> {
        let app = match client {
            Client::ClaudeDesktop => "claude",
            Client::Codex => "codex",
            Client::Antigravity => "antigravity",
            Client::ClaudeCode => "claude-code",
        };
        let root = self.active_root(app).map(|r| r.path);
        let home = self.connection_home(client)?;
        Ok(crate::sha256_hex(
            format!("{app}:{root:?}:{home:?}").as_bytes(),
        ))
    }

    fn connection_home(&self, client: Client) -> Result<PathBuf, WorkbenchError> {
        let home = match client {
            Client::Codex => self
                .codex_config_path
                .clone()
                .or_else(adapter_codex::default_codex_config_path)
                .filter(|path| {
                    path.file_name()
                        .is_some_and(|name| name.eq_ignore_ascii_case("config.toml"))
                })
                .and_then(|path| path.parent().map(Path::to_owned)),
            Client::ClaudeCode => claude_code_home(),
            Client::ClaudeDesktop => {
                let root = self.active_root("claude");
                let packaged = self.claude_packaged(root.as_ref());
                #[cfg(windows)]
                let homes = if packaged.is_some() {
                    let dirs = directories::BaseDirs::new().ok_or_else(|| {
                        WorkbenchError::precondition("无法定位 Claude 用户目录。")
                    })?;
                    let family = if let Some(selected) =
                        root.as_ref().filter(|selected| selected.read_only)
                    {
                        crate::store_family::claude_family(Some(&selected.path))?
                    } else {
                        None
                    };
                    windows_desktop_homes(dirs.data_local_dir(), dirs.data_dir(), family.as_deref())
                } else {
                    claude_desktop_homes()?
                };
                #[cfg(not(windows))]
                let homes = claude_desktop_homes()?;
                desktop_home_for_installation(&homes, packaged)?
            }
            Client::Antigravity => self
                .antigravity_config
                .clone()
                .or_else(antigravity_config_home),
        }
        .ok_or_else(|| WorkbenchError::precondition("无法定位客户端配置目录。"))?;
        if !home.is_absolute() || home.parent().is_none() {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "客户端配置目录必须为绝对路径。",
            ));
        }
        // Retain the original spelling so the engine can reject linked ancestors before canonicalizing.
        match client {
            Client::Codex => self.path_guard.validate_writable_destination(&home)?,
            // Only the fixed roots above are reachable. Granting these directories to the
            // general allowlist would also authorize unrelated downloads and portable installs.
            Client::ClaudeCode | Client::ClaudeDesktop | Client::Antigravity => {
                self.path_guard.reject_read_only_overlap(&home)?
            }
        };
        Ok(home)
    }

    /// A read-only discovery request can name one source, never a path supplied by the WebView.
    pub fn discover_connection_profiles(
        &self,
        client: Client,
        source: &str,
    ) -> Result<Vec<connections::ProviderProfile>, WorkbenchError> {
        let result = match source {
            "local" => {
                let home = self.connection_home(client)?;
                // The readers must inspect each ancestor before any canonicalization.
                connections::local_profiles(&home, client)
            }
            "ccSwitch" => {
                let dirs = directories::UserDirs::new()
                    .ok_or_else(|| WorkbenchError::precondition("无法定位当前用户目录。"))?;
                let home = dirs.home_dir().join(".cc-switch");
                connections::compatible_profiles(&home, client)
            }
            _ => return Err(WorkbenchError::precondition("不支持这个配置来源。")),
        };
        result.map_err(|_| WorkbenchError::precondition("无法安全读取此来源的公开配置。"))
    }

    pub(super) fn connection_client_closed(
        &self,
        client: Client,
        probe: &dyn ProcessProbe,
    ) -> Result<(), WorkbenchError> {
        if client == Client::ClaudeDesktop {
            ::connections::require_local_desktop_configuration()?;
        }
        let snapshot = Snapshot(probe.list_connection_processes().map_err(|_| {
            WorkbenchError::unknown("无法确认客户端进程状态，已暂停连接配置写入。")
        })?);
        if client == Client::Codex && snapshot.0.iter().any(possible_store_codex) {
            return Err(WorkbenchError::new(
                ErrorCode::ProcessRunning,
                "请先退出使用共享配置的 Codex 客户端。",
            ));
        }
        let report = match client {
            Client::Codex => self.check_shared_codex_processes_with_probe(
                adapter_codex::default_codex_portable_dir().as_deref(),
                &snapshot,
            ),
            Client::ClaudeCode | Client::ClaudeDesktop => {
                // `cowork-svc.exe` (`CoworkVMService`) is a LocalSystem background service for the
                // Cowork VM; it stays running after Claude exits, cannot be terminated by a
                // standard user, and does not read/write connection JSON profiles.
                let mut names: Vec<String> = snapshot
                    .0
                    .iter()
                    .filter(|proc| !proc.name.eq_ignore_ascii_case("cowork-svc.exe"))
                    .map(|proc| proc.name.clone())
                    .collect();
                if client == Client::ClaudeCode && snapshot.0.iter().any(check_native_cli) {
                    names.push("Claude".into());
                }
                evaluate_running_processes("claude", &names)
            }
            Client::Antigravity => {
                let mut names = snapshot
                    .list_active_process_names()
                    .map_err(WorkbenchError::unknown)?;
                if snapshot.0.iter().any(check_antigravity_cli_or_ls) {
                    names.push("Antigravity".into());
                }
                evaluate_running_processes("antigravity", &names)
            }
        };
        match report.into_blocking_error() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn connection_engine<'a>(
        &'a self,
        policy: &'a EndpointPolicy,
        vault: &'a dyn CredentialVault,
    ) -> ConnectionEngine<'a> {
        ConnectionEngine {
            shared: &self.shared_state,
            vault,
            audit: &self.audit_store,
            flavor: &self.flavor_id,
            endpoints: policy,
        }
    }

    pub fn portal_key_target(
        &self,
        client: Client,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
    ) -> Result<::connections::PortalKeyTarget, WorkbenchError> {
        if client == Client::ClaudeDesktop {
            ::connections::require_local_desktop_configuration()?;
        }
        let target = self
            .connection_engine(policy, vault)
            .portal_key_target(&self.connection_home(client)?, client)?;
        if client == Client::Antigravity && self.antigravity_route_mirror {
            if let Some(profile) = target.profile() {
                self.rotate_antigravity_portal_secret(profile, None, None)?;
            }
        }
        Ok(target)
    }

    /// A false result means that the credential committed but the running
    /// client's companion store could not be updated. Never retry the commit.
    pub fn apply_portal_key(
        &self,
        client: Client,
        target: &::connections::PortalKeyTarget,
        profile: &::connections::ProviderProfile,
        key: &str,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
    ) -> Result<bool, WorkbenchError> {
        if client == Client::ClaudeDesktop {
            ::connections::require_local_desktop_configuration()?;
        }
        let home = self.connection_home(client)?;
        let engine = self.connection_engine(policy, vault);
        let mirror = client == Client::Antigravity && self.antigravity_route_mirror;
        if mirror && target.profile().is_some() {
            self.rotate_antigravity_portal_secret(profile, None, None)?;
        }
        engine.apply_portal_key(&home, client, target, profile, key)?;
        if !mirror {
            return Ok(true);
        }
        let synced = engine.with_antigravity_portal_profile(&home, |_, saved, secret| {
            if saved != profile || secret != key {
                return false;
            }
            if target.profile().is_none() {
                self.sync_antigravity_portal_route_from_profile(
                    "official",
                    saved,
                    secret,
                    vault.is_system_vault(),
                )
                .is_ok()
            } else {
                self.rotate_antigravity_portal_secret(
                    saved,
                    vault.is_system_vault().then_some(secret),
                    target.profile().map(|p| p.model.as_str()),
                )
                .is_ok()
            }
        });
        Ok(matches!(synced, Ok(Some(true))))
    }

    pub fn sync_claude_desktop_dormant_provider_with_services(
        &self,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
    ) -> Result<bool, WorkbenchError> {
        let _phase = self.operation_tracker.try_enter(
            "connection-save",
            tx_engine::next_tx_id("connection-sync-dormant"),
            OperationPhase::Committing,
        )?;
        ::connections::require_local_desktop_configuration()?;
        let home = self.connection_home(Client::ClaudeDesktop)?;
        Ok(self
            .connection_engine(policy, vault)
            .sync_desktop_dormant_provider(&home, Client::ClaudeDesktop)?)
    }

    pub fn sync_antigravity_portal_from_saved_with_services(
        &self,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
        persist_secret: bool,
    ) -> Result<bool, WorkbenchError> {
        if !self.antigravity_route_mirror {
            return Ok(false);
        }
        let _phase = self.gateway_commit_guard()?;
        let home = self.connection_home(Client::Antigravity)?;
        self.publish_saved_gateway(
            &home,
            policy,
            vault,
            persist_secret,
            GatewayPublication::Refresh,
        )
    }

    fn publish_saved_gateway(
        &self,
        home: &Path,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
        persist_secret: bool,
        mode: GatewayPublication,
    ) -> Result<bool, WorkbenchError> {
        // Only the Windows in-process portal consumes this mirror. Avoid
        // reading the vault or touching route state on other platforms.
        if !self.antigravity_route_mirror {
            return Ok(false);
        }
        let engine = self.connection_engine(policy, vault);
        let result =
            engine.with_antigravity_publication(home, |slot, profile, key, portal_edit| {
                let mode = match mode {
                    GatewayPublication::Recover if !portal_edit => GatewayPublication::Switch,
                    other => other,
                };
                let slot_str = match slot {
                    Slot::Provider => "provider",
                    Slot::Official => "official",
                };
                self.publish_antigravity_profile(slot_str, profile, key, persist_secret, mode)
            })?;
        Ok(result.transpose()?.is_some())
    }

    pub fn observe_antigravity_portal_warnings(
        &self,
        notify: impl Fn(&'static str) + Send + Sync + 'static,
    ) {
        let _ = self.antigravity_portal_warning.set(Box::new(notify));
    }

    // The primary transaction has committed. Returning an IPC error here
    // would invite retrying an already consumed confirmation or installation.
    fn mirror_committed_antigravity_profile(
        &self,
        home: &Path,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
        mode: GatewayPublication,
        warning: &'static str,
    ) {
        if self
            .publish_saved_gateway(home, policy, vault, vault.is_system_vault(), mode)
            .is_err()
        {
            if let Some(notify) = self.antigravity_portal_warning.get() {
                notify(warning);
            }
        }
    }

    pub fn sync_installed_antigravity_portal(
        &self,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
    ) {
        if !self.antigravity_route_mirror {
            return;
        }
        let sync = || -> Result<(), WorkbenchError> {
            let _phase = self.gateway_commit_guard()?;
            let home = self.connection_home(Client::Antigravity)?;
            if self.publish_saved_gateway(
                &home,
                policy,
                vault,
                vault.is_system_vault(),
                GatewayPublication::Refresh,
            )? && vault.is_system_vault()
            {
                let engine = self.connection_engine(policy, vault);
                if let Some(slot) =
                    engine.observe_antigravity_portal_profile(&home, |slot, _, _| slot)?
                {
                    engine.project_protected_gateway(&home, slot)?;
                }
            }
            Ok(())
        };
        if sync().is_err() {
            if let Some(notify) = self.antigravity_portal_warning.get() {
                notify("插件已安装，但 Antigravity 插件线路同步未完成。请在「更多配置操作」中更新插件后重试。");
            }
        }
    }

    pub fn connection_status_with_services(
        &self,
        client: Client,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
    ) -> Result<::connections::ConnectionStatus, WorkbenchError> {
        let home = self.connection_home(client)?;
        let engine = self.connection_engine(policy, vault);
        let status = engine.status(&home, client)?;
        if client == Client::Antigravity
            && !status.recovery_pending
            && self.uses_protected_gateway(vault)?
        {
            return self.gateway_status(&engine, &home, status);
        }
        Ok(status)
    }

    /// The native caller supplies only probe URLs from the compiled distribution.
    pub fn portal_probe_context(
        &self,
        client: Client,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
        endpoint_urls: &[&str],
    ) -> Result<::connections::PortalProbeContext, WorkbenchError> {
        if endpoint_urls.is_empty() || client == Client::ClaudeCode {
            return Ok(::connections::PortalProbeContext::Unavailable);
        }
        if client == Client::ClaudeDesktop {
            ::connections::require_local_desktop_configuration()?;
        }
        let home = self.connection_home(client)?;
        let engine = self.connection_engine(policy, vault);
        if client == Client::Antigravity
            && self.antigravity_route_mirror
            && vault.is_system_vault()
            && (self.uses_protected_gateway(vault)?
                || (self.active_root("antigravity").is_none() && self.gateway_pointer()?.is_some()))
        {
            return self.gateway_probe(&engine, &home, endpoint_urls, |binding, key| {
                self.check_gateway_key(binding, key)
            });
        }
        Ok(engine.portal_probe_context(&home, client, endpoint_urls)?)
    }

    pub fn preview_connection_switch(
        &self,
        client: Client,
        selection: Selection<'_>,
        policy: &EndpointPolicy,
    ) -> Result<SwitchPreview, WorkbenchError> {
        self.preview_connection_with_services(client, selection, policy, &SystemVault)
    }

    pub fn preview_connection_with_services(
        &self,
        client: Client,
        selection: Selection<'_>,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
    ) -> Result<SwitchPreview, WorkbenchError> {
        if client == Client::ClaudeDesktop {
            ::connections::require_local_desktop_configuration()?;
        }
        let home = self.connection_home(client)?;
        let engine = self.connection_engine(policy, vault);
        let preview = if client == Client::Antigravity && self.uses_protected_gateway(vault)? {
            engine.preview_portal_gateway(&home, selection)?
        } else {
            engine.preview(&home, client, selection)?
        };
        #[cfg(windows)]
        if client == Client::ClaudeDesktop && vault.is_system_vault() && preview.from != preview.to
        {
            return session_buckets::attach(&home, preview);
        }
        Ok(preview)
    }

    pub fn list_connection_profiles(
        &self,
        client: Client,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
    ) -> Result<Vec<::connections::SavedConnectionProfile>, WorkbenchError> {
        let home = self.connection_home(client)?;
        let engine = self.connection_engine(policy, vault);
        if client == Client::Antigravity && self.uses_protected_gateway(vault)? {
            return self.gateway_profile_rows(&engine, &home, |binding, key| {
                self.check_gateway_key(binding, key)
            });
        }
        Ok(engine.list_provider_profiles(&home, client)?)
    }

    /// Import is library-only. The client configuration and active slot are untouched.
    pub fn import_provided_profile(
        &self,
        client: Client,
        selection: Selection<'_>,
        name: Option<&str>,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
    ) -> Result<String, WorkbenchError> {
        let Selection::Provider(profile, key) = selection else {
            return Err(WorkbenchError::precondition("未提供服务商配置。"));
        };
        let home = self.connection_home(client)?;
        let _phase = self.operation_tracker.try_enter(
            "connection-import",
            tx_engine::next_tx_id("connection-import"),
            OperationPhase::Committing,
        )?;
        Ok(self
            .connection_engine(policy, vault)
            .import_provider_profile(&home, client, profile, key, name)?)
    }

    pub fn profile_balance_credential(
        &self,
        client: Client,
        profile_id: Option<&str>,
        endpoint_url: &str,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
    ) -> Result<Option<::connections::PortalProbeCredential>, WorkbenchError> {
        if client == Client::ClaudeDesktop {
            ::connections::require_local_desktop_configuration()?;
        }
        let home = self.connection_home(client)?;
        let engine = self.connection_engine(policy, vault);
        if client == Client::Antigravity && self.antigravity_route_mirror && vault.is_system_vault()
        {
            // The compiled in-process helper has no scan inventory. It can
            // only request a bound published route, never name another row.
            let helper = profile_id.is_none() && self.active_root("antigravity").is_none();
            if helper || self.uses_protected_gateway(vault)? {
                return self.gateway_balance(
                    &engine,
                    &home,
                    profile_id,
                    endpoint_url,
                    |binding, key| self.check_gateway_key(binding, key),
                );
            }
        }
        Ok(engine.profile_balance_credential(&home, client, profile_id, endpoint_url)?)
    }

    pub fn connection_profile_key(
        &self,
        client: Client,
        id: &str,
        base_url: &str,
        verification: Option<(&str, bool)>,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
    ) -> Result<zeroize::Zeroizing<String>, WorkbenchError> {
        let home = self.connection_home(client)?;
        Ok(self.connection_engine(policy, vault).checked_profile_key(
            &home,
            client,
            id,
            base_url,
            verification,
        )?)
    }

    pub fn delete_connection_profile(
        &self,
        client: Client,
        id: &str,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
    ) -> Result<bool, WorkbenchError> {
        self.delete_connection_profile_with_draft(client, id, policy, vault, None)
    }

    pub fn delete_connection_profile_with_draft(
        &self,
        client: Client,
        id: &str,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
        draft: Option<&PortalDraft<'_>>,
    ) -> Result<bool, WorkbenchError> {
        let home = self.connection_home(client)?;
        let _phase = self.operation_tracker.try_enter(
            "connection-delete",
            tx_engine::next_tx_id("connection-delete"),
            OperationPhase::Committing,
        )?;
        let engine = self.connection_engine(policy, vault);
        Ok(engine.delete_provider_with_draft(
            &home,
            client,
            id,
            draft.map(PortalDraft::deletion_binding),
            |slot| {
                if client != Client::Antigravity || !self.antigravity_route_mirror {
                    return Ok(());
                }
                if slot != Slot::Official {
                    return Err(gate_error(WorkbenchError::precondition(
                        "该档案当前正在使用中，请先切回官方或切换到其他档案后再删除。",
                    )));
                }
                self.clear_gateway_mirror(vault).map_err(gate_error)
            },
        )?)
    }

    pub fn stage_connection_provider(
        &self,
        selection: Selection<'_>,
        policy: &EndpointPolicy,
    ) -> Result<Option<String>, WorkbenchError> {
        let Selection::Provider(profile, api_key) = selection else {
            return Err(WorkbenchError::precondition(
                "仅第三方服务商配置支持直接保存。",
            ));
        };
        Ok(self
            .connection_engine(policy, &SystemVault)
            .stage_provider(profile, api_key)?)
    }

    pub fn save_connection_provider_with_services<'s>(
        &self,
        client: Client,
        choice: impl Into<::connections::ProfileChoice<'s>>,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
    ) -> Result<::connections::ConnectionStatus, WorkbenchError> {
        let ::connections::ProfileChoice { selection, entry } = choice.into();
        let Selection::Provider(profile, api_key) = selection else {
            return Err(WorkbenchError::precondition(
                "仅第三方服务商配置支持直接保存。",
            ));
        };
        if client == Client::ClaudeDesktop {
            ::connections::require_local_desktop_configuration()?;
        }
        let home = self.connection_home(client)?;
        let tx = tx_engine::next_tx_id("connection-save");
        let _phase =
            self.operation_tracker
                .try_enter("connection-save", tx, OperationPhase::Committing)?;
        let engine = self.connection_engine(policy, vault);
        let (status, keep_running) = if client == Client::Antigravity
            && self.uses_protected_gateway(vault)?
        {
            self.save_gateway_profile(&engine, &home, profile, api_key, entry, |binding, key| {
                self.check_gateway_key(binding, key)
            })?
        } else {
            (
                engine.save_provider_with_entry(&home, client, profile, api_key, entry)?,
                false,
            )
        };
        if client == Client::Antigravity && self.antigravity_route_mirror && !keep_running {
            self.mirror_committed_antigravity_profile(
                &home,
                policy,
                vault,
                GatewayPublication::Refresh,
                "配置已保存，但 Antigravity 插件线路同步未完成。请在「更多配置操作」中更新插件后重试。",
            );
        }
        Ok(status)
    }

    pub fn confirm_connection_switch(
        &self,
        client: Client,
        selection: Selection<'_>,
        policy: &EndpointPolicy,
        confirmation: &str,
    ) -> Result<Slot, WorkbenchError> {
        self.confirm_connection_with_services(
            client,
            selection,
            policy,
            confirmation,
            &SystemVault,
            &SystemProcessProbe,
        )
    }

    pub fn confirm_connection_with_services<'s>(
        &self,
        client: Client,
        choice: impl Into<::connections::ProfileChoice<'s>>,
        policy: &EndpointPolicy,
        confirmation: &str,
        vault: &dyn CredentialVault,
        probe: &dyn ProcessProbe,
    ) -> Result<Slot, WorkbenchError> {
        let home = self.connection_home(client)?;
        let tx = tx_engine::next_tx_id("connection-confirm");
        #[cfg(windows)]
        let (confirmation, sessions) = if client == Client::ClaudeDesktop && vault.is_system_vault()
        {
            session_buckets::confirmed(&home, confirmation)?
        } else {
            (confirmation, None)
        };
        let phase =
            self.operation_tracker
                .try_enter("connection-switch", tx, OperationPhase::Preparing)?;
        // The engine calls this gate before taking the home lock or staging
        // pending.json and SQLite copies. Repeated checks keep the same guard.
        let closed = || {
            phase
                .checkpoint()
                .and_then(|_| self.connection_client_closed(client, probe))
                .and_then(|_| phase.transition(OperationPhase::Committing))
                .map_err(gate_error)
        };
        let commit = || {
            #[cfg(windows)]
            if let Some(plan) = &sessions {
                plan.verify().map_err(gate_error)?;
            }
            phase.checkpoint().map_err(gate_error)
        };
        let engine = self.connection_engine(policy, vault);
        let slot = if client == Client::Antigravity && self.uses_protected_gateway(vault)? {
            engine.confirm_portal_gateway(&home, choice.into(), confirmation, &closed, &commit)?
        } else {
            engine.confirm_with_gate(&home, client, choice, confirmation, &closed, &commit)?
        };
        if client == Client::Antigravity && self.antigravity_route_mirror {
            self.mirror_committed_antigravity_profile(
                &home,
                policy,
                vault,
                GatewayPublication::Switch,
                "线路已切换，但 Antigravity 插件线路同步未完成。请在「更多配置操作」中更新插件后重试。",
            );
        }
        // Only Windows has a verified mapping between the 1P and 3P desktop
        // session buckets. Keep the macOS account histories separate.
        #[cfg(windows)]
        if let Some(plan) = sessions {
            plan.execute(self, slot, probe, policy, vault)
                .map_err(|_| {
                    WorkbenchError::precondition(
                        "线路已切换，但 Claude 会话同步未完成。请核对账号和组织后重新预览。",
                    )
                })?;
        }
        Ok(slot)
    }

    pub fn recover_connection_switch(
        &self,
        client: Client,
        policy: &EndpointPolicy,
    ) -> Result<Slot, WorkbenchError> {
        self.recover_connection_with_services(client, policy, &SystemVault, &SystemProcessProbe)
    }

    pub fn recover_connection_with_services(
        &self,
        client: Client,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
        probe: &dyn ProcessProbe,
    ) -> Result<Slot, WorkbenchError> {
        self.recover_connection_with_commit(client, policy, vault, probe)
            .map(|(slot, _)| slot)
    }

    /// Only a recovered commit authorizes post-switch effects. Neither the
    /// current slot nor an Ok result alone proves that a switch occurred.
    pub fn recover_connection_with_commit(
        &self,
        client: Client,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
        probe: &dyn ProcessProbe,
    ) -> Result<(Slot, bool), WorkbenchError> {
        let home = self.connection_home(client)?;
        self.recover_connection_at(&home, client, policy, vault, probe)
    }

    fn recover_connection_at(
        &self,
        home: &Path,
        client: Client,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
        probe: &dyn ProcessProbe,
    ) -> Result<(Slot, bool), WorkbenchError> {
        let tx = tx_engine::next_tx_id("connection-recover");
        let _phase = self.operation_tracker.try_enter(
            "connection-recovery",
            tx,
            OperationPhase::Committing,
        )?;
        let closed = || {
            self.connection_client_closed(client, probe)
                .map_err(gate_error)
        };
        let (slot, committed) = self
            .connection_engine(policy, vault)
            .recover_with_commit(home, client, &closed)?;
        if committed && client == Client::Antigravity && self.antigravity_route_mirror {
            self.mirror_committed_antigravity_profile(
                home,
                policy,
                vault,
                GatewayPublication::Recover,
                "已恢复连接事务，但未能更新插件线路。请重新同步插件。",
            );
        }
        Ok((slot, committed))
    }
}

#[cfg(test)]
pub(super) mod tests;
