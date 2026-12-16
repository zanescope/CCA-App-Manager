//! Pluggable OS host integration boundary for URL protocol routing, Windows `.lnk` shortcuts,
//! and embedded `LaunchCodex.exe` launcher bytes.
//!
//! Safety design:
//! - `OperationCoordinator::new(...)` defaults to `NoopHostIntegration` so unit/integration tests
//!   NEVER mutate the real host Windows Registry (`HKCU\Software\Classes\*`), real Desktop, or
//!   real Start Menu.
//! - Production desktop builds wire `SystemHostIntegration` explicitly in `AppState::production()`.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::path::{Path, PathBuf};

use tx_engine::SharedStateRoot;

use crate::claude_protocol::{
    clear_or_restore_client_protocol, open_windows_default_apps_settings,
    probe_client_protocol_status, register_client_win32_protocol, ClientProtocolStatus,
};
use crate::shortcut_manager::{
    restore_shortcuts_in_dirs, sync_shortcuts_in_dirs, ShortcutDirs, ShortcutSyncSpec,
};
use crate::WorkbenchError;

#[derive(Debug, Clone)]
pub struct ProtocolSyncRequest {
    pub app: String,
    pub install_root: PathBuf,
    pub target_exe: PathBuf,
    pub icon_exe: PathBuf,
    pub display_name: String,
}

pub trait HostIntegration: Send + Sync {
    fn probe_protocol(&self, app: &str, active_exe: Option<&str>) -> Option<ClientProtocolStatus>;

    fn sync_protocol(
        &self,
        shared: &SharedStateRoot,
        req: &ProtocolSyncRequest,
    ) -> Result<(), WorkbenchError>;

    fn clear_or_restore_protocol(
        &self,
        shared: &SharedStateRoot,
        app: &str,
        removed_root: Option<&Path>,
        fallback: Option<&ProtocolSyncRequest>,
    ) -> Result<(), WorkbenchError>;

    fn open_default_apps_settings(&self) -> Result<(), WorkbenchError>;

    fn sync_shortcuts(
        &self,
        shared: &SharedStateRoot,
        spec: &ShortcutSyncSpec,
    ) -> Result<(), WorkbenchError>;

    fn restore_shortcuts(
        &self,
        shared: &SharedStateRoot,
        app: &str,
        owned_root: Option<&Path>,
    ) -> Result<(), WorkbenchError>;

    fn embedded_codex_launcher_bytes(&self) -> Option<&'static [u8]> {
        None
    }
}

/// Default safe no-op integration used in tests and headless callers.
#[derive(Debug, Default)]
pub struct NoopHostIntegration;

impl HostIntegration for NoopHostIntegration {
    fn probe_protocol(
        &self,
        _app: &str,
        _active_exe: Option<&str>,
    ) -> Option<ClientProtocolStatus> {
        None
    }

    fn sync_protocol(
        &self,
        _shared: &SharedStateRoot,
        _req: &ProtocolSyncRequest,
    ) -> Result<(), WorkbenchError> {
        Ok(())
    }

    fn clear_or_restore_protocol(
        &self,
        _shared: &SharedStateRoot,
        _app: &str,
        _removed_root: Option<&Path>,
        _fallback: Option<&ProtocolSyncRequest>,
    ) -> Result<(), WorkbenchError> {
        Ok(())
    }

    fn open_default_apps_settings(&self) -> Result<(), WorkbenchError> {
        Ok(())
    }

    fn sync_shortcuts(
        &self,
        _shared: &SharedStateRoot,
        _spec: &ShortcutSyncSpec,
    ) -> Result<(), WorkbenchError> {
        Ok(())
    }

    fn restore_shortcuts(
        &self,
        _shared: &SharedStateRoot,
        _app: &str,
        _owned_root: Option<&Path>,
    ) -> Result<(), WorkbenchError> {
        Ok(())
    }
}

/// Real OS host integration wired in production Tauri builds.
#[derive(Debug)]
pub struct SystemHostIntegration {
    embedded_codex_launcher: Option<&'static [u8]>,
}

impl SystemHostIntegration {
    pub fn new(embedded_codex_launcher: Option<&'static [u8]>) -> Self {
        Self {
            embedded_codex_launcher,
        }
    }
}

impl HostIntegration for SystemHostIntegration {
    fn probe_protocol(&self, app: &str, active_exe: Option<&str>) -> Option<ClientProtocolStatus> {
        probe_client_protocol_status(app, active_exe)
    }

    fn sync_protocol(
        &self,
        shared: &SharedStateRoot,
        req: &ProtocolSyncRequest,
    ) -> Result<(), WorkbenchError> {
        register_client_win32_protocol(
            shared,
            &req.app,
            &req.install_root,
            &req.target_exe,
            &req.icon_exe,
            &req.display_name,
        )
    }

    fn clear_or_restore_protocol(
        &self,
        shared: &SharedStateRoot,
        app: &str,
        removed_root: Option<&Path>,
        fallback: Option<&ProtocolSyncRequest>,
    ) -> Result<(), WorkbenchError> {
        if let Some(fb) = fallback {
            self.sync_protocol(shared, fb)
        } else {
            clear_or_restore_client_protocol(shared, app, removed_root)
        }
    }

    fn open_default_apps_settings(&self) -> Result<(), WorkbenchError> {
        open_windows_default_apps_settings()
    }

    fn sync_shortcuts(
        &self,
        shared: &SharedStateRoot,
        spec: &ShortcutSyncSpec,
    ) -> Result<(), WorkbenchError> {
        let dirs = ShortcutDirs::from_system();
        sync_shortcuts_in_dirs(shared, &dirs, spec)
    }

    fn restore_shortcuts(
        &self,
        shared: &SharedStateRoot,
        app: &str,
        owned_root: Option<&Path>,
    ) -> Result<(), WorkbenchError> {
        restore_shortcuts_in_dirs(shared, app, owned_root)
    }

    fn embedded_codex_launcher_bytes(&self) -> Option<&'static [u8]> {
        self.embedded_codex_launcher
    }
}
