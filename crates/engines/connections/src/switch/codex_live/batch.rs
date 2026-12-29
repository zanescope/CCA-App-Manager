//! The profile lock is held throughout. A durable plan precedes every SQLite
//! or JSONL edit, and the terminal marker precedes removal of its snapshots.
use super::*;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    version: u8,
    tx: String,
    slot: Slot,
    phase: Phase,
}

#[derive(Serialize, Deserialize)]
enum Phase {
    Preparing,
    Applying(String),
    RollingBack(String),
    Finished,
}

fn marker(scope: &Scope) -> Result<PathBuf> {
    Ok(tx_engine::checked_path(
        &scope.dir.join("history-sync.json"),
    )?)
}

impl Step {
    fn work(&self, scope: &Scope) -> Result<PathBuf> {
        tx_engine::validate_id(&self.tx)?;
        if self.version != 1
            || !self.tx.starts_with("history-sync-")
            || scope.client != Client::Codex
        {
            return Err(Error::Invalid);
        }
        Ok(tx_engine::checked_path(
            &scope.dir.join("sync-work").join(&self.tx),
        )?)
    }

    fn publish(&self, scope: &Scope) -> Result<()> {
        Ok(tx_engine::write_atomic_json(
            &marker(scope)?,
            self,
            &self.tx,
        )?)
    }

    fn clean(&self, scope: &Scope) -> Result<()> {
        let work = self.work(scope)?;
        tx_engine::remove_tree_no_links(&work)?;
        if scope.dir.join("sync-work").try_exists()? {
            tx_engine::sync_parent(&work)?;
        }
        unlink(&marker(scope)?)
    }

    fn finish(
        &self,
        scope: &Scope,
        plan: &HistoryPlan,
        audit: &dyn AuditSink,
    ) -> Result<CodexHistorySyncResult> {
        let result = CodexHistorySyncResult {
            slot: self.slot,
            migrated_databases: plan.database_change_count() as u32,
            migrated_rollouts: plan.rollout_change_count() as u32,
        };
        history::discard_stages(&scope.home, plan)?;
        if matches!(self.phase, Phase::Applying(_)) && !plan.is_empty() {
            record_sync(audit, scope, &self.tx, &result)?;
        }
        let finished = Self {
            version: self.version,
            tx: self.tx.clone(),
            slot: self.slot,
            phase: Phase::Finished,
        };
        finished.publish(scope)?;
        finished.clean(scope)?;
        Ok(result)
    }
}

pub(super) fn synchronize(
    scope: &Scope,
    tx: String,
    slot: Slot,
    audit: &dyn AuditSink,
) -> Result<CodexHistorySyncResult> {
    let mut step = Step {
        version: 1,
        tx,
        slot,
        phase: Phase::Preparing,
    };
    let work = step.work(scope)?;
    tx_engine::create_synced_directories(&scope.dir)?;
    if work.try_exists()? || marker(scope)?.try_exists()? {
        return Err(Error::Conflict);
    }
    step.publish(scope)?;
    let (from, to) = migration_direction(slot);
    let prepare = || -> Result<(HistoryPlan, String)> {
        tx_engine::create_synced_directories(&work)?;
        let (plan, _) = history::prepare(&scope.home, &work, from, to, None)?;
        let bytes = encode(&plan)?;
        tx_engine::write_synced_bytes(&work.join("plan.json"), &bytes)?;
        Ok((plan, tx_engine::sha256_hex(&bytes)))
    };
    let (plan, hash) = match prepare() {
        Ok(result) => result,
        Err(error) => {
            step.clean(scope)?;
            return Err(error);
        }
    };
    if plan.is_empty() {
        return step.finish(scope, &plan, audit);
    }
    step.phase = Phase::Applying(hash.clone());
    step.publish(scope)?;
    if let Err(error) = history::apply(&scope.home, &work, &plan) {
        // A normal failure retains the existing compensation policy. Never
        // discard the plan if compensating a partial write also fails.
        step.phase = Phase::RollingBack(hash);
        step.publish(scope)?;
        history::rollback(&scope.home, &work, &plan)?;
        step.finish(scope, &plan, audit)?;
        return Err(error.into());
    }
    step.finish(scope, &plan, audit)
}

pub(in crate::switch) fn recover_batch(scope: &Scope, audit: &dyn AuditSink) -> Result<()> {
    let path = marker(scope)?;
    if fs::metadata(&path)?.len() > 4096 {
        return Err(Error::Invalid);
    }
    let step: Step = decode(&read(&path)?.ok_or(Error::Conflict)?)?;
    let work = step.work(scope)?;
    let hash = match &step.phase {
        Phase::Preparing | Phase::Finished => return step.clean(scope),
        Phase::Applying(hash) | Phase::RollingBack(hash) => hash,
    };
    if scope.active()?.slot != step.slot
        || !route_matches_slot(&codex_live_route(&scope.read_profiles()?, true)?, step.slot)
    {
        return Err(Error::Conflict);
    }
    let bytes = read(&work.join("plan.json"))?.ok_or(Error::Conflict)?;
    if tx_engine::sha256_hex(&bytes) != *hash {
        return Err(Error::Conflict);
    }
    let plan: HistoryPlan = decode(&bytes)?;
    let (from, to) = migration_direction(step.slot);
    plan.check_batch_direction(from, to)?;
    if matches!(step.phase, Phase::Applying(_)) {
        history::apply(&scope.home, &work, &plan)?;
    } else {
        history::rollback(&scope.home, &work, &plan)?;
    }
    step.finish(scope, &plan, audit)?;
    Ok(())
}
