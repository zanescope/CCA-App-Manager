//! Suite E-#1 loopback HTTP network regression tests for `crates/engines/installer`:
//! - Remote plaintext `http://` rejection before any network I/O
//! - Cross-origin 3xx redirect blocking (`sink_hits == 0`)
//! - SHA-256 tamper rejection & `.part` deletion + automatic multi-source failover
//! - HTTP `Range` (`206 Partial Content`) resume from an existing `.part` file
//!
//! Uses only `127.0.0.1` ephemeral loopback TCP sockets (zero external network traffic).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

use installer::{
    download_verified_artifact, validate_download_url, CatalogAppEntry, CatalogAppKind,
    CatalogSource, DownloadOptions, InstallerError, InstallerKind,
};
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

fn spawn_single_http_server<F>(max_requests: usize, handler: F) -> (String, thread::JoinHandle<()>)
where
    F: Fn(&str) -> Vec<u8> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
    let addr = listener.local_addr().unwrap();
    let url = format!("http://127.0.0.1:{}", addr.port());
    let handle = thread::spawn(move || {
        for _ in 0..max_requests {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let resp = handler(&req);
            let _ = stream.write_all(&resp);
            let _ = stream.flush();
        }
    });
    (url, handle)
}

#[tokio::test]
async fn suite_e1_failover_range_resume_tamper_rejection_and_redirect_blocking() {
    // 1. Remote non-loopback `http://` MUST be rejected before any network call
    let err = validate_download_url("http://downloads.example.invalid/codex.zip").unwrap_err();
    assert!(matches!(err, InstallerError::InvalidUrl(_)), "got {err:?}");
    assert!(validate_download_url("https://downloads.example.invalid/codex.zip").is_ok());
    assert!(validate_download_url("http://127.0.0.1:9999/codex.zip").is_ok());

    let dir = fresh_temp_dir("suite-e1-net");
    let payload: Vec<u8> = (0..512u32).map(|i| (i % 251) as u8).collect();
    let expected_sha = sha256_hex(&payload);
    let expected_size = payload.len() as u64;

    // 2. Cross-origin redirect sink (MUST receive 0 hits!)
    let sink_hits = Arc::new(AtomicUsize::new(0));
    let sink_hits_bg = Arc::clone(&sink_hits);
    let (sink_base, _sink_handle) = spawn_single_http_server(1, move |_| {
        sink_hits_bg.fetch_add(1, Ordering::SeqCst);
        b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nEVIL".to_vec()
    });

    // Source 1: returns cross-origin 302 redirect to `sink_base`
    let redirect_target = format!("{sink_base}/hijacked.zip");
    let (redir_base, redir_handle) = spawn_single_http_server(1, move |_| {
        format!(
            "HTTP/1.1 302 Found\r\nLocation: {redirect_target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .into_bytes()
    });

    // Source 2: returns tampered bytes with same size (triggers SHA-256 mismatch + `.part` deletion!)
    let mut tampered = payload.clone();
    tampered[0] ^= 0xFF;
    let tampered_clone = tampered.clone();
    let (tamper_base, tamper_handle) = spawn_single_http_server(1, move |_| {
        let mut resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            tampered_clone.len()
        )
        .into_bytes();
        resp.extend_from_slice(&tampered_clone);
        resp
    });

    // Source 3: healthy mirror supporting HTTP `Range: bytes=N-` (`206 Partial Content`)
    let good_payload = payload.clone();
    let (good_base, good_handle) = spawn_single_http_server(2, move |req| {
        let range_start: Option<usize> = req.lines().find_map(|line| {
            let lower = line.to_ascii_lowercase();
            let rest = lower.strip_prefix("range:")?.trim();
            let bytes_spec = rest.strip_prefix("bytes=")?;
            let start_str = bytes_spec.split('-').next()?;
            start_str.parse::<usize>().ok()
        });
        if let Some(start) = range_start {
            let slice = &good_payload[start.min(good_payload.len())..];
            let mut resp = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                start,
                good_payload.len().saturating_sub(1),
                good_payload.len(),
                slice.len()
            )
            .into_bytes();
            resp.extend_from_slice(slice);
            resp
        } else {
            let mut resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                good_payload.len()
            )
            .into_bytes();
            resp.extend_from_slice(&good_payload);
            resp
        }
    });

    // Test A: Full multi-source failover (redirect blocked -> tamper rejected -> healthy mirror succeeds)
    let entry = CatalogAppEntry {
        id: "codex-desktop".into(),
        kind: CatalogAppKind::Desktop,
        platform: "windows-x64".into(),
        version: "1.2.0".into(),
        installer_kind: InstallerKind::PortableZip,
        size_bytes: expected_size,
        sha256: expected_sha.clone(),
        release_notes_url: None,
        system_product_id: None,
        binary_name: None,
        sources: vec![
            CatalogSource {
                kind: "mirror".into(),
                region_hint: Some("cn".into()),
                priority: 1,
                url: format!("{redir_base}/pkg.zip"),
            },
            CatalogSource {
                kind: "mirror".into(),
                region_hint: Some("cn".into()),
                priority: 2,
                url: format!("{tamper_base}/pkg.zip"),
            },
            CatalogSource {
                kind: "official".into(),
                region_hint: Some("global".into()),
                priority: 3,
                url: format!("{good_base}/pkg.zip"),
            },
        ],
    };
    let staging = dir.join("dl-staging");
    let opts = DownloadOptions {
        preferred_region: Some("cn".into()),
        allowed_redirect_hosts: Vec::new(),
        timeout_secs: 10,
        max_artifact_bytes: 1024 * 1024,
    };
    let artifact = download_verified_artifact(&entry, &staging, "failover-dl", &opts)
        .await
        .unwrap();

    assert_eq!(
        sink_hits.load(Ordering::SeqCst),
        0,
        "cross-origin redirect target MUST receive 0 hits!"
    );
    assert_eq!(artifact.failed_sources.len(), 2);
    assert_eq!(artifact.sha256, expected_sha);
    assert_eq!(artifact.size_bytes, expected_size);
    assert_eq!(fs::read(&artifact.path).unwrap(), payload);

    // Test B: HTTP `Range` resume from a pre-existing 64-byte `.part` file!
    let resume_part = staging.join("resume-dl.part");
    fs::write(&resume_part, &payload[..64]).unwrap();
    let resume_entry = CatalogAppEntry {
        sources: vec![CatalogSource {
            kind: "official".into(),
            region_hint: Some("global".into()),
            priority: 1,
            url: format!("{good_base}/pkg.zip"),
        }],
        ..entry
    };
    let resumed = download_verified_artifact(&resume_entry, &staging, "resume-dl", &opts)
        .await
        .unwrap();
    assert_eq!(resumed.resumed_from_bytes, 64);
    assert_eq!(resumed.sha256, expected_sha);
    assert_eq!(fs::read(&resumed.path).unwrap(), payload);
    assert!(
        !resume_part.exists(),
        ".part file must be finalized cleanly"
    );

    let _ = redir_handle.join();
    let _ = tamper_handle.join();
    let _ = good_handle.join();
    let _ = fs::remove_dir_all(&dir);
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

    let record = installer::get_managed_install(&shared, "link-test-app")
        .unwrap()
        .unwrap();
    let sel = installer::UninstallSelection::default();
    let plan = installer::build_uninstall_plan(&shared, &record, &sel, &[], &[]).unwrap();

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
    let _ = fs::remove_dir(&escape_link);
    #[cfg(unix)]
    let _ = fs::remove_file(&escape_link);
    let _ = fs::remove_dir_all(&dir);
}
