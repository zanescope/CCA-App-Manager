//! App-owned entries in the logged-in user's credential store.
//!
//! The small directory record is the publication point. It identifies both the visible
//! generation and any staging/retired bank that a later mutation must reclaim. Only
//! the credential store contains values and directory records. A single empty lock
//! file serializes their updates across processes and is released on process exit.

use crate::{ConnectionError, SecretBytes};

pub trait CredentialVault: Send + Sync {
    fn get(&self, id: &str) -> Result<Option<SecretBytes>, ConnectionError>;
    fn put(&self, id: &str, bytes: &[u8]) -> Result<(), ConnectionError>;
    fn remove(&self, id: &str) -> Result<(), ConnectionError>;
    fn is_system_vault(&self) -> bool {
        false
    }
}

#[derive(Default, Clone, Copy)]
pub struct SystemVault;

#[cfg(any(windows, target_os = "macos", target_os = "linux", test))]
mod bank;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
impl SystemVault {
    // Every build sharing the connections keychain namespace uses this same lock,
    // independent of its per-flavor UI configuration and its current client root.
    fn with_slot<T>(
        &self,
        id: &str,
        action: impl FnOnce(&bank::Slot<'_>) -> Result<T, ConnectionError>,
    ) -> Result<T, ConnectionError> {
        use std::fs::{self, OpenOptions};

        let state = tx_engine::SharedStateRoot::default_persistent().map_err(|_| {
            ConnectionError::Vault("cannot locate the credential store lock".into())
        })?;
        let directory = state.base_dir();
        let lock_path = directory.join("connections-credential-store.lock");
        tx_engine::checked_path(directory)
            .and_then(|_| tx_engine::checked_path(&lock_path))
            .map_err(|_| ConnectionError::Vault("invalid credential store lock path".into()))?;
        fs::create_dir_all(directory).map_err(lock_error)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)
            .map_err(lock_error)?;
        lock.lock().map_err(lock_error)?;
        #[cfg(windows)]
        let native = windows::NativeStore;
        #[cfg(target_os = "macos")]
        let native = macos::NativeStore;
        #[cfg(any(windows, target_os = "macos"))]
        let result = action(&bank::Slot::new(&native, id));
        #[cfg(target_os = "linux")]
        let result = linux::with_store(|native| action(&bank::Slot::new(native, id)));
        result
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn lock_error(err: std::io::Error) -> ConnectionError {
    ConnectionError::Vault(format!(
        "credential store lock unavailable ({})",
        err.kind()
    ))
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
impl CredentialVault for SystemVault {
    fn get(&self, id: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        self.with_slot(id, |slot| slot.get())
    }

    fn put(&self, id: &str, bytes: &[u8]) -> Result<(), ConnectionError> {
        self.with_slot(id, |slot| slot.put(bytes))
    }

    fn remove(&self, id: &str) -> Result<(), ConnectionError> {
        self.with_slot(id, |slot| slot.remove())
    }

    fn is_system_vault(&self) -> bool {
        true
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
impl CredentialVault for SystemVault {
    fn get(&self, _: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        Err(ConnectionError::Vault(
            "system credential store unsupported on this platform".into(),
        ))
    }

    fn put(&self, _: &str, _: &[u8]) -> Result<(), ConnectionError> {
        Err(ConnectionError::Vault(
            "system credential store unsupported on this platform".into(),
        ))
    }

    fn remove(&self, _: &str) -> Result<(), ConnectionError> {
        Err(ConnectionError::Vault(
            "system credential store unsupported on this platform".into(),
        ))
    }
}

pub const ANTIGRAVITY_PORTAL_SECRET_TARGET: &str = "cca-ag-portal:gateway-api-key";

/// Store the Antigravity in-process portal gateway API key in the OS credential store under
/// a dedicated single-entry target so Antigravity's main process can read it without ever
/// persisting plaintext secrets inside `antigravity-portal-route.json`.
pub fn write_antigravity_portal_secret(api_key: &str) -> Result<(), ConnectionError> {
    let trimmed = api_key.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err(ConnectionError::Invalid);
    }
    #[cfg(windows)]
    {
        use bank::NativeEntries;
        windows::NativeStore.write(ANTIGRAVITY_PORTAL_SECRET_TARGET, trimmed.as_bytes())
    }
    #[cfg(not(windows))]
    {
        Err(ConnectionError::Vault(
            "Antigravity in-process portal requires Windows".into(),
        ))
    }
}

pub fn delete_antigravity_portal_secret() -> Result<(), ConnectionError> {
    #[cfg(windows)]
    {
        use bank::NativeEntries;
        windows::NativeStore.delete(ANTIGRAVITY_PORTAL_SECRET_TARGET)
    }
    #[cfg(not(windows))]
    {
        Err(ConnectionError::Vault(
            "Antigravity in-process portal requires Windows".into(),
        ))
    }
}

#[cfg(test)]
mod tests;
