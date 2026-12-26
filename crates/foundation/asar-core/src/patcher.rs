//! Nested-tree ASAR archive patcher supporting both in-place replacements and new file insertions,
//! while preserving `unpacked` files, symlinks, and recalculating 4 MiB SHA-256 block integrity.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

use serde_json::{Map, Value};
use tx_engine::hash::Sha256Hasher;

use crate::parser::{
    compute_file_integrity, copy_hashed, encode_asar_header, parse_asar_bytes, sha256_hex,
    split_relative_path, validate_entry_name, AsarEntryMeta, AsarError, AsarFileIntegrity,
    ParsedAsar, Result, ASAR_BLOCK_SIZE,
};

#[derive(Debug, Clone)]
pub struct AsarPayload(PayloadSource);

/// A planner may submit bytes. The owner of the operation chooses where they
/// live and retains exclusive control over any filesystem destination.
pub type ReplacementSink<'a> = dyn Fn(Vec<u8>) -> Result<AsarPayload> + 'a;

pub fn memory_replacement(bytes: Vec<u8>) -> Result<AsarPayload> {
    Ok(AsarPayload(PayloadSource::Bytes(Arc::new(bytes))))
}

pub fn spooled_replacements(dir: &Path) -> impl Fn(Vec<u8>) -> Result<AsarPayload> + '_ {
    move |bytes| AsarPayload::spooled(bytes, dir)
}

#[derive(Debug, Clone)]
enum PayloadSource {
    Bytes(Arc<Vec<u8>>),
    File {
        path: PathBuf,
        size: usize,
        integrity: AsarFileIntegrity,
        _owner: Option<Arc<SpoolFile>>,
    },
}

#[derive(Debug)]
struct SpoolFile(PathBuf);
impl Drop for SpoolFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl AsarPayload {
    fn file(path: PathBuf) -> Result<Self> {
        let mut file = File::open(&path)?;
        let mut blocks = Vec::new();
        let (size, hash) = copy_hashed(&mut file, &mut io::sink(), ASAR_BLOCK_SIZE, |hash| {
            blocks.push(hash);
            Ok(())
        })?;
        let size = usize::try_from(size)
            .map_err(|_| AsarError::InvalidArchive("replacement too large".into()))?;
        let integrity = AsarFileIntegrity {
            algorithm: "SHA256".into(),
            hash,
            block_size: ASAR_BLOCK_SIZE,
            blocks,
        };
        Ok(Self(PayloadSource::File {
            path,
            size,
            integrity,
            _owner: None,
        }))
    }

    fn spooled(bytes: Vec<u8>, dir: &Path) -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let (path, mut file) = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!(".asar-payload-{}-{id}", std::process::id()));
            match File::create_new(&path) {
                Ok(file) => break (path, file),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err.into()),
            }
        };
        let owner = Arc::new(SpoolFile(path.clone()));
        file.write_all(&bytes)?;
        Ok(Self(PayloadSource::File {
            path,
            size: bytes.len(),
            integrity: compute_file_integrity(&bytes),
            _owner: Some(owner),
        }))
    }

    fn metadata(&self) -> (usize, AsarFileIntegrity) {
        match &self.0 {
            PayloadSource::Bytes(bytes) => (bytes.len(), compute_file_integrity(bytes)),
            PayloadSource::File {
                size, integrity, ..
            } => (*size, integrity.clone()),
        }
    }

    pub(crate) fn copy_to(&self, out: &mut dyn Write) -> Result<()> {
        match &self.0 {
            PayloadSource::Bytes(bytes) => out.write_all(bytes)?,
            PayloadSource::File {
                path,
                size,
                integrity,
                ..
            } => {
                let file = File::open(path)?;
                if file.metadata()?.len() != *size as u64 {
                    return Err(AsarError::ValidationFailed(format!(
                        "replacement size changed: {}",
                        path.display()
                    )));
                }
                let mut hashed = HashWriter::new(out);
                let len = io::copy(
                    &mut file.take((*size as u64).saturating_add(1)),
                    &mut hashed,
                )?;
                if len != *size as u64 || hashed.finish() != integrity.hash {
                    return Err(AsarError::ValidationFailed(format!(
                        "replacement changed: {}",
                        path.display()
                    )));
                }
            }
        }
        Ok(())
    }

    pub fn read_bytes(&self) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.copy_to(&mut bytes)?;
        Ok(bytes)
    }
}

#[derive(Debug, Default, Clone)]
pub struct AsarPatchSpec {
    pub source_header_sha256: Option<String>,
    /// A rule selected by whole-file digest can only be applied to that exact input.
    pub source_archive_sha256: Option<String>,
    pub replacements: HashMap<String, AsarPayload>,
    pub insertions: BTreeMap<String, AsarPayload>,
}

impl AsarPatchSpec {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn for_archive(archive: &ParsedAsar) -> Self {
        Self {
            source_header_sha256: archive.file_header_identity(),
            ..Self::default()
        }
    }
    pub fn replace(&mut self, path: impl Into<String>, bytes: Vec<u8>) -> &mut Self {
        self.replacements.insert(
            path.into(),
            AsarPayload(PayloadSource::Bytes(Arc::new(bytes))),
        );
        self
    }
    pub fn insert(&mut self, path: impl Into<String>, bytes: Vec<u8>) -> &mut Self {
        self.insertions.insert(
            path.into(),
            AsarPayload(PayloadSource::Bytes(Arc::new(bytes))),
        );
        self
    }
    pub fn replace_file(&mut self, path: impl Into<String>, file: PathBuf) -> Result<&mut Self> {
        self.replacements
            .insert(path.into(), AsarPayload::file(file)?);
        Ok(self)
    }
    pub fn insert_file(&mut self, path: impl Into<String>, file: PathBuf) -> Result<&mut Self> {
        self.insertions
            .insert(path.into(), AsarPayload::file(file)?);
        Ok(self)
    }
    pub fn replace_output(
        &mut self,
        path: impl Into<String>,
        bytes: Vec<u8>,
        sink: &ReplacementSink<'_>,
    ) -> Result<()> {
        self.replacements.insert(path.into(), sink(bytes)?);
        Ok(())
    }
    pub fn insert_output(
        &mut self,
        path: impl Into<String>,
        bytes: Vec<u8>,
        sink: &ReplacementSink<'_>,
    ) -> Result<()> {
        self.insertions.insert(path.into(), sink(bytes)?);
        Ok(())
    }
    /// Verify the reviewed input even when an empty plan needs no repacking.
    pub fn verify_source(&self, source: &ParsedAsar) -> Result<()> {
        source.verify_header_snapshot()?;
        if self
            .source_header_sha256
            .as_ref()
            .is_some_and(|expected| !expected.eq_ignore_ascii_case(&source.header_sha256()))
        {
            return Err(AsarError::ValidationFailed(
                "ASAR header changed since planning".into(),
            ));
        }
        if let Some(expected) = &self.source_archive_sha256 {
            if !expected.eq_ignore_ascii_case(&source.archive_sha256()?) {
                return Err(AsarError::ValidationFailed(
                    "ASAR digest changed since planning".into(),
                ));
            }
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.replacements.is_empty() && self.insertions.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct StagedAsarOutcome {
    pub header_sha256: String,
    pub archive_sha256: String,
    pub replaced_count: usize,
    pub inserted_count: usize,
}

#[derive(Debug, Clone)]
pub struct AsarPatchOutcome {
    pub bytes: Vec<u8>,
    pub header_sha256: String,
    pub archive_sha256: String,
    pub replaced_count: usize,
    pub inserted_count: usize,
}

struct HashWriter<W> {
    inner: W,
    hash: Sha256Hasher,
}
impl<W: Write> HashWriter<W> {
    fn new(inner: W) -> Self {
        Self {
            inner,
            hash: Sha256Hasher::default(),
        }
    }
    fn finish(self) -> String {
        self.hash.finish()
    }
}
impl<W: Write> Write for HashWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(bytes)?;
        self.hash.update(&bytes[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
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

fn node_mut<'a>(root: &'a mut Value, path: &str) -> Option<&'a mut Value> {
    let mut node = root;
    for name in path.split('/') {
        node = node.get_mut("files")?.get_mut(name)?;
    }
    Some(node)
}

enum BodyPart<'a> {
    Unchanged(&'a AsarEntryMeta),
    Changed(&'a AsarEntryMeta, &'a AsarPayload),
    Inserted(&'a AsarPayload),
}

struct Layout<'a> {
    tree: Value,
    json: String,
    body_len: usize,
    parts: Vec<BodyPart<'a>>,
    replaced_count: usize,
    inserted_count: usize,
}

fn layout<'a>(source: &'a ParsedAsar, spec: &'a AsarPatchSpec) -> Result<Layout<'a>> {
    spec.verify_source(source)?;
    let mut header = source.header.clone();
    for path in spec.replacements.keys() {
        split_relative_path(path)?;
        if spec.insertions.contains_key(path) {
            return Err(AsarError::ValidationFailed(format!(
                "conflicting writes for {path}"
            )));
        }
        let node =
            node_mut(&mut header, path).ok_or_else(|| AsarError::EntryNotFound(path.clone()))?;
        if node.get("files").is_some() {
            return Err(AsarError::ValidationFailed(format!(
                "cannot replace directory {path}"
            )));
        }
    }
    for path in spec.insertions.keys() {
        split_relative_path(path)?;
    }
    let mut offset = 0usize;
    let mut parts = Vec::with_capacity(source.entries().len() + spec.insertions.len());
    let mut replaced_count = 0;
    let mut inserted_count = 0;
    for entry in source.entries() {
        let path = &entry.relative_path;
        let replacement = spec
            .replacements
            .get(path)
            .or_else(|| spec.insertions.get(path));
        if entry.offset.is_none() {
            if replacement.is_some() {
                return Err(AsarError::ValidationFailed(format!(
                    "cannot replace external or linked entry {path}"
                )));
            }
            continue;
        }
        let node =
            node_mut(&mut header, path).ok_or_else(|| AsarError::EntryNotFound(path.clone()))?;
        node["offset"] = Value::String(offset.to_string());
        let size = if let Some(payload) = replacement {
            let (size, integrity) = payload.metadata();
            node["size"] = Value::from(size as u64);
            node["integrity"] = serde_json::to_value(integrity)?;
            parts.push(BodyPart::Changed(entry, payload));
            replaced_count += 1;
            size
        } else {
            parts.push(BodyPart::Unchanged(entry));
            entry.size
        };
        offset = offset
            .checked_add(size)
            .ok_or_else(|| AsarError::InvalidArchive("body too large".into()))?;
    }

    for (path, payload) in &spec.insertions {
        if source.entry(path).is_some() {
            continue;
        }
        let (size, integrity) = payload.metadata();
        insert_tree_entry(
            &mut header,
            &split_relative_path(path)?,
            size,
            offset,
            serde_json::to_value(integrity)?,
        )?;
        parts.push(BodyPart::Inserted(payload));
        offset = offset
            .checked_add(size)
            .ok_or_else(|| AsarError::InvalidArchive("body too large".into()))?;
        inserted_count += 1;
    }
    let json = serde_json::to_string(&header)?;
    if json.len() > (u32::MAX as usize).saturating_sub(11) {
        return Err(AsarError::InvalidArchive(
            "header exceeds pickle size".into(),
        ));
    }
    Ok(Layout {
        tree: header,
        json,
        body_len: offset,
        parts,
        replaced_count,
        inserted_count,
    })
}

pub(crate) fn planned_header(
    source: &ParsedAsar,
    spec: &AsarPatchSpec,
) -> Result<(usize, String, Value)> {
    let plan = layout(source, spec)?;
    Ok((plan.body_len, plan.json, plan.tree))
}

pub(crate) fn repack(
    source: &ParsedAsar,
    spec: &AsarPatchSpec,
    writer: &mut dyn Write,
) -> Result<StagedAsarOutcome> {
    let Layout {
        json,
        parts,
        replaced_count,
        inserted_count,
        ..
    } = layout(source, spec)?;
    let header_sha256 = sha256_hex(json.as_bytes());
    let mut output = HashWriter::new(writer);
    output.write_all(&encode_asar_header(&json))?;
    for part in parts {
        match part {
            BodyPart::Unchanged(entry) => source.copy_for_repack(entry, &mut output)?,
            BodyPart::Changed(entry, payload) => {
                source.copy_for_repack(entry, &mut io::sink())?;
                payload.copy_to(&mut output)?;
            }
            BodyPart::Inserted(payload) => payload.copy_to(&mut output)?,
        }
    }
    output.flush()?;
    source.verify_header_snapshot()?;
    Ok(StagedAsarOutcome {
        header_sha256,
        archive_sha256: output.finish(),
        replaced_count,
        inserted_count,
    })
}

/// Create a complete staged archive at a new path. Failed builds never replace an
/// existing destination. Every source entry (including unchanged files) is checked
/// against the pinned header while streaming. Re-read the synced result before handoff.
pub fn patch_asar_to_staged_file(
    source: &ParsedAsar,
    spec: &AsarPatchSpec,
    destination: &Path,
) -> Result<StagedAsarOutcome> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(destination)?;
    let result = (|| {
        let outcome = repack(source, spec, &mut file)?;
        file.sync_all()?;
        if crate::file_sha256_hex(destination)? != outcome.archive_sha256 {
            return Err(AsarError::ValidationFailed(
                "staged ASAR digest mismatch".into(),
            ));
        }
        Ok(outcome)
    })();
    drop(file);
    if result.is_err() {
        let _ = fs::remove_file(destination);
    }
    result
}

pub fn patch_asar_with_spec(
    source_bytes: Vec<u8>,
    spec: &AsarPatchSpec,
) -> Result<AsarPatchOutcome> {
    let source = parse_asar_bytes(source_bytes)?;
    let mut bytes = Vec::new();
    let result = repack(&source, spec, &mut bytes)?;
    Ok(AsarPatchOutcome {
        bytes,
        header_sha256: result.header_sha256,
        archive_sha256: result.archive_sha256,
        replaced_count: result.replaced_count,
        inserted_count: result.inserted_count,
    })
}

/// Backward-compatible helper for simple replacement-only ASAR patching.
pub fn patch_asar_bytes(
    source_bytes: Vec<u8>,
    replacements: &HashMap<String, Vec<u8>>,
) -> Result<(Vec<u8>, String, usize)> {
    let mut spec = AsarPatchSpec::new();
    for (path, bytes) in replacements {
        spec.replace(path, bytes.clone());
    }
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
