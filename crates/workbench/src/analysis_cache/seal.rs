//! Authenticate analysis metadata against its expected cache key before decoding.
//! Loader specifiers can contain paths and URLs, so keep the payload private too.
use std::{io, path::Path};

#[cfg(windows)]
pub(super) struct Seal;

#[cfg(windows)]
impl Seal {
    pub(super) fn open(_dir: &Path) -> io::Result<Self> {
        Ok(Self)
    }

    pub(super) fn read(dir: &Path) -> io::Result<Self> {
        Self::open(dir)
    }

    pub(super) fn protect(&self, context: &[u8; 32], bytes: Vec<u8>) -> Option<Vec<u8>> {
        Self::crypt(context, bytes, true)
    }

    pub(super) fn unprotect(&self, context: &[u8; 32], bytes: Vec<u8>) -> Option<Vec<u8>> {
        Self::crypt(context, bytes, false)
    }

    fn crypt(context: &[u8; 32], mut bytes: Vec<u8>, protect: bool) -> Option<Vec<u8>> {
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::{
            Foundation::LocalFree,
            Security::Cryptography::{
                CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
            },
        };
        use zeroize::Zeroize;

        let entropy = [b"CCA/js-analysis/v1".as_slice(), context].concat();
        let input = CRYPT_INTEGER_BLOB {
            cbData: bytes.len().try_into().ok()?,
            pbData: bytes.as_mut_ptr(),
        };
        let extra = CRYPT_INTEGER_BLOB {
            cbData: entropy.len() as u32,
            pbData: entropy.as_ptr().cast_mut(),
        };
        let mut output = CRYPT_INTEGER_BLOB::default();
        // SAFETY: the input slices live throughout the call. DPAPI allocates a
        // separate output buffer, which is copied and freed before returning.
        unsafe {
            let ok = if protect {
                CryptProtectData(
                    &input,
                    null(),
                    &extra,
                    null(),
                    null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            } else {
                CryptUnprotectData(
                    &input,
                    null_mut(),
                    &extra,
                    null(),
                    null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            };
            if ok == 0 || output.pbData.is_null() {
                return None;
            }
            let data = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
            bytes.clear();
            // The DPAPI envelope is slightly larger than the original data.
            // Avoid doubling the input buffer while both allocations are live.
            let reserved = bytes.try_reserve_exact(data.len());
            if reserved.is_ok() {
                bytes.extend_from_slice(data);
            }
            if !protect {
                data.zeroize();
            }
            LocalFree(output.pbData.cast());
            reserved.ok()?;
        }
        Some(bytes)
    }
}

#[cfg(unix)]
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};

#[cfg(unix)]
pub(super) struct Seal(aead::LessSafeKey);

#[cfg(unix)]
impl Seal {
    const KEY: &'static str = "seal-v1.key";

    pub(super) fn read(dir: &Path) -> io::Result<Self> {
        Self::key(dir, false)
    }

    pub(super) fn open(dir: &Path) -> io::Result<Self> {
        Self::key(dir, true)
    }

    // The caller holds the cache lock. Pin the private directory and never
    // follow links when opening either the key or a crashed writer's staging file.
    fn key(dir: &Path, write: bool) -> io::Result<Self> {
        use ring::digest::{digest, SHA256};
        use rustix::fs::{self, AtFlags, Mode, OFlags};
        use std::{
            fs::File,
            io::{Read, Write},
            os::unix::fs::MetadataExt,
        };
        use zeroize::Zeroizing;

        const TMP: &str = "seal-v1.key.tmp";
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        let directory = fs::open(dir, flags | OFlags::DIRECTORY, Mode::empty())?;
        let private_file = |name: &str| -> io::Result<Option<File>> {
            let file = match fs::openat(&directory, name, flags, Mode::empty()) {
                Ok(fd) => File::from(fd),
                Err(rustix::io::Errno::NOENT) => return Ok(None),
                Err(error) => return Err(error.into()),
            };
            let meta = file.metadata()?;
            if !meta.is_file()
                || meta.nlink() != 1
                || meta.mode() & 0o777 != 0o600
                || meta.uid() != rustix::process::geteuid().as_raw()
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Ok(Some(file))
        };

        // Detect truncated or damaged keys, including same-size corruption.
        // Rotate only a private, regular key file. Old entries then miss.
        let mut key = Zeroizing::new([0u8; 32]);
        let valid = if let Some(mut file) = private_file(Self::KEY)? {
            let mut checksum = [0u8; 32];
            file.metadata()?.len() == 64 && {
                file.read_exact(&mut *key)?;
                file.read_exact(&mut checksum)?;
                digest(&SHA256, &*key).as_ref() == checksum
            }
        } else {
            false
        };
        if !valid {
            if !write {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if private_file(TMP)?.is_some() {
                fs::unlinkat(&directory, TMP, AtFlags::empty())?;
            }
            SystemRandom::new()
                .fill(&mut *key)
                .map_err(|_| io::ErrorKind::Other)?;
            let mut file = File::from(fs::openat(
                &directory,
                TMP,
                OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::RUSR | Mode::WUSR,
            )?);
            file.write_all(&*key)?;
            file.write_all(digest(&SHA256, &*key).as_ref())?;
            file.sync_all()?;
            fs::renameat(&directory, TMP, &directory, Self::KEY)?;
            fs::fsync(&directory)?;
        }
        let key = aead::UnboundKey::new(&aead::CHACHA20_POLY1305, &*key)
            .map_err(|_| io::ErrorKind::InvalidData)?;
        Ok(Self(aead::LessSafeKey::new(key)))
    }

    pub(super) fn protect(&self, context: &[u8; 32], mut bytes: Vec<u8>) -> Option<Vec<u8>> {
        let mut nonce = [0u8; aead::NONCE_LEN];
        SystemRandom::new().fill(&mut nonce).ok()?;
        bytes
            .try_reserve_exact(aead::CHACHA20_POLY1305.tag_len() + nonce.len())
            .ok()?;
        self.0
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(context),
                &mut bytes,
            )
            .ok()?;
        bytes.extend_from_slice(&nonce);
        Some(bytes)
    }

    pub(super) fn unprotect(&self, context: &[u8; 32], mut bytes: Vec<u8>) -> Option<Vec<u8>> {
        let offset = bytes.len().checked_sub(aead::NONCE_LEN)?;
        let nonce = aead::Nonce::try_assume_unique_for_key(&bytes[offset..]).ok()?;
        let len = self
            .0
            .open_in_place(nonce, aead::Aad::from(context), &mut bytes[..offset])
            .ok()?
            .len();
        bytes.truncate(len);
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopen_authenticates_context_and_payload() {
        let dir = tempfile::tempdir().unwrap();
        let data = b"private loader specifier";
        let mut bytes = Seal::open(dir.path())
            .unwrap()
            .protect(&[1; 32], data.to_vec())
            .unwrap();
        assert!(!bytes.windows(data.len()).any(|w| w == data));
        let seal = Seal::open(dir.path()).unwrap();
        assert_eq!(seal.unprotect(&[1; 32], bytes.clone()).unwrap(), data);
        assert!(seal.unprotect(&[2; 32], bytes.clone()).is_none());
        let middle = bytes.len() / 2;
        bytes[middle] ^= 1;
        assert!(seal.unprotect(&[1; 32], bytes).is_none());
        assert!(seal.unprotect(&[1; 32], vec![0; 5]).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn damaged_key_rotates_and_links_are_rejected() {
        use std::{
            fs,
            os::unix::fs::{symlink, MetadataExt},
        };
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(Seal::KEY);
        assert!(Seal::read(dir.path()).is_err());
        assert!(!file.exists());
        let seal = Seal::open(dir.path()).unwrap();
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
        let old = seal.protect(&[0; 32], vec![1]).unwrap();
        fs::write(&file, [0; 64]).unwrap();
        assert!(Seal::read(dir.path()).is_err());
        assert_eq!(fs::read(&file).unwrap(), [0; 64]);
        let rotated = Seal::open(dir.path()).unwrap();
        assert!(rotated.unprotect(&[0; 32], old).is_none());
        let other = dir.path().join("other");
        fs::hard_link(&file, &other).unwrap();
        assert!(Seal::open(dir.path()).is_err());
        fs::remove_file(&file).unwrap();
        symlink(&other, &file).unwrap();
        assert!(Seal::open(dir.path()).is_err());
    }
}
