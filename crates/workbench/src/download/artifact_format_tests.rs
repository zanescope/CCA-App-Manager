use super::*;

const GITCODE: &str =
    "https://api.gitcode.com/api/v5/repos/test/mirror/releases/desktop-1.2/attach_files";

#[test]
fn mirrored_attachment_keeps_the_exact_format_on_each_route() {
    for (platform, name, suffix) in [
        ("macos-arm64", "Claude.dmg", ".dmg"),
        ("macos-x64", "Claude.pkg", ".pkg"),
        ("linux-x64", "Claude.DEB", ".deb"),
        ("linux-arm64", "Claude.rpm", ".rpm"),
        ("windows-x64", "Claude.msi", ".msi"),
        ("windows-arm64", "Claude.exe", ".exe"),
        ("windows-arm64", "Codex.msix", ".msix"),
    ] {
        let id = if name.starts_with("Codex") {
            "codex-desktop"
        } else {
            "claude-desktop"
        };
        for declared in [false, true] {
            let mut row = serde_json::json!({
                "id":id,"platform":platform,"version":"1.2.0","kind":"desktop",
                "installerKind":"native-installer","sizeBytes":321,"sha256":"ab".repeat(32),
                "sources":[
                    {"kind":"mirror","url":format!("https://github.com/test/mirror/releases/download/desktop-1.2/{name}")},
                    {"kind":"mirror","url":format!("{GITCODE}/{name}/download")},
                    {"kind":"mirror","url":format!("https://mirror.example.test/dl/{id}/1.2.0/{platform}/{name}")}
                ]
            });
            if declared {
                row["packageFormat"] = suffix[1..].into();
            }
            let raw = serde_json::to_vec(
                &serde_json::json!({"schemaVersion":1,"publishedAt":"2026-12-28","apps":[row]}),
            )
            .unwrap();
            let catalog = verify_and_parse_manifest(
                &raw,
                "fixture",
                None,
                &CatalogTrustPolicy {
                    expected_manifest_sha256: Some(tx_engine::sha256_hex(&raw)),
                    require_pinned_digest: true,
                },
            )
            .unwrap();
            let item = catalog.find_entry(id, platform).unwrap();
            assert_eq!(catalog.package_metadata(item).is_some(), declared);
            for source in &item.sources {
                let ext =
                    infer_artifact_extension(&source.url, item.installer_kind, &item.platform);
                assert_eq!(ext, suffix, "{}", source.url);
                let file = build_export_filename(id, Some(&item.version), platform, ext);
                assert_eq!(
                    allowed_installer_extension_for_platform(
                        &file,
                        platform.split_once('-').unwrap().0
                    ),
                    Some(suffix)
                );
            }
        }
    }
}

#[test]
fn opaque_routes_and_lookalikes_never_infer_a_launchable_mac_installer() {
    for url in [
        format!("{GITCODE}/Preview.dmg/download").replace("api.gitcode.com", "cdn.example.test"),
        format!("{GITCODE}/Preview.dmg/download")
            .replace("api.gitcode.com", "api.gitcode.com.example.test"),
        format!("{GITCODE}/Preview.dmg/download").replace("attach_files", "unrelated"),
        format!("{GITCODE}/a%2Fb.dmg/download"),
        format!("{GITCODE}/Preview.dmg/download/other"),
        format!("{GITCODE}/Preview.dmg/download").replace("https://", "http://"),
        format!("{GITCODE}/Preview.dmg/download")
            .replace("api.gitcode.com", "api.gitcode.com:9443"),
        "https://api.gitcode.com/download?filename=Preview.dmg".to_owned(),
    ] {
        assert_eq!(
            infer_artifact_extension(&url, InstallerKind::NativeInstaller, "macos-x64"),
            ".bin",
            "{url}"
        );
    }
}
