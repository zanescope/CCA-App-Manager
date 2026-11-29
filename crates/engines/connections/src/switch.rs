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

mod preview;
mod profile_text;
mod storage;
pub use preview::FieldChange;
pub use storage::require_no_pending_switch;
use storage::*;
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize, Default)]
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
}

#[derive(Default)]
pub struct EndpointPolicy {
    pub allow_custom_endpoints: bool,
    pub allowed_hosts: BTreeSet<String>,
}
impl EndpointPolicy {
    fn check(&self, profile: &ProviderProfile) -> Result<()> {
        let url = url::Url::parse(&profile.base_url).map_err(|_| Error::Endpoint)?;
        let host = url.host_str().ok_or(Error::Endpoint)?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || (!self.allow_custom_endpoints
                && !self
                    .allowed_hosts
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(host)))
        {
            return Err(Error::Endpoint);
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub enum FileChange {
    Create,
    Update,
    Remove,
}
#[derive(Debug, Serialize)]
pub struct SwitchPreview {
    pub from: Slot,
    pub to: Slot,
    pub files: Vec<(String, FileChange)>,
    pub fields: Vec<FieldChange>,
    pub provider_host: Option<String>,
    pub synchronize_history: bool,
    pub confirmation: String,
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Format {
    #[default]
    V1,
}
#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Active {
    format: Format,
    slot: Slot,
    provider: Option<String>,
}
#[derive(Serialize, Deserialize)]
struct Saved {
    profile: ProviderProfile,
    key: String,
    #[serde(with = "profile_text")]
    official: ProfileFiles,
    #[serde(with = "profile_text")]
    applied: ProfileFiles,
    origin_hash: String,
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
}
impl Drop for Saved {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.key.zeroize();
        profile_text::clear(&mut self.official);
        profile_text::clear(&mut self.applied);
    }
}
impl Drop for Intent {
    fn drop(&mut self) {
        profile_text::clear(&mut self.before);
        profile_text::clear(&mut self.after);
    }
}
#[derive(Serialize, Deserialize)]
struct Pending {
    format: Format,
    tx: String,
    previous: Option<String>,
}

struct Planned {
    preview: SwitchPreview,
    active: Active,
    current: ProfileFiles,
    desired: ProfileFiles,
    saved: Option<Saved>,
    origin: HistoryOrigin,
    migrate: Option<(String, String)>,
    history_fingerprint: String,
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
        scope.require_idle()?;
        Ok(self.plan(&scope, selection)?.preview)
    }

    fn plan(&self, scope: &Scope, selection: Selection<'_>) -> Result<Planned> {
        let active: Active = scope.active()?;
        let current = scope.read_profiles()?;
        let saved = if active.slot == Slot::Official && matches!(selection, Selection::Official(_))
        {
            profiles::validate_official(scope.client, &current)?;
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
        let migrate_history = scope.client == Client::Codex && active.slot != to;
        let origin = if active.slot == Slot::Provider && scope.client == Client::Codex {
            let previous = saved.as_ref().ok_or(Error::Invalid)?;
            scope.read_origin(
                self.vault,
                active.provider.as_deref().ok_or(Error::Invalid)?,
                &previous.origin_hash,
            )?
        } else {
            HistoryOrigin::default()
        };
        let official = if active.slot == Slot::Provider {
            let previous = saved.as_ref().ok_or(Error::Invalid)?;
            profiles::official_with_key(
                scope.client,
                &current,
                &previous.official,
                &previous.applied,
                &previous.key,
            )?
        } else {
            current.clone()
        };
        let mut next = None;
        let desired = if to == Slot::Provider {
            let (profile, key) = match selection {
                Selection::Provider(p, k) => (p, k),
                Selection::SavedProvider => {
                    let v = saved.as_ref().ok_or(Error::Invalid)?;
                    (&v.profile, v.key.as_str())
                }
                Selection::Official(_) => unreachable!(),
            };
            self.endpoints.check(profile)?;
            let files = profiles::provider_with_previous(
                scope.client,
                &official,
                profile,
                key,
                saved
                    .as_ref()
                    .map(|previous| (&previous.applied, previous.key.as_str())),
            )?;
            next = Some(Saved {
                profile: profile.clone(),
                key: key.into(),
                official: official.clone(),
                applied: files.clone(),
                origin_hash: String::new(),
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
        let provider_host = next
            .as_ref()
            .and_then(|slot| url::Url::parse(&slot.profile.base_url).ok())
            .and_then(|url| url.host_str().map(str::to_owned));
        let confirmation = digest(&(
            &scope.id,
            scope.client,
            &active,
            &current,
            to,
            &desired,
            &history_fingerprint,
        ))?;
        Ok(Planned {
            preview: SwitchPreview {
                from: active.slot,
                to,
                files,
                fields,
                provider_host,
                synchronize_history: migrate_history,
                confirmation,
            },
            active,
            current,
            desired,
            saved: next,
            origin,
            migrate,
            history_fingerprint,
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
    pub fn confirm_with_gate(
        &self,
        home: &Path,
        client: Client,
        selection: Selection<'_>,
        confirmation: &str,
        closed: &dyn Fn() -> Result<()>,
        commit: &dyn Fn() -> Result<()>,
    ) -> Result<Slot> {
        closed()?;
        let scope = Scope::new(self.shared, home, client)?;
        let tx = tx_engine::next_tx_id("connection");
        let _outer =
            self.shared
                .try_acquire_lock(&scope.home, self.flavor, &tx, "connection-switch")?;
        scope.require_idle()?;
        let mut planned = self.plan(&scope, selection)?;
        if planned.preview.confirmation != confirmation {
            return Err(Error::Conflict);
        }
        if planned.active.slot == planned.preview.to && planned.current == planned.desired {
            return Ok(planned.active.slot);
        }
        let lock = scope.wal_lock(self.flavor, &tx)?;
        let pending = Pending {
            format: Format::V1,
            tx: tx.clone(),
            previous: planned.active.provider.clone(),
        };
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
                format: Format::V1,
                slot: planned.preview.to,
                provider: planned.active.provider.clone(),
            };
            if let Some(mut saved) = planned.saved.take() {
                let origin_bytes = encode(&origin)?;
                saved.origin_hash = tx_engine::sha256_hex(&origin_bytes);
                tx_engine::write_synced_bytes(&scope.origin_path(&tx)?, &origin_bytes)?;
                scope.put(self.vault, &tx, "slot", &saved)?;
                result.provider = Some(tx.clone());
            }
            let intent = Intent {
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
                recovering: false,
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
            TxRequest::new(&tx, "connections", "switch", self.flavor, &writes)
                .expected_sources(&expected_sources)
                .before_commit(&mut gate)
                .post_commit(serde_json::json!([tx, intent_hash]), &hook)
                .note(&audit_note)
                .execute(&lock, self.audit)?;
            scope.clean(self.vault, &pending)?;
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
                scope.clean(self.vault, &pending)?;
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
        closed()?;
        let scope = Scope::new(self.shared, home, client)?;
        let id = tx_engine::next_tx_id("recover-connection");
        let _outer =
            self.shared
                .try_acquire_lock(&scope.home, self.flavor, &id, "connection-recover")?;
        scope.require_other_idle()?;
        let Some(bytes) = read(&scope.dir.join("pending.json"))? else {
            return Ok(scope.active()?.slot);
        };
        let pending: Pending = decode(&bytes)?;
        valid_revision(&pending.tx)?;
        let lock = scope.wal_lock(self.flavor, &id)?;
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
                    scope: &scope,
                    tx: &pending.tx,
                    recovering: true,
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
                if tx_engine::load_journal_under_lock(&lock, &pending.tx)?.is_blocking() {
                    return Err(Error::Pending);
                }
            }
        }
        scope.clean(self.vault, &pending)?;
        Ok(scope.active()?.slot)
    }
}
