//! Resolve exactly the two target-specific Cargo outputs. No host or
//! unqualified release directory can supply an in-process module.
use binary_inspect::{pe_abi, PeAbi};
use std::{
    env, fs,
    io::Cursor,
    path::{Path, PathBuf},
};

const TARGETS: [(&str, PeAbi); 2] = [
    ("x86_64-pc-windows-msvc", PeAbi::X64),
    ("aarch64-pc-windows-msvc", PeAbi::Arm64),
];
pub fn embed(out: &Path, name: &str, stamp: &[u8], flag: &str) -> Result<(), &'static str> {
    let target = env::var("TARGET").map_err(|_| "missing Cargo target")?;
    if !TARGETS.iter().any(|(id, _)| *id == target) {
        return Ok(());
    }
    println!("cargo:rerun-if-env-changed=CARGO_TARGET_DIR");
    let manifest =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").ok_or("missing manifest directory")?);
    let workspace = manifest.parent().ok_or("missing workspace")?;
    let dir = env::var_os("CARGO_TARGET_DIR")
        .map_or_else(|| workspace.join("target"), |d| workspace.join(d));
    let required = env::var("PROFILE").as_deref() == Ok("release");
    // The desktop hook prepares both architectures together. Legacy manual
    // Cargo builds can still supply a full release pair. Never mix profiles
    // or retry a failed identity/ABI check against a different copy.
    let profile = payload_profile(&dir, name)?;
    let mut modules = Vec::new();
    for (triple, abi) in TARGETS {
        let path = dir.join(triple).join(profile).join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        let Ok(bytes) = fs::read(&path) else {
            if required {
                return Err("missing Windows payload, run scripts/prepare-codex-sidebar.mjs for both targets");
            }
            continue;
        };
        if pe_abi(&mut Cursor::new(bytes.as_slice())).ok() != Some(abi) {
            return Err("Windows payload PE ABI does not match its target");
        }
        if !bytes.windows(stamp.len()).any(|w| w == stamp) {
            if required {
                return Err("Windows payload stamp does not match this build configuration");
            }
            continue;
        }
        modules.push((triple, bytes));
    }
    if modules.len() == 2 {
        for (triple, bytes) in modules {
            fs::write(out.join(format!("{triple}-{name}")), bytes)
                .map_err(|_| "cannot stage Windows payload")?;
        }
        println!("cargo:rustc-cfg={flag}");
    }
    Ok(())
}

fn payload_profile(dir: &Path, name: &str) -> Result<&'static str, &'static str> {
    for (triple, _) in TARGETS {
        let native = dir.join(triple).join("cca-native").join(name);
        println!("cargo:rerun-if-changed={}", native.display());
        match fs::symlink_metadata(native) {
            Ok(_) => return Ok("cca-native"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("cannot inspect Windows payload directory"),
        }
    }
    Ok("release")
}
