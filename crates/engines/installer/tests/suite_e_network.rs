//! Suite E public download policy and native junction regression tests.

use installer::{validate_download_url, InstallerError};
use std::fs;
use std::path::PathBuf;
use tx_engine::sha256_hex;

fn fresh_temp_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cca-{prefix}-{}-{}",
        std::process::id(),
        chrono::Utc::now()
            .timestamp_nanos_opt()
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis() * 1_000_000)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn production_download_sources_require_public_https() {
    for url in [
        "http://downloads.example.invalid/p",
        "http://127.0.0.1/p",
        "https://127.0.0.1/p",
        "https://[::1]/p",
        "https://localhost/p",
        "https://10.0.0.1/p",
        "https://[fd00::1]/p",
        "https://[::ffff:192.168.1.1]/p",
        "https://169.254.169.254/p",
        "https://name:pass@example.invalid/p",
    ] {
        assert!(
            matches!(
                validate_download_url(url),
                Err(InstallerError::InvalidUrl(_))
            ),
            "{url}"
        );
    }
    assert!(validate_download_url("https://downloads.example.invalid/p").is_ok());
}

struct NoopAudit;
impl tx_engine::AuditSink for NoopAudit {
    fn append_idempotent(
        &self,
        _record: tx_engine::AuditRecord,
    ) -> std::result::Result<(), String> {
        Ok(())
    }
}

#[test]
fn suite_e6_uninstall_blocks_ntfs_junction_and_symlink_escape() {
    use std::collections::BTreeMap;

    let dir = fresh_temp_dir("suite-e6-link");
    let shared = tx_engine::SharedStateRoot::with_base_dir(dir.join("shared"));
    let dest_root = dir.join("managed-app");

    let mut files = BTreeMap::new();
    files.insert("App.exe".to_string(), b"EXE".to_vec());
    let zip_bytes = installer::build_zip_from_files(&files).unwrap();
    let zip_path = dir.join("app.zip");
    fs::write(&zip_path, &zip_bytes).unwrap();
    let zip_sha = sha256_hex(&zip_bytes);

    installer::publish_portable_zip_install(
        &shared,
        "link-test-app",
        "demo",
        "1.0.0",
        &zip_path,
        &zip_sha,
        installer::ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: zip_sha.clone(),
        },
        &dest_root,
        &[],
        "pub-link-1",
        "community",
        &NoopAudit,
        None,
        installer::DirPublishFault::None,
    )
    .unwrap();

    let outside_secret = dir.join("outside-secret");
    fs::create_dir_all(&outside_secret).unwrap();
    let secret_file = outside_secret.join("precious.txt");
    fs::write(&secret_file, b"DO-NOT-DELETE").unwrap();

    let record = installer::get_managed_install(&shared, "link-test-app")
        .unwrap()
        .unwrap();
    let sel = installer::UninstallSelection::default();
    let plan = installer::build_uninstall_plan(&shared, &record, &sel, &[], &[]).unwrap();

    // A junction can appear between the preview and the deletion.
    let escape_link = dest_root.join("escape-link");
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &escape_link.to_string_lossy(),
                &outside_secret.to_string_lossy(),
            ])
            .status()
            .expect("failed to execute cmd /C mklink /J");
        assert!(status.success(), "mklink /J failed");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside_secret, &escape_link).expect("unix symlink failed");
    }

    assert!(matches!(
        installer::build_uninstall_plan(&shared, &record, &sel, &[], &[]),
        Err(InstallerError::UnsafePath(_))
    ));

    let err = installer::execute_uninstall_plan(
        &shared,
        &plan,
        &sel,
        None,
        None,
        "uninst-link-escape",
        "community",
        &NoopAudit,
    )
    .unwrap_err();
    assert!(
        matches!(err, InstallerError::UnsafePath(_)),
        "expected UnsafePath when uninstalling directory with NTFS junction/symlink, got {err:?}"
    );
    assert_eq!(
        fs::read(&secret_file).unwrap(),
        b"DO-NOT-DELETE",
        "external file behind junction/symlink MUST remain 100% intact!"
    );

    #[cfg(windows)]
    {
        // If the junction lies *above* an existing cache item, checking only
        // that item's metadata is insufficient. The physical target is L4.
        let linked_home = dir.join("linked-home");
        fs::rename(&escape_link, &linked_home).unwrap();
        let history = outside_secret.join("history");
        fs::create_dir(&history).unwrap();
        fs::write(history.join("sessions.jsonl"), b"KEEP").unwrap();
        let with_cache = installer::UninstallSelection {
            include_l3_caches: true,
            ..sel
        };
        let cache_plan = installer::build_uninstall_plan(
            &shared,
            &record,
            &with_cache,
            &[linked_home.join("history")],
            std::slice::from_ref(&outside_secret),
        )
        .unwrap();
        let result = installer::execute_uninstall_plan(
            &shared,
            &cache_plan,
            &with_cache,
            None,
            None,
            "uninst-linked-cache",
            "community",
            &NoopAudit,
        );
        assert!(
            matches!(result, Err(InstallerError::UnsafePath(_))),
            "{result:?}"
        );
        assert!(dest_root.join("App.exe").is_file());
        assert_eq!(fs::read(history.join("sessions.jsonl")).unwrap(), b"KEEP");
        fs::remove_dir(&linked_home).unwrap();
    }
    #[cfg(unix)]
    let _ = fs::remove_file(&escape_link);
    let _ = fs::remove_dir_all(&dir);
}
