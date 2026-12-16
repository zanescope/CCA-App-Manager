use super::*;
use zeroize::Zeroizing;

#[derive(Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct SavedConnectionProfile {
    pub id: String,
    pub name: String,
    pub profile: ProviderProfile,
    pub key_hint: Option<String>,
    pub is_active: bool,
    pub has_pending_changes: bool,
}

#[derive(Serialize, Deserialize)]
struct StoredProvider {
    id: String,
    name: String,
    profile: ProviderProfile,
    key: String,
}

impl Drop for StoredProvider {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.key.zeroize();
    }
}

#[derive(Default, Serialize, Deserialize)]
struct ProviderLibrary {
    entries: Vec<StoredProvider>,
    // Disambiguate identical profiles after an explicit switch. Never sufficient
    // by itself: always compare the applied profile and its credential as well.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_applied_id: Option<String>,
    // Bind a saved edit to the live slot revision, independently of the last staged profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_edit: Option<(String, String)>,
}

impl ProviderLibrary {
    fn active_id(&self, saved: &Saved) -> Option<&str> {
        let mut matches = self
            .entries
            .iter()
            .filter(|entry| entry.profile == saved.profile && entry.key == saved.key);
        let first = matches.next()?;
        if matches.clone().next().is_none() {
            return Some(first.id.as_str());
        }
        let last = self.last_applied_id.as_deref()?;
        std::iter::once(first)
            .chain(matches)
            .find(|entry| entry.id == last)
            .map(|entry| entry.id.as_str())
    }
}

impl<'a> ConnectionEngine<'a> {
    fn provider_library(&self, scope: &Scope) -> Result<ProviderLibrary> {
        let key = format!("{}-provider-library", scope.id);
        if let Some(bytes) = self.vault.get(&key)? {
            return decode(bytes.as_slice());
        }
        let mut library = ProviderLibrary::default();
        if let Some((_, profile, secret)) =
            self.saved_provider_credentials(&scope.home, scope.client)?
        {
            let name = url::Url::parse(&profile.base_url)
                .map_err(|_| Error::Invalid)?
                .host_str()
                .ok_or(Error::Invalid)?
                .to_string();
            library.entries.push(StoredProvider {
                id: "profile-imported".into(),
                name,
                profile,
                key: secret.as_str().to_owned(),
            });
        }
        Ok(library)
    }

    // When a saved edit is reverted, discard only its own staged copy.
    pub(super) fn staged_is_pending_edit(&self, scope: &Scope, active: &Active) -> Result<bool> {
        let Some(staged_id) = active.staged_provider.as_deref() else {
            return Ok(false);
        };
        let library = self.provider_library(scope)?;
        let Some((id, revision)) = library.pending_edit else {
            return Ok(false);
        };
        if active.provider.as_ref() != Some(&revision) {
            return Ok(false);
        }
        let staged: StagedProvider = scope.secret(self.vault, staged_id, "staged")?;
        Ok(library.entries.iter().any(|entry| {
            entry.id == id && entry.profile == staged.profile && entry.key == staged.key
        }))
    }

    pub fn list_provider_profiles(
        &self,
        home: &Path,
        client: Client,
    ) -> Result<Vec<SavedConnectionProfile>> {
        let scope = Scope::new(self.shared, home, client)?;
        let tx = tx_engine::next_tx_id("connection-library");
        let _lock =
            self.shared
                .try_acquire_lock(&scope.home, self.flavor, &tx, "connection-library")?;
        let library = self.provider_library(&scope)?;
        let active = scope.active()?;
        let applied = if (client == Client::ClaudeDesktop || active.slot == Slot::Provider)
            && !scope.has_pending()?
        {
            active
                .provider
                .as_deref()
                .and_then(|id| scope.secret::<Saved>(self.vault, id, "slot").ok())
        } else {
            None
        };
        let applied = if client == Client::ClaudeDesktop
            && self.observed_desktop_slot(&scope, applied.as_ref())? != Some(Slot::Provider)
        {
            None
        } else {
            applied
        };
        let active_id = applied.as_ref().and_then(|saved| library.active_id(saved));
        let pending_id = library.pending_edit.as_ref().and_then(|(id, revision)| {
            (applied.is_some() && active.provider.as_ref() == Some(revision)).then_some(id.as_str())
        });
        Ok(library
            .entries
            .iter()
            .filter(|entry| {
                self.endpoints
                    .validated_endpoint(&entry.profile.base_url)
                    .is_ok()
            })
            .map(|entry| SavedConnectionProfile {
                id: entry.id.clone(),
                name: entry.name.clone(),
                profile: entry.profile.clone(),
                key_hint: mask_saved_key_hint(&entry.key),
                is_active: active_id == Some(entry.id.as_str()),
                has_pending_changes: pending_id == Some(entry.id.as_str())
                    && pending_id != active_id,
            })
            .collect())
    }

    pub fn provider_profile_key(
        &self,
        home: &Path,
        client: Client,
        id: &str,
        base_url: &str,
    ) -> Result<Zeroizing<String>> {
        tx_engine::validate_id(id)?;
        let scope = Scope::new(self.shared, home, client)?;
        self.provider_library(&scope)?
            .entries
            .into_iter()
            .find(|entry| entry.id == id && entry.profile.base_url == base_url)
            .map(|entry| Zeroizing::new(entry.key.clone()))
            .ok_or(Error::Conflict)
    }

    pub fn save_provider_profile(
        &self,
        home: &Path,
        client: Client,
        id: Option<&str>,
        name: Option<&str>,
        profile: &ProviderProfile,
        key: &str,
    ) -> Result<String> {
        self.prepare_provider_profile(home, client, id, name, profile, key)?(false)
    }

    // Validate before touching the client. Publish only after the caller's operation succeeds.
    pub fn prepare_provider_profile(
        &self,
        home: &Path,
        client: Client,
        id: Option<&str>,
        name: Option<&str>,
        profile: &ProviderProfile,
        key: &str,
    ) -> Result<impl FnOnce(bool) -> Result<String> + 'a> {
        self.stage_provider(profile, key)?;
        let scope = Scope::new(self.shared, home, client)?;
        let tx = tx_engine::next_tx_id("connection-library");
        let _lock =
            self.shared
                .try_acquire_lock(&scope.home, self.flavor, &tx, "connection-library")?;
        let slot = format!("{}-provider-library", scope.id);
        let previous = self.vault.get(&slot)?;
        let mut library = self.provider_library(&scope)?;
        if let Some(id) = id {
            if !library.entries.iter().any(|entry| {
                entry.id == id
                    && self
                        .endpoints
                        .validated_endpoint(&entry.profile.base_url)
                        .is_ok()
            }) {
                return Err(Error::Conflict);
            }
        }
        let id = id
            .map(str::to_owned)
            .unwrap_or_else(|| tx_engine::next_tx_id("profile"));
        tx_engine::validate_id(&id)?;
        let name = name
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                format!(
                    "{} · {}",
                    url::Url::parse(&profile.base_url)
                        .ok()
                        .and_then(|url| url.host_str().map(str::to_owned))
                        .unwrap_or_default(),
                    profile.model
                )
            });
        if name.chars().count() > 120
            || name.chars().any(char::is_control)
            || name.contains(key)
            || name.contains("sk-")
            || name.contains("Bearer ")
        {
            return Err(Error::Invalid);
        }
        let entry = StoredProvider {
            id: id.clone(),
            name,
            profile: profile.clone(),
            key: key.to_owned(),
        };
        if let Some(index) = library.entries.iter().position(|entry| entry.id == id) {
            let active = scope.active()?;
            if let Some(revision) = active
                .provider
                .filter(|_| active.slot == Slot::Provider || client == Client::ClaudeDesktop)
            {
                if let Ok(saved) = scope.secret::<Saved>(self.vault, &revision, "slot") {
                    if saved.profile == *profile && saved.key == key {
                        if library
                            .pending_edit
                            .as_ref()
                            .is_some_and(|(edited, _)| edited == &id)
                        {
                            library.pending_edit = None;
                        }
                    } else if library.active_id(&saved) == Some(id.as_str()) {
                        library.pending_edit = Some((id.clone(), revision));
                    }
                }
            }
            library.entries[index] = entry;
        } else {
            library.entries.push(entry);
        }

        let (shared, flavor, vault) = (self.shared, self.flavor, self.vault);
        Ok(move |applied| {
            if applied {
                library.pending_edit = None;
                library.last_applied_id = Some(id.clone());
            }
            let bytes = Zeroizing::new(encode(&library)?);
            let tx = tx_engine::next_tx_id("connection-library");
            let _lock = shared.try_acquire_lock(&scope.home, flavor, &tx, "connection-library")?;
            let current = vault.get(&slot)?;
            if current.as_ref().map(|v| v.as_slice()) != previous.as_ref().map(|v| v.as_slice()) {
                return Err(Error::Conflict);
            }
            vault.put(&slot, &bytes)?;
            Ok(id)
        })
    }

    pub fn delete_provider_profile(&self, home: &Path, client: Client, id: &str) -> Result<()> {
        tx_engine::validate_id(id)?;
        let scope = Scope::new(self.shared, home, client)?;
        let tx = tx_engine::next_tx_id("connection-library");
        let _lock =
            self.shared
                .try_acquire_lock(&scope.home, self.flavor, &tx, "connection-library")?;
        let mut library = self.provider_library(&scope)?;
        library.entries.retain(|entry| {
            entry.id != id
                || self
                    .endpoints
                    .validated_endpoint(&entry.profile.base_url)
                    .is_err()
        });
        if library
            .pending_edit
            .as_ref()
            .is_some_and(|(edited, _)| edited == id)
        {
            library.pending_edit = None;
        }
        if library.last_applied_id.as_deref() == Some(id)
            && !library.entries.iter().any(|entry| entry.id == id)
        {
            library.last_applied_id = None;
        }
        self.vault.put(
            &format!("{}-provider-library", scope.id),
            &Zeroizing::new(encode(&library)?),
        )?;
        Ok(())
    }
}
