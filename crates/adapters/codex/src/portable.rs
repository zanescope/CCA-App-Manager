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

fn is_symlink_or_reparse(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                meta.file_attributes() & 0x400 != 0
            }
            #[cfg(not(windows))]
            {
                meta.file_type().is_symlink()
            }
        }
        Err(_) => false,
    }
}

fn xml_attr_value<'a>(tag: &'a str, attr: &str) -> Option<&'a str> {
    let needle = format!("{attr}=\"");
    let mut from = 0usize;
    while let Some(rel) = tag[from..].find(&needle) {
        let pos = from + rel;
        let ok = pos == 0
            || tag.as_bytes()[pos - 1].is_ascii_whitespace()
            || tag.as_bytes()[pos - 1] == b'<';
        if ok {
            let start = pos + needle.len();
            let end = tag[start..].find('"')? + start;
            return Some(&tag[start..end]);
        }
        from = pos + 1;
    }
    None
}

/// Extract the primary `<Application Executable="..."/>` path from an MSIX `AppxManifest.xml`,
/// preferring `Id="App"` over auxiliary helper executables (`CodexChromeNativeHost`,
/// `CodexCoreCommandRunner`, etc.). Rejects path traversal and absolute paths.
pub fn parse_appx_manifest_main_executable(manifest_xml: &str) -> Option<PathBuf> {
    let mut app_id_exec: Option<PathBuf> = None;
    let mut fallback_exec: Option<PathBuf> = None;
    let mut cursor = 0usize;

    while let Some(rel) = manifest_xml[cursor..].find("<Application") {
        let start = cursor + rel;
        let after = start + "<Application".len();
        if manifest_xml
            .as_bytes()
            .get(after)
            .is_none_or(|b| !b.is_ascii_whitespace())
        {
            cursor = after;
            continue;
        }
        let end = manifest_xml[start..].find('>')? + start;
        let tag = &manifest_xml[start..=end];
        cursor = end + 1;

        let Some(raw_exec) = xml_attr_value(tag, "Executable") else {
            continue;
        };
        let normalized = raw_exec.trim().replace('\\', "/");
        if normalized.is_empty() || normalized.starts_with('/') || normalized.contains(':') {
            continue;
        }
        let mut safe = PathBuf::new();
        let mut valid = true;
        for seg in normalized.split('/') {
            if seg.is_empty() || seg == "." || seg == ".." {
                valid = false;
                break;
            }
            safe.push(seg);
        }
        if !valid {
            continue;
        }
        let is_main_id = xml_attr_value(tag, "Id").is_some_and(|id| id.eq_ignore_ascii_case("App"));
        if is_main_id {
            app_id_exec = Some(safe);
            break;
        }
        let lower = normalized.to_ascii_lowercase();
        if fallback_exec.is_none()
            && !lower.contains("/resources/")
            && (lower.ends_with("chatgpt.exe") || lower.ends_with("codex.exe"))
        {
            fallback_exec = Some(safe);
        }
    }

    app_id_exec.or(fallback_exec)
}

fn validate_candidate_exe_within(base: &Path, candidate: &Path) -> Option<PathBuf> {
    if !candidate.is_file() || is_symlink_or_reparse(candidate) {
        return None;
    }
    let canon_base = base.canonicalize().ok()?;
    let canon_exe = candidate.canonicalize().ok()?;
    if !canon_exe.starts_with(&canon_base) {
        return None;
    }
    if crate::launch::is_portable_launcher_wrapper(&canon_exe) {
        return None;
    }
    Some(candidate.to_path_buf())
}

/// Authoritative Codex main GUI executable resolver shared across scanning, cloning, signature
/// verification, and safe portable launch:
/// 1. Honors MSIX `AppxManifest.xml` `<Application Id="App" Executable="..."/>` when present.
/// 2. Otherwise searches `["ChatGPT.exe", "Codex.exe", "codex.exe"]` (skipping `.ccalnch`/`.camlnch`
///    wrapper launchers and symlinks). When multiple candidates exist (e.g. dual-EXE layout with
///    both `ChatGPT.exe` GUI and ~20 KB `Codex.exe` shim), prefers the binary whose embedded ASAR
///    integrity slot matches `resources/app.asar`, then prefers `ChatGPT.exe` over `Codex.exe`.
pub fn resolve_codex_main_exe(install_root: &Path, payload_root: &Path) -> Option<PathBuf> {
    // 1. Check AppxManifest.xml at install_root (or payload_root).
    for manifest_base in [install_root, payload_root] {
        let manifest_path = manifest_base.join("AppxManifest.xml");
        if manifest_path.is_file() && !is_symlink_or_reparse(&manifest_path) {
            if let Ok(xml) = fs::read_to_string(&manifest_path) {
                if let Some(rel_exec) = parse_appx_manifest_main_executable(&xml) {
                    let candidate = manifest_base.join(&rel_exec);
                    if let Some(valid) = validate_candidate_exe_within(manifest_base, &candidate) {
                        return Some(valid);
                    }
                }
            }
        }
    }

    // 2. Fallback candidate list: prefer ChatGPT.exe before Codex.exe (matching 26.915+ layout).
    let mut candidates = Vec::new();
    for name in ["ChatGPT.exe", "Codex.exe", "codex.exe"] {
        let candidate = payload_root.join(name);
        if let Some(valid) = validate_candidate_exe_within(payload_root, &candidate) {
            if !candidates
                .iter()
                .any(|c: &PathBuf| c.canonicalize().ok() == valid.canonicalize().ok())
            {
                candidates.push(valid);
            }
        }
    }
    if candidates.len() <= 1 {
        return candidates.into_iter().next();
    }

    // 3. When multiple candidates coexist (dual-EXE), prefer the binary carrying a valid embedded
    //    `app.asar` header hash matching `payload_root/resources/app.asar`!
    let asar_path = payload_root.join("resources").join("app.asar");
    if let Ok(parsed) = parse_asar_file(&asar_path) {
        let expected_hdr = parsed.header_sha256();
        for cand in &candidates {
            if let Ok(bytes) = fs::read(cand) {
                if let Ok(embedded) = read_embedded_asar_hash_bytes(&bytes, "app.asar") {
                    if embedded.eq_ignore_ascii_case(&expected_hdr) {
                        return Some(cand.clone());
                    }
                }
            }
        }
    }

    candidates.into_iter().next()
}

pub fn find_codex_exe(root: &Path) -> Option<PathBuf> {
    let payload = resolve_codex_payload_root(root).unwrap_or_else(|_| root.to_path_buf());
    resolve_codex_main_exe(root, &payload)
}

/// Verify a Codex source installation before creating a portable copy:
/// checks `app.asar` structure, strict `app.asar.unpacked` sidecar completeness, valid
/// `package.json` version, mandatory launchable `Codex.exe`/`ChatGPT.exe` presence, and embedded
/// ASAR header hash. Does NOT trust unverified `AppxBlockMap.xml` files.
pub fn validate_codex_portable_source(source_root: &Path) -> Result<ValidatedCodexSource> {
    validate_codex_portable_source_with_trusted_blockmap(source_root, None)
}

/// Same as `validate_codex_portable_source`, optionally accepting a caller-authenticated Store
/// `AppxBlockMap.xml` `(canonical_root, xml)` ONLY after official Store provenance has been verified.
pub fn validate_codex_portable_source_with_trusted_blockmap(
    source_root: &Path,
    trusted_blockmap: Option<(&Path, &str)>,
) -> Result<ValidatedCodexSource> {
    let canonical_source = source_root.canonicalize()?;
    let payload_root = resolve_codex_payload_root(&canonical_source)?.canonicalize()?;

    let src_asar = payload_root.join("resources").join("app.asar");
    let parsed_src = parse_asar_file(&src_asar)?;
    parsed_src.verify_unpacked_sidecar_with_trusted_blockmap(&src_asar, trusted_blockmap)?;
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

    let exe_path = resolve_codex_main_exe(&canonical_source, &payload_root).ok_or_else(|| {
        CodexError::InvalidPortableSource(
            "源安装目录缺少可启动的 Codex.exe / ChatGPT.exe 主程序，复制后的便携副本无法启动，已拒绝复制。"
                .into(),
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
/// source hashes, includes a launchable main executable, and has consistent embedded ASAR integrity.
pub fn verify_codex_portable_destination(
    dest_root: &Path,
    expected: &ExpectedCodexPortableDigest,
) -> Result<VerifiedCodexDestination> {
    verify_codex_portable_destination_with_trusted_blockmap(dest_root, expected, None)
}

/// Same as `verify_codex_portable_destination`, optionally accepting a caller-authenticated
/// Store `AppxBlockMap.xml` whose SHA-256 was verified against the clone's provenance record.
pub fn verify_codex_portable_destination_with_trusted_blockmap(
    dest_root: &Path,
    expected: &ExpectedCodexPortableDigest,
    trusted_blockmap: Option<(&Path, &str)>,
) -> Result<VerifiedCodexDestination> {
    let dst_asar = dest_root.join("resources").join("app.asar");
    let parsed_dst = parse_asar_file(&dst_asar)?;
    parsed_dst.verify_unpacked_sidecar_with_trusted_blockmap(&dst_asar, trusted_blockmap)?;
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

    let exe_path = resolve_codex_main_exe(dest_root, dest_root).ok_or_else(|| {
        CodexError::InvalidPortableDestination(
            "便携副本缺少可启动的 Codex.exe / ChatGPT.exe 主程序，已判定校验失败。".into(),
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
