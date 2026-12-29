use super::*;
use serde::de::DeserializeOwned;
use std::io::ErrorKind;
use tx_engine::{PostCommitSync, TargetLockGuard, TxError};
use zeroize::Zeroizing;

mod tail;

pub(super) const ROLE: &str = "slot";
pub(super) fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|_| Error::Invalid)
}
pub(super) fn decode<T: DeserializeOwned>(data: &[u8]) -> Result<T> {
    serde_json::from_slice(data).map_err(|_| Error::Invalid)
}
pub(super) fn digest<T: Serialize>(value: &T) -> Result<String> {
    Ok(tx_engine::sha256_hex(&Zeroizing::new(encode(value)?)))
}
pub(super) fn valid_revision(id: &str) -> Result<()> {
    tx_engine::validate_id(id)?;
    if !id.starts_with("connection-") {
        return Err(Error::Invalid);
    }
    Ok(())
}
fn safe(path: &Path) -> Result<PathBuf> {
    for dir in path.ancestors() {
        match fs::symlink_metadata(dir) {
            Ok(m) if fs_guard::is_redirect(dir, &m)? => return Err(Error::Invalid),
            Ok(_) => (),
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(tx_engine::checked_path(path)?)
}
pub(super) fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    let path = safe(path)?;
    match fs::read(path) {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
pub(super) fn unlink(path: &Path) -> Result<()> {
    let path = safe(path)?;
    match fs::remove_file(&path) {
        Ok(()) => Ok(tx_engine::sync_parent(&path)?),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn client_dir(client: Client) -> &'static str {
    match client {
        Client::Codex => "connection-codex",
        Client::ClaudeCode => "connection-claude-code",
        Client::ClaudeDesktop => "connection-claude-desktop",
        Client::Antigravity => "connection-antigravity",
    }
}
fn has_thread_sync(dir: &Path, client: Client) -> Result<bool> {
    Ok(client == Client::Codex
        && (safe(&dir.join("thread-sync.json"))?.try_exists()?
            || safe(&dir.join("history-sync.json"))?.try_exists()?))
}

/// Called under the same profile lock by writers of shared client configuration.
pub fn require_no_pending_switch(home_state_dir: &Path, client: Client) -> Result<()> {
    let dir = home_state_dir.join(client_dir(client));
    if has_thread_sync(&dir, client)? {
        return Err(Error::Pending);
    }
    for name in ["pending.json", "library-publish.json"] {
        if safe(&dir.join(name))?.try_exists()? {
            return Err(Error::Pending);
        }
    }
    Ok(())
}

pub(super) struct Scope {
    pub home: PathBuf,
    pub id: String,
    pub dir: PathBuf,
    pub client: Client,
    outer: PathBuf,
}
impl Scope {
    pub fn new(shared: &SharedStateRoot, home: &Path, client: Client) -> Result<Self> {
        let home = safe(home)?;
        let base = safe(shared.base_dir())?;
        if home.starts_with(&base) || base.starts_with(&home) {
            return Err(Error::Invalid);
        }
        let (root_id, outer) = shared.install_dir_for(&home)?;
        let label = client_dir(client);
        let dir = safe(&outer.join(label))?;
        Ok(Self {
            home,
            id: format!("{root_id}-{label}"),
            dir,
            client,
            outer,
        })
    }
    pub fn has_pending(&self) -> Result<bool> {
        Ok(safe(&self.dir.join("pending.json"))?.try_exists()?)
    }
    pub fn has_thread_sync(&self) -> Result<bool> {
        has_thread_sync(&self.dir, self.client)
    }
    pub fn active(&self) -> Result<Active> {
        let Some(bytes) = read(&self.dir.join("current.json"))? else {
            return Ok(Active::default());
        };
        let active: Active = decode(&bytes)?;
        match active.format {
            Format::V1 => (),
            Format::CodexLiveV4 if self.client == Client::Codex => (),
            Format::DesktopOfficialV3
                if self.client == Client::ClaudeDesktop
                    && active.slot == Slot::Official
                    && active.provider.is_some() => {}
            _ => return Err(Error::Invalid),
        }
        if let Some(id) = &active.provider {
            valid_revision(id)?
        } else if active.slot == Slot::Provider {
            return Err(Error::Invalid);
        }
        if let Some(id) = &active.staged_provider {
            valid_revision(id)?;
        }
        Ok(active)
    }
    pub fn dormant_gateway(
        &self,
        vault: &dyn CredentialVault,
        active: &Active,
    ) -> Result<Option<profiles::DormantGateway>> {
        if active.format != Format::DesktopOfficialV3 {
            // V1 made no claim about the dormant token; force the selected key
            // when a confirmed activation overwrites a structurally owned gateway.
            return Ok(None);
        }
        let id = active.provider.as_deref().ok_or(Error::Invalid)?;
        Ok(Some(self.secret(vault, id, "dormant-gateway")?))
    }
    /// Older saves could publish DesktopOfficialV3 even when the separate
    /// seal was never stored. Only a fresh, explicit save may replace it.
    /// The preview and ordinary switch paths still require the original seal.
    pub fn dormant_proof_for_save(
        &self,
        vault: &dyn CredentialVault,
        active: &Active,
        saved: Option<&Saved>,
        live: &ProfileFiles,
        entry: Option<&[u8]>,
    ) -> Result<Option<profiles::DormantGateway>> {
        if active.format != Format::DesktopOfficialV3 {
            return Ok(None);
        }
        let revision = active.provider.as_deref().ok_or(Error::Invalid)?;
        if let Some(bytes) = vault.get(&self.key(revision, "dormant-gateway")?)? {
            return Ok(Some(decode(bytes.as_slice())?));
        }
        // An unreadable or malformed seal is not evidence of an old failed
        // put. For a missing seal require the entire prior host snapshot,
        // including native selectors, the exact saved key and model choices.
        let saved = saved.ok_or(Error::Conflict)?;
        if self.client != Client::ClaudeDesktop
            || active.slot != Slot::Official
            || saved.portal_write_hash.is_some()
            || live != &saved.applied
            || !profiles::desktop_is_official(live, entry)?
        {
            return Err(Error::Conflict);
        }
        let mut expected = profiles::desktop_dormant_provider(
            live,
            &saved.profile,
            &saved.key,
            Some((&saved.applied, &saved.key)),
            None,
            entry,
        )?;
        let exact = &expected == live;
        profile_text::clear(&mut expected);
        if !exact {
            return Err(Error::Conflict);
        }
        // Keep the old revision immutable. publish_dormant verifies and
        // publishes a seal for the replacement revision via its normal WAL.
        Ok(Some(profiles::DormantGateway::freeze(live)?))
    }

    pub fn read_profiles(&self) -> Result<ProfileFiles> {
        profiles::paths(self.client)
            .iter()
            .map(|p| Ok((p.to_string(), read(&self.home.join(p))?)))
            .collect()
    }
    pub fn write_profiles_atomic(
        &self,
        before: &ProfileFiles,
        after: &ProfileFiles,
        tx: &str,
    ) -> Result<()> {
        for name in profiles::paths(self.client) {
            let path = safe(&self.home.join(name))?;
            let expected_before = before.get(*name).and_then(|v| v.as_ref());
            let desired = after.get(*name).and_then(|v| v.as_ref());
            let now = read(&path)?;
            if now.as_ref() == desired {
                continue;
            }
            if now.as_ref() != expected_before {
                return Err(Error::Conflict);
            }
            if let Some(bytes) = desired {
                if let Some(parent) = path.parent() {
                    tx_engine::create_synced_directories(parent)?;
                }
                let tmp = tx_engine::tx_scoped_sibling_path(&path, tx, "tmp");
                unlink(&tmp)?;
                tx_engine::write_synced_bytes(&tmp, bytes)?;
                #[cfg(unix)]
                {
                    fs::rename(&tmp, &path)?;
                    tx_engine::sync_parent(&path)?;
                }
                #[cfg(not(unix))]
                tx_engine::atomic_replace_file_with_tx_id(&tmp, &path, tx)?;
            } else {
                unlink(&path)?;
            }
        }
        Ok(())
    }
    pub fn read_desktop_applied_entry(
        &self,
        files: &ProfileFiles,
    ) -> Result<Option<Zeroizing<Vec<u8>>>> {
        if self.client != Client::ClaudeDesktop {
            return Ok(None);
        }
        let Some(rel) = profiles::desktop_applied_entry_rel_path(files)? else {
            return Ok(None);
        };
        Ok(read(&self.home.join(rel))?.map(Zeroizing::new))
    }
    pub fn require_other_idle(&self) -> Result<()> {
        if self.has_thread_sync()? {
            return Err(Error::Pending);
        }
        self.require_outer_idle()
    }

    // Both recovery entry points already hold the profile lock. A legacy
    // thread step cannot decide the rollout while another writer is pending.
    pub fn settle_thread_if_idle(&self, closed_host: Option<&dyn AuditSink>) -> Result<()> {
        if !self.has_thread_sync()? {
            return self.require_outer_idle();
        }
        if self.has_pending()? || safe(&self.publication_path())?.try_exists()? {
            return Err(Error::Pending);
        }
        self.require_outer_idle()?;
        if safe(&self.dir.join("history-sync.json"))?.try_exists()? {
            // Only an offline recovery can finish a whole-library migration.
            // Never arbitrate between independently owned steps.
            if safe(&self.dir.join("thread-sync.json"))?.try_exists()? {
                return Err(Error::Pending);
            }
            codex_live::recover_batch(self, closed_host.ok_or(Error::Pending)?)?;
        } else {
            history::settle_thread(&self.home, &self.dir)?;
        }
        self.require_other_idle()
    }

    fn require_outer_idle(&self) -> Result<()> {
        if safe(&self.outer.join("active-shared-tx.json"))?.try_exists()?
            || !tx_engine::discover_pending_journals_readonly(&self.outer)?.is_empty()
            || self.external_profile_write_pending()?
        {
            return Err(Error::Pending);
        }
        Ok(())
    }

    // A Desktop restore owns multiple profile homes but keeps its one WAL
    // under the first-party lock. Look only at live journals, never archives
    // or the renderer-selected installation. This also covers old WALs.
    fn external_profile_write_pending(&self) -> Result<bool> {
        if self.client != Client::ClaudeDesktop {
            return Ok(false);
        }
        let base = self.outer.parent().ok_or(Error::Invalid)?;
        if !base.try_exists()? {
            return Ok(false);
        }
        for entry in fs::read_dir(base)? {
            let entry = entry?;
            let state = entry.path();
            if state == self.outer
                || !entry
                    .file_name()
                    .to_str()
                    .is_some_and(tx_engine::is_sha256_hex)
                || !entry.file_type()?.is_dir()
                || fs_guard::is_redirect(&state, &entry.metadata()?)?
            {
                continue;
            }
            let tx = state.join("tx");
            let meta = match fs::symlink_metadata(&tx) {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
                Ok(meta) => meta,
            };
            if !meta.is_dir() || fs_guard::is_redirect(&tx, &meta)? {
                continue;
            }
            // Other clients may have unrelated unreadable journals. Only
            // inspect a live tree containing a restore candidate.
            let mut restoring = false;
            for item in fs::read_dir(&tx)? {
                if item?
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with("restore-downgrade-"))
                {
                    restoring = true;
                    break;
                }
            }
            if !restoring {
                continue;
            }
            for journal in tx_engine::discover_pending_journals_readonly(&state)? {
                if journal.app != "claude" {
                    continue;
                }
                if journal.files.iter().any(|file| {
                    let target = Path::new(&file.target_path);
                    #[cfg(windows)]
                    {
                        if target.starts_with(&self.home) {
                            return true;
                        }
                        let prefix: PathBuf = target
                            .components()
                            .take(self.home.components().count())
                            .collect();
                        prefix
                            .as_os_str()
                            .eq_ignore_ascii_case(self.home.as_os_str())
                    }
                    #[cfg(not(windows))]
                    target.starts_with(&self.home)
                }) || self.bound_to_desktop_restore(base, &journal)?
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    // A v1 snapshot pins the generation of *every* bound profile, even
    // when only first-party files existed. Its WAL lists writes, so an
    // empty third-party profile is discoverable only through the manifest.
    // These fields can block a write, never authorize one.
    fn bound_to_desktop_restore(
        &self,
        base: &Path,
        journal: &tx_engine::TxJournal,
    ) -> Result<bool> {
        let Some((id, attempt)) = journal
            .tx_id
            .strip_prefix("restore-")
            .and_then(|tx| tx.rsplit_once('-'))
        else {
            return Ok(false);
        };
        let uuid = |s: &str| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit());
        if journal.action != "restore-downgrade-snapshot"
            || !id.strip_prefix("downgrade-").is_some_and(uuid)
            || !uuid(attempt)
        {
            return Ok(false);
        }
        let path = safe(
            &base
                .join("downgrade-snapshots")
                .join(id)
                .join("manifest.json"),
        )?;
        match fs::metadata(&path) {
            Ok(meta) if meta.is_file() && meta.len() <= 16 * 1024 * 1024 => {}
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        }
        let Ok(manifest) = serde_json::from_slice::<serde_json::Value>(&fs::read(path)?) else {
            return Ok(false);
        };
        let bindings = &manifest["inventory"]["bindings"];
        let home = self
            .outer
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or(Error::Invalid)?;
        Ok(manifest["schema_version"] == 1
            && manifest["flavor_digest"] == tx_engine::sha256_hex(journal.flavor_id.as_bytes())
            && manifest["snapshot"]["app"] == "claude"
            && manifest["snapshot"]["id"] == id
            && bindings["Desktop"] == journal.root_id
            && (bindings["DesktopLocal3p"] == home || bindings["DesktopRoaming3p"] == home))
    }

    pub fn wal_store(&self, returning: bool) -> Result<SharedStateRoot> {
        let name = if returning {
            "connection-return-journals"
        } else {
            "connection-journals"
        };
        Ok(SharedStateRoot::with_base_dir(safe(
            &self.outer.join(name),
        )?))
    }
    pub fn wal_lock(&self, flavor: &str, pending: &Pending) -> Result<TargetLockGuard> {
        Ok(self
            .wal_store(pending.supersedes.is_some())?
            .try_acquire_lock(&self.dir, flavor, &pending.tx, "connection-wal")?)
    }
    pub fn work(&self, tx: &str) -> Result<PathBuf> {
        valid_revision(tx)?;
        safe(&self.dir.join("work").join(tx))
    }
    pub fn origin_path(&self, tx: &str) -> Result<PathBuf> {
        valid_revision(tx)?;
        safe(&self.dir.join("origins").join(format!("{tx}.json")))
    }
    pub(super) fn key(&self, tx: &str, role: &str) -> Result<String> {
        valid_revision(tx)?;
        Ok(format!("{}-{tx}-{role}", self.id))
    }
    pub fn secret<T: DeserializeOwned>(
        &self,
        vault: &dyn CredentialVault,
        tx: &str,
        role: &str,
    ) -> Result<T> {
        let bytes = vault.get(&self.key(tx, role)?)?.ok_or(Error::Invalid)?;
        decode(bytes.as_slice())
    }
    pub fn put<T: Serialize>(
        &self,
        vault: &dyn CredentialVault,
        tx: &str,
        role: &str,
        value: &T,
    ) -> Result<String> {
        let data = Zeroizing::new(encode(value)?);
        vault.put(&self.key(tx, role)?, &data)?;
        Ok(tx_engine::sha256_hex(&data))
    }
    pub fn read_origin(
        &self,
        vault: &dyn CredentialVault,
        id: &str,
        base_hash: &str,
    ) -> Result<HistoryOrigin> {
        let sealed = self.sealed_origin(vault, id)?;
        let extra = if let Some(hash) = sealed {
            Some(crate::SecretBytes::new(hash.into_bytes()))
        } else {
            vault.get(&self.key(id, "extended-origin")?)?
        };
        let (expected, path) = match &extra {
            Some(bytes) => {
                let hash = std::str::from_utf8(bytes.as_slice()).map_err(|_| Error::Invalid)?;
                (hash, self.extension(id, hash)?)
            }
            None => (base_hash, self.origin_path(id)?),
        };
        let data = read(&path)?.ok_or(Error::Invalid)?;
        if tx_engine::sha256_hex(&data) != expected {
            return Err(Error::Invalid);
        }
        decode(&data)
    }
    fn extension(&self, id: &str, hash: &str) -> Result<PathBuf> {
        valid_revision(id)?;
        if !tx_engine::is_sha256_hex(hash) {
            return Err(Error::Invalid);
        }
        safe(&self.dir.join("extensions").join(id).join(hash))
    }
    pub fn origin_for(&self, vault: &dyn CredentialVault, p: &Pending) -> Result<HistoryOrigin> {
        let id = p.previous.as_deref().ok_or(Error::Invalid)?;
        let saved: Saved = self.secret(vault, id, "slot")?;
        if saved.origin_hash.is_empty() {
            return Ok(HistoryOrigin::default());
        }
        self.read_origin(vault, id, &saved.origin_hash)
    }
    pub fn clean_resources(&self, vault: &dyn CredentialVault, p: &Pending) -> Result<()> {
        let active = self.active()?;
        let current = active.provider.as_deref();
        for id in [Some(p.tx.as_str()), p.previous.as_deref()]
            .into_iter()
            .flatten()
        {
            if current != Some(id) {
                vault.remove(&self.key(id, "slot")?)?;
                vault.remove(&self.key(id, "dormant-gateway")?)?;
                vault.remove(&self.key(id, "extended-origin")?)?;
                tx_engine::remove_tree_no_links(&safe(&self.dir.join("extensions").join(id))?)?;
                unlink(&self.origin_path(id)?)?;
            }
        }
        if let Some(staged_id) = p.previous_staged.as_deref() {
            if active.staged_provider.as_deref() != Some(staged_id) {
                vault.remove(&self.key(staged_id, "staged")?)?;
            }
        }
        vault.remove(&self.key(&p.tx, "intent")?)?;
        vault.remove(&self.key(&p.tx, "tail")?)?;
        let work = self.work(&p.tx)?;
        tx_engine::remove_tree_no_links(&work)?;
        Ok(())
    }
}

pub(super) struct RecoveryCursor<'a> {
    pub pending: &'a Pending,
    pub directory: &'a Path,
    pub file: &'a tx_engine::TxFileEntry,
}

pub(super) struct Materialize<'a> {
    pub recovery: Option<RecoveryCursor<'a>>,
    pub scope: &'a Scope,
    pub tx: &'a str,
    pub vault: &'a dyn CredentialVault,
    pub endpoints: &'a EndpointPolicy,
    pub closed: &'a dyn Fn() -> Result<()>,
}
pub(super) fn guarded(f: impl FnOnce() -> Result<()>) -> tx_engine::Result<()> {
    f().map_err(|err| TxError::CommitGate(Box::new(err)))
}
impl PostCommitSync for Materialize<'_> {
    fn sync_post_commit(&self, _: &Path, payload: &serde_json::Value) -> tx_engine::Result<()> {
        guarded(|| self.apply(payload))
    }
}

impl Saved {
    pub(super) fn portal_write_digest(&self, desired: &ProfileFiles) -> Result<String> {
        #[derive(Serialize)]
        struct Binding<'a> {
            #[serde(with = "profile_text")]
            applied: &'a ProfileFiles,
            #[serde(with = "profile_text")]
            desired: &'a ProfileFiles,
        }
        digest(&Binding {
            applied: &self.applied,
            desired,
        })
    }

    pub(super) fn matches_write(&self, after: &ProfileFiles) -> bool {
        match &self.portal_write_hash {
            Some(hash) => self
                .portal_write_digest(after)
                .is_ok_and(|value| &value == hash),
            None => after == &self.applied,
        }
    }
}

// Recognize a key-only edit by replaying the exact transformation. This also
// covers committed transactions from builds which did not tag key changes.
impl Intent {
    pub(super) fn codex_key_only(&self, saved: &Saved) -> bool {
        if self.target.slot != Slot::Provider
            || self.migrate_history
            || self.target.format != Format::V1
            || self.target.staged_provider.is_some()
            || self.dormant_gateway.is_some()
            || self.displaced_gateway.is_some()
            || self.before == self.after
            || !saved.matches_write(&self.after)
        {
            return false;
        }
        let mut preview = self.before.clone();
        profiles::replace_portal_key(Client::Codex, &mut preview, &saved.profile, &saved.key)
            .is_ok()
            && preview == self.after
    }

    fn merge_codex_key(&mut self, live: &ProfileFiles, saved: &Saved) -> Result<()> {
        let key_only = self.codex_key_only(saved);
        if !key_only {
            // Only a tagged portal change may reconcile the model too. This
            // does not expand what the running host can settle on its own.
            if saved.portal_write_hash.is_none() || !saved.matches_write(&self.after) {
                return Ok(());
            }
            let mut expected = self.before.clone();
            profiles::replace_portal_key(Client::Codex, &mut expected, &saved.profile, &saved.key)?;
            profiles::replace_portal_models(Client::Codex, &mut expected, &saved.profile)?;
            if expected != self.after {
                return Err(Error::Conflict);
            }
        }
        let now = profiles::portal_config_identity(live)?;
        let mut merged = live.clone();
        if now == profiles::portal_config_identity(&self.before)? {
            profiles::replace_portal_key(Client::Codex, &mut merged, &saved.profile, &saved.key)?;
            if !key_only {
                profiles::replace_portal_models(Client::Codex, &mut merged, &saved.profile)?;
            }
        } else if now != profiles::portal_config_identity(&self.after)? {
            return Err(Error::Conflict);
        }
        // Never write an auth file or unrelated settings from the snapshot.
        for (target, source) in [(&mut self.before, live), (&mut self.after, &merged)] {
            target.insert("config.toml".into(), source["config.toml"].clone());
        }
        Ok(())
    }

    fn preserve_desktop_mcp(&mut self, live: &ProfileFiles, saved: &Saved) -> Result<()> {
        let path = "claude_desktop_config.json";
        if self.before[path] == live[path]
            || self.before[path] != self.after[path]
            || saved.portal_write_hash.is_none()
            || !saved.matches_write(&self.after)
        {
            return Ok(());
        }
        let without_mcp =
            |files: &ProfileFiles| -> Result<serde_json::Map<String, serde_json::Value>> {
                let mut cfg: serde_json::Map<String, serde_json::Value> =
                    decode(files[path].as_deref().ok_or(Error::Conflict)?)?;
                cfg.remove("mcpServers");
                Ok(cfg)
            };
        if without_mcp(live)? != without_mcp(&self.before)? {
            return Err(Error::Conflict);
        }
        // The portal edits only the separate gateway. Keep the host's newest
        // bytes verbatim and continue checking both its selectors and the gateway.
        self.before.insert(path.into(), live[path].clone());
        self.after.insert(path.into(), live[path].clone());
        Ok(())
    }

    fn merge_antigravity_key(&mut self, live: &ProfileFiles, saved: &Saved) -> Result<()> {
        if saved.portal_write_hash.is_none() || !saved.matches_write(&self.after) {
            return Ok(());
        }
        let now = profiles::antigravity_portal_identity(live)?;
        let mut merged = live.clone();
        if now == profiles::antigravity_portal_identity(&self.before)? {
            saved.gateway_edit(&self.after)?;
            if now == profiles::antigravity_portal_identity(&self.after)? {
                // Protected key-only rotations need no write to the host's config.
                self.before = live.clone();
                self.after = live.clone();
                return Ok(());
            }
            let mut current: serde_json::Value =
                decode(live["config.json"].as_deref().ok_or(Error::Conflict)?)?;
            let desired: serde_json::Value = decode(
                self.after["config.json"]
                    .as_deref()
                    .ok_or(Error::Conflict)?,
            )?;
            if let Some(gateway) = desired.get("gateway") {
                current["gateway"] = gateway.clone();
            }
            if let Some(models) = desired.get("models") {
                current["models"] = models.clone();
            }
            merged.insert(
                "config.json".into(),
                Some(serde_json::to_vec_pretty(&current).map_err(|_| Error::Invalid)?),
            );
        } else if now != profiles::antigravity_portal_identity(&self.after)? {
            return Err(Error::Conflict);
        }
        self.before = live.clone();
        self.after = merged;
        Ok(())
    }
}

impl Materialize<'_> {
    fn apply(&self, payload: &serde_json::Value) -> Result<()> {
        (self.closed)()?;
        let (tx, expected): (String, String) =
            serde_json::from_value(payload.clone()).map_err(|_| Error::Invalid)?;
        if tx != self.tx {
            return Err(Error::Invalid);
        }
        let scope = self.scope;
        let data = self
            .vault
            .get(&scope.key(&tx, "intent")?)?
            .ok_or(Error::Invalid)?;
        if tx_engine::sha256_hex(data.as_slice()) != expected {
            return Err(Error::Invalid);
        }
        let mut intent: Intent = decode(data.as_slice())?;
        if scope.active()? != intent.target {
            return Err(Error::Conflict);
        }
        if intent.target.slot == Slot::Provider {
            if intent.target.provider.as_deref() != Some(&tx) {
                return Err(Error::Invalid);
            }
            let slot: Saved = scope.secret(self.vault, &tx, "slot")?;
            self.endpoints.check(&slot.profile)?;
        }
        let work = scope.work(&tx)?;
        let bytes = read(&work.join("plan.json"))?.ok_or(Error::Invalid)?;
        if tx_engine::sha256_hex(&bytes) != intent.history_hash {
            return Err(Error::Invalid);
        }
        let plan: HistoryPlan = decode(&bytes)?;
        let live = scope.read_profiles()?;
        if !live.keys().eq(intent.before.keys()) || !live.keys().eq(intent.after.keys()) {
            return Err(Error::Invalid);
        }
        if scope.client == Client::Codex
            && intent.target.slot == Slot::Provider
            && !intent.migrate_history
        {
            let saved: Saved = scope.secret(self.vault, &tx, "slot")?;
            intent.merge_codex_key(&live, &saved)?;
        }
        if scope.client == Client::ClaudeDesktop && intent.target.slot == Slot::Provider {
            let saved: Saved = scope.secret(self.vault, &tx, "slot")?;
            intent.preserve_desktop_mcp(&live, &saved)?;
        }
        if scope.client == Client::Antigravity && intent.target.slot == Slot::Provider {
            let saved: Saved = scope.secret(self.vault, &tx, "slot")?;
            intent.merge_antigravity_key(&live, &saved)?;
        }
        if self.recovery.is_some() && scope.client == Client::Codex {
            let name = "auth.json";
            let now = &live[name];
            if now != &intent.before[name] && now != &intent.after[name] {
                match now {
                    Some(bytes) if profiles::is_official_auth(bytes) => {
                        intent.after.insert(name.into(), now.clone());
                    }
                    None if intent.after[name]
                        .as_deref()
                        .is_some_and(profiles::is_official_auth) =>
                    {
                        intent.before.insert(name.into(), None);
                    }
                    _ => return Err(Error::Conflict),
                }
            }
        }
        for (name, actual) in &live {
            if actual != &intent.before[name] && actual != &intent.after[name] {
                return Err(Error::Conflict);
            }
        }
        let tail_revision = self
            .recovery
            .as_ref()
            .filter(|_| intent.migrate_history)
            .map(|recovery| recovery.history_revision(&intent.target))
            .transpose()?;
        history::apply(&scope.home, &work, &plan)?;
        if let Some(id) = tail_revision {
            self.reconcile_late_history(&work, &intent.target, id)?;
        }
        // This is a committed switch. Handle the old route's transcripts
        // before publishing settings.json so replay cannot strip later turns
        // written by the new route. No history work for a provider-only edit.
        if scope.client == Client::ClaudeCode
            && live != intent.after
            && profiles::validate_official(scope.client, &intent.before).is_ok()
                != (intent.target.slot == Slot::Official)
        {
            crate::claude_history::sanitize_claude_code_thinking_signatures(
                &scope.home,
                None,
                &tx,
            )?;
        }
        for name in profiles::paths(scope.client) {
            let path = safe(&scope.home.join(name))?;
            let before = &intent.before[*name];
            let after = &intent.after[*name];
            let now = read(&path)?;
            if &now == after {
                continue;
            }
            if &now != before {
                return Err(Error::Conflict);
            }
            if let Some(bytes) = after {
                let tmp = tx_engine::tx_scoped_sibling_path(&path, &tx, "tmp");
                unlink(&tmp)?;
                tx_engine::write_synced_bytes(&tmp, bytes)?;
                // Config may now carry a bearer token. Keep the private staging mode on Unix.
                #[cfg(unix)]
                {
                    fs::rename(&tmp, &path)?;
                    tx_engine::sync_parent(&path)?;
                }
                #[cfg(not(unix))]
                tx_engine::atomic_replace_file_with_tx_id(&tmp, &path, &tx)?;
            } else {
                unlink(&path)?;
            }
        }
        if intent.target.format == Format::DesktopOfficialV3 {
            let proof = intent.dormant_gateway.as_ref().ok_or(Error::Invalid)?;
            let id = intent.target.provider.as_deref().ok_or(Error::Invalid)?;
            if scope.client != Client::ClaudeDesktop
                || intent.target.slot != Slot::Official
                || !proof.matches_files(&intent.after)?
            {
                return Err(Error::Invalid);
            }
            self.vault
                .put(&scope.key(id, "dormant-gateway")?, &encode(proof)?)?;
            if let Some(raw) = &intent.displaced_gateway {
                let mut saved: Saved = scope.secret(self.vault, id, "slot")?;
                saved.last_provider_gateway = Some(raw.clone());
                scope.put(self.vault, id, "slot", &saved)?;
            }
        }
        Ok(())
    }
}
