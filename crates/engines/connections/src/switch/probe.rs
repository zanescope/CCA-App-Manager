//! Native-only view of the credential for one settled, manager-owned provider route.
use super::*;
use zeroize::{Zeroize, Zeroizing};

#[derive(Debug)]
pub enum PortalProbeContext {
    Official,
    Unavailable,
    MissingKey,
    Ready(PortalProbeCredential),
}

/// A short-lived snapshot. Its identity is for the caller's in-memory cache only.
pub struct PortalProbeCredential {
    key: Zeroizing<String>,
    identity: String,
    permitted: Vec<String>,
}

impl std::fmt::Debug for PortalProbeCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PortalProbeCredential([redacted])")
    }
}

impl PortalProbeCredential {
    pub(super) fn new(key: Zeroizing<String>, identity: String, permitted: Vec<String>) -> Self {
        Self {
            key,
            identity,
            permitted,
        }
    }

    pub fn key(&self) -> &str {
        self.key.as_str()
    }

    pub fn identity(&self) -> &str {
        &self.identity
    }

    pub fn permits_endpoint(&self, endpoint: &str) -> bool {
        self.permitted.iter().any(|allowed| allowed == endpoint)
    }
}

// Deserialize only the provider projection. Saved also contains subscription/OAuth
// backups which are unnecessary for a provider probe.
#[derive(Deserialize)]
struct ProbeSlot {
    profile: ProviderProfile,
    key: String,
}

impl Drop for ProbeSlot {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

impl ConnectionEngine<'_> {
    pub fn portal_probe_context(
        &self,
        home: &Path,
        client: Client,
        endpoint_urls: &[&str],
    ) -> Result<PortalProbeContext> {
        use PortalProbeContext::{MissingKey, Official, Ready, Unavailable};
        if endpoint_urls.is_empty() || client == Client::ClaudeCode {
            return Ok(Unavailable);
        }
        let scope = Scope::new(self.shared, home, client)?;
        if scope.has_pending()? {
            return Ok(Unavailable);
        }
        let active = scope.active()?;
        if active.slot == Slot::Official {
            // In particular an untouched installation does not create lock files or
            // read the keychain. No provider credentials leave this branch.
            let mut current = scope.read_profiles()?;
            let applied_entry = scope.read_desktop_applied_entry(&current)?;
            let official = profiles::validate_official_with_entry(
                client,
                &current,
                applied_entry.as_deref().map(Vec::as_slice),
            )
            .is_ok();
            profile_text::clear(&mut current);
            return Ok(
                if official && !scope.has_pending()? && active == scope.active()? {
                    Official
                } else {
                    Unavailable
                },
            );
        }
        // Serialize vault revision, live selectors, and local key reads against every
        // switch/recovery. Release before networking so an offline service cannot block
        // returning to a subscription. The caller rechecks identity before using results.
        let _lock =
            self.acquire_read_lock(&scope, &tx_engine::next_tx_id("probe"), "connection-read")?;
        scope.require_other_idle()?;
        if scope.has_pending()? || scope.active()? != active {
            return Ok(Unavailable);
        }
        let route = match client {
            Client::Codex => {
                // auth.json can contain subscription OAuth even in a settled provider slot.
                let bytes = Zeroizing::new(read(&scope.home.join("config.toml"))?);
                profiles::codex_probe_route(bytes.as_deref())?
            }
            Client::ClaudeDesktop => {
                let mut current = scope.read_profiles()?;
                let route = profiles::desktop_probe_route(&current);
                profile_text::clear(&mut current);
                route?
            }
            Client::Antigravity => {
                let mut current = scope.read_profiles()?;
                let route = profiles::antigravity_probe_route(&current);
                profile_text::clear(&mut current);
                route?
            }
            Client::ClaudeCode => return Ok(Unavailable),
        };
        let Some(route) = route else {
            return Ok(Unavailable);
        };
        let Ok(provider) = self.endpoints.validated_endpoint(&route.base_url) else {
            return Ok(Unavailable);
        };
        let permitted: Vec<String> = endpoint_urls
            .iter()
            .copied()
            .filter(|endpoint| {
                profiles::endpoint_url(endpoint).is_ok_and(|url| url.origin() == provider.origin())
            })
            .map(str::to_owned)
            .collect();
        if permitted.is_empty() {
            return Ok(Unavailable);
        }
        let revision = active.provider.as_deref().ok_or(Error::Invalid)?;
        let mut saved: ProbeSlot = scope.secret(self.vault, revision, ROLE)?;
        if !route.matches_profile(client, &saved.profile)
            || saved.key.trim().is_empty()
            || saved.key.chars().any(char::is_control)
        {
            return Ok(Unavailable);
        }
        let Some(token) = route.token.filter(|value| !value.trim().is_empty()) else {
            return Ok(MissingKey);
        };
        if *token != saved.key {
            // Includes an unverified OS-encoded Claude key or a third-party replacement.
            return Ok(Unavailable);
        }
        let identity = digest(&(&scope.id, revision, &saved.key))?;
        Ok(Ready(PortalProbeCredential::new(
            Zeroizing::new(std::mem::take(&mut saved.key)),
            identity,
            permitted,
        )))
    }
}
