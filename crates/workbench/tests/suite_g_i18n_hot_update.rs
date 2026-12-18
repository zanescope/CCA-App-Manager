//! Suite G: End-to-end remote localization pack SHA-256 hot-update & rollback regression tests.
//!
//! Uses an isolated loopback HTTP server on `127.0.0.1:0` (never touches real installations or
//! external networks) to verify:
//! - Production `sync_remote_i18n_packs` strictly rejects non-HTTPS & loopback URLs before connecting.
//! - Pinned manifest SHA-256 + per-pack SHA-256 + metadata + `lint_pack` verification all gate disk writes.
//! - HTTP 3xx redirects are blocked cleanly.
//! - Successful hot-update is atomically published, reflected in `get_active_pack_summaries()`, and
//!   automatically picked up by client localization when `override_pack_dir` is `None`.
//! - Failed/tampered subsequent syncs NEVER corrupt previously verified overrides.
//! - `clear_override_i18n_packs()` cleanly restores offline builtin packs.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::HashMap;
use std::fs;
use std::sync::Arc;

use asar_core::fixture::AsarFixtureBuilder;
use i18n_pack::{
    builtin_pack, resolve_pack, PackEntry, PackLocale, PackManifest, PackManifestFile, TargetApp,
};
use installer::AddressPolicy;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tx_engine::sha256_hex;
use workbench::audit_store::AuditStore;
use workbench::coordinator::{ClaudeLocalizeOptions, OperationCoordinator};
use workbench::path_guard::PathGuard;
use workbench::process_guard::ProcessProbe;
use workbench::{ConservativeDefaultSignatureVerifier, InstallTargetFiles, SharedStateRoot};

struct NoProcesses;
impl ProcessProbe for NoProcesses {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}

type RouteReply = (u16, Vec<(String, String)>, Vec<u8>);

async fn start_loopback_server(routes: HashMap<String, RouteReply>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let routes = Arc::new(routes);
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let routes = routes.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_string();
                let (status, headers, body) = routes
                    .get(&path)
                    .cloned()
                    .unwrap_or_else(|| (404, Vec::new(), b"not found".to_vec()));
                let reason = match status {
                    200 => "OK",
                    302 => "Found",
                    _ => "Not Found",
                };
                let mut head = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
                    body.len()
                );
                for (k, v) in headers {
                    head.push_str(&format!("{k}: {v}\r\n"));
                }
                head.push_str("\r\n");
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            });
        }
    });
    format!("http://{addr}")
}

fn make_coordinator(
    root: &std::path::Path,
    allowed_roots: Vec<std::path::PathBuf>,
) -> OperationCoordinator {
    let guard = PathGuard::empty();
    for dir in allowed_roots {
        guard.allow_root(&dir).unwrap();
    }
    OperationCoordinator::new(
        SharedStateRoot::with_base_dir(root.join("state")),
        guard,
        AuditStore::open(root.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
}

#[tokio::test]
async fn production_sync_rejects_non_https_loopback_and_invalid_pin_before_network() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let coord = make_coordinator(&root, Vec::new());
    let fake_pin = "a".repeat(64);

    assert!(coord
        .sync_remote_i18n_packs("http://127.0.0.1:9999/manifest.json", &fake_pin)
        .await
        .is_err());
    assert!(coord
        .sync_remote_i18n_packs("http://packs.example.com/manifest.json", &fake_pin)
        .await
        .is_err());
    assert!(coord
        .sync_remote_i18n_packs(
            "https://user:pass@packs.example.com/manifest.json",
            &fake_pin
        )
        .await
        .is_err());
    assert!(coord
        .sync_remote_i18n_packs("https://packs.example.com/manifest.json", "not-a-sha256")
        .await
        .is_err());
}

// Separate the manifest locale from the actual payload locale so a valid
// digest cannot hide a mislabeled regional pack. Excluded locales have no
// HTTP route, making a release build fail if it tries to fetch one.
async fn sync_regional_snapshot(
    coord: &OperationCoordinator,
    slots: &[(PackLocale, PackLocale)],
) -> Result<workbench::RemotePackSyncReport, workbench::WorkbenchError> {
    let mut routes = HashMap::new();
    let mut manifest = PackManifest {
        schema_version: 1,
        published_at: "2026-12-16T00:00:00Z".into(),
        files: Vec::new(),
    };
    for &(declared, actual) in slots {
        let filename = format!("codex.{}.json", declared.as_str());
        let pack_version = format!("9.9.0-{}", actual.as_str());
        let sha256 = if declared.is_bundled() {
            let mut pack = builtin_pack(TargetApp::Codex, actual).unwrap();
            pack.pack_version = pack_version.clone();
            let bytes = serde_json::to_vec(&pack).unwrap();
            let digest = sha256_hex(&bytes);
            routes.insert(format!("/{filename}"), (200, Vec::new(), bytes));
            digest
        } else {
            "a".repeat(64)
        };
        manifest.files.push(PackManifestFile {
            app: TargetApp::Codex,
            locale: declared,
            filename,
            pack_version,
            sha256,
        });
    }
    let bytes = serde_json::to_vec(&manifest).unwrap();
    let pin = sha256_hex(&bytes);
    routes.insert("/manifest.json".into(), (200, Vec::new(), bytes));
    let base = start_loopback_server(routes).await;
    coord
        .sync_remote_i18n_packs_with_policy(
            &format!("{base}/manifest.json"),
            &pin,
            AddressPolicy::PublicHttpsOrLocalService,
        )
        .await
}

#[tokio::test]
async fn compiled_packs_round_trip_through_legacy_and_complete_hot_update_snapshots() {
    let tmp = tempfile::tempdir().unwrap();
    let coord = make_coordinator(&tmp.path().canonicalize().unwrap(), Vec::new());
    let source =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../foundation/i18n-pack/packs");
    let index: PackManifest =
        serde_json::from_slice(&fs::read(source.join("manifest.json")).unwrap()).unwrap();
    let overrides = coord.managed_override_packs_dir();
    for legacy in [true, false] {
        let mut manifest = index.clone();
        if legacy {
            manifest.files.retain(|f| f.locale != PackLocale::ZhHk);
        }
        assert_eq!(manifest.files.len(), if legacy { 6 } else { 9 });
        let mut routes = HashMap::new();
        for entry in &manifest.files {
            if entry.locale.is_bundled() {
                let bytes = fs::read(source.join(&entry.filename)).unwrap();
                routes.insert(format!("/{}", entry.filename), (200, vec![], bytes));
            }
        }
        let expected_count = routes.len();
        let bytes = serde_json::to_vec(&manifest).unwrap();
        let pin = sha256_hex(&bytes);
        routes.insert("/manifest.json".into(), (200, vec![], bytes));
        let base = start_loopback_server(routes).await;
        let report = coord
            .sync_remote_i18n_packs_with_policy(
                &format!("{base}/manifest.json"),
                &pin,
                AddressPolicy::PublicHttpsOrLocalService,
            )
            .await
            .unwrap();
        assert_eq!(report.updated_packs.len(), expected_count);
        for app in [TargetApp::Codex, TargetApp::Claude, TargetApp::Antigravity] {
            for &locale in PackLocale::bundled() {
                let (pack, kind) = resolve_pack(Some(&overrides), app, locale).unwrap();
                assert_eq!(kind, "verified-override");
                assert_eq!(pack.locale, locale);
                if !legacy || locale != PackLocale::ZhHk {
                    assert!(
                        pack == builtin_pack(app, locale).unwrap(),
                        "{app:?}/{locale:?}"
                    );
                }
            }
        }
    }
    let cleared = coord.clear_override_i18n_packs().unwrap();
    assert!(cleared
        .active_packs
        .iter()
        .all(|p| p.source_kind == "builtin"));
}

#[tokio::test]
async fn regional_hot_updates_keep_verified_fallback_distinct_from_explicit_hong_kong() {
    use PackLocale::{ZhCn, ZhHk, ZhTw};

    let tmp = tempfile::tempdir().unwrap();
    let coord = make_coordinator(&tmp.path().canonicalize().unwrap(), Vec::new());
    let dir = coord.managed_override_packs_dir();
    let index = dir.join("manifest.json");
    let resolve = |locale| resolve_pack(Some(&dir), TargetApp::Codex, locale);
    let legacy = [(ZhCn, ZhCn), (ZhTw, ZhTw)];
    let report = sync_regional_snapshot(&coord, &legacy).await.unwrap();
    assert!(report.updated_packs.iter().all(|p| p.locale != ZhHk));
    if ZhHk.is_bundled() {
        let (fallback, source) = resolve(ZhHk).unwrap();
        assert_eq!(source, "verified-override");
        assert_eq!(fallback.locale, ZhHk);
        assert_eq!(fallback.pack_version, "9.9.0-zh-TW");
    }

    let report = sync_regional_snapshot(&coord, &[(ZhCn, ZhCn), (ZhTw, ZhTw), (ZhHk, ZhHk)])
        .await
        .unwrap();
    assert_eq!(report.updated_packs.len(), PackLocale::bundled().len());
    let published = fs::read(&index).unwrap();
    let manifest: PackManifest = serde_json::from_slice(&published).unwrap();
    assert!(manifest.files.iter().all(|entry| entry.locale.is_bundled()));
    if !ZhHk.is_bundled() {
        assert!(resolve(ZhHk).is_err() && resolve(ZhTw).is_err());
        assert!(sync_regional_snapshot(&coord, &[(ZhHk, ZhHk)])
            .await
            .is_err());
        assert_eq!(fs::read(&index).unwrap(), published);
        return;
    }

    assert_eq!(resolve(ZhHk).unwrap().0.pack_version, "9.9.0-zh-HK");
    assert_eq!(resolve(ZhTw).unwrap().0.pack_version, "9.9.0-zh-TW");
    assert!(sync_regional_snapshot(&coord, &[(ZhHk, ZhTw)])
        .await
        .is_err());
    assert_eq!(fs::read(&index).unwrap(), published);

    let hk = manifest.files.iter().find(|p| p.locale == ZhHk).unwrap();
    fs::write(dir.join(&hk.filename), b"corrupted").unwrap();
    assert!(resolve(ZhHk).is_err());
    assert_eq!(resolve(ZhTw).unwrap().0.pack_version, "9.9.0-zh-TW");
    let report = sync_regional_snapshot(&coord, &[(ZhHk, ZhHk)])
        .await
        .unwrap();
    assert_eq!(report.updated_packs.len(), 1);
    assert_eq!(report.updated_packs[0].locale, ZhHk);
    assert_eq!(resolve(ZhHk).unwrap().0.pack_version, "9.9.0-zh-HK");
}

#[tokio::test]
async fn remote_pack_hot_update_verifies_sha256_lint_redirects_applies_and_reverts_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let claude_root = root.join("mock-claude");
    let resources_dir = claude_root.join("resources");
    fs::create_dir_all(&resources_dir).unwrap();

    // Build a minimal mock Claude installation with app.asar + exe hash slot.
    let mut asar_builder = AsarFixtureBuilder::new();
    asar_builder.add_text(
        ".vite/build/index.js",
        r#"const menu = [{ label: "Settings", title: "Hotfix Label" }];"#,
    );
    let (orig_asar_bytes, orig_header_sha) = asar_builder.build_bytes().unwrap();
    let app_asar = resources_dir.join("app.asar");
    fs::write(&app_asar, &orig_asar_bytes).unwrap();
    let exe_path = claude_root.join("Claude.exe");
    let mut fake_exe = b"MZ-MOCK-CLAUDE-EXE-".to_vec();
    fake_exe.extend_from_slice(
        format!(r#"{{"file":"resources\\app.asar","alg":"SHA256","value":"{orig_header_sha}"}}"#)
            .as_bytes(),
    );
    fs::write(&exe_path, &fake_exe).unwrap();

    let coord = make_coordinator(&root, vec![claude_root.clone()]);

    // Baseline summaries are all builtin.
    let before = coord.get_active_pack_summaries().unwrap();
    assert_eq!(before.len(), 3 * PackLocale::bundled().len());
    assert!(before.iter().all(|p| p.source_kind == "builtin"));

    // Prepare a valid updated Claude pack.
    let mut updated_claude = builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();
    updated_claude.pack_version = "9.9.0-hotfix".into();
    updated_claude.entries.push(PackEntry {
        key: "hotfix.custom.title".into(),
        source: "Hotfix Label".into(),
        target: "热更新菜单标题".into(),
        scope: "menu".into(),
        static_js: true,
    });
    let valid_pack_bytes = serde_json::to_vec_pretty(&updated_claude).unwrap();
    let valid_pack_sha = sha256_hex(&valid_pack_bytes);
    let valid_manifest = PackManifest {
        schema_version: 1,
        published_at: "2026-12-06T12:00:00Z".into(),
        files: vec![PackManifestFile {
            app: TargetApp::Claude,
            locale: PackLocale::ZhCn,
            filename: "claude.zh-CN.json".into(),
            pack_version: "9.9.0-hotfix".into(),
            sha256: valid_pack_sha.clone(),
        }],
    };
    let valid_manifest_bytes = serde_json::to_vec_pretty(&valid_manifest).unwrap();
    let valid_manifest_sha = sha256_hex(&valid_manifest_bytes);

    // Prepare a bad pack that fails lint_pack (placeholder mismatch).
    let mut bad_lint_pack = updated_claude.clone();
    bad_lint_pack.pack_version = "9.9.1-badlint".into();
    bad_lint_pack.entries.push(PackEntry {
        key: "hotfix.bad.placeholder".into(),
        source: "Hello {0}".into(),
        target: "你好 {1}".into(),
        scope: "ui".into(),
        static_js: false,
    });
    let bad_lint_bytes = serde_json::to_vec_pretty(&bad_lint_pack).unwrap();
    let bad_lint_sha = sha256_hex(&bad_lint_bytes);
    let bad_lint_manifest = PackManifest {
        schema_version: 1,
        published_at: "2026-12-06T12:05:00Z".into(),
        files: vec![PackManifestFile {
            app: TargetApp::Claude,
            locale: PackLocale::ZhCn,
            filename: "claude-bad-lint.json".into(),
            pack_version: "9.9.1-badlint".into(),
            sha256: bad_lint_sha,
        }],
    };
    let bad_lint_manifest_bytes = serde_json::to_vec_pretty(&bad_lint_manifest).unwrap();
    let bad_lint_manifest_sha = sha256_hex(&bad_lint_manifest_bytes);

    // Prepare a manifest whose pack file is tampered on the server.
    let tampered_manifest = PackManifest {
        schema_version: 1,
        published_at: "2026-12-06T12:06:00Z".into(),
        files: vec![PackManifestFile {
            app: TargetApp::Claude,
            locale: PackLocale::ZhCn,
            filename: "claude-tampered.json".into(),
            pack_version: "9.9.0-hotfix".into(),
            sha256: valid_pack_sha,
        }],
    };
    let tampered_manifest_bytes = serde_json::to_vec_pretty(&tampered_manifest).unwrap();
    let tampered_manifest_sha = sha256_hex(&tampered_manifest_bytes);

    let mut routes = HashMap::new();
    routes.insert(
        "/packs/manifest.json".into(),
        (200, Vec::new(), valid_manifest_bytes.clone()),
    );
    routes.insert(
        "/packs/claude.zh-CN.json".into(),
        (200, Vec::new(), valid_pack_bytes),
    );
    routes.insert(
        "/packs/bad-lint-manifest.json".into(),
        (200, Vec::new(), bad_lint_manifest_bytes),
    );
    routes.insert(
        "/packs/claude-bad-lint.json".into(),
        (200, Vec::new(), bad_lint_bytes),
    );
    routes.insert(
        "/packs/tampered-manifest.json".into(),
        (200, Vec::new(), tampered_manifest_bytes),
    );
    routes.insert(
        "/packs/claude-tampered.json".into(),
        (200, Vec::new(), b"{ \"corrupted\": true }".to_vec()),
    );
    routes.insert(
        "/packs/redirect-manifest.json".into(),
        (
            302,
            vec![("Location".into(), "/packs/manifest.json".into())],
            Vec::new(),
        ),
    );

    let base = start_loopback_server(routes).await;

    // 1. Redirect blocked.
    assert!(coord
        .sync_remote_i18n_packs_with_policy(
            &format!("{base}/packs/redirect-manifest.json"),
            &valid_manifest_sha,
            AddressPolicy::PublicHttpsOrLocalService,
        )
        .await
        .is_err());

    // 2. Wrong manifest SHA-256 pin rejected before touching disk.
    assert!(coord
        .sync_remote_i18n_packs_with_policy(
            &format!("{base}/packs/manifest.json"),
            &"f".repeat(64),
            AddressPolicy::PublicHttpsOrLocalService,
        )
        .await
        .is_err());
    assert!(!coord
        .managed_override_packs_dir()
        .join("manifest.json")
        .exists());

    // 3. Valid hot-update succeeds and publishes atomically.
    let report = coord
        .sync_remote_i18n_packs_with_policy(
            &format!("{base}/packs/manifest.json"),
            &valid_manifest_sha,
            AddressPolicy::PublicHttpsOrLocalService,
        )
        .await
        .expect("valid remote pack sync must succeed");
    assert_eq!(report.manifest_sha256, valid_manifest_sha);
    assert_eq!(report.updated_packs.len(), 1);
    assert_eq!(report.updated_packs[0].pack_version, "9.9.0-hotfix");
    assert_eq!(report.updated_packs[0].source_kind, "verified-override");

    let active = coord.get_active_pack_summaries().unwrap();
    let claude_summary = active.iter().find(|p| p.app == TargetApp::Claude).unwrap();
    assert_eq!(claude_summary.source_kind, "verified-override");
    assert_eq!(claude_summary.pack_version, "9.9.0-hotfix");
    assert_eq!(
        active
            .iter()
            .find(|p| p.app == TargetApp::Codex)
            .unwrap()
            .source_kind,
        "builtin"
    );

    // 4. Subsequent tampered pack SHA-256 and lint failures are rejected WITHOUT harming existing override.
    assert!(coord
        .sync_remote_i18n_packs_with_policy(
            &format!("{base}/packs/tampered-manifest.json"),
            &tampered_manifest_sha,
            AddressPolicy::PublicHttpsOrLocalService,
        )
        .await
        .is_err());
    assert!(coord
        .sync_remote_i18n_packs_with_policy(
            &format!("{base}/packs/bad-lint-manifest.json"),
            &bad_lint_manifest_sha,
            AddressPolicy::PublicHttpsOrLocalService,
        )
        .await
        .is_err());
    let still_active = coord.get_active_pack_summaries().unwrap();
    assert_eq!(
        still_active
            .iter()
            .find(|p| p.app == TargetApp::Claude)
            .unwrap()
            .pack_version,
        "9.9.0-hotfix"
    );

    // 5. Claude localization with override_pack_dir = None automatically picks up the hot-updated pack!
    let target = InstallTargetFiles {
        app: "claude".into(),
        install_root: claude_root.clone(),
        primary_asar: app_asar.clone(),
        secondary_asar: None,
        exe_path: Some(exe_path.clone()),
        explicit_app_version: Some("18.35363.2.0".into()),
    };
    coord
        .path_guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();
    let loc_res = coord
        .execute_guarded_claude_localize(
            &target,
            &ClaudeLocalizeOptions {
                locale: PackLocale::ZhCn,
                override_pack_dir: None,
            },
            "tx-suite-g-claude-hotfix",
            &ConservativeDefaultSignatureVerifier,
            &NoProcesses,
        )
        .expect("Claude localization must apply hot-updated override pack");
    assert_eq!(loc_res.pack_source_kind, "verified-override");
    assert_eq!(loc_res.pack_version, "9.9.0-hotfix");
    let patched_asar = asar_core::open_header(&app_asar).unwrap();
    let patched_js = patched_asar
        .read_entry_utf8(".vite/build/index.js")
        .unwrap();
    assert!(patched_js.contains("热更新菜单标题"));

    // 6. Clearing overrides reverts cleanly to offline builtin packs.
    let packs = coord.managed_override_packs_dir();
    let unrelated = packs.join("pack-notes.json");
    fs::write(&unrelated, b"user notes").unwrap();
    let cleared = coord.clear_override_i18n_packs().unwrap();
    assert_eq!(cleared.removed_files, 2);
    assert_eq!(fs::read(&unrelated).unwrap(), b"user notes");
    assert_eq!(fs::read_dir(&packs).unwrap().count(), 1);
    assert!(cleared
        .active_packs
        .iter()
        .all(|p| p.source_kind == "builtin"));
}

#[tokio::test]
async fn remote_pack_sync_supports_optional_pin_and_mirror_proxy_prefix() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let coord = make_coordinator(&root, Vec::new());

    // Production policy rejects unsafe mirror prefixes & malformed optional pins before connecting.
    assert!(coord
        .sync_remote_i18n_packs_with_options(
            "https://raw.githubusercontent.com/zanescope/CCA-App-Manager/main/crates/foundation/i18n-pack/packs/manifest.json",
            None,
            Some("http://gh-proxy.com/"),
        )
        .await
        .is_err());
    assert!(coord
        .sync_remote_i18n_packs_with_options(
            "https://raw.githubusercontent.com/zanescope/CCA-App-Manager/main/crates/foundation/i18n-pack/packs/manifest.json",
            None,
            Some("https://gh-proxy.com:8443/"),
        )
        .await
        .is_err());
    assert!(coord
        .sync_remote_i18n_packs_with_options(
            "https://raw.githubusercontent.com/zanescope/CCA-App-Manager/main/crates/foundation/i18n-pack/packs/manifest.json",
            Some("not-a-valid-sha256"),
            None,
        )
        .await
        .is_err());

    let mut updated_claude = builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();
    updated_claude.pack_version = "9.9.5-mirror".into();
    let valid_pack_bytes = serde_json::to_vec_pretty(&updated_claude).unwrap();
    let valid_pack_sha = sha256_hex(&valid_pack_bytes);

    let repo_dir = "https://raw.githubusercontent.com/zanescope/CCA-App-Manager/main/crates/foundation/i18n-pack/packs";
    let valid_manifest = PackManifest {
        schema_version: 1,
        published_at: "2026-12-13T15:00:00Z".into(),
        files: vec![PackManifestFile {
            app: TargetApp::Claude,
            locale: PackLocale::ZhCn,
            filename: "claude.zh-CN.json".into(),
            pack_version: "9.9.5-mirror".into(),
            sha256: valid_pack_sha.clone(),
        }],
    };
    let valid_manifest_bytes = serde_json::to_vec_pretty(&valid_manifest).unwrap();

    let tampered_manifest = PackManifest {
        schema_version: 1,
        published_at: "2026-12-13T15:01:00Z".into(),
        files: vec![PackManifestFile {
            app: TargetApp::Claude,
            locale: PackLocale::ZhCn,
            filename: "claude-bad.json".into(),
            pack_version: "9.9.5-mirror".into(),
            sha256: valid_pack_sha,
        }],
    };
    let tampered_manifest_bytes = serde_json::to_vec_pretty(&tampered_manifest).unwrap();

    let mut routes = HashMap::new();
    routes.insert(
        format!("/{repo_dir}/manifest.json"),
        (200, Vec::new(), valid_manifest_bytes),
    );
    routes.insert(
        format!("/{repo_dir}/claude.zh-CN.json"),
        (200, Vec::new(), valid_pack_bytes),
    );
    routes.insert(
        format!("/{repo_dir}/tampered-manifest.json"),
        (200, Vec::new(), tampered_manifest_bytes),
    );
    routes.insert(
        format!("/{repo_dir}/claude-bad.json"),
        (200, Vec::new(), b"{ \"tampered\": true }".to_vec()),
    );

    let proxy_base = start_loopback_server(routes).await;

    // Mirror proxy sync with optional manifest SHA-256 = None succeeds and resolves sibling pack files through proxy.
    let report = coord
        .sync_remote_i18n_packs_with_options_and_policy(
            &format!("{repo_dir}/manifest.json"),
            None,
            Some(&proxy_base),
            AddressPolicy::PublicHttpsOrLocalService,
        )
        .await
        .expect("mirror proxy pack sync without manifest pin must succeed");
    assert_eq!(report.updated_packs.len(), 1);
    assert_eq!(report.updated_packs[0].pack_version, "9.9.5-mirror");
    assert!(report.manifest_source.starts_with(&proxy_base));

    // Even without manifest pin, per-pack SHA-256 verification still strictly rejects tampered pack files.
    assert!(coord
        .sync_remote_i18n_packs_with_options_and_policy(
            &format!("{repo_dir}/tampered-manifest.json"),
            None,
            Some(&proxy_base),
            AddressPolicy::PublicHttpsOrLocalService,
        )
        .await
        .is_err());
}
