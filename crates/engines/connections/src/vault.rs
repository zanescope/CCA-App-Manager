//! App-owned entries in the logged-in user's credential store.
//!
//! The small directory record is the publication point. It identifies both the visible
//! generation and any staging/retired bank that a later mutation must reclaim. Only
//! the credential store contains values and directory records. Windows and macOS
//! coordinate with a file lock. Linux coordinates on the Secret Service session
//! bus, so no local vault file lock spans a synchronous D-Bus request.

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
#[cfg(target_os = "linux")]
mod local;

#[cfg(target_os = "linux")]
pub fn configure_linux_store(action: &str) -> Result<String, ConnectionError> {
    let store = local::Local::current()?;
    if store.active()? {
        return Ok("local".into());
    }
    match action {
        "status" => Ok("system".into()),
        "unlock" => linux::unlock().map(|()| "unlocked".into()),
        "enableLocal" => {
            if linux::persistent_available()? {
                return Err(ConnectionError::Vault(
                    "已有持久系统凭据库，请先解锁，原有凭据不会自动迁移。".into(),
                ));
            }
            store.enable()?;
            Ok("local".into())
        }
        _ => Err(ConnectionError::Invalid),
    }
}
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(test, target_os = "linux"))]
mod session_lease;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
impl SystemVault {
    fn with_slot<T>(
        &self,
        id: &str,
        writing: bool,
        action: impl FnOnce(&bank::Slot<'_>) -> Result<T, ConnectionError>,
    ) -> Result<T, ConnectionError> {
        let store = local::Local::current()?;
        if store.active()? {
            return with_store_lock(store.root(), writing, &store, id, action);
        }
        linux::with_store(id, |native| action(&bank::Slot::new(native, id)))
    }
}

#[cfg(any(windows, target_os = "macos"))]
impl SystemVault {
    // Every build sharing the connections keychain namespace uses this same lock,
    // independent of its per-flavor UI configuration and its current client root.
    fn with_slot<T>(
        &self,
        id: &str,
        writing: bool,
        action: impl FnOnce(&bank::Slot<'_>) -> Result<T, ConnectionError>,
    ) -> Result<T, ConnectionError> {
        let state = tx_engine::SharedStateRoot::default_persistent().map_err(|_| {
            ConnectionError::Vault("cannot locate the credential store lock".into())
        })?;
        let with_lock = |native: &dyn bank::NativeEntries| {
            with_store_lock(state.base_dir(), writing, native, id, action)
        };
        #[cfg(windows)]
        let result = with_lock(&windows::NativeStore);
        #[cfg(target_os = "macos")]
        let result = with_lock(&macos::NativeStore);
        result
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "linux", test))]
fn with_store_lock<T>(
    directory: &std::path::Path,
    writing: bool,
    native: &dyn bank::NativeEntries,
    id: &str,
    action: impl FnOnce(&bank::Slot<'_>) -> Result<T, ConnectionError>,
) -> Result<T, ConnectionError> {
    use std::fs::{self, OpenOptions};
    let path = tx_engine::checked_path(&directory.join("connections-credential-store.lock"))
        .map_err(|_| ConnectionError::Vault("invalid credential store lock path".into()))?;
    if writing {
        fs::create_dir_all(directory).map_err(lock_error)?;
    }
    let mut options = OpenOptions::new();
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let lock = match options
        .read(true)
        .write(writing)
        .create(writing)
        .truncate(false)
        .open(&path)
    {
        Ok(file) => file,
        Err(error) if !writing && error.kind() == std::io::ErrorKind::NotFound => {
            // Legacy stores may predate our lock. A concurrent first writer
            // invalidates the unlocked observation, never create a lock on read.
            let snapshot = action(&bank::Slot::new(native, id));
            if path.try_exists().map_err(lock_error)? {
                return Err(ConnectionError::Busy);
            }
            return snapshot;
        }
        Err(error) => return Err(lock_error(error)),
    };
    if writing {
        tx_engine::lock_file(&lock)
    } else {
        tx_engine::lock_file_shared(&lock)
    }
    .map_err(lock_error)?;
    action(&bank::Slot::new(native, id))
}

#[cfg(any(windows, target_os = "macos", target_os = "linux", test))]
fn lock_error(err: std::io::Error) -> ConnectionError {
    ConnectionError::Vault(format!(
        "credential store lock unavailable ({})",
        err.kind()
    ))
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
impl CredentialVault for SystemVault {
    fn get(&self, id: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        self.with_slot(id, false, |slot| slot.get())
    }

    fn put(&self, id: &str, bytes: &[u8]) -> Result<(), ConnectionError> {
        self.with_slot(id, true, |slot| slot.put(bytes))
    }

    fn remove(&self, id: &str) -> Result<(), ConnectionError> {
        self.with_slot(id, true, |slot| slot.remove())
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

/// The route pointer only selects one of two flavor-local slots. The blob
/// commits to all routing inputs, so a stale pointer can never release a new key.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GatewayCredential {
    pub secret_ref: String,
    pub generation: String,
    pub gateway_url: String,
    pub wire_protocol: String,
}

/// Storage for the two raw gateway entries shared with the native host.
/// Even with an injected backend, writes and reads must bind the entire route.
#[derive(Default)]
pub struct GatewayStore {
    #[cfg(windows)]
    backend: Option<Box<dyn CredentialVault>>,
}

#[cfg(windows)]
impl bank::NativeEntries for GatewayStore {
    fn read(&self, id: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        match &self.backend {
            Some(storage) => storage.get(id),
            None => windows::NativeStore.read(id),
        }
    }

    fn write(&self, id: &str, bytes: &[u8]) -> Result<(), ConnectionError> {
        match &self.backend {
            Some(storage) => storage.put(id, bytes),
            None => windows::NativeStore.write(id, bytes),
        }
    }

    fn delete(&self, id: &str) -> Result<(), ConnectionError> {
        match &self.backend {
            Some(storage) => storage.remove(id),
            None => windows::NativeStore.delete(id),
        }
    }
}

impl GatewayStore {
    #[cfg(windows)]
    pub fn with_backend(backend: Box<dyn CredentialVault>) -> Self {
        Self {
            backend: Some(backend),
        }
    }

    #[cfg(windows)]
    pub fn read_bound(
        &self,
        credential: &GatewayCredential,
        flavor: &str,
    ) -> Result<SecretBytes, ConnectionError> {
        credential.read_from(self, flavor)
    }

    pub fn clear_flavor(&self, flavor: &str) -> Result<(), ConnectionError> {
        #[cfg(windows)]
        {
            use bank::NativeEntries;
            let first = GatewayCredential::next_target(flavor, "");
            for target in [GatewayCredential::next_target(flavor, &first), first] {
                self.delete(&target)?;
                if self.read(&target)?.is_some() {
                    return Err(ConnectionError::Conflict);
                }
            }
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = flavor;
            Err(ConnectionError::Invalid)
        }
    }
}

impl GatewayCredential {
    pub fn next_target(flavor: &str, current: &str) -> String {
        let scope = tx_engine::sha256_hex(flavor.as_bytes());
        let first = format!("{ANTIGRAVITY_PORTAL_SECRET_TARGET}:{scope}:0");
        if current == first {
            format!("{ANTIGRAVITY_PORTAL_SECRET_TARGET}:{scope}:1")
        } else {
            first
        }
    }

    pub fn valid_target(flavor: &str, target: &str) -> bool {
        let first = Self::next_target(flavor, "");
        target == first || target == Self::next_target(flavor, &first)
    }

    #[cfg(any(windows, test))]
    fn binding(&self, flavor: &str) -> Result<String, ConnectionError> {
        if !Self::valid_target(flavor, &self.secret_ref)
            || tx_engine::validate_id(&self.generation).is_err()
            || self.gateway_url.is_empty()
            || !matches!(self.wire_protocol.as_str(), "openai" | "genai")
        {
            return Err(ConnectionError::Invalid);
        }
        let metadata = serde_json::to_vec(self).map_err(|_| ConnectionError::Invalid)?;
        Ok(tx_engine::sha256_hex(&metadata))
    }

    #[cfg(any(windows, test))]
    fn read_from(
        &self,
        store: &dyn bank::NativeEntries,
        flavor: &str,
    ) -> Result<SecretBytes, ConnectionError> {
        let expected = self.binding(flavor)?;
        let data = store
            .read(&self.secret_ref)?
            .ok_or(ConnectionError::Invalid)?;
        let value = data
            .as_slice()
            .strip_prefix(expected.as_bytes())
            .ok_or(ConnectionError::Conflict)?;
        let key = std::str::from_utf8(value).map_err(|_| ConnectionError::Invalid)?;
        if key.is_empty() || key.chars().any(char::is_control) {
            return Err(ConnectionError::Invalid);
        }
        Ok(SecretBytes::new(value.to_vec()))
    }

    #[cfg(any(windows, test))]
    fn store_in(
        &self,
        store: &dyn bank::NativeEntries,
        flavor: &str,
        key: &str,
    ) -> Result<(), ConnectionError> {
        let key = key.trim();
        if key.is_empty() || key.chars().any(char::is_control) {
            return Err(ConnectionError::Invalid);
        }
        let mut bytes = zeroize::Zeroizing::new(self.binding(flavor)?.into_bytes());
        bytes.extend_from_slice(key.as_bytes());
        store.write(&self.secret_ref, &bytes)?;
        if self.read_from(store, flavor)?.as_slice() != key.as_bytes() {
            return Err(ConnectionError::Conflict);
        }
        Ok(())
    }

    #[cfg(windows)]
    pub fn read(&self, flavor: &str) -> Result<SecretBytes, ConnectionError> {
        self.read_from(&windows::NativeStore, flavor)
    }

    pub fn publish(
        &self,
        store: &GatewayStore,
        flavor: &str,
        key: &str,
    ) -> Result<(), ConnectionError> {
        #[cfg(windows)]
        {
            self.store_in(store, flavor, key)
        }
        #[cfg(not(windows))]
        {
            let _ = (store, flavor, key);
            Err(ConnectionError::Invalid)
        }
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
