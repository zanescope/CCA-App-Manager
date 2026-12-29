use super::{ConnectionError, SecretBytes};
use serde::{Deserialize, Serialize};
use tx_engine::sha256_hex;
use zeroize::Zeroizing;

// Windows defines CRED_MAX_CREDENTIAL_BLOB_SIZE as 5 * 512. The same wire layout
// on both platforms also lets the crash tests exercise every publication boundary.
pub(super) const BLOCK_SIZE: usize = 2560;
const SERVICE: &str = "org.cca-app-manager.connections/v1";
// Bound the one-shot decode buffer. Larger inputs retain the original raw format.
const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;

pub(super) trait NativeEntries {
    fn read(&self, key: &str) -> Result<Option<SecretBytes>, ConnectionError>;
    fn write(&self, key: &str, value: &[u8]) -> Result<(), ConnectionError>;
    fn delete(&self, key: &str) -> Result<(), ConnectionError>;
}

#[derive(Clone, Serialize, Deserialize)]
struct Generation {
    bank: u8,
    // Always the physical length: even interrupted writes must reclaim exactly
    // the blocks owned by this generation.
    bytes: usize,
    hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    zstd: Option<Snapshot>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Snapshot {
    decoded_bytes: usize,
    decoded_hash: String,
}

impl Snapshot {
    fn decode(&self, data: &[u8]) -> Result<Vec<u8>, ConnectionError> {
        // Require one complete frame, with no trailing data. Bulk decoding uses
        // our bounded destination rather than a window sized by the input.
        if zstd::zstd_safe::find_frame_compressed_size(data) != Ok(data.len())
            || zstd::zstd_safe::get_frame_content_size(data).ok().flatten()
                != Some(self.decoded_bytes as u64)
        {
            return Err(corrupted());
        }
        let mut decoded = Zeroizing::new(vec![0; self.decoded_bytes]);
        let len = zstd::bulk::decompress_to_buffer(data, &mut decoded).map_err(|_| corrupted())?;
        if len != self.decoded_bytes || sha256_hex(&decoded) != self.decoded_hash {
            return Err(corrupted());
        }
        Ok(std::mem::take(&mut decoded))
    }
}

#[derive(Serialize, Deserialize)]
struct Directory {
    version: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner: Option<String>,
    // Raw-only readers require owner. A directory with even one packed
    // bank must fail closed for them, including during staged replacement.
    #[serde(
        default,
        rename = "snapshotOwner",
        skip_serializing_if = "Option::is_none"
    )]
    snapshot_owner: Option<String>,
    active: Option<Generation>,
    spare: Option<Generation>,
}

const DIRECTORY_VERSION: u8 = 1;

impl Directory {
    fn packed(&self) -> bool {
        self.active
            .iter()
            .chain(&self.spare)
            .any(|entry| entry.zstd.is_some())
    }

    fn checked_owner(&self) -> Option<&str> {
        match (
            self.version,
            self.packed(),
            self.owner.as_deref(),
            self.snapshot_owner.as_deref(),
        ) {
            (1, false, Some(owner), None)
            | (2, true, Some(owner), None)
            | (1, true, None, Some(owner)) => Some(owner),
            _ => None,
        }
    }
}

fn corrupted() -> ConnectionError {
    ConnectionError::Vault("credential snapshot is incomplete or belongs to another slot".into())
}

pub(super) struct Slot<'a> {
    native: &'a dyn NativeEntries,
    owner: String,
    key: String,
    snapshot: bool,
}

impl<'a> Slot<'a> {
    pub(super) fn new(native: &'a dyn NativeEntries, id: &str) -> Self {
        let owner = sha256_hex(id.as_bytes());
        let key = format!("{SERVICE}/{owner}");
        // Scope::key identifies the two full-file snapshots. Keep provider
        // libraries and other shared records readable by existing helpers.
        let snapshot = id.ends_with("-slot") || id.ends_with("-intent");
        Self {
            native,
            owner,
            key,
            snapshot,
        }
    }

    fn directory(&self) -> Result<Directory, ConnectionError> {
        let Some(data) = self.native.read(&self.key)? else {
            return Ok(Directory {
                version: DIRECTORY_VERSION,
                owner: Some(self.owner.clone()),
                snapshot_owner: None,
                active: None,
                spare: None,
            });
        };
        let directory: Directory =
            serde_json::from_slice(data.as_slice()).map_err(|_| corrupted())?;
        if directory.checked_owner() != Some(self.owner.as_str()) {
            return Err(corrupted());
        }
        for entry in directory.active.iter().chain(&directory.spare) {
            if entry.bank > 1 || !tx_engine::is_sha256_hex(&entry.hash) {
                return Err(corrupted());
            }
            if let Some(snapshot) = &entry.zstd {
                if entry.bytes == 0
                    || snapshot.decoded_bytes > MAX_SNAPSHOT_BYTES
                    || entry.bytes.div_ceil(BLOCK_SIZE)
                        >= snapshot.decoded_bytes.div_ceil(BLOCK_SIZE)
                    || !tx_engine::is_sha256_hex(&snapshot.decoded_hash)
                {
                    return Err(corrupted());
                }
            }
        }
        if let (Some(active), Some(spare)) = (&directory.active, &directory.spare) {
            if active.bank == spare.bank {
                return Err(corrupted());
            }
        }
        Ok(directory)
    }

    fn publish(&self, directory: &mut Directory) -> Result<(), ConnectionError> {
        directory.version = DIRECTORY_VERSION;
        let packed = directory.packed();
        directory.owner = (!packed).then(|| self.owner.clone());
        directory.snapshot_owner = packed.then(|| self.owner.clone());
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
        if let Some(snapshot) = entry.zstd {
            return Ok(Some(SecretBytes::new(snapshot.decode(&data)?)));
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
        // Compression is optional. Only change formats if we save a native
        // entry. Never spill secrets to disk when the store is full.
        let packed =
            if self.snapshot && (BLOCK_SIZE + 1..=MAX_SNAPSHOT_BYTES).contains(&value.len()) {
                zstd::bulk::compress(value, 3)
                    .ok()
                    .map(Zeroizing::new)
                    .filter(|v| v.len().div_ceil(BLOCK_SIZE) < value.len().div_ceil(BLOCK_SIZE))
            } else {
                None
            };
        let stored = packed.as_ref().map_or(value, |v| v.as_slice());
        let next = Generation {
            bank: directory.active.as_ref().map_or(0, |entry| 1 - entry.bank),
            bytes: stored.len(),
            hash: sha256_hex(stored),
            zstd: packed.as_ref().map(|_| Snapshot {
                decoded_bytes: value.len(),
                decoded_hash: sha256_hex(value),
            }),
        };
        // Record ownership before writing the first block. An interrupted write leaves
        // the old active version readable and all partial blocks discoverable for cleanup.
        directory.spare = Some(next.clone());
        self.publish(&mut directory)?;
        for (index, bytes) in stored.chunks(BLOCK_SIZE).enumerate() {
            self.native.write(&self.part(&next, index), bytes)?;
        }
        std::mem::swap(&mut directory.active, &mut directory.spare);
        self.publish(&mut directory)?;
        self.reclaim(&mut directory)
    }

    pub(super) fn remove(&self) -> Result<(), ConnectionError> {
        let mut directory = self.directory()?;
        self.reclaim(&mut directory)?;
        if directory.active.is_some() {
            directory.spare = directory.active.take();
            self.publish(&mut directory)?;
            self.reclaim(&mut directory)?;
        }
        self.native.delete(&self.key)
    }
}
