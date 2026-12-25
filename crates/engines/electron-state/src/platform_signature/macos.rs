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
    if !verify_ok {
        let lower = verify_stderr.to_ascii_lowercase();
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

    if !spctl_ok {
        let trimmed = spctl_stderr.trim();
        if trimmed.to_ascii_lowercase().contains("too many open files") {
            return CodeSignatureStatus::VerificationFailed {
                reason: format!(
                    "Gatekeeper 评估因系统打开文件数达到上限而中断（并非签名无效），请关闭部分占用句柄的程序或提高 maxfiles 后重试：{trimmed}"
                ),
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
    let mut cmd = std::process::Command::new("/usr/bin/codesign");
    cmd.args(["--verify", "--deep", "--strict"])
        .arg(bundle_root)
        .stdin(std::process::Stdio::null());
    let cfg = tx_engine::ProcessCaptureConfig::default()
        .with_total_timeout(std::time::Duration::from_secs(30))
        .with_max_bytes(512 * 1024, 512 * 1024);
    tx_engine::run_command_captured(&mut cmd, &cfg)
}

#[cfg(target_os = "macos")]
pub(super) fn verify_macos_bundle(
    bundle_root: &Path,
    pin: &OfficialPublisherPin,
) -> CodeSignatureStatus {
    use std::process::{Command, Stdio};
    use std::time::Duration;
    use tx_engine::{run_command_captured, ProcessCaptureConfig};

    let cfg = ProcessCaptureConfig::default()
        .with_total_timeout(Duration::from_secs(30))
        .with_max_bytes(512 * 1024, 512 * 1024);

    let verify_out = match check_macos_resource_seal(bundle_root) {
        Ok(out) => out,
        Err(err) => {
            return CodeSignatureStatus::VerificationFailed {
                reason: format!("执行 codesign 校验失败：{err}"),
            };
        }
    };
    let verify_stderr = verify_out.stderr_text();
    if !verify_out.success {
        return evaluate_macos_codesign_gate(false, &verify_stderr, None, None, false, "", pin);
    }

    let plist_path = bundle_root.join("Contents").join("Info.plist");
    let bundle_id = std::fs::read(&plist_path)
        .ok()
        .and_then(|bytes| parse_plist_bundle_identifier(&bytes));

    let mut dv_cmd = Command::new("/usr/bin/codesign");
    dv_cmd
        .args(["-dv", "--verbose=2"])
        .arg(bundle_root)
        .stdin(Stdio::null());
    let dv_out = run_command_captured(&mut dv_cmd, &cfg).ok();
    let team_id = dv_out
        .as_ref()
        .filter(|o| o.success && !o.stderr_truncated)
        .and_then(|o| parse_macos_team_identifier(&o.stderr_text()));

    try_raise_nofile_soft_limit(32_768);
    let mut spctl_cmd = Command::new("/usr/sbin/spctl");
    spctl_cmd
        .args(["--assess", "--type", "execute"])
        .arg(bundle_root)
        .stdin(Stdio::null());
    let spctl_out = match run_command_captured(&mut spctl_cmd, &cfg) {
        Ok(out) => out,
        Err(err) => {
            return CodeSignatureStatus::VerificationFailed {
                reason: format!("执行 spctl 评估失败：{err}"),
            };
        }
    };
    let spctl_stderr = spctl_out.stderr_text();

    evaluate_macos_codesign_gate(
        true,
        &verify_stderr,
        bundle_id.as_deref(),
        team_id.as_deref(),
        spctl_out.success,
        &spctl_stderr,
        pin,
    )
}
