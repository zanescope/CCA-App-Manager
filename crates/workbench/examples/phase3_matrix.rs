//! Offline, non-launching acceptance against extracted Windows fixtures.
//! cargo run -p workbench --locked --release --features traditional --example phase3_matrix -- <directory>
//! One <name>.result.json per release (app, version, path, asar, and
//! webview.asar / ion-dist.asar digests). All writes go to a fresh copy.
use asar_core::{file_sha256_hex, memory_replacement, open_header, AsarOverlay, AsarPatchSpec};
use electron_state::{BaselineProvenance, CodeSignatureStatus, InstallBaselineState};
use i18n_pack::{builtin_pack, PackLocale, TargetApp};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
use workbench::{
    audit_store::AuditStore, coordinator::OperationCoordinator, path_guard::PathGuard,
    process_guard::ProcessProbe, InstallTargetFiles, SharedStateRoot,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
struct Isolated;
impl ProcessProbe for Isolated {
    fn list_active_process_names(&self) -> std::result::Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}

fn copy(src: &Path, dst: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(src)?;
    if fs_guard::is_redirect(src, &meta)? {
        return Err("unexpected fixture link".into());
    }
    if meta.is_dir() {
        fs::create_dir(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy(&entry.path(), &dst.join(entry.file_name()))?;
        }
    } else if meta.is_file() {
        fs::copy(src, dst)?;
    } else {
        return Err("unexpected fixture member".into());
    }
    Ok(())
}
fn project(
    target: &InstallTargetFiles,
    app: TargetApp,
    locale: PackLocale,
) -> Result<(AsarPatchSpec, Option<AsarPatchSpec>)> {
    let pack = builtin_pack(app, locale)?;
    let path = &target.primary_asar;
    let stock = AsarOverlay::new(open_header(path)?);
    let mut secondary = None;
    let combined = match app {
        TargetApp::Codex => {
            use adapter_codex::account_portal::*;
            let plan =
                adapter_codex::plan_codex_for_installation(path, path, &pack, &memory_replacement)?;
            let language = stock.apply(plan.spec)?;
            let policy = AccountSidebarPolicy::fixture(23894)?.with_windows_menu();
            let assets = AccountSidebarAssets {
                main: CODEX_ACCOUNT_PORTAL_MAIN_CJS,
                preload: include_bytes!("../../adapters/codex/src/account_portal/preload.js"),
                route_switch: None,
            };
            let portal = plan_on_view(
                language.view(),
                &policy,
                assets,
                None,
                target.exe_path.as_deref(),
            )?;
            language.apply(portal)?
        }
        TargetApp::Claude => {
            let plan = adapter_claude::plan_claude_asar_files(
                path,
                target.secondary_asar.as_deref(),
                &pack,
                &memory_replacement,
            )?;
            secondary = plan.secondary_spec;
            let language = stock.apply(plan.primary_spec)?;
            let config = serde_json::from_value(
                json!({"brandName":"CCA-App-Manager","allowModeRelaunch":true,"websiteUrl":null,"modelEndpoint":"https://example.org/v1/models"}),
            )?;
            let portal = adapter_claude::portal_patch::plan_on_view(
                language.view(),
                &config,
                &memory_replacement,
            )?;
            language.apply(portal.spec)?
        }
        TargetApp::Antigravity => {
            let plan = adapter_antigravity::plan_antigravity_asar_file(
                path,
                &pack,
                workbench::BrandTitleMode::English,
                &memory_replacement,
            )?;
            let language = stock.apply(plan.spec)?;
            let config = adapter_antigravity::AntigravityPortalConfig {
                brand_name: "CCA-App-Manager".into(),
                model_endpoint: None,
                validation_protocol: None,
                allow_custom_endpoints: false,
                route_state_path: target
                    .install_root
                    .join("fixture.json")
                    .display()
                    .to_string(),
                balance_endpoint_url: None,
                balance_helper: None,
                website_url: None,
                allow_route_switch: true,
                badge_icon_data_url: None,
                theme_accent: None,
                actions: vec![],
            };
            let portal = adapter_antigravity::portal_patch::plan_on_view(
                language.view(),
                &config,
                &memory_replacement,
            )?;
            language.apply(portal.spec)?
        }
    };
    Ok((combined.into_spec(), secondary))
}

fn verify(base: &Path, record: &Value, app: TargetApp) -> Result<()> {
    let stock = PathBuf::from(record["path"].as_str().ok_or("missing stock")?).canonicalize()?;
    if !stock.starts_with(base) || stock.file_name().is_none_or(|name| name != "app.asar") {
        return Err("fixture outside supplied directory".into());
    }
    let version = open_header(&stock)?
        .extract_package_version()
        .ok_or("version")?;
    assert_eq!(version, record["version"]);
    let dir = tempfile::tempdir_in(base)?;
    let root = dir.path().join("copy");
    let resources = root.join("resources");
    fs::create_dir_all(&resources)?;
    let exe_root = stock
        .parent()
        .and_then(Path::parent)
        .ok_or("missing root")?;
    let exe = match app {
        TargetApp::Codex => adapter_codex::find_codex_exe(exe_root).ok_or("missing Codex exe")?,
        TargetApp::Claude => exe_root.join("claude.exe"),
        TargetApp::Antigravity => exe_root.join("Antigravity.exe"),
    };
    let host = root.join(exe.file_name().ok_or("host")?);
    copy(&exe, &host)?;
    let mut hashes = vec![(host.clone(), file_sha256_hex(&exe)?)];
    for name in ["app.asar", "ion-dist.asar", "webview.asar"] {
        let src = stock.with_file_name(name);
        if !src.exists() {
            assert!(record[name].is_null());
            continue;
        }
        let digest = file_sha256_hex(&src)?;
        assert_eq!(
            digest,
            record[if name == "app.asar" { "asar" } else { name }]
        );
        let path = resources.join(name);
        copy(&src, &path)?;
        let unpacked = src.with_file_name(format!("{name}.unpacked"));
        if unpacked.exists() {
            copy(&unpacked, &resources.join(format!("{name}.unpacked")))?;
        }
        hashes.push((path, digest));
    }
    let secondary = resources.join("ion-dist.asar");
    let target = InstallTargetFiles {
        app: app.as_str().into(),
        install_root: root,
        primary_asar: resources.join("app.asar"),
        secondary_asar: secondary.exists().then_some(secondary),
        exe_path: (app != TargetApp::Antigravity).then_some(host.clone()),
        explicit_app_version: None,
    };
    let guard = PathGuard::empty();
    guard.allow_root(dir.path())?;
    guard.register_writable_installation(target.clone())?;
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(dir.path().join("state")),
        guard,
        AuditStore::open(dir.path().join("audit.jsonl")),
        "fixture",
    )
    .with_signature_verifiers(workbench::SignatureVerifierRegistry::production());
    let verifier = coord.signature_verifier_for(app.as_str());
    let started = std::time::Instant::now();
    let baseline = coord
        .inspect_baseline(&target, verifier.as_ref())
        .map_err(|error| {
            format!(
                "{} {version} baseline after {}ms: {error}",
                app.as_str(),
                started.elapsed().as_millis()
            )
        })?;
    eprintln!(
        "checking {} {} {:?} {}",
        app.as_str(),
        version,
        baseline.state,
        baseline.detail
    );
    if baseline.state != InstallBaselineState::VerifiedOfficialBaseline
        || !matches!(
            baseline.signature_status,
            CodeSignatureStatus::VerifiedOfficial { .. }
        )
    {
        return Err(format!(
            "{} {version} requires an official baseline, got {:?} after {}ms",
            app.as_str(),
            baseline.signature_status,
            started.elapsed().as_millis()
        )
        .into());
    }
    let (root_id, state) = coord.shared_state.install_dir_for(&target.install_root)?;
    let backups = coord.shared_state.backups_dir_for(&state);
    for locale in [PackLocale::ZhCn, PackLocale::ZhTw, PackLocale::ZhHk] {
        let (spec, secondary) = project(&target, app, locale)?;
        let content = spec.replacements.len() + spec.insertions.len();
        assert!(content > 0);
        // Capture each final virtual archive before the coordinator rebinds
        // the sources. A successful restore alone cannot prove the installed
        // JavaScript and header matched the actual projection.
        let mut projections = Vec::new();
        for (path, layer) in std::iter::once((&target.primary_asar, &spec))
            .chain(target.secondary_asar.iter().zip(secondary.iter()))
        {
            let view = AsarOverlay::new(open_header(path)?).apply(layer.clone())?;
            projections.push((path, layer, view.view().header_sha256()));
        }
        let patch = coord.execute_guarded_archives(
            &target,
            &spec,
            secondary.as_ref(),
            &[],
            &tx_engine::next_tx_id("matrix"),
            "offline fixture",
            verifier.as_ref(),
            &Isolated,
        )?;
        assert_eq!(
            patch.baseline_state_before,
            InstallBaselineState::VerifiedOfficialBaseline
        );
        assert_eq!(
            patch.baseline_provenance,
            BaselineProvenance::VerifiedOfficialBaseline
        );
        let stored =
            electron_state::load_active_backup(&backups)?.ok_or("missing committed backup")?;
        assert_eq!(stored.schema_version, 1);
        assert_eq!(stored.root_id, root_id);
        assert_eq!(stored.app, app.as_str());
        assert_eq!(stored.app_version, version);
        assert_eq!(stored.backup_id, patch.backup_id);
        assert!(!stored.archived);
        assert_eq!(stored.baseline_provenance, patch.baseline_provenance);
        assert_eq!(stored.signature_status, baseline.signature_status);
        if app == TargetApp::Antigravity {
            assert!(stored.files.iter().all(|f| f.role != "exe"));
        }
        for (path, layer, header) in projections {
            let archive = open_header(path)?;
            assert_eq!(archive.header_sha256(), header);
            for (entry, bytes) in layer.replacements.iter().chain(&layer.insertions) {
                let planned = bytes.read_bytes()?;
                let installed = archive.read_entry_bytes(entry)?;
                assert!(planned == installed, "projection mismatch for {entry}");
            }
        }
        let patched = open_header(&target.primary_asar)?;
        patched.verify_integrity()?;
        let projected = patched.header_sha256();
        assert_ne!(file_sha256_hex(&target.primary_asar)?, record["asar"]);
        if app == TargetApp::Antigravity {
            assert_eq!(
                adapter_antigravity::inspect_antigravity_portal_state(&target.primary_asar)?,
                (true, true)
            );
            assert_eq!(file_sha256_hex(&host)?, hashes[0].1);
        } else {
            for path in std::iter::once(&target.primary_asar).chain(target.secondary_asar.iter()) {
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or("invalid file")?;
                assert_eq!(
                    asar_core::integrity::read_embedded_asar_hash_file(&host, name)?,
                    open_header(path)?.header_sha256()
                );
            }
        }
        coord.execute_guarded_restore(
            &target,
            &[],
            &tx_engine::next_tx_id("restore"),
            verifier.as_ref(),
            &Isolated,
        )?;
        for (path, hash) in &hashes {
            assert_eq!(&file_sha256_hex(path)?, hash);
        }
        assert_eq!(
            asar_core::compute_unpacked_tree_digest(&stock)?,
            asar_core::compute_unpacked_tree_digest(&target.primary_asar)?
        );
        println!(
            "{}",
            json!({"app":app.as_str(),"version":version,"locale":locale.as_str(),"entries":content,"backup":stored.baseline_provenance,"schema":stored.schema_version,"header":projected,"restored":record["asar"],"exe":hashes[0].1})
        );
    }
    Ok(())
}

fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let base = PathBuf::from(args.next().ok_or("fixture directory required")?).canonicalize()?;
    let filter = args.next();
    let mut versions = BTreeSet::new();
    for item in fs::read_dir(&base)? {
        let path = item?.path();
        if !path
            .file_name()
            .and_then(|v| v.to_str())
            .is_some_and(|name| name.ends_with(".result.json"))
        {
            continue;
        }
        let record: Value = serde_json::from_slice(&fs::read(path)?)?;
        let app = match record["app"].as_str() {
            Some("claude") => TargetApp::Claude,
            Some("codex") => TargetApp::Codex,
            Some("antigravity") => TargetApp::Antigravity,
            _ => return Err("invalid client".into()),
        };
        if filter.as_ref().is_some_and(|name| name != app.as_str()) {
            continue;
        }
        assert!(versions.insert((
            app.as_str(),
            record["version"].as_str().ok_or("version")?.to_string()
        )));
        verify(&base, &record, app)?;
    }
    for app in ["codex", "claude", "antigravity"] {
        if filter.as_ref().is_none_or(|name| name == app) {
            assert_eq!(versions.iter().filter(|(name, _)| *name == app).count(), 5);
        }
    }
    assert!(!versions.is_empty());
    Ok(())
}
fn main() -> Result<()> {
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(|| run().map_err(|error| error.to_string()))?
        .join()
        .map_err(|_| "matrix failed")??;
    Ok(())
}
