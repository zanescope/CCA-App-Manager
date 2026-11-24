//! Pure Codex portable source layout resolution and integrity verification.
//!
//! Performs strictly read-only inspection (`app.asar` parsing, `app.asar.unpacked` sidecar check,
//! `package.json` version presence, launchable `Codex.exe` presence, and embedded ASAR header
//! hash verification). Directory locking, staging, copying, and atomic publication live in
//! `tx-engine` and `workbench`.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::fs;
use std::path::{Path, PathBuf};

use asar_core::{
    compute_unpacked_tree_digest, file_sha256_hex, parse_asar_file, read_embedded_asar_hash_bytes,
    sha256_hex,
};
use serde::{Deserialize, Serialize};

use crate::{CodexError, Result};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CodexPortableCloneReport {
    pub source_root: String,
    pub payload_root: String,
    pub dest_root: String,
    pub asar_path: String,
    pub exe_path: Option<String>,
    pub app_version: String,
    pub copied_file_count: usize,
    pub asar_sha256: String,
    pub exe_sha256: Option<String>,
    pub unpacked_tree_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedCodexPortableDigest {
    pub asar_sha256: String,
    pub asar_header_sha256: String,
    pub exe_sha256: String,
    pub unpacked_tree_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedCodexSource {
    pub canonical_source: PathBuf,
    pub payload_root: PathBuf,
    pub app_version: String,
    pub asar_sha256: String,
    pub asar_header_sha256: String,
    pub exe_path: PathBuf,
    pub exe_sha256: String,
    pub unpacked_tree_digest: Option<String>,
    pub requires_bundled_cli: bool,
}

impl ValidatedCodexSource {
    pub fn expected_digest(&self) -> ExpectedCodexPortableDigest {
        ExpectedCodexPortableDigest {
            asar_sha256: self.asar_sha256.clone(),
            asar_header_sha256: self.asar_header_sha256.clone(),
            exe_sha256: self.exe_sha256.clone(),
            unpacked_tree_digest: self.unpacked_tree_digest.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedCodexDestination {
    pub asar_path: PathBuf,
    pub asar_sha256: String,
    pub exe_path: PathBuf,
    pub exe_sha256: String,
    pub unpacked_tree_digest: Option<String>,
}

/// Resolve the actual Electron payload directory inside a Codex source root:
/// - MSIX Store layout: `<source_root>/app/resources/app.asar` -> `<source_root>/app`
/// - Standard/portable layout: `<source_root>/resources/app.asar` -> `<source_root>`
pub fn resolve_codex_payload_root(source_root: &Path) -> Result<PathBuf> {
    let msix_app = source_root.join("app");
    if msix_app.join("resources").join("app.asar").is_file() {
        return Ok(msix_app);
    }
    if source_root.join("resources").join("app.asar").is_file() {
        return Ok(source_root.to_path_buf());
    }
    Err(CodexError::InvalidPortableSource(format!(
        "源目录中未找到有效的 Codex resources/app.asar: {}",
        source_root.display()
    )))
}

pub fn find_codex_exe(root: &Path) -> Option<PathBuf> {
    for name in ["Codex.exe", "codex.exe", "ChatGPT.exe"] {
        let candidate = root.join(name);
        if candidate.is_file() && !crate::launch::is_portable_launcher_wrapper(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// Verify a Codex source installation before creating a portable copy:
/// checks `app.asar` structure, `app.asar.unpacked` sidecar completeness, valid `package.json`
/// version, mandatory launchable `Codex.exe` presence, and `Codex.exe` embedded ASAR header hash.
pub fn validate_codex_portable_source(source_root: &Path) -> Result<ValidatedCodexSource> {
    let canonical_source = source_root.canonicalize()?;
    let payload_root = resolve_codex_payload_root(&canonical_source)?.canonicalize()?;

    let src_asar = payload_root.join("resources").join("app.asar");
    let parsed_src = parse_asar_file(&src_asar)?;
    parsed_src.verify_unpacked_sidecar(&src_asar)?;
    let asar_header_sha256 = parsed_src.header_sha256();
    let asar_sha256 = file_sha256_hex(&src_asar)?;
    let app_version = parsed_src
        .extract_package_version()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("unknown"))
        .ok_or_else(|| {
            CodexError::InvalidPortableSource(
                "源安装目录的 app.asar 缺少有效的 package.json 版本号，已拒绝复制。".into(),
            )
        })?;
    let unpacked_tree_digest = compute_unpacked_tree_digest(&src_asar)?;
    let requires_bundled_cli = crate::launch::detect_app_contained_core_in_parsed(&parsed_src);

    let exe_path = find_codex_exe(&payload_root).ok_or_else(|| {
        CodexError::InvalidPortableSource(
            "源安装目录缺少可启动的 Codex.exe，复制后的便携副本无法启动，已拒绝复制。".into(),
        )
    })?;
    let exe_bytes = fs::read(&exe_path)?;
    let exe_sha256 = sha256_hex(&exe_bytes);
    let embedded = read_embedded_asar_hash_bytes(&exe_bytes, "app.asar").map_err(|e| {
        CodexError::InvalidPortableSource(format!(
            "源安装目录 Codex.exe 内嵌 ASAR 哈希槽位校验失败: {e}"
        ))
    })?;
    if !embedded.eq_ignore_ascii_case(&asar_header_sha256) {
        return Err(CodexError::InvalidPortableSource(
            "源安装目录中 Codex.exe 内嵌哈希与 app.asar 不一致，安装不完整。".into(),
        ));
    }

    Ok(ValidatedCodexSource {
        canonical_source,
        payload_root,
        app_version,
        asar_sha256,
        asar_header_sha256,
        exe_path,
        exe_sha256,
        unpacked_tree_digest,
        requires_bundled_cli,
    })
}

/// Verify a staged or published portable Codex directory is complete, matches the validated
/// source hashes, includes a launchable `Codex.exe`, and has consistent embedded ASAR integrity.
pub fn verify_codex_portable_destination(
    dest_root: &Path,
    expected: &ExpectedCodexPortableDigest,
) -> Result<VerifiedCodexDestination> {
    let dst_asar = dest_root.join("resources").join("app.asar");
    let parsed_dst = parse_asar_file(&dst_asar)?;
    parsed_dst.verify_unpacked_sidecar(&dst_asar)?;
    let dst_header = parsed_dst.header_sha256();
    if !dst_header.eq_ignore_ascii_case(&expected.asar_header_sha256) {
        return Err(CodexError::InvalidPortableDestination(
            "便携副本 app.asar 文件头哈希与源目录不一致。".into(),
        ));
    }
    let dst_unpacked = compute_unpacked_tree_digest(&dst_asar)?;
    if dst_unpacked != expected.unpacked_tree_digest {
        return Err(CodexError::InvalidPortableDestination(
            "便携副本 unpacked 目录摘要与源目录不一致。".into(),
        ));
    }
    let asar_sha256 = file_sha256_hex(&dst_asar)?;
    if !asar_sha256.eq_ignore_ascii_case(&expected.asar_sha256) {
        return Err(CodexError::InvalidPortableDestination(
            "便携副本 app.asar 文件 SHA-256 与源目录不一致。".into(),
        ));
    }

    let exe_path = find_codex_exe(dest_root).ok_or_else(|| {
        CodexError::InvalidPortableDestination(
            "便携副本缺少可启动的 Codex.exe，已判定校验失败。".into(),
        )
    })?;
    let exe_bytes = fs::read(&exe_path)?;
    let exe_sha256 = sha256_hex(&exe_bytes);
    if !exe_sha256.eq_ignore_ascii_case(&expected.exe_sha256) {
        return Err(CodexError::InvalidPortableDestination(
            "便携副本 Codex.exe 文件 SHA-256 与源目录不一致。".into(),
        ));
    }
    let embedded = read_embedded_asar_hash_bytes(&exe_bytes, "app.asar").map_err(|e| {
        CodexError::InvalidPortableDestination(format!(
            "便携副本 Codex.exe 内嵌 ASAR 哈希槽位校验失败: {e}"
        ))
    })?;
    if !embedded.eq_ignore_ascii_case(&dst_header) {
        return Err(CodexError::InvalidPortableDestination(
            "便携副本中 Codex.exe 内嵌哈希与 app.asar 不一致，无法正常启动。".into(),
        ));
    }

    Ok(VerifiedCodexDestination {
        asar_path: dst_asar,
        asar_sha256,
        exe_path,
        exe_sha256,
        unpacked_tree_digest: dst_unpacked,
    })
}
