use super::{
    bank::{NativeEntries, Slot, BLOCK_SIZE},
    ConnectionError, SecretBytes,
};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
};

mod snapshots;

#[derive(Default)]
struct Entries {
    items: RefCell<BTreeMap<String, Vec<u8>>>,
    operations: Cell<usize>,
    fail_at: Cell<Option<usize>>,
    limit: Cell<Option<usize>>,
    peak: Cell<usize>,
    full_on_intent: Cell<bool>,
}

impl Entries {
    fn mutating(&self) -> Result<(), ConnectionError> {
        let index = self.operations.get();
        self.operations.set(index + 1);
        if self.fail_at.get() == Some(index) {
            Err(ConnectionError::Vault(
                "injected credential store interruption".into(),
            ))
        } else {
            Ok(())
        }
    }
}

impl NativeEntries for Entries {
    fn read(&self, key: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        Ok(self.items.borrow().get(key).cloned().map(SecretBytes::new))
    }

    fn write(&self, key: &str, value: &[u8]) -> Result<(), ConnectionError> {
        self.mutating()?;
        assert!(value.len() <= BLOCK_SIZE);
        let mut items = self.items.borrow_mut();
        if self.limit.get() == Some(items.len()) && !items.contains_key(key) {
            return Err(ConnectionError::VaultFull);
        }
        items.insert(key.into(), value.to_vec());
        self.peak.set(self.peak.get().max(items.len()));
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<(), ConnectionError> {
        self.mutating()?;
        self.items.borrow_mut().remove(key);
        Ok(())
    }
}

fn bytes(size: usize, salt: usize) -> Vec<u8> {
    (0..size).map(|i| ((i + salt) % 256) as u8).collect()
}

fn mutation_count(id: &str, replace: bool, before: &[u8], after: &[u8]) -> usize {
    let store = Entries::default();
    let slot = Slot::new(&store, id);
    slot.put(before).unwrap();
    store.operations.set(0);
    if replace {
        slot.put(after).unwrap();
    } else {
        slot.remove().unwrap();
    }
    store.operations.get()
}

#[test]
fn interrupted_native_writes_expose_only_whole_generations_and_clean_both_banks_on_retry() {
    let old = bytes(BLOCK_SIZE * 3 + 1, 17);
    let new = bytes(BLOCK_SIZE * 2 + 307, 43);
    check_interruptions("first/official/oauth", &old, &new);
}

fn check_interruptions(id: &str, old: &[u8], new: &[u8]) {
    for replace in [true, false] {
        let count = mutation_count(id, replace, old, new);
        for index in 0..count {
            let store = Entries::default();
            let other = Slot::new(&store, "second/official/oauth");
            other.put(&[4, 0, 255]).unwrap();
            let other_keys = store.items.borrow().keys().cloned().collect::<Vec<_>>();
            let slot = Slot::new(&store, id);
            slot.put(old).unwrap();
            store.operations.set(0);
            store.fail_at.set(Some(index));
            let failed = if replace {
                slot.put(new)
            } else {
                slot.remove()
            };
            assert!(failed.is_err());
            store.fail_at.set(None);
            let reopened = Slot::new(&store, id);
            match reopened.get().unwrap() {
                Some(visible) => assert!(
                    visible.as_slice() == old || (replace && visible.as_slice() == new),
                    "mixed credential generation at operation {index}"
                ),
                None => assert!(!replace),
            }
            if replace {
                reopened.put(new).unwrap();
                assert!(reopened.get().unwrap().unwrap().as_slice() == new);
            }
            reopened.remove().unwrap();
            assert!(reopened.get().unwrap().is_none());
            assert_eq!(
                store.items.borrow().keys().cloned().collect::<Vec<_>>(),
                other_keys
            );
            assert!(other.get().unwrap().unwrap().as_slice() == [4, 0, 255]);
        }
    }
}

#[test]
fn interrupted_first_snapshot_keeps_absence_distinct_from_empty_and_removes_staging_entries() {
    for value in [Vec::new(), bytes(BLOCK_SIZE * 2 + 1, 9)] {
        let completed = Entries::default();
        Slot::new(&completed, "new/official/oauth")
            .put(&value)
            .unwrap();
        for step in 0..completed.operations.get() {
            let store = Entries::default();
            let slot = Slot::new(&store, "new/official/oauth");
            store.fail_at.set(Some(step));
            assert!(slot.put(&value).is_err());
            store.fail_at.set(None);
            let reopened = Slot::new(&store, "new/official/oauth");
            assert!(reopened.get().unwrap().is_none());
            reopened.remove().unwrap();
            assert!(store.items.borrow().is_empty());
            reopened.put(&value).unwrap();
            assert!(reopened.get().unwrap().unwrap().as_slice() == value);
            reopened.remove().unwrap();
            assert!(store.items.borrow().is_empty());
        }
    }
}

#[test]
fn missing_empty_and_raw_bytes_stay_distinct_and_damaged_or_rebound_snapshots_fail_closed() {
    let store = Entries::default();
    let a = Slot::new(&store, "A");
    let b = Slot::new(&store, "B");
    assert!(a.get().unwrap().is_none());
    a.put(&[]).unwrap();
    assert!(a.get().unwrap().unwrap().as_slice().is_empty());
    b.put(&[0, 128, 255]).unwrap();
    // Simulate a corrupt directory that has been copied from the other profile.
    let a_key = store
        .items
        .borrow()
        .keys()
        .find(|key| key.ends_with(&tx_engine::sha256_hex(b"A")))
        .unwrap()
        .clone();
    let b_key = store
        .items
        .borrow()
        .keys()
        .find(|key| key.ends_with(&tx_engine::sha256_hex(b"B")))
        .unwrap()
        .clone();
    let original = store.items.borrow()[&a_key].clone();
    let foreign = store.items.borrow()[&b_key].clone();
    store.items.borrow_mut().insert(a_key.clone(), foreign);
    assert!(a.get().is_err());
    assert!(a.remove().is_err());
    assert!(b.get().unwrap().unwrap().as_slice() == [0, 128, 255]);
    store.items.borrow_mut().insert(a_key, original);
    let member = store
        .items
        .borrow()
        .keys()
        .find(|key| key.starts_with(&format!("{b_key}/bank-")))
        .unwrap()
        .clone();
    store.items.borrow_mut().get_mut(&member).unwrap()[0] ^= 1;
    assert!(b.get().is_err());
    store.items.borrow_mut().remove(&member);
    assert!(b.get().is_err());
    b.remove().unwrap();
    a.remove().unwrap();
    assert!(store.items.borrow().is_empty());
}

#[cfg(not(windows))]
#[test]
fn windows_portal_secrets_cannot_report_success_on_other_hosts() {
    let flavor = "fixture";
    let store = super::GatewayStore::default();
    let route = super::GatewayCredential {
        secret_ref: super::GatewayCredential::next_target(flavor, ""),
        generation: "fixture-1".into(),
        gateway_url: "https://gateway.invalid/v1".into(),
        wire_protocol: "openai".into(),
    };
    assert!(route.publish(&store, flavor, "fixture").is_err());
    assert!(store.clear_flavor(flavor).is_err());
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
#[test]
#[ignore = "requires an unlocked native user credential store; uses a unique, disposable application entry"]
fn native_credential_store_roundtrips_binary_overwrites_and_deletes_disposable_entry() {
    use super::{CredentialVault, SystemVault};

    struct FixtureId(String);
    impl Drop for FixtureId {
        fn drop(&mut self) {
            let _ = SystemVault.remove(&self.0);
        }
    }

    let id = FixtureId(tx_engine::next_tx_id("test-native-connections-vault"));
    assert!(SystemVault.get(&id.0).unwrap().is_none());
    let credential = bytes(8 * 1024 + 1, 19);
    SystemVault.put(&id.0, &credential).unwrap();
    assert!(SystemVault.get(&id.0).unwrap().unwrap().as_slice() == credential);
    SystemVault.put(&id.0, &[0, 255]).unwrap();
    assert!(SystemVault.get(&id.0).unwrap().unwrap().as_slice() == [0, 255]);
    SystemVault.put(&id.0, &[]).unwrap();
    assert!(SystemVault
        .get(&id.0)
        .unwrap()
        .unwrap()
        .as_slice()
        .is_empty());
    SystemVault.remove(&id.0).unwrap();
    assert!(SystemVault.get(&id.0).unwrap().is_none());

    // Keep the raw multi-block check above, then exercise a packed generation
    // and a subsequent v1 overwrite with the same native backend.
    let id = FixtureId(format!(
        "{}-slot",
        tx_engine::next_tx_id("test-native-connections-vault")
    ));
    assert!(SystemVault.get(&id.0).unwrap().is_none());
    let snapshot = bytes(249_511, 29);
    SystemVault.put(&id.0, &snapshot).unwrap();
    assert_eq!(
        SystemVault.get(&id.0).unwrap().unwrap().as_slice(),
        snapshot
    );
    SystemVault.put(&id.0, b"raw").unwrap();
    assert_eq!(SystemVault.get(&id.0).unwrap().unwrap().as_slice(), b"raw");
    SystemVault.remove(&id.0).unwrap();
    assert!(SystemVault.get(&id.0).unwrap().is_none());
}

#[test]
fn route_credentials_are_bound_to_the_published_url_wire_generation_and_flavor() {
    use super::GatewayCredential;
    let route: GatewayCredential = serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/disk-v1/gateway.json"
    ))
    .unwrap();
    let store = Entries::default();
    route.store_in(&store, "Fixture-Aa", "new-secret").unwrap();
    assert_eq!(
        route.read_from(&store, "Fixture-Aa").unwrap().as_slice(),
        b"new-secret"
    );
    assert!(route.read_from(&store, "fixture-aa").is_err());
    for which in 0..3 {
        let mut stale = route.clone();
        match which {
            0 => stale.gateway_url = "https://other.example.org/v1".into(),
            1 => stale.wire_protocol = "genai".into(),
            _ => stale.generation.push('2'),
        }
        assert!(stale.read_from(&store, "Fixture-Aa").is_err());
    }
    let mut rotated = route.clone();
    rotated.generation.push('2');
    rotated.secret_ref = GatewayCredential::next_target("Fixture-Aa", &route.secret_ref);
    rotated
        .store_in(&store, "Fixture-Aa", "next-secret")
        .unwrap();
    assert_eq!(
        route.read_from(&store, "Fixture-Aa").unwrap().as_slice(),
        b"new-secret"
    );
    assert_eq!(
        rotated.read_from(&store, "Fixture-Aa").unwrap().as_slice(),
        b"next-secret"
    );
}

#[test]
fn a_vault_read_never_creates_its_coordination_directory() {
    let base = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(tx_engine::next_tx_id("vault-read"));
    let store = Entries::default();
    let value = super::with_store_lock(&base, false, &store, "sample", |slot| slot.get()).unwrap();
    assert!(value.is_none());
    assert!(!base.exists());
}

#[test]
fn synchronous_gateway_read_binds_the_fixture_without_mutating_the_store() {
    use super::GatewayCredential;
    let flavor = "timing-fixture";
    let store = Entries::default();
    let route = GatewayCredential {
        secret_ref: GatewayCredential::next_target(flavor, ""),
        generation: "fixture-1".into(),
        gateway_url: "https://gateway.invalid/v1".into(),
        wire_protocol: "openai".into(),
    };
    route.store_in(&store, flavor, "fixture-value").unwrap();
    let payload = serde_json::to_vec(&route).unwrap();
    let writes = store.operations.get();
    let mut times = Vec::with_capacity(101);
    for _ in 0..101 {
        let start = std::time::Instant::now();
        let decoded: GatewayCredential = serde_json::from_slice(&payload).unwrap();
        let result = decoded.read_from(&store, flavor).unwrap();
        times.push(start.elapsed().as_nanos());
        assert_eq!(result.as_slice(), b"fixture-value");
    }
    assert_eq!(writes, store.operations.get());
    let first = times[0];
    times.sort_unstable();
    eprintln!(
        "in-memory fixture only, ns first {first} p50 {} p95 {}",
        times[50], times[95]
    );
}
