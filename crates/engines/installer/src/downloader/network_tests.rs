//! Suite E download transport fixtures. Only this test module permits loopback.
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

use super::{download_with_policy, DownloadPolicy, ResumePolicy};
use crate::{CatalogAppEntry, CatalogAppKind, CatalogSource, DownloadOptions, InstallerKind};
use http_transport::{AddressPolicy, CancellationToken};
use tx_engine::sha256_hex;

fn fixture_entry(url: String, data: &[u8]) -> CatalogAppEntry {
    CatalogAppEntry {
        id: "fixture".into(),
        kind: CatalogAppKind::Desktop,
        platform: "windows-x64".into(),
        version: "1.0.0".into(),
        installer_kind: InstallerKind::PortableZip,
        size_bytes: data.len() as u64,
        sha256: sha256_hex(data),
        release_notes_url: None,
        system_product_id: None,
        binary_name: None,
        sources: vec![CatalogSource {
            kind: "official".into(),
            region_hint: None,
            priority: 0,
            url,
        }],
    }
}

#[tokio::test]
async fn suite_e1_healthy_transfer_over_ninety_seconds_keeps_progressing() {
    use std::time::{Duration, Instant};
    let data = b"12345";
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/slow", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 4096];
        let _ = stream.read(&mut request).unwrap();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\n")
            .unwrap();
        for (i, byte) in data.iter().enumerate() {
            if i > 0 {
                thread::sleep(Duration::from_secs(23));
            }
            stream.write_all(&[*byte]).unwrap();
            stream.flush().unwrap();
        }
    });
    let staging = fresh_temp_dir("suite-e1-slow");
    let progress = std::sync::Mutex::new(Vec::new());
    let entry = fixture_entry(url, data);
    let started = Instant::now();
    let fixture = DownloadPolicy {
        pool: http_transport::PinnedClients::shared(),
        address_policy: AddressPolicy::PublicHttpsOrLocalService,
        redirect_hosts: &[],
    };
    let result = download_with_policy(
        &entry,
        &staging,
        "slow",
        &DownloadOptions::default(),
        &CancellationToken::new(),
        &|n, total| {
            assert_eq!(total, 5);
            progress.lock().unwrap().push(n);
        },
        &fixture,
    )
    .await
    .unwrap();
    assert!(started.elapsed() > Duration::from_secs(90));
    assert_eq!(fs::read(result.path).unwrap(), data);
    assert_eq!(progress.into_inner().unwrap(), [0, 1, 2, 3, 4, 5]);
    server.join().unwrap();
    fs::remove_dir_all(staging).unwrap();
}

#[tokio::test]
async fn cancelling_after_the_first_chunk_cleans_staging_and_never_publishes() {
    let data = b"ab";
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/file", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0; 1024];
        let _ = stream.read(&mut buf).unwrap();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\na")
            .unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(4)))
            .unwrap();
        let _ = stream.read(&mut buf);
    });
    let entry = fixture_entry(url, data);
    let opts = DownloadOptions::default();
    let staging = fresh_temp_dir("suite-e1-cancel");
    let fixture = DownloadPolicy {
        pool: http_transport::PinnedClients::shared(),
        address_policy: AddressPolicy::PublicHttpsOrLocalService,
        redirect_hosts: &[],
    };
    let cancel = CancellationToken::new();
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        download_with_policy(
            &entry,
            &staging,
            "interrupted",
            &opts,
            &cancel,
            &|n, _| {
                if n > 0 {
                    cancel.cancel();
                }
            },
            &fixture,
        ),
    )
    .await
    .unwrap();
    assert!(matches!(result, Err(crate::InstallerError::Cancelled)));
    assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);
    server.join().unwrap();
    fs::remove_dir_all(staging).unwrap();
}

#[test]
fn download_redirect_whitelist_is_exact_and_never_authorizes_nonpublic_targets() {
    let hosts = vec!["cdn.example.test".to_string()];
    let policy = DownloadPolicy {
        pool: http_transport::PinnedClients::shared(),
        address_policy: AddressPolicy::PublicHttps,
        redirect_hosts: &hosts,
    };
    let base = url::Url::parse("https://releases.example.test/a").unwrap();
    for (candidate, expected) in [
        ("https://releases.example.test/b", true),
        ("https://cdn.example.test/pkg", true),
        ("https://cdn.example.test.other/pkg", false),
        ("https://different.test/pkg", false),
        ("https://releases.example.test:8443/pkg", false),
        ("http://cdn.example.test/pkg", false),
        ("https://name:pass@cdn.example.test/pkg", false),
        ("https://127.0.0.1/pkg", false),
    ] {
        assert_eq!(
            policy.allows_redirect(&base, &url::Url::parse(candidate).unwrap()),
            expected,
            "{candidate}"
        );
    }
}

#[tokio::test]
async fn linked_staging_ancestor_and_verified_leaf_are_rejected_before_network_io() {
    let root = fresh_temp_dir("suite-e1-linked-stage");
    let outside = root.join("outside");
    fs::create_dir_all(outside.join("nested")).unwrap();
    fs::write(outside.join("keep"), b"unchanged").unwrap();
    let staging = root.join("staging");
    fs::create_dir(&staging).unwrap();
    for (link, dir) in [
        (root.join("alias"), root.join("alias/nested")),
        (staging.join("linked.verified"), staging),
    ] {
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .status()
            .unwrap()
            .success());
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let e = crate::download_verified_artifact(
            &fixture_entry("https://example.invalid/file".into(), b"payload"),
            &dir,
            "linked",
            &DownloadOptions::default(),
        )
        .await
        .unwrap_err();
        assert!(matches!(e, crate::InstallerError::UnsafePath(_)), "{e:?}");
        assert_eq!(fs::read(outside.join("keep")).unwrap(), b"unchanged");
        #[cfg(windows)]
        fs::remove_dir(link).unwrap();
        #[cfg(unix)]
        fs::remove_file(link).unwrap();
    }
    fs::remove_dir_all(root).unwrap();
}

async fn download_verified_artifact(
    entry: &CatalogAppEntry,
    staging: &std::path::Path,
    id: &str,
    options: &DownloadOptions,
) -> crate::Result<crate::DownloadedArtifact> {
    let fixture = DownloadPolicy {
        pool: http_transport::PinnedClients::shared(),
        address_policy: AddressPolicy::PublicHttpsOrLocalService,
        redirect_hosts: &[],
    };
    download_with_policy(
        entry,
        staging,
        id,
        options,
        &CancellationToken::new(),
        &|_, _| {},
        &fixture,
    )
    .await
}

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
                url: format!(
                    "{redir_base}/fixture_opaque_path/pkg.zip?fixture_signature=redact_me"
                ),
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
        resume_policy: ResumePolicy::AllowRestart,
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
    assert!(artifact
        .failed_sources
        .iter()
        .all(|s| !s.contains("redact_me") && !s.contains("fixture_opaque_path")));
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
#[path = "../../../../../tests/fixtures/tls_origin.rs"]
mod tls_fixture;

#[tokio::test]
async fn loopback_tls_date_is_not_a_time_anchor_and_agent_uses_package_version() {
    let response = "HTTP/1.1 200 OK\r\nDate: Mon, 07 Dec 2026 12:00:00 GMT\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
    let (origin, pool, server) = tls_fixture::tls_origin(vec![response.into()]);
    let (body, _, date) = super::fetch_bounded_bytes_with_options(
        &pool,
        &origin,
        16,
        10,
        AddressPolicy::PublicHttpsOrLocalService,
        &[],
        false,
        None,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    let requests = server.join().unwrap();
    let ua = requests[0].lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("user-agent")
            .then_some(value.trim())
    });
    assert_eq!(body, b"ok");
    assert_eq!(
        (date, ua),
        (
            None,
            Some(concat!("CCA-App-Manager/", env!("CARGO_PKG_VERSION")))
        )
    );
}

#[tokio::test]
async fn protected_partial_pausing_a_live_body_preserves_the_written_bytes() {
    let dir = fresh_temp_dir("pause-live");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let entry = fixture_entry(
        format!("http://{}/pkg", listener.local_addr().unwrap()),
        b"abcdefghij",
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut header = [0u8; 4096];
        let _ = stream.read(&mut header).unwrap();
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nabcdefgh",
            )
            .unwrap();
        stream.flush().unwrap();
        let _ = rx.recv_timeout(std::time::Duration::from_secs(10));
    });
    let opts = DownloadOptions {
        resume_policy: ResumePolicy::RequireRange,
        ..Default::default()
    };
    let fixture = DownloadPolicy {
        pool: http_transport::PinnedClients::shared(),
        address_policy: AddressPolicy::PublicHttpsOrLocalService,
        redirect_hosts: &[],
    };
    let pause = CancellationToken::new();
    let cancel = CancellationToken::new();
    let report = |written, _| {
        if written == 8 {
            pause.cancel();
        }
    };
    tokio::select! {
        biased;
        _ = pause.cancelled() => {},
        result = download_with_policy(&entry, &dir, "test", &opts, &cancel, &report, &fixture) => panic!("transfer ended before pause: {result:?}"),
    }
    tx.send(()).unwrap();
    server.join().unwrap();
    assert!(!cancel.is_cancelled());
    assert_eq!(fs::read(dir.join("test.part")).unwrap(), b"abcdefgh");
    let (base, finish) = spawn_single_http_server(1, |req| {
        assert!(req.to_ascii_lowercase().contains("range: bytes=8-"));
        b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 8-9/10\r\nContent-Length: 2\r\nConnection: close\r\n\r\nij".to_vec()
    });
    let backup = fixture_entry(base, b"abcdefghij");
    let output = download_verified_artifact(&backup, &dir, "test", &opts)
        .await
        .unwrap();
    finish.join().unwrap();
    assert_eq!(output.resumed_from_bytes, 8);
    assert_eq!(fs::read(output.path).unwrap(), b"abcdefghij");
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn protected_partial_survives_full_or_wrong_range_then_resumes_at_eighty_percent() {
    let dir = fresh_temp_dir("resume-eighty");
    let path = dir.join("hold.part");
    fs::write(&path, b"abcdefgh").unwrap();
    let opts = DownloadOptions {
        resume_policy: ResumePolicy::RequireRange,
        ..Default::default()
    };
    for response in [
        "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nabcdefghij",
        "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 7-9/10\r\nContent-Length: 3\r\nConnection: close\r\n\r\nhij",
    ] {
        let (origin, server) = spawn_single_http_server(1, move |req| {
            assert!(req.to_ascii_lowercase().contains("range: bytes=8-"));
            response.as_bytes().to_vec()
        });
        let entry = fixture_entry(origin, b"abcdefghij");
        let result = download_verified_artifact(&entry, &dir, "hold", &opts).await;
        assert!(matches!(result, Err(crate::InstallerError::ResumeUnsupported(8))));
        server.join().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"abcdefgh");
    }
    let (origin, server) = spawn_single_http_server(1, |req| {
        assert!(req.to_ascii_lowercase().contains("range: bytes=8-"));
        b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 8-9/10\r\nContent-Length: 2\r\nConnection: close\r\n\r\nij".to_vec()
    });
    let entry = fixture_entry(origin, b"abcdefghij");
    let output = download_verified_artifact(&entry, &dir, "hold", &opts)
        .await
        .unwrap();
    server.join().unwrap();
    assert_eq!(output.resumed_from_bytes, 8);
    assert_eq!(fs::read(output.path).unwrap(), b"abcdefghij");
    assert!(!path.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn protected_partial_restart_requires_current_offset_and_a_full_response() {
    let dir = fresh_temp_dir("resume-confirm");
    let path = dir.join("hold.part");
    fs::write(&path, b"abcdefgh").unwrap();
    let (origin, server) = spawn_single_http_server(2, |req| {
        if req.to_ascii_lowercase().contains("range:") {
            assert!(req.to_ascii_lowercase().contains("range: bytes=8-"));
        }
        b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nabcdefghij".to_vec()
    });
    let entry = fixture_entry(origin, b"abcdefghij");
    let mut opts = DownloadOptions {
        resume_policy: ResumePolicy::RestartAt(6),
        ..Default::default()
    };
    let stale = download_verified_artifact(&entry, &dir, "hold", &opts).await;
    assert!(matches!(
        stale,
        Err(crate::InstallerError::ResumeUnsupported(8))
    ));
    assert_eq!(fs::read(&path).unwrap(), b"abcdefgh");
    opts.resume_policy = ResumePolicy::RestartAt(8);
    let output = download_verified_artifact(&entry, &dir, "hold", &opts)
        .await
        .unwrap();
    server.join().unwrap();
    assert_eq!(output.resumed_from_bytes, 0);
    assert_eq!(fs::read(output.path).unwrap(), b"abcdefghij");
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn approved_cdn_redirect_revalidates_tls_and_forwards_only_anonymous_resume() {
    let redirect = tls_fixture::redirect("https://localhost:{fixture_port}/cdn?fixture_ticket=one");
    let partial = "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 1-1/2\r\nContent-Length: 1\r\nConnection: close\r\n\r\nb";
    let (origin, pool, server) = tls_fixture::tls_origin(vec![redirect, partial.into()]);
    let options = DownloadOptions {
        allowed_redirect_hosts: vec!["localhost".into()],
        ..Default::default()
    };
    let fixture = DownloadPolicy {
        pool: &pool,
        address_policy: AddressPolicy::PublicHttpsOrLocalService,
        redirect_hosts: &options.allowed_redirect_hosts,
    };
    let staging = fresh_temp_dir("suite-e1-cdn");
    fs::write(staging.join("cdn.part"), b"a").unwrap();
    let entry = fixture_entry(format!("{origin}/package?source_signature=private"), b"ab");
    let result = download_with_policy(
        &entry,
        &staging,
        "cdn",
        &options,
        &CancellationToken::new(),
        &|_, _| {},
        &fixture,
    )
    .await
    .unwrap();
    assert_eq!(result.resumed_from_bytes, 1);
    assert_eq!(fs::read(result.path).unwrap(), b"ab");
    assert!(!result.source_url.contains("private"));
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 2);
    for req in &requests {
        let lower = req.to_ascii_lowercase();
        assert!(lower.contains("range: bytes=1-"));
        for forbidden in ["authorization:", "cookie:", "x-api-key:", "referer:"] {
            assert!(!lower.contains(forbidden), "{forbidden}");
        }
    }
    assert!(requests[1].starts_with("GET /cdn?fixture_ticket=one "));
    assert!(!requests[1].contains("source_signature"));
    fs::remove_dir_all(staging).unwrap();
}
