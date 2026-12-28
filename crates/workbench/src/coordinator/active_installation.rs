//! A switch must not race an already confirmed operation on the previous copy.
use super::OperationCoordinator;
use crate::{path_guard::DetectedRoot, WorkbenchError};
use std::{
    path::Path,
    sync::{RwLock, RwLockReadGuard, RwLockWriteGuard},
};

fn changed() -> WorkbenchError {
    WorkbenchError::precondition("当前安装版本已变化，请刷新并重新确认操作。")
}

fn linux_installer_root(
    root: Option<&Path>,
    expected: Option<&Path>,
    multiple: bool,
) -> Result<(), WorkbenchError> {
    if multiple
        || root.is_some_and(|path| {
            path != Path::new("/opt/Antigravity") && path != Path::new("/usr/share/antigravity")
        })
    {
        return Err(WorkbenchError::precondition(
            "系统安装程序不能指定这份 Antigravity 副本，请仅下载并手动核对安装位置。",
        ));
    }
    if expected.is_some() && expected != root {
        return Err(changed());
    }
    Ok(())
}

impl OperationCoordinator {
    fn selection_lock(&self, client: &str) -> &RwLock<()> {
        &self.selection_locks[match client {
            "claude" | "claude-desktop" => 0,
            "codex" | "codex-desktop" => 1,
            "antigravity" | "antigravity-desktop" => 2,
            _ => 3,
        }]
    }

    pub(super) fn lock_selection_change(
        &self,
        client: &str,
    ) -> Result<RwLockWriteGuard<'_, ()>, WorkbenchError> {
        self.selection_lock(client)
            .try_write()
            .map_err(|_| WorkbenchError::precondition("当前版本正在执行操作，请稍后再切换。"))
    }

    pub fn hold_selection(&self, client: &str) -> Result<RwLockReadGuard<'_, ()>, WorkbenchError> {
        self.selection_lock(client)
            .try_read()
            .map_err(|_| changed())
    }

    // Both full and per-client scans put the selected root before the alternate
    // paths kept for backups and recovery. Never use the highest version here.
    pub fn active_root(&self, app: &str) -> Option<DetectedRoot> {
        self.path_guard
            .snapshot_roots()
            .into_iter()
            .find(|r| r.app == app)
    }

    pub fn require_active_root(
        &self,
        app: &str,
        expected: &Path,
    ) -> Result<DetectedRoot, WorkbenchError> {
        let selected = self.active_root(app).ok_or_else(changed)?;
        let requested = self.path_guard.install_root(expected)?;
        if selected.path != requested.path || requested.app != app || !requested.path.is_dir() {
            return Err(changed());
        }
        Ok(selected)
    }

    pub fn check_plugin_target(&self, app: &str, asar: &Path) -> Result<(), WorkbenchError> {
        let target = self.resolve_install_target_from_asar(app, asar)?;
        let root = self.require_active_root(app, &target.install_root)?;
        if root.read_only {
            return Err(WorkbenchError::precondition(
                "系统安装目录只读，请先切换到可写副本。",
            ));
        }
        Ok(())
    }

    /// Validate the physical host, not the manager's build target. Deployment
    /// is separate from the archive transaction, so fail before creating the
    /// content-addressed plugin directory on an incompatible installation.
    pub fn validate_portal_native(
        &self,
        app: &str,
        asar: &Path,
        bytes: &[u8],
    ) -> Result<(), WorkbenchError> {
        let target = self.resolve_install_target_from_asar(app, asar)?;
        let root = self.require_active_root(app, &target.install_root)?;
        let invalid = || {
            WorkbenchError::precondition("客户端归档或主程序完整性无法确认，已停止安装配置插件。")
        };
        if root.read_only
            || self.path_guard.validate_allowed(asar)?
                != self.path_guard.validate_allowed(&target.primary_asar)?
        {
            return Err(invalid());
        }
        let image = match app {
            "codex" | "claude" => target.exe_path.clone().ok_or_else(invalid)?,
            "antigravity" => target.install_root.join("Antigravity.exe"),
            _ => return Err(invalid()),
        };
        let image = self.path_guard.validate_allowed(&image)?;
        if !image.starts_with(self.path_guard.validate_allowed(&target.install_root)?) {
            return Err(invalid());
        }
        let mut host = std::fs::File::open(&image)?;
        binary_inspect::verify_addon(&mut host, bytes).map_err(|_| {
            WorkbenchError::precondition("客户端主程序与插件模块的 Windows 架构不匹配或无法识别。")
        })?;
        let enforced = binary_inspect::embedded_integrity(&mut host).map_err(|_| invalid())?;
        if app == "antigravity" && enforced == Some(true) {
            return Err(WorkbenchError::precondition(
                "该安装包启用了归档完整性校验，无法安全安装配置插件。",
            ));
        }
        for archive in std::iter::once(&target.primary_asar).chain(target.secondary_asar.iter()) {
            let header = asar_core::open_header(archive).map_err(|_| invalid())?;
            if app != "antigravity" {
                let name = archive
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or_else(invalid)?;
                let embedded = asar_core::integrity::read_embedded_asar_hash_file(&image, name)
                    .map_err(|_| invalid())?;
                if !embedded.eq_ignore_ascii_case(&header.header_sha256()) {
                    return Err(invalid());
                }
            }
        }
        // Codex already ran the policy-bound sidebar preview, including
        // its stock restoration path for legacy markers.
        match app {
            "claude" => {
                adapter_claude::portal_patch::probe_plugin(asar)?;
            }
            "antigravity" => {
                adapter_antigravity::portal_patch::probe_plugin(asar)?;
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn check_linux_installer_target(
        &self,
        client: &str,
        expected: Option<&Path>,
    ) -> Result<(), WorkbenchError> {
        if !cfg!(target_os = "linux") || client != "antigravity" {
            return Ok(());
        }
        let (first, others) = adapter_antigravity::detect_antigravity_installations();
        let root = first.install_root.as_deref().map(Path::new);
        if first.detected != root.is_some() {
            return Err(changed());
        }
        linux_installer_root(root, expected, !others.is_empty())
    }

    pub fn check_update_target(
        &self,
        app: &str,
        expected: Option<&str>,
        portable: bool,
    ) -> Result<(), WorkbenchError> {
        let name = app.strip_suffix("-desktop").unwrap_or(app);
        if !cfg!(windows) {
            return self.check_linux_installer_target(name, expected.map(Path::new));
        }
        if name == "antigravity"
            && !adapter_antigravity::detect_antigravity_installations()
                .1
                .is_empty()
        {
            return Err(WorkbenchError::precondition(
                "检测到多份 Antigravity，官方安装程序不能指定安装目录，请仅下载并手动选择目标。",
            ));
        }
        let Some(expected) = expected else {
            return Ok(());
        };
        let active = self.require_active_root(name, Path::new(expected))?;
        let report = crate::scan::scan_all_apps_discovery_only(self)?;
        let (root, kind) = match name {
            "codex" => (report.codex.install_root, report.codex.install_kind),
            "claude" => (report.claude.install_root, report.claude.install_kind),
            "antigravity" => (
                report.antigravity.install_root,
                report.antigravity.install_kind,
            ),
            _ => return Err(changed()),
        };
        let valid_kind = if portable {
            kind == "portable"
        } else {
            match name {
                "codex" => kind == "msix-store",
                "claude" => kind == "official-installer",
                _ => kind.starts_with("windows-"),
            }
        };
        if !valid_kind
            || self
                .require_active_root(name, Path::new(root.as_deref().ok_or_else(changed)?))?
                .path
                != active.path
        {
            return Err(changed());
        }
        Ok(())
    }
}

#[cfg(test)]
mod linux_installer_tests {
    use super::*;

    #[test]
    fn package_manager_accepts_first_install_or_one_matching_system_copy_only() {
        let opt = Path::new("/opt/Antigravity");
        let share = Path::new("/usr/share/antigravity");
        let user = Path::new("/home/fixture/.local/share/Antigravity");
        assert!(linux_installer_root(None, None, false).is_ok());
        for root in [opt, share] {
            assert!(linux_installer_root(Some(root), Some(root), false).is_ok());
            assert!(linux_installer_root(Some(root), None, false).is_ok());
            assert!(linux_installer_root(Some(root), Some(root), true).is_err());
        }
        assert!(linux_installer_root(Some(user), Some(user), false).is_err());
        assert!(linux_installer_root(Some(user), None, false).is_err());
        assert!(linux_installer_root(Some(opt), Some(share), false).is_err());
        assert!(linux_installer_root(None, Some(opt), false).is_err());
    }
}
