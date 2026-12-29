//! Platform official code-signature verification (`SignatureVerifier` implementation):
//! - Windows: Authenticode verification via `Get-AuthenticodeSignature -LiteralPath` with
//!   pinned Subject + Issuer DN components, compatible with AppLocker / WDAC PowerShell
//!   `ConstrainedLanguage` mode (plain hashtable JSON projection, explicit module import).
//! - macOS: 4-stage gate (`codesign --verify --deep --strict` -> signature-backed
//!   `CFBundleIdentifier` check preventing cross-product confusion within the same Team ID
//!   -> `TeamIdentifier` check -> `RLIMIT_NOFILE` raise + `spctl --assess --type execute`).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::baseline::{CodeSignatureStatus, SignatureVerifier};

/// Single Windows Authenticode signer profile (e.g. Microsoft Store MSIX re-signing CA vs
/// direct vendor EV/Trusted Signing PE certificate).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WindowsPublisherProfile {
    pub label: String,
    #[serde(default)]
    pub subject_exact: Vec<String>,
    #[serde(default)]
    pub subject_required_components: Vec<String>,
    #[serde(default)]
    pub issuer_required_prefixes: Vec<String>,
    #[serde(default)]
    pub issuer_required_exact: Vec<String>,
    #[serde(default)]
    pub require_product_identity: bool,
}

/// Pinned official publisher identity for a managed desktop application.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OfficialPublisherPin {
    pub display_name: String,
    #[serde(default)]
    pub windows_subject_exact: Vec<String>,
    #[serde(default)]
    pub windows_subject_required_components: Vec<String>,
    #[serde(default)]
    pub windows_issuer_required_prefixes: Vec<String>,
    #[serde(default)]
    pub windows_issuer_required_exact: Vec<String>,
    #[serde(default)]
    pub windows_additional_profiles: Vec<WindowsPublisherProfile>,
    #[serde(default)]
    pub windows_expected_appx_identity: Option<String>,
    #[serde(default)]
    pub windows_expected_package_marker: Option<String>,
    #[serde(default)]
    pub windows_allow_developer_msix: bool,
    pub macos_team_id: Option<String>,
    #[serde(default)]
    pub macos_bundle_ids: Vec<String>,
}

impl OfficialPublisherPin {
    /// Pinned official publisher anchor for OpenAI Codex Desktop:
    /// - Windows Store MSIX package publisher GUID (`CN=50BDFD77-...` / `Microsoft Marketplace CA`)
    /// - Windows official OpenAI Codex PE binary (`CN="OpenAI OpCo, LLC"`, `O="OpenAI OpCo, LLC"`,
    ///   issued by `Microsoft ID Verified CS AOC CA*` or `Microsoft ID Verified CS EOC CA 03/04`
    ///   with `O=Microsoft Corporation`), corroborated
    ///   with product identity (`OpenAI.Codex` / `codex` package metadata) so ChatGPT Classic
    ///   cannot spoof Codex.
    /// - macOS Apple Developer Team `2DC432GLL2` + `com.openai.codex` (explicitly excluding
    ///   ChatGPT Classic `com.openai.chat` which shares the same Team ID).
    pub fn openai_codex() -> Self {
        let aoc = WindowsPublisherProfile {
            label: "OpenAI OpCo, LLC (Microsoft Trusted Signing)".into(),
            subject_exact: vec![],
            subject_required_components: vec![
                "cn=openai opco, llc".into(),
                "o=openai opco, llc".into(),
            ],
            issuer_required_prefixes: vec!["cn=microsoft id verified cs aoc ca".into()],
            issuer_required_exact: vec!["o=microsoft corporation".into()],
            require_product_identity: true,
        };
        // Signed Codex launchers use EOC CA 03 (26.1212.32238) and 04 (26.1209.22210).
        // Keep the full issuer CN pinned for each observed certificate chain.
        let [eoc03, eoc04] = ["03", "04"].map(|id| WindowsPublisherProfile {
            issuer_required_prefixes: vec![],
            issuer_required_exact: vec![
                format!("cn=microsoft id verified cs eoc ca {id}"),
                "o=microsoft corporation".into(),
            ],
            ..aoc.clone()
        });
        Self {
            display_name: "OpenAI Codex Official".into(),
            windows_subject_exact: vec!["cn=50bdfd77-8903-4850-9ffe-6e8522f64d5b".into()],
            windows_subject_required_components: vec![],
            windows_issuer_required_prefixes: vec!["cn=microsoft marketplace ca".into()],
            windows_issuer_required_exact: vec!["o=microsoft corporation".into()],
            windows_additional_profiles: vec![aoc, eoc03, eoc04],
            windows_expected_appx_identity: Some("OpenAI.Codex".into()),
            windows_expected_package_marker: Some("codex".into()),
            windows_allow_developer_msix: false,
            macos_team_id: Some("2DC432GLL2".into()),
            macos_bundle_ids: vec!["com.openai.codex".into()],
        }
    }

    /// Hardware-verified official publisher anchor for Anthropic Claude Desktop on Windows
    /// (verified against stock Windows `Claude_18.35363.2.0` Developer-signed MSIX and
    /// `Claude.exe` signed by `CN="Anthropic, PBC", O="Anthropic, PBC"` via
    /// `DigiCert Trusted G4 Code Signing RSA4096 SHA384 2021 CA1`).
    pub fn anthropic_claude_windows() -> Self {
        Self {
            display_name: "Anthropic Claude Official".into(),
            windows_subject_exact: vec![],
            windows_subject_required_components: vec![
                "cn=anthropic, pbc".into(),
                "o=anthropic, pbc".into(),
            ],
            windows_issuer_required_prefixes: vec!["cn=digicert trusted g4 code signing".into()],
            windows_issuer_required_exact: vec!["o=digicert, inc.".into()],
            windows_additional_profiles: vec![],
            windows_expected_appx_identity: Some("Claude".into()),
            windows_expected_package_marker: Some("claude".into()),
            windows_allow_developer_msix: true,
            macos_team_id: None,
            macos_bundle_ids: vec!["com.anthropic.claudefordesktop".into()],
        }
    }

    /// Build a verified publisher pin for Anthropic Claude Desktop from hardware-verified
    /// Windows Authenticode Subject/Issuer DN components and/or macOS Team ID.
    /// Pre-pins the official macOS bundle ID (`com.anthropic.claudefordesktop`).
    pub fn anthropic_claude(
        windows_subject_required_components: Vec<String>,
        windows_issuer_required_exact: Vec<String>,
        macos_team_id: Option<String>,
    ) -> Self {
        Self {
            display_name: "Anthropic Claude Official".into(),
            windows_subject_exact: vec![],
            windows_subject_required_components,
            windows_issuer_required_prefixes: vec![],
            windows_issuer_required_exact,
            windows_additional_profiles: vec![],
            windows_expected_appx_identity: None,
            windows_expected_package_marker: Some("claude".into()),
            windows_allow_developer_msix: false,
            macos_team_id,
            macos_bundle_ids: vec!["com.anthropic.claudefordesktop".into()],
        }
    }

    /// Hardware-verified official publisher anchor for Google Antigravity Desktop on Windows
    /// (verified against stock Windows `Antigravity.exe` v2.39.0 signed by
    /// `CN=Google LLC, O=Google LLC` via `DigiCert Trusted G4 Code Signing RSA4096 SHA384 2021 CA1`),
    /// corroborated with product identity (`antigravity` in `app.asar` `package.json`) so other
    /// Google LLC binaries cannot spoof Antigravity.
    /// Pre-pins the official macOS App bundle ID (`com.google.antigravity`, excluding
    /// `com.google.antigravity-ide`).
    pub fn google_antigravity_windows() -> Self {
        Self {
            display_name: "Google Antigravity Official".into(),
            windows_subject_exact: vec![],
            windows_subject_required_components: vec![],
            windows_issuer_required_prefixes: vec![],
            windows_issuer_required_exact: vec![],
            windows_additional_profiles: vec![WindowsPublisherProfile {
                label: "Google LLC (DigiCert Trusted G4 Code Signing)".into(),
                subject_exact: vec![],
                subject_required_components: vec!["cn=google llc".into(), "o=google llc".into()],
                issuer_required_prefixes: vec!["cn=digicert trusted g4 code signing".into()],
                issuer_required_exact: vec!["o=digicert, inc.".into()],
                require_product_identity: true,
            }],
            windows_expected_appx_identity: None,
            windows_expected_package_marker: Some("antigravity".into()),
            windows_allow_developer_msix: false,
            macos_team_id: None,
            macos_bundle_ids: vec!["com.google.antigravity".into()],
        }
    }

    /// Build a verified publisher pin for Antigravity Desktop from hardware-verified
    /// Windows Authenticode Subject/Issuer DN components and/or macOS Team ID + Bundle IDs.
    pub fn antigravity(
        windows_subject_required_components: Vec<String>,
        windows_issuer_required_exact: Vec<String>,
        macos_team_id: Option<String>,
        macos_bundle_ids: Vec<String>,
    ) -> Self {
        Self {
            display_name: "Antigravity Official".into(),
            windows_subject_exact: vec![],
            windows_subject_required_components,
            windows_issuer_required_prefixes: vec![],
            windows_issuer_required_exact,
            windows_additional_profiles: vec![],
            windows_expected_appx_identity: None,
            windows_expected_package_marker: Some("antigravity".into()),
            windows_allow_developer_msix: false,
            macos_team_id,
            macos_bundle_ids,
        }
    }

    /// Returns true only when this pin constrains Windows publisher identity.
    pub fn has_windows_pin(&self) -> bool {
        !self.windows_subject_exact.is_empty()
            || !self.windows_subject_required_components.is_empty()
            || !self.windows_additional_profiles.is_empty()
    }

    pub fn has_macos_pin(&self) -> bool {
        self.macos_team_id
            .as_deref()
            .is_some_and(|team| !team.trim().is_empty())
            && self.macos_bundle_ids.iter().any(|id| !id.trim().is_empty())
    }
}

mod authenticode;
mod macos;
#[cfg(any(windows, target_os = "macos", test))]
mod probe;
mod store;
#[cfg(test)]
mod tests;

pub use authenticode::*;
pub use macos::*;
pub use store::*;

/// Production platform `SignatureVerifier` backed by Windows Authenticode and macOS
/// `codesign` + `spctl`, pinned to an explicit `OfficialPublisherPin`.
#[derive(Debug, Clone)]
pub struct PlatformSignatureVerifier {
    pin: OfficialPublisherPin,
}

impl PlatformSignatureVerifier {
    /// The family and version come from the exact AppX registration whose
    /// publisher, signature and physical root passed the provenance check.
    #[cfg(windows)]
    pub fn verified_store_registration(
        &self,
        package_root: &Path,
        expected_package_name: &str,
    ) -> crate::Result<Option<WindowsStorePackageProbe>> {
        Self::registration_from(|registration| {
            verify_windows_store_package_provenance(
                package_root,
                expected_package_name,
                &self.pin,
                registration,
            )
        })
    }

    #[cfg(any(windows, test))]
    fn registration_from(
        verify: impl FnOnce(&mut Option<WindowsStorePackageProbe>) -> CodeSignatureStatus,
    ) -> crate::Result<Option<WindowsStorePackageProbe>> {
        let mut registration = None;
        let status = verify(&mut registration);
        status.require_completed()?;
        Ok(registration.filter(|_| matches!(status, CodeSignatureStatus::VerifiedOfficial { .. })))
    }

    pub fn new(pin: OfficialPublisherPin) -> Self {
        Self { pin }
    }

    pub fn has_macos_pin(&self) -> bool {
        self.pin.has_macos_pin()
    }

    pub fn for_openai_codex() -> Self {
        Self::new(OfficialPublisherPin::openai_codex())
    }

    pub fn for_anthropic_claude() -> Self {
        // Verified on Claude 19.9903.1 and 19.39161.4 universal. Keep the exact product ID.
        Self::new(OfficialPublisherPin {
            macos_team_id: Some("Q6L2SF6YDW".into()),
            ..OfficialPublisherPin::anthropic_claude_windows()
        })
    }

    pub fn for_google_antigravity() -> Self {
        // Verified on Antigravity App 2.38.0 and 2.42.0 on arm64 and x86_64. Keep the exact product ID.
        Self::new(OfficialPublisherPin {
            macos_team_id: Some("EQHXZ8M8AV".into()),
            ..OfficialPublisherPin::google_antigravity_windows()
        })
    }
}

impl SignatureVerifier for PlatformSignatureVerifier {
    fn requires_executable(&self) -> bool {
        cfg!(windows) && self.pin.has_windows_pin()
    }

    fn verify_installation(
        &self,
        install_root: &Path,
        exe_path: Option<&Path>,
    ) -> CodeSignatureStatus {
        #[cfg(windows)]
        {
            match exe_path {
                Some(exe) => verify_windows_authenticode(install_root, exe, &self.pin),
                None => CodeSignatureStatus::UnsignedOrUnverified,
            }
        }
        #[cfg(target_os = "macos")]
        {
            let _ = exe_path;
            verify_macos_bundle(install_root, &self.pin)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = (install_root, exe_path, &self.pin);
            CodeSignatureStatus::UnsignedOrUnverified
        }
    }

    fn verify_store_package_provenance(
        &self,
        package_root: &Path,
        expected_package_name: &str,
    ) -> CodeSignatureStatus {
        #[cfg(windows)]
        {
            verify_windows_store_package_provenance(
                package_root,
                expected_package_name,
                &self.pin,
                &mut None,
            )
        }
        #[cfg(not(windows))]
        {
            let _ = (package_root, expected_package_name);
            CodeSignatureStatus::UnsignedOrUnverified
        }
    }

    fn verify_extracted_msix_provenance(
        &self,
        package_root: &Path,
        expected_package_name: &str,
    ) -> CodeSignatureStatus {
        #[cfg(windows)]
        {
            verify_windows_extracted_msix_provenance(package_root, expected_package_name, &self.pin)
        }
        #[cfg(not(windows))]
        {
            let _ = (package_root, expected_package_name);
            CodeSignatureStatus::UnsignedOrUnverified
        }
    }

    fn discover_store_package_roots(&self, expected_package_name: &str) -> Vec<PathBuf> {
        #[cfg(windows)]
        {
            discover_windows_store_package_roots(
                expected_package_name,
                self.pin.windows_allow_developer_msix,
            )
        }
        #[cfg(not(windows))]
        {
            let _ = expected_package_name;
            Vec::new()
        }
    }

    fn verify_unpacked_pe_authenticode(&self, pe_path: &Path) -> bool {
        #[cfg(windows)]
        {
            verify_windows_pe_wintrust(pe_path)
        }
        #[cfg(not(windows))]
        {
            let _ = pe_path;
            false
        }
    }
}
