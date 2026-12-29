use super::*;
use crate::path_guard::DetectedRoot;
use asar_core::fixture::{build_synthetic_host_pe, AsarFixtureBuilder};
use electron_state::CodeSignatureStatus;

struct Interrupted;

impl SignatureVerifier for Interrupted {
    fn verify_installation(&self, _: &Path, _: Option<&Path>) -> CodeSignatureStatus {
        CodeSignatureStatus::UnsignedOrUnverified
    }

    fn verify_store_package_provenance(&self, root: &Path, _: &str) -> CodeSignatureStatus {
        if root.join("AppxSignature.p7x").is_file() {
            CodeSignatureStatus::VerificationUnavailable {
                reason: "fixture timeout".into(),
            }
        } else {
            CodeSignatureStatus::UnsignedOrUnverified
        }
    }

    fn verify_extracted_msix_provenance(&self, root: &Path, name: &str) -> CodeSignatureStatus {
        self.verify_store_package_provenance(root, name)
    }
}

impl ProcessProbe for Interrupted {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
}

fn setup(base: &Path, app: &str) -> (OperationCoordinator, PathBuf, BTreeMap<String, Vec<u8>>) {
    let root = base.join("store");
    let (name, exe) = match app {
        "claude" => ("Claude", "app/Claude.exe"),
        "codex" => ("OpenAI.Codex", "app/ChatGPT.exe"),
        _ => panic!("unexpected fixture"),
    };
    let (asar, header) = AsarFixtureBuilder::new()
        .with_package_version(app, "21.1.2")
        .add_text("dist/main.js", "const title = 'Settings';")
        .build_bytes()
        .unwrap();
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    let manifest = format!(
        r#"<Package><Identity Name="{name}" Version="21.1.2.0" ProcessorArchitecture="{arch}"/><Applications><Application Id="App" Executable="{exe}"/></Applications></Package>"#
    );
    let files = BTreeMap::from([
        (
            exe.to_string(),
            build_synthetic_host_pe(&[("app.asar", &header)]),
        ),
        ("app/resources/app.asar".to_string(), asar),
        ("AppxManifest.xml".to_string(), manifest.into_bytes()),
        ("AppxBlockMap.xml".to_string(), b"<BlockMap/>".to_vec()),
        ("AppxSignature.p7x".to_string(), b"fixture".to_vec()),
    ]);
    for (path, contents) in &files {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, contents).unwrap();
    }
    let guard = PathGuard::empty();
    guard.allow_root(base).unwrap();
    guard
        .set_scan(
            vec![DetectedRoot {
                app: app.into(),
                path: root.clone(),
                read_only: true,
            }],
            vec![],
        )
        .unwrap();
    let coord = OperationCoordinator::new(
        SharedStateRoot::with_base_dir(base.join("state")),
        guard,
        AuditStore::open(base.join("audit.jsonl")),
        "fixture",
    )
    .with_signature_verifiers(
        crate::SignatureVerifierRegistry::conservative()
            .with_verifier_override(app, std::sync::Arc::new(Interrupted)),
    );
    (coord, root, files)
}

fn assert_wait(coord: &OperationCoordinator, dest: &Path, error: WorkbenchError) {
    assert_eq!(error.code, ErrorCode::PreconditionFailed);
    assert!(error.message.contains("fixture timeout"), "{error:?}");
    assert!(!dest.exists());
    assert!(coord
        .load_registered_portable_installations_checked()
        .unwrap()
        .is_empty());
    assert!(coord.list_managed_installations().unwrap().is_empty());
}

#[test]
fn codex_store_timeout_does_not_publish_as_a_local_copy() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (coord, store, _) = setup(&base, "codex");
    let dest = base.join("portable");
    let err = coord
        .prepare_codex_portable_copy(&store, &dest, &Interrupted)
        .unwrap_err();
    assert_wait(&coord, &dest, err);
}

#[test]
#[cfg(not(target_os = "macos"))]
fn claude_store_timeout_does_not_publish_as_a_local_copy() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (coord, store, _) = setup(&base, "claude");
    let dest = base.join("portable");
    let err = coord
        .prepare_claude_portable_copy(&store, Some(&dest), &Interrupted)
        .unwrap_err();
    assert_wait(&coord, &dest, err);
}

#[test]
fn interrupted_offline_msix_stops_before_publication_while_plain_zip_stays_local() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (coord, _, mut files) = setup(&base, "codex");
    let dest = base.join("portable");
    let install = |path: &Path| {
        coord.install_or_update_codex_portable_from_archive(
            path,
            &dest,
            &CodexArchiveInstallOptions {
                auto_relocalize: false,
                ..Default::default()
            },
            &Interrupted,
            &Interrupted,
        )
    };
    let msix = base.join("copy.msix");
    fs::write(&msix, installer::build_zip_from_files(&files).unwrap()).unwrap();
    assert_wait(&coord, &dest, install(&msix).unwrap_err());
    let zip = base.join("copy.zip");
    files.retain(|name, _| name.starts_with("app/"));
    fs::write(&zip, installer::build_zip_from_files(&files).unwrap()).unwrap();
    let result = install(&zip).unwrap();
    assert_eq!(
        result.baseline_state_after_publish,
        InstallBaselineState::RecordedLocalInitialBaseline
    );
}

#[test]
fn published_copy_verifies_without_an_optional_store_exception() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (coord, store, _) = setup(&base, "codex");
    let result = coord
        .validate_published_codex_dir(&store, &Interrupted)
        .unwrap();
    assert_eq!(result.app_version, "21.1.2");
}

#[test]
fn interrupted_recovery_only_defers_a_store_dependent_sidecar() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (coord, store, _) = setup(&base, "codex");
    let asar = store.join("app/resources/app.asar");
    let hash = AsarFixtureBuilder::new()
        .with_package_version("codex", "21.1.2")
        .add_unpacked_file("native.node", b"MZfixture".to_vec())
        .write_to_disk(&asar)
        .unwrap();
    fs::write(
        store.join("app/ChatGPT.exe"),
        build_synthetic_host_pe(&[("app.asar", &hash)]),
    )
    .unwrap();
    let pe = asar_core::unpacked_sidecar_dir(&asar).join("native.node");
    let recover = || coord.recovered_codex_dir(&store, &Interrupted);
    assert!(recover().unwrap().is_some());
    fs::write(&pe, b"MZfixture-extra").unwrap();
    let error = recover().unwrap_err();
    assert!(error.message.contains("fixture timeout"), "{error:?}");
    fs::write(&pe, b"MZ").unwrap();
    assert!(recover().unwrap().is_none());
}

#[test]
fn legacy_lookup_only_reports_unavailable_for_matching_store_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (coord, store, _) = setup(&base, "codex");
    let clone = base.join("copy");
    fs::create_dir(&clone).unwrap();
    let blockmap = clone.join("AppxBlockMap.xml");
    fs::write(&blockmap, b"<unrelated/>").unwrap();
    let lookup = || coord.find_verified_matching_store_blockmap_readonly(&clone, &Interrupted);
    assert!(lookup().unwrap().is_none());
    fs::copy(store.join("AppxBlockMap.xml"), &blockmap).unwrap();
    let err = lookup().unwrap_err();
    assert!(err.to_string().contains("fixture timeout"));
    assert!(!base.join("state").exists());
}

#[test]
fn legacy_default_verifier_only_fills_in_missing_evidence() {
    struct Verdict(CodeSignatureStatus);
    impl SignatureVerifier for Verdict {
        fn verify_installation(&self, _: &Path, _: Option<&Path>) -> CodeSignatureStatus {
            CodeSignatureStatus::UnsignedOrUnverified
        }
        fn verify_store_package_provenance(&self, _: &Path, _: &str) -> CodeSignatureStatus {
            self.0.clone()
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (coord, store, _) = setup(&base, "codex");
    let fallback = Verdict(CodeSignatureStatus::VerifiedOfficial {
        publisher: "fallback".into(),
    });
    let coord = coord.with_signature_verifiers(
        crate::SignatureVerifierRegistry::conservative()
            .with_verifier_override("codex", std::sync::Arc::new(fallback)),
    );
    let clone = base.join("copy");
    fs::create_dir(&clone).unwrap();
    fs::copy(
        store.join("AppxBlockMap.xml"),
        clone.join("AppxBlockMap.xml"),
    )
    .unwrap();
    let lookup =
        |status| coord.find_verified_matching_store_blockmap_readonly(&clone, &Verdict(status));
    assert!(lookup(CodeSignatureStatus::VerificationFailed {
        reason: "identity mismatch".into()
    })
    .unwrap()
    .is_none());
    assert!(lookup(CodeSignatureStatus::VerificationUnavailable {
        reason: "timeout".into()
    })
    .is_err());
    let proof = lookup(CodeSignatureStatus::UnsignedOrUnverified)
        .unwrap()
        .unwrap();
    assert_eq!(proof.3, "fallback");
    assert!(!base.join("state").exists());
}
