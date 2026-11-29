use super::*;
use connections::PortalProbeContext;

const BALANCE: &str = "https://gateway.fixture.test/balance";
const MODELS: &str = "https://gateway.fixture.test/v1/models";
const FOREIGN: &str = "https://gateway.fixture.test.other/balance";
const PORT: &str = "https://gateway.fixture.test:444/balance";

struct NoVaultReads;
impl CredentialVault for NoVaultReads {
    fn get(&self, _: &str) -> Result<Option<SecretBytes>, ConnectionError> {
        panic!("unexpected vault read")
    }
    fn put(&self, _: &str, _: &[u8]) -> Result<(), ConnectionError> {
        panic!("unexpected vault write")
    }
    fn remove(&self, _: &str) -> Result<(), ConnectionError> {
        panic!("unexpected vault removal")
    }
}

#[test]
fn codex_probes_bind_live_slot_authority_key_and_revision_without_leaking_them() {
    use PortalProbeContext::*;
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    f.initialize();
    let engine = f.engine();
    let no_vault = ConnectionEngine {
        vault: &NoVaultReads,
        ..f.engine()
    };
    let never_read = |urls: &[&str]| {
        no_vault
            .portal_probe_context(&f.home, Client::Codex, urls)
            .unwrap()
    };
    let context = || {
        engine
            .portal_probe_context(&f.home, Client::Codex, &[BALANCE, MODELS, FOREIGN, PORT])
            .unwrap()
    };
    assert!(matches!(never_read(&[BALANCE]), Official));
    let config = f.home.join("config.toml");
    fs::write(&config, "model_provider = 'external'\n[model_providers.external]\nbase_url = 'https://gateway.fixture.test/v1'\nexperimental_bearer_token = 'unmanaged-fixture'\n").unwrap();
    assert!(matches!(never_read(&[BALANCE]), Unavailable));
    fs::write(&config, CONFIG).unwrap();
    assert!(!f.shared.base_dir().exists());
    f.select(Selection::Provider(&profile(), KEY));
    assert!(matches!(never_read(&[]), Unavailable));
    assert!(matches!(
        never_read(&[FOREIGN, PORT, "http://gateway.fixture.test/v1"]),
        Unavailable
    ));
    assert!(matches!(
        no_vault
            .portal_probe_context(&f.home, Client::ClaudeCode, &[BALANCE])
            .unwrap(),
        Unavailable
    ));
    let Ready(first) = context() else {
        panic!("expected a managed provider")
    };
    assert!(first.key() == KEY);
    assert!(first.permits_endpoint(BALANCE) && first.permits_endpoint(MODELS));
    assert!(!first.permits_endpoint(FOREIGN) && !first.permits_endpoint(PORT));
    assert!(!first.permits_endpoint("https://gateway.fixture.test/other"));
    let debug = format!("{first:?}");
    assert!(
        !debug.contains(KEY)
            && !debug.contains(first.identity())
            && !debug.contains("fixture.test")
    );

    let applied = fs::read_to_string(&config).unwrap();
    // A settled provider probe has no dependency on a readable subscription auth file.
    let auth = f.home.join("auth.json");
    let previous_auth = f.home.join("fixture-auth-backup");
    fs::rename(&auth, &previous_auth).unwrap();
    fs::create_dir(&auth).unwrap();
    assert!(matches!(context(), Ready(_)));
    fs::remove_dir(&auth).unwrap();
    fs::rename(previous_auth, auth).unwrap();
    // Missing is a positive observation on an otherwise intact CCA route.
    fs::write(&config, applied.replace(KEY, "")).unwrap();
    assert!(matches!(context(), MissingKey));
    fs::write(&config, applied.replace(KEY, "unknown-replacement")).unwrap();
    assert!(matches!(context(), Unavailable));
    fs::write(
        &config,
        applied.replace("gateway.fixture.test", "different.example"),
    )
    .unwrap();
    assert!(matches!(never_read(&[BALANCE]), Unavailable));
    fs::write(&config, applied.replace("/v1", "/other-tenant/v1")).unwrap();
    assert!(matches!(context(), Unavailable));
    fs::write(
        &config,
        format!("profile=\"other\"\n{applied}\n[profiles.other]\nmodel_provider=\"openai\""),
    )
    .unwrap();
    assert!(engine
        .portal_probe_context(&f.home, Client::Codex, &[BALANCE])
        .is_err());
    fs::write(&config, &applied).unwrap();
    let held = f
        .shared
        .try_acquire_lock(&f.home, "other", "p1", "switch")
        .unwrap();
    assert!(no_vault
        .portal_probe_context(&f.home, Client::Codex, &[BALANCE])
        .is_err());
    drop(held);
    let audit_count = f.audit.0.borrow().len();
    let pending = f
        .shared
        .install_dir_for(&f.home)
        .unwrap()
        .1
        .join("connection-codex/pending.json");
    fs::write(&pending, b"{}").unwrap();
    assert!(matches!(never_read(&[BALANCE]), Unavailable));
    fs::remove_file(pending).unwrap();
    assert_eq!(f.audit.0.borrow().len(), audit_count);
    assert_file(&f.home.join("auth.json"), AUTH);
    f.select(official());
    assert!(matches!(never_read(&[BALANCE]), Official));
    f.select(Selection::SavedProvider);
    let Ready(reopened) = context() else {
        panic!("expected reopened provider")
    };
    assert_ne!(first.identity(), reopened.identity());
    let backup = std::mem::take(&mut *f.vault.0.lock().unwrap());
    assert!(engine
        .portal_probe_context(&f.home, Client::Codex, &[BALANCE])
        .is_err());
    *f.vault.0.lock().unwrap() = backup;
    f.select(Selection::Provider(&profile(), "fixture-replacement"));
    let Ready(rotated) = context() else {
        panic!("expected rotated provider")
    };
    assert_ne!(reopened.identity(), rotated.identity());
    assert!(rotated.key() == "fixture-replacement");
}

#[test]
fn claude_probes_require_a_selected_static_gateway_and_never_forward_an_opaque_token() {
    use PortalProbeContext::*;
    let tmp = tempfile::tempdir().unwrap();
    let f = Fixture::at(tmp.path());
    fs::create_dir(&f.home).unwrap();
    let engine = f.engine();
    let client = Client::ClaudeDesktop;
    let select = |selection| {
        let preview = engine.preview(&f.home, client, selection).unwrap();
        engine
            .confirm(&f.home, client, selection, &preview.confirmation, CLOSED)
            .unwrap()
    };
    let context = || {
        engine
            .portal_probe_context(&f.home, client, &[BALANCE, PORT])
            .unwrap()
    };
    assert!(matches!(context(), Official));
    let provider = profile();
    select(Selection::Provider(&provider, KEY));
    let Ready(credential) = context() else {
        panic!("expected owned desktop route")
    };
    assert!(credential.key() == KEY && !credential.permits_endpoint(PORT));
    let gateway = f.home.join(connections::profiles::paths(client)[0]);
    let meta = f.home.join("configLibrary/_meta.json");
    let settings = f.home.join("claude_desktop_config.json");
    let applied: serde_json::Value = serde_json::from_slice(&fs::read(&gateway).unwrap()).unwrap();
    let write = |path: &Path, value| fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
    for (field, value) in [
        ("inferenceGatewayApiKey", "native-opaque-value"),
        ("inferenceGatewayAuthScheme", "other-scheme"),
        ("inferenceGatewayBaseUrl", "https://unrelated.example"),
    ] {
        let mut changed = applied.clone();
        changed[field] = value.into();
        write(&gateway, changed);
        assert!(matches!(context(), Unavailable));
    }
    let mut empty = applied.clone();
    empty
        .as_object_mut()
        .unwrap()
        .remove("inferenceGatewayApiKey");
    write(&gateway, empty);
    assert!(matches!(context(), MissingKey));
    write(&gateway, applied);
    let active = fs::read(&meta).unwrap();
    fs::write(&meta, br#"{"appliedId":"other","entries":[]}"#).unwrap();
    assert!(matches!(context(), Unavailable));
    fs::write(&meta, active).unwrap();
    let old_settings = fs::read(&settings).unwrap();
    fs::write(&settings, br#"{"deploymentMode":"1p"}"#).unwrap();
    assert!(matches!(context(), Unavailable));
    fs::write(settings, old_settings).unwrap();
    select(official());
    assert!(matches!(context(), Official));
}
