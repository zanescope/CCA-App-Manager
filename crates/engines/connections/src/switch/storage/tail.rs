//! A client may have run between a crash and recovery. Seal the extra history work
//! before applying it so a second crash reuses the same SQLite backup and file names.
use super::*;

#[derive(Serialize, Deserialize)]
struct SealedTail {
    plan_hash: String,
    extended_origin: Option<String>,
}
impl Scope {
    pub(super) fn sealed_origin(
        &self,
        vault: &dyn CredentialVault,
        id: &str,
    ) -> Result<Option<String>> {
        let Some(bytes) = vault.get(&self.key(id, "tail")?)? else {
            return Ok(None);
        };
        Ok(decode::<SealedTail>(bytes.as_slice())?.extended_origin)
    }

    pub(in crate::switch) fn discard_tail_stages(
        &self,
        vault: &dyn CredentialVault,
        id: &str,
    ) -> Result<()> {
        if let Some(bytes) = vault.get(&self.key(id, "tail")?)? {
            let seal: SealedTail = decode(bytes.as_slice())?;
            let data = read(&self.work(id)?.join("late/plan.json"))?.ok_or(Error::Invalid)?;
            if tx_engine::sha256_hex(&data) != seal.plan_hash {
                return Err(Error::Invalid);
            }
            history::discard_stages(&self.home, &decode(&data)?)?;
        }
        Ok(())
    }
}

impl RecoveryCursor<'_> {
    /// A detached provider is no longer selectable in the published cursor.
    /// Its original history mapping belongs to the committed WAL preimage.
    /// Never use the unsigned pending pointer alone to choose another slot.
    pub(super) fn history_revision<'a>(&'a self, target: &'a Active) -> Result<&'a str> {
        if let Some(id) = &target.provider {
            return Ok(id);
        }
        if target.slot != Slot::Official || self.pending.kind != SwitchKind::Standard {
            return Err(Error::Invalid);
        }
        let name = self.file.preimage_filename.as_ref().ok_or(Error::Invalid)?;
        let bytes = read(&self.directory.join("preimages").join(name))?.ok_or(Error::Invalid)?;
        if self.file.expected_before_sha256.as_deref() != Some(&tx_engine::sha256_hex(&bytes)) {
            return Err(Error::Conflict);
        }
        let before: Active = decode(&bytes)?;
        if before.slot != Slot::Provider
            || before.provider != self.pending.previous
            || before.staged_provider != self.pending.previous_staged
            || before.staged_provider != target.staged_provider
        {
            return Err(Error::Conflict);
        }
        self.pending.previous.as_deref().ok_or(Error::Invalid)
    }
}

impl Materialize<'_> {
    pub(super) fn reconcile_late_history(
        &self,
        work: &Path,
        target: &Active,
        id: &str,
    ) -> Result<()> {
        let scope = self.scope;
        let key = scope.key(self.tx, "tail")?;
        let dir = safe(&work.join("late"))?;
        if let Some(data) = self.vault.get(&key)? {
            self.replay_tail(&dir, &key, id, &decode(data.as_slice())?)?;
        }
        // An unsealed backup belongs to an interrupted preparation and has no live effects.
        tx_engine::remove_tree_no_links(&dir)?;
        let saved: Saved = scope.secret(self.vault, id, "slot")?;
        let origin = if saved.origin_hash.is_empty() {
            HistoryOrigin::default()
        } else {
            scope.read_origin(self.vault, id, &saved.origin_hash)?
        };
        let to_provider = target.slot == Slot::Provider;
        let Some((plan, extended)) =
            history::prepare_tail(&scope.home, &dir, to_provider, &origin)?
        else {
            return Ok(());
        };
        let bytes = encode(&plan)?;
        tx_engine::write_synced_bytes(&dir.join("plan.json"), &bytes)?;
        let extended_origin = if to_provider {
            let data = serde_json::to_vec_pretty(&extended).map_err(|_| Error::Invalid)?;
            let hash = tx_engine::sha256_hex(&data);
            tx_engine::write_atomic_json(&scope.extension(id, &hash)?, &extended, self.tx)?;
            Some(hash)
        } else {
            None
        };
        let seal = SealedTail {
            plan_hash: tx_engine::sha256_hex(&bytes),
            extended_origin,
        };
        self.vault.put(&key, &encode(&seal)?)?;
        self.replay_tail(&dir, &key, id, &seal)
    }

    fn replay_tail(&self, dir: &Path, key: &str, id: &str, seal: &SealedTail) -> Result<()> {
        let bytes = read(&dir.join("plan.json"))?.ok_or(Error::Invalid)?;
        if tx_engine::sha256_hex(&bytes) != seal.plan_hash {
            return Err(Error::Invalid);
        }
        history::apply(&self.scope.home, dir, &decode(&bytes)?)?;
        if let Some(hash) = &seal.extended_origin {
            let path = self.scope.extension(id, hash)?;
            if tx_engine::file_sha256_hex(&path)? != *hash {
                return Err(Error::Invalid);
            }
            self.vault
                .put(&self.scope.key(id, "extended-origin")?, hash.as_bytes())?;
        }
        self.vault.remove(key)?;
        tx_engine::remove_tree_no_links(dir)?;
        Ok(())
    }
}
