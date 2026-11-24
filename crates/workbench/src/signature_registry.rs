//! Application-scoped `SignatureVerifier` registry decoupling production OS signature
//! verification (`PlatformSignatureVerifier`) from deterministic test fixtures.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use electron_state::{
    ConservativeDefaultSignatureVerifier, PlatformSignatureVerifier, SignatureVerifier,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureVerifierPolicy {
    /// Production desktop policy: routes apps with pinned official publisher anchors (`codex`)
    /// through real OS Authenticode / macOS `codesign`+`spctl` verification, and falls back
    /// conservatively to `UnsignedOrUnverified` for apps not yet pinned.
    Production,
    /// Conservative deterministic policy for synthetic unsigned test fixtures.
    Conservative,
}

#[derive(Debug, Clone)]
pub struct SignatureVerifierRegistry {
    policy: SignatureVerifierPolicy,
}

impl SignatureVerifierRegistry {
    pub fn production() -> Self {
        Self {
            policy: SignatureVerifierPolicy::Production,
        }
    }

    pub fn conservative() -> Self {
        Self {
            policy: SignatureVerifierPolicy::Conservative,
        }
    }

    pub fn policy(&self) -> SignatureVerifierPolicy {
        self.policy
    }

    pub fn verifier_for(&self, app: &str) -> Box<dyn SignatureVerifier> {
        match self.policy {
            SignatureVerifierPolicy::Production => match app {
                "codex" => Box::new(PlatformSignatureVerifier::for_openai_codex()),
                _ => Box::new(ConservativeDefaultSignatureVerifier),
            },
            SignatureVerifierPolicy::Conservative => Box::new(ConservativeDefaultSignatureVerifier),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use electron_state::CodeSignatureStatus;

    #[test]
    fn production_registry_uses_platform_verifier_for_codex_and_conservative_for_unpinned_apps() {
        let prod = SignatureVerifierRegistry::production();
        assert_eq!(prod.policy(), SignatureVerifierPolicy::Production);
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

        let cons = SignatureVerifierRegistry::conservative();
        assert_eq!(cons.policy(), SignatureVerifierPolicy::Conservative);
    }
}
