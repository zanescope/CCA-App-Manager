//! User-initiated desktop switches retire only an unchanged draft for
//! that profile. The native editor also uses this lock when publishing.
use super::*;
use std::fs::{File, OpenOptions};
use std::path::Path;

/// Preserve the existing native draft namespace even if a later build
/// adds a protocol-specific validation receipt or a validation-only policy.
pub fn portal_draft_endpoint<'a>(balance: Option<&'a str>, validation: Option<&'a str>) -> &'a str {
    validation
        .filter(|value| {
            let Some(base) = balance.and_then(|s| url::Url::parse(s).ok()) else {
                return false;
            };
            url::Url::parse(value).is_ok_and(|u| {
                u.origin() == base.origin() && u.username().is_empty() && u.password().is_none()
            })
        })
        .or(balance)
        .unwrap_or("local-only")
}

pub struct PortalDraft<'a> {
    // Keep admission closed across the gap between the inner transaction
    // finishing and checking the pending credential again. No file lock is
    // retained during that gap or while the connection transaction runs.
    _phase: crate::operation_guard::OperationPhaseGuard<'a>,
    path: PathBuf,
    slot: String,
    digest: String,
}

#[derive(serde::Deserialize)]
struct Scope {
    home: String,
}

fn edit_guard(path: &Path) -> Result<Option<File>, WorkbenchError> {
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .open(tx_engine::checked_path(path)?)
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    file.try_lock()
        .map_err(|_| WorkbenchError::precondition("客户端正在编辑线路，请完成编辑后重试。"))?;
    Ok(Some(file))
}

impl<'a> PortalDraft<'a> {
    pub(super) fn deletion_binding(&self) -> (&str, &str) {
        (&self.slot, &self.digest)
    }

    fn capture(
        tracker: &'a crate::operation_guard::OperationStateTracker,
        path: &Path,
        slot: &str,
        home: &str,
        vault: &dyn CredentialVault,
    ) -> Result<Option<Self>, WorkbenchError> {
        let Some(guard) = edit_guard(path)? else {
            return Ok(None);
        };
        let Some(raw) = vault.get(slot)? else {
            return Ok(None);
        };
        // A damaged legacy payload can only be discarded explicitly using
        // its digest. It might belong to a different physical home.
        let Ok(scope) = serde_json::from_slice::<Scope>(raw.as_slice()) else {
            return Ok(None);
        };
        drop(guard);
        if scope.home != home {
            return Ok(None);
        }
        Ok(Some(Self {
            _phase: tracker.try_enter(
                "connection-draft-retirement",
                tx_engine::next_tx_id("connection-draft"),
                OperationPhase::Committing,
            )?,
            path: path.to_owned(),
            slot: slot.to_owned(),
            digest: tx_engine::sha256_hex(raw.as_slice()),
        }))
    }

    pub fn retire(self, vault: &dyn CredentialVault) -> Result<(), WorkbenchError> {
        let _guard = edit_guard(&self.path)?
            .ok_or_else(|| WorkbenchError::precondition("门户草稿锁已变化。"))?;
        if vault
            .get(&self.slot)?
            .is_some_and(|raw| tx_engine::sha256_hex(raw.as_slice()) == self.digest)
        {
            vault.remove(&self.slot)?;
            if vault.get(&self.slot)?.is_some() {
                return Err(WorkbenchError::precondition(
                    "已切换线路，旧门户草稿未能清除。",
                ));
            }
        }
        Ok(())
    }
}

impl OperationCoordinator {
    pub fn portal_draft_before_switch(
        &self,
        client: Client,
        check: &str,
        policy: &EndpointPolicy,
        vault: &dyn CredentialVault,
    ) -> Result<Option<PortalDraft<'_>>, WorkbenchError> {
        let app = match client {
            Client::Codex => "codex",
            Client::ClaudeDesktop => "claude",
            Client::Antigravity => "antigravity",
            Client::ClaudeCode => return Ok(None),
        };
        let root = self.shared_state.base_dir();
        let path = root.join(format!("portal-edit-{app}.lock"));
        if !path.try_exists()? {
            return Ok(None);
        }
        let home = self
            .connection_engine(policy, vault)
            .portal_home_id(&self.connection_home(client)?, client)?;
        let slot = crate::coordinator::portal_verification_slot(&self.flavor_id, app, check);
        PortalDraft::capture(
            &self.operation_tracker,
            &path,
            &format!("{slot}-pending"),
            &home,
            vault,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::MemoryVault;
    use super::*;

    #[test]
    fn validation_receipts_do_not_change_the_existing_draft_namespace() {
        let base = "https://example.test/balance";
        let validation = "https://example.test:443/models";
        assert_eq!(
            portal_draft_endpoint(Some(base), Some(validation)),
            validation
        );
        for other in [
            "https://other.example.test/models",
            "https://name@example.test/models",
            "http://example.test/models",
            "https://example.test:8443/models",
        ] {
            assert_eq!(portal_draft_endpoint(Some(base), Some(other)), base);
        }
        assert_eq!(portal_draft_endpoint(None, Some(validation)), "local-only");
        assert_eq!(portal_draft_endpoint(None, None), "local-only");
    }
    #[test]
    fn confirmed_switch_retires_only_the_reviewed_draft_of_this_home() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("portal-edit-codex.lock");
        std::fs::write(&path, b"").unwrap();
        let vault = MemoryVault::default();
        let slot = "portal-verification-test-pending";
        let first = br#"{"home":"home-a","generation":"1","key":"fixture"}"#;
        let changed = br#"{"home":"home-a","generation":"2","key":"fixture"}"#;
        vault.put(slot, first).unwrap();
        let tracker = crate::operation_guard::OperationStateTracker::new();
        let capture = |home| PortalDraft::capture(&tracker, &path, slot, home, &vault).unwrap();
        assert!(capture("home-b").is_none());
        let draft = capture("home-a").unwrap();
        vault.put(slot, changed).unwrap();
        draft.retire(&vault).unwrap();
        assert_eq!(vault.get(slot).unwrap().unwrap().as_slice(), changed);
        let current = capture("home-a").unwrap();
        current.retire(&vault).unwrap();
        assert!(vault.get(slot).unwrap().is_none());
        vault.put(slot, b"malformed").unwrap();
        assert!(capture("home-a").is_none());
        assert_eq!(vault.get(slot).unwrap().unwrap().as_slice(), b"malformed");
    }
}
