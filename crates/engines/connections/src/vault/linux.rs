use secret_service::{
    blocking::{Item, SecretService},
    EncryptionType, Error,
};
use std::{collections::HashMap, path::Path};

use super::{
    bank::{NativeEntries, BLOCK_SIZE},
    ConnectionError, SecretBytes,
};

const APPLICATION: &str = "org.cca-app-manager.connections";
const CONTENT_TYPE: &str = "application/octet-stream";

struct NativeStore<'a> {
    service: &'a SecretService<'a>,
    session_collection: Option<String>,
}

pub(super) fn with_store<T>(
    id: &str,
    action: impl FnOnce(&dyn NativeEntries) -> Result<T, ConnectionError>,
) -> Result<T, ConnectionError> {
    use std::time::Duration;
    use zbus::fdo::{RequestNameFlags, RequestNameReply};

    // Own the name on the SAME private connection used for every bank RPC.
    // Losing the connection releases the name and also makes subsequent
    // writes fail. There is no create-on-read lock file and no queued owner.
    let unavailable = || ConnectionError::Vault("无法访问 Linux 会话总线。".into());
    let bus = zbus::blocking::connection::Builder::session()
        .map_err(|_| unavailable())?
        .method_timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| unavailable())?;
    let name = format!(
        "org.cca_app_manager.connections.slot_{}",
        tx_engine::sha256_hex(id.as_bytes())
    );
    let owner = super::session_lease::claim(Duration::from_secs(2), || {
        match bus.request_name_with_flags(name.as_str(), RequestNameFlags::DoNotQueue.into()) {
            Ok(RequestNameReply::PrimaryOwner) => Ok(Some(bus.clone())),
            Err(zbus::Error::NameTaken) | Ok(RequestNameReply::Exists) => Ok(None),
            _ => Err(unavailable()),
        }
    })?
    .ok_or(ConnectionError::Busy)?;
    let service =
        SecretService::connect_with_existing(EncryptionType::Dh, owner).map_err(service_error)?;
    let session_collection = match service.get_collection_by_alias("session") {
        Ok(collection) => Some(collection.collection_path.as_str().to_owned()),
        Err(Error::NoResult) => None,
        Err(error) => return Err(service_error(error)),
    };
    action(&NativeStore {
        service: &service,
        session_collection,
    })
}

fn service_error(error: Error) -> ConnectionError {
    match error {
        Error::Locked => locked(),
        _ => ConnectionError::Vault("无法访问 Linux 系统凭据库。".into()),
    }
}

fn locked() -> ConnectionError {
    ConnectionError::Vault("Linux 系统凭据库已锁定，请解锁后重试。".into())
}

fn requires_persistent_collection() -> ConnectionError {
    ConnectionError::Vault("Linux 系统凭据库需要一个默认的持久集合。".into())
}

fn attributes(key: &str) -> HashMap<&str, &str> {
    HashMap::from([("application", APPLICATION), ("cca-connection-record", key)])
}

impl<'a> NativeStore<'a> {
    fn is_session_path(&self, path: &str) -> bool {
        self.session_collection
            .as_deref()
            .is_some_and(|session| Path::new(path).starts_with(session))
    }

    fn item(&self, key: &str) -> Result<Option<Item<'a>>, ConnectionError> {
        // Keep existing items reachable if the user changes the default collection.
        let mut found = self
            .service
            .search_items(attributes(key))
            .map_err(service_error)?;
        match (found.unlocked.len(), found.locked.len()) {
            (0, 0) => Ok(None),
            (0, 1) => Err(locked()),
            (1, 0) => {
                let item = found.unlocked.pop().expect("one matching item");
                if self.is_session_path(item.item_path.as_str()) {
                    return Err(requires_persistent_collection());
                }
                Ok(Some(item))
            }
            _ => Err(ConnectionError::Vault(
                "Linux 系统凭据库中存在重复的连接条目。".into(),
            )),
        }
    }
}

impl NativeEntries for NativeStore<'_> {
    fn read(&self, key: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        let Some(item) = self.item(key)? else {
            return Ok(None);
        };
        let value = SecretBytes::new(item.get_secret().map_err(service_error)?);
        if value.as_slice().len() > BLOCK_SIZE {
            return Err(ConnectionError::Vault("凭据条目长度无效。".into()));
        }
        Ok(Some(value))
    }

    fn write(&self, key: &str, value: &[u8]) -> Result<(), ConnectionError> {
        if value.len() > BLOCK_SIZE {
            return Err(ConnectionError::Vault("凭据条目长度无效。".into()));
        }
        if let Some(item) = self.item(key)? {
            return item.set_secret(value, CONTENT_TYPE).map_err(service_error);
        }
        let collection = self.service.get_default_collection().map_err(|error| {
            if matches!(error, Error::NoResult) {
                requires_persistent_collection()
            } else {
                service_error(error)
            }
        })?;
        if self.is_session_path(collection.collection_path.as_str()) {
            return Err(requires_persistent_collection());
        }
        if collection.is_locked().map_err(service_error)? {
            return Err(locked());
        }
        collection
            .create_item(
                "CCA App Manager connections",
                attributes(key),
                value,
                false,
                CONTENT_TYPE,
            )
            .map(|_| ())
            .map_err(service_error)
    }

    fn delete(&self, key: &str) -> Result<(), ConnectionError> {
        if let Some(item) = self.item(key)? {
            item.delete().map_err(service_error)?;
        }
        Ok(())
    }
}

// Only explicit desktop actions may prompt. Neither this call nor the
// persistence check takes a profile lock or the per-slot D-Bus lease.
pub(super) fn unlock() -> Result<(), ConnectionError> {
    let service = SecretService::connect(EncryptionType::Dh).map_err(service_error)?;
    let collection = service.get_default_collection().map_err(service_error)?;
    if collection.is_locked().map_err(service_error)? {
        collection.unlock().map_err(service_error)?;
    }
    collection.ensure_unlocked().map_err(service_error)
}

pub(super) fn persistent_available() -> Result<bool, ConnectionError> {
    let Ok(service) = SecretService::connect(EncryptionType::Dh) else {
        return Ok(false);
    };
    let default = match service.get_default_collection() {
        Ok(c) => c,
        Err(Error::NoResult) => return Ok(false),
        Err(e) => return Err(service_error(e)),
    };
    let persistent = match service.get_collection_by_alias("session") {
        Ok(session) => session.collection_path != default.collection_path,
        Err(Error::NoResult) => true,
        Err(e) => return Err(service_error(e)),
    };
    Ok(persistent)
}
