use super::*;
use crate::{audit_store::AuditStore, path_guard::PathGuard, SharedStateRoot};
use connections::{ProviderProfile, SecretBytes};
use std::{collections::BTreeMap, fs, sync::Mutex};

#[derive(Default)]
struct TestVault(
    Mutex<BTreeMap<String, Vec<u8>>>,
    std::sync::atomic::AtomicBool,
);

impl CredentialVault for TestVault {
    fn get(&self, id: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .map(SecretBytes::new))
    }

    fn put(&self, id: &str, value: &[u8]) -> Result<(), ConnectionError> {
        self.0.lock().unwrap().insert(id.into(), value.to_vec());
        Ok(())
    }

    fn remove(&self, id: &str) -> Result<(), ConnectionError> {
        if id.ends_with("-intent") && self.1.swap(false, std::sync::atomic::Ordering::SeqCst) {
            return Err(ConnectionError::Busy);
        }
        self.0.lock().unwrap().remove(id);
        Ok(())
    }
}

fn coordinator(dir: &Path) -> OperationCoordinator {
    OperationCoordinator::new(
        SharedStateRoot::with_base_dir(dir.join("shared")),
        PathGuard::empty(),
        AuditStore::open(dir.join("audit.jsonl")),
        "fixture",
    )
    .with_antigravity_route_mirror(true)
}

fn profile(url: &str) -> ProviderProfile {
    serde_json::from_value(serde_json::json!({"base_url":url,"model":"fixture"})).unwrap()
}

#[test]
fn gateway_profile_list_uses_the_committed_route_while_another_profile_is_staged() {
    let dir = tempfile::tempdir().unwrap();
    let c = coordinator(dir.path());
    let home = dir.path().join("config");
    fs::create_dir(&home).unwrap();
    let vault = TestVault::default();
    let policy = EndpointPolicy {
        allowed_hosts: ["gateway.example".into()].into_iter().collect(),
        ..Default::default()
    };
    let engine = c.connection_engine(&policy, &vault);
    let client = Client::Antigravity;
    let current = profile("https://gateway.example");
    let key = "fixture-original";
    let selection = Selection::Provider(&current, key);
    let preview = engine.preview_portal_gateway(&home, selection).unwrap();
    engine
        .confirm_portal_gateway(
            &home,
            connections::ProfileChoice {
                selection,
                entry: Some(connections::ProfileEntry {
                    id: None,
                    name: Some("A"),
                }),
            },
            &preview.confirmation,
            &|| Ok(()),
            &|| Ok(()),
        )
        .unwrap();
    let config = home.join("config.json");
    let mut host: serde_json::Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    host["gateway"]["enabled"] = false.into();
    let bytes = serde_json::to_vec(&host).unwrap();
    fs::write(&config, &bytes).unwrap();
    let pointer = c
        .publish_antigravity_profile("provider", &current, key, false, GatewayPublication::Switch)
        .unwrap();
    let mut route = c.gateway_pointer().unwrap().unwrap();
    route.generation = "bound-generation".into();
    let write = |state: &super::super::antigravity_portal::AntigravityPortalRouteState| {
        fs::write(&pointer, serde_json::to_vec(state).unwrap()).unwrap();
    };
    write(&route);
    let list = || {
        c.gateway_profile_rows(&engine, &home, |binding, candidate| {
            if binding.generation != "bound-generation" || candidate != key {
                return Err(WorkbenchError::precondition("credential changed"));
            }
            Ok(())
        })
    };
    let a = list().unwrap().remove(0).id;
    let save = |id| {
        engine
            .save_provider_with_entry(
                &home,
                client,
                &ProviderProfile {
                    model: "future".into(),
                    ..current.clone()
                },
                "fixture-staged",
                Some(connections::ProfileEntry {
                    id,
                    name: Some(if id.is_some() { "A edited" } else { "B" }),
                }),
            )
            .unwrap()
            .saved_profile_id
            .unwrap()
    };
    let b = save(None);
    assert!(matches!(
        engine.portal_key_target(&home, client),
        Err(ConnectionError::Conflict)
    ));
    let before = vault.0.lock().unwrap().clone();
    let route_bytes = fs::read(&pointer).unwrap();
    let rows = list().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows
        .iter()
        .any(|row| row.id == a && row.is_active && !row.has_pending_changes));
    assert!(rows
        .iter()
        .any(|row| row.id == b && !row.is_active && !row.has_pending_changes));
    assert_eq!(fs::read(&pointer).unwrap(), route_bytes);
    assert_eq!(fs::read(&config).unwrap(), bytes);
    assert!(*vault.0.lock().unwrap() == before);
    for (field, value) in [
        ("gatewayUrl", "https://other.example/v1"),
        ("wireProtocol", "genai"),
        ("generation", "stale"),
        ("slot", "unknown"),
    ] {
        let mut changed = serde_json::to_value(&route).unwrap();
        changed[field] = value.into();
        fs::write(&pointer, serde_json::to_vec(&changed).unwrap()).unwrap();
        assert!(list().is_err(), "{field}");
    }
    write(&route);
    assert!(c
        .gateway_profile_rows(&engine, &home, |_, _| {
            let mut changed = route.clone();
            changed.slot = "official".into();
            write(&changed);
            Ok(())
        })
        .is_err());
    assert!(list().unwrap().iter().all(|row| !row.is_active));
    write(&route);
    assert_eq!(save(Some(&a)), a);
    let edited = list().unwrap();
    assert!(edited
        .iter()
        .any(|row| row.id == a && row.has_pending_changes && !row.is_active));
    assert!(edited.iter().all(|row| !row.is_active));
    engine.delete_provider_profile(&home, client, &a).unwrap();
    assert!(list()
        .unwrap()
        .iter()
        .all(|row| !row.is_active && !row.has_pending_changes));
    engine.delete_provider_profile(&home, client, &b).unwrap();
    assert!(list().unwrap().is_empty());
    assert_eq!(fs::read(&config).unwrap(), bytes);
}

#[test]
fn gateway_key_recovery_must_not_activate_a_hot_switched_official_session() {
    let dir = tempfile::tempdir().unwrap();
    let c = coordinator(dir.path());
    let home = dir.path().join("config");
    fs::create_dir(&home).unwrap();
    let vault = TestVault::default();
    let policy = EndpointPolicy {
        allowed_hosts: ["gateway.example".into()].into_iter().collect(),
        ..Default::default()
    };
    let profile = profile("https://gateway.example");
    let client = Client::Antigravity;
    let key = "fixture-secret";
    let engine = c.connection_engine(&policy, &vault);
    let selection = Selection::Provider(&profile, key);
    let preview = engine.preview(&home, client, selection).unwrap();
    let choice = connections::ProfileChoice {
        selection,
        entry: Some(connections::ProfileEntry {
            id: None,
            name: Some("fixture"),
        }),
    };
    engine
        .confirm_with_gate(
            &home,
            client,
            choice,
            &preview.confirmation,
            &|| Ok(()),
            &|| Ok(()),
        )
        .unwrap();
    engine
        .project_protected_gateway(&home, Slot::Provider)
        .unwrap();
    let path = c
        .publish_antigravity_profile("official", &profile, key, false, GatewayPublication::Switch)
        .unwrap();
    let config = home.join("config.json");
    let mut host: serde_json::Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    host["gateway"]["enabled"] = false.into();
    fs::write(&config, serde_json::to_vec(&host).unwrap()).unwrap();
    let before = fs::read(&path).unwrap();
    let target = engine.portal_key_target(&home, client).unwrap();
    vault.1.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(engine
        .apply_portal_key(&home, client, &target, &profile, "rotated-fixture")
        .is_err());
    assert!(engine.status(&home, client).unwrap().recovery_pending);
    c.recover_connection_at(&home, client, &policy, &vault, &Snapshot(Vec::new()))
        .unwrap();
    assert_eq!(
        engine.status(&home, client).unwrap().slot,
        Some(Slot::Official)
    );
    assert_eq!(
        engine
            .saved_provider_credentials(&home, client)
            .unwrap()
            .unwrap()
            .2
            .as_str(),
        "rotated-fixture"
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(config).unwrap()).unwrap(),
        host
    );
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn gateway_empty_recovery_never_overwrites_the_apps_live_slot() {
    check_unchanged_route(false);
}

#[test]
fn gateway_empty_recovery_after_rollback_never_promotes_the_saved_slot() {
    check_unchanged_route(true);
}

fn check_unchanged_route(abandoned_prepare: bool) {
    let dir = tempfile::tempdir().unwrap();
    let c = coordinator(dir.path());
    let home = dir.path().join("config");
    fs::create_dir(&home).unwrap();
    let vault = TestVault::default();
    let policy = EndpointPolicy {
        allowed_hosts: ["gateway.example".into()].into_iter().collect(),
        ..Default::default()
    };
    let profile = profile("https://gateway.example");
    let client = Client::Antigravity;
    let key = "fixture-secret";
    c.connection_engine(&policy, &vault)
        .save_provider(&home, client, &profile, key)
        .unwrap();
    let path = c
        .publish_antigravity_profile("provider", &profile, key, false, GatewayPublication::Switch)
        .unwrap();
    let before = fs::read(&path).unwrap();
    let (_, state) = c.shared_state.install_dir_for(&home).unwrap();
    let dir = state.join("connection-antigravity");
    let pending = dir.join("pending.json");
    if abandoned_prepare {
        let active: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("current.json")).unwrap()).unwrap();
        let request = serde_json::json!({"format":"V1", "tx":tx_engine::next_tx_id("connection"), "previous":active["provider"]});
        fs::write(&pending, serde_json::to_vec(&request).unwrap()).unwrap();
    }
    assert_eq!(c.gateway_pointer().unwrap().unwrap().slot, "provider");
    assert_eq!(
        c.recover_connection_at(&home, client, &policy, &vault, &Snapshot(Vec::new()))
            .unwrap(),
        (Slot::Official, false)
    );
    assert!(!pending.exists());
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn gateway_empty_recovery_does_not_replay_a_prior_committed_switch() {
    let dir = tempfile::tempdir().unwrap();
    let c = coordinator(dir.path());
    let home = dir.path().join("config");
    fs::create_dir(&home).unwrap();
    let vault = TestVault::default();
    let policy = EndpointPolicy {
        allowed_hosts: ["gateway.example".into()].into_iter().collect(),
        ..Default::default()
    };
    let profile = profile("https://gateway.example");
    let client = Client::Antigravity;
    let key = "fixture-secret";
    let engine = c.connection_engine(&policy, &vault);
    let provider = Selection::Provider(&profile, key);
    let preview = engine.preview(&home, client, provider).unwrap();
    let committed = std::cell::Cell::new(false);
    let closed = || {
        if committed.get() {
            Err(ConnectionError::Busy)
        } else {
            Ok(())
        }
    };
    assert!(engine
        .confirm_with_gate(
            &home,
            client,
            provider,
            &preview.confirmation,
            &closed,
            &|| {
                committed.set(true);
                Ok(())
            }
        )
        .is_err());
    assert!(committed.get());
    let path = c
        .publish_antigravity_profile("official", &profile, key, false, GatewayPublication::Switch)
        .unwrap();
    let before_failure = fs::read(&path).unwrap();
    assert!(c
        .recover_connection_at(
            &home,
            client,
            &EndpointPolicy::default(),
            &vault,
            &Snapshot(Vec::new())
        )
        .is_err());
    assert_eq!(fs::read(&path).unwrap(), before_failure);
    assert!(!home.join("config.json").exists());
    let recover = || {
        c.recover_connection_at(&home, client, &policy, &vault, &Snapshot(Vec::new()))
            .unwrap()
    };
    assert_eq!(recover(), (Slot::Provider, true));
    assert_eq!(c.gateway_pointer().unwrap().unwrap().slot, "provider");
    c.publish_antigravity_profile("official", &profile, key, false, GatewayPublication::Switch)
        .unwrap();
    let before = fs::read(&path).unwrap();
    assert_eq!(recover(), (Slot::Provider, false));
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn gateway_refresh_never_activates_a_different_endpoint_unless_switch_confirmed() {
    let dir = tempfile::tempdir().unwrap();
    let c = coordinator(dir.path());
    let previous = profile("https://old.example");
    let next = profile("https://new.example");
    let publish = |slot, profile, mode| {
        c.publish_antigravity_profile(slot, profile, "fixture-secret", false, mode)
    };
    assert!(publish("provider", &next, GatewayPublication::Recover).is_err());
    assert!(c.gateway_pointer().unwrap().is_none());
    let path = publish("official", &previous, GatewayPublication::Switch).unwrap();
    let original = fs::read(&path).unwrap();
    assert!(publish("provider", &next, GatewayPublication::Recover).is_err());
    assert_eq!(fs::read(&path).unwrap(), original);
    publish("provider", &next, GatewayPublication::Refresh).unwrap();
    let route = c.gateway_pointer().unwrap().unwrap();
    assert_eq!(route.slot, "official");
    assert_eq!(route.gateway_url, "https://new.example/v1");
    assert!(route.generation.is_empty());
    publish("provider", &next, GatewayPublication::Switch).unwrap();
    assert_eq!(c.gateway_pointer().unwrap().unwrap().slot, "provider");
    let active = fs::read(&path).unwrap();
    assert!(publish("official", &previous, GatewayPublication::Refresh).is_err());
    assert_eq!(fs::read(&path).unwrap(), active);
}
