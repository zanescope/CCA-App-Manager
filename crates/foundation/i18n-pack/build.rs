use sha2::{Digest, Sha256};
use std::{env, fs, path::Path};

fn main() {
    // Tie persistent entries to the exact parser, resolver, analysis and codec.
    // Hash relative paths so relocating an identical build doesn't invalidate it.
    let mut files = vec![
        Path::new("Cargo.toml").to_owned(),
        Path::new("src/js_patch.rs").to_owned(),
        Path::new("src/js_module_resolver.rs").to_owned(),
    ];
    if Path::new("../../../Cargo.lock").is_file() {
        files.push("../../../Cargo.lock".into());
    }
    println!("cargo:rerun-if-changed=src/js_patch");
    for file in fs::read_dir("src/js_patch").unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
    files.sort();
    let mut hash = Sha256::new();
    hash.update(env::var("TARGET").unwrap());
    for path in files {
        println!("cargo:rerun-if-changed={}", path.display());
        let bytes = fs::read(&path).unwrap();
        hash.update(path.to_str().unwrap());
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    println!(
        "cargo:rustc-env=CCA_ANALYSIS_FINGERPRINT={:x}",
        hash.finalize()
    );
}
