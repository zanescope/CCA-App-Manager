//! Reversible, field-level migration of Codex's local history. The caller owns the
//! client-exit check and the cross-process CODEX_HOME lock through commit/recovery.
mod database;
mod rollout;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum HistoryError {
    #[error("会话历史读写失败")]
    Io(#[from] io::Error),
    #[error("会话历史数据库操作失败")]
    Database(#[from] rusqlite::Error),
    #[error("无法识别会话历史格式，已保留现场")]
    Format,
    #[error("会话历史在预览后发生变化，请关闭客户端并重新预览")]
    Conflict,
    #[error("历史路径不属于允许的本机目录")]
    UnsafePath,
}

type Result<T> = std::result::Result<T, HistoryError>;

/// First-line provider token in its original JSON spelling (including null or absence).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct JsonProvider(Option<String>);

impl JsonProvider {
    fn value(&self) -> Result<Option<String>> {
        self.0
            .as_deref()
            .map(serde_json::from_str::<Option<String>>)
            .transpose()
            .map(Option::flatten)
            .map_err(|_| HistoryError::Format)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Origin<T> {
    // Existing destination-side entries belong to their own history and stay there.
    protected: BTreeSet<String>,
    originals: BTreeMap<String, T>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryOrigin {
    databases: BTreeMap<String, Origin<Option<String>>>,
    rollouts: Origin<JsonProvider>,
}

// A plan contains only IDs, relative names and provider tokens. No conversation body or
// other first-line metadata is persisted in either the plan or the long-lived slot state.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Change<T> {
    id: String,
    before: T,
    after: T,
}

impl<T> Change<T> {
    fn endpoints(&self, forward: bool) -> (&T, &T) {
        if forward {
            (&self.before, &self.after)
        } else {
            (&self.after, &self.before)
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySummary {
    pub matching_threads: u32,
    pub mismatched_threads: u32,
    pub total_threads: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HistoryPlan {
    databases: BTreeMap<String, Vec<Change<Option<String>>>>,
    rollouts: BTreeMap<PathBuf, Change<JsonProvider>>,
    fingerprint: String,
    transaction_tag: String,
    backup_hashes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active_databases: Option<Vec<String>>,
}

impl HistoryPlan {
    pub(crate) fn check_batch_direction(&self, from: &str, to: &str) -> Result<()> {
        if self.active_databases.is_none()
            || !self.transaction_tag.starts_with("history-")
            || self.databases.values().flatten().any(|change| {
                change.before.as_deref().unwrap_or("openai") != from
                    || change.after.as_deref() != Some(to)
            })
        {
            return Err(HistoryError::Conflict);
        }
        for change in self.rollouts.values() {
            if change.before.value()?.as_deref().unwrap_or("openai") != from
                || change.after.value()?.as_deref() != Some(to)
            {
                return Err(HistoryError::Conflict);
            }
        }
        Ok(())
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn is_empty(&self) -> bool {
        self.databases.is_empty() && self.rollouts.is_empty()
    }

    pub fn database_change_count(&self) -> usize {
        self.databases.values().map(Vec::len).sum()
    }

    pub fn rollout_change_count(&self) -> usize {
        self.rollouts.len()
    }
}

/// Highest schema generation across root and nested SQLite layouts.
/// Used by the protected-data summary even when no rollouts exist.
pub fn active_databases(home: &Path) -> Result<Vec<String>> {
    database::active(home)
}

impl HistoryOrigin {
    fn previous_database(&self, name: &str) -> Option<&Origin<Option<String>>> {
        let (generation, nested) = database::generation(name)?;
        self.databases
            .iter()
            .filter_map(|(key, origin)| {
                let (prior, layout) = database::generation(key)?;
                (prior <= generation && layout == nested).then_some((prior, origin))
            })
            .max_by_key(|(version, _)| *version)
            .map(|(_, origin)| origin)
    }
}

/// Read-only count of local Codex threads matching vs mismatched against `active` provider.
pub fn summarize(home: &Path, active: &str, other: &str) -> Result<HistorySummary> {
    if active.is_empty() || other.is_empty() || active == other {
        return Err(HistoryError::Format);
    }
    let mut matching = BTreeSet::new();
    let mut mismatched = BTreeSet::new();
    for name in active_databases(home)?.iter().map(String::as_str) {
        let path = scoped_path(home, Path::new(name))?;
        if !path.try_exists()? {
            continue;
        }
        let (db_match, db_mismatch) = database::summarize(&path, active, other)?;
        matching.extend(db_match);
        mismatched.extend(db_mismatch);
    }
    for relative in rollout::files(home)? {
        let path = scoped_path(home, &relative)?;
        let Some(header) = rollout::read_header(&path)? else {
            continue;
        };
        let provider = header.provider.value()?;
        let effective = provider.as_deref().unwrap_or("openai");
        if effective == active {
            matching.insert(header.id);
        } else if effective == other {
            mismatched.insert(header.id);
        }
    }
    // If a thread appears mismatched in either SQLite or rollout, treat it as mismatched
    // so sync is offered until both stores agree.
    for id in &mismatched {
        matching.remove(id);
    }
    let matching_threads = matching.len() as u32;
    let mismatched_threads = mismatched.len() as u32;
    Ok(HistorySummary {
        matching_threads,
        mismatched_threads,
        total_threads: matching_threads.saturating_add(mismatched_threads),
    })
}

/// Inspect both supported database layouts and both rollout trees without creating a file.
pub fn preview(
    home: &Path,
    from: &str,
    to: &str,
    previous: Option<&HistoryOrigin>,
) -> Result<String> {
    Ok(
        collect(home, None, from, to, previous, HistoryOrigin::default())?
            .0
            .fingerprint,
    )
}

/// Prepare checked metadata deltas and, only for changed databases, a SQLite Backup API
/// snapshot in the caller's private transaction directory before any live write.
pub fn prepare(
    home: &Path,
    work: &Path,
    from: &str,
    to: &str,
    previous: Option<&HistoryOrigin>,
) -> Result<(HistoryPlan, HistoryOrigin)> {
    collect(
        home,
        Some(work),
        from,
        to,
        previous,
        HistoryOrigin::default(),
    )
}

// The sidebar calls this operation synchronously in the Electron main process.
// Bound discovery and backup together. Once publishing, always finish or roll back.
const THREAD_PREPARE_BUDGET: Duration = Duration::from_secs(2);

fn check_deadline(deadline: Option<Instant>) -> Result<()> {
    if deadline.is_some_and(|end| Instant::now() >= end) {
        return Err(io::Error::from(io::ErrorKind::TimedOut).into());
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ThreadStep {
    version: u8,
    phase: ThreadPhase,
    database: String,
    relative: PathBuf,
    tag: String,
    change: Change<JsonProvider>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ThreadPhase {
    Prepared,
    Header,
}

pub(crate) fn settle_thread(home: &Path, state: &Path) -> Result<()> {
    let marker = scoped_path(state, Path::new("thread-sync.json"))?;
    if !marker.try_exists()? {
        return Ok(());
    }
    if fs::metadata(&marker)?.len() > 65536 {
        return Err(HistoryError::Format);
    }
    let step: ThreadStep =
        serde_json::from_slice(&fs::read(&marker)?).map_err(|_| HistoryError::Format)?;
    let before = step
        .change
        .before
        .value()?
        .unwrap_or_else(|| "openai".into());
    let after = step.change.after.value()?.ok_or(HistoryError::Format)?;
    if step.version != 1
        || tx_engine::validate_id(&step.tag).is_err()
        || !matches!(
            (before.as_str(), after.as_str()),
            ("openai", "cca_managed") | ("cca_managed", "openai")
        )
    {
        return Err(HistoryError::Format);
    }
    let path = checked_rollout_path(home, &step.relative)?;
    // SQLite is the commit decision. Edit only the first-line provider
    // token in the newest file so appended turns survive either outcome.
    database::recover_thread_provider(home, &step.database, &step.change.id, &path, |provider| {
        if provider != before && provider != after {
            return Err(HistoryError::Conflict);
        }
        rollout::apply(&path, &step.change, provider == after, &step.tag)
    })?;
    fs::remove_file(&marker)?;
    tx_engine::sync_parent(&marker)?;
    Ok(())
}

/// Migrate exactly one unloaded local thread. Do not reuse the all-history plan:
/// it permits sibling rollouts and follows moved files during recovery.
pub(crate) fn sync_thread(home: &Path, work: &Path, id: &str, from: &str, to: &str) -> Result<()> {
    if id.len() != 36
        || !id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
    {
        return Err(HistoryError::Conflict);
    }
    let deadline = Instant::now() + THREAD_PREPARE_BUDGET;
    let path = rollout::unique_thread_path(home, id, deadline)?;
    let header = rollout::read_header(&path)?.ok_or(HistoryError::Conflict)?;
    if header.id != id || header.provider.value()?.as_deref().unwrap_or("openai") != from {
        return Err(HistoryError::Conflict);
    }
    let change = Change {
        id: header.id,
        before: header.provider,
        after: JsonProvider(Some(
            serde_json::to_string(to).map_err(|_| HistoryError::Format)?,
        )),
    };
    let tag = tx_engine::next_tx_id("history");
    let state = work
        .parent()
        .and_then(Path::parent)
        .ok_or(HistoryError::UnsafePath)?;
    let marker = scoped_path(state, Path::new("thread-sync.json"))?;
    if marker.try_exists()? {
        return Err(HistoryError::Conflict);
    }
    let mut recorded = false;
    let result = database::update_thread(home, work, id, &path, (from, to), deadline, |database| {
        let mut step = ThreadStep {
            version: 1,
            phase: ThreadPhase::Prepared,
            database: database.into(),
            relative: path
                .strip_prefix(home)
                .map_err(|_| HistoryError::UnsafePath)?
                .to_owned(),
            tag: tag.clone(),
            change: change.clone(),
        };
        tx_engine::write_atomic_json(&marker, &step, &tag)?;
        recorded = true;
        rollout::apply(&path, &change, true, &tag)?;
        step.phase = ThreadPhase::Header;
        tx_engine::write_atomic_json(&marker, &step, &tag)?;
        Ok(())
    });
    if recorded {
        if result.is_err() {
            settle_thread(home, state)?;
        } else {
            fs::remove_file(&marker)?;
            tx_engine::sync_parent(&marker)?;
        }
    }
    result
}

/// Prepare a separately sealed, replayable delta for sessions created while a committed
/// switch awaited materialization. Keep existing ownership and record newly discovered
/// destination-side entries even when there is no database or rollout to edit.
pub fn prepare_tail(
    home: &Path,
    work: &Path,
    to_provider: bool,
    origin: &HistoryOrigin,
) -> Result<Option<(HistoryPlan, HistoryOrigin)>> {
    let managed = crate::profiles::CODEX_PROVIDER_ID;
    let (from, to, previous) = if to_provider {
        ("openai", managed, None)
    } else {
        (managed, "openai", Some(origin))
    };
    let (plan, next) = collect(home, Some(work), from, to, previous, origin.clone())?;
    Ok(
        (!plan.databases.is_empty() || !plan.rollouts.is_empty() || to_provider && &next != origin)
            .then_some((plan, next)),
    )
}

fn collect(
    home: &Path,
    work: Option<&Path>,
    from: &str,
    to: &str,
    previous: Option<&HistoryOrigin>,
    mut origin: HistoryOrigin,
) -> Result<(HistoryPlan, HistoryOrigin)> {
    if from.is_empty() || to.is_empty() || from == to {
        return Err(HistoryError::Format);
    }
    // Reject linked session trees before making any private database snapshots.
    let rollout_paths = rollout::files(home)?;
    let active = active_databases(home)?;
    let mut plan = HistoryPlan {
        active_databases: Some(active.clone()),
        ..Default::default()
    };
    for name in active.iter().map(String::as_str) {
        let path = scoped_path(home, Path::new(name))?;
        if !path.try_exists()? {
            continue;
        }
        let inherited = origin.previous_database(name).cloned().unwrap_or_default();
        let rows = origin
            .databases
            .entry(name.to_string())
            .or_insert(inherited);
        let (changes, backup) = database::plan(
            &path,
            work,
            name,
            &mut database::Migration {
                from,
                to,
                previous: previous.map(|p| p.previous_database(name)),
                origin: rows,
            },
        )?;
        if !changes.is_empty() {
            plan.databases.insert(name.to_string(), changes);
        }
        if let Some(hash) = backup {
            plan.backup_hashes.insert(name.to_string(), hash);
        }
    }
    let mut parsed_rollouts = Vec::new();
    let mut id_counts: BTreeMap<String, usize> = BTreeMap::new();
    for relative in rollout_paths {
        let path = scoped_path(home, &relative)?;
        let Some(header) = rollout::read_header(&path)? else {
            continue;
        };
        *id_counts.entry(header.id.clone()).or_insert(0) += 1;
        parsed_rollouts.push((relative, header));
    }
    let mut seen_keys = BTreeSet::new();
    for (relative, header) in parsed_rollouts {
        let provider = header.provider.value()?;
        let id = header.id;
        // Codex 26.x can emit sibling/forked rollout files sharing one `session_meta.payload.id`
        // (e.g. `<id>.jsonl` and `<id>_<fork_id>.jsonl`). Keep the bare `id` key when unique so
        // archive/rename tracking is preserved, and disambiguate shared-id siblings by filename.
        let origin_key = if id_counts.get(&id).copied().unwrap_or(0) > 1 {
            let file_key = relative
                .file_name()
                .and_then(|n| n.to_str())
                .map(|name| format!("{id}#{name}"))
                .unwrap_or_else(|| format!("{id}#{}", relative.display()));
            if seen_keys.contains(&file_key) {
                format!("{id}#{}", relative.display())
            } else {
                file_key
            }
        } else {
            id.clone()
        };
        if !seen_keys.insert(origin_key.clone()) {
            return Err(HistoryError::Format);
        }
        if let Some(prior) = previous {
            let is_protected = prior.rollouts.protected.contains(&origin_key)
                || prior.rollouts.protected.contains(&id);
            if is_protected || provider.as_deref() != Some(from) {
                continue;
            }
        } else if provider.as_deref() == Some(to) {
            if !origin.rollouts.originals.contains_key(&origin_key) {
                origin.rollouts.protected.insert(origin_key);
            }
            continue;
        } else if origin.rollouts.protected.contains(&origin_key)
            || provider.as_deref().unwrap_or("openai") != from
        {
            continue;
        } else {
            origin
                .rollouts
                .originals
                .entry(origin_key.clone())
                .or_insert_with(|| header.provider.clone());
        }
        let after = previous
            .and_then(|p| {
                p.rollouts
                    .originals
                    .get(&origin_key)
                    .or_else(|| p.rollouts.originals.get(&id))
            })
            .cloned()
            .unwrap_or(JsonProvider(Some(
                serde_json::to_string(to).map_err(|_| HistoryError::Format)?,
            )));
        plan.rollouts.insert(
            relative,
            Change {
                id,
                before: header.provider,
                after,
            },
        );
    }
    plan.fingerprint = tx_engine::sha256_hex(
        &serde_json::to_vec(&(from, to, &plan.databases, &plan.rollouts, &origin))
            .map_err(|_| HistoryError::Format)?,
    );
    if work.is_some() {
        plan.transaction_tag = tx_engine::next_tx_id("history");
    }
    Ok((plan, origin))
}

/// Replay after interruption. Each row / first line accepts only its before or after
/// state; newly created sessions and appended conversation events are left intact.
pub fn apply(home: &Path, work: &Path, plan: &HistoryPlan) -> Result<()> {
    execute(home, work, plan, true)
}

pub fn rollback(home: &Path, work: &Path, plan: &HistoryPlan) -> Result<()> {
    execute(home, work, plan, false)
}

/// Remove transaction-owned siblings of a superseded rollout write, including its
/// original location when the client moved the source into the archive.
pub(crate) fn discard_stages(home: &Path, plan: &HistoryPlan) -> Result<()> {
    if plan.rollouts.is_empty() {
        return Ok(());
    }
    tx_engine::validate_id(&plan.transaction_tag).map_err(|_| HistoryError::Format)?;
    let mut locations = None;
    for (relative, change) in &plan.rollouts {
        let path = checked_rollout_path(home, relative)?;
        rollout::clear_stage(&tx_engine::tx_scoped_sibling_path(
            &path,
            &plan.transaction_tag,
            "tmp",
        ))?;
        if !path.try_exists()? {
            if locations.is_none() {
                locations = Some(rollout::locations(home)?);
            }
            if let Some(moved) =
                resolve_relocated(locations.as_ref().unwrap(), relative, &change.id)?
            {
                rollout::clear_stage(&tx_engine::tx_scoped_sibling_path(
                    &scoped_path(home, moved)?,
                    &plan.transaction_tag,
                    "tmp",
                ))?;
            }
        }
    }
    Ok(())
}

fn checked_rollout_path(home: &Path, relative: &Path) -> Result<PathBuf> {
    if !rollout::is_rollout_path(relative) {
        return Err(HistoryError::UnsafePath);
    }
    scoped_path(home, relative)
}

fn execute(home: &Path, work: &Path, plan: &HistoryPlan, forward: bool) -> Result<()> {
    if !plan.rollouts.is_empty() && tx_engine::validate_id(&plan.transaction_tag).is_err() {
        return Err(HistoryError::Format);
    }
    if forward {
        if let Some(expected) = &plan.active_databases {
            if &active_databases(home)? != expected
                || plan.databases.keys().any(|db| !expected.contains(db))
            {
                return Err(HistoryError::Conflict);
            }
        }
    }
    for db in plan.databases.keys() {
        if database::generation(db).is_none() {
            return Err(HistoryError::UnsafePath);
        }
        if forward {
            database::check_sidecars(&scoped_path(home, Path::new(db))?)?;
        }
        let backup = database::backup_path(work, db)?;
        if tx_engine::file_sha256_hex(&backup)?
            != *plan.backup_hashes.get(db).ok_or(HistoryError::Format)?
        {
            return Err(HistoryError::Conflict);
        }
    }
    // A directory can be replaced between prepare and replay. Check both roots
    // (even one that was absent) and all planned paths before the first write.
    // Keep the per-write checks. Rollback must still recover reachable databases.
    if forward && (!plan.databases.is_empty() || !plan.rollouts.is_empty()) {
        for name in rollout::ROOTS {
            scoped_path(home, Path::new(name))?;
        }
        for relative in plan.rollouts.keys() {
            checked_rollout_path(home, relative)?;
        }
    }
    for (name, changes) in &plan.databases {
        database::apply(&scoped_path(home, Path::new(name))?, changes, forward)?;
    }
    let mut relocated = None;
    for (relative, change) in &plan.rollouts {
        let mut path = checked_rollout_path(home, relative)?;
        if !path.try_exists()? {
            if relocated.is_none() {
                relocated = Some(rollout::locations(home)?);
            }
            let found = resolve_relocated(relocated.as_ref().unwrap(), relative, &change.id)?
                .ok_or(HistoryError::Conflict)?;
            rollout::clear_stage(&tx_engine::tx_scoped_sibling_path(
                &path,
                &plan.transaction_tag,
                "tmp",
            ))?;
            path = scoped_path(home, found)?;
        }
        rollout::apply(&path, change, forward, &plan.transaction_tag)?;
    }
    Ok(())
}

fn resolve_relocated<'a>(
    locations: &'a BTreeMap<String, Vec<PathBuf>>,
    relative: &Path,
    id: &str,
) -> Result<Option<&'a PathBuf>> {
    let Some(candidates) = locations.get(id) else {
        return Ok(None);
    };
    if candidates.len() == 1 {
        return Ok(Some(&candidates[0]));
    }
    let Some(target_name) = relative.file_name() else {
        return Err(HistoryError::Conflict);
    };
    let mut matching = candidates
        .iter()
        .filter(|path| path.file_name() == Some(target_name));
    let first = matching.next();
    if first.is_some() && matching.next().is_none() {
        Ok(first)
    } else {
        Err(HistoryError::Conflict)
    }
}

// Check every component below the trusted root, including existing parents and broken links.
fn scoped_path(root: &Path, relative: &Path) -> Result<PathBuf> {
    if !root.is_absolute() {
        return Err(HistoryError::UnsafePath);
    }
    let mut path = root.to_owned();
    deny_link(&path)?;
    for c in relative.components() {
        let Component::Normal(part) = c else {
            return Err(HistoryError::UnsafePath);
        };
        path.push(part);
        deny_link(&path)?;
    }
    Ok(path)
}

fn deny_link(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if fs_guard::is_redirect(path, &m)? => Err(HistoryError::UnsafePath),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
