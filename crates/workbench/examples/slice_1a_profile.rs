//! Measure peak resident memory in fresh processes. Run with
//! `cargo run --release -p workbench --example slice_1a_profile`.
//! Fixture creation, the ASAR-only repack, and the production workbench
//! localization each have separate address spaces. Output is one JSON row per run.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;
use std::{env, fs, io};

use asar_core::{
    fixture::{build_synthetic_electron_exe, AsarFixtureBuilder},
    open_header, patch_asar_to_staged_file, AsarPatchSpec,
};
use electron_state::{CodeSignatureStatus, InstallTargetFiles, SignatureVerifier};
use workbench::audit_store::AuditStore;
use workbench::coordinator::{ClaudeLocalizeOptions, OperationCoordinator};
use workbench::path_guard::PathGuard;
use workbench::process_guard::ProcessProbe;
use workbench::SharedStateRoot;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const MIB: usize = 1024 * 1024;
const PAYLOAD_BYTES: usize = 128 * MIB;

fn sizes(profile: &str) -> Result<Vec<usize>> {
    match profile {
        "static" => Ok(vec![8 * 1024]),
        "single" => Ok(vec![12 * MIB]),
        "multi" => Ok(vec![8 * MIB; 3]),
        "dense" => Ok(vec![3 * MIB]),
        _ => Err("expected static, single, multi or dense".into()),
    }
}

fn js_path(index: usize) -> String {
    format!("dist/ui-{index}.js")
}

// One parsable menu declaration per 32 KiB, padded with a JS comment. This
// measures real cross-module AST planning on several file sizes at a known
// node density. Token-dense minification is a different workload.
fn write_js(path: &Path, size: usize, translated: bool, dense: bool) -> Result<()> {
    use io::Write;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    let label = if translated {
        "退出 Claude"
    } else {
        "Quit Claude"
    };
    if dense {
        let start = b"const commands = [\n";
        let end = b"];\nfunction activate(id, app) { const cmd = commands.find(item => item.id === id); if (cmd && cmd.enabled(app)) cmd.run(app); }\n";
        file.write_all(start)?;
        let mut remaining = size - start.len() - end.len();
        for i in 0.. {
            let row = format!(
                r#"{{id:"app.quit.{i}",label:"{label}",group:"application",shortcuts:["control","q"],enabled(app){{return app.ready && !app.busy}},run(app){{if(app.documents.length)app.saveAll();app.close()}},description:"Close the current session after saving all edited documents. This command is available from the application menu when the workspace is ready."}},
"#
            );
            if row.len() > remaining {
                break;
            }
            file.write_all(row.as_bytes())?;
            remaining -= row.len();
        }
        file.write_all(&vec![b' '; remaining])?;
        file.write_all(end)?;
        return Ok(());
    }
    for (i, n) in (0..size)
        .step_by(32 * 1024)
        .map(|start| (size - start).min(32 * 1024))
        .enumerate()
    {
        let code = format!("const menu{i} = {{label:\"{label}\"}}; /*");
        file.write_all(code.as_bytes())?;
        file.write_all(&vec![b'.'; n - code.len() - 3])?;
        file.write_all(b"*/\n")?;
    }
    Ok(())
}

fn target(root: &Path) -> InstallTargetFiles {
    let install = root.join("app-1.0.10");
    InstallTargetFiles {
        app: "claude".into(),
        primary_asar: install.join("resources/app.asar"),
        secondary_asar: None,
        exe_path: Some(install.join("Claude.exe")),
        explicit_app_version: None,
        install_root: install,
    }
}

fn prepare(root: &Path, sizes: &[usize], dense: bool) -> Result<()> {
    let files = target(root);
    fs::create_dir_all(files.primary_asar.parent().unwrap())?;
    let seed = root.join("seed.asar");
    let mut builder = AsarFixtureBuilder::new();
    builder.with_package_version("claude", "1.0.10");
    builder.write_to_disk(&seed)?;
    let asset = root.join("static.dat");
    fs::write(&asset, vec![0x57; MIB])?;
    let mut spec = AsarPatchSpec::new();
    for (i, &size) in sizes.iter().enumerate() {
        let path = root.join(format!("source-{i}.js"));
        write_js(&path, size, false, dense)?;
        write_js(&root.join(format!("patch-{i}.js")), size, true, dense)?;
        spec.insert_file(js_path(i), path)?;
    }
    let static_bytes = PAYLOAD_BYTES - sizes.iter().sum::<usize>();
    for i in 0..static_bytes / MIB {
        spec.insert_file(format!("assets/static-{i}.dat"), asset.clone())?;
    }
    if !static_bytes.is_multiple_of(MIB) {
        spec.insert("assets/tail.dat", vec![0x57; static_bytes % MIB]);
    }
    let outcome = patch_asar_to_staged_file(&open_header(&seed)?, &spec, &files.primary_asar)?;
    fs::write(
        files.exe_path.unwrap(),
        build_synthetic_electron_exe(&[("app.asar", &outcome.header_sha256)]),
    )?;
    Ok(())
}

struct FixturePlatform;
impl ProcessProbe for FixturePlatform {
    fn list_active_process_names(&self) -> std::result::Result<Vec<String>, String> {
        Ok(vec![])
    }
}
impl SignatureVerifier for FixturePlatform {
    fn verify_installation(&self, _: &Path, _: Option<&Path>) -> CodeSignatureStatus {
        CodeSignatureStatus::UnsignedOrUnverified
    }
}

#[cfg(windows)]
fn peak_bytes() -> io::Result<u64> {
    use windows_sys::Win32::System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };
    let len = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: len,
        ..Default::default()
    };
    // The pseudo-handle refers to this process; the writable struct has cb bytes.
    if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, len) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(counters.PeakWorkingSetSize as u64)
}
#[cfg(unix)]
fn peak_bytes() -> io::Result<u64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // getrusage initializes the struct on success.
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let peak = unsafe { usage.assume_init() }.ru_maxrss as u64;
    Ok(if cfg!(target_os = "macos") {
        peak
    } else {
        peak * 1024
    })
}

fn measure(root: &Path, profile: &str, mode: &str, sizes: &[usize]) -> Result<()> {
    let files = target(root);
    let started = Instant::now();
    let archive_bytes = fs::metadata(&files.primary_asar)?.len();
    let (output, count) = match mode {
        "core" => {
            let mut spec = AsarPatchSpec::new();
            for i in 0..sizes.len() {
                spec.replace_file(js_path(i), root.join(format!("patch-{i}.js")))?;
            }
            let output = root.join("core.asar");
            let result =
                patch_asar_to_staged_file(&open_header(&files.primary_asar)?, &spec, &output)?;
            (output, result.replaced_count)
        }
        "workbench" => {
            let coord = OperationCoordinator::new(
                SharedStateRoot::with_base_dir(root.join("state")),
                PathGuard::empty(),
                AuditStore::open(root.join("audit.jsonl")),
                workbench::default_flavor_id(),
            );
            coord
                .path_guard
                .set_detected_installations(vec![files.clone()])?;
            let result = coord.execute_guarded_claude_localize(
                &files,
                &ClaudeLocalizeOptions::default(),
                "slice-1a-profile",
                &FixturePlatform,
                &FixturePlatform,
            )?;
            if result.patch.journal.state != tx_engine::TxState::Committed
                || !result.patch.journal.audit_committed
            {
                return Err("expected committed and audited WAL".into());
            }
            (files.primary_asar, result.patch.replaced_count)
        }
        _ => return Err("unknown worker mode".into()),
    };
    let peak = peak_bytes()?;
    let elapsed = started.elapsed();
    let parsed = open_header(&output)?;
    if count != sizes.len() {
        return Err(format!("expected {} patched files, got {count}", sizes.len()).into());
    }
    for i in 0..sizes.len() {
        if parsed.read_entry_utf8(&js_path(i))?.contains("Quit Claude") {
            return Err("menu was not localized".into());
        }
    }
    println!(
        "{}",
        serde_json::json!({"mode":mode,"profile":profile,"archive_bytes":archive_bytes,"changed_js_bytes":sizes,"changed_files":count,
        "peak_bytes":peak,"peak_mib":peak as f64 / MIB as f64,"elapsed_ms":elapsed.as_millis()})
    );
    Ok(())
}

struct FixtureRoot(PathBuf);
impl Drop for FixtureRoot {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.0) {
            eprintln!("fixture cleanup: {e}");
        }
    }
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() == 3 {
        let mode = args[0].to_str().ok_or("invalid mode")?;
        let root = Path::new(&args[1]);
        let profile = args[2].to_str().ok_or("invalid profile")?;
        let sizes = sizes(profile)?;
        return if mode == "prepare" {
            prepare(root, &sizes, profile == "dense")
        } else {
            measure(root, profile, mode, &sizes)
        };
    }
    let profiles = match args.as_slice() {
        [] => vec!["static", "single", "multi", "dense"],
        [profile] => vec![profile.to_str().ok_or("invalid profile")?],
        _ => return Err("expected optional profile name".into()),
    };
    for profile in profiles {
        sizes(profile)?;
        let dir = env::temp_dir().join(format!(
            "cca-slice1a-{}-{profile}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::create_dir(&dir)?;
        let root = FixtureRoot(dir);
        for mode in ["prepare", "core", "workbench"] {
            let result = Command::new(env::current_exe()?)
                .arg(mode)
                .arg(&root.0)
                .arg(profile)
                .status()?;
            if !result.success() {
                return Err(format!("{profile} {mode} failed: {result}").into());
            }
        }
    }
    Ok(())
}
