//! Windows release benchmark for the three production installation scan paths.
//! Run with `cargo run --release -p workbench --example scan_profile`. Stdout
//! contains end-to-end samples. Stderr reports separately measured component
//! costs for one 16 MiB Codex target after the timed samples have completed.
#[cfg(windows)]
mod windows {
    use asar_core::fixture::{build_synthetic_electron_exe, AsarFixtureBuilder};
    use electron_state::{
        CodeSignatureStatus, ConservativeDefaultSignatureVerifier, PlatformSignatureVerifier,
        SignatureVerifier,
    };
    use std::{
        env, fs,
        path::{Path, PathBuf},
        process::Command,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        time::Instant,
    };
    use workbench::{
        audit_store::AuditStore,
        coordinator::OperationCoordinator,
        path_guard::PathGuard,
        process_guard::ProcessProbe,
        scan::{scan_all_apps, scan_all_apps_with_preview},
        SharedStateRoot, SignatureVerifierRegistry,
    };
    type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

    struct PlatformProbe(AtomicUsize);
    impl SignatureVerifier for PlatformProbe {
        fn verify_installation(&self, root: &Path, exe: Option<&Path>) -> CodeSignatureStatus {
            self.0.fetch_add(1, Ordering::Relaxed);
            PlatformSignatureVerifier::for_openai_codex().verify_installation(root, exe)
        }
        // The fixture is an unsigned portable install with no Store provenance.
        // No real Store package is consulted for this benchmark.
    }
    struct NoProcesses;
    impl ProcessProbe for NoProcesses {
        fn list_active_process_names(&self) -> std::result::Result<Vec<String>, String> {
            Ok(vec![])
        }
    }
    fn coordinator(root: &Path, signer: Arc<PlatformProbe>) -> Result<OperationCoordinator> {
        let guard = PathGuard::empty();
        guard.allow_root(root)?;
        Ok(OperationCoordinator::new(
            SharedStateRoot::with_base_dir(root.join("state")),
            guard,
            AuditStore::open(root.join("audit.jsonl")),
            "bench",
        )
        .with_codex_config_path(root.join("codex/config.toml"))
        .with_signature_verifiers(
            SignatureVerifierRegistry::production().with_verifier_override("codex", signer),
        ))
    }
    fn layouts(root: &Path) -> [(&'static str, PathBuf, &'static str); 3] {
        [
            ("codex", root.join("codex/zh-cn-patched"), "Codex.exe"),
            (
                "claude",
                root.join("local/AnthropicClaude/app-1.0.0"),
                "Claude.exe",
            ),
            (
                "antigravity",
                root.join("local/Programs/Antigravity"),
                "Antigravity.exe",
            ),
        ]
    }
    fn verify(report: &workbench::scan::AllAppsScanReport, expected: bool) {
        assert!(report.codex.detected && report.claude.detected && report.antigravity.detected);
        assert_eq!(
            [
                report.codex.has_backup,
                report.claude.has_backup,
                report.antigravity.has_backup
            ],
            [expected; 3],
            "{report:?}"
        );
    }
    fn worker(root: &Path) -> Result<()> {
        if fs::read_dir(root)?.next().is_some() {
            return Err("scan benchmark requires an empty fixture directory".into());
        }
        let signer = Arc::new(PlatformProbe(AtomicUsize::new(0)));
        let mut rows = vec![];
        for (app, dir, exe) in layouts(root) {
            fs::create_dir_all(dir.join("resources"))?;
            let mut data = AsarFixtureBuilder::new();
            data.with_package_version(app, "1.0.0")
                .add_file("static.bin", vec![0x42; 16 * 1024 * 1024]);
            let sha = data.write_to_disk(&dir.join("resources/app.asar"))?;
            fs::write(
                dir.join(exe),
                build_synthetic_electron_exe(&[("app.asar", &sha)]),
            )?;
        }
        for path in ["no_backup", "active_backup", "manual_refresh"] {
            if path == "active_backup" {
                let setup = coordinator(root, signer.clone())?;
                verify(&scan_all_apps(&setup, false)?, false);
                for (app, dir, _) in layouts(root) {
                    setup.execute_guarded_versioned_backup(
                        app,
                        &dir.join("resources/app.asar"),
                        &ConservativeDefaultSignatureVerifier,
                        &NoProcesses,
                    )?;
                }
            }
            for _ in 0..5 {
                let session = coordinator(root, signer.clone())?;
                if path == "manual_refresh" {
                    verify(&scan_all_apps(&session, false)?, true);
                }
                let before = signer.0.load(Ordering::Relaxed);
                let start = Instant::now();
                let mut first_report = None;
                let report =
                    scan_all_apps_with_preview(&session, path == "manual_refresh", |discovery| {
                        first_report = Some(start.elapsed().as_micros());
                        verify(discovery, false);
                    })?;
                let micros = start.elapsed().as_micros();
                verify(&report, path != "no_backup");
                rows.push(serde_json::json!({"path":path,"elapsed_us":micros,"first_report_us":first_report.unwrap(),"codex_signature_calls":signer.0.load(Ordering::Relaxed)-before}));
            }
        }
        println!("{}", serde_json::to_string_pretty(&rows)?);
        let session = coordinator(root, signer.clone())?;
        let (_, dir, exe) = &layouts(root)[0];
        let asar = dir.join("resources/app.asar");
        let (_, state) = session.shared_state.install_dir_for(dir)?;
        let backups = session.shared_state.backups_dir_for(&state);
        let manifest =
            electron_state::load_active_backup(&backups)?.ok_or("missing active backup")?;
        let mut components = Vec::new();
        for _ in 0..3 {
            let start = Instant::now();
            asar_core::file_sha256_hex(&asar)?;
            let file_hash_us = start.elapsed().as_micros();
            let start = Instant::now();
            asar_core::parse_asar_file(&asar)?;
            let packed_integrity_us = start.elapsed().as_micros();
            let start = Instant::now();
            electron_state::baseline::verify_backup_contents(&backups, &manifest)?;
            let backup_us = start.elapsed().as_micros();
            let start = Instant::now();
            signer.verify_installation(dir, Some(&dir.join(exe)));
            let signature_us = start.elapsed().as_micros();
            components.push(serde_json::json!({ "file_hash_us":file_hash_us, "packed_integrity_us":packed_integrity_us, "backup_us":backup_us, "authenticode_us":signature_us }));
        }
        eprintln!("{}", serde_json::to_string_pretty(&components)?);
        Ok(())
    }
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    pub fn run() -> Result<()> {
        if let Some(root) = env::args_os().nth(1) {
            return worker(Path::new(&root));
        }
        let path = env::temp_dir().join(format!(
            "cca-scan-bench-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_micros()
        ));
        fs::create_dir(&path)?;
        let root = Scratch(path);
        let status = Command::new(env::current_exe()?)
            .arg(&root.0)
            .env("LOCALAPPDATA", root.0.join("local"))
            .env("APPDATA", root.0.join("roaming"))
            .status()?;
        if !status.success() {
            return Err(format!("scan benchmark worker: {status}").into());
        }
        Ok(())
    }
}
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    windows::run()
}
#[cfg(not(windows))]
fn main() {
    eprintln!("The scan profile uses Windows installation layouts and Authenticode.");
}
