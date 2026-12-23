//! Run only with two original signed Windows installs, oldest first. Use real
//! native discovery and IPC in child processes, never the operator's profile.
use super::*;
use std::{env, fs, path::PathBuf, process::Command, time::Duration};

const STEP: &str = "CCA_TEST_FIRST_INSTALL_STEP";

fn copy_unpacked(from: &Path, to: &Path) {
    fs::create_dir(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let dst = to.join(entry.file_name());
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            copy_unpacked(&entry.path(), &dst);
        } else {
            assert!(kind.is_file());
            fs::copy(entry.path(), dst).unwrap();
        }
    }
}

#[test]
#[ignore = "Requires the live signed feed and two signed Antigravity releases"]
fn signed_upgrade() {
    if let Ok(step) = env::var(STEP) {
        run_session(&step);
        return;
    }
    let temp = tempfile::Builder::new()
        .prefix("cca-first-")
        .tempdir()
        .unwrap();
    let profile = temp.path();
    let local = profile.join("AppData/Local");
    let root = local.join("Programs/Antigravity");
    fs::create_dir_all(root.join("resources")).unwrap();
    fs::create_dir_all(profile.join("AppData/Roaming")).unwrap();
    let sidecar = "resources/app.asar.unpacked";
    let install = |key| {
        let source = PathBuf::from(env::var_os(key).expect("specify both original installs"));
        for file in ["Antigravity.exe", "resources/app.asar"] {
            fs::copy(source.join(file), root.join(file)).unwrap();
        }
        copy_unpacked(&source.join(sidecar), &root.join(sidecar));
    };
    let session = |step: &str| {
        let mut child = Command::new(env::current_exe().unwrap());
        child
            .args([
                "--ignored",
                "--exact",
                "first_install::signed_upgrade",
                "--nocapture",
            ])
            .env(STEP, step)
            .env("USERPROFILE", profile)
            .env("HOME", profile)
            .env("LOCALAPPDATA", &local)
            .env("APPDATA", profile.join("AppData/Roaming"))
            .env("CODEX_HOME", profile.join(".codex"));
        if step != "online" {
            child
                .env_remove("NO_PROXY")
                .env("HTTPS_PROXY", "http://127.0.0.1:1");
        }
        assert!(child.status().unwrap().success(), "{step}");
    };
    install("CCA_TEST_ANTIGRAVITY_STOCK");
    session("first");
    fs::rename(root.join(sidecar), profile.join("previous-unpacked")).unwrap();
    install("CCA_TEST_ANTIGRAVITY_UPGRADE");
    let archive = root.join("resources/app.asar");
    let digest = || workbench::sha256_hex(&fs::read(&archive).unwrap());
    let stock = digest();
    session("offline");
    assert_eq!(stock, digest());
    // Let the real retry interval expire without touching attempt.json.
    std::thread::sleep(Duration::from_secs(61));
    session("online");
    let restored = digest();
    assert_ne!(restored, stock);
    session("restart");
    assert_eq!(restored, digest());
    // Restoring stock must return the newer archive, not the pre-upgrade one.
    session("undo");
    assert_eq!(stock, digest());
    session("after-undo");
    assert_eq!(stock, digest());
}

fn run_session(step: &str) {
    let profile = PathBuf::from(env::var_os("USERPROFILE").unwrap());
    assert_eq!(profile.parent().unwrap(), env::temp_dir());
    assert!(profile
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("cca-first-"));
    let archive = profile.join("AppData/Local/Programs/Antigravity/resources/app.asar");
    let flavor = cca_app_manager_lib::flavor::BuildFlavor::embedded();
    let state = AppState {
        coordinator: OperationCoordinator::new(
            SharedStateRoot::with_base_dir(profile.join("state")),
            PathGuard::empty(),
            AuditStore::open(profile.join("audit.jsonl")),
            &flavor.flavor_id,
        )
        .with_signature_verifiers(workbench::SignatureVerifierRegistry::production()),
        process_probe: Box::new(Stopped),
    };
    let app = configure(mock_builder(), state)
        .build(mock_context(noop_assets()))
        .unwrap();
    let view = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let call = |name, args| invoke(&view, name, &args).unwrap_or_else(|e| panic!("{name}: {e}"));
    let scan = call("scan_all_apps", Map::new());
    let detected = &scan["antigravity"];
    assert_eq!(
        Path::new(detected["asarPath"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        archive.canonicalize().unwrap()
    );
    let report = call("reconcile_client_compatibility", Map::new());
    let client = report["clients"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["app"] == "antigravity")
        .unwrap();
    println!(
        "{step}, {} r{}: {client}",
        flavor.flavor_id, report["revision"]
    );
    assert_eq!(report["configured"], true);
    assert_eq!(report["syncEnabled"], true);
    assert_eq!(report["autoRestore"], true);
    if matches!(step, "first" | "offline") {
        assert_eq!(report["revision"], 0);
        assert!(report["warning"].is_string());
    } else {
        assert!(report["revision"].as_u64().unwrap() > 0);
        assert!(report["warning"].is_null());
    }
    let expected = match step {
        "first" | "after-undo" => "available",
        "offline" => "deferred",
        "online" => "restored",
        "restart" | "undo" => "installed",
        _ => panic!("unknown step"),
    };
    assert_eq!(report["changed"], step == "online");
    assert_eq!(client["localization"], expected);
    let plugin = !flavor
        .flavor_id
        .eq_ignore_ascii_case(workbench::default_flavor_id())
        && flavor
            .client_portal
            .as_ref()
            .is_some_and(|p| p.clients.antigravity);
    assert_eq!(
        client["plugin"],
        if plugin { expected } else { "unsupported" }
    );
    let args = Map::from_iter([("asarPath".into(), json!(archive))]);
    let mut language = args.clone();
    language.insert("clearCaches".into(), json!(false));
    if step == "first" {
        call("localize_antigravity", language);
        if plugin {
            call("apply_antigravity_in_process_portal", args);
        }
    } else if step == "undo" {
        call("restore_antigravity_localization", language);
    }
}
