//! Read-only discovery for installer handoffs. A mounted image must never
//! count as an installed copy. Do not silently pick one of multiple installs.
use crate::{ClaudeInstallOption, WorkbenchError};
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
    discover_in(client, &locations()?)
}

/// Unregistration only needs proof of absence. A second surviving copy does
/// not make that question ambiguous, unlike choosing an installer handoff.
pub(crate) fn all_absent(client: &str) -> Result<bool, WorkbenchError> {
    all_absent_in(client, &locations()?)
}

fn all_absent_in(client: &str, dirs: &[PathBuf]) -> Result<bool, WorkbenchError> {
    if identity(client).is_none() {
        return Err(WorkbenchError::precondition("无法核对应用标识。"));
    }
    for (_, root) in candidates(client, dirs) {
        if inspect_at(client, dirs, Some(&root))?.1.is_some() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Only options from the structural bundle scan are registered. This never
/// grants installer approval; discover_selected still verifies the seal.
pub(super) fn inactive_targets<'a>(
    client: &'static str,
    options: &'a [ClaudeInstallOption],
) -> impl Iterator<Item = super::InstallTargetFiles> + 'a {
    options
        .iter()
        .filter(|option| !option.active && option.install_kind == "macos-app")
        .map(move |option| {
            let root = PathBuf::from(&option.install_root);
            let resources = root.join("Contents/Resources");
            let ion = resources.join("ion-dist.asar");
            super::InstallTargetFiles {
                app: client.into(),
                install_root: root,
                primary_asar: resources.join("app.asar"),
                secondary_asar: (client == "claude"
                    && ion.is_file()
                    && !fs_guard::is_symlink_or_reparse(&ion).unwrap_or(true))
                .then_some(ion),
                exe_path: None,
                explicit_app_version: None,
            }
        })
}

fn locations() -> Result<[PathBuf; 2], WorkbenchError> {
    let user = directories::UserDirs::new()
        .ok_or_else(|| WorkbenchError::precondition("无法确认个人应用程序目录。"))?;
    Ok([
        PathBuf::from("/Applications"),
        user.home_dir().join("Applications"),
    ])
}

fn candidates<'a>(
    client: &str,
    dirs: &'a [PathBuf],
) -> impl Iterator<Item = (&'static str, PathBuf)> + 'a {
    let names = names(client);
    dirs.iter().take(2).enumerate().flat_map(move |(i, dir)| {
        names.iter().map(move |name| {
            let track = match (i == 0, *name == "Codex.app") {
                (true, false) => "macos-system",
                (false, false) => "macos-user",
                (true, true) => "macos-system-codex",
                (false, true) => "macos-user-codex",
            };
            (track, dir.join(name))
        })
    })
}

/// Resolve only a native location identifier. No caller supplies a bundle path.
pub(crate) fn discover_selected(
    client: &str,
    track: Option<&str>,
) -> Result<Installation, WorkbenchError> {
    let Some(track) = track.filter(|v| v.starts_with("macos-")) else {
        return discover(client);
    };
    let dirs = locations()?;
    let (_, root) = candidates(client, &dirs)
        .find(|(id, _)| *id == track)
        .ok_or_else(|| WorkbenchError::precondition("未识别所选应用程序目录。"))?;
    let selected = discover_at(client, &dirs, Some(&root))?;
    if selected.1.is_none() {
        return Err(WorkbenchError::precondition(
            "所选应用包已移除，请重新扫描。",
        ));
    }
    Ok(selected)
}

pub(crate) fn options(client: &str, preferred: Option<&str>) -> Vec<ClaudeInstallOption> {
    let Ok(dirs) = locations() else {
        return Vec::new();
    };
    options_in(client, &dirs, preferred)
}

fn options_in(client: &str, dirs: &[PathBuf], preferred: Option<&str>) -> Vec<ClaudeInstallOption> {
    let mut options: Vec<_> = candidates(client, dirs)
        .filter_map(|(track, root)| {
            // Only structural checks here. A locally patched copy can still need
            // restoration. An installer handoff always rechecks the resource seal.
            let (version, path) = inspect_at(client, dirs, Some(&root)).ok()?;
            let root = path?;
            let location = if track.starts_with("macos-system") {
                "系统应用"
            } else {
                "个人应用"
            };
            let label = if client == "codex" {
                format!("{location} · {}", root.file_name()?.to_str()?)
            } else {
                location.into()
            };
            Some(ClaudeInstallOption {
                track: track.into(),
                install_kind: "macos-app".into(),
                label,
                install_root: root.display().to_string(),
                exe_path: None,
                app_version: version,
                active: Some(track) == preferred,
            })
        })
        .collect();
    if !options.iter().any(|o| o.active) {
        if let Some(first) = options.first_mut() {
            first.active = true;
        }
    }
    options
}

fn discover_in(client: &str, dirs: &[PathBuf]) -> Result<Installation, WorkbenchError> {
    discover_at(client, dirs, None)
}

fn discover_at(
    client: &str,
    dirs: &[PathBuf],
    only: Option<&Path>,
) -> Result<Installation, WorkbenchError> {
    let inspect = || match only {
        Some(root) => inspect_at(client, dirs, Some(root)),
        None => inspect_in(client, dirs),
    };
    let found = inspect()?;
    // Finder can copy Info.plist, MacOS and app.asar before the rest of the
    // bundle. Confirm the contents, without claiming an official publisher.
    #[cfg(target_os = "macos")]
    if let Some(root) = &found.1 {
        let verified =
            resource_check(electron_state::platform_signature::check_macos_resource_seal(root))?;
        if !verified || inspect()? != found {
            return Err(WorkbenchError::precondition(
                "应用包尚未完整复制或校验未通过。请等访达完成复制后重新扫描。",
            ));
        }
    }
    Ok(found)
}

#[cfg(any(target_os = "macos", test))]
fn resource_check(
    result: Result<tx_engine::ProcessCaptureOutput, tx_engine::ProcessCaptureError>,
) -> Result<bool, WorkbenchError> {
    match result {
        Ok(out)
            if out.exit_code.is_some()
                && !out.stderr_truncated
                && !out.stdout_truncated
                && !out
                    .stderr_text()
                    .to_ascii_lowercase()
                    .contains("too many open files") =>
        {
            Ok(out.success)
        }
        _ => Err(electron_state::InstallStateError::SignatureUnavailable(
            "macOS 应用包封印检查未完成".into(),
        )
        .into()),
    }
}

fn inspect_in(client: &str, dirs: &[PathBuf]) -> Result<Installation, WorkbenchError> {
    inspect_at(client, dirs, None)
}

fn inspect_at(
    client: &str,
    dirs: &[PathBuf],
    only: Option<&Path>,
) -> Result<Installation, WorkbenchError> {
    let invalid =
        || WorkbenchError::precondition("无法确认应用包的身份、完整性或版本，请在访达中核对。");
    let expected = identity(client).ok_or_else(invalid)?;
    let mut found = None;
    for dir in dirs {
        for name in names(client) {
            let root = dir.join(name);
            if only.is_some_and(|selected| selected != root) {
                continue;
            }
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
            // A partial drag can leave a placeholder or a non-executable file.
            // This is a structural check, separate from publisher verification.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if exe.metadata()?.permissions().mode() & 0o111 == 0 {
                    return Err(invalid());
                }
            }
            if exe.metadata()?.len() < 32 || !electron_state::has_macho_magic(&exe)? {
                return Err(invalid());
            }
            let parsed = asar_core::open_header(&asar).map_err(|_| invalid())?;
            let package = parsed.extract_package_version().ok_or_else(invalid)?;
            if installer::compare_dotted_versions(&package, &version)
                != Some(std::cmp::Ordering::Equal)
            {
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

    #[test]
    fn macos_seal_timeout_is_distinct_from_an_incomplete_copy() {
        let err = resource_check(Err(tx_engine::ProcessCaptureError::TimedOut {
            timeout_ms: 30_000,
            stdout: "private fixture".into(),
            stderr: "private fixture".into(),
        }))
        .unwrap_err();
        assert!(err.signature_pending);
        assert!(!err.message.contains("private fixture"));
        let mut out = tx_engine::ProcessCaptureOutput {
            exit_code: Some(1),
            success: false,
            stdout: vec![],
            stderr: b"invalid seal".to_vec(),
            stdout_truncated: false,
            stderr_truncated: false,
            stdout_total_bytes: 0,
            stderr_total_bytes: 12,
        };
        assert!(!resource_check(Ok(out.clone())).unwrap());
        out.exit_code = None;
        assert!(
            resource_check(Ok(out.clone()))
                .unwrap_err()
                .signature_pending
        );
        out.exit_code = Some(0);
        out.success = true;
        assert!(resource_check(Ok(out)).unwrap());
    }

    fn bundle(root: &Path, id: &str, executable: &str, release: &str, binary: bool) {
        let contents = root.join("Contents");
        fs::create_dir_all(contents.join("Resources")).unwrap();
        fs::create_dir_all(contents.join("MacOS")).unwrap();
        let exe = contents.join("MacOS").join(executable);
        let mut header = [0; 32];
        header[..4].copy_from_slice(&0xfeedfacfu32.to_le_bytes());
        fs::write(&exe, header).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        }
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

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_handoff_rejects_partial_copy_with_readable_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let dirs = [temp.path().canonicalize().unwrap()];
        assert_eq!(discover_in("codex", &dirs).unwrap(), (None, None));
        let root = dirs[0].join("ChatGPT.app");
        // The main executable and both version strings can precede the frameworks
        // and resource seal during a Finder copy.
        bundle(&root, "com.openai.codex", "ChatGPT", "2.38", true);
        assert_eq!(
            inspect_in("codex", &dirs).unwrap().0.as_deref(),
            Some("2.38")
        );
        assert!(discover_in("codex", &dirs).is_err());
    }

    #[test]
    fn review_multiple_survivors_keep_the_product_registered_and_archives_recoverable() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let dirs = [
            base.join("system/Applications"),
            base.join("user/Applications"),
        ];
        for (client, name) in [
            ("codex", "Codex"),
            ("claude", "Claude"),
            ("antigravity", "Antigravity"),
        ] {
            assert!(all_absent_in(client, &dirs).unwrap());
            for dir in &dirs {
                let root = dir.join(format!("{name}.app"));
                bundle(&root, identity(client).unwrap(), name, "2.38.0", true);
                if client == "claude" {
                    fs::write(root.join("Contents/Resources/ion-dist.asar"), b"secondary").unwrap();
                }
            }
            assert!(!all_absent_in(client, &dirs).unwrap());
            assert!(inspect_in(client, &dirs).is_err());
            let options = options_in(client, &dirs, None);
            let other = inactive_targets(client, &options).collect::<Vec<_>>();
            assert_eq!(other.len(), 1);
            assert_eq!(other[0].install_root, dirs[1].join(format!("{name}.app")));
            assert_eq!(other[0].secondary_asar.is_some(), client == "claude");
        }
    }

    #[test]
    fn both_locations_are_visible_but_only_a_selected_copy_can_be_handed_off() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let dirs = [
            root.join("system/Applications"),
            root.join("user/Applications"),
        ];
        for (client, name) in [
            ("codex", "ChatGPT"),
            ("claude", "Claude"),
            ("antigravity", "Antigravity"),
        ] {
            for dir in &dirs {
                bundle(
                    &dir.join(format!("{name}.app")),
                    identity(client).unwrap(),
                    name,
                    "2.38.0",
                    true,
                );
            }
            assert!(inspect_in(client, &dirs).is_err());
            let all = options_in(client, &dirs, None);
            assert_eq!(all.len(), 2);
            assert!(all[0].active && !all[1].active);
            assert_eq!(all[0].track, "macos-system");
            let selected = options_in(client, &dirs, Some("macos-user"));
            assert!(!selected[0].active && selected[1].active);
            let personal = dirs[1].join(format!("{name}.app"));
            assert_eq!(
                inspect_at(client, &dirs, Some(&personal))
                    .unwrap()
                    .1
                    .as_ref(),
                Some(&personal)
            );
            fs::remove_file(personal.join("Contents/MacOS").join(name)).unwrap();
            assert!(inspect_at(client, &dirs, Some(&personal)).is_err());
            assert_eq!(options_in(client, &dirs, Some("macos-user")).len(), 1);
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
        assert_eq!(inspect_in("codex", &dirs).unwrap(), (None, None));
        let app = dirs[1].join("ChatGPT.app");
        bundle(&app, "com.openai.codex", "ChatGPT", "2.38", true);
        assert_eq!(
            inspect_in("codex", &dirs).unwrap(),
            (Some("2.38".into()), Some(app.clone()))
        );
        let second = dirs[0].join("Codex.app");
        bundle(&second, "com.openai.codex", "Codex", "2.38", false);
        assert!(inspect_in("codex", &dirs).is_err());
        fs::remove_file(app.join("Contents/MacOS/ChatGPT")).unwrap();
        assert!(inspect_in("codex", &dirs[1..]).is_err());
        assert_eq!(inspect_in("codex", &dirs[..1]).unwrap().1, Some(second));
    }

    #[test]
    fn macos_handoff_rejects_placeholders_and_missing_package_versions() {
        let temp = tempfile::tempdir().unwrap();
        let dirs = [temp.path().canonicalize().unwrap()];
        let app = dirs[0].join("Claude.app");
        let exe = app.join("Contents/MacOS/Claude");
        let create = || bundle(&app, identity("claude").unwrap(), "Claude", "2.38", true);
        create();
        assert!(inspect_in("claude", &dirs).unwrap().0.is_some());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(inspect_in("claude", &dirs).is_err());
            create();
        }
        fs::write(&exe, [0; 64]).unwrap();
        assert!(inspect_in("claude", &dirs).is_err());
        fs::write(&exe, 0xfeedfacfu32.to_le_bytes()).unwrap();
        assert!(inspect_in("claude", &dirs).is_err());
        create();
        let mut archive = AsarFixtureBuilder::new();
        archive.add_text("package.json", "{}");
        fs::write(
            app.join("Contents/Resources/app.asar"),
            archive.build_bytes().unwrap().0,
        )
        .unwrap();
        assert!(inspect_in("claude", &dirs).is_err());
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
                assert!(inspect_in(client, &dirs).is_err());
            }
            bundle(&app, identity(client).unwrap(), exe, "2.38.0", false);
            assert_eq!(
                inspect_in(client, &dirs).unwrap().0.as_deref(),
                Some("2.38.0")
            );
            fs::write(app.join("Contents/Info.plist"), vec![0; 1024 * 1024 + 1]).unwrap();
            assert!(read_info(&app).is_none());
        }
    }
}
