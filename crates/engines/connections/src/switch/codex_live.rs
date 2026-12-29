//! An open Codex owns its config writer. Persist the same protected slot and
//! recovery marker before dispatch, then commit the active slot only after the
//! App Server's managed fields are observed on disk.
use super::*;
use crate::profiles::{codex_live_route, CodexRoute, CODEX_PROVIDER_ID};
use serde_json::{to_value, Value};
use tx_engine::AuditRecord;

const ACTION: &str = "codex-live-switch";
const SYNC_HISTORY_ACTION: &str = "codex-history-sync";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexHistorySummary {
    pub active_slot: Slot,
    pub matching_threads: u32,
    pub mismatched_threads: u32,
    pub total_threads: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexHistorySyncResult {
    pub slot: Slot,
    pub migrated_databases: u32,
    pub migrated_rollouts: u32,
}

struct SyncWorkGuard(PathBuf);
impl Drop for SyncWorkGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) enum Phase {
    Preparing,
    Ready { intent_hash: String },
    Settled { active: Active },
}

#[derive(Serialize, Deserialize)]
struct LiveIntent {
    previous: Active,
    target: Active,
    before: CodexRoute,
    after: CodexRoute,
}

/// Trusted host only. A provider edit contains the key intended for App Server.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexLiveCommit {
    pub transaction: String,
    pub edits: Vec<CodexLiveEdit>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexLiveEdit {
    key_path: &'static str,
    value: Value,
    merge_strategy: &'static str,
}

impl Drop for CodexLiveEdit {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        if let Some(Value::String(token)) = self.value.get_mut("experimental_bearer_token") {
            token.zeroize();
        }
    }
}

fn edits(before: &CodexRoute, after: &CodexRoute) -> Result<Vec<CodexLiveEdit>> {
    let mut edits = Vec::new();
    let mut replace = |key_path, value| {
        edits.push(CodexLiveEdit {
            key_path,
            value,
            merge_strategy: "replace",
        })
    };
    if before.model_provider != after.model_provider {
        replace(
            "model_provider",
            to_value(&after.model_provider).map_err(|_| Error::Invalid)?,
        );
    }
    if before.model != after.model {
        replace("model", to_value(&after.model).map_err(|_| Error::Invalid)?);
    }
    if before.model_context_window != after.model_context_window {
        replace(
            "model_context_window",
            to_value(&after.model_context_window).map_err(|_| Error::Invalid)?,
        );
    }
    if before.model_auto_compact_token_limit != after.model_auto_compact_token_limit {
        replace(
            "model_auto_compact_token_limit",
            to_value(&after.model_auto_compact_token_limit).map_err(|_| Error::Invalid)?,
        );
    }
    if before.gateway != after.gateway {
        replace(
            "model_providers.cca_managed",
            to_value(&after.gateway).map_err(|_| Error::Invalid)?,
        );
    }
    Ok(edits)
}

fn route_matches_slot(route: &CodexRoute, slot: Slot) -> bool {
    match slot {
        Slot::Official => {
            route
                .model_provider
                .as_deref()
                .is_none_or(|id| id == "openai")
                && route.gateway.is_none()
        }
        Slot::Provider => {
            route.model_provider.as_deref() == Some(CODEX_PROVIDER_ID) && route.gateway.is_some()
        }
    }
}

impl ConnectionEngine<'_> {
    fn plan_codex_live(
        &self,
        scope: &Scope,
        to: Slot,
    ) -> Result<(Planned, CodexRoute, CodexRoute)> {
        if scope.has_pending()? {
            return Err(Error::Pending);
        }
        let selection = match to {
            Slot::Official => Selection::Official(OfficialProfile),
            Slot::Provider => Selection::SavedProvider,
        };
        let plan = self.plan(scope, selection, true)?;
        let before = codex_live_route(&plan.current, true)?;
        let after = codex_live_route(&plan.desired, true)?;
        if plan.active.slot == to
            || plan.current.get("auth.json") != plan.desired.get("auth.json")
            || !route_matches_slot(&before, plan.active.slot)
            || !route_matches_slot(&after, to)
        {
            return Err(Error::Conflict);
        }
        Ok((plan, before, after))
    }

    pub fn preview_codex_live(&self, home: &Path, to: Slot) -> Result<SwitchPreview> {
        let scope = Scope::new(self.shared, home, Client::Codex)?;
        Ok(self.plan_codex_live(&scope, to)?.0.preview)
    }

    pub fn prepare_codex_live(
        &self,
        home: &Path,
        to: Slot,
        confirmation: &str,
    ) -> Result<CodexLiveCommit> {
        let scope = Scope::new(self.shared, home, Client::Codex)?;
        let tx = tx_engine::next_tx_id("connection");
        let _outer = self
            .shared
            .try_acquire_lock(&scope.home, self.flavor, &tx, ACTION)?;
        self.require_settled_library(&scope)?;
        let (mut plan, before, after) = self.plan_codex_live(&scope, to)?;
        if plan.preview.confirmation != confirmation {
            return Err(Error::Conflict);
        }
        let edits = edits(&before, &after)?;
        let marker = scope.dir.join("pending.json");
        let mut pending = Pending {
            tx: tx.clone(),
            format: Format::CodexLiveV4,
            previous: plan.active.provider.clone(),
            previous_staged: plan.active.staged_provider.clone(),
            supersedes: None,
            live: Some(Phase::Preparing),
        };
        tx_engine::write_atomic_json(&marker, &pending, &tx)?;
        let mut target = Active {
            format: Format::CodexLiveV4,
            slot: to,
            provider: pending.previous.clone().filter(|_| !plan.retire_provider),
            staged_provider: if to == Slot::Provider {
                None
            } else {
                plan.active.staged_provider.clone()
            },
        };
        if let Some(saved) = plan.saved.take() {
            scope.put(self.vault, &tx, "slot", &saved)?;
            target.provider = Some(tx.clone());
        }
        let intent_hash = scope.put(
            self.vault,
            &tx,
            "intent",
            &LiveIntent {
                previous: plan.active,
                target,
                before,
                after,
            },
        )?;
        pending.live = Some(Phase::Ready { intent_hash });
        tx_engine::write_atomic_json(&marker, &pending, &tx)?;
        Ok(CodexLiveCommit {
            transaction: tx,
            edits,
        })
    }

    /// Safe while Codex is open, even if a rejected or expired RPC is still in
    /// flight. Only a closed host can discard a dispatched, unapplied intent.
    pub fn recover_codex_live(&self, home: &Path, transaction: Option<&str>) -> Result<Slot> {
        let scope = Scope::new(self.shared, home, Client::Codex)?;
        let id = tx_engine::next_tx_id("recover-connection");
        let _outer = self
            .shared
            .try_acquire_lock(&scope.home, self.flavor, &id, ACTION)?;
        scope.settle_thread_if_idle()?;
        let Some(bytes) = read(&scope.dir.join("pending.json"))? else {
            return Ok(scope.active()?.slot);
        };
        let pending = Pending::parse(&bytes)?;
        if pending.format == Format::V1 && transaction.is_none() {
            return self.recover_switch_locked(&scope, &pending, &|| Ok(()), true);
        }
        if pending.format != Format::CodexLiveV4 || transaction.is_some_and(|id| id != pending.tx) {
            return Err(Error::Pending);
        }
        self.finish_codex_live(&scope, pending, false)
    }

    pub(super) fn finish_codex_live(
        &self,
        scope: &Scope,
        mut pending: Pending,
        closed: bool,
    ) -> Result<Slot> {
        if scope.client != Client::Codex {
            return Err(Error::Invalid);
        }
        let marker = scope.dir.join("pending.json");
        let active = scope.active()?;
        match pending.live.as_ref().ok_or(Error::Invalid)? {
            Phase::Preparing if active.provider != pending.previous => return Err(Error::Conflict),
            Phase::Preparing => {}
            Phase::Settled { active: settled } if &active == settled => {}
            Phase::Settled { .. } => return Err(Error::Conflict),
            Phase::Ready { intent_hash } => {
                let payload = self
                    .vault
                    .get(&scope.key(&pending.tx, "intent")?)?
                    .ok_or(Error::Invalid)?;
                if &tx_engine::sha256_hex(payload.as_slice()) != intent_hash {
                    return Err(Error::Invalid);
                }
                let mut intent: LiveIntent = decode(payload.as_slice())?;
                if intent.previous.provider != pending.previous
                    || intent.target.format != Format::CodexLiveV4
                    || intent.target.slot == intent.previous.slot
                    || intent.target.provider.as_deref()
                        != match intent.target.slot {
                            Slot::Official
                                if intent.target.provider.is_none()
                                    && self.detached_provider(scope, &intent.previous)? =>
                            {
                                None
                            }
                            Slot::Official => pending.previous.as_deref(),
                            Slot::Provider => Some(pending.tx.as_str()),
                        }
                {
                    return Err(Error::Invalid);
                }
                if active != intent.previous && active != intent.target {
                    return Err(Error::Conflict);
                }
                let previous_slot = intent.previous.slot;
                let settled = if active == intent.target {
                    // Publication was durable before the receipt or cleanup was interrupted.
                    intent.target
                } else {
                    let limits = intent.before.records_limits() || intent.after.records_limits();
                    if limits {
                        intent.before.bind_missing_limits();
                        intent.after.bind_missing_limits();
                    }
                    let observed = codex_live_route(&scope.read_profiles()?, limits)?;
                    if observed == intent.after {
                        tx_engine::write_atomic_json(
                            &scope.dir.join("current.json"),
                            &intent.target,
                            &pending.tx,
                        )?;
                        intent.target
                    } else if observed != intent.before {
                        return Err(Error::Conflict);
                    } else if closed {
                        intent.previous
                    } else {
                        return Err(Error::Pending);
                    }
                };
                if settled.slot != previous_slot {
                    self.audit
                        .append_idempotent(AuditRecord {
                            timestamp: chrono::Utc::now().to_rfc3339(),
                            app: "connections".into(),
                            action: ACTION.into(),
                            tx_id: Some(pending.tx.clone()),
                            root_id: Some(scope.id.clone()),
                            target_path: scope
                                .home
                                .join("config.toml")
                                .to_string_lossy()
                                .into_owned(),
                            before_sha256: None,
                            after_sha256: None,
                            backup_path: None,
                            files: Vec::new(),
                            note: format!(
                                "Codex Desktop: {:?} → {:?}",
                                previous_slot, settled.slot
                            ),
                        })
                        .map_err(|_| std::io::Error::other("cannot persist switch audit"))?;
                }
                pending.live = Some(Phase::Settled { active: settled });
                tx_engine::write_atomic_json(&marker, &pending, &pending.tx)?;
            }
        }
        scope.clean_resources(self.vault, &pending)?;
        unlink(&marker)?;
        Ok(scope.active()?.slot)
    }

    /// Read-only count of local Codex sessions matching vs mismatched against the active slot.
    pub fn codex_history_summary(&self, home: &Path) -> Result<CodexHistorySummary> {
        let scope = Scope::new(self.shared, home, Client::Codex)?;
        let active = scope.active()?;
        let (active_provider, other_provider) = match active.slot {
            Slot::Official => ("openai", CODEX_PROVIDER_ID),
            Slot::Provider => (CODEX_PROVIDER_ID, "openai"),
        };
        let summary = history::summarize(&scope.home, active_provider, other_provider)?;
        Ok(CodexHistorySummary {
            active_slot: active.slot,
            matching_threads: summary.matching_threads,
            mismatched_threads: summary.mismatched_threads,
            total_threads: summary.total_threads,
        })
    }

    /// Migrate all local Codex sessions on the opposite managed provider (`openai` <-> `cca_managed`)
    /// so every existing conversation follows the currently active route.
    /// Caller must ensure `codex.exe` App Server is stopped before invoking.
    pub fn sync_codex_history(&self, home: &Path) -> Result<CodexHistorySyncResult> {
        self.sync_history_scope(home, None)
    }

    /// The host must first confirm that this local thread is unloaded. Keep its
    /// expected destination bound to the user's click even if the route changes.
    pub fn sync_codex_thread(
        &self,
        home: &Path,
        thread_id: &str,
        to: Slot,
    ) -> Result<CodexHistorySyncResult> {
        self.sync_history_scope(home, Some((thread_id, to)))
    }

    fn sync_history_scope(
        &self,
        home: &Path,
        thread: Option<(&str, Slot)>,
    ) -> Result<CodexHistorySyncResult> {
        let scope = Scope::new(self.shared, home, Client::Codex)?;
        let tx = tx_engine::next_tx_id("history-sync");
        let _outer =
            self.shared
                .try_acquire_lock(&scope.home, self.flavor, &tx, SYNC_HISTORY_ACTION)?;
        scope.require_other_idle()?;
        if scope.has_pending()? {
            return Err(Error::Pending);
        }
        let active = scope.active()?;
        let observed = codex_live_route(&scope.read_profiles()?, true)?;
        if !route_matches_slot(&observed, active.slot)
            || thread.is_some_and(|(_, to)| to != active.slot)
        {
            return Err(Error::Conflict);
        }
        let (from, to) = match active.slot {
            Slot::Official => (CODEX_PROVIDER_ID, "openai"),
            Slot::Provider => ("openai", CODEX_PROVIDER_ID),
        };
        let work_dir = scope.dir.join("sync-work").join(&tx);
        fs::create_dir_all(&work_dir)?;
        let _guard = SyncWorkGuard(work_dir.clone());
        let (migrated_databases, migrated_rollouts) = if let Some((id, _)) = thread {
            match history::sync_thread(&scope.home, &work_dir, id, from, to) {
                Err(history::HistoryError::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                    ) || cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)) =>
                {
                    return Err(Error::Busy);
                }
                result => result?,
            }
            (1, 1)
        } else {
            let (plan, _) = history::prepare(&scope.home, &work_dir, from, to, None)?;
            if plan.is_empty() {
                return Ok(CodexHistorySyncResult {
                    slot: active.slot,
                    migrated_databases: 0,
                    migrated_rollouts: 0,
                });
            }
            if let Err(err) = history::apply(&scope.home, &work_dir, &plan) {
                let _ = history::rollback(&scope.home, &work_dir, &plan);
                let _ = history::discard_stages(&scope.home, &plan);
                return Err(err.into());
            }
            (
                plan.database_change_count() as u32,
                plan.rollout_change_count() as u32,
            )
        };
        let _ = self.audit.append_idempotent(AuditRecord {
            timestamp: chrono::Utc::now().to_rfc3339(),
            app: "connections".into(),
            action: SYNC_HISTORY_ACTION.into(),
            tx_id: Some(tx),
            root_id: Some(scope.id.clone()),
            target_path: history::active_databases(&scope.home)
                .ok()
                .and_then(|paths| paths.into_iter().next())
                .map_or_else(|| scope.home.clone(), |name| scope.home.join(name))
                .to_string_lossy()
                .into_owned(),
            before_sha256: None,
            after_sha256: None,
            backup_path: None,
            files: Vec::new(),
            note: format!(
                "Codex history sync -> {:?} (db: {}, rollouts: {})",
                active.slot, migrated_databases, migrated_rollouts
            ),
        });
        Ok(CodexHistorySyncResult {
            slot: active.slot,
            migrated_databases,
            migrated_rollouts,
        })
    }
}
