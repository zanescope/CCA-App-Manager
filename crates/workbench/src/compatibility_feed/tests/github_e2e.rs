//! Read-only production smoke test. Build with the same trust anchor as the desktop.
//! cargo test --locked -p workbench --lib github_signed_compatibility_roundtrip -- --ignored --nocapture
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use crate::pack_updates::SIGNED_CHANNEL;
use i18n_pack::{PackLocale, TargetApp};

#[tokio::test]
#[ignore = "Downloads the live signed compatibility release and packs over public HTTPS"]
async fn github_signed_compatibility_roundtrip() {
    let flavor = std::env::var("CCA_TEST_COMPATIBILITY_FLAVOR")
        .unwrap_or_else(|_| crate::default_flavor_id().into());
    let source = Source::embedded(&flavor)
        .expect("invalid embedded compatibility configuration")
        .expect("build with CCA_COMPATIBILITY_URL and CCA_COMPATIBILITY_PUBLIC_KEY");
    assert!(source.policy == AddressPolicy::PublicHttps);
    let tmp = tempfile::tempdir().unwrap();
    let open = || {
        let mut coord = coordinator(tmp.path());
        coord.flavor_id.clone_from(&flavor);
        coord
    };
    let coord = open();
    let initial = load(&coord);
    assert!(initial.configured && initial.revision == 0 && initial.warning.is_none());
    // An immutable GitHub commit can replay the previous real release without
    // changing the production URL, public key or the client's cache namespace.
    let previous = std::env::var("CCA_TEST_COMPATIBILITY_PREVIOUS_URL")
        .ok()
        .map(|url| {
            validate_url(&url, AddressPolicy::PublicHttps).unwrap();
            Source {
                url,
                key: source.key,
                policy: AddressPolicy::PublicHttps,
            }
        });
    if let Some(old) = &previous {
        assert_eq!(
            old.directory(&coord).unwrap(),
            source.directory(&coord).unwrap()
        );
        let prior = old
            .sync(&coord, true)
            .await
            .expect("download the previous signed release");
        assert_eq!(load(&coord).revision, prior.revision);
        assert_eq!(sync(&coord, false).await.unwrap().revision, prior.revision);
        println!("Seeded and reopened signed revision {}", prior.revision);
    }
    let prior_revision = load(&coord).revision;
    let feed = sync(&coord, true)
        .await
        .expect("fetch and verify the published release");
    assert!(feed.configured && feed.revision > 0 && feed.warning.is_none());
    assert!(
        feed.revision > prior_revision,
        "the new release must advance the cache"
    );
    if let Ok(value) = std::env::var("CCA_TEST_COMPATIBILITY_REVISION") {
        let expected = value.parse::<u32>().expect("expected numeric revision");
        assert_eq!(
            feed.revision, expected,
            "GitHub returned a different release"
        );
    }
    let digest = feed
        .manifest_sha256
        .as_deref()
        .expect("release has no pack manifest");
    let directory = source.directory(&coord).unwrap();
    let active = directory.join("active.json");
    let original = fs::read(&active).unwrap();
    let snapshot: Cache = serde_json::from_slice(&original).unwrap();
    let release = source.verify(&snapshot.envelope, &flavor).unwrap();
    let wire: Release = serde_json::from_str(&snapshot.envelope.payload).unwrap();
    assert_eq!(release.flavor_id, flavor);
    if wire.flavor_id != flavor {
        // Reconstruct pre-upgrade locations from the authenticated historical
        // envelope. A renamed channel must reuse both, even on the first launch.
        assert_eq!(
            crate::flavor_state_id(&flavor),
            sha256_hex(wire.flavor_id.as_bytes())
        );
        let old_cache = sha256_hex(&[source.key.as_slice(), wire.flavor_id.as_bytes()].concat());
        assert!(directory.ends_with(format!("compatibility-{old_cache}")));
        assert!(source.verify(&snapshot.envelope, "unrelated").is_err());
        assert_eq!(fs::read(&active).unwrap(), original);
    }
    assert_eq!(release.revision, feed.revision);
    assert!(release.expires_at > Utc::now());
    assert_eq!(release.manifest_sha256.as_deref(), Some(digest));
    assert!(coord.audit_store.list().unwrap().iter().any(|record| {
        record.action == "i18n-pack-sync" && record.after_sha256.as_deref() == Some(digest)
    }));
    println!(
        "Signed revision {} expires {} with {} rules; manifest {digest}",
        feed.revision,
        release.expires_at,
        feed.rules.len()
    );
    if let Some(url) = &feed.catalog_url {
        let pin = feed.catalog_sha256.as_deref().expect("catalog digest");
        let catalog = coord
            .fetch_catalog_manifest(url, Some(pin), None)
            .await
            .unwrap();
        assert!(catalog.pinned);
        assert_eq!(catalog.manifest_sha256, pin);
        println!("Verified {} catalog entries", catalog.apps.len());
    }
    drop(coord);

    // Reopen the same state and verify that a forged higher revision cannot
    // replace the production snapshot. The forged reply never leaves loopback.
    let coord = open();
    if let Some(old) = &previous {
        let error = old.sync(&coord, true).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::IntegrityMismatch);
        assert_eq!(fs::read(&active).unwrap(), original);
        println!("Rejected authentic older revision {prior_revision} after upgrade");
    }
    let mut forged: Value = serde_json::from_str(&snapshot.envelope.payload).unwrap();
    forged["revision"] = json!(feed.revision.saturating_add(1));
    let replay = Source {
        key: source.key,
        ..serve(&key(), forged, vec![])
    };
    assert_eq!(replay.directory(&coord).unwrap(), directory);
    let error = replay.sync(&coord, true).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::SignatureFailed);
    assert_eq!(fs::read(&active).unwrap(), original);

    // The one-shot server is gone. A scheduled check and every pack resolver
    // must work offline, without falling back to the built-in dictionaries.
    assert_eq!(
        replay.sync(&coord, false).await.unwrap().revision,
        feed.revision
    );
    let cached = load(&coord);
    assert_eq!(cached.revision, feed.revision);
    assert_eq!(cached.manifest_sha256, feed.manifest_sha256);
    let packs = active_pack_dir(&coord).expect("no active signed dictionaries");
    assert_eq!(packs, directory.join(format!("packs-{digest}")));
    assert!(!coord.managed_override_packs_dir().exists());
    let manifest = pinned_manifest(&packs, digest).unwrap();
    let apps = [TargetApp::Codex, TargetApp::Claude, TargetApp::Antigravity];
    assert_eq!(
        manifest.files.len(),
        apps.len() * PackLocale::bundled().len()
    );
    for app in apps {
        for &locale in PackLocale::bundled() {
            let entry = manifest
                .files
                .iter()
                .find(|entry| entry.app == app && entry.locale == locale)
                .unwrap_or_else(|| panic!("missing {app:?}/{locale:?}"));
            assert!(pack_matches(&packs, entry));
            let (pack, origin) = coord.resolve_localization_pack(None, app, locale).unwrap();
            assert_eq!(origin, SIGNED_CHANNEL, "{app:?}/{locale:?}");
            assert_eq!((pack.app, pack.locale), (app, locale));
            assert_eq!(pack.pack_version, entry.pack_version);
            println!("{app:?}/{locale:?} {} from {origin}", pack.pack_version);
        }
    }
}
