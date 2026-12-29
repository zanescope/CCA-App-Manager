use super::{bytes, check_interruptions, Entries, Slot, BLOCK_SIZE};
use crate::{
    vault::CredentialVault, Client, ConnectionEngine, ConnectionError, EndpointPolicy,
    OfficialProfile, ProviderProfile, SecretBytes, Selection,
};
use serde_json::{json, Value};
use std::{fs, sync::Mutex};
use tx_engine::{sha256_hex, AuditRecord, AuditSink, SharedStateRoot};

fn directory(store: &Entries) -> (String, Value) {
    let entries = store.items.borrow();
    let (key, value) = entries.iter().find(|(k, _)| !k.contains("/bank-")).unwrap();
    (key.clone(), serde_json::from_slice(value).unwrap())
}

#[test]
fn legacy_snapshots_are_read_without_rewriting_and_only_use_v2_if_blocks_are_saved() {
    for staged in [false, true] {
        let store = Entries::default();
        let id = "legacy-slot";
        let slot = Slot::new(&store, id);
        let owner = sha256_hex(id.as_bytes());
        let key = format!("org.cca-app-manager.connections/v1/{owner}");
        let original = bytes(BLOCK_SIZE * 3, 15);
        let compressed = zstd::bulk::compress(&original, 3).unwrap();
        assert!(compressed.len() <= BLOCK_SIZE);
        let packed = json!({"bank":1,"bytes":compressed.len(),"hash":sha256_hex(&compressed),
            "zstd":{"decoded_bytes":original.len(),"decoded_hash":sha256_hex(&original)}});
        let raw = json!({"bank":0,"bytes":3,"hash":sha256_hex(b"raw")});
        let mut old = json!({"version":2, "owner":owner, "active":packed, "spare":null});
        if staged {
            old["active"] = raw.clone();
            old["spare"] = packed;
            store
                .items
                .borrow_mut()
                .insert(format!("{key}/bank-0/0"), b"raw".to_vec());
        } else {
            store
                .items
                .borrow_mut()
                .insert(format!("{key}/bank-1/0"), compressed);
        }
        let set = |value: &Value| {
            store
                .items
                .borrow_mut()
                .insert(key.clone(), serde_json::to_vec(value).unwrap());
        };
        let mut invalid = old.clone();
        invalid["owner"] = sha256_hex(b"other-slot").into();
        set(&invalid);
        assert!(slot.get().is_err());
        let mut invalid = old.clone();
        invalid["version"] = 3.into();
        set(&invalid);
        assert!(slot.get().is_err());
        set(&json!({"version":2, "owner":owner, "active":raw, "spare":null}));
        assert!(slot.get().is_err());
        set(&old);
        let before = store.items.borrow().clone();
        assert_eq!(directory(&store).1["version"], 2);
        assert_eq!(
            slot.get().unwrap().unwrap().as_slice(),
            if staged { b"raw" } else { original.as_slice() }
        );
        assert_eq!(store.operations.get(), 0);
        assert_eq!(*store.items.borrow(), before);
        slot.put(&original).unwrap();
        assert_eq!(directory(&store).1["version"], 1);
        assert_eq!(slot.get().unwrap().unwrap().as_slice(), original);
        slot.remove().unwrap();
        assert!(store.items.borrow().is_empty());
    }
}

#[test]
fn raw_snapshots_are_read_without_rewriting_and_packed_blocks_use_version_one() {
    let store = Entries::default();
    let id = "raw-slot";
    let owner = sha256_hex(id.as_bytes());
    let key = format!("org.cca-app-manager.connections/v1/{owner}");
    let original = bytes(BLOCK_SIZE * 3, 15);
    let old = json!({
        "version": 1, "owner": owner, "spare": null,
        "active": { "bank": 1, "bytes": original.len(), "hash": sha256_hex(&original) }
    });
    store
        .items
        .borrow_mut()
        .insert(key.clone(), serde_json::to_vec(&old).unwrap());
    for (i, part) in original.chunks(BLOCK_SIZE).enumerate() {
        store
            .items
            .borrow_mut()
            .insert(format!("{key}/bank-1/{i}"), part.to_vec());
    }
    let slot = Slot::new(&store, id);
    assert_eq!(slot.get().unwrap().unwrap().as_slice(), original);
    assert_eq!(store.operations.get(), 0);
    slot.put(&original).unwrap();
    assert_eq!(directory(&store).1["version"], 1);
    assert!(directory(&store).1["active"]["zstd"].is_object());
    assert_eq!(directory(&store).1["snapshotOwner"], owner);
    assert!(directory(&store).1.get("owner").is_none());
    #[derive(serde::Deserialize)]
    struct RawOnly {
        owner: String,
    }
    assert!(serde_json::from_value::<RawOnly>(directory(&store).1).is_err());
    assert_eq!(store.items.borrow().len(), 2);
    assert_eq!(slot.get().unwrap().unwrap().as_slice(), original);
    slot.put(b"small").unwrap();
    assert_eq!(directory(&store).1["version"], 1);
    assert!(directory(&store).1["active"].get("zstd").is_none());
    assert_eq!(directory(&store).1["owner"], owner);
    assert_eq!(
        serde_json::from_value::<RawOnly>(directory(&store).1)
            .unwrap()
            .owner,
        owner
    );
    assert!(directory(&store).1.get("snapshotOwner").is_none());
    assert_eq!(slot.get().unwrap().unwrap().as_slice(), b"small");
    slot.remove().unwrap();
    Slot::new(&store, "test-provider-library")
        .put(&original)
        .unwrap();
    assert_eq!(directory(&store).1["version"], 1);
}

#[test]
fn interrupted_updates_between_raw_and_packed_banks_preserve_whole_multiblock_values() {
    let random: Vec<_> = (0u32..256)
        .flat_map(|i| {
            ring::digest::digest(&ring::digest::SHA256, &i.to_be_bytes())
                .as_ref()
                .to_vec()
        })
        .collect();
    let repeated = random.repeat(4);
    let store = Entries::default();
    let id = "multi-intent";
    let slot = Slot::new(&store, id);
    slot.put(&random).unwrap();
    assert_eq!(directory(&store).1["version"], 1);
    assert!(directory(&store).1["active"].get("zstd").is_none());
    slot.put(&repeated).unwrap();
    assert_eq!(directory(&store).1["version"], 1);
    assert!(directory(&store).1["active"]["zstd"].is_object());
    assert!(store.items.borrow().len() > 2);
    check_interruptions(id, &random, &repeated);
    check_interruptions(id, &repeated, &random);
}

#[test]
fn damaged_or_oversized_snapshots_fail_closed_before_use_or_reclamation() {
    let store = Entries::default();
    let slot = Slot::new(&store, "damaged-slot");
    slot.put(&bytes(BLOCK_SIZE * 10, 2)).unwrap();
    let (key, valid) = directory(&store);
    let set = |dir: &Value| {
        store
            .items
            .borrow_mut()
            .insert(key.clone(), serde_json::to_vec(dir).unwrap());
    };
    for (field, value) in [
        ("decoded_bytes", json!(u32::MAX)),
        ("decoded_bytes", json!(BLOCK_SIZE * 10 + 1)),
        ("decoded_hash", json!("0".repeat(64))),
    ] {
        let mut dir = valid.clone();
        dir["active"]["zstd"][field] = value;
        set(&dir);
        assert!(slot.get().is_err());
    }
    let mut dir = valid.clone();
    dir["spare"] = dir["active"].take();
    dir["spare"]["bytes"] = json!(u32::MAX);
    set(&dir);
    assert!(slot.remove().is_err());
    assert!(slot.put(b"new").is_err());
    let mut dir = valid;
    let block = format!("{key}/bank-0/0");
    let mut packed = store.items.borrow()[&block].clone();
    packed.push(0);
    dir["active"]["bytes"] = json!(packed.len());
    dir["active"]["hash"] = json!(sha256_hex(&packed));
    store.items.borrow_mut().insert(block, packed);
    set(&dir);
    assert!(slot.get().is_err());
}

// Exercise the real storage layout with a deterministic quota, without touching
// the user's native credential store or requiring a desktop session.
impl CredentialVault for Mutex<Entries> {
    fn get(&self, id: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        Slot::new(&*self.lock().unwrap(), id).get()
    }
    fn put(&self, id: &str, data: &[u8]) -> Result<(), ConnectionError> {
        let store = self.lock().unwrap();
        let result = Slot::new(&*store, id).put(data);
        if matches!(result, Err(ConnectionError::VaultFull)) {
            store.full_on_intent.set(id.ends_with("-intent"));
        }
        result
    }
    fn remove(&self, id: &str) -> Result<(), ConnectionError> {
        Slot::new(&*self.lock().unwrap(), id).remove()
    }
}

struct Audit;
impl AuditSink for Audit {
    fn append_idempotent(&self, _: AuditRecord) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn large_antigravity_switch_under_quota_rolls_back_retries_and_restores_exact_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let home = root.join("config");
    fs::create_dir(&home).unwrap();
    let path = home.join("config.json");
    let grants: Vec<_> = (0u32..1100)
        .map(|i| json!({"fingerprint":sha256_hex(&i.to_be_bytes()),"permission":"allow"}))
        .collect();
    let config = json!({"userSettings":{"globalPermissionGrants":grants}});
    let before = format!("{config}\r\n");
    assert!(before.len() > 110_000);
    fs::write(&path, &before).unwrap();
    let vault = Mutex::new(Entries::default());
    let engine = ConnectionEngine {
        vault: &vault,
        audit: &Audit,
        shared: &SharedStateRoot::with_base_dir(root.join("state")),
        flavor: "test",
        endpoints: &EndpointPolicy {
            allow_custom_endpoints: true,
            ..Default::default()
        },
    };
    let client = Client::Antigravity;
    let profile = ProviderProfile {
        base_url: "https://gateway.fixture.test".into(),
        wire_protocol: Some("genai".into()),
        model: "fixture-model".into(),
        sonnet_model: None,
        opus_model: None,
        haiku_model: None,
        subagent_model: None,
        context_window: None,
    };
    engine
        .save_provider(&home, client, &profile, "fixture-key")
        .unwrap();
    let apply = |selection| {
        let preview = engine.preview(&home, client, selection)?;
        engine.confirm(&home, client, selection, &preview.confirmation, &|| Ok(()))
    };
    let saved = vault.lock().unwrap().items.borrow().clone();
    // First exhaust the store during the slot write. Then give it enough
    // room for the slot but only part of the intent, as in the Windows failure.
    for (limit, during_intent) in [(10, false), (24, true)] {
        vault.lock().unwrap().limit.set(Some(limit));
        assert!(matches!(
            apply(Selection::SavedProvider),
            Err(ConnectionError::VaultFull)
        ));
        assert_eq!(vault.lock().unwrap().full_on_intent.get(), during_intent);
        assert_eq!(*vault.lock().unwrap().items.borrow(), saved);
        assert_eq!(fs::read(&path).unwrap(), before.as_bytes());
        assert!(!engine.status(&home, client).unwrap().recovery_pending);
    }

    vault.lock().unwrap().limit.set(Some(80));
    assert_eq!(
        apply(Selection::SavedProvider).unwrap(),
        crate::Slot::Provider
    );
    let live: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(live["gateway"]["wireProtocol"], "genai");
    assert_eq!(live["models"]["defaultModelId"], "fixture-model");
    assert_eq!(live["userSettings"], config["userSettings"]);
    assert_eq!(
        apply(Selection::Official(OfficialProfile)).unwrap(),
        crate::Slot::Official
    );
    assert_eq!(fs::read(&path).unwrap(), before.as_bytes());
    let peak = vault.lock().unwrap().peak.get();
    eprintln!(
        "Antigravity config: {} bytes, peak: {peak} native entries",
        before.len()
    );
    assert!(peak <= 80);
}
