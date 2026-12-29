use super::*;

pub(in crate::switch) struct GatewayEdit {
    protected: bool,
    pub(in crate::switch) enabled: bool,
    has_key_field: bool,
}

impl Saved {
    /// A host-side switch to OAuth may disable or remove the live projection
    /// without changing the saved receipt. Never infer protection from user bytes.
    pub(in crate::switch) fn gateway_edit(&self, files: &ProfileFiles) -> Result<GatewayEdit> {
        let route = profiles::antigravity_probe_route(&self.applied)?.ok_or(Error::Conflict)?;
        if !route.matches_profile(Client::Antigravity, &self.profile)
            || route
                .token
                .as_ref()
                .is_some_and(|key| key.as_str() != self.key)
        {
            return Err(Error::Conflict);
        }
        let current = profiles::antigravity_portal_identity(files)?;
        let mut edit = GatewayEdit {
            protected: route.token.is_none(),
            enabled: false,
            has_key_field: false,
        };
        let Some(gateway) = current.get("gateway").filter(|value| !value.is_null()) else {
            return Ok(edit);
        };
        let expected = profiles::antigravity_portal_identity(&self.applied)?;
        let applied = &expected["gateway"];
        edit.enabled = gateway["enabled"].as_bool().ok_or(Error::Conflict)?;
        for field in ["url", "wireProtocol", "customHeaders"] {
            if (edit.enabled || gateway.get(field).is_some())
                && gateway.get(field) != applied.get(field)
            {
                return Err(Error::Conflict);
            }
        }
        if let Some(value) = gateway.get("apiKey") {
            let key = value.as_str().ok_or(Error::Conflict)?;
            if !key.trim().is_empty() && key != self.key {
                return Err(Error::Conflict);
            }
            edit.has_key_field = true;
        }
        Ok(edit)
    }
}

// Bind edits to the selected credential and routing fields, while using the
// newest file bytes as the actual transaction preimage.
impl ConnectionEngine<'_> {
    fn external_gateway_slot(&self, scope: &Scope) -> String {
        format!(
            "external-gateway-{}-{}",
            scope.id,
            tx_engine::sha256_hex(self.flavor.as_bytes())
        )
    }

    fn external_gateway_records(&self, scope: &Scope) -> Result<Vec<serde_json::Value>> {
        let Some(raw) = self.vault.get(&self.external_gateway_slot(scope))? else {
            return Ok(Vec::new());
        };
        let records: Vec<serde_json::Value> = decode(raw.as_slice())?;
        if records.len() > 5
            || records.iter().any(|row| {
                row.get("apiKey")
                    .and_then(serde_json::Value::as_str)
                    .is_none_or(|key| key.trim().is_empty())
            })
        {
            return Err(Error::Invalid);
        }
        Ok(records)
    }

    /// Native recovery inspection only. No IPC exposure or implicit activation.
    pub fn preserved_external_gateways(&self, home: &Path) -> Result<Vec<crate::SecretBytes>> {
        let scope = Scope::new(self.shared, home, Client::Antigravity)?;
        let _guard = self.acquire_read_lock(&scope)?;
        self.external_gateway_records(&scope)?
            .iter()
            .map(|record| encode(record).map(crate::SecretBytes::new))
            .collect()
    }

    pub(in crate::switch) fn preserve_external_gateway(
        &self,
        scope: &Scope,
        current: &ProfileFiles,
    ) -> Result<()> {
        let Some(bytes) = current.get("config.json").and_then(Option::as_deref) else {
            return Ok(());
        };
        let config: serde_json::Value = decode(bytes)?;
        let Some(gateway) = config.get("gateway").and_then(serde_json::Value::as_object) else {
            return Ok(());
        };
        if !gateway
            .get("apiKey")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|key| !key.trim().is_empty())
        {
            return Ok(());
        }
        let active = scope.active()?;
        if let Some(revision) = active.provider.as_deref() {
            let saved: Saved = scope.secret(self.vault, revision, "slot")?;
            if !saved.applied.is_empty() && saved.gateway_edit(current).is_ok() {
                return Ok(());
            }
        }
        let name = self.external_gateway_slot(scope);
        let mut records = self.external_gateway_records(scope)?;
        let route = serde_json::Value::Object(gateway.clone());
        if records.first() == Some(&route) {
            return Ok(());
        }
        records.retain(|old| old != &route);
        records.insert(0, route);
        records.truncate(5);
        let raw = zeroize::Zeroizing::new(encode(&records)?);
        self.vault.put(&name, &raw)?;
        if self
            .vault
            .get(&name)?
            .is_none_or(|saved| saved.as_slice() != raw.as_slice())
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(in crate::switch) fn portal_binding(
        &self,
        scope: &Scope,
        active: &Active,
        files: &ProfileFiles,
    ) -> Result<String> {
        let library = self.library_digest(scope)?;
        if scope.client == Client::Codex {
            let identity = profiles::portal_config_identity(files)?;
            digest(&(
                &scope.id,
                active,
                identity.as_str(),
                files.get("auth.json"),
                library,
            ))
        } else if scope.client == Client::Antigravity {
            let identity = profiles::antigravity_portal_identity(files)?;
            digest(&(&scope.id, active, identity, library))
        } else {
            digest(&(&scope.id, active, files, library))
        }
    }
}

/// Bind the panel to one configuration revision without exposing a credential.
pub struct PortalKeyTarget {
    binding: String,
    home: String,
    generation: String,
    row: Option<StoredProvider>,
    live: bool,
}
impl PortalKeyTarget {
    pub fn profile_id(&self) -> Option<&str> {
        self.row.as_ref().map(|r| r.id.as_str())
    }
    /// Physical home + client identity, without a user-visible filesystem path.
    pub fn home_id(&self) -> &str {
        &self.home
    }

    pub fn generation(&self) -> &str {
        &self.generation
    }

    pub fn revision(&self) -> &str {
        &self.binding
    }
    pub fn live(&self) -> bool {
        self.live
    }
    pub fn profile(&self) -> Option<&ProviderProfile> {
        self.row.as_ref().map(|r| &r.profile)
    }
    /// For native verification only. Never serialize the target or return the key to the panel.
    pub fn saved_key(&self) -> Option<&str> {
        self.row.as_ref().map(|r| r.key.as_str())
    }
}

impl ConnectionEngine<'_> {
    pub fn portal_key_target(&self, home: &Path, client: Client) -> Result<PortalKeyTarget> {
        let scope = Scope::new(self.shared, home, client)?;
        let _lock = self.acquire_read_lock(&scope)?;
        self.key_target(&scope)
    }

    fn key_target(&self, scope: &Scope) -> Result<PortalKeyTarget> {
        scope.require_other_idle()?;
        self.require_readable_library(scope)?;
        let active = scope.active()?;
        if scope.client == Client::ClaudeCode || scope.has_pending()? {
            return Err(Error::Conflict);
        }
        let files = scope.read_profiles()?;
        let library = self.provider_library(scope)?;
        let binding = self.portal_binding(scope, &active, &files)?;
        let Some(revision) = active.provider.as_deref() else {
            let applied = scope.read_desktop_applied_entry(&files)?;
            profiles::validate_official_with_entry(
                scope.client,
                &files,
                applied.as_deref().map(Vec::as_slice),
            )?;
            if !library.entries.is_empty()
                || active.slot != Slot::Official
                || active.staged_provider.is_some()
            {
                return Err(Error::Conflict);
            }
            return Ok(PortalKeyTarget {
                binding,
                home: scope.id.clone(),
                generation: String::new(),
                row: None,
                live: false,
            });
        };
        let saved: Saved = scope.secret(self.vault, revision, "slot")?;
        self.endpoints.check(&saved.profile)?;
        // Antigravity may select a dormant profile inside its language server.
        let live = if scope.client == Client::ClaudeDesktop {
            let applied = scope.read_desktop_applied_entry(&files)?;
            !profiles::desktop_is_official(&files, applied.as_deref().map(Vec::as_slice))?
        } else {
            active.slot == Slot::Provider
        };
        let row = if let Some(id) = &active.staged_provider {
            // Claude can switch back to 1P without updating the transaction slot.
            // Resolve the explicitly saved next profile, not the old live key.
            if live || scope.client != Client::ClaudeDesktop {
                return Err(Error::Conflict);
            }
            let staged: StagedProvider = scope.secret(self.vault, id, "staged")?;
            let mut matches = library.entries.iter().filter(|r| staged.belongs_to(r));
            let row = matches.next().ok_or(Error::Conflict)?;
            if matches.next().is_some() || row.profile.base_url != saved.profile.base_url {
                return Err(Error::Conflict);
            }
            row
        } else {
            if live && library.pending_id(Some(revision)).is_some() {
                return Err(Error::Conflict);
            }
            library
                .portal_row(&saved, revision, live)
                .ok_or(Error::Conflict)?
        };
        self.endpoints.check(&row.profile)?;
        if live && scope.client == Client::Antigravity {
            saved.gateway_edit(&files)?;
            scope.gateway_without_startup_models(&files, &saved)?;
        } else if live {
            let mut preview = files;
            profiles::replace_portal_key(scope.client, &mut preview, &saved.profile, &saved.key)?;
        } else {
            if active.slot != Slot::Official && scope.client != Client::ClaudeDesktop {
                return Err(Error::Conflict);
            }
            let applied = scope.read_desktop_applied_entry(&files)?;
            profiles::validate_official_with_entry(
                scope.client,
                &files,
                applied.as_deref().map(Vec::as_slice),
            )?;
        }
        let id = row.id.clone();
        Ok(PortalKeyTarget {
            binding,
            home: scope.id.clone(),
            generation: active
                .staged_provider
                .as_deref()
                .unwrap_or(revision)
                .to_owned(),
            row: library.entries.into_iter().find(|entry| entry.id == id),
            live,
        })
    }

    pub(in crate::switch) fn check_key_target(
        &self,
        scope: &Scope,
        target: &PortalKeyTarget,
    ) -> Result<()> {
        if self.key_target(scope)?.binding != target.binding {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub fn apply_portal_key(
        &self,
        home: &Path,
        client: Client,
        target: &PortalKeyTarget,
        profile: &ProviderProfile,
        key: &str,
    ) -> Result<()> {
        self.stage_provider(profile, key)?;
        if target.profile().is_some_and(|p| {
            p.base_url != profile.base_url || p.wire_protocol != profile.wire_protocol
        }) {
            return Err(Error::Conflict);
        }
        let entry = Some(ProfileEntry {
            id: target.row.as_ref().map(|r| r.id.as_str()),
            name: target.row.as_ref().map(|r| r.name.as_str()),
        });
        if !target.live {
            self.save_checked(home, client, profile, key, entry, Some(target))?;
            return Ok(());
        }
        // No general route switch while the client is running. Only the
        // key and model fields are editable, under the same lock, WAL and preimage checks.
        self.commit_checked(
            home,
            client,
            ProfileChoice {
                selection: Selection::Provider(profile, key),
                entry,
            },
            None,
            Some(target),
            false,
            &|| Ok(()),
            &|| Ok(()),
        )?;
        Ok(())
    }

    pub(in crate::switch) fn portal_edit_plan(
        &self,
        scope: &Scope,
        target: &PortalKeyTarget,
        profile: &ProviderProfile,
        key: &str,
    ) -> Result<Planned> {
        self.check_key_target(scope, target)?;
        let active = scope.active()?;
        let revision = active.provider.as_deref().ok_or(Error::Conflict)?;
        let mut saved: Saved = scope.secret(self.vault, revision, "slot")?;
        let current = scope.read_profiles()?;
        if self.portal_binding(scope, &active, &current)? != target.binding {
            return Err(Error::Conflict);
        }
        let mut desired = scope
            .gateway_without_startup_models(&current, &saved)?
            .unwrap_or_else(|| current.clone());
        let gateway = if scope.client == Client::Antigravity {
            let edit = saved.gateway_edit(&current)?;
            if edit.enabled || edit.has_key_field {
                project_gateway_key(&mut desired, key, edit.protected)?;
            }
            Some(edit)
        } else {
            profiles::replace_portal_key(scope.client, &mut desired, &saved.profile, key)?;
            None
        };
        // The WAL needs the newest bytes; the saved receipt must not learn
        // unrelated user edits made since the original switch.
        profiles::replace_portal_key(scope.client, &mut saved.applied, &saved.profile, key)?;
        if gateway.as_ref().is_some_and(|edit| edit.protected) {
            project_gateway_key(&mut saved.applied, key, true)?;
        }
        if &saved.profile != profile {
            if gateway.is_none_or(|edit| edit.enabled) {
                profiles::replace_portal_models(scope.client, &mut desired, profile)?;
            }
            profiles::replace_portal_models(scope.client, &mut saved.applied, profile)?;
            saved.profile = profile.clone();
        }
        let origin = if scope.client == Client::Codex && !saved.origin_hash.is_empty() {
            scope.read_origin(self.vault, revision, &saved.origin_hash)?
        } else {
            HistoryOrigin::default()
        };
        saved.key = key.to_owned();
        saved.portal_write_hash = Some(saved.portal_write_digest(&desired)?);
        Ok(Planned {
            retire_provider: false,
            preview: SwitchPreview {
                from: Slot::Provider,
                to: Slot::Provider,
                files: vec![],
                fields: vec![],
                provider_host: None,
                synchronize_history: false,
                claude_sessions: None,
                confirmation: String::new(),
            },
            active,
            current,
            desired,
            saved: Some(saved),
            origin,
            migrate: None,
            history_fingerprint: String::new(),
            dormant_gateway: None,
            displaced_gateway: None,
            interrupted: None,
        })
    }
}
