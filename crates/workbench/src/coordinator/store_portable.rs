//! Shared Store-to-portable publication. Source admission and final registration
//! remain per client. Neither stage nor backup directories are shared between
//! physical copies.

use super::{copy_verified_tree, snapshot_files, MidCopyHook};
use crate::{
    coordinator::OperationCoordinator,
    operation_guard::{OperationPhase, OperationPhaseGuard},
    process_guard::{
        check_app_processes_for_installer_launch, check_app_processes_for_target_with_probe,
        ProcessProbe,
    },
    WorkbenchError,
};
use installer::portable_publish::{
    self, DirPublishFault, DirPublishJournal, DirPublishPhase, PublishHooks, PublishKind,
    StoreClonePayload, VerifiedStoreCredential,
};
use std::{
    cell::OnceCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use tx_engine::{checked_path, tx_scoped_sibling_path, write_atomic_json, TargetLockGuard};

#[derive(Clone, Copy)]
pub(in crate::coordinator) enum StoreLayout {
    Codex { read_only: bool },
    Claude,
}

impl StoreLayout {
    fn app(self) -> &'static str {
        match self {
            Self::Codex { .. } => "codex",
            Self::Claude => "claude",
        }
    }

    fn copy_root<'a>(self, package: &'a Path, payload: &'a Path) -> &'a Path {
        match self {
            Self::Codex { .. } => payload,
            Self::Claude => package,
        }
    }

    fn store_source(self) -> bool {
        match self {
            Self::Codex { read_only } => read_only,
            Self::Claude => true,
        }
    }
}

pub(in crate::coordinator) struct StoreRelease<'a> {
    pub package: &'a Path,
    pub payload: &'a Path,
    pub version: String,
    pub asar_sha256: String,
    pub header_sha256: String,
    pub exe_sha256: String,
    pub unpacked_tree_digest: Option<String>,
    pub credential: Option<VerifiedStoreCredential>,
    pub previous_fingerprint: Option<String>,
    pub dest_existed_empty: bool,
    pub fault: DirPublishFault,
}

/// Both the installation and enclosing profile locks must outlive the final
/// registry and audit writes. The operation phase guard is dropped last.
pub(in crate::coordinator) struct StorePortablePublisher<'a> {
    owner: &'a OperationCoordinator,
    layout: StoreLayout,
    pub lock: TargetLockGuard,
    _parents: Vec<TargetLockGuard>,
    phase: OperationPhaseGuard<'a>,
}

// Only a destination inside Packages, or an ancestor that could replace it,
// can overlap a virtualized profile. An unrelated Store registration must
// never prevent locking the ordinary desktop and CLI homes for a local copy.
#[cfg(any(windows, test))]
fn windows_publish_profiles(
    local: &Path,
    roaming: &Path,
    dest: &Path,
    family: impl FnOnce() -> Result<Option<String>, WorkbenchError>,
) -> Result<Vec<PathBuf>, WorkbenchError> {
    let packages = checked_path(&local.join("Packages"))?;
    let dest = checked_path(dest)?;
    let family = if installer::path_contains_or_equals(&packages, &dest)
        || installer::path_contains_or_equals(&dest, &packages)
    {
        family()?
    } else {
        None
    };
    Ok(crate::coordinator::connections::windows_desktop_homes(
        local,
        roaming,
        family.as_deref(),
    ))
}

#[cfg(windows)]
fn claude_publish_profiles(dest: &Path) -> Result<Vec<PathBuf>, WorkbenchError> {
    let Some(dirs) = directories::BaseDirs::new() else {
        return Ok(Vec::new());
    };
    windows_publish_profiles(dirs.data_local_dir(), dirs.data_dir(), dest, || {
        crate::store_family::claude_family(None)
    })
}

#[cfg(not(windows))]
fn claude_publish_profiles(_: &Path) -> Result<Vec<PathBuf>, WorkbenchError> {
    crate::coordinator::connections::claude_desktop_homes()
}

impl<'a> StorePortablePublisher<'a> {
    pub fn open(
        owner: &'a OperationCoordinator,
        layout: StoreLayout,
        source: &Path,
        dest: &Path,
        action: &str,
        tx: &str,
        probe: &dyn ProcessProbe,
    ) -> Result<Self, WorkbenchError> {
        let app = layout.app();
        let phase = owner.enter_install_operation(app, dest, action, tx)?;
        let (protected, finalize_label) = match layout {
            StoreLayout::Claude => (
                claude_publish_profiles(dest)?
                    .into_iter()
                    .chain(crate::coordinator::connections::claude_code_home())
                    .collect::<Vec<_>>(),
                "claude-portable-wal-finalize",
            ),
            StoreLayout::Codex { .. } => (
                owner
                    .codex_config_path
                    .as_deref()
                    .and_then(Path::parent)
                    .map(Path::to_owned)
                    .into_iter()
                    .collect(),
                "portable-install-wal-finalize",
            ),
        };
        let (lock, parents) = portable_publish::lock_publish_parents(
            &owner.shared_state,
            dest,
            &owner.flavor_id,
            tx,
            action,
            protected.iter().map(PathBuf::as_path),
        )?;
        owner.finalize_terminal_journals_under_lock(&lock, finalize_label)?;
        portable_publish::ensure_directory_publish_ready(&lock, &|| {
            phase
                .transition(OperationPhase::Committing)
                .map_err(|_| installer::InstallerError::Cancelled)
        })?;
        // WindowsApps services must not prevent cloning a read-only Store
        // package. A writable source and the destination retain normal guards.
        let check = if layout.store_source() {
            check_app_processes_for_installer_launch(app, Some(source), probe)
        } else {
            check_app_processes_for_target_with_probe(app, Some(source), None, probe)
        };
        if let Some(error) = check.into_blocking_error() {
            return Err(error);
        }
        if let Some(error) =
            check_app_processes_for_target_with_probe(app, Some(lock.install_root()), None, probe)
                .into_blocking_error()
        {
            return Err(error);
        }
        Ok(Self {
            owner,
            layout,
            lock,
            _parents: parents,
            phase,
        })
    }

    pub fn enter_commit(&self) -> Result<(), WorkbenchError> {
        self.phase.transition(OperationPhase::Committing)
    }

    pub fn install_id(&self) -> String {
        format!(
            "{}-portable-{}",
            self.layout.app(),
            &self.lock.root_id()[..12]
        )
    }

    pub fn publish<T>(
        &self,
        release: StoreRelease<'_>,
        mid_copy: Option<&MidCopyHook<'_>>,
        check_source: impl FnOnce(&BTreeMap<PathBuf, String>) -> Result<(), WorkbenchError>,
        check_stage: impl FnOnce(&Path) -> Result<(), WorkbenchError>,
        finalize: impl Fn(
            &TargetLockGuard,
            &DirPublishJournal,
            &StoreClonePayload,
        ) -> Result<T, WorkbenchError>,
    ) -> Result<T, WorkbenchError> {
        let tx = &self.lock.owner().tx_id;
        let dest = checked_path(self.lock.install_root())?;
        let stage = tx_scoped_sibling_path(&dest, tx, "new");
        let old = tx_scoped_sibling_path(&dest, tx, "old");
        let marker = self.lock.install_state_dir().join("dir-publish.json");
        let tree = self.layout.copy_root(release.package, release.payload);
        let mut journal = DirPublishJournal {
            schema_version: 2,
            publish_kind: Some(PublishKind::StoreClone {
                provenance_payload: StoreClonePayload {
                    recorded_at: chrono::Utc::now(),
                    source_root: release.package.display().to_string(),
                    payload_root: release.payload.display().to_string(),
                    header_sha256: release.header_sha256,
                    exe_sha256: release.exe_sha256,
                    unpacked_tree_digest: release.unpacked_tree_digest,
                    copied_file_count: 0,
                    verified_credential: release.credential,
                },
            }),
            tx_id: tx.clone(),
            install_id: self.install_id(),
            app_id: self.layout.app().into(),
            version: release.version,
            artifact_sha256: release.asar_sha256.clone(),
            provenance: installer::ManifestProvenance::UserSuppliedLocal {
                source_path: release.package.to_owned(),
                manifest_sha256: release.asar_sha256,
            },
            phase: DirPublishPhase::Staging,
            dest_root: dest.display().to_string(),
            staging_dir: stage.display().to_string(),
            old_backup_dir: old.display().to_string(),
            had_previous_install: release.previous_fingerprint.is_some(),
            previous_old_fingerprint: release.previous_fingerprint,
            expected_new_fingerprint: None,
            record_persisted: false,
            audit_committed: false,
            preserved_user_files_dir: None,
            verified_store_credential: None,
        };
        self.enter_commit()?;
        portable_publish::begin_directory_staging(&self.lock, &journal)?;
        let staged = (|| -> Result<_, WorkbenchError> {
            let files = snapshot_files(tree)?;
            check_source(&files)?;
            copy_verified_tree(tree, &stage, &files, mid_copy)?;
            check_stage(&stage)?;
            portable_publish::write_owned_files_manifest(&stage)?;
            Ok((
                files.len(),
                installer::compute_dir_tree_fingerprint(&stage)?,
            ))
        })();
        let (file_count, fingerprint) = match staged {
            Ok(pair) => pair,
            Err(error) => {
                // Neither rename has taken place. Retain the journal if its
                // verified recovery path cannot clean this stage.
                match self.layout {
                    StoreLayout::Claude => {
                        self.owner.recover_claude_publish(&self.lock)?;
                    }
                    StoreLayout::Codex { .. } => {
                        self.owner.recover_directory_generation(&self.lock)?;
                    }
                }
                return Err(error);
            }
        };
        if let Some(PublishKind::StoreClone { provenance_payload }) = &mut journal.publish_kind {
            provenance_payload.copied_file_count = file_count;
        }
        journal.expected_new_fingerprint = Some(fingerprint);
        write_atomic_json(&marker, &journal, tx)?;
        let report = OnceCell::new();
        let finish =
            |lock: &TargetLockGuard, record: &DirPublishJournal, payload: &StoreClonePayload| {
                let failure = |error| installer::InstallerError::Hook(Box::new(error));
                self.phase
                    .transition(OperationPhase::Finishing)
                    .map_err(failure)?;
                let result = finalize(lock, record, payload).map_err(failure)?;
                let _ = report.set(result);
                Ok(())
            };
        portable_publish::publish_prepared_generation(
            &self.owner.shared_state,
            &self.lock,
            journal,
            release.dest_existed_empty,
            &self.owner.audit_store,
            PublishHooks {
                store_finalize: Some(&finish),
                ..Default::default()
            },
            release.fault,
        )?;
        report.into_inner().ok_or_else(|| {
            WorkbenchError::precondition(match self.layout {
                StoreLayout::Codex { .. } => "发布完成后缺少便携副本校验报告",
                StoreLayout::Claude => "发布完成后缺少 Claude 便携副本校验报告。",
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Stopped;
    impl ProcessProbe for Stopped {
        fn list_active_process_names(&self) -> Result<Vec<String>, String> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn store_handoff_only_queries_msix_for_related_destinations_and_keeps_all_profile_locks() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let local = root.join("Local");
        let roaming = root.join("Roaming");
        let packages = local.join("Packages");
        std::fs::create_dir_all(&packages).unwrap();
        let family = "Claude_abc1234xyz987";
        let package = packages.join(family).join("LocalCache");
        for dest in [
            local.join("Temp/copy"),
            local.join("Packages-neighbor"),
            roaming.join("Claude-3p/portable"),
        ] {
            let paths = windows_publish_profiles(&local, &roaming, &dest, || {
                panic!("an unrelated portable destination cannot require MSIX discovery")
            })
            .unwrap();
            assert_eq!(
                paths,
                vec![local.join("Claude-3p"), roaming.join("Claude-3p")]
            );
        }
        for dest in [
            root.clone(),
            local.clone(),
            packages.clone(),
            package.join("Local/Claude-3p/portable"),
        ] {
            let paths =
                windows_publish_profiles(&local, &roaming, &dest, || Ok(Some(family.into())))
                    .unwrap();
            assert_eq!(
                paths,
                vec![
                    local.join("Claude-3p"),
                    package.join("Local/Claude-3p"),
                    roaming.join("Claude-3p"),
                    package.join("Roaming/Claude-3p"),
                ]
            );
            assert_eq!(
                windows_publish_profiles(&local, &roaming, &dest, || Err(
                    WorkbenchError::precondition("unverified")
                ))
                .unwrap_err()
                .message,
                "unverified"
            );
        }
    }

    #[test]
    fn store_clones_pin_distinct_layouts_before_rename_and_recover_without_publishing() {
        use std::fs;
        for layout in [StoreLayout::Codex { read_only: true }, StoreLayout::Claude] {
            let tmp = tempfile::tempdir().unwrap();
            let base = tmp.path().canonicalize().unwrap();
            let package = base.join("store");
            let payload = package.join("app");
            let destination = base.join("copy");
            fs::create_dir_all(payload.join("resources")).unwrap();
            fs::write(package.join("AppxManifest.xml"), b"manifest").unwrap();
            fs::write(payload.join("resources/app.asar"), b"archive").unwrap();
            let guard = crate::path_guard::PathGuard::empty();
            guard.allow_root(&base).unwrap();
            let owner = OperationCoordinator::new(
                tx_engine::SharedStateRoot::with_base_dir(base.join("state")),
                guard,
                crate::audit_store::AuditStore::open(base.join("audit.jsonl")),
                crate::default_flavor_id(),
            );
            let tx = "store-layout-test";
            let publisher = StorePortablePublisher::open(
                &owner,
                layout,
                &package,
                &destination,
                "test-clone",
                tx,
                &Stopped,
            )
            .unwrap();
            let flat = matches!(layout, StoreLayout::Codex { .. });
            let file_count = if flat { 1 } else { 2 };
            let relative = if flat {
                "resources/app.asar"
            } else {
                "app/resources/app.asar"
            };
            let hash = tx_engine::sha256_hex(b"archive");
            let plan = StoreRelease {
                package: &package,
                payload: &payload,
                version: "1.0".into(),
                asar_sha256: hash.clone(),
                header_sha256: tx_engine::sha256_hex(b"header"),
                exe_sha256: tx_engine::sha256_hex(b"exe"),
                unpacked_tree_digest: None,
                credential: None,
                previous_fingerprint: None,
                dest_existed_empty: false,
                fault: DirPublishFault::AfterStagingBeforeSwap,
            };
            let failed: Result<(), _> = publisher.publish(
                plan,
                None,
                |snapshot| {
                    assert_eq!(snapshot.len(), file_count);
                    assert_eq!(snapshot[Path::new(relative)], hash);
                    Ok(())
                },
                |stage| {
                    assert_eq!(fs::read(stage.join(relative)).unwrap(), b"archive");
                    assert_eq!(stage.join("AppxManifest.xml").exists(), !flat);
                    Ok(())
                },
                |_, _, _| panic!("a staging failure cannot register an installation"),
            );
            assert!(failed
                .unwrap_err()
                .to_string()
                .contains("AfterStagingBeforeSwap"));
            let marker = publisher.lock.install_state_dir().join("dir-publish.json");
            let record = DirPublishJournal::decode(&fs::read(&marker).unwrap()).unwrap();
            assert_eq!(record.install_id, publisher.install_id());
            assert_eq!(record.phase, DirPublishPhase::Staging);
            assert_eq!(record.artifact_sha256, hash);
            let stage = Path::new(&record.staging_dir);
            assert_eq!(
                record.expected_new_fingerprint,
                Some(installer::compute_dir_tree_fingerprint(stage).unwrap())
            );
            let Some(PublishKind::StoreClone { provenance_payload }) = record.publish_kind else {
                panic!("expected store clone")
            };
            assert_eq!(provenance_payload.copied_file_count, file_count);
            match layout {
                StoreLayout::Codex { .. } => assert!(owner
                    .recover_directory_generation(&publisher.lock)
                    .unwrap()
                    .1
                    .is_none()),
                StoreLayout::Claude => assert!(owner
                    .recover_claude_publish(&publisher.lock)
                    .unwrap()
                    .is_none()),
            }
            assert!(!marker.exists() && !stage.exists() && !destination.exists());
            assert!(owner.audit_store.list().unwrap().is_empty());
        }
    }

    #[test]
    fn codex_flattens_the_payload_and_claude_preserves_the_package_boundary() {
        let package = Path::new("package");
        let payload = package.join("app");
        for read_only in [true, false] {
            let layout = StoreLayout::Codex { read_only };
            assert_eq!(layout.copy_root(package, &payload), payload);
            assert_eq!(layout.store_source(), read_only);
            assert_eq!(layout.app(), "codex");
        }
        assert_eq!(StoreLayout::Claude.copy_root(package, &payload), package);
        assert!(StoreLayout::Claude.store_source());
        assert_eq!(StoreLayout::Claude.app(), "claude");
        assert_eq!(StoreLayout::Claude.copy_root(package, package), package);
    }
}
