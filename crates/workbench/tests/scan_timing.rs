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
        for (app, root, options) in [
            ("codex", &r.codex.install_root, &r.codex_install_options),
            ("claude", &r.claude.install_root, &r.claude_install_options),
            (
                "antigravity",
                &r.antigravity.install_root,
                &r.antigravity_install_options,
            ),
        ] {
            if options.is_empty() {
                continue;
            }
            let active: Vec<_> = options.iter().filter(|option| option.active).collect();
            assert_eq!(
                active.len(),
                1,
                "{app} should resolve one current installation"
            );
            assert!(
                root.as_ref() == Some(&active[0].install_root),
                "{app} selected an inconsistent directory"
            );
            if round == 1 {
                let tracks: Vec<_> = options.iter().map(|o| o.track.as_str()).collect();
                eprintln!("{app} tracks={tracks:?} current={}", active[0].track);
            }
        }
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
