//! Guarded Windows pure-ASAR coordinator for Antigravity App's in-process fixed bottom bar,
//! tray route switcher, and non-secret gateway route state persistence.
//!
//! Enforces:
//! - Pure-ASAR zero-binary-mutation invariant (`exe_path = None` — `Antigravity.exe` untouched).
//! - Refuses macOS `.app` bundles (modifying `app.asar` breaks notarization/`CodeResources`).
//! - Composes cleanly with `CCA_I18N` localization: removing the portal restores byte-exact
//!   stock `app.asar` when localization is absent, or strips ONLY `CCA_AG_PORTAL` sentinels
//!   when localization is present.
//! - Route state JSON on disk stores ONLY non-secret routing metadata (`secretRef`, HTTPS URL,
//!   wire protocol, models/tiers) — never raw API keys.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use ::connections::vault::GatewayCredential;
pub use adapter_antigravity::portal_patch::AntigravityPortalWebAction;
use adapter_antigravity::portal_patch::{
    inspect_antigravity_portal_state, AntigravityPortalConfig,
};
use adapter_antigravity::{
    gateway::normalize_gateway_url, AntigravityGatewayRoute, AntigravityGatewayWireProtocol,
};
use fs_guard::is_symlink_or_reparse;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::antigravity::ReadOnlyExeFallbackVerifier;
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityPortalApplyResult {
    pub tx_id: String,
    pub already_up_to_date: bool,
    pub touched_entries: Vec<String>,
    pub route_state_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityPortalRemoveResult {
    pub tx_id: String,
    pub preserved_localization: bool,
    pub already_clean: bool,
}

/// Optional brand visuals and allowlisted web links compiled from the build flavor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AntigravityPortalExtras {
    pub balance_helper: Option<(String, String)>,
    pub badge_icon_data_url: Option<String>,
    pub theme_accent: Option<String>,
    pub actions: Vec<AntigravityPortalWebAction>,
}

/// Non-secret route state file consumed by Antigravity App's `dist/cca-ag-portal.cjs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityPortalRouteState {
    pub slot: String,
    pub gateway_url: String,
    pub wire_protocol: String,
    pub provider_label: String,
    pub secret_ref: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub generation: String,
    pub models: Vec<String>,
    pub tier_pro: String,
    pub tier_flash: String,
    pub tier_flash_lite: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum GatewayPublication {
    Manual,
    Configure,
    // A recovered portal edit can only refresh an existing, matching route.
    // Recovery of an explicit switch is promoted to Switch by the coordinator.
    Recover,
    Refresh,
    Switch,
}

// Saving another profile must not invalidate the running server's launch
// credential. Compare the complete effective route before reading a secret.
#[cfg(any(windows, test))]
fn retain_verified_binding(
    next: &mut AntigravityPortalRouteState,
    previous: Option<&AntigravityPortalRouteState>,
    mode: GatewayPublication,
    verify: impl FnOnce(&GatewayCredential) -> bool,
) -> bool {
    let Some(route) = previous.filter(|_| mode == GatewayPublication::Refresh) else {
        return false;
    };
    if route.secret_ref.is_empty() || route.generation.is_empty() {
        return false;
    }
    let mut candidate = next.clone();
    candidate.secret_ref.clone_from(&route.secret_ref);
    candidate.generation.clone_from(&route.generation);
    if &candidate != route
        || !verify(&GatewayCredential {
            secret_ref: route.secret_ref.clone(),
            generation: route.generation.clone(),
            gateway_url: route.gateway_url.clone(),
            wire_protocol: route.wire_protocol.clone(),
        })
    {
        return false;
    }
    *next = candidate;
    true
}

impl OperationCoordinator {
    /// Default non-secret route state JSON file stored under CCA's own `SharedStateRoot`.
    pub fn antigravity_portal_route_state_path(&self) -> PathBuf {
        self.shared_state
            .base_dir()
            .join("flavors")
            .join(crate::flavor_state_id(&self.flavor_id))
            .join("antigravity-portal-route.json")
    }

    /// Atomically persist non-secret Antigravity App gateway route metadata (either `"official"`
    /// or `"provider"` with OpenAI/GenAI wire protocol). Never stores plaintext API keys.
    pub fn save_antigravity_gateway_route_state(
        &self,
        route: Option<&AntigravityGatewayRoute>,
        provider_label: &str,
        secret_ref: &str,
    ) -> Result<PathBuf, WorkbenchError> {
        let tx_id = tx_engine::next_tx_id("ag-route");
        let guard = self.operation_tracker.try_enter(
            "antigravity-route-save",
            &tx_id,
            OperationPhase::Committing,
        )?;
        let state = match route {
            None => AntigravityPortalRouteState {
                slot: "official".into(),
                gateway_url: String::new(),
                wire_protocol: "openai".into(),
                provider_label: String::new(),
                secret_ref: String::new(),
                generation: String::new(),
                models: Vec::new(),
                tier_pro: String::new(),
                tier_flash: String::new(),
                tier_flash_lite: String::new(),
            },
            Some(r) => {
                let normalized_url = normalize_gateway_url(&r.base_url, r.wire_protocol)?;
                if secret_ref.trim().is_empty() || secret_ref.chars().any(char::is_control) {
                    return Err(WorkbenchError::precondition(
                        "网关密钥引用不能为空或包含控制字符。",
                    ));
                }
                AntigravityPortalRouteState {
                    slot: "provider".into(),
                    gateway_url: normalized_url,
                    wire_protocol: r.wire_protocol.as_str().into(),
                    provider_label: provider_label.trim().to_string(),
                    secret_ref: secret_ref.trim().to_string(),
                    generation: String::new(),
                    models: r.models.clone(),
                    tier_pro: r.tier_pro.clone().unwrap_or_default(),
                    tier_flash: r.tier_flash.clone().unwrap_or_default(),
                    tier_flash_lite: r.tier_flash_lite.clone().unwrap_or_default(),
                }
            }
        };
        let state_path =
            self.write_antigravity_route(&state, &tx_id, None, GatewayPublication::Manual)?;
        guard.transition(OperationPhase::Finishing)?;
        Ok(state_path)
    }

    /// Persist Antigravity's gateway API key into the OS credential store and write matching
    /// non-secret route metadata into `antigravity-portal-route.json` with the requested active
    /// slot (`"official"` or `"provider"`). Keeping `gatewayUrl` + `secretRef` populated even on
    /// `"official"` allows seamless 5-hour-cycle in-window hot switches (`official <-> provider`).
    pub fn sync_antigravity_portal_route_from_profile(
        &self,
        slot: &str,
        profile: &::connections::ProviderProfile,
        api_key: &str,
        persist_secret: bool,
    ) -> Result<PathBuf, WorkbenchError> {
        let _phase = self.gateway_commit_guard()?;
        self.publish_antigravity_profile(
            slot,
            profile,
            api_key,
            persist_secret,
            GatewayPublication::Configure,
        )
    }

    pub(super) fn publish_antigravity_profile(
        &self,
        slot: &str,
        profile: &::connections::ProviderProfile,
        api_key: &str,
        persist_secret: bool,
        mode: GatewayPublication,
    ) -> Result<PathBuf, WorkbenchError> {
        let wire_protocol = match profile.wire_protocol.as_deref().map(str::trim) {
            Some("genai") => AntigravityGatewayWireProtocol::GenAi,
            _ => AntigravityGatewayWireProtocol::OpenAi,
        };
        let normalized_url = normalize_gateway_url(&profile.base_url, wire_protocol)?;
        let host_label = normalized_url
            .split_once("://")
            .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(""))
            .unwrap_or("")
            .trim()
            .to_string();
        let tx_id = tx_engine::next_tx_id("ag-route-sync");
        let state = AntigravityPortalRouteState {
            slot: if slot == "provider" {
                "provider".into()
            } else {
                "official".into()
            },
            gateway_url: normalized_url,
            wire_protocol: wire_protocol.as_str().into(),
            provider_label: host_label,
            secret_ref: ::connections::vault::ANTIGRAVITY_PORTAL_SECRET_TARGET.into(),
            generation: String::new(),
            models: if profile.model.trim().is_empty() {
                Vec::new()
            } else {
                vec![profile.model.trim().to_string()]
            },
            tier_pro: String::new(),
            tier_flash: String::new(),
            tier_flash_lite: String::new(),
        };
        self.write_antigravity_route(&state, &tx_id, persist_secret.then_some(api_key), mode)
    }

    // A running language server may have selected a different slot from the
    // workbench. Rotate the credential without rebuilding that route or its tiers.
    pub(super) fn rotate_antigravity_portal_secret(
        &self,
        profile: &::connections::ProviderProfile,
        key: Option<&str>,
        previous_model: Option<&str>,
    ) -> Result<(), WorkbenchError> {
        let path = self.antigravity_portal_route_state_path();
        let conflict = || WorkbenchError::precondition("Antigravity 网关已变化，请重新核对线路。");
        let parent = path.parent().ok_or_else(conflict)?;
        if is_symlink_or_reparse(parent).unwrap_or(true) {
            return Err(conflict());
        }
        let tx = tx_engine::next_tx_id("ag-portal-key");
        tx_engine::checked_path(&path)?;
        let _lock = if key.is_some() || previous_model.is_some() {
            Some(self.shared_state.try_acquire_lock(
                parent,
                &self.flavor_id,
                &tx,
                "antigravity-route-save",
            )?)
        } else {
            None
        };
        let metadata = fs::symlink_metadata(&path).map_err(|_| conflict())?;
        if !metadata.is_file()
            || metadata.len() > 64 * 1024
            || is_symlink_or_reparse(&path).unwrap_or(true)
        {
            return Err(conflict());
        }
        let mut route: AntigravityPortalRouteState =
            serde_json::from_slice(&fs::read(&path).map_err(|_| conflict())?)
                .map_err(|_| conflict())?;
        let wire = if profile.wire_protocol.as_deref() == Some("genai") {
            AntigravityGatewayWireProtocol::GenAi
        } else {
            AntigravityGatewayWireProtocol::OpenAi
        };
        let reference = ::connections::vault::ANTIGRAVITY_PORTAL_SECRET_TARGET;
        if !matches!(route.slot.as_str(), "official" | "provider")
            || (!route.secret_ref.is_empty()
                && route.secret_ref != reference
                && !GatewayCredential::valid_target(&self.flavor_id, &route.secret_ref))
            || route.wire_protocol != wire.as_str()
            || route.gateway_url != normalize_gateway_url(&profile.base_url, wire)?
        {
            return Err(conflict());
        }
        let mut changed = false;
        if let Some(previous) = previous_model.filter(|old| *old != profile.model) {
            if let Some(first) = route.models.first_mut() {
                if first != previous && *first != profile.model {
                    return Err(conflict());
                }
                first.clone_from(&profile.model);
            } else {
                route.models.push(profile.model.clone());
            }
            changed = true;
        }
        if let Some(key) = key {
            let previous = route.secret_ref.clone();
            self.stage_gateway_credential(&mut route, &previous, &tx, key)?;
            changed = true;
        }
        if changed {
            tx_engine::write_atomic_json(&path, &route, &tx)?;
        }
        Ok(())
    }

    fn stage_gateway_credential(
        &self,
        route: &mut AntigravityPortalRouteState,
        previous: &str,
        tx: &str,
        key: &str,
    ) -> Result<(), WorkbenchError> {
        let target = GatewayCredential::next_target(&self.flavor_id, previous);
        GatewayCredential {
            secret_ref: target.clone(),
            generation: tx.to_owned(),
            gateway_url: route.gateway_url.clone(),
            wire_protocol: route.wire_protocol.clone(),
        }
        .publish(&self.gateway_store, &self.flavor_id, key)?;
        route.generation = tx.to_owned();
        route.secret_ref = target;
        Ok(())
    }

    fn write_antigravity_route(
        &self,
        state: &AntigravityPortalRouteState,
        tx_id: &str,
        secret: Option<&str>,
        mode: GatewayPublication,
    ) -> Result<PathBuf, WorkbenchError> {
        if !self.antigravity_route_mirror {
            return Err(WorkbenchError::precondition(
                "当前平台或发行版未启用 Antigravity 进程内插件的线路同步。",
            ));
        }
        let state_path = self.antigravity_portal_route_state_path();
        tx_engine::checked_path(&state_path)?;
        if let Some(parent) = state_path.parent() {
            if fs::symlink_metadata(parent).is_ok() && is_symlink_or_reparse(parent).unwrap_or(true)
            {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    "Antigravity 路由状态目录为符号链接或重解析点，已拒绝写入。",
                ));
            }
            tx_engine::create_synced_directories(parent)?;
        }
        let lock_root = state_path
            .parent()
            .unwrap_or_else(|| self.shared_state.base_dir());
        let _lock = self.shared_state.try_acquire_lock(
            lock_root,
            &self.flavor_id,
            tx_id,
            "antigravity-route-save",
        )?;
        if fs::symlink_metadata(&state_path).is_ok()
            && is_symlink_or_reparse(&state_path).unwrap_or(true)
        {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "Antigravity 路由状态文件为符号链接或重解析点，已拒绝写入。",
            ));
        }
        let mut next = state.clone();
        let previous = if mode == GatewayPublication::Manual {
            None
        } else {
            self.gateway_pointer()?
        };
        if mode == GatewayPublication::Recover && previous.is_none() {
            return Err(WorkbenchError::precondition(
                "无法核对 Antigravity 原有网关线路。",
            ));
        }
        if let Some(route) = &previous {
            if !matches!(route.slot.as_str(), "official" | "provider") {
                return Err(WorkbenchError::precondition("Antigravity 路由状态异常。"));
            }
            let same_gateway =
                next.gateway_url == route.gateway_url && next.wire_protocol == route.wire_protocol;
            // Only an explicit selection can move an official session onto a
            // different provider. Saving credentials merely prepares its URL.
            if mode == GatewayPublication::Recover && !same_gateway {
                return Err(WorkbenchError::precondition(
                    "Antigravity 网关已变化，请重新核对线路。",
                ));
            }
            if matches!(
                mode,
                GatewayPublication::Refresh | GatewayPublication::Recover
            ) || (same_gateway && mode == GatewayPublication::Configure)
            {
                next.slot.clone_from(&route.slot);
            }
            if same_gateway {
                if route.models.len() > 1
                    || !route.tier_pro.is_empty()
                    || !route.tier_flash.is_empty()
                    || !route.tier_flash_lite.is_empty()
                {
                    next.models.clone_from(&route.models);
                    next.tier_pro.clone_from(&route.tier_pro);
                    next.tier_flash.clone_from(&route.tier_flash);
                    next.tier_flash_lite.clone_from(&route.tier_flash_lite);
                }
                if !route.provider_label.is_empty() {
                    next.provider_label.clone_from(&route.provider_label);
                }
                if secret.is_none() {
                    next.secret_ref.clone_from(&route.secret_ref);
                    next.generation.clone_from(&route.generation);
                }
            } else if matches!(
                mode,
                GatewayPublication::Refresh | GatewayPublication::Configure
            ) && route.slot == "provider"
            {
                return Err(WorkbenchError::precondition(
                    "请先确认切换线路，再更新 Antigravity 当前网关。",
                ));
            }
        }
        if let Some(key) = secret {
            #[cfg(windows)]
            let retained = retain_verified_binding(&mut next, previous.as_ref(), mode, |binding| {
                self.gateway_store
                    .read_bound(binding, &self.flavor_id)
                    .is_ok_and(|stored| stored.as_slice() == key.as_bytes())
            });
            #[cfg(not(windows))]
            let retained = false;
            if !retained {
                let previous = previous.as_ref().map_or("", |route| &route.secret_ref);
                self.stage_gateway_credential(&mut next, previous, tx_id, key)?;
            }
        }
        // The running App can change its slot outside the manager's lock.
        if mode != GatewayPublication::Manual && previous != self.gateway_pointer()? {
            return Err(WorkbenchError::precondition(
                "Antigravity 网关已变化，请重新核对线路。",
            ));
        }
        if previous.as_ref() == Some(&next) {
            return Ok(state_path);
        }
        tx_engine::write_atomic_json(&state_path, &next, tx_id)?;
        Ok(state_path)
    }

    /// Install or idempotently update Antigravity App's in-process sidebar/bottom portal, tray
    /// switcher, and in-window `language_server` gateway reload hooks via pure-ASAR WAL commit.
    pub fn apply_antigravity_in_process_portal(
        &self,
        asar_path: &Path,
        brand_name: &str,
        balance_endpoint_url: Option<String>,
        website_url: Option<String>,
        allow_route_switch: bool,
        probe: &dyn ProcessProbe,
    ) -> Result<AntigravityPortalApplyResult, WorkbenchError> {
        self.apply_antigravity_in_process_portal_with_extras(
            asar_path,
            brand_name,
            balance_endpoint_url,
            website_url,
            allow_route_switch,
            AntigravityPortalExtras::default(),
            probe,
        )
    }

    /// Install or idempotently update Antigravity App's in-process portal with optional brand
    /// icon, theme accent, and allowlisted web actions from the build flavor.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_antigravity_in_process_portal_with_extras(
        &self,
        asar_path: &Path,
        brand_name: &str,
        balance_endpoint_url: Option<String>,
        website_url: Option<String>,
        allow_route_switch: bool,
        extras: AntigravityPortalExtras,
        probe: &dyn ProcessProbe,
    ) -> Result<AntigravityPortalApplyResult, WorkbenchError> {
        let route_state_path = self.antigravity_portal_route_state_path();
        let config = AntigravityPortalConfig {
            brand_name: brand_name.trim().to_string(),
            model_endpoint: None,
            validation_protocol: None,
            allow_custom_endpoints: false,
            route_state_path: route_state_path.display().to_string(),
            balance_endpoint_url,
            balance_helper: extras.balance_helper,
            website_url,
            allow_route_switch,
            badge_icon_data_url: extras.badge_icon_data_url,
            theme_accent: extras.theme_accent,
            actions: extras.actions,
        };

        self.apply_antigravity_portal_config(asar_path, config, probe)
    }

    /// Use the same distribution configuration as the read-only plugin check.
    pub fn apply_antigravity_portal_config(
        &self,
        asar_path: &Path,
        config: AntigravityPortalConfig,
        probe: &dyn ProcessProbe,
    ) -> Result<AntigravityPortalApplyResult, WorkbenchError> {
        if config.route_state_path
            != self
                .antigravity_portal_route_state_path()
                .display()
                .to_string()
        {
            return Err(WorkbenchError::precondition(
                "Antigravity 线路状态路径不匹配。",
            ));
        }
        if self
            .flavor_id
            .eq_ignore_ascii_case(crate::default_flavor_id())
        {
            return Err(WorkbenchError::precondition(
                "当前构建配置未启用进程内客户端入口。",
            ));
        }
        if !cfg!(windows) {
            return Err(WorkbenchError::precondition(
                "Antigravity 进程内固定底栏仅支持 Windows（macOS 请使用原生插件以保留公证签名）。",
            ));
        }
        let target = self.resolve_install_target_from_asar("antigravity", asar_path)?;
        let pure_target = Self::archive_target(&target);
        let tx_id = tx_engine::next_tx_id("ag-portal-install");
        let base_verifier = self.signature_verifier_for("antigravity");
        let sig_verifier_owned =
            ReadOnlyExeFallbackVerifier::for_target(&target, base_verifier.as_ref());
        let sig_verifier: &dyn SignatureVerifier = &sig_verifier_owned;

        let session = self.begin_mutation(
            &pure_target,
            InstallMutation::AntigravityPortalInstall,
            &tx_id,
            [],
            sig_verifier,
            probe,
        )?;
        let lock = &session.locks.install;
        let pure_target = &session.target;

        session.phase.checkpoint()?;
        let scratch = electron_state::PatchScratch::planning(lock)?;
        let driver = ClientDriver::open(self, &session, sig_verifier)?;
        let sink = asar_core::spooled_replacements(scratch.path());
        let languages = driver.saved_language(self, &sink)?;
        if languages.is_none() && inspect_antigravity_portal_state(&pure_target.primary_asar)?.1 {
            return Err(crate::compatibility::missing_pack());
        }
        let retained_language = languages.is_some();
        let layers = languages.map_or_else(|| driver.stock(), Ok)?;
        let mut plan =
            adapter_antigravity::portal_patch::plan_on_view(layers.view(), &config, &sink)?;
        let archives = driver.plugin(layers, plan.spec)?;
        let unchanged =
            archives.unchanged() && tx_engine::fault_injection::current() == CrashPoint::None;
        if unchanged {
            self.verified_noop(
                &session,
                sig_verifier,
                "antigravity-portal-install",
                "Antigravity 进程内固定底栏幂等复核通过（零字节重写）",
                || "Antigravity 进程内固定底栏幂等复核通过（零字节重写）".to_owned(),
            )?
            .ok_or_else(|| {
                WorkbenchError::new(
                    ErrorCode::ManualReviewRequired,
                    "检测到进程内入口但基线状态或活动备份不一致，请先检查并还原。",
                )
            })?;
            plan.touched_entries.clear();
        } else {
            let note = format!(
                "安装 Antigravity 进程内固定底栏与原生网关切线（{}，修改 {} 项）",
                config.brand_name,
                plan.touched_entries.len()
            );
            self.commit_archives(&session, &archives, &[], None, sig_verifier, &note)?;
            session.enter_finishing()?;
            self.clear_client_code_cache(&session.target);
        }
        self.remember_compatibility(
            &session.target,
            crate::compatibility::Change::plugin(true, retained_language),
        );
        Ok(AntigravityPortalApplyResult {
            tx_id,
            already_up_to_date: unchanged,
            touched_entries: plan.touched_entries,
            route_state_path: config.route_state_path,
        })
    }

    /// Remove Antigravity App's in-process portal cleanly:
    /// - If `CCA_I18N` localization is also installed, strips ONLY `CCA_AG_PORTAL` sentinels
    ///   so localization stays active.
    /// - Otherwise restores the exact original stock `app.asar` from the versioned backup.
    pub fn remove_antigravity_in_process_portal(
        &self,
        asar_path: &Path,
        probe: &dyn ProcessProbe,
    ) -> Result<AntigravityPortalRemoveResult, WorkbenchError> {
        self.remove_antigravity_with_projection(asar_path, probe, None)
    }

    pub fn remove_antigravity_with_projection(
        &self,
        asar_path: &Path,
        probe: &dyn ProcessProbe,
        gateway: Option<(&crate::EndpointPolicy, &dyn crate::CredentialVault)>,
    ) -> Result<AntigravityPortalRemoveResult, WorkbenchError> {
        if !cfg!(windows) {
            return Err(WorkbenchError::precondition(
                "Antigravity 进程内固定底栏移除仅支持 Windows。",
            ));
        }
        let target = self.resolve_install_target_from_asar("antigravity", asar_path)?;
        let pure_target = Self::archive_target(&target);
        let tx_id = tx_engine::next_tx_id("ag-portal-remove");
        let base_verifier = self.signature_verifier_for("antigravity");
        let sig_verifier_owned =
            ReadOnlyExeFallbackVerifier::for_target(&target, base_verifier.as_ref());
        let sig_verifier: &dyn SignatureVerifier = &sig_verifier_owned;

        let session = self.begin_mutation(
            &pure_target,
            InstallMutation::AntigravityPortalRemove,
            &tx_id,
            [],
            sig_verifier,
            probe,
        )?;
        let lock = &session.locks.install;
        let pure_target = &session.target;

        let (has_portal, has_i18n) = inspect_antigravity_portal_state(&pure_target.primary_asar)?;
        if !has_portal {
            session.enter_finishing()?;
            self.remember_compatibility(
                &session.target,
                crate::compatibility::Change::plugin(false, has_i18n),
            );
            return Ok(AntigravityPortalRemoveResult {
                tx_id,
                preserved_localization: has_i18n,
                already_clean: true,
            });
        }

        let handoff = gateway
            .filter(|(_, vault)| self.antigravity_route_mirror && vault.is_system_vault())
            .map(|(policy, vault)| {
                self.require_active_root("antigravity", &session.target.install_root)?;
                self.prepare_native_gateway_restore(policy, vault)
            })
            .transpose()?;
        let project = || {
            handoff.map_or(Ok(()), |apply| {
                apply().map_err(|error| error.context("插件已移除，Antigravity 网关配置移交未完成"))
            })
        };
        let driver = ClientDriver::open(self, &session, sig_verifier)?;
        let scratch = electron_state::PatchScratch::planning(lock)?;
        let sink = asar_core::spooled_replacements(scratch.path());
        let language = driver.saved_language(self, &sink)?;
        if language.is_none() && has_i18n {
            return Err(crate::compatibility::missing_pack());
        }
        if let Some(language) = language {
            let archives = driver.bind(language)?;
            self.commit_archives(
                &session,
                &archives,
                &[],
                None,
                sig_verifier,
                "移除 Antigravity 进程内固定底栏（保留既有汉化）",
            )?;
            session.enter_finishing()?;
            self.clear_client_code_cache(&session.target);
            self.remember_compatibility(
                &session.target,
                crate::compatibility::Change::Plugin(false),
            );
            project()?;
            return Ok(AntigravityPortalRemoveResult {
                tx_id,
                preserved_localization: true,
                already_clean: false,
            });
        }

        let _journal = execute_versioned_restore_with_precommit(
            lock,
            pure_target,
            &[],
            None,
            &tx_id,
            &self.flavor_id,
            sig_verifier,
            &self.audit_store,
            &mut || session.enter_wal_commit(),
        )
        .map_err(|e| self.baseline_error(&session.phase, lock, pure_target, e))?;

        session.enter_finishing()?;
        self.clear_client_code_cache(&session.target);
        self.remember_compatibility(
            &session.target,
            crate::compatibility::Change::PluginOnly(false),
        );
        project()?;
        Ok(AntigravityPortalRemoveResult {
            tx_id,
            preserved_localization: false,
            already_clean: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_gateway_refresh_preserves_only_an_authenticated_generation() {
        let prior = AntigravityPortalRouteState {
            slot: "provider".into(),
            gateway_url: "https://gateway.example/v1".into(),
            wire_protocol: "openai".into(),
            provider_label: "fixture".into(),
            secret_ref: GatewayCredential::next_target("fixture", ""),
            generation: "bound".into(),
            models: vec!["current".into()],
            tier_pro: "custom".into(),
            tier_flash: String::new(),
            tier_flash_lite: String::new(),
        };
        let mut requested = prior.clone();
        requested.secret_ref = ::connections::vault::ANTIGRAVITY_PORTAL_SECRET_TARGET.into();
        requested.generation.clear();
        let refresh = |incoming: &str, stored: Option<&str>, old: &AntigravityPortalRouteState| {
            let mut next = requested.clone();
            let keep = retain_verified_binding(
                &mut next,
                Some(old),
                GatewayPublication::Refresh,
                |binding| {
                    binding.secret_ref == prior.secret_ref
                        && binding.generation == prior.generation
                        && binding.gateway_url == prior.gateway_url
                        && binding.wire_protocol == prior.wire_protocol
                        && stored == Some(incoming)
                },
            );
            if keep {
                assert_eq!(next, prior);
            } else {
                assert_eq!(next, requested);
            }
            keep
        };
        assert!(refresh("key-A", Some("key-A"), &prior));
        assert!(!refresh("key-B", Some("key-A"), &prior));
        assert!(!refresh("key-A", None, &prior));
        for field in [
            "slot",
            "gatewayUrl",
            "wireProtocol",
            "providerLabel",
            "generation",
            "secretRef",
            "tierPro",
            "tierFlash",
            "tierFlashLite",
            "models",
        ] {
            let mut value = serde_json::to_value(&prior).unwrap();
            value[field] = if field == "models" {
                serde_json::json!(["other"])
            } else {
                "other".into()
            };
            let changed = serde_json::from_value(value).unwrap();
            assert!(!refresh("key-A", Some("key-A"), &changed), "{field}");
        }
        for mode in [
            GatewayPublication::Switch,
            GatewayPublication::Recover,
            GatewayPublication::Configure,
        ] {
            let mut next = requested.clone();
            assert!(!retain_verified_binding(
                &mut next,
                Some(&prior),
                mode,
                |_| { panic!("only a refresh may keep the existing credential") }
            ));
        }
    }

    #[test]
    fn route_mirror_requires_a_supported_platform_and_explicit_build_capability() {
        let tmp = tempfile::tempdir().unwrap();
        for (flavor, enabled) in [
            (crate::default_flavor_id(), true),
            ("fixture", false),
            ("fixture", true),
        ] {
            let c = OperationCoordinator::new(
                SharedStateRoot::with_base_dir(tmp.path().join("shared")),
                PathGuard::empty(),
                AuditStore::open(tmp.path().join("audit.jsonl")),
                flavor,
            )
            .with_antigravity_route_mirror(enabled);
            assert_eq!(
                c.antigravity_route_mirror,
                cfg!(windows) && flavor == "fixture" && enabled
            );
            if !c.antigravity_route_mirror {
                assert!(c
                    .save_antigravity_gateway_route_state(None, "", "")
                    .is_err());
                assert!(!c.antigravity_portal_route_state_path().exists());
            }
        }
    }

    #[test]
    fn sync_antigravity_portal_route_writes_non_secret_metadata_for_official_and_provider_slots() {
        let tmp = tempfile::tempdir().unwrap();
        let coordinator = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(tmp.path().join("shared")),
            PathGuard::empty(),
            AuditStore::open(tmp.path().join("audit.jsonl")),
            "fixture",
        )
        .with_antigravity_route_mirror(true);
        let secret = "sk-fixture-secret-must-never-hit-json";
        let profile = ::connections::ProviderProfile {
            base_url: "https://gateway.example.com".into(),
            model: "gemini-4-carbon".into(),
            sonnet_model: None,
            opus_model: None,
            haiku_model: None,
            subagent_model: None,
            wire_protocol: Some("openai".into()),
            context_window: None,
        };

        if !cfg!(windows) {
            assert!(coordinator
                .sync_antigravity_portal_route_from_profile("official", &profile, secret, false)
                .is_err());
            assert!(coordinator
                .save_antigravity_gateway_route_state(None, "", "")
                .is_err());
            assert!(!coordinator.antigravity_portal_route_state_path().exists());
            return;
        }
        let path = coordinator
            .sync_antigravity_portal_route_from_profile("official", &profile, secret, false)
            .unwrap();
        let raw = fs::read_to_string(&path).unwrap();
        assert!(!raw.contains(secret));
        let parsed: AntigravityPortalRouteState = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.slot, "official");
        assert_eq!(parsed.gateway_url, "https://gateway.example.com/v1");
        assert_eq!(parsed.wire_protocol, "openai");
        assert_eq!(parsed.provider_label, "gateway.example.com");
        assert_eq!(
            parsed.secret_ref,
            ::connections::vault::ANTIGRAVITY_PORTAL_SECRET_TARGET
        );
        assert_eq!(parsed.models, vec!["gemini-4-carbon".to_string()]);

        // The App can switch independently from current.json. A library
        // save must keep that live decision and the custom model assignments.
        let mut live = parsed.clone();
        live.slot = "provider".into();
        live.models.push("extra-model".into());
        live.tier_pro = "extra-model".into();
        live.tier_flash = profile.model.clone();
        live.tier_flash_lite = "small".into();
        fs::write(&path, serde_json::to_vec(&live).unwrap()).unwrap();
        coordinator
            .sync_antigravity_portal_route_from_profile("official", &profile, secret, false)
            .unwrap();
        let retained: AntigravityPortalRouteState =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(retained, live);
        coordinator
            .publish_antigravity_profile(
                "official",
                &profile,
                secret,
                false,
                GatewayPublication::Switch,
            )
            .unwrap();
        live.slot = "official".into();
        let switched: AntigravityPortalRouteState =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(switched, live);
        fs::write(&path, raw.as_bytes()).unwrap();

        coordinator
            .rotate_antigravity_portal_secret(&profile, None, None)
            .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        let updated = ::connections::ProviderProfile {
            model: "new-default".into(),
            ..profile.clone()
        };
        coordinator
            .rotate_antigravity_portal_secret(&updated, None, Some(&profile.model))
            .unwrap();
        let edited: AntigravityPortalRouteState =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(edited.models, ["new-default"]);
        assert_eq!(edited.slot, "official");
        let other = ::connections::ProviderProfile {
            base_url: "https://other.example.com".into(),
            ..profile.clone()
        };
        assert!(coordinator
            .rotate_antigravity_portal_secret(&other, None, None)
            .is_err());
        let genai_profile = ::connections::ProviderProfile {
            base_url: "https://gateway.example.com/v1beta".into(),
            wire_protocol: Some("genai".into()),
            ..profile
        };
        coordinator
            .sync_antigravity_portal_route_from_profile("provider", &genai_profile, secret, false)
            .unwrap();
        let updated: AntigravityPortalRouteState =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(updated.slot, "provider");
        assert_eq!(updated.gateway_url, "https://gateway.example.com");
        assert_eq!(updated.wire_protocol, "genai");
    }
}
