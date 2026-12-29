//! Managed portable enrollment and versioned install/restore of the Codex account sidebar.
//! SPDX-License-Identifier: AGPL-3.0-only

use super::{composition::ClientDriver, mutation::InstallMutation, *};
use adapter_codex::account_portal::{
    inspect_sidebar_layout, installed_sidebar_info, plan_on_view, sidebar_webview_sha256,
    strip_codex_portal_inline_sentinels, strip_codex_portal_preload_sentinels,
    verified_plan_version, AccountSidebarAssets, AccountSidebarPolicy, SidebarError,
    CODEX_SIDEBAR_OWNED_ENTRIES, CODEX_SIDEBAR_PRELOAD_ENTRY,
};
use asar_core::{integrity::read_embedded_asar_hash_file, open_header};
use electron_state::execute_versioned_archive_plan_with_precommit;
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
    /// Shared by explicit sidebar changes, localization and automatic
    /// composition. Authentication of the live PE has already succeeded.
    pub(super) fn verify_codex_sidebar_input(
        &self,
        session: &mutation::GuardedMutationSession<'_>,
        verifier: &dyn SignatureVerifier,
        primary: &TranslationInput,
    ) -> Result<(), WorkbenchError> {
        let lock = &session.locks.install;
        let launcher = self.check_sidebar_target(&session.target)?;
        let source = TranslationInput::new(lock, "codex", "exe", launcher)?;
        let webview = sidebar_webview_sha256(&session.target.primary_asar)?;
        verified_plan_version(
            &session.target.primary_asar,
            &primary.original_sha,
            &source.original_sha,
            webview.as_deref(),
        )?;
        let scratch = electron_state::PatchScratch::planning(lock)?;
        let manifest =
            electron_state::verify_backup_compatible_for_restore(lock, &session.target, verifier)?;
        let stock = open_header(&primary.path)?;
        if primary.path == session.target.primary_asar
            || source.path == launcher
            || manifest.root_id != lock.root_id()
            || read_embedded_asar_hash_file(&source.path, "app.asar")? != stock.header_sha256()
            || adapter_codex::account_portal::has_sidebar_layer(&stock)?
        {
            return Err(SidebarError::UnsupportedBuild.into());
        }
        stock.verify_integrity()?;
        // The archive pipeline copies the live launcher to retain its
        // identity. Prove that restoring just its ASAR slot yields the
        // exact original PE, so no other launcher edit can survive.
        let normalized = scratch.path().join("verified-stock-launcher");
        if tx_engine::copy_synced_with_hash(launcher, &normalized)? != source.live_sha {
            return Err(SidebarError::InvalidLayout.into());
        }
        asar_core::integrity::sync_embedded_asar_hash_file(
            &normalized,
            "app.asar",
            &stock.header_sha256(),
        )?;
        if tx_engine::file_sha256_hex(&normalized)? != source.original_sha {
            return Err(SidebarError::UnsupportedBuild.into());
        }
        Ok(())
    }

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
        let payload = resolve_codex_payload_root(&target.install_root)?;
        let selected = adapter_codex::resolve_codex_main_exe(&target.install_root, &payload);
        if !registered
            || !launcher.file_name().is_some_and(|name| {
                name.eq_ignore_ascii_case("ChatGPT.exe") || name.eq_ignore_ascii_case("Codex.exe")
            })
            || selected
                .as_deref()
                .is_none_or(|path| key(path) != launcher_key)
            || launcher
                .parent()
                .is_none_or(|dir| key(dir) != key(&payload))
            || key(&payload.join("resources/app.asar")) != archive_key
        {
            return Err(WorkbenchError::precondition(
                "请先通过管理器创建受管 Codex 便携副本。",
            ));
        }
        Ok(launcher)
    }

    pub(crate) fn has_coexisting_codex_localization(
        &self,
        backups_dir: &Path,
        target: &InstallTargetFiles,
        main_chunk: Option<&str>,
    ) -> bool {
        // This operation only composes archives. A shared home can have
        // another copy's LocaleFieldPatch and a reinstall can retain a
        // bundled-plugin undo record. Neither is an edit to this ASAR.
        let Ok(Some(backup)) = load_active_backup(backups_dir) else {
            return false;
        };
        let Some(entry) = backup
            .files
            .iter()
            .find(|f| f.role == "primary_asar" || f.relative_path.ends_with("app.asar"))
        else {
            return false;
        };
        let backup_primary = backups_dir
            .join(&backup.backup_id)
            .join("files")
            .join(&entry.stored_filename);
        let (Ok(orig_asar), Ok(curr_asar)) = (
            open_header(&backup_primary),
            open_header(&target.primary_asar),
        ) else {
            return false;
        };
        for item in orig_asar.entries() {
            if item.unpacked || item.is_symlink || item.offset.is_none() {
                continue;
            }
            let rel = item.relative_path.as_str();
            if CODEX_SIDEBAR_OWNED_ENTRIES.contains(&rel) {
                continue;
            }
            if !(rel.ends_with(".js")
                || rel.ends_with(".cjs")
                || rel.ends_with(".mjs")
                || rel.ends_with(".json"))
            {
                continue;
            }
            if main_chunk.is_some_and(|chunk| chunk == rel)
                || rel == ".vite/build/app-server-host.js"
            {
                if let (Ok(orig_s), Ok(curr_s)) = (
                    orig_asar.read_entry_utf8(rel),
                    curr_asar.read_entry_utf8(rel),
                ) {
                    let stripped = strip_codex_portal_inline_sentinels(&curr_s).unwrap_or(curr_s);
                    if stripped != orig_s {
                        return true;
                    }
                }
                continue;
            }
            if matches!(
                rel,
                CODEX_SIDEBAR_PRELOAD_ENTRY | ".vite/build/preload.mjs" | ".vite/build/preload.cjs"
            ) {
                if let (Ok(orig_s), Ok(curr_s)) = (
                    orig_asar.read_entry_utf8(rel),
                    curr_asar.read_entry_utf8(rel),
                ) {
                    let stripped = strip_codex_portal_preload_sentinels(&curr_s).unwrap_or(curr_s);
                    if stripped != orig_s {
                        return true;
                    }
                }
                continue;
            }
            let Some(curr_meta) = curr_asar.entry(rel) else {
                return true;
            };
            if curr_meta.size != item.size
                || curr_meta.integrity.as_ref().map(|i| &i.hash)
                    != item.integrity.as_ref().map(|i| &i.hash)
            {
                return true;
            }
            if item.integrity.is_none() {
                if let (Ok(a), Ok(b)) = (
                    orig_asar.read_entry_bytes(rel),
                    curr_asar.read_entry_bytes(rel),
                ) {
                    if a != b {
                        return true;
                    }
                }
            }
        }
        false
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
        let parsed = open_header(&target.primary_asar)?;
        if read_embedded_asar_hash_file(launcher, "app.asar")? != parsed.header_sha256() {
            return Err(SidebarError::InvalidLayout.into());
        }
        let (root_id, state) = self.shared_state.install_dir_for(&target.install_root)?;
        let installed = installed_sidebar_info(&target.primary_asar)?;
        let mut basis = None;
        let version = if adapter_codex::account_portal::has_sidebar_layer(&parsed)? {
            if installed.is_none() && action == CodexAccountSidebarAction::Remove {
                return Err(SidebarError::InvalidLayout.into());
            }
            let backups = self.shared_state.backups_dir_for(&state);
            let manifest = load_active_backup(&backups)?
                .ok_or_else(|| WorkbenchError::precondition("侧栏缺少可核验的原版备份。"))?;
            if manifest.archived
                || manifest.app != "codex"
                || manifest.root_id != root_id
                || manifest.last_patched_files.get("primary_asar") != Some(&archive)
                || manifest.last_patched_files.get("exe") != Some(&exe)
            {
                return Err(SidebarError::UnsupportedBuild.into());
            }
            electron_state::baseline::verify_backup_contents(&backups, &manifest)?;
            let role = |name: &str| {
                manifest
                    .files
                    .iter()
                    .find(|file| file.role == name)
                    .ok_or(SidebarError::UnsupportedBuild)
            };
            let stock = role("primary_asar")?;
            let original_exe = role("exe")?;
            let version = verified_plan_version(
                &target.primary_asar,
                &stock.original_sha256,
                &original_exe.original_sha256,
                webview.as_deref(),
            )?
            .unwrap_or(inspect_sidebar_layout(&target.primary_asar)?.version);
            basis = Some((
                manifest.backup_id.clone(),
                stock.original_sha256.clone(),
                original_exe.original_sha256.clone(),
            ));
            version
        } else {
            match action {
                CodexAccountSidebarAction::Install => {
                    let layout = inspect_sidebar_layout(&target.primary_asar)?;
                    verified_plan_version(&target.primary_asar, &archive, &exe, webview.as_deref())?
                        .unwrap_or(layout.version)
                }
                CodexAccountSidebarAction::Remove => {
                    installed
                        .ok_or_else(|| {
                            WorkbenchError::precondition("未检测到管理器安装的 Codex 账户侧栏。")
                        })?
                        .version
                }
            }
        };
        let policy_digest = policy.map(AccountSidebarPolicy::signature).transpose()?;
        let review = serde_json::to_vec(&(
            action,
            root_id,
            &archive,
            &exe,
            &webview,
            policy_digest,
            basis,
        ))?;
        let expected = BTreeMap::from([
            ("primary_asar".into(), Some(archive)),
            ("exe".into(), Some(exe)),
        ]);
        Ok(SidebarReview {
            preview: CodexAccountSidebarPreview {
                action,
                version,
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
            session.enter_wal_commit()?;
            crate::compatibility::before_archive_commit(self, &session.target, lock)
        };
        let driver = ClientDriver::open(self, &session, verifier.as_ref())?;
        let launcher = self.check_sidebar_target(&session.target)?;
        let source = TranslationInput::new(lock, "codex", "exe", launcher)?;
        let scratch = electron_state::PatchScratch::planning(lock)?;
        let sink = asar_core::spooled_replacements(scratch.path());
        let original = verified_plan_version(
            &session.target.primary_asar,
            &driver.primary.original_sha,
            &source.original_sha,
            review.webview.as_deref(),
        )?;
        let language = driver.saved_language(self, &sink)?;
        if language.is_none() && driver.primary.path != session.target.primary_asar {
            let marker = installed_sidebar_info(&session.target.primary_asar)?;
            if self.has_coexisting_codex_localization(
                &lock.backups_dir(),
                &session.target,
                marker.as_ref().map(|info| info.main_chunk.as_str()),
            ) {
                return Err(crate::compatibility::missing_pack());
            }
        }
        let localized = language.is_some();
        let layers = language.map_or_else(|| driver.stock(), Ok)?;
        let (archives, note) = match action {
            CodexAccountSidebarAction::Install => {
                let (policy, assets) = installation.expect("install policy checked");
                let spec = plan_on_view(layers.view(), policy, assets, original, Some(launcher))?;
                (driver.plugin(layers, spec)?, "安装 Codex 原侧栏账户入口")
            }
            CodexAccountSidebarAction::Remove => {
                let note = if localized {
                    "移除 Codex 原侧栏账户入口（保留既有汉化并同步 PE 哈希）"
                } else {
                    "移除 Codex 原侧栏账户入口并还原原版"
                };
                (driver.bind(layers)?, note)
            }
        };
        if archives.unchanged()
            && action == CodexAccountSidebarAction::Install
            && tx_engine::fault_injection::current() == CrashPoint::None
        {
            let current = self.review_account_sidebar(&session.target, action, policy)?;
            if current.preview.confirmation != confirmation {
                return Err(WorkbenchError::precondition("侧栏预览已变化，请重新核对。"));
            }
            if let Some(checked) =
                self.verified_noop(&session, verifier.as_ref(), "localize", note, || {
                    "Codex 原侧栏幂等复核通过（零字节重写）".into()
                })?
            {
                self.remember_compatibility(
                    &session.target,
                    crate::compatibility::Change::plugin(true, localized),
                );
                return Ok(checked.journal);
            }
        }
        // Full restore retains its original WAL action and all core role
        // checks. Selective removal replays the language directly from stock.
        let result = if action == CodexAccountSidebarAction::Remove && !localized {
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
        } else {
            execute_versioned_archive_plan_with_precommit(
                lock,
                &session.target,
                &archives.primary,
                archives.secondary.as_ref(),
                &[],
                Some(&review.expected),
                session.adapter.bundle_sync,
                &tx_id,
                &self.flavor_id,
                note,
                verifier.as_ref(),
                &self.audit_store,
                self.bundle_signer.as_ref(),
                &mut enter_commit,
            )
            .map(|patch| patch.journal)
        }
        .map_err(|error| self.baseline_error(&session.phase, lock, &session.target, error))?;
        session.enter_finishing()?;
        if !result.files.is_empty() {
            self.clear_client_code_cache(&session.target);
        }
        self.remember_compatibility(
            &session.target,
            crate::compatibility::Change::plugin(
                action == CodexAccountSidebarAction::Install,
                localized,
            ),
        );
        Ok(result)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use asar_core::fixture::{build_synthetic_electron_exe, AsarFixtureBuilder};

    fn setup_with_marker(
        executable: &str,
        marker: Option<&str>,
    ) -> (tempfile::TempDir, OperationCoordinator, InstallTargetFiles) {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let root = base.join("portable");
        let archive = root.join("resources/app.asar");
        let launcher = root.join(executable);
        let state = base.join("shared");
        fs::create_dir_all(archive.parent().unwrap()).unwrap();
        fs::create_dir_all(&state).unwrap();
        let mut fixture = AsarFixtureBuilder::new();
        fixture
            .add_text("package.json", r#"{"version":"26.1218.42203"}"#)
            .add_text(
                ".vite/build/main-3.js",
                r#"this.appServerConnectionRegistry.addConnection("local",R);"#,
            )
            .add_text(".vite/build/preload.js", "module.exports={};");
        if let Some(marker) = marker {
            fixture.add_text(".vite/build/cca-account-portal-install-v1.json", marker);
            fixture.add_text(".vite/build/cca-account-portal.cjs", "module.exports={};");
        }
        let (bytes, header) = fixture.build_bytes().unwrap();
        fs::write(&archive, bytes).unwrap();
        fs::write(
            &launcher,
            build_synthetic_electron_exe(&[("app.asar", &header)]),
        )
        .unwrap();
        let guard = PathGuard::empty();
        guard.allow_root(&base).unwrap();
        let target = InstallTargetFiles {
            app: "codex".into(),
            install_root: root.clone(),
            primary_asar: archive.clone(),
            exe_path: Some(launcher.clone()),
            secondary_asar: None,
            explicit_app_version: None,
        };
        guard
            .register_writable_installation(target.clone())
            .unwrap();
        let registration = serde_json::json!({"schemaVersion":1,"entries":[{
            "app":"codex","installRoot":root,"primaryAsar":archive,"exePath":launcher,
            "registeredAt":"2026-12-15T00:00:00Z"
        }]});
        fs::write(
            state.join("registered-installations.json"),
            serde_json::to_vec(&registration).unwrap(),
        )
        .unwrap();
        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(state),
            guard,
            AuditStore::open(base.join("audit.jsonl")),
            "fixture",
        )
        .with_codex_config_path(base.join("config/config.toml"));
        (temp, coord, target)
    }

    #[test]
    fn accepts_registered_codex_gui_but_never_a_wrapped_or_sibling_launcher() {
        let (_root, coord, mut target) = setup_with_marker("Codex.exe", None);
        assert_eq!(
            coord.check_sidebar_target(&target).unwrap(),
            target.exe_path.as_deref().unwrap()
        );
        let other = target.install_root.join("ChatGPT.exe");
        fs::copy(target.exe_path.as_ref().unwrap(), &other).unwrap();
        assert!(coord.check_sidebar_target(&target).is_err());
        target.exe_path = Some(other);
        assert!(coord.check_sidebar_target(&target).is_err());
    }

    #[test]
    fn current_sidebar_updates_from_verified_stock_and_restores_both_roles() {
        struct Stopped;
        impl ProcessProbe for Stopped {
            fn list_active_process_names(&self) -> Result<Vec<String>, String> {
                Ok(Vec::new())
            }
        }
        use CodexAccountSidebarAction::{Install, Remove};
        let (_root, coord, target) = setup_with_marker("Codex.exe", None);
        let archive = &target.primary_asar;
        let launcher = target.exe_path.as_ref().unwrap();
        let stock = (fs::read(archive).unwrap(), fs::read(launcher).unwrap());
        let policy = AccountSidebarPolicy::fixture(45231).unwrap();
        let first = AccountSidebarAssets {
            main: b"module.exports={install(){}};",
            preload: include_bytes!("../../../adapters/codex/src/account_portal/preload.js"),
            route_switch: None,
        };
        let next = AccountSidebarAssets {
            main: b"module.exports={install(){return true;}};",
            ..first
        };
        let install = |assets| {
            let preview = coord
                .preview_codex_account_sidebar(archive, Install, Some(&policy))
                .unwrap();
            coord
                .apply_codex_account_sidebar(
                    archive,
                    Install,
                    &preview.confirmation,
                    Some((&policy, assets)),
                    &Stopped,
                )
                .unwrap();
            assert!(
                adapter_codex::account_portal::probe_plugin_for_policy(archive, assets, &policy)
                    .unwrap()
                    .installed
            );
            assert_eq!(
                read_embedded_asar_hash_file(launcher, "app.asar").unwrap(),
                open_header(archive).unwrap().header_sha256()
            );
        };
        install(first);
        let installed = fs::read(archive).unwrap();
        install(next);
        let updated = fs::read(archive).unwrap();
        assert!(updated != installed);
        install(next);
        assert!(fs::read(archive).unwrap() == updated);
        let review = coord
            .preview_codex_account_sidebar(archive, Remove, None)
            .unwrap();
        coord
            .apply_codex_account_sidebar(archive, Remove, &review.confirmation, None, &Stopped)
            .unwrap();
        assert!(fs::read(archive).unwrap() == stock.0);
        assert!(fs::read(launcher).unwrap() == stock.1);
    }

    #[test]
    fn marked_archive_never_enters_a_stock_view_without_a_verified_backup() {
        struct Offline;
        impl ProcessProbe for Offline {
            fn list_active_process_names(&self) -> Result<Vec<String>, String> {
                Ok(Vec::new())
            }
        }
        impl SignatureVerifier for Offline {
            fn verify_installation(
                &self,
                _: &Path,
                _: Option<&Path>,
            ) -> electron_state::CodeSignatureStatus {
                electron_state::CodeSignatureStatus::UnsignedOrUnverified
            }
        }
        for marked in [false, true] {
            let (_root, coord, target) = setup_with_marker(
                "ChatGPT.exe",
                marked.then_some(include_str!(
                    "../../../../tests/fixtures/disk-v1/marker.json"
                )),
            );
            let original = fs::read(&target.primary_asar).unwrap();
            let session = coord
                .begin_mutation(
                    &target,
                    InstallMutation::Localize(TargetApp::Codex),
                    "verify-sidebar-stock",
                    [],
                    &Offline,
                    &Offline,
                )
                .unwrap();
            let result = ClientDriver::open(&coord, &session, &Offline);
            if marked {
                assert!(
                    result.is_err(),
                    "marked input cannot become a new local baseline"
                );
            } else {
                assert!(result.is_ok(), "unmarked portable archives remain eligible");
            }
            assert_eq!(fs::read(&target.primary_asar).unwrap(), original);
            assert!(load_active_backup(&session.locks.install.backups_dir())
                .unwrap()
                .is_none());
        }
    }

    #[test]
    fn current_marker_cannot_authorize_repatch_on_live_or_on_an_unbound_backup() {
        let (_root, coord, target) = setup_with_marker(
            "ChatGPT.exe",
            Some(include_str!(
                "../../../../tests/fixtures/disk-v1/marker.json"
            )),
        );
        assert_eq!(
            installed_sidebar_info(&target.primary_asar)
                .unwrap()
                .unwrap()
                .schema_version,
            1
        );
        let before = asar_core::file_sha256_hex(&target.primary_asar).unwrap();
        let policy = AccountSidebarPolicy::fixture(45231).unwrap();
        for action in [
            CodexAccountSidebarAction::Install,
            CodexAccountSidebarAction::Remove,
        ] {
            assert!(coord
                .preview_codex_account_sidebar(&target.primary_asar, action, Some(&policy))
                .is_err());
        }
        assert_eq!(
            asar_core::file_sha256_hex(&target.primary_asar).unwrap(),
            before
        );
        assert!(!coord.audit_store.log_path().exists());
    }

    #[test]
    fn incomplete_marker_cannot_enter_stock_view_or_authorize_preview() {
        const INCOMPLETE: &str = r#"{"schemaVersion":1,"version":"26.1123.13983.0"}"#;
        struct Offline;
        impl ProcessProbe for Offline {
            fn list_active_process_names(&self) -> Result<Vec<String>, String> {
                Ok(Vec::new())
            }
        }
        impl SignatureVerifier for Offline {
            fn verify_installation(
                &self,
                _: &Path,
                _: Option<&Path>,
            ) -> electron_state::CodeSignatureStatus {
                electron_state::CodeSignatureStatus::UnsignedOrUnverified
            }
        }
        for malformed in [false, true] {
            let (_root, coord, target) =
                setup_with_marker("ChatGPT.exe", malformed.then_some(INCOMPLETE));
            let original = fs::read(&target.primary_asar).unwrap();
            let session = coord
                .begin_mutation(
                    &target,
                    InstallMutation::Localize(TargetApp::Codex),
                    "verify-marker-stock",
                    [],
                    &Offline,
                    &Offline,
                )
                .unwrap();
            let result = ClientDriver::open(&coord, &session, &Offline);
            if malformed {
                assert!(result.is_err());
            } else {
                assert!(result.is_ok());
            }
            assert_eq!(fs::read(&target.primary_asar).unwrap(), original);
            assert!(load_active_backup(&session.locks.install.backups_dir())
                .unwrap()
                .is_none());
        }
        let (_root, coord, target) = setup_with_marker("ChatGPT.exe", Some(INCOMPLETE));
        assert!(installed_sidebar_info(&target.primary_asar).is_err());
        let before = asar_core::file_sha256_hex(&target.primary_asar).unwrap();
        let policy = AccountSidebarPolicy::fixture(45231).unwrap();
        for action in [
            CodexAccountSidebarAction::Install,
            CodexAccountSidebarAction::Remove,
        ] {
            assert!(coord
                .preview_codex_account_sidebar(&target.primary_asar, action, Some(&policy))
                .is_err());
        }
        assert_eq!(
            asar_core::file_sha256_hex(&target.primary_asar).unwrap(),
            before
        );
        assert!(!coord.audit_store.log_path().exists());
    }
}
