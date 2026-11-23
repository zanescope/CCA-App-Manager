//! Pure-Rust Electron ASAR binary parser, patcher, backup transaction helper,
//! and executable ASAR integrity hash synchronizer.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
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
    #[error("integrity marker not found in executable: {0}")]
    IntegrityMarkerNotFound(String),
    #[error("missing original backup at {0}; refusing to restore")]
    MissingBackup(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, AsarError>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditRecord {
    pub timestamp: String,
    pub app: String,
    pub action: String,
    pub target_path: String,
    pub before_sha256: Option<String>,
    pub after_sha256: Option<String>,
    pub backup_path: Option<String>,
    pub note: String,
}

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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsarFileIntegrity {
    pub algorithm: String,
    pub hash: String,
    pub block_size: usize,
    pub blocks: Vec<String>,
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

fn align4(value: usize) -> usize {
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
        return Err(AsarError::InvalidArchive("archive smaller than 16 bytes".into()));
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
        || header_size2 + 4 != header_size
        || json_size + 4 > header_size2
        || 8 + header_size > data.len()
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

    Ok(ParsedAsar {
        data,
        header_size,
        payload_start,
        header_json_raw,
        header,
    })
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

fn validate_entry_name(name: &str) -> Result<()> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        return Err(AsarError::UnsafePath(name.to_string()));
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct AsarEntryMeta {
    pub relative_path: String,
    pub unpacked: bool,
    pub is_symlink: bool,
    pub size: usize,
    pub offset: Option<usize>,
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
        if entry.get("link").is_some() {
            out.push(AsarEntryMeta {
                relative_path: relative,
                unpacked,
                is_symlink: true,
                size: 0,
                offset: None,
            });
            continue;
        }

        let size = entry
            .get("size")
            .and_then(Value::as_u64)
            .ok_or_else(|| AsarError::InvalidArchive(format!("missing size for {relative}")))?
            as usize;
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
                Value::Number(n) => n.as_u64().ok_or_else(|| {
                    AsarError::InvalidArchive(format!("invalid numeric offset for {relative}"))
                })? as usize,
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
            size,
            offset,
        });
    }
    Ok(())
}

impl ParsedAsar {
    pub fn header_sha256(&self) -> String {
        sha256_hex(self.header_json_raw.as_bytes())
    }

    pub fn list_entries(&self) -> Result<Vec<AsarEntryMeta>> {
        let mut entries = Vec::new();
        collect_entries(&self.header, "", false, &mut entries)?;
        Ok(entries)
    }

    pub fn read_entry_bytes(&self, relative_path: &str) -> Result<Vec<u8>> {
        let entries = self.list_entries()?;
        let meta = entries
            .into_iter()
            .find(|e| e.relative_path == relative_path)
            .ok_or_else(|| AsarError::EntryNotFound(relative_path.to_string()))?;
        if meta.unpacked || meta.is_symlink {
            return Err(AsarError::InvalidArchive(format!(
                "entry {relative_path} is unpacked or symlink and not embedded in ASAR body"
            )));
        }
        let offset = meta.offset.ok_or_else(|| {
            AsarError::InvalidArchive(format!("entry {relative_path} has no body offset"))
        })?;
        let start = self.payload_start + offset;
        let end = start + meta.size;
        if end > self.data.len() {
            return Err(AsarError::InvalidArchive(format!(
                "entry {relative_path} exceeds archive length"
            )));
        }
        Ok(self.data[start..end].to_vec())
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
            archive_sha256: sha256_hex(&self.data),
            sample_entries,
        })
    }
}

/// Rebuild an ASAR archive with replacement bytes for selected embedded files.
/// Preserves all `unpacked` entries, symlinks, and directory structure while
/// recalculating offsets and 4 MiB SHA-256 integrity metadata.
pub fn patch_asar_bytes(
    source_bytes: Vec<u8>,
    replacements: &HashMap<String, Vec<u8>>,
) -> Result<(Vec<u8>, String, usize)> {
    let parsed = parse_asar_bytes(source_bytes)?;
    let mut header = parsed.header.clone();
    let mut body_chunks: Vec<Vec<u8>> = Vec::new();
    let mut current_offset: usize = 0;
    let mut modified_count: usize = 0;

    fn rewrite_node(
        node: &mut Value,
        prefix: &str,
        inherited_unpacked: bool,
        src_data: &[u8],
        payload_start: usize,
        replacements: &HashMap<String, Vec<u8>>,
        body_chunks: &mut Vec<Vec<u8>>,
        current_offset: &mut usize,
        modified_count: &mut usize,
    ) -> Result<()> {
        let files = node
            .get_mut("files")
            .and_then(Value::as_object_mut)
            .ok_or_else(|| AsarError::InvalidArchive("missing files map".into()))?;

        for (name, entry) in files.iter_mut() {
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
                rewrite_node(
                    entry,
                    &relative,
                    unpacked,
                    src_data,
                    payload_start,
                    replacements,
                    body_chunks,
                    current_offset,
                    modified_count,
                )?;
                continue;
            }
            if entry.get("link").is_some() || unpacked {
                continue;
            }

            let orig_size = entry
                .get("size")
                .and_then(Value::as_u64)
                .ok_or_else(|| AsarError::InvalidArchive(format!("missing size: {relative}")))?
                as usize;
            let orig_offset = match entry.get("offset") {
                Some(Value::String(s)) => s.parse::<usize>().map_err(|_| {
                    AsarError::InvalidArchive(format!("invalid offset string: {relative}"))
                })?,
                Some(Value::Number(n)) => n.as_u64().ok_or_else(|| {
                    AsarError::InvalidArchive(format!("invalid offset number: {relative}"))
                })? as usize,
                _ => return Err(AsarError::InvalidArchive(format!("missing offset: {relative}"))),
            };
            let start = payload_start + orig_offset;
            let end = start + orig_size;
            if end > src_data.len() {
                return Err(AsarError::InvalidArchive(format!(
                    "out-of-bounds body slice for {relative}"
                )));
            }

            let chunk = if let Some(new_bytes) = replacements.get(&relative) {
                *modified_count += 1;
                let integrity = compute_file_integrity(new_bytes);
                if let Some(obj) = entry.as_object_mut() {
                    obj.insert("size".into(), Value::from(new_bytes.len() as u64));
                    obj.insert("integrity".into(), serde_json::to_value(integrity)?);
                }
                new_bytes.clone()
            } else {
                src_data[start..end].to_vec()
            };

            if let Some(obj) = entry.as_object_mut() {
                obj.insert("offset".into(), Value::String(current_offset.to_string()));
            }
            *current_offset += chunk.len();
            body_chunks.push(chunk);
        }
        Ok(())
    }

    rewrite_node(
        &mut header,
        "",
        false,
        &parsed.data,
        parsed.payload_start,
        replacements,
        &mut body_chunks,
        &mut current_offset,
        &mut modified_count,
    )?;

    let new_header_json = serde_json::to_string(&header)?;
    let header_sha256 = sha256_hex(new_header_json.as_bytes());
    let header_buf = encode_asar_header(&new_header_json);

    let total_len = header_buf.len() + current_offset;
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(&header_buf);
    for chunk in body_chunks {
        out.extend_from_slice(&chunk);
    }

    // Self-verify candidate before returning.
    let _ = parse_asar_bytes(out.clone())?;
    Ok((out, header_sha256, modified_count))
}

/// Build a tiny synthetic ASAR archive in memory (useful for unit tests and fixtures).
pub fn build_asar_from_files(files: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
    let mut root_files = Map::new();
    let mut body = Vec::new();
    let mut offset = 0usize;

    for (name, bytes) in files {
        validate_entry_name(name)?;
        let integrity = compute_file_integrity(bytes);
        let mut entry = Map::new();
        entry.insert("size".into(), Value::from(bytes.len() as u64));
        entry.insert("offset".into(), Value::String(offset.to_string()));
        entry.insert("integrity".into(), serde_json::to_value(integrity)?);
        root_files.insert(name.clone(), Value::Object(entry));
        body.extend_from_slice(bytes);
        offset += bytes.len();
    }

    let mut root = Map::new();
    root.insert("files".into(), Value::Object(root_files));
    let header_json = serde_json::to_string(&Value::Object(root))?;
    let mut out = encode_asar_header(&header_json);
    out.extend_from_slice(&body);
    Ok(out)
}

/// Locate Electron's embedded ASAR integrity JSON marker in an executable image
/// and overwrite the 64-byte lowercase hex SHA-256 hash in place without changing file size.
pub fn sync_embedded_asar_hash_bytes(
    exe_bytes: &mut [u8],
    asar_filename: &str,
    new_header_sha256: &str,
) -> Result<bool> {
    if new_header_sha256.len() != 64 || !new_header_sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(AsarError::InvalidArchive(
            "expected 64-character hex SHA-256 string".into(),
        ));
    }
    let markers = [
        format!(r#"{{"file":"resources\\{asar_filename}","alg":"SHA256","value":""#),
        format!(r#"{{"file":"resources\/{asar_filename}","alg":"SHA256","value":""#),
        format!(r#"{{"file":"resources/{asar_filename}","alg":"SHA256","value":""#),
    ];

    for marker in &markers {
        let needle = marker.as_bytes();
        if let Some(pos) = exe_bytes.windows(needle.len()).position(|w| w == needle) {
            let hash_start = pos + needle.len();
            let hash_end = hash_start + 64;
            if hash_end > exe_bytes.len() {
                return Err(AsarError::InvalidArchive(
                    "integrity hash slot truncated at EOF".into(),
                ));
            }
            let current = &exe_bytes[hash_start..hash_end];
            if current == new_header_sha256.as_bytes() {
                return Ok(false);
            }
            exe_bytes[hash_start..hash_end].copy_from_slice(new_header_sha256.as_bytes());
            return Ok(true);
        }
    }

    Err(AsarError::IntegrityMarkerNotFound(asar_filename.to_string()))
}

pub fn default_backup_path(target: &Path) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(".cca.bak");
    PathBuf::from(os)
}

/// Create an immutable `.cca.bak` backup if one does not already exist, returning an AuditRecord.
pub fn ensure_original_backup(app: &str, target: &Path) -> Result<AuditRecord> {
    let backup = default_backup_path(target);
    let before_sha = file_sha256_hex(target)?;
    if !backup.exists() {
        fs::copy(target, &backup)?;
    }
    Ok(AuditRecord {
        timestamp: Utc::now().to_rfc3339(),
        app: app.to_string(),
        action: "backup".to_string(),
        target_path: target.display().to_string(),
        before_sha256: Some(before_sha.clone()),
        after_sha256: Some(before_sha),
        backup_path: Some(backup.display().to_string()),
        note: "保留原始未修改备份，用于随时一键还原".to_string(),
    })
}

/// Restore original file from `.cca.bak` backup and emit a verifiable AuditRecord.
pub fn restore_original_backup(app: &str, target: &Path) -> Result<AuditRecord> {
    let backup = default_backup_path(target);
    if !backup.exists() {
        return Err(AsarError::MissingBackup(backup.display().to_string()));
    }
    let before_sha = if target.exists() {
        Some(file_sha256_hex(target)?)
    } else {
        None
    };
    fs::copy(&backup, target)?;
    let after_sha = file_sha256_hex(target)?;
    Ok(AuditRecord {
        timestamp: Utc::now().to_rfc3339(),
        app: app.to_string(),
        action: "restore".to_string(),
        target_path: target.display().to_string(),
        before_sha256: before_sha,
        after_sha256: Some(after_sha),
        backup_path: Some(backup.display().to_string()),
        note: "已从原始备份无损还原文件".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_patch_asar_updates_content_offsets_and_integrity() {
        let mut files = BTreeMap::new();
        files.insert("a.js".to_string(), b"console.log('hello');".to_vec());
        files.insert("b.js".to_string(), b"const x = 1;".to_vec());

        let archive = build_asar_from_files(&files).expect("build asar");
        let parsed = parse_asar_bytes(archive.clone()).expect("parse asar");
        assert_eq!(parsed.read_entry_bytes("a.js").unwrap(), b"console.log('hello');");
        assert_eq!(parsed.read_entry_bytes("b.js").unwrap(), b"const x = 1;");

        let mut replacements = HashMap::new();
        replacements.insert(
            "a.js".to_string(),
            b"console.log('\xe4\xbd\xa0\xe5\xa5\xbd\xe4\xb8\x96\xe7\x95\x8c');".to_vec(),
        );
        let (patched_bytes, new_header_sha, count) =
            patch_asar_bytes(archive, &replacements).expect("patch asar");
        assert_eq!(count, 1);
        assert_eq!(new_header_sha.len(), 64);

        let reparsed = parse_asar_bytes(patched_bytes).expect("reparse patched asar");
        assert_eq!(reparsed.header_sha256(), new_header_sha);
        assert_eq!(
            reparsed.read_entry_bytes("a.js").unwrap(),
            b"console.log('\xe4\xbd\xa0\xe5\xa5\xbd\xe4\xb8\x96\xe7\x95\x8c');"
        );
        assert_eq!(reparsed.read_entry_bytes("b.js").unwrap(), b"const x = 1;");
    }

    #[test]
    fn sync_embedded_asar_hash_preserves_binary_length() {
        let old_hash = "0".repeat(64);
        let new_hash = "a".repeat(64);
        let payload = format!(
            r#"PREFIX{{"file":"resources\\app.asar","alg":"SHA256","value":"{old_hash}"}}SUFFIX"#
        );
        let mut exe = payload.into_bytes();
        let orig_len = exe.len();

        let changed = sync_embedded_asar_hash_bytes(&mut exe, "app.asar", &new_hash).unwrap();
        assert!(changed);
        assert_eq!(exe.len(), orig_len);
        assert!(String::from_utf8(exe.clone()).unwrap().contains(&new_hash));

        let changed_again = sync_embedded_asar_hash_bytes(&mut exe, "app.asar", &new_hash).unwrap();
        assert!(!changed_again);
    }
}
