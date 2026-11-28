//! Suite E offline regression tests for `crates/engines/installer`:
//! - ZIP security (Zip Slip, Unix symlink entry, CRC-32 corruption, zip-bomb cap)
//! - E3 & E5: Standalone CLI binary install / upgrade / uninstall & shared user PATH refcounting
//! - E4: Pre-creation target lock contention & native installer lost-exit-status reconciliation
//! - E6: Tiered L1-L4 safe uninstall preview/execution, L4 second confirmation, & symlink/junction escape rejection
//! - E7: Two-generation directory publish crash recovery (roll-forward & roll-back)
//! - E8: CatalogManifest vs download mirror trust separation
//!
//! Zero host mutation, zero network sockets (runs completely inside sandbox).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use installer::{
    build_uninstall_plan, build_zip_from_files, compute_dir_tree_fingerprint,
    execute_uninstall_plan, execute_uninstall_plan_with_fault, extract_zip_bytes_safely,
    get_managed_install, install_or_upgrade_cli_binary, list_managed_installs,
    publish_portable_zip_install, recover_interrupted_dir_publish_under_lock,
    run_or_reconcile_native_installer, uninstall_managed_cli, verify_and_parse_manifest,
    CatalogAppEntry, CatalogAppKind, CatalogManifest, CatalogSource, CatalogTrustPolicy,
    DirPublishFault, ExtractLimits, FilePathEnvStore, InstallerError, InstallerKind,
    ManifestProvenance, NativeExecOutcome, NativeInstallResolution, NativeInstallerDriver,
    NativeInstallerIntent, NativeIntentState, PathEnvStore, UninstallFault, UninstallSelection,
};
use tx_engine::{sha256_hex, AuditRecord, AuditSink, SharedStateRoot};

struct MemoryAuditSink {
    records: Mutex<Vec<AuditRecord>>,
}

impl MemoryAuditSink {
    fn new() -> Self {
        Self {
            records: Mutex::new(Vec::new()),
        }
    }
    fn snapshot(&self) -> Vec<AuditRecord> {
        self.records.lock().unwrap().clone()
    }
}

impl AuditSink for MemoryAuditSink {
    fn append_idempotent(&self, record: AuditRecord) -> std::result::Result<(), String> {
        let mut guard = self.records.lock().unwrap();
        if let Some(ref tx_id) = record.tx_id {
            if guard
                .iter()
                .any(|r| r.tx_id.as_deref() == Some(tx_id.as_str()) && r.action == record.action)
            {
                return Ok(());
            }
        }
        guard.push(record);
        Ok(())
    }
}

fn zip_from_pairs(pairs: &[(&str, &[u8])]) -> Vec<u8> {
    let mut map = BTreeMap::new();
    for (k, v) in pairs {
        map.insert((*k).to_string(), v.to_vec());
    }
    build_zip_from_files(&map).unwrap()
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

/// Craft a raw single-entry STORED ZIP with custom filename and Unix external file attributes
/// (for testing Zip Slip and Unix `S_IFLNK` symlink rejection).
fn build_raw_single_entry_zip(name: &str, payload: &[u8], unix_mode: u32) -> Vec<u8> {
    let name_bytes = name.as_bytes();
    let crc = crc32fast::hash(payload);
    let len = payload.len() as u32;
    let mut out = Vec::new();
    // Local file header
    out.extend_from_slice(&0x04034b50u32.to_le_bytes());
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // STORED
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(name_bytes);
    out.extend_from_slice(payload);

    let cd_offset = out.len() as u32;
    // Central directory header
    out.extend_from_slice(&0x02014b50u32.to_le_bytes());
    out.extend_from_slice(&((3u16 << 8) | 20u16).to_le_bytes()); // version made by: Unix (3)
    out.extend_from_slice(&20u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(unix_mode << 16).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(name_bytes);
    let cd_size = out.len() as u32 - cd_offset;

    // End of central directory
    out.extend_from_slice(&0x06054b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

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

#[test]
fn suite_e3_and_e5_cli_lifecycle_and_shared_path_refcount() {
    let dir = fresh_temp_dir("suite-e3-e5");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let managed_bin = dir.join("managed-bin");
    let staging = dir.join("staging");
    let user_codex_cfg = dir.join("home/.codex/config.toml");
    let user_claude_cfg = dir.join("home/.claude/settings.json");
    fs::create_dir_all(&staging).unwrap();
    fs::create_dir_all(user_codex_cfg.parent().unwrap()).unwrap();
    fs::create_dir_all(user_claude_cfg.parent().unwrap()).unwrap();
    let original_codex_cfg = b"# user config\nmodel = \"o3\"\n";
    let original_claude_cfg = br#"{"theme":"dark"}"#;
    fs::write(&user_codex_cfg, original_codex_cfg).unwrap();
    fs::write(&user_claude_cfg, original_claude_cfg).unwrap();

    let path_store = FilePathEnvStore::new(dir.join("user-path.txt"));
    path_store
        .write_entries(&[PathBuf::from("C:/ExistingUserTools")])
        .unwrap();
    let audit = MemoryAuditSink::new();

    // 1. Install codex CLI v1.0.0
    let codex_v1 = staging.join("codex-v1.bin");
    fs::write(&codex_v1, b"CODEX-CLI-V1").unwrap();
    let codex_v1_sha = sha256_hex(b"CODEX-CLI-V1");
    let res1 = install_or_upgrade_cli_binary(
        &shared,
        "codex-cli",
        "codex-cli",
        "1.0.0",
        "codex.exe",
        &codex_v1,
        &codex_v1_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: codex_v1.clone(),
            manifest_sha256: codex_v1_sha.clone(),
        },
        &managed_bin,
        &path_store,
        "cli-codex-1",
        "community",
        &audit,
    )
    .unwrap();
    assert!(res1.added_path_entry);
    assert_eq!(fs::read(&res1.binary_path).unwrap(), b"CODEX-CLI-V1");
    assert_eq!(path_store.read_entries().unwrap().len(), 2);

    // 2. Upgrade codex CLI to v1.1.0 (PATH entry must NOT duplicate)
    let codex_v2 = staging.join("codex-v2.bin");
    fs::write(&codex_v2, b"CODEX-CLI-V1.1").unwrap();
    let codex_v2_sha = sha256_hex(b"CODEX-CLI-V1.1");
    let res2 = install_or_upgrade_cli_binary(
        &shared,
        "codex-cli",
        "codex-cli",
        "1.1.0",
        "codex.exe",
        &codex_v2,
        &codex_v2_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: codex_v2.clone(),
            manifest_sha256: codex_v2_sha.clone(),
        },
        &managed_bin,
        &path_store,
        "cli-codex-2",
        "community",
        &audit,
    )
    .unwrap();
    assert!(!res2.added_path_entry);
    assert_eq!(fs::read(&res2.binary_path).unwrap(), b"CODEX-CLI-V1.1");
    assert_eq!(path_store.read_entries().unwrap().len(), 2);
    assert_eq!(
        get_managed_install(&shared, "codex-cli")
            .unwrap()
            .unwrap()
            .version,
        "1.1.0"
    );

    // 3. Install claude CLI sharing the EXACT same `managed_bin` directory (Suite E-#5)
    let claude_v1 = staging.join("claude-v1.bin");
    fs::write(&claude_v1, b"CLAUDE-CODE-V2").unwrap();
    let claude_sha = sha256_hex(b"CLAUDE-CODE-V2");
    let res3 = install_or_upgrade_cli_binary(
        &shared,
        "claude-cli",
        "claude-code",
        "2.0.0",
        "claude.exe",
        &claude_v1,
        &claude_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: claude_v1.clone(),
            manifest_sha256: claude_sha.clone(),
        },
        &managed_bin,
        &path_store,
        "cli-claude-1",
        "community",
        &audit,
    )
    .unwrap();
    assert!(!res3.added_path_entry);
    assert_eq!(path_store.read_entries().unwrap().len(), 2);

    // 4. Uninstall `codex-cli`: binary removed, BUT `managed_bin` MUST remain in PATH for `claude-cli`!
    let removed_path_1 = uninstall_managed_cli(
        &shared,
        "codex-cli",
        &path_store,
        "cli-codex-uninst",
        "community",
        &audit,
    )
    .unwrap();
    assert!(
        removed_path_1.is_empty(),
        "shared PATH entry must be preserved while claude-cli still references it"
    );
    assert!(!res2.binary_path.exists());
    assert!(res3.binary_path.exists());
    assert_eq!(path_store.read_entries().unwrap().len(), 2);

    // 5. Uninstall `claude-cli`: binary removed AND `managed_bin` now removed from PATH!
    // Pre-existing `C:/ExistingUserTools` must stay untouched.
    let removed_path_2 = uninstall_managed_cli(
        &shared,
        "claude-cli",
        &path_store,
        "cli-claude-uninst",
        "community",
        &audit,
    )
    .unwrap();
    assert_eq!(removed_path_2.len(), 1);
    assert!(!res3.binary_path.exists());
    let final_path = path_store.read_entries().unwrap();
    assert_eq!(final_path, vec![PathBuf::from("C:/ExistingUserTools")]);

    // 6. User global configs untouched throughout the entire lifecycle
    assert_eq!(fs::read(&user_codex_cfg).unwrap(), original_codex_cfg);
    assert_eq!(fs::read(&user_claude_cfg).unwrap(), original_claude_cfg);

    let _ = fs::remove_dir_all(&dir);
}

struct MockNativeDriver {
    installed_version: Mutex<Option<String>>,
    invocations: AtomicUsize,
    fail_next_queries: Mutex<usize>,
    next_outcome: Mutex<NativeExecOutcome>,
}

impl NativeInstallerDriver for MockNativeDriver {
    fn query_installed_version(&self, _product_id: &str) -> installer::Result<Option<String>> {
        let mut fail_count = self.fail_next_queries.lock().unwrap();
        if *fail_count > 0 {
            *fail_count -= 1;
            return Err(InstallerError::PreconditionFailed(
                "simulated transient OS version query failure".into(),
            ));
        }
        Ok(self.installed_version.lock().unwrap().clone())
    }

    fn run_installer(
        &self,
        _installer_path: &Path,
        _product_id: &str,
        expected_version: &str,
    ) -> installer::Result<NativeExecOutcome> {
        self.invocations.fetch_add(1, Ordering::SeqCst);
        let outcome = *self.next_outcome.lock().unwrap();
        // Simulate installer succeeding on the OS side even when CCA crashes and loses exit status!
        if matches!(
            outcome,
            NativeExecOutcome::Succeeded | NativeExecOutcome::LostExitStatus
        ) {
            *self.installed_version.lock().unwrap() = Some(expected_version.to_string());
        }
        Ok(outcome)
    }

    fn run_uninstaller(&self, _product_id: &str) -> installer::Result<NativeExecOutcome> {
        *self.installed_version.lock().unwrap() = None;
        Ok(NativeExecOutcome::Succeeded)
    }
}

#[test]
fn suite_e4_pre_creation_lock_race_and_native_installer_lost_exit_status() {
    let dir = fresh_temp_dir("suite-e4");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();

    // Part A: Pre-creation lock contention on a directory that does NOT exist yet!
    let dest_root = dir.join("future-portable-app");
    assert!(!dest_root.exists());

    let zip_bytes = zip_from_pairs(&[("app.txt", b"hello-v1")]);
    let zip_path = dir.join("app-v1.zip");
    fs::write(&zip_path, &zip_bytes).unwrap();
    let zip_sha = sha256_hex(&zip_bytes);

    let holder = shared
        .try_acquire_lock(&dest_root, "community", "holder-1", "first-install")
        .unwrap();

    // Concurrent caller trying to install to the same non-existent directory hits the exact same lock!
    let race_err = publish_portable_zip_install(
        &shared,
        "demo-app",
        "demo",
        "1.0.0",
        &zip_path,
        &zip_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: zip_sha.clone(),
        },
        &dest_root,
        &[],
        "contender-2",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap_err();
    assert!(
        matches!(
            race_err,
            InstallerError::Tx(tx_engine::TxError::TargetLocked { .. })
        ),
        "expected TargetLocked on pre-creation race, got {race_err:?}"
    );
    assert!(
        !dest_root.exists(),
        "failed contender must never create or mutate target directory"
    );
    drop(holder);

    // Part B: Native installer returns LostExitStatus after actually installing v2.0.0 ->
    // restart queries actual version FIRST and reconciles WITHOUT re-running installer!
    let installer_exe = dir.join("ClaudeSetup-2.0.0.exe");
    fs::write(&installer_exe, b"FAKE-NATIVE-INSTALLER").unwrap();
    let installer_sha = sha256_hex(b"FAKE-NATIVE-INSTALLER");

    let driver = MockNativeDriver {
        installed_version: Mutex::new(Some("1.0.0".into())),
        invocations: AtomicUsize::new(0),
        fail_next_queries: Mutex::new(0),
        next_outcome: Mutex::new(NativeExecOutcome::LostExitStatus),
    };

    let err = run_or_reconcile_native_installer(
        &shared,
        "claude-desktop",
        "claude",
        "anthropic.claude",
        "2.0.0",
        &installer_exe,
        &installer_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: installer_exe.clone(),
            manifest_sha256: installer_sha.clone(),
        },
        &driver,
        "native-tx-1",
        "community",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(err, InstallerError::ManualReviewRequired(_)));
    assert_eq!(driver.invocations.load(Ordering::SeqCst), 1);

    // Delete the temporary installer file BEFORE restart to prove recovery inspects OS version first!
    fs::remove_file(&installer_exe).unwrap();

    // Restart reconciliation: must inspect actual version (2.0.0) and NEVER invoke installer again!
    let resolution = run_or_reconcile_native_installer(
        &shared,
        "claude-desktop",
        "claude",
        "anthropic.claude",
        "2.0.0",
        &installer_exe,
        &installer_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: installer_exe.clone(),
            manifest_sha256: installer_sha.clone(),
        },
        &driver,
        "native-tx-2",
        "community",
        &audit,
    )
    .unwrap();
    assert_eq!(
        resolution,
        NativeInstallResolution::ReconciledAlreadyInstalled {
            version: "2.0.0".into(),
            invoked_installer: false,
        }
    );
    assert_eq!(
        driver.invocations.load(Ordering::SeqCst),
        1,
        "installer must NOT be relaunched after version reconciliation"
    );
    assert_eq!(
        get_managed_install(&shared, "claude-desktop")
            .unwrap()
            .unwrap()
            .version,
        "2.0.0"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn suite_e6_tiered_uninstall_preserves_user_data_enforces_l4_and_blocks_traversal() {
    let dir = fresh_temp_dir("suite-e6");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();

    let dest_root = dir.join("managed-app");
    let zip_bytes = zip_from_pairs(&[("App.exe", b"EXE-V1"), ("resources/app.asar", b"ASAR-V1")]);
    let zip_path = dir.join("app-v1.zip");
    fs::write(&zip_path, &zip_bytes).unwrap();
    let zip_sha = sha256_hex(&zip_bytes);

    publish_portable_zip_install(
        &shared,
        "demo-desktop",
        "demo",
        "1.0.0",
        &zip_path,
        &zip_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: zip_sha.clone(),
        },
        &dest_root,
        &[],
        "pub-1",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    // Create simulated L2 backups, L3 cache, L4 user data (config + chats), and external secret dir
    let (_, state_dir) = shared.install_dir_for(&dest_root).unwrap();
    let backups_dir = shared.backups_dir_for(&state_dir);
    fs::create_dir_all(&backups_dir).unwrap();
    fs::write(backups_dir.join("backup-manifest.json"), b"{}").unwrap();

    let cache_dir = dir.join("app-cache");
    fs::create_dir_all(&cache_dir).unwrap();
    fs::write(cache_dir.join("bytecode.bin"), b"cache-bytes").unwrap();

    let user_data_dir = dir.join("user-home-codex");
    fs::create_dir_all(&user_data_dir).unwrap();
    fs::write(user_data_dir.join("config.toml"), b"model = \"o3\"\n").unwrap();
    fs::write(user_data_dir.join("chats.sqlite"), b"precious-chat-history").unwrap();

    let outside_secret = dir.join("outside-secret");
    fs::create_dir_all(&outside_secret).unwrap();
    let secret_file = outside_secret.join("do-not-delete.txt");
    fs::write(&secret_file, b"TOP-SECRET-USER-FILE").unwrap();

    let record = get_managed_install(&shared, "demo-desktop")
        .unwrap()
        .unwrap();

    // 1. L4 without second confirmation MUST fail before deleting anything
    let unconfirmed_l4 = UninstallSelection {
        include_l2_tool_state: true,
        include_l3_caches: false,
        include_l4_user_data: true,
        confirm_l4_data_loss: false,
    };
    let l4_plan = build_uninstall_plan(
        &shared,
        &record,
        &unconfirmed_l4,
        &[cache_dir.clone()],
        &[user_data_dir.clone()],
    )
    .unwrap();
    assert!(l4_plan.l4_confirmation_required);
    let err = execute_uninstall_plan(
        &shared,
        &l4_plan,
        &unconfirmed_l4,
        None,
        None,
        "uninst-l4-blocked",
        "community",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(err, InstallerError::L4ConfirmationRequired));
    assert!(dest_root.exists());
    assert!(user_data_dir.join("chats.sqlite").exists());

    // 2. Path traversal item (`..`) injected into UninstallPlan MUST be rejected before deleting anything!
    let default_sel = UninstallSelection::default();
    let default_plan = build_uninstall_plan(
        &shared,
        &record,
        &default_sel,
        &[cache_dir.clone()],
        &[user_data_dir.clone()],
    )
    .unwrap();
    assert_eq!(
        default_plan.preserved_user_data,
        vec![user_data_dir.clone()]
    );
    assert!(!default_plan.l4_confirmation_required);

    // 2a. Tampered plan (extra injected item) is rejected by `plan_digest` mismatch!
    let mut tampered_plan = default_plan.clone();
    tampered_plan.items.push(installer::UninstallPlanItem {
        tier: installer::UninstallTier::L2ToolState,
        path: dest_root.join("..").join("outside-secret"),
        description: "malicious traversal".into(),
        bytes: 0,
        will_remove: true,
    });
    let err = execute_uninstall_plan(
        &shared,
        &tampered_plan,
        &default_sel,
        None,
        None,
        "uninst-tampered-blocked",
        "community",
        &audit,
    )
    .unwrap_err();
    assert!(
        matches!(err, InstallerError::PreconditionFailed(_)),
        "expected PreconditionFailed on tampered plan digest, got {err:?}"
    );

    // 2b. Path traversal item (`..`) in a freshly built L3 cache plan is rejected with UnsafePath!
    let l3_traversal_sel = UninstallSelection {
        include_l3_caches: true,
        ..UninstallSelection::default()
    };
    let traversal_plan = build_uninstall_plan(
        &shared,
        &record,
        &l3_traversal_sel,
        &[dest_root.join("..").join("outside-secret")],
        &[user_data_dir.clone()],
    )
    .unwrap();
    let err = execute_uninstall_plan(
        &shared,
        &traversal_plan,
        &l3_traversal_sel,
        None,
        None,
        "uninst-traversal-blocked",
        "community",
        &audit,
    )
    .unwrap_err();
    assert!(
        matches!(err, InstallerError::Tx(tx_engine::TxError::UnsafePath(_))),
        "expected UnsafePath on traversal item, got {err:?}"
    );
    assert_eq!(
        fs::read(&secret_file).unwrap(),
        b"TOP-SECRET-USER-FILE",
        "external target behind traversal MUST NEVER be deleted!"
    );

    // 3. Execute default L1+L2 uninstall -> L1 & L2 deleted, L3 & L4 100% preserved!
    let report = execute_uninstall_plan(
        &shared,
        &default_plan,
        &default_sel,
        None,
        None,
        "uninst-default-ok",
        "community",
        &audit,
    )
    .unwrap();
    assert!(!dest_root.exists(), "L1 app body should be removed");
    assert!(!backups_dir.exists(), "L2 tool backups should be removed");
    assert!(
        cache_dir.join("bytecode.bin").exists(),
        "L3 cache was unchecked and should remain"
    );
    assert_eq!(
        fs::read(user_data_dir.join("config.toml")).unwrap(),
        b"model = \"o3\"\n"
    );
    assert_eq!(
        fs::read(user_data_dir.join("chats.sqlite")).unwrap(),
        b"precious-chat-history"
    );
    assert_eq!(report.preserved_user_data, vec![user_data_dir]);
    assert!(list_managed_installs(&shared).unwrap().is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn suite_e7_two_generation_dir_publish_crash_roll_forward_and_roll_back() {
    let dir = fresh_temp_dir("suite-e7");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("codex-portable");

    let make_zip = |name: &str, ver: &str| {
        let content = format!("payload-{ver}");
        let bytes = zip_from_pairs(&[
            ("Codex.exe", format!("exe-{ver}").as_bytes()),
            ("resources/app.asar", content.as_bytes()),
        ]);
        let path = dir.join(name);
        fs::write(&path, &bytes).unwrap();
        let sha = sha256_hex(&bytes);
        (path, sha)
    };

    // 1. Fresh install v1.0.0
    let (zip_v1, sha_v1) = make_zip("v1.zip", "1.0.0");
    publish_portable_zip_install(
        &shared,
        "codex-app",
        "codex",
        "1.0.0",
        &zip_v1,
        &sha_v1,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v1.clone(),
            manifest_sha256: sha_v1.clone(),
        },
        &dest,
        &[],
        "pub-v1",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();
    assert_eq!(
        fs::read(dest.join("resources/app.asar")).unwrap(),
        b"payload-1.0.0"
    );

    // 2. Branch A (Roll-forward): Upgrade v1 -> v2 crashes right after moving v1 to `.old`
    //    and BEFORE renaming `.new` to `dest`!
    let (zip_v2, sha_v2) = make_zip("v2.zip", "2.0.0");
    let crash_err = publish_portable_zip_install(
        &shared,
        "codex-app",
        "codex",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest,
        &[],
        "pub-v2",
        "community",
        &audit,
        None,
        DirPublishFault::AfterOldMovedBeforeNewPublished,
    )
    .unwrap_err();
    assert!(crash_err
        .to_string()
        .contains("AfterOldMovedBeforeNewPublished"));
    assert!(
        !dest.exists(),
        "target dir should be absent at the mid-swap crash point"
    );

    // Retry publish v2 -> detects intact `.new` fingerprint and rolls forward cleanly!
    let recovered_v2 = publish_portable_zip_install(
        &shared,
        "codex-app",
        "codex",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest,
        &[],
        "pub-v2-retry",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();
    assert!(recovered_v2.recovered_from_interrupted_publish);
    assert!(!recovered_v2.rolled_back_to_previous);
    assert_eq!(recovered_v2.version, "2.0.0");
    assert_eq!(
        fs::read(dest.join("resources/app.asar")).unwrap(),
        b"payload-2.0.0"
    );
    let v2_fp = compute_dir_tree_fingerprint(&dest).unwrap();

    // Audit recorded pub-v2 exactly once (idempotent!)
    let v2_audits: Vec<_> = audit
        .snapshot()
        .into_iter()
        .filter(|r| r.tx_id.as_deref() == Some("pub-v2"))
        .collect();
    assert_eq!(v2_audits.len(), 1);

    // 3. Branch B (Roll-back): Upgrade v2 -> v3 crashes at `AfterOldMovedBeforeNewPublished`,
    //    AND `.new` is corrupted before restart -> recovery MUST roll back cleanly to intact v2.0.0!
    let (zip_v3, sha_v3) = make_zip("v3.zip", "3.0.0");
    let _ = publish_portable_zip_install(
        &shared,
        "codex-app",
        "codex",
        "3.0.0",
        &zip_v3,
        &sha_v3,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v3.clone(),
            manifest_sha256: sha_v3.clone(),
        },
        &dest,
        &[],
        "pub-v3",
        "community",
        &audit,
        None,
        DirPublishFault::AfterOldMovedBeforeNewPublished,
    )
    .unwrap_err();
    assert!(!dest.exists());

    // Tamper with `.new` staging dir so roll-forward fingerprint check fails
    let staging_v3 = tx_engine::tx_scoped_sibling_path(&dest, "pub-v3", "new");
    fs::write(staging_v3.join("resources/app.asar"), b"CORRUPTED-V3").unwrap();

    let lock = shared
        .try_acquire_lock(&dest, "community", "recover-v3", "recover")
        .unwrap();
    let rolled_back = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
        .unwrap()
        .expect("should recover interrupted publish");
    drop(lock);

    assert!(rolled_back.recovered_from_interrupted_publish);
    assert!(rolled_back.rolled_back_to_previous);
    assert_eq!(
        fs::read(dest.join("resources/app.asar")).unwrap(),
        b"payload-2.0.0"
    );
    assert_eq!(compute_dir_tree_fingerprint(&dest).unwrap(), v2_fp);
    assert!(!staging_v3.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_1_first_install_refuses_unmanaged_non_empty_directory_and_wrong_app_upgrade() {
    let dir = fresh_temp_dir("p1-1-unmanaged");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();

    // 1. Pre-existing unmanaged non-empty directory with user's precious files
    let user_docs = dir.join("user-folder");
    fs::create_dir_all(user_docs.join("sub")).unwrap();
    fs::write(user_docs.join("notes.txt"), b"IMPORTANT-USER-NOTES").unwrap();
    fs::write(user_docs.join("sub/photo.bin"), b"PHOTO-BYTES").unwrap();

    let zip_bytes = zip_from_pairs(&[("App.exe", b"EXE-V1")]);
    let zip_path = dir.join("app.zip");
    fs::write(&zip_path, &zip_bytes).unwrap();
    let zip_sha = sha256_hex(&zip_bytes);

    let err = publish_portable_zip_install(
        &shared,
        "codex-app",
        "codex",
        "1.0.0",
        &zip_path,
        &zip_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: zip_sha.clone(),
        },
        &user_docs,
        &[],
        "pub-unmanaged",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap_err();
    assert!(matches!(err, InstallerError::PreconditionFailed(_)));
    assert_eq!(
        fs::read(user_docs.join("notes.txt")).unwrap(),
        b"IMPORTANT-USER-NOTES"
    );
    assert_eq!(
        fs::read(user_docs.join("sub/photo.bin")).unwrap(),
        b"PHOTO-BYTES"
    );
    assert!(!user_docs.join("App.exe").exists());

    // 2. Install `app_a` into a clean directory, then try to "upgrade" same dir as `app_b` -> REFUSED!
    let managed_dir = dir.join("managed-app");
    publish_portable_zip_install(
        &shared,
        "app-a-id",
        "codex",
        "1.0.0",
        &zip_path,
        &zip_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: zip_sha.clone(),
        },
        &managed_dir,
        &[],
        "pub-a",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    let wrong_app_err = publish_portable_zip_install(
        &shared,
        "app-a-id",
        "claude",
        "2.0.0",
        &zip_path,
        &zip_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: zip_sha.clone(),
        },
        &managed_dir,
        &[],
        "pub-wrong-app",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap_err();
    assert!(matches!(
        wrong_app_err,
        InstallerError::PreconditionFailed(_)
    ));
    assert_eq!(
        get_managed_install(&shared, "app-a-id")
            .unwrap()
            .unwrap()
            .app_id,
        "codex"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_2_default_uninstall_refuses_same_root_and_nested_l4_user_data() {
    let dir = fresh_temp_dir("p1-2-overlap");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("codex-dir");

    let zip_bytes = zip_from_pairs(&[("Codex.exe", b"EXE-V1")]);
    let zip_path = dir.join("codex.zip");
    fs::write(&zip_path, &zip_bytes).unwrap();
    let zip_sha = sha256_hex(&zip_bytes);

    publish_portable_zip_install(
        &shared,
        "codex-overlap",
        "codex",
        "1.0.0",
        &zip_path,
        &zip_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: zip_sha.clone(),
        },
        &dest,
        &[],
        "pub-overlap",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    // Seed user config & chats directly in `dest` (same root) AND in `dest/user_home` (nested)!
    let nested_home = dest.join("user_home");
    fs::create_dir_all(&nested_home).unwrap();
    fs::write(dest.join("config.toml"), b"model = \"o3\"\n").unwrap();
    fs::write(nested_home.join("state_5.sqlite"), b"NESTED-CHATS").unwrap();

    let record = get_managed_install(&shared, "codex-overlap")
        .unwrap()
        .unwrap();
    let default_sel = UninstallSelection::default();

    // Case A: CODEX_HOME == install_root
    let err_same =
        build_uninstall_plan(&shared, &record, &default_sel, &[], &[dest.clone()]).unwrap_err();
    assert!(matches!(err_same, InstallerError::PreconditionFailed(_)));
    assert_eq!(
        fs::read(dest.join("config.toml")).unwrap(),
        b"model = \"o3\"\n"
    );

    // Case B: CODEX_HOME nested inside install_root
    let err_nested =
        build_uninstall_plan(&shared, &record, &default_sel, &[], &[nested_home.clone()])
            .unwrap_err();
    assert!(matches!(err_nested, InstallerError::PreconditionFailed(_)));
    assert_eq!(
        fs::read(nested_home.join("state_5.sqlite")).unwrap(),
        b"NESTED-CHATS"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_3_rename_to_journal_crash_windows_recover_cleanly_on_restart() {
    let dir = fresh_temp_dir("p1-3-rename-windows");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();

    let make_zip = |name: &str, ver: &str| {
        let bytes = zip_from_pairs(&[
            ("Codex.exe", format!("exe-{ver}").as_bytes()),
            ("resources/app.asar", format!("asar-{ver}").as_bytes()),
        ]);
        let path = dir.join(name);
        fs::write(&path, &bytes).unwrap();
        let sha = sha256_hex(&bytes);
        (path, sha)
    };

    // Window 1 (Fresh install): crash right after `rename(staging, dest)` BEFORE `NewPublished` journal!
    let dest_fresh = dir.join("fresh-app");
    let (zip_v1, sha_v1) = make_zip("v1.zip", "1.0.0");
    let err = publish_portable_zip_install(
        &shared,
        "fresh-id",
        "codex",
        "1.0.0",
        &zip_v1,
        &sha_v1,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v1.clone(),
            manifest_sha256: sha_v1.clone(),
        },
        &dest_fresh,
        &[],
        "tx-fresh-win",
        "community",
        &audit,
        None,
        DirPublishFault::AfterNewRenamedBeforeNewPublishedJournal,
    )
    .unwrap_err();
    assert!(err
        .to_string()
        .contains("AfterNewRenamedBeforeNewPublishedJournal"));
    assert!(dest_fresh.is_dir());
    assert!(get_managed_install(&shared, "fresh-id").unwrap().is_none());

    // Delete original ZIP to prove restart recovers ONLY from disk + `dir-publish.json`!
    fs::remove_file(&zip_v1).unwrap();
    let lock = shared
        .try_acquire_lock(&dest_fresh, "community", "rec-fresh", "recover")
        .unwrap();
    let rec_fresh = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
        .unwrap()
        .expect("fresh rename window must recover");
    drop(lock);
    assert!(rec_fresh.recovered_from_interrupted_publish);
    assert!(!rec_fresh.rolled_back_to_previous);
    assert_eq!(
        get_managed_install(&shared, "fresh-id")
            .unwrap()
            .unwrap()
            .version,
        "1.0.0"
    );
    assert_eq!(
        audit
            .snapshot()
            .iter()
            .filter(|r| r.tx_id.as_deref() == Some("tx-fresh-win"))
            .count(),
        1
    );

    // Window 2 (Upgrade): crash right after `rename(dest, old)` BEFORE `OldMovedAside` journal!
    let (zip_v2, sha_v2) = make_zip("v2.zip", "2.0.0");
    let err = publish_portable_zip_install(
        &shared,
        "fresh-id",
        "codex",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest_fresh,
        &[],
        "tx-upg-win-a",
        "community",
        &audit,
        None,
        DirPublishFault::AfterOldMovedBeforeOldMovedJournal,
    )
    .unwrap_err();
    assert!(err
        .to_string()
        .contains("AfterOldMovedBeforeOldMovedJournal"));
    assert!(
        !dest_fresh.exists(),
        "old moved aside, dest temporarily absent"
    );

    let lock = shared
        .try_acquire_lock(&dest_fresh, "community", "rec-upg-a", "recover")
        .unwrap();
    let rec_upg = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
        .unwrap()
        .expect("upgrade old-moved window must roll forward cleanly");
    drop(lock);
    assert!(rec_upg.recovered_from_interrupted_publish);
    assert!(!rec_upg.rolled_back_to_previous);
    assert_eq!(
        fs::read(dest_fresh.join("resources/app.asar")).unwrap(),
        b"asar-2.0.0"
    );
    assert_eq!(
        get_managed_install(&shared, "fresh-id")
            .unwrap()
            .unwrap()
            .version,
        "2.0.0"
    );
    assert_eq!(
        audit
            .snapshot()
            .iter()
            .filter(|r| r.tx_id.as_deref() == Some("tx-upg-win-a"))
            .count(),
        1
    );

    // Window 3 (Upgrade rollback): crash at `AfterOldMovedBeforeOldMovedJournal` + corrupted `.new` -> rolls back to v2!
    let (zip_v3, sha_v3) = make_zip("v3.zip", "3.0.0");
    let _ = publish_portable_zip_install(
        &shared,
        "fresh-id",
        "codex",
        "3.0.0",
        &zip_v3,
        &sha_v3,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v3.clone(),
            manifest_sha256: sha_v3.clone(),
        },
        &dest_fresh,
        &[],
        "tx-upg-win-rb",
        "community",
        &audit,
        None,
        DirPublishFault::AfterOldMovedBeforeOldMovedJournal,
    )
    .unwrap_err();
    let staged_v3 = tx_engine::tx_scoped_sibling_path(&dest_fresh, "tx-upg-win-rb", "new");
    fs::write(staged_v3.join("resources/app.asar"), b"CORRUPTED").unwrap();
    let lock = shared
        .try_acquire_lock(&dest_fresh, "community", "rec-upg-rb", "recover")
        .unwrap();
    let rb = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
        .unwrap()
        .expect("damaged new in old-moved window must roll back");
    drop(lock);
    assert!(rb.rolled_back_to_previous);
    assert_eq!(
        fs::read(dest_fresh.join("resources/app.asar")).unwrap(),
        b"asar-2.0.0"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_4_and_p1_5_unfinalized_terminal_wal_blocked_and_stale_uninstall_plan_rejected() {
    let dir = fresh_temp_dir("p1-4-p1-5");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("app");

    let make_zip = |name: &str, ver: &str| {
        let bytes = zip_from_pairs(&[("App.exe", format!("exe-{ver}").as_bytes())]);
        let path = dir.join(name);
        fs::write(&path, &bytes).unwrap();
        let sha = sha256_hex(&bytes);
        (path, sha)
    };
    let (zip_v1, sha_v1) = make_zip("v1.zip", "1.0.0");
    let (zip_v2, sha_v2) = make_zip("v2.zip", "2.0.0");

    publish_portable_zip_install(
        &shared,
        "app-1",
        "codex",
        "1.0.0",
        &zip_v1,
        &sha_v1,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v1.clone(),
            manifest_sha256: sha_v1.clone(),
        },
        &dest,
        &[],
        "pub-1",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    // Preview v1.0.0 uninstall plan BEFORE upgrading to v2.0.0
    let rec_v1 = get_managed_install(&shared, "app-1").unwrap().unwrap();
    let sel = UninstallSelection::default();
    let stale_plan_v1 = build_uninstall_plan(&shared, &rec_v1, &sel, &[], &[]).unwrap();

    // Upgrade to v2.0.0
    publish_portable_zip_install(
        &shared,
        "app-1",
        "codex",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest,
        &[],
        "pub-2",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    // P1-5: Executing stale v1.0.0 UninstallPlan after upgrade to v2.0.0 MUST be rejected!
    let stale_err = execute_uninstall_plan(
        &shared,
        &stale_plan_v1,
        &sel,
        None,
        None,
        "uninst-stale",
        "community",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(stale_err, InstallerError::PreconditionFailed(_)));
    assert!(dest.is_dir(), "v2.0.0 installation must remain untouched");

    // P1-4: Seed a terminal `Committed` WAL journal with `audit_committed: false` ->
    // BOTH `publish_portable_zip_install` AND `execute_uninstall_plan` MUST refuse to bypass it!
    let (root_id, state_dir) = shared.install_dir_for(&dest).unwrap();
    let tx_dir = state_dir.join("tx").join("m1-pending-audit");
    fs::create_dir_all(&tx_dir).unwrap();
    let unfinalized = tx_engine::TxJournal {
        schema_version: 1,
        tx_id: "m1-pending-audit".into(),
        root_id,
        app: "codex".into(),
        action: "localize".into(),
        flavor_id: "community".into(),
        state: tx_engine::TxState::Committed,
        audit_committed: false,
        temp_cleaned: true,
        post_commit_synced: true,
        post_commit_payload: None,
        created_at: "2026-11-24T00:00:00Z".into(),
        updated_at: "2026-11-24T00:00:00Z".into(),
        note: "pending audit".into(),
        block_reason: None,
        files: vec![],
    };
    fs::write(
        tx_dir.join("tx-journal.json"),
        serde_json::to_vec_pretty(&unfinalized).unwrap(),
    )
    .unwrap();

    let upg_blocked = publish_portable_zip_install(
        &shared,
        "app-1",
        "codex",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest,
        &[],
        "pub-blocked",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap_err();
    assert!(matches!(upg_blocked, InstallerError::PreconditionFailed(_)));

    let rec_v2 = get_managed_install(&shared, "app-1").unwrap().unwrap();
    let fresh_plan_v2 = build_uninstall_plan(&shared, &rec_v2, &sel, &[], &[]).unwrap();
    let uninst_blocked = execute_uninstall_plan(
        &shared,
        &fresh_plan_v2,
        &sel,
        None,
        None,
        "uninst-blocked",
        "community",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(
        uninst_blocked,
        InstallerError::PreconditionFailed(_)
    ));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_6_and_p1_7_uninstall_crash_replay_cli_ownership_and_path_crash_recovery() {
    let dir = fresh_temp_dir("p1-6-p1-7");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let managed_bin = dir.join("managed-bin");
    let staging = dir.join("staging");
    fs::create_dir_all(&managed_bin).unwrap();
    fs::create_dir_all(&staging).unwrap();
    let path_store = FilePathEnvStore::new(dir.join("user-path.txt"));

    // P1-7a: Pre-existing unmanaged same-name binary MUST NOT be overwritten on fresh CLI install!
    let foreign_bin = managed_bin.join("codex.exe");
    fs::write(&foreign_bin, b"USER-PREEXISTING-CODEX-EXE").unwrap();
    let new_bin_src = staging.join("codex-new.bin");
    fs::write(&new_bin_src, b"CCA-CODEX-V1").unwrap();
    let new_sha = sha256_hex(b"CCA-CODEX-V1");

    let err = install_or_upgrade_cli_binary(
        &shared,
        "codex-cli",
        "codex-cli",
        "1.0.0",
        "codex.exe",
        &new_bin_src,
        &new_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: new_bin_src.clone(),
            manifest_sha256: new_sha.clone(),
        },
        &managed_bin,
        &path_store,
        "cli-foreign",
        "community",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(err, InstallerError::PreconditionFailed(_)));
    assert_eq!(
        fs::read(&foreign_bin).unwrap(),
        b"USER-PREEXISTING-CODEX-EXE"
    );

    // P1-7b: Crash between PATH write and ManagedInstallRecord persistence -> retry preserves `added_by_cca: true`!
    let tool_src = staging.join("tool.bin");
    fs::write(&tool_src, b"TOOL-V1").unwrap();
    let tool_sha = sha256_hex(b"TOOL-V1");
    let crash_err = installer::install_or_upgrade_cli_binary_with_fault(
        &shared,
        "tool-cli",
        "tool-cli",
        "1.0.0",
        "tool.exe",
        &tool_src,
        &tool_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: tool_src.clone(),
            manifest_sha256: tool_sha.clone(),
        },
        &managed_bin,
        &path_store,
        "cli-path-crash",
        "community",
        &audit,
        installer::CliInstallFault::AfterPathWriteBeforeRecord,
    )
    .unwrap_err();
    assert!(crash_err.to_string().contains("AfterPathWriteBeforeRecord"));
    assert_eq!(path_store.read_entries().unwrap().len(), 1);
    assert!(get_managed_install(&shared, "tool-cli").unwrap().is_none());

    // Retry succeeds and STILL marks `added_by_cca: true` thanks to durable `cca-owned-paths.json`!
    install_or_upgrade_cli_binary(
        &shared,
        "tool-cli",
        "tool-cli",
        "1.0.0",
        "tool.exe",
        &tool_src,
        &tool_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: tool_src.clone(),
            manifest_sha256: tool_sha.clone(),
        },
        &managed_bin,
        &path_store,
        "cli-path-retry",
        "community",
        &audit,
    )
    .unwrap();
    let tool_rec = get_managed_install(&shared, "tool-cli").unwrap().unwrap();
    assert!(tool_rec.owned_path_entries[0].added_by_cca);

    // P1-7c: User replaces installed `tool.exe` -> uninstall MUST refuse and preserve user's binary!
    let installed_tool = managed_bin.join("tool.exe");
    fs::write(&installed_tool, b"USER-CUSTOM-COMPILED-TOOL").unwrap();
    let replace_err = uninstall_managed_cli(
        &shared,
        "tool-cli",
        &path_store,
        "cli-uninst-replaced",
        "community",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(replace_err, InstallerError::PreconditionFailed(_)));
    assert_eq!(
        fs::read(&installed_tool).unwrap(),
        b"USER-CUSTOM-COMPILED-TOOL"
    );

    // Restore original CCA bytes so we can test P1-6 durable uninstall crash replay!
    fs::write(&installed_tool, b"TOOL-V1").unwrap();
    let sel = UninstallSelection::default();
    let plan = build_uninstall_plan(&shared, &tool_rec, &sel, &[], &[]).unwrap();

    // Crash 1: after file deletion, BEFORE PATH cleanup!
    let err1 = installer::execute_uninstall_plan_with_fault(
        &shared,
        &plan,
        &sel,
        Some(&path_store),
        None,
        "uninst-replay-1",
        "community",
        &audit,
        installer::UninstallFault::AfterDeleteBeforePathCleanup,
    )
    .unwrap_err();
    assert!(err1.to_string().contains("AfterDeleteBeforePathCleanup"));
    assert!(!installed_tool.exists(), "file deleted in phase 1");
    assert_eq!(
        path_store.read_entries().unwrap().len(),
        1,
        "PATH not cleaned yet"
    );
    assert!(
        get_managed_install(&shared, "tool-cli").unwrap().is_some(),
        "ManagedInstallRecord MUST remain until PATH + audit complete!"
    );

    // Crash 2: replay cleans PATH, crashes BEFORE audit!
    let err2 = installer::execute_uninstall_plan_with_fault(
        &shared,
        &plan,
        &sel,
        Some(&path_store),
        None,
        "uninst-replay-2",
        "community",
        &audit,
        installer::UninstallFault::AfterPathBeforeAudit,
    )
    .unwrap_err();
    assert!(err2.to_string().contains("AfterPathBeforeAudit"));
    assert!(
        path_store.read_entries().unwrap().is_empty(),
        "PATH entry cleanly removed on replay"
    );
    assert!(get_managed_install(&shared, "tool-cli").unwrap().is_some());

    // Final retry: commits single idempotent audit, removes ManagedInstallRecord, deletes uninstall-tx.json!
    let report = installer::execute_uninstall_plan_with_fault(
        &shared,
        &plan,
        &sel,
        Some(&path_store),
        None,
        "uninst-replay-3",
        "community",
        &audit,
        installer::UninstallFault::None,
    )
    .unwrap();
    assert_eq!(report.install_id, "tool-cli");
    assert!(get_managed_install(&shared, "tool-cli").unwrap().is_none());
    assert_eq!(
        audit
            .snapshot()
            .iter()
            .filter(|r| r.action == "app-uninstall")
            .count(),
        1,
        "replay must produce exactly ONE app-uninstall audit record"
    );

    // P2-2: Streaming offline import rejects files exceeding max_bytes before staging!
    let oversized = dir.join("huge.zip");
    fs::write(&oversized, vec![0u8; 2048]).unwrap();
    let cap_err = installer::import_local_package_with_limit(
        &oversized,
        None,
        None,
        &dir.join("import-cap"),
        "cap-test",
        1024,
    )
    .unwrap_err();
    assert!(matches!(cap_err, InstallerError::PreconditionFailed(_)));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_a_upgrade_refuses_same_root_and_nested_protected_user_data() {
    let dir = fresh_temp_dir("p1-a-upgrade-protect");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("codex-app");

    let zip_v1_bytes = zip_from_pairs(&[
        ("Codex.exe", b"OLD-EXE-V1"),
        ("resources/app.asar", b"OLD-ASAR-V1"),
    ]);
    let zip_v2_bytes = zip_from_pairs(&[
        ("Codex.exe", b"NEW-EXE-V2"),
        ("resources/app.asar", b"NEW-ASAR-V2"),
    ]);
    let zip_v1 = dir.join("v1.zip");
    let zip_v2 = dir.join("v2.zip");
    fs::write(&zip_v1, &zip_v1_bytes).unwrap();
    fs::write(&zip_v2, &zip_v2_bytes).unwrap();
    let sha_v1 = sha256_hex(&zip_v1_bytes);
    let sha_v2 = sha256_hex(&zip_v2_bytes);

    // 1. Fresh install v1 into clean `dest`
    publish_portable_zip_install(
        &shared,
        "codex-app",
        "codex",
        "1.0.0",
        &zip_v1,
        &sha_v1,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v1.clone(),
            manifest_sha256: sha_v1.clone(),
        },
        &dest,
        &[],
        "pub-v1",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    // 2. Seed user config directly in `dest` (same root) AND chat DB inside `dest/user_home` (nested)
    let nested_home = dest.join("user_home");
    fs::create_dir_all(&nested_home).unwrap();
    let cfg_bytes = b"model = \"o3\"\n# keep-me\n";
    let chat_bytes = b"PRECIOUS-CHAT-DB-BYTES";
    fs::write(dest.join("config.toml"), cfg_bytes).unwrap();
    fs::write(nested_home.join("state_5.sqlite"), chat_bytes).unwrap();

    // 3. Upgrade with `protected_user_data = [dest]` (same root) MUST be refused!
    let err_same = publish_portable_zip_install(
        &shared,
        "codex-app",
        "codex",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest,
        std::slice::from_ref(&dest),
        "pub-v2-same",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap_err();
    assert!(matches!(err_same, InstallerError::PreconditionFailed(_)));

    // 4. Upgrade with `protected_user_data = [dest/user_home]` (nested) MUST be refused!
    let err_nested = publish_portable_zip_install(
        &shared,
        "codex-app",
        "codex",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest,
        std::slice::from_ref(&nested_home),
        "pub-v2-nested",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap_err();
    assert!(matches!(err_nested, InstallerError::PreconditionFailed(_)));

    // Old binary, config, and nested chat DB MUST ALL remain 100% byte-for-byte intact!
    assert_eq!(fs::read(dest.join("Codex.exe")).unwrap(), b"OLD-EXE-V1");
    assert_eq!(
        fs::read(dest.join("resources/app.asar")).unwrap(),
        b"OLD-ASAR-V1"
    );
    assert_eq!(fs::read(dest.join("config.toml")).unwrap(), cfg_bytes);
    assert_eq!(
        fs::read(nested_home.join("state_5.sqlite")).unwrap(),
        chat_bytes
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_b_uninstall_replay_blocks_tier_mismatch_and_l4_divergence() {
    let dir = fresh_temp_dir("p1-b-replay-scope");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("managed-app");
    let user_home = dir.join("user-home");
    fs::create_dir_all(&user_home).unwrap();
    let chat_file = user_home.join("chats.sqlite");
    fs::write(&chat_file, b"USER-CHATS-MUST-MATCH-SCOPE").unwrap();

    let zip_bytes = zip_from_pairs(&[("App.exe", b"EXE-V1")]);
    let zip_path = dir.join("app.zip");
    fs::write(&zip_path, &zip_bytes).unwrap();
    let zip_sha = sha256_hex(&zip_bytes);

    publish_portable_zip_install(
        &shared,
        "demo-app",
        "demo",
        "1.0.0",
        &zip_path,
        &zip_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: zip_sha.clone(),
        },
        &dest,
        &[],
        "pub-1",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    let record = get_managed_install(&shared, "demo-app").unwrap().unwrap();
    let default_sel = UninstallSelection::default();
    let default_plan_before_crash = build_uninstall_plan(
        &shared,
        &record,
        &default_sel,
        &[],
        std::slice::from_ref(&user_home),
    )
    .unwrap();

    let l4_sel = UninstallSelection {
        include_l2_tool_state: true,
        include_l3_caches: false,
        include_l4_user_data: true,
        confirm_l4_data_loss: true,
    };
    let l4_plan = build_uninstall_plan(
        &shared,
        &record,
        &l4_sel,
        &[],
        std::slice::from_ref(&user_home),
    )
    .unwrap();

    // Crash L4-confirmed uninstall right after persisting `uninstall-tx.json` (BEFORE deleting any file!)
    let crash = execute_uninstall_plan_with_fault(
        &shared,
        &l4_plan,
        &l4_sel,
        None,
        None,
        "uninst-l4-crash",
        "community",
        &audit,
        UninstallFault::BeforeDeleteAfterJournal,
    )
    .unwrap_err();
    assert!(crash.to_string().contains("BeforeDeleteAfterJournal"));
    assert!(chat_file.is_file());

    // 1. After restart, previewing with default (L4=false) returns the persisted interrupted L4 plan
    //    directly (`resuming_interrupted_tx = true`, `effective_selection.include_l4_user_data = true`,
    //    `l4_confirmation_required = true`) so fresh Tab 2 displays the REAL scope on first click!
    let resumed_preview = build_uninstall_plan(
        &shared,
        &record,
        &default_sel,
        &[],
        std::slice::from_ref(&user_home),
    )
    .unwrap();
    assert!(resumed_preview.resuming_interrupted_tx);
    assert!(resumed_preview.effective_selection.include_l4_user_data);
    assert!(!resumed_preview.effective_selection.confirm_l4_data_loss);
    assert!(resumed_preview.l4_confirmation_required);
    assert_eq!(resumed_preview.plan_digest, l4_plan.plan_digest);

    // 2a. Submitting the stale default (L4=false) plan to execute MUST fail without deleting L4!
    let exec_mismatch_err = execute_uninstall_plan(
        &shared,
        &default_plan_before_crash,
        &default_sel,
        None,
        None,
        "uninst-replay-default-blocked",
        "community",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(
        exec_mismatch_err,
        InstallerError::PreconditionFailed(_)
    ));
    assert!(
        chat_file.is_file(),
        "L4 user data MUST NEVER be silently deleted under a default preserve-L4 plan!"
    );

    // 2b. Submitting the resumed L4 plan with default (L4=false) selection MUST also fail!
    let exec_sel_mismatch = execute_uninstall_plan(
        &shared,
        &resumed_preview,
        &default_sel,
        None,
        None,
        "uninst-replay-sel-mismatch",
        "community",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(
        exec_sel_mismatch,
        InstallerError::PreconditionFailed(_)
    ));
    assert!(chat_file.is_file());

    // 2c. Submitting the resumed L4 plan without L4 second confirmation MUST fail!
    let unconfirmed_err = execute_uninstall_plan(
        &shared,
        &resumed_preview,
        &resumed_preview.effective_selection,
        None,
        None,
        "uninst-replay-unconfirmed",
        "community",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(
        unconfirmed_err,
        InstallerError::L4ConfirmationRequired
    ));
    assert!(chat_file.is_file());

    // 3. After user explicitly confirms L4 on the resumed plan, execution completes cleanly!
    let report = execute_uninstall_plan(
        &shared,
        &resumed_preview,
        &l4_sel,
        None,
        None,
        "uninst-replay-l4-ok",
        "community",
        &audit,
    )
    .unwrap();
    assert_eq!(report.install_id, "demo-app");
    assert!(!dest.exists());
    assert!(!user_home.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_e_same_version_different_artifact_sha_invalidates_uninstall_plan() {
    let dir = fresh_temp_dir("p1-e-same-ver-sha");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("app");

    let zip_a_bytes = zip_from_pairs(&[("App.exe", b"BUILD-A-1.0.0")]);
    let zip_b_bytes = zip_from_pairs(&[("App.exe", b"BUILD-B-1.0.0-DIFFERENT")]);
    let zip_a = dir.join("a.zip");
    let zip_b = dir.join("b.zip");
    fs::write(&zip_a, &zip_a_bytes).unwrap();
    fs::write(&zip_b, &zip_b_bytes).unwrap();
    let sha_a = sha256_hex(&zip_a_bytes);
    let sha_b = sha256_hex(&zip_b_bytes);
    assert_ne!(sha_a, sha_b);

    publish_portable_zip_install(
        &shared,
        "same-ver-app",
        "codex",
        "1.0.0",
        &zip_a,
        &sha_a,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_a.clone(),
            manifest_sha256: sha_a.clone(),
        },
        &dest,
        &[],
        "pub-a",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    let rec_a = get_managed_install(&shared, "same-ver-app")
        .unwrap()
        .unwrap();
    let sel = UninstallSelection::default();
    let plan_a = build_uninstall_plan(&shared, &rec_a, &sel, &[], &[]).unwrap();

    // Republish the EXACT SAME version string "1.0.0" with different package contents!
    publish_portable_zip_install(
        &shared,
        "same-ver-app",
        "codex",
        "1.0.0",
        &zip_b,
        &sha_b,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_b.clone(),
            manifest_sha256: sha_b.clone(),
        },
        &dest,
        &[],
        "pub-b",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    // Stale `plan_a` (same version "1.0.0", old `artifact_sha256`) MUST be rejected!
    let err = execute_uninstall_plan(
        &shared,
        &plan_a,
        &sel,
        None,
        None,
        "uninst-stale-same-ver",
        "community",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(err, InstallerError::PreconditionFailed(_)));
    assert_eq!(
        fs::read(dest.join("App.exe")).unwrap(),
        b"BUILD-B-1.0.0-DIFFERENT"
    );

    // Fresh preview matches new `artifact_sha256` and succeeds cleanly
    let rec_b = get_managed_install(&shared, "same-ver-app")
        .unwrap()
        .unwrap();
    let plan_b = build_uninstall_plan(&shared, &rec_b, &sel, &[], &[]).unwrap();
    assert_ne!(plan_b.plan_digest, plan_a.plan_digest);
    execute_uninstall_plan(
        &shared,
        &plan_b,
        &sel,
        None,
        None,
        "uninst-fresh-same-ver",
        "community",
        &audit,
    )
    .unwrap();
    assert!(!dest.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_f_cli_first_install_refuses_preexisting_same_name_same_byte_binary() {
    let dir = fresh_temp_dir("p1-f-cli-same-bytes");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let managed_bin = dir.join("managed-bin");
    let staging = dir.join("staging");
    fs::create_dir_all(&managed_bin).unwrap();
    fs::create_dir_all(&staging).unwrap();
    let path_store = FilePathEnvStore::new(dir.join("user-path.txt"));

    // User already manually installed `codex.exe` with the EXACT SAME bytes as our payload,
    // with NO CCA `ManagedInstallRecord` and NO `cli-install-*.json` transaction marker!
    let payload = b"IDENTICAL-OFFICIAL-CODEX-CLI-BYTES";
    let sha = sha256_hex(payload);
    let preexisting = managed_bin.join("codex.exe");
    fs::write(&preexisting, payload).unwrap();
    let src = staging.join("codex.bin");
    fs::write(&src, payload).unwrap();

    let err = install_or_upgrade_cli_binary(
        &shared,
        "codex-cli",
        "codex-cli",
        "1.0.0",
        "codex.exe",
        &src,
        &sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: src.clone(),
            manifest_sha256: sha.clone(),
        },
        &managed_bin,
        &path_store,
        "cli-same-bytes-foreign",
        "community",
        &audit,
    )
    .unwrap_err();
    assert!(
        matches!(err, InstallerError::PreconditionFailed(_)),
        "fresh CLI install must NEVER silently claim a pre-existing same-byte user binary, got {err:?}"
    );
    assert_eq!(fs::read(&preexisting).unwrap(), payload);
    assert!(get_managed_install(&shared, "codex-cli").unwrap().is_none());
    assert!(path_store.read_entries().unwrap().is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p2_a_sync_rollback_leftover_marker_and_p2_b_completed_native_intent_reconcile() {
    let dir = fresh_temp_dir("p2-a-p2-b");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();

    // --- P2-A: `OldMovedAside` marker left behind after synchronous rollback already restored `dest` ---
    let dest = dir.join("portable-p2a");
    let zip_v1_bytes = zip_from_pairs(&[("App.exe", b"V1-EXE")]);
    let zip_v2_bytes = zip_from_pairs(&[("App.exe", b"V2-EXE")]);
    let zip_v1 = dir.join("v1.zip");
    let zip_v2 = dir.join("v2.zip");
    fs::write(&zip_v1, &zip_v1_bytes).unwrap();
    fs::write(&zip_v2, &zip_v2_bytes).unwrap();
    let sha_v1 = sha256_hex(&zip_v1_bytes);
    let sha_v2 = sha256_hex(&zip_v2_bytes);

    publish_portable_zip_install(
        &shared,
        "p2a-app",
        "demo",
        "1.0.0",
        &zip_v1,
        &sha_v1,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v1.clone(),
            manifest_sha256: sha_v1.clone(),
        },
        &dest,
        &[],
        "p2a-v1",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    let _ = publish_portable_zip_install(
        &shared,
        "p2a-app",
        "demo",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest,
        &[],
        "p2a-v2",
        "community",
        &audit,
        None,
        DirPublishFault::AfterOldMovedBeforeNewPublished,
    )
    .unwrap_err();
    assert!(!dest.exists());

    // Simulate synchronous rollback having already moved `.old` back to `dest` AND ALREADY REMOVED `.new`,
    // leaving ONLY `dest` (old v1) + `dir-publish.json` (`OldMovedAside`) behind!
    let old_backup = tx_engine::tx_scoped_sibling_path(&dest, "p2a-v2", "old");
    let staging_dir = tx_engine::tx_scoped_sibling_path(&dest, "p2a-v2", "new");
    fs::rename(&old_backup, &dest).unwrap();
    fs::remove_dir_all(&staging_dir).unwrap();
    assert!(dest.is_dir() && !old_backup.exists() && !staging_dir.exists());

    let lock = shared
        .try_acquire_lock(&dest, "community", "p2a-rec", "recover")
        .unwrap();
    let rec = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
        .unwrap()
        .expect("should cleanly recognize rolled-back dest even after .new was already deleted");
    assert!(rec.rolled_back_to_previous);
    assert!(!lock.install_state_dir().join("dir-publish.json").exists());
    drop(lock);
    assert_eq!(fs::read(dest.join("App.exe")).unwrap(), b"V1-EXE");

    // --- P2-B: Leftover `NativeIntentState::Completed` survives transient OS query failure and reconciles with 0 installer calls ---
    let product_id = "anthropic.claude.p2b";
    let anchor = shared.base_dir().join("native-products").join(product_id);
    let (_, native_state_dir) = shared.install_dir_for(&anchor).unwrap();
    fs::create_dir_all(&native_state_dir).unwrap();
    let marker = native_state_dir.join("native-intent.json");
    let installer_exe = dir.join("ClaudeSetup-2.0.0.exe");
    let installer_sha = sha256_hex(b"FAKE-2.0.0");
    let completed_intent = NativeInstallerIntent {
        schema_version: 1,
        tx_id: "native-done-1".into(),
        install_id: "claude-p2b".into(),
        app_id: "claude".into(),
        product_id: product_id.into(),
        expected_version: "2.0.0".into(),
        installer_sha256: installer_sha.clone(),
        provenance: ManifestProvenance::UserSuppliedLocal {
            source_path: installer_exe.clone(),
            manifest_sha256: installer_sha.clone(),
        },
        state: NativeIntentState::Completed,
        created_at: "2026-11-24T00:00:00Z".into(),
        updated_at: "2026-11-24T00:00:00Z".into(),
    };
    fs::write(
        &marker,
        serde_json::to_vec_pretty(&completed_intent).unwrap(),
    )
    .unwrap();

    // First retry experiences a transient OS query failure -> Completed marker MUST STAY on disk!
    let driver = MockNativeDriver {
        installed_version: Mutex::new(Some("2.0.0".into())),
        invocations: AtomicUsize::new(0),
        fail_next_queries: Mutex::new(1),
        next_outcome: Mutex::new(NativeExecOutcome::Succeeded),
    };
    let transient_err = run_or_reconcile_native_installer(
        &shared,
        "claude-p2b",
        "claude",
        product_id,
        "2.0.0",
        &installer_exe,
        &installer_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: installer_exe.clone(),
            manifest_sha256: installer_sha.clone(),
        },
        &driver,
        "native-p2b-transient-fail",
        "community",
        &audit,
    )
    .unwrap_err();
    assert!(transient_err
        .to_string()
        .contains("transient OS version query failure"));
    assert!(
        marker.is_file(),
        "Completed marker MUST remain on disk if OS version query fails!"
    );
    assert_eq!(driver.invocations.load(Ordering::SeqCst), 0);

    // Second retry (still without installer_exe on disk!) succeeds with 0 installer invocations and removes marker!
    let res = run_or_reconcile_native_installer(
        &shared,
        "claude-p2b",
        "claude",
        product_id,
        "2.0.0",
        &installer_exe,
        &installer_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: installer_exe.clone(),
            manifest_sha256: installer_sha.clone(),
        },
        &driver,
        "native-p2b-retry",
        "community",
        &audit,
    )
    .unwrap();
    assert_eq!(
        res,
        NativeInstallResolution::ReconciledAlreadyInstalled {
            version: "2.0.0".into(),
            invoked_installer: false,
        }
    );
    assert_eq!(
        driver.invocations.load(Ordering::SeqCst),
        0,
        "leftover Completed intent MUST NOT relaunch the OS installer!"
    );
    assert!(!marker.exists(), "stale Completed marker must be deleted");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p1_6_cli_upgrade_target_change_and_committing_wal_recovery() {
    let dir = fresh_temp_dir("p1-6-cli-wal");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dir_a = dir.join("bin-a");
    let dir_b = dir.join("bin-b");
    let staging = dir.join("staging");
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();
    fs::create_dir_all(&staging).unwrap();
    let path_store = FilePathEnvStore::new(dir.join("user-path.txt"));

    let v1_bytes = b"CLI-V1-BYTES";
    let v2_bytes = b"CLI-V2-BYTES";
    let v1_sha = sha256_hex(v1_bytes);
    let v2_sha = sha256_hex(v2_bytes);
    let v1_src = staging.join("cli-v1.bin");
    let v2_src = staging.join("cli-v2.bin");
    fs::write(&v1_src, v1_bytes).unwrap();
    fs::write(&v2_src, v2_bytes).unwrap();

    // Part A: Install `codex-cli` into `dir_a/codex.exe`, then try reusing `install_id` to claim
    // a user's pre-existing same-byte binary in `dir_b/codex.exe` or `dir_a/other.exe` -> REFUSED!
    install_or_upgrade_cli_binary(
        &shared,
        "codex-cli",
        "codex-cli",
        "1.0.0",
        "codex.exe",
        &v1_src,
        &v1_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: v1_src.clone(),
            manifest_sha256: v1_sha.clone(),
        },
        &dir_a,
        &path_store,
        "cli-a-1",
        "community",
        &audit,
    )
    .unwrap();

    fs::write(dir_b.join("codex.exe"), v1_bytes).unwrap();
    let move_dir_err = install_or_upgrade_cli_binary(
        &shared,
        "codex-cli",
        "codex-cli",
        "2.0.0",
        "codex.exe",
        &v2_src,
        &v2_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: v2_src.clone(),
            manifest_sha256: v2_sha.clone(),
        },
        &dir_b,
        &path_store,
        "cli-move-dir",
        "community",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(
        move_dir_err,
        InstallerError::PreconditionFailed(_)
    ));
    assert_eq!(fs::read(dir_b.join("codex.exe")).unwrap(), v1_bytes);

    fs::write(dir_a.join("other.exe"), v1_bytes).unwrap();
    let rename_bin_err = install_or_upgrade_cli_binary(
        &shared,
        "codex-cli",
        "codex-cli",
        "2.0.0",
        "other.exe",
        &v2_src,
        &v2_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: v2_src.clone(),
            manifest_sha256: v2_sha.clone(),
        },
        &dir_a,
        &path_store,
        "cli-rename-bin",
        "community",
        &audit,
    )
    .unwrap_err();
    assert!(matches!(
        rename_bin_err,
        InstallerError::PreconditionFailed(_)
    ));
    assert_eq!(fs::read(dir_a.join("other.exe")).unwrap(), v1_bytes);

    // Part B: Crash CLI upgrade RIGHT AFTER replacing `dir_a/codex.exe` with v2 bytes while the
    // WAL transaction is STILL in `Committing`!
    let crash_upg = installer::install_or_upgrade_cli_binary_with_fault(
        &shared,
        "codex-cli",
        "codex-cli",
        "2.0.0",
        "codex.exe",
        &v2_src,
        &v2_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: v2_src.clone(),
            manifest_sha256: v2_sha.clone(),
        },
        &dir_a,
        &path_store,
        "cli-upg-crash",
        "community",
        &audit,
        installer::CliInstallFault::MidFileCommitBeforeCommitted,
    )
    .unwrap_err();
    assert!(crash_upg.to_string().contains("MidCommittingAfter"));
    // Disk already has v2 bytes while ManagedInstallRecord is STILL v1 and WAL is STILL Committing!
    assert_eq!(fs::read(dir_a.join("codex.exe")).unwrap(), v2_bytes);
    assert_eq!(
        get_managed_install(&shared, "codex-cli")
            .unwrap()
            .unwrap()
            .version,
        "1.0.0"
    );

    // Retry upgrade to v2: MUST reconcile/rollback the stale Committing WAL first, then commit v2 cleanly!
    install_or_upgrade_cli_binary(
        &shared,
        "codex-cli",
        "codex-cli",
        "2.0.0",
        "codex.exe",
        &v2_src,
        &v2_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: v2_src.clone(),
            manifest_sha256: v2_sha.clone(),
        },
        &dir_a,
        &path_store,
        "cli-upg-retry",
        "community",
        &audit,
    )
    .unwrap();

    // Verify ZERO unresolved WAL journals remain, disk == v2, record == v2, PATH present, audit consistent!
    let (_, bin_state_dir) = shared.install_dir_for(&dir_a).unwrap();
    let remaining_unresolved: Vec<_> =
        tx_engine::discover_pending_journals_readonly(&bin_state_dir)
            .unwrap()
            .into_iter()
            .filter(|j| j.state.is_unresolved())
            .collect();
    assert!(
        remaining_unresolved.is_empty(),
        "zero unresolved WAL journals may remain after CLI retry: {remaining_unresolved:?}"
    );
    assert_eq!(fs::read(dir_a.join("codex.exe")).unwrap(), v2_bytes);
    let rec_v2 = get_managed_install(&shared, "codex-cli").unwrap().unwrap();
    assert_eq!(rec_v2.version, "2.0.0");
    assert_eq!(rec_v2.artifact_sha256, v2_sha);
    assert_eq!(path_store.read_entries().unwrap().len(), 1);
    assert!(audit
        .snapshot()
        .iter()
        .any(|r| r.action == "cli-upgrade" && r.tx_id.as_deref() == Some("cli-upg-retry")));

    // Part C: Crash fresh CLI install RIGHT AFTER writing `fresh.exe` while WAL is STILL Committing!
    let dir_c = dir.join("bin-c");
    fs::create_dir_all(&dir_c).unwrap();
    let crash_fresh = installer::install_or_upgrade_cli_binary_with_fault(
        &shared,
        "fresh-cli",
        "fresh-cli",
        "1.0.0",
        "fresh.exe",
        &v1_src,
        &v1_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: v1_src.clone(),
            manifest_sha256: v1_sha.clone(),
        },
        &dir_c,
        &path_store,
        "cli-fresh-crash",
        "community",
        &audit,
        installer::CliInstallFault::MidFileCommitBeforeCommitted,
    )
    .unwrap_err();
    assert!(crash_fresh.to_string().contains("MidCommittingAfter"));
    assert_eq!(fs::read(dir_c.join("fresh.exe")).unwrap(), v1_bytes);
    assert!(get_managed_install(&shared, "fresh-cli").unwrap().is_none());

    // Retry fresh install: reconciles Committing WAL, commits cleanly, updates PATH, record, and audit!
    install_or_upgrade_cli_binary(
        &shared,
        "fresh-cli",
        "fresh-cli",
        "1.0.0",
        "fresh.exe",
        &v1_src,
        &v1_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: v1_src.clone(),
            manifest_sha256: v1_sha.clone(),
        },
        &dir_c,
        &path_store,
        "cli-fresh-retry",
        "community",
        &audit,
    )
    .unwrap();
    let (_, c_state_dir) = shared.install_dir_for(&dir_c).unwrap();
    assert!(tx_engine::discover_pending_journals_readonly(&c_state_dir)
        .unwrap()
        .iter()
        .all(|j| !j.state.is_unresolved()));
    assert_eq!(fs::read(dir_c.join("fresh.exe")).unwrap(), v1_bytes);
    assert_eq!(
        get_managed_install(&shared, "fresh-cli")
            .unwrap()
            .unwrap()
            .artifact_sha256,
        v1_sha
    );
    assert_eq!(path_store.read_entries().unwrap().len(), 2);
    assert!(audit
        .snapshot()
        .iter()
        .any(|r| r.action == "cli-install" && r.tx_id.as_deref() == Some("cli-fresh-retry")));

    let _ = fs::remove_dir_all(&dir);
}

/// Append a ZIP archive comment to the End-Of-Central-Directory (EOCD) record of a ZIP buffer
/// created with a 0-byte comment, producing a distinct package SHA-256 with identical extracted files.
fn append_zip_archive_comment(zip_bytes: &[u8], comment: &[u8]) -> Vec<u8> {
    assert!(zip_bytes.len() >= 22);
    let eocd_pos = zip_bytes.len() - 22;
    assert_eq!(
        &zip_bytes[eocd_pos..eocd_pos + 4],
        &[0x50, 0x4b, 0x05, 0x06]
    );
    assert_eq!(&zip_bytes[eocd_pos + 20..eocd_pos + 22], &[0, 0]);
    let mut out = zip_bytes.to_vec();
    let len_bytes = (comment.len() as u16).to_le_bytes();
    out[eocd_pos + 20] = len_bytes[0];
    out[eocd_pos + 21] = len_bytes[1];
    out.extend_from_slice(comment);
    out
}

#[test]
fn p2_1_same_content_different_zip_comment_rollback_keeps_old_record_and_zero_update_audit() {
    let dir = fresh_temp_dir("p2-1-same-content-zip");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("portable-same-content");

    let zip_a_bytes = zip_from_pairs(&[
        ("App.exe", b"IDENTICAL-EXE-CONTENT"),
        ("resources/app.asar", b"IDENTICAL-ASAR-CONTENT"),
    ]);
    let zip_b_bytes = append_zip_archive_comment(&zip_a_bytes, b"repackaged-mirror-comment-v2");
    let sha_a = sha256_hex(&zip_a_bytes);
    let sha_b = sha256_hex(&zip_b_bytes);
    assert_ne!(
        sha_a, sha_b,
        "archive comment must produce distinct ZIP SHA-256"
    );

    let zip_a = dir.join("pkg-a.zip");
    let zip_b = dir.join("pkg-b.zip");
    fs::write(&zip_a, &zip_a_bytes).unwrap();
    fs::write(&zip_b, &zip_b_bytes).unwrap();

    let prov_a = ManifestProvenance::UserSuppliedLocal {
        source_path: zip_a.clone(),
        manifest_sha256: sha_a.clone(),
    };
    let prov_b = ManifestProvenance::UserSuppliedLocal {
        source_path: zip_b.clone(),
        manifest_sha256: sha_b.clone(),
    };

    // 1. Install ZIP A (v1.0.0)
    publish_portable_zip_install(
        &shared,
        "same-content-app",
        "demo",
        "1.0.0",
        &zip_a,
        &sha_a,
        prov_a.clone(),
        &dest,
        &[],
        "pub-a",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();
    assert_eq!(
        audit
            .snapshot()
            .iter()
            .filter(|r| r.action == "app-update")
            .count(),
        0
    );

    // 2. Start upgrade with ZIP B (v2.0.0, identical extracted content!), crash at `AfterOldMovedBeforeNewPublished`
    let _ = publish_portable_zip_install(
        &shared,
        "same-content-app",
        "demo",
        "2.0.0",
        &zip_b,
        &sha_b,
        prov_b,
        &dest,
        &[],
        "pub-b",
        "community",
        &audit,
        None,
        DirPublishFault::AfterOldMovedBeforeNewPublished,
    )
    .unwrap_err();
    assert!(!dest.exists());

    // 3. Simulate synchronous rollback: old restored to `dest` AND `.new` already deleted, leaving `dir-publish.json`!
    let old_backup = tx_engine::tx_scoped_sibling_path(&dest, "pub-b", "old");
    let staging_dir = tx_engine::tx_scoped_sibling_path(&dest, "pub-b", "new");
    fs::rename(&old_backup, &dest).unwrap();
    fs::remove_dir_all(&staging_dir).unwrap();
    assert!(dest.is_dir() && !old_backup.exists() && !staging_dir.exists());

    // 4. Recovery MUST recognize rollback (`rolled_back_to_previous == true`), keep ZIP A's record & provenance,
    //    and emit ZERO `app-update` audit records!
    let lock = shared
        .try_acquire_lock(&dest, "community", "rec-same-content", "recover")
        .unwrap();
    let rec = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
        .unwrap()
        .expect("must recover synchronous rollback");
    assert!(
        rec.rolled_back_to_previous,
        "same-content ZIP rollback with absent .old must NEVER be misclassified as an upgrade!"
    );
    assert!(!lock.install_state_dir().join("dir-publish.json").exists());
    drop(lock);

    let saved = get_managed_install(&shared, "same-content-app")
        .unwrap()
        .unwrap();
    assert_eq!(saved.version, "1.0.0");
    assert_eq!(saved.artifact_sha256, sha_a);
    assert_eq!(saved.provenance, prov_a);
    assert_eq!(
        audit
            .snapshot()
            .iter()
            .filter(|r| r.action == "app-update")
            .count(),
        0,
        "rollback must NOT emit an app-update audit record!"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(windows)]
fn spawn_one_shot_named_pipe(payload: Vec<u8>) -> (String, std::thread::JoinHandle<()>) {
    use std::ffi::c_void;
    use std::sync::mpsc;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateNamedPipeW(
            lp_name: *const u16,
            dw_open_mode: u32,
            dw_pipe_mode: u32,
            n_max_instances: u32,
            n_out_buffer_size: u32,
            n_in_buffer_size: u32,
            n_default_time_out: u32,
            lp_security_attributes: *mut c_void,
        ) -> *mut c_void;
        fn ConnectNamedPipe(h_named_pipe: *mut c_void, lp_overlapped: *mut c_void) -> i32;
        fn WriteFile(
            h_file: *mut c_void,
            lp_buffer: *const u8,
            n_number_of_bytes_to_write: u32,
            lp_number_of_bytes_written: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> i32;
        fn FlushFileBuffers(h_file: *mut c_void) -> i32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
        fn GetLastError() -> u32;
    }

    const PIPE_ACCESS_OUTBOUND: u32 = 0x0000_0002;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const INVALID_HANDLE_VALUE: *mut c_void = (-1isize) as *mut c_void;
    const ERROR_PIPE_CONNECTED: u32 = 535;

    let pipe_name = format!(
        r"\\.\pipe\cca-cli-single-read-{}-{}",
        std::process::id(),
        chrono::Utc::now()
            .timestamp_nanos_opt()
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis() * 1_000_000)
    );
    let pipe_name_bg = pipe_name.clone();
    let (ready_tx, ready_rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        let wide: Vec<u16> = pipe_name_bg
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let h = CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_OUTBOUND,
                PIPE_TYPE_BYTE | PIPE_WAIT,
                1,
                4096,
                4096,
                0,
                std::ptr::null_mut(),
            );
            assert_ne!(h, INVALID_HANDLE_VALUE, "CreateNamedPipeW failed");
            ready_tx.send(()).unwrap();
            let connected = ConnectNamedPipe(h, std::ptr::null_mut()) != 0
                || GetLastError() == ERROR_PIPE_CONNECTED;
            assert!(connected, "ConnectNamedPipe failed");
            let mut written: u32 = 0;
            let ok = WriteFile(
                h,
                payload.as_ptr(),
                payload.len() as u32,
                &mut written,
                std::ptr::null_mut(),
            );
            assert!(ok != 0 && written as usize == payload.len());
            let _ = FlushFileBuffers(h);
            // CloseHandle without DisconnectNamedPipe delivers clean EOF (ERROR_BROKEN_PIPE) to reader.
            let _ = CloseHandle(h);
        }
    });
    ready_rx.recv().unwrap();
    (pipe_name, handle)
}

#[test]
#[cfg(windows)]
fn p2_2_cli_single_read_uses_one_open_and_matching_verified_bytes_for_wal_and_record() {
    // A one-shot single-instance named pipe serves the payload ONCE and immediately closes;
    // any double-read implementation (`file_sha256_hex` + `fs::read`) fails deterministically
    // on the second open!
    let dir = fresh_temp_dir("p2-2-cli-single-read");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let managed_bin = dir.join("managed-bin");
    fs::create_dir_all(&managed_bin).unwrap();
    let path_store = FilePathEnvStore::new(dir.join("user-path.txt"));

    let payload = b"SINGLE-READ-VERIFIED-CLI-BINARY-V1".to_vec();
    let expected_sha = sha256_hex(&payload);
    let (pipe_name, pipe_thread) = spawn_one_shot_named_pipe(payload.clone());
    let pipe_path = PathBuf::from(&pipe_name);

    let outcome = install_or_upgrade_cli_binary(
        &shared,
        "single-read-cli",
        "codex-cli",
        "1.0.0",
        "codex.exe",
        &pipe_path,
        &expected_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: pipe_path.clone(),
            manifest_sha256: expected_sha.clone(),
        },
        &managed_bin,
        &path_store,
        "cli-single-read-1",
        "community",
        &audit,
    )
    .unwrap();
    pipe_thread.join().unwrap();

    assert_eq!(fs::read(&outcome.binary_path).unwrap(), payload);
    assert_eq!(
        tx_engine::file_sha256_hex(&outcome.binary_path).unwrap(),
        expected_sha
    );
    let rec = get_managed_install(&shared, "single-read-cli")
        .unwrap()
        .unwrap();
    assert_eq!(rec.artifact_sha256, expected_sha);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn l4_pre_delete_guard_runs_strictly_inside_held_install_and_l4_locks() {
    let dir = fresh_temp_dir("l4-guard-locks");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("app");
    let user_home = dir.join("user-home");
    fs::create_dir_all(&user_home).unwrap();
    let chat = user_home.join("chats.sqlite");
    fs::write(&chat, b"LOCKED-L4-CHATS").unwrap();

    let zip_bytes = zip_from_pairs(&[("App.exe", b"EXE-V1")]);
    let zip_path = dir.join("app.zip");
    fs::write(&zip_path, &zip_bytes).unwrap();
    let zip_sha = sha256_hex(&zip_bytes);

    publish_portable_zip_install(
        &shared,
        "lock-guard-app",
        "demo",
        "1.0.0",
        &zip_path,
        &zip_sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: zip_sha.clone(),
        },
        &dest,
        &[],
        "pub-1",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();

    let rec = get_managed_install(&shared, "lock-guard-app")
        .unwrap()
        .unwrap();
    let l4_sel = UninstallSelection {
        include_l2_tool_state: true,
        include_l3_caches: false,
        include_l4_user_data: true,
        confirm_l4_data_loss: true,
    };
    let plan = build_uninstall_plan(
        &shared,
        &rec,
        &l4_sel,
        &[],
        std::slice::from_ref(&user_home),
    )
    .unwrap();

    let guard_ran = std::sync::atomic::AtomicBool::new(false);
    let pre_delete_guard = || -> installer::Result<()> {
        guard_ran.store(true, Ordering::SeqCst);
        // Verify BOTH `install_root` lock AND `user_home` L4 lock are ALREADY held right now!
        assert!(
            matches!(
                shared.try_acquire_lock(&dest, "community", "probe-1", "probe"),
                Err(tx_engine::TxError::TargetLocked { .. })
            ),
            "install_root lock must be held inside pre_delete_guard"
        );
        assert!(
            matches!(
                shared.try_acquire_lock(&user_home, "community", "probe-2", "probe"),
                Err(tx_engine::TxError::TargetLocked { .. })
            ),
            "L4 user_home lock must be held inside pre_delete_guard"
        );
        Err(InstallerError::PreconditionFailed(
            "blocked-inside-lock-guard".into(),
        ))
    };

    let err = installer::execute_uninstall_plan_with_hooks(
        &shared,
        &plan,
        &l4_sel,
        None,
        None,
        "uninst-guard-check",
        "community",
        &audit,
        Some(&pre_delete_guard),
        None,
        UninstallFault::None,
    )
    .unwrap_err();
    assert!(guard_ran.load(Ordering::SeqCst));
    assert!(err.to_string().contains("blocked-inside-lock-guard"));
    assert!(dest.join("App.exe").is_file());
    assert_eq!(fs::read(&chat).unwrap(), b"LOCKED-L4-CHATS");
    let (_, state_dir) = shared.install_dir_for(&dest).unwrap();
    assert!(!state_dir.join("uninstall-tx.json").exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn registry_lock_upsert_and_publish_recovery_reject_cross_root_install_id_rebind() {
    let dir = fresh_temp_dir("registry-lock-rebind");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest_a = dir.join("app-a");
    let dest_b = dir.join("app-b");

    let zip_a_bytes = zip_from_pairs(&[("App.exe", b"EXE-A-1.0")]);
    let zip_b_bytes = zip_from_pairs(&[("App.exe", b"EXE-B-2.0")]);
    let zip_a = dir.join("app-a.zip");
    let zip_b = dir.join("app-b.zip");
    fs::write(&zip_a, &zip_a_bytes).unwrap();
    fs::write(&zip_b, &zip_b_bytes).unwrap();
    let sha_a = sha256_hex(&zip_a_bytes);
    let sha_b = sha256_hex(&zip_b_bytes);

    // 1. B crashes right AFTER `rename(staging, dest_b)` and BEFORE `NewPublished` journal update
    //    (Window B -> zero records in `managed-installs.json`, `dir-publish.json` still Staging).
    let crash = publish_portable_zip_install(
        &shared,
        "shared-engine-id",
        "demo",
        "2.0.0",
        &zip_b,
        &sha_b,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_b.clone(),
            manifest_sha256: sha_b.clone(),
        },
        &dest_b,
        &[],
        "pub-b-winb",
        "community",
        &audit,
        None,
        DirPublishFault::AfterNewRenamedBeforeNewPublishedJournal,
    )
    .unwrap_err();
    assert!(crash
        .to_string()
        .contains("AfterNewRenamedBeforeNewPublishedJournal"));
    assert!(list_managed_installs(&shared).unwrap().is_empty());

    // 2. A installs normally at `dest_a` with the SAME `install_id`.
    publish_portable_zip_install(
        &shared,
        "shared-engine-id",
        "demo",
        "1.0.0",
        &zip_a,
        &sha_a,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_a.clone(),
            manifest_sha256: sha_a.clone(),
        },
        &dest_a,
        &[],
        "pub-a-normal",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();
    let rec_a = get_managed_install(&shared, "shared-engine-id")
        .unwrap()
        .unwrap();
    assert_eq!(rec_a.version, "1.0.0");

    // 3. Direct `upsert_managed_install` attempting to rebind `"shared-engine-id"` to `dest_b`
    //    (or a different app/method/binary) MUST be rejected inside `managed-installs.lock`!
    let mut bad_rebind = rec_a.clone();
    bad_rebind.install_root = dest_b.clone();
    bad_rebind.version = "2.0.0".into();
    let upsert_err = installer::upsert_managed_install(&shared, bad_rebind).unwrap_err();
    assert!(matches!(upsert_err, InstallerError::PreconditionFailed(_)));
    assert_eq!(
        get_managed_install(&shared, "shared-engine-id")
            .unwrap()
            .unwrap(),
        rec_a
    );

    // 4. Recovering B's interrupted Window-B publish MUST fail under `managed-installs.lock`,
    //    leaving A's record intact, B's `dir-publish.json` preserved, and zero audit added for B!
    let b_lock = shared
        .try_acquire_lock(&dest_b, "community", "rec-b", "recover-publish")
        .unwrap();
    let rec_err = recover_interrupted_dir_publish_under_lock(&shared, &b_lock, &audit).unwrap_err();
    assert!(matches!(rec_err, InstallerError::PreconditionFailed(_)));
    assert_eq!(
        list_managed_installs(&shared).unwrap(),
        vec![rec_a],
        "A's registration must remain untouched after B's conflicted recovery"
    );
    let b_marker = b_lock.install_state_dir().join("dir-publish.json");
    assert!(
        b_marker.is_file(),
        "B's dir-publish.json must be preserved on binding conflict"
    );
    let b_jrn: installer::DirPublishJournal =
        serde_json::from_slice(&fs::read(&b_marker).unwrap()).unwrap();
    assert!(!b_jrn.record_persisted);
    assert!(!b_jrn.audit_committed);
    assert_eq!(audit.snapshot().len(), 1);
    drop(b_lock);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn p2_fast_return_requires_matching_install_id_and_rejects_foreign_id_on_recovered_dir() {
    let dir = fresh_temp_dir("p2-fast-return-id");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("app-b");

    let zip_bytes = zip_from_pairs(&[("App.exe", b"EXE-SAME-ZIP")]);
    let zip_path = dir.join("same.zip");
    fs::write(&zip_path, &zip_bytes).unwrap();
    let sha = sha256_hex(&zip_bytes);

    // 1. Install under ID `J` crashes after publish and before registration/audit.
    let err_j = publish_portable_zip_install(
        &shared,
        "id-j",
        "demo",
        "1.0.0",
        &zip_path,
        &sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: sha.clone(),
        },
        &dest,
        &[],
        "pub-j",
        "community",
        &audit,
        None,
        DirPublishFault::AfterNewPublishedBeforeAudit,
    )
    .unwrap_err();
    assert!(err_j.to_string().contains("AfterNewPublishedBeforeAudit"));

    // 2. Caller invokes publish on the same `dest` and same ZIP with DIFFERENT ID `K`:
    //    must recover `J` cleanly, MUST NOT fast-return `J`'s outcome as `K`'s success,
    //    and must reject `K` because `dest` now belongs to `J`!
    let err_k = publish_portable_zip_install(
        &shared,
        "id-k",
        "demo",
        "1.0.0",
        &zip_path,
        &sha,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_path.clone(),
            manifest_sha256: sha.clone(),
        },
        &dest,
        &[],
        "pub-k",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap_err();
    assert!(
        matches!(err_k, InstallerError::PreconditionFailed(_)),
        "expected PreconditionFailed for foreign ID K on J's recovered dir, got: {err_k:?}"
    );

    // 3. Verify `J` is cleanly registered & audited, `K` is NOT registered, and files remain intact.
    let records = list_managed_installs(&shared).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].install_id, "id-j");
    assert!(get_managed_install(&shared, "id-k").unwrap().is_none());
    assert_eq!(fs::read(dest.join("App.exe")).unwrap(), b"EXE-SAME-ZIP");
    assert_eq!(audit.snapshot().len(), 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn portable_upgrade_preserves_unowned_user_files_via_owned_files_manifest_across_crash_recovery() {
    let dir = fresh_temp_dir("owned-files-preserve");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("codex-portable");

    let zip_v1 = dir.join("v1.zip");
    let zip_v2 = dir.join("v2.zip");
    let zip_v3 = dir.join("v3.zip");
    let v1_bytes = zip_from_pairs(&[
        ("app/Codex.exe", b"EXE-V1"),
        ("app/resources/app.asar", b"ASAR-V1"),
    ]);
    let v2_bytes = zip_from_pairs(&[
        ("app/Codex.exe", b"EXE-V2"),
        ("app/resources/app.asar", b"ASAR-V2"),
    ]);
    let v3_bytes = zip_from_pairs(&[
        ("app/Codex.exe", b"EXE-V3"),
        ("app/resources/app.asar", b"ASAR-V3"),
    ]);
    fs::write(&zip_v1, &v1_bytes).unwrap();
    fs::write(&zip_v2, &v2_bytes).unwrap();
    fs::write(&zip_v3, &v3_bytes).unwrap();
    let sha_v1 = sha256_hex(&v1_bytes);
    let sha_v2 = sha256_hex(&v2_bytes);
    let sha_v3 = sha256_hex(&v3_bytes);

    // 1. Fresh install v1 -> writes authoritative `cca-owned-files.txt`.
    let out1 = publish_portable_zip_install(
        &shared,
        "owned-demo",
        "codex",
        "1.0.0",
        &zip_v1,
        &sha_v1,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v1.clone(),
            manifest_sha256: sha_v1.clone(),
        },
        &dest,
        &[],
        "pub-v1",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();
    assert!(out1.preserved_user_files_dir.is_none());
    let manifest_text =
        fs::read_to_string(dest.join(installer::OWNED_FILES_MANIFEST_NAME)).unwrap();
    assert!(manifest_text.contains("app/Codex.exe"));
    assert!(manifest_text.contains("app/resources/app.asar"));

    // 2. User drops personal files at root and inside `app/`.
    fs::create_dir_all(dest.join("my-project")).unwrap();
    fs::write(dest.join("my-project/notes.md"), b"USER-ROOT-NOTES").unwrap();
    fs::write(dest.join("app/user-script.ps1"), b"USER-APP-SCRIPT").unwrap();

    // 3. Upgrade to v2 crashes AFTER swap and BEFORE registration/cleanup/audit.
    let err_v2 = publish_portable_zip_install(
        &shared,
        "owned-demo",
        "codex",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest,
        &[],
        "pub-v2",
        "community",
        &audit,
        None,
        DirPublishFault::AfterNewPublishedBeforeAudit,
    )
    .unwrap_err();
    assert!(err_v2.to_string().contains("AfterNewPublishedBeforeAudit"));

    // 4. Restart recovery finalizes v2 -> preserves BOTH user-added files in sibling preserved dir!
    let lock = shared
        .try_acquire_lock(&dest, "community", "rec-v2", "recover-publish")
        .unwrap();
    let recovered = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
        .unwrap()
        .expect("must recover interrupted v2 publish");
    drop(lock);

    let preserved = recovered
        .preserved_user_files_dir
        .expect("unowned user files MUST be preserved on upgrade");
    assert!(preserved.is_dir());
    assert_eq!(
        fs::read(preserved.join("my-project/notes.md")).unwrap(),
        b"USER-ROOT-NOTES"
    );
    assert_eq!(
        fs::read(preserved.join("app/user-script.ps1")).unwrap(),
        b"USER-APP-SCRIPT"
    );
    assert_eq!(fs::read(dest.join("app/Codex.exe")).unwrap(), b"EXE-V2");
    assert!(audit
        .snapshot()
        .iter()
        .any(|r| r.action == "app-update" && r.note.contains("用户新增文件")));

    // 5. Clean upgrade to v3 with NO extra user files -> `preserved_user_files_dir` is None!
    let out3 = publish_portable_zip_install(
        &shared,
        "owned-demo",
        "codex",
        "3.0.0",
        &zip_v3,
        &sha_v3,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v3.clone(),
            manifest_sha256: sha_v3.clone(),
        },
        &dest,
        &[],
        "pub-v3",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();
    assert!(out3.preserved_user_files_dir.is_none());
    assert_eq!(fs::read(dest.join("app/Codex.exe")).unwrap(), b"EXE-V3");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn m2_2h_p1_legacy_no_manifest_upgrade_interrupted_preservation_retry_and_preexisting_manifest_zip()
{
    let dir = fresh_temp_dir("m2_2h_p1_preserve_regressions");
    let shared = SharedStateRoot::with_base_dir(dir.join("shared"));
    let audit = MemoryAuditSink::new();
    let dest = dir.join("codex-legacy");

    // 1. ZIP already containing a stale `cca-owned-files.txt` must import cleanly without Win32 80!
    let zip_with_manifest = dir.join("with_manifest_v1.zip");
    let v1_bytes = zip_from_pairs(&[
        ("app/Codex.exe", b"EXE-V1" as &[u8]),
        ("app/resources/app.asar", b"ASAR-V1" as &[u8]),
        (
            installer::OWNED_FILES_MANIFEST_NAME,
            b"stale-entry\n" as &[u8],
        ),
    ]);
    let zip_v2 = dir.join("v2.zip");
    let v2_bytes = zip_from_pairs(&[
        ("app/Codex.exe", b"EXE-V2" as &[u8]),
        ("app/resources/app.asar", b"ASAR-V2" as &[u8]),
    ]);
    let zip_v3 = dir.join("v3.zip");
    let v3_bytes = zip_from_pairs(&[
        ("app/Codex.exe", b"EXE-V3" as &[u8]),
        ("app/resources/app.asar", b"ASAR-V3" as &[u8]),
    ]);
    fs::write(&zip_with_manifest, &v1_bytes).unwrap();
    fs::write(&zip_v2, &v2_bytes).unwrap();
    fs::write(&zip_v3, &v3_bytes).unwrap();
    let sha_v1 = sha256_hex(&v1_bytes);
    let sha_v2 = sha256_hex(&v2_bytes);
    let sha_v3 = sha256_hex(&v3_bytes);

    publish_portable_zip_install(
        &shared,
        "legacy-id",
        "codex",
        "1.0.0",
        &zip_with_manifest,
        &sha_v1,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_with_manifest.clone(),
            manifest_sha256: sha_v1.clone(),
        },
        &dest,
        &[],
        "pub-v1",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();
    let manifest_after =
        fs::read_to_string(dest.join(installer::OWNED_FILES_MANIFEST_NAME)).unwrap();
    assert!(manifest_after.contains("app/Codex.exe"));
    assert!(!manifest_after.contains("stale-entry"));

    // 2. Simulate legacy M2.2-L install by deleting `cca-owned-files.txt`, then add a user note.
    fs::remove_file(dest.join(installer::OWNED_FILES_MANIFEST_NAME)).unwrap();
    fs::write(dest.join("user-note.txt"), b"DO-NOT-LOSE-LEGACY-NOTE").unwrap();

    let out2 = publish_portable_zip_install(
        &shared,
        "legacy-id",
        "codex",
        "2.0.0",
        &zip_v2,
        &sha_v2,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v2.clone(),
            manifest_sha256: sha_v2.clone(),
        },
        &dest,
        &[],
        "pub-v2",
        "community",
        &audit,
        None,
        DirPublishFault::None,
    )
    .unwrap();
    let legacy_preserved = out2
        .preserved_user_files_dir
        .expect("legacy install without manifest MUST preserve files instead of silently deleting");
    assert_eq!(
        fs::read(legacy_preserved.join("user-note.txt")).unwrap(),
        b"DO-NOT-LOSE-LEGACY-NOTE"
    );
    assert_eq!(fs::read(dest.join("app/Codex.exe")).unwrap(), b"EXE-V2");

    // 3. Simulate interrupted preservation copy with TWO user files:
    //    File 1 already copied (and even partially torn in another run!), File 2 locked by Windows
    //    share-mode=0 handle on first recovery attempt, then unlocked -> subsequent retries MUST succeed!
    fs::write(dest.join("note-a.txt"), b"USER-FILE-A").unwrap();
    fs::write(dest.join("note-b.txt"), b"USER-FILE-B").unwrap();

    let err_v3 = publish_portable_zip_install(
        &shared,
        "legacy-id",
        "codex",
        "3.0.0",
        &zip_v3,
        &sha_v3,
        ManifestProvenance::UserSuppliedLocal {
            source_path: zip_v3.clone(),
            manifest_sha256: sha_v3.clone(),
        },
        &dest,
        &[],
        "pub-v3",
        "community",
        &audit,
        None,
        DirPublishFault::AfterNewPublishedBeforeAudit,
    )
    .unwrap_err();
    assert!(err_v3.to_string().contains("AfterNewPublishedBeforeAudit"));

    // Lock `note-b.txt` inside `.old` exclusively on Windows so recovery copies `note-a.txt`
    // and fails mid-preservation on `note-b.txt`!
    let old_dir = tx_engine::tx_scoped_sibling_path(&dest, "pub-v3", "old");
    assert!(old_dir.is_dir());
    let preserved_expected = dir.join("codex-legacy-Preserved-Files-pub-v3");
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let locked_file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(old_dir.join("note-b.txt"))
            .unwrap();
        let lock = shared
            .try_acquire_lock(&dest, "community", "rec-v3-a", "recover-publish")
            .unwrap();
        let blocked = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit);
        assert!(
            blocked.is_err(),
            "locked second file must abort preservation before removing old dir"
        );
        drop(lock);
        assert!(
            preserved_expected.join("note-a.txt").is_file(),
            "first file was already copied before failure on second file"
        );
        assert!(
            old_dir.is_dir(),
            "old backup dir must remain until all files preserved"
        );
        drop(locked_file);
    }
    #[cfg(not(windows))]
    {
        fs::create_dir_all(&preserved_expected).unwrap();
        fs::write(preserved_expected.join("note-a.txt"), b"PARTIAL-TORN").unwrap();
    }

    // Retry recovery after unlocking -> must cleanly overwrite/skip file 1, copy file 2, remove .old,
    // clear marker, and record exactly ONE `app-update` audit for pub-v3!
    let lock = shared
        .try_acquire_lock(&dest, "community", "rec-v3-b", "recover-publish")
        .unwrap();
    let rec = recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
        .unwrap()
        .expect("second recovery must complete cleanly without AlreadyExists");
    // Repeated recovery call is an idempotent no-op.
    assert!(
        recover_interrupted_dir_publish_under_lock(&shared, &lock, &audit)
            .unwrap()
            .is_none()
    );
    drop(lock);

    let preserved_v3 = rec.preserved_user_files_dir.unwrap();
    assert_eq!(
        fs::canonicalize(&preserved_v3).unwrap(),
        fs::canonicalize(&preserved_expected).unwrap()
    );
    assert_eq!(
        fs::read(preserved_v3.join("note-a.txt")).unwrap(),
        b"USER-FILE-A"
    );
    assert_eq!(
        fs::read(preserved_v3.join("note-b.txt")).unwrap(),
        b"USER-FILE-B"
    );
    assert!(!old_dir.exists());
    assert_eq!(
        get_managed_install(&shared, "legacy-id")
            .unwrap()
            .unwrap()
            .version,
        "3.0.0"
    );
    let v3_audits = audit
        .snapshot()
        .into_iter()
        .filter(|r| r.tx_id.as_deref() == Some("pub-v3") && r.action == "app-update")
        .count();
    assert_eq!(v3_audits, 1);

    let _ = fs::remove_dir_all(&dir);
}
