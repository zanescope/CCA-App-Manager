//! GUI launches do not necessarily inherit the user's terminal PATH.
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub(super) fn installed(binary: &str) -> bool {
    let paths = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<_> = std::env::split_paths(&paths)
        .filter(|p| p.is_absolute())
        .collect();
    if let Some(user) = directories::UserDirs::new() {
        for relative in [
            ".local/bin",
            ".volta/bin",
            ".npm-global/bin",
            ".bun/bin",
            "bin",
        ] {
            dirs.push(user.home_dir().join(relative));
        }
        if binary == "claude" {
            dirs.push(user.home_dir().join(".claude/local"));
        }
    }
    dirs.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]);
    dirs.iter().any(|dir| executable(&dir.join(binary)))
}

fn executable(path: &Path) -> bool {
    // Homebrew and npm install symlinks. Inspect the target without executing it.
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(test)]
#[test]
fn cli_must_resolve_to_an_executable_file() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!(
        "cca-cli-{}-{}",
        env!("CARGO_PKG_NAME"),
        std::process::id()
    ));
    fs::create_dir(&dir).unwrap();
    let real = dir.join("tool");
    fs::write(&real, b"").unwrap();
    let link = dir.join("cli");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!executable(&link));
    assert!(!executable(&dir));
    fs::set_permissions(&real, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(executable(&link));
    fs::remove_file(real).unwrap();
    assert!(!executable(&link));
    fs::remove_file(link).unwrap();
    fs::remove_dir(dir).unwrap();
}
