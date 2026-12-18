//! Read-only plugin preflight. Optional local ASARs are data, never executed or patched.
// SPDX-License-Identifier: AGPL-3.0-only

use adapter_antigravity::portal_patch as antigravity;
use adapter_claude::portal_patch as claude;
use adapter_codex::account_portal as codex;
use asar_core::fixture::AsarFixtureBuilder;
use std::{fmt::Debug, path::Path};

fn check_archive<T, E>(
    variable: &str,
    entries: &[(&str, &str)],
    probe: impl Fn(&Path) -> Result<T, E>,
) where
    T: Debug + Default + PartialEq,
    E: Debug,
{
    let dir = tempfile::tempdir().unwrap();
    let mut fixture = AsarFixtureBuilder::new();
    fixture.with_package_version("future-client", "999.999.999");
    for &(name, source) in entries {
        fixture.add_text(name, source);
    }
    let path = dir.path().join("app.asar");
    let (bytes, _) = fixture.build_bytes().unwrap();
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(probe(&path).unwrap(), T::default());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);

    if let Some(path) = std::env::var_os(variable) {
        let path = Path::new(&path);
        let before = asar_core::file_sha256_hex(path).unwrap();
        let result = probe(path).unwrap();
        assert_eq!(asar_core::file_sha256_hex(path).unwrap(), before);
        eprintln!("{variable} {result:?}");
    }
}

#[test]
fn codex_unknown_version_and_optional_local_archive() {
    check_archive(
        "CCA_TEST_CODEX_ASAR",
        &[
            (codex::CODEX_SIDEBAR_PRELOAD_ENTRY, "module.exports = {};"),
            (
                ".vite/build/next-startup-fresh.cjs",
                "this.appServerConnectionRegistry.addConnection( 'local', client );",
            ),
        ],
        codex::probe_plugin,
    );
}

#[test]
fn claude_unknown_version_and_optional_local_archive() {
    check_archive(
        "CCA_TEST_CLAUDE_ASAR",
        &[
            (
                claude::CLAUDE_LAUNCHER_ENTRY,
                "require ( './index.pre.cjs' );",
            ),
            (
                claude::CLAUDE_MAIN_VIEW_PRELOAD,
                "require('electron').contextBridge.exposeInMainWorld('electronIntl', {});",
            ),
        ],
        claude::probe_plugin,
    );
}

#[test]
fn antigravity_unknown_version_and_optional_local_archive() {
    check_archive(
        "CCA_TEST_ANTIGRAVITY_ASAR",
        &[
            (
                "dist/preload.js",
                "require('electron').contextBridge.exposeInMainWorld('electronNative', {});",
            ),
            (
                "dist/main.js",
                "const server = require('./languageServer.js');
                 const updater = require('./updater');
                 updater.initAutoUpdater(HEADLESS,settingsService);
                 hasStartedMainApplication=true;",
            ),
            (
                "dist/languageServer.js",
                "async function startLanguageServer(){const env={...process.env,...loginShellEnv};}
                 async function startAndMonitorLanguageServer(port,csrf,options={}){}
                 async function killLanguageServer(){}",
            ),
        ],
        antigravity::probe_plugin,
    );
}
