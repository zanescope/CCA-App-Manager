//! Download one artifact from a user-selected, digest-verified catalog.
use crate::{ErrorCode, WorkbenchError};
use std::path::PathBuf;

use installer::{
    download_verified_artifact_controlled, verify_and_parse_manifest, CatalogTrustPolicy,
    DownloadOptions,
};

use crate::{coordinator::OperationCoordinator, operation_guard::OperationPhase};

impl OperationCoordinator {
    pub async fn download_catalog_artifact(
        &self,
        catalog: &str,
        manifest_sha256: &str,
        app_id: &str,
        version: &str,
        platform: &str,
    ) -> Result<PathBuf, WorkbenchError> {
        let guard = self
            .operation_tracker
            .enter("catalog-download", "", OperationPhase::Preparing);
        let catalog = verify_and_parse_manifest(
            catalog.as_bytes(),
            "user-pinned",
            None,
            &CatalogTrustPolicy {
                expected_manifest_sha256: Some(manifest_sha256.into()),
                require_pinned_digest: true,
            },
        )?;
        let mut matches = catalog
            .manifest
            .apps
            .iter()
            .filter(|a| a.id == app_id && a.version == version && a.platform == platform);
        let entry = matches
            .next()
            .ok_or_else(|| WorkbenchError::precondition("清单中没有所选应用、版本与平台。"))?;
        if matches.next().is_some() {
            return Err(WorkbenchError::new(
                ErrorCode::PreconditionFailed,
                "清单包含多个匹配所选应用、版本与平台的条目。",
            ));
        }
        let id = entry.sha256.to_ascii_lowercase();
        let staging = self.shared_state.base_dir().join("downloads");
        // A content-addressed slot permits a later operation to resume a partial transfer.
        // Serialize writers across workbench instances as well as within this process.
        let _lock = self.shared_state.try_acquire_lock(
            &staging.join(&id),
            &self.flavor_id,
            &id,
            "catalog-download",
        )?;
        let options = DownloadOptions {
            allowed_redirect_hosts: catalog
                .manifest
                .allowed_redirect_hosts
                .iter()
                .map(|host| {
                    url::Host::parse(host)
                        .map(|h| h.to_string())
                        .map_err(|e| WorkbenchError::precondition(e.to_string()))
                })
                .collect::<Result<_, _>>()?,
            ..DownloadOptions::default()
        };
        guard.transition(OperationPhase::Downloading)?;
        let artifact = download_verified_artifact_controlled(
            entry,
            &staging,
            &id,
            &options,
            guard.token(),
            &|received, total| guard.report_bytes(received, total),
        )
        .await?;
        // A completed, verified content-addressed artifact remains reusable if cancellation
        // wins this last race; an interrupted operation never hands the path to its caller.
        guard.transition(OperationPhase::Finishing)?;
        Ok(artifact.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{audit_store::AuditStore, path_guard::PathGuard, SharedStateRoot};
    use std::{fs, sync::Arc};

    #[tokio::test]
    async fn pinned_catalog_download_reuses_only_verified_content_and_rejects_stale_cancellation() {
        let root = std::env::temp_dir().join(format!("cca-catalog-{}", uuid::Uuid::new_v4()));
        let downloads = root.join("state/downloads");
        fs::create_dir_all(&downloads).unwrap();
        let artifact = b"portable fixture";
        let digest = tx_engine::sha256_hex(artifact);
        let catalog = serde_json::json!({
            "schemaVersion":1, "publishedAt":"2026-01-01", "apps":[{
                "id":"codex", "version":"1", "kind":"desktop", "platform":"windows-x64",
                "installerKind":"portable-zip", "sizeBytes":artifact.len(), "sha256":digest,
                "sources":[{"kind":"official","url":"https://downloads.example.invalid/app.zip"}]
            }]
        })
        .to_string();
        let pin = tx_engine::sha256_hex(catalog.as_bytes());
        let verified = downloads.join(format!("{digest}.verified"));
        fs::write(&verified, artifact).unwrap();
        let coord = Arc::new(OperationCoordinator::new(
            SharedStateRoot::with_base_dir(root.join("state")),
            PathGuard::empty(),
            AuditStore::open(root.join("audit.jsonl")),
            "community",
        ));
        let weak = Arc::downgrade(&coord);
        let old = Arc::new(std::sync::Mutex::new(String::new()));
        let remember = old.clone();
        coord.operation_tracker.set_progress_observer(move |p| {
            if p.phase == OperationPhase::Downloading && p.cancellable {
                *remember.lock().unwrap() = p.operation_id.clone();
                assert_eq!(
                    weak.upgrade()
                        .unwrap()
                        .operation_tracker
                        .cancel(&p.operation_id),
                    crate::CancelOutcome::Accepted
                );
            }
        });
        let run = || coord.download_catalog_artifact(&catalog, &pin, "codex", "1", "windows-x64");
        assert_eq!(run().await.unwrap_err().code, ErrorCode::OperationCancelled);
        let weak = Arc::downgrade(&coord);
        coord.operation_tracker.set_progress_observer(move |p| {
            if p.phase == OperationPhase::Downloading {
                assert_eq!(
                    weak.upgrade()
                        .unwrap()
                        .operation_tracker
                        .cancel(&old.lock().unwrap()),
                    crate::CancelOutcome::NotActive
                );
            }
        });
        assert_eq!(run().await.unwrap(), verified);
        assert!(coord
            .download_catalog_artifact(&catalog, &"0".repeat(64), "codex", "1", "windows-x64")
            .await
            .is_err());
        assert!(!coord.operation_snapshot().busy);
        fs::remove_dir_all(&root).unwrap();
    }
}
