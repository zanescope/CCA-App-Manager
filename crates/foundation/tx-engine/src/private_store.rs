//! Owner-only, purpose-bound Unix storage for small local records.
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
};

fn denied() -> io::Error {
    io::Error::from(io::ErrorKind::PermissionDenied)
}
fn valid(path: &Path) -> io::Result<()> {
    crate::checked_path(path).map(|_| ()).map_err(|_| denied())
}

pub fn directory(path: &Path, create: bool) -> io::Result<bool> {
    valid(path)?;
    if create {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)?;
    }
    match fs::symlink_metadata(path) {
        Ok(m)
            if m.is_dir()
                && m.uid() == rustix::process::geteuid().as_raw()
                && m.mode() & 0o077 == 0 =>
        {
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        _ => Err(denied()),
    }
}

fn validate(m: &fs::Metadata) -> io::Result<()> {
    if m.is_file()
        && m.nlink() == 1
        && m.uid() == rustix::process::geteuid().as_raw()
        && m.mode() & 0o777 == 0o600
    {
        Ok(())
    } else {
        Err(denied())
    }
}

pub fn read(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    valid(path)?;
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => validate(&other?)?,
    }
    let f = OpenOptions::new()
        .read(true)
        .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32)
        .open(path)?;
    let m = f.metadata()?;
    validate(&m)?;
    if m.len() > limit {
        return Err(denied());
    }
    let mut bytes = Vec::new();
    f.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != m.len() {
        return Err(denied());
    }
    Ok(Some(bytes))
}
fn create(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}
/// Never replace a key. A lost or unsafe key cannot authorize regenerating
/// plaintext from existing ciphertext.
fn key(path: &Path, initialize: bool) -> io::Result<aead::LessSafeKey> {
    let mut bytes = match read(path, 32)? {
        Some(bytes) => bytes,
        None if initialize => {
            let mut bytes = vec![0; 32];
            SystemRandom::new().fill(&mut bytes).map_err(|_| denied())?;
            let tmp = crate::tx_scoped_sibling_path(path, &crate::next_tx_id("key"), "tmp");
            let result = create(&tmp, &bytes).and_then(|()| crate::publish_new(&tmp, path));
            let _ = fs::remove_file(&tmp);
            match result {
                Ok(()) => bytes,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    read(path, 32)?.ok_or_else(denied)?
                }
                Err(e) => return Err(e),
            }
        }
        None => return Err(denied()),
    };
    let unbound = aead::UnboundKey::new(&aead::CHACHA20_POLY1305, &bytes).map_err(|_| denied())?;
    bytes.fill(0);
    Ok(aead::LessSafeKey::new(unbound))
}

pub fn open(
    path: &Path,
    key_path: &Path,
    domain: &[u8],
    limit: u64,
) -> io::Result<Option<Vec<u8>>> {
    let Some(mut bytes) = read(path, limit)? else {
        return Ok(None);
    };
    if bytes.len() < 28 {
        return Err(denied());
    }
    let (nonce, body) = bytes.split_at_mut(12);
    let nonce = aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| denied())?;
    let plain = key(key_path, false)?
        .open_in_place(nonce, aead::Aad::from(domain), body)
        .map_err(|_| denied())?;
    let len = plain.len();
    bytes.copy_within(12..12 + len, 0);
    bytes[len..].fill(0);
    bytes.truncate(len);
    Ok(Some(bytes))
}

pub fn save(
    path: &Path,
    key_path: &Path,
    domain: &[u8],
    bytes: &[u8],
    initialize: bool,
) -> io::Result<()> {
    valid(path)?;
    let missing = match fs::symlink_metadata(path) {
        Ok(m) => {
            validate(&m)?;
            false
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => true,
        Err(e) => return Err(e),
    };
    let cipher = key(key_path, initialize && missing)?;
    let mut nonce = [0u8; 12];
    SystemRandom::new().fill(&mut nonce).map_err(|_| denied())?;
    let mut encrypted = bytes.to_vec();
    cipher
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(domain),
            &mut encrypted,
        )
        .map_err(|_| denied())?;
    let tmp = crate::tx_scoped_sibling_path(path, &crate::next_tx_id("private"), "tmp");
    let result = create(&tmp, &[nonce.as_slice(), &encrypted].concat())
        .and_then(|()| fs::rename(&tmp, path))
        .and_then(|()| crate::sync_parent(path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[test]
fn unix_records_reject_wrong_identity_loose_modes_and_corrupt_bytes() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let dir = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(crate::next_tx_id("private"));
    let file = dir.join("record");
    let key = dir.join("key");
    assert!(open(&file, &key, b"scope", 128).unwrap().is_none());
    assert!(!dir.exists());
    directory(&dir, true).unwrap();
    save(&file, &key, b"scope", b"synthetic-only", true).unwrap();
    assert_eq!(
        open(&file, &key, b"scope", 128).unwrap().unwrap(),
        b"synthetic-only"
    );
    assert!(open(&file, &key, b"other", 128).is_err());
    assert!(!fs::read(&file)
        .unwrap()
        .windows(14)
        .any(|s| s == b"synthetic-only"));
    for p in [&file, &key] {
        assert_eq!(fs::metadata(p).unwrap().mode() & 0o777, 0o600);
    }
    fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(open(&file, &key, b"scope", 128).is_err());
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    let mut b = fs::read(&file).unwrap();
    b[12] ^= 1;
    fs::write(&file, b).unwrap();
    assert!(open(&file, &key, b"scope", 128).is_err());
    let linked = dir.join("linked");
    symlink(&file, &linked).unwrap();
    assert!(save(&linked, &key, b"scope", b"bad", false).is_err());
    fs::remove_dir_all(dir).unwrap();
}
