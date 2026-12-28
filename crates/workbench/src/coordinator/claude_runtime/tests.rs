use super::*;

#[tokio::test]
async fn signed_mirror_cache_to_offline_install_and_idempotent_rescan() {
    let Some(path) = std::env::var_os("CCA_CLAUDE_RUNTIME_FIXTURES") else {
        return;
    };
    let path = PathBuf::from(path);
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("Claude-3p");
    let downloads = root.path().join("Downloads");
    let state = root.path().join("state");
    let app = root.path().join("client");
    for dir in [&downloads, &state.join("downloads"), &app] {
        fs::create_dir_all(dir).unwrap()
    }
    let exe = app.join("Claude.exe");
    let mut stub = [0u8; 128];
    stub[..2].copy_from_slice(b"MZ");
    stub[60] = 64;
    stub[64..70].copy_from_slice(b"PE\0\0\x64\x86");
    fs::write(&exe, stub).unwrap();
    let asar = app.join("app.asar");
    fs::copy(path.join("app.asar"), &asar).unwrap();
    let guard = crate::path_guard::PathGuard::empty();
    guard
        .set_detected_installations(vec![electron_state::InstallTargetFiles {
            app: "claude".into(),
            install_root: app,
            primary_asar: asar.clone(),
            secondary_asar: None,
            exe_path: Some(exe),
            explicit_app_version: None,
        }])
        .unwrap();
    let coord = OperationCoordinator::new(
        tx_engine::SharedStateRoot::with_base_dir(state.clone()),
        guard,
        crate::audit_store::AuditStore::open(root.path().join("audit.jsonl")),
        crate::default_flavor_id(),
    );
    let pin = manifest::discover(&asar, "win32-x64").unwrap();
    let cache = state
        .join("downloads")
        .join(format!("{}.verified", pin.checksum));
    // An explicit URL enables the cold-cache integration test. The default
    // fixture roundtrip remains entirely local.
    let (raw, sha) = if let Ok(url) = std::env::var("CCA_CLAUDE_RUNTIME_MIRROR") {
        let catalog = coord
            .fetch_catalog_for_request(&url, None, None, false)
            .await
            .unwrap();
        assert!(!cache.exists());
        (catalog.raw_catalog, catalog.manifest_sha256)
    } else {
        fs::copy(path.join("win32-x64.zst"), &cache).unwrap();
        let mut entry = serde_json::to_value(Source::official(&pin).entry).unwrap();
        entry["sources"] =
            serde_json::json!([{"kind":"mirror","url":"https://mirror.invalid/package.zst"}]);
        entry["claudeCodeRelease"] =
            serde_json::to_value(Release::offline(&path).unwrap()).unwrap();
        let raw = serde_json::json!({"schemaVersion":1,"publishedAt":"2026-01-01","apps":[entry]})
            .to_string();
        let sha = tx_engine::sha256_hex(raw.as_bytes());
        (raw, sha)
    };
    let mut req = ClaudeRuntimeRequest {
        asar_path: asar.display().to_string(),
        offline_only: false,
        export: true,
        manifest_sha256: Some(sha),
        catalog: Some(raw),
        mirror_prefix: None,
    };
    let source = coord.runtime_source(&req, &pin).unwrap();
    assert_eq!(source.entry.sources[0].kind, "mirror");
    source.release.unwrap().verify(&pin).unwrap();
    let mut online = req.clone();
    online.export = false;
    let homes = vec![
        root.path().join("Claude"),
        root.path().join("Claude-online-3p"),
    ];
    let installed = coord
        .prepare_runtime_in(online, Some(&downloads), homes.clone())
        .await
        .unwrap();
    assert!(!installed.already_ready);
    for dir in homes {
        assert!(payload::ready(&payload::destination(&dir, &pin).unwrap(), &pin).unwrap());
    }
    eprintln!("verified mirror install {} {}", pin.version, pin.platform);
    let run = |r| coord.prepare_runtime_in(r, Some(&downloads), vec![home.clone()]);
    assert!(run(req.clone()).await.unwrap().exported);
    fs::remove_file(cache).unwrap();
    req.export = false;
    req.offline_only = true;
    req.catalog = None;
    assert!(!run(req.clone()).await.unwrap().already_ready);
    assert!(run(req.clone()).await.unwrap().already_ready);
    req.asar_path = path.join("app.asar").display().to_string();
    assert!(run(req).await.is_err());
}

fn test_payload() -> (Pin, Vec<u8>) {
    let mut bytes = b"\x7fELF\x02\x01".to_vec();
    bytes.resize(120, 0);
    bytes[18] = 0x3e;
    let compressed = zstd::encode_all(bytes.as_slice(), 1).unwrap();
    (
        Pin {
            version: "6.2.19".into(),
            platform: "linux-x64".into(),
            archive: "claude.zst",
            checksum: tx_engine::sha256_hex(&compressed),
            size: compressed.len() as u64,
        },
        compressed,
    )
}

#[test]
fn cached_runtime_is_verified_in_its_slot_before_publishing_a_receipt() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let shared = tx_engine::SharedStateRoot::with_base_dir(root.join("state"));
    let (pin, bytes) = test_payload();
    let staging = shared.base_dir().join("downloads");
    fs::create_dir_all(&staging).unwrap();
    let archive = staging.join(format!("{}.verified", pin.checksum));
    let receipt = staging.join(format!("{}.release.json", pin.checksum));
    let release = Release {
        manifest: "fixture".into(),
        signature: "fixture".into(),
    };
    let publish = || snapshot_cached_runtime(&shared, "fixture", "fixture-cache", &pin, &release);
    fs::write(&archive, vec![0; bytes.len()]).unwrap();
    assert!(publish().is_err());
    assert!(!receipt.exists());
    fs::write(&archive, bytes).unwrap();
    let held = shared
        .try_acquire_lock(
            &staging.join(&pin.checksum),
            "other",
            "held",
            "catalog-download",
        )
        .unwrap();
    assert!(publish().is_err());
    assert!(!receipt.exists());
    drop(held);
    assert!(publish().is_ok());
    assert!(receipt.is_file());
}

#[test]
fn runtime_checks_fat_slices_instead_of_assuming_the_managers_abi() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Claude");
    for (cpu, expected) in [(0x01000007u32, "darwin-x64"), (0x0100000c, "darwin-arm64")] {
        let mut binary = [0u8; 96];
        binary[..4].copy_from_slice(&0xcafebabeu32.to_be_bytes());
        binary[4..8].copy_from_slice(&1u32.to_be_bytes());
        binary[8..12].copy_from_slice(&cpu.to_be_bytes());
        binary[16..20].copy_from_slice(&64u32.to_be_bytes());
        binary[20..24].copy_from_slice(&32u32.to_be_bytes());
        binary[64..68].copy_from_slice(&0xfeedfacfu32.to_le_bytes());
        binary[68..72].copy_from_slice(&cpu.to_le_bytes());
        fs::write(&path, binary).unwrap();
        assert_eq!(payload::architecture(&path).unwrap(), expected);
        binary[68] ^= 1;
        fs::write(&path, binary).unwrap();
        assert!(payload::architecture(&path).is_err());
        binary[68] ^= 1;
        fs::write(&path, &binary[..95]).unwrap();
        assert!(payload::architecture(&path).is_err());
    }
}

#[test]
fn store_first_launch_stays_in_local_cache_even_before_profile_creation() {
    let root = tempfile::tempdir().unwrap();
    let local = root.path().join("Local");
    let roaming = root.path().join("Roaming");
    let homes =
        collect_windows_scoped_runtime_homes(&local, &roaming, Some("Claude_example123456"))
            .unwrap();
    assert!(homes
        .iter()
        .all(|home| home.starts_with(local.join("Packages/Claude_example123456/LocalCache"))));
    assert!(homes
        .iter()
        .all(|home| home.starts_with(local.join("Packages"))));
}

#[test]
fn settled_repair_leaves_no_previous_runtime() {
    let (pin, bytes) = test_payload();
    let root = tempfile::tempdir().unwrap();
    let dir = payload::destination(root.path(), &pin).unwrap();
    let source = root.path().join(pin.archive);
    fs::write(&source, bytes).unwrap();
    let mut file = payload::snapshot(&source, &pin).unwrap();
    payload::install(&mut file, &dir, &pin).unwrap();
    fs::write(dir.join(pin.executable()), b"corrupted").unwrap();
    payload::install(&mut file, &dir, &pin).unwrap();
    assert_eq!(fs::read_dir(dir.parent().unwrap()).unwrap().count(), 1);
    assert!(payload::ready(&dir, &pin).unwrap());
}

#[test]
fn offline_install_rejects_corruption_and_repairs_only_matching_receipts() {
    let (pin, bytes) = test_payload();
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(pin.archive);
    let dir = payload::destination(root.path(), &pin).unwrap();
    fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
    assert!(payload::snapshot(&path, &pin).is_err());
    fs::write(&path, vec![1; bytes.len()]).unwrap();
    assert!(payload::snapshot(&path, &pin).is_err());
    fs::write(&path, &bytes).unwrap();
    let mut file = payload::snapshot(&path, &pin).unwrap();
    fs::write(&path, b"swapped after verification").unwrap();
    let mut wrong = pin.clone();
    wrong.platform = "linux-arm64".into();
    assert!(payload::install(&mut file, &dir, &wrong).is_err());
    assert!(!dir.exists());
    payload::install(&mut file, &dir, &pin).unwrap();
    assert!(payload::ready(&dir, &pin).unwrap());
    fs::write(dir.join(pin.executable()), b"truncated").unwrap();
    assert!(!payload::ready(&dir, &pin).unwrap());
    payload::install(&mut file, &dir, &pin).unwrap();
    assert!(payload::ready(&dir, &pin).unwrap());
    fs::write(dir.join(".verified"), b"unrelated").unwrap();
    assert!(payload::install(&mut file, &dir, &pin).is_err());
    assert_eq!(fs::read(dir.join(".verified")).unwrap(), b"unrelated");
}

#[test]
fn catalog_must_match_the_client_even_if_a_newer_runtime_is_available() {
    let (pin, _) = test_payload();
    let source = Source::official(&pin);
    assert!(source.matches(&source.entry));
    for field in ["version", "hash", "size", "platform", "id"] {
        let mut e = source.entry.clone();
        match field {
            "version" => e.version = "9.1.2".into(),
            "hash" => e.sha256 = "aa".repeat(32),
            "size" => e.size_bytes += 1,
            "platform" => e.platform = "linux-arm64".into(),
            _ => e.id = "claude-code".into(),
        }
        assert!(!source.matches(&e));
    }
}

#[test]
fn windows_runtime_homes_scope_store_and_unpackaged_profiles_without_collision() {
    let tmp = tempfile::tempdir().unwrap();
    let local = tmp.path().join("Local");
    let roaming = tmp.path().join("Roaming");
    let family = "Claude_demo765432198";
    let pkg = local.join("Packages").join(family).join("LocalCache");
    for dir in [
        local.join("Claude-3p"),
        roaming.join("Claude-3p"),
        local.join("Claude-Data"),
        roaming.join("Claude"),
        pkg.join("Local/Claude-3p"),
        pkg.join("Roaming/Claude-3p"),
        pkg.join("Roaming/Claude"),
    ] {
        fs::create_dir_all(dir).unwrap();
    }

    let unpackaged = collect_windows_scoped_runtime_homes(&local, &roaming, None).unwrap();
    assert!(unpackaged.contains(&local.join("Claude-3p")));
    assert!(unpackaged.contains(&roaming.join("Claude-3p")));
    assert!(unpackaged.contains(&local.join("Claude-Data")));
    assert!(unpackaged.contains(&roaming.join("Claude")));
    assert!(!unpackaged.iter().any(|p| p.starts_with(&pkg)));

    let store = collect_windows_scoped_runtime_homes(&local, &roaming, Some(family)).unwrap();
    assert!(store.contains(&pkg.join("Local/Claude-3p")));
    assert!(store.contains(&pkg.join("Roaming/Claude-3p")));
    assert!(store.contains(&pkg.join("Roaming/Claude")));
    assert!(store.iter().all(|p| p.starts_with(&pkg)));
}

#[test]
fn runtime_source_prioritizes_mirror_prefixed_github_and_tracks_catalog_version() {
    let (pin, _) = test_payload();
    let root = tempfile::tempdir().unwrap();
    let coord = OperationCoordinator::new(
        tx_engine::SharedStateRoot::with_base_dir(root.path().join("state")),
        crate::path_guard::PathGuard::empty(),
        crate::audit_store::AuditStore::open(root.path().join("audit.jsonl")),
        crate::default_flavor_id(),
    );
    let mut matching = serde_json::to_value(Source::official(&pin).entry).unwrap();
    matching["sources"] = serde_json::json!([
        {"kind": "official", "priority": 1, "url": "https://storage.googleapis.com/example/claude.zst"},
        {"kind": "mirror", "priority": 2, "url": "https://github.com/zanescope/cca-app-mirror/releases/download/runtime/claude.zst"}
    ]);
    let raw = serde_json::json!({
        "schemaVersion": 1,
        "publishedAt": "2026-01-01T00:00:00Z",
        "apps": [matching]
    })
    .to_string();
    let sha = tx_engine::sha256_hex(raw.as_bytes());
    let catalog = installer::verify_and_parse_manifest(
        raw.as_bytes(),
        "runtime-fixture",
        None,
        &installer::CatalogTrustPolicy {
            expected_manifest_sha256: Some(sha.clone()),
            require_pinned_digest: true,
        },
    )
    .unwrap();
    coord.catalog_evidence.remember_manifest(&catalog).unwrap();

    let req = ClaudeRuntimeRequest {
        asar_path: String::new(),
        offline_only: false,
        export: false,
        catalog: Some(raw.clone()),
        manifest_sha256: Some(sha.clone()),
        mirror_prefix: Some("https://gh-proxy.com/".into()),
    };
    let source = coord.runtime_source(&req, &pin).unwrap();
    assert_eq!(source.catalog_runtime_version.as_deref(), Some("6.2.19"));
    assert!(
        source.entry.sources[0]
            .url
            .starts_with("https://gh-proxy.com/https://github.com/"),
        "mirror-prefixed GitHub URL should rank ahead of unproxied official source: {:?}",
        source.entry.sources
    );
    assert_eq!(
        source.entry.sources[1].url,
        "https://storage.googleapis.com/example/claude.zst"
    );

    let mut older_pin = pin;
    older_pin.version = "6.1.0".into();
    let mismatched = coord.runtime_source(&req, &older_pin).unwrap();
    assert_eq!(
        mismatched.catalog_runtime_version.as_deref(),
        Some("6.2.19")
    );
}

// Disabled unless the caller explicitly supplies a stock desktop ASAR and official archives.
// No network, no actual profile writes, no invocation of the downloaded executables.
#[test]
fn stock_runtime_offline_roundtrip() {
    let Some(path) = std::env::var_os("CCA_CLAUDE_RUNTIME_FIXTURES") else {
        return;
    };
    let path = PathBuf::from(path);
    let release = Release::offline(&path).unwrap();
    for platform in [
        "win32-x64",
        "win32-arm64",
        "darwin-arm64",
        "darwin-x64",
        "linux-x64",
        "linux-arm64",
    ] {
        let pin = manifest::discover(&path.join("app.asar"), platform).unwrap();
        release.verify(&pin).unwrap();
        let mut changed = pin.clone();
        changed.version = "7.0.1".into();
        assert!(release.verify(&changed).is_err());
        assert!(manifest::authenticate(
            &pin,
            format!("{} ", release.manifest).as_bytes(),
            release.signature.as_bytes()
        )
        .is_err());
        let root = tempfile::tempdir().unwrap();
        let export = root.path().join(pin.folder());
        release
            .export(&export, &path.join(format!("{platform}.zst")), &pin)
            .unwrap();
        Release::offline(&export).unwrap().verify(&pin).unwrap();
        let mut file = payload::snapshot(&export.join(pin.archive), &pin).unwrap();
        let dest = payload::destination(root.path(), &pin).unwrap();
        payload::install(&mut file, &dest, &pin).unwrap();
        assert!(payload::ready(&dest, &pin).unwrap());
        eprintln!("verified {} {platform} {}", pin.version, pin.archive);
    }
}

#[test]
fn macos_bundle_payload_verifies_both_architectures_before_publication_without_launching() {
    for (cpu, platform) in [(0x01000007u32, "darwin-x64"), (0x0100000c, "darwin-arm64")] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let source = root.join("claude.app.tar.zst");
        let mut binary = [0u8; 96];
        binary[..4].copy_from_slice(&0xfeedfacfu32.to_le_bytes());
        binary[4..8].copy_from_slice(&cpu.to_le_bytes());
        let mut tar = tar::Builder::new(Vec::new());
        for (path, bytes) in [
            ("claude.app/Contents/Info.plist", b"<plist/>".as_slice()),
            ("claude.app/Contents/MacOS/claude", binary.as_slice()),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o644);
            header.set_size(bytes.len() as u64);
            header.set_cksum();
            tar.append_data(&mut header, path, bytes).unwrap();
        }
        let bytes = zstd::stream::encode_all(tar.into_inner().unwrap().as_slice(), 1).unwrap();
        fs::write(&source, &bytes).unwrap();
        let pin = manifest::Pin {
            version: "fixture".to_string(),
            platform: platform.to_string(),
            archive: "claude.app.tar.zst",
            checksum: tx_engine::sha256_hex(&bytes),
            size: bytes.len() as u64,
        };
        let mut input = payload::snapshot(&source, &pin).unwrap();
        let dest = payload::destination(&root, &pin).unwrap();
        let mut wrong = pin.clone();
        wrong.platform = if platform == "darwin-x64" {
            "darwin-arm64"
        } else {
            "darwin-x64"
        }
        .into();
        assert!(payload::install(&mut input, &dest, &wrong).is_err());
        assert!(!dest.exists());
        payload::install(&mut input, &dest, &pin).unwrap();
        assert!(payload::ready(&dest, &pin).unwrap());
        assert_eq!(fs::read(dest.join(pin.executable())).unwrap(), binary);
        fs::write(dest.join(pin.executable()), [0; 96]).unwrap();
        assert!(!payload::ready(&dest, &pin).unwrap());
        fs::write(&source, b"damaged").unwrap();
        assert!(payload::snapshot(&source, &pin).is_err());
    }
}
