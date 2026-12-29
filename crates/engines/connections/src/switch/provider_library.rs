use super::*;
use zeroize::Zeroizing;

mod desktop;
mod portal_key;
pub use portal_key::PortalKeyTarget;

enum LibraryWrite<'a> {
    Save(ProfileEntry<'a>),
    Import { name: Option<&'a str> },
}

#[derive(Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct SavedConnectionProfile {
    pub id: String,
    pub name: String,
    pub profile: ProviderProfile,
    pub key_hint: Option<String>,
    pub verification_revision: String,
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

impl StoredProvider {
    // The UI needs an equality token, not a reusable hash of the credential.
    // Bind it to this process, client and row without changing the vault format.
    fn verification_revision(&self, scope: &Scope) -> Result<String> {
        use ring::{hmac, rand::SystemRandom};
        use std::sync::LazyLock;
        static SIGNER: LazyLock<Option<hmac::Key>> =
            LazyLock::new(|| hmac::Key::generate(hmac::HMAC_SHA256, &SystemRandom::new()).ok());
        let key = SIGNER.as_ref().ok_or(Error::Invalid)?;
        let data = Zeroizing::new(encode(&(&scope.id, scope.client, self))?);
        Ok(tx_engine::sha256_hex(hmac::sign(key, &data).as_ref()))
    }
}

impl Drop for StoredProvider {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.key.zeroize();
    }
}

impl StagedProvider {
    fn belongs_to(&self, row: &StoredProvider) -> bool {
        self.profile_id.as_ref().is_none_or(|id| *id == row.id)
            && self.profile == row.profile
            && self.key == row.key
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
    // A deleted account may still own the live rollback baseline. Never
    // interpret another account as a key rotation of that revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detached_revision: Option<String>,
}

struct LibrarySnapshot {
    active: Active,
    library: ProviderLibrary,
    slot: Option<Slot>,
    applied: Option<Saved>,
}

impl ProviderLibrary {
    // Older saved slots can still point at a key that was edited in the library.
    // Only reconcile an identical profile, never guess by host or list order.
    fn portal_row(&self, saved: &Saved, revision: &str, live: bool) -> Option<&StoredProvider> {
        if let Some(id) = self.active_id(saved) {
            return self.entries.iter().find(|entry| entry.id == id);
        }
        // A running conversation always requires the exact applied credential,
        // including when an older build did not record the account deletion.
        if live || self.detached_revision.as_deref() == Some(revision) {
            return None;
        }
        let mut matches = self
            .entries
            .iter()
            .filter(|entry| entry.profile == saved.profile);
        let row = matches.next()?;
        matches.next().is_none().then_some(row)
    }

    fn pending_id(&self, revision: Option<&str>) -> Option<&str> {
        self.pending_edit.as_ref().and_then(|(id, saved_revision)| {
            (revision == Some(saved_revision.as_str())).then_some(id.as_str())
        })
    }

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

#[derive(Serialize, Deserialize)]
pub(super) struct LibraryEdit {
    pub(super) id: String,
    previous: Option<String>,
    library: ProviderLibrary,
    // Keep cleanup in the same protected record as the list revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retire: Option<Retired>,
}

#[derive(Serialize, Deserialize)]
struct Retired {
    provider: Option<String>,
    staged: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    desktop: Option<profiles::DesktopRetirement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    references: Option<desktop::DesktopReferences>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    draft: Option<DraftRetirement>,
}

// Only the encrypted, transaction-owned library edit carries this identity.
// Never include draft bytes, their digest or the slot in the public cursor.
#[derive(Serialize, Deserialize)]
struct DraftRetirement {
    slot: String,
    digest: String,
}

impl DraftRetirement {
    fn retire(
        &self,
        engine: &ConnectionEngine<'_>,
        scope: &Scope,
        library: &ProviderLibrary,
        retired: &Retired,
    ) -> Result<()> {
        #[derive(Deserialize)]
        struct Owner {
            home: String,
            #[serde(default)]
            generation: serde_json::Value,
        }
        let app = match scope.client {
            Client::Codex => "codex",
            Client::ClaudeDesktop => "claude",
            Client::Antigravity => "antigravity",
            Client::ClaudeCode => return Err(Error::Invalid),
        };
        if !self
            .slot
            .strip_prefix("portal-verification-")
            .and_then(|v| v.strip_suffix("-pending"))
            .is_some_and(tx_engine::is_sha256_hex)
            || !tx_engine::is_sha256_hex(&self.digest)
        {
            return Err(Error::Invalid);
        }
        // An already discarded or replaced draft needs no editor lock. A
        // matching read is only a hint, checked again under the editor lock.
        let still_current = || -> Result<bool> {
            let Some(raw) = engine.vault.get(&self.slot)? else {
                return Ok(false);
            };
            // Compare the whole draft, including its random ID, generation
            // and any fields written by older builds without a draft ID.
            if tx_engine::sha256_hex(raw.as_slice()) != self.digest {
                return Ok(false);
            }
            let owner = decode::<Owner>(raw.as_slice())?;
            if owner.home != scope.id {
                return Err(Error::Conflict);
            }
            // A draft for the active profile can become usable again after
            // removing a different, staged profile. This also protects older
            // publication records that captured a whole-home draft digest.
            if !library.entries.is_empty() {
                let Some(generation) = owner.generation.as_str() else {
                    return Ok(false);
                };
                let provider = retired
                    .provider
                    .as_ref()
                    .or(library.detached_revision.as_ref());
                if ![provider, retired.staged.as_ref()]
                    .into_iter()
                    .flatten()
                    .any(|id| id == generation)
                {
                    return Ok(false);
                }
            }
            Ok(true)
        };
        if !still_current()? {
            return Ok(());
        }
        // The native editor can hold this lock while checking the home.
        // Never wait in the opposite order. Leave the edit replayable.
        let path = engine
            .shared
            .base_dir()
            .join(format!("portal-edit-{app}.lock"));
        let guard = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(tx_engine::checked_path(&path)?)?;
        guard.try_lock().map_err(|_| Error::Busy)?;
        if !still_current()? {
            return Ok(());
        }
        engine.vault.remove(&self.slot)?;
        if engine.vault.get(&self.slot)?.is_some() {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct Publication {
    tx: String,
    before: String,
    after: String,
    published: bool,
}

impl Scope {
    fn library_key(&self) -> String {
        format!("{}-provider-library", self.id)
    }
    pub(super) fn publication_path(&self) -> PathBuf {
        self.dir.join("library-publish.json")
    }
}

impl<'a> ConnectionEngine<'a> {
    pub(super) fn codex_portal_key(
        &self,
        scope: &Scope,
        saved: &Saved,
        active: &Active,
    ) -> Result<Zeroizing<String>> {
        let library = self.provider_library(scope)?;
        let revision = active.provider.as_deref().ok_or(Error::Conflict)?;
        let row = library
            .portal_row(saved, revision, false)
            .ok_or(Error::Conflict)?;
        Ok(Zeroizing::new(row.key.clone()))
    }

    fn provider_library(&self, scope: &Scope) -> Result<ProviderLibrary> {
        let key = scope.library_key();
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

    // Legacy slots without a library remain usable. Once a list has been
    // published, a recovery cursor alone cannot reselect a removed route.
    pub(super) fn saved_selection_available(
        &self,
        scope: &Scope,
        id: Option<&str>,
        profile: &ProviderProfile,
        key: &str,
    ) -> Result<bool> {
        let Some(bytes) = self.vault.get(&scope.library_key())? else {
            return Ok(id.is_none());
        };
        let library: ProviderLibrary = decode(bytes.as_slice())?;
        Ok(library.entries.iter().any(|entry| {
            id.is_none_or(|id| id == entry.id) && entry.profile == *profile && entry.key == key
        }))
    }

    // When a saved edit is reverted, discard only its own staged copy.
    pub(super) fn staged_is_pending_edit(
        &self,
        scope: &Scope,
        active: &Active,
        edited_id: Option<&str>,
    ) -> Result<bool> {
        let Some(staged_id) = active.staged_provider.as_deref() else {
            return Ok(false);
        };
        let library = self.provider_library(scope)?;
        let Some((id, revision)) = library.pending_edit else {
            return Ok(false);
        };
        if active.provider.as_ref() != Some(&revision) || edited_id != Some(id.as_str()) {
            return Ok(false);
        }
        let staged: StagedProvider = scope.secret(self.vault, staged_id, "staged")?;
        Ok(library
            .entries
            .iter()
            .any(|entry| entry.id == id && staged.belongs_to(entry)))
    }

    // The desktop client can change selectors without updating the manager's slot.
    // Use the same observation for the list and for a manual balance lookup.
    fn library_slot(
        &self,
        scope: &Scope,
        active: &Active,
    ) -> Result<(Option<Slot>, Option<Saved>)> {
        if scope.has_pending()? {
            return Ok((None, None));
        }
        let applied = if scope.client != Client::ClaudeCode || active.slot == Slot::Provider {
            active
                .provider
                .as_deref()
                .and_then(|id| scope.secret::<Saved>(self.vault, id, "slot").ok())
        } else {
            None
        };
        let slot = if scope.client != Client::ClaudeCode {
            self.observed_desktop_slot(scope, applied.as_ref())?
        } else {
            Some(active.slot)
        };
        Ok((slot, applied.filter(|_| slot == Some(Slot::Provider))))
    }

    pub fn list_provider_profiles(
        &self,
        home: &Path,
        client: Client,
    ) -> Result<Vec<SavedConnectionProfile>> {
        let scope = Scope::new(self.shared, home, client)?;
        let _lock = self.acquire_read_lock(&scope)?;
        if read(&scope.publication_path())?.is_some() {
            return Err(Error::Pending);
        }
        let library = self.provider_library(&scope)?;
        let active = scope.active()?;
        let (_, applied) = self.library_slot(&scope, &active)?;
        self.profile_rows(&scope, &active, &library, applied.as_ref())
    }

    /// The App can enable its protected route while the native config stays
    /// disabled. Verify the committed credential and project that same library
    /// snapshot under one shared lock. This never authorizes a key edit.
    pub fn list_antigravity_gateway_profiles<E: From<ConnectionError>>(
        &self,
        home: &Path,
        verify: impl FnOnce(&ProviderProfile, &str) -> std::result::Result<(), E>,
    ) -> std::result::Result<Vec<SavedConnectionProfile>, E> {
        let scope = Scope::new(self.shared, home, Client::Antigravity)?;
        let _guard = self.acquire_read_lock(&scope)?;
        let view = self.gateway_snapshot(&scope, Slot::Provider, verify)?;
        self.profile_rows(&scope, &view.active, &view.library, view.applied.as_ref())
            .map_err(E::from)
    }

    // Both callers hold the original shared home lock. Never reacquire it or
    // use a staged library entry as the credential of the running gateway.
    fn gateway_snapshot<E: From<ConnectionError>>(
        &self,
        scope: &Scope,
        slot: Slot,
        verify: impl FnOnce(&ProviderProfile, &str) -> std::result::Result<(), E>,
    ) -> std::result::Result<LibrarySnapshot, E> {
        scope.require_other_idle()?;
        self.require_readable_library(scope)?;
        let active = scope.active()?;
        let library = self.provider_library(scope)?;
        let applied = if slot == Slot::Provider {
            self.authorized_gateway_profile(scope, &active, Some(&library))?
        } else {
            None
        };
        if let Some(saved) = &applied {
            verify(&saved.profile, &saved.key)?;
            let files = scope.read_profiles()?;
            if active.slot == Slot::Provider {
                saved.gateway_edit(&files)?;
                scope.gateway_without_startup_models(&files, saved)?;
            } else {
                profiles::validate_official(Client::Antigravity, &files).map_err(Error::from)?;
            }
        }
        Ok(LibrarySnapshot {
            active,
            library,
            slot: Some(slot),
            applied,
        })
    }

    fn profile_rows(
        &self,
        scope: &Scope,
        active: &Active,
        library: &ProviderLibrary,
        applied: Option<&Saved>,
    ) -> Result<Vec<SavedConnectionProfile>> {
        let pending_id = applied.and_then(|_| library.pending_id(active.provider.as_deref()));
        // A duplicate may still match the old bytes after the live row is edited.
        // It did not become the applied profile merely because that row changed.
        let active_id = applied
            .filter(|_| pending_id.is_none())
            .and_then(|saved| library.active_id(saved));
        library
            .entries
            .iter()
            .filter(|entry| {
                self.endpoints
                    .validated_endpoint(&entry.profile.base_url)
                    .is_ok()
            })
            .map(|entry| {
                Ok(SavedConnectionProfile {
                    id: entry.id.clone(),
                    name: entry.name.clone(),
                    profile: entry.profile.clone(),
                    key_hint: mask_saved_key_hint(&entry.key),
                    verification_revision: entry.verification_revision(scope)?,
                    is_active: active_id == Some(entry.id.as_str()),
                    has_pending_changes: pending_id == Some(entry.id.as_str()),
                })
            })
            .collect()
    }

    /// Inspect the operator-selected pointer under the same home lock as the
    /// save. A hot gateway must verify both the live revision and its host.
    /// The bool tells the caller not to publish over the running generation.
    pub fn save_antigravity_with_gateway<F>(
        &self,
        home: &Path,
        profile: &ProviderProfile,
        key: &str,
        entry: Option<ProfileEntry<'_>>,
        running: impl FnOnce() -> Result<Option<F>>,
    ) -> Result<(ConnectionStatus, bool)>
    where
        F: FnOnce(&ProviderProfile, &str) -> Result<()>,
    {
        self.save_with_live_provider(
            home,
            Client::Antigravity,
            (profile, key),
            entry,
            None,
            |scope| {
                let Some(verify) = running()? else {
                    return Ok(None);
                };
                let view = self.gateway_snapshot(scope, Slot::Provider, verify)?;
                Ok(Some(view.applied.ok_or(Error::Conflict)?))
            },
        )
    }

    /// Called only for an observed Official pointer. No credential is needed
    /// to offer an explicit alignment preview; the preview checks ownership.
    pub fn antigravity_needs_official_alignment(&self, home: &Path) -> Result<bool> {
        let scope = Scope::new(self.shared, home, Client::Antigravity)?;
        let _guard = self.acquire_read_lock(&scope)?;
        scope.require_other_idle()?;
        self.require_readable_library(&scope)?;
        Ok(scope.active()?.slot == Slot::Provider)
    }

    /// Publish the gateway attached to the committed slot, never a staged edit.
    /// Keep the home lock until the companion route has been written so a later
    /// switch or deletion cannot be overtaken by an older credential mirror.
    pub fn with_antigravity_portal_profile<T>(
        &self,
        home: &Path,
        publish: impl FnOnce(Slot, &ProviderProfile, &str) -> T,
    ) -> Result<Option<T>> {
        self.with_antigravity_publication(home, |slot, profile, key, _| publish(slot, profile, key))
    }

    /// The last argument identifies a portal edit of the provider, which
    /// updates the credential but cannot select a route on the user's behalf.
    pub fn with_antigravity_publication<T>(
        &self,
        home: &Path,
        publish: impl FnOnce(Slot, &ProviderProfile, &str, bool) -> T,
    ) -> Result<Option<T>> {
        let scope = Scope::new(self.shared, home, Client::Antigravity)?;
        let tx = tx_engine::next_tx_id("ag-portal-profile");
        let _lock = self.shared.acquire_lock_waiting_for(
            &scope.home,
            self.flavor,
            &tx,
            "connection-read",
            |_| true,
        )?;
        scope.require_other_idle()?;
        self.require_settled_library(&scope)?;
        self.read_antigravity_portal_profile(&scope, publish)
    }

    pub fn observe_antigravity_portal_profile<T>(
        &self,
        home: &Path,
        observe: impl FnOnce(Slot, &ProviderProfile, &str) -> T,
    ) -> Result<Option<T>> {
        let scope = Scope::new(self.shared, home, Client::Antigravity)?;
        let _guard = self.acquire_read_lock(&scope)?;
        scope.require_other_idle()?;
        self.require_readable_library(&scope)?;
        self.read_antigravity_portal_profile(&scope, |slot, profile, key, _| {
            observe(slot, profile, key)
        })
    }

    fn read_antigravity_portal_profile<T>(
        &self,
        scope: &Scope,
        publish: impl FnOnce(Slot, &ProviderProfile, &str, bool) -> T,
    ) -> Result<Option<T>> {
        let active = scope.active()?;
        if active.provider.is_none() {
            return Ok(None);
        }
        let library = self
            .vault
            .get(&scope.library_key())?
            .map(|bytes| decode(bytes.as_slice()))
            .transpose()?;
        let Some(saved) = self.authorized_gateway_profile(scope, &active, library.as_ref())? else {
            return Ok(None);
        };
        let portal_edit = active.slot == Slot::Provider && saved.portal_write_hash.is_some();
        Ok(Some(publish(
            active.slot,
            &saved.profile,
            &saved.key,
            portal_edit,
        )))
    }

    fn authorized_gateway_profile(
        &self,
        scope: &Scope,
        active: &Active,
        library: Option<&ProviderLibrary>,
    ) -> Result<Option<Saved>> {
        let Some(revision) = active.provider.as_deref() else {
            return Ok(None);
        };
        let saved: Saved = scope.secret(self.vault, revision, "slot")?;
        // Legacy installs can predate the library. A published empty library,
        // however, means the last entry was explicitly removed.
        if let Some(library) = library {
            let applied = library.active_id(&saved);
            let pending = library.pending_id(Some(revision));
            let present = library.entries.iter().any(|entry| {
                let id = Some(entry.id.as_str());
                (id == applied
                    || ((active.slot == Slot::Provider || active.staged_provider.is_some())
                        && id == pending))
                    && self.endpoints.check(&entry.profile).is_ok()
            });
            if !present {
                return Ok(None);
            }
        }
        self.stage_provider(&saved.profile, &saved.key)?;
        Ok(Some(saved))
    }

    /// Resolve an explicit balance request against the compiled endpoint. Hold the
    /// home lock across selection and credential lookup, never across the HTTP call.
    pub fn profile_balance_credential(
        &self,
        home: &Path,
        client: Client,
        profile_id: Option<&str>,
        endpoint_url: &str,
    ) -> Result<Option<PortalProbeCredential>> {
        if client == Client::ClaudeCode {
            return Ok(None);
        }
        let origin = self
            .endpoints
            .validated_import_endpoint(endpoint_url)?
            .origin();
        let scope = Scope::new(self.shared, home, client)?;
        let _lock = self.acquire_read_lock(&scope)?;
        scope.require_other_idle()?;
        self.require_readable_library(&scope)?;
        let active = scope.active()?;
        let (slot, applied) = self.library_slot(&scope, &active)?;
        // Resolve exactly the list shown to the user. A legacy saved gateway can
        // appear there as profile-imported without publishing a library or switching.
        let library = self.provider_library(&scope)?;
        self.balance_from_snapshot(
            &scope,
            profile_id,
            endpoint_url,
            origin,
            LibrarySnapshot {
                active,
                library,
                slot,
                applied,
            },
            None,
        )
    }

    pub fn antigravity_gateway_balance<E: From<ConnectionError>>(
        &self,
        home: &Path,
        profile_id: Option<&str>,
        endpoint_url: &str,
        slot: Slot,
        binding: &str,
        verify: impl FnOnce(&ProviderProfile, &str) -> std::result::Result<(), E>,
    ) -> std::result::Result<Option<PortalProbeCredential>, E> {
        let origin = self
            .endpoints
            .validated_import_endpoint(endpoint_url)?
            .origin();
        let scope = Scope::new(self.shared, home, Client::Antigravity)?;
        let _guard = self.acquire_read_lock(&scope)?;
        let view = self.gateway_snapshot(&scope, slot, verify)?;
        self.balance_from_snapshot(
            &scope,
            profile_id,
            endpoint_url,
            origin,
            view,
            Some(binding),
        )
        .map_err(E::from)
    }

    /// Account status is tied to the running gateway. It must never pick an
    /// eligible library row on Official or consult the staged credential.
    pub fn antigravity_gateway_probe<E: From<ConnectionError>>(
        &self,
        home: &Path,
        endpoint_urls: &[&str],
        slot: Slot,
        binding: &str,
        verify: impl FnOnce(&ProviderProfile, &str) -> std::result::Result<(), E>,
    ) -> std::result::Result<PortalProbeContext, E> {
        use PortalProbeContext::{Official, Ready, Unavailable};
        if endpoint_urls.is_empty() {
            return Ok(Unavailable);
        }
        let scope = Scope::new(self.shared, home, Client::Antigravity)?;
        let _guard = self.acquire_read_lock(&scope)?;
        if slot == Slot::Official {
            scope.require_other_idle()?;
            self.require_readable_library(&scope)?;
            return Ok(Official);
        }
        let view = self.gateway_snapshot(&scope, slot, verify)?;
        let Some(saved) = view.applied else {
            return Ok(Unavailable);
        };
        let Ok(provider) = self
            .endpoints
            .validated_import_endpoint(&saved.profile.base_url)
        else {
            return Ok(Unavailable);
        };
        let permitted: Vec<String> = endpoint_urls
            .iter()
            .copied()
            .filter(|url| {
                self.endpoints
                    .validated_import_endpoint(url)
                    .is_ok_and(|candidate| candidate.origin() == provider.origin())
            })
            .map(str::to_owned)
            .collect();
        if permitted.is_empty() {
            return Ok(Unavailable);
        }
        let identity = digest(&(
            &scope.id,
            &view.active.provider,
            binding,
            &saved.key,
            &permitted,
        ))?;
        Ok(Ready(PortalProbeCredential::new(
            Zeroizing::new(saved.key.clone()),
            identity,
            permitted,
        )))
    }

    fn balance_from_snapshot(
        &self,
        scope: &Scope,
        profile_id: Option<&str>,
        endpoint_url: &str,
        origin: url::Origin,
        view: LibrarySnapshot,
        binding: Option<&str>,
    ) -> Result<Option<PortalProbeCredential>> {
        let LibrarySnapshot {
            active,
            library,
            slot,
            applied,
        } = view;
        let eligible = |profile: &ProviderProfile, key: &str| {
            !key.trim().is_empty()
                && !key.chars().any(char::is_control)
                && self
                    .endpoints
                    .validated_endpoint(&profile.base_url)
                    .is_ok_and(|base| base.origin() == origin)
        };
        let (id, profile, key, revision) = match (slot, applied.as_ref()) {
            (Some(Slot::Provider), Some(saved)) => {
                // Editing a live row replaces its library key immediately. Only the
                // revision-bound slot still contains the applied URL and credential.
                let revision = active.provider.as_deref();
                let Some(id) = library
                    .pending_id(revision)
                    .or_else(|| library.active_id(saved))
                else {
                    return Ok(None);
                };
                if profile_id.is_some_and(|requested| requested != id)
                    || !library
                        .entries
                        .iter()
                        .any(|entry| entry.id == id && self.endpoints.check(&entry.profile).is_ok())
                    || !eligible(&saved.profile, &saved.key)
                {
                    return Ok(None);
                }
                (id, &saved.profile, &saved.key, revision)
            }
            (Some(Slot::Official), _) => {
                let Some(entry) = library.entries.iter().find(|entry| {
                    profile_id.is_none_or(|id| id == entry.id)
                        && eligible(&entry.profile, &entry.key)
                }) else {
                    return Ok(None);
                };
                (entry.id.as_str(), &entry.profile, &entry.key, None)
            }
            _ => return Ok(None),
        };
        let identity = digest(&(&scope.id, slot, revision, id, profile, key, endpoint_url))?;
        let identity = match binding {
            Some(binding) => digest(&(identity, binding))?,
            None => identity,
        };
        Ok(Some(PortalProbeCredential::new(
            Zeroizing::new(key.clone()),
            identity,
            vec![endpoint_url.to_owned()],
        )))
    }

    pub fn provider_profile_key(
        &self,
        home: &Path,
        client: Client,
        id: &str,
        base_url: &str,
    ) -> Result<Zeroizing<String>> {
        self.checked_profile_key(home, client, id, base_url, None)
    }

    /// Check the verification selection and read its key under the same lock.
    pub fn checked_profile_key(
        &self,
        home: &Path,
        client: Client,
        id: &str,
        base_url: &str,
        verification: Option<(&str, bool)>,
    ) -> Result<Zeroizing<String>> {
        tx_engine::validate_id(id)?;
        let destination = self.endpoints.validated_endpoint(base_url)?;
        let scope = Scope::new(self.shared, home, client)?;
        let _lock = self.acquire_read_lock(&scope)?;
        self.require_readable_library(&scope)?;
        let entry = self
            .provider_library(&scope)?
            .entries
            .into_iter()
            .find(|entry| {
                entry.id == id
                    && self
                        .endpoints
                        .validated_endpoint(&entry.profile.base_url)
                        .is_ok_and(|saved| saved.origin() == destination.origin())
            })
            .ok_or(Error::Conflict)?;
        // The origin already matches the saved profile. Apply the same
        // credential-field check as initial validation, including encoded paths.
        if privacy_redact::endpoint_fields_contain_known_secret(&destination, &[&entry.key]) {
            return Err(Error::Conflict);
        }
        if let Some((revision, gemini)) = verification {
            let saved_gemini = client == Client::Antigravity
                && entry.profile.wire_protocol.as_deref().map(str::trim) == Some("genai");
            if gemini != saved_gemini || revision != entry.verification_revision(&scope)? {
                return Err(Error::Conflict);
            }
        }
        Ok(Zeroizing::new(entry.key.clone()))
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
        self.store_provider_profile(
            home,
            client,
            LibraryWrite::Save(ProfileEntry { id, name }),
            profile,
            key,
        )
    }

    /// Add a user-supplied route to the manager's library without staging or
    /// switching the client. Repeating the same import returns the existing ID.
    pub fn import_provider_profile(
        &self,
        home: &Path,
        client: Client,
        profile: &ProviderProfile,
        key: &str,
        name: Option<&str>,
    ) -> Result<String> {
        self.endpoints
            .validated_import_endpoint(&profile.base_url)?;
        self.store_provider_profile(home, client, LibraryWrite::Import { name }, profile, key)
    }

    fn store_provider_profile(
        &self,
        home: &Path,
        client: Client,
        requested: LibraryWrite<'_>,
        profile: &ProviderProfile,
        key: &str,
    ) -> Result<String> {
        self.stage_provider(profile, key)?;
        let scope = Scope::new(self.shared, home, client)?;
        let tx = tx_engine::next_tx_id("connection-library");
        let _lock =
            self.shared
                .try_acquire_lock(&scope.home, self.flavor, &tx, "connection-library")?;
        scope.require_other_idle()?;
        self.require_settled_library(&scope)?;
        // An explicit save can intentionally create identical named entries.
        // Only imports deduplicate, under the same lock as publication.
        let entry = match requested {
            LibraryWrite::Save(entry) => entry,
            LibraryWrite::Import { name } => {
                if let Some(existing) = self
                    .provider_library(&scope)?
                    .entries
                    .iter()
                    .find(|row| row.profile == *profile && row.key == key)
                {
                    return Ok(existing.id.clone());
                }
                ProfileEntry { id: None, name }
            }
        };
        let edit = self.plan_library_edit(&scope, entry, profile, key, false, false)?;
        self.publish_library(&scope, &edit)?;
        Ok(edit.id)
    }

    pub(super) fn plan_library_edit(
        &self,
        scope: &Scope,
        entry: ProfileEntry<'_>,
        profile: &ProviderProfile,
        key: &str,
        applied: bool,
        hot_provider: bool,
    ) -> Result<LibraryEdit> {
        let ProfileEntry { id, name } = entry;
        let client = scope.client;
        let previous = self.library_digest(scope)?;
        let mut library = self.provider_library(scope)?;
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
                let host = if endpoint_policy::loopback_http(&profile.base_url).is_some() {
                    "本机网关".to_owned()
                } else {
                    url::Url::parse(&profile.base_url)
                        .ok()
                        .and_then(|url| url.host_str().map(str::to_owned))
                        .unwrap_or_default()
                };
                format!("{host} · {}", profile.model)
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
            if let Some(revision) = active.provider.filter(|_| {
                active.slot == Slot::Provider || hot_provider || client == Client::ClaudeDesktop
            }) {
                if let Ok(saved) = scope.secret::<Saved>(self.vault, &revision, "slot") {
                    if saved.profile == *profile && saved.key == key {
                        if library
                            .pending_edit
                            .as_ref()
                            .is_some_and(|(edited, _)| edited == &id)
                        {
                            library.pending_edit = None;
                        }
                    } else if library.pending_id(Some(&revision)).is_none()
                        && library.active_id(&saved) == Some(id.as_str())
                    {
                        library.pending_edit = Some((id.clone(), revision));
                    }
                }
            }
            library.entries[index] = entry;
        } else {
            library.entries.push(entry);
        }

        if applied {
            library.pending_edit = None;
            library.last_applied_id = Some(id.clone());
            library.detached_revision = None;
        }
        Ok(LibraryEdit {
            id,
            previous,
            library,
            retire: None,
        })
    }

    fn library_digest(&self, scope: &Scope) -> Result<Option<String>> {
        Ok(self
            .vault
            .get(&scope.library_key())?
            .map(|bytes| tx_engine::sha256_hex(bytes.as_slice())))
    }

    fn publish_library(&self, scope: &Scope, edit: &LibraryEdit) -> Result<()> {
        let bytes = Zeroizing::new(encode(&edit.library)?);
        let current = self.library_digest(scope)?;
        if current == Some(tx_engine::sha256_hex(&bytes)) {
            return Ok(());
        }
        if current != edit.previous {
            return Err(Error::Conflict);
        }
        self.vault.put(&scope.library_key(), &bytes)?;
        if self.library_digest(scope)? != Some(tx_engine::sha256_hex(&bytes)) {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    // The marker contains only a revision ID and digests of the two public cursors.
    // Write it first so even an interrupted vault.put has a discoverable owner.
    pub(super) fn stage_library(
        &self,
        scope: &Scope,
        tx: &str,
        before: &Active,
        after: &Active,
        edit: Option<LibraryEdit>,
    ) -> Result<()> {
        let Some(edit) = edit else { return Ok(()) };
        if before == after && edit.retire.is_none() {
            return self.publish_library(scope, &edit);
        }
        let marker = Publication {
            tx: tx.into(),
            before: digest(before)?,
            after: digest(after)?,
            published: false,
        };
        tx_engine::write_atomic_json(&scope.publication_path(), &marker, tx)?;
        self.put_verified(scope, tx, "library", &edit)?;
        if before == after {
            // For a detached or import-only row the library itself is the
            // commit point. Preparing the edit alone cannot authorize cleanup.
            self.publish_library(scope, &edit)?;
        }
        Ok(())
    }

    // Called with the home lock held. A pending switch must settle its WAL and
    // materialize client files before publishing. A save commits at current.json.
    pub(super) fn settle_library(&self, scope: &Scope, superseded: Option<&str>) -> Result<()> {
        let Some(bytes) = read(&scope.publication_path())? else {
            return Ok(());
        };
        let mut marker: Publication = decode(&bytes)?;
        let key = scope.key(&marker.tx, "library")?;
        let active = scope.active()?;
        let cursor = digest(&active)?;
        if cursor == marker.after
            || (superseded == Some(marker.tx.as_str())
                && active.slot == Slot::Official
                && active.provider.as_ref() == Some(&marker.tx))
        {
            if !marker.published {
                let edit: LibraryEdit = if marker.before == marker.after {
                    let Some(bytes) = self.vault.get(&key)? else {
                        // Interrupted before the protected edit was written.
                        return unlink(&scope.publication_path());
                    };
                    let edit: LibraryEdit = decode(bytes.as_slice())?;
                    let current = self.library_digest(scope)?;
                    if current == edit.previous {
                        self.vault.remove(&key)?;
                        return unlink(&scope.publication_path());
                    }
                    if current != Some(digest(&edit.library)?) {
                        return Err(Error::Conflict);
                    }
                    edit
                } else {
                    scope.secret(self.vault, &marker.tx, "library")?
                };
                if let Some(removal) = edit.retire.as_ref().and_then(|old| old.desktop.as_ref()) {
                    if scope.client != Client::ClaudeDesktop
                        || active.slot != Slot::Official
                        || active.provider.is_some()
                    {
                        return Err(Error::Conflict);
                    }
                    let live = scope.read_profiles()?;
                    let entry = scope.read_desktop_applied_entry(&live)?;
                    let desired = removal.apply(&live, entry.as_deref().map(Vec::as_slice))?;
                    scope.write_profiles_atomic(&live, &desired, &marker.tx)?;
                }
                self.publish_library(scope, &edit)?;
                if let Some(retired) = &edit.retire {
                    if let Some(references) = &retired.references {
                        references.apply(self, scope, &active, &marker.tx)?;
                    }
                    for (old, current, role) in [
                        (&retired.provider, &active.provider, "slot"),
                        (&retired.staged, &active.staged_provider, "staged"),
                    ] {
                        if let Some(old) = old {
                            if current.as_ref() == Some(old) {
                                return Err(Error::Conflict);
                            }
                            self.vault.remove(&scope.key(old, role)?)?;
                            if role == "slot" {
                                self.vault.remove(&scope.key(old, "dormant-gateway")?)?;
                                self.vault.remove(&scope.key(old, "extended-origin")?)?;
                            }
                        }
                    }
                    if let Some(draft) = &retired.draft {
                        draft.retire(self, scope, &edit.library, retired)?;
                    }
                }
                marker.published = true;
                tx_engine::write_atomic_json(&scope.publication_path(), &marker, &marker.tx)?;
            }
        } else if cursor != marker.before {
            return Err(Error::Conflict);
        }
        self.vault.remove(&key)?;
        unlink(&scope.publication_path())
    }

    pub(super) fn require_readable_library(&self, scope: &Scope) -> Result<()> {
        if scope.has_pending()? || read(&scope.publication_path())?.is_some() {
            return Err(Error::Pending);
        }
        Ok(())
    }

    pub(super) fn require_settled_library(&self, scope: &Scope) -> Result<()> {
        if scope.has_pending()? {
            return Err(Error::Pending);
        }
        self.settle_library(scope, None)
    }

    pub fn delete_provider_profile(&self, home: &Path, client: Client, id: &str) -> Result<()> {
        self.delete_provider_with_cleanup(home, client, id, |_| Ok(()))
            .map(|_| ())
    }

    pub(super) fn detached_provider(&self, scope: &Scope, active: &Active) -> Result<bool> {
        let Some(revision) = active.provider.as_deref() else {
            return Ok(false);
        };
        let Some(bytes) = self.vault.get(&scope.library_key())? else {
            return Ok(false);
        };
        let library: ProviderLibrary = decode(bytes.as_slice())?;
        Ok(library.detached_revision.as_deref() == Some(revision) || library.entries.is_empty())
    }

    /// The native portal may only lose its selected route after an explicit
    /// return to Official. Hold the physical home lock through mirror removal.
    /// True means a credential was detached, retired or the last row deleted.
    pub fn delete_provider_with_cleanup(
        &self,
        home: &Path,
        client: Client,
        id: &str,
        clear: impl FnOnce(Slot) -> Result<()>,
    ) -> Result<bool> {
        self.delete_provider_with_draft(home, client, id, None, clear)
    }

    /// The native coordinator provides the pending slot and its exact
    /// pre-operation identity. Neither field is accepted from IPC input.
    pub fn delete_provider_with_draft(
        &self,
        home: &Path,
        client: Client,
        id: &str,
        draft: Option<(&str, &str)>,
        clear: impl FnOnce(Slot) -> Result<()>,
    ) -> Result<bool> {
        tx_engine::validate_id(id)?;
        let scope = Scope::new(self.shared, home, client)?;
        let tx = tx_engine::next_tx_id("connection-library");
        let _lock =
            self.shared
                .try_acquire_lock(&scope.home, self.flavor, &tx, "connection-library")?;
        scope.require_other_idle()?;
        self.require_settled_library(&scope)?;
        let previous = self.library_digest(&scope)?;
        let mut library = self.provider_library(&scope)?;
        let Some(index) = library
            .entries
            .iter()
            .position(|entry| entry.id == id && self.endpoints.check(&entry.profile).is_ok())
        else {
            return Ok(false);
        };
        let removed = library.entries.remove(index);
        let active = scope.active()?;
        if library.entries.is_empty() && active.slot == Slot::Provider {
            return Err(Error::LastProfileInUse);
        }
        let mut target = active.clone();
        let mut detached = false;
        if let Some(revision) = active.provider.as_deref() {
            // A pending edit can already have changed the row's URL and model.
            // Otherwise the original credential may still have an exact copy.
            detached = if library.entries.is_empty() {
                true
            } else {
                let saved: Saved = scope.secret(self.vault, revision, "slot")?;
                let owner = library.pending_id(Some(revision)).map_or(
                    removed.profile == saved.profile && removed.key == saved.key,
                    |pending| pending == id,
                );
                owner
                    && !library
                        .entries
                        .iter()
                        .any(|row| row.profile == saved.profile && row.key == saved.key)
            };
            if detached {
                library.detached_revision = Some(revision.to_owned());
            }
        }
        if let Some(revision) = &active.staged_provider {
            let draft: StagedProvider = scope.secret(self.vault, revision, "staged")?;
            if draft.profile_id.as_deref() == Some(id) || draft.belongs_to(&removed) {
                target.staged_provider = None;
            }
        }
        if library
            .pending_edit
            .as_ref()
            .is_some_and(|(edited, _)| edited == id)
        {
            library.pending_edit = None;
        }
        if library.last_applied_id.as_deref() == Some(id) {
            library.last_applied_id = None;
        }
        let mut desktop = None;
        if library.entries.is_empty() || detached {
            clear(active.slot)?;
            if active.slot == Slot::Official {
                if active.kind == SwitchKind::DesktopOfficial {
                    let revision = active.provider.as_deref().ok_or(Error::Invalid)?;
                    let saved: Saved = scope.secret(self.vault, revision, "slot")?;
                    let live = scope.read_profiles()?;
                    let entry = scope.read_desktop_applied_entry(&live)?;
                    let proof = scope
                        .dormant_gateway(self.vault, &active)?
                        .ok_or(Error::Invalid)?;
                    desktop = profiles::DesktopRetirement::plan(
                        &live,
                        &saved.applied,
                        proof,
                        entry.as_deref().map(Vec::as_slice),
                    )?;
                }
                target.kind = SwitchKind::Standard;
                target.provider = None;
                // Keep the opaque tombstone until a new explicit activation.
                // A stale standard cursor must never borrow another row's key.
                if library.entries.is_empty() {
                    target.staged_provider = None;
                }
            }
        }
        let retire_draft = library.entries.is_empty()
            || detached
            || active.staged_provider != target.staged_provider;
        let draft = draft
            .filter(|_| retire_draft)
            .map(|(slot, digest)| DraftRetirement {
                slot: slot.to_owned(),
                digest: digest.to_owned(),
            });
        let references = if client == Client::ClaudeDesktop && !detached {
            desktop::DesktopReferences::plan(self, &scope, &target, &library, &removed)?
        } else {
            None
        };
        let publish = active != target || draft.is_some() || references.is_some();
        let edit = LibraryEdit {
            id: id.to_owned(),
            previous,
            library,
            retire: publish.then(|| Retired {
                draft,
                desktop,
                references,
                provider: active
                    .provider
                    .clone()
                    .filter(|_| target.provider.is_none()),
                staged: active
                    .staged_provider
                    .clone()
                    .filter(|_| target.staged_provider.is_none()),
            }),
        };
        // The existing publication marker covers both sides of current.json.
        // Only a durable cursor change authorizes revoking its old credential.
        self.stage_library(&scope, &tx, &active, &target, Some(edit))?;
        if active != target {
            tx_engine::write_atomic_json(&scope.dir.join("current.json"), &target, &tx)?;
        }
        if publish {
            self.settle_library(&scope, None)?;
        }
        Ok(retire_draft)
    }

    pub fn project_native_gateway(&self, home: &Path, slot: Slot) -> Result<()> {
        self.project_gateway(home, slot, false, |_, _| Ok(()))
    }

    pub fn project_protected_gateway(&self, home: &Path, slot: Slot) -> Result<()> {
        self.project_gateway(home, slot, true, |_, _| Ok(()))
    }

    /// Plan the same field-level projection as the final handoff, without
    /// publishing a cursor, creating a lock file or retaining any credentials.
    pub fn preview_native_gateway(
        &self,
        home: &Path,
        expected: Slot,
        verify: impl FnOnce(&ProviderProfile, &str) -> Result<()>,
    ) -> Result<()> {
        let scope = Scope::new(self.shared, home, Client::Antigravity)?;
        let _guard = self.acquire_read_lock(&scope)?;
        scope.require_other_idle()?;
        self.require_readable_library(&scope)?;
        self.gateway_projection(&scope, expected, false, verify, None)
    }

    /// Recheck the route and bound key under the exclusive home lock. Never
    /// use another revision observed between preflight and archive commit.
    pub fn project_verified_native_gateway(
        &self,
        home: &Path,
        expected: Slot,
        verify: impl FnOnce(&ProviderProfile, &str) -> Result<()>,
    ) -> Result<()> {
        self.project_gateway(home, expected, false, verify)
    }

    fn project_gateway(
        &self,
        home: &Path,
        expected: Slot,
        protected: bool,
        verify: impl FnOnce(&ProviderProfile, &str) -> Result<()>,
    ) -> Result<()> {
        let scope = Scope::new(self.shared, home, Client::Antigravity)?;
        let tx = tx_engine::next_tx_id("gateway-mode");
        let _guard = self
            .shared
            .try_acquire_lock(&scope.home, self.flavor, &tx, "gateway-mode")?;
        scope.require_other_idle()?;
        self.require_settled_library(&scope)?;
        self.gateway_projection(&scope, expected, protected, verify, Some(&tx))
    }

    fn gateway_projection(
        &self,
        scope: &Scope,
        expected: Slot,
        protected: bool,
        verify: impl FnOnce(&ProviderProfile, &str) -> Result<()>,
        tx: Option<&str>,
    ) -> Result<()> {
        let active = scope.active()?;
        if active.slot != expected {
            return Err(Error::Conflict);
        }
        if active.slot == Slot::Official {
            if !protected {
                profiles::validate_official(Client::Antigravity, &scope.read_profiles()?)?;
            }
            return Ok(());
        }
        let revision = active.provider.as_deref().ok_or(Error::Invalid)?;
        let library = self.provider_library(scope)?;
        let mut saved = self
            .authorized_gateway_profile(scope, &active, Some(&library))?
            .ok_or(Error::Conflict)?;
        let current = scope.read_profiles()?;
        let live = saved.gateway_edit(&current)?;
        let mut desired = scope
            .gateway_without_startup_models(&current, &saved)?
            .unwrap_or_else(|| current.clone());
        if protected {
            if !live.enabled {
                return Err(Error::Conflict);
            }
            project_gateway_key(&mut desired, &saved.key, true)?;
        } else {
            restore_gateway_fields(&mut desired, &saved, live.enabled)?;
        }
        project_gateway_key(&mut saved.applied, &saved.key, protected)?;
        saved.portal_write_hash = None;
        verify(&saved.profile, &saved.key)?;
        let Some(tx) = tx else {
            profile_text::clear(&mut desired);
            return Ok(());
        };
        scope.write_profiles_atomic(&current, &desired, tx)?;
        if let Err(error) = scope.put(self.vault, revision, "slot", &saved) {
            scope.write_profiles_atomic(&desired, &current, tx)?;
            return Err(error);
        }
        Ok(())
    }
}

/// A portal switch to OAuth only flips enabled. On a subsequent switch back
/// to Provider the environment is authoritative until the hook is removed.
/// Existing route fields were checked by Saved::gateway_edit. Fill omissions
/// from that same receipt without copying its other (possibly stale) fields.
fn restore_gateway_fields(files: &mut ProfileFiles, saved: &Saved, enabled: bool) -> Result<()> {
    let file = files
        .get_mut("config.json")
        .and_then(Option::as_mut)
        .ok_or(Error::Conflict)?;
    let mut value: serde_json::Value = decode(file)?;
    if value.get("models").is_some_and(|models| {
        !models.is_null()
            && (!models.is_object()
                || models
                    .get("defaultModelId")
                    .is_some_and(|id| !id.is_string()))
    }) {
        return Err(Error::Conflict);
    }
    let gateway = value
        .get_mut("gateway")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or(Error::Conflict)?;
    let expected = profiles::antigravity_portal_identity(&saved.applied)?;
    let recorded = expected["gateway"].as_object().ok_or(Error::Conflict)?;
    if gateway.keys().any(|key| {
        !matches!(
            key.as_str(),
            "enabled" | "url" | "wireProtocol" | "apiKey" | "customHeaders"
        )
    }) {
        return Err(Error::Conflict);
    }
    if !enabled {
        if recorded.contains_key("apiKey") {
            return Err(Error::Conflict);
        }
        for field in ["url", "wireProtocol"] {
            if let Some(saved) = recorded.get(field) {
                gateway.insert(field.to_owned(), saved.clone());
            }
        }
        gateway.insert("enabled".into(), true.into());
    }
    gateway.insert("apiKey".into(), saved.key.as_str().into());
    *file = serde_json::to_vec_pretty(&value).map_err(|_| Error::Invalid)?;
    Ok(())
}

pub(super) fn project_gateway_key(
    files: &mut ProfileFiles,
    key: &str,
    protected: bool,
) -> Result<()> {
    let file = files
        .get_mut("config.json")
        .and_then(Option::as_mut)
        .ok_or(Error::Invalid)?;
    let mut value: serde_json::Value = decode(file)?;
    let gateway = value
        .get_mut("gateway")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or(Error::Conflict)?;
    if protected {
        gateway.remove("apiKey");
    } else {
        gateway.insert("apiKey".into(), key.into());
    }
    *file = serde_json::to_vec_pretty(&value).map_err(|_| Error::Invalid)?;
    Ok(())
}
