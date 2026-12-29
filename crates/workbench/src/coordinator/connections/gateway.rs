use super::*;
use crate::coordinator::antigravity_portal::AntigravityPortalRouteState;
use ::connections::vault::GatewayCredential;
use adapter_antigravity::{gateway::normalize_gateway_url, AntigravityGatewayWireProtocol};

fn changed() -> WorkbenchError {
    WorkbenchError::precondition("Antigravity 的受管线路已变化，请重新同步配置插件。")
}

fn gateway_binding(
    route: &AntigravityPortalRouteState,
    profile: &::connections::ProviderProfile,
) -> Result<GatewayCredential, WorkbenchError> {
    let wire = if profile.wire_protocol.as_deref() == Some("genai") {
        AntigravityGatewayWireProtocol::GenAi
    } else {
        AntigravityGatewayWireProtocol::OpenAi
    };
    if route.wire_protocol != wire.as_str()
        || route.gateway_url != normalize_gateway_url(&profile.base_url, wire)?
    {
        return Err(changed());
    }
    Ok(GatewayCredential {
        secret_ref: route.secret_ref.clone(),
        generation: route.generation.clone(),
        gateway_url: route.gateway_url.clone(),
        wire_protocol: route.wire_protocol.clone(),
    })
}

impl OperationCoordinator {
    pub(in crate::coordinator) fn gateway_commit_guard(
        &self,
    ) -> Result<crate::operation_guard::OperationPhaseGuard<'_>, WorkbenchError> {
        self.operation_tracker.try_enter(
            "antigravity-route-save",
            tx_engine::next_tx_id("ag-route-sync"),
            OperationPhase::Committing,
        )
    }

    pub(super) fn uses_protected_gateway(
        &self,
        vault: &dyn CredentialVault,
    ) -> Result<bool, WorkbenchError> {
        if !self.antigravity_route_mirror || !vault.is_system_vault() {
            return Ok(false);
        }
        let Some(root) = self.active_root("antigravity") else {
            return Ok(false);
        };
        let Some(target) = self
            .path_guard
            .installation_by_root("antigravity", &root.path)
        else {
            return Ok(false);
        };
        let (installed, _) = adapter_antigravity::portal_patch::inspect_antigravity_portal_state(
            &target.primary_asar,
        )?;
        Ok(installed)
    }

    pub(in crate::coordinator) fn gateway_pointer(
        &self,
    ) -> Result<Option<AntigravityPortalRouteState>, WorkbenchError> {
        let path = tx_engine::checked_path(&self.antigravity_portal_route_state_path())?;
        if !path.try_exists()? {
            return Ok(None);
        }
        let metadata = std::fs::symlink_metadata(&path)?;
        if !metadata.is_file() || metadata.len() > 65536 {
            return Err(changed());
        }
        Ok(Some(serde_json::from_slice(&std::fs::read(&path)?)?))
    }

    pub(super) fn observed_gateway(
        &self,
        engine: &ConnectionEngine<'_>,
        home: &Path,
    ) -> Result<Option<(Slot, String)>, WorkbenchError> {
        let Some(route) = self.gateway_pointer()? else {
            return Ok(None);
        };
        if route.slot == "official" {
            return Ok(Some((Slot::Official, String::new())));
        }
        if route.slot != "provider" {
            return Err(changed());
        }
        let result = engine.observe_antigravity_portal_profile(
            home,
            |_, profile, key| -> Result<_, WorkbenchError> {
                self.check_gateway_key(&gateway_binding(&route, profile)?, key)?;
                Ok((Slot::Provider, profile.model.clone()))
            },
        )?;
        if self.gateway_pointer()?.as_ref() != Some(&route) {
            return Err(changed());
        }
        result.transpose()
    }

    pub(super) fn check_gateway_key(
        &self,
        binding: &GatewayCredential,
        key: &str,
    ) -> Result<(), WorkbenchError> {
        #[cfg(windows)]
        if self
            .gateway_store
            .read_bound(binding, &self.flavor_id)?
            .as_slice()
            != key.as_bytes()
        {
            return Err(changed());
        }
        #[cfg(not(windows))]
        let _ = (binding, key);
        Ok(())
    }

    pub(super) fn gateway_profile_rows(
        &self,
        engine: &ConnectionEngine<'_>,
        home: &Path,
        verify: impl FnOnce(&GatewayCredential, &str) -> Result<(), WorkbenchError>,
    ) -> Result<Vec<::connections::SavedConnectionProfile>, WorkbenchError> {
        let Some(route) = self.gateway_pointer()? else {
            return Ok(engine.list_provider_profiles(home, Client::Antigravity)?);
        };
        let rows = match route.slot.as_str() {
            "official" => {
                let mut rows = engine.list_provider_profiles(home, Client::Antigravity)?;
                for row in &mut rows {
                    row.is_active = false;
                }
                rows
            }
            "provider" => engine.list_antigravity_gateway_profiles(home, |profile, key| {
                verify(&gateway_binding(&route, profile)?, key)
            })?,
            _ => return Err(changed()),
        };
        if self.gateway_pointer()?.as_ref() != Some(&route) {
            return Err(changed());
        }
        Ok(rows)
    }

    pub(super) fn gateway_status(
        &self,
        engine: &ConnectionEngine<'_>,
        home: &Path,
        mut status: ::connections::ConnectionStatus,
    ) -> Result<::connections::ConnectionStatus, WorkbenchError> {
        if let Some((slot, model)) = self.observed_gateway(engine, home)? {
            if slot == Slot::Official {
                status.can_return_official = engine.antigravity_needs_official_alignment(home)?;
                if !self
                    .gateway_pointer()?
                    .is_some_and(|r| r.slot == "official")
                {
                    return Err(changed());
                }
            }
            status.slot = Some(slot);
            status.active_model = (slot == Slot::Provider).then_some(model);
        }
        Ok(status)
    }

    pub(super) fn save_gateway_profile(
        &self,
        engine: &ConnectionEngine<'_>,
        home: &Path,
        profile: &::connections::ProviderProfile,
        key: &str,
        entry: Option<::connections::ProfileEntry<'_>>,
        verify: impl FnOnce(&GatewayCredential, &str) -> Result<(), WorkbenchError>,
    ) -> Result<(::connections::ConnectionStatus, bool), WorkbenchError> {
        Ok(
            engine.save_antigravity_with_gateway(home, profile, key, entry, || {
                let Some(route) = self.gateway_pointer().map_err(gate_error)? else {
                    return Ok(None);
                };
                match route.slot.as_str() {
                    "official" => return Ok(None),
                    "provider" => {}
                    _ => return Err(ConnectionError::Conflict),
                }
                Ok(Some(
                    move |running: &::connections::ProviderProfile, secret: &str| {
                        let binding = gateway_binding(&route, running).map_err(gate_error)?;
                        verify(&binding, secret).map_err(gate_error)?;
                        if self.gateway_pointer().map_err(gate_error)?.as_ref() != Some(&route) {
                            return Err(ConnectionError::Conflict);
                        }
                        Ok(())
                    },
                ))
            })?,
        )
    }

    pub(super) fn gateway_balance(
        &self,
        engine: &ConnectionEngine<'_>,
        home: &Path,
        profile_id: Option<&str>,
        endpoint_url: &str,
        verify: impl FnOnce(&GatewayCredential, &str) -> Result<(), WorkbenchError>,
    ) -> Result<Option<::connections::PortalProbeCredential>, WorkbenchError> {
        // A missing or damaged pointer cannot authorize an implicit lookup of
        // the first library row. Only an explicit Official selection can.
        let Some(route) = self.gateway_pointer()? else {
            return Ok(None);
        };
        let slot = match route.slot.as_str() {
            "provider" => Slot::Provider,
            "official" => Slot::Official,
            _ => return Err(changed()),
        };
        let binding = tx_engine::sha256_hex(&serde_json::to_vec(&route)?);
        let result = engine.antigravity_gateway_balance(
            home,
            profile_id,
            endpoint_url,
            slot,
            &binding,
            |profile, key| verify(&gateway_binding(&route, profile)?, key),
        )?;
        if self.gateway_pointer()?.as_ref() != Some(&route) {
            return Err(changed());
        }
        Ok(result)
    }

    pub(super) fn gateway_probe(
        &self,
        engine: &ConnectionEngine<'_>,
        home: &Path,
        endpoints: &[&str],
        verify: impl FnOnce(&GatewayCredential, &str) -> Result<(), WorkbenchError>,
    ) -> Result<::connections::PortalProbeContext, WorkbenchError> {
        let Some(route) = self.gateway_pointer()? else {
            return Ok(::connections::PortalProbeContext::Unavailable);
        };
        let slot = match route.slot.as_str() {
            "provider" => Slot::Provider,
            "official" => Slot::Official,
            _ => return Err(changed()),
        };
        let binding = tx_engine::sha256_hex(&serde_json::to_vec(&route)?);
        let result =
            engine.antigravity_gateway_probe(home, endpoints, slot, &binding, |profile, key| {
                verify(&gateway_binding(&route, profile)?, key)
            })?;
        if self.gateway_pointer()?.as_ref() != Some(&route) {
            return Err(changed());
        }
        Ok(result)
    }

    pub(super) fn clear_gateway_mirror(
        &self,
        vault: &dyn CredentialVault,
    ) -> Result<(), WorkbenchError> {
        let path = tx_engine::checked_path(&self.antigravity_portal_route_state_path())?;
        let parent = path.parent().ok_or_else(changed)?;
        let tx = tx_engine::next_tx_id("gateway-clear");
        let _guard =
            self.shared_state
                .try_acquire_lock(parent, &self.flavor_id, &tx, "gateway-clear")?;
        if self
            .gateway_pointer()?
            .is_some_and(|r| r.slot != "official")
        {
            return Err(WorkbenchError::precondition(
                "该档案当前正在使用中，请先切回官方或切换到其他档案后再删除。",
            ));
        }
        if vault.is_system_vault() {
            self.gateway_store.clear_flavor(&self.flavor_id)?;
        }
        if path.try_exists()? {
            std::fs::remove_file(&path)?;
            tx_engine::sync_parent(&path)?;
        }
        Ok(())
    }

    /// Validate the route before retiring the only host hook able to read its
    /// protected key. Keep only the non-secret pointer across the ASAR commit.
    pub(in crate::coordinator) fn prepare_native_gateway_restore<'a>(
        &'a self,
        policy: &'a EndpointPolicy,
        vault: &'a dyn CredentialVault,
    ) -> Result<impl FnOnce() -> Result<(), WorkbenchError> + 'a, WorkbenchError> {
        let expected = self
            .gateway_pointer()
            .map_err(|error| error.context("无法核对 Antigravity 网关线路"))?;
        if let Some(route) = &expected {
            self.restore_antigravity_native_gateway(policy, vault, route, false)?;
            if self.gateway_pointer()? != expected {
                return Err(changed());
            }
        }
        Ok(move || {
            if self.gateway_pointer()? != expected {
                return Err(changed());
            }
            if let Some(route) = &expected {
                self.restore_antigravity_native_gateway(policy, vault, route, true)?;
            }
            Ok(())
        })
    }

    fn restore_antigravity_native_gateway(
        &self,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
        route: &AntigravityPortalRouteState,
        commit: bool,
    ) -> Result<(), WorkbenchError> {
        let slot = match route.slot.as_str() {
            "provider" => Slot::Provider,
            "official" => Slot::Official,
            _ => return Err(changed()),
        };
        let home = self.connection_home(Client::Antigravity)?;
        let engine = self.connection_engine(policy, vault);
        let verify = |profile: &::connections::ProviderProfile, key: &str| {
            let binding = gateway_binding(route, profile).map_err(gate_error)?;
            self.check_gateway_key(&binding, key).map_err(gate_error)?;
            if self.gateway_pointer().map_err(gate_error)?.as_ref() != Some(route) {
                return Err(ConnectionError::Conflict);
            }
            Ok(())
        };
        if commit {
            let _phase = self.gateway_commit_guard()?;
            engine.project_verified_native_gateway(&home, slot, verify)?;
        } else {
            engine.preview_native_gateway(&home, slot, verify)?;
        }
        Ok(())
    }
}
