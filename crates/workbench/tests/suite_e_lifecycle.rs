//! Suite E-#2 full Codex portable lifecycle & Update -> Localize handoff tests in `workbench`:
//! - Fresh offline `.zip` install -> automatic registration -> localization (ASAR + EXE + `config.toml`)
//! - Upgrade to v2.0.0 with unverified signature -> pauses at `AwaitingBaselineConfirmation`,
//!   preserving old v1.0.0 `BackupSet`, then proceeds cleanly once user confirms
//! - Upgrade with verified official signature -> `VerifiedUpstreamUpgrade` auto-archives old
//!   `BackupSet` and auto-relocalizes smoothly
//! - Upgrade to incompatible v3.0.0 (ambiguous `enable_i18n`) -> preserves launchable upgraded client
//!   and reports `SkippedIncompatibleClient` cleanly with audit record
//! - Tiered L1+L2 uninstall -> removes managed app dir & backups while 100% preserving L4 user
//!   chats and custom `config.toml` settings, cleanly undoing `desktop.localeOverride`
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use adapter_codex::read_current_locale_override;
use asar_core::fixture::{
    build_synthetic_host_pe as build_synthetic_electron_exe, AsarFixtureBuilder,
};
use electron_state::{
    load_active_backup, CodeSignatureStatus, ConservativeDefaultSignatureVerifier,
    InstallBaselineState, SharedStateRoot, SignatureVerifier,
};
use installer::build_zip_from_files;
use workbench::audit_store::AuditStore;
use workbench::coordinator::{
    CodexArchiveInstallOptions, OperationCoordinator, RelocalizeHandoffStatus,
};
use workbench::path_guard::PathGuard;
use workbench::process_guard::ProcessProbe;
use workbench::UninstallSelection;

struct StaticProbe(Vec<String>);
impl ProcessProbe for StaticProbe {
    fn list_active_process_names(&self) -> Result<Vec<String>, String> {
        Ok(self.0.clone())
    }
}

struct VerifiedOfficialSig;
impl SignatureVerifier for VerifiedOfficialSig {
    fn verify_installation(&self, _: &Path, _: Option<&Path>) -> CodeSignatureStatus {
        CodeSignatureStatus::VerifiedOfficial {
            publisher: "OpenAI Test Official".into(),
        }
    }
}

const VALID_CODEX_MAIN_JS: &str = r#"
const statsig = { get: (key, fallback) => fallback };
const i18nEnabled = statsig.get("enable_i18n", false);
const menuTemplate = [
  { label: "New Thread" },
  { label: "Open Folder..." },
  { label: "Quit Codex" },
];
"#;

const INCOMPATIBLE_CODEX_MAIN_JS: &str = r#"
const ambiguous = gate.check("enable_i18n", dynamicFlag());
const menuTemplate = [{ label: "New Thread" }];
"#;

fn build_codex_portable_zip(out_zip: &Path, version: &str, main_js: &str) {
    let tmp_stage = out_zip.with_extension("stage_tmp");
    let _ = fs::remove_dir_all(&tmp_stage);
    let asar_path = tmp_stage.join("resources").join("app.asar");
    let mut builder = AsarFixtureBuilder::new();
    builder
        .with_package_version("codex-desktop", version)
        .add_text("dist/main.js", main_js)
        .add_text("dist/renderer.js", r#"export const title = "Settings";"#);
    let header_sha = builder.write_to_disk(&asar_path).unwrap();
    let asar_bytes = fs::read(&asar_path).unwrap();
    let exe_bytes = build_synthetic_electron_exe(&[("app.asar", &header_sha)]);
    let _ = fs::remove_dir_all(&tmp_stage);

    let mut files = BTreeMap::new();
    files.insert("Codex.exe".to_string(), exe_bytes);
    files.insert("resources/app.asar".to_string(), asar_bytes);
    let zip_bytes = build_zip_from_files(&files).unwrap();
    fs::write(out_zip, zip_bytes).unwrap();
}

fn fresh_base(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cca-suite-e2-{name}-{}-{}",
        std::process::id(),
        chrono::Utc::now()
            .timestamp_nanos_opt()
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis() * 1_000_000)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    #[cfg(target_os = "macos")]
    {
        dir.canonicalize().unwrap()
    }
    #[cfg(not(target_os = "macos"))]
    {
        dir
    }
}

fn encode_base64_for_blockmap(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn build_appx_blockmap_xml(rel_name: &str, bytes: &[u8]) -> String {
    let mut blocks = String::new();
    for chunk in bytes.chunks(65_536) {
        let hex = asar_core::sha256_hex(chunk);
        let raw: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let b64 = encode_base64_for_blockmap(&raw);
        blocks.push_str(&format!(
            "    <Block Hash=\"{b64}\" Size=\"{}\"/>\n",
            chunk.len()
        ));
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="no"?>
<BlockMap xmlns="http://schemas.microsoft.com/appx/2010/blockmap" HashMethod="http://www.w3.org/2001/04/xmlenc#sha256">
  <File Name="{rel_name}" Size="{}" LfhSize="171">
{blocks}  </File>
</BlockMap>
"#,
        bytes.len()
    )
}

#[path = "suite_e_lifecycle/installation.rs"]
mod installation;
#[path = "suite_e_lifecycle/recovery.rs"]
mod recovery;
#[path = "suite_e_lifecycle/store.rs"]
mod store;
#[path = "suite_e_lifecycle/uninstall.rs"]
mod uninstall;
