//! One-shot recovery permission issued only after the native installation
//! health flow. A scan, installer exit or a version match is insufficient.
use super::*;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Authorization {
    version: String,
    root: String,
    build: String,
    choices: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    grant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    backup: Option<String>,
}

fn receipt(history: &Path) -> PathBuf {
    history.with_extension("reinstall.json")
}

fn digest(value: &impl Serialize) -> Result<String, WorkbenchError> {
    serde_json::to_vec(value)
        .map(|v| tx_engine::sha256_hex(&v))
        .map_err(|_| WorkbenchError::precondition("无法验证安装恢复记录。"))
}

impl Authorization {
    fn new(
        target: &InstallTargetFiles,
        baseline: &electron_state::BaselineClassification,
        intent: &Intent,
    ) -> Result<Self, WorkbenchError> {
        let root = tx_engine::canonical_install_root_id(&target.install_root)?.1;
        let webview = if target.app == "codex" {
            adapter_codex::account_portal::sidebar_webview_sha256(&target.primary_asar)
                .map_err(|_| WorkbenchError::precondition("无法验证 Codex Webview。"))?
        } else {
            None
        };
        Ok(Self {
            version: baseline.app_version.clone(),
            root,
            build: digest(&(
                &target.app,
                &baseline.current_file_hashes,
                &baseline.unpacked_tree_digest,
                webview,
            ))?,
            choices: digest(intent)?,
            grant: None,
            backup: None,
        })
    }

    pub(super) fn read(
        history: &Path,
        version: &str,
        intent: &Intent,
    ) -> Result<Option<Self>, WorkbenchError> {
        let value = preferences::read::<Self>(&receipt(history))?;
        // Existing receipts retain the spelling from the signed archive.
        // Compare the optional version prefix only here. matches() still
        // requires the exact approved build, root and original choices.
        Ok(
            (policy::unprefixed(&value.version) == policy::unprefixed(version)
                && value.choices == digest(intent)?)
            .then_some(value),
        )
    }

    pub(super) fn matches(
        &self,
        target: &InstallTargetFiles,
        baseline: &electron_state::BaselineClassification,
        intent: &Intent,
    ) -> Result<bool, WorkbenchError> {
        let mut actual = Self::new(target, baseline, intent)?;
        actual.grant.clone_from(&self.grant);
        if self.backup.is_some() {
            actual.backup = baseline.active_backup.as_ref().map(|b| b.backup_id.clone());
        }
        Ok(*self == actual)
    }

    pub(super) fn finish(&self, history: &Path, next: Option<Self>) -> Result<(), WorkbenchError> {
        preferences::update(&receipt(history), |current: &mut Self| {
            if current == self {
                *current = next.unwrap_or_default();
            }
        })?;
        Ok(())
    }

    pub(super) fn after_partial(
        &self,
        coord: &OperationCoordinator,
        target: &InstallTargetFiles,
        history: &Path,
    ) -> Result<(), WorkbenchError> {
        let current = preferences::read::<Intent>(history)?;
        if let Some(next) = Self::resolve(coord, target, history, &self.version, &current)? {
            if next != *self && preferences::read::<Step>(&step(history))?.from == *self {
                self.finish(history, Some(next))?;
            }
        }
        Ok(())
    }
}

// Written at the WAL gate under the installation lock. Projection never
// reads a post-unlock installation to decide what the user approved.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Step {
    from: Authorization,
    transaction: String,
    next: Authorization,
    outputs: String,
}

fn step(history: &Path) -> PathBuf {
    history.with_extension("reinstall-step.json")
}

fn changed() -> WorkbenchError {
    WorkbenchError::precondition(
        "安装恢复凭据与本次事务不符，已停止自动恢复。请在应用管理中手动选择功能。",
    )
}

impl Authorization {
    // A crash may leave the original grant beside a completed WAL. Only a
    // finalized transaction for this grant can advance it. The evidence is
    // read-only during inspection and rechecked with the installation locked.
    pub(super) fn resolve(
        coord: &OperationCoordinator,
        target: &InstallTargetFiles,
        history: &Path,
        version: &str,
        intent: &Intent,
    ) -> Result<Option<Self>, WorkbenchError> {
        let prior = preferences::read::<Self>(&receipt(history))?;
        if prior.root.is_empty()
            || policy::unprefixed(&prior.version) != policy::unprefixed(version)
        {
            return Ok(None);
        }
        let proof = preferences::read::<Step>(&step(history))?;
        if proof.from != prior {
            return Self::read(history, version, intent);
        }
        let (root, state) = coord.shared_state.install_dir_for(&target.install_root)?;
        if root != prior.root {
            return Self::read(history, version, intent);
        }
        let dir =
            tx_engine::existing_journal_dir(&state, &proof.transaction)?.ok_or_else(changed)?;
        let path = tx_engine::checked_path(&dir.join("tx-journal.json"))?;
        let wal: tx_engine::TxJournal =
            serde_json::from_slice(&std::fs::read(path)?).map_err(|_| changed())?;
        if !wal.matches_identity(&root, &proof.transaction)
            || wal.app != target.app
            || wal.flavor_id != coord.flavor_id
            || wal.action != "localize"
            || wal.is_blocking()
        {
            return Err(changed());
        }
        if wal.state == tx_engine::TxState::RolledBack {
            return Self::read(history, version, intent);
        }
        if wal.state != tx_engine::TxState::Committed
            || digest(wal.post_commit_payload.as_ref().ok_or_else(changed)?)? != proof.outputs
            || proof.next.root != root
            || proof.next.version != prior.version
            || proof.next.grant != prior.grant
            || proof.next.backup.is_none()
        {
            return Err(changed());
        }
        let mut next = proof.next;
        let current = digest(intent)?;
        if next.choices != current && prior.choices != current {
            return Ok(None);
        }
        // Both sides of the preference rename are valid after an interruption.
        next.choices = current;
        Ok(Some(next))
    }

    pub(super) fn stage(
        &self,
        coord: &OperationCoordinator,
        target: &InstallTargetFiles,
        history: &Path,
        lock: &tx_engine::TargetLockGuard,
        baseline: &electron_state::BaselineClassification,
    ) -> Result<(), WorkbenchError> {
        let tx = &lock.owner().tx_id;
        let wal = tx_engine::load_journal_under_lock(lock, tx)?;
        if wal.state != tx_engine::TxState::Preparing
            || wal.app != target.app
            || wal.flavor_id != coord.flavor_id
            || wal.action != "localize"
            || self.root != lock.root_id()
        {
            return Err(changed());
        }
        let payload = wal.post_commit_payload.as_ref().ok_or_else(changed)?;
        let mut planned = baseline.clone();
        planned.current_file_hashes =
            serde_json::from_value(payload.clone()).map_err(|_| changed())?;
        let backup = baseline.active_backup.as_ref().ok_or_else(changed)?;
        if backup.root_id != self.root
            || backup.app != target.app
            || backup.archived
            || planned
                .current_file_hashes
                .keys()
                .ne(baseline.current_file_hashes.keys())
        {
            return Err(changed());
        }
        let intent = preferences::read::<Intent>(history)?;
        if !self.matches(target, baseline, &intent)?
            || Self::resolve(coord, target, history, &self.version, &intent)?.as_ref() != Some(self)
        {
            return Err(changed());
        }
        let mut next = Self::new(target, &planned, &intent)?;
        next.grant.clone_from(&self.grant);
        next.backup = Some(backup.backup_id.clone());
        // If the previous worker stopped before advancing its grant, publish
        // that proven result before reusing the single per-installation step.
        let prior = preferences::read::<Self>(&receipt(history))?;
        if prior != *self {
            if prior != preferences::read::<Step>(&step(history))?.from {
                return Err(changed());
            }
            prior.finish(history, Some(self.clone()))?;
        }
        let proof = Step {
            from: self.clone(),
            transaction: tx.clone(),
            next,
            outputs: digest(payload)?,
        };
        preferences::update(&step(history), |slot| *slot = proof)?;
        if preferences::read::<Self>(&receipt(history))? != *self {
            return Err(changed());
        }
        Ok(())
    }

    pub(super) fn project_choices(
        &self,
        history: &Path,
        before: &Intent,
        after: &Intent,
    ) -> Result<(), WorkbenchError> {
        if digest(before)? != self.choices {
            return Err(changed());
        }
        let choices = digest(after)?;
        let path = step(history);
        if path.try_exists()? {
            preferences::update(&path, |proof: &mut Step| {
                if proof.from == *self {
                    proof.next.choices = choices;
                }
            })?;
        }
        Ok(())
    }
}

impl OperationCoordinator {
    /// Linux may have no platform verifier for a desktop bundle. A successful
    /// health check is still useful, but cannot grant permission to patch it.
    pub fn authorize_reinstall_recovery_if_supported(
        &self,
        target: &InstallTargetFiles,
        source: &Path,
    ) -> Result<bool, WorkbenchError> {
        #[cfg(target_os = "linux")]
        {
            let verifier = self.signature_verifier_for(&target.app);
            let baseline = self.inspect_baseline(target, verifier.as_ref())?;
            if matches!(
                baseline.signature_status,
                electron_state::CodeSignatureStatus::UnsignedOrUnverified
            ) {
                return Ok(false);
            }
        }
        self.authorize_reinstall_recovery_from_root(target, source)?;
        Ok(true)
    }

    pub fn authorize_reinstall_recovery(
        &self,
        target: &InstallTargetFiles,
    ) -> Result<(), WorkbenchError> {
        self.authorize_reinstall_recovery_from_root(target, &target.install_root)
    }

    /// The lifecycle coordinator supplies its verified original physical
    /// root. It may already be absent after an installer changed directories.
    pub fn authorize_reinstall_recovery_from_root(
        &self,
        target: &InstallTargetFiles,
        source: &Path,
    ) -> Result<(), WorkbenchError> {
        let registered =
            self.resolve_install_target_from_asar(&target.app, &target.primary_asar)?;
        if tx_engine::canonical_install_root_id(&registered.install_root)?.1
            != tx_engine::canonical_install_root_id(&target.install_root)?.1
        {
            return Err(WorkbenchError::precondition("安装位置已变化，请重新确认。"));
        }
        let target = &registered;
        let key = preferences::key(self, target)?;
        let prior = preferences::root_key(self, &target.app, source)?;
        let existing = key.try_exists()?;
        let intent = preferences::read::<Intent>(if existing { &key } else { &prior })?;
        if intent == Intent::default() {
            return Ok(());
        }
        let verifier = self.signature_verifier_for(&target.app);
        let baseline = self.inspect_baseline(target, verifier.as_ref())?;
        if !matches!(
            baseline.signature_status,
            electron_state::CodeSignatureStatus::VerifiedOfficial { .. }
        ) || !matches!(
            baseline.state,
            electron_state::InstallBaselineState::VerifiedOfficialBaseline
                | electron_state::InstallBaselineState::VerifiedUpstreamUpgrade
        ) || !self.discover_pending(&target.install_root)?.is_empty()
        {
            return Err(WorkbenchError::precondition(
                "安装尚未通过官方基线验证，已暂停自动恢复。",
            ));
        }
        let mut authorization = Authorization::new(target, &baseline, &intent)?;
        authorization.grant = Some(tx_engine::next_tx_id("reinstall"));
        if !existing && key != prior {
            let saved = preferences::update(&key, |saved: &mut Intent| {
                if *saved == Intent::default() && !key.exists() {
                    *saved = intent.clone();
                }
            })?;
            if intent != saved {
                return Err(WorkbenchError::precondition(
                    "此副本的功能选择已变化，请重新确认。",
                ));
            }
        }
        preferences::update(&receipt(&key), |slot: &mut Authorization| {
            *slot = authorization
        })?;
        Ok(())
    }
}
