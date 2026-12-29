//! An official Claude Desktop session can be running while a dormant gateway
//! is saved. Keep both revisions until the last host file and cursor are durable.
use super::*;
use provider_library::LibraryEdit;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    #[serde(rename = "schemaVersion")]
    schema: RecordSchema,
    kind: SwitchKind,
    tx: String,
    phase: Phase,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) enum Phase {
    Preparing,
    Applying(String),
    Published,
}

#[derive(Serialize, Deserialize)]
struct Plan {
    before: Active,
    target: Active,
    #[serde(with = "profile_text")]
    preimage: ProfileFiles,
    slot_hash: String,
}

impl Drop for Plan {
    fn drop(&mut self) {
        profile_text::clear(&mut self.preimage);
    }
}

impl ConnectionEngine<'_> {
    pub(super) fn put_verified<T: Serialize>(
        &self,
        scope: &Scope,
        tx: &str,
        role: &str,
        value: &T,
    ) -> Result<String> {
        let hash = scope.put(self.vault, tx, role, value)?;
        let stored = self
            .vault
            .get(&scope.key(tx, role)?)?
            .ok_or(Error::Invalid)?;
        if tx_engine::sha256_hex(stored.as_slice()) != hash {
            return Err(Error::Invalid);
        }
        Ok(hash)
    }

    pub(super) fn publish_dormant(
        &self,
        scope: &Scope,
        before: Active,
        target: Active,
        preimage: ProfileFiles,
        saved: Saved,
        edit: Option<LibraryEdit>,
    ) -> Result<()> {
        let tx = target.provider.clone().ok_or(Error::Invalid)?;
        let path = scope.dir.join("pending.json");
        tx_engine::create_synced_directories(&scope.dir)?;
        let mut marker = Marker {
            schema: RecordSchema,
            kind: SwitchKind::DesktopDormant,
            tx: tx.clone(),
            phase: Phase::Preparing,
        };
        tx_engine::write_atomic_json(&path, &marker, &tx)?;
        // Until Applying is durable no client file may change. Even a failed
        // credential write has a discoverable owner for the next recovery.
        let prepare = (|| {
            let proof = profiles::DormantGateway::freeze(&saved.applied)?;
            self.put_verified(scope, &tx, "dormant-gateway", &proof)?;
            let slot_hash = self.put_verified(scope, &tx, "slot", &saved)?;
            self.stage_library(scope, &tx, &before, &target, edit)?;
            let plan = Plan {
                before,
                target,
                preimage,
                slot_hash,
            };
            let hash = self.put_verified(scope, &tx, "intent", &plan)?;
            if scope.active()? != plan.before || scope.read_profiles()? != plan.preimage {
                return Err(Error::Conflict);
            }
            Ok(hash)
        })();
        let hash = match prepare {
            Ok(hash) => hash,
            Err(error) => {
                self.finish_dormant(scope, &mut marker)?;
                return Err(error);
            }
        };
        marker.phase = Phase::Applying(hash);
        tx_engine::write_atomic_json(&path, &marker, &tx)?;
        self.finish_dormant(scope, &mut marker)?;
        Ok(())
    }

    pub(super) fn recover_dormant(&self, scope: &Scope, bytes: &[u8]) -> Result<Slot> {
        let mut marker: Marker = decode(bytes)?;
        self.finish_dormant(scope, &mut marker)
    }

    fn finish_dormant(&self, scope: &Scope, marker: &mut Marker) -> Result<Slot> {
        if scope.client != Client::ClaudeDesktop || marker.kind != SwitchKind::DesktopDormant {
            return Err(Error::Invalid);
        }
        let tx = &marker.tx;
        let path = scope.dir.join("pending.json");
        let active = scope.active()?;
        match &marker.phase {
            Phase::Preparing => {
                if active.provider.as_ref() == Some(tx)
                    || active.staged_provider.as_ref() == Some(tx)
                {
                    return Err(Error::Conflict);
                }
                self.settle_library(scope, None)?;
                for role in ["slot", "dormant-gateway"] {
                    self.vault.remove(&scope.key(tx, role)?)?;
                }
            }
            Phase::Applying(hash) => {
                let read_verified = |role: &str, expected: &str| {
                    let data = self
                        .vault
                        .get(&scope.key(tx, role)?)?
                        .ok_or(Error::Invalid)?;
                    if tx_engine::sha256_hex(data.as_slice()) != expected {
                        return Err(Error::Invalid);
                    }
                    Ok(data)
                };
                let plan: Plan = decode(read_verified("intent", hash)?.as_slice())?;
                if plan.target.kind != SwitchKind::DesktopOfficial
                    || plan.target.slot != Slot::Official
                    || plan.target.provider.as_ref() != Some(tx)
                    || plan.before.provider.as_ref() == Some(tx)
                    || (active != plan.before && active != plan.target)
                {
                    return Err(Error::Conflict);
                }
                let saved: Saved = decode(read_verified("slot", &plan.slot_hash)?.as_slice())?;
                let proof: profiles::DormantGateway =
                    scope.secret(self.vault, tx, "dormant-gateway")?;
                if !proof.matches_files(&saved.applied)? {
                    return Err(Error::Invalid);
                }
                if active == plan.before {
                    self.endpoints.check(&saved.profile)?;
                    let live = scope.read_profiles()?;
                    if !live.keys().eq(plan.preimage.keys())
                        || !live.keys().eq(saved.applied.keys())
                        || live.iter().any(|(file, bytes)| {
                            bytes != &plan.preimage[file] && bytes != &saved.applied[file]
                        })
                    {
                        return Err(Error::Conflict);
                    }
                    scope.write_profiles_atomic(&plan.preimage, &saved.applied, tx)?;
                    if scope.read_profiles()? != saved.applied || scope.active()? != plan.before {
                        return Err(Error::Conflict);
                    }
                    tx_engine::write_atomic_json(
                        &scope.dir.join("current.json"),
                        &plan.target,
                        tx,
                    )?;
                }
                self.settle_library(scope, None)?;
                if let Some(old) = &plan.before.provider {
                    for role in ["slot", "dormant-gateway", "extended-origin"] {
                        self.vault.remove(&scope.key(old, role)?)?;
                    }
                }
                if let Some(old) = &plan.before.staged_provider {
                    if plan.target.staged_provider.as_ref() != Some(old) {
                        self.vault.remove(&scope.key(old, "staged")?)?;
                    }
                }
                marker.phase = Phase::Published;
                tx_engine::write_atomic_json(&path, marker, tx)?;
            }
            Phase::Published => {
                if active.provider.as_ref() != Some(tx)
                    || active.kind != SwitchKind::DesktopOfficial
                {
                    return Err(Error::Conflict);
                }
            }
        }
        self.vault.remove(&scope.key(tx, "intent")?)?;
        unlink(&path)?;
        Ok(scope.active()?.slot)
    }
}
