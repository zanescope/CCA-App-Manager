//! A more restrictive build cannot replay a committed provider decision that the user
//! made in another distribution. A new confirmed official switch has its own WAL. Keep
//! both decisions until the official files and audit are durable; never apply the old key.
use super::*;
use tx_engine::{AuditRecord, PostCommitSync, TargetLockGuard, TxJournal, TxState};

impl Pending {
    pub(super) fn parse(bytes: &[u8]) -> Result<Self> {
        let pending: Self = decode(bytes)?;
        valid_revision(&pending.tx)?;
        if let Some(id) = &pending.previous {
            valid_revision(id)?;
        }
        if let Some(id) = &pending.previous_staged {
            valid_revision(id)?;
        }
        match (
            &pending.kind,
            &pending.supersedes,
            &pending.live,
            &pending.phase,
        ) {
            (SwitchKind::Standard, None, None, None)
            | (SwitchKind::DesktopDormant, None, None, Some(_))
            | (SwitchKind::CodexLive, None, Some(_), None) => (),
            (SwitchKind::OfficialReturn, Some(old), None, None)
                if old.tx != pending.tx && pending.previous.as_ref() == Some(&old.tx) =>
            {
                valid_revision(&old.tx)?;
                if let Some(id) = &old.previous {
                    valid_revision(id)?;
                }
            }
            _ => return Err(Error::Invalid),
        }
        Ok(pending)
    }
}

#[test]
fn switch_records_require_the_schema_and_the_correct_operation_fields() {
    let tx = "connection-fixture";
    let wire = serde_json::json!({"schemaVersion":1,"kind":"standard","tx":tx});
    let parse = |record: &serde_json::Value| Pending::parse(&serde_json::to_vec(record).unwrap());
    assert!(parse(&wire).is_ok());
    for (field, value) in [
        ("schemaVersion", serde_json::json!(99)),
        ("kind", serde_json::json!("unknown")),
        ("kind", serde_json::json!("codex-live")),
        ("kind", serde_json::json!("desktop-dormant")),
        ("kind", serde_json::json!("official-return")),
        ("unrecognized", serde_json::json!(true)),
    ] {
        let mut changed = wire.clone();
        changed[field] = value;
        assert!(parse(&changed).is_err());
    }
    let mut current = serde_json::to_value(Active::default()).unwrap();
    assert_eq!(current["schemaVersion"], 1);
    assert_eq!(current["kind"], "standard");
    current.as_object_mut().unwrap().remove("schemaVersion");
    assert!(serde_json::from_value::<Active>(current).is_err());
}
impl PriorSwitch {
    fn original(&self) -> Pending {
        Pending {
            schema: RecordSchema,
            kind: SwitchKind::Standard,
            tx: self.tx.clone(),
            previous: self.previous.clone(),
            previous_staged: None,
            supersedes: None,
            phase: None,
            live: None,
        }
    }
}

fn original_provider_journal(scope: &Scope, id: &str) -> Result<TxJournal> {
    let (root, state) = scope.wal_store(false)?.install_dir_for(&scope.dir)?;
    let dir = tx_engine::existing_journal_dir(&state, id)?.ok_or(Error::Pending)?;
    let journal: TxJournal = decode(&read(&dir.join("tx-journal.json"))?.ok_or(Error::Pending)?)?;
    let target = tx_engine::checked_path(&scope.dir.join("current.json"))?;
    if !journal.matches_identity(&root, id)
        || journal.app != "connections"
        || journal.action != "switch"
        || journal.files.len() != 1
        || journal.files[0].role != ROLE
        || tx_engine::checked_path(Path::new(&journal.files[0].target_path))? != target
    {
        return Err(Error::Invalid);
    }
    if journal.state != TxState::Committed {
        return Err(Error::Pending);
    }
    Ok(journal)
}

fn original_intent(
    scope: &Scope,
    vault: &dyn CredentialVault,
    journal: &TxJournal,
) -> Result<Option<Intent>> {
    let (id, hash): (String, String) =
        serde_json::from_value(journal.post_commit_payload.clone().ok_or(Error::Invalid)?)
            .map_err(|_| Error::Invalid)?;
    if id != journal.tx_id {
        return Err(Error::Invalid);
    }
    if let Some(bytes) = vault.get(&scope.key(&id, "intent")?)? {
        if tx_engine::sha256_hex(bytes.as_slice()) != hash {
            return Err(Error::Invalid);
        }
        let intent: Intent = decode(bytes.as_slice())?;
        if intent.target.slot != Slot::Provider || intent.target.provider.as_ref() != Some(&id) {
            return Err(Error::Invalid);
        }
        return Ok(Some(intent));
    }
    if journal.post_commit_synced {
        Ok(None)
    } else {
        Err(Error::Invalid)
    }
}

struct Replaced<'a> {
    original: &'a TxJournal,
    replacement: &'a str,
    audit: &'a dyn AuditSink,
}
impl PostCommitSync for Replaced<'_> {
    fn sync_post_commit(&self, _: &Path, payload: &serde_json::Value) -> tx_engine::Result<()> {
        if self.original.post_commit_payload.as_ref() != Some(payload) {
            return Err(tx_engine::TxError::ValidationFailed(
                "unexpected replaced intent".into(),
            ));
        }
        Ok(())
    }
}
impl AuditSink for Replaced<'_> {
    fn append_idempotent(&self, mut record: AuditRecord) -> std::result::Result<(), String> {
        record.action = "superseded-provider-switch".into();
        record.note = format!(
            "Superseded by confirmed official switch {}",
            self.replacement
        );
        self.audit.append_idempotent(record)
    }
}

// When both credentials are identical, gateway equality cannot tell which
// side of the atomic config write is live. Compare just the two recorded
// limits. A new user budget matching neither image must not be claimed by
// the one profile with an explicit window.
fn use_previous_codex_limits(
    live: &ProfileFiles,
    intent: &Intent,
    previous: &ProviderProfile,
    next: &ProviderProfile,
) -> Result<bool> {
    if previous.context_window == next.context_window {
        return Ok(false);
    }
    let check_before = previous.context_window.is_some();
    let managed = if check_before {
        &intent.before
    } else {
        &intent.after
    };
    let expected = profiles::codex_live_route(managed, true)?;
    let observed = profiles::codex_live_route(live, true)?;
    let matches = expected.model_context_window == observed.model_context_window
        && expected.model_auto_compact_token_limit == observed.model_auto_compact_token_limit;
    Ok(matches == check_before)
}

impl ConnectionEngine<'_> {
    pub(super) fn restore_interrupted_profile(
        &self,
        scope: &Scope,
        live: &ProfileFiles,
        saved: &Saved,
        prior_key: Option<&str>,
        interrupted: (&Pending, &Intent),
        applied_entry: Option<&[u8]>,
    ) -> Result<ProfileFiles> {
        let (pending, intent) = interrupted;
        if !intent.before.keys().eq(live.keys()) || !saved.matches_write(&intent.after) {
            return Err(Error::Invalid);
        }
        if scope.client == Client::ClaudeDesktop {
            return Ok(profiles::interrupted_desktop_official(
                live,
                &intent.before,
                &saved.official,
                &intent.after,
                prior_key,
                &saved.key,
                saved.last_provider_gateway.as_deref(),
                applied_entry,
            )?);
        }
        // Both clients have one provider configuration file. Its owned fields
        // must match a recorded side; each adapter independently preserves live
        // preferences and, for Codex, validates refreshed official OAuth.
        let restore = |applied, profile: &ProviderProfile| {
            profiles::restore(
                scope.client,
                live,
                &saved.official,
                applied,
                profiles::RestoreContext {
                    key: Some(&saved.key),
                    profile: Some(profile),
                    ..Default::default()
                },
            )
        };
        let previous_id = pending
            .previous
            .as_ref()
            .filter(|_| scope.client == Client::Codex);
        if let Some(id) = previous_id {
            let before = profiles::codex_live_route(&intent.before, false)?;
            let after = profiles::codex_live_route(&intent.after, false)?;
            if before.gateway.is_some() && before.gateway == after.gateway {
                let previous: Saved = scope.secret(self.vault, id, "slot")?;
                let use_before =
                    use_previous_codex_limits(live, intent, &previous.profile, &saved.profile)?;
                if use_before {
                    return Ok(restore(&intent.before, &previous.profile)?);
                }
                return Ok(restore(&intent.after, &saved.profile)?);
            }
        }
        if let Ok(files) = restore(&intent.after, &saved.profile) {
            return Ok(files);
        }
        // A provider-to-provider switch may still show the previous route.
        // Only that receipt can establish ownership of its context limits.
        if let Some(id) = previous_id {
            let previous: Saved = scope.secret(self.vault, id, "slot")?;
            return Ok(restore(&intent.before, &previous.profile)?);
        }
        Ok(restore(&intent.before, &saved.profile)?)
    }

    pub(super) fn interrupted_provider(&self, scope: &Scope) -> Result<(Pending, Option<Intent>)> {
        let pending =
            Pending::parse(&read(&scope.dir.join("pending.json"))?.ok_or(Error::Pending)?)?;
        let active = scope.active()?;
        if pending.kind != SwitchKind::Standard
            || active.slot != Slot::Provider
            || active.provider.as_ref() != Some(&pending.tx)
        {
            return Err(Error::Pending);
        }
        let original = original_provider_journal(scope, &pending.tx)?;
        // After effects synced, ordinary recovery can finish auditing with no endpoint write.
        if original.post_commit_synced {
            return Err(Error::Pending);
        }
        let cursor = read(&scope.dir.join("current.json"))?.ok_or(Error::Invalid)?;
        if original.files[0].expected_after_sha256 != Some(tx_engine::sha256_hex(&cursor)) {
            return Err(Error::Conflict);
        }
        let saved: Saved = scope.secret(self.vault, &pending.tx, "slot")?;
        if !matches!(self.endpoints.check(&saved.profile), Err(Error::Endpoint)) {
            return Err(Error::Pending);
        }
        let intent = original_intent(scope, self.vault, &original)?;
        Ok((pending, intent))
    }

    pub(super) fn finish_switch(
        &self,
        scope: &Scope,
        lock: &TargetLockGuard,
        request: &Pending,
        committed: bool,
    ) -> Result<()> {
        let marker = scope.dir.join("pending.json");
        if let Some(old) = &request.supersedes {
            let prior = old.original();
            if !committed {
                // The second WAL rolled back (or was never created). Keep the original
                // intent, backups and cursor for recovery or a fresh official preview.
                scope.clean_resources(self.vault, request)?;
                tx_engine::write_atomic_json(&marker, &prior, &request.tx)?;
                return Ok(());
            }
            let settled = tx_engine::load_journal_under_lock(lock, &request.tx)?;
            let active = scope.active()?;
            if settled.state != TxState::Committed
                || settled.is_blocking()
                || active.slot != Slot::Official
                || active.provider.as_ref() != Some(&old.tx)
            {
                return Err(Error::Conflict);
            }
            let original_lock = scope.wal_lock(self.flavor, &prior)?;
            let original = original_provider_journal(scope, &old.tx)?;
            let cursor = read(&scope.dir.join("current.json"))?.ok_or(Error::Invalid)?;
            if settled.files.len() != 1
                || settled.files[0].expected_before_sha256
                    != original.files[0].expected_after_sha256
                || settled.files[0].expected_after_sha256 != Some(tx_engine::sha256_hex(&cursor))
            {
                return Err(Error::Conflict);
            }
            let replacement = Replaced {
                original: &original,
                replacement: &request.tx,
                audit: self.audit,
            };
            tx_engine::recover_journal_under_lock_with_sync(
                &original_lock,
                &old.tx,
                &replacement,
                Some(&replacement),
                &|_| Err("settled decision only".into()),
            )?;
            if let Some(intent) = original_intent(scope, self.vault, &original)? {
                let work = scope.work(&old.tx)?;
                if let Some(bytes) = read(&work.join("plan.json"))? {
                    if tx_engine::sha256_hex(&bytes) != intent.history_hash {
                        return Err(Error::Invalid);
                    }
                    history::discard_stages(&scope.home, &decode(&bytes)?)?;
                }
            }
            scope.discard_tail_stages(self.vault, &old.tx)?;
            for name in profiles::paths(scope.client) {
                unlink(&tx_engine::tx_scoped_sibling_path(
                    &scope.home.join(name),
                    &old.tx,
                    "tmp",
                ))?;
            }
            // Only the superseding WAL proves why the active cursor differs
            // from the original target. Settle it while that proof is present.
            self.settle_library(scope, Some(&old.tx))?;
            scope.clean_resources(self.vault, &prior)?;
        }
        scope.clean_resources(self.vault, request)?;
        unlink(&marker)?;
        // Client effects are settled. A vault error from here only leaves a
        // library marker, recoverable by status/list without closing the app.
        self.settle_library(scope, None)
    }
}
