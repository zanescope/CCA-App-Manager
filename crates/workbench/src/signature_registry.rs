//! Application-scoped `SignatureVerifier` registry decoupling production OS signature
//! verification (`PlatformSignatureVerifier`) from deterministic test fixtures.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use electron_state::{
    CodeSignatureStatus, ConservativeDefaultSignatureVerifier, OfficialPublisherPin,
    PlatformSignatureVerifier, SignatureVerifier,
};

struct ArcSignatureVerifier(Arc<dyn SignatureVerifier + Send + Sync>);

impl SignatureVerifier for ArcSignatureVerifier {
    fn verify_installation(
        &self,
        install_root: &Path,
        exe_path: Option<&Path>,
    ) -> CodeSignatureStatus {
        self.0.verify_installation(install_root, exe_path)
    }

    fn verify_store_package_provenance(
        &self,
        package_root: &Path,
        expected_package_name: &str,
    ) -> CodeSignatureStatus {
        self.0
            .verify_store_package_provenance(package_root, expected_package_name)
    }

    fn verify_extracted_msix_provenance(
        &self,
        package_root: &Path,
        expected_package_name: &str,
    ) -> CodeSignatureStatus {
        self.0
            .verify_extracted_msix_provenance(package_root, expected_package_name)
    }

    fn discover_store_package_roots(&self, expected_package_name: &str) -> Vec<PathBuf> {
        self.0.discover_store_package_roots(expected_package_name)
    }

    fn verify_unpacked_pe_authenticode(&self, pe_path: &Path) -> bool {
        self.0.verify_unpacked_pe_authenticode(pe_path)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureVerifierPolicy {
    /// Production desktop policy: routes apps with hardware-verified official publisher anchors
    /// (`claude`, `codex`, `antigravity`, plus any explicitly registered custom pins) through
    /// real OS Authenticode / macOS `codesign`+`spctl` verification, and falls back conservatively
    /// to `UnsignedOrUnverified` for any unknown or unpinned app.
    Production,
    /// Conservative deterministic policy for synthetic unsigned test fixtures.
    Conservative,
}

#[derive(Clone)]
pub struct SignatureVerifierRegistry {
    policy: SignatureVerifierPolicy,
    custom_pins: BTreeMap<String, OfficialPublisherPin>,
    custom_verifiers: BTreeMap<String, Arc<dyn SignatureVerifier + Send + Sync>>,
}

impl std::fmt::Debug for SignatureVerifierRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignatureVerifierRegistry")
            .field("policy", &self.policy)
            .field("custom_pins", &self.custom_pins)
            .field("custom_verifiers_count", &self.custom_verifiers.len())
            .finish()
    }
}

impl SignatureVerifierRegistry {
    pub fn production() -> Self {
        Self {
            policy: SignatureVerifierPolicy::Production,
            custom_pins: BTreeMap::new(),
            custom_verifiers: BTreeMap::new(),
        }
    }

    pub fn conservative() -> Self {
        Self {
            policy: SignatureVerifierPolicy::Conservative,
            custom_pins: BTreeMap::new(),
            custom_verifiers: BTreeMap::new(),
        }
    }

    /// Register an explicit hardware-verified official publisher pin for `app` (e.g. `"claude"` or
    /// `"antigravity"`). Active when policy is `Production`.
    pub fn with_pin(mut self, app: impl Into<String>, pin: OfficialPublisherPin) -> Self {
        self.custom_pins.insert(app.into(), pin);
        self
    }

    /// Inject a custom `SignatureVerifier` for `app` (primarily for deterministic integration
    /// tests exercising verified official Store/upgrade pipelines without live OS certificates).
    pub fn with_verifier_override(
        mut self,
        app: impl Into<String>,
        verifier: Arc<dyn SignatureVerifier + Send + Sync>,
    ) -> Self {
        self.custom_verifiers.insert(app.into(), verifier);
        self
    }

    pub fn policy(&self) -> SignatureVerifierPolicy {
        self.policy
    }

    pub fn has_active_pin(&self, app: &str) -> bool {
        if self.policy != SignatureVerifierPolicy::Production {
            return false;
        }
        if let Some(pin) = self.custom_pins.get(app) {
            return !cfg!(target_os = "macos") || pin.has_macos_pin();
        }
        crate::client_adapter::ClientAdapter::find(app)
            .and_then(|client| client.pinned_verifier)
            .is_some_and(|build| !cfg!(target_os = "macos") || build().has_macos_pin())
    }

    pub fn verifier_for(&self, app: &str) -> Box<dyn SignatureVerifier> {
        if let Some(verifier) = self.custom_verifiers.get(app) {
            return Box::new(ArcSignatureVerifier(Arc::clone(verifier)));
        }
        match self.policy {
            SignatureVerifierPolicy::Production => {
                if let Some(pin) = self.custom_pins.get(app) {
                    return Box::new(PlatformSignatureVerifier::new(pin.clone()));
                }
                if let Some(build) = crate::client_adapter::ClientAdapter::find(app)
                    .and_then(|client| client.pinned_verifier)
                {
                    Box::new(build())
                } else {
                    Box::new(ConservativeDefaultSignatureVerifier)
                }
            }
            SignatureVerifierPolicy::Conservative => Box::new(ConservativeDefaultSignatureVerifier),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use electron_state::{
        evaluate_authenticode_report, parse_authenticode_json, CodeSignatureStatus,
    };

    #[test]
    fn production_registry_uses_platform_verifier_for_codex_and_supports_custom_pins() {
        let prod = SignatureVerifierRegistry::production();
        assert_eq!(prod.policy(), SignatureVerifierPolicy::Production);
        assert!(prod.has_active_pin("codex"));
        assert_eq!(prod.has_active_pin("claude"), !cfg!(target_os = "macos"));
        assert_eq!(
            prod.has_active_pin("antigravity"),
            !cfg!(target_os = "macos")
        );
        assert!(!prod.has_active_pin("unknown-app"));

        // Unpinned apps remain conservative (`UnsignedOrUnverified`).
        let unpinned = prod.verifier_for("unknown-app");
        assert_eq!(
            unpinned.verify_installation(std::path::Path::new("."), None),
            CodeSignatureStatus::UnsignedOrUnverified
        );
        // Codex, Claude & Antigravity route to PlatformSignatureVerifier and fail safely (never VerifiedOfficial):
        // on macOS `codesign --verify` inspects the bundle root `"."` and reports VerificationFailed;
        // on Windows/Linux a missing `exe_path` returns UnsignedOrUnverified.
        let codex = prod.verifier_for("codex");
        let claude = prod.verifier_for("claude");
        let ag = prod.verifier_for("antigravity");
        #[cfg(target_os = "macos")]
        {
            assert!(matches!(
                codex.verify_installation(std::path::Path::new("."), None),
                CodeSignatureStatus::VerificationFailed { .. }
            ));
            assert!(matches!(
                claude.verify_installation(std::path::Path::new("."), None),
                CodeSignatureStatus::VerificationFailed { .. }
            ));
            assert!(matches!(
                ag.verify_installation(std::path::Path::new("."), None),
                CodeSignatureStatus::VerificationFailed { .. }
            ));
        }
        #[cfg(not(target_os = "macos"))]
        {
            assert_eq!(
                codex.verify_installation(std::path::Path::new("."), None),
                CodeSignatureStatus::UnsignedOrUnverified
            );
            assert_eq!(
                claude.verify_installation(std::path::Path::new("."), None),
                CodeSignatureStatus::UnsignedOrUnverified
            );
            assert_eq!(
                ag.verify_installation(std::path::Path::new("."), None),
                CodeSignatureStatus::UnsignedOrUnverified
            );
        }

        // Registering an explicit hardware-verified pin activates production verification for custom apps!
        let claude_pin = OfficialPublisherPin::anthropic_claude(
            vec!["o=anthropic pbc".into(), "cn=anthropic pbc".into()],
            vec!["o=digicert inc".into()],
            Some("TESTTEAMID".into()),
        );
        let valid_report = parse_authenticode_json(
            r#"{
              "status":"Valid",
              "statusMessage":"Signature verified.",
              "subject":"CN=Anthropic PBC, O=Anthropic PBC, L=San Francisco, S=CA, C=US",
              "issuer":"CN=DigiCert Trusted G4 Code Signing RSA4096 SHA384 2021 CA1, O=DigiCert Inc, C=US",
              "thumbprint":"1234"
            }"#,
        )
        .unwrap();
        assert!(matches!(
            evaluate_authenticode_report(&valid_report, &claude_pin),
            CodeSignatureStatus::VerifiedOfficial { .. }
        ));

        let with_custom = prod.with_pin(
            "custom-app",
            OfficialPublisherPin::antigravity(
                vec!["cn=google llc".into(), "o=google llc".into()],
                vec!["o=digicert, inc.".into()],
                None,
                vec![],
            ),
        );
        assert_eq!(
            with_custom.has_active_pin("custom-app"),
            !cfg!(target_os = "macos")
        );

        let cons = SignatureVerifierRegistry::conservative();
        assert_eq!(cons.policy(), SignatureVerifierPolicy::Conservative);
        assert!(!cons.has_active_pin("codex"));
    }
}
