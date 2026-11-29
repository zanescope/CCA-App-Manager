use super::{ConnectionError, SecretBytes};
use serde::{Deserialize, Serialize};
use tx_engine::sha256_hex;
use zeroize::Zeroizing;

// Windows defines CRED_MAX_CREDENTIAL_BLOB_SIZE as 5 * 512. The same wire layout
// on both platforms also lets the crash tests exercise every publication boundary.
pub(super) const BLOCK_SIZE: usize = 2560;
const SERVICE: &str = "org.cca-app-manager.connections/v1";

pub(super) trait NativeEntries {
    fn read(&self, key: &str) -> Result<Option<SecretBytes>, ConnectionError>;
    fn write(&self, key: &str, value: &[u8]) -> Result<(), ConnectionError>;
    fn delete(&self, key: &str) -> Result<(), ConnectionError>;
}

#[derive(Clone, Serialize, Deserialize)]
struct Generation {
    bank: u8,
    bytes: usize,
    hash: String,
}

#[derive(Serialize, Deserialize)]
struct Directory {
    version: u8,
    owner: String,
    active: Option<Generation>,
    spare: Option<Generation>,
}

fn corrupted() -> ConnectionError {
    ConnectionError::Vault("credential snapshot is incomplete or belongs to another slot".into())
}

pub(super) struct Slot<'a> {
    native: &'a dyn NativeEntries,
    owner: String,
    key: String,
}

impl<'a> Slot<'a> {
    pub(super) fn new(native: &'a dyn NativeEntries, id: &str) -> Self {
        let owner = sha256_hex(id.as_bytes());
        let key = format!("{SERVICE}/{owner}");
        Self { native, owner, key }
    }

    fn directory(&self) -> Result<Directory, ConnectionError> {
        let Some(data) = self.native.read(&self.key)? else {
            return Ok(Directory {
                version: 1,
                owner: self.owner.clone(),
                active: None,
                spare: None,
            });
        };
        let directory: Directory =
            serde_json::from_slice(data.as_slice()).map_err(|_| corrupted())?;
        if directory.version != 1 || directory.owner != self.owner {
            return Err(corrupted());
        }
        for entry in directory.active.iter().chain(&directory.spare) {
            if entry.bank > 1
                || entry.hash.len() != 64
                || !entry.hash.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(corrupted());
            }
        }
        if let (Some(active), Some(spare)) = (&directory.active, &directory.spare) {
            if active.bank == spare.bank {
                return Err(corrupted());
            }
        }
        Ok(directory)
    }

    fn publish(&self, directory: &Directory) -> Result<(), ConnectionError> {
        let bytes = serde_json::to_vec(directory).map_err(|_| corrupted())?;
        self.native.write(&self.key, &bytes)
    }

    fn part(&self, entry: &Generation, index: usize) -> String {
        format!("{}/bank-{}/{}", self.key, entry.bank, index)
    }

    pub(super) fn get(&self) -> Result<Option<SecretBytes>, ConnectionError> {
        let Some(entry) = self.directory()?.active else {
            return Ok(None);
        };
        let mut data = Zeroizing::new(Vec::new());
        for index in 0..entry.bytes.div_ceil(BLOCK_SIZE) {
            let part = self
                .native
                .read(&self.part(&entry, index))?
                .ok_or_else(corrupted)?;
            if part.as_slice().len() != BLOCK_SIZE.min(entry.bytes - data.len()) {
                return Err(corrupted());
            }
            data.extend_from_slice(part.as_slice());
        }
        if sha256_hex(&data) != entry.hash {
            return Err(corrupted());
        }
        Ok(Some(SecretBytes::new(std::mem::take(&mut data))))
    }

    fn reclaim(&self, directory: &mut Directory) -> Result<(), ConnectionError> {
        if let Some(old) = &directory.spare {
            for index in 0..old.bytes.div_ceil(BLOCK_SIZE) {
                self.native.delete(&self.part(old, index))?;
            }
            directory.spare = None;
            self.publish(directory)?;
        }
        Ok(())
    }

    pub(super) fn put(&self, value: &[u8]) -> Result<(), ConnectionError> {
        let mut directory = self.directory()?;
        self.reclaim(&mut directory)?;
        let next = Generation {
            bank: directory.active.as_ref().map_or(0, |entry| 1 - entry.bank),
            bytes: value.len(),
            hash: sha256_hex(value),
        };
        // Record ownership before writing the first block. An interrupted write leaves
        // the old active version readable and all partial blocks discoverable for cleanup.
        directory.spare = Some(next.clone());
        self.publish(&directory)?;
        for (index, bytes) in value.chunks(BLOCK_SIZE).enumerate() {
            self.native.write(&self.part(&next, index), bytes)?;
        }
        std::mem::swap(&mut directory.active, &mut directory.spare);
        self.publish(&directory)?;
        self.reclaim(&mut directory)
    }

    pub(super) fn remove(&self) -> Result<(), ConnectionError> {
        let mut directory = self.directory()?;
        self.reclaim(&mut directory)?;
        if directory.active.is_some() {
            directory.spare = directory.active.take();
            self.publish(&directory)?;
            self.reclaim(&mut directory)?;
        }
        self.native.delete(&self.key)
    }
}
