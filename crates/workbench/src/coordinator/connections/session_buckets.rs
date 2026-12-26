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
