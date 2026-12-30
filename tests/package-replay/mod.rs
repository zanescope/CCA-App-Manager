//! Shared offline matrix for the historical example and the desktop policy tests.
//! All writes are scoped to a fresh temporary copy of each verified release.
use asar_core::{file_sha256_hex, memory_replacement, open_header, AsarOverlay, AsarPatchSpec};
use electron_state::{BaselineProvenance, CodeSignatureStatus, InstallBaselineState};
use i18n_pack::{builtin_pack, PackLocale, TargetApp};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
use workbench::compatibility::RecoveryPlugin;
use workbench::{
    audit_store::AuditStore, coordinator::OperationCoordinator, path_guard::PathGuard,
    process_guard::ProcessProbe, InstallTargetFiles, SharedStateRoot,
};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub struct Isolated;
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
#[derive(Clone, Copy, PartialEq, Eq)]
enum Track {
    Fixture,
    Default,
    Configured,
}

impl Track {
    fn name(self) -> &'static str {
        match self {
            Self::Fixture => "fixture",
            Self::Default => "default",
            Self::Configured => "configured",
        }
    }
}

pub type Configure<'a> = dyn Fn(
        OperationCoordinator,
        &InstallTargetFiles,
        TargetApp,
    ) -> Result<(OperationCoordinator, RecoveryPlugin)>
    + Sync
    + 'a;

struct Projection {
    primary: AsarPatchSpec,
    secondary: Option<AsarPatchSpec>,
    comparison: Value,
}

// Plan all variants from the same immutable language layer. The example
// policy is never installed in either of the two desktop tracks.
fn project(
    target: &InstallTargetFiles,
    app: TargetApp,
    locale: PackLocale,
    track: Track,
    plugin: Option<&RecoveryPlugin>,
) -> Result<Projection> {
    let pack = builtin_pack(app, locale)?;
    assert_eq!((pack.app, pack.locale), (app, locale));
    let pack_digest = workbench::sha256_hex(&serde_json::to_vec(&pack)?);
    let path = &target.primary_asar;
    let stock = AsarOverlay::new(open_header(path)?);
    let mut secondary = None;
    let language = match app {
        TargetApp::Codex => {
            let plan =
                adapter_codex::plan_codex_for_installation(path, path, &pack, &memory_replacement)?;
            stock.apply(plan.spec)?
        }
        TargetApp::Claude => {
            let plan = adapter_claude::plan_claude_asar_files(
                path,
                target.secondary_asar.as_deref(),
                &pack,
                &memory_replacement,
            )?;
            secondary = plan.secondary_spec;
            stock.apply(plan.primary_spec)?
        }
        TargetApp::Antigravity => {
            let plan = adapter_antigravity::plan_antigravity_asar_file(
                path,
                &pack,
                workbench::BrandTitleMode::English,
                &memory_replacement,
            )?;
            stock.apply(plan.spec)?
        }
    };
    check_secondary(target.secondary_asar.is_some(), secondary.is_some())?;
    let language_header = language.view().header_sha256();
    let example = fixture_portal(&language, target, app)?;
    let control = AsarOverlay::new(language.view().clone()).apply(example)?;
    let view = language.view();
    let primary = match (track, app, plugin) {
        (Track::Fixture, _, None) => AsarOverlay::new(control.view().clone()),
        (Track::Default, _, None) => language,
        (Track::Configured, TargetApp::Codex, Some(RecoveryPlugin::Codex(assets, policy))) => {
            let portal = adapter_codex::account_portal::plan_on_view(
                view,
                policy,
                *assets,
                None,
                target.exe_path.as_deref(),
            )?;
            language.apply(portal)?
        }
        (Track::Configured, TargetApp::Claude, Some(RecoveryPlugin::Claude(config))) => {
            let portal =
                adapter_claude::portal_patch::plan_on_view(view, config, &memory_replacement)?;
            language.apply(portal.spec)?
        }
        (Track::Configured, TargetApp::Antigravity, Some(RecoveryPlugin::Antigravity(config))) => {
            let portal =
                adapter_antigravity::portal_patch::plan_on_view(view, config, &memory_replacement)?;
            language.apply(portal.spec)?
        }
        _ => return Err("missing or mismatched desktop policy".into()),
    }
    .into_spec();
    let control_header = control.view().header_sha256();
    let control = control.into_spec();
    let mut changed = Vec::new();
    let mut added = Vec::new();
    let mut control_only = Vec::new();
    let mut unchanged = 0usize;
    for (name, data) in control.replacements.iter().chain(&control.insertions) {
        match primary
            .replacements
            .get(name)
            .or_else(|| primary.insertions.get(name))
        {
            Some(actual) => {
                if data.read_bytes()? != actual.read_bytes()? {
                    changed.push(name);
                } else {
                    unchanged += 1;
                }
            }
            None if track == Track::Default => control_only.push(name),
            None => return Err(format!("missing control entry {name}").into()),
        }
    }
    for name in primary.replacements.keys().chain(primary.insertions.keys()) {
        if !control.replacements.contains_key(name) && !control.insertions.contains_key(name) {
            added.push(name);
        }
    }
    if track == Track::Configured && changed.is_empty() {
        return Err("configured portal is indistinguishable from the fixture".into());
    }
    added.sort();
    changed.sort();
    control_only.sort();
    let comparison = json!({
        "unchangedEntries":unchanged, "packDigest":pack_digest, "languageHeader":language_header, "controlHeader":control_header,
        "controlEntries":control.replacements.len() + control.insertions.len(),
        "changed":changed, "added":added, "controlOnly":control_only,
        "secondaryEntries":secondary.as_ref().map_or(0, |s|s.replacements.len()+s.insertions.len())
    });
    Ok(Projection {
        primary,
        secondary,
        comparison,
    })
}

fn fixture_portal(
    language: &AsarOverlay,
    target: &InstallTargetFiles,
    app: TargetApp,
) -> Result<AsarPatchSpec> {
    Ok(match app {
        TargetApp::Codex => {
            use adapter_codex::account_portal::*;
            let policy = AccountSidebarPolicy::fixture(23894)?.with_windows_menu();
            let assets = AccountSidebarAssets {
                main: CODEX_ACCOUNT_PORTAL_MAIN_CJS,
                preload: include_bytes!(
                    "../../crates/adapters/codex/src/account_portal/preload.js"
                ),
                route_switch: None,
            };
            plan_on_view(
                language.view(),
                &policy,
                assets,
                None,
                target.exe_path.as_deref(),
            )?
        }
        TargetApp::Claude => {
            let config = serde_json::from_value(
                json!({"brandName":"CCA-App-Manager","allowModeRelaunch":true,"websiteUrl":null,"modelEndpoint":"https://example.org/v1/models"}),
            )?;
            let portal = adapter_claude::portal_patch::plan_on_view(
                language.view(),
                &config,
                &memory_replacement,
            )?;
            portal.spec
        }
        TargetApp::Antigravity => {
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
            portal.spec
        }
    })
}

fn check_installed(
    path: &Path,
    app: TargetApp,
    track: Track,
    plugin: Option<&RecoveryPlugin>,
) -> Result<()> {
    let (installed, outdated) = match plugin {
        Some(RecoveryPlugin::Codex(assets, policy)) => {
            let p = adapter_codex::account_portal::probe_plugin_for_policy(path, *assets, policy)?;
            let (_, addon) = assets.route_switch.ok_or("missing route switch")?;
            assert!(
                open_header(path)?.read_entry_bytes(".vite/build/cca-route-switch.node")? == addon
            );
            (p.installed, p.outdated)
        }
        Some(RecoveryPlugin::Claude(config)) => {
            let p = adapter_claude::portal_patch::probe_plugin_for_config(path, config)?;
            (p.installed, p.outdated)
        }
        Some(RecoveryPlugin::Antigravity(config)) => {
            let p = adapter_antigravity::portal_patch::probe_plugin_for_config(path, config)?;
            (p.installed, p.outdated)
        }
        None => {
            let active = match app {
                TargetApp::Codex => adapter_codex::account_portal::has_account_sidebar(path)?,
                TargetApp::Claude => {
                    adapter_claude::portal_patch::inspect_claude_portal_installed(path)?
                }
                TargetApp::Antigravity => {
                    adapter_antigravity::inspect_antigravity_portal_state(path)?.0
                }
            };
            assert_eq!(active, track == Track::Fixture, "unexpected portal state");
            return Ok(());
        }
    };
    assert!(
        installed && !outdated,
        "installed policy differs from compiled policy"
    );
    Ok(())
}

fn check_secondary(has_archive: bool, has_plan: bool) -> Result<()> {
    if has_archive != has_plan {
        return Err("secondary archive and projection must be paired".into());
    }
    Ok(())
}

fn check_sidecar(path: &Path, pinned: &Option<String>) -> Result<()> {
    if &asar_core::compute_unpacked_tree_digest(path)? != pinned {
        return Err("unpacked contents changed".into());
    }
    Ok(())
}

fn check_journal(
    journal: &tx_engine::TxJournal,
    root: &str,
    tx: &str,
    app: &str,
    flavor: &str,
    action: &str,
) {
    assert!(journal.matches_identity(root, tx));
    assert!(journal.app == app && journal.flavor_id == flavor && journal.action == action);
    assert_eq!(journal.state, tx_engine::TxState::Committed);
    assert!(journal.audit_committed && journal.temp_cleaned && journal.post_commit_synced);
    assert!(!journal.is_blocking());
}

fn check_backup(
    directory: &Path,
    manifest: &electron_state::BackupSetManifest,
    target: &InstallTargetFiles,
    originals: &[(PathBuf, String)],
) -> Result<()> {
    electron_state::baseline::verify_backup_contents(directory, manifest)?;
    let managed = [
        ("primary_asar", Some(&target.primary_asar)),
        ("secondary_asar", target.secondary_asar.as_ref()),
        ("exe", target.exe_path.as_ref()),
    ];
    let count = managed.iter().filter(|(_, file)| file.is_some()).count();
    assert_eq!(manifest.files.len(), count);
    assert_eq!(manifest.last_patched_files.len(), count);
    for (role, file) in managed {
        let Some(path) = file else { continue };
        let entry = manifest
            .files
            .iter()
            .find(|e| e.role == role)
            .ok_or("missing backup role")?;
        let (_, stock) = originals
            .iter()
            .find(|(p, _)| p == path)
            .ok_or("missing original")?;
        assert_eq!(&entry.original_sha256, stock);
        assert_eq!(target.install_root.join(&entry.relative_path), *path);
        assert_eq!(
            manifest.last_patched_files.get(role),
            Some(&file_sha256_hex(path)?)
        );
    }
    Ok(())
}

struct Matrix<'a> {
    track: Track,
    flavor: &'a str,
    identity: Option<&'a Identity>,
    configure: Option<&'a Configure<'a>>,
}

impl Matrix<'_> {
    fn verify(&self, base: &Path, record: &Value, app: TargetApp) -> Result<()> {
        let source = Path::new(record["path"].as_str().ok_or("missing stock")?);
        if !source.is_absolute() || fs_guard::is_redirect(source, &fs::symlink_metadata(source)?)? {
            return Err("expected regular absolute fixture path".into());
        }
        let stock = source.canonicalize()?;
        if !stock.starts_with(base) || stock.file_name().is_none_or(|name| name != "app.asar") {
            return Err("fixture outside supplied directory".into());
        }
        let version = open_header(&stock)?
            .extract_package_version()
            .ok_or("version")?;
        assert_eq!(version, record["version"]);
        let dir = tempfile::tempdir()?;
        let temp_root = dir.path().canonicalize()?;
        let root = temp_root.join("copy");
        let resources = root.join("resources");
        fs::create_dir_all(&resources)?;
        let exe_root = stock
            .parent()
            .and_then(Path::parent)
            .ok_or("missing root")?;
        if !exe_root.starts_with(base) {
            return Err("executable outside fixture directory".into());
        }
        let exe = match app {
            TargetApp::Codex => {
                adapter_codex::find_codex_exe(exe_root).ok_or("missing Codex exe")?
            }
            TargetApp::Claude => exe_root.join("claude.exe"),
            TargetApp::Antigravity => exe_root.join("Antigravity.exe"),
        };
        if !exe.canonicalize()?.starts_with(base) {
            return Err("host outside fixture directory".into());
        }
        let host = root.join(exe.file_name().ok_or("host")?);
        copy(&exe, &host)?;
        let mut hashes = vec![(host.clone(), file_sha256_hex(&exe)?)];
        assert_eq!(file_sha256_hex(&host)?, hashes[0].1);
        let mut sidecars = Vec::new();
        for name in ["app.asar", "ion-dist.asar", "webview.asar"] {
            let src = stock.with_file_name(name);
            if !src.try_exists()? {
                assert!(record[name].is_null());
                continue;
            }
            if fs_guard::is_redirect(&src, &fs::symlink_metadata(&src)?)? {
                return Err("unexpected archive link".into());
            }
            let digest = file_sha256_hex(&src)?;
            assert_eq!(
                digest,
                record[if name == "app.asar" { "asar" } else { name }]
            );
            let path = resources.join(name);
            copy(&src, &path)?;
            assert_eq!(file_sha256_hex(&path)?, digest);
            let original_tree = asar_core::compute_unpacked_tree_digest(&src)?;
            let unpacked = src.with_file_name(format!("{name}.unpacked"));
            if unpacked.try_exists()? {
                copy(&unpacked, &resources.join(format!("{name}.unpacked")))?;
            }
            check_sidecar(&path, &original_tree)?;
            sidecars.push((path.clone(), original_tree));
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
        guard.allow_root(&temp_root)?;
        guard.register_writable_installation(target.clone())?;
        let coord = OperationCoordinator::new(
            SharedStateRoot::with_base_dir(temp_root.join("state")),
            guard,
            AuditStore::open(temp_root.join("audit.jsonl")),
            self.flavor,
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
        let (coord, plugin) = match self.configure {
            Some(build) => {
                let (coord, plugin) = build(coord, &target, app)?;
                (coord, Some(plugin))
            }
            None => (coord, None),
        };
        let (root_id, state) = coord.shared_state.install_dir_for(&target.install_root)?;
        let backups = coord.shared_state.backups_dir_for(&state);
        for locale in [PackLocale::ZhCn, PackLocale::ZhTw, PackLocale::ZhHk] {
            let Projection {
                primary: spec,
                secondary,
                comparison,
            } = project(&target, app, locale, self.track, plugin.as_ref())?;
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
            let patch_id = tx_engine::next_tx_id("matrix");
            let patch = coord.execute_guarded_archives(
                &target,
                &spec,
                secondary.as_ref(),
                &[],
                &patch_id,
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
            check_journal(
                &patch.journal,
                &root_id,
                &patch_id,
                app.as_str(),
                self.flavor,
                "localize",
            );
            assert_eq!(patch.tx_id, patch_id);
            assert_eq!(
                patch.replaced_count,
                spec.replacements.len() + secondary.as_ref().map_or(0, |s| s.replacements.len())
            );
            assert_eq!(
                patch.inserted_count,
                spec.insertions.len() + secondary.as_ref().map_or(0, |s| s.insertions.len())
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
            check_backup(&backups, &stored, &target, &hashes)?;
            for (path, tree) in &sidecars {
                check_sidecar(path, tree)?;
            }
            if let Some((webview, expected)) =
                hashes.iter().find(|(p, _)| p.ends_with("webview.asar"))
            {
                assert_eq!(&file_sha256_hex(webview)?, expected);
            }
            let mut secondary_header = None;
            for (path, layer, header) in projections {
                let archive = open_header(path)?;
                if path != &target.primary_asar {
                    archive.verify_integrity()?;
                    secondary_header = Some(archive.header_sha256());
                }
                assert_eq!(archive.header_sha256(), header);
                for (entry, bytes) in layer.replacements.iter().chain(&layer.insertions) {
                    let planned = bytes.read_bytes()?;
                    let installed = archive.read_entry_bytes(entry)?;
                    assert!(planned == installed, "projection mismatch for {entry}");
                }
            }
            let patched = open_header(&target.primary_asar)?;
            patched.verify_integrity()?;
            check_installed(&target.primary_asar, app, self.track, plugin.as_ref())?;
            let projected = patched.header_sha256();
            assert_eq!(patch.new_primary_header_sha256, projected);
            match self.track {
                Track::Default => assert_eq!(projected, comparison["languageHeader"]),
                Track::Fixture => assert_eq!(projected, comparison["controlHeader"]),
                Track::Configured => assert_ne!(projected, comparison["controlHeader"]),
            }
            assert_ne!(file_sha256_hex(&target.primary_asar)?, record["asar"]);
            if app == TargetApp::Antigravity {
                assert_eq!(
                    adapter_antigravity::inspect_antigravity_portal_state(&target.primary_asar)?,
                    (self.track != Track::Default, true)
                );
                assert_eq!(file_sha256_hex(&host)?, hashes[0].1);
            } else {
                for path in
                    std::iter::once(&target.primary_asar).chain(target.secondary_asar.iter())
                {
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
            let restore_id = tx_engine::next_tx_id("restore");
            let restored = coord.execute_guarded_restore(
                &target,
                &[],
                &restore_id,
                verifier.as_ref(),
                &Isolated,
            )?;
            check_journal(
                &restored,
                &root_id,
                &restore_id,
                app.as_str(),
                self.flavor,
                "restore",
            );
            for (path, tree) in &sidecars {
                check_sidecar(path, tree)?;
            }
            for (path, hash) in &hashes {
                assert_eq!(&file_sha256_hex(path)?, hash);
            }
            assert_eq!(
                asar_core::compute_unpacked_tree_digest(&stock)?,
                asar_core::compute_unpacked_tree_digest(&target.primary_asar)?
            );
            let mut row = json!({
                "baseline":"VerifiedOfficialBaseline",
                "app":app.as_str(), "version":version, "locale":locale.as_str(),
                "track":self.track.name(), "entries":content, "backup":stored.baseline_provenance,
                "schema":stored.schema_version, "header":projected, "restored":record["asar"],
                "exe":hashes[0].1, "policyChecked":self.track != Track::Fixture,
                "portalInstalled":self.track != Track::Default,
            });
            row["secondaryHeader"] = json!(secondary_header);
            row["backupChecked"] = true.into();
            row["restoreChecked"] = true.into();
            if let Some(id) = self.identity {
                row["runId"] = json!(id.run_id);
                row["policyDigest"] = json!(id.policy_digest);
            }
            for part in ["ion-dist.asar", "webview.asar"] {
                if !record[part].is_null() {
                    row[part] = record[part].clone();
                }
            }
            row.as_object_mut()
                .unwrap()
                .extend(comparison.as_object().unwrap().clone());
            println!("\n{row}");
        }
        Ok(())
    }

    fn verify_all(&self, base: &Path, filter: Option<&str>) -> Result<()> {
        let mut inputs = Vec::new();
        let mut versions = BTreeSet::new();
        for item in fs::read_dir(base)? {
            let path = item?.path();
            if !path
                .file_name()
                .and_then(|v| v.to_str())
                .is_some_and(|name| name.ends_with(".result.json"))
            {
                continue;
            }
            let meta = fs::symlink_metadata(&path)?;
            if !meta.is_file() || fs_guard::is_redirect(&path, &meta)? || meta.len() > 1024 * 1024 {
                return Err("invalid fixture index".into());
            }
            let record: Value = serde_json::from_slice(&fs::read(path)?)?;
            let app = match record["app"].as_str() {
                Some("claude") => TargetApp::Claude,
                Some("codex") => TargetApp::Codex,
                Some("antigravity") => TargetApp::Antigravity,
                _ => return Err("invalid client".into()),
            };
            if filter.is_some_and(|name| name != app.as_str()) {
                continue;
            }
            let version = record["version"].as_str().ok_or("version")?;
            if version.is_empty()
                || version.trim() != version
                || version.chars().any(char::is_control)
            {
                return Err("invalid version".into());
            }
            assert!(versions.insert((app.as_str(), version.to_string())));
            inputs.push((app, record));
        }
        for app in ["codex", "claude", "antigravity"] {
            if filter.is_none_or(|name| name == app) {
                assert_eq!(versions.iter().filter(|(name, _)| *name == app).count(), 5);
            }
        }
        assert!(!versions.is_empty());
        for (app, record) in inputs {
            self.verify(base, &record, app)?;
        }
        Ok(())
    }
}

pub struct Identity {
    pub run_id: String,
    pub policy_digest: String,
}

pub fn run(
    input: &Path,
    filter: Option<&str>,
    mode: &str,
    flavor: &str,
    identity: Option<&Identity>,
    configure: Option<&Configure<'_>>,
) -> Result<()> {
    let track = match (mode, configure.is_some()) {
        ("default", false) => Track::Default,
        ("configured", true) => Track::Configured,
        ("fixture", false) => Track::Fixture,
        _ => return Err("invalid replay track or missing policy resolver".into()),
    };
    if filter.is_some_and(|v| !matches!(v, "codex" | "claude" | "antigravity")) {
        return Err("invalid client".into());
    }
    if (track == Track::Fixture) == identity.is_some() {
        return Err("desktop replay requires a run identity".into());
    }
    let matrix = Matrix {
        track,
        identity,
        flavor,
        configure,
    };
    let base = input.canonicalize()?;
    std::thread::scope(|scope| -> Result<()> {
        std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn_scoped(scope, || {
                matrix.verify_all(&base, filter).map_err(|e| e.to_string())
            })?
            .join()
            .map_err(|_| "matrix failed")??;
        Ok(())
    })
}

#[cfg(test)]
mod replay_boundary {
    use super::*;

    #[test]
    fn companion_sidecar_mutation_is_not_a_clean_restore() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["ion-dist.asar", "webview.asar"] {
            let path = dir.path().join(name);
            let sidecar = path.with_file_name(format!("{name}.unpacked"));
            fs::create_dir(&sidecar).unwrap();
            let leaf = sidecar.join("binding.node");
            fs::write(&leaf, b"before").unwrap();
            let pinned = asar_core::compute_unpacked_tree_digest(&path).unwrap();
            assert!(pinned.is_some());
            check_sidecar(&path, &pinned).unwrap();
            fs::write(&leaf, b"mutated").unwrap();
            assert!(check_sidecar(&path, &pinned).is_err());
            assert_eq!(fs::read(&leaf).unwrap(), b"mutated");
        }
    }

    #[test]
    fn missing_or_unexpected_secondary_plan_fails_before_publication() {
        assert!(check_secondary(true, false).is_err());
        assert!(check_secondary(false, true).is_err());
        check_secondary(false, false).unwrap();
        check_secondary(true, true).unwrap();
    }
}
