use super::*;

/// Pure evaluator for the 4-stage macOS signature + product-identity + Gatekeeper gate.
pub fn evaluate_macos_codesign_gate(
    verify_ok: bool,
    verify_stderr: &str,
    bundle_id: Option<&str>,
    team_id: Option<&str>,
    spctl_ok: bool,
    spctl_stderr: &str,
    pin: &OfficialPublisherPin,
) -> CodeSignatureStatus {
    assess_bundle(verify_ok, verify_stderr, bundle_id, team_id, pin, || {
        Ok((spctl_ok, spctl_stderr.to_owned()))
    })
}

// Check identity before requesting Gatekeeper. A later system error must
// not obscure a definitive publisher or product mismatch.
fn assess_bundle(
    verify_ok: bool,
    verify_stderr: &str,
    bundle_id: Option<&str>,
    team_id: Option<&str>,
    pin: &OfficialPublisherPin,
    assess: impl FnOnce() -> Result<(bool, String), CodeSignatureStatus>,
) -> CodeSignatureStatus {
    if !verify_ok {
        let lower = verify_stderr.to_ascii_lowercase();
        if lower.contains("too many open files") {
            return CodeSignatureStatus::VerificationUnavailable {
                reason: "系统打开文件数达到上限，codesign 未能完成校验，请稍后重试。".into(),
            };
        }
        if lower.contains("code object is not signed at all") {
            return CodeSignatureStatus::UnsignedOrUnverified;
        }
        return CodeSignatureStatus::VerificationFailed {
            reason: format!("macOS codesign 完整性校验失败：{}", verify_stderr.trim()),
        };
    }

    if !pin.macos_bundle_ids.is_empty() {
        let Some(actual_bundle) = bundle_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return CodeSignatureStatus::VerificationFailed {
                reason: "应用包缺少受签名保护的 CFBundleIdentifier".into(),
            };
        };
        if !pin.macos_bundle_ids.iter().any(|b| b == actual_bundle) {
            let hint = if actual_bundle == "com.openai.chat" {
                "（检测到 ChatGPT Classic，非 Codex 桌面端）"
            } else {
                ""
            };
            return CodeSignatureStatus::VerificationFailed {
                reason: format!(
                    "CFBundleIdentifier 不匹配：实际 {actual_bundle}，期望 {:?}{hint}",
                    pin.macos_bundle_ids
                ),
            };
        }
    }

    if !pin.has_macos_pin() {
        return CodeSignatureStatus::VerificationFailed {
            reason: "尚未核验此应用的 macOS 发布者 Team ID 或包标识，无法确认官方来源。".into(),
        };
    }
    if let Some(ref expected_team) = pin.macos_team_id {
        match team_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(actual) if actual == expected_team => {}
            Some(actual) => {
                return CodeSignatureStatus::VerificationFailed {
                    reason: format!("TeamIdentifier 不匹配：实际 {actual}，期望 {expected_team}"),
                };
            }
            None => {
                return CodeSignatureStatus::VerificationFailed {
                    reason: "签名中未包含 TeamIdentifier".into(),
                };
            }
        }
    }

    let (spctl_ok, spctl_stderr) = match assess() {
        Ok(assessment) => assessment,
        Err(status) => return status,
    };
    if !spctl_ok {
        let trimmed = spctl_stderr.trim();
        if trimmed.to_ascii_lowercase().contains("too many open files") {
            return CodeSignatureStatus::VerificationUnavailable {
                reason: "Gatekeeper 评估因系统打开文件数达到上限而中断（并非签名无效），请关闭部分应用后重试。".into(),
            };
        }
        return CodeSignatureStatus::VerificationFailed {
            reason: format!("macOS Gatekeeper 拒绝该应用包：{trimmed}"),
        };
    }

    let team_suffix = team_id.map(|t| format!(" ({t})")).unwrap_or_default();
    CodeSignatureStatus::VerifiedOfficial {
        publisher: format!("{}{team_suffix}", pin.display_name),
    }
}

/// Extract `TeamIdentifier=<id>` from `codesign -dv --verbose=2` stderr output.
pub fn parse_macos_team_identifier(codesign_dv_stderr: &str) -> Option<String> {
    codesign_dv_stderr
        .lines()
        .find_map(|line| line.strip_prefix("TeamIdentifier="))
        .map(|val| val.trim().to_string())
        .filter(|val| !val.is_empty() && val != "not set")
}

/// Extract `CFBundleIdentifier` from either a binary (`bplist00`) or XML macOS `Info.plist`.
pub fn parse_plist_bundle_identifier(plist_bytes: &[u8]) -> Option<String> {
    asar_core::read_macos_plist_bundle_id(plist_bytes)
        .ok()
        .flatten()
}

/// Extract `<key>CFBundleIdentifier</key><string>...</string>` from an XML `Info.plist`.
pub fn parse_xml_bundle_identifier(plist_xml: &str) -> Option<String> {
    parse_plist_bundle_identifier(plist_xml.as_bytes()).or_else(|| {
        let key_pos = plist_xml.find("<key>CFBundleIdentifier</key>")?;
        let after_key = &plist_xml[key_pos + "<key>CFBundleIdentifier</key>".len()..];
        let start = after_key.find("<string>")? + "<string>".len();
        let rest = &after_key[start..];
        let end = rest.find("</string>")?;
        let id = rest[..end].trim();
        (!id.is_empty()).then(|| id.to_string())
    })
}

#[cfg(target_os = "macos")]
fn try_raise_nofile_soft_limit(min_soft: u64) {
    #[repr(C)]
    struct RLimit {
        rlim_cur: u64,
        rlim_max: u64,
    }
    const RLIMIT_NOFILE: i32 = 8;
    const RLIM_INFINITY: u64 = u64::MAX >> 1;
    extern "C" {
        fn getrlimit(resource: i32, rlp: *mut RLimit) -> i32;
        fn setrlimit(resource: i32, rlp: *const RLimit) -> i32;
    }
    let mut lim = RLimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `lim` is a valid stack struct matching Darwin `struct rlimit`.
    unsafe {
        if getrlimit(RLIMIT_NOFILE, &mut lim) == 0 {
            let target = if lim.rlim_max >= RLIM_INFINITY {
                min_soft
            } else {
                min_soft.min(lim.rlim_max)
            };
            if lim.rlim_cur < target {
                lim.rlim_cur = target;
                let _ = setrlimit(RLIMIT_NOFILE, &lim);
            }
        }
    }
}

/// Verify the sealed resources and nested code, independently of publisher trust.
/// Callers must check the exit status as well as process execution.
#[cfg(target_os = "macos")]
pub fn check_macos_resource_seal(
    bundle_root: &Path,
) -> Result<tx_engine::ProcessCaptureOutput, tx_engine::ProcessCaptureError> {
    // Keep the public seal-only check's typed capture errors for Finder scans.
    let mut cmd = bundle_command(bundle_root, CODESIGN, SEAL_ARGS);
    super::probe::capture_seal(&mut cmd, &probe_config())
}

#[cfg(any(target_os = "macos", test))]
const CODESIGN: &str = "/usr/bin/codesign";
#[cfg(any(target_os = "macos", test))]
const SEAL_ARGS: &[&str] = &["--verify", "--deep", "--strict"];

#[cfg(target_os = "macos")]
fn bundle_command(bundle_root: &Path, program: &str, args: &[&str]) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args)
        .arg(bundle_root)
        .stdin(std::process::Stdio::null());
    cmd
}

#[cfg(target_os = "macos")]
fn probe_config() -> tx_engine::ProcessCaptureConfig {
    tx_engine::ProcessCaptureConfig::default()
        .with_total_timeout(std::time::Duration::from_secs(30))
        .with_max_bytes(512 * 1024, 512 * 1024)
}

#[cfg(target_os = "macos")]
pub(super) fn verify_macos_bundle(
    bundle_root: &Path,
    pin: &OfficialPublisherPin,
) -> CodeSignatureStatus {
    let cfg = probe_config();
    verify_bundle_with(
        pin,
        || std::fs::read(bundle_root.join("Contents/Info.plist")),
        |program, args| {
            if program == "/usr/sbin/spctl" {
                try_raise_nofile_soft_limit(32_768);
            }
            super::probe::capture(&mut bundle_command(bundle_root, program, args), &cfg)
        },
    )
}

#[cfg(any(target_os = "macos", test))]
fn verify_bundle_with(
    pin: &OfficialPublisherPin,
    plist: impl FnOnce() -> std::io::Result<Vec<u8>>,
    mut run: impl FnMut(&str, &[&str]) -> std::io::Result<tx_engine::ProcessCaptureOutput>,
) -> CodeSignatureStatus {
    let unavailable = |stage: &str| CodeSignatureStatus::VerificationUnavailable {
        reason: format!("macOS {stage} 未完成，请稍后重试。"),
    };
    let verify = match run(CODESIGN, SEAL_ARGS) {
        Ok(out) if out.exit_code.is_some() => out,
        Ok(_) => return unavailable("codesign 完整性校验"),
        Err(err) => return unavailable(&format!("codesign 完整性校验（{err}）")),
    };
    if !verify.success {
        return evaluate_macos_codesign_gate(
            false,
            &verify.stderr_text(),
            None,
            None,
            false,
            "",
            pin,
        );
    }

    let Some(bundle_id) = plist()
        .ok()
        .and_then(|bytes| asar_core::read_macos_plist_bundle_id(&bytes).ok())
    else {
        return unavailable("Info.plist 读取");
    };
    let details = match run(CODESIGN, &["-dv", "--verbose=2"]) {
        Ok(out) if out.success && !out.stderr_truncated => out,
        Ok(_) => return unavailable("codesign 签名详情读取"),
        Err(err) => return unavailable(&format!("codesign 签名详情读取（{err}）")),
    };
    let team = parse_macos_team_identifier(&details.stderr_text());
    assess_bundle(true, "", bundle_id.as_deref(), team.as_deref(), pin, || {
        let spctl = run("/usr/sbin/spctl", &["--assess", "--type", "execute"])
            .map_err(|err| unavailable(&format!("Gatekeeper 评估（{err}）")))?;
        if spctl.exit_code.is_none() {
            return Err(unavailable("Gatekeeper 评估"));
        }
        let stderr = spctl.stderr_text();
        Ok((spctl.success, stderr))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_exhaustion_during_codesign_is_not_a_rejection() {
        let pin = OfficialPublisherPin::openai_codex();
        let status = evaluate_macos_codesign_gate(
            false,
            "/Applications/Test.app: Too many open files",
            None,
            None,
            false,
            "",
            &pin,
        );
        assert!(
            !matches!(status, CodeSignatureStatus::VerificationFailed { .. }),
            "{status:?}"
        );
        assert!(matches!(
            status,
            CodeSignatureStatus::VerificationUnavailable { .. }
        ));
    }

    fn fixture_plist() -> Vec<u8> {
        br#"<plist><dict><key>CFBundleIdentifier</key><string>com.openai.codex</string></dict></plist>"#.to_vec()
    }

    fn output(success: bool, stderr: &str) -> tx_engine::ProcessCaptureOutput {
        tx_engine::ProcessCaptureOutput {
            exit_code: Some(if success { 0 } else { 1 }),
            success,
            stderr: stderr.as_bytes().to_vec(),
            stdout: Vec::new(),
            stderr_total_bytes: stderr.len(),
            stdout_total_bytes: 0,
            stderr_truncated: false,
            stdout_truncated: false,
        }
    }

    #[test]
    fn interrupted_apple_tools_do_not_report_invalid_signatures_or_missing_team_ids() {
        let probes: [(&str, &[&str]); 3] = [
            ("/usr/bin/codesign", &["--verify", "--deep", "--strict"]),
            ("/usr/bin/codesign", &["-dv", "--verbose=2"]),
            ("/usr/sbin/spctl", &["--assess", "--type", "execute"]),
        ];
        for interrupted in 0..=3 {
            let mut calls = 0;
            let result = verify_bundle_with(
                &OfficialPublisherPin::openai_codex(),
                || Ok(fixture_plist()),
                |program, args| {
                    let step = calls;
                    calls += 1;
                    assert_eq!((program, args), probes[step]);
                    if step == interrupted {
                        return Err(std::io::ErrorKind::TimedOut.into());
                    }
                    Ok(output(true, "TeamIdentifier=2DC432GLL2"))
                },
            );
            if interrupted == 3 {
                assert!(matches!(
                    result,
                    CodeSignatureStatus::VerifiedOfficial { .. }
                ));
            } else {
                assert!(matches!(
                    result,
                    CodeSignatureStatus::VerificationUnavailable { .. }
                ));
            }
            assert_eq!(calls, (interrupted + 1).min(3));
        }
    }

    #[test]
    fn incomplete_identity_read_and_definitive_denials_stop_at_the_correct_stage() {
        let pin = OfficialPublisherPin::openai_codex();
        let inspect = |details: tx_engine::ProcessCaptureOutput| {
            verify_bundle_with(
                &pin,
                || Ok(fixture_plist()),
                |program, args| {
                    assert_eq!(program, CODESIGN);
                    Ok(if args == SEAL_ARGS {
                        output(true, "")
                    } else {
                        details.clone()
                    })
                },
            )
        };
        assert!(matches!(
            inspect(output(false, "failed")),
            CodeSignatureStatus::VerificationUnavailable { .. }
        ));
        let mut partial = output(true, "TeamIdentifier=2DC432GLL2");
        partial.stderr_truncated = true;
        assert!(matches!(
            inspect(partial),
            CodeSignatureStatus::VerificationUnavailable { .. }
        ));
        assert!(matches!(
            inspect(output(true, "TeamIdentifier=OTHER")),
            CodeSignatureStatus::VerificationFailed { .. }
        ));
        assert!(matches!(
            inspect(output(true, "TeamIdentifier=not set")),
            CodeSignatureStatus::VerificationFailed { .. }
        ));
        let gate = |reason: &str| {
            verify_bundle_with(
                &pin,
                || Ok(fixture_plist()),
                |program, _| {
                    Ok(if program == CODESIGN {
                        output(true, "TeamIdentifier=2DC432GLL2")
                    } else {
                        output(false, reason)
                    })
                },
            )
        };
        assert!(matches!(
            gate("Too many open files"),
            CodeSignatureStatus::VerificationUnavailable { .. }
        ));
        assert!(matches!(
            gate("rejected"),
            CodeSignatureStatus::VerificationFailed { .. }
        ));
    }
}
