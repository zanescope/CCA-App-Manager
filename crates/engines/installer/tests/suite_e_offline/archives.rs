use super::*;

#[test]
fn zip_extractor_rejects_zip_slip_symlinks_crc_corruption_and_zip_bomb() {
    let dir = fresh_temp_dir("zip-sec");

    // 1. Zip Slip `../evil.txt` rejected
    let slip_zip = build_raw_single_entry_zip("../evil.txt", b"pwned", 0o100644);
    let err = extract_zip_bytes_safely(&slip_zip, &dir.join("out_slip"), ExtractLimits::default())
        .unwrap_err();
    assert!(matches!(err, InstallerError::UnsafePath(_)), "got {err:?}");
    assert!(!dir.join("evil.txt").exists());

    // 2. Unix symlink entry (`S_IFLNK = 0o120000`) rejected
    let link_zip = build_raw_single_entry_zip("resources/link", b"/etc/passwd", 0o120777);
    let err = extract_zip_bytes_safely(&link_zip, &dir.join("out_link"), ExtractLimits::default())
        .unwrap_err();
    assert!(matches!(err, InstallerError::UnsafePath(_)), "got {err:?}");

    // 3a. Corrupted DEFLATE stream rejected
    let mut bad_deflate = zip_from_pairs(&[("app/readme.txt", b"hello world")]);
    bad_deflate[44] ^= 0xFF;
    let err = extract_zip_bytes_safely(
        &bad_deflate,
        &dir.join("out_deflate"),
        ExtractLimits::default(),
    )
    .unwrap_err();
    assert!(
        matches!(err, InstallerError::InvalidArchive(_)),
        "got {err:?}"
    );

    // 3b. Corrupted STORED payload CRC-32 rejected
    let mut bad_crc = build_raw_single_entry_zip("app/readme.txt", b"hello world", 0o100644);
    bad_crc[44] ^= 0xFF;
    let err = extract_zip_bytes_safely(&bad_crc, &dir.join("out_crc"), ExtractLimits::default())
        .unwrap_err();
    assert!(
        matches!(err, InstallerError::InvalidArchive(ref m) if m.contains("CRC-32")),
        "got {err:?}"
    );

    // 4. Anti-zip-bomb byte limit rejected
    let big_payload = vec![b'A'; 4096];
    let bomb_zip = zip_from_pairs(&[("big.bin", &big_payload)]);
    let strict_limits = ExtractLimits {
        max_files: 16,
        max_total_bytes: 1024,
    };
    let err =
        extract_zip_bytes_safely(&bomb_zip, &dir.join("out_bomb"), strict_limits).unwrap_err();
    assert!(
        matches!(err, InstallerError::InvalidArchive(_)),
        "got {err:?}"
    );

    // 5. Valid nested archive extracts cleanly
    let good_zip = zip_from_pairs(&[
        ("Codex.exe", b"MZ-demo-binary"),
        ("resources/app.asar", b"asar-demo-content"),
    ]);
    let out_good = dir.join("out_good");
    let summary = extract_zip_bytes_safely(&good_zip, &out_good, ExtractLimits::default()).unwrap();
    assert_eq!(summary.extracted_files, 2);
    assert_eq!(
        fs::read(out_good.join("resources/app.asar")).unwrap(),
        b"asar-demo-content"
    );

    let _ = fs::remove_dir_all(&dir);
}

// A streaming writer may reserve ZIP64 in the local header before learning a
// small file's actual length and write its central directory with 32-bit sizes.
fn streaming_zip64_fixture(
    payload: &[u8],
    local64: bool,
    central64: bool,
    signed: bool,
    declared_size: u64,
) -> Vec<u8> {
    let name = b"files/item";
    let source = zip_from_pairs(&[("files/item", payload)]);
    let compressed = u32::from_le_bytes(source[18..22].try_into().unwrap()) as usize;
    let crc = crc32fast::hash(payload);
    let local_end = 30 + name.len();
    let cd_start = local_end + compressed;
    let mut zip = source[..local_end].to_vec();
    zip[4..6].copy_from_slice(&(if local64 { 45u16 } else { 20u16 }).to_le_bytes());
    zip[6..8].copy_from_slice(&8u16.to_le_bytes());
    zip[14..26].fill(0);
    if local64 {
        zip[18..26].fill(0xff);
        zip[28..30].copy_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&[1, 0, 16, 0]);
        zip.extend_from_slice(&[0; 16]);
    }
    zip.extend_from_slice(&source[local_end..cd_start]);
    if signed {
        zip.extend_from_slice(&0x0807_4b50u32.to_le_bytes());
    }
    zip.extend_from_slice(&crc.to_le_bytes());
    if local64 {
        zip.extend_from_slice(&(compressed as u64).to_le_bytes());
        zip.extend_from_slice(&declared_size.to_le_bytes());
    } else {
        zip.extend_from_slice(&(compressed as u32).to_le_bytes());
        zip.extend_from_slice(&(declared_size as u32).to_le_bytes());
    }
    let directory = zip.len();
    let mut cd = source[cd_start..cd_start + 46 + name.len()].to_vec();
    cd[8..10].copy_from_slice(&8u16.to_le_bytes());
    if central64 {
        cd[6..8].copy_from_slice(&45u16.to_le_bytes());
        cd[20..28].fill(0xff);
        cd[30..32].copy_from_slice(&28u16.to_le_bytes());
        cd[42..46].fill(0xff);
        cd.extend_from_slice(&[1, 0, 24, 0]);
        cd.extend_from_slice(&declared_size.to_le_bytes());
        cd.extend_from_slice(&(compressed as u64).to_le_bytes());
        cd.extend_from_slice(&0u64.to_le_bytes());
    } else {
        cd[24..28].copy_from_slice(&(declared_size as u32).to_le_bytes());
    }
    zip.extend_from_slice(&cd);
    let mut eocd = source[source.len() - 22..].to_vec();
    if central64 {
        let zip64_offset = zip.len() as u64;
        zip.extend_from_slice(&0x0606_4b50u32.to_le_bytes());
        zip.extend_from_slice(&44u64.to_le_bytes());
        zip.extend_from_slice(&[45, 0, 45, 0]);
        zip.extend_from_slice(&[0; 8]);
        for n in [1, 1, cd.len() as u64, directory as u64] {
            zip.extend_from_slice(&n.to_le_bytes());
        }
        zip.extend_from_slice(&0x0706_4b50u32.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&zip64_offset.to_le_bytes());
        zip.extend_from_slice(&1u32.to_le_bytes());
        eocd[8..20].fill(0xff);
    } else {
        eocd[12..16].copy_from_slice(&(cd.len() as u32).to_le_bytes());
        eocd[16..20].copy_from_slice(&(directory as u32).to_le_bytes());
    }
    // A signature in a legal comment must not divert EOCD discovery.
    eocd[20..22].copy_from_slice(&4u16.to_le_bytes());
    zip.extend_from_slice(&eocd);
    zip.extend_from_slice(b"PK\x05\x06");
    zip
}

#[test]
fn streamed_zip32_and_zip64_validate_descriptors_bounds_and_actual_output() {
    let dir = fresh_temp_dir("zip64");
    // Cross many decoder windows in every fixture.
    let payload = "portable application resource\n"
        .repeat(70_000)
        .into_bytes();
    let archive = dir.join("portable.zip");
    for (tag, local64, central64) in [
        ("classic", false, false),
        ("local64", true, false),
        ("full64", true, true),
    ] {
        for signed in [false, true] {
            let zip =
                streaming_zip64_fixture(&payload, local64, central64, signed, payload.len() as u64);
            fs::write(&archive, zip).unwrap();
            let dest = dir.join(format!("{tag}-{signed}"));
            let result =
                installer::extract_zip_file_safely(&archive, &dest, ExtractLimits::default())
                    .unwrap();
            assert_eq!(
                (result.extracted_files, result.total_bytes),
                (1, payload.len() as u64)
            );
            assert_eq!(fs::read(dest.join("files/item")).unwrap(), payload);
        }
    }
    for (case, declared) in [("actual-exceeds", 16), ("large-claim", u64::MAX)] {
        fs::write(
            &archive,
            streaming_zip64_fixture(&payload, true, true, true, declared),
        )
        .unwrap();
        let dest = dir.join(case);
        let err = installer::extract_zip_file_safely(&archive, &dest, ExtractLimits::default())
            .unwrap_err();
        assert!(matches!(err, InstallerError::InvalidArchive(_)), "{err:?}");
        assert!(!dest.join("files/item").exists());
        if dest.join("files").exists() {
            assert_eq!(fs::read_dir(dest.join("files")).unwrap().count(), 0);
        }
    }
    let mut zip = streaming_zip64_fixture(&payload, true, true, true, payload.len() as u64);
    let descriptor = zip.windows(4).position(|v| v == b"PK\x07\x08").unwrap();
    zip[descriptor + 4] ^= 1;
    let err = extract_zip_bytes_safely(&zip, &dir.join("bad-descriptor"), ExtractLimits::default())
        .unwrap_err();
    assert!(matches!(err, InstallerError::InvalidArchive(msg) if msg.contains("Data Descriptor")));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn suite_e8_manifest_trust_separation_blocks_compromised_mirror() {
    let legit_manifest = CatalogManifest {
        allowed_redirect_hosts: vec![],
        schema_version: 1,
        published_at: "2026-11-24T00:00:00Z".into(),
        apps: vec![CatalogAppEntry {
            id: "codex-desktop".into(),
            kind: CatalogAppKind::Desktop,
            platform: "windows-x64".into(),
            version: "1.2.0".into(),
            installer_kind: InstallerKind::PortableZip,
            size_bytes: 1024,
            sha256: "a".repeat(64),
            release_notes_url: Some("https://example.invalid/notes".into()),
            system_product_id: None,
            binary_name: None,
            sources: vec![CatalogSource {
                kind: "mirror".into(),
                region_hint: Some("cn".into()),
                priority: 1,
                url: "https://mirror.example.invalid/codex-1.2.0.zip".into(),
            }],
        }],
    };
    let legit_bytes = serde_json::to_vec_pretty(&legit_manifest).unwrap();
    let pinned_sha = sha256_hex(&legit_bytes);

    let policy = CatalogTrustPolicy {
        expected_manifest_sha256: Some(pinned_sha.clone()),
        require_pinned_digest: true,
    };

    // Trusted pinned manifest verifies cleanly
    let verified =
        verify_and_parse_manifest(&legit_bytes, "pinned-catalog", None, &policy).unwrap();
    assert!(matches!(
        verified.provenance,
        ManifestProvenance::TrustedPinnedDigest { ref manifest_sha256, .. }
            if manifest_sha256 == &pinned_sha
    ));

    // Compromised mirror replaces BOTH archive URL and package SHA-256 inside its served manifest
    let mut poisoned = legit_manifest.clone();
    poisoned.apps[0].sha256 = "f".repeat(64);
    poisoned.apps[0].sources[0].url = "https://evil-mirror.example.invalid/backdoor.zip".into();
    let poisoned_bytes = serde_json::to_vec_pretty(&poisoned).unwrap();

    let err = verify_and_parse_manifest(&poisoned_bytes, "evil-mirror", None, &policy).unwrap_err();
    assert!(
        matches!(err, InstallerError::ManifestTrustMismatch { .. }),
        "compromised mirror must be blocked by pinned manifest digest, got {err:?}"
    );

    // Remote plaintext http:// inside manifest source URL is rejected structurally
    let mut insecure_manifest = legit_manifest;
    insecure_manifest.apps[0].sources[0].url = "http://mirror.example.invalid/plain.zip".into();
    let insecure_bytes = serde_json::to_vec_pretty(&insecure_manifest).unwrap();
    let open_policy = CatalogTrustPolicy {
        expected_manifest_sha256: Some(sha256_hex(&insecure_bytes)),
        require_pinned_digest: true,
    };
    let err =
        verify_and_parse_manifest(&insecure_bytes, "insecure", None, &open_policy).unwrap_err();
    assert!(matches!(err, InstallerError::InvalidUrl(_)), "got {err:?}");
}
