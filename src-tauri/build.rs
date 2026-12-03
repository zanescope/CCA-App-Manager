#[path = "build_support/flavor_config.rs"]
mod flavor_config;
#[path = "build_support/flavor_schema.rs"]
mod flavor_schema;

fn write_connection_flavor() -> Result<(), &'static str> {
    use std::{env, fs, path::PathBuf};

    println!("cargo:rerun-if-env-changed=CCA_FLAVOR_CONFIG");
    println!("cargo:rerun-if-env-changed=CCA_FLAVOR_LOGO_PATH");
    let config = env::var_os("CCA_FLAVOR_CONFIG").map(PathBuf::from);
    let logo = env::var_os("CCA_FLAVOR_LOGO_PATH").map(PathBuf::from);
    let compiled = flavor_config::compile_from_paths(config.as_deref(), logo.as_deref(), |path| {
        println!("cargo:rerun-if-changed={}", path.display());
    })?;
    let flavor = compiled.public;
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing Cargo output directory")?);
    if let Some(portal) = &flavor.client_portal {
        println!("cargo:rustc-cfg=cca_client_portal");
        if portal.codex_in_process_sidebar {
            println!("cargo:rustc-cfg=cca_codex_account_sidebar");
            if env::var("TARGET").as_deref() == Ok("x86_64-pc-windows-msvc") {
                let workspace = PathBuf::from(
                    env::var_os("CARGO_MANIFEST_DIR").ok_or("missing Cargo manifest directory")?,
                );
                let addon = workspace.join("../target/release/codex_sidebar_native.dll");
                println!("cargo:rerun-if-changed={}", addon.display());
                if addon.is_file() {
                    fs::copy(addon, out.join("codex-sidebar-native.dll"))
                        .map_err(|_| "cannot embed Codex route switch addon")?;
                    println!("cargo:rustc-cfg=cca_codex_route_switch");
                } else if env::var("PROFILE").as_deref() == Ok("release") {
                    return Err("build the x64 Codex sidebar addon with npm run tauri:build");
                }
            }
        }
        for placement in &portal.requested_host_placements {
            println!("cargo:warning=clientPortal: {placement}");
        }
    }
    let public =
        serde_json::to_vec(&flavor).map_err(|_| "cannot encode public connection policy")?;
    let account =
        serde_json::to_vec(&compiled.account).map_err(|_| "cannot encode portal probe policy")?;
    fs::write(out.join("portal-account-policy.json"), account)
        .map_err(|_| "cannot write portal probe policy")?;
    fs::write(out.join("connection-flavor.json"), public)
        .map_err(|_| "cannot write public connection policy")
}

fn main() {
    if let Err(reason) = write_connection_flavor() {
        panic!("CCA_FLAVOR_CONFIG: {reason}");
    }
    // TaskDialogIndirect is a loader import for Tauri's Windows runtime. Link
    // the v6 manifest into every executable, including the library test harness.
    // Keep Tauri's version and icon resources without a second resource #1.
    if std::env::var("TARGET").is_ok_and(|t| t.ends_with("windows-msvc")) {
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'");
        tauri_build::try_build(
            tauri_build::Attributes::new()
                .windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest()),
        )
        .expect("failed to build Windows resources");
    } else {
        tauri_build::build();
    }
}
