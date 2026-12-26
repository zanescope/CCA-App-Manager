//! Publish a new, user-scoped App plugin directory from the native portal exporter.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum AntigravityAppPluginInstallResult {
    Installed,
    AlreadyExists,
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
use super::{fs, OperationCoordinator, OperationPhase, Path, WorkbenchError};
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
use crate::ErrorCode;
#[cfg(windows)]
use std::io::ErrorKind;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
use std::io::Read;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn validate_package_name(name: &str) -> Result<(), WorkbenchError> {
    if !name.strip_prefix("cca-portal-").is_some_and(|id| {
        id.len() == 24 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    }) {
        return Err(WorkbenchError::precondition("插件标识无效。"));
    }
    Ok(())
}

#[cfg(windows)]
fn real_directory(path: &Path) -> Result<bool, WorkbenchError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !fs_guard::metadata_is_link(&meta) => Ok(true),
        Ok(_) => Err(WorkbenchError::new(
            ErrorCode::UnsafePath,
            "Antigravity 插件目录须为当前用户下的普通目录。",
        )),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

#[cfg(windows)]
fn pin_directory(path: &Path) -> Result<fs::File, WorkbenchError> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    // Omit delete sharing to keep this directory in place until publication completes.
    let handle = fs::OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = handle.metadata()?;
    if !meta.is_dir() || fs_guard::metadata_is_link(&meta) {
        return Err(WorkbenchError::new(
            ErrorCode::UnsafePath,
            "Antigravity 插件目录须为当前用户下的普通目录。",
        ));
    }
    Ok(handle)
}

#[cfg(windows)]
fn manifest_name(path: &Path) -> Option<String> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    read_manifest_name(file)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn read_manifest_name(file: fs::File) -> Option<String> {
    #[derive(Deserialize)]
    struct Manifest {
        name: String,
    }

    // The built-in manifests are small. Bound inspection of other installed packages.
    const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file()
        || fs_guard::metadata_is_link(&metadata)
        || metadata.len() > MAX_MANIFEST_BYTES
    {
        return None;
    }
    serde_json::from_reader::<_, Manifest>(file.take(MAX_MANIFEST_BYTES))
        .ok()
        .map(|manifest| manifest.name)
}

#[cfg(windows)]
fn plugin_already_present(
    plugins: &Path,
    destination: &Path,
    name: &str,
) -> Result<bool, WorkbenchError> {
    match fs::symlink_metadata(destination) {
        Ok(_) => return Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    // A manual ZIP installation can use the extracted folder name instead of the manifest id.
    for entry in fs::read_dir(plugins)? {
        let path = entry?.path();
        let Ok(_pin) = pin_directory(&path) else {
            continue;
        };
        let manifest_dir = path.join(".antigravity-plugin");
        if manifest_name(&path.join("plugin.json")).as_deref() == Some(name) {
            return Ok(true);
        }
        if pin_directory(&manifest_dir).is_ok_and(|_manifest_pin| {
            manifest_name(&manifest_dir.join("plugin.json")).as_deref() == Some(name)
        }) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(windows)]
impl OperationCoordinator {
    /// `home` comes from the desktop, and both package inputs come from its native exporter.
    pub fn install_antigravity_app_plugin(
        &self,
        home: &Path,
        name: &str,
        archive: &[u8],
    ) -> Result<AntigravityAppPluginInstallResult, WorkbenchError> {
        use AntigravityAppPluginInstallResult::{AlreadyExists, Installed};

        validate_package_name(name)?;
        let home = tx_engine::checked_path(home)?;
        if !real_directory(&home)? {
            return Err(WorkbenchError::precondition("无法定位当前用户目录。"));
        }
        let _home = pin_directory(&home)?;
        let gemini = home.join(".gemini");
        let config = gemini.join("config");
        let plugins = config.join("plugins");
        let directories = [&gemini, &config, &plugins];
        for directory in directories {
            real_directory(directory)?;
        }

        let tx_id = tx_engine::next_tx_id("agy-plugin");
        let phase = self.operation_tracker.try_enter(
            "安装 Antigravity App 插件",
            &tx_id,
            OperationPhase::Preparing,
        )?;
        phase.checkpoint()?;
        let _lock = self.shared_state.try_acquire_lock(
            &plugins,
            &self.flavor_id,
            &tx_id,
            "antigravity-app-plugin-install",
        )?;
        let mut pinned_directories = Vec::with_capacity(directories.len());
        for directory in directories {
            if !real_directory(directory)? {
                match fs::create_dir(directory) {
                    Ok(()) => (),
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
                    Err(e) => return Err(e.into()),
                }
            }
            pinned_directories.push(pin_directory(directory)?);
        }
        let destination = plugins.join(name);
        if plugin_already_present(&plugins, &destination, name)? {
            return Ok(AlreadyExists);
        }

        // Stage beside the plugin directory on the same volume, outside the host's scanner.
        let staged = tempfile::Builder::new()
            .prefix(".cca-plugin-")
            .tempdir_in(&config)?;
        installer::extract_zip_bytes_safely(
            archive,
            staged.path(),
            installer::ExtractLimits::default(),
        )?;
        tx_engine::ensure_tree_has_no_links(staged.path())?;
        if manifest_name(&staged.path().join("plugin.json")).as_deref() != Some(name) {
            return Err(WorkbenchError::precondition("插件清单与目标名称不匹配。"));
        }
        if !real_directory(&gemini)? || !real_directory(&config)? || !real_directory(&plugins)? {
            return Err(WorkbenchError::precondition("插件目录已变更。"));
        }
        if plugin_already_present(&plugins, &destination, name)? {
            return Ok(AlreadyExists);
        }
        phase.transition(OperationPhase::Committing)?;
        match tx_engine::publish_new(staged.path(), &destination) {
            Ok(()) => Ok(Installed),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(AlreadyExists),
            Err(e) => Err(e.into()),
        }
    }
}

#[cfg(all(test, any(windows, target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use crate::{audit_store::AuditStore, path_guard::PathGuard, SharedStateRoot};
    use std::sync::Barrier;

    const NAME: &str = "cca-portal-0123456789abcdef01234567";

    fn coordinator(root: &Path) -> OperationCoordinator {
        OperationCoordinator::new(
            SharedStateRoot::with_base_dir(root.join("state")),
            PathGuard::empty(),
            AuditStore::open(root.join("audit.jsonl")),
            "fixture",
        )
    }

    fn package(name: &str) -> Vec<u8> {
        let manifest = serde_json::json!({"name": name, "version": "0.1.0"});
        installer::build_zip_from_files(
            &[
                ("plugin.json".into(), manifest.to_string().into_bytes()),
                ("skills/portal/SKILL.md".into(), b"public fixture".to_vec()),
            ]
            .into(),
        )
        .unwrap()
    }

    #[test]
    fn failed_or_mismatched_packages_leave_no_install_or_visible_staging() {
        let home = tempfile::tempdir().unwrap();
        let coordinator = coordinator(home.path());
        for archive in [b"not a zip".to_vec(), package("different-plugin")] {
            assert!(coordinator
                .install_antigravity_app_plugin(home.path(), NAME, &archive)
                .is_err());
            let config = home.path().join(".gemini/config");
            assert_eq!(fs::read_dir(&config).unwrap().count(), 1);
            assert_eq!(fs::read_dir(config.join("plugins")).unwrap().count(), 0);
        }
    }

    #[test]
    fn concurrent_install_publishes_once_and_retries_preserve_existing_bytes() {
        use AntigravityAppPluginInstallResult::{AlreadyExists, Installed};
        let home = tempfile::tempdir().unwrap();
        let from_a = coordinator(home.path());
        let from_b = coordinator(home.path());
        let bytes = package(NAME);
        let start = Barrier::new(2);
        let results = std::thread::scope(|thread| {
            let one = thread.spawn(|| {
                start.wait();
                from_a.install_antigravity_app_plugin(home.path(), NAME, &bytes)
            });
            start.wait();
            let two = from_b.install_antigravity_app_plugin(home.path(), NAME, &bytes);
            [one.join().unwrap(), two]
        });
        assert_eq!(
            results
                .iter()
                .filter(|result| matches!(result, Ok(Installed)))
                .count(),
            1
        );
        for result in results {
            assert!(
                matches!(
                    result,
                    Ok(Installed | AlreadyExists)
                        | Err(WorkbenchError {
                            code: ErrorCode::OperationBusy,
                            ..
                        })
                ),
                "{result:?}"
            );
        }
        let config = home.path().join(".gemini/config");
        assert_eq!(fs::read_dir(&config).unwrap().count(), 1);
        let destination = config.join("plugins").join(NAME);
        assert_eq!(
            fs::read(destination.join("skills/portal/SKILL.md")).unwrap(),
            b"public fixture"
        );
        let manifest = destination.join("plugin.json");
        fs::write(&manifest, b"user-owned contents").unwrap();
        assert_eq!(
            from_a
                .install_antigravity_app_plugin(home.path(), NAME, &bytes)
                .unwrap(),
            AlreadyExists
        );
        assert_eq!(fs::read(manifest).unwrap(), b"user-owned contents");
    }

    #[test]
    fn manual_install_with_a_renamed_folder_is_detected_by_manifest_name() {
        use AntigravityAppPluginInstallResult::AlreadyExists;
        for (folder, manifest) in [
            (format!("{NAME}-antigravity"), "plugin.json"),
            (
                "custom-folder-name".into(),
                ".antigravity-plugin/plugin.json",
            ),
        ] {
            let home = tempfile::tempdir().unwrap();
            let plugins = home.path().join(".gemini/config/plugins");
            let existing = plugins.join(folder).join(manifest);
            fs::create_dir_all(existing.parent().unwrap()).unwrap();
            let original = serde_json::json!({ "name": NAME, "version": "0.9.0" }).to_string();
            fs::write(&existing, &original).unwrap();
            let result = coordinator(home.path())
                .install_antigravity_app_plugin(home.path(), NAME, &package(NAME))
                .unwrap();
            assert_eq!(result, AlreadyExists);
            assert!(!plugins.join(NAME).exists());
            assert_eq!(fs::read_to_string(existing).unwrap(), original);
        }
    }

    #[test]
    fn redirected_app_plugin_directory_is_rejected_before_writing_outside_home() {
        let home = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let config = home.path().join(".gemini").join("config");
        fs::create_dir_all(&config).unwrap();
        let plugins = config.join("plugins");
        #[cfg(windows)]
        {
            let result = std::process::Command::new("cmd.exe")
                .args(["/C", "mklink", "/J"])
                .arg(&plugins)
                .arg(outside.path())
                .output()
                .unwrap();
            assert!(result.status.success(), "{:?}", result.stderr);
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), &plugins).unwrap();
        let error = coordinator(home.path())
            .install_antigravity_app_plugin(home.path(), NAME, &package(NAME))
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::UnsafePath);
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
        #[cfg(windows)]
        fs::remove_dir(&plugins).unwrap();
        #[cfg(unix)]
        fs::remove_file(&plugins).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn linked_ancestor_and_occupied_destination_never_redirect_installation() {
        use std::os::unix::fs::symlink;
        let home = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let manager = coordinator(home.path());
        let gemini = home.path().join(".gemini");
        symlink(outside.path(), &gemini).unwrap();
        let install = || manager.install_antigravity_app_plugin(home.path(), NAME, &package(NAME));
        assert_eq!(install().unwrap_err().code, ErrorCode::UnsafePath);
        fs::remove_file(&gemini).unwrap();
        let plugins = gemini.join("config/plugins");
        fs::create_dir_all(&plugins).unwrap();
        let occupied = plugins.join(NAME);
        symlink(outside.path(), &occupied).unwrap();
        assert_eq!(
            install().unwrap(),
            AntigravityAppPluginInstallResult::AlreadyExists
        );
        assert_eq!(fs::read_link(occupied).unwrap(), outside.path());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn pinned_parent_cannot_be_renamed_during_publication() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("plugins");
        let other = root.path().join("moved");
        fs::create_dir(&parent).unwrap();
        let pin = pin_directory(&parent).unwrap();
        assert!(fs::rename(&parent, &other).is_err());
        assert!(!other.exists());
        drop(pin);
        fs::rename(&parent, &other).unwrap();
    }
}
