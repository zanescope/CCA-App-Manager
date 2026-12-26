//! Filesystem write allowlist (`PathGuard`) preventing path traversal or arbitrary host writes.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use crate::{ErrorCode, WorkbenchError};
use electron_state::InstallTargetFiles;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

/// Commands stored by other clients must still work after this process exits.
/// Check the launch path itself. Never try to guess a different installed copy.
#[cfg(target_os = "macos")]
pub fn require_persistent_manager_path(exe: &Path) -> Result<(), WorkbenchError> {
    let translocated = exe.ancestors().any(|dir| {
        dir.ends_with("d")
            && dir.parent().is_some_and(|id| {
                id.parent()
                    .is_some_and(|root| root.ends_with("AppTranslocation"))
                    && id
                        .file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|s| uuid::Uuid::parse_str(s).is_ok())
            })
    });
    // Our Finder installer has an Applications drop target on a read-only volume.
    // A normal installation on a writable external disk remains supported.
    let installer = exe.ancestors().any(|dir| {
        dir.parent() == Some(Path::new("/Volumes"))
            && std::fs::read_link(dir.join("Applications"))
                .is_ok_and(|link| link == Path::new("/Applications"))
            && rustix::fs::statvfs(dir)
                .map(|stat| stat.f_flag.contains(rustix::fs::StatVfsMountFlags::RDONLY))
                .unwrap_or(true)
    });
    if translocated || installer {
        return Err(WorkbenchError::precondition(
            "工作台正在临时位置运行，退出后此入口可能失效。请退出工作台，用访达将它移到「应用程序」文件夹，从那里打开后重试。",
        ));
    }
    Ok(())
}

#[derive(Clone)]
pub struct DetectedRoot {
    pub app: String,
    pub path: PathBuf,
    pub read_only: bool,
}

#[derive(Default)]
struct ScanInventory {
    roots: Vec<DetectedRoot>,
    targets: Vec<InstallTargetFiles>,
}

pub struct PathGuard {
    allowed_roots: Mutex<Vec<PathBuf>>,
    installations: Mutex<ScanInventory>,
}

impl Default for PathGuard {
    fn default() -> Self {
        Self::new()
    }
}

fn normalize_for_prefix(path: &Path) -> Result<PathBuf, WorkbenchError> {
    if path.as_os_str().is_empty() {
        return Err(WorkbenchError::new(ErrorCode::UnsafePath, "路径不能为空"));
    }
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                format!("拒绝包含上级跳转(..)的不安全路径: {}", path.display()),
            ));
        }
    }

    if path.exists() {
        return path.canonicalize().map_err(|e| {
            WorkbenchError::from(e).context(format!("无法规范化路径 {}", path.display()))
        });
    }

    let mut missing_tail = Vec::new();
    let mut cursor = path.to_path_buf();
    while !cursor.try_exists()? {
        if std::fs::symlink_metadata(&cursor).is_ok() {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                format!("路径包含无法解析的链接: {}", cursor.display()),
            ));
        }
        let Some(name) = cursor.file_name() else {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                format!("目标路径的上级目录不存在: {}", path.display()),
            ));
        };
        missing_tail.push(name.to_os_string());
        let Some(parent) = cursor.parent() else {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                format!("无法解析目标路径父目录: {}", path.display()),
            ));
        };
        cursor = parent.to_path_buf();
    }

    let mut base = cursor.canonicalize().map_err(|e| {
        WorkbenchError::from(e).context(format!("无法规范化父目录 {}", cursor.display()))
    })?;
    for seg in missing_tail.into_iter().rev() {
        base.push(seg);
    }
    Ok(base)
}

impl PathGuard {
    pub fn new() -> Self {
        let guard = Self::empty();
        guard.register_default_user_roots();
        guard
    }

    /// Empty PathGuard with zero pre-populated host directories (useful for isolated tests).
    pub fn empty() -> Self {
        Self {
            allowed_roots: Mutex::new(Vec::new()),
            installations: Mutex::default(),
        }
    }

    fn register_default_user_roots(&self) {
        if let Ok(codex_home) = std::env::var("CODEX_HOME") {
            let trimmed = codex_home.trim();
            if !trimmed.is_empty() {
                let _ = self.allow_root(&PathBuf::from(trimmed));
            }
        }
        if let Some(user) = directories::UserDirs::new() {
            let home = user.home_dir();
            let _ = self.allow_root(&home.join(".codex"));
            let _ = self.allow_root(&home.join(".claude"));
        }
        if let Some(base) = directories::BaseDirs::new() {
            let _ = self.allow_root(&base.data_local_dir().join("CCA-App-Manager"));
            let _ = self.allow_root(&base.data_dir().join("Antigravity"));
            let _ = self.allow_root(&base.data_dir().join("Antigravity IDE"));
        }
    }

    pub fn allow_root(&self, root: &Path) -> Result<PathBuf, WorkbenchError> {
        let normalized = normalize_for_prefix(root)?;
        let mut roots = self
            .allowed_roots
            .lock()
            .map_err(|_| WorkbenchError::unknown("PathGuard 锁异常"))?;
        if !roots.contains(&normalized) {
            roots.push(normalized.clone());
        }
        Ok(normalized)
    }

    /// Only native detectors supply this snapshot. A new scan replaces stale identities.
    pub fn set_detected_installations(
        &self,
        targets: Vec<InstallTargetFiles>,
    ) -> Result<(), WorkbenchError> {
        let roots = targets
            .iter()
            .map(|t| DetectedRoot {
                app: t.app.clone(),
                path: t.install_root.clone(),
                read_only: false,
            })
            .collect();
        self.set_scan(roots, targets)
    }

    pub fn set_scan(
        &self,
        roots: Vec<DetectedRoot>,
        targets: Vec<InstallTargetFiles>,
    ) -> Result<(), WorkbenchError> {
        let mut inventory = self
            .installations
            .lock()
            .map_err(|_| WorkbenchError::unknown("安装目录清单锁异常"))?;
        *inventory = ScanInventory::default();
        *inventory = Self::normalized_scan(roots, targets)?;
        Ok(())
    }

    /// Replace only the native detector's inventory for one client. Revoke
    /// stale bindings even when the new scan fails validation.
    pub(crate) fn set_app_scan(
        &self,
        app: &str,
        roots: Vec<DetectedRoot>,
        targets: Vec<InstallTargetFiles>,
    ) -> Result<(), WorkbenchError> {
        let mut inventory = self
            .installations
            .lock()
            .map_err(|_| WorkbenchError::unknown("安装目录清单锁异常"))?;
        inventory.roots.retain(|r| r.app != app);
        inventory.targets.retain(|t| t.app != app);
        if roots.iter().any(|r| r.app != app) || targets.iter().any(|t| t.app != app) {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "安装目录清单中包含其他客户端",
            ));
        }
        let next = Self::normalized_scan(roots, targets)?;
        // Check both directions under the same lock as publication. An
        // earlier portable-path preflight may race another client's scan.
        for root in &next.roots {
            if inventory.roots.iter().chain(&next.roots).any(|other| {
                root.read_only != other.read_only
                    && (root.path.starts_with(&other.path) || other.path.starts_with(&root.path))
            }) {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    "目标目录与只读商店安装目录重叠，已拒绝写入。",
                ));
            }
        }
        inventory.roots.extend(next.roots);
        inventory.targets.extend(next.targets);
        Ok(())
    }

    fn normalized_scan(
        mut roots: Vec<DetectedRoot>,
        mut targets: Vec<InstallTargetFiles>,
    ) -> Result<ScanInventory, WorkbenchError> {
        for root in &mut roots {
            root.path = normalize_for_prefix(&root.path)?;
        }
        for target in &mut targets {
            target.install_root = normalize_for_prefix(&target.install_root)?;
            if !roots
                .iter()
                .any(|r| r.app == target.app && r.path == target.install_root)
            {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    "此资源包没有对应的安装目录",
                ));
            }
            for path in std::iter::once(&mut target.primary_asar)
                .chain(target.secondary_asar.iter_mut())
                .chain(target.exe_path.iter_mut())
            {
                *path = normalize_for_prefix(path)?;
                if !path.starts_with(&target.install_root) {
                    return Err(WorkbenchError::new(
                        ErrorCode::UnsafePath,
                        "检测到的目标文件不属于其安装目录",
                    ));
                }
            }
        }
        Ok(ScanInventory { roots, targets })
    }

    /// Register a newly prepared writable installation (such as a Codex portable copy cloned
    /// inside an already-authorized allowlist root) without discarding other scanned apps.
    pub fn register_writable_installation(
        &self,
        mut target: InstallTargetFiles,
    ) -> Result<(), WorkbenchError> {
        let normalized_root = self.validate_allowed(&target.install_root)?;
        target.install_root = normalized_root.clone();
        for path in std::iter::once(&mut target.primary_asar)
            .chain(target.secondary_asar.iter_mut())
            .chain(target.exe_path.iter_mut())
        {
            *path = normalize_for_prefix(path)?;
            if !path.starts_with(&target.install_root) {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    "目标文件不属于所注册的安装目录",
                ));
            }
        }

        let mut inventory = self
            .installations
            .lock()
            .map_err(|_| WorkbenchError::unknown("安装目录清单锁异常"))?;
        inventory
            .roots
            .retain(|r| !(r.app == target.app && r.path == normalized_root));
        inventory.roots.push(DetectedRoot {
            app: target.app.clone(),
            path: normalized_root.clone(),
            read_only: false,
        });
        inventory
            .targets
            .retain(|t| !(t.app == target.app && t.install_root == normalized_root));
        inventory.targets.push(target);
        Ok(())
    }

    /// Register a newly detected OS-managed read-only installation root (such as an upgraded
    /// WindowsApps Store MSIX package directory) without discarding other scanned apps.
    pub fn register_read_only_root(
        &self,
        app: &str,
        install_root: &Path,
    ) -> Result<PathBuf, WorkbenchError> {
        let normalized_root = normalize_for_prefix(install_root)?;
        let mut inventory = self
            .installations
            .lock()
            .map_err(|_| WorkbenchError::unknown("安装目录清单锁异常"))?;
        inventory
            .roots
            .retain(|r| !(r.app == app && r.path == normalized_root));
        inventory.roots.push(DetectedRoot {
            app: app.to_string(),
            path: normalized_root.clone(),
            read_only: true,
        });
        Ok(normalized_root)
    }

    /// Remove a previously registered installation root (e.g. after a managed uninstall completes).
    pub fn unregister_installation(
        &self,
        app: &str,
        install_root: &Path,
    ) -> Result<(), WorkbenchError> {
        let normalized_root = normalize_for_prefix(install_root)?;
        let mut inventory = self
            .installations
            .lock()
            .map_err(|_| WorkbenchError::unknown("安装目录清单锁异常"))?;
        inventory
            .roots
            .retain(|r| !(r.app == app && r.path == normalized_root));
        inventory
            .targets
            .retain(|t| !(t.app == app && t.install_root == normalized_root));
        Ok(())
    }

    pub fn installation_by_asar(
        &self,
        app: &str,
        asar: &Path,
    ) -> Result<InstallTargetFiles, WorkbenchError> {
        let path = normalize_for_prefix(asar)?;
        self.installations
            .lock()
            .map_err(|_| WorkbenchError::unknown("安装目录清单锁异常"))?
            .targets
            .iter()
            .find(|t| {
                t.app == app && (path == t.primary_asar || t.secondary_asar.as_ref() == Some(&path))
            })
            .cloned()
            .ok_or_else(|| {
                WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    "应用与资源包不匹配，请重新扫描已安装的客户端。",
                )
            })
    }

    pub fn install_root(&self, root: &Path) -> Result<DetectedRoot, WorkbenchError> {
        let normalized = normalize_for_prefix(root)?;
        self.installations
            .lock()
            .map_err(|_| WorkbenchError::unknown("安装目录清单锁异常"))?
            .roots
            .iter()
            .find(|r| r.path == normalized)
            .cloned()
            .ok_or_else(|| {
                WorkbenchError::new(ErrorCode::UnsafePath, "此路径并非已扫描的安装目录。")
            })
    }

    /// Read-only snapshot of all currently scanned/registered installation roots.
    pub fn snapshot_roots(&self) -> Vec<DetectedRoot> {
        self.installations
            .lock()
            .map(|inv| inv.roots.clone())
            .unwrap_or_default()
    }

    /// Look up the scanned/registered `InstallTargetFiles` bound to a specific `(app, install_root)`.
    pub fn installation_by_root(&self, app: &str, root: &Path) -> Option<InstallTargetFiles> {
        let normalized = normalize_for_prefix(root).ok()?;
        self.installations
            .lock()
            .ok()?
            .targets
            .iter()
            .find(|t| t.app == app && t.install_root == normalized)
            .cloned()
    }

    pub fn writable_app(&self, root: &Path) -> Result<String, WorkbenchError> {
        let root = self.install_root(root)?;
        if root.read_only {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "商店安装目录仅供读取，请先创建可写便携副本。",
            ));
        }
        Ok(root.app)
    }

    pub fn validate_allowed(&self, target: &Path) -> Result<PathBuf, WorkbenchError> {
        let normalized = normalize_for_prefix(target)?;
        let roots = self
            .allowed_roots
            .lock()
            .map_err(|_| WorkbenchError::unknown("PathGuard 锁异常"))?;
        let installations = self
            .installations
            .lock()
            .map_err(|_| WorkbenchError::unknown("安装目录清单锁异常"))?;
        if roots.iter().any(|root| normalized.starts_with(root))
            || installations
                .roots
                .iter()
                .any(|t| normalized.starts_with(&t.path))
        {
            Ok(normalized)
        } else {
            Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                format!(
                    "路径不在已授权白名单目录内，已拒绝操作: {}",
                    target.display()
                ),
            ))
        }
    }

    /// For native-selected profile roots as well as explicitly authorized portable destinations.
    pub(crate) fn reject_read_only_overlap(
        &self,
        target: &Path,
    ) -> Result<PathBuf, WorkbenchError> {
        if let Ok(meta) = std::fs::symlink_metadata(target) {
            let is_link = fs_guard::metadata_is_link(&meta);
            if is_link {
                return Err(WorkbenchError::new(
                    ErrorCode::UnsafePath,
                    format!("拒绝写入符号链接或重解析点目录: {}", target.display()),
                ));
            }
        }
        let normalized = normalize_for_prefix(target)?;
        let installations = self
            .installations
            .lock()
            .map_err(|_| WorkbenchError::unknown("安装目录清单锁异常"))?;
        if installations.roots.iter().any(|r| {
            r.read_only && (normalized.starts_with(&r.path) || r.path.starts_with(&normalized))
        }) {
            return Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                "目标目录与只读商店安装目录重叠，已拒绝写入。",
            ));
        }
        Ok(normalized)
    }

    /// Portable destinations also have to lie in the general writable allowlist.
    pub fn validate_writable_destination(&self, target: &Path) -> Result<PathBuf, WorkbenchError> {
        let normalized = self.reject_read_only_overlap(target)?;
        let roots = self
            .allowed_roots
            .lock()
            .map_err(|_| WorkbenchError::unknown("PathGuard 锁异常"))?;
        if roots.iter().any(|root| normalized.starts_with(root)) {
            Ok(normalized)
        } else {
            Err(WorkbenchError::new(
                ErrorCode::UnsafePath,
                format!(
                    "目标便携目录不在已授权可写白名单目录内，已拒绝操作: {}",
                    target.display()
                ),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn installation(app: &str, path: PathBuf) -> (DetectedRoot, InstallTargetFiles) {
        let root = DetectedRoot {
            app: app.into(),
            path: path.clone(),
            read_only: false,
        };
        let files = InstallTargetFiles {
            app: app.into(),
            primary_asar: path.join("resources/app.asar"),
            secondary_asar: None,
            exe_path: Some(path.join("client.exe")),
            install_root: path,
            explicit_app_version: None,
        };
        (root, files)
    }

    #[test]
    fn app_scan_replaces_only_that_clients_roots_and_bindings() {
        let dir = tempfile::tempdir().unwrap();
        let guard = PathGuard::empty();
        let (old, a) = installation("claude", dir.path().join("old"));
        let (other, b) = installation("codex", dir.path().join("codex"));
        let (new, c) = installation("claude", dir.path().join("new"));
        guard
            .set_scan(vec![old.clone(), other], vec![a.clone(), b.clone()])
            .unwrap();
        guard
            .set_app_scan("claude", vec![new.clone()], vec![c.clone()])
            .unwrap();
        assert!(guard.validate_allowed(&old.path).is_err());
        assert!(guard
            .installation_by_asar("claude", &a.primary_asar)
            .is_err());
        assert!(guard
            .installation_by_asar("claude", &c.primary_asar)
            .is_ok());
        assert!(guard.installation_by_asar("codex", &b.primary_asar).is_ok());

        let mut escaped = c;
        escaped.exe_path = Some(dir.path().join("outside.exe"));
        assert!(guard
            .set_app_scan("claude", vec![new.clone()], vec![escaped])
            .is_err());
        assert!(guard.validate_allowed(&new.path).is_err());
        assert!(guard.installation_by_root("claude", &new.path).is_none());
        assert!(guard.installation_by_asar("codex", &b.primary_asar).is_ok());
    }

    #[test]
    fn app_scan_rejects_foreign_entries_and_read_only_overlap() {
        let dir = tempfile::tempdir().unwrap();
        let guard = PathGuard::empty();
        let store = dir.path().join("store/codex");
        guard.register_read_only_root("codex", &store).unwrap();
        let (foreign, files) = installation("codex", dir.path().join("foreign"));
        assert!(guard.set_app_scan("claude", vec![foreign], vec![]).is_err());
        let (local, _) = installation("claude", files.install_root.clone());
        assert!(guard
            .set_app_scan("claude", vec![local], vec![files])
            .is_err());
        for path in [
            store.clone(),
            store.join("nested"),
            dir.path().join("store"),
        ] {
            let (root, target) = installation("claude", path);
            assert!(guard
                .set_app_scan("claude", vec![root], vec![target])
                .is_err());
        }
        assert_eq!(guard.snapshot_roots().len(), 1);
        assert!(guard.install_root(&store).unwrap().read_only);
    }

    #[test]
    fn path_guard_allows_registered_subtree_and_blocks_traversal_and_outside_paths() {
        let dir = std::env::temp_dir().join("cca_m1_path_guard_test");
        let _ = fs::remove_dir_all(&dir);
        let allowed = dir.join("allowed_app");
        let outside = dir.join("outside_secret");
        fs::create_dir_all(allowed.join("resources")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let ok_file = allowed.join("resources").join("app.asar");
        fs::write(&ok_file, b"demo").unwrap();
        let bad_file = outside.join("secret.txt");
        fs::write(&bad_file, b"nope").unwrap();

        let guard = PathGuard::empty();
        guard.allow_root(&allowed).unwrap();

        assert!(guard.validate_allowed(&ok_file).is_ok());
        assert!(guard
            .validate_allowed(&allowed.join("new_sub").join("file.bin"))
            .is_ok());
        assert!(guard.validate_allowed(&bad_file).is_err());
        assert!(guard
            .validate_allowed(&allowed.join("..").join("outside_secret").join("secret.txt"))
            .is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}
