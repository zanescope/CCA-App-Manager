//! Windows 1P and 3P Code session indexes belong to the same installation.
//! A receipt stores their directional inventory, never a WebView-supplied path.
use super::*;
use ::connections::claude_history::SessionPlan;

fn changed() -> WorkbenchError {
    WorkbenchError::precondition("Claude 会话目录或选择已变化，请重新预览。")
}

fn first_party_home(third: &Path, roaming: &Path) -> Result<PathBuf, WorkbenchError> {
    let profile = third.parent().ok_or_else(changed)?;
    if let Some(cache) = profile.parent().filter(|p| p.ends_with("LocalCache")) {
        if !cache
            .parent()
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("Claude_"))
            || !(profile.ends_with("Local") || profile.ends_with("Roaming"))
        {
            return Err(changed());
        }
        return Ok(cache.join("Roaming/Claude"));
    }
    Ok(roaming.join("Claude"))
}

#[cfg(windows)]
fn roots(third: &Path) -> Result<(PathBuf, PathBuf), WorkbenchError> {
    let dirs = directories::BaseDirs::new().ok_or_else(changed)?;
    let first = first_party_home(third, dirs.data_dir())?;
    Ok((first, third.to_owned()))
}

#[cfg(windows)]
pub(super) fn attach(
    third: &Path,
    mut preview: SwitchPreview,
) -> Result<SwitchPreview, WorkbenchError> {
    let (first, third) = roots(third)?;
    let to_provider = preview.to == Slot::Provider;
    let plan = SessionPlan::inspect(&first, &third, to_provider)?;
    preview.claude_sessions = plan.preview();
    let direction = if to_provider { "3p" } else { "1p" };
    preview.confirmation = format!(
        "{}:{direction}:{}",
        preview.confirmation,
        plan.fingerprint()?
    );
    Ok(preview)
}

#[cfg(windows)]
pub(super) struct Approved {
    first: PathBuf,
    third: PathBuf,
    cli: PathBuf,
    to_provider: bool,
    fingerprint: String,
    pair: ::connections::claude_history::SessionSync,
}

fn resolve(
    first: &Path,
    third: &Path,
    token: &str,
) -> Result<
    (
        bool,
        String,
        Option<::connections::claude_history::SessionSync>,
    ),
    WorkbenchError,
> {
    let fields = token.split(':').collect::<Vec<_>>();
    let (direction, expected, choice) = match fields.as_slice() {
        [direction, hash] => (*direction, *hash, None),
        [direction, hash, source, target] => (*direction, *hash, Some((*source, *target))),
        _ => return Err(changed()),
    };
    let to_provider = match direction {
        "3p" => true,
        "1p" => false,
        _ => return Err(changed()),
    };
    let plan = SessionPlan::inspect(first, third, to_provider)?;
    let fingerprint = plan.fingerprint()?;
    if fingerprint != expected {
        return Err(changed());
    }
    Ok((
        to_provider,
        fingerprint,
        plan.choose(choice).map_err(|_| changed())?,
    ))
}

#[cfg(windows)]
pub(super) fn confirmed<'a>(
    third: &Path,
    confirmation: &'a str,
) -> Result<(&'a str, Option<Approved>), WorkbenchError> {
    let Some((digest, token)) = confirmation.split_once(':') else {
        // Same-slot edits never initiate a history transfer.
        return Ok((confirmation, None));
    };
    let (first, third) = roots(third)?;
    let (to_provider, fingerprint, selection) = resolve(&first, &third, token)?;
    let Some(pair) = selection else {
        return Ok((digest, None));
    };
    let cli = claude_code_home().ok_or_else(changed)?;
    tx_engine::checked_path(&cli)?;
    Ok((
        digest,
        Some(Approved {
            first,
            third,
            cli,
            to_provider,
            fingerprint,
            pair,
        }),
    ))
}

#[cfg(windows)]
impl Approved {
    pub(super) fn verify(&self) -> Result<(), WorkbenchError> {
        if SessionPlan::inspect(&self.first, &self.third, self.to_provider)?.fingerprint()?
            != self.fingerprint
        {
            return Err(changed());
        }
        Ok(())
    }

    pub(super) fn execute(
        self,
        state: &OperationCoordinator,
        slot: Slot,
        probe: &dyn ProcessProbe,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
    ) -> Result<(), WorkbenchError> {
        let tx = tx_engine::next_tx_id("claude-code-sync");
        let _locks = state.shared_state.acquire_ordered_locks(
            &[self.first.clone(), self.third.clone(), self.cli.clone()],
            &state.flavor_id,
            &tx,
            "claude-code-sync",
        )?;
        state.connection_client_closed(Client::ClaudeDesktop, probe)?;
        state.connection_client_closed(Client::ClaudeCode, probe)?;
        let active = state
            .connection_engine(policy, vault)
            .status(&self.third, Client::ClaudeDesktop)?;
        if active.slot != Some(slot) || (slot == Slot::Provider) != self.to_provider {
            return Err(changed());
        }
        self.verify()?;
        self.pair.execute(&self.cli, &tx)?;
        Ok(())
    }
}

// Rebuild the choice from the current inventory. Ordinary switches allow
// implicit singleton selection. A manual retry always names both endpoints.
#[cfg(any(windows, test))]
fn resolve_repair(
    first: &Path,
    third: &Path,
    token: &str,
) -> Result<::connections::claude_history::SessionSync, WorkbenchError> {
    let parts = token.split(':').collect::<Vec<_>>();
    let [direction, fingerprint, source, target] = parts.as_slice() else {
        return Err(changed());
    };
    let to_provider = match *direction {
        "3p" => true,
        "1p" => false,
        _ => return Err(changed()),
    };
    let plan = SessionPlan::inspect(first, third, to_provider)?;
    let rows = plan.repair_preview().ok_or_else(changed)?;
    if plan.fingerprint()? != *fingerprint
        || !rows.source.iter().any(|row| row.token == *source)
        || !rows.target.iter().any(|row| row.token == *target)
    {
        return Err(changed());
    }
    let choice = (rows.source.len() > 1 || rows.target.len() > 1).then_some((*source, *target));
    plan.choose(choice)?.ok_or_else(changed)
}

#[cfg(windows)]
struct RepairScope {
    first: PathBuf,
    third: PathBuf,
    cli: PathBuf,
}

#[cfg(windows)]
impl RepairScope {
    fn current(state: &OperationCoordinator) -> Result<Self, WorkbenchError> {
        ::connections::require_local_desktop_configuration()?;
        let (first, third) = roots(&state.connection_home(Client::ClaudeDesktop)?)?;
        let cli = state.connection_home(Client::ClaudeCode)?;
        Ok(Self {
            first: tx_engine::checked_path(&first)?,
            third: tx_engine::checked_path(&third)?,
            cli: tx_engine::checked_path(&cli)?,
        })
    }

    fn preview(
        &self,
        state: &OperationCoordinator,
        engine: &ConnectionEngine<'_>,
    ) -> Result<SwitchPreview, WorkbenchError> {
        let (_, cli_state) = state.shared_state.install_dir_for(&self.cli)?;
        ::connections::require_no_pending_switch(&cli_state, Client::ClaudeCode)?;
        let (slot, revision) = engine.claude_session_revision(&self.third)?;
        let plan = SessionPlan::inspect(&self.first, &self.third, slot == Slot::Provider)?;
        let choices = plan.repair_preview().ok_or_else(|| {
            WorkbenchError::precondition("未找到可同步的两侧会话目录，请先核对 Claude 账号和组织。")
        })?;
        let direction = if slot == Slot::Provider { "3p" } else { "1p" };
        let binding = tx_engine::sha256_hex(&serde_json::to_vec(&(
            &self.first,
            &self.third,
            &self.cli,
            revision,
        ))?);
        Ok(SwitchPreview {
            from: slot,
            to: slot,
            files: Vec::new(),
            fields: Vec::new(),
            provider_host: None,
            synchronize_history: true,
            claude_sessions: Some(choices),
            confirmation: format!("{binding}:{direction}:{}", plan.fingerprint()?),
        })
    }
}

#[cfg(windows)]
impl OperationCoordinator {
    /// A fresh preview is required even if the previous configuration commit
    /// succeeded. An old journal cannot identify a user's intended accounts.
    pub fn preview_claude_session_repair(
        &self,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
    ) -> Result<SwitchPreview, WorkbenchError> {
        if !vault.is_system_vault() {
            return Err(changed());
        }
        RepairScope::current(self)?.preview(self, &self.connection_engine(policy, vault))
    }

    pub fn confirm_claude_session_repair(
        &self,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
        confirmation: &str,
        probe: &dyn ProcessProbe,
    ) -> Result<Slot, WorkbenchError> {
        if !vault.is_system_vault() {
            return Err(changed());
        }
        let scope = RepairScope::current(self)?;
        let tx = tx_engine::next_tx_id("claude-session-repair");
        let phase = self.operation_tracker.try_enter(
            "claude-session-repair",
            tx.clone(),
            OperationPhase::Preparing,
        )?;
        let _locks = self.shared_state.acquire_ordered_locks(
            &[scope.first.clone(), scope.third.clone(), scope.cli.clone()],
            &self.flavor_id,
            &tx,
            "claude-session-repair",
        )?;
        let current = scope.preview(self, &self.connection_engine(policy, vault))?;
        let (_, token) = confirmation.split_once(':').ok_or_else(changed)?;
        if !confirmation.starts_with(&format!("{}:", current.confirmation)) {
            return Err(changed());
        }
        let pair = resolve_repair(&scope.first, &scope.third, token)?;
        self.connection_client_closed(Client::ClaudeDesktop, probe)?;
        self.connection_client_closed(Client::ClaudeCode, probe)?;
        phase.transition(OperationPhase::Committing)?;
        pair.execute(&scope.cli, &tx)?;
        Ok(current.to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msix_first_party_sessions_follow_the_selected_virtualized_package() {
        let package = Path::new("local/Packages/Claude_fixture/LocalCache");
        let roaming = Path::new("roaming");
        for side in ["Local", "Roaming"] {
            assert_eq!(
                first_party_home(&package.join(side).join("Claude-3p"), roaming).unwrap(),
                package.join("Roaming/Claude")
            );
        }
        assert_eq!(
            first_party_home(Path::new("local/Claude-3p"), roaming).unwrap(),
            roaming.join("Claude")
        );
        assert!(first_party_home(Path::new("other/LocalCache/Local/Claude-3p"), roaming).is_err());
    }

    #[test]
    fn explicit_session_retry_requires_a_fresh_pair_even_for_single_buckets() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let first = base.join("first");
        let third = base.join("third");
        let suffix = "claude-code-sessions/00000000-0000-4000-8000-000000000001/00000000-0000-4000-8000-000000000002";
        let source = first.join(suffix);
        let target = third.join(suffix);
        for path in [&source, &target] {
            std::fs::create_dir_all(path).unwrap();
        }
        std::fs::write(
            source.join("local_01234567.json"),
            br#"{"sessionId":"fixture","lastActivityAt":42}"#,
        )
        .unwrap();
        let fingerprint = SessionPlan::inspect(&first, &third, true)
            .unwrap()
            .fingerprint()
            .unwrap();
        let a = tx_engine::sha256_hex(source.as_os_str().as_encoded_bytes());
        let b = tx_engine::sha256_hex(target.as_os_str().as_encoded_bytes());
        let exact = format!("3p:{fingerprint}:{a}:{b}");
        assert!(resolve(&first, &third, &exact).is_err());
        assert!(resolve_repair(&first, &third, &format!("3p:{fingerprint}")).is_err());
        assert!(resolve_repair(&first, &third, &exact).is_ok());
        assert!(resolve_repair(&first, &third, &format!("3p:{fingerprint}:{b}:{a}")).is_err());
        assert!(resolve_repair(&first, &third, &format!("1p:{fingerprint}:{a}:{b}")).is_err());
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
        std::fs::write(source.join("local_76543210.json"), b"{}").unwrap();
        assert!(resolve_repair(&first, &third, &exact).is_err());
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
        let current = SessionPlan::inspect(&first, &third, true)
            .unwrap()
            .fingerprint()
            .unwrap();
        let renewed = format!("3p:{current}:{a}:{b}");
        let pair = resolve_repair(&first, &third, &renewed).unwrap();
        let report = pair
            .execute(&base.join("cli"), "session-retry-fixture")
            .unwrap();
        assert_eq!(report.synced_sessions, 1);
        assert_eq!(
            std::fs::read(target.join("local_01234567.json")).unwrap(),
            std::fs::read(source.join("local_01234567.json")).unwrap()
        );
        assert!(resolve_repair(&first, &third, &renewed).is_err());
    }

    #[test]
    fn changed_or_malformed_session_choices_cannot_authorize_a_transfer() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let first = root.join("first");
        let third = root.join("third");
        let token = SessionPlan::inspect(&first, &third, true)
            .unwrap()
            .fingerprint()
            .unwrap();
        assert!(resolve(&first, &third, &format!("3p:{token}"))
            .unwrap()
            .2
            .is_none());
        for invalid in [
            "missing",
            "3p:other",
            &format!("3p:{token}:x:y"),
            &format!("3p:{token}:x"),
        ] {
            assert!(resolve(&first, &third, invalid).is_err());
        }
        std::fs::create_dir_all(first.join("claude-code-sessions/00000000-0000-4000-8000-000000000001/00000000-0000-4000-8000-000000000002")).unwrap();
        assert!(resolve(&first, &third, &format!("3p:{token}")).is_err());
    }
}
