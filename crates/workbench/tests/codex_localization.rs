//! M2.1 Codex Desktop End-to-End Acceptance Suites:
//! - Suite A: Golden round-trip without external edits (snapshot -> localize -> verify patches,
//!   unpacked, symlinks, EXE length & hash slot, structural trap immunity -> idempotent repeat
//!   localize preserving BackupSet & first-write LocaleFieldPatch -> restore -> 100% byte-exact match)
//! - Suite B: Bidirectional conflict protection & incremental undo (`[ desktop ]`, quoted keys,
//!   user-added models/providers/projects/comments, user manual `"ja-JP"` preserved across repeat
//!   localize & restore, and explicit conflict resolution)
//! - Codex Crash Recovery: Mid-COMMITTING + double-interrupted ROLLING_BACK across all 4 files
//!   (`app.asar`, `Codex.exe`, `config.toml`, `locale-patch.json`) + `enable_i18n` ambiguity refusal
//! - MSIX Portable Clone: Read-only WindowsApps refusal, allowlist & overlap guards, SHA-256 verified
//!   clone under `TargetLock`, and full localize/restore on cloned copy
//!
//! Zero mutation of real user installations; all fixtures run strictly under `std::env::temp_dir()`.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs;
use std::path::{Path, PathBuf};

#[path = "support/locale.rs"]
mod locale;

use adapter_codex::{
    read_current_locale_override, validate_codex_portable_source,
    verify_codex_portable_destination, I18nGateStatus, LocaleFieldPatch,
};
use asar_core::fixture::{build_synthetic_electron_exe, snapshot_dir_sha256, AsarFixtureBuilder};
use asar_core::{parse_asar_file, read_embedded_asar_hash_bytes};
use electron_state::{
    load_active_backup, CodeSignatureStatus, ConservativeDefaultSignatureVerifier, CrashPoint,
    InstallTargetFiles, SharedStateRoot, SignatureVerifier, TxState,
};
use workbench::audit_store::AuditStore;
use workbench::coordinator::{
    CodexLocaleRevertStatus, CodexLocaleUpdateStatus, CodexLocalizeOptions, OperationCoordinator,
    PortableCopyFault,
};
use workbench::path_guard::{DetectedRoot, PathGuard};
use workbench::process_guard::ProcessProbe;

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

const CODEX_SYNTHETIC_MAIN_JS: &str = r#"
// New Thread comment must stay intact
/* Quit Codex block comment */
import modA from "New Thread";
const modB = require("Quit Codex");
const rx = /"New Thread"/g;
const statsig = { get: (key, fallback) => fallback }, flags = statsig;
const i18nEnabled = statsig.get("enable_i18n", false);
const i18nAlt = flags?.get('enable_i18n', !1);
if (item.role === "Quit Codex" || label !== "New Thread") {
  console.log("logic guard");
}
const menuTemplate = [
  { role: "Quit Codex", icon: "New Thread", label: "New Thread" },
  { type: "Quit Codex", label: "Open Folder..." },
  { "New Thread": "Settings", title: "Quit Codex", label: cond ? "Reload Window" : "Quit Codex" },
];
"#;

fn build_synthetic_codex_install(root: &Path, version: &str, main_js: &str) -> InstallTargetFiles {
    let asar_path = root.join("resources").join("app.asar");
    let exe_path = root.join("Codex.exe");
    let mut builder = AsarFixtureBuilder::new();
    builder
        .with_package_version("codex-desktop", version)
        .add_text("dist/main.js", main_js)
        .add_text(
            "dist/renderer.js",
            r#"export const heading = "Approval Policy";"#,
        )
        .add_unpacked_file("native/addon.node", vec![0xDE, 0xAD, 0xBE, 0xEF])
        .add_symlink("bin/codex-cli", "../dist/main.js");
    let header_sha = builder.write_to_disk(&asar_path).unwrap();
    fs::write(
        &exe_path,
        build_synthetic_electron_exe(&[("app.asar", &header_sha)]),
    )
    .unwrap();

    InstallTargetFiles {
        app: "codex".into(),
        install_root: root.to_path_buf(),
        primary_asar: asar_path,
        secondary_asar: None,
        exe_path: Some(exe_path),
        explicit_app_version: None,
    }
}

fn new_test_base(name: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("cca_m21_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    base
}

fn make_codex_coordinator(
    base: &Path,
    target: &InstallTargetFiles,
    codex_home: &Path,
    flavor_id: &str,
) -> OperationCoordinator {
    let guard = PathGuard::empty();
    guard.allow_root(codex_home).unwrap();
    guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();
    OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_state")),
        guard,
        AuditStore::open(base.join("audit").join("audit.jsonl")),
        flavor_id,
    )
    .with_codex_config_path(codex_home.join("config.toml"))
}

#[test]
fn post_install_codex_localization_waits_for_library_refresh_but_never_bypasses_it() {
    let base = new_test_base("post_install_refresh");
    let home = base.join("codex_home");
    fs::create_dir_all(&home).unwrap();
    let root = base.join("CodexPortable");
    let target = build_synthetic_codex_install(&root, "1.2.0", CODEX_SYNTHETIC_MAIN_JS);
    let coord = make_codex_coordinator(&base, &target, &home, "fixture");
    let shared = SharedStateRoot::with_base_dir(base.join("shared_state"));
    let refresh = shared
        .try_acquire_lock(&home, "fixture", "refresh", "connection-library")
        .unwrap();
    let localize = |tx: &str| {
        coord.execute_guarded_codex_localize(
            &target,
            &CodexLocalizeOptions::default(),
            tx,
            &StaticSig(CodeSignatureStatus::UnsignedOrUnverified),
            &StaticProbe(vec![]),
        )
    };
    let before = snapshot_dir_sha256(&root, false).unwrap();
    assert!(localize("blocked")
        .unwrap_err()
        .message
        .contains("connection-library"));
    assert_eq!(before, snapshot_dir_sha256(&root, false).unwrap());
    assert!(!home.join("config.toml").exists());
    let (started, ready) = std::sync::mpsc::sync_channel(0);
    let release = std::thread::spawn(move || {
        started.send(()).unwrap();
        // A slow read must not make a post-install language change fail.
        std::thread::sleep(std::time::Duration::from_millis(550));
        drop(refresh);
    });
    ready.recv().unwrap();
    let result = localize("after-refresh").unwrap();
    release.join().unwrap();
    assert_eq!(result.locale_status, CodexLocaleUpdateStatus::Applied);
    assert!(home.join("config.toml").exists());
}

/// Suite A — Golden round-trip WITHOUT external edits (both when config.toml did not exist
/// initially AND when config.toml already existed before localization).
#[test]
fn suite_a_codex_golden_roundtrip_idempotent_patch_and_byte_exact_restore() {
    let base = new_test_base("suite_a");
    let stopped = StaticProbe(vec![]);
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);

    for (case_name, initial_config) in [
        ("no_initial_config", None),
        (
            "existing_config",
            Some("# Existing Codex configuration\nmodel = \"gpt-5\"\n"),
        ),
    ] {
        let case_dir = base.join(case_name);
        let install_root = case_dir.join("CodexPortable");
        let codex_home = case_dir.join("codex_home");
        fs::create_dir_all(&codex_home).unwrap();
        let config_path = codex_home.join("config.toml");
        if let Some(cfg) = initial_config {
            fs::write(&config_path, cfg).unwrap();
        }

        let target = build_synthetic_codex_install(&install_root, "1.2.0", CODEX_SYNTHETIC_MAIN_JS);
        let orig_exe_len = fs::metadata(target.exe_path.as_ref().unwrap())
            .unwrap()
            .len();
        let orig_install_snap = snapshot_dir_sha256(&install_root, false).unwrap();
        let orig_home_snap = snapshot_dir_sha256(&codex_home, false).unwrap();

        let coord = make_codex_coordinator(
            &case_dir,
            &target,
            &codex_home,
            workbench::default_flavor_id(),
        );
        let opts = CodexLocalizeOptions::default();

        // 1. First localization
        let res1 = coord
            .execute_guarded_codex_localize(&target, &opts, "tx-a-loc-1", &sig, &stopped)
            .unwrap();
        assert_eq!(res1.i18n_gate.status, I18nGateStatus::Patched);
        assert_eq!(res1.i18n_gate.changed_count, 2);
        assert!(res1.menu_stats.replaced_count >= 5);
        assert!(res1.menu_stats.skipped_trap_count >= 7);
        assert_eq!(res1.locale_status, CodexLocaleUpdateStatus::Applied);

        // Verify ASAR contents, unpacked, symlink, and structural trap immunity
        let parsed = parse_asar_file(&target.primary_asar).unwrap();
        parsed
            .verify_unpacked_sidecar(&target.primary_asar)
            .unwrap();
        let entries = parsed.list_entries().unwrap();
        assert!(entries
            .iter()
            .any(|e| e.relative_path == "native/addon.node" && e.unpacked));
        assert!(entries
            .iter()
            .any(|e| e.relative_path == "bin/codex-cli" && e.is_symlink));

        let patched_main = parsed.read_entry_utf8("dist/main.js").unwrap();
        assert!(patched_main.contains(r#"statsig.get("enable_i18n", true)"#));
        assert!(patched_main.contains(r#"flags?.get('enable_i18n', !0)"#));
        assert!(patched_main.contains(r#"label: "新建对话""#));
        assert!(patched_main.contains(r#"label: "打开文件夹...""#));
        assert!(patched_main.contains(r#"label: cond ? "重新加载窗口" : "退出 Codex""#));
        // Structural traps MUST remain 100% untouched!
        assert!(patched_main.contains("// New Thread comment must stay intact"));
        assert!(patched_main.contains("/* Quit Codex block comment */"));
        assert!(patched_main.contains(r#"import modA from "New Thread";"#));
        assert!(patched_main.contains(r#"require("Quit Codex")"#));
        assert!(patched_main.contains(r#"const rx = /"New Thread"/g;"#));
        assert!(
            patched_main.contains(r#"if (item.role === "Quit Codex" || label !== "New Thread")"#)
        );
        assert!(patched_main.contains(r#"role: "Quit Codex", icon: "New Thread""#));
        assert!(patched_main.contains(r#"{ "New Thread": "Settings", title: "退出 Codex""#));

        // Verify Codex.exe exact byte length unchanged & 64B hash slot matches new ASAR header!
        let exe_bytes = fs::read(target.exe_path.as_ref().unwrap()).unwrap();
        assert_eq!(exe_bytes.len() as u64, orig_exe_len);
        assert_eq!(
            read_embedded_asar_hash_bytes(&exe_bytes, "app.asar").unwrap(),
            parsed.header_sha256()
        );

        // Verify config.toml has localeOverride = "zh-CN" and LocaleFieldPatch persisted!
        let cfg_after_1 = fs::read_to_string(&config_path).unwrap();
        assert_eq!(
            read_current_locale_override(&cfg_after_1)
                .unwrap()
                .as_deref(),
            Some("zh-CN")
        );
        let patch_state_path = coord.codex_locale_patch_path(&config_path).unwrap();
        let patch_bytes_1 = fs::read(&patch_state_path).unwrap();
        let (_, state_dir) = coord.shared_state.install_dir_for(&install_root).unwrap();
        let backup_1 = load_active_backup(&coord.shared_state.backups_dir_for(&state_dir))
            .unwrap()
            .unwrap();

        // 2. Repeat localization (idempotency check): BackupSet & first-write LocaleFieldPatch MUST NOT change!
        let res2 = coord
            .execute_guarded_codex_localize(&target, &opts, "tx-a-loc-2", &sig, &stopped)
            .unwrap();
        assert_eq!(res2.i18n_gate.status, I18nGateStatus::AlreadyEnabled);
        assert_eq!(res2.locale_status, CodexLocaleUpdateStatus::AlreadyApplied);
        assert_eq!(res2.patch.backup_id, backup_1.backup_id);
        assert_eq!(fs::read(&patch_state_path).unwrap(), patch_bytes_1);

        // 3. One-click restore -> BOTH install_root AND codex_home MUST match initial snapshots 100% byte-for-byte!
        let rst = coord
            .execute_guarded_codex_restore(&target, "tx-a-rst-1", &sig, &stopped)
            .unwrap();
        assert_eq!(rst.locale_status, CodexLocaleRevertStatus::Reverted);
        assert!(!patch_state_path.exists());
        assert_eq!(
            orig_install_snap,
            snapshot_dir_sha256(&install_root, false).unwrap(),
            "Suite A ({case_name}): install_root must match initial snapshot 100% byte-for-byte"
        );
        assert_eq!(
            orig_home_snap,
            snapshot_dir_sha256(&codex_home, false).unwrap(),
            "Suite A ({case_name}): codex_home must match initial snapshot 100% byte-for-byte"
        );
    }

    let _ = fs::remove_dir_all(&base);
}

/// Suite B — Bidirectional conflict protection & incremental undo covering:
/// - `[ desktop ]` spaced table header + quoted `"localeOverride"` key + inline comments
/// - User-added models, providers, project settings, and comments after localization
/// - Subcase 1: Clean incremental undo preserves 100% of user additions
/// - Subcase 2: User manually changes `localeOverride = "ja-JP"` -> repeat localization skips
///   without overwriting back to `"zh-CN"` AND keeps immutable first-write baseline; restore
///   restores ASAR+EXE 100% byte-exact while preserving `"ja-JP"` and all added config; explicit
///   conflict resolution clears retained `LocaleFieldPatch`.
#[test]
fn suite_b_codex_bidirectional_conflict_protection_and_incremental_undo() {
    let base = new_test_base("suite_b");
    let stopped = StaticProbe(vec![]);
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);

    let initial_toml = concat!(
        "# User Codex root comment\n",
        "model = \"gpt-5\"\n",
        "\n",
        "[ desktop ]\n",
        "\"localeOverride\" = \"en-US\" # keep inline comment\n",
        "theme = \"dark\"\n",
    );

    // --- Subcase B1: User adds models/providers/projects/comments (keeping localeOverride = "zh-CN") ---
    {
        let case_dir = base.join("b1_user_additions");
        let install_root = case_dir.join("CodexPortable");
        let codex_home = case_dir.join("codex_home");
        fs::create_dir_all(&codex_home).unwrap();
        let config_path = codex_home.join("config.toml");
        fs::write(&config_path, initial_toml).unwrap();

        let target = build_synthetic_codex_install(&install_root, "1.2.0", CODEX_SYNTHETIC_MAIN_JS);
        let orig_install_snap = snapshot_dir_sha256(&install_root, false).unwrap();
        let coord = make_codex_coordinator(
            &case_dir,
            &target,
            &codex_home,
            workbench::default_flavor_id(),
        );

        coord
            .execute_guarded_codex_localize(
                &target,
                &CodexLocalizeOptions::default(),
                "tx-b1-loc-1",
                &sig,
                &stopped,
            )
            .unwrap();

        let after_loc = fs::read_to_string(&config_path).unwrap();
        assert_eq!(after_loc.matches("desktop").count(), 1);
        assert_eq!(after_loc.matches("localeOverride").count(), 1);
        assert!(after_loc.contains("[ desktop ]"));
        assert!(after_loc.contains("\"localeOverride\" = \"zh-CN\" # keep inline comment"));

        // Simulate user adding model providers, projects, and comments AFTER localization!
        let user_augmented = format!(
            "{after_loc}\n# Added by user after localization\n[model_providers.my_gateway]\nbase_url = \"https://api.example.com/v1\"\nwire_api = \"responses\"\n\n[projects.\"/workspace/app\"]\ntrust_level = \"trusted\"\n"
        );
        fs::write(&config_path, &user_augmented).unwrap();

        // Repeat localize preserves all user additions & first-write baseline.
        let repeat = coord
            .execute_guarded_codex_localize(
                &target,
                &CodexLocalizeOptions::default(),
                "tx-b1-loc-2",
                &sig,
                &stopped,
            )
            .unwrap();
        assert_eq!(
            repeat.locale_status,
            CodexLocaleUpdateStatus::AlreadyApplied
        );

        // Restore reverts ASAR+EXE byte-exact and reverts ONLY localeOverride -> "en-US"!
        let rst = coord
            .execute_guarded_codex_restore(&target, "tx-b1-rst", &sig, &stopped)
            .unwrap();
        assert_eq!(rst.locale_status, CodexLocaleRevertStatus::Reverted);
        assert_eq!(
            orig_install_snap,
            snapshot_dir_sha256(&install_root, false).unwrap()
        );

        let after_rst = fs::read_to_string(&config_path).unwrap();
        assert!(after_rst.contains("[ desktop ]"));
        assert!(after_rst.contains("\"localeOverride\" = \"en-US\" # keep inline comment"));
        assert!(after_rst.contains("theme = \"dark\""));
        assert!(after_rst.contains("# Added by user after localization"));
        assert!(after_rst.contains("base_url = \"https://api.example.com/v1\""));
        assert!(after_rst.contains("trust_level = \"trusted\""));
        assert!(!coord
            .codex_locale_patch_path(&config_path)
            .unwrap()
            .exists());
    }

    // --- Subcase B2: User manually changes localeOverride to "ja-JP" + adds providers/comments ---
    {
        let case_dir = base.join("b2_user_ja_jp");
        let install_root = case_dir.join("CodexPortable");
        let codex_home = case_dir.join("codex_home");
        fs::create_dir_all(&codex_home).unwrap();
        let config_path = codex_home.join("config.toml");
        fs::write(&config_path, initial_toml).unwrap();

        let target = build_synthetic_codex_install(&install_root, "1.2.0", CODEX_SYNTHETIC_MAIN_JS);
        let orig_install_snap = snapshot_dir_sha256(&install_root, false).unwrap();
        let coord = make_codex_coordinator(
            &case_dir,
            &target,
            &codex_home,
            workbench::default_flavor_id(),
        );

        coord
            .execute_guarded_codex_localize(
                &target,
                &CodexLocalizeOptions::default(),
                "tx-b2-loc-1",
                &sig,
                &stopped,
            )
            .unwrap();

        let patch_state_path = coord.codex_locale_patch_path(&config_path).unwrap();
        let first_patch: LocaleFieldPatch =
            serde_json::from_slice(&fs::read(&patch_state_path).unwrap()).unwrap();
        assert_eq!(first_patch.previous_value.as_deref(), Some("en-US"));
        let first_patch_bytes = fs::read(&patch_state_path).unwrap();

        // User edits localeOverride -> "ja-JP" and appends new provider/project/comments.
        let edited_by_user = fs::read_to_string(&config_path)
            .unwrap()
            .replace("\"zh-CN\"", "\"ja-JP\"")
            + "\n# User prefers Japanese\n[model_providers.custom]\nbase_url = \"https://custom.example.org/v1\"\n";
        fs::write(&config_path, &edited_by_user).unwrap();

        // Repeat localization MUST detect user's "ja-JP", skip overwriting it, keep first-write baseline,
        // and write an audit note documenting the skip!
        let repeat = coord
            .execute_guarded_codex_localize(
                &target,
                &CodexLocalizeOptions::default(),
                "tx-b2-loc-2",
                &sig,
                &stopped,
            )
            .unwrap();
        assert_eq!(
            repeat.locale_status,
            CodexLocaleUpdateStatus::SkippedUserModified
        );
        assert_eq!(fs::read_to_string(&config_path).unwrap(), edited_by_user);
        assert_eq!(fs::read(&patch_state_path).unwrap(), first_patch_bytes);
        assert!(coord
            .audit_store
            .list()
            .unwrap()
            .iter()
            .any(|r| r.tx_id.as_deref() == Some("tx-b2-loc-2") && r.note.contains("ja-JP")));

        // Restore MUST restore ASAR + EXE 100% byte-exact, preserve "ja-JP" & all user additions,
        // retain LocaleFieldPatch, and audit the conflict!
        let rst = coord
            .execute_guarded_codex_restore(&target, "tx-b2-rst", &sig, &stopped)
            .unwrap();
        assert_eq!(
            rst.locale_status,
            CodexLocaleRevertStatus::ConflictPreserved
        );
        assert_eq!(
            orig_install_snap,
            snapshot_dir_sha256(&install_root, false).unwrap()
        );
        assert_eq!(fs::read_to_string(&config_path).unwrap(), edited_by_user);
        assert!(patch_state_path.is_file());
        assert!(coord
            .audit_store
            .list()
            .unwrap()
            .iter()
            .any(|r| r.action == "codex-locale-conflict-preserved"));

        // Explicit conflict resolution clears retained LocaleFieldPatch and audits resolution!
        let resolved = coord
            .resolve_codex_locale_conflict(&install_root, "user confirmed keeping ja-JP")
            .unwrap();
        assert_eq!(resolved.action, "codex-locale-conflict-resolved");
        assert!(!patch_state_path.exists());
        assert_eq!(fs::read_to_string(&config_path).unwrap(), edited_by_user);
    }

    let _ = fs::remove_dir_all(&base);
}

/// Codex Crash Recovery Regression across all 4 transaction files
/// (`app.asar` + `Codex.exe` + `config.toml` + `locale-patch.json`) + `enable_i18n` ambiguity refusal.
#[test]
fn codex_crash_recovery_rolls_back_asar_exe_config_and_locale_patch_atomically() {
    let base = new_test_base("crash_recovery");
    let stopped = StaticProbe(vec![]);
    let running = StaticProbe(vec!["Codex.exe".into()]);
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);

    // --- Part 1: Crash mid-COMMITTING on first localize + double-interrupted ROLLING_BACK ---
    let install_root = base.join("CodexPortable");
    let codex_home = base.join("codex_home");
    fs::create_dir_all(&codex_home).unwrap();
    let config_path = codex_home.join("config.toml");

    let target = build_synthetic_codex_install(&install_root, "1.2.0", CODEX_SYNTHETIC_MAIN_JS);
    let orig_install_snap = snapshot_dir_sha256(&install_root, false).unwrap();
    let orig_home_snap = snapshot_dir_sha256(&codex_home, false).unwrap();

    let coord1 =
        make_codex_coordinator(&base, &target, &codex_home, workbench::default_flavor_id());
    let crash_err = tx_engine::fault_injection::with(CrashPoint::MidCommittingAfter(3), || {
        coord1.execute_guarded_codex_localize(
            &target,
            &CodexLocalizeOptions::default(),
            "tx-codex-crash-1",
            &sig,
            &stopped, // app.asar + Codex.exe + config.toml swapped; locale-patch not yet!
        )
    })
    .unwrap_err();
    assert!(crash_err.message.contains("MidCommittingAfter(3)"));
    assert!(
        config_path.is_file(),
        "config.toml was swapped before crash"
    );

    // Simulate restart into a FRESH coordinator (different flavor!)
    let coord2 = make_codex_coordinator(&base, &target, &codex_home, "custom-edition");
    let pending = coord2.discover_pending(&install_root).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].state, TxState::Committing);

    // Must refuse recovery while Codex.exe is running!
    assert!(coord2
        .recover_pending("codex", &install_root, "tx-codex-crash-1", &running)
        .unwrap_err()
        .message
        .contains("Codex.exe"));

    // Recovery #1 crashes mid-ROLLING_BACK!
    let rb_crash = tx_engine::fault_injection::with(CrashPoint::MidRollingBackAfter(2), || {
        coord2.recover_pending("codex", &install_root, "tx-codex-crash-1", &stopped)
    })
    .unwrap_err();
    assert!(rb_crash.message.contains("MidRollingBackAfter(2)"));

    // Recovery #2 resumes re-entrantly and restores all 4 targets cleanly (deleting newly created config.toml)!
    let rb_done = coord2
        .recover_pending("codex", &install_root, "tx-codex-crash-1", &stopped)
        .unwrap();
    assert_eq!(rb_done.final_state, TxState::RolledBack);
    assert!(coord2.discover_pending(&install_root).unwrap().is_empty());
    assert!(!config_path.exists());
    assert!(!coord2
        .codex_locale_patch_path(&config_path)
        .unwrap()
        .exists());
    assert_eq!(
        orig_install_snap,
        snapshot_dir_sha256(&install_root, false).unwrap()
    );
    assert_eq!(
        orig_home_snap,
        snapshot_dir_sha256(&codex_home, false).unwrap()
    );

    // --- Part 2: Complete localize cleanly, then crash mid-COMMITTING during RESTORE -> rollback back to localized ---
    coord2
        .execute_guarded_codex_localize(
            &target,
            &CodexLocalizeOptions::default(),
            "tx-codex-loc-ok",
            &sig,
            &stopped,
        )
        .unwrap();
    let localized_install_snap = snapshot_dir_sha256(&install_root, false).unwrap();
    let localized_home_snap = snapshot_dir_sha256(&codex_home, false).unwrap();
    let patch_state_path = coord2.codex_locale_patch_path(&config_path).unwrap();
    let localized_patch_bytes = fs::read(&patch_state_path).unwrap();

    let rst_crash = tx_engine::fault_injection::with(CrashPoint::MidCommittingAfter(3), || {
        coord2.execute_guarded_codex_restore(&target, "tx-codex-rst-crash", &sig, &stopped)
    })
    .unwrap_err();
    assert!(rst_crash.message.contains("MidCommittingAfter(3)"));

    // Recover interrupted restore -> returns cleanly to localized state (including config.toml + locale-patch.json)!
    let coord3 =
        make_codex_coordinator(&base, &target, &codex_home, workbench::default_flavor_id());
    let rec_rst = coord3
        .recover_pending("codex", &install_root, "tx-codex-rst-crash", &stopped)
        .unwrap();
    assert_eq!(rec_rst.final_state, TxState::RolledBack);
    assert_eq!(
        localized_install_snap,
        snapshot_dir_sha256(&install_root, false).unwrap()
    );
    assert_eq!(
        localized_home_snap,
        snapshot_dir_sha256(&codex_home, false).unwrap()
    );
    assert_eq!(fs::read(&patch_state_path).unwrap(), localized_patch_bytes);

    // Clean restore afterwards succeeds and matches factory original 100%!
    coord3
        .execute_guarded_codex_restore(&target, "tx-codex-rst-final", &sig, &stopped)
        .unwrap();
    assert_eq!(
        orig_install_snap,
        snapshot_dir_sha256(&install_root, false).unwrap()
    );
    assert_eq!(
        orig_home_snap,
        snapshot_dir_sha256(&codex_home, false).unwrap()
    );

    // --- Part 3: Ambiguous `enable_i18n` MUST refuse BEFORE creating BackupSet or touching disk ---
    let ambig_dir = base.join("ambig");
    let ambig_root = ambig_dir.join("CodexAmbig");
    let ambig_home = ambig_dir.join("codex_home");
    fs::create_dir_all(&ambig_home).unwrap();
    let ambig_js = r#"const statsig={get:(key,fallback)=>fallback};const k = "enable_i18n"; statsig.get("enable_i18n", false);"#;
    let ambig_target = build_synthetic_codex_install(&ambig_root, "1.2.0", ambig_js);
    let ambig_snap = snapshot_dir_sha256(&ambig_root, false).unwrap();
    let coord_ambig = make_codex_coordinator(
        &ambig_dir,
        &ambig_target,
        &ambig_home,
        workbench::default_flavor_id(),
    );

    let err = coord_ambig
        .execute_guarded_codex_localize(
            &ambig_target,
            &CodexLocalizeOptions::default(),
            "tx-ambig",
            &sig,
            &stopped,
        )
        .unwrap_err();
    assert!(err.to_string().contains("ambiguous enable_i18n"));
    assert_eq!(ambig_snap, snapshot_dir_sha256(&ambig_root, false).unwrap());
    assert!(!ambig_home.join("config.toml").exists());
    assert!(!coord_ambig
        .has_compatible_backup(&ambig_target, &sig)
        .unwrap());

    let _ = fs::remove_dir_all(&base);
}

/// MSIX Store read-only protection + portable clone + full localize/restore on cloned copy.
#[test]
fn codex_msix_portable_clone_and_read_only_store_protection() {
    let base = new_test_base("msix_portable");
    let msix_root = base.join("WindowsApps").join("OpenAI.Codex_1.2.0_x64");
    let msix_app_dir = msix_root.join("app");
    let mut msix_target =
        build_synthetic_codex_install(&msix_app_dir, "1.2.0", CODEX_SYNTHETIC_MAIN_JS);
    msix_target.install_root = msix_root.clone();
    let msix_orig_snap = snapshot_dir_sha256(&msix_root, false).unwrap();

    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&codex_home).unwrap();
    let portable_dest = codex_home.join("zh-cn-patched");
    let outside_dest = base.join("unauthorized_dir").join("CodexOut");

    let guard = PathGuard::empty();
    guard.allow_root(&codex_home).unwrap();
    guard
        .set_scan(
            vec![DetectedRoot {
                app: "codex".into(),
                path: msix_root.clone(),
                read_only: true,
            }],
            vec![msix_target.clone()],
        )
        .unwrap();

    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_state")),
        guard,
        AuditStore::open(base.join("audit").join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(codex_home.join("config.toml"));

    let stopped = StaticProbe(vec![]);
    let running = StaticProbe(vec!["Codex.exe".into()]);
    let sig = ConservativeDefaultSignatureVerifier;

    // 1. Direct localization on read-only MSIX Store root MUST be refused!
    let ro_err = coord
        .execute_guarded_codex_localize(
            &msix_target,
            &CodexLocalizeOptions::default(),
            "tx-msix-ro",
            &sig,
            &stopped,
        )
        .unwrap_err();
    assert!(ro_err.message.contains("仅供读取"));

    // 2. Cloning into unauthorized path OR inside read-only MSIX root OR while Codex runs MUST fail!
    assert!(coord
        .prepare_codex_portable_copy(&msix_root, &outside_dest, &stopped)
        .is_err());
    assert!(coord
        .prepare_codex_portable_copy(&msix_root, &msix_root.join("sub_clone"), &stopped)
        .is_err());
    assert!(coord
        .prepare_codex_portable_copy(&msix_root, &portable_dest, &running)
        .unwrap_err()
        .message
        .contains("Codex.exe"));

    // 3. Cloning into authorized writable portable directory succeeds under TargetLock!
    let report = coord
        .prepare_codex_portable_copy(&msix_root, &portable_dest, &stopped)
        .unwrap();
    assert_eq!(report.app_version, "1.2.0");
    assert!(report.copied_file_count >= 3);
    assert!(Path::new(&report.asar_path).is_file());
    assert!(Path::new(report.exe_path.as_deref().unwrap()).is_file());
    assert!(coord
        .audit_store
        .list()
        .unwrap()
        .iter()
        .any(|r| r.action == "codex-portable-clone"));

    // 4. Attempting to overwrite non-empty portable directory MUST be refused!
    assert!(coord
        .prepare_codex_portable_copy(&msix_root, &portable_dest, &stopped)
        .unwrap_err()
        .message
        .contains("非空"));

    // 5. Cloned portable copy is immediately registered writable -> full localize & restore succeeds!
    let portable_target = coord
        .resolve_install_target_from_asar("codex", Path::new(&report.asar_path))
        .unwrap();
    let portable_orig_snap = snapshot_dir_sha256(&portable_dest, false).unwrap();

    coord
        .execute_guarded_codex_localize(
            &portable_target,
            &CodexLocalizeOptions::default(),
            "tx-port-loc",
            &sig,
            &stopped,
        )
        .unwrap();
    assert_ne!(
        portable_orig_snap,
        snapshot_dir_sha256(&portable_dest, false).unwrap()
    );

    coord
        .execute_guarded_codex_restore(&portable_target, "tx-port-rst", &sig, &stopped)
        .unwrap();
    assert_eq!(
        portable_orig_snap,
        snapshot_dir_sha256(&portable_dest, false).unwrap()
    );

    // MSIX Store source MUST remain 100% untouched throughout!
    assert_eq!(
        msix_orig_snap,
        snapshot_dir_sha256(&msix_root, false).unwrap()
    );

    let _ = fs::remove_dir_all(&base);
}

/// Hardening regressions:
/// 1. Shared `config.toml` lock contention prevents two Codex installs from racing on `config.toml`.
/// 2. External modification to `config.toml` during `PREPARING` preserves user edit and blocks recovery.
/// 3. Corrupt `Codex.exe` hash in MSIX source aborts portable clone and cleans up empty destination.
#[test]
fn codex_hardening_shared_config_lock_preparing_tamper_and_corrupt_msix_source() {
    let base = new_test_base("hardening");
    let stopped = StaticProbe(vec![]);
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);

    // 1. Shared config.toml lock contention across two installs
    let install_root = base.join("CodexA");
    let codex_home = base.join("shared_codex_home");
    fs::create_dir_all(&codex_home).unwrap();
    let config_path = codex_home.join("config.toml");
    fs::write(&config_path, "model = \"gpt-5\"\n").unwrap();

    let target = build_synthetic_codex_install(&install_root, "1.2.0", CODEX_SYNTHETIC_MAIN_JS);
    let coord = make_codex_coordinator(&base, &target, &codex_home, workbench::default_flavor_id());

    let cfg_lock = coord
        .shared_state
        .try_acquire_lock(&codex_home, "other-flavor", "tx-other", "localize")
        .unwrap();
    let lock_err = coord
        .execute_guarded_codex_localize(
            &target,
            &CodexLocalizeOptions::default(),
            "tx-blocked-by-cfg-lock",
            &sig,
            &stopped,
        )
        .unwrap_err();
    assert!(lock_err.message.contains("other-flavor") || lock_err.message.contains("locked"));
    drop(cfg_lock);

    // 2. External modification to config.toml during PREPARING -> preserve user edit & block!
    let prep_err = tx_engine::fault_injection::with(CrashPoint::AfterPreparing, || {
        coord.execute_guarded_codex_localize(
            &target,
            &CodexLocalizeOptions::default(),
            "tx-prep-cfg-tamper",
            &sig,
            &stopped,
        )
    })
    .unwrap_err();
    assert!(prep_err.message.contains("AfterPreparing"));
    let user_concurrent_save = "model = \"saved-concurrently\"\n";
    fs::write(&config_path, user_concurrent_save).unwrap();

    let rec_err = coord
        .recover_pending("codex", &install_root, "tx-prep-cfg-tamper", &stopped)
        .unwrap_err();
    assert!(rec_err.message.contains("受阻态"));
    assert_eq!(
        fs::read_to_string(&config_path).unwrap(),
        user_concurrent_save
    );

    // 3. Corrupt Codex.exe hash in MSIX source -> clone rejected & dest dir cleaned up!
    let msix_root = base.join("WindowsApps").join("OpenAI.Codex_Corrupt");
    let msix_app = msix_root.join("app");
    let mut bad_msix = build_synthetic_codex_install(&msix_app, "1.2.0", CODEX_SYNTHETIC_MAIN_JS);
    bad_msix.install_root = msix_root.clone();
    // Corrupt Codex.exe embedded ASAR hash!
    fs::write(
        bad_msix.exe_path.as_ref().unwrap(),
        build_synthetic_electron_exe(&[("app.asar", &"f".repeat(64))]),
    )
    .unwrap();

    let clone_dest = codex_home.join("should-not-remain");
    let guard = PathGuard::empty();
    guard.allow_root(&codex_home).unwrap();
    guard
        .set_scan(
            vec![DetectedRoot {
                app: "codex".into(),
                path: msix_root.clone(),
                read_only: true,
            }],
            vec![bad_msix],
        )
        .unwrap();
    let coord_msix = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_msix")),
        guard,
        AuditStore::open(base.join("audit_msix.jsonl")),
        workbench::default_flavor_id(),
    );
    let clone_err = coord_msix
        .prepare_codex_portable_copy(&msix_root, &clone_dest, &stopped)
        .unwrap_err();
    assert!(clone_err.message.contains("不一致"));
    assert!(
        !clone_dest.exists(),
        "failed clone must not leave empty destination directory"
    );

    let _ = fs::remove_dir_all(&base);
}

/// Supplemental M2.1 Gate 1:
/// 1. Two instances racing to create the same non-existent portable directory: the loser MUST fail
///    with TargetLocked without creating or deleting ANY file/directory of the lock holder.
/// 2. An interrupted staging copy leaves `dest_root` completely untouched, and a retry cleans ONLY
///    our own stale `.stage` sibling (preserving unrelated sibling files) and succeeds cleanly.
#[test]
fn portable_clone_concurrent_first_creation_and_interrupted_staging_recovery() {
    let base = new_test_base("portable_race_and_stage");
    let msix_root = base.join("WindowsApps").join("OpenAI.Codex_1.5.0_x64");
    let msix_app = msix_root.join("app");
    let mut msix_target =
        build_synthetic_codex_install(&msix_app, "1.5.0", CODEX_SYNTHETIC_MAIN_JS);
    msix_target.install_root = msix_root.clone();

    let portable_parent = base.join("portable_home");
    fs::create_dir_all(&portable_parent).unwrap();
    let keep_sibling = portable_parent.join("keep_unrelated_user_file.txt");
    fs::write(&keep_sibling, "must never be deleted").unwrap();

    let shared_dir = base.join("shared_state");
    let shared = SharedStateRoot::with_base_dir(shared_dir.clone());
    let guard = PathGuard::empty();
    guard.allow_root(&portable_parent).unwrap();
    guard
        .set_scan(
            vec![DetectedRoot {
                app: "codex".into(),
                path: msix_root.clone(),
                read_only: true,
            }],
            vec![msix_target],
        )
        .unwrap();

    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(shared_dir),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    );
    let stopped = StaticProbe(vec![]);

    // A. Pre-creation lock contention MUST NOT create or delete dest_root.
    let dest_contended = portable_parent.join("codex-contended");
    assert!(!dest_contended.exists());
    let holder_lock = shared
        .try_acquire_lock(
            &dest_contended,
            "other-instance",
            "tx-holder",
            "codex-portable-clone",
        )
        .unwrap();

    let err_before_create = coordinator
        .prepare_codex_portable_copy(&msix_root, &dest_contended, &stopped)
        .unwrap_err();
    assert!(
        err_before_create.message.contains("locked")
            || err_before_create.message.contains("other-instance"),
        "unexpected error: {err_before_create}"
    );
    assert!(
        !dest_contended.exists(),
        "contended caller must not create destination directory"
    );

    // Even if the lock holder creates dest_root and writes files inside it while holding the lock,
    // a contended caller MUST NEVER remove the holder's directory!
    fs::create_dir_all(&dest_contended).unwrap();
    let holder_sentinel = dest_contended.join("holder_file.txt");
    fs::write(&holder_sentinel, "owned by lock holder").unwrap();
    let err_during_copy = coordinator
        .prepare_codex_portable_copy(&msix_root, &dest_contended, &stopped)
        .unwrap_err();
    assert!(
        err_during_copy.message.contains("locked")
            || err_during_copy.message.contains("other-instance"),
        "unexpected error: {err_during_copy}"
    );
    assert_eq!(
        fs::read_to_string(&holder_sentinel).unwrap(),
        "owned by lock holder",
        "contended caller must never delete lock holder's directory or files!"
    );
    drop(holder_lock);

    // B. Interrupted staging copy leaves dest_root untouched and retry cleans ONLY our stale staging dir.
    let dest_retry = portable_parent.join("codex-retry");
    let fault_err = coordinator
        .prepare_codex_portable_copy_with_fault(
            &msix_root,
            &dest_retry,
            &stopped,
            PortableCopyFault::AfterStagingBeforePublish,
        )
        .unwrap_err();
    assert!(fault_err.message.contains("AfterStagingBeforeSwap"));
    assert!(
        !dest_retry.exists(),
        "interrupted staging copy must not leave half-filled dest_root"
    );
    let stale_stage_dirs: Vec<PathBuf> = fs::read_dir(&portable_parent)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("codex-retry.cca.") && n.ends_with(".new"))
        })
        .collect();
    assert_eq!(
        stale_stage_dirs.len(),
        1,
        "expected exactly one stale staging sibling after interrupted copy"
    );

    // Retry succeeds, deletes ONLY the stale staging dir, keeps unrelated user files, and publishes dest_retry!
    let report = coordinator
        .prepare_codex_portable_copy(&msix_root, &dest_retry, &stopped)
        .unwrap();
    assert_eq!(report.app_version, "1.5.0");
    assert!(dest_retry.join("resources").join("app.asar").is_file());
    assert!(
        !stale_stage_dirs[0].exists(),
        "retry must remove stale staging directory from interrupted attempt"
    );
    assert_eq!(
        fs::read_to_string(&keep_sibling).unwrap(),
        "must never be deleted",
        "unrelated sibling file must remain untouched"
    );

    let _ = fs::remove_dir_all(&base);
}

/// Supplemental M2.1 Gate 2:
/// Two Codex installations sharing one `config.toml`:
/// 1. First-time creation when `~/.codex` does not exist yet is mutually excluded by shared config lock.
/// 2. Recovering a crashed journal on Install A while Install B holds the shared config lock is blocked
///    without touching `config.toml` or `locale-patch.json`.
/// 3. Resolving a `LocaleFieldPatch` conflict on Install A while Install B holds the shared config lock
///    is blocked without deleting `locale-patch.json`, and succeeds once the lock is released.
#[test]
fn shared_codex_config_locks_first_creation_recovery_and_conflict_resolution() {
    let base = new_test_base("shared_cfg_locks");
    let install_a_root = base.join("CodexInstallA");
    let install_b_root = base.join("CodexInstallB");
    let target_a = build_synthetic_codex_install(&install_a_root, "1.6.0", CODEX_SYNTHETIC_MAIN_JS);
    let target_b = build_synthetic_codex_install(&install_b_root, "1.6.0", CODEX_SYNTHETIC_MAIN_JS);

    let codex_home = base.join("shared_codex_home");
    // Intentionally do NOT create `codex_home` yet to test pre-creation shared config locking!
    assert!(!codex_home.exists());
    let config_path = codex_home.join("config.toml");

    let shared_dir = base.join("shared_state");
    let shared = SharedStateRoot::with_base_dir(shared_dir.clone());
    let guard = PathGuard::empty();
    guard.allow_root(&codex_home).unwrap();
    guard
        .set_detected_installations(vec![target_a.clone(), target_b])
        .unwrap();

    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(shared_dir),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(config_path.clone());
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let stopped = StaticProbe(vec![]);

    // 1. Pre-creation lock on non-existent `~/.codex` blocks Install A's first localize!
    let pre_cfg_lock = shared
        .try_acquire_lock(&codex_home, "install-b", "tx-b-init", "localize")
        .unwrap();
    let err_init = coordinator
        .execute_guarded_codex_localize(
            &target_a,
            &CodexLocalizeOptions::default(),
            "tx-a-init-blocked",
            &sig,
            &stopped,
        )
        .unwrap_err();
    assert!(
        err_init.message.contains("locked") || err_init.message.contains("install-b"),
        "expected shared config lock contention before creation, got: {err_init}"
    );
    assert!(
        !codex_home.exists(),
        "blocked first-time localize must not create shared config directory"
    );
    drop(pre_cfg_lock);

    // 2. Crash Install A mid-COMMITTING -> while Install B holds shared config lock,
    //    Install A's `recover_pending` MUST be rejected without mutating config or locale-patch!
    let crash_err = tx_engine::fault_injection::with(CrashPoint::MidCommittingAfter(2), || {
        coordinator.execute_guarded_codex_localize(
            &target_a,
            &CodexLocalizeOptions::default(),
            "tx-a-crash-shared",
            &sig,
            &stopped,
        )
    })
    .unwrap_err();
    assert!(crash_err.message.contains("MidCommittingAfter"));

    let patch_path = coordinator.codex_locale_patch_path(&config_path).unwrap();
    let cfg_before_rec = fs::read(&config_path).ok();
    let patch_before_rec = fs::read(&patch_path).ok();

    let cfg_lock_during_rec = shared
        .try_acquire_lock(&codex_home, "install-b", "tx-b-busy", "localize")
        .unwrap();
    let rec_locked_err = coordinator
        .recover_pending("codex", &install_a_root, "tx-a-crash-shared", &stopped)
        .unwrap_err();
    assert!(
        rec_locked_err.message.contains("locked") || rec_locked_err.message.contains("install-b"),
        "expected recovery to contend on shared config lock, got: {rec_locked_err}"
    );
    assert_eq!(fs::read(&config_path).ok(), cfg_before_rec);
    assert_eq!(fs::read(&patch_path).ok(), patch_before_rec);
    drop(cfg_lock_during_rec);

    // Once shared config lock is released, recovery succeeds cleanly.
    let outcome = coordinator
        .recover_pending("codex", &install_a_root, "tx-a-crash-shared", &stopped)
        .unwrap();
    assert_eq!(outcome.final_state, TxState::RolledBack);

    // 3. Localize cleanly, create a user language conflict, then hold shared config lock while
    //    calling `resolve_codex_locale_conflict` -> MUST fail and preserve `locale-patch.json`!
    coordinator
        .execute_guarded_codex_localize(
            &target_a,
            &CodexLocalizeOptions::default(),
            "tx-a-ok",
            &sig,
            &stopped,
        )
        .unwrap();
    let user_modified = fs::read_to_string(&config_path)
        .unwrap()
        .replace("\"zh-CN\"", "\"ja-JP\"");
    fs::write(&config_path, &user_modified).unwrap();
    let patch_bytes = fs::read(&patch_path).unwrap();

    let cfg_lock_during_resolve = shared
        .try_acquire_lock(&codex_home, "install-b", "tx-b-busy-2", "restore")
        .unwrap();
    let resolve_locked_err = coordinator
        .resolve_codex_locale_conflict(&install_a_root, "user confirmed")
        .unwrap_err();
    assert!(
        resolve_locked_err.message.contains("locked")
            || resolve_locked_err.message.contains("install-b"),
        "expected conflict resolution to contend on shared config lock, got: {resolve_locked_err}"
    );
    assert_eq!(
        fs::read(&patch_path).unwrap(),
        patch_bytes,
        "contended conflict resolution must not delete locale-patch.json"
    );
    drop(cfg_lock_during_resolve);

    // After releasing the shared config lock, conflict resolution succeeds cleanly.
    let resolved = coordinator
        .resolve_codex_locale_conflict(&install_a_root, "user confirmed")
        .unwrap();
    assert_eq!(resolved.action, "codex-locale-conflict-resolved");
    assert!(!patch_path.exists());
    assert_eq!(fs::read_to_string(&config_path).unwrap(), user_modified);

    let _ = fs::remove_dir_all(&base);
}

/// P1-1 regression:
/// Install A crashes mid-COMMITTING on shared Codex config (OS releases both locks).
/// Install B MUST detect Install A's unrecovered shared-config transaction and refuse
/// to localize or resolve conflicts until Install A recovers; once A recovers, B succeeds.
#[test]
fn cross_install_crash_blocks_second_install_until_first_recovers() {
    let base = new_test_base("cross_install_crash_handover");
    let install_a_root = base.join("CodexInstallA");
    let install_b_root = base.join("CodexInstallB");
    let target_a = build_synthetic_codex_install(&install_a_root, "1.7.0", CODEX_SYNTHETIC_MAIN_JS);
    let target_b = build_synthetic_codex_install(&install_b_root, "1.7.0", CODEX_SYNTHETIC_MAIN_JS);

    let codex_home = base.join("shared_codex_home");
    fs::create_dir_all(&codex_home).unwrap();
    let config_path = codex_home.join("config.toml");
    fs::write(&config_path, "model = \"initial-model\"\n").unwrap();

    let guard = PathGuard::empty();
    guard.allow_root(&codex_home).unwrap();
    guard
        .set_detected_installations(vec![target_a.clone(), target_b.clone()])
        .unwrap();

    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared_state")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(config_path.clone());
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let stopped = StaticProbe(vec![]);

    // 1. Install A crashes mid-COMMITTING (locks drop immediately as on OS process exit!).
    let crash_err = tx_engine::fault_injection::with(CrashPoint::MidCommittingAfter(2), || {
        coordinator.execute_guarded_codex_localize(
            &target_a,
            &CodexLocalizeOptions::default(),
            "tx-a-shared-crash",
            &sig,
            &stopped,
        )
    })
    .unwrap_err();
    assert!(crash_err.message.contains("MidCommittingAfter"));

    let cfg_snapshot_after_crash = fs::read(&config_path).unwrap();
    let patch_path = coordinator.codex_locale_patch_path(&config_path).unwrap();
    let patch_snapshot_after_crash = fs::read(&patch_path).ok();

    // 2. With NO locks held, Install B attempts localize -> MUST BE BLOCKED by A's unrecovered shared claim!
    let b_loc_err = coordinator
        .execute_guarded_codex_localize(
            &target_b,
            &CodexLocalizeOptions::default(),
            "tx-b-must-block",
            &sig,
            &stopped,
        )
        .unwrap_err();
    assert!(
        b_loc_err.message.contains("tx-a-shared-crash")
            && b_loc_err.message.contains("另一 Codex 安装目录"),
        "expected cross-install unrecovered tx block, got: {b_loc_err}"
    );
    assert_eq!(fs::read(&config_path).unwrap(), cfg_snapshot_after_crash);
    assert_eq!(fs::read(&patch_path).ok(), patch_snapshot_after_crash);

    // Install B's conflict-resolution entry MUST also be blocked.
    let b_res_err = coordinator
        .resolve_codex_locale_conflict(&install_b_root, "should block")
        .unwrap_err();
    assert!(
        b_res_err.message.contains("tx-a-shared-crash"),
        "expected cross-install block on conflict resolution, got: {b_res_err}"
    );

    // 3. Install A recovers cleanly -> clears shared claim!
    let outcome = coordinator
        .recover_pending("codex", &install_a_root, "tx-a-shared-crash", &stopped)
        .unwrap();
    assert_eq!(outcome.final_state, TxState::RolledBack);
    assert_eq!(
        fs::read_to_string(&config_path).unwrap(),
        "model = \"initial-model\"\n"
    );

    // 4. Now Install B succeeds cleanly!
    let b_res = coordinator
        .execute_guarded_codex_localize(
            &target_b,
            &CodexLocalizeOptions::default(),
            "tx-b-after-a-recovery",
            &sig,
            &stopped,
        )
        .unwrap();
    assert_eq!(b_res.locale_status, CodexLocaleUpdateStatus::Applied);

    let _ = fs::remove_dir_all(&base);
}

/// P1-2 regression:
/// Portable clone MUST reject a source or destination missing a launchable `Codex.exe`,
/// or a destination whose `Codex.exe` hash / embedded ASAR hash does not match `app.asar`.
#[test]
fn portable_clone_rejects_unlaunchable_missing_or_corrupted_codex_exe() {
    let base = new_test_base("portable_launchability");
    let msix_root = base.join("WindowsApps").join("OpenAI.Codex_NoExe");
    let msix_app = msix_root.join("app");
    let mut target = build_synthetic_codex_install(&msix_app, "1.8.0", CODEX_SYNTHETIC_MAIN_JS);
    target.install_root = msix_root.clone();

    // Valid source first -> verify destination checks reject missing or tampered Codex.exe.
    let valid_source = validate_codex_portable_source(&msix_root).unwrap();
    let expected = valid_source.expected_digest();

    let copy_dir = base.join("dest_tamper_check");
    fs::create_dir_all(copy_dir.join("resources")).unwrap();
    fs::copy(
        msix_app.join("resources").join("app.asar"),
        copy_dir.join("resources").join("app.asar"),
    )
    .unwrap();
    fs::create_dir_all(
        copy_dir
            .join("resources")
            .join("app.asar.unpacked")
            .join("native"),
    )
    .unwrap();
    fs::copy(
        msix_app
            .join("resources")
            .join("app.asar.unpacked")
            .join("native")
            .join("addon.node"),
        copy_dir
            .join("resources")
            .join("app.asar.unpacked")
            .join("native")
            .join("addon.node"),
    )
    .unwrap();

    // Missing Codex.exe in destination MUST fail verification!
    let no_exe_dest_err = verify_codex_portable_destination(&copy_dir, &expected).unwrap_err();
    assert!(
        no_exe_dest_err.to_string().contains("Codex.exe"),
        "expected missing Codex.exe error, got: {no_exe_dest_err}"
    );

    // Corrupted Codex.exe in destination MUST fail verification!
    fs::write(
        copy_dir.join("Codex.exe"),
        build_synthetic_electron_exe(&[("app.asar", &"e".repeat(64))]),
    )
    .unwrap();
    let bad_exe_dest_err = verify_codex_portable_destination(&copy_dir, &expected).unwrap_err();
    assert!(
        bad_exe_dest_err.to_string().contains("Codex.exe"),
        "expected corrupted Codex.exe error, got: {bad_exe_dest_err}"
    );

    // Remove Codex.exe from source -> `prepare_codex_portable_copy` MUST refuse before publishing!
    fs::remove_file(target.exe_path.take().unwrap()).unwrap();
    let dest_root = base.join("portable_home").join("unlaunchable_dest");
    fs::create_dir_all(dest_root.parent().unwrap()).unwrap();
    let guard = PathGuard::empty();
    guard.allow_root(dest_root.parent().unwrap()).unwrap();
    guard
        .set_scan(
            vec![DetectedRoot {
                app: "codex".into(),
                path: msix_root.clone(),
                read_only: true,
            }],
            vec![target],
        )
        .unwrap();
    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    );
    let err = coordinator
        .prepare_codex_portable_copy(&msix_root, &dest_root, &StaticProbe(vec![]))
        .unwrap_err();
    assert!(
        err.to_string().contains("Codex.exe"),
        "expected missing Codex.exe source rejection, got: {err}"
    );
    assert!(!dest_root.exists());

    let _ = fs::remove_dir_all(&base);
}

/// P2-1 regression:
/// Crashing right after renaming the staged portable directory into `dest_root` (both before and
/// after flipping the marker to `published`) MUST be recognized on retry, completing persistent
/// registration and writing EXACTLY ONE audit record without failing on "non-empty directory".
#[test]
fn portable_clone_recovers_after_publish_before_audit_with_exact_single_audit() {
    let base = new_test_base("portable_post_publish_crash");
    let msix_root = base.join("WindowsApps").join("OpenAI.Codex_1.9.0");
    let msix_app = msix_root.join("app");
    let mut msix_target =
        build_synthetic_codex_install(&msix_app, "1.9.0", CODEX_SYNTHETIC_MAIN_JS);
    msix_target.install_root = msix_root.clone();

    let portable_parent = base.join("portable_home");
    fs::create_dir_all(&portable_parent).unwrap();
    let make_coordinator = || {
        let guard = PathGuard::empty();
        guard.allow_root(&portable_parent).unwrap();
        guard
            .set_scan(
                vec![DetectedRoot {
                    app: "codex".into(),
                    path: msix_root.clone(),
                    read_only: true,
                }],
                vec![msix_target.clone()],
            )
            .unwrap();
        OperationCoordinator::new(
            SharedStateRoot::with_base_dir(base.join("shared")),
            guard,
            AuditStore::open(base.join("audit.jsonl")),
            workbench::default_flavor_id(),
        )
    };
    let stopped = StaticProbe(vec![]);

    for (name, fault) in [
        (
            "dest_after_publish",
            PortableCopyFault::AfterPublishBeforeAudit,
        ),
        (
            "dest_after_rename_before_flip",
            PortableCopyFault::AfterRenameBeforePublishedMarker,
        ),
        (
            "dest_legacy_published",
            PortableCopyFault::AfterPublishBeforeAudit,
        ),
    ] {
        let dest = portable_parent.join(name);
        let coordinator = make_coordinator();
        let err = coordinator
            .prepare_codex_portable_copy_with_fault(&msix_root, &dest, &stopped, fault)
            .unwrap_err();
        assert!(
            err.to_string().contains("injected fault"),
            "unexpected err: {err}"
        );
        assert!(
            dest.join("resources").join("app.asar").is_file(),
            "rename already published dest_root before injected crash"
        );
        let before_retry_count = coordinator
            .audit_store
            .list()
            .unwrap()
            .iter()
            .filter(|r| r.action == "codex-portable-clone" && r.target_path.contains(name))
            .count();
        assert_eq!(
            before_retry_count, 0,
            "audit was not yet persisted before crash"
        );

        if name == "dest_legacy_published" {
            let (_, state) = coordinator.shared_state.install_dir_for(&dest).unwrap();
            let marker = state.join("dir-publish.json");
            let new: serde_json::Value =
                serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
            let payload = &new["publishKind"]["provenancePayload"];
            let tx = new["txId"].as_str().unwrap();
            let legacy = serde_json::json!({
                "schemaVersion": 1, "phase": "published", "txId": tx,
                "stagingDir": tx_engine::tx_scoped_sibling_path(&dest, tx, "stage"),
                "destRoot": dest, "sourceRoot": payload["sourceRoot"], "payloadRoot": payload["payloadRoot"],
                "appVersion": new["version"], "copiedFileCount": payload["copiedFileCount"],
                "expectedAsarSha256": new["artifactSha256"], "expectedHeaderSha256": payload["headerSha256"],
                "expectedExeSha256": payload["exeSha256"], "expectedUnpackedDigest": payload["unpackedTreeDigest"],
                "expectedFullTreeDigest": new["expectedNewFingerprint"], "registered": false, "auditCommitted": false
            });
            fs::write(
                state.join("portable-staging.json"),
                serde_json::to_vec(&legacy).unwrap(),
            )
            .unwrap();
            fs::remove_file(marker).unwrap();
        }
        drop(coordinator);
        let coordinator = std::sync::Arc::new(make_coordinator());
        let weak = std::sync::Arc::downgrade(&coordinator);
        let (send, observed) = std::sync::mpsc::channel();
        coordinator
            .operation_tracker
            .set_progress_observer(move |progress| {
                if progress.operation_kind != "codex-portable-clone" {
                    return;
                }
                if progress.phase == workbench::OperationPhase::Committing {
                    let coordinator = weak.upgrade().unwrap();
                    // The cancel arrives synchronously at the real recovery boundary,
                    // after discovering the published copy and before registration/audit.
                    assert!(!progress.cancellable);
                    assert!(!coordinator
                        .load_registered_portable_installations_checked()
                        .unwrap()
                        .iter()
                        .any(|e| e.install_root.ends_with(name)));
                    assert!(!coordinator
                        .audit_store
                        .list()
                        .unwrap()
                        .iter()
                        .any(
                            |r| r.action == "codex-portable-clone" && r.target_path.contains(name)
                        ));
                    assert_eq!(
                        coordinator.operation_tracker.cancel(&progress.operation_id),
                        workbench::CancelOutcome::PastBoundary
                    );
                }
                send.send((progress.phase, progress.operation_id)).unwrap();
            });
        let report = coordinator
            .prepare_codex_portable_copy(&msix_root, &dest, &stopped)
            .unwrap();
        assert_eq!(report.app_version, "1.9.0");
        assert!(report.exe_path.is_some());
        let states: Vec<_> = observed.try_iter().collect();
        let (phase, id) = states.first().unwrap();
        assert_eq!(*phase, workbench::OperationPhase::Preparing);
        assert!(states.iter().all(|(_, observed_id)| observed_id == id));
        assert!(states
            .iter()
            .any(|(p, _)| *p == workbench::OperationPhase::Committing));
        assert_eq!(states.last().unwrap().0, workbench::OperationPhase::Idle);
        assert_eq!(
            coordinator.operation_tracker.cancel(id),
            workbench::CancelOutcome::NotActive
        );

        drop(coordinator);
        let coordinator = make_coordinator();
        let after_retry_count = coordinator
            .audit_store
            .list()
            .unwrap()
            .iter()
            .filter(|r| r.action == "codex-portable-clone" && r.target_path.contains(name))
            .count();
        assert_eq!(
            after_retry_count, 1,
            "post-publish crash retry must record EXACTLY ONE audit event"
        );

        // Registered persistently so future scans/restarts find it.
        assert_eq!(
            coordinator
                .load_registered_portable_installations_checked()
                .unwrap()
                .iter()
                .filter(|e| e.install_root.ends_with(name))
                .count(),
            1
        );
        assert_eq!(
            coordinator
                .list_managed_installations()
                .unwrap()
                .iter()
                .filter(|e| e.install_root.ends_with(name))
                .count(),
            1
        );
        let (_, state_dir) = coordinator.shared_state.install_dir_for(&dest).unwrap();
        assert!(!state_dir.join("dir-publish.json").exists());
        assert!(!state_dir.join("portable-staging.json").exists());
    }

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn resolve_codex_locale_conflict_never_drops_a_valid_or_unverified_baseline() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let root = base.join("CodexPortable");
    let target = build_synthetic_codex_install(&root, "1.9.1", CODEX_SYNTHETIC_MAIN_JS);
    let home = base.join(".codex");
    fs::create_dir_all(&home).unwrap();
    let cfg = home.join("config.toml");
    let original = "[desktop]\nlocaleOverride = 'fr-FR'\n";
    fs::write(&cfg, original).unwrap();
    let coord = make_codex_coordinator(&base, &target, &home, workbench::default_flavor_id());
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let stopped = StaticProbe(vec![]);
    coord
        .execute_guarded_codex_localize(
            &target,
            &CodexLocalizeOptions::default(),
            "tx-protect-locale",
            &sig,
            &stopped,
        )
        .unwrap();
    let patch = coord.codex_locale_patch_path(&cfg).unwrap();
    let receipt = fs::read(&patch).unwrap();
    let user_mcp = "[mcp_servers.user]\ncommand = 'user-tool'\n";
    let current = fs::read_to_string(&cfg).unwrap() + user_mcp;
    fs::write(&cfg, &current).unwrap();
    let resolve = || coord.resolve_codex_locale_conflict(&root, "keep current language");
    assert_eq!(
        resolve().unwrap_err().code,
        workbench::ErrorCode::PreconditionFailed
    );
    assert_eq!(fs::read(&patch).unwrap(), receipt);
    assert_eq!(fs::read_to_string(&cfg).unwrap(), current);

    let mut absent: LocaleFieldPatch = serde_json::from_slice(&receipt).unwrap();
    absent.config_existed_before = false;
    absent.desktop_table_existed_before = false;
    absent.previous_value = None;
    let absent = serde_json::to_vec(&absent).unwrap();
    fs::write(&patch, &absent).unwrap();
    fs::remove_file(&cfg).unwrap();
    assert_eq!(
        resolve().unwrap_err().code,
        workbench::ErrorCode::PreconditionFailed
    );
    assert_eq!(fs::read(&patch).unwrap(), absent);
    assert!(!cfg.exists());

    let changed = current.replace("zh-CN", "ja-JP");
    assert_ne!(current, changed);
    fs::write(&cfg, &changed).unwrap();
    let mut foreign: LocaleFieldPatch = serde_json::from_slice(&receipt).unwrap();
    foreign.config_path = home.join("other.toml").display().to_string();
    for bytes in [b"{".to_vec(), serde_json::to_vec(&foreign).unwrap()] {
        fs::write(&patch, &bytes).unwrap();
        assert_eq!(
            resolve().unwrap_err().code,
            workbench::ErrorCode::ManualReviewRequired
        );
        assert_eq!(fs::read(&patch).unwrap(), bytes);
        assert_eq!(fs::read_to_string(&cfg).unwrap(), changed);
    }
    assert!(!coord
        .audit_store
        .list()
        .unwrap()
        .iter()
        .any(|r| r.action == "codex-locale-conflict-resolved"));
    fs::write(&patch, &receipt).unwrap();
    fs::write(&cfg, current).unwrap();
    coord
        .execute_guarded_codex_restore(&target, "tx-real-restore", &sig, &stopped)
        .unwrap();
    assert_eq!(
        fs::read_to_string(&cfg).unwrap(),
        format!("{original}{user_mcp}")
    );
    assert!(!patch.exists());
}

/// P2-2 regression:
/// `resolve_codex_locale_conflict` runs through WAL file transaction; crashing after
/// committing the deletion (`AfterTerminalBeforeAudit`) replays EXACTLY ONE audit record
/// on retry without failing as "missing patch record" or losing the audit trail.
#[test]
fn resolve_codex_locale_conflict_via_wal_recovers_missing_audit_on_retry() {
    let base = new_test_base("conflict_wal_audit");
    let install_root = base.join("CodexPortable");
    let target = build_synthetic_codex_install(&install_root, "1.9.1", CODEX_SYNTHETIC_MAIN_JS);

    let codex_home = base.join("user_home").join(".codex");
    fs::create_dir_all(&codex_home).unwrap();
    let config_path = codex_home.join("config.toml");

    let guard = PathGuard::empty();
    guard.allow_root(&codex_home).unwrap();
    guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();

    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(config_path.clone());
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let stopped = StaticProbe(vec![]);

    coordinator
        .execute_guarded_codex_localize(
            &target,
            &CodexLocalizeOptions::default(),
            "tx-loc-1",
            &sig,
            &stopped,
        )
        .unwrap();
    let user_cfg = fs::read_to_string(&config_path)
        .unwrap()
        .replace("\"zh-CN\"", "\"ja-JP\"");
    fs::write(&config_path, &user_cfg).unwrap();

    let patch_path = coordinator.codex_locale_patch_path(&config_path).unwrap();
    assert!(patch_path.is_file());

    // Simulate crash AFTER patch_path deletion committed, BEFORE writing audit!
    let crash = coordinator
        .resolve_codex_locale_conflict_with_crash_point(
            &install_root,
            "user kept ja-JP",
            "tx-resolve-crash",
            CrashPoint::AfterTerminalBeforeAudit,
        )
        .unwrap_err();
    assert!(crash.message.contains("AfterTerminalBeforeAudit"));
    assert!(!patch_path.exists());
    let count_before_retry = coordinator
        .audit_store
        .list()
        .unwrap()
        .iter()
        .filter(|r| r.action == "codex-locale-conflict-resolved")
        .count();
    assert_eq!(count_before_retry, 0);

    // Retry MUST finalize the committed WAL journal, write EXACTLY ONE audit record, and succeed!
    let resolved = coordinator
        .resolve_codex_locale_conflict(&install_root, "user kept ja-JP")
        .unwrap();
    assert_eq!(resolved.action, "codex-locale-conflict-resolved");
    assert_eq!(resolved.tx_id.as_deref(), Some("tx-resolve-crash"));

    let count_after_retry = coordinator
        .audit_store
        .list()
        .unwrap()
        .iter()
        .filter(|r| r.action == "codex-locale-conflict-resolved")
        .count();
    assert_eq!(count_after_retry, 1);

    // Another localize runs cleanly with no lingering claim or duplicate conflict audit.
    let loc_again = coordinator
        .execute_guarded_codex_localize(
            &target,
            &CodexLocalizeOptions::default(),
            "tx-loc-2",
            &sig,
            &stopped,
        )
        .unwrap();
    assert_eq!(loc_again.locale_status, CodexLocaleUpdateStatus::Applied);
    let count_final = coordinator
        .audit_store
        .list()
        .unwrap()
        .iter()
        .filter(|r| r.action == "codex-locale-conflict-resolved")
        .count();
    assert_eq!(count_final, 1);

    let _ = fs::remove_dir_all(&base);
}

/// Codex Re-Audit Assertion #1:
/// When `CODEX_HOME` is Install A's own root directory (`install_id == cfg_id`), Install A MUST
/// still persist `active-shared-tx.json` using its held install lock. If Install A crashes AFTER
/// replacing ALL 4 files (`app.asar`, `Codex.exe`, `config.toml`, `locale-patch.json`) and BEFORE
/// COMMITTED, Install B's localization AND conflict cleanup MUST both be blocked until Install A
/// recovers; after A recovers, config/patch contents are verified rolled back and Install B succeeds.
#[test]
fn same_root_codex_home_crash_after_all_four_files_blocks_second_install_until_recovered() {
    let base = new_test_base("same_root_shared_tx");
    let install_a = base.join("codex_a_as_codex_home");
    let install_b = base.join("codex_b_secondary");
    let target_a = build_synthetic_codex_install(&install_a, "1.9.0", CODEX_SYNTHETIC_MAIN_JS);
    let target_b = build_synthetic_codex_install(&install_b, "1.9.0", CODEX_SYNTHETIC_MAIN_JS);

    // Put `config.toml` directly inside Install A's root (`CODEX_HOME == install_a`)!
    let shared_cfg = install_a.join("config.toml");
    let orig_cfg_text = "# user preserved settings\nmodel = \"o3\"\n";
    fs::write(&shared_cfg, orig_cfg_text).unwrap();

    let guard = PathGuard::empty();
    guard.allow_root(&install_a).unwrap();
    guard.allow_root(&install_b).unwrap();
    guard
        .set_detected_installations(vec![target_a.clone(), target_b.clone()])
        .unwrap();

    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_codex_config_path(shared_cfg.clone());
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let stopped = StaticProbe(vec![]);

    // Crash Install A AFTER all 4 files (primary_asar, exe, codex_config, codex_locale_patch)
    // have been replaced on disk, BEFORE flipping journal to COMMITTED!
    let crash_err = tx_engine::fault_injection::with(CrashPoint::MidCommittingAfter(4), || {
        coordinator.execute_guarded_codex_localize(
            &target_a,
            &CodexLocalizeOptions::default(),
            "tx-a-4files-crash",
            &sig,
            &stopped,
        )
    })
    .unwrap_err();
    assert!(crash_err.message.contains("MidCommittingAfter"));

    // Verify all 4 files really were replaced on disk, including shared config.toml & locale-patch!
    let patch_path = coordinator.codex_locale_patch_path(&shared_cfg).unwrap();
    assert!(
        patch_path.is_file(),
        "4th file (locale-patch) must already be written at CrashPoint(4)"
    );
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&shared_cfg).unwrap())
            .unwrap()
            .as_deref(),
        Some("zh-CN"),
        "3rd file (shared config.toml) must already be updated at CrashPoint(4)"
    );

    // Install B MUST be blocked on BOTH localize AND conflict resolution!
    let b_loc_err = coordinator
        .execute_guarded_codex_localize(
            &target_b,
            &CodexLocalizeOptions::default(),
            "tx-b-blocked",
            &sig,
            &stopped,
        )
        .unwrap_err();
    assert!(
        b_loc_err.message.contains("共享配置事务")
            && b_loc_err.message.contains("tx-a-4files-crash"),
        "Install B localization must be blocked by Install A's same-root claim, got: {b_loc_err}"
    );

    let b_resolve_err = coordinator
        .resolve_codex_locale_conflict(&install_b, "try clearing during A crash")
        .unwrap_err();
    assert!(
        b_resolve_err.message.contains("共享配置事务")
            && b_resolve_err.message.contains("tx-a-4files-crash"),
        "Install B conflict resolution must also be blocked, got: {b_resolve_err}"
    );

    // Recover Install A -> rolls back all 4 files cleanly and clears shared claim!
    let outcome = coordinator
        .recover_pending("codex", &install_a, "tx-a-4files-crash", &stopped)
        .unwrap();
    assert_eq!(outcome.final_state, TxState::RolledBack);
    assert_eq!(
        fs::read_to_string(&shared_cfg).unwrap(),
        orig_cfg_text,
        "shared config.toml must be byte-exact rolled back after Install A recovers"
    );
    assert!(
        !patch_path.exists(),
        "LocaleFieldPatch file must be cleanly removed on rollback"
    );

    // Now Install B can localize cleanly using the shared config!
    let b_ok = coordinator
        .execute_guarded_codex_localize(
            &target_b,
            &CodexLocalizeOptions::default(),
            "tx-b-after-a-recovered",
            &sig,
            &stopped,
        )
        .unwrap();
    assert_eq!(b_ok.i18n_gate.status, I18nGateStatus::Patched);
    assert_eq!(b_ok.locale_status, CodexLocaleUpdateStatus::Applied);
    assert_eq!(
        read_current_locale_override(&fs::read_to_string(&shared_cfg).unwrap())
            .unwrap()
            .as_deref(),
        Some("zh-CN")
    );
    assert!(patch_path.is_file());

    let _ = fs::remove_dir_all(&base);
}

/// Codex Re-Audit Assertion #2 (Conflict Branch):
/// When a portable copy crashes after rename (`AfterRenameBeforePublishedMarker` or
/// `AfterPublishBeforeAudit`) and the destination directory is subsequently modified externally,
/// both retry (`prepare_codex_portable_copy`) and desktop operations (`localize_codex`) MUST
/// report a conflict and preserve BOTH the target directory and `dir-publish.json`.
#[test]
fn portable_publish_target_mutated_after_rename_preserves_target_and_marker() {
    for (idx, fault) in [
        PortableCopyFault::AfterRenameBeforePublishedMarker,
        PortableCopyFault::AfterPublishBeforeAudit,
    ]
    .into_iter()
    .enumerate()
    {
        let base = new_test_base(&format!("publish_conflict_{idx}"));
        let msix_root = base.join("WindowsApps").join("OpenAI.Codex_2.0.0_x64");
        let msix_app_dir = msix_root.join("app");
        let mut msix_target =
            build_synthetic_codex_install(&msix_app_dir, "2.0.0", CODEX_SYNTHETIC_MAIN_JS);
        msix_target.install_root = msix_root.clone();

        let dest_parent = base.join("user_portable");
        fs::create_dir_all(&dest_parent).unwrap();
        let dest = dest_parent.join("zh-cn-patched");

        let guard = PathGuard::empty();
        guard.allow_root(&dest_parent).unwrap();
        guard
            .set_scan(
                vec![DetectedRoot {
                    app: "codex".into(),
                    path: msix_root.clone(),
                    read_only: true,
                }],
                vec![msix_target],
            )
            .unwrap();

        let shared = SharedStateRoot::with_base_dir(base.join("shared"));
        let coordinator = OperationCoordinator::new(
            shared.clone(),
            guard,
            AuditStore::open(base.join("audit.jsonl")),
            workbench::default_flavor_id(),
        );
        let stopped = StaticProbe(vec![]);

        let err = coordinator
            .prepare_codex_portable_copy_with_fault(&msix_root, &dest, &stopped, fault)
            .unwrap_err();
        assert!(err.to_string().contains("injected fault"));
        assert!(dest.is_dir());

        let (_, state_dir) = shared.install_dir_for(&dest).unwrap();
        let marker = state_dir.join("dir-publish.json");
        assert!(marker.is_file(), "recovery marker must exist after crash");
        let marker_before = fs::read(&marker).unwrap();

        // Externally mutate destination after rename (e.g., user/third-party dropped or modified a file)
        let extra_file = dest.join("unexpected-external-change.txt");
        fs::write(&extra_file, b"external-edit").unwrap();

        // Retry via prepare_codex_portable_copy MUST fail with conflict AND preserve target & marker!
        let retry_err = coordinator
            .prepare_codex_portable_copy(&msix_root, &dest, &stopped)
            .unwrap_err();
        assert!(
            retry_err.message.contains("保留目标目录与恢复记录"),
            "expected preserved-conflict message, got: {retry_err}"
        );
        assert!(extra_file.is_file(), "target directory must stay untouched");
        assert_eq!(
            fs::read(&marker).unwrap(),
            marker_before,
            "dir-publish.json must NOT be deleted on conflict!"
        );

        // Desktop-reachable localize on the mutated directory MUST also fail preserving target & marker!
        let dest_target = InstallTargetFiles {
            app: "codex".into(),
            install_root: dest.clone(),
            primary_asar: dest.join("resources").join("app.asar"),
            secondary_asar: None,
            exe_path: Some(dest.join("Codex.exe")),
            explicit_app_version: None,
        };
        coordinator
            .path_guard
            .register_writable_installation(dest_target.clone())
            .unwrap();
        let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
        let loc_err = coordinator
            .execute_guarded_codex_localize(
                &dest_target,
                &CodexLocalizeOptions::default(),
                "tx-loc-conflict",
                &sig,
                &stopped,
            )
            .unwrap_err();
        assert!(
            loc_err.message.contains("保留目标目录与恢复记录"),
            "localize must surface publish conflict, got: {loc_err}"
        );
        assert!(extra_file.is_file());
        assert_eq!(fs::read(&marker).unwrap(), marker_before);

        let _ = fs::remove_dir_all(&base);
    }
}

/// Codex Re-Audit P2 #1:
/// If a writable source directory upgrades/mutates a non-core file (DLL/PAK) while copying,
/// the copy MUST abort instead of publishing a mixed-version directory.
#[test]
fn portable_clone_rejects_mid_copy_non_core_source_mutation() {
    let base = new_test_base("mid_copy_dll_drift");
    let source = base.join("writable_codex_src");
    let src_target = build_synthetic_codex_install(&source, "1.8.0", CODEX_SYNTHETIC_MAIN_JS);
    // Add realistic non-core Chromium/Electron runtime files (DLL + PAK)
    fs::write(source.join("ffmpeg.dll"), b"FFMPEG-DLL-V1.8.0").unwrap();
    fs::write(source.join("resources.pak"), b"RESOURCES-PAK-V1.8.0").unwrap();

    let dest_parent = base.join("portable_out");
    fs::create_dir_all(&dest_parent).unwrap();
    let dest = dest_parent.join("codex-copy");

    let guard = PathGuard::empty();
    guard.allow_root(&dest_parent).unwrap();
    guard.set_detected_installations(vec![src_target]).unwrap();

    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    );
    let stopped = StaticProbe(vec![]);

    let mutate_dll_mid_copy = |payload_root: &Path| -> Result<(), String> {
        fs::write(
            payload_root.join("ffmpeg.dll"),
            b"FFMPEG-DLL-V2.0.0-UPGRADED",
        )
        .map_err(|e| e.to_string())
    };

    let err = coordinator
        .prepare_codex_portable_copy_with_hooks(
            &source,
            &dest,
            &stopped,
            PortableCopyFault::None,
            Some(&mutate_dll_mid_copy),
        )
        .unwrap_err();
    assert!(
        err.to_string().contains("混版") || err.to_string().contains("版本变更"),
        "expected mixed-version drift error, got: {err}"
    );
    assert!(
        !dest.exists(),
        "destination must NEVER be created when source drifted mid-copy"
    );
    let (_, state_dir) = coordinator.shared_state.install_dir_for(&dest).unwrap();
    assert!(
        !state_dir.join("dir-publish.json").exists(),
        "staging marker must be cleaned up on aborted drift copy"
    );

    let _ = fs::remove_dir_all(&base);
}

/// Codex Re-Audit P2 #2:
/// A corrupted `registered-installations.json` MUST NEVER be silently treated as empty and
/// overwritten (which would permanently lose all previously registered custom directories).
#[test]
fn portable_clone_refuses_to_overwrite_corrupt_registered_installations_file() {
    let base = new_test_base("corrupt_registry");
    let msix_root = base.join("WindowsApps").join("OpenAI.Codex_1.9.0_x64");
    let msix_app_dir = msix_root.join("app");
    let mut msix_target =
        build_synthetic_codex_install(&msix_app_dir, "1.9.0", CODEX_SYNTHETIC_MAIN_JS);
    msix_target.install_root = msix_root.clone();

    let dest_parent = base.join("custom_portable");
    fs::create_dir_all(&dest_parent).unwrap();
    let dest = dest_parent.join("codex-new");

    let shared_dir = base.join("shared");
    fs::create_dir_all(&shared_dir).unwrap();
    let reg_path = shared_dir.join("registered-installations.json");
    let corrupt_bytes = b"{ \"schemaVersion\": 1, \"entries\": [ BROKEN_TRUNCATED";
    fs::write(&reg_path, corrupt_bytes).unwrap();

    let guard = PathGuard::empty();
    guard.allow_root(&dest_parent).unwrap();
    guard
        .set_scan(
            vec![DetectedRoot {
                app: "codex".into(),
                path: msix_root.clone(),
                read_only: true,
            }],
            vec![msix_target],
        )
        .unwrap();

    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(shared_dir),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    );
    let stopped = StaticProbe(vec![]);

    let err = coordinator
        .prepare_codex_portable_copy(&msix_root, &dest, &stopped)
        .unwrap_err();
    assert_eq!(err.code, workbench::ErrorCode::ManualReviewRequired);
    assert!(
        err.to_string().contains("已损坏") && err.to_string().contains("拒绝覆盖"),
        "expected refusal to overwrite corrupt registry, got: {err}"
    );
    assert_eq!(
        fs::read(&reg_path).unwrap(),
        corrupt_bytes,
        "corrupt registered-installations.json bytes must be preserved untouched"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn shared_config_claim_covers_generic_patch_restore_and_precommit_cancel() {
    let base = new_test_base("generic-shared-wal");
    let a = build_synthetic_codex_install(&base.join("a"), "1.0", CODEX_SYNTHETIC_MAIN_JS);
    let b = build_synthetic_codex_install(&base.join("b"), "1.0", CODEX_SYNTHETIC_MAIN_JS);
    let home = base.join("home");
    fs::create_dir_all(&home).unwrap();
    let config = home.join("config.toml");
    fs::write(
        &config,
        b"model = 'test'
",
    )
    .unwrap();
    let coordinator = make_codex_coordinator(&base, &a, &home, "test");
    coordinator
        .path_guard
        .set_detected_installations(vec![a.clone(), b.clone()])
        .unwrap();
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let probe = StaticProbe(vec![]);
    coordinator
        .execute_guarded_codex_localize(&a, &Default::default(), "setup", &sig, &probe)
        .unwrap();
    let before = snapshot_dir_sha256(&a.install_root, false).unwrap();
    let cfg_before = fs::read(&config).unwrap();
    let patch_path = coordinator.codex_locale_patch_path(&config).unwrap();
    let patch_before = fs::read(&patch_path).unwrap();
    let (_, cfg_state) = coordinator.shared_state.install_dir_for(&home).unwrap();
    let claim_path = cfg_state.join("active-shared-tx.json");
    let writes = [tx_engine::StagedFileWrite {
        role: "codex_config".into(),
        target_path: config.clone(),
        payload: Some(
            b"model = 'updated'
"
            .to_vec()
            .into(),
        ),
    }];

    for (patch, tx_id) in [(true, "generic-patch"), (false, "generic-restore")] {
        let error = tx_engine::fault_injection::with(CrashPoint::AfterPreparing, || {
            if patch {
                coordinator
                    .execute_guarded_archives(
                        &a,
                        &Default::default(),
                        None,
                        &writes,
                        tx_id,
                        "test",
                        &sig,
                        &probe,
                    )
                    .unwrap_err()
            } else {
                coordinator
                    .execute_guarded_restore(&a, &writes, tx_id, &sig, &probe)
                    .unwrap_err()
            }
        });
        assert!(error.message.contains("AfterPreparing"), "{error}");
        assert!(claim_path.is_file());
        let blocked = coordinator
            .execute_guarded_codex_localize(&b, &Default::default(), "second", &sig, &probe)
            .unwrap_err();
        assert!(blocked.message.contains(tx_id), "{blocked}");
        assert_eq!(
            coordinator
                .recover_pending("codex", &a.install_root, tx_id, &probe)
                .unwrap()
                .final_state,
            TxState::RolledBack
        );
        assert!(!claim_path.exists());
        assert_eq!(fs::read(&config).unwrap(), cfg_before);
        assert_eq!(snapshot_dir_sha256(&a.install_root, false).unwrap(), before);
    }

    struct CancelDuringRestore<'a>(&'a OperationCoordinator);
    impl SignatureVerifier for CancelDuringRestore<'_> {
        fn verify_installation(&self, _: &Path, _: Option<&Path>) -> CodeSignatureStatus {
            let progress = self.0.operation_snapshot().progress.unwrap();
            assert_eq!(progress.phase, workbench::OperationPhase::Preparing);
            assert_eq!(
                self.0.operation_tracker.cancel(&progress.operation_id),
                workbench::CancelOutcome::Accepted
            );
            CodeSignatureStatus::UnsignedOrUnverified
        }
    }
    let cancel = CancelDuringRestore(&coordinator);
    for (generic, id) in [
        (true, "cancel-generic-restore"),
        (false, "cancel-codex-restore"),
    ] {
        let error = if generic {
            coordinator
                .execute_guarded_restore(&a, &writes, id, &cancel, &probe)
                .unwrap_err()
        } else {
            coordinator
                .execute_guarded_codex_restore(&a, id, &cancel, &probe)
                .unwrap_err()
        };
        assert_eq!(
            error.code,
            workbench::ErrorCode::OperationCancelled,
            "{error}"
        );
        assert_eq!(fs::read(&config).unwrap(), cfg_before);
        assert_eq!(fs::read(&patch_path).unwrap(), patch_before);
        assert_eq!(snapshot_dir_sha256(&a.install_root, false).unwrap(), before);
        assert!(coordinator
            .discover_pending(&a.install_root)
            .unwrap()
            .is_empty());
        assert!(!claim_path.exists());
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn macos_codex_split_renderer_uses_native_locale_without_rewriting_the_preload() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let bundle = base.join("ChatGPT.app");
    let resources = bundle.join("Contents/Resources");
    let asar = resources.join("app.asar");
    AsarFixtureBuilder::new()
        .with_package_version("codex-desktop", "26.1218.42203")
        .add_text(
            ".vite/build/preload.js",
            r#"api.contextBridge.exposeInMainWorld("electronBridge",{});api.contextBridge.exposeInMainWorld("codexWindowType",{});"#,
        )
        .add_text(
            "native-menu-locales/zh-CN.json",
            r#"{"codex.command.newTab":"新建标签页"}"#,
        )
        .write_to_disk(&asar)
        .unwrap();
    AsarFixtureBuilder::new()
        .add_text(
            "webview/assets/async/42.abcdef.js",
            r#"var __webpack_modules__={A:(function(a,b,z){var p=z("dep");let l=o.CG.localeOverride,{initialMessages:k}=x,D=p.O("72216192");D?.get("enable_i18n",!1),D?.get("locale_source","IDE"),x.ideLocale,x.systemLocale})}"#,
        )
        .write_to_disk(&resources.join("webview.asar"))
        .unwrap();
    fs::write(bundle.join("Contents/Info.plist"), "<plist><dict/></plist>").unwrap();
    let target = InstallTargetFiles {
        app: "codex".into(),
        install_root: bundle.clone(),
        primary_asar: asar,
        secondary_asar: None,
        exe_path: None,
        explicit_app_version: None,
    };
    let home = base.join("home");
    fs::create_dir(&home).unwrap();
    let config = home.join("config.toml");
    let original = snapshot_dir_sha256(&bundle, false).unwrap();
    let coord = make_codex_coordinator(&base, &target, &home, workbench::default_flavor_id());
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let idle = StaticProbe(vec![]);
    for tx in ["native-first", "native-repeat"] {
        let result = coord
            .execute_guarded_codex_localize(
                &target,
                &CodexLocalizeOptions::default(),
                tx,
                &sig,
                &idle,
            )
            .unwrap();
        assert_eq!(result.i18n_gate.status, I18nGateStatus::Missing);
        assert_eq!(result.menu_stats.already_localized_count, 1);
        assert!(fs::read_to_string(&config).unwrap().contains("zh-CN"));
        assert_eq!(snapshot_dir_sha256(&bundle, false).unwrap(), original);
    }
    coord
        .execute_guarded_codex_restore(&target, "native-restore", &sig, &idle)
        .unwrap();
    assert!(!config.exists());
    assert_eq!(snapshot_dir_sha256(&bundle, false).unwrap(), original);
}

#[test]
fn macos_codex_keeps_sealed_plugin_metadata_out_of_generic_extra_writes() {
    for (case, resources, plugin) in [
        ("standard", "Resources", true),
        ("lowercase", "resources", true),
        ("absent", "Resources", false),
    ] {
        let base = new_test_base(&format!("mac_plugins_{case}"));
        let bundle = base.join("Codex.app");
        let contents = bundle.join("Contents");
        let resources = contents.join(resources);
        let asar = resources.join("app.asar");
        let mut builder = AsarFixtureBuilder::new();
        builder
            .with_package_version("codex-desktop", "26.1201.5006.0")
            .add_text("dist/main.js", CODEX_SYNTHETIC_MAIN_JS);
        builder.write_to_disk(&asar).unwrap();
        fs::write(contents.join("Info.plist"), "<plist><dict/></plist>").unwrap();
        let marketplace = resources.join("plugins/openai-bundled/.agents/plugins/marketplace.json");
        if plugin {
            fs::create_dir_all(marketplace.parent().unwrap()).unwrap();
            fs::write(
                &marketplace,
                r#"{"name":"openai-bundled","interface":{"displayName":"OpenAI Bundled"}}"#,
            )
            .unwrap();
        }
        let target = InstallTargetFiles {
            app: "codex".into(),
            install_root: bundle.clone(),
            primary_asar: asar,
            secondary_asar: None,
            exe_path: None,
            explicit_app_version: None,
        };
        let home = base.join("home");
        fs::create_dir_all(&home).unwrap();
        let coordinator =
            make_codex_coordinator(&base, &target, &home, workbench::default_flavor_id());
        let original = snapshot_dir_sha256(&bundle, false).unwrap();
        let before = fs::read(&marketplace).ok();
        let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
        let stopped = StaticProbe(vec![]);
        let result = coordinator
            .execute_guarded_codex_localize(
                &target,
                &CodexLocalizeOptions {
                    patch_config_toml: false,
                    ..Default::default()
                },
                "mac-plugins",
                &sig,
                &stopped,
            )
            .unwrap();
        assert!(result.locale_detail.contains("保留应用包内置插件清单"));
        assert_ne!(snapshot_dir_sha256(&bundle, false).unwrap(), original);
        assert_eq!(fs::read(&marketplace).ok(), before);
        coordinator
            .execute_guarded_codex_restore(&target, "mac-restore", &sig, &stopped)
            .unwrap();
        assert_eq!(snapshot_dir_sha256(&bundle, false).unwrap(), original);
        fs::remove_dir_all(base).unwrap();
    }
}

#[test]
fn codex_bundled_plugins_localize_switch_and_restore_byte_identically() {
    let base = new_test_base("codex_bundled_plugins");
    let install_root = base.join("CodexPortable");
    let target =
        build_synthetic_codex_install(&install_root, "26.1201.5006.0", CODEX_SYNTHETIC_MAIN_JS);

    let mkt_dir = install_root.join("resources/plugins/openai-bundled/.agents/plugins");
    let browser_dir =
        install_root.join("resources/plugins/openai-bundled/plugins/browser/.codex-plugin");
    fs::create_dir_all(&mkt_dir).unwrap();
    fs::create_dir_all(&browser_dir).unwrap();
    let mkt_path = mkt_dir.join("marketplace.json");
    let plugin_path = browser_dir.join("plugin.json");

    let orig_mkt = "{\n  \"name\": \"openai-bundled\",\n  \"interface\": { \"displayName\": \"OpenAI Bundled\" },\n  \"plugins\": [{ \"name\": \"browser\", \"category\": \"Engineering\" }]\n}\n";
    let orig_plugin = "{\n  \"name\": \"browser\",\n  \"version\": \"26.1201.41126\",\n  \"hooks\": { \"Stop\": [{ \"server\": \"node_repl\" }] },\n  \"interface\": {\n    \"displayName\": \"Browser\",\n    \"shortDescription\": \"Control the in-app browser\",\n    \"longDescription\": \"English long desc\",\n    \"category\": \"Engineering\",\n    \"defaultPrompt\": [\"Test my checkout flow on localhost\"]\n  }\n}\n";
    fs::write(&mkt_path, orig_mkt).unwrap();
    fs::write(&plugin_path, orig_plugin).unwrap();

    let orig_snap = snapshot_dir_sha256(&install_root, false).unwrap();

    let guard = PathGuard::empty();
    guard
        .set_detected_installations(vec![target.clone()])
        .unwrap();
    let coordinator = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("shared")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        workbench::default_flavor_id(),
    );
    let sig = StaticSig(CodeSignatureStatus::UnsignedOrUnverified);
    let stopped = StaticProbe(vec![]);

    let cn_opts = CodexLocalizeOptions {
        locale: i18n_pack::PackLocale::ZhCn,
        patch_config_toml: false,
        ..Default::default()
    };
    coordinator
        .execute_guarded_codex_localize(&target, &cn_opts, "tx-plugins-cn-1", &sig, &stopped)
        .unwrap();

    let mkt_cn: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&mkt_path).unwrap()).unwrap();
    let plugin_cn: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&plugin_path).unwrap()).unwrap();
    assert_eq!(mkt_cn["interface"]["displayName"], "OpenAI 内置");
    assert_eq!(mkt_cn["plugins"][0]["category"], "工程");
    assert_eq!(plugin_cn["interface"]["displayName"], "浏览器");
    assert_eq!(plugin_cn["hooks"]["Stop"][0]["server"], "node_repl");

    // Second zh-CN call must perform zero rewrites!
    let snap_after_cn = snapshot_dir_sha256(&install_root, false).unwrap();
    let res2 = coordinator
        .execute_guarded_codex_localize(&target, &cn_opts, "tx-plugins-cn-2", &sig, &stopped)
        .unwrap();
    assert_eq!(res2.patch.replaced_count, 0);
    assert_eq!(
        snap_after_cn,
        snapshot_dir_sha256(&install_root, false).unwrap()
    );

    // Switch to zh-TW cleanly updates plugin metadata while preserving original English backup!
    let packs = locale::codex_override(&base);
    coordinator.path_guard.allow_root(&packs).unwrap();
    let tw_opts = CodexLocalizeOptions {
        locale: i18n_pack::PackLocale::ZhTw,
        override_pack_dir: Some(packs),
        patch_config_toml: false,
        ..Default::default()
    };
    let switched = coordinator.execute_guarded_codex_localize(
        &target,
        &tw_opts,
        "tx-plugins-tw-1",
        &sig,
        &stopped,
    );
    if tw_opts.locale.is_bundled() {
        switched.unwrap();
        let mkt_tw: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&mkt_path).unwrap()).unwrap();
        let plugin_tw: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&plugin_path).unwrap()).unwrap();
        assert_eq!(mkt_tw["interface"]["displayName"], "OpenAI 內建");
        assert_eq!(plugin_tw["interface"]["displayName"], "瀏覽器");
    } else {
        let error = switched.expect_err("unsupported locale must be rejected");
        assert_eq!(error.code, workbench::ErrorCode::PreconditionFailed);
        assert!(error.message.contains(tw_opts.locale.as_str()));
        assert_eq!(
            snap_after_cn,
            snapshot_dir_sha256(&install_root, false).unwrap()
        );
    }

    // Restore brings ASAR, EXE, marketplace.json, and plugin.json back 100% byte-identical!
    coordinator
        .execute_guarded_codex_restore(&target, "tx-plugins-rst-1", &sig, &stopped)
        .unwrap();
    assert_eq!(
        orig_snap,
        snapshot_dir_sha256(&install_root, false).unwrap(),
        "Codex restore must restore bundled plugin JSON files byte-identically"
    );
    let _ = fs::remove_dir_all(base);
}
