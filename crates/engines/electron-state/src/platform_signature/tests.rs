use super::*;

#[test]
fn windows_authenticode_pins_both_subject_and_marketplace_issuer() {
    let pin = OfficialPublisherPin::openai_codex();

    let valid = parse_authenticode_json(
        r#"{
          "status":"Valid",
          "statusMessage":"Signature verified.",
          "subject":"CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B",
          "issuer":"CN=Microsoft Marketplace CA G 028, O=Microsoft Corporation, C=US",
          "thumbprint":"ABCDEF"
        }"#,
    )
    .unwrap();
    assert!(matches!(
        evaluate_authenticode_report(&valid, &pin),
        CodeSignatureStatus::VerifiedOfficial { .. }
    ));

    let wrong_issuer = parse_authenticode_json(
        r#"{
          "status":"Valid",
          "statusMessage":"Signature verified.",
          "subject":"CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B",
          "issuer":"CN=Contoso CA, O=Contoso, C=US",
          "thumbprint":"ABCDEF"
        }"#,
    )
    .unwrap();
    assert!(matches!(
        evaluate_authenticode_report(&wrong_issuer, &pin),
        CodeSignatureStatus::VerificationFailed { .. }
    ));

    let unsigned = parse_authenticode_json(
        r#"{"status":"NotSigned","statusMessage":"","subject":"","issuer":"","thumbprint":""}"#,
    )
    .unwrap();
    assert_eq!(
        evaluate_authenticode_report(&unsigned, &pin),
        CodeSignatureStatus::UnsignedOrUnverified
    );
}

#[test]
fn macos_codesign_gate_blocks_chatgpt_classic_same_team_and_detects_nofile_exhaustion() {
    let pin = OfficialPublisherPin::openai_codex();

    assert!(matches!(
        evaluate_macos_codesign_gate(
            true,
            "",
            Some("com.openai.codex"),
            Some("2DC432GLL2"),
            true,
            "",
            &pin
        ),
        CodeSignatureStatus::VerifiedOfficial { .. }
    ));

    // Same OpenAI Team ID `2DC432GLL2`, WRONG product `com.openai.chat` -> REJECTED!
    let classic = evaluate_macos_codesign_gate(
        true,
        "",
        Some("com.openai.chat"),
        Some("2DC432GLL2"),
        true,
        "",
        &pin,
    );
    match classic {
        CodeSignatureStatus::VerificationFailed { reason } => {
            assert!(reason.contains("ChatGPT Classic"), "got: {reason}");
        }
        other => panic!("expected VerificationFailed for ChatGPT Classic, got {other:?}"),
    }

    // Gatekeeper `Too many open files` must NOT report signature rejection.
    let nofile = evaluate_macos_codesign_gate(
        true,
        "",
        Some("com.openai.codex"),
        Some("2DC432GLL2"),
        false,
        "/Applications/Codex.app: Too many open files",
        &pin,
    );
    assert!(
        matches!(nofile, CodeSignatureStatus::VerificationUnavailable { .. }),
        "{nofile:?}"
    );
    match nofile {
        CodeSignatureStatus::VerificationUnavailable { reason } => {
            assert!(reason.contains("打开文件数达到上限"));
            assert!(reason.contains("并非签名无效"));
        }
        other => panic!("expected VerificationUnavailable with nofile guidance, got {other:?}"),
    }

    assert_eq!(
        parse_macos_team_identifier("Authority=Developer ID\nTeamIdentifier=2DC432GLL2\n"),
        Some("2DC432GLL2".to_string())
    );
    assert_eq!(
        parse_xml_bundle_identifier(
            "<dict><key>CFBundleIdentifier</key><string>com.openai.codex</string></dict>"
        ),
        Some("com.openai.codex".to_string())
    );

    // Real binary (`bplist00`) Info.plist must ALSO parse cleanly!
    let mut bplist_bytes = Vec::new();
    let dict = plist::Dictionary::from_iter([(
        "CFBundleIdentifier",
        plist::Value::String("com.openai.codex".into()),
    )]);
    plist::Value::Dictionary(dict)
        .to_writer_binary(&mut bplist_bytes)
        .unwrap();
    assert!(bplist_bytes.starts_with(b"bplist"));
    assert_eq!(
        parse_plist_bundle_identifier(&bplist_bytes),
        Some("com.openai.codex".to_string())
    );
}

#[test]
fn windows_authenticode_accepts_official_openai_opco_exe_and_blocks_wrong_product() {
    let pin = OfficialPublisherPin::openai_codex();
    let openai_exe = parse_authenticode_json(
        r#"{
          "status":"Valid",
          "statusMessage":"Signature verified.",
          "subject":"CN=\"OpenAI OpCo, LLC\", O=\"OpenAI OpCo, LLC\", L=San Francisco, S=California, C=US",
          "issuer":"CN=Microsoft ID Verified CS AOC CA 04, O=Microsoft Corporation, C=US",
          "thumbprint":"ABCDEF"
        }"#,
    )
    .unwrap();

    let tmp = std::env::temp_dir().join(format!("cca_sig_product_check_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let codex_dir = tmp.join("codex");
    let chatgpt_dir = tmp.join("chatgpt");
    std::fs::create_dir_all(&codex_dir).unwrap();
    std::fs::create_dir_all(&chatgpt_dir).unwrap();
    for (root, product) in [
        (&codex_dir, "codex-desktop"),
        (&chatgpt_dir, "chatgpt-desktop"),
    ] {
        asar_core::fixture::AsarFixtureBuilder::new()
            .with_package_version(product, "1.0.0")
            .write_to_disk(&root.join("resources/app.asar"))
            .unwrap();
    }
    std::fs::write(
        codex_dir.join("AppxManifest.xml"),
        r#"<Package><Identity Name="OpenAI.Codex" Version="26.1120.5083.0" /></Package>"#,
    )
    .unwrap();
    std::fs::write(
        chatgpt_dir.join("AppxManifest.xml"),
        r#"<Package><Identity Name="OpenAI.ChatGPT-Desktop" Version="1.2026.1.0" /></Package>"#,
    )
    .unwrap();

    assert!(matches!(
        evaluate_authenticode_report_with_root(&openai_exe, &pin, Some(&codex_dir)),
        CodeSignatureStatus::VerifiedOfficial { .. }
    ));
    assert!(matches!(
        evaluate_authenticode_report_with_root(&openai_exe, &pin, Some(&chatgpt_dir)),
        CodeSignatureStatus::VerificationFailed { .. }
    ));
    let mut eoc = openai_exe;
    for id in ["03", "04"] {
        eoc.issuer =
            format!("CN=Microsoft ID Verified CS EOC CA {id}, O=Microsoft Corporation, C=US");
        assert!(matches!(
            evaluate_authenticode_report_with_root(&eoc, &pin, Some(&codex_dir)),
            CodeSignatureStatus::VerifiedOfficial { .. }
        ));
        assert!(matches!(
            evaluate_authenticode_report_with_root(&eoc, &pin, Some(&chatgpt_dir)),
            CodeSignatureStatus::VerificationFailed { .. }
        ));
    }
    for issuer in [
        "CN=Microsoft ID Verified CS EOC CA 030, O=Microsoft Corporation, C=US",
        "CN=Microsoft ID Verified CS EOC CA 03, O=Other, C=US",
        "CN=Microsoft ID Verified CS EOC CA 040, O=Microsoft Corporation, C=US",
        "CN=Microsoft ID Verified CS EOC CA 04, O=Other, C=US",
        "CN=Microsoft ID Verified CS EOC CA 05, O=Microsoft Corporation, C=US",
    ] {
        eoc.issuer = issuer.into();
        assert!(matches!(
            evaluate_authenticode_report_with_root(&eoc, &pin, Some(&codex_dir)),
            CodeSignatureStatus::VerificationFailed { .. }
        ));
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn windows_authenticode_accepts_official_google_antigravity_exe_and_blocks_wrong_product() {
    let pin = OfficialPublisherPin::google_antigravity_windows();
    let google_exe = parse_authenticode_json(
        r#"{
          "status":"Valid",
          "statusMessage":"Signature verified.",
          "subject":"CN=Google LLC, O=Google LLC, L=Mountain View, S=California, C=US, SERIALNUMBER=3582691, OID.2.5.4.15=Private Organization, OID.1.3.6.1.4.1.311.60.2.1.2=Delaware, OID.1.3.6.1.4.1.311.60.2.1.3=US",
          "issuer":"CN=DigiCert Trusted G4 Code Signing RSA4096 SHA384 2021 CA1, O=\"DigiCert, Inc.\", C=US",
          "thumbprint":"ABCDEF123456"
        }"#,
    )
    .unwrap();

    let tmp = std::env::temp_dir().join(format!("cca_ag_sig_product_check_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let ag_dir = tmp.join("antigravity");
    let other_google_dir = tmp.join("other_google");
    std::fs::create_dir_all(ag_dir.join("resources")).unwrap();
    std::fs::create_dir_all(other_google_dir.join("resources")).unwrap();

    let mut ag_builder = asar_core::fixture::AsarFixtureBuilder::new();
    ag_builder.add_text(
        "package.json",
        r#"{"name":"antigravity","productName":"Antigravity","version":"2.39.0"}"#,
    );
    ag_builder
        .write_to_disk(&ag_dir.join("resources").join("app.asar"))
        .unwrap();

    let mut other_builder = asar_core::fixture::AsarFixtureBuilder::new();
    other_builder.add_text(
        "package.json",
        r#"{"name":"other-google-electron-app","productName":"Other App","version":"1.0.0"}"#,
    );
    other_builder
        .write_to_disk(&other_google_dir.join("resources").join("app.asar"))
        .unwrap();

    // 1. Official Google LLC + DigiCert G4 + Antigravity package metadata -> VerifiedOfficial
    assert!(matches!(
        evaluate_authenticode_report_with_root(&google_exe, &pin, Some(&ag_dir)),
        CodeSignatureStatus::VerifiedOfficial { .. }
    ));

    // 2. Same Google LLC signer, WRONG Electron product -> VerificationFailed
    assert!(matches!(
        evaluate_authenticode_report_with_root(&google_exe, &pin, Some(&other_google_dir)),
        CodeSignatureStatus::VerificationFailed { .. }
    ));

    // 3. Rogue CA issuer -> VerificationFailed
    let mut wrong_issuer = google_exe.clone();
    wrong_issuer.issuer = "CN=SelfSigned CA, O=Untrusted, C=US".into();
    assert!(matches!(
        evaluate_authenticode_report_with_root(&wrong_issuer, &pin, Some(&ag_dir)),
        CodeSignatureStatus::VerificationFailed { .. }
    ));

    // 4. Unsigned binary -> UnsignedOrUnverified
    let unsigned = parse_authenticode_json(
        r#"{"status":"NotSigned","statusMessage":"","subject":"","issuer":"","thumbprint":""}"#,
    )
    .unwrap();
    assert_eq!(
        evaluate_authenticode_report_with_root(&unsigned, &pin, Some(&ag_dir)),
        CodeSignatureStatus::UnsignedOrUnverified
    );

    // A Windows publisher profile alone does not establish macOS trust.
    assert!(matches!(
        evaluate_macos_codesign_gate(
            true,
            "",
            Some("com.google.antigravity"),
            Some("EQHXZ8M8AV"),
            true,
            "",
            &pin
        ),
        CodeSignatureStatus::VerificationFailed { .. }
    ));
    assert!(matches!(
        evaluate_macos_codesign_gate(
            true,
            "",
            Some("com.google.antigravity-ide"),
            Some("EQHXZ8M8AV"),
            true,
            "",
            &pin
        ),
        CodeSignatureStatus::VerificationFailed { .. }
    ));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn macos_requires_pinned_publisher_and_matching_product_on_a_valid_signature() {
    let codex = OfficialPublisherPin::openai_codex();
    let id = Some("com.openai.codex");
    let team = Some("2DC432GLL2");
    for (valid, actual_team, spctl) in [
        (false, team, true),
        (true, Some("OTHER_TEAM"), true),
        (true, None, true),
        (true, team, false),
    ] {
        assert!(matches!(
            evaluate_macos_codesign_gate(valid, "", id, actual_team, spctl, "", &codex),
            CodeSignatureStatus::VerificationFailed { .. }
        ));
    }
    let mut empty = codex.clone();
    empty.macos_bundle_ids.clear();
    for pin in [
        empty,
        OfficialPublisherPin::anthropic_claude_windows(),
        OfficialPublisherPin::google_antigravity_windows(),
    ] {
        assert!(!pin.has_macos_pin());
        let id = pin.macos_bundle_ids.first().map(String::as_str);
        assert!(matches!(
            evaluate_macos_codesign_gate(true, "", id, team, true, "", &pin),
            CodeSignatureStatus::VerificationFailed { .. }
        ));
    }
}

#[test]
fn macos_desktop_publishers_require_both_identity_fields_and_both_assessments() {
    for (pin, product, team, other) in [
        (
            PlatformSignatureVerifier::for_anthropic_claude().pin,
            "com.anthropic.claudefordesktop",
            "Q6L2SF6YDW",
            "com.anthropic.claudefordesktop.helper",
        ),
        (
            PlatformSignatureVerifier::for_google_antigravity().pin,
            "com.google.antigravity",
            "EQHXZ8M8AV",
            "com.google.antigravity-ide",
        ),
    ] {
        let id = Some(product);
        let signer = Some(team);
        assert!(matches!(
            evaluate_macos_codesign_gate(true, "", id, signer, true, "", &pin),
            CodeSignatureStatus::VerifiedOfficial { .. }
        ));
        for (valid, app, signed_by, assessed) in [
            (false, id, signer, true),
            (true, id, signer, false),
            (true, id, Some("OTHER_TEAM"), true),
            (true, id, None, true),
            (true, Some(other), signer, true),
            (true, None, signer, true),
        ] {
            assert!(matches!(
                evaluate_macos_codesign_gate(valid, "", app, signed_by, assessed, "", &pin),
                CodeSignatureStatus::VerificationFailed { .. }
            ));
        }
    }
}

#[cfg(windows)]
#[test]
fn windows_authenticode_script_runs_under_constrained_language_mode() {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    let exe = std::env::current_exe().expect("resolve current test binary");
    let prod_script = build_windows_authenticode_ps_script(&exe);
    let wrapped = format!(
        "$ErrorActionPreference = 'Stop'\n$ExecutionContext.SessionState.LanguageMode = 'ConstrainedLanguage'\nif ($ExecutionContext.SessionState.LanguageMode -ne 'ConstrainedLanguage') {{ throw 'failed to enter ConstrainedLanguage' }}\n{prod_script}\n"
    );
    let out = Command::new(powershell_executable())
        .args(["-NoProfile", "-NonInteractive", "-Command", &wrapped])
        .creation_flags(0x0800_0000)
        .output()
        .expect("spawn powershell for ConstrainedLanguage test");
    assert!(
        out.status.success(),
        "Authenticode script failed under ConstrainedLanguage: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = parse_authenticode_json(String::from_utf8_lossy(&out.stdout).trim())
        .expect("parse ConstrainedLanguage Authenticode JSON");
    assert!(!report.status.is_empty());
}

#[test]
fn signed_store_family_projection_is_bound_to_the_registered_package() {
    let script = build_windows_store_package_ps_script("Claude", Path::new("C:/fixture/Claude"));
    assert!(script.contains("$pkg.PackageFamilyName"));
    assert!(script.contains("$pkg.Version"));
}

#[test]
fn windows_store_package_provenance_requires_registered_store_root_and_marketplace_catalog() {
    let pin = OfficialPublisherPin::openai_codex();
    let pkg_root =
        Path::new(r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1120.5083.0_x64__2p2nqsd0c76g0");

    let valid_probe = parse_windows_store_package_json(
        r#"{
          "PackageName":"OpenAI.Codex",
          "PackagePublisher":"CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B",
          "InstallLocation":"C:\\Program Files\\WindowsApps\\OpenAI.Codex_26.1120.5083.0_x64__2p2nqsd0c76g0",
          "SignatureKind":"Store",
          "PackageStatus":"Ok",
          "CatStatus":"Valid",
          "CatSubject":"CN=50BDFD77-8903-4850-9FFE-6E8522F64D5B",
          "CatIssuer":"CN=Microsoft Marketplace CA G 024, OU=AOC, O=Microsoft Corporation, L=Redmond, S=Washington, C=US"
        }"#,
    )
    .unwrap();
    assert!(matches!(
        evaluate_windows_store_package_provenance(&valid_probe, pkg_root, "OpenAI.Codex", &pin),
        CodeSignatureStatus::VerifiedOfficial { .. }
    ));

    // 1. Forged/copied directory that is NOT the OS-registered Store InstallLocation MUST fail!
    let attacker_dir = Path::new(r"C:\Temp\FakeStoreCopy");
    assert!(matches!(
        evaluate_windows_store_package_provenance(&valid_probe, attacker_dir, "OpenAI.Codex", &pin),
        CodeSignatureStatus::VerificationFailed { .. }
    ));

    // 2. Sideloaded / Developer package (`SignatureKind != Store`) MUST fail!
    let mut sideloaded = valid_probe.clone();
    sideloaded.signature_kind = Some("Developer".into());
    assert!(matches!(
        evaluate_windows_store_package_provenance(&sideloaded, pkg_root, "OpenAI.Codex", &pin),
        CodeSignatureStatus::VerificationFailed { .. }
    ));

    // 3. Invalid or non-Marketplace CodeIntegrity.cat MUST fail!
    let mut bad_cat = valid_probe.clone();
    bad_cat.cat_issuer = Some("CN=Rogue CA, O=Untrusted".into());
    assert!(matches!(
        evaluate_windows_store_package_provenance(&bad_cat, pkg_root, "OpenAI.Codex", &pin),
        CodeSignatureStatus::VerificationFailed { .. }
    ));

    // 4. Unregistered package (`PackageName = null`) stays `UnsignedOrUnverified`.
    let unregistered = parse_windows_store_package_json(r#"{"PackageName":null}"#).unwrap();
    assert!(matches!(
        evaluate_windows_store_package_provenance(&unregistered, pkg_root, "OpenAI.Codex", &pin),
        CodeSignatureStatus::UnsignedOrUnverified
    ));

    // 5. OS-registered Store InstallLocation discovery script & parser handle single string,
    //    array, and empty outputs, and load Appx via explicit system path.
    let disc_script = build_windows_store_discovery_ps_script("OpenAI.Codex");
    assert!(
        disc_script.contains(r"System32\WindowsPowerShell\v1.0\Modules\Appx\Appx.psd1")
            && !disc_script.contains("Import-Module Appx"),
        "Store discovery script must use explicit system Appx.psd1 path: {disc_script}"
    );
    assert_eq!(
        parse_windows_store_discovery_json(
            r#"{"Locations":"C:\\Program Files\\WindowsApps\\OpenAI.Codex_26.1120.5083.0_x64__2p2nqsd0c76g0"}"#
        )
        .unwrap(),
        vec![PathBuf::from(
            r"C:\Program Files\WindowsApps\OpenAI.Codex_26.1120.5083.0_x64__2p2nqsd0c76g0"
        )]
    );
    assert_eq!(
        parse_windows_store_discovery_json(
            r#"{"Locations":["C:\\Program Files\\WindowsApps\\A","C:\\Program Files\\WindowsApps\\B","C:\\Program Files\\WindowsApps\\A"]}"#
        )
        .unwrap(),
        vec![
            PathBuf::from(r"C:\Program Files\WindowsApps\A"),
            PathBuf::from(r"C:\Program Files\WindowsApps\B"),
        ]
    );
    assert!(parse_windows_store_discovery_json(r#"{"Locations":[]}"#)
        .unwrap()
        .is_empty());
}

#[test]
fn anthropic_claude_windows_developer_msix_provenance_enforces_subject_issuer_and_location() {
    let pin = OfficialPublisherPin::anthropic_claude_windows();
    let pkg_root =
        Path::new(r"C:\Program Files\WindowsApps\Claude_18.35363.2.0_x64__pzs8sxrjxfjjc");

    let valid_dev_probe = parse_windows_store_package_json(
        r#"{
          "PackageName":"Claude",
          "PackagePublisher":"CN=\"Anthropic, PBC\", O=\"Anthropic, PBC\", L=San Francisco, S=California, C=US",
          "InstallLocation":"C:\\Program Files\\WindowsApps\\Claude_18.35363.2.0_x64__pzs8sxrjxfjjc",
          "SignatureKind":"Developer",
          "PackageStatus":"Ok",
          "CatStatus":"Valid",
          "CatSubject":"CN=\"Anthropic, PBC\", O=\"Anthropic, PBC\", L=San Francisco, S=California, C=US",
          "CatIssuer":"CN=DigiCert Trusted G4 Code Signing RSA4096 SHA384 2021 CA1, O=\"DigiCert, Inc.\", C=US"
        }"#,
    )
    .unwrap();
    assert!(matches!(
        evaluate_windows_store_package_provenance(&valid_dev_probe, pkg_root, "Claude", &pin),
        CodeSignatureStatus::VerifiedOfficial { .. }
    ));

    // Wrong install root MUST fail closed
    assert!(matches!(
        evaluate_windows_store_package_provenance(
            &valid_dev_probe,
            Path::new(r"C:\Temp\SpoofedClaude"),
            "Claude",
            &pin
        ),
        CodeSignatureStatus::VerificationFailed { .. }
    ));

    // Wrong issuer CA MUST fail closed
    let mut rogue_ca = valid_dev_probe.clone();
    rogue_ca.cat_issuer = Some("CN=SelfSigned Root, O=Attacker".into());
    assert!(matches!(
        evaluate_windows_store_package_provenance(&rogue_ca, pkg_root, "Claude", &pin),
        CodeSignatureStatus::VerificationFailed { .. }
    ));

    // Wrong publisher subject MUST fail closed
    let mut wrong_pub = valid_dev_probe.clone();
    wrong_pub.package_publisher = Some("CN=Other Vendor, O=Other Vendor".into());
    assert!(matches!(
        evaluate_windows_store_package_provenance(&wrong_pub, pkg_root, "Claude", &pin),
        CodeSignatureStatus::VerificationFailed { .. }
    ));
}

#[cfg(windows)]
#[test]
fn windows_store_and_authenticode_scripts_survive_inherited_ps7_module_path() {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    let exe = std::env::current_exe().expect("resolve current test binary");
    let store_script =
        build_windows_store_package_ps_script("OpenAI.Codex", Path::new(r"C:\Fake\Pkg"));
    assert!(
        store_script.contains(r"System32\WindowsPowerShell\v1.0\Modules\Microsoft.PowerShell.Security\Microsoft.PowerShell.Security.psd1"),
        "Store probe script must load Microsoft.PowerShell.Security via explicit system path: {store_script}"
    );
    assert!(
        store_script.contains(r"System32\WindowsPowerShell\v1.0\Modules\Appx\Appx.psd1"),
        "Store probe script must load Appx via explicit system path: {store_script}"
    );
    assert!(
        !store_script.contains("Import-Module Microsoft.PowerShell.Security")
            && !store_script.contains("Import-Module Appx"),
        "Store probe script must NEVER import modules by bare name: {store_script}"
    );

    // Simulate an inherited PowerShell 7 `PSModulePath` containing incompatible/corrupt
    // manifests for BOTH `Microsoft.PowerShell.Security` and `Appx` that would throw
    // `FormatXmlUpdateException` / load failure if imported by bare name.
    let tmp = std::env::temp_dir().join(format!(
        "cca_ps7_modpath_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let fake_sec = tmp.join("Microsoft.PowerShell.Security");
    let fake_appx = tmp.join("Appx");
    std::fs::create_dir_all(&fake_sec).unwrap();
    std::fs::create_dir_all(&fake_appx).unwrap();
    std::fs::write(
        fake_sec.join("Microsoft.PowerShell.Security.psd1"),
        "@{ ModuleVersion = '9.9.9'; FormatsToProcess = @('broken.ps1xml') }",
    )
    .unwrap();
    std::fs::write(fake_sec.join("broken.ps1xml"), "<Configuration><BROKEN").unwrap();
    std::fs::write(
        fake_appx.join("Appx.psd1"),
        "@{ ModuleVersion = '9.9.9'; FormatsToProcess = @('broken.ps1xml') }",
    )
    .unwrap();
    std::fs::write(fake_appx.join("broken.ps1xml"), "<Configuration><BROKEN").unwrap();

    // 1. Even with a poisoned `PSModulePath` explicitly injected into the child process,
    //    explicit system-path imports of BOTH `Microsoft.PowerShell.Security.psd1` and
    //    `Appx.psd1` plus Authenticode probing MUST succeed cleanly!
    let auth_script = build_windows_authenticode_ps_script(&exe);
    let probe_both = format!(
        "$ErrorActionPreference = 'Stop'; \
         $appxModule = Join-Path $env:WINDIR 'System32\\WindowsPowerShell\\v1.0\\Modules\\Appx\\Appx.psd1'; \
         Import-Module $appxModule -ErrorAction Stop; \
         {auth_script}"
    );
    let out = Command::new(powershell_executable())
        .env("PSModulePath", &tmp)
        .args(["-NoProfile", "-NonInteractive", "-Command", &probe_both])
        .creation_flags(0x0800_0000)
        .output()
        .expect("spawn powershell with poisoned PSModulePath");
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(
        out.status.success(),
        "Explicit system module imports must survive poisoned PSModulePath! stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = parse_authenticode_json(String::from_utf8_lossy(&out.stdout).trim())
        .expect("parse Authenticode JSON under poisoned PSModulePath");
    assert!(!report.status.is_empty());
}

#[cfg(windows)]
#[test]
fn windows_pe_wintrust_accepts_signed_rejects_unsigned_and_tampered_and_accepts_live_claude() {
    // 1. Unsigned Rust test executable must be rejected.
    let self_exe = std::env::current_exe().expect("resolve current test binary");
    assert!(
        !verify_windows_pe_wintrust(&self_exe),
        "unsigned test binary must fail WinVerifyTrust"
    );

    // 2. Live-host read-only verification against installed Squirrel Claude Desktop
    //    (e.g. `%LOCALAPPDATA%\AnthropicClaude\app-19.9903.1`), ensuring:
    //    - Embedded-signed `claude.exe` and dual-signed `OpenConsole.exe` / `conpty.dll` /
    //      `msalruntime.dll` pass `verify_windows_pe_wintrust`,
    //    - A 1-byte tampered copy of an embedded-signed binary fails `verify_windows_pe_wintrust`,
    //    - `classify_install_baseline` classifies the installation cleanly as
    //      `VerifiedOfficialBaseline` / `PatchedByCca` (never `UpgradeIncomplete`).
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let claude_base = PathBuf::from(local_app_data).join("AnthropicClaude");
        if let Ok(entries) = std::fs::read_dir(&claude_base) {
            let mut app_dirs: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_dir()
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.starts_with("app-"))
                        && p.join("resources").join("app.asar").is_file()
                        && p.join("claude.exe").is_file()
                })
                .collect();
            app_dirs.sort();
            if let Some(root) = app_dirs.pop() {
                let primary_asar = root.join("resources").join("app.asar");
                let exe_path = root.join("claude.exe");
                // Only assert WinVerifyTrust on `claude.exe` when it is still stock-signed
                // (a CCA-localized dev install intentionally updates `claude.exe`'s embedded ASAR hash).
                if probe_windows_authenticode(&exe_path)
                    .is_ok_and(|rep| rep.status.eq_ignore_ascii_case("Valid"))
                {
                    assert!(
                        verify_windows_pe_wintrust(&exe_path),
                        "embedded-signed {} must pass WinVerifyTrust",
                        exe_path.display()
                    );
                }

                // Tamper a copy of dual-signed `OpenConsole.exe` by 1 byte -> MUST FAIL!
                let sample = root
                    .join("resources")
                    .join("app.asar.unpacked")
                    .join("node_modules")
                    .join("node-pty")
                    .join("prebuilds")
                    .join("win32-x64")
                    .join("conpty")
                    .join("OpenConsole.exe");
                if sample.is_file() {
                    assert!(
                        verify_windows_pe_wintrust(&sample),
                        "dual-signed {} must pass WinVerifyTrust",
                        sample.display()
                    );
                    let tmp = std::env::temp_dir().join(format!(
                        "cca_wintrust_tamper_{}_{}.exe",
                        std::process::id(),
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap()
                            .as_nanos()
                    ));
                    let mut tampered = std::fs::read(&sample).expect("read OpenConsole.exe");
                    let mid = tampered.len() / 2;
                    tampered[mid] ^= 0x55;
                    std::fs::write(&tmp, &tampered).expect("write tampered copy");
                    let tampered_ok = verify_windows_pe_wintrust(&tmp);
                    let _ = std::fs::remove_file(&tmp);
                    assert!(
                        !tampered_ok,
                        "1-byte tampered copy of dual-signed PE must fail WinVerifyTrust"
                    );
                }

                // Verify all post-pack signed & dual-signed unpacked PE sidecars cleanly.
                let parsed = asar_core::open_header(&primary_asar).expect("open app.asar header");
                let verifier = PlatformSignatureVerifier::for_anthropic_claude();
                let unpacked_count = parsed
                    .verify_unpacked_sidecar_with_verifiers(
                        &primary_asar,
                        None,
                        Some(&|pe| verifier.verify_unpacked_pe_authenticode(pe)),
                    )
                    .expect("all post-pack signed unpacked PE sidecars must verify cleanly");
                assert!(unpacked_count >= 1);
            }
        }
    }
}

#[test]
fn incomplete_authenticode_reports_are_not_signer_verdicts() {
    for report in [
        r#"{}"#,
        r#"{"status":null}"#,
        r#"{"status":"UnknownError","statusMessage":"fixture"}"#,
        r#"{"status":"Valid","subject":"CN=fixture"}"#,
        r#"{"status":"Valid","issuer":"CN=fixture","subject":"CN=fixture","thumbprint":false}"#,
        r#"{"status":"  "}"#,
    ] {
        assert!(parse_authenticode_json(report).is_err(), "{report}");
    }
}

#[cfg(windows)]
#[test]
fn three_desktop_hosts_distinguish_an_unavailable_probe_from_an_invalid_signature() {
    let root = std::env::temp_dir();
    let missing = root
        .join(tx_engine::next_tx_id("missing-host"))
        .with_extension("exe");
    for verifier in [
        PlatformSignatureVerifier::for_openai_codex(),
        PlatformSignatureVerifier::for_anthropic_claude(),
        PlatformSignatureVerifier::for_google_antigravity(),
    ] {
        let status = verifier.verify_installation(&root, Some(&missing));
        assert!(matches!(
            status,
            CodeSignatureStatus::VerificationUnavailable { .. }
        ));
    }
    assert!(!missing.exists());
}

#[cfg(windows)]
#[test]
fn an_unsupported_native_format_has_a_definitive_non_official_verdict() {
    use windows_sys::Win32::Foundation::TRUST_E_SUBJECT_FORM_UNKNOWN;
    let root = std::env::temp_dir();
    let host = root
        .join(tx_engine::next_tx_id("format-probe"))
        .with_extension("exe");
    let file = asar_core::fixture::build_synthetic_electron_exe(&[("app.asar", &"a".repeat(64))]);
    std::fs::write(&host, file).unwrap();
    let native = authenticode::native_trust_status(&host);
    let outcome =
        PlatformSignatureVerifier::for_openai_codex().verify_installation(&root, Some(&host));
    std::fs::remove_file(&host).unwrap();
    assert_eq!(native, Some(TRUST_E_SUBJECT_FORM_UNKNOWN));
    assert!(
        matches!(
            outcome,
            CodeSignatureStatus::VerificationFailed { .. }
                | CodeSignatureStatus::UnsignedOrUnverified
        ),
        "{outcome:?}"
    );
}

#[test]
fn unknown_error_requires_independent_format_evidence_and_can_only_be_rejected() {
    let raw = r#"{"status":"UnknownError","statusMessage":"untrusted","subject":"","issuer":"","thumbprint":""}"#;
    assert!(parse_authenticode_json(raw).is_err());
    let report = authenticode::parse_authenticode_with_format_check(raw, || true).unwrap();
    assert!(matches!(
        evaluate_authenticode_report(&report, &OfficialPublisherPin::openai_codex()),
        CodeSignatureStatus::VerificationFailed { .. }
    ));
    for incomplete in [
        r#"{"status":"UnknownError"}"#,
        r#"{"status":"UnknownError","subject":"CN=other","issuer":"","thumbprint":""}"#,
        r#"{"status":"UnknownError","subject":"","issuer":"other","thumbprint":""}"#,
        r#"{"status":"UnknownError","subject":"","issuer":"","thumbprint":"1234"}"#,
    ] {
        assert!(
            authenticode::parse_authenticode_with_format_check(incomplete, || panic!(
                "unexpected fallback"
            ))
            .is_err()
        );
    }
}

#[test]
fn local_appx_text_cannot_replace_required_product_metadata() {
    let root = std::env::temp_dir().join(tx_engine::next_tx_id("product-identity"));
    let resources = root.join("resources");
    std::fs::create_dir_all(&resources).unwrap();
    let pin = OfficialPublisherPin::openai_codex();
    let absent = verify_windows_product_identity(&root, &pin);
    std::fs::write(
        root.join("AppxManifest.xml"),
        r#"<Package><Identity Name="OpenAI.Codex"/></Package>"#,
    )
    .unwrap();
    let manifest_only = verify_windows_product_identity(&root, &pin);
    let host = resources.join("app.asar");
    asar_core::fixture::AsarFixtureBuilder::new()
        .with_package_version("other-app", "1.0.0")
        .write_to_disk(&host)
        .unwrap();
    let wrong = verify_windows_product_identity(&root, &pin);
    asar_core::fixture::AsarFixtureBuilder::new()
        .with_package_version("codex-desktop", "1.0.0")
        .write_to_disk(&host)
        .unwrap();
    let matching = verify_windows_product_identity(&root, &pin);
    #[cfg(unix)]
    {
        let external = root.join("original");
        std::fs::rename(&host, &external).unwrap();
        std::os::unix::fs::symlink(&external, &host).unwrap();
        assert!(verify_windows_product_identity(&root, &pin).is_err());
    }
    std::fs::remove_dir_all(&root).unwrap();
    assert!(
        absent.is_err() && manifest_only.is_err() && wrong.is_err(),
        "no ASAR={absent:?} only manifest={manifest_only:?} unrelated ASAR={wrong:?}"
    );
    matching.unwrap();
}

#[test]
fn interrupted_store_registration_is_not_a_missing_registration() {
    let pending = PlatformSignatureVerifier::registration_from(|_| {
        CodeSignatureStatus::VerificationUnavailable {
            reason: "interrupted".into(),
        }
    });
    assert!(matches!(
        pending,
        Err(crate::InstallStateError::SignatureUnavailable(_))
    ));
    for status in [
        CodeSignatureStatus::UnsignedOrUnverified,
        CodeSignatureStatus::VerificationFailed {
            reason: "mismatch".into(),
        },
    ] {
        assert!(PlatformSignatureVerifier::registration_from(|candidate| {
            *candidate = Some(WindowsStorePackageProbe::default());
            status
        })
        .unwrap()
        .is_none());
    }
}

#[test]
fn joint_primary_profiles_check_the_installed_product_as_well_as_the_signer() {
    let root = std::env::temp_dir().join(tx_engine::next_tx_id("primary-product"));
    let asar = root.join("resources/app.asar");
    std::fs::create_dir_all(asar.parent().unwrap()).unwrap();
    let pin = OfficialPublisherPin::anthropic_claude_windows();
    let report = parse_authenticode_json(r#"{"status":"Valid","subject":"CN=\"Anthropic, PBC\", O=\"Anthropic, PBC\"","issuer":"CN=DigiCert Trusted G4 Code Signing RSA4096 SHA384 2021 CA1, O=\"DigiCert, Inc.\"","thumbprint":"ABC"}"#).unwrap();
    assert!(matches!(
        evaluate_authenticode_report(&report, &pin),
        CodeSignatureStatus::VerifiedOfficial { .. }
    ));
    let assess = || evaluate_authenticode_report_with_root(&report, &pin, Some(&root));
    let missing = assess();
    asar_core::fixture::AsarFixtureBuilder::new()
        .with_package_version("other-app", "1.0.0")
        .write_to_disk(&asar)
        .unwrap();
    let wrong = assess();
    asar_core::fixture::AsarFixtureBuilder::new()
        .with_package_version("claude-desktop", "1.0.0")
        .write_to_disk(&asar)
        .unwrap();
    let matching = assess();
    std::fs::remove_file(&asar).unwrap();
    std::fs::remove_dir(asar.parent().unwrap()).unwrap();
    std::fs::remove_dir(&root).unwrap();
    assert!(matches!(
        matching,
        CodeSignatureStatus::VerifiedOfficial { .. }
    ));
    assert!(
        matches!(wrong, CodeSignatureStatus::VerificationFailed { .. }),
        "{wrong:?}"
    );
    assert!(!matches!(
        missing,
        CodeSignatureStatus::VerifiedOfficial { .. }
    ));
}

#[test]
fn joint_unrecognized_probe_status_cannot_become_a_completed_decision() {
    for status in [
        "NotSigned",
        "HashMismatch",
        "NotTrusted",
        "NotSupportedFileFormat",
        "Incompatible",
    ] {
        assert!(parse_authenticode_json(&format!(r#"{{"status":"{status}"}}"#)).is_ok());
    }
    for status in ["UnknownError", "Pending", "0", "unexpected-result"] {
        let report = format!(r#"{{"status":"{status}"}}"#);
        assert!(parse_authenticode_json(&report).is_err(), "{status}");
    }
}

#[cfg(windows)]
#[test]
fn joint_busy_archive_does_not_mean_product_mismatch() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = std::env::temp_dir().join(tx_engine::next_tx_id("identity-busy"));
    let asar = root.join("resources/app.asar");
    std::fs::create_dir_all(asar.parent().unwrap()).unwrap();
    let pin = OfficialPublisherPin::google_antigravity_windows();
    let report = parse_authenticode_json(r#"{"status":"Valid","subject":"CN=Google LLC, O=Google LLC","issuer":"CN=DigiCert Trusted G4 Code Signing RSA4096 SHA384 2021 CA1, O=\"DigiCert, Inc.\"","thumbprint":"ABC"}"#).unwrap();
    asar_core::fixture::AsarFixtureBuilder::new()
        .with_package_version("antigravity", "2.43.1")
        .write_to_disk(&asar)
        .unwrap();
    let assess = || evaluate_authenticode_report_with_root(&report, &pin, Some(&root));
    let guard = std::fs::File::options()
        .read(true)
        .share_mode(0)
        .open(&asar)
        .unwrap();
    let busy = assess();
    drop(guard);
    let ready = assess();
    std::fs::remove_file(&asar).unwrap();
    std::fs::remove_dir(asar.parent().unwrap()).unwrap();
    std::fs::remove_dir(&root).unwrap();
    assert!(
        matches!(ready, CodeSignatureStatus::VerifiedOfficial { .. }),
        "{ready:?}"
    );
    assert!(
        matches!(busy, CodeSignatureStatus::VerificationUnavailable { .. }),
        "{busy:?}"
    );
}
