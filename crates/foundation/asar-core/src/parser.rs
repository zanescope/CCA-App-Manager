//! Pure-Rust Electron ASAR binary parser, 4 MiB block integrity calculator,
//! and unpacked sidecar tree digester.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Electron ASAR integrity block size (4 MiB).
pub const ASAR_BLOCK_SIZE: usize = 4 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum AsarError {
    #[error("invalid ASAR archive: {0}")]
    InvalidArchive(String),
    #[error("unsafe ASAR entry path: {0}")]
    UnsafePath(String),
    #[error("missing file in ASAR: {0}")]
    EntryNotFound(String),
    #[error("missing unpacked sidecar file or directory: {0}")]
    UnpackedSidecarMissing(String),
    #[error("integrity marker not found in executable: {0}")]
    IntegrityMarkerNotFound(String),
    #[error("post-patch verification failed: {0}")]
    ValidationFailed(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, AsarError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsarSummary {
    pub path: String,
    pub file_count: usize,
    pub unpacked_count: usize,
    pub symlink_count: usize,
    pub header_sha256: String,
    pub archive_sha256: String,
    pub sample_entries: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ParsedAsar {
    pub data: Vec<u8>,
    pub header_size: usize,
    pub payload_start: usize,
    pub header_json_raw: String,
    pub header: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AsarFileIntegrity {
    pub algorithm: String,
    pub hash: String,
    pub block_size: usize,
    pub blocks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsarEntryMeta {
    pub relative_path: String,
    pub unpacked: bool,
    pub is_symlink: bool,
    pub link_target: Option<String>,
    pub size: usize,
    pub offset: Option<usize>,
    pub integrity: Option<AsarFileIntegrity>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn file_sha256_hex(path: &Path) -> Result<String> {
    let bytes = fs::read(path)?;
    Ok(sha256_hex(&bytes))
}

pub fn compute_file_integrity(bytes: &[u8]) -> AsarFileIntegrity {
    let mut blocks = Vec::new();
    if bytes.is_empty() {
        blocks.push(sha256_hex(&[]));
    } else {
        for chunk in bytes.chunks(ASAR_BLOCK_SIZE) {
            blocks.push(sha256_hex(chunk));
        }
    }
    AsarFileIntegrity {
        algorithm: "SHA256".to_string(),
        hash: sha256_hex(bytes),
        block_size: ASAR_BLOCK_SIZE,
        blocks,
    }
}

pub(crate) fn align4(value: usize) -> usize {
    (value + 3) & !3
}

fn read_u32_le(data: &[u8], offset: usize) -> Result<usize> {
    if offset + 4 > data.len() {
        return Err(AsarError::InvalidArchive("truncated header".into()));
    }
    let arr: [u8; 4] = data[offset..offset + 4]
        .try_into()
        .map_err(|_| AsarError::InvalidArchive("invalid u32 slice".into()))?;
    Ok(u32::from_le_bytes(arr) as usize)
}

pub fn parse_asar_bytes(data: Vec<u8>) -> Result<ParsedAsar> {
    if data.len() < 16 {
        return Err(AsarError::InvalidArchive(
            "archive smaller than 16 bytes".into(),
        ));
    }
    let magic = read_u32_le(&data, 0)?;
    if magic != 4 {
        return Err(AsarError::InvalidArchive(format!(
            "unexpected pickle header prefix {magic}, expected 4"
        )));
    }
    let header_size = read_u32_le(&data, 4)?;
    let header_size2 = read_u32_le(&data, 8)?;
    let json_size = read_u32_le(&data, 12)?;

    if header_size < 8
        || header_size.checked_sub(4) != Some(header_size2)
        || header_size2
            .checked_sub(4)
            .is_none_or(|maximum| json_size > maximum)
        || header_size > data.len() - 8
    {
        return Err(AsarError::InvalidArchive(
            "invalid or truncated ASAR pickle header bounds".into(),
        ));
    }

    let payload_start = 8 + header_size;
    let json_bytes = &data[16..16 + json_size];
    let header_json_raw = String::from_utf8(json_bytes.to_vec())
        .map_err(|e| AsarError::InvalidArchive(format!("header is not valid UTF-8: {e}")))?;
    let header: Value = serde_json::from_str(&header_json_raw)?;

    let archive = ParsedAsar {
        data,
        header_size,
        payload_start,
        header_json_raw,
        header,
    };
    for entry in archive.list_entries()? {
        if !entry.unpacked && !entry.is_symlink {
            verify_entry_integrity(&entry, archive.entry_slice(&entry)?)?;
        }
    }
    Ok(archive)
}

pub fn parse_asar_file(path: &Path) -> Result<ParsedAsar> {
    let data = fs::read(path)?;
    parse_asar_bytes(data)
}

pub fn encode_asar_header(header_json: &str) -> Vec<u8> {
    let json_bytes = header_json.as_bytes();
    let aligned_json_size = align4(json_bytes.len());
    let header_size2 = 4 + aligned_json_size;
    let header_size = 4 + header_size2;

    let mut out = vec![0u8; 16 + aligned_json_size];
    out[0..4].copy_from_slice(&4u32.to_le_bytes());
    out[4..8].copy_from_slice(&(header_size as u32).to_le_bytes());
    out[8..12].copy_from_slice(&(header_size2 as u32).to_le_bytes());
    out[12..16].copy_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out[16..16 + json_bytes.len()].copy_from_slice(json_bytes);
    out
}

pub fn validate_entry_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(':')
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
    {
        return Err(AsarError::UnsafePath(name.to_string()));
    }
    Ok(())
}

/// Split and validate a normalized POSIX relative path inside an ASAR archive (e.g. `dist/preload.js`).
pub fn split_relative_path(path: &str) -> Result<Vec<String>> {
    if path.is_empty() || path.starts_with('/') || path.ends_with('/') || path.contains('\\') {
        return Err(AsarError::UnsafePath(path.to_string()));
    }
    let mut segments = Vec::new();
    for seg in path.split('/') {
        validate_entry_name(seg)?;
        segments.push(seg.to_string());
    }
    if segments.is_empty() {
        return Err(AsarError::UnsafePath(path.to_string()));
    }
    Ok(segments)
}

fn collect_entries(
    node: &Value,
    prefix: &str,
    inherited_unpacked: bool,
    out: &mut Vec<AsarEntryMeta>,
) -> Result<()> {
    let files = node
        .get("files")
        .and_then(Value::as_object)
        .ok_or_else(|| AsarError::InvalidArchive("ASAR directory node missing 'files'".into()))?;

    for (name, entry) in files {
        validate_entry_name(name)?;
        let relative = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let unpacked = inherited_unpacked
            || entry
                .get("unpacked")
                .and_then(Value::as_bool)
                .unwrap_or(false);

        if entry.get("files").is_some() {
            collect_entries(entry, &relative, unpacked, out)?;
            continue;
        }
        if let Some(link) = entry.get("link").and_then(Value::as_str) {
            out.push(AsarEntryMeta {
                relative_path: relative,
                unpacked,
                is_symlink: true,
                link_target: Some(link.to_string()),
                size: 0,
                offset: None,
                integrity: None,
            });
            continue;
        }

        let size = entry
            .get("size")
            .and_then(Value::as_u64)
            .ok_or_else(|| AsarError::InvalidArchive(format!("missing size for {relative}")))?
            .try_into()
            .map_err(|_| AsarError::InvalidArchive(format!("oversized file: {relative}")))?;
        let offset = if unpacked {
            None
        } else {
            let raw = entry.get("offset").ok_or_else(|| {
                AsarError::InvalidArchive(format!("missing offset for {relative}"))
            })?;
            let parsed = match raw {
                Value::String(s) => s.parse::<usize>().map_err(|_| {
                    AsarError::InvalidArchive(format!("invalid string offset for {relative}"))
                })?,
                Value::Number(n) => n
                    .as_u64()
                    .ok_or_else(|| {
                        AsarError::InvalidArchive(format!("invalid numeric offset for {relative}"))
                    })?
                    .try_into()
                    .map_err(|_| {
                        AsarError::InvalidArchive(format!("oversized offset: {relative}"))
                    })?,
                _ => {
                    return Err(AsarError::InvalidArchive(format!(
                        "unsupported offset type for {relative}"
                    )))
                }
            };
            Some(parsed)
        };

        out.push(AsarEntryMeta {
            relative_path: relative,
            unpacked,
            is_symlink: false,
            link_target: None,
            size,
            offset,
            integrity: entry
                .get("integrity")
                .map(|v| serde_json::from_value(v.clone()))
                .transpose()?,
        });
    }
    Ok(())
}

pub(crate) fn archive_slice(
    data: &[u8],
    payload_start: usize,
    offset: usize,
    size: usize,
) -> Result<&[u8]> {
    data.get(payload_start..)
        .and_then(|body| body.get(offset..))
        .and_then(|tail| tail.get(..size))
        .ok_or_else(|| AsarError::InvalidArchive("file range exceeds archive body".into()))
}

fn verify_entry_integrity(entry: &AsarEntryMeta, bytes: &[u8]) -> Result<()> {
    let Some(expected) = &entry.integrity else {
        return Ok(());
    };
    if expected.algorithm != "SHA256"
        || expected.block_size == 0
        || !expected.hash.eq_ignore_ascii_case(&sha256_hex(bytes))
    {
        return Err(AsarError::InvalidArchive(format!(
            "invalid integrity for {}",
            entry.relative_path
        )));
    }
    let mut blocks = expected.blocks.iter();
    let valid = if bytes.is_empty() {
        blocks
            .next()
            .is_some_and(|hash| hash.eq_ignore_ascii_case(&expected.hash))
    } else {
        bytes.chunks(expected.block_size).all(|chunk| {
            blocks
                .next()
                .is_some_and(|hash| hash.eq_ignore_ascii_case(&sha256_hex(chunk)))
        })
    };
    // @electron/asar 3.x flushed one final empty block after an exact block boundary.
    let trailing_valid = match blocks.next() {
        None => true,
        Some(hash) => {
            !bytes.is_empty()
                && bytes.len() % expected.block_size == 0
                && hash.eq_ignore_ascii_case(&sha256_hex(&[]))
                && blocks.next().is_none()
        }
    };
    if !valid || !trailing_valid {
        return Err(AsarError::InvalidArchive(format!(
            "invalid integrity blocks for {}",
            entry.relative_path
        )));
    }
    Ok(())
}

pub fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

/// Derive Electron's external unpacked sidecar directory (`<asar>.unpacked`).
pub fn unpacked_sidecar_dir(asar_path: &Path) -> PathBuf {
    let mut os = asar_path.as_os_str().to_os_string();
    os.push(".unpacked");
    PathBuf::from(os)
}

/// Compute a deterministic SHA-256 tree digest of `<asar>.unpacked` (sorted relative paths,
/// byte lengths, and file SHA-256s). Returns `Ok(None)` when no `.unpacked` directory exists.
pub fn compute_unpacked_tree_digest(asar_path: &Path) -> Result<Option<String>> {
    let sidecar = unpacked_sidecar_dir(asar_path);
    match fs::symlink_metadata(&sidecar) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(meta) if !meta.is_dir() || is_link(&meta) => {
            return Err(AsarError::UnsafePath(sidecar.display().to_string()))
        }
        _ => {}
    }

    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, (u64, String)>) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            if is_link(&meta) {
                let resolved = fs::canonicalize(&path)?;
                let target = resolved
                    .strip_prefix(base)
                    .map_err(|_| AsarError::UnsafePath(path.display().to_string()))?;
                let rel = path
                    .strip_prefix(base)
                    .expect("walked entry under base")
                    .to_string_lossy()
                    .replace('\\', "/");
                let target = target.to_string_lossy().replace('\\', "/");
                // Its contents are visited through the physical path. Record the link itself,
                // including directory links, without recursing into cycles.
                out.insert(rel, (0, format!("link:{target}")));
            } else if meta.is_dir() {
                walk(base, &path, out)?;
            } else if meta.is_file() {
                let rel = path
                    .strip_prefix(base)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let bytes = fs::read(&path)?;
                out.insert(rel, (bytes.len() as u64, sha256_hex(&bytes)));
            }
        }
        Ok(())
    }

    let mut files = BTreeMap::new();
    let physical = fs::canonicalize(&sidecar)?;
    walk(&physical, &physical, &mut files)?;
    let mut hasher = Sha256::new();
    for (rel, (len, hash)) in files {
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update(len.to_le_bytes());
        hasher.update(b"\0");
        hasher.update(hash.as_bytes());
        hasher.update(b"\n");
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(Some(out))
}

const APPX_BLOCKMAP_CHUNK_SIZE: usize = 64 * 1024;

fn base64_encode_standard(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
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

fn xml_attr_value<'a>(tag: &'a str, attr: &str) -> Option<&'a str> {
    let needle = format!("{attr}=\"");
    let mut search_from = 0usize;
    while let Some(rel) = tag[search_from..].find(&needle) {
        let pos = search_from + rel;
        let boundary_ok = pos == 0
            || tag.as_bytes()[pos - 1].is_ascii_whitespace()
            || tag.as_bytes()[pos - 1] == b'<';
        if boundary_ok {
            let val_start = pos + needle.len();
            let val_end = tag[val_start..].find('"')? + val_start;
            return Some(&tag[val_start..val_end]);
        }
        search_from = pos + 1;
    }
    None
}

/// Verify an on-disk MSIX Store file against `AppxBlockMap.xml` 64 KiB SHA-256 block hashes.
///
/// Returns `Some(true)` ONLY when an entry matching one of `candidate_rel_paths` exists, its
/// declared `Size` equals `file_bytes.len()`, AND 100% of its 64 KiB block SHA-256 digests match.
/// Returns `Some(false)` when the entry exists but size or any block hash disagrees, and `None`
/// when no matching `<File>` entry exists in `blockmap_xml`.
pub fn verify_file_against_appx_blockmap(
    blockmap_xml: &str,
    candidate_rel_paths: &[&str],
    file_bytes: &[u8],
) -> Option<bool> {
    let targets: Vec<String> = candidate_rel_paths
        .iter()
        .map(|p| {
            p.replace('\\', "/")
                .trim_start_matches('/')
                .to_ascii_lowercase()
        })
        .collect();
    if targets.is_empty() {
        return None;
    }

    let mut cursor = 0usize;
    while let Some(rel_start) = blockmap_xml[cursor..].find("<File") {
        let start = cursor + rel_start;
        let after_tag_name = start + 5;
        if blockmap_xml
            .as_bytes()
            .get(after_tag_name)
            .is_none_or(|b| !b.is_ascii_whitespace())
        {
            cursor = after_tag_name;
            continue;
        }
        let open_end = blockmap_xml[start..].find('>')? + start;
        let open_tag = &blockmap_xml[start..=open_end];
        let close_rel = blockmap_xml[open_end + 1..].find("</File>")?;
        let body = &blockmap_xml[open_end + 1..open_end + 1 + close_rel];
        cursor = open_end + 1 + close_rel + "</File>".len();

        let Some(name_attr) = xml_attr_value(open_tag, "Name") else {
            continue;
        };
        let norm_name = name_attr
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_ascii_lowercase();
        if !targets.iter().any(|t| t == &norm_name) {
            continue;
        }

        let Some(declared_size) =
            xml_attr_value(open_tag, "Size").and_then(|s| s.parse::<usize>().ok())
        else {
            return Some(false);
        };
        if declared_size != file_bytes.len() {
            return Some(false);
        }

        let mut expected_hashes = Vec::new();
        let mut bcur = 0usize;
        while let Some(b_rel) = body[bcur..].find("<Block") {
            let b_start = bcur + b_rel;
            let b_end = body[b_start..].find('>')? + b_start;
            let b_tag = &body[b_start..=b_end];
            bcur = b_end + 1;
            if let Some(hash) = xml_attr_value(b_tag, "Hash") {
                expected_hashes.push(hash.trim().to_string());
            } else {
                return Some(false);
            }
        }

        let chunks: Vec<&[u8]> = if file_bytes.is_empty() {
            Vec::new()
        } else {
            file_bytes.chunks(APPX_BLOCKMAP_CHUNK_SIZE).collect()
        };
        if chunks.len() != expected_hashes.len() {
            return Some(false);
        }
        for (chunk, expected_b64) in chunks.iter().zip(expected_hashes.iter()) {
            let digest = Sha256::digest(chunk);
            if base64_encode_standard(&digest) != *expected_b64 {
                return Some(false);
            }
        }
        return Some(true);
    }

    None
}

impl ParsedAsar {
    pub fn header_sha256(&self) -> String {
        sha256_hex(self.header_json_raw.as_bytes())
    }

    pub fn archive_sha256(&self) -> String {
        sha256_hex(&self.data)
    }

    pub fn list_entries(&self) -> Result<Vec<AsarEntryMeta>> {
        let mut entries = Vec::new();
        collect_entries(&self.header, "", false, &mut entries)?;
        Ok(entries)
    }

    pub fn read_entry_bytes(&self, relative_path: &str) -> Result<Vec<u8>> {
        let normalized = relative_path.replace('\\', "/");
        let entries = self.list_entries()?;
        let meta = entries
            .into_iter()
            .find(|e| e.relative_path == normalized)
            .ok_or_else(|| AsarError::EntryNotFound(normalized.clone()))?;
        if meta.unpacked || meta.is_symlink {
            return Err(AsarError::InvalidArchive(format!(
                "entry {normalized} is unpacked or symlink and not embedded in ASAR body"
            )));
        }
        Ok(self.entry_slice(&meta)?.to_vec())
    }

    fn entry_slice(&self, meta: &AsarEntryMeta) -> Result<&[u8]> {
        let offset = meta.offset.ok_or_else(|| {
            AsarError::InvalidArchive(format!("entry {} has no body offset", meta.relative_path))
        })?;
        archive_slice(&self.data, self.payload_start, offset, meta.size)
    }

    pub fn read_entry_utf8(&self, relative_path: &str) -> Result<String> {
        let bytes = self.read_entry_bytes(relative_path)?;
        String::from_utf8(bytes).map_err(|e| {
            AsarError::InvalidArchive(format!("entry {relative_path} is not valid UTF-8: {e}"))
        })
    }

    /// Extract `version` string from root `package.json` embedded inside the ASAR archive, if present.
    pub fn extract_package_version(&self) -> Option<String> {
        let raw = self.read_entry_utf8("package.json").ok()?;
        let json: Value = serde_json::from_str(&raw).ok()?;
        json.get("version")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    /// Check whether any embedded JS file contains known CCA localization sentinel markers.
    pub fn contains_known_patch_markers(&self) -> bool {
        let Ok(entries) = self.list_entries() else {
            return false;
        };
        for e in entries {
            if e.unpacked || e.is_symlink {
                continue;
            }
            let lower = e.relative_path.to_ascii_lowercase();
            if lower.ends_with(".js") || lower.ends_with(".mjs") || lower.ends_with(".cjs") {
                if let Some(text) = self
                    .entry_slice(&e)
                    .ok()
                    .and_then(|bytes| std::str::from_utf8(bytes).ok())
                {
                    if text.contains("CCA_I18N_BEGIN") || text.contains("CCA_APP_MANAGER_PATCH") {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Verify that every non-symlink `unpacked` entry declared in the ASAR header exists
    /// inside `<asar>.unpacked` on disk and matches its declared byte size & block integrity.
    ///
    /// Strictly NEVER trusts unverified `AppxBlockMap.xml` files on disk — plain ZIPs and
    /// arbitrary directories must always satisfy exact ASAR size and block hashes.
    pub fn verify_unpacked_sidecar(&self, asar_path: &Path) -> Result<usize> {
        self.verify_unpacked_sidecar_with_trusted_blockmap(asar_path, None)
    }

    /// Same as `verify_unpacked_sidecar`, optionally accepting a caller-authenticated Store
    /// `AppxBlockMap.xml` `(canonical_blockmap_root, blockmap_xml)` ONLY for Windows Store
    /// MSIX packages (or verified Store clones whose `AppxBlockMap.xml` SHA-256 matches the
    /// persisted clone provenance record) where Store Authenticode re-signing grew a PE binary.
    pub fn verify_unpacked_sidecar_with_trusted_blockmap(
        &self,
        asar_path: &Path,
        trusted_blockmap: Option<(&Path, &str)>,
    ) -> Result<usize> {
        let entries = self.list_entries()?;
        let unpacked_files: Vec<&AsarEntryMeta> = entries
            .iter()
            .filter(|e| e.unpacked && !e.is_symlink)
            .collect();
        if unpacked_files.is_empty() {
            return Ok(0);
        }
        let sidecar = unpacked_sidecar_dir(asar_path);
        if !sidecar.is_dir() {
            return Err(AsarError::UnpackedSidecarMissing(
                sidecar.display().to_string(),
            ));
        }
        if is_link(&fs::symlink_metadata(&sidecar)?) {
            return Err(AsarError::UnsafePath(sidecar.display().to_string()));
        }
        let physical = fs::canonicalize(&sidecar)?;
        let canonical_bm = match trusted_blockmap {
            Some((bm_root, bm_xml)) => Some((fs::canonicalize(bm_root)?, bm_xml)),
            None => None,
        };
        for meta in &unpacked_files {
            let full = physical.join(&meta.relative_path);
            if !full.is_file() {
                return Err(AsarError::UnpackedSidecarMissing(
                    full.display().to_string(),
                ));
            }
            let full = fs::canonicalize(&full)?;
            if !full.starts_with(&physical) {
                return Err(AsarError::UnsafePath(full.display().to_string()));
            }
            let disk_len = fs::metadata(&full)?.len() as usize;
            let bytes = fs::read(&full)?;
            let asar_integrity_ok = if meta.integrity.is_some() {
                verify_entry_integrity(meta, &bytes).is_ok()
            } else {
                true
            };
            if disk_len == meta.size && asar_integrity_ok {
                continue;
            }

            // Microsoft Store (MSIX) re-signs native PE binaries (`.node`/`.dll`/`.exe`) inside
            // `app.asar.unpacked/` AFTER Electron builds `app.asar`, appending an Authenticode
            // signature table that grows the PE file beyond `meta.size`. Accept ONLY when:
            // 1. File strictly grew (`disk_len > meta.size`) and is a Windows PE (`MZ`), AND
            // 2. Caller explicitly supplied an authenticated Store `AppxBlockMap.xml` whose
            //    64 KiB SHA-256 block digests match 100% of `bytes`.
            let verified_store_resigned = if disk_len > meta.size && bytes.starts_with(b"MZ") {
                if let Some((ref bm_root, bm_xml)) = canonical_bm {
                    let mut rel_candidates: Vec<String> = Vec::new();
                    if let Ok(rel_from_bm) = full.strip_prefix(bm_root) {
                        let posix = rel_from_bm.to_string_lossy().replace('\\', "/");
                        rel_candidates.push(posix.clone());
                        if !posix.to_ascii_lowercase().starts_with("app/") {
                            rel_candidates.push(format!("app/{posix}"));
                        }
                    }
                    let refs: Vec<&str> = rel_candidates.iter().map(String::as_str).collect();
                    verify_file_against_appx_blockmap(bm_xml, &refs, &bytes) == Some(true)
                } else {
                    false
                }
            } else {
                false
            };

            if verified_store_resigned {
                continue;
            }

            if !asar_integrity_ok {
                verify_entry_integrity(meta, &bytes)?;
            }
            return Err(AsarError::UnpackedSidecarMissing(format!(
                "{} (size mismatch: expected {}, actual {})",
                full.display(),
                meta.size,
                disk_len
            )));
        }
        Ok(unpacked_files.len())
    }

    pub fn summarize(&self, path: &Path) -> Result<AsarSummary> {
        let entries = self.list_entries()?;
        let mut file_count = 0usize;
        let mut unpacked_count = 0usize;
        let mut symlink_count = 0usize;
        let mut sample_entries = Vec::new();

        for entry in &entries {
            if entry.is_symlink {
                symlink_count += 1;
            } else if entry.unpacked {
                unpacked_count += 1;
            } else {
                file_count += 1;
            }
            if sample_entries.len() < 16 {
                sample_entries.push(entry.relative_path.clone());
            }
        }

        Ok(AsarSummary {
            path: path.display().to_string(),
            file_count,
            unpacked_count,
            symlink_count,
            header_sha256: self.header_sha256(),
            archive_sha256: self.archive_sha256(),
            sample_entries,
        })
    }
}
