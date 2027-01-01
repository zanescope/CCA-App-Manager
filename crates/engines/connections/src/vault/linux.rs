use secret_service::{
    blocking::{Item, SecretService},
    EncryptionType, Error,
};
use std::{collections::HashMap, path::Path, sync::Mutex};
use zbus::blocking::Connection;

use super::{
    bank::{NativeEntries, BLOCK_SIZE},
    ConnectionError, SecretBytes,
};

const APPLICATION: &str = "org.cca-app-manager.connections";
const CONTENT_TYPE: &str = "application/octet-stream";

const SERVICE: &str = "org.freedesktop.secrets";
const OBJECT: &str = "/org/freedesktop/secrets";

fn disconnected() -> ConnectionError {
    ConnectionError::Vault("系统凭据库连接中断，请检查密钥环后重试。".into())
}

// Bound individual RPCs during initialization. Waiting for a user prompt
// happens outside HANDSHAKE and is not a synchronous method call.
fn session_bus() -> zbus::Result<Connection> {
    zbus::blocking::connection::Builder::session()?
        .method_timeout(std::time::Duration::from_secs(10))
        .build()
}

fn confirm_owner(bus: &Connection, expected: &str) -> Result<(), ConnectionError> {
    let owner: String = bus
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetNameOwner",
            &(SERVICE,),
        )
        .map_err(|_| disconnected())?
        .body()
        .deserialize()
        .map_err(|_| disconnected())?;
    if owner != expected {
        return Err(disconnected());
    }
    Ok(())
}

// Keep independent connections and per-slot leases. Only the initial round
// trip and OpenSession are serialized, never the user prompt or bank I/O.
static HANDSHAKE: Mutex<()> = Mutex::new(());

fn open_service<'a>(
    bus: &Connection,
) -> Result<Option<(String, SecretService<'a>)>, ConnectionError> {
    let _guard = HANDSHAKE.lock().map_err(|_| disconnected())?;
    // Let the provider observe this caller before opening an encrypted session.
    // A provider that lacks Peer.Ping can still identify itself in its reply.
    let reply = match bus.call_method(
        Some(SERVICE),
        OBJECT,
        Some("org.freedesktop.DBus.Peer"),
        "Ping",
        &(),
    ) {
        Ok(reply) => reply,
        Err(zbus::Error::MethodError(name, _, reply)) => {
            let broker = reply
                .header()
                .sender()
                .is_some_and(|s| s.as_str() == "org.freedesktop.DBus");
            match name.as_str() {
                "org.freedesktop.DBus.Error.ServiceUnknown" if broker => return Ok(None),
                "org.freedesktop.DBus.Error.UnknownMethod"
                | "org.freedesktop.DBus.Error.UnknownInterface"
                    if !broker =>
                {
                    reply
                }
                _ => return Err(disconnected()),
            }
        }
        Err(_) => return Err(disconnected()),
    };
    let owner = reply
        .header()
        .sender()
        .ok_or_else(disconnected)?
        .to_string();
    // Peer.Ping may be answered on the transport thread. Make one read
    // through the exported service object on the same connection, before
    // opening a session. Never inspect or log the collection names.
    let fence = match bus.call_method(
        Some(owner.as_str()),
        OBJECT,
        Some("org.freedesktop.DBus.Properties"),
        "Get",
        &("org.freedesktop.Secret.Service", "Collections"),
    ) {
        Ok(reply) => reply,
        // A minimal provider may not export this property. A reply from
        // that provider still proves the call reached its dispatcher.
        Err(zbus::Error::MethodError(name, _, reply))
            if matches!(
                name.as_str(),
                "org.freedesktop.DBus.Error.UnknownProperty"
                    | "org.freedesktop.DBus.Error.UnknownMethod"
                    | "org.freedesktop.DBus.Error.UnknownInterface"
            ) =>
        {
            reply
        }
        Err(_) => return Err(disconnected()),
    };
    if !fence.header().sender().is_some_and(|s| s.as_str() == owner) {
        return Err(disconnected());
    }
    confirm_owner(bus, &owner)?;
    let service = SecretService::connect_with_existing(EncryptionType::Dh, bus.clone())
        .map_err(service_error)?;
    confirm_owner(bus, &owner)?;
    Ok(Some((owner, service)))
}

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
    let bus = session_bus().map_err(|_| unavailable())?;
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
    let (provider, service) = open_service(&owner)?.ok_or_else(disconnected)?;
    let session_collection = match service.get_collection_by_alias("session") {
        Ok(collection) => Some(collection.collection_path.as_str().to_owned()),
        Err(Error::NoResult) => None,
        Err(error) => return Err(service_error(error)),
    };
    confirm_owner(&owner, &provider)?;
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
    let bus = session_bus().map_err(|_| disconnected())?;
    let (owner, service) = open_service(&bus)?.ok_or_else(disconnected)?;
    let collection = service.get_default_collection().map_err(service_error)?;
    if collection.is_locked().map_err(service_error)? {
        collection.unlock().map_err(service_error)?;
    }
    collection.ensure_unlocked().map_err(service_error)?;
    confirm_owner(&bus, &owner)
}

pub(super) fn persistent_available() -> Result<bool, ConnectionError> {
    let bus = match session_bus() {
        Ok(bus) => bus,
        // No session bus at all is valid on minimal desktops. Failure of a
        // configured or already connected bus is not evidence of absence.
        Err(zbus::Error::Connection(e, _))
            if e.kind() == std::io::ErrorKind::NotFound
                && std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() =>
        {
            return Ok(false)
        }
        Err(_) => return Err(disconnected()),
    };
    let Some((owner, service)) = open_service(&bus)? else {
        return Ok(false);
    };
    let default = match service.get_default_collection() {
        Ok(c) => c,
        Err(Error::NoResult) => {
            confirm_owner(&bus, &owner)?;
            return Ok(false);
        }
        Err(e) => return Err(service_error(e)),
    };
    let persistent = match service.get_collection_by_alias("session") {
        Ok(session) => session.collection_path != default.collection_path,
        Err(Error::NoResult) => true,
        Err(e) => return Err(service_error(e)),
    };
    confirm_owner(&bus, &owner)?;
    Ok(persistent)
}
