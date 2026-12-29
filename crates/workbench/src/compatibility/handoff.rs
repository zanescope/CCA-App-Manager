//! One-shot recovery permission issued only after the native installation
//! health flow. A scan, installer exit or a version match is insufficient.
use super::*;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Authorization {
    version: String,
    root: String,
    build: String,
    choices: String,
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
        Ok(*self == Self::new(target, baseline, intent)?)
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
        let verifier = coord.signature_verifier_for(&target.app);
        let baseline = coord.inspect_baseline(target, verifier.as_ref())?;
        let current = preferences::read::<Intent>(history)?;
        if baseline.app_version == self.version && reconcile::trusted_for_recovery(&baseline) {
            self.finish(history, Some(Self::new(target, &baseline, &current)?))?;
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
        let authorization = Authorization::new(target, &baseline, &intent)?;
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
