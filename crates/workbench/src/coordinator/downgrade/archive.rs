//! Snapshot records are sealed under a fresh, verified vault entry. The
//! credential also pins the complete manifest, including an empty inventory.
use super::*;
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use rusqlite::{
    backup::{Backup, StepResult},
    Connection, OpenFlags,
};
use std::io::{Read, Write};
use tx_engine::{hash::Sha256Hasher, LockedScratch};
use zeroize::Zeroizing;

const CHUNK: usize = 256 * 1024;
const MAX_MANIFEST: u64 = 16 * 1024 * 1024;

pub(super) fn owner(manifest: &Manifest) -> Result<String, WorkbenchError> {
    digest(&(
        manifest.snapshot.app,
        &manifest.flavor_digest,
        &manifest.inventory.bindings,
    ))
}

// A routing hint can attribute damage, never authorize restoration or deletion.
// Legacy manifests with intact envelope fields need no migration.
pub(super) fn owner_hint(dir: &Path) -> Option<String> {
    let hint = tx_engine::checked_path(&dir.join("owner.sha256")).ok()?;
    if fs::metadata(&hint).is_ok_and(|m| m.is_file() && m.len() == 64) {
        if let Ok(value) = fs::read_to_string(hint) {
            if tx_engine::is_sha256_hex(&value) {
                return Some(value);
            }
        }
    }
    let manifest = tx_engine::checked_path(&dir.join("manifest.json")).ok()?;
    if !fs::metadata(&manifest).is_ok_and(|m| m.is_file() && m.len() <= MAX_MANIFEST) {
        return None;
    }
    let raw: serde_json::Value = serde_json::from_slice(&fs::read(manifest).ok()?).ok()?;
    let app: TargetApp = serde_json::from_value(raw["snapshot"]["app"].clone()).ok()?;
    let bindings: BTreeMap<homes::Home, String> =
        serde_json::from_value(raw["inventory"]["bindings"].clone()).ok()?;
    digest(&(app, raw["flavor_digest"].as_str()?, &bindings)).ok()
}

pub(super) fn slot(manifest: &Manifest) -> String {
    format!(
        "snapshot-{}-{}",
        manifest.flavor_digest, manifest.snapshot.id
    )
}

fn missing_key() -> WorkbenchError {
    WorkbenchError::new(
        ErrorCode::CredentialStoreUnavailable,
        "无法验证配置快照的本地加密密钥，请先检查系统凭据库。",
    )
}

pub(super) fn read(root: &Path, id: &str) -> Result<Manifest, WorkbenchError> {
    if !valid_id(id) {
        return Err(invalid());
    }
    let path = tx_engine::checked_path(&root.join(id).join("manifest.json"))?;
    let meta = fs::metadata(&path)?;
    if !meta.is_file() || meta.len() > MAX_MANIFEST {
        return Err(invalid());
    }
    let bytes = fs::read(path)?;
    let result: Manifest = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let snapshot = &result.snapshot;
    if result.schema_version != 1
        || snapshot.id != id
        || snapshot.restore_pending
        || snapshot.damaged_count.is_some()
        || !tx_engine::is_sha256_hex(&result.flavor_digest)
        || chrono::DateTime::parse_from_rfc3339(&snapshot.created_at).is_err()
        || result.inventory.counts()?
            != (
                snapshot.file_count,
                snapshot.database_count,
                snapshot.total_bytes,
            )
        || serde_json::to_vec(&result)? != bytes
    {
        return Err(invalid());
    }
    result.inventory.validate()?;
    versions(&snapshot.from_version, &snapshot.to_version)?;
    Ok(result)
}

fn nonce(index: usize, chunk: u64) -> aead::Nonce {
    // file indices are bounded by the inventory and keys are never reused.
    let mut bytes = [0u8; 12];
    bytes[..4].copy_from_slice(&(index as u32).to_be_bytes());
    bytes[4..].copy_from_slice(&chunk.to_be_bytes());
    aead::Nonce::assume_unique_for_key(bytes)
}

fn private_file(path: &Path) -> Result<fs::File, WorkbenchError> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    Ok(opts.open(path)?)
}

pub(super) fn plain(dir: &Path, index: usize) -> PathBuf {
    dir.join(format!("{index}.profile"))
}

enum Transfer<'a> {
    Seal(&'a Path),
    Unpack(&'a Path),
    Verify,
}

pub(super) struct ArchiveKey {
    key: aead::LessSafeKey,
    aad: String,
}

impl ArchiveKey {
    pub(super) fn load(
        manifest: &Manifest,
        vault: &dyn CredentialVault,
    ) -> Result<Self, WorkbenchError> {
        let record = vault.get(&slot(manifest))?.ok_or_else(missing_key)?;
        let aad = digest(manifest)?;
        let bytes = record.as_slice();
        if bytes.get(32..) != Some(aad.as_bytes()) {
            return Err(invalid());
        }
        let key = aead::UnboundKey::new(&aead::CHACHA20_POLY1305, &bytes[..32])
            .map_err(|_| missing_key())?;
        Ok(Self {
            key: aead::LessSafeKey::new(key),
            aad,
        })
    }

    fn transfer(
        &self,
        src: &Path,
        transfer: Transfer<'_>,
        file: &homes::Member,
        index: usize,
    ) -> Result<(), WorkbenchError> {
        let mut source = fs::File::open(tx_engine::checked_path(src)?)?;
        if !source.metadata()?.is_file() {
            return Err(invalid());
        }
        let encrypt = matches!(transfer, Transfer::Seal(_));
        let mut target = match transfer {
            Transfer::Seal(path) | Transfer::Unpack(path) => Some(private_file(path)?),
            Transfer::Verify => None,
        };
        let mut bytes = Zeroizing::new(Vec::with_capacity(
            CHUNK + aead::CHACHA20_POLY1305.tag_len(),
        ));
        let mut hash = Sha256Hasher::default();
        let mut left = file.size;
        for chunk in 0..file.size.div_ceil(CHUNK as u64).max(1) {
            let count = left.min(CHUNK as u64) as usize;
            left -= count as u64;
            let overhead = if encrypt {
                0
            } else {
                aead::CHACHA20_POLY1305.tag_len()
            };
            bytes.resize(count + overhead, 0);
            source.read_exact(&mut bytes).map_err(|_| invalid())?;
            let nonce = nonce(index, chunk);
            let aad = aead::Aad::from(self.aad.as_bytes());
            if encrypt {
                hash.update(&bytes);
                self.key
                    .seal_in_place_append_tag(nonce, aad, &mut *bytes)
                    .map_err(|_| invalid())?;
                target.as_mut().ok_or_else(invalid)?.write_all(&bytes)?;
            } else {
                let clear = self
                    .key
                    .open_in_place(nonce, aad, &mut bytes)
                    .map_err(|_| invalid())?;
                hash.update(clear);
                if let Some(output) = &mut target {
                    output.write_all(clear)?;
                }
            }
        }
        if source.read(&mut [0u8])? != 0 || hash.finish() != file.digest {
            return Err(invalid());
        }
        if let Some(output) = target {
            output.sync_all()?;
        }
        Ok(())
    }
}

fn db(path: &Path, create: bool) -> Result<Connection, WorkbenchError> {
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE;
    if create {
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    #[cfg(windows)]
    let result = Connection::open_with_flags_and_vfs(path, flags, "win32-longpath");
    #[cfg(not(windows))]
    let result = Connection::open_with_flags(path, flags);
    let conn = result.map_err(|_| invalid())?;
    conn.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;")
        .map_err(|_| invalid())?;
    Ok(conn)
}

// A damaged WAL can be silently ignored by SQLite while the base database
// continues to pass quick_check. Compare the last committed frame in the
// current salt epoch with SQLite's own verified view on the disposable copy.
// SQLite's WAL header specifies the byte order of its rolling pairs of
// 32-bit words. The stored checksum itself is always big-endian.
fn checksum(bytes: &[u8], little: bool, state: &mut [u32; 2]) -> Result<(), WorkbenchError> {
    let (chunks, remainder) = bytes.as_chunks::<8>();
    if !remainder.is_empty() {
        return Err(invalid());
    }
    let word = |v: [u8; 4]| {
        if little {
            u32::from_le_bytes(v)
        } else {
            u32::from_be_bytes(v)
        }
    };
    for pair in chunks {
        let first = word([pair[0], pair[1], pair[2], pair[3]]);
        let second = word([pair[4], pair[5], pair[6], pair[7]]);
        state[0] = state[0].wrapping_add(first).wrapping_add(state[1]);
        state[1] = state[1].wrapping_add(second).wrapping_add(state[0]);
    }
    Ok(())
}

fn valid_checksum(stored: &[u8], state: [u32; 2]) -> bool {
    stored.len() == 8
        && stored[..4] == state[0].to_be_bytes()
        && stored[4..] == state[1].to_be_bytes()
}

fn committed_frame(path: &Path, size: u64) -> Result<u64, WorkbenchError> {
    let mut file = fs::File::open(path)?;
    let mut header = [0u8; 32];
    file.read_exact(&mut header).map_err(|_| invalid())?;
    let little = match &header[..4] {
        b"\x37\x7f\x06\x82" => true,
        b"\x37\x7f\x06\x83" => false,
        _ => return Err(invalid()),
    };
    let page = u32::from_be_bytes(header[8..12].try_into().map_err(|_| invalid())?);
    let step = 24 + u64::from(page);
    if !(512..=65536).contains(&page)
        || !page.is_power_of_two()
        || size < 32
        || !(size - 32).is_multiple_of(step)
    {
        return Err(invalid());
    }
    let mut state = [0, 0];
    checksum(&header[..24], little, &mut state)?;
    if !valid_checksum(&header[24..], state) {
        return Err(invalid());
    }
    let mut payload = Zeroizing::new(vec![0u8; page as usize]);
    let mut last = 0;
    for index in 1..=((size - 32) / step) {
        let mut frame = [0u8; 24];
        file.read_exact(&mut frame).map_err(|_| invalid())?;
        if frame[8..16] != header[16..24] {
            // A checkpoint can leave a tail from a previous salt epoch.
            break;
        }
        file.read_exact(&mut payload).map_err(|_| invalid())?;
        checksum(&frame[..8], little, &mut state)?;
        checksum(&payload, little, &mut state)?;
        if !valid_checksum(&frame[16..], state) {
            return Err(invalid());
        }
        if frame[4..8] != [0; 4] {
            last = index;
        }
    }
    Ok(last)
}

/// Rebuild the shared memory index and read the complete committed state on
/// a disposable copy. SQLite must never checkpoint the actual archived triple.
fn check_sqlite(dir: &Path, inventory: &Inventory) -> Result<(), WorkbenchError> {
    for (index, main) in inventory
        .files
        .iter()
        .enumerate()
        .filter(|(_, f)| f.home == homes::Home::Codex && homes::is_database(&f.name))
    {
        // A newly created SQLite file can be empty until its first write.
        // Preserve it verbatim without letting SQLite initialize it.
        if main.size == 0 {
            if inventory.files.iter().any(|f| {
                f.home == main.home
                    && f.size > 0
                    && f.name
                        .strip_prefix(&main.name)
                        .is_some_and(|suffix| matches!(suffix, "-shm" | "-wal"))
            }) {
                return Err(invalid());
            }
            continue;
        }
        if main.size < 100 {
            return Err(invalid());
        }
        let work = tempfile::tempdir_in(dir)?;
        let path = work.path().join("state.sqlite");
        tx_engine::copy_synced_with_hash(&plain(dir, index), &path)?;
        let wal_name = format!("{}-wal", main.name);
        let mut expected = 0;
        if let Some((i, wal)) = inventory
            .files
            .iter()
            .enumerate()
            .find(|(_, m)| m.name == wal_name && m.home == main.home)
        {
            if wal.size > 0 {
                let wal_path = work.path().join("state.sqlite-wal");
                tx_engine::copy_synced_with_hash(&plain(dir, i), &wal_path)?;
                expected = committed_frame(&wal_path, wal.size)?;
            }
        }
        let source = db(&path, false)?;
        let mut target = db(&work.path().join("committed.sqlite"), true)?;
        {
            let backup = Backup::new(&source, &mut target).map_err(|_| invalid())?;
            loop {
                match backup.step(256).map_err(|_| invalid())? {
                    StepResult::Done => break,
                    StepResult::More => continue,
                    _ => return Err(invalid()),
                }
            }
        }
        if expected > 0 {
            let (busy, log, checkpointed): (i64, i64, i64) = source
                .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .map_err(|_| invalid())?;
            if busy != 0 || u64::try_from(log).ok() != Some(expected) || checkpointed != log {
                return Err(invalid());
            }
        }
        let result: String = target
            .query_row("PRAGMA quick_check(1)", [], |row| row.get(0))
            .map_err(|_| invalid())?;
        if result != "ok" {
            return Err(invalid());
        }
    }
    Ok(())
}

pub(super) fn unpack<'a>(
    manifest: &Manifest,
    source: &Path,
    lock: &'a TargetLockGuard,
    key: &ArchiveKey,
    restoring: bool,
) -> Result<LockedScratch<'a>, WorkbenchError> {
    if key.aad != digest(manifest)? {
        return Err(invalid());
    }
    let scratch = LockedScratch::new(lock, "downgrade-profile")?;
    for (index, file) in manifest.inventory.files.iter().enumerate() {
        // Capture verification needs a disposable SQLite copy, never a
        // plaintext copy of auth.json, provider tokens or other settings.
        let path = plain(scratch.path(), index);
        let transfer = if restoring
            || (file.home == homes::Home::Codex
                && (homes::is_database(&file.name) || file.name.ends_with(".sqlite-wal")))
        {
            Transfer::Unpack(&path)
        } else {
            Transfer::Verify
        };
        key.transfer(&source.join(format!("{index}.bin")), transfer, file, index)?;
    }
    check_sqlite(scratch.path(), &manifest.inventory)?;
    Ok(scratch)
}

pub(super) fn publish(
    manager: &OperationCoordinator,
    scope: &Scope,
    manifest: &Manifest,
    lock: &TargetLockGuard,
    key: &ArchiveKey,
    gate: &dyn Fn() -> Result<(), WorkbenchError>,
) -> Result<String, WorkbenchError> {
    let root = snapshot_root(manager)?;
    tx_engine::create_synced_directories(&root)?;
    let dest = root.join(&manifest.snapshot.id);
    let staging = tempfile::Builder::new()
        .prefix(".capture-")
        .tempdir_in(&root)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(staging.path(), fs::Permissions::from_mode(0o700))?;
    }
    let body = serde_json::to_vec(manifest)?;
    if body.len() as u64 > MAX_MANIFEST {
        return Err(invalid());
    }
    for (index, file) in manifest.inventory.files.iter().enumerate() {
        key.transfer(
            &scope.target(file.home, &file.name)?,
            Transfer::Seal(&staging.path().join(format!("{index}.bin"))),
            file,
            index,
        )?;
    }
    tx_engine::write_synced_bytes(
        &staging.path().join("owner.sha256"),
        owner(manifest)?.as_bytes(),
    )?;
    tx_engine::write_synced_bytes(&staging.path().join("manifest.json"), &body)?;
    let seal = deletion::snapshot_seal(staging.path(), manifest)?;
    drop(unpack(manifest, staging.path(), lock, key, false)?);
    gate()?;
    if dest.try_exists()? || tx_engine::checked_path(&dest)? != dest {
        return Err(invalid());
    }
    #[cfg(windows)]
    tx_engine::publish_new(staging.path(), &dest)?;
    #[cfg(not(windows))]
    fs::rename(staging.path(), &dest)?;
    tx_engine::sync_parent(&dest)?;
    Ok(seal)
}

/// Reserve and verify the key before acquiring any target lock. On error
/// the callback drops its entire lock set before cleanup touches the vault.
pub(super) fn with_key(
    manager: &OperationCoordinator,
    manifest: &Manifest,
    vault: &dyn CredentialVault,
    operation: impl FnOnce(&ArchiveKey) -> Result<String, WorkbenchError>,
) -> Result<String, WorkbenchError> {
    let dest = snapshot_root(manager)?.join(&manifest.snapshot.id);
    let body = serde_json::to_vec(manifest)?;
    let id = slot(manifest);
    if vault.get(&id)?.is_some() || dest.try_exists()? {
        return Err(invalid());
    }
    let mut secret = Zeroizing::new([0u8; 96]);
    SystemRandom::new()
        .fill(&mut secret[..32])
        .map_err(|_| missing_key())?;
    secret[32..].copy_from_slice(sha256_hex(&body).as_bytes());
    let result = (|| {
        vault.put(&id, secret.as_slice())?;
        if !vault
            .get(&id)?
            .is_some_and(|saved| saved.as_slice() == secret.as_slice())
        {
            return Err(missing_key());
        }
        let key = ArchiveKey::load(manifest, vault)?;
        operation(&key)
    })();
    if result.is_err() && !dest.try_exists()? {
        vault.remove(&id)?;
    }
    result
}

#[cfg(test)]
#[test]
fn damaged_wal_checksum_is_rejected_before_sqlite_can_discard_the_tail() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let conn = db(&base.join("real.sqlite"), true).unwrap();
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE test(v); INSERT INTO test VALUES(5);").unwrap();
    let mut bytes = fs::read(base.join("real.sqlite-wal")).unwrap();
    drop(conn);
    let fixture = base.join("copy.sqlite-wal");
    let size = bytes.len() as u64;
    fs::write(&fixture, &bytes).unwrap();
    assert!(committed_frame(&fixture, size).unwrap() > 0);
    for index in [24, 32 + 16, bytes.len() - 1] {
        bytes[index] ^= 1;
        fs::write(&fixture, &bytes).unwrap();
        assert!(
            committed_frame(&fixture, size).is_err(),
            "damaged byte at {index}"
        );
        bytes[index] ^= 1;
    }
}
