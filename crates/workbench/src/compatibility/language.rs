//! Content-addressed custom pack snapshots and immutable build evidence.
use super::*;
use i18n_pack::LocalizationPack;
use preferences::CustomSnapshot;
use std::io::{Read, Write};
use std::{collections::BTreeMap, fs};

pub(super) const UNAVAILABLE: &str = "自定义词库快照不可用，请重新选择词库目录或切换为内置词库。";
const RECOVERED_CUSTOM: &str = "cached-custom";
const LIMIT: u64 = crate::pack_updates::MAX_PACK_FILE_BYTES as u64 * 2;

pub(crate) fn unavailable() -> WorkbenchError {
    WorkbenchError::precondition(UNAVAILABLE)
}

fn path(
    coord: &OperationCoordinator,
    app: TargetApp,
    digest: &str,
) -> Result<PathBuf, WorkbenchError> {
    if !tx_engine::is_sha256_hex(digest) || digest.bytes().any(|b| b.is_ascii_uppercase()) {
        return Err(unavailable());
    }
    let file = coord
        .shared_state
        .base_dir()
        .join("custom-packs")
        .join(format!("{}-{digest}.json", app.as_str()));
    tx_engine::checked_path(&file).map_err(|_| unavailable())
}

fn bytes(path: &Path) -> Result<Vec<u8>, WorkbenchError> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.len() > LIMIT || fs_guard::is_redirect(path, &metadata)? {
        return Err(unavailable());
    }
    let mut data = Vec::with_capacity(metadata.len() as usize);
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 != metadata.len() {
        return Err(unavailable());
    }
    Ok(data)
}

pub(super) fn restore_pack(
    coord: &OperationCoordinator,
    app: TargetApp,
    snapshot: &CustomSnapshot,
) -> Result<LocalizationPack, WorkbenchError> {
    let path = path(coord, app, &snapshot.sha256)?;
    let data = bytes(&path).map_err(|_| unavailable())?;
    if tx_engine::sha256_hex(&data) != snapshot.sha256 {
        return Err(unavailable());
    }
    let pack: LocalizationPack = serde_json::from_slice(&data).map_err(|_| unavailable())?;
    if pack.app != app
        || pack.locale != snapshot.locale
        || !pack.locale.is_bundled()
        || pack.fingerprint_sha256().map_err(|_| unavailable())? != snapshot.sha256
        || !i18n_pack::lint_pack(&pack).ok
    {
        return Err(unavailable());
    }
    Ok(pack)
}

impl OperationCoordinator {
    /// The automatic recovery scope contains an authenticated choice, not a
    /// path. A missing/invalid snapshot must not fall back to a bundled pack.
    pub(crate) fn requested_language_pack(
        &self,
        explicit: Option<&Path>,
        app: TargetApp,
        locale: PackLocale,
    ) -> Result<(LocalizationPack, String), WorkbenchError> {
        if let Some(snapshot) = recovery::custom_snapshot() {
            if explicit.is_some() || snapshot.locale != locale {
                return Err(unavailable());
            }
            return Ok((restore_pack(self, app, &snapshot)?, RECOVERED_CUSTOM.into()));
        }
        self.resolve_localization_pack(explicit, app, locale)
    }

    /// Called only inside a confirmed localization. Serialize the verified,
    /// regionalized pack in memory, never reopen the user-selected directory.
    pub(crate) fn language_choice(
        &self,
        pack: &LocalizationPack,
        brand: BrandTitleMode,
        patch_config: bool,
        custom: Option<&Path>,
        source: &str,
    ) -> Result<Change, WorkbenchError> {
        if let Some(snapshot) = recovery::custom_snapshot() {
            if source != RECOVERED_CUSTOM
                || snapshot.locale != pack.locale
                || snapshot.brand != brand
                || snapshot.patch_config != patch_config
                || snapshot.sha256 != pack.fingerprint_sha256()?
            {
                return Err(unavailable());
            }
            return Ok(Change::CustomLanguage(snapshot));
        }
        if custom.is_none() {
            return Ok(Change::Language {
                locale: pack.locale,
                brand,
                patch_config,
                signed: source == crate::pack_updates::SIGNED_CHANNEL,
            });
        }
        if source != "verified-override"
            || !pack.locale.is_bundled()
            || !i18n_pack::lint_pack(pack).ok
        {
            return Err(unavailable());
        }
        let data = serde_json::to_vec(pack).map_err(|_| unavailable())?;
        if data.len() as u64 > LIMIT {
            return Err(unavailable());
        }
        let snapshot = CustomSnapshot {
            sha256: tx_engine::sha256_hex(&data),
            locale: pack.locale,
            brand,
            patch_config,
        };
        let file = path(self, pack.app, &snapshot.sha256)?;
        let dir = file.parent().ok_or_else(unavailable)?;
        if !bytes(&file).is_ok_and(|old| old == data) {
            tx_engine::create_synced_directories(dir)?;
            let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
            tmp.write_all(&data)?;
            tmp.as_file().sync_all()?;
            if path(self, pack.app, &snapshot.sha256)? != file {
                return Err(unavailable());
            }
            // An explicit, validated re-import can repair a damaged snapshot
            // with the same digest. Atomic replacement never follows a link.
            tmp.persist(&file).map_err(|e| e.error)?;
            tx_engine::sync_parent(&file)?;
            if bytes(&file)? != data {
                return Err(unavailable());
            }
        }
        Ok(Change::CustomLanguage(snapshot))
    }

    /// Read-only. Older versions remain desired choices, but are never
    /// inferred to have been applied to the currently selected build.
    pub(crate) fn active_language(
        &self,
        target: &InstallTargetFiles,
        version: &str,
    ) -> Result<Option<(LocalizationPack, BrandTitleMode)>, WorkbenchError> {
        let app = crate::client_adapter::ClientAdapter::for_install(&target.app)?.kind;
        let intent = preferences::read::<Intent>(&preferences::key(self, target)?)?;
        if !intent.has_language_on(version) {
            return Ok(None);
        }
        let live = asar_core::open_header(&target.primary_asar)?;
        if portal_language(self, app, target, &live, version)? == Some(false) {
            return Ok(None);
        }
        if let Some(custom) = intent.custom_language.as_deref() {
            if custom != version {
                return Ok(None);
            }
            let snapshot = intent.custom_snapshot.as_ref().ok_or_else(unavailable)?;
            return Ok(Some((restore_pack(self, app, snapshot)?, snapshot.brand)));
        }
        let Some(language) = intent.language.filter(|l| l.version == version) else {
            return Ok(None);
        };
        Ok(Some((
            self.resolve_localization_pack(None, app, language.locale)?
                .0,
            language.brand,
        )))
    }
}

/// Separate evidence for a physical installation. User intent may follow a
/// Squirrel family across updates, but these hashes must never follow it.
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct AppliedReceipt {
    root_id: String,
    version: String,
    backup_id: Option<String>,
    file_hashes: BTreeMap<String, String>,
    language: Option<PackLocale>,
    custom_sha256: Option<String>,
    plugin_revision: Option<u32>,
}

fn receipt_path(
    coord: &OperationCoordinator,
    target: &InstallTargetFiles,
) -> Result<PathBuf, WorkbenchError> {
    let (_, id) = tx_engine::canonical_install_root_id(&target.install_root)?;
    let key = preferences::key(coord, target)?;
    let path = key
        .parent()
        .ok_or_else(unavailable)?
        .join("receipts")
        .join(format!("{}-{id}.json", target.app));
    Ok(tx_engine::checked_path(&path)?)
}

// None means that the primary archive has no portal. For a live portal,
// falling back to a same-version preference would turn intent into a write.
pub(super) fn portal_language(
    coord: &OperationCoordinator,
    app: TargetApp,
    target: &InstallTargetFiles,
    live: &asar_core::ParsedAsar,
    version: &str,
) -> Result<Option<bool>, WorkbenchError> {
    let installed = match app {
        TargetApp::Antigravity => {
            if !adapter_antigravity::portal_patch::has_portal_layer(live)? {
                return Ok(None);
            }
            let (portal, localized) =
                adapter_antigravity::portal_patch::inspect_antigravity_portal_in_archive(live)?;
            return Ok(portal.then_some(localized));
        }
        TargetApp::Codex => {
            if adapter_codex::account_portal::needs_sidebar_stock_restore(live)? {
                // v1 and v2 require the separate legacy stock verification path.
                return Ok(None);
            }
            adapter_codex::account_portal::has_account_sidebar_in_parsed(live)?
        }
        TargetApp::Claude => adapter_claude::portal_patch::inspect_claude_portal_in_archive(live)?,
    };
    if !installed {
        return Ok(None);
    }
    if plugin_only_receipt(coord, target, version) {
        return Ok(Some(false));
    }
    reconcile::combined_localization(coord, app, target, live).map(Some)
}

// A same-version replacement can have an old language choice and only a
// newly restored portal. The receipt may suppress replay of that pending
// choice exclusively for its own committed backup generation. It cannot
// authorize a write, replace live-layer guards or stand in for a backup.
pub(super) fn plugin_only_receipt(
    coord: &OperationCoordinator,
    target: &InstallTargetFiles,
    version: &str,
) -> bool {
    let Some(receipt) = receipt_path(coord, target)
        .and_then(|path| bytes(&path))
        .ok()
        .and_then(|raw| serde_json::from_slice::<AppliedReceipt>(&raw).ok())
    else {
        return false;
    };
    if receipt.version != version
        || receipt.language.is_some()
        || receipt.custom_sha256.is_some()
        || receipt.plugin_revision.is_none()
    {
        return false;
    }
    let Ok((id, state)) = coord.shared_state.install_dir_for(&target.install_root) else {
        return false;
    };
    let backups = coord.shared_state.backups_dir_for(&state);
    electron_state::load_active_backup(&backups).is_ok_and(|active| {
        active.is_some_and(|manifest| {
            !manifest.archived
                && manifest.app == target.app
                && receipt.root_id == id
                && manifest.root_id == id
                && Some(manifest.backup_id) == receipt.backup_id
                && !manifest.last_patched_files.is_empty()
                && manifest.last_patched_files == receipt.file_hashes
        })
    })
}

pub(super) fn record(
    coord: &OperationCoordinator,
    target: &InstallTargetFiles,
    version: &str,
    intent: &Intent,
) -> Result<(), WorkbenchError> {
    let (root_id, state) = coord.shared_state.install_dir_for(&target.install_root)?;
    let backups = coord.shared_state.backups_dir_for(&state);
    let active = electron_state::load_active_backup(&backups)?.filter(|m| {
        m.root_id == root_id
            && m.app == target.app
            && policy::unprefixed(&m.app_version) == version
            && !m.archived
    });
    // The WAL finalizer has already committed authoritative hashes for every
    // role, including the framework/plist and signing files of macOS bundles.
    let mut file_hashes = BTreeMap::new();
    let backup_id = active.map(|manifest| {
        for item in manifest.files {
            let hash = manifest
                .last_patched_files
                .get(&item.role)
                .cloned()
                .unwrap_or(item.original_sha256);
            file_hashes.insert(item.role, hash);
        }
        manifest.backup_id
    });
    // Native-locale operations can leave the original bundle untouched and
    // have no BackupSet. Still bind the receipt to its complete live core.
    for (role, file) in [
        ("primary_asar", Some(&target.primary_asar)),
        ("secondary_asar", target.secondary_asar.as_ref()),
        ("exe", target.exe_path.as_ref()),
    ] {
        let Some(file) = file else { continue };
        if !file_hashes.contains_key(role) {
            file_hashes.insert(
                role.into(),
                tx_engine::file_sha256_hex(&tx_engine::checked_path(file)?)?,
            );
        }
    }
    let snapshot = intent
        .custom_snapshot
        .as_ref()
        .filter(|_| intent.custom_language.as_deref() == Some(version));
    // A language-only recovery leaves the plugin wish untouched. Do not
    // turn a matching version number into evidence of installation.
    let plugin_revision =
        if let Some(plugin) = intent.plugin.as_ref().filter(|p| p.version == version) {
            let live = asar_core::open_header(&target.primary_asar)?;
            let installed = match target.app.as_str() {
                "codex" => adapter_codex::account_portal::has_account_sidebar_in_parsed(&live)?,
                "claude" => adapter_claude::portal_patch::inspect_claude_portal_in_archive(&live)?,
                "antigravity" => adapter_antigravity::portal_patch::has_portal_layer(&live)?,
                _ => return Err(WorkbenchError::precondition("未知客户端。")),
            };
            installed.then_some(plugin.revision)
        } else {
            None
        };
    let receipt = AppliedReceipt {
        root_id,
        version: version.into(),
        backup_id,
        file_hashes,
        language: snapshot.map(|s| s.locale).or_else(|| {
            intent
                .language
                .as_ref()
                .filter(|l| l.version == version)
                .map(|l| l.locale)
        }),
        custom_sha256: snapshot.map(|s| s.sha256.clone()),
        plugin_revision,
    };
    let path = receipt_path(coord, target)?;
    if bytes(&path)
        .ok()
        .and_then(|raw| serde_json::from_slice::<AppliedReceipt>(&raw).ok())
        .as_ref()
        != Some(&receipt)
    {
        tx_engine::create_synced_directories(path.parent().ok_or_else(unavailable)?)?;
        tx_engine::checked_path(&path)?;
        tx_engine::write_atomic_json(&path, &receipt, &tx_engine::next_tx_id("applied"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{audit_store::AuditStore, path_guard::PathGuard, SharedStateRoot};

    fn setup(root: &Path) -> (OperationCoordinator, InstallTargetFiles, LocalizationPack) {
        let install = root.join("client");
        fs::create_dir_all(install.join("resources")).unwrap();
        let primary = install.join("resources/app.asar");
        let mut builder = asar_core::fixture::AsarFixtureBuilder::new();
        builder
            .with_package_version("claude", "3.1.2")
            .add_text("index.js", "fixture");
        builder.write_to_disk(&primary).unwrap();
        let secondary = install.join("resources/ion-dist.asar");
        fs::copy(&primary, &secondary).unwrap();
        let exe = install.join("Claude.exe");
        fs::write(&exe, b"fixture").unwrap();
        let target = InstallTargetFiles {
            app: "claude".into(),
            install_root: install,
            primary_asar: primary,
            secondary_asar: Some(secondary),
            exe_path: Some(exe),
            explicit_app_version: None,
        };
        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(root.join("state")),
            PathGuard::empty(),
            AuditStore::open(root.join("audit.jsonl")),
            "FixtureUpper",
        );
        let mut pack = i18n_pack::builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();
        pack.description = "verified local pack".into();
        (coord, target, pack)
    }

    #[test]
    fn custom_pack_replays_only_for_its_generation_and_never_reopens_the_external_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let (coord, target, pack) = setup(&root);
        assert!(coord.active_language(&target, "3.1.2").unwrap().is_none());
        assert!(!coord.shared_state.base_dir().exists());
        let external = root.join("chosen");
        fs::create_dir(&external).unwrap();
        fs::write(external.join("owned.txt"), b"external").unwrap();
        let chosen = coord
            .language_choice(
                &pack,
                BrandTitleMode::Hidden,
                true,
                Some(&external),
                "verified-override",
            )
            .unwrap();
        let digest = pack.fingerprint_sha256().unwrap();
        let cached = root
            .join("state/custom-packs")
            .join(format!("claude-{digest}.json"));
        assert_eq!(tx_engine::file_sha256_hex(&cached).unwrap(), digest);
        assert_eq!(fs::read_dir(&external).unwrap().count(), 1);
        fs::rename(&external, root.join("moved")).unwrap();
        coord
            .persist_choice(&target, Change::Combined(Box::new(chosen), true))
            .unwrap();
        let path = preferences::key(&coord, &target).unwrap();
        let before = fs::read_to_string(&path).unwrap();
        assert!(before.contains(&digest) && before.len() < 8192 && !before.contains("chosen"));
        let intent = preferences::read::<Intent>(&path).unwrap();
        assert!(intent.plugin.is_some() && intent.language.is_none());
        assert!(coord.active_language(&target, "3.1.3").unwrap().is_none());
        assert_eq!(
            coord.active_language(&target, "3.1.2").unwrap(),
            Some((pack, BrandTitleMode::Hidden))
        );
        let receipt: AppliedReceipt =
            serde_json::from_slice(&fs::read(receipt_path(&coord, &target).unwrap()).unwrap())
                .unwrap();
        assert_eq!(receipt.version, "3.1.2");
        assert_eq!(receipt.file_hashes.len(), 3);
        assert_eq!(
            receipt.file_hashes["primary_asar"],
            tx_engine::file_sha256_hex(&target.primary_asar).unwrap()
        );
        assert_eq!(
            receipt.file_hashes["secondary_asar"],
            tx_engine::file_sha256_hex(target.secondary_asar.as_deref().unwrap()).unwrap()
        );
        assert_eq!(
            receipt.file_hashes["exe"],
            tx_engine::file_sha256_hex(target.exe_path.as_deref().unwrap()).unwrap()
        );
        fs::write(&cached, b"{}").unwrap();
        assert_eq!(
            coord.active_language(&target, "3.1.2").unwrap_err().message,
            UNAVAILABLE
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
        assert_eq!(fs::read(&cached).unwrap(), b"{}");
        coord
            .persist_choice(&target, Change::ForgetLanguage)
            .unwrap();
        let updated = preferences::read::<Intent>(&path).unwrap();
        assert!(
            updated.language.is_none()
                && updated.custom_language.is_none()
                && updated.custom_snapshot.is_none()
        );
        assert_eq!(updated.plugin, intent.plugin);
        coord.persist_choice(&target, Change::Reset).unwrap();
        assert_eq!(
            preferences::read::<Intent>(&path).unwrap(),
            Intent::default()
        );
    }

    #[test]
    fn historical_uncached_choice_requires_an_explicit_replacement() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let (coord, target, pack) = setup(&root);
        let path = preferences::key(&coord, &target).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let legacy = br#"{"language":null,"custom_language":"3.1.2","plugin":null}"#;
        fs::write(&path, legacy).unwrap();
        assert_eq!(
            coord.active_language(&target, "3.1.2").unwrap_err().message,
            UNAVAILABLE
        );
        assert_eq!(fs::read(&path).unwrap(), legacy);
        assert!(!root.join("state/custom-packs").exists());
        let builtin = coord
            .language_choice(&pack, BrandTitleMode::English, false, None, "builtin")
            .unwrap();
        coord.persist_choice(&target, builtin).unwrap();
        assert!(coord.active_language(&target, "3.1.2").unwrap().is_some());
        assert!(!root.join("state/custom-packs").exists());
    }
}
