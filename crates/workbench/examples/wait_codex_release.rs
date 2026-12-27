//! Windows cold-start tests invoke this before launching an isolated copy.
//! Require an explicit test home. Never infer the user's default profile.
#[cfg(windows)]
fn main() -> Result<(), String> {
    let home = std::env::args_os()
        .nth(1)
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir())
        .ok_or("expected an absolute Codex test home")?;
    workbench::process_guard::wait_for_codex_release(&home, None).map_err(|e| e.message)
}

#[cfg(not(windows))]
fn main() -> Result<(), &'static str> {
    Err("The Codex release check requires Windows Restart Manager")
}
