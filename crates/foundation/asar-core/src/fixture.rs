//! Synthetic Electron ASAR & executable fixture builder for zero-host-mutation unit
//! and regression tests across all workspace crates.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde_json::{Map, Value};

use crate::parser::{
    compute_file_integrity, encode_asar_header, file_sha256_hex, sha256_hex, split_relative_path,
    unpacked_sidecar_dir, AsarError, Result,
};

#[derive(Debug, Clone)]
enum FixtureEntry {
    Embedded(Vec<u8>),
    Unpacked(Vec<u8>),
    Symlink(String),
}

/// Tree-aware synthetic ASAR archive builder supporting nested directories,
/// `package.json` version metadata, `unpacked` external sidecar files, and symlinks (`link`).
#[derive(Debug, Default, Clone)]
pub struct AsarFixtureBuilder {
    entries: BTreeMap<String, FixtureEntry>,
}

impl AsarFixtureBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_package_version(&mut self, name: &str, version: &str) -> &mut Self {
        let pkg = serde_json::json!({ "name": name, "version": version }).to_string();
        self.add_text("package.json", pkg)
    }

    pub fn add_file(&mut self, relative_path: impl Into<String>, bytes: Vec<u8>) -> &mut Self {
        self.entries
            .insert(relative_path.into(), FixtureEntry::Embedded(bytes));
        self
    }

    pub fn add_text(
        &mut self,
        relative_path: impl Into<String>,
        text: impl AsRef<str>,
    ) -> &mut Self {
        self.add_file(relative_path, text.as_ref().as_bytes().to_vec())
    }

    pub fn add_unpacked_file(
        &mut self,
        relative_path: impl Into<String>,
        bytes: Vec<u8>,
    ) -> &mut Self {
        self.entries
            .insert(relative_path.into(), FixtureEntry::Unpacked(bytes));
        self
    }

    pub fn add_symlink(
        &mut self,
        relative_path: impl Into<String>,
        link_target: impl Into<String>,
    ) -> &mut Self {
        self.entries.insert(
            relative_path.into(),
            FixtureEntry::Symlink(link_target.into()),
        );
        self
    }

    /// Build the binary ASAR bytes and return `(archive_bytes, header_sha256)`.
    pub fn build_bytes(&self) -> Result<(Vec<u8>, String)> {
        let mut root = Value::Object({
            let mut m = Map::new();
            m.insert("files".into(), Value::Object(Map::new()));
            m
        });
        let mut body = Vec::new();
        let mut offset = 0usize;

        for (rel, item) in &self.entries {
            let segments = split_relative_path(rel)?;
            let mut cursor = &mut root;
            for dir in &segments[..segments.len() - 1] {
                let files = cursor
                    .get_mut("files")
                    .and_then(Value::as_object_mut)
                    .ok_or_else(|| AsarError::InvalidArchive("fixture dir missing files".into()))?;
                if !files.contains_key(dir) {
                    let mut d = Map::new();
                    d.insert("files".into(), Value::Object(Map::new()));
                    files.insert(dir.clone(), Value::Object(d));
                }
                cursor = files.get_mut(dir).unwrap();
            }

            let leaf_name = segments.last().unwrap().clone();
            let files = cursor
                .get_mut("files")
                .and_then(Value::as_object_mut)
                .ok_or_else(|| AsarError::InvalidArchive("fixture parent missing files".into()))?;

            let mut leaf = Map::new();
            match item {
                FixtureEntry::Embedded(bytes) => {
                    let integrity = compute_file_integrity(bytes);
                    leaf.insert("size".into(), Value::from(bytes.len() as u64));
                    leaf.insert("offset".into(), Value::String(offset.to_string()));
                    leaf.insert("integrity".into(), serde_json::to_value(integrity)?);
                    body.extend_from_slice(bytes);
                    offset += bytes.len();
                }
                FixtureEntry::Unpacked(bytes) => {
                    leaf.insert("size".into(), Value::from(bytes.len() as u64));
                    leaf.insert("unpacked".into(), Value::Bool(true));
                }
                FixtureEntry::Symlink(target) => {
                    leaf.insert("link".into(), Value::String(target.clone()));
                }
            }
            files.insert(leaf_name, Value::Object(leaf));
        }

        let header_json = serde_json::to_string(&root)?;
        let header_sha256 = sha256_hex(header_json.as_bytes());
        let mut out = encode_asar_header(&header_json);
        out.extend_from_slice(&body);
        Ok((out, header_sha256))
    }

    /// Write the synthetic ASAR archive to `asar_path` AND materialize any `unpacked` entries
    /// under `<asar_path>.unpacked/...`. Returns `header_sha256`.
    pub fn write_to_disk(&self, asar_path: &Path) -> Result<String> {
        if let Some(parent) = asar_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let (bytes, header_sha256) = self.build_bytes()?;
        fs::write(asar_path, bytes)?;

        let sidecar = unpacked_sidecar_dir(asar_path);
        for (rel, item) in &self.entries {
            if let FixtureEntry::Unpacked(content) = item {
                let mut target = sidecar.clone();
                for seg in rel.split('/') {
                    target.push(seg);
                }
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(target, content)?;
            }
        }
        Ok(header_sha256)
    }
}

/// Build a synthetic Windows Electron executable image embedding one or more
/// `ElectronAsarIntegrity` 64-byte SHA-256 slots (`(asar_filename, header_sha256)`).
pub fn build_synthetic_electron_exe(slots: &[(&str, &str)]) -> Vec<u8> {
    let mut out = Vec::from(&b"MZ\x90\x00SYNTHETIC_ELECTRON_PE_HEADER"[..]);
    for (idx, (filename, hash)) in slots.iter().enumerate() {
        out.extend_from_slice(format!("__PAD_{idx}__").as_bytes());
        out.extend_from_slice(
            format!(r#"{{"file":"resources\\{filename}","alg":"SHA256","value":"{hash}"}}"#)
                .as_bytes(),
        );
    }
    out.extend_from_slice(b"__SYNTHETIC_PE_TRAILER__");
    out
}

/// Non-runnable PE32+ fixture carrying the host CPU and the same Electron
/// resource markers. It is never signed or executed by a test.
pub fn build_synthetic_host_pe(slots: &[(&str, &str)]) -> Vec<u8> {
    let mut bytes = vec![0u8; 512];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[60..64].copy_from_slice(&128u32.to_le_bytes());
    bytes[128..132].copy_from_slice(b"PE\0\0");
    let cpu: u16 = if cfg!(target_arch = "aarch64") {
        0xaa64
    } else {
        0x8664
    };
    bytes[132..134].copy_from_slice(&cpu.to_le_bytes());
    bytes[134..136].copy_from_slice(&1u16.to_le_bytes());
    bytes[148..150].copy_from_slice(&112u16.to_le_bytes());
    bytes[152..154].copy_from_slice(&0x20bu16.to_le_bytes());
    bytes[212..216].copy_from_slice(&512u32.to_le_bytes());
    bytes.extend_from_slice(&build_synthetic_electron_exe(slots));
    bytes
}

/// Build a synthetic binary (`bplist00`) macOS `Info.plist` containing `CFBundleIdentifier` and
/// `ElectronAsarIntegrity` SHA-256 entries for deterministic cross-platform `.app` bundle tests.
pub fn build_binary_info_plist(bundle_id: &str, integrity_pairs: &[(&str, &str)]) -> Vec<u8> {
    let mut integrity_dict = plist::Dictionary::new();
    for (rel, hash) in integrity_pairs {
        let entry = plist::Dictionary::from_iter([
            ("algorithm", plist::Value::String("SHA256".into())),
            ("hash", plist::Value::String((*hash).to_string())),
        ]);
        integrity_dict.insert((*rel).to_string(), plist::Value::Dictionary(entry));
    }
    let root = plist::Dictionary::from_iter([
        (
            "CFBundleIdentifier",
            plist::Value::String(bundle_id.to_string()),
        ),
        (
            "ElectronAsarIntegrity",
            plist::Value::Dictionary(integrity_dict),
        ),
    ]);
    let mut out = Vec::new();
    plist::Value::Dictionary(root)
        .to_writer_binary(&mut out)
        .expect("encode synthetic binary Info.plist");
    out
}

/// Recursively compute SHA-256 hashes of every file under `root` for byte-exact golden assertions.
pub fn snapshot_dir_sha256(
    root: &Path,
    ignore_cca_sidecars: bool,
) -> Result<BTreeMap<String, String>> {
    fn walk(
        base: &Path,
        dir: &Path,
        ignore_cca_sidecars: bool,
        out: &mut BTreeMap<String, String>,
    ) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                walk(base, &path, ignore_cca_sidecars, out)?;
            } else if path.is_file() {
                let rel = path
                    .strip_prefix(base)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                if ignore_cca_sidecars
                    && (rel.ends_with(".cca.bak")
                        || rel.ends_with(".cca.meta.json")
                        || rel.contains(".cca."))
                {
                    continue;
                }
                out.insert(rel, file_sha256_hex(&path)?);
            }
        }
        Ok(())
    }

    let mut map = BTreeMap::new();
    if root.exists() {
        walk(root, root, ignore_cca_sidecars, &mut map)?;
    }
    Ok(map)
}
