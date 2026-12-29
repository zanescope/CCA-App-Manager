//! An active Desktop slot can have a different account's dormant gateway
//! in its original snapshot. A later return to Official consults that
//! snapshot and the displaced provider copy before looking at the library.
use super::*;
use profiles::{DesktopRetirement, DormantGateway, DESKTOP_GATEWAY};
use zeroize::Zeroize;

/// Only the protected publication edit contains these identities. Keep the
/// retained provider's revision and all fields outside the exact matches.
#[derive(Serialize, Deserialize)]
pub(super) struct DesktopReferences {
    revision: String,
    original: Option<String>,
    displaced: Option<String>,
    live: Option<DesktopRetirement>,
}

impl DesktopReferences {
    pub(super) fn plan(
        engine: &ConnectionEngine<'_>,
        scope: &Scope,
        active: &Active,
        retained: &ProviderLibrary,
        removed: &StoredProvider,
    ) -> Result<Option<Self>> {
        let Some(revision) = &active.provider else {
            return Ok(None);
        };
        let gateway = profiles::desktop_gateway(&removed.profile, &removed.key)?;
        for row in &retained.entries {
            if row.key == removed.key
                && profiles::desktop_gateway(&row.profile, &row.key)? == gateway
            {
                return Ok(None);
            }
        }
        // Opaque credentials, added controls and other models are not proof
        // that the deleted row owns a particular copy, even on the same URL.
        let matches = |bytes: &[u8]| {
            serde_json::from_slice::<serde_json::Value>(bytes).is_ok_and(|v| v == gateway)
        };
        let saved: Saved = scope.secret(engine.vault, revision, "slot")?;
        let original = saved
            .official
            .get(DESKTOP_GATEWAY)
            .and_then(Option::as_deref)
            .filter(|bytes| matches(bytes))
            .map(tx_engine::sha256_hex);
        let displaced = saved
            .last_provider_gateway
            .as_deref()
            .map(str::as_bytes)
            .filter(|bytes| matches(bytes))
            .map(tx_engine::sha256_hex);
        let mut live = None;
        if active.kind == SwitchKind::DesktopOfficial {
            let current = scope.read_profiles()?;
            if current[DESKTOP_GATEWAY].as_deref().is_some_and(matches) {
                let proof = scope
                    .dormant_gateway(engine.vault, active)?
                    .ok_or(Error::Invalid)?;
                let entry = scope.read_desktop_applied_entry(&current)?;
                live = DesktopRetirement::plan(
                    &current,
                    &saved.applied,
                    proof,
                    entry.as_deref().map(Vec::as_slice),
                )?;
            }
        }
        Ok(
            (original.is_some() || displaced.is_some() || live.is_some()).then(|| Self {
                revision: revision.clone(),
                original,
                displaced,
                live,
            }),
        )
    }

    pub(super) fn apply(
        &self,
        engine: &ConnectionEngine<'_>,
        scope: &Scope,
        active: &Active,
        tx: &str,
    ) -> Result<()> {
        if scope.client != Client::ClaudeDesktop || active.provider.as_ref() != Some(&self.revision)
        {
            return Err(Error::Conflict);
        }
        let mut saved: Saved = scope.secret(engine.vault, &self.revision, "slot")?;
        let mut changed = false;
        if let Some(hash) = &self.original {
            let original = saved
                .official
                .get_mut(DESKTOP_GATEWAY)
                .ok_or(Error::Conflict)?;
            if let Some(bytes) = original {
                if tx_engine::sha256_hex(bytes) != *hash {
                    return Err(Error::Conflict);
                }
                original.zeroize();
                changed = true;
            }
        }
        if let (Some(hash), Some(previous)) = (&self.displaced, &saved.last_provider_gateway) {
            if tx_engine::sha256_hex(previous.as_bytes()) != *hash {
                return Err(Error::Conflict);
            }
            saved.last_provider_gateway.zeroize();
            changed = true;
        }
        if let Some(removal) = &self.live {
            if active.kind != SwitchKind::DesktopOfficial {
                return Err(Error::Conflict);
            }
            let files = scope.read_profiles()?;
            let entry = scope.read_desktop_applied_entry(&files)?;
            let desired = removal.apply(&files, entry.as_deref().map(Vec::as_slice))?;
            scope.write_profiles_atomic(&files, &desired, tx)?;
            engine.put_verified(
                scope,
                &self.revision,
                "dormant-gateway",
                &DormantGateway::Absent,
            )?;
        }
        if changed {
            engine.put_verified(scope, &self.revision, "slot", &saved)?;
        }
        Ok(())
    }
}
