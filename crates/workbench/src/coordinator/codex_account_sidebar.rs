//! Managed portable enrollment and versioned install/restore of the Codex account sidebar.
//! SPDX-License-Identifier: AGPL-3.0-only

use super::{mutation::InstallMutation, *};
use adapter_codex::account_portal::{
    installed_sidebar_build, plan_account_sidebar, sidebar_webview_sha256, stock_sidebar_build,
    AccountSidebarAssets, AccountSidebarPolicy, SidebarError,
};
use ts_rs::TS;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum CodexAccountSidebarAction {
    Install,
    Remove,
}

#[derive(Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CodexAccountSidebarPreview {
    pub action: CodexAccountSidebarAction,
    pub version: String,
    pub install_root: String,
    pub provider_origin: Option<String>,
    pub balance_origin: Option<String>,
    pub confirmation: String,
}

struct SidebarReview {
    preview: CodexAccountSidebarPreview,
    expected: BTreeMap<String, Option<String>>,
    webview: Option<String>,
}

impl From<SidebarError> for WorkbenchError {
    fn from(error: SidebarError) -> Self {
        match error {
            SidebarError::Asar(error) => error.into(),
            SidebarError::Json(error) => error.into(),
            error => Self::precondition(error.to_string()),
        }
    }
}

fn require_policy(
    action: CodexAccountSidebarAction,
    policy: Option<&AccountSidebarPolicy>,
) -> Result<(), WorkbenchError> {
    if action == CodexAccountSidebarAction::Install && policy.is_none() {
        return Err(WorkbenchError::precondition(
            "此发行版未启用 Codex 原侧栏账户入口。",
        ));
    }
    Ok(())
}

impl OperationCoordinator {
    fn check_sidebar_target<'a>(
        &self,
        target: &'a InstallTargetFiles,
    ) -> Result<&'a Path, WorkbenchError> {
        if !cfg!(windows) || target.secondary_asar.is_some() {
            return Err(WorkbenchError::precondition(
                "账户侧栏仅支持已登记的 Windows Codex 便携副本。",
            ));
        }
        self.validate_target_paths(target)?;
        let launcher = target
            .exe_path
            .as_deref()
            .ok_or_else(|| WorkbenchError::precondition("未找到受管便携副本的 Codex 启动器。"))?;
        let key = installer::records::normalize_path_key;
        let root_key = key(&target.install_root);
        let archive_key = key(&target.primary_asar);
        let launcher_key = key(launcher);
        let registered = self
            .load_registered_portable_installations_checked()?
            .iter()
            .any(|entry| {
                entry.app == "codex"
                    && key(Path::new(&entry.install_root)) == root_key
                    && key(Path::new(&entry.primary_asar)) == archive_key
                    && entry
                        .exe_path
                        .as_deref()
                        .is_some_and(|path| key(Path::new(path)) == launcher_key)
            });
        if !registered
            || !launcher
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("ChatGPT.exe"))
            || launcher
                .parent()
                .is_none_or(|dir| key(&dir.join("resources/app.asar")) != archive_key)
        {
            return Err(WorkbenchError::precondition(
                "请先通过管理器创建受管 Codex 便携副本。",
            ));
        }
        Ok(launcher)
    }

    fn review_account_sidebar(
        &self,
        target: &InstallTargetFiles,
        action: CodexAccountSidebarAction,
        policy: Option<&AccountSidebarPolicy>,
    ) -> Result<SidebarReview, WorkbenchError> {
        let launcher = self.check_sidebar_target(target)?;
        let archive = asar_core::file_sha256_hex(&target.primary_asar)?;
        let exe = asar_core::file_sha256_hex(launcher)?;
        let webview = sidebar_webview_sha256(&target.primary_asar)?;
        let build = match action {
            CodexAccountSidebarAction::Install => {
                stock_sidebar_build(&archive, &exe, webview.as_deref())?
            }
            CodexAccountSidebarAction::Remove => {
                installed_sidebar_build(&target.primary_asar, webview.as_deref())?.ok_or_else(
                    || WorkbenchError::precondition("未检测到管理器安装的 Codex 账户侧栏。"),
                )?
            }
        };
        let root_id = tx_engine::canonical_install_root_id(&target.install_root)?.1;
        let policy_digest = policy.map(AccountSidebarPolicy::signature).transpose()?;
        let review =
            serde_json::to_vec(&(action, root_id, &archive, &exe, &webview, policy_digest))?;
        let expected = BTreeMap::from([
            ("primary_asar".into(), Some(archive)),
            ("exe".into(), Some(exe)),
        ]);
        Ok(SidebarReview {
            preview: CodexAccountSidebarPreview {
                action,
                version: build.version.into(),
                install_root: target.install_root.display().to_string(),
                provider_origin: policy.map(AccountSidebarPolicy::origin),
                balance_origin: policy.and_then(AccountSidebarPolicy::separate_balance_origin),
                confirmation: sha256_hex(&review),
            },
            expected,
            webview,
        })
    }

    pub fn preview_codex_account_sidebar(
        &self,
        asar: &Path,
        action: CodexAccountSidebarAction,
        policy: Option<&AccountSidebarPolicy>,
    ) -> Result<CodexAccountSidebarPreview, WorkbenchError> {
        require_policy(action, policy)?;
        let target = self.resolve_install_target_from_asar("codex", asar)?;
        self.review_account_sidebar(&target, action, policy)
            .map(|review| review.preview)
    }

    pub fn apply_codex_account_sidebar(
        &self,
        asar: &Path,
        action: CodexAccountSidebarAction,
        confirmation: &str,
        installation: Option<(&AccountSidebarPolicy, AccountSidebarAssets<'_>)>,
        probe: &dyn ProcessProbe,
    ) -> Result<TxJournal, WorkbenchError> {
        let policy = installation.map(|(policy, _)| policy);
        require_policy(action, policy)?;
        let target = self.resolve_install_target_from_asar("codex", asar)?;
        self.check_sidebar_target(&target)?;
        let (kind, label) = match action {
            CodexAccountSidebarAction::Install => {
                (InstallMutation::CodexSidebarInstall, "sidebar-install")
            }
            CodexAccountSidebarAction::Remove => {
                (InstallMutation::CodexSidebarRemove, "sidebar-remove")
            }
        };
        let tx_id = tx_engine::next_tx_id(label);
        let verifier = self.signature_verifier_for("codex");
        let session = self.begin_mutation(&target, kind, &tx_id, [], verifier.as_ref(), probe)?;
        let review = self.review_account_sidebar(&session.target, action, policy)?;
        if review.preview.confirmation != confirmation {
            return Err(WorkbenchError::precondition(
                "安装文件或发行策略已变化，请重新预览。",
            ));
        }
        let lock = &session.locks.install;
        let mut enter_commit = || {
            let current = sidebar_webview_sha256(&session.target.primary_asar)
                .map_err(WorkbenchError::from)
                .map_err(|err| tx_engine::TxError::CommitGate(Box::new(err)))?;
            if current != review.webview {
                return Err(tx_engine::TxError::CommitGate(Box::new(
                    WorkbenchError::precondition("Codex 界面归档已变化，请重新预览。"),
                )));
            }
            session.enter_wal_commit()
        };
        let result = match action {
            CodexAccountSidebarAction::Install => {
                let launcher = self.check_sidebar_target(&session.target)?;
                let (policy, assets) = installation.expect("install policy checked");
                let spec =
                    plan_account_sidebar(&session.target.primary_asar, launcher, policy, assets)?;
                execute_versioned_asar_patch_with_precommit(
                    lock,
                    &session.target,
                    &spec,
                    None,
                    &[],
                    Some(&review.expected),
                    session.adapter.bundle_sync,
                    &tx_id,
                    &self.flavor_id,
                    "安装 Codex 原侧栏账户入口",
                    verifier.as_ref(),
                    &self.audit_store,
                    self.bundle_signer.as_ref(),
                    &mut enter_commit,
                )
                .map(|patch| patch.journal)
            }
            CodexAccountSidebarAction::Remove => {
                let manifest = electron_state::verify_backup_compatible_for_restore(
                    lock,
                    &session.target,
                    verifier.as_ref(),
                )?;
                let original = |role| {
                    manifest
                        .files
                        .iter()
                        .find(|file| file.role == role)
                        .map(|file| file.original_sha256.as_str())
                        .unwrap_or_default()
                };
                if !stock_sidebar_build(
                    original("primary_asar"),
                    original("exe"),
                    review.webview.as_deref(),
                )
                .is_ok_and(|build| build.version == review.preview.version)
                {
                    return Err(WorkbenchError::precondition(
                        "账户侧栏的原版备份与固定构建不匹配。",
                    ));
                }
                execute_versioned_restore_with_precommit(
                    lock,
                    &session.target,
                    &[],
                    Some(&review.expected),
                    &tx_id,
                    &self.flavor_id,
                    verifier.as_ref(),
                    &self.audit_store,
                    &mut enter_commit,
                )
            }
        }
        .map_err(|error| self.baseline_error(&session.phase, lock, &session.target, error))?;
        session.enter_finishing()?;
        Ok(result)
    }
}
