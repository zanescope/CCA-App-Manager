use super::{refused, InstallTargetFiles, Path, Result};
use crate::{
    BaselineClassification, BaselineProvenance, CodeSignatureStatus, InstallBaselineState,
    PlatformSignatureVerifier,
};

// Standalone resource fixtures have no host. An installation in Applications
// is still a bundle even if it has lost both the executable and the seal.
pub(crate) fn executable_bundle(root: &Path) -> bool {
    root.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("app"))
        && (root
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|p| p.eq_ignore_ascii_case("Applications"))
            || ["Contents/MacOS", "Contents/_CodeSignature"]
                .iter()
                .any(|part| root.join(part).try_exists().unwrap_or(true)))
}

fn publisher_restriction(app: &str) -> Option<&'static str> {
    let verifier = match app {
        "codex" => PlatformSignatureVerifier::for_openai_codex(),
        "claude" => PlatformSignatureVerifier::for_anthropic_claude(),
        "antigravity" => PlatformSignatureVerifier::for_google_antigravity(),
        _ => return Some("未知 macOS 应用，已暂停修改应用包。"),
    };
    (!verifier.has_macos_pin()).then_some(match app {
        "claude" => "尚未核验 Claude 的 macOS 发布者 Team ID，已暂停修改应用包。可使用远程 MCP 或「服务」菜单，已有备份仍可还原。",
        _ => "尚未核验此应用的 macOS 发布者 Team ID，已暂停修改应用包。可使用原生插件，已有备份仍可还原。",
    })
}

/// Read-only status for compatibility reports. The write path rechecks it under lock.
pub fn macos_bundle_write_restriction(target: &InstallTargetFiles) -> Option<&'static str> {
    if !cfg!(target_os = "macos") || !executable_bundle(&target.install_root) {
        return None;
    }
    if let Some(reason) = publisher_restriction(&target.app) {
        return Some(reason);
    }
    #[cfg(target_os = "macos")]
    // Native Codex writes only config.toml. Any plan that actually re-signs
    // a bundle is checked again by PlatformBundleSigner, including Codex.
    if matches!(target.app.as_str(), "claude" | "antigravity") {
        return check_bundle(&target.install_root).err();
    }
    None
}

/// Called after recovery and before planning a new patch. Restore never re-signs.
pub fn preflight_macos_bundle_write(target: &InstallTargetFiles) -> Result<()> {
    if let Some(reason) = macos_bundle_write_restriction(target) {
        return Err(refused(reason));
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
const UNSURE: &str = "无法确认 macOS 应用的签名权限，已停止修改。已有备份仍可还原。";

#[cfg(target_os = "macos")]
pub(super) fn check_bundle(root: &Path) -> std::result::Result<(), &'static str> {
    check_profile(root)?;
    let display = |args: &[&str]| {
        let mut command = std::process::Command::new("/usr/bin/codesign");
        command
            .arg("--display")
            .args(args)
            .arg(root)
            .stdin(std::process::Stdio::null());
        let cfg = tx_engine::ProcessCaptureConfig::default()
            .with_total_timeout(std::time::Duration::from_secs(5))
            .with_max_bytes(64 * 1024, 64 * 1024);
        tx_engine::run_command_captured(&mut command, &cfg)
            .ok()
            .filter(|o| o.success && !o.stdout_truncated && !o.stderr_truncated)
            .ok_or(UNSURE)
    };
    // codesign defaults to the running architecture. Check every slice before
    // allowing a universal app to be changed, without requiring developer tools.
    let info = display(&["--verbose=2"])?.stderr_text();
    for arch in bundle_architectures(&info)? {
        let out = display(&[
            "--verbose=2",
            "--architecture",
            arch,
            "--entitlements",
            "-",
            "--xml",
        ])?;
        check_entitlements(Some(&out))?;
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn check_profile(root: &Path) -> std::result::Result<(), &'static str> {
    match std::fs::symlink_metadata(root.join("Contents/embedded.provisionprofile")) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(UNSURE),
        Ok(_) => Err("应用包包含签发配置文件，已暂停本地重签。已有备份仍可还原。"),
    }
}

#[cfg(any(target_os = "macos", test))]
fn bundle_architectures(info: &str) -> std::result::Result<&'static [&'static str], &'static str> {
    let mut formats = info.lines().filter_map(|line| line.strip_prefix("Format="));
    match (formats.next(), formats.next()) {
        (Some("app bundle with Mach-O thin (arm64)"), None) => Ok(&["arm64"]),
        (Some("app bundle with Mach-O thin (x86_64)"), None) => Ok(&["x86_64"]),
        (
            Some(
                "app bundle with Mach-O universal (x86_64 arm64)"
                | "app bundle with Mach-O universal (arm64 x86_64)",
            ),
            None,
        ) => Ok(&["arm64", "x86_64"]),
        _ => Err(UNSURE),
    }
}

#[cfg(any(target_os = "macos", test))]
fn check_entitlements(
    output: Option<&tx_engine::ProcessCaptureOutput>,
) -> std::result::Result<(), &'static str> {
    let data = output
        .filter(|o| o.success && !o.stdout_truncated && !o.stderr_truncated)
        .ok_or(UNSURE)?;
    let plist =
        plist::Value::from_reader(std::io::Cursor::new(&data.stdout)).map_err(|_| UNSURE)?;
    let dict = plist.as_dictionary().ok_or(UNSURE)?;
    if dict.contains_key("com.apple.security.virtualization") {
        return Err("Claude.app 含有 Cowork 虚拟化权限，本地重签可能导致无法启动。请使用远程 MCP 或「服务」菜单。");
    }
    // Only Electron runtime switches and ordinary local device permissions
    // can survive signing without the publisher's provisioning profile.
    for (name, value) in dict {
        if !matches!(
            name.as_str(),
            "com.apple.security.cs.allow-jit"
                | "com.apple.security.cs.allow-unsigned-executable-memory"
                | "com.apple.security.cs.allow-dyld-environment-variables"
                | "com.apple.security.cs.disable-executable-page-protection"
                | "com.apple.security.cs.disable-library-validation"
                | "com.apple.security.device.audio-input"
                | "com.apple.security.device.camera"
                | "com.apple.security.device.microphone"
                | "com.apple.security.automation.apple-events"
                | "com.apple.security.network.client"
                | "com.apple.security.network.server"
                | "com.apple.security.files.user-selected.read-only"
                | "com.apple.security.files.user-selected.read-write"
                | "com.apple.security.app-sandbox"
                | "com.apple.security.inherit"
                | "com.apple.security.get-task-allow"
        ) || value.as_boolean().is_none()
        {
            return Err("应用包含未核准的签名权限，已暂停本地重签。已有备份仍可还原。");
        }
    }
    // Ad-hoc signing removes the main binary's Team ID. A valid nested
    // Electron framework retains its vendor identity, so --deep --strict can
    // pass even though dyld will reject the framework at launch. Only read
    // the existing signed flags and entitlements; never relax either.
    let flags = code_directory_flags(&data.stderr_text())?;
    // XNU osfmk/kern/cs_blobs.h
    const CS_FORCED_LV: u32 = 0x10;
    const CS_REQUIRE_LV: u32 = 0x2000;
    const CS_RUNTIME: u32 = 0x10000;
    let exempt = dict
        .get("com.apple.security.cs.disable-library-validation")
        .and_then(plist::Value::as_boolean)
        == Some(true);
    if flags & (CS_REQUIRE_LV | CS_FORCED_LV) != 0 || (flags & CS_RUNTIME != 0 && !exempt) {
        return Err("此版本启用了 macOS 动态库验证，本地重签后可能无法启动。已暂停修改应用包，已有备份仍可还原。");
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn code_directory_flags(info: &str) -> std::result::Result<u32, &'static str> {
    let mut directories = info
        .lines()
        .filter_map(|line| line.strip_prefix("CodeDirectory "));
    let (Some(directory), None) = (directories.next(), directories.next()) else {
        return Err(UNSURE);
    };
    let mut fields = directory
        .split_ascii_whitespace()
        .filter_map(|s| s.strip_prefix("flags="));
    let (Some(raw), None) = (fields.next(), fields.next()) else {
        return Err(UNSURE);
    };
    // The human-readable flag names vary across releases.
    let hex = raw
        .strip_prefix("0x")
        .ok_or(UNSURE)?
        .split('(')
        .next()
        .ok_or(UNSURE)?;
    u32::from_str_radix(hex, 16).map_err(|_| UNSURE)
}

/// Ad-hoc signed output has no original Team ID. Permit re-localization only if the
/// entire generation matches CCA's last output and the original was verified.
pub(crate) fn validate_signature_source(state: &BaselineClassification) -> Result<()> {
    if matches!(
        state.signature_status,
        CodeSignatureStatus::VerifiedOfficial { .. }
    ) || (state.state == InstallBaselineState::PatchedByCca
        && state
            .active_backup
            .as_ref()
            .is_some_and(|b| b.baseline_provenance == BaselineProvenance::VerifiedOfficialBaseline))
    {
        return Ok(());
    }
    Err(refused(
        "macOS 应用缺少可核验的官方签名或原版备份，已停止写入。",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incomplete_installations_cannot_use_the_resource_only_path() {
        assert!(executable_bundle(Path::new("Applications/Codex.app")));
        assert!(executable_bundle(Path::new("user/Applications/Claude.app")));
        assert!(!executable_bundle(Path::new("Applications/resources")));
    }

    #[test]
    fn unpinned_publishers_are_read_only() {
        for app in ["codex", "claude", "antigravity"] {
            assert!(publisher_restriction(app).is_none());
        }
        assert!(publisher_restriction("unknown").is_some());
    }

    #[test]
    fn all_slices_require_identifiable_architectures() {
        let thin = "Format=app bundle with Mach-O thin (arm64)";
        assert_eq!(bundle_architectures(thin).unwrap(), &["arm64"]);
        assert_eq!(
            bundle_architectures("Format=app bundle with Mach-O universal (x86_64 arm64)").unwrap(),
            &["arm64", "x86_64"]
        );
        assert!(bundle_architectures(&format!("{thin}\n{thin}")).is_err());
        assert!(
            bundle_architectures("Format=app bundle with Mach-O universal (arm64 unknown)")
                .is_err()
        );
        assert!(bundle_architectures("").is_err());
    }

    #[test]
    fn entitlement_errors_and_cowork_fail_closed() {
        assert!(check_entitlements(None).is_err());
        let mut output = valid_signature();
        for bytes in [
            "",
            "broken",
            "<plist><array/></plist>",
            "<plist><dict><key>com.apple.security.virtualization</key><true/></dict></plist>",
        ] {
            output.stdout = bytes.as_bytes().to_vec();
            assert!(check_entitlements(Some(&output)).is_err());
        }
        output.stdout = b"<plist><dict/></plist>".to_vec();
        check_entitlements(Some(&output)).unwrap();
        output.stderr_truncated = true;
        assert!(check_entitlements(Some(&output)).is_err());
        output.stderr_truncated = false;
        output.success = false;
        assert!(check_entitlements(Some(&output)).is_err());
        output.success = true;
        output.stdout_truncated = true;
        assert!(check_entitlements(Some(&output)).is_err());
    }

    fn valid_signature() -> tx_engine::ProcessCaptureOutput {
        tx_engine::ProcessCaptureOutput {
            success: true,
            exit_code: Some(0),
            stdout: Vec::new(),
            stderr: b"CodeDirectory v=20500 size=450 flags=0x0(none) hashes=3+7".to_vec(),
            stdout_truncated: false,
            stderr_truncated: false,
            stdout_total_bytes: 0,
            stderr_total_bytes: 0,
        }
    }

    #[test]
    fn library_validation_rejects_unsafe_or_ambiguous_signatures() {
        let mut output = valid_signature();
        output.stdout = b"<plist><dict/></plist>".to_vec();
        for info in [
            "",
            "CodeDirectory flags=nonsense",
            "CodeDirectory flags=0x0 flags=0x10000(runtime)",
            "CodeDirectory flags=0x0\nCodeDirectory flags=0x10000(runtime)",
            "CodeDirectory flags=0x10000(runtime)",
            "CodeDirectory flags=0x10002(adhoc,runtime)",
            "CodeDirectory flags=0x2000(library-validation)",
        ] {
            output.stderr = info.as_bytes().to_vec();
            assert!(check_entitlements(Some(&output)).is_err(), "{info}");
        }
        output.stderr =
            b"CodeDirectory v=20500 size=450 flags=0x10000(runtime) hashes=3+7".to_vec();
        for value in ["<false/>", "<string>true</string>", "<integer>1</integer>"] {
            output.stdout = format!("<plist><dict><key>com.apple.security.cs.disable-library-validation</key>{value}</dict></plist>").into_bytes();
            assert!(check_entitlements(Some(&output)).is_err());
        }
        output.stdout = b"<plist><dict><key>com.apple.security.cs.disable-library-validation</key><true/></dict></plist>".to_vec();
        check_entitlements(Some(&output)).unwrap();
        output.stderr = b"CodeDirectory flags=0x12000(runtime,library-validation)".to_vec();
        assert!(check_entitlements(Some(&output)).is_err());
    }

    #[test]
    fn entitlements_require_a_known_resignable_electron_capability() {
        for name in [
            "com.apple.developer.networking.networkextension",
            "com.apple.application-identifier",
            "application-identifier",
            "com.apple.Attr.foo",
            "keychain-access-groups",
            "com.apple.security.application-groups",
            "aps-environment",
            "unknown-entitlement",
        ] {
            let mut output = valid_signature();
            output.stdout =
                format!("<plist><dict><key>{name}</key><true/></dict></plist>").into_bytes();
            assert!(check_entitlements(Some(&output)).is_err(), "{name}");
        }
        let mut output = valid_signature();
        output.stdout=b"<plist><dict><key>com.apple.security.cs.allow-jit</key><true/><key>com.apple.security.device.audio-input</key><true/></dict></plist>".to_vec();
        check_entitlements(Some(&output)).unwrap();
    }

    #[test]
    fn profile_presence_even_a_dangling_link_prevents_resigning() {
        let dir = std::env::temp_dir().join(tx_engine::next_tx_id("profile-policy"));
        let profile = dir.join("Contents/embedded.provisionprofile");
        std::fs::create_dir_all(profile.parent().unwrap()).unwrap();
        check_profile(&dir).unwrap();
        std::fs::write(&profile, []).unwrap();
        assert!(check_profile(&dir).is_err());
        #[cfg(unix)]
        {
            std::fs::remove_file(&profile).unwrap();
            std::os::unix::fs::symlink(dir.join("absent"), &profile).unwrap();
            assert!(check_profile(&dir).is_err());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
