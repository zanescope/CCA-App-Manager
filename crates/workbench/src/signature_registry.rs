//! Application-scoped `SignatureVerifier` registry decoupling production OS signature
//! verification (`PlatformSignatureVerifier`) from deterministic test fixtures.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;

use electron_state::{
    ConservativeDefaultSignatureVerifier, OfficialPublisherPin, PlatformSignatureVerifier,
    SignatureVerifier,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureVerifierPolicy {
    /// Production desktop policy: routes apps with hardware-verified official publisher anchors
    /// (`codex`, plus any explicitly registered custom pins for `claude` / `antigravity`) through
    /// real OS Authenticode / macOS `codesign`+`spctl` verification, and falls back conservatively
    /// to `UnsignedOrUnverified` for apps whose official cert anchors are awaiting M4 hardware verification.
    Production,
    /// Conservative deterministic policy for synthetic unsigned test fixtures.
    Conservative,
}

#[derive(Debug, Clone)]
pub struct SignatureVerifierRegistry {
    policy: SignatureVerifierPolicy,
    custom_pins: BTreeMap<String, OfficialPublisherPin>,
}

impl SignatureVerifierRegistry {
    pub fn production() -> Self {
        Self {
            policy: SignatureVerifierPolicy::Production,
            custom_pins: BTreeMap::new(),
        }
    }

    pub fn conservative() -> Self {
        Self {
            policy: SignatureVerifierPolicy::Conservative,
            custom_pins: BTreeMap::new(),
        }
    }

    /// Register an explicit hardware-verified official publisher pin for `app` (e.g. `"claude"` or
    /// `"antigravity"`). Active when policy is `Production`.
    pub fn with_pin(mut self, app: impl Into<String>, pin: OfficialPublisherPin) -> Self {
        self.custom_pins.insert(app.into(), pin);
        self
    }

    pub fn policy(&self) -> SignatureVerifierPolicy {
        self.policy
    }

    pub fn has_active_pin(&self, app: &str) -> bool {
        if self.policy != SignatureVerifierPolicy::Production {
            return false;
        }
        self.custom_pins.contains_key(app) || app == "codex"
    }

    pub fn verifier_for(&self, app: &str) -> Box<dyn SignatureVerifier> {
        match self.policy {
            SignatureVerifierPolicy::Production => {
                if let Some(pin) = self.custom_pins.get(app) {
                    return Box::new(PlatformSignatureVerifier::new(pin.clone()));
                }
                match app {
                    "codex" => Box::new(PlatformSignatureVerifier::for_openai_codex()),
                    // Claude & Antigravity stay honestly conservative (`UnsignedOrUnverified`)
                    // until real Windows/macOS official signing certs are captured & verified on
                    // hardware in M4 (never fabricate unverified cert GUIDs or Apple Team IDs).
                    _ => Box::new(ConservativeDefaultSignatureVerifier),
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
        assert!(!prod.has_active_pin("claude"));
        assert!(!prod.has_active_pin("antigravity"));

        // Unpinned apps remain conservative (`UnsignedOrUnverified`).
        let claude = prod.verifier_for("claude");
        assert_eq!(
            claude.verify_installation(std::path::Path::new("."), None),
            CodeSignatureStatus::UnsignedOrUnverified
        );
        // Codex routes to PlatformSignatureVerifier; missing exe still fails safely to UnsignedOrUnverified.
        let codex = prod.verifier_for("codex");
        assert_eq!(
            codex.verify_installation(std::path::Path::new("."), None),
            CodeSignatureStatus::UnsignedOrUnverified
        );

        // Registering an explicit hardware-verified Anthropic pin activates production verification for Claude!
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

        let with_claude = prod.with_pin("claude", claude_pin);
        assert!(with_claude.has_active_pin("claude"));

        let cons = SignatureVerifierRegistry::conservative();
        assert_eq!(cons.policy(), SignatureVerifierPolicy::Conservative);
        assert!(!cons.has_active_pin("codex"));
    }
}
