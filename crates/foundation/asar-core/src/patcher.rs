//! Nested-tree ASAR archive patcher supporting both in-place replacements and new file insertions,
//! while preserving `unpacked` files, symlinks, and recalculating 4 MiB SHA-256 block integrity.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{Map, Value};

use crate::parser::{
    compute_file_integrity, encode_asar_header, parse_asar_bytes, sha256_hex, split_relative_path,
    validate_entry_name, AsarError, Result,
};

#[derive(Debug, Default, Clone)]
pub struct AsarPatchSpec {
    /// Replace bytes of existing embedded entries (relative POSIX path, e.g. `dist/preload.js`).
    pub replacements: HashMap<String, Vec<u8>>,
    /// Insert new embedded entries (or overwrite if already present), creating intermediate directories.
    pub insertions: BTreeMap<String, Vec<u8>>,
}

impl AsarPatchSpec {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn replace(&mut self, relative_path: impl Into<String>, bytes: Vec<u8>) -> &mut Self {
        self.replacements.insert(relative_path.into(), bytes);
        self
    }

    pub fn insert(&mut self, relative_path: impl Into<String>, bytes: Vec<u8>) -> &mut Self {
        self.insertions.insert(relative_path.into(), bytes);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.replacements.is_empty() && self.insertions.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct AsarPatchOutcome {
    pub bytes: Vec<u8>,
    pub header_sha256: String,
    pub archive_sha256: String,
    pub replaced_count: usize,
    pub inserted_count: usize,
}

fn insert_tree_entry(
    root: &mut Value,
    segments: &[String],
    size: usize,
    offset: usize,
    integrity: Value,
) -> Result<()> {
    let mut current = root;
    for dir in &segments[..segments.len() - 1] {
        let files_map = current
            .get_mut("files")
            .and_then(Value::as_object_mut)
            .ok_or_else(|| {
                AsarError::InvalidArchive("directory node missing 'files' map".into())
            })?;

        if !files_map.contains_key(dir) {
            let mut new_dir = Map::new();
            new_dir.insert("files".into(), Value::Object(Map::new()));
            files_map.insert(dir.clone(), Value::Object(new_dir));
        }

        let next = files_map
            .get_mut(dir)
            .ok_or_else(|| AsarError::InvalidArchive(format!("missing dir {dir}")))?;
        if next.get("files").is_none() {
            return Err(AsarError::InvalidArchive(format!(
                "cannot insert under non-directory entry '{dir}'"
            )));
        }
        if next.get("unpacked").and_then(Value::as_bool) == Some(true) {
            return Err(AsarError::ValidationFailed(format!(
                "cannot insert an embedded file under unpacked directory {dir}"
            )));
        }
        current = next;
    }

    let filename = segments
        .last()
        .ok_or_else(|| AsarError::UnsafePath("empty insertion path".into()))?;
    let files_map = current
        .get_mut("files")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| AsarError::InvalidArchive("parent directory missing 'files' map".into()))?;

    if files_map.contains_key(filename) {
        return Err(AsarError::ValidationFailed(format!(
            "insertion conflicts with existing entry {}",
            segments.join("/")
        )));
    }
    let mut leaf = Map::new();
    leaf.insert("size".into(), Value::from(size as u64));
    leaf.insert("offset".into(), Value::String(offset.to_string()));
    leaf.insert("integrity".into(), integrity);
    files_map.insert(filename.clone(), Value::Object(leaf));
    Ok(())
}

/// Rebuild an ASAR archive applying replacements and new file insertions.
/// Preserves all `unpacked` entries, symlinks, and directory structure while
/// recalculating offsets, 4 MiB SHA-256 block integrity, and self-verifying the result.
pub fn patch_asar_with_spec(
    source_bytes: Vec<u8>,
    spec: &AsarPatchSpec,
) -> Result<AsarPatchOutcome> {
    for path in spec.replacements.keys() {
        if spec.insertions.contains_key(path) {
            return Err(AsarError::ValidationFailed(format!(
                "conflicting insertion and replacement for {path}"
            )));
        }
        let _ = split_relative_path(path)?;
    }
    for path in spec.insertions.keys() {
        let _ = split_relative_path(path)?;
    }

    let parsed = parse_asar_bytes(source_bytes)?;
    let mut header = parsed.header.clone();
    let mut body_chunks: Vec<Vec<u8>> = Vec::new();
    let mut current_offset: usize = 0;
    let mut replaced_count: usize = 0;
    let mut inserted_count: usize = 0;
    let mut matched_replacements: HashSet<String> = HashSet::new();
    let mut handled_insertions: HashSet<String> = HashSet::new();

    #[allow(clippy::too_many_arguments)]
    fn rewrite_node(
        node: &mut Value,
        prefix: &str,
        inherited_unpacked: bool,
        src_data: &[u8],
        payload_start: usize,
        spec: &AsarPatchSpec,
        matched_replacements: &mut HashSet<String>,
        handled_insertions: &mut HashSet<String>,
        body_chunks: &mut Vec<Vec<u8>>,
        current_offset: &mut usize,
        replaced_count: &mut usize,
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
                if spec.replacements.contains_key(&relative) {
                    return Err(AsarError::ValidationFailed(format!(
                        "cannot replace directory ASAR entry: {relative}"
                    )));
                }
                rewrite_node(
                    entry,
                    &relative,
                    unpacked,
                    src_data,
                    payload_start,
                    spec,
                    matched_replacements,
                    handled_insertions,
                    body_chunks,
                    current_offset,
                    replaced_count,
                )?;
                continue;
            }
            if entry.get("link").is_some() || unpacked {
                if spec.replacements.contains_key(&relative) {
                    return Err(AsarError::ValidationFailed(format!(
                        "cannot replace non-embedded ASAR entry (symlink or unpacked): {relative}"
                    )));
                }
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
                _ => {
                    return Err(AsarError::InvalidArchive(format!(
                        "missing offset: {relative}"
                    )))
                }
            };
            let original =
                crate::parser::archive_slice(src_data, payload_start, orig_offset, orig_size)?;

            let override_bytes = if let Some(b) = spec.replacements.get(&relative) {
                matched_replacements.insert(relative.clone());
                Some(b)
            } else if let Some(b) = spec.insertions.get(&relative) {
                handled_insertions.insert(relative.clone());
                Some(b)
            } else {
                None
            };

            let chunk = if let Some(new_bytes) = override_bytes {
                *replaced_count += 1;
                let integrity = compute_file_integrity(new_bytes);
                if let Some(obj) = entry.as_object_mut() {
                    obj.insert("size".into(), Value::from(new_bytes.len() as u64));
                    obj.insert("integrity".into(), serde_json::to_value(integrity)?);
                }
                new_bytes.clone()
            } else {
                original.to_vec()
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
        spec,
        &mut matched_replacements,
        &mut handled_insertions,
        &mut body_chunks,
        &mut current_offset,
        &mut replaced_count,
    )?;

    for rel in spec.replacements.keys() {
        if !matched_replacements.contains(rel) {
            return Err(AsarError::EntryNotFound(format!(
                "replacement target not found in ASAR: {rel}"
            )));
        }
    }

    for (relative, new_bytes) in &spec.insertions {
        if handled_insertions.contains(relative) {
            continue;
        }
        let segments = split_relative_path(relative)?;
        let integrity = serde_json::to_value(compute_file_integrity(new_bytes))?;
        insert_tree_entry(
            &mut header,
            &segments,
            new_bytes.len(),
            current_offset,
            integrity,
        )?;
        current_offset += new_bytes.len();
        body_chunks.push(new_bytes.clone());
        inserted_count += 1;
    }

    let new_header_json = serde_json::to_string(&header)?;
    let header_sha256 = sha256_hex(new_header_json.as_bytes());
    let header_buf = encode_asar_header(&new_header_json);

    let total_len = header_buf.len() + current_offset;
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(&header_buf);
    for chunk in body_chunks {
        out.extend_from_slice(&chunk);
    }

    let reparsed = parse_asar_bytes(out.clone())?;
    if reparsed.header_sha256() != header_sha256 {
        return Err(AsarError::ValidationFailed(
            "header SHA-256 mismatch on self-verify".into(),
        ));
    }
    for (rel, expected) in &spec.replacements {
        let actual = reparsed.read_entry_bytes(rel)?;
        if actual != *expected {
            return Err(AsarError::ValidationFailed(format!(
                "replaced payload mismatch for {rel}"
            )));
        }
    }
    for (rel, expected) in &spec.insertions {
        let actual = reparsed.read_entry_bytes(rel)?;
        if actual != *expected {
            return Err(AsarError::ValidationFailed(format!(
                "inserted payload mismatch for {rel}"
            )));
        }
    }

    let archive_sha256 = sha256_hex(&out);
    Ok(AsarPatchOutcome {
        bytes: out,
        header_sha256,
        archive_sha256,
        replaced_count,
        inserted_count,
    })
}

/// Backward-compatible helper for simple replacement-only ASAR patching.
pub fn patch_asar_bytes(
    source_bytes: Vec<u8>,
    replacements: &HashMap<String, Vec<u8>>,
) -> Result<(Vec<u8>, String, usize)> {
    let spec = AsarPatchSpec {
        replacements: replacements.clone(),
        insertions: BTreeMap::new(),
    };
    let outcome = patch_asar_with_spec(source_bytes, &spec)?;
    Ok((outcome.bytes, outcome.header_sha256, outcome.replaced_count))
}

/// Build a flat synthetic ASAR archive in memory (backward-compatible test helper).
pub fn build_asar_from_files(files: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
    let mut builder = crate::fixture::AsarFixtureBuilder::new();
    for (name, bytes) in files {
        validate_entry_name(name)?;
        builder.add_file(name.clone(), bytes.clone());
    }
    let (bytes, _) = builder.build_bytes()?;
    Ok(bytes)
}
