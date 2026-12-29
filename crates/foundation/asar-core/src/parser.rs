//! Pure-Rust Electron ASAR binary parser, 4 MiB block integrity calculator,
//! and unpacked sidecar tree digester.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tx_engine::hash::Sha256Hasher;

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

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize)]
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

#[path = "overlay.rs"]
pub mod overlay;

#[derive(Debug, Clone)]
pub struct ParsedAsar {
    source: ArchiveSource,
    source_len: usize,
    entries: Vec<AsarEntryMeta>,
    index: BTreeMap<String, usize>,
    header_size: usize,
    payload_start: usize,
    header_json_raw: String,
    pub(crate) header: Value,
}

#[derive(Debug, Clone)]
enum ArchiveSource {
    Overlay {
        stock: Arc<ParsedAsar>,
        spec: Arc<crate::AsarPatchSpec>,
    },
    Bytes(Arc<Vec<u8>>),
    File(Arc<Mutex<File>>),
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

pub use tx_engine::sha256_hex;

pub fn file_sha256_hex(path: &Path) -> Result<String> {
    Ok(tx_engine::file_sha256_hex(path)?)
}

pub fn compute_file_integrity(bytes: &[u8]) -> AsarFileIntegrity {
    let (hash, blocks) = if bytes.len() <= ASAR_BLOCK_SIZE {
        let hash = sha256_hex(bytes);
        (hash.clone(), vec![hash])
    } else {
        let mut whole = Sha256Hasher::default();
        let mut blocks = Vec::with_capacity(bytes.len().div_ceil(ASAR_BLOCK_SIZE));
        for chunk in bytes.chunks(ASAR_BLOCK_SIZE) {
            whole.update(chunk);
            blocks.push(sha256_hex(chunk));
        }
        (whole.finish(), blocks)
    };
    AsarFileIntegrity {
        algorithm: "SHA256".into(),
        hash,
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

fn read_header(reader: &mut impl Read, len: usize) -> Result<(usize, String, Value)> {
    let mut prefix = [0; 16];
    reader
        .read_exact(&mut prefix)
        .map_err(|err| match err.kind() {
            io::ErrorKind::UnexpectedEof => {
                AsarError::InvalidArchive("truncated ASAR pickle".into())
            }
            _ => err.into(),
        })?;
    let header_size = read_u32_le(&prefix, 4)?;
    let inner_size = read_u32_le(&prefix, 8)?;
    let json_size = read_u32_le(&prefix, 12)?;
    if read_u32_le(&prefix, 0)? != 4
        || header_size < 8
        || header_size.checked_sub(4) != Some(inner_size)
        || json_size > inner_size - 4
        || header_size > len.saturating_sub(8)
    {
        return Err(AsarError::InvalidArchive(
            "invalid or truncated ASAR pickle header bounds".into(),
        ));
    }
    let mut json = String::new();
    reader
        .take(json_size as u64)
        .read_to_string(&mut json)
        .map_err(|err| {
            if err.kind() == io::ErrorKind::InvalidData {
                AsarError::InvalidArchive(format!("header is not valid UTF-8: {err}"))
            } else {
                err.into()
            }
        })?;
    if json.len() != json_size {
        return Err(AsarError::InvalidArchive("truncated ASAR header".into()));
    }
    let header = serde_json::from_str(&json)?;
    Ok((header_size, json, header))
}

fn indexed_archive(
    source: ArchiveSource,
    len: usize,
    (header_size, header_json_raw, header): (usize, String, Value),
) -> Result<ParsedAsar> {
    let payload_start = 8 + header_size;
    let body_len = len - payload_start;
    let mut entries = Vec::new();
    collect_entries(&header, "", false, &mut entries)?;
    let mut index = BTreeMap::new();
    for (i, entry) in entries.iter().enumerate() {
        if let Some(offset) = entry.offset {
            if offset > body_len || entry.size > body_len - offset {
                return Err(AsarError::InvalidArchive(format!(
                    "file range exceeds archive body: {}",
                    entry.relative_path
                )));
            }
        }
        index.insert(entry.relative_path.clone(), i);
    }
    Ok(ParsedAsar {
        source,
        source_len: len,
        header_size,
        payload_start,
        header_json_raw,
        header,
        entries,
        index,
    })
}

/// Validate a sequential ASAR without retaining its payload or creating a
/// scratch file. The caller (MSIX reader) also checks container length and CRC.
pub fn read_streamed_package_version(mut input: impl Read) -> Result<String> {
    const HEADER_LIMIT: usize = 64 * 1024 * 1024;
    const PACKAGE_LIMIT: usize = 8 * 1024 * 1024;
    let invalid = || AsarError::InvalidArchive("invalid streamed application archive".into());
    let (header_size, raw, header) = read_header(&mut input, HEADER_LIMIT)?;
    let padding = header_size.checked_sub(8 + raw.len()).ok_or_else(invalid)?;
    drop(raw);
    let mut entries = Vec::new();
    collect_entries(&header, "", false, &mut entries)?;
    drop(header);
    entries.retain(|e| e.offset.is_some());
    entries.sort_by_key(|e| (e.offset, e.size));
    let mut package = None;
    let mut cursor = 0;
    let skip = |reader: &mut dyn Read, count: usize| -> Result<()> {
        if io::copy(&mut reader.take(count as u64), &mut io::sink())? != count as u64 {
            return Err(invalid());
        }
        Ok(())
    };
    skip(&mut input, padding)?;
    for entry in entries {
        let offset = entry.offset.ok_or_else(invalid)?;
        skip(&mut input, offset.checked_sub(cursor).ok_or_else(invalid)?)?;
        let mut member = (&mut input).take(entry.size as u64);
        if entry.relative_path == "package.json" {
            if entry.size > PACKAGE_LIMIT || package.is_some() {
                return Err(invalid());
            }
            let mut body = Vec::with_capacity(entry.size);
            copy_verified(&entry, &mut member, &mut body)?;
            package = Some(body);
        } else {
            copy_verified(&entry, &mut member, &mut io::sink())?;
        }
        cursor = offset.checked_add(entry.size).ok_or_else(invalid)?;
    }
    io::copy(&mut input, &mut io::sink())?;
    let data: Value = serde_json::from_slice(&package.ok_or_else(invalid)?)?;
    data.get("version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .ok_or_else(invalid)
}

#[test]
fn streamed_release_matches_full_parser_and_checks_every_payload_range() {
    let (bytes, _) = crate::fixture::AsarFixtureBuilder::new()
        .with_package_version("demo", "2.0.3")
        .add_text("a.js", "before")
        .add_text("z.js", "after")
        .build_bytes()
        .unwrap();
    let conventional = parse_asar_bytes(bytes.clone())
        .unwrap()
        .extract_package_version()
        .unwrap();
    assert_eq!(
        read_streamed_package_version(bytes.as_slice()).unwrap(),
        conventional
    );
    assert!(read_streamed_package_version(&bytes[..bytes.len() - 1]).is_err());
    let mut changed = bytes;
    *changed.last_mut().unwrap() ^= 1;
    assert!(read_streamed_package_version(changed.as_slice()).is_err());
    let body = br#"{"version":"24.4"}"#;
    let header = encode_asar_header(
        &serde_json::json!({"files":{
            "filler":{"offset":"0","size":32*1024*1024},
            "package.json":{"offset":(32*1024*1024).to_string(),"size":body.len()}
        }})
        .to_string(),
    );
    let stream = header
        .as_slice()
        .chain(io::repeat(0).take(32 * 1024 * 1024))
        .chain(body.as_slice());
    assert_eq!(read_streamed_package_version(stream).unwrap(), "24.4");
}

pub fn parse_asar_bytes(data: Vec<u8>) -> Result<ParsedAsar> {
    let len = data.len();
    let header = read_header(&mut data.as_slice(), len)?;
    let archive = indexed_archive(ArchiveSource::Bytes(Arc::new(data)), len, header)?;
    archive.verify_integrity()?;
    Ok(archive)
}

/// Read the pickle header and validate every entry range. Keep the file handle
/// pinned across renames and verify each requested payload as it is consumed.
pub fn open_header(path: &Path) -> Result<ParsedAsar> {
    let mut file = File::open(path)?;
    let len = usize::try_from(file.metadata()?.len())
        .map_err(|_| AsarError::InvalidArchive("archive exceeds addressable size".into()))?;
    let header = read_header(&mut file, len)?;
    indexed_archive(ArchiveSource::File(Arc::new(Mutex::new(file))), len, header)
}

pub fn parse_asar_file(path: &Path) -> Result<ParsedAsar> {
    let archive = open_header(path)?;
    archive.verify_integrity()?;
    Ok(archive)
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

/// Hash the whole file and its declared blocks in the same streaming pass.
pub(crate) fn copy_hashed(
    input: &mut dyn Read,
    output: &mut dyn Write,
    block_size: usize,
    mut block: impl FnMut(String) -> Result<()>,
) -> Result<(u64, String)> {
    if block_size == 0 {
        return Err(AsarError::InvalidArchive(
            "zero integrity block size".into(),
        ));
    }
    let mut whole = Sha256Hasher::default();
    let mut part = Sha256Hasher::default();
    let mut used = 0usize;
    let mut length = 0u64;
    let mut buf = [0; 64 * 1024];
    loop {
        let count = match input.read(&mut buf) {
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            n => n?,
        };
        if count == 0 {
            break;
        }
        let mut chunk = &buf[..count];
        output.write_all(chunk)?;
        whole.update(chunk);
        length += count as u64;
        while !chunk.is_empty() {
            let n = chunk.len().min(block_size - used);
            part.update(&chunk[..n]);
            used += n;
            chunk = &chunk[n..];
            if used == block_size {
                block(std::mem::take(&mut part).finish())?;
                used = 0;
            }
        }
    }
    if used != 0 || length == 0 {
        block(part.finish())?;
    }
    Ok((length, whole.finish()))
}

pub(crate) fn copy_verified(
    entry: &AsarEntryMeta,
    reader: &mut dyn Read,
    writer: &mut dyn Write,
) -> Result<()> {
    if let Some(expected) = &entry.integrity {
        verify_digests(entry, expected, |block| {
            copy_hashed(reader, writer, expected.block_size, |hash| block(&hash))
        })
    } else if io::copy(reader, writer)? == entry.size as u64 {
        Ok(())
    } else {
        Err(entry.invalid_integrity())
    }
}

impl AsarEntryMeta {
    fn invalid_integrity(&self) -> AsarError {
        AsarError::InvalidArchive(format!(
            "invalid size or integrity for {}",
            self.relative_path
        ))
    }
}

/// Streaming copies and direct reads must validate the same whole-file and
/// ordered block digests, including Electron's legacy trailing empty block.
fn verify_digests(
    entry: &AsarEntryMeta,
    expected: &AsarFileIntegrity,
    compute: impl FnOnce(&mut dyn FnMut(&str) -> Result<()>) -> Result<(u64, String)>,
) -> Result<()> {
    if expected.algorithm != "SHA256" || expected.block_size == 0 {
        return Err(entry.invalid_integrity());
    }
    let mut blocks = expected.blocks.iter();
    let (len, hash) = compute(&mut |hash| {
        if !blocks.next().is_some_and(|b| b.eq_ignore_ascii_case(hash)) {
            return Err(entry.invalid_integrity());
        }
        Ok(())
    })?;
    if len != entry.size as u64 || !expected.hash.eq_ignore_ascii_case(&hash) {
        return Err(entry.invalid_integrity());
    }
    // @electron/asar 3.x emitted an empty trailing digest at exact block boundaries.
    if let Some(extra) = blocks.next() {
        if len == 0
            || len % expected.block_size as u64 != 0
            || !extra.eq_ignore_ascii_case(&sha256_hex(&[]))
            || blocks.next().is_some()
        {
            return Err(entry.invalid_integrity());
        }
    }
    Ok(())
}

// Model the attribute exposed on machines where the WOF or Cloud filter
// leaves FILE_ATTRIBUTE_REPARSE_POINT visible to symlink_metadata.
#[cfg(test)]
thread_local! {
    static REPARSE_TAG: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

fn sidecar_redirect(path: &Path, meta: &fs::Metadata) -> io::Result<bool> {
    #[cfg(test)]
    if meta.is_file() {
        if let Some(tag) = REPARSE_TAG.get() {
            return Ok(!fs_guard::non_redirecting_tag(tag));
        }
    }
    fs_guard::is_redirect(path, meta)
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
    unpacked_tree_digest(asar_path, true)
}

/// Compatibility check for existing v1 receipts. Never use this digest for new snapshots.
pub fn legacy_unpacked_tree_digest(asar_path: &Path) -> Result<Option<String>> {
    unpacked_tree_digest(asar_path, false)
}

fn unpacked_tree_digest(asar_path: &Path, normalize: bool) -> Result<Option<String>> {
    let sidecar = unpacked_sidecar_dir(asar_path);
    match fs::symlink_metadata(&sidecar) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(meta) if !meta.is_dir() || fs_guard::is_redirect(&sidecar, &meta)? => {
            return Err(AsarError::UnsafePath(sidecar.display().to_string()))
        }
        _ => {}
    }

    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, (u64, String)>) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            if sidecar_redirect(&path, &meta)? {
                // The only filesystem links supported here are native Unix
                // links within a bundle. Never treat unknown filters as links.
                if cfg!(windows) || !meta.file_type().is_symlink() {
                    return Err(AsarError::UnsafePath(path.display().to_string()));
                }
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
                let mut file = fs_guard::open_read(&path)?;
                let hash = tx_engine::hash::reader_sha256_hex(&mut file)?;
                out.insert(rel, (file.stream_position()?, hash));
            }
        }
        Ok(())
    }

    let mut files = BTreeMap::new();
    let physical = fs::canonicalize(&sidecar)?;
    walk(&physical, &physical, &mut files)?;
    if normalize {
        let metadata = |rel: &str| {
            let leaf = rel.rsplit('/').next().unwrap_or(rel);
            [".DS_Store", "Thumbs.db"].iter().any(|expected| {
                *expected == leaf
                    || (cfg!(any(windows, target_os = "macos"))
                        && leaf.eq_ignore_ascii_case(expected))
            })
        };
        if files.keys().any(|p| metadata(p)) {
            let header = open_header(asar_path)?;
            files.retain(|rel, (_, hash)| {
                !metadata(rel)
                    || hash.starts_with("link:")
                    || header.entries().iter().any(|e| {
                        e.unpacked
                            && (e.relative_path == *rel
                                || (cfg!(any(windows, target_os = "macos"))
                                    && e.relative_path.eq_ignore_ascii_case(rel)))
                    })
            });
        }
        if files.is_empty() {
            return Ok(None);
        }
    }
    let mut hasher = Sha256Hasher::default();
    for (rel, (len, hash)) in files {
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update(&len.to_le_bytes());
        hasher.update(b"\0");
        hasher.update(hash.as_bytes());
        hasher.update(b"\n");
    }
    Ok(Some(hasher.finish()))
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
    verify_reader_against_appx_blockmap(
        blockmap_xml,
        candidate_rel_paths,
        &mut Cursor::new(file_bytes),
        file_bytes.len(),
    )
}

fn verify_reader_against_appx_blockmap(
    blockmap_xml: &str,
    candidate_rel_paths: &[&str],
    reader: &mut dyn Read,
    size: usize,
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

    let doc = roxmltree::Document::parse(blockmap_xml).ok()?;
    for file_node in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "File")
    {
        let Some(name_attr) = file_node.attribute("Name") else {
            continue;
        };
        let norm_name = name_attr
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_ascii_lowercase();
        if !targets.iter().any(|t| t == &norm_name) {
            continue;
        }

        let Some(declared_size) = file_node
            .attribute("Size")
            .and_then(|s| s.trim().parse::<usize>().ok())
        else {
            return Some(false);
        };
        if declared_size != size {
            return Some(false);
        }

        let mut expected_hashes = Vec::new();
        for block_node in file_node
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "Block")
        {
            if let Some(hash) = block_node.attribute("Hash") {
                expected_hashes.push(hash.trim().to_string());
            } else {
                return Some(false);
            }
        }

        if size.div_ceil(APPX_BLOCKMAP_CHUNK_SIZE) != expected_hashes.len() {
            return Some(false);
        }
        let mut remaining = size;
        let mut buffer = [0; APPX_BLOCKMAP_CHUNK_SIZE];
        for expected in expected_hashes {
            let n = remaining.min(buffer.len());
            let chunk = &mut buffer[..n];
            if reader.read_exact(chunk).is_err()
                || base64_encode_standard(&Sha256::digest(chunk)) != expected
            {
                return Some(false);
            }
            remaining -= n;
        }
        if reader.read(&mut buffer[..1]).ok()? != 0 {
            return Some(false);
        }

        return Some(true);
    }

    None
}

struct MarkerSearch<'a> {
    markers: &'a [&'a str],
    overlap: usize,
    tail: Vec<u8>,
    utf8_tail: Vec<u8>,
    valid_utf8: bool,
    found: bool,
}
impl Write for MarkerSearch<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // In-memory readers may offer their entire archive entry in one write.
        for chunk in bytes.chunks(64 * 1024) {
            if self.valid_utf8 {
                self.utf8_tail.extend_from_slice(chunk);
                match std::str::from_utf8(&self.utf8_tail) {
                    Ok(_) => self.utf8_tail.clear(),
                    Err(err) if err.error_len().is_none() => {
                        self.utf8_tail.drain(..err.valid_up_to());
                    }
                    Err(_) => self.valid_utf8 = false,
                }
            }
            if !self.found && self.valid_utf8 {
                self.tail.extend_from_slice(chunk);
                self.found = self
                    .markers
                    .iter()
                    .any(|m| memchr::memmem::find(&self.tail, m.as_bytes()).is_some());
                self.tail
                    .drain(..self.tail.len().saturating_sub(self.overlap));
            }
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl ParsedAsar {
    pub fn header(&self) -> &Value {
        &self.header
    }
    pub fn header_sha256(&self) -> String {
        sha256_hex(self.header_json_raw.as_bytes())
    }
    pub(crate) fn file_header_identity(&self) -> Option<String> {
        (!matches!(self.source, ArchiveSource::Bytes(_))).then(|| self.header_sha256())
    }

    pub fn archive_sha256(&self) -> Result<String> {
        match &self.source {
            ArchiveSource::Overlay { stock, spec } => {
                // Only explicit digest queries stream the virtual body. Planning
                // a second layer never needs to materialize an intermediate ASAR.
                Ok(crate::patcher::repack(stock, spec, &mut io::sink())?.archive_sha256)
            }
            ArchiveSource::Bytes(bytes) => Ok(sha256_hex(bytes)),
            ArchiveSource::File(holder) => {
                let mut file = holder
                    .lock()
                    .map_err(|_| io::Error::other("archive handle poisoned"))?;
                file.rewind()?;
                Ok(tx_engine::hash::reader_sha256_hex(&mut *file)?)
            }
        }
    }

    pub fn list_entries(&self) -> Result<Vec<AsarEntryMeta>> {
        Ok(self.entries.clone())
    }

    pub fn entries(&self) -> &[AsarEntryMeta] {
        &self.entries
    }

    pub fn entry(&self, path: &str) -> Option<&AsarEntryMeta> {
        self.index.get(path).map(|i| &self.entries[*i])
    }

    pub(crate) fn copy_entry(&self, entry: &AsarEntryMeta, out: &mut dyn Write) -> Result<()> {
        let offset = self.payload_start
            + entry.offset.ok_or_else(|| {
                AsarError::InvalidArchive(format!(
                    "entry {} is not an embedded file",
                    entry.relative_path
                ))
            })?;
        match &self.source {
            ArchiveSource::Overlay { stock, spec } => {
                let path = &entry.relative_path;
                if let Some(payload) = spec
                    .replacements
                    .get(path)
                    .or_else(|| spec.insertions.get(path))
                {
                    return payload.copy_to(out);
                }
                let original = stock
                    .entry(path)
                    .ok_or_else(|| AsarError::EntryNotFound(path.clone()))?;
                stock.copy_entry(original, out)
            }
            ArchiveSource::Bytes(bytes) => {
                copy_verified(entry, &mut &bytes[offset..offset + entry.size], out)
            }
            ArchiveSource::File(holder) => {
                let mut file = holder
                    .lock()
                    .map_err(|_| io::Error::other("archive handle poisoned"))?;
                file.seek(SeekFrom::Start(offset as u64))?;
                copy_verified(entry, &mut (&mut *file).take(entry.size as u64), out)
            }
        }
    }

    pub(crate) fn copy_for_repack(&self, entry: &AsarEntryMeta, out: &mut dyn Write) -> Result<()> {
        if let ArchiveSource::Bytes(bytes) = &self.source {
            // In-memory input was verified before exposing its immutable index.
            let offset = self.payload_start
                + entry
                    .offset
                    .ok_or_else(|| AsarError::EntryNotFound(entry.relative_path.clone()))?;
            out.write_all(&bytes[offset..offset + entry.size])?;
            Ok(())
        } else {
            self.copy_entry(entry, out)
        }
    }

    pub fn verify_integrity(&self) -> Result<()> {
        self.verify_header_snapshot()?;
        for entry in &self.entries {
            if entry.offset.is_some() {
                self.copy_entry(entry, &mut io::sink())?;
            }
        }
        Ok(())
    }

    pub(crate) fn verify_header_snapshot(&self) -> Result<()> {
        if let ArchiveSource::Overlay { stock, spec } = &self.source {
            return spec.verify_source(stock);
        }
        if let ArchiveSource::File(holder) = &self.source {
            let mut file = holder
                .lock()
                .map_err(|_| io::Error::other("archive handle poisoned"))?;
            file.rewind()?;
            if file.metadata()?.len() != self.source_len as u64 {
                return Err(AsarError::ValidationFailed(
                    "source archive size changed".into(),
                ));
            }
            let mut prefix = [0; 16];
            file.read_exact(&mut prefix)?;
            if read_u32_le(&prefix, 0)? != 4
                || read_u32_le(&prefix, 4)? != self.header_size
                || read_u32_le(&prefix, 8)? != self.header_size - 4
                || read_u32_le(&prefix, 12)? != self.header_json_raw.len()
            {
                return Err(AsarError::ValidationFailed(
                    "source pickle header changed".into(),
                ));
            }
            let mut hash = Sha256::new();
            io::copy(
                &mut (&mut *file).take(self.header_json_raw.len() as u64),
                &mut hash,
            )?;
            if format!("{:x}", hash.finalize()) != self.header_sha256() {
                return Err(AsarError::ValidationFailed(
                    "source ASAR header changed".into(),
                ));
            }
        }
        Ok(())
    }

    pub fn read_entry_bytes(&self, relative_path: &str) -> Result<Vec<u8>> {
        let normalized = relative_path
            .contains('\\')
            .then(|| relative_path.replace('\\', "/"));
        let path = normalized.as_deref().unwrap_or(relative_path);
        let entry = self
            .entry(path)
            .ok_or_else(|| AsarError::EntryNotFound(path.to_owned()))?;
        let offset = entry.offset.ok_or_else(|| {
            AsarError::InvalidArchive(format!("entry {} is not embedded", entry.relative_path))
        })?;
        let start = self.payload_start + offset;
        let holder = match &self.source {
            // Immutable input was verified by parse_asar_bytes.
            ArchiveSource::Bytes(bytes) => return Ok(bytes[start..start + entry.size].to_vec()),
            ArchiveSource::Overlay { .. } => {
                let mut bytes = Vec::new();
                self.copy_entry(entry, &mut bytes)?;
                return Ok(bytes);
            }
            ArchiveSource::File(holder) => holder,
        };
        let mut out = Vec::new();
        out.try_reserve_exact(entry.size)
            .map_err(|err| AsarError::InvalidArchive(err.to_string()))?;
        // Most JS entries fit in one block. Read into the final allocation,
        // release the file lock, then check both digests from a single hash.
        // Keep larger and multi-block entries on the bounded streaming path.
        if entry.size > ASAR_BLOCK_SIZE
            || entry
                .integrity
                .as_ref()
                .is_some_and(|i| entry.size > i.block_size)
        {
            self.copy_entry(entry, &mut out)?;
            return Ok(out);
        }
        out.resize(entry.size, 0);
        {
            let mut file = holder
                .lock()
                .map_err(|_| io::Error::other("archive handle poisoned"))?;
            file.seek(SeekFrom::Start(start as u64))?;
            file.read_exact(&mut out).map_err(|e| match e.kind() {
                io::ErrorKind::UnexpectedEof => entry.invalid_integrity(),
                _ => e.into(),
            })?;
        }
        if let Some(expected) = &entry.integrity {
            verify_digests(entry, expected, |block| {
                let hash = sha256_hex(&out);
                block(&hash)?;
                Ok((out.len() as u64, hash))
            })?;
        }
        Ok(out)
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

    /// Search JavaScript entries, including matches straddling read boundaries.
    pub fn contains_patch_markers(&self, markers: &[&str]) -> Result<bool> {
        let Some(longest) = markers.iter().map(|m| m.len()).max() else {
            return Ok(false);
        };
        for entry in &self.entries {
            let lower = entry.relative_path.to_ascii_lowercase();
            if entry.offset.is_none()
                || !(lower.ends_with(".js") || lower.ends_with(".mjs") || lower.ends_with(".cjs"))
            {
                continue;
            }
            let mut search = MarkerSearch {
                markers,
                overlap: longest.saturating_sub(1),
                tail: Vec::new(),
                utf8_tail: Vec::new(),
                valid_utf8: true,
                found: false,
            };
            self.copy_entry(entry, &mut search)?;
            if search.found && search.valid_utf8 && search.utf8_tail.is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Verify that every non-symlink `unpacked` entry declared in the ASAR header exists
    /// inside `<asar>.unpacked` on disk and matches its declared byte size & block integrity.
    ///
    /// Strictly NEVER trusts unverified `AppxBlockMap.xml` files on disk — plain ZIPs and
    /// arbitrary directories must always satisfy exact ASAR size and block hashes.
    pub fn verify_unpacked_sidecar(&self, asar_path: &Path) -> Result<usize> {
        self.verify_unpacked_sidecar_with_verifiers(asar_path, None, None)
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
        self.verify_unpacked_sidecar_with_verifiers(asar_path, trusted_blockmap, None)
    }

    /// Same as `verify_unpacked_sidecar_with_trusted_blockmap`, also accepting an optional
    /// OS Authenticode verifier callback for post-pack dual-signed / re-signed Windows PE
    /// binaries (`OpenConsole.exe`, `conpty.dll`, etc.) inside non-Store installations.
    pub fn verify_unpacked_sidecar_with_verifiers(
        &self,
        asar_path: &Path,
        trusted_blockmap: Option<(&Path, &str)>,
        verify_pe_authenticode: Option<&dyn Fn(&Path) -> bool>,
    ) -> Result<usize> {
        self.verify_sidecar(asar_path, trusted_blockmap, verify_pe_authenticode, None)
    }

    /// For post-pack macOS signing, the caller must authenticate the original
    /// bundle seal and compare each changed binary to its exact sealed path.
    #[cfg(target_os = "macos")]
    pub fn verify_unpacked_sidecar_with_macos_seal(
        &self,
        asar_path: &Path,
        matches_seal: &dyn Fn(&Path) -> bool,
    ) -> Result<usize> {
        self.verify_sidecar(asar_path, None, None, Some(matches_seal))
    }

    fn verify_sidecar(
        &self,
        asar_path: &Path,
        trusted_blockmap: Option<(&Path, &str)>,
        verify_pe_authenticode: Option<&dyn Fn(&Path) -> bool>,
        matches_seal: Option<&dyn Fn(&Path) -> bool>,
    ) -> Result<usize> {
        let unpacked_files: Vec<&AsarEntryMeta> = self
            .entries()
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
        if fs_guard::is_symlink_or_reparse(&sidecar)? {
            return Err(AsarError::UnsafePath(sidecar.display().to_string()));
        }
        let physical = fs::canonicalize(&sidecar)?;
        let canonical_bm = match trusted_blockmap {
            Some((bm_root, bm_xml)) => Some((fs::canonicalize(bm_root)?, bm_xml)),
            None => None,
        };
        for meta in &unpacked_files {
            let full = physical.join(&meta.relative_path);
            let mut probe = physical.clone();
            for comp in Path::new(&meta.relative_path).components() {
                probe.push(comp);
                match fs::symlink_metadata(&probe) {
                    Ok(md) if sidecar_redirect(&probe, &md)? => {
                        return Err(AsarError::UnsafePath(probe.display().to_string()));
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        return Err(AsarError::UnpackedSidecarMissing(
                            full.display().to_string(),
                        ));
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            if !full.is_file() {
                return Err(AsarError::UnpackedSidecarMissing(
                    full.display().to_string(),
                ));
            }
            let full = fs::canonicalize(&full)?;
            if !full.starts_with(&physical) {
                return Err(AsarError::UnsafePath(full.display().to_string()));
            }
            let mut pe = fs_guard::open_read(&full)?;
            let disk_len = pe.metadata()?.len() as usize;
            if disk_len == meta.size {
                if meta.integrity.is_some() {
                    copy_verified(meta, &mut pe, &mut io::sink())?;
                }
                continue;
            }

            if meta.integrity.is_some() && matches_seal.is_some_and(|verify| verify(&full)) {
                continue;
            }

            // Microsoft Store (MSIX) re-signs native PE binaries (`.node`/`.dll`/`.exe`) inside
            // `app.asar.unpacked/` AFTER Electron builds `app.asar`, appending an Authenticode
            // signature table that grows the PE file beyond `meta.size`. Accept ONLY when:
            // 1. File strictly grew (`disk_len > meta.size`) and is a Windows PE (`MZ`), AND
            // 2. Caller explicitly supplied an authenticated Store `AppxBlockMap.xml` whose
            //    64 KiB SHA-256 block digests match 100% of `bytes`.
            let mut signature = [0; 2];
            let verified_store_resigned = if disk_len > meta.size
                && canonical_bm.is_some()
                && pe.read_exact(&mut signature).is_ok()
                && &signature == b"MZ"
            {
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
                    pe.rewind()?;
                    verify_reader_against_appx_blockmap(bm_xml, &refs, &mut pe, disk_len)
                        == Some(true)
                } else {
                    false
                }
            } else {
                false
            };

            if verified_store_resigned {
                continue;
            }

            // Direct / Squirrel Windows installers (e.g. Claude Desktop EXE) also Authenticode-sign
            // native PE binaries inside `app.asar.unpacked/` after `app.asar` packing without an
            // MSIX `AppxBlockMap.xml`:
            // - Unsigned-at-pack PEs are verified bit-for-bit against `meta.integrity` after
            //   stripping only the appended `WIN_CERTIFICATE`, `CheckSum`, and Security DataDirectory.
            // - Already-signed PEs grown by post-pack dual-signing (`signtool /as`) must additionally
            //   pass caller-supplied OS Authenticode verification (fail-closed when omitted).
            if disk_len > meta.size {
                match crate::pe_signing::inspect_post_pack_signed_pe(&mut pe, disk_len, meta) {
                    crate::pe_signing::PostPackPeStatus::VerifiedByPreSignIntegrity => continue,
                    crate::pe_signing::PostPackPeStatus::RequiresOsAuthenticodeVerification
                        if verify_pe_authenticode.is_some_and(|verify| verify(&full)) =>
                    {
                        continue;
                    }
                    crate::pe_signing::PostPackPeStatus::RequiresOsAuthenticodeVerification
                    | crate::pe_signing::PostPackPeStatus::Rejected => {}
                }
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
            archive_sha256: self.archive_sha256()?,
            sample_entries,
        })
    }
}

#[cfg(test)]
mod blockmap_xml_tests {
    use super::*;

    #[test]
    fn blockmap_roxmltree_handles_self_closing_empty_file_and_xml_entities() {
        let content = b"hello world";
        let mut hasher = Sha256::new();
        hasher.update(content);
        let hash_b64 = base64_encode_standard(&hasher.finalize());
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<BlockMap xmlns="http://schemas.microsoft.com/appx/2010/blockmap" HashMethod="http://www.w3.org/2001/04/xmlenc#sha256">
  <File Name="app\resources\empty.txt" Size="0" LfhSize="30" />
  <File Name="app\resources\a &amp; b.asar" Size="{}" LfhSize="30">
    <Block Hash="{}" />
  </File>
</BlockMap>"#,
            content.len(),
            hash_b64
        );
        assert_eq!(
            verify_file_against_appx_blockmap(&xml, &["app/resources/empty.txt"], b""),
            Some(true)
        );
        assert_eq!(
            verify_file_against_appx_blockmap(&xml, &["app/resources/a & b.asar"], content),
            Some(true)
        );
        assert_eq!(
            verify_file_against_appx_blockmap(&xml, &["app/resources/a & b.asar"], b"tampered!!!"),
            Some(false)
        );
    }
}

#[test]
fn only_undeclared_desktop_metadata_is_ignored_in_unpacked_digest() {
    let tmp = std::env::temp_dir().join(format!(
        "cca-declared-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    fs::create_dir(&tmp).unwrap();
    let app = tmp.join("app.asar");
    crate::fixture::AsarFixtureBuilder::new()
        .with_package_version("demo", "1.0.0")
        .write_to_disk(&app)
        .unwrap();
    let side = unpacked_sidecar_dir(&app);
    let before = compute_unpacked_tree_digest(&app).unwrap();
    fs::create_dir_all(side.join("nested")).unwrap();
    fs::write(side.join("nested/.DS_Store"), "metadata").unwrap();
    fs::write(side.join("Thumbs.db"), "metadata").unwrap();
    assert_eq!(compute_unpacked_tree_digest(&app).unwrap(), before);
    fs::write(side.join("native.node"), "code").unwrap();
    assert_ne!(compute_unpacked_tree_digest(&app).unwrap(), before);
    let declared = tmp.join("declared.asar");
    crate::fixture::AsarFixtureBuilder::new()
        .add_unpacked_file("Thumbs.db", b"declared".to_vec())
        .write_to_disk(&declared)
        .unwrap();
    let expected = compute_unpacked_tree_digest(&declared).unwrap();
    fs::write(unpacked_sidecar_dir(&declared).join("Thumbs.db"), "changed").unwrap();
    assert_ne!(compute_unpacked_tree_digest(&declared).unwrap(), expected);
    assert!(open_header(&declared)
        .unwrap()
        .verify_unpacked_sidecar(&declared)
        .is_err());
    fs::remove_dir_all(tmp).unwrap();
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn agy_review_case_variants_of_undeclared_metadata_do_not_invalidate_backups() {
    let dir = std::env::temp_dir().join(format!(
        "cca-noise-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    fs::create_dir(&dir).unwrap();
    let result = {
        let p = dir.join("app.asar");
        crate::fixture::AsarFixtureBuilder::new()
            .with_package_version("fixture", "1")
            .write_to_disk(&p)
            .unwrap();
        let side = unpacked_sidecar_dir(&p);
        fs::create_dir_all(&side).unwrap();
        fs::write(side.join("thumbs.db"), "metadata").unwrap();
        fs::write(side.join(".ds_store"), "metadata").unwrap();
        compute_unpacked_tree_digest(&p).unwrap()
    };
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(result, None);
}

#[test]
fn unpacked_filtered_bytes_are_hashed_and_verified() {
    let root = std::env::temp_dir().join(tx_engine::next_tx_id("cca-wof"));
    let app = root.join("app.asar");
    let payload = vec![b'a'; 128 * 1024];
    crate::fixture::AsarFixtureBuilder::new()
        .add_unpacked_file("native.node", payload.clone())
        .write_to_disk(&app)
        .unwrap();
    let file = unpacked_sidecar_dir(&app).join("native.node");
    let digest = compute_unpacked_tree_digest(&app).unwrap().unwrap();
    let header = open_header(&app).unwrap();
    let observed = [0x8000_0017, 0x8000_0021, 0x9000_001a, 0x9000_f01a].map(|tag| {
        fs::write(&file, &payload).unwrap();
        REPARSE_TAG.set(Some(tag));
        let checked = header.verify_unpacked_sidecar(&app);
        let compressed = compute_unpacked_tree_digest(&app).unwrap().unwrap();
        fs::write(&file, vec![b'b'; payload.len()]).unwrap();
        let changed = compute_unpacked_tree_digest(&app).unwrap().unwrap();
        REPARSE_TAG.set(None);
        (tag, checked, compressed, changed)
    });
    for tag in [0xa000_0003, 0xa000_000c, 0xb000_001a, 0x8000_1234] {
        REPARSE_TAG.set(Some(tag));
        let checked = header.verify_unpacked_sidecar(&app);
        let blocked = compute_unpacked_tree_digest(&app);
        REPARSE_TAG.set(None);
        assert!(matches!(checked, Err(AsarError::UnsafePath(_))));
        assert!(matches!(blocked, Err(AsarError::UnsafePath(_))));
    }
    fs::remove_dir_all(root).unwrap();
    for (tag, checked, compressed, changed) in observed {
        assert_ne!(
            changed, compressed,
            "same-length rewrite, tag {tag:#x}, sidecar {checked:?}"
        );
        assert_eq!(digest, compressed);
        assert_eq!(checked.unwrap(), 1);
    }
}

#[cfg(any(unix, windows))]
#[test]
fn unpacked_redirects_cannot_substitute_a_declared_member() {
    let root = std::env::temp_dir().join(tx_engine::next_tx_id("cca-redirect"));
    let app = root.join("app.asar");
    crate::fixture::AsarFixtureBuilder::new()
        .add_unpacked_file("nested/native.node", b"payload".to_vec())
        .add_symlink("alias", "nested/native.node")
        .write_to_disk(&app)
        .unwrap();
    let sidecar = unpacked_sidecar_dir(&app);
    let header = open_header(&app).unwrap();
    assert_eq!(header.verify_unpacked_sidecar(&app).unwrap(), 1);
    let nested = sidecar.join("nested");
    let outside = root.join("outside");
    fs::rename(&nested, &outside).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &nested).unwrap();
    #[cfg(windows)]
    assert!(std::process::Command::new("cmd")
        .args(["/D", "/C", "mklink", "/J"])
        .arg(&nested)
        .arg(&outside)
        .output()
        .unwrap()
        .status
        .success());
    assert!(matches!(
        compute_unpacked_tree_digest(&app),
        Err(AsarError::UnsafePath(_))
    ));
    assert!(matches!(
        header.verify_unpacked_sidecar(&app),
        Err(AsarError::UnsafePath(_))
    ));
    fs::remove_dir_all(root).unwrap();
}
