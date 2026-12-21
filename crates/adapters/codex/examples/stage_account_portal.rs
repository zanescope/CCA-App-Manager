//! Stages the isolated Windows account portal prototype for one verified Codex build.
//! SPDX-License-Identifier: AGPL-3.0-only

use std::{env, fs, io::Write, path::Path};

use adapter_codex::account_portal::{
    plan_account_sidebar, AccountSidebarAssets, AccountSidebarPolicy, CODEX_ACCOUNT_PORTAL_MAIN_CJS,
};
use asar_core::{
    integrity::{read_embedded_asar_hash_file, sync_embedded_asar_hash_file},
    open_header, patch_asar_to_staged_file,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let options: Vec<_> = env::args_os().skip(1).collect();
    let [stock_root, dest, fixture_port, native @ ..] = options.as_slice() else {
        return Err(
            "usage: stage_account_portal <isolated-original> <new-output-directory> <fixture-port> [--validation-only] [route-addon]"
                .into(),
        );
    };
    let (validation_only, native) = match native {
        [flag, rest @ ..] if flag == "--validation-only" => (true, rest),
        _ => (false, native),
    };
    let addon = match native {
        [] => None,
        [path] => Some(fs::read(path)?),
        _ => return Err("expected at most one route addon".into()),
    };
    let stock_root = fs::canonicalize(Path::new(stock_root))?;
    let dest = Path::new(dest);
    let port = fixture_port.to_str().ok_or("bad port")?.parse::<u16>()?;
    let source = stock_root.join("resources/app.asar");
    let exe = stock_root.join("ChatGPT.exe");
    let policy = if validation_only {
        AccountSidebarPolicy::validation_only_fixture(port)?
    } else {
        AccountSidebarPolicy::fixture(port)?
    };
    let mut policy = policy.with_windows_menu().with_web_actions([
        (
            "balance",
            "查看测试余额",
            "https://account.example.test/balance",
        ),
        ("homepage", "访问测试官网", "https://account.example.test/"),
    ])?;
    if addon.is_some() {
        policy = policy.with_route_switch(
            "isolated-route-fixture",
            false,
            ["provider.fixture.invalid".into()],
        );
    }
    let assets = AccountSidebarAssets {
        main: CODEX_ACCOUNT_PORTAL_MAIN_CJS,
        preload: include_bytes!("../src/account_portal/preload.js"),
        route_switch: addon.as_deref().map(|bytes| {
            (
                include_bytes!("../src/account_portal/route-switch.cjs").as_slice(),
                bytes,
            )
        }),
    };
    let spec = plan_account_sidebar(&source, &exe, &policy, assets)?;
    let parsed = open_header(&source)?;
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
