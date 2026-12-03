//! Stages the isolated Windows account portal prototype for one verified Codex build.
//! SPDX-License-Identifier: AGPL-3.0-only

use std::{env, fs, io::Write, path::Path};

use asar_core::{
    file_sha256_hex,
    integrity::{read_embedded_asar_hash_file, sync_embedded_asar_hash_file},
    open_header, patch_asar_to_staged_file, AsarPatchSpec,
};

const ARCHIVE_SHA: &str = "c524092e7df40f372081771fe2afe1b2fdf4920c6df014c5432b4517a5330ba0";
const EXE_SHA: &str = "3faf2e19ac473cffee6b2b27199bd922b5aedeb3c9f5b7c73f2f488f3824bbb3";
const MAIN: &str = ".vite/build/early-bootstrap-916-47f4a741fd176386.js";
const PRELOAD: &str = ".vite/build/preload.js";
const ANCHOR: &str = "this.appServerConnectionRegistry.addConnection(oI.n,C)";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let options: Vec<_> = env::args_os().skip(1).collect();
    let [stock_root, dest, fixture_port] = options.as_slice() else {
        return Err(
            "usage: stage_account_portal <isolated-original> <new-output-directory> <fixture-port>"
                .into(),
        );
    };
    let stock_root = fs::canonicalize(Path::new(stock_root))?;
    let dest = Path::new(dest);
    let port = fixture_port.to_str().ok_or("bad port")?.parse::<u16>()?;
    if port < 1024 {
        return Err("fixture port must be unprivileged".into());
    }
    let source = stock_root.join("resources/app.asar");
    let exe = stock_root.join("ChatGPT.exe");
    if file_sha256_hex(&source)? != ARCHIVE_SHA || file_sha256_hex(&exe)? != EXE_SHA {
        return Err("the original differs from the tested Windows build".into());
    }
    let parsed = open_header(&source)?;
    if read_embedded_asar_hash_file(&exe, "app.asar")? != parsed.header_sha256() {
        return Err("the executable does not authenticate this archive".into());
    }
    let main = parsed.read_entry_utf8(MAIN)?;
    if main.matches(ANCHOR).count() != 1 {
        return Err("the local App Server registry position is ambiguous".into());
    }
    let policy = serde_json::json!({
        "fixture": true,
        "balance": format!("http://127.0.0.1:{port}/balance"),
        "validation": format!("http://127.0.0.1:{port}/v1/models"),
    });
    let binding = format!(
        "{ANCHOR},require(\"./cca-account-portal.cjs\").install(()=>this.appServerConnectionRegistry.getMaybeConnection(oI.n),{policy})"
    );
    let mut spec = AsarPatchSpec::new();
    spec.replace(MAIN, main.replacen(ANCHOR, &binding, 1).into_bytes());
    let mut preload = parsed.read_entry_bytes(PRELOAD)?;
    preload.extend(b"\n");
    preload.extend(include_bytes!("../src/account_portal/preload.js"));
    spec.replace(PRELOAD, preload);
    spec.insert(
        ".vite/build/cca-account-portal.cjs",
        include_bytes!("../src/account_portal/main.cjs").to_vec(),
    );
    fs::create_dir(dest)?;
    let outcome = patch_asar_to_staged_file(&parsed, &spec, &dest.join("app.asar"))?;
    let staged_exe = dest.join("ChatGPT.exe");
    let mut new_exe = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged_exe)?;
    new_exe.write_all(&fs::read(&exe)?)?;
    new_exe.sync_all()?;
    drop(new_exe);
    if !sync_embedded_asar_hash_file(&staged_exe, "app.asar", &outcome.header_sha256)?
        || read_embedded_asar_hash_file(&staged_exe, "app.asar")? != outcome.header_sha256
    {
        return Err("staged executable integrity mismatch".into());
    }
    println!("staged archive {}", outcome.archive_sha256);
    Ok(())
}
