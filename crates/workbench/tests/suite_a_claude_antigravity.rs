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
        "community",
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
            CrashPoint::None,
        )
        .unwrap_err();
    assert!(err.contains("cowork-svc.exe"), "got: {err}");
    assert_eq!(orig_snap, snapshot_dir_sha256(&app_root, false).unwrap());

    // 2. Crash mid-commit after primary_asar swap, BEFORE secondary_asar & Claude.exe swap!
    let crash = coord
        .execute_guarded_claude_localize(
            &target,
            &ClaudeLocalizeOptions::default(),
            "tx-claude-crash",
            &sig,
            &stopped,
            CrashPoint::MidCommittingAfter(1),
        )
        .unwrap_err();
    assert!(crash.contains("MidCommittingAfter(1)"));

    let pending = coord.discover_pending(&app_root).unwrap();
    assert_eq!(pending.len(), 1);
    let rec = coord
        .recover_pending(
            "claude",
            &app_root,
            "tx-claude-crash",
            &stopped,
            CrashPoint::None,
        )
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
            CrashPoint::None,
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
            CrashPoint::None,
        )
        .unwrap();
    assert_eq!(second.patch.replaced_count, 0);
    assert_eq!(second.total_stats.replaced_count, 0);
    assert_eq!(second.total_stats.already_localized_count, 6);
    assert_eq!(patched_snap, snapshot_dir_sha256(&app_root, false).unwrap());

    // 5. Restore returns BOTH ASARs + Claude.exe + unpacked directory 100% byte-identical to initial snapshot!
    let restored = coord
        .execute_guarded_claude_restore(
            &target,
            "tx-claude-rst-1",
            &sig,
            &stopped,
            CrashPoint::None,
        )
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
        "community",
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
            CrashPoint::None,
        )
        .unwrap_err();
    assert!(proc_err.contains("Antigravity.exe"));
    assert_eq!(orig_snap, snapshot_dir_sha256(&app_root, false).unwrap());

    // 2. Crash mid-commit rolls back cleanly to exact initial bytes (caches untouched on crash!).
    let crash_err = coord
        .execute_guarded_antigravity_localize(
            &target,
            &AntigravityLocalizeOptions {
                cache_data_roots: Some(vec![user_data.clone()]),
                ..AntigravityLocalizeOptions::default()
            },
            "tx-ag-crash",
            &sig,
            &stopped,
            CrashPoint::MidCommittingAfter(1),
        )
        .unwrap_err();
    assert!(crash_err.contains("MidCommittingAfter(1)"));
    let rec = coord
        .recover_pending(
            "antigravity",
            &app_root,
            "tx-ag-crash",
            &stopped,
            CrashPoint::None,
        )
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
            CrashPoint::None,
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
            CrashPoint::None,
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
            CrashPoint::None,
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
            CrashPoint::None,
        )
        .unwrap();
    assert_eq!(rst.journal.app, "antigravity");
    assert_eq!(rst.cleared_cache_dirs.len(), 1);
    assert_eq!(
        orig_snap,
        snapshot_dir_sha256(&app_root, false).unwrap(),
        "Suite A golden roundtrip MUST restore 100% byte-identical Antigravity installation"
    );

    let _ = fs::remove_dir_all(&base);
}
