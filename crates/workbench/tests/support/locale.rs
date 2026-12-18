use std::path::{Path, PathBuf};

/// Source dictionaries for low-level adapter tests and explicit override checks.
pub fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workbench must be under crates")
        .join("foundation")
        .join("i18n-pack")
        .join("packs")
}

/// Give the test coordinator a private, verified override inside its sandbox.
pub fn codex_override(root: &Path) -> PathBuf {
    let packs = fixture_dir();
    let dir = root.join("test-packs");
    std::fs::create_dir(&dir).unwrap();
    for file in ["manifest.json", "codex.zh-TW.json"] {
        std::fs::copy(packs.join(file), dir.join(file)).unwrap();
    }
    dir
}
