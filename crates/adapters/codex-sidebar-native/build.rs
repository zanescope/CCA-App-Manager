// The addon and installer compile the same policy. The host cannot select an endpoint.
#[allow(dead_code)]
#[path = "../../../src-tauri/build_support/flavor_config.rs"]
mod flavor_config;
#[allow(dead_code)]
#[path = "../../../src-tauri/build_support/flavor_schema.rs"]
mod flavor_schema;

fn main() {
    use std::{env, fs, path::PathBuf};
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../src-tauri");
    println!("cargo:rerun-if-env-changed=CCA_FLAVOR_CONFIG");
    println!("cargo:rerun-if-env-changed=CCA_FLAVOR_LOGO_PATH");
    let config = env::var_os("CCA_FLAVOR_CONFIG").map(|path| root.join(path));
    let logo = env::var_os("CCA_FLAVOR_LOGO_PATH")
        .map(PathBuf::from)
        .map(|path| {
            if config.is_some() {
                path
            } else {
                root.join(path)
            }
        });
    let policy = flavor_config::compile_from_paths(config.as_deref(), logo.as_deref(), |p| {
        println!("cargo:rerun-if-changed={}", p.display());
    })
    .expect("invalid desktop portal configuration");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let bytes = serde_json::to_vec(&(&policy.public, &policy.account)).unwrap();
    let hash = hex::encode(ring::digest::digest(&ring::digest::SHA256, &bytes));
    println!("cargo:rustc-env=CCA_NATIVE_POLICY=cca-portal-inline-v1-{hash}");
    fs::write(out.join("policy.json"), bytes).unwrap();
}
