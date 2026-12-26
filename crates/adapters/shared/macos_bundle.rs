// SPDX-License-Identifier: AGPL-3.0-only
//! Rank already identified bundles for discovery only. Installation handoff,
//! publisher checks and authorization to modify a bundle remain independent.
use std::fs;
use std::path::{Path, PathBuf};

fn regular(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0)
}

fn executable(contents: &Path, names: &[&str]) -> bool {
    let Some(name) =
        asar_core::integrity::macos_plist_file_executable(&contents.join("Info.plist"))
    else {
        return false;
    };
    let dir = contents.join("MacOS");
    if !names.contains(&name.as_str()) || !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
        return false;
    }
    let Ok(meta) = fs::symlink_metadata(dir.join(name)) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    meta.is_file() && meta.len() > 0
}

// Keep the first candidate on a tie. Retain a partial installation for
// diagnostics when no better copy exists. A lone frontend is not a main ASAR.
pub(super) fn preferred(
    apps: impl Iterator<Item = PathBuf>,
    names: &[&str],
    dual_archive: bool,
) -> Option<PathBuf> {
    let mut selected = None;
    let mut best = None;
    for app in apps {
        let contents = app.join("Contents");
        let resources = contents.join("Resources");
        if ![&app, &contents]
            .iter()
            .all(|dir| fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()))
        {
            continue;
        }
        let real_dir = fs::symlink_metadata(&resources).is_ok_and(|m| m.is_dir());
        let main = real_dir && regular(&resources.join("app.asar"));
        let secondary = dual_archive && real_dir && regular(&resources.join("ion-dist.asar"));
        let runnable = main && executable(&contents, names);
        if runnable && (!dual_archive || secondary) {
            return Some(app);
        }
        let rank = (runnable, main, secondary);
        if best.is_none_or(|previous| rank > previous) {
            best = Some(rank);
            selected = Some(app);
        }
    }
    selected
}
