//! Persist only the user's choices. A saved preference can never supply a file path,
//! executable, endpoint, credential or unverified locale to the recovery worker.
use super::*;
use serde::de::DeserializeOwned;
use std::fs::{self, OpenOptions};

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct Settings {
    pub auto_restore: bool,
    pub sync_enabled: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            auto_restore: true,
            sync_enabled: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Language {
    pub version: String,
    pub locale: PackLocale,
    pub brand: BrandTitleMode,
    pub patch_config: bool,
    pub manifest: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Plugin {
    pub version: String,
    pub revision: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Intent {
    pub language: Option<Language>,
    // Older installations record the version alone. Never infer a pack or
    // persist the original user-controlled import path.
    pub custom_language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_snapshot: Option<CustomSnapshot>,
    pub plugin: Option<Plugin>,
}

impl Intent {
    pub(super) fn forget_language(&mut self) {
        self.language = None;
        self.custom_language = None;
        self.custom_snapshot = None;
    }

    pub(super) fn has_language_on(&self, version: &str) -> bool {
        self.custom_language.as_deref() == Some(version)
            || self
                .language
                .as_ref()
                .is_some_and(|choice| choice.version == version)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CustomSnapshot {
    pub(super) sha256: String,
    pub(super) locale: PackLocale,
    pub(super) brand: BrandTitleMode,
    pub(super) patch_config: bool,
}

fn folder(coordinator: &OperationCoordinator) -> PathBuf {
    coordinator
        .shared_state
        .base_dir()
        .join("client-compatibility")
        .join(crate::flavor_state_id(&coordinator.flavor_id))
}

// Squirrel replaces its versioned Claude directory on upgrades. Only canonical
// numeric app-X.Y.Z directories in the same installation family share intent.
fn family<'a>(app: &str, root: &'a Path) -> &'a Path {
    if app == "claude" {
        if let Some(version) = root
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix("app-"))
        {
            if version.contains('.')
                && version
                    .split('.')
                    .all(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
            {
                return root.parent().unwrap_or(root);
            }
        }
    }
    root
}

pub(super) fn key(
    coordinator: &OperationCoordinator,
    target: &InstallTargetFiles,
) -> Result<PathBuf, WorkbenchError> {
    root_key(
        coordinator,
        &target.app,
        &fs::canonicalize(&target.install_root)?,
    )
}

pub(super) fn root_key(
    coordinator: &OperationCoordinator,
    app: &str,
    path: &Path,
) -> Result<PathBuf, WorkbenchError> {
    let root = tx_engine::checked_path(path)?;
    let root = family(app, &root);
    let (_, id) = tx_engine::canonical_install_root_id(root)?;
    Ok(folder(coordinator).join(format!("{app}-{id}.json")))
}

pub(super) fn read<T: DeserializeOwned + Default>(path: &Path) -> Result<T, WorkbenchError> {
    validate_path(path)?;
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(e) => return Err(e.into()),
    };
    if !meta.is_file() || meta.len() > 8192 || fs_guard::is_redirect(path, &meta)? {
        return Err(WorkbenchError::precondition(
            "兼容性设置文件异常，请检查本地状态。",
        ));
    }
    serde_json::from_slice(&fs::read(path)?)
        .map_err(|_| WorkbenchError::precondition("兼容性记录损坏，已暂停自动恢复。"))
}

fn validate_path(path: &Path) -> Result<(), WorkbenchError> {
    // Check both the channel and its shared parent before creating or reading
    // anything. An existing leaf alone does not rule out a reparse point above it.
    for component in path.ancestors().take(3) {
        tx_engine::checked_path(component)?;
    }
    Ok(())
}

pub(super) fn update<T: DeserializeOwned + Serialize + Default + PartialEq + Clone>(
    path: &Path,
    change: impl FnOnce(&mut T),
) -> Result<T, WorkbenchError> {
    try_update(path, |value| {
        change(value);
        Ok(())
    })
}

pub(super) fn try_update<T: DeserializeOwned + Serialize + Default + PartialEq + Clone>(
    path: &Path,
    change: impl FnOnce(&mut T) -> Result<(), WorkbenchError>,
) -> Result<T, WorkbenchError> {
    let dir = path
        .parent()
        .ok_or_else(|| WorkbenchError::precondition("兼容性目录无效。"))?;
    validate_path(path)?;
    tx_engine::create_synced_directories(dir)?;
    if fs_guard::is_symlink_or_reparse(dir)? {
        return Err(WorkbenchError::precondition("兼容性目录不能是链接。"));
    }
    let lock_path = path.with_extension("lock");
    tx_engine::checked_path(&lock_path)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)?;
    file.try_lock()
        .map_err(|_| WorkbenchError::new(ErrorCode::OperationBusy, "正在保存兼容性设置。"))?;
    let previous: T = read(path)?;
    let mut next = previous.clone();
    change(&mut next)?;
    if next != previous || !path.is_file() {
        // Match write_atomic_json's exact encoding (including indentation).
        // The legacy reader also accepts a file of exactly 8192 bytes.
        if serde_json::to_vec_pretty(&next)
            .map_err(|_| WorkbenchError::precondition("兼容性记录无法序列化。"))?
            .len()
            >= 8192
        {
            return Err(WorkbenchError::precondition(
                "兼容性记录必须小于 8192 字节，已保留原记录。",
            ));
        }
        tx_engine::write_atomic_json(path, &next, &tx_engine::next_tx_id("compat"))?;
    }
    Ok(next)
}

pub(super) fn settings(
    coordinator: &OperationCoordinator,
    auto_restore: Option<bool>,
    sync_enabled: Option<bool>,
) -> Result<Settings, WorkbenchError> {
    let path = folder(coordinator).join("preferences.json");
    if auto_restore.is_none() && sync_enabled.is_none() {
        return read(&path);
    }
    update(&path, |s: &mut Settings| {
        if let Some(enabled) = auto_restore {
            s.auto_restore = enabled;
        }
        if let Some(enabled) = sync_enabled {
            s.sync_enabled = enabled;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writing_at_or_over_the_legacy_limit_preserves_the_last_readable_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().canonicalize().unwrap().join("intent.json");
        let legacy = include_bytes!("../../../../tests/fixtures/intent-v1.json");
        fs::write(&path, legacy).unwrap();
        let original: Intent = read(&path).unwrap();
        assert_eq!(original.language.as_ref().unwrap().locale, PackLocale::ZhHk);
        assert_eq!(original.plugin.as_ref().unwrap().revision, 9);
        let mut candidate = original.clone();
        candidate.plugin.as_mut().unwrap().version.clear();
        let overhead = serde_json::to_vec_pretty(&candidate).unwrap().len();
        for size in [8192, 8193] {
            candidate.plugin.as_mut().unwrap().version = "x".repeat(size - overhead);
            assert!(update(&path, |next: &mut Intent| *next = candidate.clone()).is_err());
            assert_eq!(fs::read(&path).unwrap(), legacy);
        }
        candidate.plugin.as_mut().unwrap().version = "x".repeat(8191 - overhead);
        update(&path, |next: &mut Intent| *next = candidate.clone()).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().len(), 8191);
        assert_eq!(read::<Intent>(&path).unwrap(), candidate);
    }

    #[test]
    fn only_versioned_claude_siblings_share_user_choices() {
        let root = Path::new("demo/app-19.1.3");
        assert_eq!(family("claude", root), Path::new("demo"));
        assert_eq!(family("codex", root), root);
        for name in ["app-19.beta", "app-20", "app-1..0", "portable"] {
            let custom = Path::new(name);
            assert_eq!(family("claude", custom), custom);
        }
    }
}
