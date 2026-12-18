//! Read-only discovery for installer handoffs. A mounted image must never
//! count as an installed copy. Do not silently pick one of multiple installs.
use crate::WorkbenchError;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

pub(crate) fn names(client: &str) -> &'static [&'static str] {
    match client {
        "codex" => &["Codex.app", "ChatGPT.app"],
        "claude" => &["Claude.app"],
        "antigravity" => &["Antigravity.app"],
        _ => &[],
    }
}

pub(crate) fn identity(client: &str) -> Option<&'static str> {
    match client {
        "codex" => Some("com.openai.codex"),
        "claude" => Some("com.anthropic.claudefordesktop"),
        "antigravity" => Some("com.google.antigravity"),
        _ => None,
    }
}

pub(crate) fn read_info(bundle: &Path) -> Option<(Vec<u8>, plist::Value)> {
    const LIMIT: u64 = 1024 * 1024;
    let path = bundle.join("Contents/Info.plist");
    if !fs::symlink_metadata(bundle).ok()?.is_dir()
        || !fs::symlink_metadata(bundle.join("Contents")).ok()?.is_dir()
        || !fs::symlink_metadata(&path).ok()?.is_file()
    {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > LIMIT {
        return None;
    }
    let info = plist::Value::from_reader(Cursor::new(&bytes)).ok()?;
    Some((bytes, info))
}

// CFBundleVersion is a build number. It must never substitute for the
// release version, even when it happens to contain only decimal digits.
pub(super) fn release_version(info: &plist::Value) -> Option<String> {
    let raw = info
        .as_dictionary()?
        .get("CFBundleShortVersionString")?
        .as_string()?
        .trim();
    installer::compare_dotted_versions(raw, raw)?;
    Some(raw.trim_start_matches(['v', 'V']).to_owned())
}

type Installation = (Option<String>, Option<PathBuf>);

pub(crate) fn discover(client: &str) -> Result<Installation, WorkbenchError> {
    let user = directories::UserDirs::new()
        .ok_or_else(|| WorkbenchError::precondition("无法确认个人应用程序目录。"))?;
    discover_in(
        client,
        &[
            PathBuf::from("/Applications"),
            user.home_dir().join("Applications"),
        ],
    )
}

fn discover_in(client: &str, dirs: &[PathBuf]) -> Result<Installation, WorkbenchError> {
    let invalid =
        || WorkbenchError::precondition("无法确认应用包的身份、完整性或版本，请在访达中核对。");
    let expected = identity(client).ok_or_else(invalid)?;
    let mut found = None;
    for dir in dirs {
        for name in names(client) {
            let root = dir.join(name);
            match fs::symlink_metadata(&root) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Ok(meta) if meta.is_dir() => (),
                _ => return Err(invalid()),
            }
            if tx_engine::checked_path(&root)? != root {
                return Err(invalid());
            }
            let (bytes, info) = read_info(&root).ok_or_else(invalid)?;
            let id = asar_core::read_macos_plist_bundle_id(&bytes)
                .ok()
                .flatten()
                .ok_or_else(invalid)?;
            if id != expected {
                // A genuine ChatGPT Classic can coexist with Codex.
                if *name == "ChatGPT.app" && id == "com.openai.chat" {
                    continue;
                }
                return Err(invalid());
            }
            if found.is_some() {
                return Err(WorkbenchError::precondition(
                    "检测到多份同一客户端，请先核对系统和个人应用程序目录。",
                ));
            }
            let version = release_version(&info).ok_or_else(invalid)?;
            let executable = info
                .as_dictionary()
                .and_then(|p| p.get("CFBundleExecutable"))
                .and_then(plist::Value::as_string)
                .ok_or_else(invalid)?;
            if !matches!(
                (client, executable),
                ("codex", "Codex" | "ChatGPT")
                    | ("claude", "Claude")
                    | ("antigravity", "Antigravity")
            ) {
                return Err(invalid());
            }
            let exe = root.join("Contents/MacOS").join(executable);
            let asar = root.join("Contents/Resources/app.asar");
            for path in [&exe, &asar] {
                if tx_engine::checked_path(path)? != *path
                    || !path.is_file()
                    || path.metadata()?.len() == 0
                {
                    return Err(invalid());
                }
            }
            let parsed = asar_core::open_header(&asar).map_err(|_| invalid())?;
            if parsed.extract_package_version().is_some_and(|v| {
                installer::compare_dotted_versions(&v, &version) != Some(std::cmp::Ordering::Equal)
            }) {
                return Err(invalid());
            }
            found = Some((Some(version), Some(root)));
        }
    }
    Ok(found.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use asar_core::fixture::AsarFixtureBuilder;

    fn bundle(root: &Path, id: &str, executable: &str, release: &str, binary: bool) {
        let contents = root.join("Contents");
        fs::create_dir_all(contents.join("Resources")).unwrap();
        fs::create_dir_all(contents.join("MacOS")).unwrap();
        fs::write(contents.join("MacOS").join(executable), b"fixture").unwrap();
        let mut archive = AsarFixtureBuilder::new();
        archive.add_text("package.json", r#"{"version":"2.38.0"}"#);
        fs::write(
            contents.join("Resources/app.asar"),
            archive.build_bytes().unwrap().0,
        )
        .unwrap();
        let info = plist::Value::Dictionary(
            [
                (
                    "CFBundleIdentifier".to_owned(),
                    plist::Value::String(id.into()),
                ),
                (
                    "CFBundleExecutable".to_owned(),
                    plist::Value::String(executable.into()),
                ),
                (
                    "CFBundleShortVersionString".to_owned(),
                    plist::Value::String(release.into()),
                ),
                (
                    "CFBundleVersion".to_owned(),
                    plist::Value::String("8811".into()),
                ),
            ]
            .into_iter()
            .collect(),
        );
        let file = contents.join("Info.plist");
        if binary {
            info.to_file_binary(file).unwrap()
        } else {
            info.to_file_xml(file).unwrap()
        }
    }

    #[test]
    fn macos_handoff_ignores_classic_and_rejects_ambiguous_or_incomplete_installations() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let dirs = [root.join("system"), root.join("user")];
        bundle(
            &dirs[0].join("ChatGPT.app"),
            "com.openai.chat",
            "ChatGPT",
            "2.38",
            false,
        );
        assert_eq!(discover_in("codex", &dirs).unwrap(), (None, None));
        let app = dirs[1].join("ChatGPT.app");
        bundle(&app, "com.openai.codex", "ChatGPT", "2.38", true);
        assert_eq!(
            discover_in("codex", &dirs).unwrap(),
            (Some("2.38".into()), Some(app.clone()))
        );
        let second = dirs[0].join("Codex.app");
        bundle(&second, "com.openai.codex", "Codex", "2.38", false);
        assert!(discover_in("codex", &dirs).is_err());
        fs::remove_file(app.join("Contents/MacOS/ChatGPT")).unwrap();
        assert!(discover_in("codex", &dirs[1..]).is_err());
        assert_eq!(discover_in("codex", &dirs[..1]).unwrap().1, Some(second));
    }

    #[test]
    fn macos_handoff_requires_matching_identity_and_release_not_build_number() {
        let temp = tempfile::tempdir().unwrap();
        let dirs = [temp.path().canonicalize().unwrap()];
        for (client, exe) in [("antigravity", "Antigravity"), ("claude", "Claude")] {
            let app = dirs[0].join(names(client)[0]);
            for (id, release) in [
                ("com.google.antigravity-ide", "2.38"),
                (identity(client).unwrap(), "unknown"),
                (identity(client).unwrap(), "2.39"),
            ] {
                bundle(&app, id, exe, release, false);
                assert!(discover_in(client, &dirs).is_err());
            }
            bundle(&app, identity(client).unwrap(), exe, "2.38.0", false);
            assert_eq!(
                discover_in(client, &dirs).unwrap().0.as_deref(),
                Some("2.38.0")
            );
            fs::write(app.join("Contents/Info.plist"), vec![0; 1024 * 1024 + 1]).unwrap();
            assert!(read_info(&app).is_none());
        }
    }
}
