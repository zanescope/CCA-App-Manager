//! Public connection-switch entry points with synthetic client files and an isolated vault.
use connections::{
    profiles::CODEX_PROVIDER_ID, vault::CredentialVault, Client, ConnectionEngine, ConnectionError,
    EndpointPolicy, OfficialProfile, ProviderProfile, SecretBytes, Selection, Slot,
};
use rusqlite::{params, Connection};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
};
use tx_engine::{AuditRecord, AuditSink, SharedStateRoot};

#[path = "switch/codex_live.rs"]
mod codex_live;
#[path = "switch/handoff.rs"]
mod handoff;
#[cfg(target_os = "linux")]
#[path = "switch/linux_vault.rs"]
mod linux_vault;
#[path = "switch/native_claude.rs"]
mod native_claude;
#[path = "switch/native_codex.rs"]
mod native_codex;
#[path = "switch/portal_legacy.rs"]
mod portal_legacy;
#[path = "switch/portal_probe.rs"]
mod portal_probe;

const KEY: &str = "synthetic-api-key-not-for-network-use";
const AUTH: &[u8] =
    b"{ \"tokens\" : {\"access_token\":\"initial-synthetic-oauth\"}, \"unknown\": 17 }\r\n";
const REFRESHED: &[u8] =
    b"{ \"tokens\" : {\"refresh_token\":\"refreshed-synthetic-oauth\"}, \"unknown\": [7, 9] }\r\n";
const CONFIG: &[u8] = b"# Keep this comment\r\nmodel = 'subscription-model'\r\n";
const BODY: &[u8] =
    b"{\"type\":\"response_item\",\"payload\":{\"content\":\"hello from fixture\"}}\r\n";
const CLOSED: &dyn Fn() -> Result<(), ConnectionError> = &|| Ok(());

#[derive(Default)]
struct Vault(Mutex<BTreeMap<String, Vec<u8>>>, Mutex<LibraryFault>);

#[derive(Default)]
struct LibraryFault {
    block_intent: bool,
    fail_publish: bool,
    fail_cleanup: bool,
    writes: usize,
}
impl CredentialVault for Vault {
    fn get(&self, id: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        if id.ends_with("-intent") && self.1.lock().unwrap().block_intent {
            return Err(ConnectionError::Vault("test interruption".into()));
        }
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .map(SecretBytes::new))
    }
    fn put(&self, id: &str, data: &[u8]) -> Result<(), ConnectionError> {
        if id.ends_with("-provider-library") {
            let mut fault = self.1.lock().unwrap();
            if std::mem::take(&mut fault.fail_publish) {
                return Err(ConnectionError::Vault("publication interrupted".into()));
            }
            fault.writes += 1;
        }
        self.0.lock().unwrap().insert(id.into(), data.into());
        Ok(())
    }
    fn remove(&self, id: &str) -> Result<(), ConnectionError> {
        if id.ends_with("-library") && std::mem::take(&mut self.1.lock().unwrap().fail_cleanup) {
            return Err(ConnectionError::Vault("cleanup interrupted".into()));
        }
        self.0.lock().unwrap().remove(id);
        Ok(())
    }
}

#[derive(Default)]
struct Audit(RefCell<Vec<AuditRecord>>);
impl AuditSink for Audit {
    fn append_idempotent(&self, record: AuditRecord) -> Result<(), String> {
        let mut records = self.0.borrow_mut();
        if !records
            .iter()
            .any(|r| r.tx_id == record.tx_id && r.action == record.action)
        {
            records.push(record);
        }
        Ok(())
    }
}
fn policy() -> EndpointPolicy {
    EndpointPolicy {
        allow_custom_endpoints: false,
        allowed_hosts: ["gateway.fixture.test".into()].into(),
        ..Default::default()
    }
}
fn profile() -> ProviderProfile {
    ProviderProfile {
        base_url: "https://gateway.fixture.test/v1".into(),
        model: "third-party".into(),
        sonnet_model: None,
        opus_model: None,
        haiku_model: None,
        subagent_model: None,
        wire_protocol: None,
        context_window: None,
    }
}
fn official() -> Selection<'static> {
    Selection::Official(OfficialProfile)
}

#[test]
fn portal_key_setup_rotation_and_stale_panel_on_three_clients() {
    for client in [Client::Codex, Client::ClaudeDesktop, Client::Antigravity] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let e = f.engine();
        let setup = e.portal_key_target(&f.home, client).unwrap();
        assert!(setup.profile().is_none());
        e.apply_portal_key(&f.home, client, &setup, &profile(), KEY)
            .unwrap();
        assert_eq!(
            e.status(&f.home, client).unwrap().slot,
            Some(Slot::Official)
        );
        assert!(e
            .apply_portal_key(&f.home, client, &setup, &profile(), "stale")
            .is_err());
        let standby = e.portal_key_target(&f.home, client).unwrap();
        assert!(!standby.live());
        e.apply_portal_key(&f.home, client, &standby, &profile(), "standby-test-key")
            .unwrap();
        assert_eq!(
            e.status(&f.home, client).unwrap().slot,
            Some(Slot::Official)
        );
        let next = e.portal_key_target(&f.home, client).unwrap();
        assert_ne!(standby.revision(), next.revision());
        assert_eq!(
            e.saved_provider_credentials(&f.home, client)
                .unwrap()
                .unwrap()
                .2
                .as_str(),
            "standby-test-key"
        );
        e.apply_portal_key(&f.home, client, &next, &profile(), KEY)
            .unwrap();
        let switch = |s: Selection<'_>| {
            let preview = e.preview(&f.home, client, s).unwrap();
            e.confirm(&f.home, client, s, &preview.confirmation, CLOSED)
                .unwrap()
        };
        assert_eq!(switch(Selection::SavedProvider), Slot::Provider);
        let target = e.portal_key_target(&f.home, client).unwrap();
        let changed = "fixture-replacement-credential";
        let config = f.home.join(match client {
            Client::Codex => "config.toml",
            Client::ClaudeDesktop => "configLibrary/7dcf4976-a81d-4e4d-9bdc-cd142f5b4f8b.json",
            _ => "config.json",
        });
        let original = fs::read_to_string(&config).unwrap();
        assert!(original.contains(KEY));
        assert!(e
            .apply_portal_key(&f.home, client, &target, &profile(), "")
            .is_err());
        assert_eq!(fs::read_to_string(&config).unwrap(), original);
        fs::write(&config, original.replace(KEY, "")).unwrap();
        assert!(e
            .apply_portal_key(&f.home, client, &target, &profile(), changed)
            .is_err());
        let target = e.portal_key_target(&f.home, client).unwrap();
        e.apply_portal_key(&f.home, client, &target, &profile(), changed)
            .unwrap();
        assert!(fs::read_to_string(&config).unwrap().contains(changed));
        assert!(e
            .apply_portal_key(&f.home, client, &target, &profile(), "stale")
            .is_err());
        assert_eq!(
            e.saved_provider_credentials(&f.home, client)
                .unwrap()
                .unwrap()
                .2
                .as_str(),
            changed
        );
        assert_eq!(
            e.list_provider_profiles(&f.home, client)
                .unwrap()
                .iter()
                .filter(|r| r.is_active)
                .count(),
            1
        );
        assert_eq!(switch(official()), Slot::Official);
        assert_eq!(switch(Selection::SavedProvider), Slot::Provider);
        assert_eq!(
            e.saved_provider_credentials(&f.home, client)
                .unwrap()
                .unwrap()
                .2
                .as_str(),
            changed
        );
    }
}

#[test]
fn codex_portal_uses_only_a_unique_matching_library_profile_after_key_rotation() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let client = Client::Codex;
    let initial = e.portal_key_target(&f.home, client).unwrap();
    e.apply_portal_key(&f.home, client, &initial, &profile(), KEY)
        .unwrap();
    let id = e.list_provider_profiles(&f.home, client).unwrap()[0]
        .id
        .clone();
    let stale = e.preview_codex_live(&f.home, Slot::Provider).unwrap();
    e.save_provider_profile(&f.home, client, Some(&id), None, &profile(), ROTATED_KEY)
        .unwrap();
    let other = ProviderProfile {
        model: "other-model".into(),
        ..profile()
    };
    e.save_provider_profile(&f.home, client, None, None, &other, "other-key")
        .unwrap();
    let target = e.portal_key_target(&f.home, client).unwrap();
    assert!(!target.live());
    assert!(target.saved_key() == Some(ROTATED_KEY));
    assert!(e
        .prepare_codex_live(&f.home, Slot::Provider, &stale.confirmation)
        .is_err());
    let pending = codex_live::prepare(&e, &f.home, Slot::Provider);
    assert!(serde_json::to_string(&pending.edits)
        .unwrap()
        .contains(ROTATED_KEY));
    codex_live::app_server_write(&f.home, &pending);
    assert_eq!(e.recover_codex_live(&f.home, None).unwrap(), Slot::Provider);
    let back = codex_live::prepare(&e, &f.home, Slot::Official);
    codex_live::app_server_write(&f.home, &back);
    assert_eq!(e.recover_codex_live(&f.home, None).unwrap(), Slot::Official);
    e.save_provider_profile(
        &f.home,
        client,
        Some(&id),
        None,
        &profile(),
        "another-rotation",
    )
    .unwrap();
    e.save_provider_profile(&f.home, client, None, None, &profile(), "ambiguous-key")
        .unwrap();
    assert!(e.portal_key_target(&f.home, client).is_err());
    assert!(e.preview_codex_live(&f.home, Slot::Provider).is_err());
}

#[test]
fn claude_portal_edits_the_staged_gateway_after_native_return_to_official() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let client = Client::ClaudeDesktop;
    let id = switch_with_entry(&e, &f.home, client, &profile());
    let mut next = ProviderProfile {
        model: "second-model".into(),
        ..profile()
    };
    let entry = connections::ProfileEntry {
        id: None,
        name: Some("B"),
    };
    e.save_provider_with_entry(&f.home, client, &next, ROTATED_KEY, Some(entry))
        .unwrap();
    let meta = f.home.join("configLibrary/_meta.json");
    let mut data = json_file(&meta);
    data.as_object_mut().unwrap().remove("appliedId");
    fs::write(meta, serde_json::to_vec(&data).unwrap()).unwrap();
    let config = f.home.join("claude_desktop_config.json");
    fs::write(&config, br#"{"deploymentMode":"1p"}"#).unwrap();
    let target = e.portal_key_target(&f.home, client).unwrap();
    assert!(!target.live());
    assert!(target.profile() == Some(&next));
    next.opus_model = Some("long-context[1m]".into());
    e.apply_portal_key(&f.home, client, &target, &next, ROTATED_KEY)
        .unwrap();
    assert_eq!(json_file(&config)["deploymentMode"], "1p");
    let gateway = json_file(&f.home.join(DESKTOP_GATEWAY));
    assert_eq!(gateway["inferenceModels"][1]["name"], "long-context");
    assert_eq!(gateway["inferenceModels"][1]["supports1m"], true);
    let rows = e.list_provider_profiles(&f.home, client).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|r| r.id == id && r.profile == profile()));
    assert!(e.portal_key_target(&f.home, client).unwrap().profile() == Some(&next));
}

#[test]
fn portal_updates_live_models_without_changing_endpoint_or_losing_the_key() {
    for client in [Client::Codex, Client::ClaudeDesktop, Client::Antigravity] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let e = f.engine();
        switch_with_entry(&e, &f.home, client, &profile());
        let target = e.portal_key_target(&f.home, client).unwrap();
        let mut edited = profile();
        edited.base_url.push_str("/other");
        assert!(e
            .apply_portal_key(&f.home, client, &target, &edited, KEY)
            .is_err());
        edited = profile();
        edited.model = "updated-model".into();
        if client == Client::ClaudeDesktop {
            edited.sonnet_model = Some("custom-sonnet".into());
        }
        e.apply_portal_key(
            &f.home,
            client,
            &target,
            &edited,
            target.saved_key().unwrap(),
        )
        .unwrap();
        let path = match client {
            Client::ClaudeDesktop => DESKTOP_GATEWAY,
            Client::Codex => "config.toml",
            _ => "config.json",
        };
        let raw = fs::read_to_string(f.home.join(path)).unwrap();
        assert!(raw.contains("updated-model") && raw.contains(KEY));
        if client == Client::ClaudeDesktop {
            assert!(raw.contains("custom-sonnet"));
        }
        let latest = e.portal_key_target(&f.home, client).unwrap();
        assert!(latest.live() && latest.profile() == Some(&edited));
        assert!(e
            .apply_portal_key(&f.home, client, &target, &profile(), KEY)
            .is_err());
        let preview = e.preview(&f.home, client, official()).unwrap();
        e.confirm(&f.home, client, official(), &preview.confirmation, CLOSED)
            .unwrap();
    }
}

#[test]
fn antigravity_portal_ignores_plugin_discovery_but_checks_models_and_gateway() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let client = Client::Antigravity;
    let path = f.home.join("config.json");
    fs::write(&path, r#"{"plugins":{}}"#).unwrap();
    let target = e.portal_key_target(&f.home, client).unwrap();
    let discovered = r#"{"plugins":{"gslides":{"enabled":true}}}"#;
    fs::write(&path, discovered).unwrap();
    e.apply_portal_key(&f.home, client, &target, &profile(), KEY)
        .unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), discovered);
    let saved = e.portal_key_target(&f.home, client).unwrap();
    for change in [
        r#"{"models":{"defaultModelId":"other"}}"#,
        r#"{"gateway":{"enabled":false,"url":"https://example.org"}}"#,
    ] {
        fs::write(&path, change).unwrap();
        assert!(e
            .apply_portal_key(&f.home, client, &saved, &profile(), ROTATED_KEY)
            .is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), change);
    }
}

#[test]
fn codex_portal_key_preserves_background_edits_and_checks_route() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let client = Client::Codex;
    let path = f.home.join("config.toml");
    let target = e.portal_key_target(&f.home, client).unwrap();
    e.apply_portal_key(&f.home, client, &target, &profile(), KEY)
        .unwrap();
    let preview = e
        .preview(&f.home, client, Selection::SavedProvider)
        .unwrap();
    e.confirm(
        &f.home,
        client,
        Selection::SavedProvider,
        &preview.confirmation,
        CLOSED,
    )
    .unwrap();
    let target = e.portal_key_target(&f.home, client).unwrap();
    let original = fs::read_to_string(&path).unwrap();
    let background = format!("notify = ['synthetic']\r\n{original}\r\n[plugins.local]\r\nenabled = true\r\n[mcp_servers.demo]\r\ncommand = 'sample'\r\n");
    fs::write(&path, &background).unwrap();
    assert_eq!(
        target.revision(),
        e.portal_key_target(&f.home, client).unwrap().revision()
    );
    e.apply_portal_key(&f.home, client, &target, &profile(), "test-updated-key")
        .unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        background.replace(KEY, "test-updated-key")
    );
    let old = e.portal_key_target(&f.home, client).unwrap();
    for change in [
        background.replace(KEY, "new-external-key"),
        background.replace("gateway.fixture.test", "changed.example"),
    ] {
        fs::write(&path, &change).unwrap();
        assert!(e
            .apply_portal_key(&f.home, client, &old, &profile(), "bad-overwrite")
            .is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), change);
    }
}

#[test]
fn codex_portal_key_recovers_committed_rotation_without_overwriting_a_newer_gateway() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let client = Client::Codex;
    let path = f.home.join("config.toml");
    let target = e.portal_key_target(&f.home, client).unwrap();
    e.apply_portal_key(&f.home, client, &target, &profile(), KEY)
        .unwrap();
    let preview = e
        .preview(&f.home, client, Selection::SavedProvider)
        .unwrap();
    e.confirm(
        &f.home,
        client,
        Selection::SavedProvider,
        &preview.confirmation,
        CLOSED,
    )
    .unwrap();
    let original = fs::read_to_string(&path).unwrap();
    let target = e.portal_key_target(&f.home, client).unwrap();
    // Stop materialization after the WAL decision and also fail the bounded retry.
    f.vault.1.lock().unwrap().block_intent = true;
    assert!(e
        .apply_portal_key(&f.home, client, &target, &profile(), "recover-me")
        .is_err());
    f.vault.1.lock().unwrap().block_intent = false;
    assert!(e.status(&f.home, client).unwrap().recovery_pending);
    let concurrent = original.replace(KEY, "other-key");
    fs::write(&path, &concurrent).unwrap();
    assert!(e.codex_portal_status(&f.home).unwrap().recovery_pending);
    assert_eq!(fs::read_to_string(&path).unwrap(), concurrent);
    let with_mcp = format!("{original}\r\n[mcp_servers.editor]\r\ncommand = 'sample'\r\n");
    fs::write(&path, &with_mcp).unwrap();
    assert!(!e.codex_portal_status(&f.home).unwrap().recovery_pending);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        with_mcp.replace(KEY, "recover-me")
    );
    assert_eq!(
        e.saved_provider_credentials(&f.home, client)
            .unwrap()
            .unwrap()
            .2
            .as_str(),
        "recover-me"
    );
}

struct Fixture {
    home: PathBuf,
    shared: SharedStateRoot,
    vault: Vault,
    audit: Audit,
    endpoints: EndpointPolicy,
}
impl Fixture {
    fn at(root: &Path) -> Self {
        // macOS may expose its physical temporary directory through the /var symlink.
        #[cfg(target_os = "macos")]
        let root = root.canonicalize().unwrap();
        Self {
            home: root.join("client"),
            shared: SharedStateRoot::with_base_dir(root.join("state")),
            vault: Vault::default(),
            audit: Audit::default(),
            endpoints: policy(),
        }
    }
    fn engine(&self) -> ConnectionEngine<'_> {
        self.with_policy(&self.endpoints)
    }
    fn with_policy<'a>(&'a self, endpoints: &'a EndpointPolicy) -> ConnectionEngine<'a> {
        ConnectionEngine {
            shared: &self.shared,
            vault: &self.vault,
            audit: &self.audit,
            flavor: "test",
            endpoints,
        }
    }
    fn initialize(&self) {
        fs::create_dir_all(self.home.join("sessions")).unwrap();
        fs::create_dir_all(self.home.join("archived_sessions")).unwrap();
        fs::write(self.home.join("config.toml"), CONFIG).unwrap();
        fs::write(self.home.join("auth.json"), AUTH).unwrap();
        self.db().execute_batch("PRAGMA journal_mode=WAL;
            CREATE TABLE threads(id TEXT PRIMARY KEY,model_provider TEXT,title TEXT,has_user_event INTEGER);
            INSERT INTO threads VALUES('original','openai','original title',1);").unwrap();
        self.rollout("sessions/original.jsonl", "original", "openai");
    }
    fn rollout(&self, rel: &str, id: &str, provider: &str) -> PathBuf {
        let header = format!(
            r#"{{"type":"session_meta","payload":{{"id":"{id}","model_provider":"{provider}","future":9}}}}"#
        );
        let path = self.home.join(rel);
        fs::write(&path, [header.as_bytes(), b"\r\n", BODY].concat()).unwrap();
        path
    }
    fn db(&self) -> Connection {
        Connection::open(self.home.join("state_5.sqlite")).unwrap()
    }
    fn check_thread(&self, id: &str, provider: &str, title: &str) {
        let result = self
            .db()
            .query_row(
                "SELECT model_provider,title,has_user_event FROM threads WHERE id=?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(result, (provider.into(), title.into(), 1));
    }
    fn select(&self, target: Selection<'_>) -> Slot {
        let engine = self.engine();
        let p = engine.preview(&self.home, Client::Codex, target).unwrap();
        engine
            .confirm(&self.home, Client::Codex, target, &p.confirmation, CLOSED)
            .unwrap()
    }
}
fn assert_file(path: &Path, expected: &[u8]) {
    assert_eq!(fs::read(path).unwrap(), expected);
}
fn assert_jsonl(path: &Path, id: &str, provider: &str) {
    let bytes = fs::read(path).unwrap();
    let first = bytes.iter().position(|&b| b == b'\n').unwrap();
    let meta: serde_json::Value = serde_json::from_slice(&bytes[..first]).unwrap();
    assert_eq!(meta["payload"]["model_provider"], provider);
    assert_eq!(meta["payload"]["id"], id);
    assert_eq!(meta["payload"]["future"], 9);
    assert_eq!(&bytes[first + 1..], BODY);
}

#[test]
fn restricted_flavor_cannot_reuse_a_hidden_profile_key() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let open = EndpointPolicy {
        allow_custom_endpoints: true,
        ..Default::default()
    };
    let mut p = profile();
    p.base_url = "https://custom.fixture.test/v1".into();
    for client in [
        Client::Codex,
        Client::ClaudeDesktop,
        Client::ClaudeCode,
        Client::Antigravity,
    ] {
        let id = f
            .with_policy(&open)
            .save_provider_profile(&f.home, client, None, Some("Custom"), &p, KEY)
            .unwrap();
        assert!(f
            .engine()
            .list_provider_profiles(&f.home, client)
            .unwrap()
            .is_empty());
        assert!(matches!(
            f.engine()
                .provider_profile_key(&f.home, client, &id, &p.base_url),
            Err(ConnectionError::Endpoint)
        ));
    }
}

#[test]
fn connection_reads_leave_no_lockfiles_or_publication_side_effects() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    let client = Client::Codex;
    assert_eq!(
        engine.status(&f.home, client).unwrap().slot,
        Some(Slot::Official)
    );
    assert!(engine
        .list_provider_profiles(&f.home, client)
        .unwrap()
        .is_empty());
    assert!(engine
        .portal_key_target(&f.home, client)
        .unwrap()
        .profile()
        .is_none());
    assert!(engine
        .preview(&f.home, client, Selection::Provider(&profile(), KEY))
        .is_ok());
    assert!(!f.shared.base_dir().exists());
    assert!(f.vault.0.lock().unwrap().is_empty());
    f.vault.1.lock().unwrap().fail_publish = true;
    let entry = Some(connections::ProfileEntry {
        id: None,
        name: Some("retained"),
    });
    assert!(engine
        .save_provider_with_entry(&f.home, client, &profile(), KEY, entry)
        .is_err());
    let (_, root) = f.shared.install_dir_for(&f.home).unwrap();
    let marker = root.join("connection-codex/library-publish.json");
    let contents = fs::read(&marker).unwrap();
    let before = f.vault.0.lock().unwrap().clone();
    assert!(engine.status(&f.home, client).unwrap().recovery_pending);
    assert!(matches!(
        engine.list_provider_profiles(&f.home, client),
        Err(ConnectionError::Pending)
    ));
    assert!(matches!(
        engine.portal_key_target(&f.home, client),
        Err(ConnectionError::Pending)
    ));
    assert_eq!(contents, fs::read(&marker).unwrap());
    assert!(before == *f.vault.0.lock().unwrap());
    assert_eq!(f.vault.1.lock().unwrap().writes, 0);
}

#[test]
fn restart_completes_library_publication_exactly_once_for_save_and_confirm() {
    for switching in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let client = Client::Codex;
        let p = profile();
        let entry = Some(connections::ProfileEntry {
            id: None,
            name: Some("interrupted"),
        });
        f.vault.1.lock().unwrap().fail_publish = true;
        let e = f.engine();
        if switching {
            let selection = Selection::Provider(&p, KEY);
            let preview = e.preview(&f.home, client, selection).unwrap();
            let choice = connections::ProfileChoice { selection, entry };
            assert!(matches!(
                e.confirm_with_gate(
                    &f.home,
                    client,
                    choice,
                    &preview.confirmation,
                    CLOSED,
                    CLOSED
                ),
                Err(ConnectionError::Vault(_))
            ));
        } else {
            assert!(matches!(
                e.save_provider_with_entry(&f.home, client, &p, KEY, entry),
                Err(ConnectionError::Vault(_))
            ));
        }
        assert_eq!(f.vault.1.lock().unwrap().writes, 0);
        let (_, root) = f.shared.install_dir_for(&f.home).unwrap();
        let dir = root.join("connection-codex");
        assert!(!dir.join("pending.json").exists());
        let marker = fs::read_to_string(dir.join("library-publish.json")).unwrap();
        assert!(!marker.contains(KEY) && !marker.contains("interrupted"));
        f.vault.1.lock().unwrap().fail_cleanup = true;
        assert!(f.engine().status(&f.home, client).unwrap().recovery_pending);
        assert_eq!(f.vault.1.lock().unwrap().writes, 0);
        // Only the explicit recovery action may publish or retry cleanup.
        assert!(matches!(
            f.engine().recover(&f.home, client, CLOSED),
            Err(ConnectionError::Vault(_))
        ));
        for _ in 0..2 {
            let e = f.engine();
            e.recover(&f.home, client, CLOSED).unwrap();
            let rows = e.list_provider_profiles(&f.home, client).unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].name, "interrupted");
            assert_eq!(rows[0].is_active, switching);
            assert!(!e.status(&f.home, client).unwrap().recovery_pending);
            assert_eq!(f.vault.1.lock().unwrap().writes, 1);
        }
        assert!(!f
            .vault
            .0
            .lock()
            .unwrap()
            .keys()
            .any(|id| !id.ends_with("-provider-library") && id.ends_with("-library")));
    }
}

#[test]
fn library_recovery_never_overwrites_a_concurrent_edit_or_publishes_a_rollback() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let client = Client::Codex;
    let p = profile();
    let entry = || {
        Some(connections::ProfileEntry {
            id: None,
            name: Some("pending"),
        })
    };
    let e = f.engine();
    let selection = Selection::Provider(&p, KEY);
    let preview = e.preview(&f.home, client, selection).unwrap();
    let choice = connections::ProfileChoice {
        selection,
        entry: entry(),
    };
    assert!(e
        .confirm_with_gate(
            &f.home,
            client,
            choice,
            &preview.confirmation,
            CLOSED,
            &|| Err(ConnectionError::Conflict)
        )
        .is_err());
    assert!(e
        .list_provider_profiles(&f.home, client)
        .unwrap()
        .is_empty());
    e.save_provider_profile(&f.home, client, None, Some("first"), &p, KEY)
        .unwrap();
    f.vault.1.lock().unwrap().fail_publish = true;
    assert!(e
        .save_provider_with_entry(&f.home, client, &p, KEY, entry())
        .is_err());
    let id = f
        .vault
        .0
        .lock()
        .unwrap()
        .keys()
        .find(|k| k.ends_with("-provider-library"))
        .unwrap()
        .clone();
    let changed = br#"{"entries":[]}"#;
    f.vault.put(&id, changed).unwrap();
    assert!(matches!(
        f.engine().recover(&f.home, client, CLOSED),
        Err(ConnectionError::Conflict)
    ));
    assert_eq!(f.vault.get(&id).unwrap().unwrap().as_slice(), changed);
}

fn switch_with_entry(
    e: &ConnectionEngine<'_>,
    home: &Path,
    client: Client,
    p: &ProviderProfile,
) -> String {
    let selection = Selection::Provider(p, KEY);
    let preview = e.preview(home, client, selection).unwrap();
    let choice = connections::ProfileChoice {
        selection,
        entry: Some(connections::ProfileEntry {
            id: None,
            name: Some("A"),
        }),
    };
    e.confirm_with_gate(home, client, choice, &preview.confirmation, CLOSED, CLOSED)
        .unwrap();
    e.list_provider_profiles(home, client)
        .unwrap()
        .into_iter()
        .find(|row| row.is_active)
        .unwrap()
        .id
}

#[test]
fn save_returns_the_exact_library_id_even_for_identical_profiles() {
    for client in [
        Client::Codex,
        Client::ClaudeDesktop,
        Client::ClaudeCode,
        Client::Antigravity,
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        if client == Client::ClaudeDesktop {
            fixture_file(
                &f.home,
                "claude_desktop_config.json",
                br#"{"deploymentMode":"1p"}"#,
            );
            fixture_file(&f.home, "configLibrary/_meta.json", br#"{"entries":[]}"#);
        }
        let e = f.engine();
        let p = profile();
        let save = |id: Option<&str>, name: Option<&str>| {
            let entry = Some(connections::ProfileEntry { id, name });
            let status = e
                .save_provider_with_entry(&f.home, client, &p, KEY, entry)
                .unwrap();
            let wire = serde_json::to_value(&status).unwrap();
            let id = status.saved_profile_id.unwrap();
            assert_eq!(wire["savedProfileId"], id);
            assert!(!wire.to_string().contains(KEY));
            id
        };
        let first = save(None, None);
        let second = save(None, None);
        assert_ne!(first, second);
        let rows = e.list_provider_profiles(&f.home, client).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, rows[1].name);
        assert_eq!(rows[0].id, first);
        assert_eq!(rows[1].id, second);
        assert_eq!(save(Some(&first), Some("Renamed")), first);
        let current = serde_json::to_value(e.status(&f.home, client).unwrap()).unwrap();
        assert!(current.get("savedProfileId").is_none());
    }
}

#[test]
fn renaming_the_active_row_returns_its_id_without_staging_a_switch() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let p = profile();
    let client = Client::Codex;
    let id = switch_with_entry(&e, &f.home, client, &p);
    let entry = Some(connections::ProfileEntry {
        id: Some(&id),
        name: Some("Renamed"),
    });
    let result = e
        .save_provider_with_entry(&f.home, client, &p, KEY, entry)
        .unwrap();
    assert_eq!(result.saved_profile_id.as_deref(), Some(id.as_str()));
    assert!(!result.has_staged_provider);
    let rows = e.list_provider_profiles(&f.home, client).unwrap();
    assert!(rows[0].is_active);
    assert_eq!(rows[0].name, "Renamed");
}

#[test]
fn editing_the_live_profile_does_not_activate_an_identical_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let client = Client::Codex;
    let mut p = profile();
    let a = switch_with_entry(&e, &f.home, client, &p);
    let b = e
        .save_provider_profile(&f.home, client, None, Some("B"), &p, KEY)
        .unwrap();
    for id in [&a, &b] {
        p.model = format!("edited-{id}");
        e.save_provider_profile(&f.home, client, Some(id), None, &p, KEY)
            .unwrap();
        let rows = e.list_provider_profiles(&f.home, client).unwrap();
        assert!(rows.iter().all(|r| !r.is_active));
        assert!(rows[0].has_pending_changes && !rows[1].has_pending_changes);
    }
}

#[test]
fn verification_revision_rejects_credential_rotation_with_the_same_hint() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    let p = profile();
    let client = Client::Codex;
    let first = "sk-test-credential-before-1234";
    let second = "sk-test-credential-after-1234";
    let id = engine
        .save_provider_profile(&f.home, client, None, Some("Demo"), &p, first)
        .unwrap();
    let read = || {
        engine
            .list_provider_profiles(&f.home, client)
            .unwrap()
            .remove(0)
    };
    let lookup = |revision: &str| {
        engine.checked_profile_key(&f.home, client, &id, &p.base_url, Some((revision, false)))
    };
    let before = read();
    assert_eq!(before.verification_revision, read().verification_revision);
    assert_eq!(
        lookup(&before.verification_revision).unwrap().as_str(),
        first
    );
    engine
        .save_provider_profile(&f.home, client, Some(&id), Some("Demo"), &p, second)
        .unwrap();
    let after = read();
    assert_eq!(before.key_hint, after.key_hint);
    assert_ne!(before.verification_revision, after.verification_revision);
    assert!(lookup(&before.verification_revision).is_err());
    assert_eq!(
        lookup(&after.verification_revision).unwrap().as_str(),
        second
    );
    assert!(!serde_json::to_string(&after).unwrap().contains(second));
}

#[test]
fn named_import_is_library_only_and_never_renames_an_existing_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    let client = Client::Codex;
    let p = profile();
    let label = "gateway.test · Test-Server";
    let id = engine
        .import_provider_profile(&f.home, client, &p, KEY, Some(label))
        .unwrap();
    let second = engine
        .import_provider_profile(&f.home, client, &p, KEY, Some("other"))
        .unwrap();
    assert_eq!(id, second);
    let rows = engine.list_provider_profiles(&f.home, client).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, label);
    assert!(!rows[0].is_active);
}

#[test]
fn provider_library_import_edit_isolation_and_deletion() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    let client = Client::Codex;
    let mut p = profile();
    let list = || engine.list_provider_profiles(&f.home, client).unwrap();
    assert!(list().is_empty());
    let legacy = engine.save_provider(&f.home, client, &p, KEY).unwrap();
    assert!(legacy.saved_profile_id.is_none());
    let imported = list()[0].id.clone();
    let id = engine
        .save_provider_profile(&f.home, client, None, Some("Secondary"), &p, KEY)
        .unwrap();
    assert_eq!(list().len(), 2);
    assert!(!serde_json::to_string(&list()).unwrap().contains(KEY));
    assert!(engine
        .provider_profile_key(&f.home, client, &id, "https://another.fixture.test")
        .is_err());
    let key = engine
        .provider_profile_key(&f.home, client, &id, &p.base_url)
        .unwrap();
    assert_eq!(key.as_str(), KEY);
    p.model = "updated".into();
    engine
        .save_provider_profile(&f.home, client, Some(&id), Some("Edited"), &p, &key)
        .unwrap();
    assert_eq!(list()[1].profile.model, "updated");
    assert_eq!(list()[1].name, "Edited");
    for entry in [&imported, &id] {
        engine
            .delete_provider_profile(&f.home, client, entry)
            .unwrap();
    }
    assert!(list().is_empty());
    assert!(engine
        .save_provider_profile(&f.home, client, Some(&id), None, &p, KEY)
        .is_err());
}

#[cfg(windows)]
#[test]
#[ignore = "uses disposable Windows credential entries scoped to a fresh temporary client home"]
fn native_profile_library_roundtrip_across_flavors_and_clients() {
    use connections::vault::SystemVault;

    struct Disposable(String);
    impl Drop for Disposable {
        fn drop(&mut self) {
            let _ = SystemVault.remove(&self.0);
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let fixture = Fixture::at(tmp.path());
    let home = &fixture.home;
    fs::create_dir(home).unwrap();
    let (root, _) = fixture.shared.install_dir_for(home).unwrap();
    let custom = EndpointPolicy {
        allow_custom_endpoints: true,
        ..Default::default()
    };
    let unlocked = ConnectionEngine {
        vault: &SystemVault,
        flavor: "unlocked",
        ..fixture.with_policy(&custom)
    };
    let locked = ConnectionEngine {
        vault: &SystemVault,
        flavor: "locked-test",
        ..fixture.engine()
    };
    for (client, label) in [
        (Client::Codex, "codex"),
        (Client::ClaudeDesktop, "claude-desktop"),
        (Client::ClaudeCode, "claude-code"),
        (Client::Antigravity, "antigravity"),
    ] {
        let slot = format!("{root}-connection-{label}-provider-library");
        assert!(SystemVault.get(&slot).unwrap().is_none());
        let cleanup = Disposable(slot.clone());
        let list =
            |engine: &ConnectionEngine<'_>| engine.list_provider_profiles(home, client).unwrap();
        assert!(list(&locked).is_empty() && list(&unlocked).is_empty());
        let mut external = profile();
        external.base_url = "https://custom.fixture.test/v1".into();
        let private_id = unlocked
            .save_provider_profile(home, client, None, Some("自定义"), &external, KEY)
            .unwrap();
        assert!(list(&locked).is_empty());
        let mut p = profile();
        let mut ids = Vec::new();
        for i in 0..10 {
            let name = format!("网关 {i}");
            let key = format!("{KEY}-{i}");
            ids.push(
                locked
                    .save_provider_profile(home, client, None, Some(&name), &p, &key)
                    .unwrap(),
            );
        }
        assert!(SystemVault.get(&slot).unwrap().unwrap().as_slice().len() > 2560);
        assert_eq!(list(&unlocked).len(), 11);
        assert_eq!(list(&locked).len(), 10);
        assert!(!serde_json::to_string(&list(&unlocked))
            .unwrap()
            .contains(KEY));
        for (i, id) in ids.iter().enumerate() {
            let saved = unlocked
                .provider_profile_key(home, client, id, &p.base_url)
                .unwrap();
            assert!(saved.as_str() == format!("{KEY}-{i}"));
            assert!(unlocked
                .provider_profile_key(home, client, id, &external.base_url)
                .is_err());
        }
        p.model = "changed".into();
        let id = &ids[3];
        unlocked
            .save_provider_profile(
                home,
                client,
                Some(id),
                Some("改名"),
                &p,
                "replacement-fixture",
            )
            .unwrap();
        let selected = list(&locked)
            .into_iter()
            .find(|item| &item.id == id)
            .unwrap();
        assert_eq!(selected.name, "改名");
        assert_eq!(selected.profile.model, "changed");
        assert!(
            locked
                .provider_profile_key(home, client, id, &p.base_url)
                .unwrap()
                .as_str()
                == "replacement-fixture"
        );
        for id in ids {
            locked.delete_provider_profile(home, client, &id).unwrap();
        }
        assert!(list(&locked).is_empty());
        assert_eq!(list(&unlocked)[0].id, private_id);
        unlocked
            .delete_provider_profile(home, client, &private_id)
            .unwrap();
        assert!(list(&unlocked).is_empty());
        drop(cleanup);
        assert!(SystemVault.get(&slot).unwrap().is_none());
        eprintln!("NATIVE_PROFILE_OK {label} profiles=11 cleanup=true");
    }
}

#[test]
fn codex_brand_changes_only_the_provider_label_and_preserves_desktop_locale() {
    let tmp = tempfile::tempdir().unwrap();
    let mut f = Fixture::at(tmp.path());
    f.initialize();
    let path = f.home.join("config.toml");
    let original = "[desktop]\nlocaleOverride = \"zh-CN\"\n";
    fs::write(&path, original).unwrap();
    f.select(Selection::Provider(&profile(), KEY));
    assert!(fs::read_to_string(&path)
        .unwrap()
        .contains("name = \"CCA\""));
    f.select(official());
    f.endpoints.codex_provider_name = Some("  Fixture API  ".into());
    f.select(Selection::SavedProvider);
    let config = fs::read_to_string(&path)
        .unwrap()
        .parse::<toml_edit::DocumentMut>()
        .unwrap();
    assert_eq!(config["model_provider"].as_str(), Some(CODEX_PROVIDER_ID));
    assert_eq!(
        config["model_providers"][CODEX_PROVIDER_ID]["name"].as_str(),
        Some("Fixture API")
    );
    assert_eq!(config["desktop"]["localeOverride"].as_str(), Some("zh-CN"));
    f.check_thread("original", CODEX_PROVIDER_ID, "original title");
    f.select(official());
    assert_file(&path, original.as_bytes());
}

#[test]
fn codex_official_provider_and_saved_provider_preserve_raw_oauth_and_all_chat_records() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let profile = profile();
    let original = f.home.join("sessions/original.jsonl");
    let original_bytes = fs::read(&original).unwrap();
    let target = Selection::Provider(&profile, KEY);
    let engine = f.engine();
    let preview = engine.preview(&f.home, Client::Codex, target).unwrap();
    assert_eq!((preview.from, preview.to), (Slot::Official, Slot::Provider));
    assert!(preview.synchronize_history);
    assert!(!f.shared.base_dir().exists());
    let text = serde_json::to_string(&preview).unwrap();
    assert!(!text.contains(KEY) && !text.contains("initial-synthetic-oauth"));
    assert_eq!(f.select(target), Slot::Provider);
    assert_file(&f.home.join("auth.json"), AUTH);
    assert_jsonl(&original, "original", CODEX_PROVIDER_ID);
    f.check_thread("original", CODEX_PROVIDER_ID, "original title");
    let active = fs::read(f.home.join("config.toml")).unwrap();
    assert!(std::str::from_utf8(&active).unwrap().contains(KEY));

    let db = f.db();
    db.execute(
        "INSERT INTO threads VALUES('new',?1,'API session',1)",
        params![CODEX_PROVIDER_ID],
    )
    .unwrap();
    db.execute("UPDATE threads SET title='renamed' WHERE id='original'", [])
        .unwrap();
    drop(db);
    let archived = f.home.join("archived_sessions/original.jsonl");
    fs::rename(&original, &archived).unwrap();
    let new = f.rollout("archived_sessions/new.jsonl", "new", CODEX_PROVIDER_ID);
    fs::write(f.home.join("auth.json"), REFRESHED).unwrap();
    assert_eq!(f.select(official()), Slot::Official);
    assert_file(&f.home.join("config.toml"), CONFIG);
    assert_file(&f.home.join("auth.json"), REFRESHED);
    assert_file(&archived, &original_bytes);
    assert_jsonl(&new, "new", "openai");
    f.check_thread("new", "openai", "API session");
    f.check_thread("original", "openai", "renamed");

    assert_eq!(f.select(Selection::SavedProvider), Slot::Provider);
    assert_file(&f.home.join("config.toml"), &active);
    assert_jsonl(&new, "new", CODEX_PROVIDER_ID);
    f.check_thread("new", CODEX_PROVIDER_ID, "API session");
    // Edit an independent root setting while the provider is active.
    let config_edit = [b"theme = 'dark'\r\n".as_slice(), active.as_slice()].concat();
    fs::write(f.home.join("config.toml"), config_edit).unwrap();
    fs::remove_file(f.home.join("auth.json")).unwrap();
    assert_eq!(f.select(official()), Slot::Official);
    assert_file(&f.home.join("auth.json"), REFRESHED);
    assert_file(
        &f.home.join("config.toml"),
        &[b"theme = 'dark'\r\n".as_slice(), CONFIG].concat(),
    );
    assert_file(&archived, &original_bytes);
    assert_jsonl(&new, "new", "openai");
    let audit = serde_json::to_string(&*f.audit.0.borrow()).unwrap();
    assert!(!audit.contains(KEY) && !audit.contains("synthetic-oauth"));
    assert_eq!(f.vault.0.lock().unwrap().len(), 1);
}

#[test]
fn endpoint_policy_is_enforced_again_at_confirm_but_official_is_always_allowed() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let mut candidate = profile();
    candidate.base_url = "https://gateway.fixture.test.other/v1".into();
    assert!(matches!(
        f.engine()
            .preview(&f.home, Client::Codex, Selection::Provider(&candidate, KEY)),
        Err(ConnectionError::Endpoint)
    ));
    let candidate = profile();
    let third = Selection::Provider(&candidate, KEY);
    let allowed = f.engine().preview(&f.home, Client::Codex, third).unwrap();
    let locked = EndpointPolicy::default();
    let restricted = f.with_policy(&locked);
    assert!(matches!(
        restricted.confirm(&f.home, Client::Codex, third, &allowed.confirmation, CLOSED),
        Err(ConnectionError::Endpoint)
    ));
    assert_file(&f.home.join("config.toml"), CONFIG);
    assert_eq!(f.select(third), Slot::Provider);
    let back = restricted
        .preview(&f.home, Client::Codex, official())
        .unwrap();
    assert_eq!(
        restricted
            .confirm(
                &f.home,
                Client::Codex,
                official(),
                &back.confirmation,
                CLOSED
            )
            .unwrap(),
        Slot::Official
    );
    assert_file(&f.home.join("auth.json"), AUTH);
    assert!(matches!(
        restricted.preview(&f.home, Client::Codex, Selection::SavedProvider),
        Err(ConnectionError::Endpoint)
    ));
}

#[test]
fn changed_history_or_config_and_client_reopening_invalidate_confirm() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    let candidate = profile();
    let target = Selection::Provider(&candidate, KEY);
    let preview = || engine.preview(&f.home, Client::Codex, target).unwrap();
    let first = preview();
    fs::OpenOptions::new()
        .append(true)
        .open(f.home.join("config.toml"))
        .unwrap()
        .write_all(b"# external edit\r\n")
        .unwrap();
    let confirm = |token: &str, gate: &dyn Fn() -> Result<(), ConnectionError>| {
        engine.confirm(&f.home, Client::Codex, target, token, gate)
    };
    assert!(matches!(
        confirm(&first.confirmation, CLOSED),
        Err(ConnectionError::Conflict)
    ));
    let second = preview();
    let new = f.rollout("sessions/new.jsonl", "new", "openai");
    let new_bytes = fs::read(&new).unwrap();
    assert!(matches!(
        confirm(&second.confirmation, CLOSED),
        Err(ConnectionError::Conflict)
    ));
    let third = preview();
    assert!(matches!(
        confirm(&third.confirmation, &|| Err(ConnectionError::Busy)),
        Err(ConnectionError::Busy)
    ));
    let n = Cell::new(0);
    let last_gate = || {
        n.set(n.get() + 1);
        if n.get() == 2 {
            Err(ConnectionError::Busy)
        } else {
            Ok(())
        }
    };
    assert!(confirm(&third.confirmation, &last_gate).is_err());
    assert_eq!(n.get(), 2);
    assert_file(&new, &new_bytes);
    f.check_thread("original", "openai", "original title");
    assert_eq!(
        engine.recover(&f.home, Client::Codex, CLOSED).unwrap(),
        Slot::Official
    );
    assert_file(&f.home.join("auth.json"), AUTH);
    assert!(f.vault.0.lock().unwrap().is_empty());
}

#[test]
fn local_slot_is_available_manually_but_never_by_external_link_or_balance() {
    for client in [
        Client::Codex,
        Client::ClaudeCode,
        Client::ClaudeDesktop,
        Client::Antigravity,
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let mut f = Fixture::at(tmp.path());
        f.initialize();
        f.endpoints.allow_custom_endpoints = true;
        let engine = f.engine();
        let mut route = profile();
        route.base_url = "http://127.0.0.1/v1".into();
        let apply = |selection: Selection<'_>| {
            let preview = engine.preview(&f.home, client, selection).unwrap();
            engine
                .confirm(&f.home, client, selection, &preview.confirmation, CLOSED)
                .unwrap()
        };
        assert_eq!(apply(Selection::Provider(&route, "local")), Slot::Provider);
        assert!(engine
            .profile_balance_credential(&f.home, client, None, "https://gateway.fixture.test")
            .unwrap()
            .is_none());
        assert_eq!(apply(official()), Slot::Official);
        assert!(matches!(
            engine.preview(&f.home, client, Selection::ImportedSavedProvider),
            Err(ConnectionError::Endpoint)
        ));
        assert_eq!(apply(Selection::SavedProvider), Slot::Provider);
        assert_eq!(apply(official()), Slot::Official);
        assert_file(&f.home.join("auth.json"), AUTH);
    }
}

#[test]
fn local_route_round_trip_and_origin_scoped_saved_key() {
    let tmp = tempfile::tempdir().unwrap();
    let mut f = Fixture::at(tmp.path());
    f.initialize();
    f.endpoints.allow_custom_endpoints = true;
    let engine = f.engine();
    let mut p = profile();
    for path in ["/local", "/loc%61l", "/loc%2561l"] {
        p.base_url = format!("http://localhost{path}");
        assert!(engine.stage_provider(&p, "local").is_err());
    }
    for url in [
        " HTTP://localhost:80/v1 ",
        "http://127.0.0.1",
        "http://[::1]:65535",
    ] {
        p.base_url = url.into();
        assert!(engine.stage_provider(&p, "local").is_ok(), "{url}");
        assert!(engine
            .import_provider_profile(&f.home, Client::Codex, &p, "local", None)
            .is_err());
    }
    for host in [
        "localhost:",
        "localhost:0",
        "localhost:+80",
        "localhost:65536",
        "localhost.",
        "a.localhost",
        "127.0.0.2",
        "127.1",
        "2130706433",
        "0x7f000001",
        "0177.0.0.1",
        "[::ffff:127.0.0.1]",
        "[0:0::1]",
        "10.0.0.1",
        "a@localhost",
        "localhost\\foo",
    ] {
        p.base_url = format!("http://{host}/v1");
        assert!(engine.stage_provider(&p, "local").is_err(), "{host}");
    }
    p.base_url = "http://localhost:80".into();
    let restricted = EndpointPolicy {
        allow_custom_endpoints: false,
        allowed_hosts: ["localhost".into()].into(),
        ..Default::default()
    };
    assert!(f
        .with_policy(&restricted)
        .stage_provider(&p, "local")
        .is_err());
    let id = engine
        .save_provider_profile(&f.home, Client::Codex, None, None, &p, "local")
        .unwrap();
    for next in ["http://localhost/v1", "http://localhost:80/tenant/"] {
        assert_eq!(
            engine
                .provider_profile_key(&f.home, Client::Codex, &id, next)
                .unwrap()
                .as_str(),
            "local"
        );
    }
    for next in [
        "https://localhost",
        "http://127.0.0.1",
        "http://localhost:81",
        "https://external.test",
    ] {
        assert!(
            engine
                .provider_profile_key(&f.home, Client::Codex, &id, next)
                .is_err(),
            "{next}"
        );
    }
    let entries = engine
        .list_provider_profiles(&f.home, Client::Codex)
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(f.select(Selection::Provider(&p, "local")), Slot::Provider);
    assert!(fs::read_to_string(f.home.join("config.toml"))
        .unwrap()
        .contains("http://localhost"));
    assert_eq!(
        f.select(Selection::Official(OfficialProfile)),
        Slot::Official
    );
    assert_file(&f.home.join("auth.json"), AUTH);
    p.base_url = "https://a.example.test/one".into();
    let id = engine
        .save_provider_profile(&f.home, Client::Codex, None, None, &p, KEY)
        .unwrap();
    assert_eq!(
        engine
            .provider_profile_key(
                &f.home,
                Client::Codex,
                &id,
                "https://a.example.test:443/two/"
            )
            .unwrap()
            .as_str(),
        KEY
    );
    assert!(engine
        .provider_profile_key(
            &f.home,
            Client::Codex,
            &id,
            "https://a.example.test:444/two/"
        )
        .is_err());
}

#[test]
fn endpoint_raw_syntax_is_checked_before_preview_and_before_generating_native_config() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let allowed = EndpointPolicy {
        allow_custom_endpoints: false,
        allowed_hosts: [
            "gateway.fixture.test".to_owned(),
            "[2001:db8::1]".to_owned(),
        ]
        .into(),
        ..Default::default()
    };
    let engine = f.with_policy(&allowed);
    let mut candidate = profile();
    let files = connections::profiles::ProfileFiles::from([
        ("config.toml".into(), Some(CONFIG.to_vec())),
        ("auth.json".into(), Some(AUTH.to_vec())),
    ]);
    for raw in [
        "https:gateway.fixture.test/v1",
        "https:/gateway.fixture.test/v1",
        "https:////gateway.fixture.test/v1",
        r"https://gateway.fixture.test\other/path",
        "https://@gateway.fixture.test/v1",
        "https://gateway.fixture.test/some path",
        "https://gateway.fixture.test/v\t1",
        "http://gateway.fixture.test/v1",
    ] {
        candidate.base_url = raw.into();
        assert!(
            matches!(
                engine.preview(&f.home, Client::Codex, Selection::Provider(&candidate, KEY)),
                Err(ConnectionError::Endpoint)
            ),
            "unexpected preview acceptance: {raw:?}"
        );
        assert!(connections::profiles::provider(Client::Codex, &files, &candidate, KEY).is_err());
    }
    for raw in [
        "https://gateway.fixture.test:8443/proxy/route/v1",
        "https://[2001:db8::1]:9443/custom%20path/v1",
    ] {
        candidate.base_url = raw.into();
        engine
            .preview(&f.home, Client::Codex, Selection::Provider(&candidate, KEY))
            .unwrap();
        let config =
            connections::profiles::provider(Client::Codex, &files, &candidate, KEY).unwrap();
        assert!(
            std::str::from_utf8(config["config.toml"].as_deref().unwrap())
                .unwrap()
                .contains(raw)
        );
    }
    assert_file(&f.home.join("config.toml"), CONFIG);
    assert!(f.vault.0.lock().unwrap().is_empty());
}

#[test]
fn endpoint_raw_syntax_is_rechecked_before_replaying_a_legacy_saved_provider() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let old = partially_applied_provider(&f);
    // An older build could save a WHATWG-repaired spelling for an allowlisted host.
    {
        let mut vault = f.vault.0.lock().unwrap();
        let (_, slot) = vault
            .iter_mut()
            .find(|(id, _)| id.ends_with("-slot"))
            .unwrap();
        let mut saved: serde_json::Value = serde_json::from_slice(slot).unwrap();
        saved["profile"]["base_url"] = "https:gateway.fixture.test/v1".into();
        *slot = serde_json::to_vec(&saved).unwrap();
    }
    let engine = f.engine();
    assert!(engine.recover(&f.home, Client::Codex, CLOSED).is_err());
    assert_eq!(pending_id(&old.directory), old.tx);
    assert!(
        engine
            .status(&f.home, Client::Codex)
            .unwrap()
            .can_return_official
    );
    assert_file(&f.home.join("config.toml"), &old.provider_config);
    assert_file(&f.home.join("auth.json"), REFRESHED);
    assert_jsonl(
        &f.home.join("sessions/original.jsonl"),
        "original",
        "openai",
    );
    assert_file(&db_backup(&old.directory, &old.tx), &old.backup);
}

// The parent retains a synthetic credential store across the abrupt child exit. Its
// contents travel through a captured pipe, never through a real credential backend.
fn run_until_exit(f: &Fixture, phase: usize) -> ! {
    let candidate = profile();
    let selection = Selection::Provider(&candidate, KEY);
    let engine = f.engine();
    let token = engine
        .preview(&f.home, Client::Codex, selection)
        .unwrap()
        .confirmation;
    let gates = Cell::new(0);
    let gate = || {
        gates.set(gates.get() + 1);
        if gates.get() == phase {
            let mut stdout = std::io::stdout().lock();
            stdout.write_all(b"\nFIXTURE_VAULT=").unwrap();
            serde_json::to_writer(&mut stdout, &*f.vault.0.lock().unwrap()).unwrap();
            stdout.write_all(b"\n").unwrap();
            stdout.flush().unwrap();
            std::process::exit(75);
        }
        Ok(())
    };
    let result = engine.confirm(&f.home, Client::Codex, selection, &token, &gate);
    panic!("did not reach planned process-exit boundary: {result:?}")
}

#[test]
fn restart_after_actual_process_exit_obeys_commit_decision_policy_and_preserves_new_data() {
    const TEST: &str =
        "restart_after_actual_process_exit_obeys_commit_decision_policy_and_preserves_new_data";
    const ROOT: &str = "CCA_SYNTHETIC_TEST_SWITCH_PROCESS_ROOT";
    const PHASE: &str = "CCA_SYNTHETIC_TEST_SWITCH_PROCESS_PHASE";
    if let Some(root) = std::env::var_os(ROOT) {
        let f = Fixture::at(Path::new(&root));
        // Only the enclosing test creates a synthetic profile and passes it to this child.
        assert_file(&f.home.join("auth.json"), AUTH);
        run_until_exit(&f, std::env::var(PHASE).unwrap().parse().unwrap());
    }
    for phase in [2, 3] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env(ROOT, tmp.path())
            .env(PHASE, phase.to_string())
            .output()
            .unwrap();
        assert_eq!(
            child.status.code(),
            Some(75),
            "{}",
            String::from_utf8_lossy(&child.stderr)
        );
        let stdout = std::str::from_utf8(&child.stdout).unwrap();
        let vault = stdout
            .lines()
            .find_map(|line| line.strip_prefix("FIXTURE_VAULT="))
            .unwrap();
        *f.vault.0.lock().unwrap() = serde_json::from_str(vault).unwrap();
        assert!(matches!(
            f.engine().preview(&f.home, Client::Codex, official()),
            Err(ConnectionError::Pending)
        ));
        assert_file(&f.home.join("config.toml"), CONFIG);
        assert_file(&f.home.join("auth.json"), AUTH);
        f.check_thread("original", "openai", "original title");
        // Session data added after the decision must survive either direction of recovery.
        f.db()
            .execute(
                "UPDATE threads SET title='edited after exit' WHERE id='original'",
                [],
            )
            .unwrap();
        let new = f.rollout("sessions/late.jsonl", "late", "external");
        let late = fs::read(&new).unwrap();
        assert!(matches!(
            f.engine()
                .recover(&f.home, Client::Codex, &|| Err(ConnectionError::Busy)),
            Err(ConnectionError::Busy)
        ));
        let locked = EndpointPolicy::default();
        if phase == 3 {
            assert!(f
                .with_policy(&locked)
                .recover(&f.home, Client::Codex, CLOSED)
                .is_err());
            assert_file(&f.home.join("config.toml"), CONFIG);
            f.check_thread("original", "openai", "edited after exit");
            assert!(matches!(
                f.engine().preview(&f.home, Client::Codex, official()),
                Err(ConnectionError::Pending)
            ));
        }
        let expected = if phase == 2 {
            Slot::Official
        } else {
            Slot::Provider
        };
        for _ in 0..2 {
            assert_eq!(
                f.engine().recover(&f.home, Client::Codex, CLOSED).unwrap(),
                expected
            );
        }
        assert_file(&new, &late);
        assert_file(&f.home.join("auth.json"), AUTH);
        let name = if expected == Slot::Provider {
            CODEX_PROVIDER_ID
        } else {
            "openai"
        };
        assert_jsonl(&f.home.join("sessions/original.jsonl"), "original", name);
        f.check_thread("original", name, "edited after exit");
        if expected == Slot::Provider {
            assert!(fs::read_to_string(f.home.join("config.toml"))
                .unwrap()
                .contains(KEY));
            assert_eq!(f.select(official()), Slot::Official);
            assert_file(&f.home.join("config.toml"), CONFIG);
        } else {
            assert!(f.vault.0.lock().unwrap().is_empty());
        }
    }
}

fn assert_no_secret(bytes: &[u8]) {
    for secret in [KEY, "initial-synthetic-oauth", "refreshed-synthetic-oauth"] {
        assert!(!bytes.windows(secret.len()).any(|w| w == secret.as_bytes()));
        // ProfileFiles stores raw bytes. A printable JSON number array is reversible too.
        let decimal = secret
            .bytes()
            .map(|b| b.to_string())
            .collect::<Vec<_>>()
            .join(",");
        assert!(!bytes
            .windows(decimal.len())
            .any(|w| w == decimal.as_bytes()));
    }
}

fn check_public_state(dir: &Path) {
    for item in fs::read_dir(dir).unwrap() {
        let path = item.unwrap().path();
        if path.is_dir() {
            check_public_state(&path);
        } else {
            assert_no_secret(&fs::read(path).unwrap());
        }
    }
}

#[test]
fn mid_commit_rolls_back_and_post_audit_cleanup_preserves_changes_without_duplicate_records() {
    use tx_engine::CrashPoint;
    for (fault, expected) in [
        (CrashPoint::MidCommittingAfter(1), Slot::Official),
        (CrashPoint::AfterAuditBeforeCleanup, Slot::Provider),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let e = f.engine();
        let profile = profile();
        let target = Selection::Provider(&profile, KEY);
        let p = e.preview(&f.home, Client::Codex, target).unwrap();
        let result = tx_engine::fault_injection::with(fault, || {
            e.confirm(&f.home, Client::Codex, target, &p.confirmation, CLOSED)
        });
        assert!(result.is_err());
        check_public_state(f.shared.base_dir());
        let before = fs::read(f.home.join("config.toml")).unwrap();
        if expected == Slot::Official {
            assert_eq!(before, CONFIG);
            assert!(f.audit.0.borrow().is_empty());
        } else {
            assert!(std::str::from_utf8(&before).unwrap().contains(KEY));
            assert_eq!(f.audit.0.borrow().len(), 1);
        }
        fs::write(f.home.join("auth.json"), REFRESHED).unwrap();
        f.db()
            .execute(
                "UPDATE threads SET title='edited before recovery' WHERE id='original'",
                [],
            )
            .unwrap();
        for _ in 0..2 {
            assert_eq!(
                f.engine().recover(&f.home, Client::Codex, CLOSED).unwrap(),
                expected
            );
        }
        assert_eq!(f.audit.0.borrow().len(), 1);
        assert_no_secret(&serde_json::to_vec(&*f.audit.0.borrow()).unwrap());
        assert_file(&f.home.join("config.toml"), &before);
        assert_file(&f.home.join("auth.json"), REFRESHED);
        let provider = if expected == Slot::Official {
            "openai"
        } else {
            CODEX_PROVIDER_ID
        };
        f.check_thread("original", provider, "edited before recovery");
        check_public_state(f.shared.base_dir());
    }
}

#[test]
fn committed_intent_waits_for_external_config_conflict_and_keeps_its_history_and_vault() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let profile = profile();
    let target = Selection::Provider(&profile, KEY);
    let p = e.preview(&f.home, Client::Codex, target).unwrap();
    assert!(!p.fields.is_empty());
    assert_no_secret(&serde_json::to_vec(&p).unwrap());
    let result =
        tx_engine::fault_injection::with(tx_engine::CrashPoint::AfterTerminalBeforeAudit, || {
            e.confirm(&f.home, Client::Codex, target, &p.confirmation, CLOSED)
        });
    assert!(result.is_err());
    let unrelated = b"model_provider = 'hand-edited'\n";
    fs::write(f.home.join("config.toml"), unrelated).unwrap();
    assert!(f.engine().recover(&f.home, Client::Codex, CLOSED).is_err());
    assert_file(&f.home.join("config.toml"), unrelated);
    assert_file(&f.home.join("auth.json"), AUTH);
    f.check_thread("original", "openai", "original title");
    assert!(matches!(
        e.preview(&f.home, Client::Codex, official()),
        Err(ConnectionError::Pending)
    ));
    assert!(!f.vault.0.lock().unwrap().is_empty());
    check_public_state(f.shared.base_dir());
    fs::write(f.home.join("config.toml"), CONFIG).unwrap();
    assert_eq!(
        f.engine().recover(&f.home, Client::Codex, CLOSED).unwrap(),
        Slot::Provider
    );
    assert_eq!(f.select(official()), Slot::Official);
    assert_file(&f.home.join("config.toml"), CONFIG);
    assert_file(&f.home.join("auth.json"), AUTH);
    f.check_thread("original", "openai", "original title");
    assert_no_secret(&serde_json::to_vec(&*f.audit.0.borrow()).unwrap());
}

#[test]
fn interrupted_round_trip_includes_late_sessions_preserves_ownership_and_follows_archives() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let profile = profile();
    let target = Selection::Provider(&profile, KEY);
    let interrupt = |selection| {
        let p = e.preview(&f.home, Client::Codex, selection).unwrap();
        assert!(tx_engine::fault_injection::with(
            tx_engine::CrashPoint::AfterTerminalBeforeAudit,
            || e.confirm(&f.home, Client::Codex, selection, &p.confirmation, CLOSED)
        )
        .is_err());
    };
    interrupt(target);
    let db = f.db();
    db.execute(
        "INSERT INTO threads VALUES('late-official',NULL,'official latecomer',1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO threads VALUES('late-protected',?1,'existing API history',1)",
        [CODEX_PROVIDER_ID],
    )
    .unwrap();
    let late = f.home.join("sessions/late-official.jsonl");
    let absent = [
        br#"{"type":"session_meta","payload":{"id":"late-official","future":8}}"#.as_slice(),
        b"\r\n",
        BODY,
    ]
    .concat();
    fs::write(&late, &absent).unwrap();
    let protected = f.rollout(
        "sessions/protected.jsonl",
        "late-protected",
        CODEX_PROVIDER_ID,
    );
    let protected_bytes = fs::read(&protected).unwrap();
    assert_eq!(
        e.recover(&f.home, Client::Codex, CLOSED).unwrap(),
        Slot::Provider
    );
    f.check_thread("late-official", CODEX_PROVIDER_ID, "official latecomer");
    assert!(fs::read_to_string(&late)
        .unwrap()
        .contains(CODEX_PROVIDER_ID));

    interrupt(official());
    let archived = f.home.join("archived_sessions/moved.jsonl");
    fs::rename(f.home.join("sessions/original.jsonl"), &archived).unwrap();
    let added = f.rollout(
        "archived_sessions/late-api.jsonl",
        "late-api",
        CODEX_PROVIDER_ID,
    );
    db.execute(
        "INSERT INTO threads VALUES('late-api',?1,'API latecomer',1)",
        [CODEX_PROVIDER_ID],
    )
    .unwrap();
    assert_eq!(
        e.recover(&f.home, Client::Codex, CLOSED).unwrap(),
        Slot::Official
    );
    assert_file(&late, &absent);
    assert_file(&protected, &protected_bytes);
    assert_file(&f.home.join("config.toml"), CONFIG);
    assert_file(&f.home.join("auth.json"), AUTH);
    assert_jsonl(&archived, "original", "openai");
    assert_jsonl(&added, "late-api", "openai");
    f.check_thread("late-protected", CODEX_PROVIDER_ID, "existing API history");
    f.check_thread("late-api", "openai", "API latecomer");
    assert_eq!(
        db.query_row(
            "SELECT model_provider FROM threads WHERE id='late-official'",
            [],
            |r| r.get::<_, Option<String>>(0)
        )
        .unwrap(),
        None
    );
}

#[test]
fn official_recovery_preserves_fresh_oauth_or_restores_a_removed_auth_file() {
    let candidate = profile();
    for change in [Some(REFRESHED), None] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        f.select(Selection::Provider(&candidate, KEY));
        let e = f.engine();
        let p = e.preview(&f.home, Client::Codex, official()).unwrap();
        assert!(tx_engine::fault_injection::with(
            tx_engine::CrashPoint::AfterTerminalBeforeAudit,
            || e.confirm(&f.home, Client::Codex, official(), &p.confirmation, CLOSED)
        )
        .is_err());
        let auth = f.home.join("auth.json");
        match change {
            Some(fresh) => fs::write(&auth, fresh).unwrap(),
            None => fs::remove_file(&auth).unwrap(),
        }
        assert_eq!(
            e.recover(&f.home, Client::Codex, CLOSED).unwrap(),
            Slot::Official
        );
        assert_file(&auth, change.unwrap_or(AUTH));
        assert_file(&f.home.join("config.toml"), CONFIG);
        f.check_thread("original", "openai", "original title");
    }
}

fn fixture_file(root: &Path, relative: &str, data: &[u8]) -> PathBuf {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, data).unwrap();
    path
}
fn json_file(path: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn claude_code_official_and_saved_provider_preserve_credentials_projects_history_and_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let settings = fixture_file(
        &f.home,
        "settings.json",
        br#"{
      "model":"sonnet","env":{"EDITOR":"vim"},
      "permissions":{"allow":["Read"]},"hooks":{"Stop":[]},"mcpServers":{"mine":{"command":"local"}}
    }"#,
    );
    let oauth=br#"{"claudeAiOauth":{"accessToken":"synthetic-claude-session","refreshToken":"synthetic-claude-refresh","expiresAt":1778000000000,"scopes":["user:inference"]}}"#;
    let credentials = fixture_file(&f.home, ".credentials.json", oauth);
    let chat=br#"{"type":"user","sessionId":"ad59f5e9-c34a-4519-9dfa-1a0fcb233b6b","message":{"role":"user","content":"fixture prompt"}}
"#;
    let project = fixture_file(
        &f.home,
        "projects/example/ad59f5e9-c34a-4519-9dfa-1a0fcb233b6b.jsonl",
        chat,
    );
    let history_line =
        b"{\"display\":\"fixture prompt\",\"project\":\"example\",\"timestamp\":1778000000000}\n";
    let history = fixture_file(&f.home, "history.jsonl", history_line);
    let candidate = profile();
    let target = Selection::Provider(&candidate, KEY);
    let e = f.engine();
    let switch = |selection| {
        let p = e.preview(&f.home, Client::ClaudeCode, selection).unwrap();
        assert!(!p.synchronize_history);
        assert_no_secret(&serde_json::to_vec(&p).unwrap());
        e.confirm(
            &f.home,
            Client::ClaudeCode,
            selection,
            &p.confirmation,
            CLOSED,
        )
        .unwrap()
    };
    assert_eq!(switch(target), Slot::Provider);
    let mut api = json_file(&settings);
    assert_eq!(
        api["env"]["ANTHROPIC_BASE_URL"],
        "https://gateway.fixture.test"
    );
    assert_eq!(api["env"]["ANTHROPIC_AUTH_TOKEN"], KEY);
    assert_eq!(api["env"]["ANTHROPIC_DEFAULT_OPUS_MODEL"], "third-party");
    api["env"]["EDITOR"] = "nano".into();
    fs::write(&settings, serde_json::to_vec(&api).unwrap()).unwrap();
    let appended=[chat.as_slice(),b"{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":\"fixture reply\"}}\n"].concat();
    fs::write(&project, &appended).unwrap();
    for selection in [official(), Selection::SavedProvider, official()] {
        let expected = if matches!(selection, Selection::Official(_)) {
            Slot::Official
        } else {
            Slot::Provider
        };
        assert_eq!(switch(selection), expected);
        let value = json_file(&settings);
        assert_eq!(value["env"]["EDITOR"], "nano");
        assert_eq!(value["hooks"], serde_json::json!({"Stop":[]}));
        assert_eq!(value["permissions"], serde_json::json!({"allow":["Read"]}));
        assert_eq!(value["mcpServers"]["mine"]["command"], "local");
        if expected == Slot::Official {
            assert_eq!(value["model"], "sonnet");
            assert_eq!(value["env"], serde_json::json!({"EDITOR":"nano"}));
        } else {
            assert_eq!(value["env"]["ANTHROPIC_AUTH_TOKEN"], KEY);
        }
        assert_file(&credentials, oauth);
        assert_file(&project, &appended);
        assert_file(&history, history_line);
    }
}

#[test]
fn claude_desktop_switches_only_its_gateway_and_selectors_preserving_cookies_and_session_storage() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let desktop = br#"{ "deploymentMode": "1p", "mcpServers": {"mine":{"command":"local"}} }"#;
    let config = fixture_file(&f.home, "claude_desktop_config.json", desktop);
    let user_id = "0b5b5cca-a0e5-44c4-befc-1a7bbc7e0f8a";
    let meta = fixture_file(
        &f.home,
        "configLibrary/_meta.json",
        &serde_json::to_vec(
            &serde_json::json!({"appliedId":user_id,"entries":[{"id":user_id,"name":"Personal"}]}),
        )
        .unwrap(),
    );
    let user_entry = br#"{ "deploymentMode":"1p","unrelated":true }"#;
    let foreign = fixture_file(
        &f.home,
        &format!("configLibrary/{user_id}.json"),
        user_entry,
    );
    let session_bytes = b"\x03\x10fixture-session-storage-record\0";
    let session = fixture_file(&f.home, "Session Storage/000003.log", session_bytes);
    let old_history = b"{\"id\":\"private-chat\",\"title\":\"Synthetic history\"}\n";
    let history = fixture_file(
        &f.home,
        "local-agent-mode-sessions/session-index.jsonl",
        old_history,
    );
    let cookies = fixture_file(&f.home, "Network/Cookies", &[]);
    let db = Connection::open(&cookies).unwrap();
    db.execute_batch(
        "CREATE TABLE cookies(host_key TEXT,name TEXT,encrypted_value BLOB);
        INSERT INTO cookies VALUES('claude.ai','sessionKey',x'7631300011ff');",
    )
    .unwrap();
    drop(db);
    let cookie_bytes = fs::read(&cookies).unwrap();
    let candidate = profile();
    let e = f.engine();
    let switch = |selection| {
        let p = e
            .preview(&f.home, Client::ClaudeDesktop, selection)
            .unwrap();
        assert!(!p.synchronize_history);
        assert_no_secret(&serde_json::to_vec(&p).unwrap());
        e.confirm(
            &f.home,
            Client::ClaudeDesktop,
            selection,
            &p.confirmation,
            CLOSED,
        )
        .unwrap()
    };
    assert_eq!(switch(Selection::Provider(&candidate, KEY)), Slot::Provider);
    let mut index = json_file(&meta);
    let id = index["appliedId"].as_str().unwrap().to_owned();
    assert_ne!(id, user_id);
    let gateway = f.home.join("configLibrary").join(format!("{id}.json"));
    let mut active = json_file(&gateway);
    assert_eq!(active["inferenceGatewayApiKey"], KEY);
    assert_eq!(
        active["inferenceGatewayBaseUrl"],
        "https://gateway.fixture.test"
    );
    active["inferenceGatewayApiKey"] = "synthetic-client-encrypted-value".into();
    let encrypted = serde_json::to_vec(&active).unwrap();
    fs::write(&gateway, &encrypted).unwrap();
    index["entries"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"id":"other-local-entry","name":"Later"}));
    fs::write(&meta, serde_json::to_vec(&index).unwrap()).unwrap();
    // Dropping a switch-to-official preview must preserve the active 3p
    // selection and the client's own opaque rewrite of the gateway key.
    let files = [
        &config, &meta, &gateway, &foreign, &history, &session, &cookies,
    ];
    let snapshot = || files.map(|path| fs::read(path).unwrap());
    let before = snapshot();
    let preview = e
        .preview(&f.home, Client::ClaudeDesktop, official())
        .unwrap();
    assert!(!preview.synchronize_history);
    assert!(!preview.fields.is_empty());
    drop(preview);
    assert!(
        snapshot() == before,
        "discarded preview changed desktop data"
    );
    for selection in [official(), Selection::SavedProvider, official()] {
        let expected = if matches!(selection, Selection::Official(_)) {
            Slot::Official
        } else {
            Slot::Provider
        };
        if expected == Slot::Provider {
            let diff = e
                .preview(&f.home, Client::ClaudeDesktop, selection)
                .unwrap();
            assert!(diff
                .fields
                .iter()
                .any(|f| f.field == "inferenceGatewayApiKey"));
        }
        assert_eq!(switch(selection), expected);
        let index = json_file(&meta);
        if expected == Slot::Official {
            assert_file(&config, desktop);
            assert_eq!(index["appliedId"], user_id);
            assert_file(&gateway, &encrypted);
        } else {
            assert_eq!(json_file(&config)["deploymentMode"], "3p");
            assert_eq!(index["appliedId"], id);
            assert_eq!(json_file(&gateway)["inferenceGatewayApiKey"], KEY);
        }
        assert!(index["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["id"] == "other-local-entry"));
        assert_file(&foreign, user_entry);
        assert_file(&session, session_bytes);
        assert_file(&cookies, &cookie_bytes);
        assert_file(&history, old_history);
    }
}

#[test]
fn status_distinguishes_initial_external_and_unsettled_profiles_without_creating_state() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let status = || f.engine().status(&f.home, Client::Codex).unwrap();
    assert_eq!(status().slot, Some(Slot::Official));
    assert!(!f.home.exists() && !f.shared.base_dir().exists());
    f.initialize();
    fs::write(f.home.join("config.toml"), "model_provider='external'\n").unwrap();
    assert_eq!(status().slot, None);
    assert!(!status().has_saved_provider);
    fs::write(f.home.join("config.toml"), CONFIG).unwrap();
    let profile = profile();
    let selection = Selection::Provider(&profile, KEY);
    let engine = f.engine();
    let preview = engine.preview(&f.home, Client::Codex, selection).unwrap();
    assert!(tx_engine::fault_injection::with(
        tx_engine::CrashPoint::AfterTerminalBeforeAudit,
        || engine.confirm(
            &f.home,
            Client::Codex,
            selection,
            &preview.confirmation,
            CLOSED
        )
    )
    .is_err());
    let pending = status();
    assert!(pending.recovery_pending);
    assert_eq!(pending.slot, None);
    assert_eq!(
        engine.recover(&f.home, Client::Codex, CLOSED).unwrap(),
        Slot::Provider
    );
    assert_eq!(status().slot, Some(Slot::Provider));
    f.select(official());
    let back = status();
    assert_eq!(back.slot, Some(Slot::Official));
    assert!(back.has_saved_provider && !back.recovery_pending);
}

#[test]
fn saved_key_reuse_matches_preview_for_host_collisions_and_rejects_embedded_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    let client = Client::Codex;
    let p = profile();
    let key = "gateway";
    let id = engine
        .save_provider_profile(&f.home, client, None, Some("A"), &p, key)
        .unwrap();
    let preview = engine
        .preview(&f.home, client, Selection::Provider(&p, key))
        .unwrap();
    assert!(preview.provider_host.is_none());
    let reuse = |url| engine.provider_profile_key(&f.home, client, &id, url);
    assert!(reuse("https://gateway.fixture.test/v2").is_ok_and(|stored| stored.as_str() == key));
    for url in [
        "https://gateway.fixture.test/gateway",
        "https://gateway.fixture.test/%67ateway",
        "https://gateway.fixture.test:444/v1",
    ] {
        assert!(reuse(url).is_err());
    }
}

#[test]
fn preview_omits_host_that_reveals_new_saved_or_previously_used_credential() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let unrestricted = EndpointPolicy {
        allow_custom_endpoints: true,
        ..Default::default()
    };
    let engine = f.with_policy(&unrestricted);
    for (key, endpoint) in [
        ("SyNtHeTiC", "https://synthetic.example.test/v1"),
        ("虚构", "https://本机虚构线路.example.test/v1"),
    ] {
        let mut profile = profile();
        profile.base_url = endpoint.into();
        let select = Selection::Provider(&profile, key);
        let preview = engine.preview(&f.home, Client::Codex, select).unwrap();
        assert!(preview.provider_host.is_none());
        engine
            .confirm(
                &f.home,
                Client::Codex,
                select,
                &preview.confirmation,
                CLOSED,
            )
            .unwrap();
        let back = engine.preview(&f.home, Client::Codex, official()).unwrap();
        engine
            .confirm(
                &f.home,
                Client::Codex,
                official(),
                &back.confirmation,
                CLOSED,
            )
            .unwrap();
        assert!(engine
            .preview(&f.home, Client::Codex, Selection::SavedProvider)
            .unwrap()
            .provider_host
            .is_none());
        assert!(engine
            .preview(
                &f.home,
                Client::Codex,
                Selection::Provider(&profile, "replacement-token")
            )
            .unwrap()
            .provider_host
            .is_none());
    }
}

struct PendingProvider {
    directory: PathBuf,
    tx: String,
    provider_config: Vec<u8>,
    backup: Vec<u8>,
    protected_session: Vec<u8>,
}

fn pending_id(directory: &Path) -> String {
    let marker: serde_json::Value =
        serde_json::from_slice(&fs::read(directory.join("pending.json")).unwrap()).unwrap();
    marker["tx"].as_str().unwrap().to_owned()
}

fn db_backup(directory: &Path, tx: &str) -> PathBuf {
    directory.join("work").join(tx).join("history/root.sqlite")
}

// Public confirm publishes the original decision and backup. Recreate an interrupted
// materialization using the planner's exact config bytes, plus later client activity.
fn partially_applied_provider(f: &Fixture) -> PendingProvider {
    f.initialize();
    f.db().execute(
        "INSERT INTO threads VALUES ('existing-target',?1,'belongs to the existing provider',1)",
        [CODEX_PROVIDER_ID],
    ).unwrap();
    let protected_path = f.rollout(
        "archived_sessions/existing.jsonl",
        "existing-target",
        CODEX_PROVIDER_ID,
    );
    let protected_session = fs::read(&protected_path).unwrap();
    let candidate = profile();
    let target = Selection::Provider(&candidate, KEY);
    let original = f.engine();
    let preview = original.preview(&f.home, Client::Codex, target).unwrap();
    assert!(tx_engine::fault_injection::with(
        tx_engine::CrashPoint::AfterTerminalBeforeAudit,
        || original.confirm(
            &f.home,
            Client::Codex,
            target,
            &preview.confirmation,
            CLOSED
        )
    )
    .is_err());
    let directory = f
        .shared
        .install_dir_for(&f.home)
        .unwrap()
        .1
        .join("connection-codex");
    let tx = pending_id(&directory);
    let backup = fs::read(db_backup(&directory, &tx)).unwrap();
    assert!(backup.starts_with(b"SQLite format 3\0"));
    let files = connections::profiles::ProfileFiles::from([
        ("config.toml".into(), Some(CONFIG.to_vec())),
        ("auth.json".into(), Some(AUTH.to_vec())),
    ]);
    let applied = connections::profiles::provider(Client::Codex, &files, &candidate, KEY).unwrap();
    let provider_config = applied["config.toml"].clone().unwrap();
    fs::write(f.home.join("config.toml"), &provider_config).unwrap();
    f.db()
        .execute(
            "UPDATE threads SET model_provider=?1 WHERE id='original'",
            [CODEX_PROVIDER_ID],
        )
        .unwrap();
    // The original rollout still has its official header. The API client also wrote a new session.
    f.db()
        .execute(
            "INSERT INTO threads VALUES ('late-api',?1,'new API history',1)",
            [CODEX_PROVIDER_ID],
        )
        .unwrap();
    f.rollout("sessions/late.jsonl", "late-api", CODEX_PROVIDER_ID);
    fs::write(f.home.join("auth.json"), REFRESHED).unwrap();
    assert!(matches!(
        original.preview(&f.home, Client::Codex, official()),
        Err(ConnectionError::Pending)
    ));
    let old_status = original.status(&f.home, Client::Codex).unwrap();
    assert!(old_status.recovery_pending && !old_status.can_return_official);
    PendingProvider {
        directory,
        tx,
        provider_config,
        backup,
        protected_session,
    }
}

fn interrupt_official_compensation(
    f: &Fixture,
    old: &PendingProvider,
    fault: tx_engine::CrashPoint,
) -> String {
    let restricted = EndpointPolicy::default();
    let engine = f.with_policy(&restricted);
    let status = engine.status(&f.home, Client::Codex).unwrap();
    assert!(status.recovery_pending && status.can_return_official);
    let preview = engine.preview(&f.home, Client::Codex, official()).unwrap();
    assert_eq!((preview.from, preview.to), (Slot::Provider, Slot::Official));
    assert!(preview.synchronize_history);
    assert_no_secret(&serde_json::to_vec(&preview).unwrap());
    assert!(tx_engine::fault_injection::with(fault, || engine.confirm(
        &f.home,
        Client::Codex,
        official(),
        &preview.confirmation,
        CLOSED
    ))
    .is_err());
    let replacement = pending_id(&old.directory);
    assert_ne!(old.tx, replacement);
    let new_snapshot = fs::read(db_backup(&old.directory, &replacement)).unwrap();
    assert!(new_snapshot.starts_with(b"SQLite format 3\0") && new_snapshot != old.backup);
    assert_file(&db_backup(&old.directory, &old.tx), &old.backup);
    assert_file(&f.home.join("auth.json"), REFRESHED);
    assert_file(&f.home.join("config.toml"), &old.provider_config);
    replacement
}

fn check_compensated(f: &Fixture, old: &PendingProvider) {
    let locked = EndpointPolicy::default();
    let engine = f.with_policy(&locked);
    let status = engine.status(&f.home, Client::Codex).unwrap();
    assert_eq!(status.slot, Some(Slot::Official));
    assert!(!status.recovery_pending && !status.can_return_official && status.has_saved_provider);
    assert!(!old.directory.join("pending.json").exists());
    assert_file(&f.home.join("config.toml"), CONFIG);
    assert_file(&f.home.join("auth.json"), REFRESHED);
    f.check_thread("original", "openai", "original title");
    f.check_thread("late-api", "openai", "new API history");
    f.check_thread(
        "existing-target",
        CODEX_PROVIDER_ID,
        "belongs to the existing provider",
    );
    assert_jsonl(
        &f.home.join("sessions/original.jsonl"),
        "original",
        "openai",
    );
    assert_jsonl(&f.home.join("sessions/late.jsonl"), "late-api", "openai");
    assert_file(
        &f.home.join("archived_sessions/existing.jsonl"),
        &old.protected_session,
    );
    assert!(matches!(
        engine.preview(&f.home, Client::Codex, Selection::SavedProvider),
        Err(ConnectionError::Endpoint)
    ));
    let audit_before = serde_json::to_vec(&*f.audit.0.borrow()).unwrap();
    assert_no_secret(&audit_before);
    assert_eq!(
        engine.recover(&f.home, Client::Codex, CLOSED).unwrap(),
        Slot::Official
    );
    assert_eq!(
        serde_json::to_vec(&*f.audit.0.borrow()).unwrap(),
        audit_before
    );
    check_public_state(f.shared.base_dir());
}

#[test]
fn locked_official_compensation_preparing_rollback_retains_original_intent_then_allows_a_fresh_confirmation(
) {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let old = partially_applied_provider(&f);
    let vault_before = f.vault.0.lock().unwrap().clone();
    let replacement =
        interrupt_official_compensation(&f, &old, tx_engine::CrashPoint::AfterPreparing);
    let locked = EndpointPolicy::default();
    let engine = f.with_policy(&locked);
    assert!(matches!(
        engine.recover(&f.home, Client::Codex, CLOSED),
        Err(ConnectionError::Pending)
    ));
    assert_eq!(pending_id(&old.directory), old.tx);
    assert!(f.vault.0.lock().unwrap().eq(&vault_before));
    assert_file(&db_backup(&old.directory, &old.tx), &old.backup);
    assert!(!db_backup(&old.directory, &replacement).exists());
    assert_file(&f.home.join("config.toml"), &old.provider_config);
    f.check_thread("original", CODEX_PROVIDER_ID, "original title");
    assert!(f
        .audit
        .0
        .borrow()
        .iter()
        .all(|entry| entry.tx_id.as_deref() != Some(&old.tx)));
    let p = engine.preview(&f.home, Client::Codex, official()).unwrap();
    assert_eq!(
        engine
            .confirm(&f.home, Client::Codex, official(), &p.confirmation, CLOSED)
            .unwrap(),
        Slot::Official
    );
    check_compensated(&f, &old);
}

#[test]
fn locked_official_compensation_committed_recovery_keeps_history_and_audits_both_decisions_once() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let old = partially_applied_provider(&f);
    let replacement =
        interrupt_official_compensation(&f, &old, tx_engine::CrashPoint::AfterTerminalBeforeAudit);
    assert!(f.audit.0.borrow().is_empty());
    let locked = EndpointPolicy::default();
    assert_eq!(
        f.with_policy(&locked)
            .recover(&f.home, Client::Codex, CLOSED)
            .unwrap(),
        Slot::Official
    );
    for id in [&old.tx, &replacement] {
        assert_eq!(
            f.audit
                .0
                .borrow()
                .iter()
                .filter(|entry| entry.tx_id.as_ref() == Some(id))
                .count(),
            1
        );
        assert!(!db_backup(&old.directory, id).exists());
    }
    check_compensated(&f, &old);
}

const ROTATED_KEY: &str = "synthetic-replacement-key";
const DESKTOP_GATEWAY: &str = "configLibrary/7dcf4976-a81d-4e4d-9bdc-cd142f5b4f8b.json";

fn committed_provider(
    f: &Fixture,
    client: Client,
    candidate: &ProviderProfile,
    key: &str,
    interrupt: bool,
) {
    let e = f.engine();
    let selected = Selection::Provider(candidate, key);
    let preview = e.preview(&f.home, client, selected).unwrap();
    let confirm = || e.confirm(&f.home, client, selected, &preview.confirmation, CLOSED);
    if interrupt {
        assert!(tx_engine::fault_injection::with(
            tx_engine::CrashPoint::AfterTerminalBeforeAudit,
            confirm
        )
        .is_err());
    } else {
        assert_eq!(confirm().unwrap(), Slot::Provider);
    }
}

fn select_on(
    engine: &ConnectionEngine<'_>,
    home: &Path,
    client: Client,
    selection: Selection<'_>,
) -> Slot {
    let p = engine.preview(home, client, selection).unwrap();
    engine
        .confirm(home, client, selection, &p.confirmation, CLOSED)
        .unwrap()
}

#[test]
fn superseded_provider_restores_codex_and_claude_independent_edits_without_overwriting_a_foreign_route(
) {
    for client in [Client::Codex, Client::ClaudeCode] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        f.initialize();
        let first = profile();
        let mut next = first.clone();
        next.model = "next-model".into();
        next.base_url.push_str("/next");
        committed_provider(&f, client, &first, KEY, false);
        committed_provider(&f, client, &next, ROTATED_KEY, true);
        let (path, independent, conflicting) = if client == Client::Codex {
            let path = f.home.join("config.toml");
            let src = fs::read_to_string(&path).unwrap();
            let independent = format!("theme = 'dark'\r\n{src}");
            let foreign = independent.replace(KEY, "unknown-native-credential");
            fs::write(f.home.join("auth.json"), REFRESHED).unwrap();
            (path, independent.into_bytes(), foreign.into_bytes())
        } else {
            let path = f.home.join("settings.json");
            let mut current = json_file(&path);
            current["env"]["EDITOR"] = "nano".into();
            let independent = serde_json::to_vec(&current).unwrap();
            current["env"]["ANTHROPIC_AUTH_TOKEN"] = "unknown-native-credential".into();
            (path, independent, serde_json::to_vec(&current).unwrap())
        };
        let locked = EndpointPolicy::default();
        let e = f.with_policy(&locked);
        fs::write(&path, &conflicting).unwrap();
        assert!(e.preview(&f.home, client, official()).is_err());
        assert_file(&path, &conflicting);
        fs::write(&path, &independent).unwrap();
        assert_eq!(select_on(&e, &f.home, client, official()), Slot::Official);
        if client == Client::Codex {
            assert_file(&path, &[b"theme = 'dark'\r\n".as_slice(), CONFIG].concat());
            assert_file(&f.home.join("auth.json"), REFRESHED);
            f.check_thread("original", "openai", "original title");
        } else {
            assert_eq!(
                json_file(&path)["env"],
                serde_json::json!({"EDITOR":"nano"})
            );
        }
        assert_eq!(
            select_on(&f.engine(), &f.home, client, Selection::SavedProvider),
            Slot::Provider
        );
        assert!(fs::read_to_string(&path).unwrap().contains(ROTATED_KEY));
    }
}

#[test]
fn superseded_provider_desktop_distinguishes_rotated_keys_and_reactivates_its_verified_dormant_gateway(
) {
    let client = Client::ClaudeDesktop;
    for (same_route, encrypted) in [(true, false), (true, true), (false, true)] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        let config = fixture_file(
            &f.home,
            "claude_desktop_config.json",
            br#"{"deploymentMode":"1p"}"#,
        );
        let first = profile();
        let mut next = first.clone();
        if !same_route {
            next.base_url.push_str("/changed");
        }
        committed_provider(&f, client, &first, KEY, false);
        committed_provider(&f, client, &next, ROTATED_KEY, true);
        let gateway = f.home.join(DESKTOP_GATEWAY);
        let mut current = json_file(&gateway);
        if encrypted {
            current["inferenceGatewayApiKey"] = "native-opaque-encoding".into();
        }
        let expected = serde_json::to_vec(&current).unwrap();
        fs::write(&gateway, &expected).unwrap();
        let meta = f.home.join("configLibrary/_meta.json");
        let mut index = json_file(&meta);
        index["uiTheme"] = "dark".into();
        fs::write(&meta, serde_json::to_vec(&index).unwrap()).unwrap();
        let locked = EndpointPolicy::default();
        let restricted = f.with_policy(&locked);
        if encrypted && !same_route {
            let mut foreign = index.clone();
            foreign["entries"][0]["name"] = "foreign entry".into();
            fs::write(&meta, serde_json::to_vec(&foreign).unwrap()).unwrap();
            assert!(restricted.preview(&f.home, client, official()).is_err());
            assert_file(&gateway, &expected);
            fs::write(&meta, serde_json::to_vec(&index).unwrap()).unwrap();
            let preview = restricted.preview(&f.home, client, official()).unwrap();
            assert!(tx_engine::fault_injection::with(
                tx_engine::CrashPoint::AfterTerminalBeforeAudit,
                || restricted.confirm(&f.home, client, official(), &preview.confirmation, CLOSED)
            )
            .is_err());
            assert_eq!(
                restricted.recover(&f.home, client, CLOSED).unwrap(),
                Slot::Official
            );
        } else {
            assert_eq!(
                select_on(&restricted, &f.home, client, official()),
                Slot::Official
            );
        }
        assert_eq!(json_file(&config)["deploymentMode"], "1p");
        assert_eq!(json_file(&meta)["uiTheme"], "dark");
        assert!(json_file(&meta).get("appliedId").is_none());
        if encrypted {
            assert_file(&gateway, &expected);
            current["inferenceGatewayApiKey"] = "changed-after-confirm".into();
            fs::write(&gateway, serde_json::to_vec(&current).unwrap()).unwrap();
            assert!(f
                .engine()
                .preview(&f.home, client, Selection::SavedProvider)
                .is_err());
            fs::write(&gateway, &expected).unwrap();
        } else {
            assert!(!gateway.exists());
        }
        assert_eq!(
            select_on(&f.engine(), &f.home, client, Selection::SavedProvider),
            Slot::Provider
        );
        assert_eq!(json_file(&gateway)["inferenceGatewayApiKey"], ROTATED_KEY);
        // The next ordinary API -> Official return also seals the dormant snapshot.
        let mut recoded = json_file(&gateway);
        recoded["inferenceGatewayApiKey"] = "native-b-after-activation".into();
        let recoded = serde_json::to_vec(&recoded).unwrap();
        if encrypted {
            fs::write(&gateway, &recoded).unwrap();
        }
        assert_eq!(
            select_on(&f.engine(), &f.home, client, official()),
            Slot::Official
        );
        if encrypted {
            assert_file(&gateway, &expected);
            let private_slot = || {
                let vault = f.vault.0.lock().unwrap();
                let slots: Vec<_> = vault
                    .iter()
                    .filter(|(id, _)| id.ends_with("-slot"))
                    .collect();
                assert_eq!(slots.len(), 1);
                let (id, bytes) = slots[0];
                let slot: serde_json::Value = serde_json::from_slice(bytes).unwrap();
                assert_eq!(
                    slot["last_provider_gateway"].as_str().unwrap().as_bytes(),
                    recoded.as_slice()
                );
                id.clone()
            };
            let earlier = private_slot();
            current["inferenceGatewayApiKey"] = "changed-after-ordinary-return".into();
            fs::write(&gateway, serde_json::to_vec(&current).unwrap()).unwrap();
            assert!(f
                .engine()
                .preview(&f.home, client, Selection::SavedProvider)
                .is_err());
            fs::write(&gateway, &expected).unwrap();
            assert_eq!(
                select_on(&f.engine(), &f.home, client, Selection::SavedProvider),
                Slot::Provider
            );
            assert_eq!(json_file(&gateway)["inferenceGatewayApiKey"], ROTATED_KEY);
            assert_ne!(private_slot(), earlier);
        } else {
            assert!(!gateway.exists());
        }
    }
}

#[test]
fn superseded_provider_desktop_first_activation_preserves_unrelated_edits_before_meta_was_written()
{
    let client = Client::ClaudeDesktop;
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let config = fixture_file(
        &f.home,
        "claude_desktop_config.json",
        br#"{"deploymentMode":"1p"}"#,
    );
    let meta = fixture_file(&f.home, "configLibrary/_meta.json", br#"{"entries":[]}"#);
    committed_provider(&f, client, &profile(), KEY, true);
    fs::write(
        &meta,
        br#"{"entries":[{"id":"another","name":"mine"}],"uiTheme":"dark"}"#,
    )
    .unwrap();
    let locked = EndpointPolicy::default();
    assert_eq!(
        select_on(&f.with_policy(&locked), &f.home, client, official()),
        Slot::Official
    );
    assert!(!f.home.join(DESKTOP_GATEWAY).exists());
    assert_eq!(
        json_file(&meta),
        serde_json::json!({"entries":[{"id":"another","name":"mine"}],"uiTheme":"dark"})
    );
    assert_eq!(json_file(&config)["deploymentMode"], "1p");
}

#[test]
fn desktop_official_seals_presence_and_absence_while_v1_can_only_replace_an_unverified_key_after_preview(
) {
    let client = Client::ClaudeDesktop;
    for legacy in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        fixture_file(
            &f.home,
            "claude_desktop_config.json",
            br#"{"deploymentMode":"1p"}"#,
        );
        committed_provider(&f, client, &profile(), KEY, false);
        let e = f.engine();
        let gateway = f.home.join(DESKTOP_GATEWAY);
        let current = f
            .shared
            .install_dir_for(&f.home)
            .unwrap()
            .1
            .join("connection-claude-desktop/current.json");
        let mut g = json_file(&gateway);
        // An actor separate from Desktop can change the field before deactivation.
        // Its value is indistinguishable from local OS re-encoding.
        g["inferenceGatewayApiKey"] = "foreign-before-return".into();
        let before = serde_json::to_vec(&g).unwrap();
        fs::write(&gateway, &before).unwrap();
        assert_eq!(select_on(&e, &f.home, client, official()), Slot::Official);
        assert_file(&gateway, &before);
        let mut cursor = json_file(&current);
        assert_eq!(cursor["format"], "DesktopOfficialV3");
        g["inferenceGatewayApiKey"] = "foreign-while-official".into();
        let altered = serde_json::to_vec(&g).unwrap();
        fs::write(&gateway, &altered).unwrap();
        assert!(e
            .preview(&f.home, client, Selection::SavedProvider)
            .is_err());
        let preimage = if legacy {
            // V1 from the accepted engine contained neither a proof nor a v3 marker.
            let mut vault = f.vault.0.lock().unwrap();
            vault.retain(|k, _| !k.ends_with("-dormant-gateway"));
            drop(vault);
            assert!(e
                .preview(&f.home, client, Selection::SavedProvider)
                .is_err());
            cursor["format"] = "V1".into();
            fs::write(&current, serde_json::to_vec(&cursor).unwrap()).unwrap();
            &altered
        } else {
            fs::write(&gateway, &before).unwrap();
            &before
        };
        let preview = e
            .preview(&f.home, client, Selection::SavedProvider)
            .unwrap();
        assert!(preview
            .fields
            .iter()
            .any(|c| c.file == DESKTOP_GATEWAY && c.field == "inferenceGatewayApiKey"));
        assert_no_secret(&serde_json::to_vec(&preview).unwrap());
        assert_file(&gateway, preimage);
        assert_eq!(
            e.confirm(
                &f.home,
                client,
                Selection::SavedProvider,
                &preview.confirmation,
                CLOSED
            )
            .unwrap(),
            Slot::Provider
        );
        assert_eq!(json_file(&current)["format"], "V1");
        assert_eq!(json_file(&gateway)["inferenceGatewayApiKey"], KEY);
        assert_eq!(select_on(&e, &f.home, client, official()), Slot::Official);
        assert_file(&gateway, preimage);
    }

    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    fixture_file(
        &f.home,
        "claude_desktop_config.json",
        br#"{"deploymentMode":"1p"}"#,
    );
    committed_provider(&f, client, &profile(), KEY, false);
    let gateway = f.home.join(DESKTOP_GATEWAY);
    let meta = f.home.join("configLibrary/_meta.json");
    let active = fs::read(&gateway).unwrap();
    let entries = json_file(&meta)["entries"].clone();
    assert_eq!(
        select_on(&f.engine(), &f.home, client, official()),
        Slot::Official
    );
    assert!(!gateway.exists());
    fs::write(&gateway, active).unwrap();
    fs::write(
        &meta,
        serde_json::to_vec(&serde_json::json!({"entries":entries})).unwrap(),
    )
    .unwrap();
    assert!(f
        .engine()
        .preview(&f.home, client, Selection::SavedProvider)
        .is_err());
}

#[test]
fn claude_desktop_stock_empty_default_entry_counts_as_official_while_real_3p_entries_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let client = Client::ClaudeDesktop;
    let default_id = "f1c72f57-931e-4f2c-9633-9684ff69ce40";

    // 1. Stock Claude Desktop: no `deploymentMode`, `_meta.json` appliedId points to empty `{}` Default entry
    let desktop_cfg = fixture_file(
        &f.home,
        "claude_desktop_config.json",
        br#"{"coworkUserFilesPath":"C:\\Users\\demo\\Documents","preferences":{}}"#,
    );
    let meta = fixture_file(
        &f.home,
        "configLibrary/_meta.json",
        &serde_json::to_vec(&serde_json::json!({
            "appliedId": default_id,
            "entries": [{"id": default_id, "name": "Default"}]
        }))
        .unwrap(),
    );
    let default_entry = fixture_file(&f.home, &format!("configLibrary/{default_id}.json"), b"{}");

    let status = f.engine().status(&f.home, client).unwrap();
    assert_eq!(status.slot, Some(Slot::Official));
    assert!(!status.has_saved_provider);

    // Switching to Provider and back to Official succeeds and preserves the stock Default entry intact
    let p = profile();
    assert_eq!(
        select_on(&f.engine(), &f.home, client, Selection::Provider(&p, KEY)),
        Slot::Provider
    );
    assert_eq!(json_file(&desktop_cfg)["deploymentMode"], "3p");
    assert_eq!(
        select_on(&f.engine(), &f.home, client, official()),
        Slot::Official
    );
    assert!(json_file(&desktop_cfg).get("deploymentMode").is_none());
    assert_eq!(json_file(&meta)["appliedId"], default_id);
    assert_file(&default_entry, b"{}");
    assert_eq!(
        f.engine().status(&f.home, client).unwrap().slot,
        Some(Slot::Official)
    );

    // 2. Unmanaged 3P entry (e.g. configured outside CCA) must still fail closed as unrecognized
    let tmp2 = tempfile::tempdir().unwrap();
    let f2 = Fixture::at(tmp2.path());
    fixture_file(
        &f2.home,
        "claude_desktop_config.json",
        br#"{"preferences":{}}"#,
    );
    fixture_file(
        &f2.home,
        "configLibrary/_meta.json",
        &serde_json::to_vec(&serde_json::json!({
            "appliedId": default_id,
            "entries": [{"id": default_id, "name": "External3P"}]
        }))
        .unwrap(),
    );
    fixture_file(
        &f2.home,
        &format!("configLibrary/{default_id}.json"),
        br#"{"inferenceProvider":"gateway","deploymentMode":"3p","inferenceGatewayBaseUrl":"https://other.test"}"#,
    );
    assert_eq!(f2.engine().status(&f2.home, client).unwrap().slot, None);
    assert!(f2
        .engine()
        .preview(&f2.home, client, Selection::Provider(&p, KEY))
        .is_err());

    // 3. Dangling appliedId (missing file) must also fail closed
    fs::remove_file(f2.home.join(format!("configLibrary/{default_id}.json"))).unwrap();
    assert_eq!(f2.engine().status(&f2.home, client).unwrap().slot, None);

    // 4. Stale `"deploymentMode": "3p"` on `claude_desktop_config.json` with stock empty `{}` Default
    // entry (zero third-party routing keys) must be adoptable, and switching back to Official restores "1p".
    let tmp3 = tempfile::tempdir().unwrap();
    let f3 = Fixture::at(tmp3.path());
    let cfg3 = fixture_file(
        &f3.home,
        "claude_desktop_config.json",
        br#"{"preferences":{},"deploymentMode":"3p"}"#,
    );
    let meta3 = fixture_file(
        &f3.home,
        "configLibrary/_meta.json",
        &serde_json::to_vec(&serde_json::json!({
            "appliedId": default_id,
            "entries": [{"id": default_id, "name": "Default"}]
        }))
        .unwrap(),
    );
    let entry3 = fixture_file(&f3.home, &format!("configLibrary/{default_id}.json"), b"{}");
    assert_eq!(
        f3.engine().status(&f3.home, client).unwrap().slot,
        Some(Slot::Official)
    );
    assert_eq!(
        select_on(&f3.engine(), &f3.home, client, Selection::Provider(&p, KEY)),
        Slot::Provider
    );
    assert_eq!(json_file(&cfg3)["deploymentMode"], "3p");
    assert_eq!(
        select_on(&f3.engine(), &f3.home, client, official()),
        Slot::Official
    );
    assert_eq!(json_file(&cfg3)["deploymentMode"], "1p");
    assert_eq!(json_file(&meta3)["appliedId"], default_id);
    assert_file(&entry3, b"{}");
}

#[test]
fn save_provider_stores_credentials_without_touching_client_files_and_supports_deferred_switch() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let config_path = f.home.join("config.toml");
    let before_bytes = fs::read(&config_path).unwrap();

    // 1. On Official slot: save_provider stores into vault without touching config.toml or needing client closed.
    let p1 = profile();
    let status = f
        .engine()
        .save_provider(&f.home, Client::Codex, &p1, KEY)
        .unwrap();
    assert_eq!(status.slot, Some(Slot::Official));
    assert!(status.has_saved_provider);
    assert!(!status.has_staged_provider);
    assert_file(&config_path, &before_bytes);

    // Later switching to SavedProvider applies the saved credentials cleanly.
    assert_eq!(
        select_on(
            &f.engine(),
            &f.home,
            Client::Codex,
            Selection::SavedProvider
        ),
        Slot::Provider
    );
    assert!(fs::read_to_string(&config_path).unwrap().contains(KEY));

    // 2. While already on Provider slot: save_provider stages a new key without touching live config.toml,
    // preserving the rollback baseline until the user explicitly applies the new config.
    let live_bytes = fs::read(&config_path).unwrap();
    let mut p2 = profile();
    p2.model = "next-model".into();
    let staged_status = f
        .engine()
        .save_provider(&f.home, Client::Codex, &p2, ROTATED_KEY)
        .unwrap();
    assert_eq!(staged_status.slot, Some(Slot::Provider));
    assert!(staged_status.has_saved_provider);
    assert!(staged_status.has_staged_provider);
    assert_file(&config_path, &live_bytes);

    // Applying SavedProvider consumes the staged credentials and clears has_staged_provider.
    assert_eq!(
        select_on(
            &f.engine(),
            &f.home,
            Client::Codex,
            Selection::SavedProvider
        ),
        Slot::Provider
    );
    let updated_text = fs::read_to_string(&config_path).unwrap();
    assert!(updated_text.contains(ROTATED_KEY));
    assert!(updated_text.contains("next-model"));
    let settled = f.engine().status(&f.home, Client::Codex).unwrap();
    assert_eq!(settled.slot, Some(Slot::Provider));
    assert!(!settled.has_staged_provider);

    // Returning to Official still restores the original config cleanly.
    assert_eq!(
        select_on(&f.engine(), &f.home, Client::Codex, official()),
        Slot::Official
    );
    assert_file(&config_path, &before_bytes);
}

#[test]
fn claude_desktop_save_provider_syncs_dormant_3p_profile_and_exposes_masked_key_hint() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let client = Client::ClaudeDesktop;
    let cfg = fixture_file(
        &f.home,
        "claude_desktop_config.json",
        br#"{"mcpServers":{"demo":{"command":"node"}},"deploymentMode":"1p"}"#,
    );
    let meta = fixture_file(&f.home, "configLibrary/_meta.json", br#"{"entries":[]}"#);
    let gateway = f.home.join(DESKTOP_GATEWAY);

    let key1 = "sk-abcd1234567890wxyz";
    let key2 = "sk-efgh9876543210mnop";
    let p = profile();

    // First save writes dormant 3P profile while keeping deploymentMode = "1p".
    let status1 = f.engine().save_provider(&f.home, client, &p, key1).unwrap();
    assert_eq!(status1.slot, Some(Slot::Official));
    assert!(status1.has_saved_provider);
    assert!(!status1.has_staged_provider);
    assert_eq!(status1.saved_key_hint.as_deref(), Some("sk-abcd...wxyz"));
    assert_eq!(json_file(&cfg)["deploymentMode"], "1p");
    assert_eq!(json_file(&cfg)["mcpServers"]["demo"]["command"], "node");
    // Dormant save must NOT set appliedId so opening Claude Desktop stays on 1P Official.
    assert!(json_file(&meta).get("appliedId").is_none());
    assert!(json_file(&meta)["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["id"] == "7dcf4976-a81d-4e4d-9bdc-cd142f5b4f8b"));
    assert_eq!(json_file(&gateway)["inferenceGatewayApiKey"], key1);

    // Second save updates the dormant profile and masked hint cleanly.
    let status2 = f.engine().save_provider(&f.home, client, &p, key2).unwrap();
    assert_eq!(status2.saved_key_hint.as_deref(), Some("sk-efgh...mnop"));
    assert_eq!(json_file(&cfg)["deploymentMode"], "1p");
    assert!(json_file(&meta).get("appliedId").is_none());
    assert_eq!(json_file(&gateway)["inferenceGatewayApiKey"], key2);

    // Switching to SavedProvider activates 3p + appliedId without conflict, and returning to Official succeeds.
    assert_eq!(
        select_on(&f.engine(), &f.home, client, Selection::SavedProvider),
        Slot::Provider
    );
    assert_eq!(json_file(&cfg)["deploymentMode"], "3p");
    assert_eq!(
        json_file(&meta)["appliedId"],
        "7dcf4976-a81d-4e4d-9bdc-cd142f5b4f8b"
    );
    assert_eq!(
        select_on(&f.engine(), &f.home, client, official()),
        Slot::Official
    );
    assert_eq!(json_file(&cfg)["deploymentMode"], "1p");
}

#[test]
fn claude_desktop_sync_dormant_provider_migrates_legacy_v1_saved_slot_on_empty_default_3p() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let client = Client::ClaudeDesktop;
    let default_id = "f1c72f57-931e-4f2c-9633-9684ff69ce40";
    let cfg = fixture_file(
        &f.home,
        "claude_desktop_config.json",
        br#"{"coworkUserFilesPath":"C:\\Users\\demo\\Claude","preferences":{},"deploymentMode":"3p"}"#,
    );
    let meta = fixture_file(
        &f.home,
        "configLibrary/_meta.json",
        &serde_json::to_vec(&serde_json::json!({
            "appliedId": default_id,
            "entries": [{"id": default_id, "name": "Default"}]
        }))
        .unwrap(),
    );
    fixture_file(&f.home, &format!("configLibrary/{default_id}.json"), b"{}");
    let gateway = f.home.join(DESKTOP_GATEWAY);

    // Save once via engine, then simulate a legacy V1 state where current.json had format "V1"
    // and configLibrary had not been written yet.
    let key = "sk-fixture-legacy-config-0000";
    let p = profile();
    let _ = f.engine().save_provider(&f.home, client, &p, key).unwrap();
    fs::remove_file(&gateway).unwrap();
    fs::write(
        &meta,
        serde_json::to_vec(&serde_json::json!({
            "appliedId": default_id,
            "entries": [{"id": default_id, "name": "Default"}]
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        &cfg,
        br#"{"coworkUserFilesPath":"C:\\Users\\demo\\Claude","preferences":{},"deploymentMode":"3p"}"#,
    )
    .unwrap();
    let (_, outer) = f.shared.install_dir_for(&f.home).unwrap();
    let current_path = outer.join("connection-claude-desktop").join("current.json");
    let mut current_json: serde_json::Value =
        serde_json::from_slice(&fs::read(&current_path).unwrap()).unwrap();
    current_json["format"] = "V1".into();
    fs::write(&current_path, serde_json::to_vec(&current_json).unwrap()).unwrap();

    // Calling sync_desktop_dormant_provider migrates once, populates configLibrary, and sets 1p.
    assert!(f
        .engine()
        .sync_desktop_dormant_provider(&f.home, client)
        .unwrap());
    assert!(!f
        .engine()
        .sync_desktop_dormant_provider(&f.home, client)
        .unwrap());
    assert_eq!(json_file(&cfg)["deploymentMode"], "1p");
    assert_eq!(json_file(&gateway)["inferenceGatewayApiKey"], key);
    assert_eq!(json_file(&meta)["appliedId"], default_id);
    assert!(json_file(&meta)["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["id"] == "7dcf4976-a81d-4e4d-9bdc-cd142f5b4f8b"));
}

#[test]
fn native_reselection_of_the_managed_desktop_gateway_round_trips_without_trusting_the_live_key() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let e = f.engine();
    let client = Client::ClaudeDesktop;
    let cfg = fixture_file(
        &f.home,
        "claude_desktop_config.json",
        br#"{"deploymentMode":"1p"}"#,
    );
    let meta = fixture_file(&f.home, "configLibrary/_meta.json", br#"{"entries":[]}"#);
    let gateway = f.home.join(DESKTOP_GATEWAY);
    let p = profile();
    e.save_provider(&f.home, client, &p, KEY).unwrap();
    let mut current = json_file(&gateway);
    current["inferenceGatewayApiKey"] = "opaque-native-value".into();
    let raw = serde_json::to_vec(&current).unwrap();
    fs::write(&gateway, &raw).unwrap();
    assert!(e
        .preview(&f.home, client, Selection::SavedProvider)
        .is_err());
    fs::write(&cfg, br#"{"deploymentMode":"3p","theme":"dark"}"#).unwrap();
    let mut list = json_file(&meta);
    list["appliedId"] = list["entries"][0]["id"].clone();
    fs::write(&meta, serde_json::to_vec(&list).unwrap()).unwrap();
    let request = Selection::Provider(&p, KEY);
    let preview = e.preview(&f.home, client, request).unwrap();
    e.preview(&f.home, client, Selection::SavedProvider)
        .unwrap();
    current["inferenceGatewayApiKey"] = "changed-again".into();
    fs::write(&gateway, serde_json::to_vec(&current).unwrap()).unwrap();
    assert!(e
        .confirm(&f.home, client, request, &preview.confirmation, CLOSED)
        .is_err());
    current["inferenceGatewayBaseUrl"] = "https://foreign.fixture.test".into();
    fs::write(&gateway, serde_json::to_vec(&current).unwrap()).unwrap();
    assert!(e.preview(&f.home, client, request).is_err());
    fs::write(&gateway, &raw).unwrap();
    assert_eq!(select_on(&e, &f.home, client, request), Slot::Provider);
    assert_eq!(json_file(&gateway)["inferenceGatewayApiKey"], KEY);
    assert_eq!(select_on(&e, &f.home, client, official()), Slot::Official);
    assert_eq!(json_file(&cfg)["deploymentMode"], "1p");
    assert_eq!(json_file(&cfg)["theme"], "dark");
    assert!(json_file(&meta).get("appliedId").is_none());
    assert_file(&gateway, &raw);
}

#[test]
fn desktop_plugin_switches_override_the_recorded_slot_and_preserve_the_applied_identity() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let e = f.engine();
    let client = Client::ClaudeDesktop;
    let cfg = fixture_file(
        &f.home,
        "claude_desktop_config.json",
        br#"{"deploymentMode":"1p"}"#,
    );
    let meta = fixture_file(&f.home, "configLibrary/_meta.json", br#"{"entries":[]}"#);
    let p = profile();
    let id = switch_with_entry(&e, &f.home, client, &p);
    e.save_provider_profile(&f.home, client, None, Some("B"), &p, KEY)
        .unwrap();
    let active_ids = || {
        e.list_provider_profiles(&f.home, client)
            .unwrap()
            .into_iter()
            .filter(|r| r.is_active)
            .map(|r| r.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(active_ids(), vec![id.clone()]);
    let mut list = json_file(&meta);
    list.as_object_mut().unwrap().remove("appliedId");
    fs::write(&meta, serde_json::to_vec(&list).unwrap()).unwrap();
    fs::write(&cfg, br#"{"deploymentMode":"1p"}"#).unwrap();
    let status = e.status(&f.home, client).unwrap();
    assert_eq!(status.slot, Some(Slot::Official));
    assert!(status.active_model.is_none());
    assert!(active_ids().is_empty());
    assert_eq!(
        e.preview(&f.home, client, Selection::SavedProvider)
            .unwrap()
            .from,
        Slot::Official
    );
    select_on(&e, &f.home, client, Selection::SavedProvider);
    select_on(&e, &f.home, client, official());
    // Saving on Official provisions the dormant gateway the plugin selects.
    e.save_provider(&f.home, client, &p, KEY).unwrap();
    fs::write(&cfg, br#"{"deploymentMode":"3p"}"#).unwrap();
    let mut list = json_file(&meta);
    list["appliedId"] = list["entries"][0]["id"].clone();
    fs::write(&meta, serde_json::to_vec(&list).unwrap()).unwrap();
    assert_eq!(
        e.status(&f.home, client).unwrap().slot,
        Some(Slot::Provider)
    );
    assert_eq!(active_ids(), vec![id]);
    assert_eq!(
        e.preview(&f.home, client, official()).unwrap().from,
        Slot::Provider
    );
    select_on(&e, &f.home, client, official());
    assert_eq!(json_file(&cfg)["deploymentMode"], "1p");
}

// Exercise both production writers on the same disposable desktop files.
// Only the Electron restart and the desktop's opaque token are simulated.
#[test]
#[ignore = "requires Node.js to run the Claude desktop portal"]
fn desktop_plugin_and_workbench_share_routes_and_code_history() {
    use connections::claude_history::sync_claude_desktop_code_sessions;
    use serde_json::json;
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    let e = f.engine();
    let client = Client::ClaudeDesktop;
    let official_home = tmp.path().join("Claude");
    let cli = tmp.path().join(".claude");
    let default_id = "f1c72f57-931e-4f2c-9633-9684ff69ce40";
    let cfg = fixture_file(
        &f.home,
        "claude_desktop_config.json",
        br#"{"deploymentMode":"1p","preferences":{"theme":"dark"}}"#,
    );
    let meta = fixture_file(
        &f.home,
        "configLibrary/_meta.json",
        json!({"appliedId":default_id,"entries":[{"id":default_id,"name":"Default"}]})
            .to_string()
            .as_bytes(),
    );
    fixture_file(&f.home, &format!("configLibrary/{default_id}.json"), b"{}");
    let session = "local_11111111-1111-4111-8111-111111111111";
    let session_file = |home: &Path, account: &str| {
        let bucket = home
            .join("claude-code-sessions")
            .join(account)
            .join("00000000-0000-4000-8000-000000000001");
        fs::create_dir_all(&bucket).unwrap();
        fs::write(bucket.join("scheduled-tasks.json"), b"{}").unwrap();
        bucket.join(format!("{session}.json"))
    };
    let one = session_file(&official_home, "28d92e8d-e9e5-4b3c-8308-60d4b2c7543e");
    let three = session_file(&f.home, "67cbadd3-b302-439c-b48a-82a8e099993e");
    let update = |path: &Path, time: u64| {
        fs::write(path,json!({"sessionId":session,"cliSessionId":"20715f21-3072-4a2f-a568-d0b68beccfda","lastActivityAt":time}).to_string()).unwrap();
    };
    let portal = |mode: &str| {
        let js =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../adapters/claude/src/portal/main.cjs");
        let status=std::process::Command::new("node").arg("-e").arg(r#"
            const [file,rootDir,firstPartyRootDir,claudeHome,targetMode]=process.argv.slice(1);
            const portal=require(file);
            // Exercise the user's explicit choice to continue old sessions.
            const result=portal.switchClaudeModeAndRelaunch({targetMode,rootDir,firstPartyRootDir,claudeHome,skipRelaunch:true,syncCode:true});
            require('node:assert/strict').equal(portal.readCurrentClaudeMode(rootDir),targetMode);
            require('node:assert/strict').equal(result.codeSync.synced,1);
        "#).arg(js).arg(&f.home).arg(&official_home).arg(&cli).arg(mode).status().unwrap();
        assert!(status.success());
    };
    e.save_provider(&f.home, client, &profile(), KEY).unwrap();
    // A newer source must not replace an unreadable index or a different
    // session with the same filename, in either direction.
    let mut protected = Vec::new();
    for (i, original) in [
        r#"{"sessionId":"partial""#,
        r#"{"sessionId":"other","lastActivityAt":1}"#,
    ]
    .iter()
    .enumerate()
    {
        for (j, (src, dst)) in [(&one, &three), (&three, &one)].iter().enumerate() {
            let name = format!("local_99999999-1111-4111-8111-1111111111{i}{j}.json");
            let path = dst.with_file_name(&name);
            fs::write(&path, original).unwrap();
            fs::write(src.with_file_name(&name),json!({"sessionId":name.trim_end_matches(".json"),"lastActivityAt":4102444800000u64}).to_string()).unwrap();
            protected.push((path, *original));
        }
    }
    update(&one, 1000);
    portal("3p");
    assert_eq!(json_file(&three)["lastActivityAt"], 1000);
    let gateway = f.home.join(DESKTOP_GATEWAY);
    let mut data = json_file(&gateway);
    data["inferenceGatewayApiKey"] = "opaque-desktop-fixture".into();
    let bytes = serde_json::to_vec(&data).unwrap();
    fs::write(&gateway, &bytes).unwrap();
    assert_eq!(
        e.status(&f.home, client).unwrap().slot,
        Some(Slot::Provider)
    );
    update(&three, 2000);
    select_on(&e, &f.home, client, official());
    sync_claude_desktop_code_sessions(&official_home, &f.home, &cli, false, "tx-fixture-return")
        .unwrap();
    assert_eq!(json_file(&one)["lastActivityAt"], 2000);
    assert_eq!(json_file(&cfg)["deploymentMode"], "1p");
    assert_eq!(json_file(&meta)["appliedId"], default_id);
    assert_file(&gateway, &bytes);
    update(&one, 3000);
    select_on(&e, &f.home, client, Selection::SavedProvider);
    sync_claude_desktop_code_sessions(&official_home, &f.home, &cli, true, "tx-fixture-provider")
        .unwrap();
    assert_eq!(json_file(&three)["lastActivityAt"], 3000);
    update(&three, 4000);
    portal("1p");
    assert_eq!(json_file(&one)["lastActivityAt"], 4000);
    for (path, original) in protected {
        assert_file(&path, original.as_bytes());
    }
    assert_eq!(json_file(&meta)["appliedId"], default_id);
    assert_eq!(json_file(&cfg)["preferences"]["theme"], "dark");
    assert_eq!(
        e.status(&f.home, client).unwrap().slot,
        Some(Slot::Official)
    );
    assert_eq!(
        e.preview(&f.home, client, Selection::SavedProvider)
            .unwrap()
            .from,
        Slot::Official
    );
}

#[test]
fn antigravity_retains_the_active_profile_when_the_vault_is_unavailable() {
    struct Unavailable<'a> {
        vault: &'a Vault,
        readable: bool,
    }

    impl CredentialVault for Unavailable<'_> {
        fn get(&self, id: &str) -> Result<Option<SecretBytes>, ConnectionError> {
            if self.readable {
                self.vault.get(id)
            } else {
                Err(ConnectionError::Vault("locked".into()))
            }
        }
        fn put(&self, _: &str, _: &[u8]) -> Result<(), ConnectionError> {
            Err(ConnectionError::Vault("write denied".into()))
        }
        fn remove(&self, _: &str) -> Result<(), ConnectionError> {
            Err(ConnectionError::Vault("delete denied".into()))
        }
    }

    for protocol in ["openai", "genai"] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        fs::create_dir_all(&f.home).unwrap();
        let path = f.home.join("config.json");
        let original = br#"{"skills":["fixture"],"models":{"defaultModelId":"original"}}"#;
        fs::write(&path, original).unwrap();
        let client = Client::Antigravity;
        let p = ProviderProfile {
            wire_protocol: Some(protocol.into()),
            ..profile()
        };
        let provider = Selection::Provider(&p, KEY);
        let unavailable = |readable, selection| {
            let denied = Unavailable {
                vault: &f.vault,
                readable,
            };
            let e = ConnectionEngine {
                vault: &denied,
                ..f.engine()
            };
            let result = e.preview(&f.home, client, selection).and_then(|preview| {
                e.confirm(&f.home, client, selection, &preview.confirmation, CLOSED)
            });
            assert!(matches!(result, Err(ConnectionError::Vault(_))));
        };
        for readable in [false, true] {
            unavailable(readable, provider);
            assert_file(&path, original);
            assert!(f.audit.0.borrow().is_empty());
            for _ in 0..2 {
                assert_eq!(
                    f.engine().recover(&f.home, client, CLOSED).unwrap(),
                    Slot::Official
                );
            }
            assert_file(&path, original);
        }

        assert_eq!(
            select_on(&f.engine(), &f.home, client, provider),
            Slot::Provider
        );
        let mut live: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        // The Mac client populates these fields on first launch.
        live["plugins"] = serde_json::json!({"swarm":{"enabled":true}});
        live["userSettings"] = serde_json::json!({"theme":"dark"});
        let applied = serde_json::to_vec(&live).unwrap();
        fs::write(&path, &applied).unwrap();
        let before = f.vault.0.lock().unwrap().clone();
        let audits = f.audit.0.borrow().len();
        unavailable(false, official());
        assert_file(&path, &applied);
        assert!(*f.vault.0.lock().unwrap() == before);
        assert_eq!(f.audit.0.borrow().len(), audits);

        assert_eq!(
            select_on(&f.engine(), &f.home, client, official()),
            Slot::Official
        );
        let mut expected: serde_json::Value = serde_json::from_slice(original).unwrap();
        expected["plugins"] = live["plugins"].clone();
        expected["userSettings"] = live["userSettings"].clone();
        let restored = fs::read(&path).unwrap();
        assert_no_secret(&restored);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&restored).unwrap(),
            expected
        );
        check_public_state(f.shared.base_dir());
        assert_no_secret(&serde_json::to_vec(&*f.audit.0.borrow()).unwrap());
    }
}

#[test]
fn saved_route_retains_its_key_across_same_endpoint_switches_and_recovery() {
    for (client, config) in [
        (Client::Codex, "config.toml"),
        (Client::ClaudeCode, "settings.json"),
        (Client::ClaudeDesktop, DESKTOP_GATEWAY),
        (Client::Antigravity, "config.json"),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let f = Fixture::at(tmp.path());
        let mut p = profile();
        fs::create_dir_all(&f.home).unwrap();
        match client {
            Client::Codex => f.initialize(),
            Client::ClaudeDesktop => {
                fixture_file(
                    &f.home,
                    "claude_desktop_config.json",
                    br#"{"deploymentMode":"1p"}"#,
                );
            }
            Client::ClaudeCode => {
                fixture_file(&f.home, config, br#"{"theme":"dark"}"#);
            }
            Client::Antigravity => {
                p.wire_protocol = Some("openai".into());
                fixture_file(&f.home, config, br#"{"skills":["fixture"]}"#);
            }
        }
        let file = f.home.join(config);
        let before = fs::read(&file).ok();
        let save = |label, key| {
            f.engine()
                .save_provider_profile(&f.home, client, None, Some(label), &p, key)
                .unwrap()
        };
        let first = save("gateway-a", KEY);
        let second = save("gateway-b", ROTATED_KEY);
        assert_ne!(first, second);
        // Cancel a preview, then build each following operation with a fresh engine.
        let _preview = f
            .engine()
            .preview(&f.home, client, Selection::Provider(&p, KEY))
            .unwrap();
        assert_eq!(fs::read(&file).ok(), before);
        let switch = |id: &str, expected: &str, other: &str| {
            let credential = f
                .engine()
                .provider_profile_key(&f.home, client, id, &p.base_url)
                .unwrap();
            assert_eq!(credential.as_str(), expected);
            assert_eq!(
                select_on(
                    &f.engine(),
                    &f.home,
                    client,
                    Selection::Provider(&p, &credential)
                ),
                Slot::Provider
            );
            assert_eq!(
                f.engine().recover(&f.home, client, CLOSED).unwrap(),
                Slot::Provider
            );
            let bytes = fs::read_to_string(&file).unwrap();
            assert!(
                bytes.contains(expected) && !bytes.contains(other),
                "{client:?}"
            );
        };
        switch(&first, KEY, ROTATED_KEY);
        switch(&second, ROTATED_KEY, KEY);
        assert_eq!(
            select_on(&f.engine(), &f.home, client, official()),
            Slot::Official
        );
        assert_eq!(
            f.engine().recover(&f.home, client, CLOSED).unwrap(),
            Slot::Official
        );
        switch(&first, KEY, ROTATED_KEY);
        assert_eq!(
            select_on(&f.engine(), &f.home, client, official()),
            Slot::Official
        );
        let audit = serde_json::to_string(&*f.audit.0.borrow()).unwrap();
        assert!(!audit.contains(KEY) && !audit.contains(ROTATED_KEY));
    }
}

// The CLI checks must obtain the saved key from the vault, not just reuse
// whichever key was most recently active for this endpoint.
fn select_saved_key(f: &Fixture, client: Client, id: &str, expected: &str) {
    let p = profile();
    let key = f
        .engine()
        .provider_profile_key(&f.home, client, id, &p.base_url)
        .unwrap();
    assert_eq!(key.as_str(), expected);
    assert_eq!(
        select_on(&f.engine(), &f.home, client, Selection::Provider(&p, &key)),
        Slot::Provider
    );
    assert_eq!(
        f.engine().recover(&f.home, client, CLOSED).unwrap(),
        Slot::Provider
    );
}

fn run_saved_routes(f: &Fixture, client: Client, mut run: impl FnMut(u8)) {
    let save = |label, key| {
        f.engine()
            .save_provider_profile(&f.home, client, None, Some(label), &profile(), key)
            .unwrap()
    };
    let a = save("A", KEY);
    let b = save("B", ROTATED_KEY);
    assert_ne!(a, b);
    run(1);
    select_saved_key(f, client, &a, KEY);
    run(2);
    select_saved_key(f, client, &b, ROTATED_KEY);
    run(3);
    assert_eq!(
        select_on(&f.engine(), &f.home, client, official()),
        Slot::Official
    );
    run(4);
    select_saved_key(f, client, &a, KEY);
    run(5);
}

#[cfg(unix)]
#[test]
fn pending_switch_waits_for_linked_archive_without_touching_credentials_or_history() {
    let temp = tempfile::tempdir().unwrap();
    let f = Fixture::at(temp.path());
    f.initialize();
    let archive = f.home.join("archived_sessions");
    let outside = f.home.with_file_name("other-archive");
    let old = f.rollout("archived_sessions/old.jsonl", "old", "openai");
    let original = fs::read(&old).unwrap();
    let e = f.engine();
    let candidate = profile();
    let target = Selection::Provider(&candidate, KEY);
    let p = e.preview(&f.home, Client::Codex, target).unwrap();
    assert!(tx_engine::fault_injection::with(
        tx_engine::CrashPoint::AfterTerminalBeforeAudit,
        || e.confirm(&f.home, Client::Codex, target, &p.confirmation, CLOSED)
    )
    .is_err());
    fs::rename(&archive, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &archive).unwrap();
    for _ in 0..2 {
        assert!(e.recover(&f.home, Client::Codex, CLOSED).is_err());
        assert!(e.status(&f.home, Client::Codex).unwrap().recovery_pending);
        assert_file(&f.home.join("config.toml"), CONFIG);
        assert_file(&f.home.join("auth.json"), AUTH);
        f.check_thread("original", "openai", "original title");
        assert_jsonl(
            &f.home.join("sessions/original.jsonl"),
            "original",
            "openai",
        );
        assert_file(&outside.join("old.jsonl"), &original);
    }
    fs::remove_file(&archive).unwrap();
    fs::rename(&outside, &archive).unwrap();
    assert_eq!(
        e.recover(&f.home, Client::Codex, CLOSED).unwrap(),
        Slot::Provider
    );
    assert!(!e.status(&f.home, Client::Codex).unwrap().recovery_pending);
    f.check_thread("original", CODEX_PROVIDER_ID, "original title");
    assert_jsonl(&old, "old", CODEX_PROVIDER_ID);
    assert_eq!(f.select(official()), Slot::Official);
    f.check_thread("original", "openai", "original title");
    assert_file(&old, &original);
    assert_file(&f.home.join("config.toml"), CONFIG);
    assert_file(&f.home.join("auth.json"), AUTH);
}

#[test]
fn agy_review_status_accepts_only_scalar_timestamps_without_granting_restore_authority() {
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let e = f.engine();
    let client = Client::ClaudeDesktop;
    let p = profile();
    let id = switch_with_entry(&e, &f.home, client, &p);
    let gateway = f.home.join(DESKTOP_GATEWAY);
    let meta = f.home.join("configLibrary/_meta.json");
    let original = json_file(&gateway);
    let record = json_file(&meta);
    for (gateway_time, meta_time) in [(true, false), (false, true), (true, true)] {
        let mut data = original.clone();
        let mut list = record.clone();
        if gateway_time {
            data["updatedAt"] = serde_json::json!(1740000000);
        }
        if meta_time {
            list["entries"][0]["createdAt"] = serde_json::json!("2026-12-28T08:00:00Z");
        }
        let pair = [
            (&gateway, serde_json::to_vec(&data).unwrap()),
            (&meta, serde_json::to_vec(&list).unwrap()),
        ];
        for (file, bytes) in &pair {
            fs::write(file, bytes).unwrap();
        }
        let status = e.status(&f.home, client).unwrap();
        assert_eq!(status.slot, Some(Slot::Provider));
        assert_eq!(status.active_model.as_deref(), Some(p.model.as_str()));
        assert_eq!(
            e.claude_session_revision(&f.home).unwrap().0,
            Slot::Provider
        );
        assert!(e
            .list_provider_profiles(&f.home, client)
            .unwrap()
            .iter()
            .any(|row| row.id == id && row.is_active));
        assert!(e.preview(&f.home, client, official()).is_err());
        for (file, bytes) in &pair {
            assert_eq!(&fs::read(file).unwrap(), bytes);
        }
    }
    for field in ["proxy", "inferenceGatewayHeaders", "updatedAt"] {
        let mut data = original.clone();
        data[field] = serde_json::json!({"route":"changed"});
        fs::write(&gateway, serde_json::to_vec(&data).unwrap()).unwrap();
        assert!(e.status(&f.home, client).unwrap().slot.is_none());
        assert!(e.claude_session_revision(&f.home).is_err());
    }
}
