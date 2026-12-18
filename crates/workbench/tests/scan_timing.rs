use std::time::Instant;
use workbench::{
    audit_store::AuditStore, coordinator::OperationCoordinator, path_guard::PathGuard,
    SharedStateRoot,
};

#[test]
#[ignore = "read-only timing of installed clients and local backup checks"]
fn scan_timing() {
    let dir = tempfile::tempdir().unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::default_persistent().unwrap(),
        PathGuard::new(),
        AuditStore::open(dir.path().join("audit.jsonl")),
        workbench::default_flavor_id(),
    )
    .with_signature_verifiers(workbench::SignatureVerifierRegistry::production());
    for round in 1..=3 {
        let start = Instant::now();
        let mut last = None;
        let r = workbench::scan::scan_all_apps_with_progress(&coord, false, |p, pending| {
            if let Some(n) = last {
                assert!(pending.len() < n);
            }
            last = Some(pending.len());
            eprintln!(
                "round {round} preview {:?} pending={pending:?} plugins {:?}",
                start.elapsed(),
                (
                    p.codex.portal_installed,
                    p.claude.portal_installed,
                    p.antigravity.portal_installed
                )
            );
        })
        .unwrap();
        eprintln!(
            "total {:?} versions {:?} plugins {:?} backup {:?} localized {:?}",
            start.elapsed(),
            (
                r.codex.app_version,
                r.claude.app_version,
                r.antigravity.app_version
            ),
            (
                r.codex.portal_installed,
                r.claude.portal_installed,
                r.antigravity.portal_installed
            ),
            (
                r.codex.has_backup,
                r.claude.has_backup,
                r.antigravity.has_backup
            ),
            (
                r.codex.localized,
                r.claude.localized,
                r.antigravity.localized
            )
        );
    }
}
