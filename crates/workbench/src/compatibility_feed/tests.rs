use super::*;
use crate::{audit_store::AuditStore, path_guard::PathGuard, SharedStateRoot};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

mod github_e2e;

fn coordinator(root: &Path) -> OperationCoordinator {
    OperationCoordinator::new(
        SharedStateRoot::with_base_dir(root.join("state")),
        PathGuard::empty(),
        AuditStore::open(root.join("audit.jsonl")),
        "test",
    )
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn key() -> Ed25519KeyPair {
    let random = ring::rand::SystemRandom::new();
    Ed25519KeyPair::from_pkcs8(Ed25519KeyPair::generate_pkcs8(&random).unwrap().as_ref()).unwrap()
}

// A coordinator gets its own signing key and cache. A build-time channel
// override must not change the meaning of an offline recovery fixture.
pub(crate) struct TestChannel(Ed25519KeyPair);

impl TestChannel {
    pub(crate) fn new(coord: &mut OperationCoordinator) -> Self {
        let key = key();
        let addr = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        coord.test_compatibility_source = Some(
            Source::new(
                &format!("http://{addr}/compatibility.json"),
                &hex(key.public_key().as_ref()),
                AddressPolicy::PublicHttpsOrLocalService,
            )
            .unwrap(),
        );
        Self(key)
    }

    pub(crate) fn directory(&self, coord: &OperationCoordinator) -> PathBuf {
        coord
            .test_compatibility_source
            .as_ref()
            .unwrap()
            .directory(coord)
            .unwrap()
    }

    pub(crate) fn seed(&self, coord: &OperationCoordinator) -> CompatibilityFeed {
        self.seed_fixture(coord, &release(1))
    }

    pub(crate) fn with_rules(
        &self,
        coord: &OperationCoordinator,
        revision: u32,
        rules: Value,
    ) -> CompatibilityFeed {
        let mut next = release(revision);
        next["rules"] = rules;
        let root = self.directory(coord);
        create_synced_directories(&root).unwrap();
        let cache = Cache {
            checked_at: Utc::now().timestamp(),
            envelope: signed(&self.0, &next),
        };
        write_atomic_json(&root.join("active.json"), &cache, "fixture-revision").unwrap();
        let feed = load(coord);
        assert_eq!(feed.revision, revision);
        feed
    }

    pub(crate) async fn expired_pending(&self, coord: &OperationCoordinator) -> CompatibilityFeed {
        let mut pack = i18n_pack::builtin_pack(
            i18n_pack::TargetApp::Antigravity,
            i18n_pack::PackLocale::ZhCn,
        )
        .unwrap();
        pack.pack_version = "999.0.1".into();
        let bytes = serde_json::to_vec(&pack).unwrap();
        let manifest=json!({
            "schemaVersion":1,"publishedAt":"2026-01-01T00:00:00Z",
            "files":[{"app":"antigravity","locale":"zh-CN","filename":"antigravity.json","packVersion":"999.0.1","sha256":sha256_hex(&bytes)}]
        }).to_string().into_bytes();
        let mut prior = release(5);
        prior["manifestSha256"] = json!(sha256_hex(&manifest));
        let ready = serve(&self.0, prior, vec![manifest, bytes]);
        assert_eq!(ready.sync(coord, true).await.unwrap().revision, 5);
        let mut next = release(6);
        next["manifestSha256"] = json!("ba".repeat(32));
        next["rules"] = json!([{"app":"antigravity","plugin":false}]);
        let failed = serve(&self.0, next, vec![b"broken".to_vec()]);
        assert!(failed.sync(coord, true).await.is_err());
        let root = self.directory(coord);
        failed
            .snapshot(&root, "test", false)
            .unwrap()
            .latch(&root, "expire", Utc::now().timestamp() + 2 * 86400)
            .unwrap();
        load(coord)
    }

    pub(crate) fn seed_expired(
        &self,
        coord: &OperationCoordinator,
        blocked: bool,
    ) -> CompatibilityFeed {
        let mut data = release(1);
        data["expiresAt"] = json!("2020-01-01T00:00:00Z");
        data["rules"] = json!([{"app":"antigravity","localization":!blocked,"plugin":false}]);
        self.seed_fixture(coord, &data)
    }

    // Exercise the Store upgrade path independently of the default fixture's
    // minimum-manager veto. The same temporary key, cache and verifier apply.
    #[cfg(not(target_os = "macos"))]
    pub(crate) fn seed_store_upgrade(&self, coord: &OperationCoordinator) -> CompatibilityFeed {
        let mut fixture = release(1);
        fixture["rules"] = json!([
            {"app":"claude","localization":true,"plugin":false}
        ]);
        self.seed_fixture(coord, &fixture)
    }

    pub(crate) fn seed_fixture(
        &self,
        coord: &OperationCoordinator,
        fixture: &Value,
    ) -> CompatibilityFeed {
        let dir = self.directory(coord);
        create_synced_directories(&dir).unwrap();
        let cache = Cache {
            checked_at: Utc::now().timestamp(),
            envelope: signed(&self.0, fixture),
        };
        write_atomic_json(&dir.join("active.json"), &cache, "fixture").unwrap();
        let feed = load(coord);
        assert_eq!(feed.revision, 1);
        feed
    }

    pub(crate) fn retry_due(&self, coord: &OperationCoordinator) {
        let attempt = self.directory(coord).join("attempt.json");
        assert!(attempt.is_file());
        write_atomic_json(
            &attempt,
            &(Utc::now().timestamp() - FIRST_SYNC_RETRY),
            "elapsed",
        )
        .unwrap();
    }

    pub(crate) fn serve_once(&self, coord: &mut OperationCoordinator, valid: bool) {
        let signing_key = if valid { &self.0 } else { &key() };
        let served = serve(signing_key, release(1), vec![]);
        // Only the endpoint changes. The trusted public key remains pinned.
        coord.test_compatibility_source.as_mut().unwrap().url = served.url;
    }
}

fn signed(key: &Ed25519KeyPair, release: &Value) -> Envelope {
    let payload = release.to_string();
    let signature = key.sign(&[DOMAIN, payload.as_bytes()].concat());
    Envelope {
        payload,
        signature: hex(signature.as_ref()),
    }
}

fn release(n: u32) -> Value {
    json!({
        "schemaVersion": 1, "revision": n, "flavorId": "test",
        "expiresAt": (Utc::now() + chrono::Duration::days(1)).to_rfc3339(),
        "rules": [
            {"app":"codex","plugin":false},
            {"app":"codex","version":"26.1212.32238","pluginRevision":2,"verified":true},
            {"app":"codex","version":"26.1212.32238","asarSha256":"ab".repeat(32),"localization":false},
            {"app":"claude","minimumManagerVersion":"1.2.3"},
            {"app":"antigravity","asarSha256":"ef".repeat(32),"verified":true}
        ],
        "catalogUrl": "https://example.org/catalog.json", "catalogSha256":"ab".repeat(32),
        "managerUrl":"https://example.org/releases"
    })
}

#[test]
fn default_uses_stable_paths_and_does_not_share_with_another_channel_or_key() {
    let tmp = tempfile::tempdir().unwrap();
    let mut coord = coordinator(tmp.path());
    let channel = crate::identity::default_channel();
    let source = Source::new(channel.url, channel.public_key, AddressPolicy::PublicHttps).unwrap();
    let other = Source::new(
        channel.url,
        &hex(key().public_key().as_ref()),
        AddressPolicy::PublicHttps,
    )
    .unwrap();
    coord.flavor_id = crate::default_flavor_id().into();
    assert_eq!(coord.flavor_id, "default");
    let path = source.directory(&coord).unwrap();
    assert!(path.ends_with(format!("compatibility-{}", channel.cache_id)));
    assert_eq!(crate::flavor_state_id(&coord.flavor_id), channel.state_id);
    assert_ne!(path, other.directory(&coord).unwrap());
    coord.flavor_id = "custom".into();
    assert_ne!(path, source.directory(&coord).unwrap());
    assert_eq!(crate::flavor_state_id("custom"), sha256_hex(b"custom"));
}

#[tokio::test]
async fn neutral_channel_keeps_its_revision_floor_and_rejects_foreign_payloads() {
    let tmp = tempfile::tempdir().unwrap();
    let mut coord = coordinator(tmp.path());
    coord.flavor_id = crate::default_flavor_id().into();
    let key = key();
    let mut input = release(3);
    input["flavorId"] = json!(coord.flavor_id);
    let source = serve(&key, input.clone(), vec![]);
    assert_eq!(source.sync(&coord, true).await.unwrap().revision, 3);
    for (id, rev) in [("other", 4), ("test", 3), (crate::default_flavor_id(), 2)] {
        input["flavorId"] = json!(id);
        input["revision"] = json!(rev);
        assert!(serve(&key, input.clone(), vec![])
            .sync(&coord, true)
            .await
            .is_err());
        assert_eq!(source.load(&coord).unwrap().revision, 3);
    }
}

#[test]
fn mixed_store_labels_and_signed_version_aliases_cannot_bypass_exact_vetoes() {
    let tmp = tempfile::tempdir().unwrap();
    let mut coord = coordinator(tmp.path());
    let channel = TestChannel::new(&mut coord);
    let feed=channel.with_rules(&coord,6,json!([
        {"app":"codex","version":"v5.0","plugin":false},
        {"app":"codex","version":"5.0.0.0","localization":false},
        {"app":"codex","minVersion":"V5.0-rc.2","maxVersion":"v5.0","minimumManagerVersion":"v1.2-rc.1"}
    ]));
    for version in ["5.0", "5.0.0", "v5.0", "V5.0.0.0", "5.0+hotfix"] {
        let rule = feed.rule_for("codex", Some(version), None).unwrap();
        assert!(!rule.localization && !rule.plugin);
        assert_eq!(rule.minimum_manager_version.as_deref(), Some("v1.2-rc.1"));
    }
    let beta = feed.rule_for("codex", Some("5.0-rc.2"), None).unwrap();
    assert!(beta.plugin && beta.localization);
    assert!(feed.rule_for("codex", Some("4.9"), None).is_none());
    assert!(feed.rule_for("codex", Some("5.0.1"), None).is_none());
}

#[test]
fn intersect_all_matching_vetoes_and_preserve_the_strictest_manager_floor() {
    let mut input = release(22);
    input["rules"] = json!([
        {"app":"codex","plugin":false,"minimumManagerVersion":"2.10"},
        {"app":"codex","platform":"windows-x64","version":"5.0","minimumManagerVersion":"2.9"},
        {"app":"codex","asarSha256":"ab".repeat(32),"localization":false,"verified":true}
    ]);
    let mut parsed: Release = serde_json::from_value(input).unwrap();
    parsed.validate("test", AddressPolicy::PublicHttps).unwrap();
    let feed = parsed.active();
    let rule = feed
        .rule_for_platform(
            "codex",
            Some("5.0"),
            "windows-x64",
            Some(&"ab".repeat(32)),
            None,
        )
        .unwrap();
    assert!(!rule.plugin && !rule.localization && rule.verified);
    assert_eq!(rule.minimum_manager_version.as_deref(), Some("2.10"));
    let other = feed
        .rule_for_platform("codex", Some("5.0"), "linux-x64", None, None)
        .unwrap();
    assert!(!other.plugin && other.localization && !other.verified);
}

#[test]
fn intersect_ranges_include_prereleases_and_exclude_earlier_builds() {
    let mut input = release(22);
    input["rules"] = json!([
        {"app":"codex","minVersion":"5.0-rc.2","maxVersion":"5.1","localization":false},
        {"app":"codex","minVersion":"5.0","plugin":false}
    ]);
    let mut parsed: Release = serde_json::from_value(input.clone()).unwrap();
    parsed.validate("test", AddressPolicy::PublicHttps).unwrap();
    let feed = parsed.active();
    let check = |version| feed.rule_for("codex", Some(version), None);
    assert!(check("4.99").is_none());
    assert!(check("5.0-beta.9").is_none());
    assert!(!check("5.0-rc.2").unwrap().localization);
    assert!(check("5.0-rc.10").unwrap().plugin);
    assert!(!check("5.1").unwrap().localization && !check("5.1").unwrap().plugin);
    assert!(check("5.2").unwrap().localization && !check("5.2").unwrap().plugin);
    for invalid in [
        json!({"app":"codex","minVersion":"5.0","version":"5.0"}),
        json!({"app":"codex","maxVersion":"4","minVersion":"5"}),
        json!({"app":"codex","maxVersion":"beta"}),
    ] {
        input["rules"] = json!([invalid]);
        assert!(serde_json::from_value::<Release>(input.clone())
            .unwrap()
            .validate("test", AddressPolicy::PublicHttps)
            .is_err());
    }
}

#[tokio::test]
async fn veto_precedes_asset_download_and_blocks_same_revision_replacement() {
    let tmp = tempfile::tempdir().unwrap();
    let coord = coordinator(tmp.path());
    let key = key();
    let mut old = release(5);
    old["rules"] = json!([]);
    let installed = serve(&key, old.clone(), vec![]);
    installed.sync(&coord, true).await.unwrap();
    let mut emergency = release(6);
    emergency["manifestSha256"] = json!("ab".repeat(32));
    let offline = serve(&key, emergency, vec![b"bad manifest".to_vec()]);
    assert!(offline.sync(&coord, true).await.is_err());
    let observed = installed.load(&coord).unwrap();
    assert_eq!(observed.revision, 5);
    assert!(!observed.rule_for("codex", None, None).unwrap().plugin);
    assert!(observed.catalog_url.is_none() && observed.warning.is_some());
    for revision in [5, 6] {
        old["revision"] = json!(revision);
        assert!(serve(&key, old.clone(), vec![])
            .sync(&coord, true)
            .await
            .is_err());
    }
}

#[tokio::test]
async fn expiry_latches_on_refresh_across_rollback_and_resets_only_on_a_new_release() {
    let tmp = tempfile::tempdir().unwrap();
    let coord = coordinator(tmp.path());
    let pair = key();
    let data = release(3);
    let source = serve(&pair, data.clone(), vec![]);
    source.sync(&coord, true).await.unwrap();
    let dir = source.directory(&coord).unwrap();
    let now = Utc::now().timestamp();
    let later = now + 366 * 86400;
    let mut state = source.snapshot(&dir, "test", false).unwrap();
    state.latch(&dir, "expired", later).unwrap();
    let mut state = source.snapshot(&dir, "test", false).unwrap();
    assert!(state.view(now).expired);
    assert!(
        !state
            .view(now)
            .rule_for("codex", None, None)
            .unwrap()
            .plugin
    );
    let old = signed(&pair, &data);
    let verified = source.verify(&old, "test").unwrap();
    assert!(state
        .accept(&dir, "retry", old, verified, now, None)
        .is_err());
    assert!(source.load(&coord).unwrap().expired);
    let next = serve(&pair, release(4), vec![]);
    assert_eq!(next.sync(&coord, true).await.unwrap().revision, 4);
    assert!(!source.load(&coord).unwrap().expired);
    let mut state = source.snapshot(&dir, "test", false).unwrap();
    let fresh = signed(&pair, &release(5));
    let verified = source.verify(&fresh, "test").unwrap();
    let date = Utc::now().to_rfc2822();
    state
        .accept(&dir, "new", fresh, verified, later, Some(&date))
        .unwrap();
    assert!(!state.view(later).expired);
    assert!(!state.view(now).expired);
    assert!(state.view(later + 2 * 86400).expired);
}

#[test]
fn clock_evidence_cannot_renew_slow_time_or_poison_a_fresh_revision() {
    let temp = tempfile::tempdir().unwrap();
    let mut coord = coordinator(temp.path());
    let channel = TestChannel::new(&mut coord);
    let dir = channel.directory(&coord);
    create_synced_directories(&dir).unwrap();
    let source = coord.test_compatibility_source.as_ref().unwrap();
    let mut state = source.snapshot(&dir, "test", false).unwrap();
    let now = Utc::now().timestamp();
    let date = |instant| {
        DateTime::<Utc>::from_timestamp(instant, 0)
            .unwrap()
            .to_rfc2822()
    };
    let envelope = signed(&channel.0, &release(1));
    let verified = source.verify(&envelope, "test").unwrap();
    let slow = now - 12 * 3600;
    state
        .accept(
            &dir,
            "slow",
            envelope.clone(),
            verified.clone(),
            slow,
            Some(&date(now)),
        )
        .unwrap();
    assert!(!state.view(slow + 23 * 3600).expired);
    assert!(state.view(slow + 25 * 3600).expired);
    let before = fs::read(dir.join("veto_floor.json")).unwrap();
    let future = date(now + 366 * 86400);
    let _ = state.accept(&dir, "future", envelope, verified, slow + 60, Some(&future));
    assert!(!state.view(slow + 60).expired);
    assert_eq!(fs::read(dir.join("veto_floor.json")).unwrap(), before);
}

#[test]
fn stale_http_date_cannot_revive_an_old_feed_or_move_a_known_clock_backwards() {
    let temp = tempfile::tempdir().unwrap();
    let mut coord = coordinator(temp.path());
    let channel = TestChannel::new(&mut coord);
    let dir = channel.directory(&coord);
    create_synced_directories(&dir).unwrap();
    let source = coord.test_compatibility_source.as_ref().unwrap();
    let mut state = source.snapshot(&dir, "test", false).unwrap();
    let now = Utc::now().timestamp();
    let mut stale = release(2);
    stale["expiresAt"] = json!("2021-01-01T00:00:00Z");
    let prior = "Wed, 01 Jan 2020 00:00:00 +0000";
    let envelope = signed(&channel.0, &stale);
    let verified = source.verify(&envelope, "test").unwrap();
    assert!(state
        .accept(
            &dir,
            "past",
            envelope.clone(),
            verified.clone(),
            now,
            Some(prior)
        )
        .is_err());
    let data = release(1);
    channel.seed_fixture(&coord, &data);
    let mut state = source.snapshot(&dir, "test", false).unwrap();
    assert!(state
        .accept(&dir, "older", envelope, verified, now, Some(prior))
        .is_err());
    let old = signed(&channel.0, &data);
    let old_release = source.verify(&old, "test").unwrap();
    let _ = state.accept(&dir, "forge", old, old_release, now, Some(prior));
    assert!(state.view(now + 2 * 86400).expired);
    let next = signed(&channel.0, &release(3));
    let fresh = source.verify(&next, "test").unwrap();
    let corrected = Utc::now().to_rfc2822();
    state
        .accept(&dir, "new", next, fresh, now + 3 * 86400, Some(&corrected))
        .unwrap();
    assert!(!state.view(now + 3 * 86400).expired);
    assert!(!state.view(now + 10).expired);
    assert!(state.view(now + 2 * 86400).expired);
}

#[test]
fn pending_assets_keep_both_revisions_vetoes_until_the_new_assets_are_activated() {
    let temp = tempfile::tempdir().unwrap();
    let mut coord = coordinator(temp.path());
    let channel = TestChannel::new(&mut coord);
    channel.with_rules(
        &coord,
        5,
        json!([
            {"app":"codex","version":"2.0","localization":false,"pluginRevision":10},
            {"app":"claude","minimumManagerVersion":"77.0"}
        ]),
    );
    let source = coord.test_compatibility_source.as_ref().unwrap();
    let dir = channel.directory(&coord);
    let mut state = source.snapshot(&dir, "test", false).unwrap();
    let mut fresh = release(6);
    fresh["rules"] = json!([{"app":"codex","plugin":false}]);
    let next = signed(&channel.0, &fresh);
    let verified = source.verify(&next, "test").unwrap();
    let now = Utc::now().timestamp();
    state
        .accept(&dir, "before-assets", next.clone(), verified, now, None)
        .unwrap();
    for at in [now, now + 2 * 86400] {
        let pending = state.view(at);
        assert!(pending.pending_assets);
        assert_eq!(pending.revision, 5);
        let rule = pending.rule_for("codex", Some("2.0"), None).unwrap();
        assert!(!rule.localization && !rule.plugin);
        assert!(rule.plugin_revision.is_none());
        assert!(
            pending
                .rule_for("codex", Some("1.9"), None)
                .unwrap()
                .localization
        );
        assert_eq!(
            pending
                .rule_for("claude", None, None)
                .unwrap()
                .minimum_manager_version
                .as_deref(),
            Some("77.0")
        );
    }
    write_atomic_json(
        &dir.join("active.json"),
        &Cache {
            checked_at: now,
            envelope: next,
        },
        "activate",
    )
    .unwrap();
    let current = source.load(&coord).unwrap();
    assert!(
        !current.pending_assets
            && current
                .rule_for("codex", Some("2.0"), None)
                .unwrap()
                .localization
    );
}

#[tokio::test]
async fn expired_keeps_vetoes_and_signed_packs_without_writing_on_read() {
    let tmp = tempfile::tempdir().unwrap();
    let mut coord = coordinator(tmp.path());
    let channel = TestChannel::new(&mut coord);
    let root = channel.directory(&coord);
    let mut stale = release(11);
    let pack = json!({
        "schemaVersion":1,"app":"codex","locale":"zh-CN","packVersion":"9.9.1",
        "description":"fixture","entries":[{"key":"a","scope":"ui","source":"Hi","target":"你好"}]
    })
    .to_string();
    let manifest = json!({
        "schemaVersion":1,"publishedAt":"2026-01-01T00:00:00Z",
        "files":[{"app":"codex","locale":"zh-CN","filename":"codex.json","packVersion":"9.9.1","sha256":sha256_hex(pack.as_bytes())}]
    }).to_string();
    let hash = sha256_hex(manifest.as_bytes());
    let packs = root.join(format!("packs-{hash}"));
    fs::create_dir_all(&packs).unwrap();
    fs::write(packs.join("manifest.json"), manifest).unwrap();
    fs::write(packs.join("codex.json"), pack).unwrap();
    stale["manifestUrl"] = json!("https://example.org/manifest.json");
    stale["manifestSha256"] = json!(hash);
    stale["expiresAt"] = json!("2024-01-01T00:00:00Z");
    let cached = Cache {
        checked_at: 0,
        envelope: signed(&channel.0, &stale),
    };
    write_atomic_json(&root.join("active.json"), &cached, "stale").unwrap();
    let before = fs::read_dir(&root).unwrap().count();
    let observed = load(&coord);
    assert!(observed.rules.is_empty() && observed.catalog_url.is_none());
    assert!(
        !observed
            .rule_for("codex", Some("26.1212.32238"), None)
            .unwrap()
            .plugin
    );
    assert!(
        !observed
            .rule_for("codex", Some("26.1212.32238"), None)
            .unwrap()
            .verified
    );
    assert_eq!(active_pack_dir(&coord).as_deref(), Some(packs.as_path()));
    assert_eq!(fs::read_dir(&root).unwrap().count(), before);
    fs::write(packs.join("codex.json"), b"tampered").unwrap();
    assert!(active_pack_dir(&coord).is_none());
}

#[test]
fn verifies_the_node_publishers_envelope() {
    // Public test vector produced by scripts/sign-compatibility.mjs with a disposable key.
    let source = Source::new(
        "https://example.org/test.json",
        "abaa66d18ac42abee6fa0a9241e4a3e6efd9c1a7dd232dc95fddcab5a42413d8",
        AddressPolicy::PublicHttps,
    )
    .unwrap();
    let data = r#"{"payload":"{\"schemaVersion\":1,\"flavorId\":\"test\",\"revision\":99,\"expiresAt\":\"2036-01-01T00:00:00Z\",\"rules\":[]}","signature":"e160f1a0b24cf25aa6b2482048858287314d616373c2c952fdf55d8dcfa5e51ceaa42300cc01263727fda09260c7fce45e3a7191613d422d49402f216289610c"}"#;
    let envelope = serde_json::from_str(data).unwrap();
    assert_eq!(source.verify(&envelope, "test").unwrap().revision, 99);
}

#[test]
fn macos_review_requires_exact_architecture_and_both_claude_archives() {
    let mut input = release(23);
    let primary = "ab".repeat(32);
    let secondary = "cd".repeat(32);
    input["rules"] = json!([
        {"app":"claude","version":"1.0","verified":true},
        {"app":"claude","platform":"macos-arm64","asarSha256":primary,"secondaryAsarSha256":secondary,"verified":true},
        {"app":"claude","platform":"macos-x64","asarSha256":primary,"localization":false},
        {"app":"claude","platform":"windows-x64","asarSha256":primary,"pluginRevision":4}
    ]);
    let mut parsed: Release = serde_json::from_value(input).unwrap();
    parsed.validate("test", AddressPolicy::PublicHttps).unwrap();
    let feed = parsed.active();
    let choose = |platform: &str, aux: Option<&str>| {
        feed.rule_for_platform("claude", Some("1.0"), platform, Some(&primary), aux)
            .unwrap()
    };
    assert!(
        choose("macos-arm64", Some(&secondary.to_uppercase())).reviewed_for("macos-arm64", true)
    );
    for aux in [None, Some(primary.as_str())] {
        let legacy = choose("macos-arm64", aux);
        assert!(legacy.platform.is_none());
        assert!(!legacy.reviewed_for("macos-arm64", true));
    }
    assert!(!choose("macos-x64", Some(&secondary)).localization);
    assert_eq!(choose("windows-x64", None).plugin_revision, Some(4));
    assert!(choose("linux-x64", None).reviewed_for("linux-x64", true));
}

#[test]
fn requires_valid_signed_declarations_and_exact_app_version_and_digest() {
    let key = key();
    let pk = hex(key.public_key().as_ref());
    let source = Source::new(
        "https://example.org/compat.json",
        &pk,
        AddressPolicy::PublicHttps,
    )
    .unwrap();
    let raw = release(7);
    let mut envelope = signed(&key, &raw);
    let feed = source.verify(&envelope, "test").unwrap().active();
    let version = Some("26.1212.32238");
    assert!(!feed.rule_for("codex", None, None).unwrap().plugin);
    assert!(feed.rule_for("codex", version, None).unwrap().verified);
    let exact = feed
        .rule_for("codex", version, Some(&"AB".repeat(32)))
        .unwrap();
    assert!(!exact.localization);
    assert!(!exact.verified);
    assert!(feed.rule_for("antigravity", None, None).is_none());
    assert!(
        feed.rule_for("antigravity", None, Some(&"ef".repeat(32)))
            .unwrap()
            .verified
    );
    assert!(source.verify(&envelope, "other").is_err());
    envelope.payload.push(' ');
    assert!(source.verify(&envelope, "test").is_err());
    for url in [
        "http://example.org",
        "https://127.0.0.1",
        "https://evil.localhost",
        "https:example.org",
        "https://u:p@example.org",
        "https://example.org/?secret=1",
    ] {
        assert!(Source::new(url, &pk, AddressPolicy::PublicHttps).is_err());
    }
    for update in [
        json!({"schemaVersion": 2}),
        json!({"revision": 0}),
        json!({"catalogSha256":null}),
        json!({"catalogUrl":"http://example.org/catalog"}),
        json!({"manifestSha256":"12"}),
        json!({"managerUrl":"javascript:alert(1)"}),
        json!({"script":"not a rule"}),
        json!({"rules":[{"app":"unknown"}]}),
        json!({"rules":[{"app":"codex","pluginRevision":0}]}),
        json!({"rules":[{"app":"claude","verified":true}]}),
        json!({"rules":[{"app":"claude","minimumManagerVersion":"1.2.3.4.5"}]}),
        json!({"rules":[{"app":"claude","minimumManagerVersion":"1.x"}]}),
        json!({"rules":[{"app":"codex","version":"vv5.0-rc.2"}]}),
        json!({"rules":[{"app":"codex","minVersion":"vV5.0-rc.2"}]}),
        json!({"rules":[{"app":"codex","maxVersion":"V-5.0"}]}),
        json!({"rules":[{"app":"codex","minimumManagerVersion":"V5.0."}]}),
        json!({"rules":[{"app":"codex"},{"app":"codex"}]}),
        json!({"rules":[{"app":"codex","exec":"x"}]}),
        json!({"rules":[{"app":"codex","platform":"darwin"}]}),
        json!({"rules":[{"app":"codex","platform":"macos-arm64","version":"1","verified":true}]}),
        json!({"rules":[{"app":"claude","secondaryAsarSha256":"ab".repeat(32)}]}),
        json!({"rules":[{"app":"codex","asarSha256":"ab".repeat(32),"secondaryAsarSha256":"cd".repeat(32)}]}),
    ] {
        let mut altered = raw.clone();
        altered
            .as_object_mut()
            .unwrap()
            .extend(update.as_object().unwrap().clone());
        assert!(
            source.verify(&signed(&key, &altered), "test").is_err(),
            "{update}"
        );
    }
}

// No test changes a global endpoint or bypasses signature verification.
fn serve(key: &Ed25519KeyPair, data: Value, bodies: Vec<Vec<u8>>) -> Source {
    serve_attempts(key, data, vec![bodies])
}

fn serve_attempts(key: &Ed25519KeyPair, mut data: Value, attempts: Vec<Vec<Vec<u8>>>) -> Source {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    if attempts.iter().any(|bodies| !bodies.is_empty()) {
        data["manifestUrl"] = json!(format!("{base}/manifest.json"));
    }
    let envelope = serde_json::to_vec(&signed(key, &data)).unwrap();
    std::thread::spawn(move || {
        for body in attempts
            .into_iter()
            .flat_map(|bodies| std::iter::once(envelope.clone()).chain(bodies))
        {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&stream);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(&body).unwrap();
        }
    });
    Source::new(
        &format!("{base}/compatibility.json"),
        &hex(key.public_key().as_ref()),
        AddressPolicy::PublicHttpsOrLocalService,
    )
    .unwrap()
}

#[tokio::test]
async fn checks_cache_offline_throttles_and_rejects_replays_and_equivocation() {
    let tmp = tempfile::tempdir().unwrap();
    let mut coord = coordinator(tmp.path());
    let key = key();
    let initial = release(7);
    let source = serve(&key, initial.clone(), vec![]);
    let dir = source.directory(&coord).unwrap();
    let lock = coord
        .shared_state
        .try_acquire_lock(&dir, "test", "other", "compatibility-sync")
        .unwrap();
    assert!(source.sync(&coord, true).await.is_err());
    drop(lock);
    assert_eq!(source.sync(&coord, false).await.unwrap().revision, 7);
    // Server is gone. These calls must not reconnect.
    assert_eq!(source.load(&coord).unwrap().revision, 7);
    assert_eq!(source.sync(&coord, false).await.unwrap().revision, 7);
    coord.flavor_id = "other".into();
    assert_eq!(source.load(&coord).unwrap().revision, 0);
    coord.flavor_id = "test".into();
    let mut revoked = initial.clone();
    revoked["rules"] = json!([]);
    let mut stale = release(8);
    stale["expiresAt"] = json!("2020-01-01T00:00:00Z");
    for invalid in [release(6), revoked, stale.clone()] {
        assert!(serve(&key, invalid, vec![])
            .sync(&coord, true)
            .await
            .is_err());
        assert_eq!(source.load(&coord).unwrap().revision, 7);
    }
    let file = source.directory(&coord).unwrap().join("active.json");
    let cache = Cache {
        checked_at: 0,
        envelope: signed(&key, &stale),
    };
    write_atomic_json(&file, &cache, "expired").unwrap();
    let result = source.load(&coord).unwrap();
    assert!(result.warning.is_some() && result.rules.is_empty() && result.catalog_url.is_none());
    assert!(serve(&key, initial, vec![])
        .sync(&coord, true)
        .await
        .is_err());
    let mut bad = cache;
    bad.envelope.signature = "00".repeat(64);
    write_atomic_json(&file, &bad, "bad").unwrap();
    assert!(source.load(&coord).is_err());
    assert_eq!(
        serve(&key, release(9), vec![])
            .sync(&coord, true)
            .await
            .unwrap()
            .revision,
        9
    );
}

#[tokio::test]
async fn signed_pack_and_rules_publish_together_and_survive_failed_refresh() {
    let tmp = tempfile::tempdir().unwrap();
    let coord = coordinator(tmp.path());
    let key = key();
    let pack = json!({
        "schemaVersion":1, "app":"codex", "locale":"zh-CN", "packVersion":"9.9.1",
        "description":"test", "entries":[{"key":"welcome","scope":"ui","source":"Hello","target":"你好"}]
    }).to_string().into_bytes();
    let manifest = json!({
        "schemaVersion":1, "publishedAt":"2026-01-01T00:00:00Z",
        "files":[{"app":"codex","locale":"zh-CN","filename":"codex.json","packVersion":"9.9.1","sha256":sha256_hex(&pack)}]
    }).to_string().into_bytes();
    let mut data = release(3);
    let hash = sha256_hex(&manifest);
    data["manifestSha256"] = json!(hash);
    let source = serve(&key, data.clone(), vec![manifest.clone(), pack.clone()]);
    assert_eq!(source.sync(&coord, false).await.unwrap().revision, 3);
    let dir = source
        .directory(&coord)
        .unwrap()
        .join(format!("packs-{hash}"));
    assert!(manifest_matches(&dir, &hash));
    assert!(packs_intact(&dir, &hash));
    assert!(!coord.managed_override_packs_dir().exists());
    let installed = i18n_pack::load_verified_pack_from_dir(
        &dir,
        i18n_pack::TargetApp::Codex,
        i18n_pack::PackLocale::ZhCn,
    )
    .unwrap()
    .unwrap();
    assert_eq!(installed.pack_version, "9.9.1");

    data["revision"] = json!(4);
    // Both attempts use the original signed manifest URL. A new server
    // port would be same-revision equivocation, not an asset retry.
    let bad = serve_attempts(
        &key,
        data.clone(),
        vec![
            vec![manifest.clone(), b"tampered".to_vec()],
            vec![manifest.clone(), pack.clone()],
        ],
    );
    assert!(bad.sync(&coord, true).await.is_err());
    assert_eq!(source.load(&coord).unwrap().revision, 3);
    assert_eq!(fs::read(dir.join("codex.json")).unwrap(), pack);
    fs::write(dir.join("codex.json"), b"corrupted").unwrap();
    assert!(!packs_intact(&dir, &hash));
    let cache_dir = source.directory(&coord).unwrap();
    fs::remove_file(cache_dir.join("attempt.json")).unwrap();
    let (mut previous, _) = source.cached(&cache_dir, "test").unwrap().unwrap();
    previous.checked_at = 0;
    write_atomic_json(&cache_dir.join("active.json"), &previous, "retry").unwrap();
    let repair = bad;
    assert_eq!(repair.sync(&coord, false).await.unwrap().revision, 4);
    assert!(packs_intact(&dir, &hash));
    let index = fs::read(dir.join("manifest.json")).unwrap();
    fs::write(dir.join("manifest.json"), b"{}").unwrap();
    assert!(!manifest_matches(&dir, &hash));
    fs::write(dir.join("manifest.json"), index).unwrap();
    fs::write(dir.join("notes.txt"), b"mine").unwrap();
    let current = "ab".repeat(32);
    prune_packs(&cache_dir, Some(&current), Some(&hash));
    assert!(packs_intact(&dir, &hash));
    prune_packs(&cache_dir, None, Some(&current));
    assert!(!dir.join("manifest.json").exists());
    assert!(!dir.join("codex.json").exists());
    assert_eq!(fs::read(dir.join("notes.txt")).unwrap(), b"mine");
}
