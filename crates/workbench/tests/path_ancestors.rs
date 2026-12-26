use std::fs;
use workbench::{path_guard::PathGuard, ErrorCode};

#[test]
fn existing_files_and_missing_leaves_cannot_hide_a_redirected_parent() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let real = base.join("real");
    let alias = base.join("linked");
    fs::create_dir_all(real.join("nested")).unwrap();
    fs::write(real.join("nested/file"), "untouched").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    #[cfg(windows)]
    assert!(std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J", "linked", "real"])
        .current_dir(&base)
        .status()
        .unwrap()
        .success());
    let guard = PathGuard::empty();
    guard.allow_root(&base).unwrap();
    for leaf in ["nested/file", "nested/new/leaf"] {
        assert!(guard.validate_allowed(&real.join(leaf)).is_ok());
        assert!(matches!(
            tx_engine::checked_path(&alias.join(leaf)),
            Err(tx_engine::TxError::UnsafePath(_))
        ));
        assert_eq!(
            guard.validate_allowed(&alias.join(leaf)).unwrap_err().code,
            ErrorCode::UnsafePath
        );
    }
    assert_eq!(fs::read(real.join("nested/file")).unwrap(), b"untouched");
}

#[cfg(windows)]
#[test]
fn missing_windows_targets_reject_win32_alias_spellings() {
    let temp = tempfile::tempdir().unwrap();
    for alias in ["new.", "new ", "new:stream"] {
        assert!(matches!(
            tx_engine::checked_path(&temp.path().join(alias)),
            Err(tx_engine::TxError::UnsafePath(_))
        ));
    }
}
