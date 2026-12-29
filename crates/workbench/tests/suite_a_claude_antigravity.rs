//! M2.2 & M2.3 Suite A Golden Roundtrip + Process Guard + Crash Recovery Tests
//! for Claude Desktop (dual-ASAR + dual EXE hash sync + cowork-svc guard)
//! and Antigravity Desktop (pure-ASAR runtime injection + BrandTitleMode + cache cleanup).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs;
use std::path::{Path, PathBuf};

use asar_core::fixture::{build_synthetic_electron_exe, snapshot_dir_sha256, AsarFixtureBuilder};
use asar_core::integrity::read_embedded_asar_hash_bytes;
use asar_core::parse_asar_file;
use electron_state::{CodeSignatureStatus, InstallTargetFiles, SignatureVerifier, TxState};
use workbench::audit_store::AuditStore;
use workbench::coordinator::{
    AntigravityLocalizeOptions, ClaudeLocalizeOptions, OperationCoordinator,
};
use workbench::path_guard::PathGuard;
use workbench::process_guard::ProcessProbe;
use workbench::{BrandTitleMode, CrashPoint, SharedStateRoot};

struct StaticProbe(Vec<String>);
impl ProcessProbe for StaticProbe {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(self.0.clone())
    }
}

struct StaticSig(CodeSignatureStatus);
impl SignatureVerifier for StaticSig {
    fn verify_installation(&self, _: &Path, _: Option<&Path>) -> CodeSignatureStatus {
        self.0.clone()
    }
}

fn temp_case_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cca_m22_m23_{name}_{}_{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn build_claude_dual_asar_fixture(root: &Path) -> InstallTargetFiles {
    let resources = root.join("resources");
    let primary_asar = resources.join("app.asar");
    let secondary_asar = resources.join("ion-dist.asar");
    let exe_path = root.join("Claude.exe");

    let mut primary = AsarFixtureBuilder::new();
    primary
        .with_package_version("claude", "1.0.10")
        .add_text(
            "dist/main.js",
            r#"
const tray = [
  { role: "Quit Claude", label: "Quit Claude" },
  { icon: "Show Claude", label: "Show Claude" },
  { label: "Check for Updates..." },
];
"#,
        )
        .add_unpacked_file("native/claude_helper.node", vec![7, 8, 9, 10]);
    let primary_hdr = primary.write_to_disk(&primary_asar).unwrap();

    let mut secondary = AsarFixtureBuilder::new();
    secondary.add_text(
        "assets/renderer.js",
        r#"
// New Conversation comment stays intact
const buttons = [
  { icon: "New Conversation", title: "New Conversation" },
  { type: "API Settings", label: "API Settings" },
  { glyph: "Extended thinking", hint: "Extended thinking" },
  { text: "tokens", action: "Copy" },
];
"#,
    );
    let secondary_hdr = secondary.write_to_disk(&secondary_asar).unwrap();

    fs::write(
        &exe_path,
        build_synthetic_electron_exe(&[
            ("app.asar", &primary_hdr),
            ("ion-dist.asar", &secondary_hdr),
        ]),
    )
    .unwrap();

    InstallTargetFiles {
        app: "claude".into(),
        install_root: root.to_path_buf(),
        primary_asar,
        secondary_asar: Some(secondary_asar),
        exe_path: Some(exe_path),
        explicit_app_version: None,
    }
}

#[test]
fn m22_claude_dual_asar_golden_roundtrip_blocks_cowork_svc_and_recovers_crash() {
    let base = temp_case_dir("claude_golden");
    let app_root = base.join("AnthropicClaude").join("app-1.0.10");
    let target = build_claude_dual_asar_fixture(&app_root);
    let orig_snap = snapshot_dir_sha256(&app_root, false).unwrap();
    let orig_exe_len = fs::metadata(target.exe_path.as_ref().unwrap())
        .unwrap()
        .len();

    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_state")),
        PathGuard::empty(),
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    );
    coord
        .path_guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();

    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let stopped = StaticProbe(vec![]);
    let cowork_only = StaticProbe(vec!["cowork-svc.exe".into()]);

    // 1. Background `cowork-svc.exe` ALONE must block localization with zero mutations!
    let err = coord
        .execute_guarded_claude_localize(
            &target,
            &ClaudeLocalizeOptions::default(),
            "tx-claude-blocked",
            &sig,
            &cowork_only,
        )
        .unwrap_err();
    assert_eq!(err.code, workbench::ErrorCode::ProcessRunning);
    assert!(err.message.contains("cowork-svc.exe"), "got: {err}");
    assert_eq!(orig_snap, snapshot_dir_sha256(&app_root, false).unwrap());

    // 2. Crash mid-commit after primary_asar swap, BEFORE secondary_asar & Claude.exe swap!
    let crash = tx_engine::fault_injection::with(CrashPoint::MidCommittingAfter(1), || {
        coord.execute_guarded_claude_localize(
            &target,
            &ClaudeLocalizeOptions::default(),
            "tx-claude-crash",
            &sig,
            &stopped,
        )
    })
    .unwrap_err();
    assert!(crash.message.contains("MidCommittingAfter(1)"));

    let pending = coord.discover_pending(&app_root).unwrap();
    assert_eq!(pending.len(), 1);
    let rec = coord
        .recover_pending("claude", &app_root, "tx-claude-crash", &stopped)
        .unwrap();
    assert_eq!(rec.final_state, TxState::RolledBack);
    assert_eq!(
        orig_snap,
        snapshot_dir_sha256(&app_root, false).unwrap(),
        "crash recovery must restore exact pre-crash bytes"
    );

    // 3. Clean dual-ASAR localization: patches BOTH app.asar and ion-dist.asar AND syncs BOTH
    //    64-byte ASAR hashes in Claude.exe without altering exe size!
    let res = coord
        .execute_guarded_claude_localize(
            &target,
            &ClaudeLocalizeOptions::default(),
            "tx-claude-loc-1",
            &sig,
            &stopped,
        )
        .unwrap();
    assert_eq!(res.primary_stats.replaced_count, 3);
    assert_eq!(res.secondary_stats.as_ref().unwrap().replaced_count, 3);
    assert_eq!(res.total_stats.replaced_count, 6);
    assert!(res.total_stats.skipped_trap_count >= 5);
    assert_eq!(
        fs::metadata(target.exe_path.as_ref().unwrap())
            .unwrap()
            .len(),
        orig_exe_len
    );

    // Verify patched JS preserves structural traps (`role:`, `icon:`, `type:`, `glyph:`, `tokens`, `Copy`)
    let patched_primary = parse_asar_file(&target.primary_asar).unwrap();
    let main_js = patched_primary.read_entry_utf8("dist/main.js").unwrap();
    assert!(main_js.contains(r#"role: "Quit Claude", label: "退出 Claude""#));
    assert!(main_js.contains(r#"icon: "Show Claude", label: "显示 Claude""#));
    assert!(main_js.contains(r#"label: "检查更新...""#));

    let patched_secondary = parse_asar_file(target.secondary_asar.as_ref().unwrap()).unwrap();
    let renderer_js = patched_secondary
        .read_entry_utf8("assets/renderer.js")
        .unwrap();
    assert!(renderer_js.contains("// New Conversation comment stays intact"));
    assert!(renderer_js.contains(r#"icon: "New Conversation", title: "新建对话""#));
    assert!(renderer_js.contains(r#"type: "API Settings", label: "API 设置""#));
    assert!(renderer_js.contains(r#"glyph: "Extended thinking", hint: "深度思考""#));
    assert!(renderer_js.contains(r#"text: "tokens", action: "Copy""#));

    // Verify BOTH embedded hashes in Claude.exe match the new ASAR headers!
    let exe_bytes = fs::read(target.exe_path.as_ref().unwrap()).unwrap();
    assert_eq!(
        read_embedded_asar_hash_bytes(&exe_bytes, "app.asar").unwrap(),
        patched_primary.header_sha256()
    );
    assert_eq!(
        read_embedded_asar_hash_bytes(&exe_bytes, "ion-dist.asar").unwrap(),
        patched_secondary.header_sha256()
    );

    // 4. Idempotent second localization performs ZERO disk rewrites!
    let patched_snap = snapshot_dir_sha256(&app_root, false).unwrap();
    let second = coord
        .execute_guarded_claude_localize(
            &target,
            &ClaudeLocalizeOptions::default(),
            "tx-claude-loc-2",
            &sig,
            &stopped,
        )
        .unwrap();
    assert_eq!(second.patch.replaced_count, 0);
    assert_eq!(second.total_stats.replaced_count, 0);
    assert_eq!(second.total_stats.already_localized_count, 6);
    assert_eq!(patched_snap, snapshot_dir_sha256(&app_root, false).unwrap());

    // 5. Restore returns BOTH ASARs + Claude.exe + unpacked directory 100% byte-identical to initial snapshot!
    let restored = coord
        .execute_guarded_claude_restore(&target, "tx-claude-rst-1", &sig, &stopped)
        .unwrap();
    assert_eq!(restored.app, "claude");
    assert_eq!(
        orig_snap,
        snapshot_dir_sha256(&app_root, false).unwrap(),
        "Suite A golden roundtrip MUST restore 100% byte-identical Claude installation"
    );

    let _ = fs::remove_dir_all(&base);
}

fn build_antigravity_fixture(root: &Path) -> (InstallTargetFiles, PathBuf) {
    let resources = root.join("resources");
    let asar_path = resources.join("app.asar");
    let exe_path = root.join("Antigravity.exe");

    let mut b = AsarFixtureBuilder::new();
    b.with_package_version("antigravity", "0.9.1")
        .add_text("dist/preload.js", "window.__agBoot = true;\n")
        .add_text("menu.js", "module.exports = { app: 'Antigravity' };\n")
        .add_unpacked_file("native/ag_native.node", vec![42, 43, 44, 45])
        .add_symlink("dist/current-link.js", "preload.js");
    let _hdr = b.write_to_disk(&asar_path).unwrap();
    // Main binary contains arbitrary bytes that MUST remain 100% untouched (pure-ASAR invariant).
    fs::write(&exe_path, b"UNTOUCHED-ANTIGRAVITY-MAIN-BINARY-PAYLOAD").unwrap();

    let target = InstallTargetFiles {
        app: "antigravity".into(),
        install_root: root.to_path_buf(),
        primary_asar: asar_path,
        secondary_asar: None,
        exe_path: None,
        explicit_app_version: None,
    };
    (target, exe_path)
}

#[test]
fn version_pinned_preload_uses_verified_override_and_survives_relocalization() {
    use i18n_pack::{builtin_pack, PackLocale, PreloadAnchor, TargetApp};

    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let app = base.join("app");
    let (target, _) = build_antigravity_fixture(&app);
    let mut builder = AsarFixtureBuilder::new();
    builder
        .add_text(
            "package.json",
            r#"{"name":"antigravity","version":"0.9.1","main":"main.js"}"#,
        )
        .add_text(
            "main.js",
            "new (require('electron').BrowserWindow)({webPreferences:{preload:dynamicEntry()}})",
        )
        .add_text("one/preload.js", "// other window\n")
        .add_text("win/entry.cjs", "// primary window\n");
    builder.write_to_disk(&target.primary_asar).unwrap();
    let original = fs::read(&target.primary_asar).unwrap();
    let dir = base.join("packs");
    fs::create_dir_all(&dir).unwrap();
    let mut pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
    pack.preload_anchors.push(PreloadAnchor {
        client_version: "0.9.1".into(),
        asar_sha256: asar_core::sha256_hex(&original),
        preload_entry_path: "win/entry.cjs".into(),
    });
    let bytes = serde_json::to_vec(&pack).unwrap();
    fs::write(dir.join("pack.json"), &bytes).unwrap();
    let manifest = serde_json::json!({"schemaVersion":1, "publishedAt":"2026-01-01",
        "files":[{"app":"antigravity","locale":"zh-CN","filename":"pack.json",
        "packVersion":pack.pack_version,"sha256":asar_core::sha256_hex(&bytes)}]});
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();

    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("state")),
        PathGuard::empty(),
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    );
    coord
        .path_guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();
    coord.path_guard.allow_root(&dir).unwrap();
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let stopped = StaticProbe(vec![]);
    let mut options = AntigravityLocalizeOptions {
        override_pack_dir: Some(dir),
        clear_caches: false,
        ..Default::default()
    };
    let first = coord
        .execute_guarded_antigravity_localize(&target, &options, "anchor-first", &sig, &stopped)
        .unwrap();
    assert_eq!(first.preload_entry_path, "win/entry.cjs");
    assert_eq!(first.pack_source_kind, "verified-override");
    let patched = fs::read(&target.primary_asar).unwrap();
    assert_ne!(patched, original);
    let again = coord
        .execute_guarded_antigravity_localize(&target, &options, "anchor-again", &sig, &stopped)
        .unwrap();
    assert_eq!(again.preload_entry_path, first.preload_entry_path);
    assert_eq!(fs::read(&target.primary_asar).unwrap(), patched);
    options.brand_title_mode = BrandTitleMode::Hidden;
    coord
        .execute_guarded_antigravity_localize(&target, &options, "anchor-brand", &sig, &stopped)
        .unwrap();
    assert_ne!(fs::read(&target.primary_asar).unwrap(), patched);
    let changed = parse_asar_file(&target.primary_asar).unwrap();
    assert_eq!(
        changed.read_entry_utf8("one/preload.js").unwrap(),
        "// other window\n"
    );
    // Preserve the index and all embedded scripts, including the existing sentinel.
    // A changed whole-file digest must still invalidate the recorded output.
    let current = fs::read(&target.primary_asar).unwrap();
    let mut foreign = current.clone();
    foreign.extend_from_slice(b"changed after the previous commit");
    fs::write(&target.primary_asar, &foreign).unwrap();
    assert!(coord
        .execute_guarded_antigravity_localize(&target, &options, "anchor-stale", &sig, &stopped)
        .is_err());
    assert_eq!(fs::read(&target.primary_asar).unwrap(), foreign);
    fs::write(&target.primary_asar, current).unwrap();
    coord
        .execute_guarded_antigravity_restore(&target, "anchor-restore", false, None, &sig, &stopped)
        .unwrap();
    assert_eq!(fs::read(&target.primary_asar).unwrap(), original);
}

#[test]
fn m23_antigravity_pure_asar_golden_roundtrip_brand_modes_and_guarded_cache_cleanup() {
    let base = temp_case_dir("antigravity_golden");
    let app_root = base.join("Antigravity");
    let (target, exe_path) = build_antigravity_fixture(&app_root);
    let orig_snap = snapshot_dir_sha256(&app_root, false).unwrap();
    let orig_exe_bytes = fs::read(&exe_path).unwrap();

    // Create isolated Electron user-data caches (top-level + Partitions/hub-browser-* + non-cache folder).
    let user_data = base.join("UserData").join("Antigravity");
    let cache_main = user_data.join("Cache");
    let code_cache = user_data.join("Code Cache");
    let gpu_cache = user_data.join("GPUCache");
    let hub_cache = user_data
        .join("Partitions")
        .join("hub-browser-1")
        .join("Cache");
    let user_settings = user_data.join("Preferences");
    for dir in [&cache_main, &code_cache, &gpu_cache, &hub_cache] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("entry.bin"), b"stale-bytecode").unwrap();
    }
    fs::write(&user_settings, b"{\"theme\":\"dark\"}").unwrap();

    // Outside-allowlist cache root MUST be skipped!
    let unauthorized_data = base.join("UnauthorizedOutside").join("Antigravity");
    fs::create_dir_all(unauthorized_data.join("Cache")).unwrap();
    fs::write(unauthorized_data.join("Cache").join("keep.bin"), b"keep").unwrap();

    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_state")),
        PathGuard::empty(),
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    );
    coord
        .path_guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();
    coord.path_guard.allow_root(&user_data).unwrap();

    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let stopped = StaticProbe(vec![]);
    let running = StaticProbe(vec!["Antigravity.exe".into()]);

    // 1. Running Antigravity.exe blocks localization with zero mutations!
    let proc_err = coord
        .execute_guarded_antigravity_localize(
            &target,
            &AntigravityLocalizeOptions {
                cache_data_roots: Some(vec![user_data.clone()]),
                ..AntigravityLocalizeOptions::default()
            },
            "tx-ag-proc",
            &sig,
            &running,
        )
        .unwrap_err();
    assert_eq!(proc_err.code, workbench::ErrorCode::ProcessRunning);
    assert!(proc_err.message.contains("Antigravity.exe"));
    assert_eq!(orig_snap, snapshot_dir_sha256(&app_root, false).unwrap());

    // 2. Crash mid-commit rolls back cleanly to exact initial bytes (caches untouched on crash!).
    let crash_err = tx_engine::fault_injection::with(CrashPoint::MidCommittingAfter(1), || {
        coord.execute_guarded_antigravity_localize(
            &target,
            &AntigravityLocalizeOptions {
                cache_data_roots: Some(vec![user_data.clone()]),
                ..AntigravityLocalizeOptions::default()
            },
            "tx-ag-crash",
            &sig,
            &stopped,
        )
    })
    .unwrap_err();
    assert!(crash_err.message.contains("MidCommittingAfter(1)"));
    let rec = coord
        .recover_pending("antigravity", &app_root, "tx-ag-crash", &stopped)
        .unwrap();
    assert_eq!(rec.final_state, TxState::RolledBack);
    assert_eq!(orig_snap, snapshot_dir_sha256(&app_root, false).unwrap());
    assert!(
        cache_main.is_dir(),
        "cache must NOT be cleared when commit crashed"
    );

    // 3. Clean pure-ASAR localization (default English BrandTitleMode) + multi-level cache cleanup!
    let res1 = coord
        .execute_guarded_antigravity_localize(
            &target,
            &AntigravityLocalizeOptions {
                brand_title_mode: BrandTitleMode::English,
                clear_caches: true,
                cache_data_roots: Some(vec![user_data.clone(), unauthorized_data.clone()]),
                ..AntigravityLocalizeOptions::default()
            },
            "tx-ag-loc-1",
            &sig,
            &stopped,
        )
        .unwrap();
    assert_eq!(res1.preload_entry_path, "dist/preload.js");
    assert_eq!(res1.brand_title_mode, BrandTitleMode::English);
    assert!(res1.entry_count >= 20);
    assert!(res1.skip_selector_count >= 10);
    assert_eq!(res1.cleared_cache_dirs.len(), 4);
    assert_eq!(res1.skipped_cache_dirs.len(), 1);
    assert!(!cache_main.exists());
    assert!(!code_cache.exists());
    assert!(!gpu_cache.exists());
    assert!(!hub_cache.exists());
    assert!(user_settings.is_file(), "user Preferences MUST stay intact");
    assert!(
        unauthorized_data.join("Cache").join("keep.bin").is_file(),
        "outside-allowlist cache dir MUST NOT be touched"
    );
    // Main binary MUST remain 100% byte-identical!
    assert_eq!(fs::read(&exe_path).unwrap(), orig_exe_bytes);
    let patched_status = coord.scan_backup_status(&target, &sig).unwrap();
    assert!(patched_status.has_backup && patched_status.is_patched);

    // Verify unpacked & symlink entries preserved inside patched ASAR!
    let parsed = parse_asar_file(&target.primary_asar).unwrap();
    let entries = parsed.list_entries().unwrap();
    assert!(entries
        .iter()
        .any(|e| e.relative_path == "native/ag_native.node" && e.unpacked));
    assert!(entries
        .iter()
        .any(|e| e.relative_path == "dist/current-link.js" && e.is_symlink));
    let preload_src = parsed.read_entry_utf8("dist/preload.js").unwrap();
    assert!(preload_src.contains(adapter_antigravity::CCA_I18N_BEGIN));
    assert!(preload_src.contains(r#"const CCA_BRAND_MODE = "english";"#));

    // 4. Idempotent second localization (same BrandTitleMode) performs ZERO disk rewrites!
    let patched_snap = snapshot_dir_sha256(&app_root, false).unwrap();
    let res2 = coord
        .execute_guarded_antigravity_localize(
            &target,
            &AntigravityLocalizeOptions {
                brand_title_mode: BrandTitleMode::English,
                clear_caches: false,
                ..AntigravityLocalizeOptions::default()
            },
            "tx-ag-loc-2",
            &sig,
            &stopped,
        )
        .unwrap();
    assert_eq!(res2.patch.replaced_count, 0);
    assert_eq!(patched_snap, snapshot_dir_sha256(&app_root, false).unwrap());

    // 5. Switch BrandTitleMode to Translated cleanly replaces single sentinel block without duplication!
    let res3 = coord
        .execute_guarded_antigravity_localize(
            &target,
            &AntigravityLocalizeOptions {
                brand_title_mode: BrandTitleMode::Translated,
                clear_caches: false,
                ..AntigravityLocalizeOptions::default()
            },
            "tx-ag-loc-3",
            &sig,
            &stopped,
        )
        .unwrap();
    assert_eq!(res3.brand_title_mode, BrandTitleMode::Translated);
    let preload_translated = parse_asar_file(&target.primary_asar)
        .unwrap()
        .read_entry_utf8("dist/preload.js")
        .unwrap();
    assert_eq!(
        preload_translated
            .matches(adapter_antigravity::CCA_I18N_BEGIN)
            .count(),
        1
    );
    assert!(preload_translated.contains(r#"const CCA_BRAND_MODE = "translated";"#));

    // 6. Restore returns app.asar + unpacked + Antigravity.exe 100% byte-identical to initial snapshot!
    fs::create_dir_all(&cache_main).unwrap();
    let rst = coord
        .execute_guarded_antigravity_restore(
            &target,
            "tx-ag-rst-1",
            true,
            Some(vec![user_data.clone()]),
            &sig,
            &stopped,
        )
        .unwrap();
    assert_eq!(rst.journal.app, "antigravity");
    assert_eq!(rst.cleared_cache_dirs.len(), 1);
    assert_eq!(
        orig_snap,
        snapshot_dir_sha256(&app_root, false).unwrap(),
        "Suite A golden roundtrip MUST restore 100% byte-identical Antigravity installation"
    );
    let restored_status = coord.scan_backup_status(&target, &sig).unwrap();
    assert!(restored_status.has_backup);
    assert!(
        !restored_status.is_patched,
        "after restore, backup remains intact while localized/patched state MUST flip back to false"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m22_m23_macos_app_bundles_sync_bplist_and_framework_digest_and_restore_byte_identical() {
    use asar_core::{
        compute_macos_integrity_dictionary_digest, plist_integrity_entries,
        read_electron_framework_active_digests, ELECTRON_37_MACOS_SENTINEL,
    };

    fn build_framework_with_two_active_slots(digest: [u8; 32]) -> Vec<u8> {
        let mut slot = Vec::with_capacity(66);
        slot.extend_from_slice(ELECTRON_37_MACOS_SENTINEL.as_bytes());
        slot.push(1); // used = 1
        slot.push(1); // version = 1
        slot.extend_from_slice(&digest);

        let mut fw = b"FAKE-UNIVERSAL-MACHO-HEADER".to_vec();
        fw.extend_from_slice(&slot); // arm64 slice
        fw.extend_from_slice(b"---SLICE-GAP---");
        fw.extend_from_slice(&slot); // x86_64 slice
        fw.extend_from_slice(b"TAIL-BYTES");
        fw
    }

    fn write_binary_info_plist(
        path: &Path,
        bundle_id: &str,
        integrity_pairs: &[(&str, &str)],
    ) -> std::collections::BTreeMap<String, (String, String)> {
        let mut expected_map = std::collections::BTreeMap::new();
        for (rel, hash) in integrity_pairs {
            expected_map.insert((*rel).to_string(), ("SHA256".into(), (*hash).to_string()));
        }
        let bytes = asar_core::fixture::build_binary_info_plist(bundle_id, integrity_pairs);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
        expected_map
    }

    let base = temp_case_dir("macos_app_bundles");

    // 1. Build synthetic macOS `Claude.app` with dual ASARs, binary `bplist00` `Info.plist`,
    //    and Universal `Electron Framework` carrying two active 66-byte digest slots!
    let claude_app = base.join("Claude.app");
    let claude_primary = claude_app.join("Contents/Resources/app.asar");
    let claude_secondary = claude_app.join("Contents/Resources/ion-dist.asar");
    let claude_plist = claude_app.join("Contents/Info.plist");
    let claude_fw = claude_app
        .join("Contents/Frameworks/Electron Framework.framework/Versions/A/Electron Framework");

    let mut cb1 = AsarFixtureBuilder::new();
    cb1.with_package_version("claude", "1.0.10")
        .add_text("dist/main.js", r#"const m = { label: "Quit Claude" };"#);
    let c_h1 = cb1.write_to_disk(&claude_primary).unwrap();

    let mut cb2 = AsarFixtureBuilder::new();
    cb2.add_text(
        "assets/ui.js",
        r#"const b = { title: "New Conversation" };"#,
    );
    let c_h2 = cb2.write_to_disk(&claude_secondary).unwrap();

    let c_entries = write_binary_info_plist(
        &claude_plist,
        "com.anthropic.claudefordesktop",
        &[
            ("Resources/app.asar", &c_h1),
            ("Resources/ion-dist.asar", &c_h2),
        ],
    );
    let orig_fw_bytes = build_framework_with_two_active_slots(
        compute_macos_integrity_dictionary_digest(&c_entries),
    );
    fs::create_dir_all(claude_fw.parent().unwrap()).unwrap();
    fs::write(&claude_fw, &orig_fw_bytes).unwrap();
    let claude_orig_snap = snapshot_dir_sha256(&claude_app, false).unwrap();

    // 2. Build synthetic macOS `Antigravity.app` (pure-ASAR: binary `Info.plist` synced,
    //    while `Electron Framework` binary stays 100% UNTOUCHED!).
    let ag_app = base.join("Antigravity.app");
    let ag_primary = ag_app.join("Contents/Resources/app.asar");
    let ag_plist = ag_app.join("Contents/Info.plist");
    let ag_fw = ag_app
        .join("Contents/Frameworks/Electron Framework.framework/Versions/A/Electron Framework");

    let mut ab = AsarFixtureBuilder::new();
    ab.with_package_version("antigravity", "0.9.5")
        .add_text("dist/preload.js", "window.__ag = true;\n");
    let a_h1 = ab.write_to_disk(&ag_primary).unwrap();
    let _ = write_binary_info_plist(
        &ag_plist,
        "com.antigravity.desktop",
        &[("Resources/app.asar", &a_h1)],
    );
    fs::create_dir_all(ag_fw.parent().unwrap()).unwrap();
    fs::write(&ag_fw, b"UNTOUCHED-ANTIGRAVITY-MACOS-FRAMEWORK").unwrap();
    let ag_orig_snap = snapshot_dir_sha256(&ag_app, false).unwrap();

    let claude_target = InstallTargetFiles {
        app: "claude".into(),
        install_root: claude_app.clone(),
        primary_asar: claude_primary.clone(),
        secondary_asar: Some(claude_secondary.clone()),
        exe_path: None,
        explicit_app_version: None,
    };
    let ag_target = InstallTargetFiles {
        app: "antigravity".into(),
        install_root: ag_app.clone(),
        primary_asar: ag_primary.clone(),
        secondary_asar: None,
        exe_path: None,
        explicit_app_version: None,
    };

    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        PathGuard::empty(),
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    );
    coord
        .path_guard
        .set_detected_installations(vec![claude_target.clone(), ag_target.clone()])
        .unwrap();

    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let stopped = StaticProbe(vec![]);

    // A. Claude.app localize -> binary Info.plist & both Electron Framework slots updated cleanly!
    let c_loc1 = coord
        .execute_guarded_claude_localize(
            &claude_target,
            &ClaudeLocalizeOptions::default(),
            "tx-mac-claude-1",
            &sig,
            &stopped,
        )
        .unwrap();
    assert_eq!(c_loc1.total_stats.replaced_count, 2);

    let patched_plist_bytes = fs::read(&claude_plist).unwrap();
    assert!(
        patched_plist_bytes.starts_with(b"bplist"),
        "binary Info.plist encoding must be preserved"
    );
    let patched_entries = plist_integrity_entries(&patched_plist_bytes)
        .unwrap()
        .unwrap();
    let expected_new_p = parse_asar_file(&claude_primary).unwrap().header_sha256();
    let expected_new_s = parse_asar_file(&claude_secondary).unwrap().header_sha256();
    assert_eq!(patched_entries["Resources/app.asar"].1, expected_new_p);
    assert_eq!(patched_entries["Resources/ion-dist.asar"].1, expected_new_s);

    let patched_fw_bytes = fs::read(&claude_fw).unwrap();
    assert_eq!(patched_fw_bytes.len(), orig_fw_bytes.len());
    let expected_fw_digest = compute_macos_integrity_dictionary_digest(&patched_entries);
    let active_digests = read_electron_framework_active_digests(&patched_fw_bytes)
        .unwrap()
        .unwrap();
    assert_eq!(active_digests, vec![expected_fw_digest, expected_fw_digest]);

    // Idempotent second localize performs zero rewrites!
    let c_patched_snap = snapshot_dir_sha256(&claude_app, false).unwrap();
    let c_loc2 = coord
        .execute_guarded_claude_localize(
            &claude_target,
            &ClaudeLocalizeOptions::default(),
            "tx-mac-claude-2",
            &sig,
            &stopped,
        )
        .unwrap();
    assert_eq!(c_loc2.patch.replaced_count, 0);
    assert_eq!(
        c_patched_snap,
        snapshot_dir_sha256(&claude_app, false).unwrap()
    );

    // Restore returns EVERY file in Claude.app 100% byte-identical!
    coord
        .execute_guarded_claude_restore(&claude_target, "tx-mac-claude-rst", &sig, &stopped)
        .unwrap();
    assert_eq!(
        claude_orig_snap,
        snapshot_dir_sha256(&claude_app, false).unwrap(),
        "macOS Claude.app restore must be 100% byte-identical including binary Info.plist and Electron Framework"
    );

    // B. Antigravity.app localize -> updates app.asar + binary Info.plist while keeping Framework untouched!
    coord
        .execute_guarded_antigravity_localize(
            &ag_target,
            &AntigravityLocalizeOptions {
                clear_caches: false,
                ..AntigravityLocalizeOptions::default()
            },
            "tx-mac-ag-1",
            &sig,
            &stopped,
        )
        .unwrap();
    assert_eq!(
        fs::read(&ag_fw).unwrap(),
        b"UNTOUCHED-ANTIGRAVITY-MACOS-FRAMEWORK"
    );
    let ag_plist_after = fs::read(&ag_plist).unwrap();
    assert!(ag_plist_after.starts_with(b"bplist"));
    let ag_entries_after = plist_integrity_entries(&ag_plist_after).unwrap().unwrap();
    assert_eq!(
        ag_entries_after["Resources/app.asar"].1,
        parse_asar_file(&ag_primary).unwrap().header_sha256()
    );

    coord
        .execute_guarded_antigravity_restore(
            &ag_target,
            "tx-mac-ag-rst",
            false,
            None,
            &sig,
            &stopped,
        )
        .unwrap();
    assert_eq!(
        ag_orig_snap,
        snapshot_dir_sha256(&ag_app, false).unwrap(),
        "macOS Antigravity.app restore must be 100% byte-identical"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn incomplete_signature_probe_is_retryable_and_cannot_create_a_local_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let target = build_claude_dual_asar_fixture(&base.join("Claude"));
    let stock = snapshot_dir_sha256(&target.install_root, false).unwrap();
    let state = SharedStateRoot::with_base_dir(base.join("state"));
    let (_, dir) = state.install_dir_for(&target.install_root).unwrap();
    let backups = state.backups_dir_for(&dir);
    let coord = OperationCoordinator::new(
        state,
        PathGuard::empty(),
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    );
    coord
        .path_guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();
    let unavailable = StaticSig(CodeSignatureStatus::VerificationUnavailable {
        reason: "fixture timeout".into(),
    });
    let read_error = coord.inspect_baseline(&target, &unavailable).unwrap_err();
    assert_eq!(read_error.code, workbench::ErrorCode::PreconditionFailed);
    assert!(read_error.message.starts_with("官方签名检查暂未完成"));
    assert!(!base.join("state").exists());
    let write_error = coord
        .execute_guarded_versioned_backup(
            "claude",
            &target.primary_asar,
            &unavailable,
            &StaticProbe(vec![]),
        )
        .unwrap_err();
    assert_eq!(write_error.code, workbench::ErrorCode::PreconditionFailed);
    assert!(write_error.message.starts_with("官方签名检查暂未完成"));
    assert!(!backups.exists());
    assert_eq!(
        snapshot_dir_sha256(&target.install_root, false).unwrap(),
        stock
    );
}

#[test]
fn antigravity_pinned_host_missing_is_retryable_but_unpinned_fixture_remains_local() {
    struct Pinned;
    impl SignatureVerifier for Pinned {
        fn requires_executable(&self) -> bool {
            true
        }
        fn verify_installation(&self, _: &Path, exe: Option<&Path>) -> CodeSignatureStatus {
            if exe.is_some_and(Path::is_file) {
                CodeSignatureStatus::VerifiedOfficial {
                    publisher: "fixture".into(),
                }
            } else {
                CodeSignatureStatus::UnsignedOrUnverified
            }
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let (target, exe) = build_antigravity_fixture(&base.join("Antigravity"));
    let host = fs::read(&exe).unwrap();
    fs::remove_file(&exe).unwrap();
    let state = SharedStateRoot::with_base_dir(base.join("state"));
    let (_, dir) = state.install_dir_for(&target.install_root).unwrap();
    let backups = state.backups_dir_for(&dir);
    let coord = OperationCoordinator::new(
        state,
        PathGuard::empty(),
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_signature_verifiers(
        workbench::SignatureVerifierRegistry::conservative()
            .with_verifier_override("antigravity", std::sync::Arc::new(Pinned)),
    );
    coord
        .path_guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();
    let verifier = coord.signature_verifier_for("antigravity");
    let local = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    assert_eq!(
        coord.inspect_baseline(&target, &local).unwrap().state,
        electron_state::InstallBaselineState::RecordedLocalInitialBaseline
    );
    let error = coord
        .inspect_baseline(&target, verifier.as_ref())
        .unwrap_err();
    assert!(error.message.starts_with("官方签名检查暂未完成"));
    assert!(!base.join("state").exists());
    let error = coord
        .execute_guarded_versioned_backup(
            "antigravity",
            &target.primary_asar,
            verifier.as_ref(),
            &StaticProbe(vec![]),
        )
        .unwrap_err();
    assert_eq!(error.code, workbench::ErrorCode::PreconditionFailed);
    assert!(!backups.exists());
    fs::write(&exe, host).unwrap();
    assert_eq!(
        coord
            .inspect_baseline(&target, verifier.as_ref())
            .unwrap()
            .state,
        electron_state::InstallBaselineState::VerifiedOfficialBaseline
    );
}

#[test]
fn antigravity_archive_matrix_preserves_verified_provenance_without_backing_up_the_exe() {
    struct ExeVerifier(PathBuf);
    impl SignatureVerifier for ExeVerifier {
        fn verify_installation(&self, _: &Path, exe: Option<&Path>) -> CodeSignatureStatus {
            if exe.and_then(|path| path.canonicalize().ok()).as_ref() == Some(&self.0) {
                CodeSignatureStatus::VerifiedOfficial {
                    publisher: "Fixture".into(),
                }
            } else {
                CodeSignatureStatus::UnsignedOrUnverified
            }
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let (target, exe) = build_antigravity_fixture(&base.join("Antigravity"));
    let stock = snapshot_dir_sha256(&target.install_root, false).unwrap();
    let verifier = ExeVerifier(exe.canonicalize().unwrap());
    let probe = StaticProbe(vec![]);
    let state = SharedStateRoot::with_base_dir(base.join("state"));
    let (_, dir) = state.install_dir_for(&target.install_root).unwrap();
    let backups = state.backups_dir_for(&dir);
    let coord = OperationCoordinator::new(
        state,
        PathGuard::empty(),
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    );
    coord
        .path_guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();
    let original_host = fs::read(&exe).unwrap();
    assert_eq!(
        coord.inspect_baseline(&target, &verifier).unwrap().state,
        electron_state::InstallBaselineState::VerifiedOfficialBaseline
    );
    let mut spec = asar_core::AsarPatchSpec::for_archive(
        &asar_core::open_header(&target.primary_asar).unwrap(),
    );
    spec.replace(
        "menu.js",
        b"module.exports = { app: 'Fixture' };\n".to_vec(),
    );
    // Verify the planning and commit decisions independently. A previously
    // verified host cannot carry the second check across a probe outage.
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct LaterTimeout(AtomicUsize);
    impl SignatureVerifier for LaterTimeout {
        fn verify_installation(&self, _: &Path, exe: Option<&Path>) -> CodeSignatureStatus {
            assert!(exe.is_some_and(Path::is_file));
            if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                CodeSignatureStatus::VerifiedOfficial {
                    publisher: "fixture".into(),
                }
            } else {
                CodeSignatureStatus::VerificationUnavailable {
                    reason: "fixture timeout".into(),
                }
            }
        }
    }
    let interrupted = LaterTimeout(AtomicUsize::new(0));
    let tx = "ag-matrix-second-check";
    let error = coord
        .execute_guarded_archives(
            &target,
            &spec,
            None,
            &[],
            tx,
            "fixture",
            &interrupted,
            &probe,
        )
        .unwrap_err();
    assert_eq!(interrupted.0.load(Ordering::SeqCst), 2);
    assert_eq!(error.code, workbench::ErrorCode::PreconditionFailed);
    assert!(error.message.starts_with("官方签名检查暂未完成"));
    assert!(electron_state::load_active_backup(&backups)
        .unwrap()
        .is_none());
    assert!(!backups.exists());
    assert!(tx_engine::existing_journal_dir(&dir, tx).unwrap().is_none());
    assert_eq!(
        snapshot_dir_sha256(&target.install_root, false).unwrap(),
        stock
    );
    let patch = coord
        .execute_guarded_archives(
            &target,
            &spec,
            None,
            &[],
            "ag-matrix",
            "fixture",
            &verifier,
            &probe,
        )
        .unwrap();
    let backup = electron_state::load_active_backup(&backups)
        .unwrap()
        .unwrap();
    assert_eq!(
        backup.baseline_provenance,
        electron_state::BaselineProvenance::VerifiedOfficialBaseline
    );
    assert_eq!(patch.baseline_provenance, backup.baseline_provenance);
    assert_eq!(patch.backup_id, backup.backup_id);
    assert!(matches!(
        backup.signature_status,
        CodeSignatureStatus::VerifiedOfficial { .. }
    ));
    assert_eq!(backup.files.len(), 1);
    assert_eq!(backup.files[0].role, "primary_asar");
    assert_eq!(fs::read(&exe).unwrap(), original_host);
    coord
        .execute_guarded_restore(&target, &[], "ag-matrix-restore", &verifier, &probe)
        .unwrap();
    assert_eq!(
        snapshot_dir_sha256(&target.install_root, false).unwrap(),
        stock
    );
}

#[test]
fn m23_antigravity_passes_read_only_exe_to_signature_verifier_without_mutating_binary() {
    use std::sync::{Arc, Mutex};

    struct RecordingExeSig {
        seen_exes: Arc<Mutex<Vec<Option<PathBuf>>>>,
    }
    impl SignatureVerifier for RecordingExeSig {
        fn verify_installation(
            &self,
            _install_root: &Path,
            exe_path: Option<&Path>,
        ) -> CodeSignatureStatus {
            self.seen_exes
                .lock()
                .unwrap()
                .push(exe_path.map(Path::to_path_buf));
            if exe_path.is_some_and(|p| p.is_file()) {
                CodeSignatureStatus::VerifiedOfficial {
                    publisher: "Antigravity Official Test".into(),
                }
            } else {
                CodeSignatureStatus::UnsignedOrUnverified
            }
        }
    }

    let base = temp_case_dir("ag_readonly_sig");
    let app_root = base.join("Antigravity");
    let (target, exe_path) = build_antigravity_fixture(&app_root);
    assert!(target.exe_path.is_none());
    let orig_exe = fs::read(&exe_path).unwrap();

    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        PathGuard::empty(),
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    );
    coord
        .path_guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();

    let seen = Arc::new(Mutex::new(Vec::new()));
    let sig = RecordingExeSig {
        seen_exes: Arc::clone(&seen),
    };
    let stopped = StaticProbe(vec![]);

    let cls = coord.inspect_baseline(&target, &sig).unwrap();
    assert_eq!(
        cls.state,
        electron_state::InstallBaselineState::VerifiedOfficialBaseline
    );

    let res = coord
        .execute_guarded_antigravity_localize(
            &target,
            &AntigravityLocalizeOptions {
                clear_caches: false,
                ..AntigravityLocalizeOptions::default()
            },
            "tx-ag-verified-sig",
            &sig,
            &stopped,
        )
        .unwrap();
    assert_eq!(
        res.patch.baseline_provenance,
        electron_state::BaselineProvenance::VerifiedOfficialBaseline
    );
    // Antigravity.exe remained 100% untouched AND was passed read-only to the verifier!
    assert_eq!(fs::read(&exe_path).unwrap(), orig_exe);
    let recorded = seen.lock().unwrap();
    assert!(!recorded.is_empty());
    let canon_exe = fs::canonicalize(&exe_path).unwrap();
    assert!(
        recorded
            .iter()
            .all(|p| p.as_deref().and_then(|x| fs::canonicalize(x).ok()) == Some(canon_exe.clone())),
        "expected read-only Antigravity.exe to be passed on every signature check, got: {:?}",
        *recorded
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m23_macos_antigravity_rejects_active_electron_framework_digest_slot_before_any_write() {
    use asar_core::{compute_macos_integrity_dictionary_digest, ELECTRON_37_MACOS_SENTINEL};

    let base = temp_case_dir("macos_ag_active_fw_reject");
    let ag_app = base.join("Antigravity.app");
    let ag_primary = ag_app.join("Contents/Resources/app.asar");
    let ag_plist = ag_app.join("Contents/Info.plist");
    let ag_fw = ag_app
        .join("Contents/Frameworks/Electron Framework.framework/Versions/A/Electron Framework");
    let cache_dir = base.join("user_data").join("Cache");
    fs::create_dir_all(&cache_dir).unwrap();
    fs::write(cache_dir.join("entry.bin"), b"CACHE-MUST-SURVIVE").unwrap();

    let mut ab = AsarFixtureBuilder::new();
    ab.with_package_version("antigravity", "0.9.9")
        .add_text("dist/preload.js", "window.__ag = true;\n");
    let a_h1 = ab.write_to_disk(&ag_primary).unwrap();

    let mut expected_map = std::collections::BTreeMap::new();
    expected_map.insert(
        "Resources/app.asar".to_string(),
        ("SHA256".to_string(), a_h1.clone()),
    );
    let plist_bytes = asar_core::fixture::build_binary_info_plist(
        "com.antigravity.desktop",
        &[("Resources/app.asar", &a_h1)],
    );
    fs::create_dir_all(ag_plist.parent().unwrap()).unwrap();
    fs::write(&ag_plist, &plist_bytes).unwrap();

    // Embed an ACTIVE (`used == 1`) 66-byte IntegrityDictionaryDigestSlot in Electron Framework!
    let dict_digest = compute_macos_integrity_dictionary_digest(&expected_map);
    let mut fw_bytes = b"FAKE-MACHO-HEADER".to_vec();
    fw_bytes.extend_from_slice(ELECTRON_37_MACOS_SENTINEL.as_bytes());
    fw_bytes.push(1); // used = 1
    fw_bytes.push(1); // version = 1
    fw_bytes.extend_from_slice(&dict_digest);
    fw_bytes.extend_from_slice(b"TAIL");
    fs::create_dir_all(ag_fw.parent().unwrap()).unwrap();
    fs::write(&ag_fw, &fw_bytes).unwrap();

    let ag_target = InstallTargetFiles {
        app: "antigravity".into(),
        install_root: ag_app.clone(),
        primary_asar: ag_primary.clone(),
        secondary_asar: None,
        exe_path: None,
        explicit_app_version: None,
    };

    let shared_dir = base.join("shared");
    let guard = PathGuard::empty();
    guard.allow_root(&base).unwrap();
    guard
        .set_detected_installations(vec![ag_target.clone()])
        .unwrap();

    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(shared_dir.clone()),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    );

    let orig_app_snap = snapshot_dir_sha256(&ag_app, false).unwrap();
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let stopped = StaticProbe(vec![]);

    let err = coord
        .execute_guarded_antigravity_localize(
            &ag_target,
            &AntigravityLocalizeOptions {
                clear_caches: true,
                cache_data_roots: Some(vec![base.join("user_data")]),
                ..AntigravityLocalizeOptions::default()
            },
            "tx-mac-ag-active-fw-reject",
            &sig,
            &stopped,
        )
        .unwrap_err();
    assert!(
        err.message.contains("IntegrityDictionaryDigestSlot") || err.message.contains("纯 ASAR"),
        "expected pure-ASAR active Electron Framework digest rejection, got: {err}"
    );
    // ZERO disk mutations: app bundle, backups, and cache all remain 100% untouched!
    assert_eq!(
        orig_app_snap,
        snapshot_dir_sha256(&ag_app, false).unwrap(),
        "rejected macOS Antigravity.app must remain 100% byte-identical"
    );
    assert!(cache_dir.join("entry.bin").is_file());
    let (_, state_dir) = coord.shared_state.install_dir_for(&ag_app).unwrap();
    assert!(
        electron_state::load_active_backup(&coord.shared_state.backups_dir_for(&state_dir))
            .unwrap()
            .is_none(),
        "rejected pure-ASAR localize must NOT create a stray active backup"
    );

    let _ = fs::remove_dir_all(&base);
}

fn build_claude_macos_fixture(claude_app: &Path) -> InstallTargetFiles {
    use asar_core::{compute_macos_integrity_dictionary_digest, ELECTRON_37_MACOS_SENTINEL};
    let claude_primary = claude_app.join("Contents/Resources/app.asar");
    let claude_secondary = claude_app.join("Contents/Resources/ion-dist.asar");
    let claude_plist = claude_app.join("Contents/Info.plist");
    let claude_fw = claude_app
        .join("Contents/Frameworks/Electron Framework.framework/Versions/A/Electron Framework");

    let mut cb1 = AsarFixtureBuilder::new();
    cb1.with_package_version("claude", "1.0.10")
        .add_text("dist/main.js", r#"const m = { label: "Quit Claude" };"#);
    let c_h1 = cb1.write_to_disk(&claude_primary).unwrap();

    let mut cb2 = AsarFixtureBuilder::new();
    cb2.add_text(
        "assets/ui.js",
        r#"const b = { title: "New Conversation" };"#,
    );
    let c_h2 = cb2.write_to_disk(&claude_secondary).unwrap();

    let mut expected_map = std::collections::BTreeMap::new();
    expected_map.insert(
        "Resources/app.asar".to_string(),
        ("SHA256".into(), c_h1.clone()),
    );
    expected_map.insert(
        "Resources/ion-dist.asar".to_string(),
        ("SHA256".into(), c_h2.clone()),
    );
    let plist_bytes = asar_core::fixture::build_binary_info_plist(
        "com.anthropic.claudefordesktop",
        &[
            ("Resources/app.asar", &c_h1),
            ("Resources/ion-dist.asar", &c_h2),
        ],
    );
    fs::create_dir_all(claude_plist.parent().unwrap()).unwrap();
    fs::write(&claude_plist, &plist_bytes).unwrap();

    let digest = compute_macos_integrity_dictionary_digest(&expected_map);
    let mut fw = b"FAKE-UNIVERSAL-MACHO".to_vec();
    for _ in 0..2 {
        fw.extend_from_slice(ELECTRON_37_MACOS_SENTINEL.as_bytes());
        fw.push(1);
        fw.push(1);
        fw.extend_from_slice(&digest);
        fw.extend_from_slice(b"-GAP-");
    }
    fs::create_dir_all(claude_fw.parent().unwrap()).unwrap();
    fs::write(&claude_fw, &fw).unwrap();

    InstallTargetFiles {
        app: "claude".into(),
        install_root: claude_app.to_path_buf(),
        primary_asar: claude_primary,
        secondary_asar: Some(claude_secondary),
        exe_path: None,
        explicit_app_version: None,
    }
}

#[test]
fn m23_macos_claude_legacy_e49ecb9_backup_upgrades_on_manual_backup_and_localize_then_restores() {
    use asar_core::{
        compute_macos_integrity_dictionary_digest, plist_integrity_entries,
        read_electron_framework_active_digests,
    };

    fn seed_legacy_e49ecb9_dual_asar_backup(
        shared: &SharedStateRoot,
        target: &InstallTargetFiles,
        sig: &dyn SignatureVerifier,
        legacy_id: &str,
    ) {
        let lock = shared
            .try_acquire_lock(
                &target.install_root,
                workbench::default_flavor_id(),
                "seed-legacy",
                "backup",
            )
            .unwrap();
        let cls =
            electron_state::classify_install_baseline(target, &lock.backups_dir(), sig).unwrap();
        let manifest = electron_state::create_versioned_backup_set(
            &lock,
            target,
            &cls,
            electron_state::BaselineProvenance::RecordedLocalInitialBaseline,
            legacy_id,
            false,
        )
        .unwrap();
        assert_eq!(manifest.files.len(), 2);
        assert!(!manifest.files.iter().any(|f| f.role == "info_plist"));
        assert!(!manifest
            .files
            .iter()
            .any(|f| f.role == "electron_framework"));
    }

    let base = temp_case_dir("macos_claude_e49ecb9_upgrade");
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let stopped = StaticProbe(vec![]);

    // Path A: Manual `execute_guarded_versioned_backup` upgrades e49ecb9 backup cleanly!
    {
        let app_a = base.join("case_a").join("Claude.app");
        let target_a = build_claude_macos_fixture(&app_a);
        let shared_a = SharedStateRoot::with_base_dir(base.join("case_a").join("shared"));
        seed_legacy_e49ecb9_dual_asar_backup(&shared_a, &target_a, &sig, "bak-legacy-e49ecb9-a");

        let coord_a = OperationCoordinator::new(
            shared_a.clone(),
            PathGuard::empty(),
            AuditStore::open(base.join("case_a").join("audit.jsonl")),
            workbench::default_flavor_id(),
        );
        coord_a
            .path_guard
            .set_detected_installations(vec![target_a.clone()])
            .unwrap();

        let bak_rec = coord_a
            .execute_guarded_versioned_backup("claude", &target_a.primary_asar, &sig, &stopped)
            .unwrap();
        assert!(bak_rec.note.contains("4 个文件"), "note={}", bak_rec.note);

        let (_, state_dir) = shared_a.install_dir_for(&app_a).unwrap();
        let backups_dir = shared_a.backups_dir_for(&state_dir);
        let active = electron_state::load_active_backup(&backups_dir)
            .unwrap()
            .unwrap();
        assert_ne!(active.backup_id, "bak-legacy-e49ecb9-a");
        assert!(active.files.iter().any(|f| f.role == "info_plist"));
        assert!(active.files.iter().any(|f| f.role == "electron_framework"));

        let old_manifest: electron_state::BackupSetManifest = serde_json::from_slice(
            &fs::read(
                backups_dir
                    .join("bak-legacy-e49ecb9-a")
                    .join("backup-manifest.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(old_manifest.archived, "old e49ecb9 backup must be archived");
    }

    // Path B: Direct `execute_guarded_claude_localize` on an e49ecb9 backup archives it, creates
    //         a complete bundle-aware backup, localizes cleanly, and restores 100% byte-identically!
    {
        let app_b = base.join("case_b").join("Claude.app");
        let target_b = build_claude_macos_fixture(&app_b);
        let orig_snap = snapshot_dir_sha256(&app_b, false).unwrap();
        let shared_b = SharedStateRoot::with_base_dir(base.join("case_b").join("shared"));
        seed_legacy_e49ecb9_dual_asar_backup(&shared_b, &target_b, &sig, "bak-legacy-e49ecb9-b");

        let coord_b = OperationCoordinator::new(
            shared_b.clone(),
            PathGuard::empty(),
            AuditStore::open(base.join("case_b").join("audit.jsonl")),
            workbench::default_flavor_id(),
        );
        coord_b
            .path_guard
            .set_detected_installations(vec![target_b.clone()])
            .unwrap();

        let loc = coord_b
            .execute_guarded_claude_localize(
                &target_b,
                &ClaudeLocalizeOptions::default(),
                "tx-upgrade-e49ecb9-loc",
                &sig,
                &stopped,
            )
            .unwrap();
        assert_eq!(loc.total_stats.replaced_count, 2);

        let (_, state_dir) = shared_b.install_dir_for(&app_b).unwrap();
        let backups_dir = shared_b.backups_dir_for(&state_dir);
        let active = electron_state::load_active_backup(&backups_dir)
            .unwrap()
            .unwrap();
        assert_ne!(active.backup_id, "bak-legacy-e49ecb9-b");
        assert!(active.files.iter().any(|f| f.role == "info_plist"));
        assert!(active.files.iter().any(|f| f.role == "electron_framework"));

        let old_manifest: electron_state::BackupSetManifest = serde_json::from_slice(
            &fs::read(
                backups_dir
                    .join("bak-legacy-e49ecb9-b")
                    .join("backup-manifest.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(old_manifest.archived);

        // Info.plist and Electron Framework slots stay 100% consistent with patched ASARs!
        let plist_entries =
            plist_integrity_entries(&fs::read(app_b.join("Contents/Info.plist")).unwrap())
                .unwrap()
                .unwrap();
        assert_eq!(
            plist_entries["Resources/app.asar"].1,
            parse_asar_file(&target_b.primary_asar)
                .unwrap()
                .header_sha256()
        );
        let fw_path = app_b
            .join("Contents/Frameworks/Electron Framework.framework/Versions/A/Electron Framework");
        let expected_digest = compute_macos_integrity_dictionary_digest(&plist_entries);
        let active_digests = read_electron_framework_active_digests(&fs::read(&fw_path).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(active_digests, vec![expected_digest, expected_digest]);

        // Restore returns EVERY file in Claude.app 100% byte-identical!
        coord_b
            .execute_guarded_claude_restore(&target_b, "tx-upgrade-e49ecb9-rst", &sig, &stopped)
            .unwrap();
        assert_eq!(orig_snap, snapshot_dir_sha256(&app_b, false).unwrap());
    }

    let _ = fs::remove_dir_all(&base);
}

fn mac_antigravity_fixture(
    base: &Path,
) -> (
    InstallTargetFiles,
    PathBuf,
    std::collections::BTreeMap<String, (String, String)>,
) {
    let ag_app = base.join("Antigravity.app");
    let ag_primary = ag_app.join("Contents/Resources/app.asar");
    let ag_plist = ag_app.join("Contents/Info.plist");
    let ag_fw = ag_app
        .join("Contents/Frameworks/Electron Framework.framework/Versions/A/Electron Framework");
    let mut ab = AsarFixtureBuilder::new();
    ab.with_package_version("antigravity", "0.9.9")
        .add_text("dist/preload.js", "window.__ag = true;\n");
    let orig_h1 = ab.write_to_disk(&ag_primary).unwrap();

    let mut orig_map = std::collections::BTreeMap::new();
    orig_map.insert(
        "Resources/app.asar".to_string(),
        ("SHA256".to_string(), orig_h1.clone()),
    );
    let orig_plist = asar_core::fixture::build_binary_info_plist(
        "com.antigravity.desktop",
        &[("Resources/app.asar", &orig_h1)],
    );
    fs::create_dir_all(ag_plist.parent().unwrap()).unwrap();
    fs::write(&ag_plist, &orig_plist).unwrap();
    fs::create_dir_all(ag_fw.parent().unwrap()).unwrap();
    fs::write(&ag_fw, b"NO-ACTIVE-SLOT-FRAMEWORK").unwrap();

    let ag_target = InstallTargetFiles {
        app: "antigravity".into(),
        install_root: ag_app.clone(),
        primary_asar: ag_primary.clone(),
        secondary_asar: None,
        exe_path: None,
        explicit_app_version: None,
    };
    (ag_target, ag_fw, orig_map)
}

#[cfg(target_os = "macos")]
#[test]
fn mac_antigravity_default_cache_roots_exclude_ide_and_preserve_user_content() {
    use std::os::unix::fs::symlink;

    // Exercise the same defaults as the IPC, without changing HOME in the test runner.
    const CHILD: &str = "CCA_TEST_AG_CACHE_HOME";
    let Some(root) = std::env::var_os(CHILD) else {
        let temp = tempfile::Builder::new()
            .prefix("cca-ag-cache-")
            .tempdir()
            .unwrap();
        let home = temp.path().canonicalize().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("mac_antigravity_default_cache_roots_exclude_ide_and_preserve_user_content")
            .current_dir(&home)
            .env_remove("CODEX_HOME")
            .env("HOME", &home)
            .env(CHILD, &home)
            .status()
            .unwrap();
        assert!(status.success() && home.join("verified").is_file());
        return;
    };
    let home = PathBuf::from(root);
    assert_eq!(home, std::env::current_dir().unwrap());
    assert_eq!(
        home.parent().unwrap(),
        std::env::temp_dir().canonicalize().unwrap()
    );
    assert!(home
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("cca-ag-cache-"));
    let support = home.join("Library/Application Support");
    let app = support.join("Antigravity");
    let ide = support.join("Antigravity IDE");
    assert_eq!(
        adapter_antigravity::default_antigravity_userdata_roots().as_slice(),
        std::slice::from_ref(&app)
    );
    fs::create_dir(home.join("Library")).unwrap();
    let seed = |file: &Path| {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, b"fixture").unwrap();
    };
    let protected = [
        app.join("User/settings.json"),
        app.join("Preferences"),
        app.join("Partitions/other/Cache/entry"),
        app.join("Partitions/hub-browser-a/Local Storage/history"),
        ide.join("User/settings.json"),
        ide.join("Cache/entry"),
        ide.join("GPUCache/entry"),
        ide.join("Code Cache/entry"),
        ide.join("Partitions/hub-browser-a/Cache/entry"),
    ];
    for file in &protected {
        seed(file);
    }
    let alias = app.join("Partitions/hub-browser-linked");
    symlink(&ide, &alias).unwrap();
    let (target, _, _) = mac_antigravity_fixture(&home);
    let original = snapshot_dir_sha256(&target.install_root, false).unwrap();
    let guard = PathGuard::new();
    guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(home.join("shared")),
        guard,
        AuditStore::open(home.join("audit.jsonl")),
        workbench::default_flavor_id(),
    );
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let stopped = StaticProbe(vec![]);
    let caches = ["", "Partitions/hub-browser-a"]
        .map(|folder| ["Cache", "Code Cache", "GPUCache"].map(|leaf| app.join(folder).join(leaf)));
    for phase in ["localize", "repeat", "restore"] {
        for dir in caches.iter().flatten() {
            seed(&dir.join("entry"));
        }
        let (cleared, skipped) = if phase == "restore" {
            let res = coord
                .execute_guarded_antigravity_restore(&target, phase, true, None, &sig, &stopped)
                .unwrap();
            (res.cleared_cache_dirs, res.skipped_cache_dirs)
        } else {
            let res = coord
                .execute_guarded_antigravity_localize(
                    &target,
                    &AntigravityLocalizeOptions::default(),
                    phase,
                    &sig,
                    &stopped,
                )
                .unwrap();
            (res.cleared_cache_dirs, res.skipped_cache_dirs)
        };
        assert!(skipped.is_empty(), "{phase}: {skipped:?}");
        assert_eq!(cleared.len(), 6, "{phase}");
        for dir in caches.iter().flatten() {
            assert!(
                !dir.try_exists().unwrap() && cleared.contains(&dir.display().to_string()),
                "{phase}: {dir:?}"
            );
        }
        assert_eq!(fs::read_link(&alias).unwrap(), ide);
        for file in &protected {
            assert_eq!(fs::read(file).unwrap(), b"fixture", "{phase}: {file:?}");
        }
    }
    assert_eq!(
        snapshot_dir_sha256(&target.install_root, false).unwrap(),
        original
    );
    fs::write(home.join("verified"), b"ok").unwrap();
}

#[test]
fn m23_macos_antigravity_idempotent_relocalize_rejects_restored_active_framework_slot_and_preserves_cache(
) {
    use asar_core::{compute_macos_integrity_dictionary_digest, ELECTRON_37_MACOS_SENTINEL};

    let base = temp_case_dir("macos_ag_idemp_fw_reject");
    let (ag_target, ag_fw, orig_map) = mac_antigravity_fixture(&base);
    let user_data = base.join("user_data");
    let cache_dir = user_data.join("Cache");
    fs::create_dir_all(&cache_dir).unwrap();

    let guard = PathGuard::empty();
    guard.allow_root(&base).unwrap();
    guard
        .set_detected_installations(vec![ag_target.clone()])
        .unwrap();

    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    );
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let stopped = StaticProbe(vec![]);

    // 1. First localize succeeds (no active framework digest slot initially).
    coord
        .execute_guarded_antigravity_localize(
            &ag_target,
            &AntigravityLocalizeOptions {
                clear_caches: false,
                cache_data_roots: Some(vec![user_data.clone()]),
                ..AntigravityLocalizeOptions::default()
            },
            "tx-mac-ag-init-ok",
            &sig,
            &stopped,
        )
        .unwrap();

    // 2. Simulate an app repair swapping back an `Electron Framework` carrying an active 66-byte
    //    `IntegrityDictionaryDigestSlot` (for the original Info.plist, now mismatching patched Info.plist),
    //    and plant a cache file that MUST survive a rejected idempotent re-localize!
    let orig_digest = compute_macos_integrity_dictionary_digest(&orig_map);
    let mut restored_fw = b"FAKE-MACHO-HEADER".to_vec();
    restored_fw.extend_from_slice(ELECTRON_37_MACOS_SENTINEL.as_bytes());
    restored_fw.push(1); // used = 1
    restored_fw.push(1); // version = 1
    restored_fw.extend_from_slice(&orig_digest);
    restored_fw.extend_from_slice(b"TAIL");
    fs::write(&ag_fw, &restored_fw).unwrap();
    fs::create_dir_all(&cache_dir).unwrap();
    let cache_file = cache_dir.join("must_survive.bin");
    fs::write(&cache_file, b"DO-NOT-DELETE-CACHE").unwrap();

    // 3. Re-running localize hits the idempotent branch (`plan.already_up_to_date == true`) —
    //    MUST detect the active Framework slot, return `Err` (NEVER `Ok(Committed)`), and keep cache intact!
    let err = coord
        .execute_guarded_antigravity_localize(
            &ag_target,
            &AntigravityLocalizeOptions {
                clear_caches: true,
                cache_data_roots: Some(vec![user_data]),
                ..AntigravityLocalizeOptions::default()
            },
            "tx-mac-ag-idemp-reject",
            &sig,
            &stopped,
        )
        .unwrap_err();
    assert!(
        err.message.contains("IntegrityDictionaryDigestSlot") || err.message.contains("纯 ASAR"),
        "idempotent relocalize must reject active Electron Framework slot, got: {err}"
    );
    assert!(
        cache_file.is_file(),
        "rejected idempotent relocalize MUST NOT delete user caches!"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn m23_macos_antigravity_without_plist_integrity_still_rejects_active_framework_slot_initial_and_idempotent(
) {
    use asar_core::{compute_macos_integrity_dictionary_digest, ELECTRON_37_MACOS_SENTINEL};

    let build_no_integrity_plist = || {
        br#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key>
  <string>com.antigravity.desktop</string>
</dict>
</plist>
"#
        .to_vec()
    };
    let build_active_fw = |header_hash: &str| {
        let mut expected_map = std::collections::BTreeMap::new();
        expected_map.insert(
            "Resources/app.asar".to_string(),
            ("SHA256".to_string(), header_hash.to_string()),
        );
        let digest = compute_macos_integrity_dictionary_digest(&expected_map);
        let mut fw = b"FAKE-MACHO-HEADER".to_vec();
        fw.extend_from_slice(ELECTRON_37_MACOS_SENTINEL.as_bytes());
        fw.push(1); // used = 1
        fw.push(1); // version = 1
        fw.extend_from_slice(&digest);
        fw.extend_from_slice(b"TAIL");
        fw
    };

    let base = temp_case_dir("macos_ag_no_plist_active_fw");
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let stopped = StaticProbe(vec![]);

    // Case 1: Fresh macOS Antigravity.app WITHOUT `ElectronAsarIntegrity` in `Info.plist`,
    //         but WITH an active 66-byte `IntegrityDictionaryDigestSlot` in `Electron Framework`:
    //         initial localize MUST reject BEFORE any write and preserve cache!
    {
        let ag_app = base.join("case1").join("Antigravity.app");
        let ag_primary = ag_app.join("Contents/Resources/app.asar");
        let ag_plist = ag_app.join("Contents/Info.plist");
        let ag_fw = ag_app
            .join("Contents/Frameworks/Electron Framework.framework/Versions/A/Electron Framework");
        let user_data = base.join("case1").join("user_data");
        let cache_dir = user_data.join("Cache");
        fs::create_dir_all(&cache_dir).unwrap();
        let cache_file = cache_dir.join("case1_survive.bin");
        fs::write(&cache_file, b"KEEP-ME").unwrap();

        let mut ab = AsarFixtureBuilder::new();
        ab.with_package_version("antigravity", "0.9.9")
            .add_text("dist/preload.js", "window.__ag = true;\n");
        let h1 = ab.write_to_disk(&ag_primary).unwrap();
        fs::create_dir_all(ag_plist.parent().unwrap()).unwrap();
        fs::write(&ag_plist, build_no_integrity_plist()).unwrap();
        fs::create_dir_all(ag_fw.parent().unwrap()).unwrap();
        fs::write(&ag_fw, build_active_fw(&h1)).unwrap();

        let ag_target = InstallTargetFiles {
            app: "antigravity".into(),
            install_root: ag_app.clone(),
            primary_asar: ag_primary,
            secondary_asar: None,
            exe_path: None,
            explicit_app_version: None,
        };
        let guard = PathGuard::empty();
        guard.allow_root(&base).unwrap();
        guard
            .set_detected_installations(vec![ag_target.clone()])
            .unwrap();
        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(base.join("case1").join("shared")),
            guard,
            AuditStore::open(base.join("case1").join("audit.jsonl")),
            workbench::default_flavor_id(),
        );
        let orig_snap = snapshot_dir_sha256(&ag_app, false).unwrap();
        let err = coord
            .execute_guarded_antigravity_localize(
                &ag_target,
                &AntigravityLocalizeOptions {
                    clear_caches: true,
                    cache_data_roots: Some(vec![user_data]),
                    ..AntigravityLocalizeOptions::default()
                },
                "tx-no-plist-init-reject",
                &sig,
                &stopped,
            )
            .unwrap_err();
        assert!(
            err.message.contains("IntegrityDictionaryDigestSlot") || err.message.contains("纯 ASAR"),
            "initial localize without Info.plist ElectronAsarIntegrity must still reject active Framework slot, got: {err}"
        );
        assert_eq!(orig_snap, snapshot_dir_sha256(&ag_app, false).unwrap());
        assert!(cache_file.is_file());
    }

    // Case 2: macOS Antigravity.app WITHOUT `ElectronAsarIntegrity` in `Info.plist` succeeds
    //         initially (no active slot), then a repair swaps in an `Electron Framework` with an
    //         active slot -> idempotent re-localize MUST reject and preserve cache!
    {
        let ag_app = base.join("case2").join("Antigravity.app");
        let ag_primary = ag_app.join("Contents/Resources/app.asar");
        let ag_plist = ag_app.join("Contents/Info.plist");
        let ag_fw = ag_app
            .join("Contents/Frameworks/Electron Framework.framework/Versions/A/Electron Framework");
        let user_data = base.join("case2").join("user_data");
        let cache_dir = user_data.join("Cache");
        fs::create_dir_all(&cache_dir).unwrap();

        let mut ab = AsarFixtureBuilder::new();
        ab.with_package_version("antigravity", "0.9.9")
            .add_text("dist/preload.js", "window.__ag = true;\n");
        let h1 = ab.write_to_disk(&ag_primary).unwrap();
        fs::create_dir_all(ag_plist.parent().unwrap()).unwrap();
        fs::write(&ag_plist, build_no_integrity_plist()).unwrap();
        fs::create_dir_all(ag_fw.parent().unwrap()).unwrap();
        fs::write(&ag_fw, b"NO-ACTIVE-SLOT").unwrap();

        let ag_target = InstallTargetFiles {
            app: "antigravity".into(),
            install_root: ag_app.clone(),
            primary_asar: ag_primary,
            secondary_asar: None,
            exe_path: None,
            explicit_app_version: None,
        };
        let guard = PathGuard::empty();
        guard.allow_root(&base).unwrap();
        guard
            .set_detected_installations(vec![ag_target.clone()])
            .unwrap();
        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(base.join("case2").join("shared")),
            guard,
            AuditStore::open(base.join("case2").join("audit.jsonl")),
            workbench::default_flavor_id(),
        );

        coord
            .execute_guarded_antigravity_localize(
                &ag_target,
                &AntigravityLocalizeOptions {
                    clear_caches: false,
                    cache_data_roots: Some(vec![user_data.clone()]),
                    ..AntigravityLocalizeOptions::default()
                },
                "tx-no-plist-init-ok",
                &sig,
                &stopped,
            )
            .unwrap();

        fs::write(&ag_fw, build_active_fw(&h1)).unwrap();
        fs::create_dir_all(&cache_dir).unwrap();
        let cache_file = cache_dir.join("case2_survive.bin");
        fs::write(&cache_file, b"KEEP-ME-IDEMP").unwrap();

        let err = coord
            .execute_guarded_antigravity_localize(
                &ag_target,
                &AntigravityLocalizeOptions {
                    clear_caches: true,
                    cache_data_roots: Some(vec![user_data]),
                    ..AntigravityLocalizeOptions::default()
                },
                "tx-no-plist-idemp-reject",
                &sig,
                &stopped,
            )
            .unwrap_err();
        assert!(
            err.message.contains("IntegrityDictionaryDigestSlot") || err.message.contains("纯 ASAR"),
            "idempotent relocalize without Info.plist ElectronAsarIntegrity must still reject active Framework slot, got: {err}"
        );
        assert!(cache_file.is_file());
    }

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn guarded_localization_keeps_signing_cancellable_and_cleans_up_failed_preparation() {
    use std::sync::{Arc, Weak};
    use workbench::{CancelOutcome, ErrorCode, OperationPhase};

    struct Signer {
        coordinator: Weak<OperationCoordinator>,
        cancel: bool,
        operation: &'static str,
        mode: electron_state::MacosBundleSyncMode,
    }
    impl electron_state::PreCommitBundleSigner for Signer {
        fn sign_and_verify(
            &self,
            staged: &Path,
            mode: electron_state::MacosBundleSyncMode,
        ) -> electron_state::Result<()> {
            assert_eq!(mode, self.mode);
            let coordinator = self.coordinator.upgrade().unwrap();
            let snapshot = coordinator.operation_snapshot();
            let progress = snapshot.progress.unwrap();
            assert_eq!(progress.operation_kind, self.operation);
            assert_eq!(progress.phase, OperationPhase::Preparing);
            assert!(progress.cancellable);
            assert!(staged.join("Contents/Info.plist").is_file());
            if self.cancel {
                assert_eq!(
                    coordinator.operation_tracker.cancel(&progress.operation_id),
                    CancelOutcome::Accepted
                );
                Ok(())
            } else {
                Err(electron_state::InstallStateError::SignatureFailed(
                    "fixture signer rejected".into(),
                ))
            }
        }
    }

    for (app, generic) in [
        ("claude", false),
        ("claude", true),
        ("codex", true),
        ("antigravity", true),
    ] {
        for (cancel, expected) in [
            (true, ErrorCode::OperationCancelled),
            (false, ErrorCode::SignatureFailed),
        ] {
            let base = temp_case_dir("signed-mutation");
            let mut target = build_claude_macos_fixture(&base.join("Client.app"));
            if generic {
                target.app = app.into();
                // Some signed apps omit ElectronAsarIntegrity. Signing must still run there.
                fs::write(
                    target.install_root.join("Contents/Info.plist"),
                    b"<?xml version=\"1.0\"?><plist version=\"1.0\"><dict></dict></plist>",
                )
                .unwrap();
                // A complete Framework without an integrity slot can still be
                // signed. Removing just its executable models a damaged bundle.
                fs::write(
                    target.install_root.join(
                        "Contents/Frameworks/Electron Framework.framework/Versions/A/Electron Framework",
                    ),
                    b"fixture framework without an active slot",
                )
                .unwrap();
            }
            let original = snapshot_dir_sha256(&target.install_root, false).unwrap();
            let coordinator = Arc::new_cyclic(|weak| {
                OperationCoordinator::new(
                    SharedStateRoot::with_base_dir(base.join("shared")),
                    PathGuard::empty(),
                    AuditStore::open(base.join("audit.jsonl")),
                    "test",
                )
                .with_bundle_signer(Arc::new(Signer {
                    coordinator: weak.clone(),
                    cancel,
                    operation: if generic {
                        "localize"
                    } else {
                        "claude-localize"
                    },
                    mode: if app == "antigravity" {
                        electron_state::MacosBundleSyncMode::PlistOnly
                    } else {
                        electron_state::MacosBundleSyncMode::PlistAndFramework
                    },
                }))
            });
            coordinator
                .path_guard
                .set_detected_installations(vec![target.clone()])
                .unwrap();
            let (send, events) = std::sync::mpsc::channel();
            coordinator
                .operation_tracker
                .set_progress_observer(move |p| send.send(p.phase).unwrap());
            let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
            let probe = StaticProbe(vec![]);
            let error = if generic {
                let mut primary = asar_core::AsarPatchSpec::new();
                primary.replace("dist/main.js", b"const label = 'Quit'".to_vec());
                coordinator
                    .execute_guarded_archives(
                        &target,
                        &primary,
                        None,
                        &[],
                        "signing-test",
                        "generic",
                        &sig,
                        &probe,
                    )
                    .unwrap_err()
            } else {
                coordinator
                    .execute_guarded_claude_localize(
                        &target,
                        &Default::default(),
                        "signing-test",
                        &sig,
                        &probe,
                    )
                    .unwrap_err()
            };
            assert_eq!(error.code, expected, "{error}");
            assert_eq!(
                snapshot_dir_sha256(&target.install_root, false).unwrap(),
                original
            );
            assert!(coordinator
                .discover_pending(&target.install_root)
                .unwrap()
                .is_empty());
            let phases: Vec<_> = events.try_iter().collect();
            assert!(!phases.contains(&OperationPhase::Committing));
            assert_eq!(phases.last(), Some(&OperationPhase::Idle));
            drop(coordinator);
            fs::remove_dir_all(base).unwrap();
        }
    }
}

#[test]
fn antigravity_unverified_upgrade_accept_and_structural_standalone_localize_preserve_pure_asar() {
    let base = temp_case_dir("ag_unverified_upgrade_accept");
    let app_root = base.join("Antigravity");
    let (target, exe_path) = build_antigravity_fixture(&app_root);
    let orig_exe = fs::read(&exe_path).unwrap();

    let build_standalone_asar = |version: &str| {
        let mut builder = AsarFixtureBuilder::new();
        builder
            .add_text(
                "package.json",
                format!(
                    r#"{{"name":"antigravity","productName":"Antigravity","version":"{version}","main":"dist/main.js"}}"#
                ),
            )
            .add_text(
                "dist/main.js",
                r#"const utils_1 = require("./utils"); utils_1.createWindow();"#,
            )
            .add_text(
                "dist/utils.js",
                r#"
                const electron_1 = require("electron");
                const path_1 = { default: require("path") };
                exports.createWindow = () => {
                    const opts = {
                        webPreferences: {
                            preload: path_1.default.join(__dirname, "preload.js"),
                        },
                    };
                    new electron_1.WebContentsView({
                        webPreferences: {
                            preload: path_1.default.join(__dirname, "catcherPreload.js"),
                        },
                    });
                    return new electron_1.BrowserWindow(opts);
                };
                "#,
            )
            .add_text("dist/preload.js", format!("// antigravity {version}\n"))
            .add_text("dist/catcherPreload.js", "// catcher\n")
            .add_text("dist/mcpAppViews.js", "// mcp\n")
            .add_text("dist/desktopHost/main.js", "// host\n");
        builder.write_to_disk(&target.primary_asar).unwrap();
    };

    // 1. Install v2.38.0 (unanchored synthetic build) and localize once under unsigned verifier.
    build_standalone_asar("2.38.0");
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_state")),
        PathGuard::empty(),
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    );
    coord
        .path_guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();

    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let stopped = StaticProbe(vec![]);
    let opts = AntigravityLocalizeOptions {
        clear_caches: false,
        ..Default::default()
    };

    let first = coord
        .execute_guarded_antigravity_localize(&target, &opts, "ag-v238", &sig, &stopped)
        .unwrap();
    assert_eq!(first.preload_entry_path, "dist/preload.js");
    assert_eq!(fs::read(&exe_path).unwrap(), orig_exe);

    // 2. Simulate upstream unsigned update to v2.40.0 (unanchored!) -> must block as UnverifiedVersionChange.
    build_standalone_asar("2.40.0");
    let blocked = coord
        .execute_guarded_antigravity_localize(&target, &opts, "ag-v240-blocked", &sig, &stopped)
        .unwrap_err();
    assert!(
        blocked.message.contains("UnverifiedVersionChange"),
        "expected UnverifiedVersionChange refusal, got: {blocked}"
    );

    // 3. Explicitly accept the unverified version -> creates RecordedLocalInitialBaseline (pure-ASAR: 1 file)
    //    and records an audit entry while archiving the v2.38.0 backup.
    let accepted = coord
        .execute_accept_unverified_version_by_asar_path(
            "antigravity",
            &target.primary_asar,
            &sig,
            &stopped,
        )
        .unwrap();
    assert_eq!(accepted.app, "antigravity");
    assert_eq!(accepted.app_version, "2.40.0");
    assert_eq!(
        accepted.baseline_provenance,
        electron_state::BaselineProvenance::RecordedLocalInitialBaseline
    );
    assert_eq!(accepted.file_count, 1);
    assert_eq!(fs::read(&exe_path).unwrap(), orig_exe);

    let logs = coord.audit_store.list().unwrap();
    assert!(
        logs.iter().any(|r| r.action == "accept-local-baseline"),
        "expected accept-local-baseline audit record"
    );

    // 4. Subsequent localization on unanchored v2.40.0 succeeds cleanly via structural standalone resolver!
    let second = coord
        .execute_guarded_antigravity_localize(&target, &opts, "ag-v240-ok", &sig, &stopped)
        .unwrap();
    assert_eq!(second.preload_entry_path, "dist/preload.js");
    assert_eq!(fs::read(&exe_path).unwrap(), orig_exe);

    // 5. Launch desktop app inside authorized root succeeds & logs `launch-app`, while rejecting unauthorized roots.
    #[cfg(not(any(windows, target_os = "macos")))]
    fs::write(target.install_root.join("antigravity"), b"#!/bin/sh\n").unwrap();
    let mut spawned_program: Option<String> = None;
    let launched = coord
        .launch_desktop_app_with_spawner("antigravity", &target.install_root, |cmd| {
            spawned_program = Some(cmd.get_program().to_string_lossy().to_string());
            Ok(())
        })
        .unwrap();
    assert_eq!(launched.app, "antigravity");
    assert!(spawned_program.is_some());
    assert!(coord
        .launch_desktop_app_with_spawner("claude", &target.install_root, |_| Ok(()))
        .is_err());
    assert!(coord
        .launch_desktop_app_with_spawner("antigravity", &base.join("unscanned"), |_| Ok(()))
        .is_err());
    let logs_after = coord.audit_store.list().unwrap();
    assert!(logs_after.iter().any(|r| r.action == "launch-app"));

    let _ = fs::remove_dir_all(base);
}

#[test]
fn claude_localization_reports_missing_ion_and_argument_skips_without_structural_false_positives() {
    let pack =
        i18n_pack::builtin_pack(i18n_pack::TargetApp::Claude, i18n_pack::PackLocale::ZhCn).unwrap();
    let key = pack
        .json_catalog
        .iter()
        .find(|(_, text)| !text.contains('{'))
        .unwrap()
        .0;
    for case in ["legacy", "missing", "arguments"] {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let target = build_claude_dual_asar_fixture(&base.join("Claude"));
        if case != "legacy" {
            let mut ion = AsarFixtureBuilder::new();
            ion.add_text("i18n/dynamic/en-US.json", r#"{"abc1234567":"Try again"}"#);
            if case == "arguments" {
                let message = serde_json::json!({ (key): "Open {document}" });
                ion.add_text("i18n/en-US.json", message.to_string());
            }
            let secondary = ion
                .write_to_disk(target.secondary_asar.as_ref().unwrap())
                .unwrap();
            let primary = asar_core::open_header(&target.primary_asar)
                .unwrap()
                .header_sha256();
            fs::write(
                target.exe_path.as_ref().unwrap(),
                build_synthetic_electron_exe(&[
                    ("app.asar", &primary),
                    ("ion-dist.asar", &secondary),
                ]),
            )
            .unwrap();
        }
        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(base.join("state")),
            PathGuard::empty(),
            AuditStore::open(base.join("audit.jsonl")),
            workbench::default_flavor_id(),
        );
        coord
            .path_guard
            .set_detected_installations(vec![target.clone()])
            .unwrap();
        for tx in ["apply", "repeat"] {
            let result = coord
                .execute_guarded_claude_localize(
                    &target,
                    &ClaudeLocalizeOptions::default(),
                    tx,
                    &StaticSig(CodeSignatureStatus::UnsignedOrUnverified),
                    &StaticProbe(Vec::new()),
                )
                .unwrap();
            let projected = serde_json::to_value(&result).unwrap();
            assert!(result.total_stats.skipped_trap_count > 0);
            if case == "missing" {
                assert_eq!(projected["ionCatalogUnavailable"], true, "{tx}");
                assert!(projected.get("skippedMessageCount").is_none());
            } else {
                assert!(projected.get("ionCatalogUnavailable").is_none());
                if case == "arguments" {
                    assert_eq!(projected["skippedMessageCount"], 1, "{tx}");
                } else {
                    assert!(projected.get("skippedMessageCount").is_none());
                }
            }
        }
    }
}

#[test]
fn interrupted_gateway_handoff_rollback_accepts_only_the_locked_receipt_and_its_stage() {
    use tx_engine::{StagedFileWrite, TxRequest};
    for fault in [
        CrashPoint::AfterPreparing,
        CrashPoint::MidCommittingAfter(1),
        CrashPoint::MidCommittingAfter(2),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("app");
        let (target, exe) = build_antigravity_fixture(&root);
        let before = fs::read(&target.primary_asar).unwrap();
        let host = fs::read(&exe).unwrap();
        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(temp.path().join("state")),
            PathGuard::empty(),
            AuditStore::open(temp.path().join("audit.jsonl")),
            "handoff-fixture",
        );
        coord.path_guard.allow_root(&root).unwrap();
        coord
            .path_guard
            .register_writable_installation(target.clone())
            .unwrap();
        let id = "handoff-wal";
        let mut lock = coord
            .shared_state
            .try_acquire_lock(&root, "handoff-fixture", id, "restore")
            .unwrap();
        let marker = lock
            .install_state_dir()
            .join(tx_engine::shared_state::GATEWAY_HANDOFF_FILE);
        assert!(coord.path_guard.validate_allowed(&marker).is_err());
        lock.allow_external_file(&marker).unwrap();
        let writes = [
            StagedFileWrite {
                role: "primary_asar".into(),
                target_path: target.primary_asar.clone(),
                payload: Some(b"after".to_vec().into()),
            },
            StagedFileWrite {
                role: "antigravity_gateway_handoff".into(),
                target_path: marker.clone(),
                payload: Some(b"receipt".to_vec().into()),
            },
        ];
        let crash = tx_engine::fault_injection::with(fault, || {
            TxRequest::new(id, "antigravity", "restore", "handoff-fixture", &writes)
                .execute(&lock, &coord.audit_store)
        })
        .unwrap_err();
        assert!(crash.to_string().contains(&format!("{fault:?}")), "{crash}");
        drop(lock);
        let recovered = coord
            .recover_pending("antigravity", &root, id, &StaticProbe(vec![]))
            .unwrap();
        assert_eq!(recovered.final_state, TxState::RolledBack);
        assert_eq!(fs::read(&target.primary_asar).unwrap(), before);
        assert_eq!(fs::read(&exe).unwrap(), host);
        assert!(!marker.exists());
    }
}
