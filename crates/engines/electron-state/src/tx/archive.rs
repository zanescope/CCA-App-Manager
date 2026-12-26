//! A selected stock archive is resolved from the verified BackupSet inside
//! the target lock. A caller never gets to supply the source path.
use super::*;
use asar_core::{AsarOverlay, StagedAsarOutcome};

#[derive(Debug)]
pub enum ArchiveAction {
    KeepLive,
    RestoreExactStock,
    RepackStock(AsarPatchSpec),
}

#[derive(Debug)]
pub struct ArchivePlan {
    live_sha: String,
    stock_sha: String,
    action: ArchiveAction,
}

impl ArchivePlan {
    pub fn new(live: &Path, stock_sha: String, overlay: AsarOverlay) -> Result<Self> {
        let live_sha = tx_engine::file_sha256_hex(live)?;
        let desired_header = overlay.view().header_sha256();
        let mut spec = overlay.into_spec();
        if !tx_engine::is_sha256_hex(&stock_sha)
            || spec
                .source_archive_sha256
                .as_ref()
                .is_some_and(|pin| !pin.eq_ignore_ascii_case(&stock_sha))
        {
            return Err(InstallStateError::IncompatibleBackup(
                "归档计划与原始备份不匹配。".into(),
            ));
        }
        let action = if spec.is_empty() {
            if live_sha == stock_sha {
                ArchiveAction::KeepLive
            } else {
                ArchiveAction::RestoreExactStock
            }
        } else {
            let current = open_header(live)?;
            if current.header_sha256() == desired_header {
                current.verify_integrity()?;
                ArchiveAction::KeepLive
            } else {
                spec.source_archive_sha256 = Some(stock_sha.clone());
                ArchiveAction::RepackStock(spec)
            }
        };
        Ok(Self {
            live_sha,
            stock_sha,
            action,
        })
    }

    pub fn action(&self) -> &ArchiveAction {
        &self.action
    }
    pub fn keeps_live(&self) -> bool {
        matches!(self.action, ArchiveAction::KeepLive)
    }
    pub fn live_digest(&self) -> &str {
        &self.live_sha
    }
}

// Existing API callers plan directly against the live archive. New composition
// callers always carry both pins and select an action for each physical role.
#[derive(Clone, Copy)]
pub(super) enum Input<'a> {
    Current(&'a AsarPatchSpec),
    Planned(&'a ArchivePlan),
}

impl Input<'_> {
    pub(super) fn keep(self) -> bool {
        match self {
            Self::Current(spec) => spec.is_empty(),
            Self::Planned(plan) => plan.keeps_live(),
        }
    }

    pub(super) fn verify_live(self, role: &str, current: &BaselineClassification) -> Result<()> {
        if let Self::Planned(plan) = self {
            if current.current_file_hashes.get(role) != Some(&plan.live_sha) {
                return Err(InstallStateError::RecoveryBlockedExternalChange(format!(
                    "规划期间归档发生变化：{role}"
                )));
            }
        }
        Ok(())
    }

    pub(super) fn stage(
        self,
        role: &str,
        live: &Path,
        destination: PathBuf,
        backups_dir: &Path,
        manifest: &crate::BackupSetManifest,
        writes: &mut Vec<StagedFileWrite>,
    ) -> Result<StagedAsarOutcome> {
        let outcome = match self {
            Self::Current(spec) => {
                patch_asar_to_staged_file(&open_header(live)?, spec, &destination)?
            }
            Self::Planned(plan) => {
                let original = manifest
                    .files
                    .iter()
                    .find(|f| f.role == role)
                    .ok_or_else(|| {
                        InstallStateError::IncompatibleBackup(format!("缺少原始归档：{role}"))
                    })?;
                if plan.stock_sha != original.original_sha256 {
                    return Err(InstallStateError::IncompatibleBackup(format!(
                        "备份已换代：{role}"
                    )));
                }
                let stock = backup_stored_file_path(
                    backups_dir,
                    &manifest.backup_id,
                    &original.stored_filename,
                );
                match &plan.action {
                    ArchiveAction::KeepLive => {
                        let current = open_header(live)?;
                        current.verify_integrity()?;
                        return Ok(StagedAsarOutcome {
                            header_sha256: current.header_sha256(),
                            archive_sha256: plan.live_sha.clone(),
                            replaced_count: 0,
                            inserted_count: 0,
                        });
                    }
                    ArchiveAction::RestoreExactStock => {
                        let archive_sha256 =
                            checked_copy(&stock, &destination, Some(&plan.stock_sha))?;
                        let archive = open_header(&destination)?;
                        archive.verify_integrity()?;
                        StagedAsarOutcome {
                            header_sha256: archive.header_sha256(),
                            archive_sha256,
                            replaced_count: 0,
                            inserted_count: 0,
                        }
                    }
                    ArchiveAction::RepackStock(spec) => {
                        patch_asar_to_staged_file(&open_header(&stock)?, spec, &destination)?
                    }
                }
            }
        };
        writes.push(StagedFileWrite {
            role: role.into(),
            target_path: live.to_path_buf(),
            payload: Some(StagedPayload::TempFile(destination)),
        });
        Ok(outcome)
    }
}
