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

/// Read-only status for compatibility reports. Never authorizes a write.
pub fn macos_bundle_write_restriction(target: &InstallTargetFiles) -> Option<&'static str> {
    if cfg!(target_os = "macos") && executable_bundle(&target.install_root) {
        return publisher_restriction(&target.app);
    }
    None
}

/// Called under the installation lock, after recovery and before planning a new patch.
/// Restoring the exact original backup never re-signs or runs this preflight.
pub fn preflight_macos_bundle_write(target: &InstallTargetFiles) -> Result<()> {
    #[cfg(target_os = "macos")]
    if target.app == "claude" && executable_bundle(&target.install_root) {
        let cfg = tx_engine::ProcessCaptureConfig::default()
            .with_total_timeout(std::time::Duration::from_secs(5))
            .with_max_bytes(64 * 1024, 64 * 1024);
        let mut command = std::process::Command::new("/usr/bin/codesign");
        command
            .args(["--display", "--entitlements", "-"])
            .arg(&target.install_root)
            .stdin(std::process::Stdio::null());
        let captured = tx_engine::run_command_captured(&mut command, &cfg);
        check_entitlements(captured.as_ref().ok())?;
    }
    if let Some(reason) = macos_bundle_write_restriction(target) {
        return Err(refused(reason));
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn check_entitlements(output: Option<&tx_engine::ProcessCaptureOutput>) -> Result<()> {
    const UNSURE: &str =
        "无法确认 Claude 的 macOS 权限，已停止修改。请使用远程 MCP 或「服务」菜单。";
    let data = output
        .filter(|o| o.success && !o.stdout_truncated && !o.stderr_truncated)
        .ok_or_else(|| refused(UNSURE))?;
    let plist = plist::Value::from_reader(std::io::Cursor::new(&data.stdout))
        .map_err(|_| refused(UNSURE))?;
    let dict = plist.as_dictionary().ok_or_else(|| refused(UNSURE))?;
    if dict.contains_key("com.apple.security.virtualization") {
        return Err(refused("Claude.app 含有 Cowork 虚拟化权限，本地重签可能导致无法启动。请使用远程 MCP 或「服务」菜单。"));
    }
    Ok(())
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
        assert!(publisher_restriction("codex").is_none());
        for app in ["claude", "antigravity", "unknown"] {
            assert!(publisher_restriction(app).is_some());
        }
    }

    #[test]
    fn claude_entitlement_errors_and_cowork_fail_closed() {
        assert!(check_entitlements(None).is_err());
        let mut output = tx_engine::ProcessCaptureOutput {
            success: true,
            exit_code: Some(0),
            stdout: Vec::new(),
            stderr: Vec::new(),
            stdout_truncated: false,
            stderr_truncated: false,
            stdout_total_bytes: 0,
            stderr_total_bytes: 0,
        };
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
        output.success = false;
        assert!(check_entitlements(Some(&output)).is_err());
        output.success = true;
        output.stdout_truncated = true;
        assert!(check_entitlements(Some(&output)).is_err());
    }
}
