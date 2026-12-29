use super::*;
use crate::compatibility_feed::tests::TestChannel;
use crate::{
    audit_store::AuditStore, path_guard::PathGuard, SharedStateRoot, SignatureVerifierRegistry,
};
use electron_state::{CodeSignatureStatus, SignatureVerifier};
use std::{fs, sync::Arc};

#[path = "../../tests/support/antigravity_fixture.rs"]
mod fixture;

struct Processes(bool);
impl ProcessProbe for Processes {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(if self.0 {
            vec!["Antigravity.exe".into()]
        } else {
            vec![]
        })
    }
}

struct Signed;
impl SignatureVerifier for Signed {
    fn verify_installation(&self, _: &Path, _: Option<&Path>) -> CodeSignatureStatus {
        CodeSignatureStatus::VerifiedOfficial {
            publisher: "CN=Google LLC".into(),
        }
    }
}

struct Host<'a>(&'a OperationCoordinator);
impl PluginHost for Host<'_> {
    fn recovery_plugin(
        &self,
        app: TargetApp,
        _addon: Option<&'static [u8]>,
    ) -> Result<Option<RecoveryPlugin>, WorkbenchError> {
        if !self.enabled(app) {
            return Ok(None);
        }
        Ok(Some(RecoveryPlugin::Antigravity(Box::new(
            crate::AntigravityPortalConfig {
                brand_name: "Demo Portal".into(),
                model_endpoint: None,
                validation_protocol: None,
                allow_custom_endpoints: false,
                route_state_path: self
                    .0
                    .antigravity_portal_route_state_path()
                    .display()
                    .to_string(),
                balance_endpoint_url: None,
                balance_helper: None,
                website_url: None,
                allow_route_switch: true,
                badge_icon_data_url: None,
                theme_accent: None,
                actions: vec![],
            },
        ))))
    }
    fn prepare_recovery(&self, app: TargetApp, path: &Path) -> Result<(), WorkbenchError> {
        assert!(self.enabled(app));
        adapter_antigravity::portal_patch::probe_plugin(path)?;
        Ok(())
    }
    fn finish_recovery(&self, app: TargetApp) {
        assert!(self.enabled(app));
    }
    fn enabled(&self, app: TargetApp) -> bool {
        app == TargetApp::Antigravity
            && !self
                .0
                .flavor_id
                .eq_ignore_ascii_case(crate::default_flavor_id())
    }
    fn install(&self, app: TargetApp, path: &Path) -> Result<(), WorkbenchError> {
        assert_eq!(app, TargetApp::Antigravity);
        let Some(RecoveryPlugin::Antigravity(config)) = self.recovery_plugin(app, None)? else {
            return Err(WorkbenchError::precondition(
                "当前构建没有启用 Antigravity 配置插件。",
            ));
        };
        self.0
            .apply_antigravity_portal_config(path, *config, &Processes(false))
            .map(|_| ())
    }
}

struct Fixture {
    _temp: tempfile::TempDir,
    coord: OperationCoordinator,
    target: InstallTargetFiles,
    state: RunState,
    feed: CompatibilityFeed,
}

impl Fixture {
    fn new() -> Self {
        let mut fixture = Self::fresh();
        let channel = TestChannel::new(&mut fixture.coord);
        fixture.feed = channel.seed(&fixture.coord);
        fixture
    }

    fn fresh() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let root = base.join("Antigravity");
        fs::create_dir_all(root.join("resources")).unwrap();
        let path = root.join("resources/app.asar");
        fs::write(&path, fixture::antigravity_asar("2.38.0")).unwrap();
        fs::write(root.join("Antigravity.exe"), b"read-only").unwrap();
        let guard = PathGuard::empty();
        guard.allow_root(&root).unwrap();
        let target = InstallTargetFiles {
            app: "antigravity".into(),
            install_root: root,
            primary_asar: path,
            secondary_asar: None,
            exe_path: None,
            explicit_app_version: None,
        };
        guard
            .register_writable_installation(target.clone())
            .unwrap();
        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(base.join("state")),
            guard,
            AuditStore::open(base.join("audit.jsonl")),
            "test",
        )
        .with_signature_verifiers(
            SignatureVerifierRegistry::conservative()
                .with_verifier_override("antigravity", Arc::new(Signed)),
        );
        Self {
            _temp: dir,
            coord,
            target,
            state: RunState::default(),
            feed: CompatibilityFeed::default(),
        }
    }

    fn upgrade(&self, version: &str) {
        fs::write(
            &self.target.primary_asar,
            fixture::antigravity_asar(version),
        )
        .unwrap();
    }

    async fn refresh(&mut self) {
        self.feed = crate::compatibility::refresh(&self.coord, false, None, None)
            .await
            .unwrap()
            .feed;
    }

    fn inspect(&mut self, version: &str, active: bool) -> (bool, ClientCompatibility) {
        self.inspect_with(version, active, Host)
    }

    fn inspect_with<'a, H: PluginHost>(
        &'a mut self,
        version: &str,
        active: bool,
        host: impl FnOnce(&'a OperationCoordinator) -> H,
    ) -> (bool, ClientCompatibility) {
        let path = &self.target.primary_asar;
        let (marked, translated) =
            adapter_antigravity::inspect_antigravity_portal_state(path).unwrap();
        let client = Client {
            app: TargetApp::Antigravity,
            version: Some(version),
            kind: "native",
            path: path.to_str(),
            localized: translated,
            backed: marked || translated,
            marked,
        };
        let mut status = ClientCompatibility {
            app: "antigravity".into(),
            instance_id: None,
            version: Some(version.into()),
            preferred_locale: None,
            probe_level: None,
            skipped_enhancements: None,
            match_kind: "unknown".into(),
            localization: "unknown".into(),
            plugin: "unknown".into(),
            plugin_revision: 0,
            message: None,
        };
        let run = Run {
            coordinator: &self.coord,
            process: &Processes(active),
            plugins: &host(&self.coord),
            feed: &self.feed,
            settings: preferences::settings(&self.coord, None, None).unwrap(),
        };
        let changed = self
            .state
            .check_client(&run, &client, path, &mut status)
            .unwrap();
        (changed, status)
    }

    #[cfg(windows)]
    fn install(&self) {
        Host(&self.coord)
            .install(TargetApp::Antigravity, &self.target.primary_asar)
            .unwrap();
    }
    fn localize(&self) {
        self.coord
            .execute_guarded_antigravity_localize(
                &self.target,
                &AntigravityLocalizeOptions {
                    clear_caches: false,
                    brand_title_mode: BrandTitleMode::Hidden,
                    ..Default::default()
                },
                &tx_engine::next_tx_id("test"),
                &Signed,
                &Processes(false),
            )
            .unwrap();
    }
}

#[tokio::test]
async fn inspecting_a_legacy_translation_never_invents_an_intent_or_rewrites_history() {
    let mut f = Fixture::fresh();
    f.localize();
    let key = preferences::key(&f.coord, &f.target).unwrap();
    fs::remove_file(&key).unwrap();
    let before = fs::read(&f.target.primary_asar).unwrap();
    let (changed, status) = f.inspect("2.38.0", false);
    assert!(!changed);
    assert_eq!(status.localization, "installed");
    assert!(status.preferred_locale.is_none());
    assert!(!key.exists(), "legacy observations are read only");
    let legacy = include_bytes!("../../../../tests/fixtures/intent-v1.json");
    fs::write(&key, legacy).unwrap();
    let (changed, status) = f.inspect("2.38.0", true);
    assert!(!changed);
    assert_eq!(
        status.preferred_locale,
        PackLocale::ZhHk.is_bundled().then_some(PackLocale::ZhHk)
    );
    assert_eq!(fs::read(&key).unwrap(), legacy);
    assert_eq!(fs::read(&f.target.primary_asar).unwrap(), before);
}

#[test]
fn offline_handoff_reuses_cached_custom_language_instead_of_losing_the_pack() {
    let f = Fixture::fresh();
    let mut target = f.target.clone();
    target.app = "codex".into();
    let mut pack = i18n_pack::builtin_pack(TargetApp::Codex, PackLocale::ZhCn).unwrap();
    pack.description = "installation-specific translation".into();
    let choice = f
        .coord
        .language_choice(
            &pack,
            BrandTitleMode::English,
            true,
            Some(Path::new("retired")),
            "verified-override",
        )
        .unwrap();
    f.coord.persist_choice(&target, choice).unwrap();
    let key = preferences::key(&f.coord, &target).unwrap();
    let original = fs::read(&key).unwrap();
    f.upgrade("2.41.1");
    let request = CodexLocalizeOptions {
        patch_config_toml: false,
        ..Default::default()
    };
    let selected = f.coord.archive_locale_options(&target, &request).unwrap();
    assert!(selected.patch_config_toml);
    assert_eq!(selected.locale, pack.locale);
    assert!(selected.override_pack_dir.is_none());
    let replayed = f
        .coord
        .with_archive_language(&target, &request, |options| {
            recovery::verify_locked(
                &f.coord,
                &target,
                false,
                &compatibility_feed::load(&f.coord),
            )?;
            let (resolved, kind) =
                f.coord
                    .requested_language_pack(None, TargetApp::Codex, options.locale)?;
            let next = f.coord.language_choice(
                &resolved,
                BrandTitleMode::English,
                options.patch_config_toml,
                None,
                &kind,
            )?;
            assert!(matches!(next, Change::CustomLanguage(_)));
            Ok(resolved)
        })
        .unwrap();
    assert_eq!(replayed, pack);
    assert_ne!(
        f.coord
            .requested_language_pack(None, TargetApp::Codex, selected.locale)
            .unwrap()
            .0
            .description,
        pack.description
    );
    let file = f
        .coord
        .shared_state
        .base_dir()
        .join("custom-packs")
        .join(format!("codex-{}.json", pack.fingerprint_sha256().unwrap()));
    fs::write(&file, b"corrupt").unwrap();
    let err = f
        .coord
        .with_archive_language(&target, &request, |options| {
            f.coord
                .requested_language_pack(None, TargetApp::Codex, options.locale)
        })
        .unwrap_err();
    assert_eq!(err.message, language::UNAVAILABLE);
    assert_eq!(fs::read(file).unwrap(), b"corrupt");
    assert_eq!(fs::read(&key).unwrap(), original);
}

#[test]
fn portable_archive_handoff_uses_the_destination_choice_without_rewriting_it() {
    let f = Fixture::fresh();
    let mut target = f.target.clone();
    target.app = "codex".into();
    let key = preferences::key(&f.coord, &target).unwrap();
    fs::create_dir_all(key.parent().unwrap()).unwrap();
    let legacy = include_bytes!("../../../../tests/fixtures/intent-v1.json");
    fs::write(&key, legacy).unwrap();
    let input = CodexLocalizeOptions {
        patch_config_toml: false,
        ..Default::default()
    };
    let result = f.coord.archive_locale_options(&target, &input);
    if PackLocale::ZhHk.is_bundled() {
        let chosen = result.unwrap();
        assert_eq!(chosen.locale, PackLocale::ZhHk);
        assert!(chosen.patch_config_toml);
    } else {
        assert!(result.unwrap_err().message.contains("语种"));
    }
    assert_eq!(fs::read(&key).unwrap(), legacy);
    fs::write(
        &key,
        br#"{"language":null,"custom_language":"2.0","plugin":null}"#,
    )
    .unwrap();
    assert!(f
        .coord
        .archive_locale_options(&target, &input)
        .unwrap_err()
        .message
        .contains("自定义词库"));
}

#[tokio::test]
async fn first_install_offline_upgrade_waits_for_a_verified_retry_without_losing_intent() {
    let mut f = Fixture::fresh();
    let channel = TestChannel::new(&mut f.coord);
    let history = preferences::key(&f.coord, &f.target).unwrap();
    let original = fs::read(&f.target.primary_asar).unwrap();
    f.refresh().await;
    assert!(f.feed.configured && f.feed.revision == 0 && f.feed.warning.is_some());
    let offline_warning = f.feed.warning.clone();
    assert!(!f.inspect("2.38.0", false).0);
    assert!(!history.exists());
    assert_eq!(fs::read(&f.target.primary_asar).unwrap(), original);

    // Explicit user choices are still available with built-in resources.
    f.localize();
    #[cfg(windows)]
    f.install();
    let intent = fs::read(&history).unwrap();
    f.upgrade("2.41.1");
    let stock = fs::read(&f.target.primary_asar).unwrap();
    f.state = RunState::default();
    channel.serve_once(&mut f.coord, false);
    f.refresh().await;
    assert_eq!(
        f.feed.warning, offline_warning,
        "cooldown must not hide missing policy"
    );
    let (changed, paused) = f.inspect("2.41.1", false);
    assert!(!changed && paused.localization == "deferred", "{paused:?}");
    #[cfg(windows)]
    assert_eq!(paused.plugin, "deferred");
    channel.retry_due(&f.coord);
    f.refresh().await;
    assert_eq!(f.feed.revision, 0, "untrusted first response");
    assert!(!f.inspect("2.41.1", false).0);
    assert_eq!(fs::read(&history).unwrap(), intent);
    assert_eq!(fs::read(&f.target.primary_asar).unwrap(), stock);

    channel.serve_once(&mut f.coord, true);
    f.refresh().await;
    assert_eq!(f.feed.revision, 0, "no retry storm");
    channel.retry_due(&f.coord);
    f.refresh().await;
    assert_eq!(f.feed.revision, 1);
    assert!(f.feed.warning.is_none());
    assert!(!f.inspect("2.41.1", true).0);
    let (changed, ready) = f.inspect("2.41.1", false);
    assert!(changed && ready.localization == "restored", "{ready:?}");
    #[cfg(windows)]
    assert_eq!(ready.plugin, "restored");
    f.state = RunState::default();
    f.refresh().await;
    assert_eq!(f.feed.revision, 1);
    assert!(!f.inspect("2.41.1", false).0);
}

#[tokio::test]
async fn first_install_with_sync_disabled_never_downloads_or_silently_opts_in() {
    let mut f = Fixture::fresh();
    let channel = TestChannel::new(&mut f.coord);
    channel.serve_once(&mut f.coord, true);
    let before = fs::read(&f.target.primary_asar).unwrap();
    let snapshot = crate::compatibility::refresh(&f.coord, false, None, Some(false))
        .await
        .unwrap();
    assert!(!snapshot.settings.sync_enabled);
    assert!(
        snapshot.feed.configured && snapshot.feed.revision == 0 && snapshot.feed.warning.is_some()
    );
    f.refresh().await;
    assert_eq!(f.feed.revision, 0);
    let manual = crate::compatibility::refresh(&f.coord, true, None, None)
        .await
        .unwrap();
    assert!(!manual.settings.sync_enabled);
    assert_eq!(manual.feed.revision, 1);
    f.feed = manual.feed;
    assert!(!f.inspect("2.38.0", false).0);
    assert_eq!(fs::read(&f.target.primary_asar).unwrap(), before);
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "Downloads the embedded signed channel and language packs into a fresh Windows test profile"]
async fn windows_first_install_live_channel_recovery() {
    let mut f = Fixture::fresh();
    f.coord.flavor_id = std::env::var("CCA_TEST_COMPATIBILITY_FLAVOR")
        .unwrap_or_else(|_| crate::default_flavor_id().into());
    let empty = crate::compatibility_feed::load(&f.coord);
    assert!(empty.configured && empty.revision == 0);
    let original = fs::read(&f.target.primary_asar).unwrap();
    f.refresh().await;
    assert!(
        f.feed.revision > 0 && f.feed.warning.is_none(),
        "{:?}",
        f.feed.warning
    );
    assert!(f.feed.catalog_sha256.is_some() && f.feed.manifest_sha256.is_some());
    assert!(!f.inspect("2.38.0", false).0);
    assert_eq!(fs::read(&f.target.primary_asar).unwrap(), original);
    f.localize();
    let plugin = Host(&f.coord).enabled(TargetApp::Antigravity);
    if plugin {
        f.install();
    }
    f.upgrade("2.41.1");
    f.state = RunState::default();
    let revision = f.feed.revision;
    f.refresh().await;
    assert_eq!(f.feed.revision, revision);
    let (changed, status) = f.inspect("2.41.1", false);
    assert!(changed && status.localization == "restored", "{status:?}");
    assert_eq!(
        status.plugin,
        if plugin { "restored" } else { "unsupported" }
    );
    assert_eq!(
        adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar).unwrap(),
        (plugin, true)
    );
    assert!(!f.inspect("2.41.1", false).0);
    println!(
        "Verified first install and upgrade on {} r{revision}",
        f.coord.flavor_id
    );
}

#[cfg(windows)]
#[test]
fn codex_notice_acknowledges_the_committed_language_and_only_exact_package_vetoes() {
    use asar_core::fixture::{build_synthetic_electron_exe, AsarFixtureBuilder};
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let root = base.join("Codex");
    let archive = root.join("resources/app.asar");
    let exe = root.join("Codex.exe");
    let version = "3.0.5";
    fs::create_dir_all(archive.parent().unwrap()).unwrap();
    let (bytes,header) = AsarFixtureBuilder::new()
        .with_package_version("codex-desktop",version)
        .add_text("dist/main.js",r#"const statsig = { get: (key, fallback) => fallback };
const i18nEnabled = statsig.get("enable_i18n", false);
const menuTemplate = [{ label: "New Thread" },{ label: "Open Folder..." },{ label: "Quit Codex" }];"#)
        .add_text("dist/renderer.js", "export const title = 'Settings';")
        .build_bytes().unwrap();
    fs::write(&archive, bytes).unwrap();
    fs::write(&exe, build_synthetic_electron_exe(&[("app.asar", &header)])).unwrap();
    let target = InstallTargetFiles {
        app: "codex".into(),
        install_root: root.clone(),
        primary_asar: archive.clone(),
        secondary_asar: None,
        exe_path: Some(exe),
        explicit_app_version: None,
    };
    let guard = PathGuard::empty();
    guard.allow_root(&base).unwrap();
    guard
        .register_writable_installation(target.clone())
        .unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("state")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "test",
    )
    .with_signature_verifiers(
        SignatureVerifierRegistry::conservative().with_verifier_override("codex", Arc::new(Signed)),
    )
    .with_codex_config_path(base.join("home/config.toml"));
    let feed = CompatibilityFeed {
        rules:serde_json::from_value(serde_json::json!([
            {"app":"codex","version":"26.1212.4500.0","plugin":false,"verified":true,"pluginRevision":7},
            {"app":"codex","minVersion":"26.1201.1","localization":false}
        ])).unwrap(),
        ..Default::default()
    };
    let resolve = || Policy::resolve(&coord, &feed, &target, Some(version)).unwrap();
    assert!(resolve().plugin);
    fs::write(root.join("AppxManifest.xml"),br#"<Package><Identity Name="OpenAI.Codex" Version="26.1212.4500.0" ProcessorArchitecture="x64" /></Package>"#).unwrap();
    let limits = resolve();
    assert!(!limits.plugin && limits.localization && !limits.verified);
    assert_eq!(limits.revision, 1);
    for name in ["v26.1212.4500.0", "V26.1212.4500.0"] {
        let wrapped = CompatibilityFeed {
            rules: serde_json::from_value(serde_json::json!([
                {"app":"codex","version":name,"plugin":false}
            ]))
            .unwrap(),
            ..Default::default()
        };
        assert!(
            !Policy::resolve(&coord, &wrapped, &target, Some(version))
                .unwrap()
                .plugin
        );
    }
    fs::remove_file(root.join("AppxManifest.xml")).unwrap();
    let key = preferences::key(&coord, &target).unwrap();
    preferences::update(&key, |intent: &mut Intent| {
        intent.language = Some(Language {
            version: version.into(),
            locale: PackLocale::ZhCn,
            brand: BrandTitleMode::English,
            patch_config: false,
            manifest: None,
        });
    })
    .unwrap();
    coord.authorize_reinstall_recovery(&target).unwrap();
    let run = Run {
        coordinator: &coord,
        process: &Processes(false),
        plugins: &Host(&coord),
        feed: &CompatibilityFeed::default(),
        settings: Settings::default(),
    };
    let client = Client {
        app: TargetApp::Codex,
        version: Some(version),
        kind: "portable",
        path: archive.to_str(),
        marked: false,
        localized: false,
        backed: false,
    };
    let mut status = ClientCompatibility {
        app: "codex".into(),
        instance_id: None,
        version: Some(version.into()),
        preferred_locale: None,
        probe_level: None,
        skipped_enhancements: None,
        match_kind: "unknown".into(),
        localization: "unknown".into(),
        plugin: "unknown".into(),
        plugin_revision: 0,
        message: None,
    };
    let changed = RunState::default()
        .check_client(&run, &client, &archive, &mut status)
        .unwrap();
    assert!(changed, "{status:?}");
    assert_eq!(status.localization, "withNotice");
    assert!(status.message.is_some());
    let current = preferences::read::<Intent>(&key).unwrap();
    assert!(handoff::Authorization::read(&key, version, &current)
        .unwrap()
        .is_none());
}

#[cfg(windows)]
#[test]
fn damaged_managed_msix_cannot_escape_a_package_veto_but_zip_has_no_identity() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("copy");
    let asar = root.join("resources/app.asar");
    fs::create_dir_all(asar.parent().unwrap()).unwrap();
    fs::write(&asar, b"fixture").unwrap();
    let target = InstallTargetFiles {
        app: "codex".into(),
        install_root: root.clone(),
        primary_asar: asar.clone(),
        secondary_asar: None,
        exe_path: None,
        explicit_app_version: None,
    };
    let guard = PathGuard::empty();
    guard.allow_root(&base).unwrap();
    guard
        .register_writable_installation(target.clone())
        .unwrap();
    let state = base.join("state");
    fs::create_dir(&state).unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(state.clone()),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "test",
    );
    let rules = CompatibilityFeed {
        rules:serde_json::from_value(serde_json::json!([
            {"app":"codex","version":"26.1212.4500.0","plugin":false},
            {"app":"codex","version":"26.1212.4500.0","asarSha256":"aa".repeat(32),"localization":false}
        ])).unwrap(),..Default::default()
    };
    for (format, allowed) in [("zip", true), ("msix", false)] {
        fs::write(
            state.join("registered-installations.json"),
            serde_json::json!({
                "schemaVersion":1,"entries":[{"app":"codex","installRoot":root,"primaryAsar":asar,
                    "registeredAt":"2026-12-15T00:00:00Z","versionEvidence":{"format":format}}]
            })
            .to_string(),
        )
        .unwrap();
        let p = Policy::resolve(&coord, &rules, &target, Some("26.1212.20000")).unwrap();
        assert_eq!(p.plugin, allowed);
        assert!(p.localization);
    }
}

#[cfg(windows)]
#[test]
fn legacy_codex_recovery_requires_explicit_intent_and_verified_stock_before_deployment() {
    use asar_core::fixture::{build_synthetic_electron_exe, AsarFixtureBuilder};

    struct Sidebar;
    impl PluginHost for Sidebar {
        fn enabled(&self, app: TargetApp) -> bool {
            app == TargetApp::Codex
        }
        fn recovery_plugin(
            &self,
            app: TargetApp,
            _addon: Option<&'static [u8]>,
        ) -> Result<Option<RecoveryPlugin>, WorkbenchError> {
            assert_eq!(app, TargetApp::Codex);
            Ok(Some(RecoveryPlugin::Codex(
                crate::AccountSidebarAssets {
                    main: b"module.exports = {};",
                    preload: b"const routeSwitchEnabled = false;",
                    route_switch: None,
                },
                Box::new(
                    crate::AccountSidebarPolicy::validation_only(
                        "https://api.example.com/v1/models",
                        15,
                    )
                    .unwrap(),
                ),
            )))
        }
        fn prepare_recovery(&self, _: TargetApp, _: &Path) -> Result<(), WorkbenchError> {
            panic!("missing stock must be rejected before native deployment")
        }
        fn finish_recovery(&self, _: TargetApp) {
            panic!("missing stock cannot finish a migration")
        }
        fn install(&self, _: TargetApp, _: &Path) -> Result<(), WorkbenchError> {
            panic!("missing stock cannot start a standalone installation")
        }
    }
    for (version, marker) in [
        (
            "26.1120.6357.0",
            include_str!("../../../../tests/fixtures/disk-v1/marker1.json"),
        ),
        (
            "26.1123.13983.0",
            include_str!("../../../../tests/fixtures/disk-v1/marker2.json"),
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let root = base.join("portable");
        let archive = root.join("resources/app.asar");
        let exe = root.join("Codex.exe");
        fs::create_dir_all(archive.parent().unwrap()).unwrap();
        let mut fixture = AsarFixtureBuilder::new();
        fixture
            .with_package_version("codex", version)
            .add_text(".vite/build/cca-account-portal-install-v1.json", marker)
            .add_text(".vite/build/cca-account-portal.cjs", "module.exports={};")
            .add_text(
                ".vite/build/main.js",
                "require('./cca-account-portal.cjs');",
            )
            .add_text(".vite/build/preload.js", "module.exports={};");
        let (bytes, header) = fixture.build_bytes().unwrap();
        fs::write(&archive, &bytes).unwrap();
        let launcher = build_synthetic_electron_exe(&[("app.asar", &header)]);
        fs::write(&exe, &launcher).unwrap();
        let target = InstallTargetFiles {
            app: "codex".into(),
            install_root: root.clone(),
            primary_asar: archive.clone(),
            secondary_asar: None,
            exe_path: Some(exe.clone()),
            explicit_app_version: None,
        };
        let guard = PathGuard::empty();
        guard.allow_root(&base).unwrap();
        guard
            .register_writable_installation(target.clone())
            .unwrap();
        let state = base.join("state");
        fs::create_dir_all(&state).unwrap();
        fs::write(state.join("registered-installations.json"), serde_json::to_vec(&serde_json::json!({
            "schemaVersion":1,"entries":[{"app":"codex","installRoot":root,"primaryAsar":archive,
                "exePath":exe,"registeredAt":"2026-12-15T00:00:00Z"}]
        })).unwrap()).unwrap();
        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(state),
            guard,
            AuditStore::open(base.join("audit.jsonl")),
            "test",
        );
        let key = preferences::key(&coord, &target).unwrap();
        let client = Client {
            app: TargetApp::Codex,
            version: Some(version),
            kind: "portable",
            path: archive.to_str(),
            localized: false,
            backed: false,
            marked: true,
        };
        let mut run_state = RunState::default();
        let mut inspect = |feed: &CompatibilityFeed, localized| {
            let client = Client {
                localized,
                ..client
            };
            let run = Run {
                coordinator: &coord,
                process: &Processes(false),
                plugins: &Sidebar,
                feed,
                settings: Settings::default(),
            };
            let mut status = ClientCompatibility {
                app: "codex".into(),
                instance_id: None,
                version: Some(version.into()),
                preferred_locale: None,
                probe_level: None,
                skipped_enhancements: None,
                match_kind: "unknown".into(),
                localization: "unknown".into(),
                plugin: "unknown".into(),
                plugin_revision: 0,
                message: None,
            };
            assert!(!run_state
                .check_client(&run, &client, &archive, &mut status)
                .unwrap());
            status
        };
        let feed = CompatibilityFeed::default();
        assert!(adapter_codex::account_portal::probe_plugin(&archive).is_err());
        assert_eq!(inspect(&feed, false).plugin, "damaged");
        assert_eq!(inspect(&feed, false).probe_level.as_deref(), Some("legacy"));
        assert!(!key.exists());
        preferences::update(&key, |intent: &mut Intent| {
            intent.plugin = Some(Plugin {
                version: version.into(),
                revision: 1,
            });
        })
        .unwrap();
        let old = fs::read(&key).unwrap();
        let mut blocked = CompatibilityFeed::default();
        blocked.rules.push(
            serde_json::from_value(serde_json::json!({"app":"codex","plugin":false})).unwrap(),
        );
        assert_eq!(inspect(&blocked, false).plugin, "blocked");
        let status = inspect(&feed, false);
        assert_eq!(status.plugin, "deferred", "{status:?}");
        assert!(status.message.unwrap().contains("旧版侧栏"));
        assert_eq!(fs::read(&archive).unwrap(), bytes);
        assert_eq!(fs::read(&exe).unwrap(), launcher);
        assert_eq!(fs::read(&key).unwrap(), old);
        let mut plugin_only = CompatibilityFeed::default();
        plugin_only.rules.push(
            serde_json::from_value(serde_json::json!({"app":"codex","localization":false}))
                .unwrap(),
        );
        // No language is installed or requested. The veto must not prevent
        // the independent plugin from reaching its mandatory stock check.
        let status = inspect(&plugin_only, false);
        assert_eq!(status.localization, "blocked");
        assert_eq!(status.plugin, "deferred", "{status:?}");
        assert!(status.message.unwrap().contains("原版备份"));
        // An installed language, even an unrecorded one, must not disappear.
        let status = inspect(&plugin_only, true);
        assert_eq!(status.plugin, "deferred");
        assert!(status.message.unwrap().contains("保留"));
        preferences::update(&key, |intent: &mut Intent| {
            intent.language = Some(Language {
                version: version.into(),
                locale: PackLocale::ZhCn,
                brand: BrandTitleMode::English,
                patch_config: false,
                manifest: None,
            });
        })
        .unwrap();
        let both = fs::read(&key).unwrap();
        let status = inspect(&plugin_only, false);
        assert_eq!(status.plugin, "deferred");
        assert!(status.message.unwrap().contains("保留"));
        assert_eq!(fs::read(&key).unwrap(), both);
        preferences::update(&key, |intent: &mut Intent| {
            intent.language.as_mut().unwrap().version = "1.0.0".into();
        })
        .unwrap();
        let earlier = fs::read(&key).unwrap();
        let status = inspect(&blocked, false);
        assert_eq!(status.localization, "deferred");
        assert_eq!(status.plugin, "blocked");
        assert_eq!(fs::read(&key).unwrap(), earlier);
        assert_eq!(fs::read(&archive).unwrap(), bytes);
        assert_eq!(fs::read(&exe).unwrap(), launcher);
        assert!(!coord.audit_store.log_path().exists());
        assert!(!coord
            .shared_state
            .install_dir_for(&root)
            .unwrap()
            .1
            .exists());

        // Create a real, internally consistent local BackupSet via the WAL.
        // Its archive and PE have their own genuine fixture hashes. Neither
        // the version text nor a valid local backup is a pinned release.
        let mut stock = AsarFixtureBuilder::new();
        stock
            .with_package_version("codex", version)
            .add_text(".vite/build/main.js", "module.exports={};")
            .add_text(".vite/build/preload.js", "module.exports={};");
        let (stock_bytes, stock_header) = stock.build_bytes().unwrap();
        fs::write(&archive, &stock_bytes).unwrap();
        fs::write(
            &exe,
            build_synthetic_electron_exe(&[("app.asar", &stock_header)]),
        )
        .unwrap();
        let mut patch =
            asar_core::AsarPatchSpec::for_archive(&asar_core::open_header(&archive).unwrap());
        patch.insert(
            ".vite/build/cca-account-portal-install-v1.json",
            marker.as_bytes().to_vec(),
        );
        patch.insert(
            ".vite/build/cca-account-portal.cjs",
            b"module.exports={};".to_vec(),
        );
        let verifier = coord.signature_verifier_for("codex");
        let applied = coord
            .execute_guarded_archives(
                &target,
                &patch,
                None,
                &[],
                "fixture-old-sidebar",
                "legacy fixture",
                verifier.as_ref(),
                &Processes(false),
            )
            .unwrap();
        let baseline = coord.inspect_baseline(&target, verifier.as_ref()).unwrap();
        assert_eq!(baseline.state, InstallBaselineState::PatchedByCca);
        let backup = baseline.active_backup.unwrap();
        assert_eq!(applied.backup_id, backup.backup_id);
        assert_eq!(
            backup
                .files
                .iter()
                .find(|f| f.role == "primary_asar")
                .unwrap()
                .original_sha256,
            tx_engine::sha256_hex(&stock_bytes)
        );
        let prior = (
            fs::read(&archive).unwrap(),
            fs::read(&exe).unwrap(),
            fs::read(coord.audit_store.log_path()).unwrap(),
        );
        assert_eq!(inspect(&feed, false).plugin, "deferred");
        assert_eq!(fs::read(&key).unwrap(), earlier);
        assert_eq!(fs::read(&archive).unwrap(), prior.0);
        assert_eq!(fs::read(&exe).unwrap(), prior.1);
        assert_eq!(fs::read(coord.audit_store.log_path()).unwrap(), prior.2);
    }
}

#[cfg(windows)]
#[test]
fn damaged_codex_marker_fails_closed_without_writing_or_creating_preferences() {
    use asar_core::fixture::{build_synthetic_electron_exe, AsarFixtureBuilder};

    struct Sidebar;
    impl PluginHost for Sidebar {
        fn enabled(&self, app: TargetApp) -> bool {
            app == TargetApp::Codex
        }
        fn recovery_plugin(
            &self,
            app: TargetApp,
            _addon: Option<&'static [u8]>,
        ) -> Result<Option<RecoveryPlugin>, WorkbenchError> {
            assert_eq!(app, TargetApp::Codex);
            Ok(Some(RecoveryPlugin::Codex(
                crate::AccountSidebarAssets {
                    main: b"module.exports = {};",
                    preload: b"const routeSwitchEnabled = false;",
                    route_switch: None,
                },
                Box::new(
                    crate::AccountSidebarPolicy::validation_only(
                        "https://api.example.com/v1/models",
                        15,
                    )
                    .unwrap(),
                ),
            )))
        }
        fn prepare_recovery(&self, _: TargetApp, _: &Path) -> Result<(), WorkbenchError> {
            panic!("damaged marker must be rejected before native deployment")
        }
        fn finish_recovery(&self, _: TargetApp) {
            panic!("damaged marker cannot finish recovery")
        }
        fn install(&self, _: TargetApp, _: &Path) -> Result<(), WorkbenchError> {
            panic!("damaged marker cannot start a standalone installation")
        }
    }
    let version = "26.1123.13983.0";
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("portable");
    let archive = root.join("resources/app.asar");
    let exe = root.join("Codex.exe");
    fs::create_dir_all(archive.parent().unwrap()).unwrap();
    let mut fixture = AsarFixtureBuilder::new();
    fixture
        .with_package_version("codex", version)
        .add_text(
            ".vite/build/cca-account-portal-install-v1.json",
            r#"{"schemaVersion":1,"version":"26.1123.13983.0"}"#,
        )
        .add_text(".vite/build/cca-account-portal.cjs", "module.exports={};")
        .add_text(
            ".vite/build/main.js",
            "require('./cca-account-portal.cjs');",
        )
        .add_text(".vite/build/preload.js", "module.exports={};");
    let (bytes, header) = fixture.build_bytes().unwrap();
    fs::write(&archive, &bytes).unwrap();
    let launcher = build_synthetic_electron_exe(&[("app.asar", &header)]);
    fs::write(&exe, &launcher).unwrap();
    let target = InstallTargetFiles {
        app: "codex".into(),
        install_root: root.clone(),
        primary_asar: archive.clone(),
        secondary_asar: None,
        exe_path: Some(exe.clone()),
        explicit_app_version: None,
    };
    let guard = PathGuard::empty();
    guard.allow_root(&base).unwrap();
    guard
        .register_writable_installation(target.clone())
        .unwrap();
    let state = base.join("state");
    fs::create_dir_all(&state).unwrap();
    fs::write(
        state.join("registered-installations.json"),
        serde_json::to_vec(&serde_json::json!({
            "schemaVersion":1,"entries":[{"app":"codex","installRoot":root,"primaryAsar":archive,
                "exePath":exe,"registeredAt":"2026-12-15T00:00:00Z"}]
        }))
        .unwrap(),
    )
    .unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(state),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "test",
    );
    let key = preferences::key(&coord, &target).unwrap();
    let client = Client {
        app: TargetApp::Codex,
        version: Some(version),
        kind: "portable",
        path: archive.to_str(),
        localized: false,
        backed: false,
        marked: true,
    };
    let mut run_state = RunState::default();
    let run = Run {
        coordinator: &coord,
        process: &Processes(false),
        plugins: &Sidebar,
        feed: &CompatibilityFeed::default(),
        settings: Settings::default(),
    };
    let mut status = ClientCompatibility {
        app: "codex".into(),
        instance_id: None,
        version: Some(version.into()),
        preferred_locale: None,
        probe_level: None,
        skipped_enhancements: None,
        match_kind: "unknown".into(),
        localization: "unknown".into(),
        plugin: "unknown".into(),
        plugin_revision: 0,
        message: None,
    };
    assert!(run_state
        .check_client(&run, &client, &archive, &mut status)
        .is_err());
    assert!(!key.exists());
    assert_eq!(fs::read(&archive).unwrap(), bytes);
    assert_eq!(fs::read(&exe).unwrap(), launcher);
    assert!(!coord.audit_store.log_path().exists());
}

#[cfg(windows)]
#[test]
fn signed_upgrade_recomposes_the_cached_custom_pack_and_portal_in_one_transaction() {
    let mut f = Fixture::new();
    f.localize();
    f.install();
    let mut pack = i18n_pack::builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
    pack.description = "custom fixture".into();
    let choice = f
        .coord
        .language_choice(
            &pack,
            BrandTitleMode::Hidden,
            false,
            Some(Path::new("unmounted")),
            "verified-override",
        )
        .unwrap();
    f.coord.remember_compatibility(&f.target, choice);
    let key = preferences::key(&f.coord, &f.target).unwrap();
    let before = preferences::read::<Intent>(&key).unwrap();
    let count = |fixture: &Fixture| {
        fixture
            .coord
            .audit_store
            .list()
            .unwrap()
            .iter()
            .filter(|row| {
                row.files
                    .iter()
                    .any(|item| item.target_path.ends_with("app.asar"))
            })
            .count()
    };
    let prior = count(&f);
    f.upgrade("2.41.1");
    let (changed, status) = f.inspect("2.41.1", false);
    assert!(changed, "{status:?}");
    assert_eq!(status.localization, "restored");
    assert_eq!(status.plugin, "restored");
    assert_eq!(count(&f), prior + 1);
    assert_eq!(
        adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar).unwrap(),
        (true, true)
    );
    let after = preferences::read::<Intent>(&key).unwrap();
    assert_eq!(after.custom_snapshot, before.custom_snapshot);
    assert_eq!(after.custom_language.as_deref(), Some("2.41.1"));
    assert_eq!(after.plugin.unwrap().version, "2.41.1");
    assert!(after.language.is_none());
    assert_eq!(
        f.coord.active_language(&f.target, "2.41.1").unwrap(),
        Some((pack, BrandTitleMode::Hidden))
    );
    let active = f
        .coord
        .inspect_baseline(&f.target, &Signed)
        .unwrap()
        .active_backup
        .unwrap();
    let receipt = key
        .parent()
        .unwrap()
        .join("receipts")
        .join(format!("antigravity-{}.json", active.root_id));
    let applied: serde_json::Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    assert_eq!(applied["version"], "2.41.1");
    assert_eq!(applied["backupId"], active.backup_id);
    assert_eq!(
        applied["fileHashes"],
        serde_json::to_value(active.last_patched_files).unwrap()
    );
    assert!(!f.inspect("2.41.1", false).0);
    assert_eq!(count(&f), prior + 1);
}

#[cfg(windows)]
#[test]
fn native_preparation_failure_commits_language_only_and_preserves_plugin_intent() {
    struct Offline<'a>(Host<'a>);
    impl PluginHost for Offline<'_> {
        fn enabled(&self, app: TargetApp) -> bool {
            self.0.enabled(app)
        }
        fn recovery_plugin(
            &self,
            app: TargetApp,
            _addon: Option<&'static [u8]>,
        ) -> Result<Option<RecoveryPlugin>, WorkbenchError> {
            self.0.recovery_plugin(app, _addon)
        }
        fn prepare_recovery(&self, _app: TargetApp, _path: &Path) -> Result<(), WorkbenchError> {
            Err(WorkbenchError::precondition("native module unavailable"))
        }
        fn finish_recovery(&self, _app: TargetApp) {
            panic!("an omitted plugin cannot be finalized")
        }
        fn install(&self, _app: TargetApp, _path: &Path) -> Result<(), WorkbenchError> {
            panic!("a completed language transaction must not start a second publication")
        }
    }
    let mut f = Fixture::new();
    f.localize();
    f.install();
    let key = preferences::key(&f.coord, &f.target).unwrap();
    let before = preferences::read::<Intent>(&key).unwrap();
    f.upgrade("2.41.1");
    let client = Client {
        app: TargetApp::Antigravity,
        version: Some("2.41.1"),
        kind: "native",
        path: f.target.primary_asar.to_str(),
        localized: false,
        backed: false,
        marked: false,
    };
    let mut status = ClientCompatibility {
        app: "antigravity".into(),
        instance_id: None,
        version: Some("2.41.1".into()),
        preferred_locale: None,
        probe_level: None,
        skipped_enhancements: None,
        match_kind: "unknown".into(),
        localization: "unknown".into(),
        plugin: "unknown".into(),
        plugin_revision: 0,
        message: None,
    };
    let run = Run {
        coordinator: &f.coord,
        process: &Processes(false),
        plugins: &Offline(Host(&f.coord)),
        feed: &f.feed,
        settings: preferences::settings(&f.coord, None, None).unwrap(),
    };
    assert!(f
        .state
        .check_client(&run, &client, &f.target.primary_asar, &mut status)
        .unwrap());
    assert_eq!(status.localization, "restored");
    assert_eq!(status.plugin, "deferred");
    let after = preferences::read::<Intent>(&key).unwrap();
    assert_eq!(after.plugin, before.plugin);
    assert_eq!(after.language.unwrap().version, "2.41.1");
    assert_eq!(
        adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar).unwrap(),
        (false, true)
    );
}

#[cfg(windows)]
#[test]
fn unavailable_snapshot_keeps_both_actions_during_plugin_deferral_failure_and_cooldown() {
    struct FailedInstall<'a>(Host<'a>);
    impl PluginHost for FailedInstall<'_> {
        fn enabled(&self, app: TargetApp) -> bool {
            self.0.enabled(app)
        }
        fn recovery_plugin(
            &self,
            app: TargetApp,
            _addon: Option<&'static [u8]>,
        ) -> Result<Option<RecoveryPlugin>, WorkbenchError> {
            self.0.recovery_plugin(app, _addon)
        }
        fn prepare_recovery(&self, _app: TargetApp, _path: &Path) -> Result<(), WorkbenchError> {
            panic!("an invalid snapshot cannot start a composition")
        }
        fn finish_recovery(&self, _app: TargetApp) {
            panic!("a failed install cannot be finalized")
        }
        fn install(&self, _app: TargetApp, _path: &Path) -> Result<(), WorkbenchError> {
            Err(WorkbenchError::precondition("plugin fixture rejected"))
        }
    }

    for damaged in [false, true] {
        let mut f = Fixture::new();
        f.localize();
        f.install();
        let key = preferences::key(&f.coord, &f.target).unwrap();
        let cache = f.coord.shared_state.base_dir().join("custom-packs");
        let pack = i18n_pack::builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
        let cached = cache.join(format!(
            "antigravity-{}.json",
            pack.fingerprint_sha256().unwrap()
        ));
        if damaged {
            let choice = f
                .coord
                .language_choice(
                    &pack,
                    BrandTitleMode::Hidden,
                    false,
                    Some(Path::new("unmounted")),
                    "verified-override",
                )
                .unwrap();
            f.coord.remember_compatibility(&f.target, choice);
            fs::write(&cached, b"corrupt").unwrap();
        } else {
            preferences::update(&key, |intent: &mut Intent| {
                intent.language = None;
                intent.custom_language = Some("2.38.0".into());
            })
            .unwrap();
        }
        let before = fs::read(&key).unwrap();
        let (changed, current) = f.inspect("2.38.0", false);
        assert!(!changed, "{current:?}");
        assert_eq!(current.message.as_deref(), Some(language::UNAVAILABLE));
        assert_eq!(current.localization, "deferred");
        f.upgrade("2.41.1");
        let asar = fs::read(&f.target.primary_asar).unwrap();
        let count = f.coord.audit_store.list().unwrap().len();
        let verify = |(changed, status): (bool, ClientCompatibility), plugin: &str| {
            assert!(!changed, "{status:?}");
            assert_eq!(
                status.message.as_deref(),
                Some(language::UNAVAILABLE),
                "{status:?}"
            );
            assert_eq!(status.localization, "deferred");
            assert_eq!(status.plugin, plugin);
        };
        preferences::settings(&f.coord, Some(false), None).unwrap();
        verify(f.inspect("2.41.1", false), "deferred");
        preferences::settings(&f.coord, Some(true), None).unwrap();
        verify(f.inspect("2.41.1", true), "deferred");
        verify(
            f.inspect_with("2.41.1", false, |coord| FailedInstall(Host(coord))),
            "failed",
        );
        verify(f.inspect("2.41.1", false), "deferred");
        assert_eq!(fs::read(&key).unwrap(), before);
        assert_eq!(fs::read(&f.target.primary_asar).unwrap(), asar);
        assert_eq!(f.coord.audit_store.list().unwrap().len(), count);
        if damaged {
            assert_eq!(fs::read(cached).unwrap(), b"corrupt");
        } else {
            assert!(!cache.exists());
        }
    }
}

#[cfg(windows)]
#[test]
fn missing_custom_snapshot_preserves_the_choice_and_allows_plugin_only_recovery() {
    let mut f = Fixture::new();
    f.localize();
    f.install();
    let key = preferences::key(&f.coord, &f.target).unwrap();
    preferences::update(&key, |intent: &mut Intent| {
        intent.language = None;
        intent.custom_language = Some("2.38.0".into());
    })
    .unwrap();
    f.upgrade("2.41.1");
    let (changed, status) = f.inspect("2.41.1", false);
    assert!(changed, "{status:?}");
    assert_eq!(status.plugin, "restored");
    assert_eq!(status.localization, "deferred");
    assert!(status.message.unwrap().contains("自定义词库快照不可用"));
    let after = preferences::read::<Intent>(&key).unwrap();
    assert_eq!(after.custom_language.as_deref(), Some("2.38.0"));
    assert!(after.language.is_none());
    assert_eq!(
        adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar).unwrap(),
        (true, false)
    );
}

#[cfg(windows)]
#[test]
fn signed_upgrade_recovers_both_once_preserves_options_and_uses_new_backup() {
    let mut f = Fixture::new();
    f.localize();
    f.install();
    assert!(f.coord.portal_has_language(&f.target, Some("2.38.0")));
    f.upgrade("2.41.1");
    let original = fs::read(&f.target.primary_asar).unwrap();
    let (changed, busy) = f.inspect("2.41.1", true);
    assert!(
        !changed && busy.plugin == "deferred" && busy.localization == "deferred",
        "{busy:?}"
    );
    assert_eq!(fs::read(&f.target.primary_asar).unwrap(), original);
    let (changed, status) = f.inspect("2.41.1", false);
    assert!(
        changed && status.localization == "restored" && status.plugin == "restored",
        "{status:?}"
    );
    assert_eq!(
        adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar).unwrap(),
        (true, true)
    );
    let key = preferences::key(&f.coord, &f.target).unwrap();
    let history: Intent = preferences::read(&key).unwrap();
    assert_eq!(history.language.unwrap().brand, BrandTitleMode::Hidden);
    let backup = f
        .coord
        .inspect_baseline(&f.target, &Signed)
        .unwrap()
        .active_backup
        .unwrap();
    assert_eq!(backup.app_version, "2.41.1");
    assert_eq!(
        backup
            .files
            .iter()
            .find(|file| file.role == "primary_asar")
            .unwrap()
            .original_sha256,
        tx_engine::sha256_hex(&original)
    );
    let (changed, status) = f.inspect("2.41.1", false);
    assert!(
        !changed && status.localization == "installed" && status.plugin == "installed",
        "{status:?}"
    );
    f.coord
        .execute_guarded_antigravity_restore(
            &f.target,
            &tx_engine::next_tx_id("restore"),
            false,
            None,
            &Signed,
            &Processes(false),
        )
        .unwrap();
    assert_eq!(fs::read(&f.target.primary_asar).unwrap(), original);
    f.upgrade("2.42.1");
    assert!(!f.inspect("2.42.1", false).0);
}

#[cfg(windows)]
#[test]
fn plugin_only_never_opts_into_localization_and_removal_cancels_future_recovery() {
    let mut f = Fixture::new();
    f.install();
    assert!(!f.coord.portal_has_language(&f.target, Some("2.38.0")));
    f.upgrade("2.40.0");
    preferences::settings(&f.coord, Some(false), Some(false)).unwrap();
    let (changed, paused) = f.inspect("2.40.0", false);
    assert!(
        !changed && paused.plugin == "deferred" && paused.localization == "available",
        "{paused:?}"
    );
    assert!(
        !preferences::settings(&f.coord, Some(true), None)
            .unwrap()
            .sync_enabled
    );
    let (changed, status) = f.inspect("2.40.0", false);
    assert!(changed && status.plugin == "restored", "{status:?}");
    assert_eq!(
        adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar).unwrap(),
        (true, false)
    );
    f.coord
        .remove_antigravity_in_process_portal(&f.target.primary_asar, &Processes(false))
        .unwrap();
    f.upgrade("2.41.0");
    assert!(!f.inspect("2.41.0", false).0);
    assert_eq!(
        fs::read(&f.target.primary_asar).unwrap(),
        fixture::antigravity_asar("2.41.0")
    );
}

#[cfg(windows)]
#[test]
fn recovery_revalidates_selection_under_lock_and_does_not_leak_into_manual_calls() {
    let f = Fixture::new();
    f.install();
    let key = preferences::key(&f.coord, &f.target).unwrap();
    let previous = preferences::read::<Intent>(&key).unwrap().plugin.unwrap();
    f.upgrade("2.40.1");
    let result = recovery::apply(
        &key,
        "2.40.1",
        f.feed.revision,
        recovery::Feature::Plugin(previous),
        || {
            f.coord
                .remember_compatibility(&f.target, Change::Plugin(false));
            Host(&f.coord).install(TargetApp::Antigravity, &f.target.primary_asar)
        },
    );
    assert!(result.is_err());
    assert_eq!(
        fs::read(&f.target.primary_asar).unwrap(),
        fixture::antigravity_asar("2.40.1")
    );
    f.install();
    assert!(
        adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar)
            .unwrap()
            .0
    );
}

#[test]
fn language_only_upgrade_respects_the_embedded_channel() {
    // Fixture::new installs a mock signed channel, which would shadow the
    // compiled source and its empty initial cache in both build profiles.
    let mut f = Fixture::fresh();
    // A custom build re-reads its signed feed under the installation lock.
    // A fresh cache has no verified revision and must not be treated as opt-out.
    f.feed = compatibility_feed::load(&f.coord);
    let configured = option_env!("CCA_COMPATIBILITY_URL").is_some_and(|url| !url.is_empty());
    assert_eq!(f.feed.configured, configured);
    assert_eq!(f.feed.revision, 0);
    if configured {
        assert_missing_release_defers(&mut f);
    } else {
        assert_language_only_recovery(f);
    }
}

fn assert_missing_release_defers(f: &mut Fixture) {
    f.localize();
    f.upgrade("2.41.1");
    let original = fs::read(&f.target.primary_asar).unwrap();
    let before = f.coord.audit_store.list().unwrap().len();
    for busy in [true, false] {
        let (changed, status) = f.inspect("2.41.1", busy);
        assert!(!changed && status.localization == "deferred", "{status:?}");
        assert_eq!(fs::read(&f.target.primary_asar).unwrap(), original);
    }
    assert_eq!(f.coord.audit_store.list().unwrap().len(), before);
}

#[tokio::test]
#[ignore = "downloads the configured signed release and packs over HTTPS"]
async fn signed_channel_language_only_recovery() {
    let mut f = Fixture::new();
    f.coord.flavor_id = std::env::var("CCA_TEST_COMPATIBILITY_FLAVOR").unwrap();
    f.feed = compatibility_feed::load(&f.coord);
    assert!(f.feed.configured && f.feed.revision == 0);
    let synced = compatibility_feed::sync(&f.coord, true).await.unwrap();
    assert!(synced.revision > 0 && synced.warning.is_none());
    f.feed = compatibility_feed::load(&f.coord);
    assert_eq!(f.feed.revision, synced.revision);
    println!("reopened signed revision {}", f.feed.revision);
    assert_language_only_recovery(f);
}

fn assert_language_only_recovery(mut f: Fixture) {
    f.localize();
    f.upgrade("2.41.1");
    let original = fs::read(&f.target.primary_asar).unwrap();
    let (changed, busy) = f.inspect("2.41.1", true);
    assert!(!changed && busy.localization == "deferred");
    assert_eq!(fs::read(&f.target.primary_asar).unwrap(), original);
    let (changed, status) = f.inspect("2.41.1", false);
    assert!(changed && status.localization == "restored", "{status:?}");
    if !cfg!(windows) {
        assert_eq!(status.plugin, "unsupported");
    }
    assert_eq!(
        adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar).unwrap(),
        (false, true)
    );
    let (changed, status) = f.inspect("2.41.1", false);
    assert!(!changed && status.localization == "installed");
    f.coord
        .execute_guarded_antigravity_restore(
            &f.target,
            &tx_engine::next_tx_id("restore"),
            false,
            None,
            &Signed,
            &Processes(false),
        )
        .unwrap();
    assert_eq!(fs::read(&f.target.primary_asar).unwrap(), original);
    f.upgrade("2.41.2");
    assert!(!f.inspect("2.41.2", false).0);
    assert_eq!(
        fs::read(&f.target.primary_asar).unwrap(),
        fixture::antigravity_asar("2.41.2")
    );
}

#[test]
fn archive_rules_stay_bound_after_patching_and_do_not_follow_another_build() {
    let f = Fixture::new();
    let original = tx_engine::file_sha256_hex(&f.target.primary_asar).unwrap();
    let feed = CompatibilityFeed {
        rules: vec![serde_json::from_value(
            serde_json::json!({"app":"antigravity","asarSha256":original,"plugin":false}),
        )
        .unwrap()],
        ..Default::default()
    };
    let allowed = |version| {
        Policy::resolve(&f.coord, &feed, &f.target, Some(version))
            .unwrap()
            .plugin
    };
    assert!(!allowed("2.38.0"));
    f.localize();
    assert!(!allowed("2.38.0"));
    f.upgrade("2.39.0");
    assert!(allowed("2.39.0"));
}

#[test]
fn version_scoped_vetoes_only_block_uncertain_matches_and_recover_prefixed_originals() {
    let f = Fixture::fresh();
    let make = |hash: String| CompatibilityFeed {
        rules: vec![serde_json::from_value(serde_json::json!({
            "app":"antigravity","minVersion":"2.38.0","maxVersion":"2.39.0",
            "asarSha256":hash,"plugin":false,"verified":true,"pluginRevision":27
        }))
        .unwrap()],
        ..Default::default()
    };
    let hash = tx_engine::file_sha256_hex(&f.target.primary_asar).unwrap();
    let feed = make(hash);
    for invalid in [None, Some("bad-version"), Some("vv2.38.0")] {
        let policy = Policy::resolve(&f.coord, &feed, &f.target, invalid).unwrap();
        assert!(!policy.plugin && policy.localization && !policy.verified);
        assert_eq!(policy.revision, 1);
        assert!(
            Policy::resolve(&f.coord, &make("bb".repeat(32)), &f.target, invalid)
                .unwrap()
                .plugin
        );
    }
    for valid in ["2.37.0", "9.99.9999"] {
        assert!(
            Policy::resolve(&f.coord, &feed, &f.target, Some(valid))
                .unwrap()
                .plugin
        );
    }
    f.upgrade("v2.38.0");
    let prefixed = make(tx_engine::file_sha256_hex(&f.target.primary_asar).unwrap());
    f.localize();
    assert!(
        !Policy::resolve(&f.coord, &prefixed, &f.target, Some("2.38.0"))
            .unwrap()
            .plugin
    );
}

#[test]
fn recent_scan_cannot_reapply_to_a_deselected_physical_copy() {
    let mut f = Fixture::fresh();
    f.localize();
    f.upgrade("2.39.0");
    let before = fs::read(&f.target.primary_asar).unwrap();
    let mut other = f.target.clone();
    other.install_root = f.target.install_root.with_file_name("selected");
    other.primary_asar = other.install_root.join("resources/app.asar");
    fs::create_dir_all(other.primary_asar.parent().unwrap()).unwrap();
    fs::write(&other.primary_asar, &before).unwrap();
    let roots = [&other, &f.target].map(|item| crate::path_guard::DetectedRoot {
        app: item.app.clone(),
        path: item.install_root.clone(),
        read_only: false,
    });
    f.coord
        .path_guard
        .set_scan(roots.into(), vec![other.clone(), f.target.clone()])
        .unwrap();
    assert!(f
        .coord
        .require_active_root("antigravity", &f.target.install_root)
        .is_err());
    let (changed, _) = f.inspect("2.39.0", false);
    assert!(!changed);
    assert_eq!(fs::read(&f.target.primary_asar).unwrap(), before);
    assert_eq!(fs::read(&other.primary_asar).unwrap(), before);
}

#[test]
#[cfg(windows)]
fn healthy_replacement_retries_only_the_unrestored_layer_after_veto_lifts() {
    for language in [true, false] {
        let mut f = Fixture::new();
        f.localize();
        f.install();
        f.upgrade("2.35.0");
        let channel = TestChannel::new(&mut f.coord);
        f.feed = channel.with_rules(
            &f.coord,
            5,
            serde_json::json!([{"app":"antigravity","localization":language,"plugin":!language}]),
        );
        f.coord.authorize_reinstall_recovery(&f.target).unwrap();
        let (changed, first) = f.inspect("2.35.0", false);
        assert!(changed, "{first:?}");
        let observed =
            adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar).unwrap();
        assert_eq!(observed, (!language, language));
        assert!(!f.inspect("2.35.0", false).0);
        f.feed = channel.with_rules(&f.coord, 6, serde_json::json!([]));
        let (changed, second) = f.inspect("2.35.0", false);
        assert!(changed, "{second:?}");
        assert_eq!(
            adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar).unwrap(),
            (true, true)
        );
        assert!(!f.inspect("2.35.0", false).0);
    }
}

#[cfg(windows)]
#[test]
fn plugin_only_claude_upgrade_does_not_mistake_upstream_changes_for_a_translation() {
    use asar_core::fixture::{build_synthetic_electron_exe, AsarFixtureBuilder};
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("Claude");
    let primary = root.join("resources/app.asar");
    let secondary = root.join("resources/ion-dist.asar");
    let exe = root.join("Claude.exe");
    let replace = |version: &str| {
        let first = AsarFixtureBuilder::new()
            .with_package_version("claude", version)
            .add_text(".vite/build/launcher.js", r#"require("./index.pre.js");"#)
            .add_text(
                ".vite/build/mainView.js",
                "const c=require('electron');c.contextBridge.exposeInMainWorld('electronIntl',{});",
            )
            .add_text("main.js", format!("const version='{version}';"))
            .write_to_disk(&primary)
            .unwrap();
        let second = AsarFixtureBuilder::new()
            .add_text("index.html", format!("<p>{version}</p>"))
            .write_to_disk(&secondary)
            .unwrap();
        fs::write(
            &exe,
            build_synthetic_electron_exe(&[("app.asar", &first), ("ion-dist.asar", &second)]),
        )
        .unwrap();
    };
    replace("19.0.1");
    let guard = PathGuard::empty();
    guard.allow_root(&root).unwrap();
    let target = InstallTargetFiles {
        app: "claude".into(),
        install_root: root.clone(),
        primary_asar: primary.clone(),
        secondary_asar: Some(secondary.clone()),
        exe_path: Some(exe.clone()),
        explicit_app_version: None,
    };
    guard
        .register_writable_installation(target.clone())
        .unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("state")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "test",
    )
    .with_signature_verifiers(
        SignatureVerifierRegistry::conservative()
            .with_verifier_override("claude", Arc::new(Signed)),
    );
    let install =
        || coord.apply_claude_in_process_portal(&primary, "Fixture", None, true, &Processes(false));
    install().unwrap();
    replace("20.0.1");
    let original = asar_core::fixture::snapshot_dir_sha256(&root, false).unwrap();
    assert_eq!(
        coord.inspect_baseline(&target, &Signed).unwrap().state,
        InstallBaselineState::VerifiedUpstreamUpgrade
    );
    install().unwrap();
    assert!(adapter_claude::inspect_claude_portal_installed(&primary).unwrap());
    let report = coord
        .remove_claude_in_process_portal(&primary, &Processes(false))
        .unwrap();
    assert!(!report.preserved_localization);
    assert_eq!(
        asar_core::fixture::snapshot_dir_sha256(&root, false).unwrap(),
        original
    );
}

#[cfg(windows)]
#[test]
fn same_version_plugin_recovery_keeps_vetoed_language_pending_until_it_is_approved() {
    let mut f = Fixture::new();
    f.localize();
    f.install();
    let key = preferences::key(&f.coord, &f.target).unwrap();
    let previous = preferences::read::<Intent>(&key).unwrap();
    f.upgrade("2.38.0");
    let channel = TestChannel::new(&mut f.coord);
    f.feed = channel.with_rules(
        &f.coord,
        5,
        serde_json::json!([
            {"app":"antigravity","localization":false}
        ]),
    );
    f.coord.authorize_reinstall_recovery(&f.target).unwrap();
    let (changed, report) = f.inspect("2.38.0", false);
    assert!(changed, "{report:?}");
    assert_eq!(report.plugin, "restored");
    assert_eq!(report.localization, "blocked");
    assert_eq!(
        adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar).unwrap(),
        (true, false)
    );
    assert!(!f.coord.portal_has_language(&f.target, Some("2.38.0")));
    assert_eq!(
        preferences::read::<Intent>(&key).unwrap().language,
        previous.language
    );
    assert!(!f.inspect("2.38.0", false).0);
    f.feed = channel.with_rules(&f.coord, 6, serde_json::json!([]));
    assert!(f.inspect("2.38.0", false).0);
    assert_eq!(
        adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar).unwrap(),
        (true, true)
    );
    assert!(f.coord.portal_has_language(&f.target, Some("2.38.0")));
    assert!(!f.inspect("2.38.0", false).0);
}

#[cfg(windows)]
#[test]
fn same_version_plugin_on_translated_copy_must_preserve_the_active_language() {
    let f = Fixture::new();
    f.localize();
    let localized = fs::read(&f.target.primary_asar).unwrap();
    f.install();
    assert_eq!(
        adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar).unwrap(),
        (true, true)
    );
    let removed = f
        .coord
        .remove_antigravity_in_process_portal(&f.target.primary_asar, &Processes(false))
        .unwrap();
    assert!(removed.preserved_localization);
    assert_eq!(fs::read(&f.target.primary_asar).unwrap(), localized);
    f.install();
    let key = preferences::key(&f.coord, &f.target).unwrap();
    let saved = preferences::update(&key, |intent: &mut Intent| {
        intent.language = None;
        intent.custom_language = Some("2.38.0".into());
    })
    .unwrap();
    let before = fs::read(&f.target.primary_asar).unwrap();
    let expected = Host(&f.coord)
        .recovery_plugin(TargetApp::Antigravity, None)
        .unwrap()
        .unwrap();
    assert_eq!(
        f.coord
            .preflight_config_plugin(&f.target.primary_asar, expected.expected())
            .unwrap_err()
            .message,
        language::UNAVAILABLE
    );
    assert_eq!(
        f.coord
            .remove_antigravity_in_process_portal(&f.target.primary_asar, &Processes(false))
            .unwrap_err()
            .message,
        language::UNAVAILABLE
    );
    assert_eq!(preferences::read::<Intent>(&key).unwrap(), saved);
    assert_eq!(fs::read(&f.target.primary_asar).unwrap(), before);
}

#[cfg(windows)]
#[test]
fn same_version_plugin_on_stock_does_not_activate_an_unavailable_historical_pack() {
    let mut f = Fixture::new();
    f.localize();
    f.install();
    f.upgrade("2.38.0");
    let key = preferences::key(&f.coord, &f.target).unwrap();
    let saved = preferences::update(&key, |intent: &mut Intent| {
        intent.language = None;
        intent.custom_language = Some("2.38.0".into());
    })
    .unwrap();
    let expected = Host(&f.coord)
        .recovery_plugin(TargetApp::Antigravity, None)
        .unwrap()
        .unwrap();
    let stock = fs::read(&f.target.primary_asar).unwrap();
    f.coord
        .preflight_config_plugin(&f.target.primary_asar, expected.expected())
        .unwrap();
    assert_eq!(fs::read(&f.target.primary_asar).unwrap(), stock);
    f.coord.authorize_reinstall_recovery(&f.target).unwrap();
    let (changed, report) = f.inspect("2.38.0", false);
    assert!(changed, "{report:?}");
    assert_eq!(report.localization, "deferred");
    assert_eq!(report.plugin, "restored");
    assert_eq!(report.message.as_deref(), Some(language::UNAVAILABLE));
    assert_eq!(preferences::read::<Intent>(&key).unwrap(), saved);
    assert!(!f.coord.portal_has_language(&f.target, Some("2.38.0")));
    f.install();
    f.coord
        .remove_antigravity_in_process_portal(&f.target.primary_asar, &Processes(false))
        .unwrap();
    assert_eq!(fs::read(&f.target.primary_asar).unwrap(), stock);
    assert_eq!(
        preferences::read::<Intent>(&key).unwrap().custom_language,
        saved.custom_language
    );
}

#[tokio::test]
async fn expired_pending_uses_last_signed_pack_only_with_consent_and_keeps_the_new_veto() {
    let mut f = Fixture::new();
    f.localize();
    #[cfg(windows)]
    f.install();
    f.upgrade("2.39.0");
    let channel = TestChannel::new(&mut f.coord);
    f.feed = channel.expired_pending(&f.coord).await;
    assert!(f.feed.expired && f.feed.pending_assets);
    assert_eq!((f.feed.revision, f.feed.veto_floor), (5, 6));
    assert!(!f.inspect("2.39.0", false).0);
    let mut prior = f.feed.clone();
    prior.revision = 4;
    assert!(f.state.review_expiry(&f.coord, &prior).unwrap());
    assert!(crate::compatibility::confirm_expired_recovery(&f.coord, 5).is_err());
    let confirmed = crate::compatibility::confirm_expired_recovery(&f.coord, 6).unwrap();
    assert!(f.state.review_expiry(&f.coord, &confirmed.feed).is_err());
    assert!(f.state.review_expiry(&f.coord, &f.feed).unwrap());
    f.feed = crate::compatibility::confirm_expired_recovery(&f.coord, 6)
        .unwrap()
        .feed;
    assert!(f.state.review_expiry(&f.coord, &f.feed).unwrap());
    let (changed, status) = f.inspect("2.39.0", false);
    assert!(changed, "{status:?}");
    assert_eq!(status.localization, "restored");
    #[cfg(windows)]
    assert_eq!(status.plugin, "blocked");
    let key = preferences::key(&f.coord, &f.target).unwrap();
    let language = preferences::read::<Intent>(&key).unwrap().language.unwrap();
    assert_eq!(language.manifest, f.feed.manifest_sha256);
    let directory = crate::compatibility_feed::active_pack_dir(&f.coord).unwrap();
    fs::write(directory.join("antigravity.json"), b"broken").unwrap();
    assert!(crate::compatibility::confirm_expired_recovery(&f.coord, 6).is_err());
}

#[test]
fn unsupported_platform_may_finish_health_but_never_grants_recovery() {
    let mut f = Fixture::new();
    f.localize();
    f.upgrade("2.35.0");
    f.coord.signature_verifiers = SignatureVerifierRegistry::conservative();
    let grant = f
        .coord
        .authorize_reinstall_recovery_if_supported(&f.target, &f.target.install_root);
    #[cfg(target_os = "linux")]
    assert!(!grant.unwrap());
    #[cfg(not(target_os = "linux"))]
    assert!(grant.is_err());
    let key = preferences::key(&f.coord, &f.target).unwrap();
    assert!(!key.with_extension("reinstall.json").exists());
    assert!(!f.inspect("2.35.0", false).0);
}

#[test]
fn expired_confirmation_is_local_revision_bound_and_never_bypasses_a_veto() {
    for blocked in [true, false] {
        let mut f = Fixture::new();
        f.localize();
        f.upgrade("2.39.0");
        let channel = TestChannel::new(&mut f.coord);
        f.feed = channel.seed_expired(&f.coord, blocked);
        assert!(!f.inspect("2.39.0", false).0);
        assert!(crate::compatibility::confirm_expired_recovery(&f.coord, 2).is_err());
        f.feed = crate::compatibility::confirm_expired_recovery(&f.coord, 1)
            .unwrap()
            .feed;
        let (changed, status) = f.inspect("2.39.0", false);
        assert_eq!(changed, !blocked, "{status:?}");
        assert_eq!(
            status.localization,
            if blocked { "blocked" } else { "restored" }
        );
        f.feed = crate::compatibility_feed::load(&f.coord);
        f.upgrade("2.40.0");
        assert!(!f.inspect("2.40.0", false).0);
        assert!(f.feed.expired && !f.feed.confirmed_expiry);
    }
}

#[test]
fn healthy_replacements_restore_once_only_for_the_approved_physical_build() {
    let mut f = Fixture::new();
    f.localize();
    for version in ["2.35.0", "2.35.0", "2.38.0"] {
        f.upgrade(version);
        let original = fs::read(&f.target.primary_asar).unwrap();
        if version == "2.35.0" {
            assert!(!f.inspect(version, false).0);
            f.coord.authorize_reinstall_recovery(&f.target).unwrap();
            assert!(!f.inspect(version, true).0);
            assert_eq!(fs::read(&f.target.primary_asar).unwrap(), original);
        }
        assert!(f.inspect(version, false).0);
        assert!(!f.inspect(version, false).0);
        let restored = f.coord.inspect_baseline(&f.target, &Signed).unwrap();
        assert_eq!(restored.app_version, version);
        assert_eq!(restored.state, InstallBaselineState::PatchedByCca);
    }
    f.upgrade("2.34.0");
    f.coord.authorize_reinstall_recovery(&f.target).unwrap();
    f.upgrade("2.33.0");
    assert!(!f.inspect("2.33.0", false).0);
}

#[cfg(windows)]
#[test]
fn probe_cache_changes_with_unpacked_bytes_and_channel_freshness() {
    let mut f = Fixture::new();
    let inspect = |f: &mut Fixture| {
        assert!(!f.inspect("2.38.0", false).0);
        f.state
            .probes
            .get(&(
                TargetApp::Antigravity,
                tx_engine::canonical_install_root_id(&f.target.install_root)
                    .unwrap()
                    .1,
            ))
            .unwrap()
            .0
            .clone()
    };
    let original = inspect(&mut f);
    assert_eq!(original, inspect(&mut f));
    let sidecar = f.target.primary_asar.with_file_name("app.asar.unpacked");
    fs::create_dir_all(&sidecar).unwrap();
    fs::write(sidecar.join("addon.node"), b"native-one").unwrap();
    let first = inspect(&mut f);
    assert_ne!(original, first);
    fs::write(sidecar.join("addon.node"), b"native-two").unwrap();
    let second = inspect(&mut f);
    assert_ne!(first, second);
    f.feed.expired = true;
    assert_ne!(second, inspect(&mut f));
}

#[test]
fn prefixed_application_versions_keep_recovery_and_reinstall_authorization_bound() {
    let mut f = Fixture::new();
    f.localize();
    f.upgrade("v2.41.1");
    let (changed, status) = f.inspect("2.41.1", false);
    assert!(changed, "{status:?}");
    assert_eq!(status.localization, "restored");
    let applied = fs::read(&f.target.primary_asar).unwrap();
    f.upgrade("v2.41.1");
    assert!(!f.inspect("2.41.1", false).0);
    f.coord.authorize_reinstall_recovery(&f.target).unwrap();
    assert!(f.inspect("2.41.1", false).0);
    assert_eq!(fs::read(&f.target.primary_asar).unwrap(), applied);
    assert!(!f.inspect("2.41.1", false).0);
}

#[cfg(windows)]
#[test]
fn same_version_language_recovery_does_not_report_an_absent_plugin() {
    let mut f = Fixture::new();
    f.localize();
    f.install();
    f.upgrade("2.38.0");
    let channel = TestChannel::new(&mut f.coord);
    f.feed = channel.with_rules(
        &f.coord,
        5,
        serde_json::json!([
            {"app":"antigravity","plugin":false}
        ]),
    );
    f.coord.authorize_reinstall_recovery(&f.target).unwrap();
    let (changed, report) = f.inspect("2.38.0", false);
    assert!(changed, "{report:?}");
    assert_eq!(report.plugin, "blocked");
    assert_eq!(report.localization, "restored");
    let key = preferences::key(&f.coord, &f.target).unwrap();
    assert!(preferences::read::<Intent>(&key).unwrap().plugin.is_some());
    let id = tx_engine::canonical_install_root_id(&f.target.install_root)
        .unwrap()
        .1;
    let path = key
        .parent()
        .unwrap()
        .join("receipts")
        .join(format!("antigravity-{id}.json"));
    let receipt =
        || serde_json::from_slice::<serde_json::Value>(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(receipt()["pluginRevision"], serde_json::Value::Null);
    f.feed = channel.with_rules(&f.coord, 6, serde_json::json!([]));
    assert!(f.inspect("2.38.0", false).0);
    assert_eq!(receipt()["pluginRevision"], 1);
    assert_eq!(
        adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar).unwrap(),
        (true, true)
    );
}

#[test]
fn separate_replacement_uses_the_selected_prior_physical_intent_only_after_health() {
    let mut f = Fixture::new();
    let prior = f.target.install_root.with_file_name("prior-build");
    let key = preferences::root_key(&f.coord, &f.target.app, &prior).unwrap();
    preferences::update(&key, |intent: &mut Intent| {
        intent.language = Some(Language {
            version: "2.43.0".into(),
            locale: PackLocale::ZhCn,
            brand: BrandTitleMode::Hidden,
            patch_config: false,
            manifest: None,
        });
    })
    .unwrap();
    assert!(!f.inspect("2.38.0", false).0);
    f.coord
        .authorize_reinstall_recovery_from_root(&f.target, &prior)
        .unwrap();
    let health = f
        .coord
        .shared_state
        .base_dir()
        .join("installation-health/antigravity.json");
    fs::create_dir_all(health.parent().unwrap()).unwrap();
    fs::write(&health, b"pending").unwrap();
    assert!(!f.inspect("2.38.0", false).0);
    fs::remove_file(health).unwrap();
    assert!(f.inspect("2.38.0", false).0);
    let local = preferences::key(&f.coord, &f.target).unwrap();
    assert_ne!(local, key);
    assert_eq!(
        preferences::read::<Intent>(&key)
            .unwrap()
            .language
            .unwrap()
            .version,
        "2.43.0"
    );
    assert_eq!(
        preferences::read::<Intent>(&local)
            .unwrap()
            .language
            .unwrap()
            .version,
        "2.38.0"
    );
}

#[cfg(windows)]
#[test]
fn config_plugin_does_not_auto_install_during_health_or_expired_policy_review() {
    let mut f = Fixture::new();
    let Some(RecoveryPlugin::Antigravity(config)) = Host(&f.coord)
        .recovery_plugin(TargetApp::Antigravity, None)
        .unwrap()
    else {
        panic!("fixture config")
    };
    let action = |f: &Fixture| {
        f.coord
            .inspect_config_plugin(&f.target.primary_asar, ExpectedPlugin::Antigravity(&config))
            .unwrap()
    };
    assert_eq!(action(&f), ConfigPluginAction::Install);
    let health = f
        .coord
        .shared_state
        .base_dir()
        .join("installation-health/antigravity.json");
    fs::create_dir_all(health.parent().unwrap()).unwrap();
    fs::write(&health, b"pending").unwrap();
    assert_eq!(action(&f), ConfigPluginAction::Blocked);
    fs::remove_file(health).unwrap();
    let channel = TestChannel::new(&mut f.coord);
    channel.seed_fixture(&f.coord,&serde_json::json!({
        "schemaVersion":1,"flavorId":"test","revision":1,"expiresAt":"2020-01-01T00:00:00Z","rules":[]
    }));
    assert_eq!(action(&f), ConfigPluginAction::Blocked);
    assert!(!channel.directory(&f.coord).join("veto_floor.json").exists());
    // This restriction is specific to silent installation. The normal
    // manual operation still checks all negative policy rules itself.
    f.install();
}

#[cfg(windows)]
#[test]
fn native_plugin_probe_rechecks_readonly_when_only_the_pinned_module_changes() {
    struct Bound(RecoveryPlugin);
    impl PluginHost for Bound {
        fn enabled(&self, app: TargetApp) -> bool {
            app == TargetApp::Antigravity
        }
        fn recovery_plugin(
            &self,
            _: TargetApp,
            _addon: Option<&'static [u8]>,
        ) -> Result<Option<RecoveryPlugin>, WorkbenchError> {
            Ok(Some(self.0.clone()))
        }
        fn prepare_recovery(&self, _: TargetApp, _: &Path) -> Result<(), WorkbenchError> {
            panic!("read-only")
        }
        fn finish_recovery(&self, _: TargetApp) {
            panic!("read-only")
        }
        fn install(&self, _: TargetApp, _: &Path) -> Result<(), WorkbenchError> {
            panic!("read-only")
        }
    }
    let mut f = Fixture::new();
    let digest = tx_engine::sha256_hex(b"native-fixture");
    let file = f
        .coord
        .shared_state
        .base_dir()
        .join("portal-native")
        .join(format!("portal-{digest}.node"));
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, b"native-fixture").unwrap();
    let Some(RecoveryPlugin::Antigravity(mut config)) = Host(&f.coord)
        .recovery_plugin(TargetApp::Antigravity, None)
        .unwrap()
    else {
        panic!("profile")
    };
    config.balance_helper = Some((
        file.to_string_lossy().trim_start_matches(r"\\?\").into(),
        digest,
    ));
    f.coord
        .apply_antigravity_portal_config(
            &f.target.primary_asar,
            (*config).clone(),
            &Processes(false),
        )
        .unwrap();
    preferences::settings(&f.coord, Some(false), None).unwrap();
    let original = fs::read(&f.target.primary_asar).unwrap();
    let mut inspect = || {
        f.inspect_with("2.38.0", false, |_| {
            Bound(RecoveryPlugin::Antigravity(config.clone()))
        })
    };
    assert_eq!(inspect().1.plugin, "installed");
    fs::remove_file(&file).unwrap();
    assert_eq!(inspect().1.plugin, "outdated");
    assert!(!file.exists());
    fs::write(&file, b"wrong-binary").unwrap();
    assert_eq!(inspect().1.plugin, "outdated");
    fs::write(&file, b"native-fixture").unwrap();
    assert_eq!(inspect().1.plugin, "installed");
    assert_eq!(fs::read(&f.target.primary_asar).unwrap(), original);
}

#[cfg(windows)]
#[test]
fn installed_plugin_with_a_newer_recorded_revision_never_downgrades() {
    let mut f = Fixture::new();
    f.install();
    let key = preferences::key(&f.coord, &f.target).unwrap();
    preferences::update(&key, |intent: &mut Intent| {
        intent.plugin.as_mut().unwrap().revision = 8
    })
    .unwrap();
    let (changed, status) = f.inspect("2.38.0", false);
    assert!(!changed);
    assert_eq!(status.plugin, "blocked");
    f.upgrade("2.41.0");
    assert!(!f.inspect("2.41.0", false).0);
}

#[test]
fn mismatched_downgraded_untrusted_and_blocked_clients_are_untouched() {
    let mut f = Fixture::new();
    f.localize();
    f.upgrade("2.35.0");
    assert!(!f.inspect("2.35.0", false).0);
    f.upgrade("2.40.0");
    assert!(!f.inspect("2.41.0", false).0);
    f.feed.revision = 0;
    assert_eq!(f.inspect("2.40.0", false).1.localization, "deferred");
    f.feed.revision = 10;
    f.feed.rules.push(
        serde_json::from_str(r#"{"app":"antigravity","version":"2.40.0","localization":false}"#)
            .unwrap(),
    );
    assert_eq!(f.inspect("2.40.0", false).1.localization, "blocked");
    f.feed = crate::compatibility_feed::load(&f.coord);
    f.coord.signature_verifiers = SignatureVerifierRegistry::conservative();
    assert_eq!(f.inspect("2.40.0", false).1.localization, "deferred");
    assert_eq!(
        fs::read(&f.target.primary_asar).unwrap(),
        fixture::antigravity_asar("2.40.0")
    );
}

#[test]
fn cold_scan_and_language_probe_leave_analysis_cache_absent() {
    use asar_core::fixture::AsarFixtureBuilder;
    // The production cache is installed once per process. Isolate it from
    // every other test's concurrent transactions and reuse the normal planner.
    const CHILD: &str = "CCA_TEST_ANALYSIS_PROBE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "cold_scan_and_language_probe_leave_analysis_cache_absent",
                "--test-threads=1",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let mut f = Fixture::fresh();
    let cache = f.coord.shared_state.base_dir().join("js-analysis-cache");
    assert!(crate::configure_analysis_cache(&cache));
    assert!(!cache.exists());
    let mut previewed = false;
    crate::scan::scan_all_apps_with_preview(&f.coord, false, |_| previewed = true).unwrap();
    assert!(previewed);
    assert!(!cache.exists());
    let channel = TestChannel::new(&mut f.coord);
    f.feed = channel.with_rules(
        &f.coord,
        1,
        serde_json::json!([{"app":"claude","localization":true,"plugin":false}]),
    );
    let root = f.target.install_root.with_file_name("Claude");
    let primary = root.join("resources/app.asar");
    let secondary = root.join("resources/ion-dist.asar");
    AsarFixtureBuilder::new()
        .with_package_version("claude", "18.35363.3")
        .add_text(
            "dist/main.js",
            format!(
                r#"const tray=[{{label:"Quit Claude"}}]; /*{}*/"#,
                " ".repeat(1024 * 1024)
            ),
        )
        .write_to_disk(&primary)
        .unwrap();
    AsarFixtureBuilder::new()
        .add_text("i18n/dynamic/en-US.json", r#"{"abc1234567":"Try again"}"#)
        .write_to_disk(&secondary)
        .unwrap();
    let target = InstallTargetFiles {
        app: "claude".into(),
        install_root: root,
        primary_asar: primary,
        secondary_asar: Some(secondary),
        exe_path: None,
        explicit_app_version: None,
    };
    f.coord.path_guard.allow_root(&target.install_root).unwrap();
    f.coord
        .path_guard
        .register_writable_installation(target.clone())
        .unwrap();
    let baseline = f.coord.inspect_baseline(&target, &Signed).unwrap();
    let inputs = probe::Inputs::read(&f.coord, &target, &baseline).unwrap();
    let pack = i18n_pack::builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();
    let before = i18n_pack::js_patch::analysis_cache_stats();
    inputs
        .probe_localization(&pack, BrandTitleMode::English)
        .unwrap();
    let after = i18n_pack::js_patch::analysis_cache_stats();
    assert!(after.graph_misses > before.graph_misses && after.module_misses > before.module_misses);
    assert!(!cache.exists());
    let run = Run {
        coordinator: &f.coord,
        process: &Processes(false),
        plugins: &Host(&f.coord),
        feed: &f.feed,
        settings: preferences::settings(&f.coord, None, None).unwrap(),
    };
    let language = Language {
        version: "18.35363.2".into(),
        locale: PackLocale::ZhCn,
        brand: BrandTitleMode::English,
        patch_config: false,
        manifest: None,
    };
    run.localize(&target, TargetApp::Claude, &language).unwrap();
    assert!(cache.join("cache.lock").is_file());
    assert!(
        fs::read_dir(cache)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "bin"))
            .count()
            >= 2
    );
}

#[test]
fn claude_partial_catalog_notice_survives_automatic_locale_recovery() {
    use asar_core::fixture::AsarFixtureBuilder;
    let mut f = Fixture::fresh();
    let channel = TestChannel::new(&mut f.coord);
    f.feed = channel.with_rules(
        &f.coord,
        1,
        serde_json::json!([{"app":"claude","localization":true,"plugin":false}]),
    );
    let root = f.target.install_root.with_file_name("Claude");
    let primary = root.join("resources/app.asar");
    let secondary = root.join("resources/ion-dist.asar");
    let mut app = AsarFixtureBuilder::new();
    app.with_package_version("claude", "18.35363.3")
        .add_text("dist/main.js", r#"const tray=[{label:"Quit Claude"}];"#);
    app.write_to_disk(&primary).unwrap();
    let mut ion = AsarFixtureBuilder::new();
    ion.add_text("i18n/dynamic/en-US.json", r#"{"abc1234567":"Try again"}"#);
    ion.write_to_disk(&secondary).unwrap();
    let target = InstallTargetFiles {
        app: "claude".into(),
        install_root: root,
        primary_asar: primary,
        secondary_asar: Some(secondary),
        exe_path: None,
        explicit_app_version: None,
    };
    f.coord.path_guard.allow_root(&target.install_root).unwrap();
    f.coord
        .path_guard
        .register_writable_installation(target.clone())
        .unwrap();
    let run = Run {
        coordinator: &f.coord,
        process: &Processes(false),
        plugins: &Host(&f.coord),
        feed: &f.feed,
        settings: preferences::settings(&f.coord, None, None).unwrap(),
    };
    let language = Language {
        version: "18.35363.2".into(),
        locale: PackLocale::ZhCn,
        brand: BrandTitleMode::English,
        patch_config: false,
        manifest: None,
    };
    let notice = run
        .localize(&target, TargetApp::Claude, &language)
        .unwrap()
        .unwrap();
    assert!(
        notice.contains("部分汉化") && notice.contains("主词库"),
        "{notice}"
    );
}

#[test]
fn same_version_fuse_change_blocks_archive_before_writes_and_invalidates_probe() {
    let mut f = Fixture::fresh();
    let path = f.target.primary_asar.clone();
    let before = fs::read(&path).unwrap();
    let (changed, initial) = f.inspect("2.38.0", false);
    assert!(!changed);
    assert_eq!(initial.localization, "available");
    let exe = f.target.install_root.join("Antigravity.exe");
    fs::write(&exe, b"dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX\x01\x0500001").unwrap();
    let (changed, unsafe_build) = f.inspect("2.38.0", false);
    assert!(!changed);
    assert_eq!(unsafe_build.localization, "unsupported");
    assert!(f
        .coord
        .execute_guarded_antigravity_localize(
            &f.target,
            &AntigravityLocalizeOptions::default(),
            &tx_engine::next_tx_id("test"),
            &Signed,
            &Processes(false)
        )
        .is_err());
    assert_eq!(fs::read(path).unwrap(), before);
    assert!(!preferences::key(&f.coord, &f.target).unwrap().exists());
    fs::write(&exe, b"dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX\x01\x0500000").unwrap();
    assert_eq!(f.inspect("2.38.0", false).1.localization, "available");
}

#[test]
fn changed_core_with_bytecode_or_bad_javascript_cannot_enter_patch_transaction() {
    for (bytecode, code) in [(true, "let x=1;"), (false, "function {")] {
        let f = Fixture::fresh();
        let mut builder = asar_core::fixture::AsarFixtureBuilder::new();
        builder
            .with_package_version("antigravity", "200.82.170")
            .add_file("main.cjs", b"let x=0;".to_vec());
        if bytecode {
            builder.add_file("main.jsc", b"cached".to_vec());
        }
        builder.write_to_disk(&f.target.primary_asar).unwrap();
        let mut spec = asar_core::AsarPatchSpec::new();
        spec.replace("main.cjs", code.as_bytes().to_vec());
        let before = fs::read(&f.target.primary_asar).unwrap();
        let result = f.coord.execute_guarded_archives(
            &f.target,
            &spec,
            None,
            &[],
            &tx_engine::next_tx_id("test"),
            "test",
            &Signed,
            &Processes(false),
        );
        assert!(result.is_err());
        assert_eq!(fs::read(&f.target.primary_asar).unwrap(), before);
    }
}

#[test]
fn level_zero_requires_fresh_archive_evidence_and_unknown_versions_are_unbounded() {
    let mut f = Fixture::fresh();
    f.upgrade("301.7.940");
    let before = fs::read(&f.target.primary_asar).unwrap();
    let digest = tx_engine::sha256_hex(&before);
    let proof = |f: &mut Fixture| {
        let (changed, status) = f.inspect("301.7.940", false);
        assert!(!changed);
        status.probe_level.unwrap()
    };
    assert_eq!(proof(&mut f), "L1");
    f.feed.revision = 11;
    f.feed.rules.push(
        serde_json::from_value(
            serde_json::json!({"app":"antigravity","version":"301.7.940","verified":true}),
        )
        .unwrap(),
    );
    assert_eq!(proof(&mut f), "L1");
    f.feed.rules[0].asar_sha256 = Some(digest);
    f.feed.rules[0].platform = Some(crate::installer_trust::host_platform());
    assert_eq!(proof(&mut f), "L0");
    f.feed.expired = true;
    assert_eq!(proof(&mut f), "L1");
    f.feed.rules[0].localization = false;
    f.feed.rules[0].plugin = false;
    assert_eq!(proof(&mut f), "blocked");
    assert_eq!(fs::read(&f.target.primary_asar).unwrap(), before);
    assert!(!preferences::key(&f.coord, &f.target).unwrap().exists());
}

#[test]
fn optional_menu_bytecode_is_reported_without_persisting_a_default_language_or_untrusted_path() {
    let mut f = Fixture::fresh();
    let path = &f.target.primary_asar;
    let bytes = fs::read(path).unwrap();
    let mut spec = asar_core::AsarPatchSpec::new();
    spec.insert("dist/desktopHost/main.js", b"// desktop".to_vec())
        .insert("dist/mcpAppViews.js", b"// views".to_vec())
        .insert("dist/menu.js", b"const m={label:'New Window'};".to_vec())
        .insert("dist/menu.jsc", b"cached".to_vec());
    let initial = asar_core::patch_asar_with_spec(bytes, &spec).unwrap().bytes;
    fs::write(path, &initial).unwrap();
    let before = asar_core::fixture::snapshot_dir_sha256(f._temp.path(), false).unwrap();
    let (changed, result) = f.inspect("2.38.0", false);
    assert!(!changed);
    assert_eq!(result.probe_level.as_deref(), Some("L2"), "{result:?}");
    assert_eq!(
        result.skipped_enhancements.unwrap(),
        vec!["原生菜单（存在编译字节码）"]
    );
    assert_eq!(
        asar_core::fixture::snapshot_dir_sha256(f._temp.path(), false).unwrap(),
        before
    );
    let (changed, again) = f.inspect("2.38.0", false);
    assert!(!changed);
    assert_eq!(again.probe_level.as_deref(), Some("L2"));
    assert_eq!(
        asar_core::fixture::snapshot_dir_sha256(f._temp.path(), false).unwrap(),
        before
    );
}

#[test]
fn a_localized_sri_script_can_share_its_entry_with_a_portal_without_a_second_rehash() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let mut f = Fixture::fresh();
    let archive = &f.target.primary_asar;
    let input = fs::read(archive).unwrap();
    let old = asar_core::open_header(archive)
        .unwrap()
        .read_entry_bytes("dist/preload.js")
        .unwrap();
    let sri = STANDARD.encode(ring::digest::digest(&ring::digest::SHA256, &old));
    let html = format!(r#"<script src="/dist/preload.js" integrity="sha256-{sri}"></script>"#);
    let mut spec = asar_core::AsarPatchSpec::new();
    spec.insert("index.html", html.into_bytes());
    let initial = asar_core::patch_asar_with_spec(input, &spec).unwrap().bytes;
    fs::write(archive, &initial).unwrap();
    let host = Host(&f.coord);
    let plugin = host
        .recovery_plugin(TargetApp::Antigravity, None)
        .unwrap()
        .unwrap();
    let baseline = f.coord.inspect_baseline(&f.target, &Signed).unwrap();
    let inputs = probe::Inputs::read(&f.coord, &f.target, &baseline).unwrap();
    let (pack, brand) = probe::pack(&f.coord, TargetApp::Antigravity, &Intent::default()).unwrap();
    let (language, _) = inputs.probe_localization(&pack, brand).unwrap();
    inputs
        .probe_plugin(plugin.expected(), Some(&language))
        .unwrap();
    assert_eq!(fs::read(archive).unwrap(), initial);
    f.localize();
    let updated = asar_core::open_header(&f.target.primary_asar).unwrap();
    let changed = updated.read_entry_bytes("dist/preload.js").unwrap();
    let final_hash = STANDARD.encode(ring::digest::digest(&ring::digest::SHA256, &changed));
    assert!(updated
        .read_entry_utf8("index.html")
        .unwrap()
        .contains(&final_hash));
    assert_ne!(sri, final_hash);
    let (changed, report) = f.inspect("2.38.0", false);
    assert!(!changed);
    assert_eq!(report.localization, "installed");
}

#[cfg(windows)]
#[test]
fn switched_fuse_blocks_repacking_a_retained_plugin_but_keeps_exact_restore_available() {
    let f = Fixture::fresh();
    let path = &f.target.primary_asar;
    let original = fs::read(path).unwrap();
    f.localize();
    f.install();
    let combined = fs::read(path).unwrap();
    fs::write(
        f.target.install_root.join("Antigravity.exe"),
        b"dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX\x01\x0500001",
    )
    .unwrap();
    assert!(f
        .coord
        .disable_client_language(TargetApp::Antigravity, path, &Processes(false))
        .is_err());
    assert_eq!(fs::read(path).unwrap(), combined);
    f.coord
        .execute_guarded_restore(
            &f.target,
            &[],
            &tx_engine::next_tx_id("test"),
            &Signed,
            &Processes(false),
        )
        .unwrap();
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn same_version_without_a_core_entry_or_with_a_shadowed_core_never_records_success() {
    let mut f = Fixture::fresh();
    let path = f.target.primary_asar.clone();
    let original = fs::read(&path).unwrap();
    let mut missing = asar_core::fixture::AsarFixtureBuilder::new();
    missing
        .with_package_version("antigravity", "2.38.0")
        .add_text("dist/elsewhere.js", "const label='New Window';");
    let mut spec = asar_core::AsarPatchSpec::new();
    spec.insert("dist/preload.jsc", b"opaque".to_vec());
    let shadowed = asar_core::patch_asar_with_spec(original.clone(), &spec)
        .unwrap()
        .bytes;
    for input in [missing.build_bytes().unwrap().0, shadowed] {
        fs::write(&path, input).unwrap();
        let before = asar_core::fixture::snapshot_dir_sha256(f._temp.path(), false).unwrap();
        let client = Client {
            app: TargetApp::Antigravity,
            version: Some("2.38.0"),
            kind: "native",
            path: path.to_str(),
            localized: false,
            backed: false,
            marked: false,
        };
        let mut status = ClientCompatibility {
            app: "antigravity".into(),
            instance_id: None,
            version: Some("2.38.0".into()),
            preferred_locale: None,
            match_kind: "unknown".into(),
            probe_level: None,
            skipped_enhancements: None,
            localization: "unknown".into(),
            plugin: "unknown".into(),
            plugin_revision: 0,
            message: None,
        };
        let run = Run {
            coordinator: &f.coord,
            process: &Processes(false),
            plugins: &Host(&f.coord),
            feed: &f.feed,
            settings: Settings::default(),
        };
        assert!(!f
            .state
            .check_client(&run, &client, &path, &mut status)
            .unwrap());
        assert_eq!(status.probe_level.as_deref(), Some("unsupported"));
        assert_eq!(status.localization, "unsupported");
        assert_eq!(
            asar_core::fixture::snapshot_dir_sha256(f._temp.path(), false).unwrap(),
            before
        );
    }
    fs::write(path, original).unwrap();
    assert_eq!(
        f.inspect("2.38.0", false).1.probe_level.as_deref(),
        Some("L1")
    );
}

#[test]
fn dependency_inventory_cannot_downgrade_an_untouched_script_or_leak_its_name() {
    let mut skipped = vec![
        "app.asar/compile-cache/index.pre.js.x64.jsc:unreadable".into(),
        "app.asar/compile-cache/main.jsc:size_budget_exceeded".into(),
        "app.asar/resources/bundled-skills/usage.skill:unreadable".into(),
        "app.asar/node_modules/plugin.node:unpacked".into(),
        "ion-dist.asar/images/movie.mov:unreadable".into(),
    ];
    assert!(summarize_skips(&skipped).is_empty());
    skipped.push("model_hooks:bytecode".into());
    skipped.push("i18n-unavailable:i18n/en-US.json".into());
    skipped.push("用量菜单的译文参数不完整，保留原版".into());
    let labels = summarize_skips(&skipped);
    assert_eq!(labels.len(), 3);
    for item in ["模型选择（存在编译字节码）", "部分界面译文", "用量菜单"] {
        assert!(labels.iter().any(|s| s == item));
    }
}

#[cfg(windows)]
#[test]
fn agy_review_plugin_failure_does_not_change_language_level_or_allow_install() {
    let mut f = Fixture::fresh();
    let input = fs::read(&f.target.primary_asar).unwrap();
    let mut spec = asar_core::AsarPatchSpec::new();
    spec.replace(
        "dist/languageServer.js",
        b"export const newer = true;".to_vec(),
    );
    fs::write(
        &f.target.primary_asar,
        asar_core::patch_asar_with_spec(input, &spec).unwrap().bytes,
    )
    .unwrap();
    let (changed, status) = f.inspect("2.38.0", false);
    assert!(!changed);
    assert_eq!(status.localization, "available");
    assert_eq!(status.plugin, "unsupported");
    assert_eq!(status.probe_level.as_deref(), Some("L1"));
}

#[test]
fn agy_review_cache_keeps_distinct_physical_installs() {
    let mut a = Fixture::fresh();
    let mut b = Fixture::fresh();
    a.inspect("2.38.0", false);
    std::mem::swap(&mut a.state, &mut b.state);
    b.inspect("2.38.0", false);
    assert_eq!(b.state.probes.len(), 2);
    let id = tx_engine::canonical_install_root_id(&a.target.install_root)
        .unwrap()
        .1;
    let key = (TargetApp::Antigravity, id);
    let stamp = b.state.probes[&key].0.clone();
    std::mem::swap(&mut a.state, &mut b.state);
    a.inspect("2.38.0", false);
    assert_eq!(a.state.probes.len(), 2);
    assert_eq!(a.state.probes[&key].0, stamp);
    a.upgrade("2.40.0");
    a.inspect("2.40.0", false);
    assert_ne!(a.state.probes[&key].0, stamp);
}

#[test]
fn agy_review_cross_archive_csp_blocks_before_backup_or_publication() {
    use asar_core::fixture::{build_synthetic_electron_exe, AsarFixtureBuilder};
    use base64::{engine::general_purpose::STANDARD, Engine};
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let root = base.join("Claude");
    fs::create_dir_all(root.join("resources")).unwrap();
    let primary = root.join("resources/app.asar");
    let secondary = root.join("resources/ion-dist.asar");
    let exe = root.join("Claude.exe");
    let body = "const locales=['en-US','de-DE'];";
    let digest = STANDARD.encode(ring::digest::digest(&ring::digest::SHA256, body.as_bytes()));
    let app = AsarFixtureBuilder::new()
        .with_package_version("claude", "88.0.0")
        .add_text(
            "headers.cjs",
            format!("headers('Content-Security-Policy', \"script-src 'sha256-{digest}'\");"),
        )
        .write_to_disk(&primary)
        .unwrap();
    let ion = AsarFixtureBuilder::new()
        .add_text("index.html", format!("<script>{body}</script>"))
        .write_to_disk(&secondary)
        .unwrap();
    fs::write(
        &exe,
        build_synthetic_electron_exe(&[("app.asar", &app), ("ion-dist.asar", &ion)]),
    )
    .unwrap();
    let target = InstallTargetFiles {
        app: "claude".into(),
        install_root: root.clone(),
        primary_asar: primary,
        secondary_asar: Some(secondary),
        exe_path: Some(exe),
        explicit_app_version: None,
    };
    let guard = PathGuard::empty();
    guard.allow_root(&base).unwrap();
    guard
        .register_writable_installation(target.clone())
        .unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("state")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "test",
    );
    let mut spec = asar_core::AsarPatchSpec::new();
    spec.replace(
        "index.html",
        format!("<script>{}</script>", body.replace("de-DE", "zh-HK")).into_bytes(),
    );
    let before = asar_core::fixture::snapshot_dir_sha256(&root, false).unwrap();
    let baseline = coord.inspect_baseline(&target, &Signed).unwrap();
    let inputs = probe::Inputs::read(&coord, &target, &baseline).unwrap();
    let pack = i18n_pack::builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();
    let err = inputs
        .probe_localization(&pack, BrandTitleMode::English)
        .err()
        .unwrap();
    assert!(err.message.contains("完整性"), "{err:?}");
    let result = coord.execute_guarded_archives(
        &target,
        &asar_core::AsarPatchSpec::new(),
        Some(&spec),
        &[],
        &tx_engine::next_tx_id("review"),
        "fixture",
        &Signed,
        &Processes(false),
    );
    assert!(result.is_err());
    assert_eq!(
        asar_core::fixture::snapshot_dir_sha256(&root, false).unwrap(),
        before
    );
    assert!(coord
        .inspect_baseline(&target, &Signed)
        .unwrap()
        .active_backup
        .is_none());
}

#[cfg(windows)]
fn reviewed_replacement(version: &str, language: bool) -> (Fixture, TestChannel, PathBuf) {
    let mut f = Fixture::new();
    f.localize();
    f.install();
    f.upgrade(version);
    let channel = TestChannel::new(&mut f.coord);
    f.feed = channel.with_rules(
        &f.coord,
        5,
        serde_json::json!([
            {"app":"antigravity","localization":language,"plugin":!language}
        ]),
    );
    f.coord.authorize_reinstall_recovery(&f.target).unwrap();
    let key = preferences::key(&f.coord, &f.target).unwrap();
    (f, channel, key)
}

#[cfg(windows)]
fn rescan(f: &Fixture) -> AllAppsScanReport {
    let empty = serde_json::json!({
        "detected":false,"installKind":"not-found","hasBackup":false,"cliDetected":false,
        "portableRecommended":false,"hasStaleApiKeyHelper":false,"cacheDirsFound":0,"notes":[]
    });
    crate::scan::scan_results(
        &f.coord,
        false,
        serde_json::from_value(empty.clone()).unwrap(),
        serde_json::from_value(empty).unwrap(),
        serde_json::from_value(serde_json::json!({
           "detected":true,"installKind":"windows-user","installRoot":f.target.install_root,
           "asarPath":f.target.primary_asar,"hasBackup":false,"cacheDirsFound":0,"notes":[]
        }))
        .unwrap(),
        |_| {},
    )
    .unwrap()
}

#[cfg(windows)]
#[test]
fn removing_an_absent_portal_preserves_pending_language_without_publishing_it() {
    let f = Fixture::new();
    f.coord.remember_compatibility(
        &f.target,
        Change::Language {
            locale: PackLocale::ZhCn,
            brand: BrandTitleMode::English,
            patch_config: false,
            signed: false,
        },
    );
    let key = preferences::key(&f.coord, &f.target).unwrap();
    let desired = preferences::read::<Intent>(&key).unwrap().language;
    assert!(desired.is_some());
    let id = tx_engine::canonical_install_root_id(&f.target.install_root)
        .unwrap()
        .1;
    let receipt = key
        .parent()
        .unwrap()
        .join("receipts")
        .join(format!("antigravity-{id}.json"));
    let result = f
        .coord
        .remove_antigravity_in_process_portal(&f.target.primary_asar, &Processes(false))
        .unwrap();
    assert!(result.already_clean && !result.preserved_localization);
    assert_eq!(preferences::read::<Intent>(&key).unwrap().language, desired);
    let applied: serde_json::Value = serde_json::from_slice(&fs::read(receipt).unwrap()).unwrap();
    assert!(applied["language"].is_null() && applied["pluginRevision"].is_null());
    assert_eq!(
        fs::read(&f.target.primary_asar).unwrap(),
        fixture::antigravity_asar("2.38.0")
    );
}

#[cfg(windows)]
#[test]
fn chain_receipt_loss_does_not_turn_a_pending_choice_into_live_translation() {
    for failure in ["missing", "malformed", "stale", "write"] {
        let (mut f, _channel, key) = reviewed_replacement("2.38.0", false);
        let id = tx_engine::canonical_install_root_id(&f.target.install_root)
            .unwrap()
            .1;
        let path = key
            .parent()
            .unwrap()
            .join("receipts")
            .join(format!("antigravity-{id}.json"));
        let prior = fs::read(&path).unwrap();
        let desired = preferences::read::<Intent>(&key).unwrap();
        if failure == "write" {
            fs::rename(&path, path.with_extension("old")).unwrap();
            fs::create_dir(&path).unwrap();
        }
        let (changed, status) = f.inspect("2.38.0", false);
        assert!(changed, "{status:?}");
        assert_eq!(status.localization, "blocked");
        assert_eq!(status.plugin, "restored");
        match failure {
            "stale" => fs::write(&path, prior).unwrap(),
            "malformed" => fs::write(&path, b"{").unwrap(),
            "missing" => fs::remove_file(&path).unwrap(),
            _ => {}
        }
        let state = || {
            asar_core::fixture::snapshot_dir_sha256(f.coord.shared_state.base_dir(), false).unwrap()
        };
        let before = state();
        let scan = rescan(&f);
        assert!(
            scan.antigravity.has_backup && scan.antigravity.portal_installed,
            "{:?}",
            scan.antigravity
        );
        assert_eq!(state(), before);
        assert_eq!(
            adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar).unwrap(),
            (true, false)
        );
        let removed = f
            .coord
            .remove_antigravity_in_process_portal(&f.target.primary_asar, &Processes(false))
            .unwrap();
        let after =
            adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar).unwrap();
        assert_eq!(
            (
                scan.antigravity.localized,
                removed.preserved_localization,
                after
            ),
            (false, false, (false, false)),
            "{failure}"
        );
        assert_eq!(
            fs::read(&f.target.primary_asar).unwrap(),
            fixture::antigravity_asar("2.38.0")
        );
        assert_eq!(
            preferences::read::<Intent>(&key).unwrap().language,
            desired.language
        );
    }
}

#[cfg(windows)]
#[test]
fn chain_partial_reinstall_restarts_from_either_committed_layer() {
    for (version, language) in [("2.38.0", false), ("2.35.0", true), ("2.35.0", false)] {
        let (mut f, channel, key) = reviewed_replacement(version, language);
        let path = key.with_extension("reinstall.json");
        let original = fs::read(&path).unwrap();
        let (changed, status) = f.inspect(version, false);
        assert!(changed, "{status:?}");
        assert_eq!(
            adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar).unwrap(),
            (!language, language)
        );
        fs::write(&path, &original).unwrap();
        f.feed = channel.with_rules(&f.coord, 6, serde_json::json!([]));
        for expected in [true, false] {
            f.state = RunState::default();
            let (changed, status) = f.inspect(version, false);
            assert_eq!(changed, expected, "{status:?}");
            assert_eq!(
                adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar)
                    .unwrap(),
                (true, true)
            );
        }
    }
}

#[cfg(windows)]
#[test]
fn chain_same_version_replacement_after_commit_never_inherits_approval() {
    struct Swap<'a>(Host<'a>, &'static str);
    impl PluginHost for Swap<'_> {
        fn enabled(&self, app: TargetApp) -> bool {
            self.0.enabled(app)
        }
        fn recovery_plugin(
            &self,
            app: TargetApp,
            addon: Option<&'static [u8]>,
        ) -> Result<Option<RecoveryPlugin>, WorkbenchError> {
            self.0.recovery_plugin(app, addon)
        }
        fn prepare_recovery(&self, app: TargetApp, path: &Path) -> Result<(), WorkbenchError> {
            self.0.prepare_recovery(app, path)
        }
        fn finish_recovery(&self, app: TargetApp) {
            self.0.finish_recovery(app);
        }
        fn install(&self, app: TargetApp, path: &Path) -> Result<(), WorkbenchError> {
            self.0.install(app, path)?;
            // A separate updater publishes another signed build after the mutation lock is released.
            fs::write(path, fixture::antigravity_asar(self.1)).unwrap();
            Ok(())
        }
    }
    for build in ["2.38.0", r#"2.38.0","build":"other"#] {
        let (mut f, channel, _) = reviewed_replacement("2.38.0", false);
        let (changed, status) = f.inspect_with("2.38.0", false, |coord| Swap(Host(coord), build));
        assert!(changed, "{status:?}");
        let current = fs::read(&f.target.primary_asar).unwrap();
        assert_eq!(current, fixture::antigravity_asar(build));
        f.feed = channel.with_rules(&f.coord, 6, serde_json::json!([]));
        f.state = RunState::default();
        let (changed, status) = f.inspect("2.38.0", false);
        assert!(!changed, "{status:?}");
        assert_eq!(fs::read(&f.target.primary_asar).unwrap(), current);
    }
}

#[cfg(windows)]
#[test]
fn chain_recent_scan_cannot_suppress_approved_recovery_of_same_version() {
    let f = Fixture::new();
    f.localize();
    f.install();
    let runtime = CompatibilityRuntime::default();
    let scan = rescan(&f);
    assert!(
        scan.antigravity.localized
            && scan.antigravity.portal_installed
            && scan.antigravity.has_backup
    );
    runtime.scanned(&scan);
    f.upgrade("2.38.0");
    f.coord.authorize_reinstall_recovery(&f.target).unwrap();
    let snapshot = Snapshot {
        settings: Settings::default(),
        feed: f.feed.clone(),
    };
    let report = runtime
        .reconcile(&f.coord, &Processes(false), snapshot, &Host(&f.coord))
        .unwrap();
    assert_eq!(
        adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar).unwrap(),
        (true, true),
        "{report:?}"
    );
}

#[test]
fn chain_automatic_restore_observes_opt_out_before_wal_committing() {
    use crate::operation_guard::{ActiveOperationSnapshot, OperationPhase, QuitPolicy};
    let mut f = Fixture::new();
    f.localize();
    f.upgrade("2.41.0");
    let path = preferences::key(&f.coord, &f.target)
        .unwrap()
        .with_file_name("preferences.json");
    let old = fs::read(&f.target.primary_asar).unwrap();
    f.coord.operation_tracker.set_phase_observer(Some(
        move |active: &ActiveOperationSnapshot, _: &QuitPolicy| {
            if active.phase == OperationPhase::Committing {
                preferences::update(&path, |settings: &mut Settings| {
                    settings.auto_restore = false
                })
                .unwrap();
            }
        },
    ));
    let (changed, status) = f.inspect("2.41.0", false);
    assert!(
        !preferences::settings(&f.coord, None, None)
            .unwrap()
            .auto_restore
    );
    assert!(!changed, "{status:?}");
    assert_eq!(fs::read(&f.target.primary_asar).unwrap(), old);
    assert!(f
        .coord
        .discover_pending(&f.target.install_root)
        .unwrap()
        .is_empty());
}

#[cfg(windows)]
#[test]
fn chain_model_hooks_alone_are_not_a_claude_translation() {
    use asar_core::fixture::{build_synthetic_electron_exe, AsarFixtureBuilder};
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("Claude");
    let primary = root.join("resources/app.asar");
    let secondary = root.join("resources/ion-dist.asar");
    let exe = root.join("Claude.exe");
    let replace = |version: &str| {
        let first = AsarFixtureBuilder::new()
            .with_package_version("claude", version)
            .add_text(".vite/build/launcher.js", r#"require("./index.pre.js");"#)
            .add_text(
                ".vite/build/mainView.js",
                "const c=require('electron');c.contextBridge.exposeInMainWorld('electronIntl',{});",
            )
            .add_text(
                ".vite/build/main-Future.js",
                include_str!("../../../../tests/fixtures/claude-models/main.js"),
            )
            .add_text(
                ".vite/build/schema-future.mjs",
                include_str!("../../../../tests/fixtures/claude-models/schema.mjs"),
            )
            .write_to_disk(&primary)
            .unwrap();
        let second = AsarFixtureBuilder::new()
            .add_text("index.html", format!("<p>{version}</p>"))
            .write_to_disk(&secondary)
            .unwrap();
        fs::write(
            &exe,
            build_synthetic_electron_exe(&[("app.asar", &first), ("ion-dist.asar", &second)]),
        )
        .unwrap();
    };
    replace("19.0.1");
    let guard = PathGuard::empty();
    guard.allow_root(&root).unwrap();
    let target = InstallTargetFiles {
        app: "claude".into(),
        install_root: root.clone(),
        primary_asar: primary.clone(),
        secondary_asar: Some(secondary.clone()),
        exe_path: Some(exe.clone()),
        explicit_app_version: None,
    };
    guard
        .register_writable_installation(target.clone())
        .unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("state")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "test",
    )
    .with_signature_verifiers(
        SignatureVerifierRegistry::conservative()
            .with_verifier_override("claude", Arc::new(Signed)),
    );

    let original = asar_core::fixture::snapshot_dir_sha256(&root, false).unwrap();
    coord
        .apply_claude_portal_config(
            &primary,
            adapter_claude::ClaudePortalConfig {
                model_endpoint: Some("https://api.example.com/v1/models".into()),
                validation_protocol: None,
                allow_custom_endpoints: false,
                balance_helper: None,
                brand_name: "Fixture".into(),
                website_url: None,
                allow_mode_relaunch: true,
                badge_icon_data_url: None,
                theme_accent: None,
                actions: vec![],
            },
            &Processes(false),
        )
        .unwrap();
    assert!(asar_core::open_header(&primary)
        .unwrap()
        .read_entry_utf8(".vite/build/main-Future.js")
        .unwrap()
        .contains("CCA_MODEL_HOOK_"));
    let report = coord
        .remove_claude_in_process_portal(&primary, &Processes(false))
        .unwrap();
    assert!(!report.preserved_localization);
    assert_eq!(
        asar_core::fixture::snapshot_dir_sha256(&root, false).unwrap(),
        original
    );
}

#[cfg(windows)]
#[test]
fn chain_reinstall_replays_only_finalized_outputs_across_wal_interruptions() {
    use tx_engine::CrashPoint::*;
    for (version, first_language) in [("2.35.0", true), ("2.35.0", false), ("2.38.0", false)] {
        for point in [
            MidCommittingAfter(1),
            AfterTerminalBeforeAudit,
            AfterAuditBeforeCleanup,
            AfterCleanupBeforeArchive,
        ] {
            let (mut f, channel, history) = reviewed_replacement(version, first_language);
            let (changed, _) =
                tx_engine::fault_injection::with(point, || f.inspect(version, false));
            assert!(!changed, "{point:?}");
            let mut pending = f.coord.discover_pending(&f.target.install_root).unwrap();
            assert!(pending.len() <= 1);
            if let Some(tx) = pending.pop() {
                for _ in 0..2 {
                    f.coord
                        .recover_pending(
                            "antigravity",
                            &f.target.install_root,
                            &tx.tx_id,
                            &Processes(false),
                        )
                        .unwrap();
                }
            }
            assert!(f
                .coord
                .discover_pending(&f.target.install_root)
                .unwrap()
                .is_empty());
            f.feed = channel.with_rules(&f.coord, 6, serde_json::json!([]));
            for expected in [true, false] {
                f.state = RunState::default();
                let (changed, status) = f.inspect(version, false);
                assert_eq!(changed, expected, "{point:?} {status:?}");
                assert_eq!(
                    adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar)
                        .unwrap(),
                    (true, true)
                );
            }
            let saved = preferences::read::<Intent>(&history).unwrap();
            assert!(saved.has_language_on(version));
            assert_eq!(saved.plugin.unwrap().version, version);
        }
    }
}

#[cfg(windows)]
#[test]
fn a_busy_publisher_probe_is_deferred_and_the_next_pass_can_restore() {
    struct Interrupted;
    impl SignatureVerifier for Interrupted {
        fn verify_installation(&self, _: &Path, _: Option<&Path>) -> CodeSignatureStatus {
            CodeSignatureStatus::VerificationUnavailable {
                reason: "private transient diagnostic".into(),
            }
        }
    }
    let mut f = Fixture::new();
    f.localize();
    f.upgrade("2.45.0");
    let original = f.coord.signature_verifiers.clone();
    f.coord.signature_verifiers = original
        .clone()
        .with_verifier_override("antigravity", Arc::new(Interrupted));
    let scan = rescan(&f);
    let run = Run {
        coordinator: &f.coord,
        process: &Processes(false),
        plugins: &Host(&f.coord),
        feed: &f.feed,
        settings: Settings::default(),
    };
    let before = asar_core::fixture::snapshot_dir_sha256(f._temp.path(), false).unwrap();
    let (reports, changed) = f.state.inspect(&run, &scan);
    let ag = reports.iter().find(|r| r.app == "antigravity").unwrap();
    assert!(!changed);
    assert_eq!(ag.localization, "deferred", "{ag:?}");
    let notice = ag.message.as_deref().unwrap();
    assert!(notice.contains("签名检查暂未完成") && notice.contains("重试"));
    assert!(!notice.contains("private"));
    assert_eq!(
        asar_core::fixture::snapshot_dir_sha256(f._temp.path(), false).unwrap(),
        before
    );
    f.coord.signature_verifiers = original;
    assert!(f.inspect("2.45.0", false).0);
}

#[cfg(windows)]
#[test]
fn interrupted_authorization_cannot_start_a_second_mutation_on_the_same_pass() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct InterruptWhileLocked(AtomicUsize);
    impl SignatureVerifier for InterruptWhileLocked {
        fn verify_installation(&self, root: &Path, exe: Option<&Path>) -> CodeSignatureStatus {
            // The first two checks cover the probe and the decision to apply.
            if self.0.fetch_add(1, Ordering::SeqCst) == 2 {
                return CodeSignatureStatus::VerificationUnavailable {
                    reason: "synthetic interruption".into(),
                };
            }
            Signed.verify_installation(root, exe)
        }
    }
    let mut f = Fixture::new();
    f.localize();
    f.install();
    f.upgrade("2.45.0");
    f.coord.signature_verifiers = f.coord.signature_verifiers.clone().with_verifier_override(
        "antigravity",
        Arc::new(InterruptWhileLocked(AtomicUsize::new(0))),
    );
    let (changed, status) = f.inspect("2.45.0", false);
    assert!(!changed, "{status:?}");
    assert_eq!(status.localization, "deferred");
    assert_eq!(status.plugin, "deferred");
    assert_eq!(
        fs::read(&f.target.primary_asar).unwrap(),
        fixture::antigravity_asar("2.45.0")
    );
    assert!(f.inspect("2.45.0", false).0);
    assert_eq!(
        adapter_antigravity::inspect_antigravity_portal_state(&f.target.primary_asar).unwrap(),
        (true, true)
    );
}
