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

    pub fn check_update_target(
        &self,
        app: &str,
        expected: Option<&str>,
        portable: bool,
    ) -> Result<(), WorkbenchError> {
        if !cfg!(windows) {
            return Ok(());
        }
        let name = app.strip_suffix("-desktop").unwrap_or(app);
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
