//! Explicit alternative to Secret Service. No automatic migration and no
//! D-Bus call inside the local lock. Existing keyring records stay untouched.
use super::{
    bank::{NativeEntries, BLOCK_SIZE},
    ConnectionError, SecretBytes,
};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tx_engine::private_store;

const PURPOSE: &[u8] = b"CCA-App-Manager/linux-vault/v1";
fn failed(_: std::io::Error) -> ConnectionError {
    ConnectionError::Vault("本机加密凭据库不可用，请检查密钥、权限和目录完整性。".into())
}
pub(super) struct Local(pub PathBuf);
impl Local {
    pub(super) fn current() -> Result<Self, ConnectionError> {
        let state = tx_engine::SharedStateRoot::default_persistent()
            .map_err(|_| ConnectionError::Vault("无法定位本机凭据目录。".into()))?;
        Ok(Self(state.base_dir().join("linux-vault")))
    }
    fn key(&self) -> PathBuf {
        self.0.join("key")
    }
    pub(super) fn active(&self) -> Result<bool, ConnectionError> {
        if !private_store::directory(&self.0, false).map_err(failed)? {
            return Ok(false);
        }
        let value = private_store::open(&self.0.join("enabled"), &self.key(), PURPOSE, 128)
            .map_err(failed)?;
        match value {
            Some(data) if data == PURPOSE => Ok(true),
            None => {
                // A crash after publishing the key can precede consent marker
                // publication. Never reclassify existing slots as a fresh vault.
                for entry in fs::read_dir(&self.0).map_err(failed)? {
                    if entry
                        .map_err(failed)?
                        .path()
                        .extension()
                        .is_some_and(|ext| ext == "bin")
                    {
                        return Err(ConnectionError::Vault(
                            "本机加密凭据库缺少启用标记，请恢复备份。".into(),
                        ));
                    }
                }
                Ok(false)
            }
            _ => Err(ConnectionError::Vault(
                "本机加密凭据库标记损坏，请先恢复备份。".into(),
            )),
        }
    }
    pub(super) fn enable(&self) -> Result<(), ConnectionError> {
        if self.active()? {
            return Ok(());
        }
        private_store::directory(&self.0, true).map_err(failed)?;
        private_store::save(&self.0.join("enabled"), &self.key(), PURPOSE, PURPOSE, true)
            .map_err(failed)
    }
    fn record(&self, key: &str) -> PathBuf {
        self.0
            .join(format!("{}.bin", tx_engine::sha256_hex(key.as_bytes())))
    }
    fn domain(&self, key: &str) -> Vec<u8> {
        [PURPOSE, b"\0", key.as_bytes()].concat()
    }
    pub(super) fn root(&self) -> &Path {
        &self.0
    }
}
impl NativeEntries for Local {
    fn read(&self, key: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        private_store::open(
            &self.record(key),
            &self.key(),
            &self.domain(key),
            BLOCK_SIZE as u64 + 28,
        )
        .map(|value| value.map(SecretBytes::new))
        .map_err(failed)
    }
    fn write(&self, key: &str, value: &[u8]) -> Result<(), ConnectionError> {
        if value.len() > BLOCK_SIZE {
            return Err(ConnectionError::Vault("本机凭据块过大。".into()));
        }
        private_store::save(
            &self.record(key),
            &self.key(),
            &self.domain(key),
            value,
            false,
        )
        .map_err(failed)
    }
    fn delete(&self, key: &str) -> Result<(), ConnectionError> {
        let path = self.record(key);
        if self.read(key)?.is_some() {
            fs::remove_file(&path).map_err(failed)?;
            tx_engine::sync_parent(&path).map_err(failed)?;
        }
        Ok(())
    }
}
#[test]
fn consent_enables_a_private_restartable_bank_without_read_side_effects() {
    use super::bank::Slot;
    let tmp = tempfile::tempdir().unwrap();
    let store = Local(tmp.path().join("vault"));
    assert!(!store.active().unwrap());
    assert!(!store.root().exists());
    store.enable().unwrap();
    let slot = Slot::new(&store, "sample");
    slot.put(&vec![9; 11000]).unwrap();
    let reopened = Local(store.0.clone());
    assert!(reopened.active().unwrap());
    assert_eq!(
        Slot::new(&reopened, "sample")
            .get()
            .unwrap()
            .unwrap()
            .as_slice(),
        vec![9; 11000]
    );
    slot.remove().unwrap();
    assert!(slot.get().unwrap().is_none());
}

#[test]
fn interrupted_enable_can_retry_but_lost_marker_on_populated_vault_is_not_a_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Local(tmp.path().join("vault"));
    store.enable().unwrap();
    let marker = store.root().join("enabled");
    fs::remove_file(&marker).unwrap();
    assert!(!store.active().unwrap());
    store.enable().unwrap();
    store.write("test", b"fixture").unwrap();
    fs::remove_file(marker).unwrap();
    assert!(store.active().is_err());
    assert!(store.enable().is_err());
}
