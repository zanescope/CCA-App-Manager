//! Coordinate a confirmed switch. The shared client lock covers both the WAL decision
//! and its replayable effects. Only opaque revision IDs enter the public WAL.
use crate::{
    history::{self, HistoryOrigin, HistoryPlan},
    profiles::{self, Client, ProfileFiles, ProviderProfile},
    vault::CredentialVault,
    ConnectionError,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
use tx_engine::{AuditSink, SharedStateRoot, StagedFileWrite, TxRequest};
use ConnectionError as Error;

mod codex_live;
mod dormant;
mod gateway_overlay;
mod official_return;
mod preview;
mod probe;
mod profile_text;
mod provider_library;
mod storage;
pub use codex_live::{CodexHistorySummary, CodexHistorySyncResult, CodexLiveCommit, CodexLiveEdit};
pub use preview::FieldChange;
pub use probe::{PortalProbeContext, PortalProbeCredential};
pub use provider_library::{PortalKeyTarget, SavedConnectionProfile};
pub use storage::require_no_pending_switch;
use storage::*;
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize, Default, ts_rs::TS)]
#[ts(rename = "ConnectionSlot")]
pub enum Slot {
    #[default]
    Official,
    Provider,
}

#[derive(Clone, Copy)]
pub struct OfficialProfile;
#[derive(Clone, Copy)]
pub enum Selection<'a> {
    Official(OfficialProfile),
    Provider(&'a ProviderProfile, &'a str),
    SavedProvider,
    /// An external link can request the saved slot, but never a local service.
    ImportedSavedProvider,
}

pub struct ProfileEntry<'a> {
    pub id: Option<&'a str>,
    pub name: Option<&'a str>,
}

pub struct ProfileChoice<'a> {
    pub selection: Selection<'a>,
    pub entry: Option<ProfileEntry<'a>>,
}

impl<'a> From<Selection<'a>> for ProfileChoice<'a> {
    fn from(selection: Selection<'a>) -> Self {
        Self {
            selection,
            entry: None,
        }
    }
}

#[derive(Default)]
pub struct EndpointPolicy {
    pub allow_custom_endpoints: bool,
    pub allowed_hosts: BTreeSet<String>,
    /// Display label from the build policy, independent of the history provider ID.
    pub codex_provider_name: Option<String>,
}
impl EndpointPolicy {
    fn check(&self, profile: &ProviderProfile) -> Result<()> {
        self.validated_endpoint(&profile.base_url).map(|_| ())
    }

    /// The local UI and existing, user-confirmed profiles may use loopback.
    pub fn validated_endpoint(&self, base_url: &str) -> Result<url::Url> {
        let url = profiles::endpoint_url(base_url).map_err(|_| Error::Endpoint)?;
        let host = url.host_str().ok_or(Error::Endpoint)?;
        if !self.allow_custom_endpoints
            && (url.scheme() != "https"
                || !self
                    .allowed_hosts
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(host)))
        {
            return Err(Error::Endpoint);
        }
        Ok(url)
    }

    pub fn validated_import_endpoint(&self, base_url: &str) -> Result<url::Url> {
        profiles::public_endpoint_url(base_url).map_err(|_| Error::Endpoint)?;
        self.validated_endpoint(base_url)
    }
}

#[derive(Debug, Serialize, PartialEq, Eq, ts_rs::TS)]
pub enum FileChange {
    Create,
    Update,
    Remove,
}
#[derive(Debug, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct SwitchPreview {
    pub from: Slot,
    pub to: Slot,
    pub files: Vec<(String, FileChange)>,
    pub fields: Vec<FieldChange>,
    pub provider_host: Option<String>,
    pub synchronize_history: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub claude_sessions: Option<crate::claude_history::ClaudeSessionPreview>,
    pub confirmation: String,
}

/// The last settled slot, or the recognizable initial subscription route.
/// An in-flight commit may already have changed the pointer but still have client files to sync.
#[derive(Debug, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionStatus {
    pub slot: Option<Slot>,
    pub has_saved_provider: bool,
    #[serde(default)]
    pub has_staged_provider: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_key_hint: Option<String>,
    // Only a successful library save identifies the row it published. This is
    // independent of the active slot and must not persist across status reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub saved_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_model: Option<String>,
    pub recovery_pending: bool,
    pub can_return_official: bool,
}

fn mask_saved_key_hint(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("sk-") {
        let chars: Vec<char> = rest.chars().collect();
        if chars.len() >= 10 {
            let head: String = chars[..4].iter().collect();
            let tail: String = chars[chars.len() - 4..].iter().collect();
            return Some(format!("sk-{head}...{tail}"));
        }
        if chars.len() >= 6 {
            let head: String = chars[..2].iter().collect();
            let tail: String = chars[chars.len() - 2..].iter().collect();
            return Some(format!("sk-{head}...{tail}"));
        }
        return Some("sk-****".to_string());
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() >= 12 {
        let head: String = chars[..4].iter().collect();
        let tail: String = chars[chars.len() - 4..].iter().collect();
        return Some(format!("{head}...{tail}"));
    }
    Some("****".to_string())
}

impl ConnectionEngine<'_> {
    /// Match portal state to a physical client home, including after a switch.
    pub fn portal_home_id(&self, home: &Path, client: Client) -> Result<String> {
        Ok(Scope::new(self.shared, home, client)?.id)
    }

    // Observe an existing lock without creating a state directory, a lock
    // file or owner metadata. Every publication creates this lock first.
    fn acquire_read_lock(&self, scope: &Scope) -> Result<Option<fs::File>> {
        let (_, state) = self.shared.install_dir_for(&scope.home)?;
        let path = tx_engine::checked_path(&state.join("target.lock"))?;
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if let Err(error) = tx_engine::lock_file_shared(&file) {
            if error.kind() != std::io::ErrorKind::TimedOut {
                return Err(error.into());
            }
            let owner = read(&state.join("target.lock.owner.json"))?
                .and_then(|bytes| decode::<tx_engine::LockOwnerMetadata>(&bytes).ok())
                .map(|owner| {
                    format!(
                        "PID {}, flavor={}, op={}, tx={}",
                        owner.pid, owner.flavor_id, owner.operation, owner.tx_id
                    )
                })
                .unwrap_or_else(|| "另一进程或发行版实例".into());
            return Err(tx_engine::TxError::TargetLocked { owner }.into());
        }
        Ok(Some(file))
    }

    /// The caller holds the ordered profile locks while confirming a repair.
    /// Preview is read-only and the entire binding is checked again at commit.
    pub fn claude_session_revision(&self, home: &Path) -> Result<(Slot, String)> {
        let scope = Scope::new(self.shared, home, Client::ClaudeDesktop)?;
        scope.require_other_idle()?;
        self.require_readable_library(&scope)?;
        let active = scope.active()?;
        let id = active.provider.as_deref().ok_or(Error::Conflict)?;
        let saved: Saved = scope.secret(self.vault, id, "slot")?;
        let files = scope.read_profiles()?;
        let applied = scope.read_desktop_applied_entry(&files)?;
        if self.observed_desktop_slot(&scope, Some(&saved))? != Some(active.slot)
            || scope.active()? != active
            || scope.read_profiles()? != files
        {
            return Err(Error::Conflict);
        }
        let revision = digest(&(&scope.id, &active, &files, applied.as_deref()))?;
        Ok((active.slot, revision))
    }

    fn observed_desktop_slot(&self, scope: &Scope, saved: Option<&Saved>) -> Result<Option<Slot>> {
        let live = scope.read_profiles()?;
        if matches!(scope.client, Client::Antigravity | Client::Codex) {
            if profiles::validate_official(scope.client, &live).is_ok() {
                return Ok(Some(Slot::Official));
            }
            let Some(saved) = saved else { return Ok(None) };
            if scope.client == Client::Antigravity {
                return Ok(saved.gateway_edit(&live).ok().map(|edit| {
                    if edit.enabled {
                        Slot::Provider
                    } else {
                        Slot::Official
                    }
                }));
            }
            let route =
                profiles::codex_probe_route(live.get("config.toml").and_then(Option::as_deref));
            return Ok(route
                .ok()
                .flatten()
                .filter(|r| r.matches_profile(scope.client, &saved.profile))
                .map(|_| Slot::Provider));
        }
        let entry = scope.read_desktop_applied_entry(&live)?;
        if profiles::desktop_is_official(&live, entry.as_deref().map(Vec::as_slice))? {
            return Ok(Some(Slot::Official));
        }
        if let Some(saved) = saved {
            if matches!(
                profiles::observed_desktop_gateway(&live, &saved.applied),
                Ok(true)
            ) {
                return Ok(Some(Slot::Provider));
            }
        }
        Ok(None)
    }

    pub fn status(&self, home: &Path, client: Client) -> Result<ConnectionStatus> {
        let scope = Scope::new(self.shared, home, client)?;
        let unsettled = || ConnectionStatus {
            slot: None,
            has_saved_provider: false,
            has_staged_provider: false,
            saved_key_hint: None,
            saved_profile_id: None,
            active_model: None,
            recovery_pending: true,
            can_return_official: self.interrupted_provider(&scope).is_ok(),
        };
        if scope.has_pending()? || scope.has_thread_sync()? {
            return Ok(unsettled());
        }
        if read(&scope.publication_path())?.is_some() {
            return Ok(unsettled());
        }
        let active = scope.active()?;
        let applied = active
            .provider
            .as_deref()
            .filter(|_| {
                client == Client::ClaudeDesktop
                    || active.slot == Slot::Provider
                    || active.staged_provider.is_none()
            })
            .and_then(|id| scope.secret::<Saved>(self.vault, id, "slot").ok());
        let slot = if client != Client::ClaudeCode && active.provider.is_some() {
            self.observed_desktop_slot(&scope, applied.as_ref())?
        } else if active.provider.is_some() {
            Some(active.slot)
        } else {
            let current = scope.read_profiles()?;
            let applied_entry = scope.read_desktop_applied_entry(&current)?;
            if profiles::validate_official_with_entry(
                client,
                &current,
                applied_entry.as_deref().map(Vec::as_slice),
            )
            .is_ok()
            {
                Some(active.slot)
            } else {
                None
            }
        };
        let active_model = applied
            .as_ref()
            .filter(|s| slot == Some(Slot::Provider) && self.endpoints.check(&s.profile).is_ok())
            .map(|s| s.profile.model.clone());
        let staged = active.staged_provider.as_deref().and_then(|id| {
            scope
                .secret::<StagedProvider>(self.vault, id, "staged")
                .ok()
        });
        let candidate = if active.staged_provider.is_some() {
            staged
                .as_ref()
                .map(|s| (s.profile_id.as_deref(), &s.profile, s.key.as_str()))
        } else {
            applied.as_ref().map(|s| (None, &s.profile, s.key.as_str()))
        };
        // A deleted row may still own the live rollback baseline. Do not
        // advertise that baseline as a selectable dormant provider.
        let selectable = candidate.is_some_and(|(id, profile, key)| {
            (active.staged_provider.is_none() && active.slot == Slot::Provider)
                || self
                    .saved_selection_available(&scope, id, profile, key)
                    .unwrap_or(false)
        });
        if scope.has_pending()?
            || read(&scope.publication_path())?.is_some()
            || scope.active()? != active
        {
            return Ok(unsettled());
        }
        Ok(ConnectionStatus {
            slot,
            has_saved_provider: selectable
                && (active.provider.is_some() || active.staged_provider.is_some()),
            has_staged_provider: selectable && active.staged_provider.is_some(),
            saved_key_hint: candidate
                .filter(|_| selectable)
                .and_then(|(_, _, key)| mask_saved_key_hint(key)),
            saved_profile_id: None,
            active_model,
            recovery_pending: false,
            can_return_official: false,
        })
    }

    /// Validate provider route inputs and endpoint policy without touching client files or
    /// requiring the client to be closed. Returns the sanitized public host for display.
    pub fn stage_provider(
        &self,
        profile: &ProviderProfile,
        api_key: &str,
    ) -> Result<Option<String>> {
        self.endpoints.check(profile)?;
        profiles::validate_provider_inputs(profile, api_key)?;
        Ok(preview::public_host(&profile.base_url, api_key, None))
    }

    /// Persist a provider route + API key into the credential vault without modifying live client
    /// files or requiring the target client to exit.
    pub fn save_provider(
        &self,
        home: &Path,
        client: Client,
        profile: &ProviderProfile,
        api_key: &str,
    ) -> Result<ConnectionStatus> {
        self.save_provider_with_entry(home, client, profile, api_key, None)
    }

    pub fn save_provider_with_entry(
        &self,
        home: &Path,
        client: Client,
        profile: &ProviderProfile,
        api_key: &str,
        entry: Option<ProfileEntry<'_>>,
    ) -> Result<ConnectionStatus> {
        self.save_checked(home, client, profile, api_key, entry, None)
    }

    fn save_checked(
        &self,
        home: &Path,
        client: Client,
        profile: &ProviderProfile,
        api_key: &str,
        entry: Option<ProfileEntry<'_>>,
        target: Option<&PortalKeyTarget>,
    ) -> Result<ConnectionStatus> {
        self.save_with_live_provider(home, client, (profile, api_key), entry, target, |_| {
            Ok(None)
        })
        .map(|(status, _)| status)
    }

    fn save_with_live_provider(
        &self,
        home: &Path,
        client: Client,
        (profile, api_key): (&ProviderProfile, &str),
        entry: Option<ProfileEntry<'_>>,
        target: Option<&PortalKeyTarget>,
        observe: impl FnOnce(&Scope) -> Result<Option<Saved>>,
    ) -> Result<(ConnectionStatus, bool)> {
        let public_host = self.stage_provider(profile, api_key)?;
        let scope = Scope::new(self.shared, home, client)?;
        let tx = tx_engine::next_tx_id("connection");
        let _outer =
            self.shared
                .try_acquire_lock(&scope.home, self.flavor, &tx, "connection-save")?;
        scope.require_other_idle()?;
        self.require_settled_library(&scope)?;
        let active = scope.active()?;
        let before = active.clone();
        if let Some(target) = target {
            self.check_key_target(&scope, target)?;
            if target.live() || (active.slot != Slot::Official && client != Client::ClaudeDesktop) {
                return Err(Error::Conflict);
            }
        }
        // The native file stays Official when the language server alone has
        // switched to the protected gateway. Do not rewrite that file or the
        // durable slot merely to stage the next selection.
        let hot = if active.slot == Slot::Official && target.is_none() {
            observe(&scope)?
        } else {
            None
        };
        let running = active.slot == Slot::Provider || hot.is_some();
        let edit = entry
            .map(|entry| {
                self.plan_library_edit(&scope, entry, profile, api_key, false, hot.is_some())
            })
            .transpose()?;
        let saved_profile_id = edit.as_ref().map(|edit| edit.id.clone());
        let saved_status = || {
            let mut status = self.status(home, client)?;
            status.saved_profile_id = saved_profile_id.clone();
            if let Some(saved) = &hot {
                status.slot = Some(Slot::Provider);
                status.active_model = Some(saved.profile.model.clone());
            }
            Ok((status, hot.is_some()))
        };
        // A label-only save must not stage a redundant switch.
        let unchanged = target.is_none()
            && running
            && active
                .provider
                .as_deref()
                .and_then(|id| scope.secret::<Saved>(self.vault, id, "slot").ok())
                .is_some_and(|saved| saved.profile == *profile && saved.key == api_key);
        if unchanged
            && !self.staged_is_pending_edit(&scope, &active, saved_profile_id.as_deref())?
        {
            self.stage_library(&scope, &tx, &before, &active, edit)?;
            return saved_status();
        }
        let previous_provider = active.provider.clone();
        let previous_staged = active.staged_provider.clone();
        let mut dormant = None;
        let next_active = if unchanged {
            Active {
                staged_provider: None,
                ..active
            }
        } else if !running || target.is_some() {
            let old_saved_opt: Option<Saved> = active
                .provider
                .as_deref()
                .map(|old_id| scope.secret(self.vault, old_id, "slot"))
                .transpose()?;
            let mut old_dormant = None;
            let mut next_kind = active.kind;
            let (mut official, mut applied, origin_hash, last_provider_gateway) =
                if let Some(old_saved) = &old_saved_opt {
                    (
                        old_saved.official.clone(),
                        old_saved.applied.clone(),
                        old_saved.origin_hash.clone(),
                        old_saved.last_provider_gateway.clone(),
                    )
                } else {
                    (
                        ProfileFiles::new(),
                        ProfileFiles::new(),
                        String::new(),
                        None,
                    )
                };
            let mut preimage = None;
            if client == Client::ClaudeDesktop {
                let live = scope.read_profiles()?;
                if target.is_some_and(|t| {
                    self.portal_binding(&scope, &active, &live).as_deref().ok()
                        != Some(t.revision())
                }) {
                    return Err(Error::Conflict);
                }
                let applied_entry = scope.read_desktop_applied_entry(&live)?;
                old_dormant = scope.dormant_proof_for_save(
                    self.vault,
                    &active,
                    old_saved_opt.as_ref(),
                    &live,
                    applied_entry.as_deref().map(Vec::as_slice),
                )?;
                let prev_ref = old_saved_opt
                    .as_ref()
                    .filter(|s| !s.applied.is_empty())
                    .map(|s| (&s.applied, s.key.as_str()));
                if let Ok(dormant_files) = profiles::desktop_dormant_provider(
                    &live,
                    profile,
                    api_key,
                    prev_ref,
                    old_dormant.as_ref(),
                    applied_entry.as_deref().map(Vec::as_slice),
                ) {
                    if official.is_empty() {
                        official = live.clone();
                    }
                    applied = dormant_files;
                    next_kind = SwitchKind::DesktopOfficial;
                    preimage = Some(live);
                }
            }
            if client == Client::ClaudeDesktop && target.is_some() && preimage.is_none() {
                return Err(Error::Conflict);
            }
            let saved = Saved {
                profile: profile.clone(),
                key: api_key.to_owned(),
                portal_write_hash: None,
                official,
                applied,
                origin_hash,
                last_provider_gateway,
            };
            if let Some(live) = preimage {
                dormant = Some((live, saved));
            } else {
                if let Some(proof) = old_dormant {
                    self.put_verified(&scope, &tx, "dormant-gateway", &proof)?;
                }
                scope.put(self.vault, &tx, "slot", &saved)?;
            }
            Active {
                schema: RecordSchema,
                kind: next_kind,
                slot: Slot::Official,
                provider: Some(tx.clone()),
                staged_provider: None,
            }
        } else {
            let staged = StagedProvider {
                profile: profile.clone(),
                key: api_key.to_owned(),
                profile_id: saved_profile_id.clone(),
            };
            scope.put(self.vault, &tx, "staged", &staged)?;
            Active {
                staged_provider: Some(tx.clone()),
                ..active
            }
        };
        tx_engine::create_synced_directories(&scope.dir)?;
        let saved_dormant = dormant.is_some();
        if let Some((live, saved)) = dormant {
            self.publish_dormant(&scope, before, next_active, live, saved, edit)?;
        } else {
            self.stage_library(&scope, &tx, &before, &next_active, edit)?;
            tx_engine::write_atomic_json(&scope.dir.join("current.json"), &next_active, &tx)?;
            if next_active.slot == Slot::Official && previous_provider != next_active.provider {
                if let Some(old_id) = previous_provider.as_deref() {
                    let _ = self.vault.remove(&scope.key(old_id, "slot")?);
                    let _ = self.vault.remove(&scope.key(old_id, "dormant-gateway")?);
                    let _ = self.vault.remove(&scope.key(old_id, "extended-origin")?);
                }
            }
            if let Some(old_staged) = previous_staged.as_deref() {
                let _ = self.vault.remove(&scope.key(old_staged, "staged")?);
            }
        }
        let host_label = public_host.as_deref().unwrap_or("configured-host");
        let _ = self.audit.append_idempotent(tx_engine::AuditRecord {
            timestamp: chrono::Utc::now().to_rfc3339(),
            app: "connections".into(),
            action: "save-provider".into(),
            root_id: Some(scope.id.clone()),
            tx_id: Some(tx),
            target_path: scope.dir.join("current.json").display().to_string(),
            before_sha256: None,
            after_sha256: None,
            backup_path: None,
            files: vec![],
            note: if saved_dormant {
                format!("已保存 Claude Desktop 休眠网关（主机：{host_label}），保留官方会话")
            } else {
                format!("已保存 {client:?} 服务商配置到系统凭据库（主机：{host_label}，未改动运行中客户端文件）")
            },
        });
        self.settle_library(&scope, None)?;
        saved_status()
    }

    /// Read the active or staged provider profile + API key from the credential vault for
    /// synchronizing companion in-process portal runtimes (never exposed to renderer IPC).
    pub fn saved_provider_credentials(
        &self,
        home: &Path,
        client: Client,
    ) -> Result<Option<(Slot, ProviderProfile, zeroize::Zeroizing<String>)>> {
        let scope = Scope::new(self.shared, home, client)?;
        if scope.has_pending()? {
            return Ok(None);
        }
        let active = scope.active()?;
        if let Some(staged_id) = active.staged_provider.as_deref() {
            let staged: StagedProvider = scope.secret(self.vault, staged_id, "staged")?;
            if !self.saved_selection_available(
                &scope,
                staged.profile_id.as_deref(),
                &staged.profile,
                &staged.key,
            )? {
                return Ok(None);
            }
            return Ok(Some((
                active.slot,
                staged.profile.clone(),
                zeroize::Zeroizing::new(staged.key.clone()),
            )));
        }
        if let Some(provider_id) = active.provider.as_deref() {
            let saved: Saved = scope.secret(self.vault, provider_id, "slot")?;
            if active.slot == Slot::Official
                && !self.saved_selection_available(&scope, None, &saved.profile, &saved.key)?
            {
                return Ok(None);
            }
            return Ok(Some((
                active.slot,
                saved.profile.clone(),
                zeroize::Zeroizing::new(saved.key.clone()),
            )));
        }
        Ok(None)
    }

    /// Prepare the saved desktop route without leaving the official session.
    pub fn sync_desktop_dormant_provider(&self, home: &Path, client: Client) -> Result<bool> {
        if client != Client::ClaudeDesktop {
            return Ok(false);
        }
        let scope = Scope::new(self.shared, home, client)?;
        if scope.has_pending()? {
            return Ok(false);
        }
        let initial = scope.active()?;
        if initial.slot != Slot::Official
            || initial.provider.is_none()
            || initial.kind == SwitchKind::DesktopOfficial
        {
            return Ok(false);
        }
        let tx = tx_engine::next_tx_id("connection");
        let _outer = self.shared.try_acquire_lock(
            &scope.home,
            self.flavor,
            &tx,
            "connection-sync-dormant",
        )?;
        scope.require_other_idle()?;
        self.require_settled_library(&scope)?;
        let active = scope.active()?;
        if active.slot != Slot::Official || active.kind == SwitchKind::DesktopOfficial {
            return Ok(false);
        }
        let Some(old_id) = active.provider.as_deref() else {
            return Ok(false);
        };
        let old_saved: Saved = scope.secret(self.vault, old_id, "slot")?;
        // A rollback snapshot can outlive its deleted library entry. Creating
        // a fresh dormant revision would make that credential selectable again.
        if !self.saved_selection_available(&scope, None, &old_saved.profile, &old_saved.key)? {
            return Ok(false);
        }
        let live = scope.read_profiles()?;
        let applied_entry = scope.read_desktop_applied_entry(&live)?;
        let prev_ref =
            (!old_saved.applied.is_empty()).then_some((&old_saved.applied, old_saved.key.as_str()));
        let dormant_files = match profiles::desktop_dormant_provider(
            &live,
            &old_saved.profile,
            &old_saved.key,
            prev_ref,
            None,
            applied_entry.as_deref().map(Vec::as_slice),
        ) {
            Ok(files) => files,
            Err(_) => return Ok(false),
        };
        let saved = Saved {
            profile: old_saved.profile.clone(),
            key: old_saved.key.clone(),
            portal_write_hash: None,
            official: if old_saved.official.is_empty() {
                live.clone()
            } else {
                old_saved.official.clone()
            },
            applied: dormant_files,
            origin_hash: old_saved.origin_hash.clone(),
            last_provider_gateway: old_saved.last_provider_gateway.clone(),
        };
        let next_active = Active {
            schema: RecordSchema,
            kind: SwitchKind::DesktopOfficial,
            slot: Slot::Official,
            provider: Some(tx.clone()),
            staged_provider: active.staged_provider.clone(),
        };
        self.publish_dormant(&scope, active, next_active, live, saved, None)?;
        Ok(true)
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
struct RecordSchema;

impl TryFrom<u8> for RecordSchema {
    type Error = &'static str;
    fn try_from(value: u8) -> std::result::Result<Self, Self::Error> {
        match value {
            1 => Ok(Self),
            _ => Err("invalid switch record schema"),
        }
    }
}
impl From<RecordSchema> for u8 {
    fn from(_: RecordSchema) -> Self {
        1
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum SwitchKind {
    #[default]
    Standard,
    OfficialReturn,
    DesktopOfficial,
    CodexLive,
    DesktopDormant,
}
#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Active {
    #[serde(rename = "schemaVersion")]
    schema: RecordSchema,
    kind: SwitchKind,
    slot: Slot,
    provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    staged_provider: Option<String>,
}
#[derive(Serialize, Deserialize)]
struct StagedProvider {
    profile: ProviderProfile,
    key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile_id: Option<String>,
}
impl Drop for StagedProvider {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.key.zeroize();
    }
}
#[derive(Serialize, Deserialize)]
struct Saved {
    profile: ProviderProfile,
    key: String,
    #[serde(with = "profile_text")]
    official: ProfileFiles,
    #[serde(with = "profile_text")]
    applied: ProfileFiles,
    /// For a live portal edit the WAL contains full host images, but the
    /// reusable slot advances only the credential and managed model fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    portal_write_hash: Option<String>,
    origin_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_provider_gateway: Option<String>,
}
#[derive(Serialize, Deserialize)]
struct Intent {
    target: Active,
    migrate_history: bool,
    #[serde(with = "profile_text")]
    before: ProfileFiles,
    #[serde(with = "profile_text")]
    after: ProfileFiles,
    history_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dormant_gateway: Option<profiles::DormantGateway>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    displaced_gateway: Option<String>,
}
impl Drop for Saved {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.key.zeroize();
        self.last_provider_gateway.zeroize();
        profile_text::clear(&mut self.official);
        profile_text::clear(&mut self.applied);
    }
}
impl Drop for Intent {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.displaced_gateway.zeroize();
        profile_text::clear(&mut self.before);
        profile_text::clear(&mut self.after);
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct PriorSwitch {
    tx: String,
    previous: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    #[serde(rename = "schemaVersion")]
    schema: RecordSchema,
    kind: SwitchKind,
    tx: String,
    previous: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_staged: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    supersedes: Option<PriorSwitch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    live: Option<codex_live::Phase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    phase: Option<dormant::Phase>,
}

struct Planned {
    retire_provider: bool,
    preview: SwitchPreview,
    active: Active,
    current: ProfileFiles,
    desired: ProfileFiles,
    saved: Option<Saved>,
    dormant_gateway: Option<profiles::DormantGateway>,
    displaced_gateway: Option<String>,
    origin: HistoryOrigin,
    migrate: Option<(String, String)>,
    history_fingerprint: String,
    interrupted: Option<Pending>,
}

pub struct ConnectionEngine<'a> {
    pub shared: &'a SharedStateRoot,
    pub vault: &'a dyn CredentialVault,
    pub audit: &'a dyn AuditSink,
    pub flavor: &'a str,
    pub endpoints: &'a EndpointPolicy,
}

impl ConnectionEngine<'_> {
    pub fn preview(
        &self,
        home: &Path,
        client: Client,
        selection: Selection<'_>,
    ) -> Result<SwitchPreview> {
        let scope = Scope::new(self.shared, home, client)?;
        if !scope.has_pending()? && read(&scope.publication_path())?.is_some() {
            return Err(Error::Pending);
        }
        Ok(self.plan(&scope, selection, false)?.preview)
    }

    fn plan(&self, scope: &Scope, selection: Selection<'_>, live: bool) -> Result<Planned> {
        self.plan_gateway(scope, selection, live, false)
    }

    /// The caller has verified that the selected installation runs the
    /// in-process gateway. Preview binds the key-free host projection too.
    pub fn preview_portal_gateway(
        &self,
        home: &Path,
        selection: Selection<'_>,
    ) -> Result<SwitchPreview> {
        let scope = Scope::new(self.shared, home, Client::Antigravity)?;
        // A committed gateway whose endpoint is now denied may still be
        // superseded by an explicit Official preview. plan_gateway verifies
        // the WAL, cursor, ownership and endpoint before accepting it.
        if !scope.has_pending()? && read(&scope.publication_path())?.is_some() {
            return Err(Error::Pending);
        }
        Ok(self.plan_gateway(&scope, selection, false, true)?.preview)
    }

    fn plan_gateway(
        &self,
        scope: &Scope,
        selection: Selection<'_>,
        live: bool,
        portal_gateway: bool,
    ) -> Result<Planned> {
        scope.require_other_idle()?;
        let interrupted = if scope.has_pending()? {
            if !matches!(selection, Selection::Official(_)) {
                return Err(Error::Pending);
            }
            Some(self.interrupted_provider(scope)?)
        } else {
            None
        };
        let active: Active = scope.active()?;
        let current = scope.read_profiles()?;
        let desktop_official = if scope.client == Client::ClaudeDesktop
            && active.provider.is_some()
            && interrupted.is_none()
        {
            let entry = scope.read_desktop_applied_entry(&current)?;
            Some(profiles::desktop_is_official(
                &current,
                entry.as_deref().map(Vec::as_slice),
            )?)
        } else {
            None
        };
        let saved = if active.slot == Slot::Official
            && matches!(selection, Selection::Official(_))
            && desktop_official != Some(false)
        {
            let applied_entry = scope.read_desktop_applied_entry(&current)?;
            profiles::validate_official_with_entry(
                scope.client,
                &current,
                applied_entry.as_deref().map(Vec::as_slice),
            )?;
            None
        } else {
            active
                .provider
                .as_deref()
                .map(|id| scope.secret::<Saved>(self.vault, id, "slot"))
                .transpose()?
        };
        let to = match selection {
            Selection::Official(_) => Slot::Official,
            _ => Slot::Provider,
        };
        let migrate_history = scope.client == Client::Codex && !live && active.slot != to;
        let origin = if scope.client == Client::Codex && !live && active.slot == Slot::Provider {
            let previous = saved.as_ref().ok_or(Error::Invalid)?;
            if previous.origin_hash.is_empty() {
                HistoryOrigin::default()
            } else {
                scope.read_origin(
                    self.vault,
                    active.provider.as_deref().ok_or(Error::Invalid)?,
                    &previous.origin_hash,
                )?
            }
        } else {
            HistoryOrigin::default()
        };
        let prior_slot = if scope.client == Client::ClaudeDesktop {
            interrupted
                .as_ref()
                .and_then(|(p, _)| p.previous.as_ref())
                .map(|id| scope.secret::<Saved>(self.vault, id, "slot"))
                .transpose()?
        } else {
            None
        };
        let prior_key = prior_slot.as_ref().map(|slot| slot.key.as_str());
        let reselected = if scope.client == Client::ClaudeDesktop
            && active.slot == Slot::Official
            && active.kind == SwitchKind::DesktopOfficial
            && desktop_official == Some(false)
        {
            let prior = saved.as_ref().ok_or(Error::Invalid)?;
            profiles::reselected_desktop_baseline(&current, &prior.official, &prior.applied)?
        } else {
            None
        };
        let native_active = reselected.is_some();
        if desktop_official == Some(false)
            && active.slot == Slot::Official
            && to == Slot::Official
            && !native_active
        {
            return Err(Error::Conflict);
        }
        let native_official = active.slot == Slot::Provider
            && desktop_official == Some(true)
            && profiles::desktop_gateway_matches(
                &current,
                &saved.as_ref().ok_or(Error::Invalid)?.applied,
            )?;
        let official = if let Some(baseline) = reselected {
            baseline
        } else if native_official {
            current.clone()
        } else if active.slot == Slot::Provider {
            let previous = saved.as_ref().ok_or(Error::Invalid)?;
            let restored = scope.gateway_without_startup_models(&current, previous)?;
            let current = restored.as_ref().unwrap_or(&current);
            let official_entry = scope.read_desktop_applied_entry(&previous.official)?;
            let official_entry = official_entry.as_deref().map(Vec::as_slice);
            if let Some((pending, Some(intent))) = &interrupted {
                self.restore_interrupted_profile(
                    scope,
                    current,
                    previous,
                    prior_key,
                    (pending, intent),
                    official_entry,
                )?
            } else {
                profiles::restore(
                    scope.client,
                    current,
                    &previous.official,
                    &previous.applied,
                    profiles::RestoreContext {
                        key: Some(&previous.key),
                        last_provider: previous.last_provider_gateway.as_deref(),
                        applied_entry: official_entry,
                        profile: Some(&previous.profile),
                    },
                )?
            }
        } else {
            current.clone()
        };
        let retire_provider = to == Slot::Official
            && interrupted.is_none()
            && self.detached_provider(scope, &active)?;
        let official = if retire_provider && scope.client == Client::ClaudeDesktop {
            // Older builds could publish an empty library after returning
            // to Official while leaving the old provider cursor in place.
            // In that case the normal Official preview needed no slot.
            let dormant;
            let (prior, proof) = if let Some(saved) = saved.as_ref() {
                (saved, profiles::DormantGateway::freeze(&official)?)
            } else {
                let revision = active.provider.as_deref().ok_or(Error::Invalid)?;
                dormant = scope.secret::<Saved>(self.vault, revision, "slot")?;
                let proof = scope
                    .dormant_gateway(self.vault, &active)?
                    .unwrap_or(profiles::DormantGateway::Absent);
                (&dormant, proof)
            };
            let entry = scope.read_desktop_applied_entry(&official)?;
            let entry = entry.as_deref().map(Vec::as_slice);
            if let Some(removal) =
                profiles::DesktopRetirement::plan(&official, &prior.applied, proof, entry)?
            {
                removal.apply(&official, entry)?
            } else {
                official
            }
        } else {
            official
        };
        let mut dormant_gateway = if !retire_provider
            && scope.client == Client::ClaudeDesktop
            && (active.slot == Slot::Provider || (native_active && to == Slot::Official))
        {
            Some(profiles::DormantGateway::freeze(&official)?)
        } else {
            None
        };
        let mut displaced_gateway = if dormant_gateway.is_some() {
            profiles::displaced_gateway(
                &current,
                &official,
                &[prior_key, saved.as_ref().map(|slot| slot.key.as_str())],
            )?
        } else {
            None
        };
        let mut next = None;
        let staged_saved = if matches!(
            selection,
            Selection::SavedProvider | Selection::ImportedSavedProvider
        ) {
            active
                .staged_provider
                .as_deref()
                .map(|id| scope.secret::<StagedProvider>(self.vault, id, "staged"))
                .transpose()?
        } else {
            None
        };
        let desired = if to == Slot::Provider {
            let current_key;
            let (profile, key) = match selection {
                Selection::Provider(p, k) => (p, k),
                Selection::SavedProvider | Selection::ImportedSavedProvider => {
                    if let Some(staged) = staged_saved.as_ref() {
                        (&staged.profile, staged.key.as_str())
                    } else {
                        let v = saved.as_ref().ok_or(Error::Invalid)?;
                        if live && scope.client == Client::Codex && active.slot == Slot::Official {
                            current_key = self.codex_portal_key(scope, v, &active)?;
                            (&v.profile, current_key.as_str())
                        } else {
                            (&v.profile, v.key.as_str())
                        }
                    }
                }
                Selection::Official(_) => unreachable!(),
            };
            if matches!(selection, Selection::ImportedSavedProvider) {
                self.endpoints
                    .validated_import_endpoint(&profile.base_url)?;
            } else {
                self.endpoints.check(profile)?;
            }
            if matches!(
                selection,
                Selection::SavedProvider | Selection::ImportedSavedProvider
            ) && !self.saved_selection_available(
                scope,
                staged_saved
                    .as_ref()
                    .and_then(|entry| entry.profile_id.as_deref()),
                profile,
                key,
            )? {
                return Err(Error::Conflict);
            }
            let dormant = if scope.client == Client::ClaudeDesktop && active.slot == Slot::Official
            {
                let proof = scope.dormant_gateway(self.vault, &active)?;
                // The confirmation digest binds the live preimage again at commit.
                if native_active && matches!(proof, Some(profiles::DormantGateway::Present(_))) {
                    Some(profiles::DormantGateway::freeze(&official)?)
                } else {
                    proof
                }
            } else {
                dormant_gateway.take()
            };
            let official_entry = scope.read_desktop_applied_entry(&official)?;
            let mut files = profiles::render_provider(
                scope.client,
                &official,
                profile,
                key,
                profiles::ProviderContext {
                    previous: saved
                        .as_ref()
                        .map(|previous| (&previous.applied, previous.key.as_str())),
                    dormant: dormant.as_ref(),
                    applied_entry: official_entry.as_deref().map(Vec::as_slice),
                    codex_provider_name: self.endpoints.codex_provider_name.as_deref(),
                },
            )?;
            if portal_gateway {
                provider_library::project_gateway_key(&mut files, key, true)?;
            }
            next = Some(Saved {
                profile: profile.clone(),
                key: key.into(),
                portal_write_hash: None,
                official: official.clone(),
                applied: files.clone(),
                origin_hash: String::new(),
                last_provider_gateway: saved
                    .as_ref()
                    .filter(|prior| &prior.profile == profile && prior.key == key)
                    .and_then(|prior| {
                        displaced_gateway
                            .take()
                            .or_else(|| prior.last_provider_gateway.clone())
                    }),
            });
            files
        } else {
            official.clone()
        };
        let migrate = if migrate_history {
            let name = profiles::official_history_provider(&official)?;
            let provider = profiles::CODEX_PROVIDER_ID.to_owned();
            Some(if to == Slot::Provider {
                (name, provider)
            } else {
                (provider, name)
            })
        } else {
            None
        };
        let history_fingerprint = if let Some((from, to)) = &migrate {
            history::preview(
                &scope.home,
                from,
                to,
                (active.slot == Slot::Provider).then_some(&origin),
            )?
        } else {
            String::new()
        };
        let files = current
            .iter()
            .filter_map(|(name, before)| {
                let after = desired.get(name)?;
                if before == after {
                    return None;
                }
                Some((
                    name.clone(),
                    match (before, after) {
                        (None, _) => FileChange::Create,
                        (_, None) => FileChange::Remove,
                        _ => FileChange::Update,
                    },
                ))
            })
            .collect();
        let fields = preview::changes(&current, &desired)?;
        let provider_host = next.as_ref().and_then(|slot| {
            preview::public_host(
                &slot.profile.base_url,
                &slot.key,
                saved.as_ref().map(|last| last.key.as_str()),
            )
        });
        let confirmation = digest(&(
            &scope.id,
            scope.client,
            &active,
            &current,
            to,
            &desired,
            portal_gateway.then(|| next.as_ref().map(|s| (&s.profile, &s.key))),
            retire_provider,
            &history_fingerprint,
            interrupted.as_ref().map(|(prior, _)| &prior.tx),
        ))?;
        Ok(Planned {
            retire_provider,
            preview: SwitchPreview {
                from: if native_active {
                    Slot::Provider
                } else if native_official {
                    Slot::Official
                } else {
                    active.slot
                },
                to,
                files,
                fields,
                provider_host,
                synchronize_history: migrate_history,
                claude_sessions: None,
                confirmation,
            },
            active,
            current,
            desired,
            saved: next,
            dormant_gateway,
            displaced_gateway,
            origin,
            migrate,
            history_fingerprint,
            interrupted: interrupted.map(|(prior, _)| prior),
        })
    }

    /// Both the initial check and the final, lock-held commit gate must observe a closed client.
    pub fn confirm(
        &self,
        home: &Path,
        client: Client,
        selection: Selection<'_>,
        confirmation: &str,
        closed: &dyn Fn() -> Result<()>,
    ) -> Result<Slot> {
        self.confirm_with_gate(home, client, selection, confirmation, closed, &|| Ok(()))
    }
    pub fn confirm_with_gate<'s>(
        &self,
        home: &Path,
        client: Client,
        choice: impl Into<ProfileChoice<'s>>,
        confirmation: &str,
        closed: &dyn Fn() -> Result<()>,
        commit: &dyn Fn() -> Result<()>,
    ) -> Result<Slot> {
        self.commit_checked(
            home,
            client,
            choice.into(),
            Some(confirmation),
            None,
            false,
            closed,
            commit,
        )
    }

    pub fn confirm_portal_gateway(
        &self,
        home: &Path,
        choice: ProfileChoice<'_>,
        confirmation: &str,
        closed: &dyn Fn() -> Result<()>,
        commit: &dyn Fn() -> Result<()>,
    ) -> Result<Slot> {
        self.commit_checked(
            home,
            Client::Antigravity,
            choice,
            Some(confirmation),
            None,
            true,
            closed,
            commit,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_checked(
        &self,
        home: &Path,
        client: Client,
        choice: ProfileChoice<'_>,
        confirmation: Option<&str>,
        repair: Option<&PortalKeyTarget>,
        portal_gateway: bool,
        closed: &dyn Fn() -> Result<()>,
        commit: &dyn Fn() -> Result<()>,
    ) -> Result<Slot> {
        closed()?;
        let scope = Scope::new(self.shared, home, client)?;
        let tx = tx_engine::next_tx_id("connection");
        let _outer =
            self.shared
                .try_acquire_lock(&scope.home, self.flavor, &tx, "connection-switch")?;
        if !scope.has_pending()? {
            self.settle_library(&scope, None)?;
        }
        let ProfileChoice { selection, entry } = choice;
        let mut planned = match (repair, selection) {
            (Some(target), Selection::Provider(profile, key)) => {
                self.portal_edit_plan(&scope, target, profile, key)?
            }
            (None, _) => {
                let plan = self.plan_gateway(&scope, selection, false, portal_gateway)?;
                if Some(plan.preview.confirmation.as_str()) != confirmation {
                    return Err(Error::Conflict);
                }
                plan
            }
            _ => return Err(Error::Invalid),
        };
        if client == Client::Antigravity
            && planned.active.slot == Slot::Official
            && planned.preview.to == Slot::Provider
        {
            self.preserve_external_gateway(&scope, &planned.current)?;
        }
        let edit = match (entry, selection) {
            (Some(entry), Selection::Provider(profile, key)) => {
                Some(self.plan_library_edit(&scope, entry, profile, key, true, false)?)
            }
            (Some(_), _) => return Err(Error::Invalid),
            _ => None,
        };
        if !planned.retire_provider
            && planned.active.slot == planned.preview.to
            && planned.current == planned.desired
            && planned.active.staged_provider.is_none()
            && !portal_gateway
            && !(client == Client::Antigravity && repair.is_some())
        {
            self.stage_library(&scope, &tx, &planned.active, &planned.active, edit)?;
            return Ok(planned.active.slot);
        }
        let supersedes = planned.interrupted.take().map(|p| PriorSwitch {
            tx: p.tx,
            previous: p.previous,
        });
        let pending = Pending {
            schema: RecordSchema,
            kind: if supersedes.is_some() {
                SwitchKind::OfficialReturn
            } else {
                SwitchKind::Standard
            },
            supersedes,
            tx: tx.clone(),
            previous: planned.active.provider.clone(),
            previous_staged: planned.active.staged_provider.clone(),
            phase: None,
            live: None,
        };
        let lock = scope.wal_lock(self.flavor, &pending)?;
        tx_engine::write_atomic_json(&scope.dir.join("pending.json"), &pending, &tx)?;
        let outcome = (|| {
            let work = scope.work(&tx)?;
            tx_engine::create_synced_directories(&work)?;
            let (plan, origin) = if let Some((from, to)) = &planned.migrate {
                let (plan, origin) = history::prepare(
                    &scope.home,
                    &work,
                    from,
                    to,
                    (planned.active.slot == Slot::Provider).then_some(&planned.origin),
                )?;
                if plan.fingerprint() != planned.history_fingerprint {
                    return Err(Error::Conflict);
                }
                (plan, origin)
            } else {
                (HistoryPlan::default(), planned.origin)
            };
            let plan_bytes = encode(&plan)?;
            tx_engine::write_synced_bytes(&work.join("plan.json"), &plan_bytes)?;
            let mut result = Active {
                schema: RecordSchema,
                kind: if planned.dormant_gateway.is_some() {
                    SwitchKind::DesktopOfficial
                } else {
                    SwitchKind::Standard
                },
                slot: planned.preview.to,
                provider: planned
                    .active
                    .provider
                    .clone()
                    .filter(|_| !planned.retire_provider),
                staged_provider: if planned.preview.to == Slot::Provider {
                    None
                } else {
                    planned.active.staged_provider.clone()
                },
            };
            if let Some(mut saved) = planned.saved.take() {
                let origin_bytes = encode(&origin)?;
                saved.origin_hash = tx_engine::sha256_hex(&origin_bytes);
                tx_engine::write_synced_bytes(&scope.origin_path(&tx)?, &origin_bytes)?;
                scope.put(self.vault, &tx, "slot", &saved)?;
                result.provider = Some(tx.clone());
            }
            let intent = Intent {
                dormant_gateway: planned.dormant_gateway,
                displaced_gateway: planned.displaced_gateway,
                target: result.clone(),
                migrate_history: planned.migrate.is_some(),
                before: planned.current,
                after: planned.desired,
                history_hash: tx_engine::sha256_hex(&plan_bytes),
            };
            let audit_note =
                preview::audit_note(&intent.before, &intent.after, &planned.history_fingerprint)?;
            let intent_hash = scope.put(self.vault, &tx, "intent", &intent)?;
            let observed = read(&scope.dir.join("current.json"))?;
            let observed_state: Active = observed
                .as_deref()
                .map(decode)
                .transpose()?
                .unwrap_or_default();
            if observed_state != planned.active {
                return Err(Error::Conflict);
            }
            let expected_sources = std::collections::BTreeMap::from([(
                ROLE.to_string(),
                observed.map(|b| tx_engine::sha256_hex(&b)),
            )]);
            let writes = [StagedFileWrite {
                role: ROLE.into(),
                target_path: scope.dir.join("current.json"),
                payload: Some(encode(&result)?.into()),
            }];
            let hook = Materialize {
                scope: &scope,
                tx: &tx,
                recovery: None,
                vault: self.vault,
                endpoints: self.endpoints,
                closed,
            };
            let mut gate = || {
                guarded(|| {
                    closed()?;
                    if scope.read_profiles()? != intent.before {
                        return Err(Error::Conflict);
                    }
                    if let Some((from, to)) = &planned.migrate {
                        let current_origin = (planned.preview.from == Slot::Provider)
                            .then(|| scope.origin_for(self.vault, &pending))
                            .transpose()?;
                        if history::preview(&scope.home, from, to, current_origin.as_ref())?
                            != planned.history_fingerprint
                        {
                            return Err(Error::Conflict);
                        }
                    }
                    commit()
                })
            };
            self.stage_library(&scope, &tx, &planned.active, &result, edit)?;
            TxRequest::new(&tx, "connections", "switch", self.flavor, &writes)
                .expected_sources(&expected_sources)
                .before_commit(&mut gate)
                .post_commit(serde_json::json!([tx, intent_hash]), &hook)
                .note(&audit_note)
                .execute(&lock, self.audit)?;
            self.finish_switch(&scope, &lock, &pending, true)?;
            Ok(result.slot)
        })();
        // A rejected preparation has no published decision or live effects. Drop only this
        // staged data. An unresolved WAL is recovered explicitly by the caller.
        if outcome.is_err() {
            let discard = match tx_engine::existing_journal_dir(lock.install_state_dir(), &tx)? {
                None => true,
                Some(_) => tx_engine::load_journal_under_lock(&lock, &tx)
                    .is_ok_and(|j| j.state == tx_engine::TxState::RolledBack && !j.is_blocking()),
            };
            if discard {
                self.finish_switch(&scope, &lock, &pending, false)?;
            } else if repair.is_some() && client == Client::Codex && scope.has_pending()? {
                // Keep the outer profile lock. Only replay this committed key
                // update, never repeat validation or launch a second switch.
                drop(lock);
                return self.recover_switch_locked(&scope, &pending, closed, true);
            }
        }
        outcome
    }

    /// PREPARING/COMMITTING uses the shared WAL recovery policy. A durable COMMITTED
    /// decision finishes materializing the same immutable intent, even after restart.
    pub fn recover(
        &self,
        home: &Path,
        client: Client,
        closed: &dyn Fn() -> Result<()>,
    ) -> Result<Slot> {
        self.recover_with_commit(home, client, closed)
            .map(|(slot, _)| slot)
    }

    /// The second value records an actual committed switch WAL settled under
    /// the home lock. An idle recovery or a rollback cannot authorize a mirror.
    pub fn recover_with_commit(
        &self,
        home: &Path,
        client: Client,
        closed: &dyn Fn() -> Result<()>,
    ) -> Result<(Slot, bool)> {
        closed()?;
        let scope = Scope::new(self.shared, home, client)?;
        let id = tx_engine::next_tx_id("recover-connection");
        let _outer =
            self.shared
                .try_acquire_lock(&scope.home, self.flavor, &id, "connection-recover")?;
        // The client can restart between the initial process check and
        // admission. History replay can write both SQLite and the rollouts.
        if scope.has_thread_sync()? {
            closed()?;
        }
        scope.settle_thread_if_idle(Some(self.audit))?;
        let Some(bytes) = read(&scope.dir.join("pending.json"))? else {
            self.settle_library(&scope, None)?;
            return Ok((scope.active()?.slot, false));
        };
        let pending = Pending::parse(&bytes)?;
        if pending.kind == SwitchKind::DesktopDormant {
            closed()?;
            return self
                .recover_dormant(&scope, &bytes)
                .map(|slot| (slot, false));
        }
        if pending.kind == SwitchKind::CodexLive {
            closed()?;
            return self
                .finish_codex_live(&scope, pending, true)
                .map(|slot| (slot, false));
        }
        self.recover_switch_decision(&scope, &pending, closed, false)
    }

    // This entry point is for the running Codex portal. A general switch,
    // migration or unpublished transaction still requires normal recovery.
    pub fn codex_portal_status(&self, home: &Path) -> Result<ConnectionStatus> {
        let scope = Scope::new(self.shared, home, Client::Codex)?;
        if scope.has_pending()? {
            let tx = tx_engine::next_tx_id("portal-key-recovery");
            let _outer = self.shared.acquire_lock_waiting_for(
                &scope.home,
                self.flavor,
                &tx,
                "connection-read",
                |_| true,
            )?;
            scope.require_other_idle()?;
            if let Some(bytes) = read(&scope.dir.join("pending.json"))? {
                let pending = Pending::parse(&bytes)?;
                if pending.kind == SwitchKind::Standard {
                    // If the route was independently edited, leave the marker
                    // intact and let status report that recovery is required.
                    let _ = self.recover_switch_locked(&scope, &pending, &|| Ok(()), true);
                }
            }
        }
        self.status(home, Client::Codex)
    }

    fn recover_switch_locked(
        &self,
        scope: &Scope,
        pending: &Pending,
        closed: &dyn Fn() -> Result<()>,
        portal_only: bool,
    ) -> Result<Slot> {
        self.recover_switch_decision(scope, pending, closed, portal_only)
            .map(|(slot, _)| slot)
    }

    fn recover_switch_decision(
        &self,
        scope: &Scope,
        pending: &Pending,
        closed: &dyn Fn() -> Result<()>,
        portal_only: bool,
    ) -> Result<(Slot, bool)> {
        let lock = scope.wal_lock(self.flavor, pending)?;
        if portal_only {
            if scope.client != Client::Codex
                || pending.kind != SwitchKind::Standard
                || pending.previous.is_none()
                || pending.supersedes.is_some()
            {
                return Err(Error::Pending);
            }
            let journal = tx_engine::load_journal_under_lock(&lock, &pending.tx)?;
            if journal.state != tx_engine::TxState::Committed {
                return Err(Error::Pending);
            }
            let intent: Intent = scope.secret(self.vault, &pending.tx, "intent")?;
            let saved: Saved = scope.secret(self.vault, &pending.tx, "slot")?;
            if intent.target.provider.as_ref() != Some(&pending.tx)
                || scope.active()? != intent.target
                || !intent.codex_key_only(&saved)
                || intent.history_hash != tx_engine::sha256_hex(&encode(&HistoryPlan::default())?)
            {
                return Err(Error::Pending);
            }
        }
        let mut committed = false;
        if let Some(dir) = tx_engine::existing_journal_dir(lock.install_state_dir(), &pending.tx)? {
            if read(&dir.join("tx-journal.json"))?.is_some() {
                let journal = tx_engine::load_journal_under_lock(&lock, &pending.tx)?;
                let target = tx_engine::checked_path(&scope.dir.join("current.json"))?;
                if journal.app != "connections"
                    || journal.action != "switch"
                    || journal.files.len() != 1
                    || journal.files[0].role != ROLE
                    || tx_engine::checked_path(Path::new(&journal.files[0].target_path))? != target
                {
                    return Err(Error::Invalid);
                }
                let hook = Materialize {
                    scope,
                    tx: &pending.tx,
                    recovery: Some(RecoveryCursor {
                        pending,
                        directory: &dir,
                        file: &journal.files[0],
                    }),
                    vault: self.vault,
                    endpoints: self.endpoints,
                    closed,
                };
                tx_engine::recover_journal_under_lock_with_sync(
                    &lock,
                    &pending.tx,
                    self.audit,
                    Some(&hook),
                    &|path| {
                        if path == target
                            || path
                                == tx_engine::tx_scoped_sibling_path(&target, &pending.tx, "tmp")
                        {
                            Ok(())
                        } else {
                            Err("unexpected slot target".into())
                        }
                    },
                )?;
                let settled = tx_engine::load_journal_under_lock(&lock, &pending.tx)?;
                committed = settled.state == tx_engine::TxState::Committed;
                if settled.is_blocking() {
                    return Err(Error::Pending);
                }
            }
        }
        self.finish_switch(scope, &lock, pending, committed)?;
        if !committed && pending.supersedes.is_some() {
            return Err(Error::Pending);
        }
        Ok((scope.active()?.slot, committed))
    }
}
