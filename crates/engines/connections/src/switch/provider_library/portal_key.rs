use super::*;

// Bind edits to the selected credential and routing fields, while using the
// newest file bytes as the actual transaction preimage.
impl ConnectionEngine<'_> {
    fn portal_binding(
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
        } else {
            digest(&(&scope.id, active, files, library))
        }
    }
}

/// Bind the panel to one configuration revision without exposing a credential.
pub struct PortalKeyTarget {
    binding: String,
    row: Option<(String, String, ProviderProfile)>,
    live: bool,
}
impl PortalKeyTarget {
    pub fn revision(&self) -> &str {
        &self.binding
    }
    pub fn live(&self) -> bool {
        self.live
    }
    pub fn profile(&self) -> Option<&ProviderProfile> {
        self.row.as_ref().map(|r| &r.2)
    }
}

impl ConnectionEngine<'_> {
    pub fn portal_key_target(&self, home: &Path, client: Client) -> Result<PortalKeyTarget> {
        let scope = Scope::new(self.shared, home, client)?;
        let _lock = self.acquire_read_lock(
            &scope,
            &tx_engine::next_tx_id("portal-key"),
            "connection-read",
        )?;
        self.key_target(&scope)
    }

    fn key_target(&self, scope: &Scope) -> Result<PortalKeyTarget> {
        scope.require_other_idle()?;
        self.require_settled_library(scope)?;
        let active = scope.active()?;
        if scope.client == Client::ClaudeCode
            || scope.has_pending()?
            || active.staged_provider.is_some()
        {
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
            if !library.entries.is_empty() || active.slot != Slot::Official {
                return Err(Error::Conflict);
            }
            return Ok(PortalKeyTarget {
                binding,
                row: None,
                live: false,
            });
        };
        let saved: Saved = scope.secret(self.vault, revision, "slot")?;
        self.endpoints.check(&saved.profile)?;
        let id = library.active_id(&saved).ok_or(Error::Conflict)?;
        let row = library
            .entries
            .iter()
            .find(|row| row.id == id)
            .ok_or(Error::Conflict)?;
        // Antigravity may select a dormant profile inside its language server.
        let live = if scope.client == Client::ClaudeDesktop {
            let applied = scope.read_desktop_applied_entry(&files)?;
            !profiles::desktop_is_official(&files, applied.as_deref().map(Vec::as_slice))?
        } else {
            active.slot == Slot::Provider
        };
        if live {
            let mut preview = files;
            profiles::replace_portal_key(scope.client, &mut preview, &saved.profile, &saved.key)?;
        } else {
            if active.slot != Slot::Official {
                return Err(Error::Conflict);
            }
            let applied = scope.read_desktop_applied_entry(&files)?;
            profiles::validate_official_with_entry(
                scope.client,
                &files,
                applied.as_deref().map(Vec::as_slice),
            )?;
        }
        Ok(PortalKeyTarget {
            binding,
            row: Some((row.id.clone(), row.name.clone(), row.profile.clone())),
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
        if target.profile().is_some_and(|p| p != profile) {
            return Err(Error::Conflict);
        }
        let entry = Some(ProfileEntry {
            id: target.row.as_ref().map(|r| r.0.as_str()),
            name: target.row.as_ref().map(|r| r.1.as_str()),
        });
        if !target.live {
            self.save_checked(home, client, profile, key, entry, Some(target))?;
            return Ok(());
        }
        // No general route switch while the client is running. Only the
        // credential field is editable, under the same lock, WAL and preimage checks.
        self.commit_checked(
            home,
            client,
            ProfileChoice {
                selection: Selection::Provider(profile, key),
                entry,
            },
            None,
            Some(target),
            &|| Ok(()),
            &|| Ok(()),
        )?;
        Ok(())
    }

    pub(in crate::switch) fn key_only_plan(
        &self,
        scope: &Scope,
        target: &PortalKeyTarget,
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
        let mut desired = current.clone();
        profiles::replace_portal_key(scope.client, &mut desired, &saved.profile, key)?;
        let origin = if scope.client == Client::Codex && !saved.origin_hash.is_empty() {
            scope.read_origin(self.vault, revision, &saved.origin_hash)?
        } else {
            HistoryOrigin::default()
        };
        saved.key = key.to_owned();
        saved.applied = desired.clone();
        Ok(Planned {
            preview: SwitchPreview {
                from: Slot::Provider,
                to: Slot::Provider,
                files: vec![],
                fields: vec![],
                provider_host: None,
                synchronize_history: false,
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
