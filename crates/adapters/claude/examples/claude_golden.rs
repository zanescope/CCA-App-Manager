//! Local, offline comparison of the old and new Claude planners. The input
//! must be an isolated fixture, never the user's running installation.
//! CLAUDE_GOLDEN_MODE=shadow: compare 19.9903.1 with the frozen pre-AST assembly.
//! CLAUDE_GOLDEN_MODE=matrix: validate a full Windows fixture with all locales.
//! cargo run --release --locked -p adapter-claude --features i18n-pack/traditional --example claude_golden -- <resources> <new-output> [<reference>]
use adapter_claude::{plan_claude_asar_files, plan_claude_portal_file, ClaudePortalConfig};
use asar_core::{open_header, sha256_hex, AsarPatchSpec};
use i18n_pack::{builtin_pack, PackLocale, TargetApp};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

fn measure(
    source: &Path,
    spec: &AsarPatchSpec,
    dir: &Path,
    baseline: Option<&Path>,
    name: &str,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let parsed = open_header(source)?;
    let mut scripts = BTreeMap::new();
    for (key, output) in spec.replacements.iter().chain(&spec.insertions) {
        if !key.ends_with(".js")
            && !key.ends_with(".mjs")
            && !key.ends_with(".cjs")
            && !key.ends_with(".html")
        {
            continue;
        }
        let bytes = output.read_bytes()?;
        let file = format!("{name}-{}.js", sha256_hex(key.as_bytes()));
        fs::write(dir.join(&file), &bytes)?;
        if let Some(reference) = baseline {
            if fs::read(reference.join(&file))? != bytes {
                return Err(format!("byte difference in {name}: {key}").into());
            }
        }
        scripts.insert(key, sha256_hex(&bytes));
    }
    let stage = dir.join(format!("{name}.staged"));
    let updated = asar_core::patch_asar_to_staged_file(&parsed, spec, &stage)?;
    let label = source
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("file name")?;
    let original = parsed.header_sha256();
    // PE and macOS metadata controls exercise the binary integrity writers.
    // These are synthetic controls, never substituted for a real installer.
    let mut pe = asar_core::fixture::build_synthetic_electron_exe(&[(label, &original)]);
    asar_core::sync_embedded_asar_hash_bytes(&mut pe, label, &updated.header_sha256)?;
    assert_eq!(
        asar_core::read_embedded_asar_hash_bytes(&pe, label)?,
        updated.header_sha256
    );
    let plist_name = format!("Resources/{label}");
    let plist =
        asar_core::fixture::build_binary_info_plist("fixture.claude", &[(&plist_name, &original)]);
    let (info, entries) = asar_core::sync_macos_plist_bytes_asar_integrity(
        &plist,
        &BTreeMap::from([(plist_name, updated.header_sha256.clone())]),
    )?;
    let framework = asar_core::compute_macos_integrity_dictionary_digest(&entries);
    let result = serde_json::json!({"source":parsed.archive_sha256()?,"sourceHeader":original,"scripts":scripts,
        "header":updated.header_sha256,"archive":updated.archive_sha256,
        "fixturePe":sha256_hex(&pe),"fixturePlist":sha256_hex(&info),"framework":framework});
    fs::remove_file(stage)?;
    fs::write(
        dir.join(format!("{name}.json")),
        serde_json::to_vec_pretty(&result)?,
    )?;
    if let Some(reference) = baseline {
        let previous: serde_json::Value =
            serde_json::from_slice(&fs::read(reference.join(format!("{name}.json")))?)?;
        if previous != result {
            return Err(format!("archive or integrity mismatch: {name}").into());
        }
    }
    eprintln!(
        "{name}: {} scripts, {}",
        scripts.len(),
        updated.header_sha256
    );
    Ok(result)
}

fn main() -> Result<(), String> {
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(|| compare().map_err(|error| error.to_string()))
        .map_err(|e| e.to_string())?
        .join()
        .map_err(|_| "Golden comparison worker failed".to_owned())?
}
fn compare() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let source = args
        .next()
        .ok_or("resources directory required")?
        .canonicalize()?;
    let out = args.next().ok_or("output directory required")?;
    let baseline = args.next();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()?;
    if !source.starts_with(repo.join("target"))
        && !source.starts_with(repo.join(".git/phase3-matrix"))
    {
        return Err("Use a disposable workspace fixture only".into());
    }
    if out.exists() {
        return Err("output already exists".into());
    }
    fs::create_dir_all(&out)?;
    let app = source.join("app.asar");
    let ion = source.join("ion-dist.asar");
    let paired = ion.is_file().then_some(ion.as_path());
    let check = baseline.as_deref();
    let sink = asar_core::spooled_replacements(&out);
    let mode = std::env::var("CLAUDE_GOLDEN_MODE").unwrap_or_else(|_| "all".into());
    if mode != "language" {
        let config: ClaudePortalConfig = serde_json::from_value(serde_json::json!({
            "brandName":"Fixture", "allowModeRelaunch":true, "websiteUrl":null, "modelEndpoint":"https://example.org/v1/models"
        }))?;
        if mode == "matrix" {
            return matrix(&app, &ion, &out, &config);
        }
        let plan = plan_claude_portal_file(&app, &config, &sink)?;
        measure(&app, &plan.spec, &out, check, "portal")?;
        if mode == "shadow" {
            shadow(&app, &plan.spec, &out, "portal")?;
        }
    }
    if mode != "portal" {
        let locale = match mode.as_str() {
            "hk" => PackLocale::ZhHk,
            "tw" => PackLocale::ZhTw,
            _ => PackLocale::ZhCn,
        };
        let pack = builtin_pack(TargetApp::Claude, locale)?;
        let plan = plan_claude_asar_files(&app, paired, &pack, &sink)?;
        measure(&app, &plan.primary_spec, &out, check, "app")?;
        if mode == "shadow" {
            shadow(&app, &plan.primary_spec, &out, "app")?;
        }
        if let (Some(path), Some(spec)) = (paired, plan.secondary_spec) {
            measure(path, &spec, &out, check, "ion")?;
            if mode == "shadow" {
                shadow(path, &spec, &out, "ion")?;
            }
        }
    }
    Ok(())
}

fn matrix(
    app: &Path,
    ion: &Path,
    out: &Path,
    config: &ClaudePortalConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    use adapter_claude::portal_patch::{plan_on_view, reapply_on_view};
    use asar_core::{
        file_sha256_hex, read_embedded_asar_hash_bytes, sync_embedded_asar_hash_bytes, AsarOverlay,
    };
    let sink = asar_core::spooled_replacements(out);
    let root = app
        .parent()
        .and_then(Path::parent)
        .ok_or("invalid fixture")?;
    let stock = open_header(app)?;
    let renderer = open_header(ion)?;
    let exe = root.join("claude.exe");
    let version = stock
        .extract_package_version()
        .ok_or("missing app version")?;
    let row: serde_json::Value = serde_json::from_slice(&fs::read(
        root.with_file_name(format!("claude-desktop-{version}.result.json")),
    )?)?;
    let app_hash = file_sha256_hex(app)?;
    let ion_hash = file_sha256_hex(ion)?;
    let exe_hash = file_sha256_hex(&exe)?;
    assert_eq!(row["version"], version);
    assert_eq!(row["asar"], app_hash);
    assert_eq!(row["ion-dist.asar"], ion_hash);
    let app_header = stock.header_sha256();
    let ion_header = renderer.header_sha256();
    let portal = plan_on_view(&stock, config, &sink)?;
    let reasons = portal.analysis_degradations;
    let portal_only = AsarOverlay::new(stock.clone()).apply(portal.spec)?;
    let portal_header = portal_only.view().header_sha256();
    assert_ne!(portal_header, app_header);
    let again = plan_on_view(portal_only.view(), config, &sink)?;
    assert!(again.already_up_to_date && again.spec.is_empty());
    eprintln!("portal {version} {portal_header} {reasons:?}");
    let mut live = portal_only.view().clone();
    for locale in PackLocale::bundled() {
        let pack = builtin_pack(TargetApp::Claude, *locale)?;
        let plan = plan_claude_asar_files(app, Some(ion), &pack, &sink)?;
        let script_hashes = |spec: &AsarPatchSpec| -> asar_core::Result<BTreeMap<String, String>> {
            spec.replacements
                .iter()
                .chain(spec.insertions.iter())
                .filter(|(k, _)| {
                    k.ends_with(".js")
                        || k.ends_with(".mjs")
                        || k.ends_with(".cjs")
                        || k.ends_with(".html")
                })
                .map(|(path, body)| Ok((path.clone(), sha256_hex(&body.read_bytes()?))))
                .collect()
        };
        let ion_spec = plan.secondary_spec.ok_or("secondary ASAR not localized")?;
        let ion_scripts = script_hashes(&ion_spec)?;
        let secondary = AsarOverlay::new(renderer.clone()).apply(ion_spec)?;
        let ion_local = secondary.view().header_sha256();
        let language = AsarOverlay::new(stock.clone()).apply(plan.primary_spec)?;
        let localized = language.view().header_sha256();
        assert_ne!(localized, app_header);
        assert_ne!(ion_local, ion_header);
        let after_live = reapply_on_view(&live, language.view(), &sink)?;
        let after_language = plan_on_view(language.view(), config, &sink)?;
        let both = AsarOverlay::new(language.view().clone()).apply(after_language.spec)?;
        let combined = both.view().header_sha256();
        assert_eq!(
            combined,
            AsarOverlay::new(language.view().clone())
                .apply(after_live)?
                .view()
                .header_sha256()
        );
        let flat = both.into_spec();
        let scripts = script_hashes(&flat)?;
        let stage = out.join("combined.staged");
        let materialized = asar_core::patch_asar_to_staged_file(&stock, &flat, &stage)?;
        assert_eq!(materialized.header_sha256, combined);
        let stripped = adapter_claude::plan_claude_portal_strip_file(&stage, &sink)?;
        for (key, body) in &stripped.spec.replacements {
            if language.view().entry(key).is_some() {
                assert_eq!(
                    sha256_hex(&body.read_bytes()?),
                    sha256_hex(&language.view().read_entry_bytes(key)?),
                    "strip {key}"
                );
            }
        }
        fs::remove_file(stage)?;
        live = AsarOverlay::new(stock.clone()).apply(flat)?.view().clone();
        let no_language = reapply_on_view(&live, &stock, &sink)?;
        assert_eq!(
            portal_header,
            AsarOverlay::new(stock.clone())
                .apply(no_language)?
                .view()
                .header_sha256()
        );
        let mut image = fs::read(&exe)?;
        for (label, original, states) in [
            (
                "app.asar",
                &app_header,
                vec![
                    &portal_header,
                    &combined,
                    &localized,
                    &portal_header,
                    &app_header,
                ],
            ),
            ("ion-dist.asar", &ion_header, vec![&ion_local, &ion_header]),
        ] {
            assert_eq!(&read_embedded_asar_hash_bytes(&image, label)?, original);
            for state in states {
                sync_embedded_asar_hash_bytes(&mut image, label, state)?;
                assert_eq!(&read_embedded_asar_hash_bytes(&image, label)?, state);
            }
        }
        assert_eq!(sha256_hex(&image), exe_hash);
        drop(image);
        let report = serde_json::json!({"version":version,"locale":locale.as_str(),"app":app_hash,"ion":ion_hash,"pe":exe_hash,
          "stock":[app_header,ion_header],"portal":portal_header,"localized":[localized,ion_local],
          "combined":combined,"archive":materialized.archive_sha256,"restored":[app_header,ion_header],
          "portalDegraded":reasons,"languageDegraded":plan.analysis_degradations,"scripts":scripts,"ionScripts":ion_scripts});
        fs::write(
            out.join(format!("{}.json", locale.as_str())),
            serde_json::to_vec_pretty(&report)?,
        )?;
        eprintln!(
            "CLAUDE_MATRIX {version} {} {combined} {ion_local} {} + {} scripts {:?} {:?}",
            locale.as_str(),
            scripts.len(),
            ion_scripts.len(),
            reasons,
            plan.analysis_degradations
        );
    }
    assert_eq!(file_sha256_hex(&exe)?, exe_hash);
    assert_eq!(file_sha256_hex(app)?, app_hash);
    assert_eq!(file_sha256_hex(ion)?, ion_hash);
    Ok(())
}
// The frozen manifest contains the d359ba1 output hashes, plus the two
// independently reviewed portal changes. The old selection code is not run.
// Regenerate the pre-change archive by removing only version tags and
// reverting those exact, hash-pinned regions of the injected portal assets.
fn shadow(
    source: &Path,
    spec: &AsarPatchSpec,
    out: &Path,
    name: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let controls: serde_json::Value =
        serde_json::from_str(include_str!("../tests/fixtures/19.9903.1.golden.json"))?;
    let mut normalized = spec.clone();
    for (key, payload) in normalized
        .replacements
        .iter_mut()
        .chain(normalized.insertions.iter_mut())
    {
        if ![".js", ".mjs", ".cjs", ".html"]
            .iter()
            .any(|ext| key.ends_with(ext))
        {
            continue;
        }
        let mut body = String::from_utf8(payload.read_bytes()?)?;
        for marker in [
            "\n/*CCA_CLAUDE_REVIEWED_V1*/",
            "\n/*CCA_CLAUDE_GATED_V1*/",
            "/*CCA_CLAUDE_TOKEN_COUNT_V1*/",
            "/*CCA_CLAUDE_SUBSCRIPTION_V1*/\n",
        ] {
            assert!(body.matches(marker).count() <= 1);
            body = body.replacen(marker, "", 1);
        }
        if name == "portal" {
            for edit in controls["edits"][key].as_array().into_iter().flatten() {
                let start = body
                    .find(edit["start"].as_str().ok_or("missing start")?)
                    .ok_or("portal region missing")?;
                let end = start
                    + body[start..]
                        .find(edit["end"].as_str().ok_or("missing end")?)
                        .ok_or("portal tail missing")?;
                assert_eq!(
                    sha256_hex(&body.as_bytes()[start..end]),
                    edit["afterSha256"],
                    "unreviewed portal change in {key}"
                );
                body.replace_range(
                    start..end,
                    edit["before"].as_str().ok_or("missing historic controls")?,
                );
            }
        }
        assert_eq!(
            sha256_hex(body.as_bytes()),
            controls[name]["scripts"][key],
            "unexpected output for {key}"
        );
        *payload = asar_core::memory_replacement(body.into_bytes())?;
    }
    let normalized_dir = out.join("normalized");
    fs::create_dir_all(&normalized_dir)?;
    let actual = measure(source, &normalized, &normalized_dir, None, name)?;
    assert_eq!(
        actual, controls[name],
        "unexpected {name} archive or metadata"
    );
    eprintln!(
        "SHADOW {name} {} scripts, archive/header/PE/plist/framework exact",
        actual["scripts"].as_object().ok_or("scripts")?.len()
    );
    Ok(())
}
