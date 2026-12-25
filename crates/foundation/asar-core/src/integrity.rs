//! Cross-platform Electron ASAR integrity hash inspection and synchronization:
//! - Windows PE executables (`Codex.exe`, `Claude.exe`) in-place 64-byte hex read & replace
//! - macOS `Info.plist` (`ElectronAsarIntegrity`) XML parse, update & canonical SHA-256 digest
//! - macOS `Electron Framework` 66-byte `IntegrityDictionaryDigestSlot` updater matching
//!   Electron's `shell/common/asar/integrity_digest.mm` (`sentinel[32] + used(1) + version(1) + digest[32]`)
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

use crate::parser::{AsarError, Result};

/// Exact 32-byte sentinel from Electron `shell/common/asar/integrity_digest.mm`.
pub const ELECTRON_37_MACOS_SENTINEL: &str = "AGbevlPCksUGKNL8TSn7wGmJEuJsXb2A";

/// Exact byte length of Electron's `IntegrityDictionaryDigestSlot`:
/// `uint8_t sentinel[32]` + `uint8_t used` (1) + `uint8_t version` (1) + `uint8_t digest[32]`.
pub const ELECTRON_MACOS_DIGEST_SLOT_LEN: usize = 66;
const SLOT_OFFSET_USED: usize = 32;
const SLOT_OFFSET_VERSION: usize = 33;
const SLOT_OFFSET_DIGEST_START: usize = 34;
const SLOT_OFFSET_DIGEST_END: usize = 66;
const SUPPORTED_DIGEST_SLOT_VERSION: u8 = 1;

fn validate_sha256_hex(hash: &str) -> Result<()> {
    if !tx_engine::is_sha256_hex(hash) {
        return Err(AsarError::InvalidArchive(
            "expected 64-character hex SHA-256 string".into(),
        ));
    }
    Ok(())
}

mod pe;
pub use pe::{
    read_embedded_asar_hash_bytes, read_embedded_asar_hash_file, sync_embedded_asar_hash_bytes,
    sync_embedded_asar_hash_file,
};

fn utf8_xml(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes).ok().filter(|xml| {
        xml.trim_start_matches('\u{feff}')
            .trim_start()
            .starts_with('<')
    })
}

fn xml_document(xml: &str) -> Result<roxmltree::Document<'_>> {
    roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: true, // Standard Apple Info.plist files declare the property-list DTD.
            ..Default::default()
        },
    )
    .map_err(|e| AsarError::InvalidArchive(format!("invalid XML plist: {e}")))
}

fn xml_text(node: roxmltree::Node<'_, '_>, tag: &str) -> Result<String> {
    if !node.has_tag_name(tag) || node.first_element_child().is_some() {
        return Err(AsarError::InvalidArchive(format!(
            "expected plist {tag} text"
        )));
    }
    Ok(node
        .children()
        .filter(|n| n.is_text())
        .filter_map(|n| n.text())
        .collect())
}

fn xml_dictionary<'a, 'doc>(
    dict: roxmltree::Node<'a, 'doc>,
) -> Result<BTreeMap<String, roxmltree::Node<'a, 'doc>>> {
    if !dict.has_tag_name("dict") {
        return Err(AsarError::InvalidArchive(
            "expected a plist dictionary".into(),
        ));
    }
    let mut children = dict.children().filter(|n| n.is_element());
    let mut entries = BTreeMap::new();
    while let Some(key) = children.next() {
        let key = xml_text(key, "key")?;
        let value = children
            .next()
            .filter(|n| !n.has_tag_name("key"))
            .ok_or_else(|| {
                AsarError::InvalidArchive(format!("missing value for plist key {key}"))
            })?;
        if entries.insert(key, value).is_some() {
            return Err(AsarError::InvalidArchive(
                "duplicate plist dictionary key".into(),
            ));
        }
    }
    Ok(entries)
}

struct XmlHash<'a, 'doc> {
    value: String,
    node: roxmltree::Node<'a, 'doc>,
}

fn xml_root_dictionary<'a, 'doc>(
    doc: &'a roxmltree::Document<'doc>,
) -> Result<BTreeMap<String, roxmltree::Node<'a, 'doc>>> {
    let root = doc.root_element();
    let root_dict = if root.has_tag_name("plist") {
        root.first_element_child()
            .filter(|child| child.next_sibling_element().is_none())
            .ok_or_else(|| {
                AsarError::InvalidArchive("expected a single Info.plist root value".into())
            })?
    } else {
        root
    };
    xml_dictionary(root_dict)
}

fn xml_integrity_hashes<'a, 'doc>(
    doc: &'a roxmltree::Document<'doc>,
) -> Result<Option<BTreeMap<String, XmlHash<'a, 'doc>>>> {
    let root = xml_root_dictionary(doc)?;
    let Some(integrity) = root.get("ElectronAsarIntegrity") else {
        return Ok(None);
    };
    let mut hashes = BTreeMap::new();
    for (name, entry) in xml_dictionary(*integrity)? {
        let fields = xml_dictionary(entry)?;
        let field = |key: &str| {
            fields
                .get(key)
                .copied()
                .ok_or_else(|| AsarError::InvalidArchive(format!("missing {key} for {name}")))
        };
        if xml_text(field("algorithm")?, "string")? != "SHA256" {
            return Err(AsarError::InvalidArchive(format!(
                "unknown digest algorithm for {name}"
            )));
        }
        let node = field("hash")?;
        let value = xml_text(node, "string")?;
        validate_sha256_hex(&value)?;
        hashes.insert(name, XmlHash { value, node });
    }
    Ok(Some(hashes))
}

/// Update an Electron `Info.plist` XML string's `ElectronAsarIntegrity` entry for `asar_rel_path`
/// (e.g. `Resources/app.asar`), preserving surrounding XML untouched.
pub fn sync_macos_plist_asar_hash(
    plist_xml: &str,
    asar_rel_path: &str,
    new_header_sha256: &str,
) -> Result<(String, bool)> {
    validate_sha256_hex(new_header_sha256)?;
    let lower_hash = new_header_sha256.to_ascii_lowercase();

    let doc = xml_document(plist_xml)?;
    let hashes = xml_integrity_hashes(&doc)?
        .ok_or_else(|| AsarError::IntegrityMarkerNotFound("ElectronAsarIntegrity".into()))?;
    let record = hashes
        .get(asar_rel_path)
        .ok_or_else(|| AsarError::IntegrityMarkerNotFound(asar_rel_path.into()))?;
    if record.value.eq_ignore_ascii_case(&lower_hash) {
        return Ok((plist_xml.into(), false));
    }
    let value = record.node;
    let element = value.range();
    let invalid_text = || AsarError::InvalidArchive("invalid plist hash text range".into());
    let end_tag = plist_xml[element.clone()]
        .rfind("</")
        .ok_or_else(invalid_text)?;
    let mut source_end = element.start + end_tag;
    let mut hash_end = lower_hash.len();
    let mut updated = plist_xml.to_owned();
    // Comments and processing instructions split a string into several text nodes.
    // Adjacent CDATA and ordinary text can share one node, whose source range
    // covers only the first token. Its next sibling determines the true end.
    for child in value.children().rev() {
        let start = child.range().start;
        if start < element.start || start > source_end {
            return Err(invalid_text());
        }
        if child.is_text() {
            let count = child.text().unwrap_or_default().len();
            let hash_start = hash_end.checked_sub(count).ok_or_else(invalid_text)?;
            updated.replace_range(start..source_end, &lower_hash[hash_start..hash_end]);
            hash_end = hash_start;
        }
        source_end = start;
    }
    if hash_end != 0 {
        return Err(invalid_text());
    }
    let verified = parse_macos_plist_asar_integrity(&updated)?;
    if verified.len() != hashes.len()
        || hashes.iter().any(|(name, hash)| {
            let expected = if name == asar_rel_path {
                &lower_hash
            } else {
                &hash.value
            };
            verified.get(name).map(|(_, h)| h) != Some(expected)
        })
    {
        return Err(AsarError::ValidationFailed(
            "plist edit did not update the intended integrity dictionary".into(),
        ));
    }
    Ok((updated, true))
}

/// Read `CFBundleIdentifier` from either an XML or binary (`bplist00`) macOS `Info.plist`.
pub fn read_macos_plist_bundle_id(bytes: &[u8]) -> Result<Option<String>> {
    read_macos_plist_string(bytes, "CFBundleIdentifier")
}

fn read_macos_plist_string(bytes: &[u8], key: &str) -> Result<Option<String>> {
    if let Some(xml) = utf8_xml(bytes) {
        let doc = xml_document(xml)?;
        let root = xml_root_dictionary(&doc)?;
        let id = root
            .get(key)
            .filter(|n| n.has_tag_name("string"))
            .map(|n| xml_text(*n, "string"))
            .transpose()?;
        return Ok(id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned));
    }
    let plist = plist::Value::from_reader(std::io::Cursor::new(bytes))
        .map_err(|e| AsarError::InvalidArchive(format!("invalid Info.plist: {e}")))?;
    let dict = plist
        .as_dictionary()
        .ok_or_else(|| AsarError::InvalidArchive("Info.plist must be a dictionary".into()))?;
    Ok(dict
        .get(key)
        .and_then(plist::Value::as_string)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string))
}

fn macos_plist_file_string(path: &std::path::Path, key: &str) -> Option<String> {
    use std::io::Read;

    const MAX_PLIST_BYTES: u64 = 1024 * 1024;
    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_PLIST_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_PLIST_BYTES {
        return None;
    }
    read_macos_plist_string(&bytes, key).ok().flatten()
}

/// Match a bundle identifier from a bounded `Info.plist` read for discovery.
pub fn macos_plist_file_has_bundle_id(path: &std::path::Path, expected: &str) -> bool {
    macos_plist_file_string(path, "CFBundleIdentifier").as_deref() == Some(expected)
}

/// Read the executable name without resolving or launching any executable.
pub fn macos_plist_file_executable(path: &std::path::Path) -> Option<String> {
    macos_plist_file_string(path, "CFBundleExecutable")
}

pub type MacIntegrityEntries = BTreeMap<String, (String, String)>;

/// Update one or more `ElectronAsarIntegrity` SHA-256 entries inside either a binary (`bplist00`)
/// or XML macOS `Info.plist`, preserving the original file encoding and returning both the new
/// plist bytes and the updated integrity dictionary (ready for `Electron Framework` digest sync).
pub fn sync_macos_plist_bytes_asar_integrity(
    bytes: &[u8],
    updates: &BTreeMap<String, String>,
) -> Result<(Vec<u8>, MacIntegrityEntries)> {
    if updates.is_empty() {
        let entries = plist_integrity_entries(bytes)?.unwrap_or_default();
        return Ok((bytes.to_vec(), entries));
    }
    for hash in updates.values() {
        validate_sha256_hex(hash)?;
    }

    if bytes.starts_with(b"bplist") {
        let mut root = plist::Value::from_reader(std::io::Cursor::new(bytes))
            .map_err(|e| AsarError::InvalidArchive(format!("invalid binary Info.plist: {e}")))?;
        let dict = root
            .as_dictionary_mut()
            .ok_or_else(|| AsarError::InvalidArchive("Info.plist must be a dictionary".into()))?;
        let integrity = dict
            .get_mut("ElectronAsarIntegrity")
            .and_then(plist::Value::as_dictionary_mut)
            .ok_or_else(|| AsarError::IntegrityMarkerNotFound("ElectronAsarIntegrity".into()))?;
        for (rel_key, new_hash) in updates {
            let entry = integrity
                .get_mut(rel_key)
                .and_then(plist::Value::as_dictionary_mut)
                .ok_or_else(|| AsarError::IntegrityMarkerNotFound(rel_key.clone()))?;
            let algo = entry.get("algorithm").and_then(plist::Value::as_string);
            if algo != Some("SHA256") {
                return Err(AsarError::InvalidArchive(format!(
                    "unknown digest algorithm for {rel_key}"
                )));
            }
            entry.insert(
                "hash".into(),
                plist::Value::String(new_hash.to_ascii_lowercase()),
            );
        }
        let mut out = Vec::new();
        root.to_writer_binary(&mut out).map_err(|e| {
            AsarError::InvalidArchive(format!("failed to encode binary Info.plist: {e}"))
        })?;
        let verified = plist_integrity_entries(&out)?
            .ok_or_else(|| AsarError::IntegrityMarkerNotFound("ElectronAsarIntegrity".into()))?;
        return Ok((out, verified));
    }

    let xml = std::str::from_utf8(bytes)
        .map_err(|_| AsarError::InvalidArchive("XML Info.plist is not valid UTF-8".into()))?;
    let mut working = xml.to_string();
    for (rel_key, new_hash) in updates {
        let (next, _) = sync_macos_plist_asar_hash(&working, rel_key, new_hash)?;
        working = next;
    }
    let out = working.into_bytes();
    let verified = plist_integrity_entries(&out)?
        .ok_or_else(|| AsarError::IntegrityMarkerNotFound("ElectronAsarIntegrity".into()))?;
    Ok((out, verified))
}

/// Decode the integrity dictionary with the same property-list semantics for XML and binary plists.
pub fn plist_integrity_entries(bytes: &[u8]) -> Result<Option<BTreeMap<String, (String, String)>>> {
    if let Some(xml) = utf8_xml(bytes) {
        let doc = xml_document(xml)?;
        return Ok(xml_integrity_hashes(&doc)?.map(|hashes| {
            hashes
                .into_iter()
                .map(|(name, hash)| (name, ("SHA256".into(), hash.value)))
                .collect()
        }));
    }
    let plist = plist::Value::from_reader(std::io::Cursor::new(bytes))
        .map_err(|e| AsarError::InvalidArchive(format!("invalid Info.plist: {e}")))?;
    let dict = plist
        .as_dictionary()
        .ok_or_else(|| AsarError::InvalidArchive("Info.plist must be a dictionary".into()))?;
    let Some(value) = dict.get("ElectronAsarIntegrity") else {
        return Ok(None);
    };
    let entries = value.as_dictionary().ok_or_else(|| {
        AsarError::InvalidArchive("ElectronAsarIntegrity must be a dictionary".into())
    })?;
    let mut result = BTreeMap::new();
    for (name, value) in entries {
        let info = value
            .as_dictionary()
            .ok_or_else(|| AsarError::InvalidArchive(format!("invalid entry {name}")))?;
        let algorithm = info.get("algorithm").and_then(plist::Value::as_string);
        let hash = info
            .get("hash")
            .and_then(plist::Value::as_string)
            .ok_or_else(|| AsarError::InvalidArchive(format!("missing hash for {name}")))?;
        if algorithm != Some("SHA256") {
            return Err(AsarError::InvalidArchive(format!(
                "unknown digest algorithm for {name}"
            )));
        }
        validate_sha256_hex(hash)?;
        result.insert(name.clone(), ("SHA256".into(), hash.into()));
    }
    Ok(Some(result))
}

pub fn parse_macos_plist_asar_integrity(
    plist_xml: &str,
) -> Result<BTreeMap<String, (String, String)>> {
    plist_integrity_entries(plist_xml.as_bytes())?
        .ok_or_else(|| AsarError::IntegrityMarkerNotFound("ElectronAsarIntegrity".into()))
}

/// Compute the exact raw 32-byte SHA-256 digest matching Electron's `IsIntegrityDictionaryValid`
/// (`shell/common/asar/integrity_digest.mm`):
/// sorts keys by UTF-16 code units (`NSLiteralSearch`), then hashes `key_utf8 || algorithm_utf8 || hash_utf8`.
pub fn compute_macos_integrity_dictionary_digest(
    entries: &BTreeMap<String, (String, String)>,
) -> [u8; 32] {
    let mut keys: Vec<&String> = entries.keys().collect();
    keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));

    let mut hasher = Sha256::new();
    for key in keys {
        let (alg, hash) = &entries[key];
        hasher.update(key.as_bytes());
        hasher.update(alg.as_bytes());
        hasher.update(hash.as_bytes());
    }
    let out = hasher.finalize();
    let mut digest = [0u8; 32];
    digest.copy_from_slice(&out);
    digest
}

mod macho;
pub use macho::{
    read_electron_framework_active_digests, read_framework_digests_file,
    sync_electron_framework_digest_slots, sync_framework_slots_file,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn build_slot(used: u8, version: u8, digest: [u8; 32]) -> Vec<u8> {
        let mut out = Vec::with_capacity(ELECTRON_MACOS_DIGEST_SLOT_LEN);
        out.extend_from_slice(ELECTRON_37_MACOS_SENTINEL.as_bytes());
        out.push(used);
        out.push(version);
        out.extend_from_slice(&digest);
        assert_eq!(out.len(), ELECTRON_MACOS_DIGEST_SLOT_LEN);
        out
    }

    #[test]
    fn inconsistent_duplicate_executable_hashes_fail_before_mutation() {
        let mut exe = crate::fixture::build_synthetic_electron_exe(&[
            ("app.asar", &"0".repeat(64)),
            ("app.asar", &"1".repeat(64)),
        ]);
        let original = exe.clone();
        assert!(read_embedded_asar_hash_bytes(&exe, "app.asar").is_err());
        assert!(sync_embedded_asar_hash_bytes(&mut exe, "app.asar", &"2".repeat(64)).is_err());
        assert_eq!(exe, original);
    }

    #[test]
    fn read_and_sync_embedded_asar_hash_handles_multiple_archives() {
        let old1 = "0".repeat(64);
        let old2 = "1".repeat(64);
        let new1 = "a".repeat(64);
        let new2 = "b".repeat(64);
        let payload = format!(
            r#"BIN{{"file":"resources\\app.asar","alg":"SHA256","value":"{old1}"}}MID{{"file":"resources\\ion-dist.asar","alg":"SHA256","value":"{old2}"}}END"#
        );
        let mut exe = payload.into_bytes();
        let orig_len = exe.len();

        assert_eq!(
            read_embedded_asar_hash_bytes(&exe, "app.asar").unwrap(),
            old1
        );
        assert_eq!(
            read_embedded_asar_hash_bytes(&exe, "ion-dist.asar").unwrap(),
            old2
        );

        assert!(sync_embedded_asar_hash_bytes(&mut exe, "app.asar", &new1).unwrap());
        assert!(sync_embedded_asar_hash_bytes(&mut exe, "ion-dist.asar", &new2).unwrap());
        assert_eq!(exe.len(), orig_len);
        assert_eq!(
            read_embedded_asar_hash_bytes(&exe, "app.asar").unwrap(),
            new1
        );
        assert_eq!(
            read_embedded_asar_hash_bytes(&exe, "ion-dist.asar").unwrap(),
            new2
        );
        assert!(!sync_embedded_asar_hash_bytes(&mut exe, "app.asar", &new1).unwrap());
    }

    #[test]
    fn macos_plist_digest_and_universal_binary_66_byte_slots_never_overflow_slot_bounds() {
        let old_app = "0".repeat(64);
        let old_ion = "1".repeat(64);
        let new_app = "a".repeat(64);
        let plist = format!(
            r#"<plist><dict>
<key>ElectronAsarIntegrity</key>
<dict>
  <key>Resources/ion-dist.asar</key>
  <dict>
    <key>algorithm</key><string>SHA256</string>
    <key>hash</key><string>{old_ion}</string>
  </dict>
  <key>Resources/app.asar</key>
  <dict>
    <key>algorithm</key><string>SHA256</string>
    <key>hash</key><string>{old_app}</string>
  </dict>
</dict>
</dict></plist>"#
        );

        let (updated_plist, changed) =
            sync_macos_plist_asar_hash(&plist, "Resources/app.asar", &new_app).unwrap();
        assert!(changed);
        let parsed = parse_macos_plist_asar_integrity(&updated_plist).unwrap();
        assert_eq!(parsed.len(), 2);
        let expected_digest = compute_macos_integrity_dictionary_digest(&parsed);

        // Manually verify SHA-256 matches Electron's sorted key||alg||hash concatenation
        let mut manual = Sha256::new();
        manual.update(b"Resources/app.asar");
        manual.update(b"SHA256");
        manual.update(new_app.as_bytes());
        manual.update(b"Resources/ion-dist.asar");
        manual.update(b"SHA256");
        manual.update(old_ion.as_bytes());
        assert_eq!(expected_digest.as_slice(), manual.finalize().as_slice());

        // Simulate Universal macOS binary with TWO 66-byte slots, each followed immediately by canary bytes!
        let canary = [0xAAu8, 0xBB, 0xCC, 0xDD];
        let mut framework = Vec::new();
        framework.extend_from_slice(b"MACH_O_ARM64_HEADER");
        let slot1_off = framework.len();
        framework.extend_from_slice(&build_slot(1, 1, [0x11; 32]));
        framework.extend_from_slice(&canary);
        framework.extend_from_slice(b"__SLICE_GAP__");
        let slot2_off = framework.len();
        framework.extend_from_slice(&build_slot(1, 1, [0x22; 32]));
        framework.extend_from_slice(&canary);
        let orig_len = framework.len();

        let updated =
            sync_electron_framework_digest_slots(&mut framework, &expected_digest).unwrap();
        assert_eq!(updated, 2);
        assert_eq!(framework.len(), orig_len);

        // Verify both slots updated ONLY bytes 34..66, preserving used=1, version=1, AND canary bytes at 66..70!
        for off in [slot1_off, slot2_off] {
            assert_eq!(framework[off + SLOT_OFFSET_USED], 1);
            assert_eq!(framework[off + SLOT_OFFSET_VERSION], 1);
            assert_eq!(
                &framework[off + SLOT_OFFSET_DIGEST_START..off + SLOT_OFFSET_DIGEST_END],
                &expected_digest
            );
            assert_eq!(
                &framework[off + ELECTRON_MACOS_DIGEST_SLOT_LEN
                    ..off + ELECTRON_MACOS_DIGEST_SLOT_LEN + 4],
                &canary
            );
        }

        // Second sync is idempotent (0 slots changed).
        assert_eq!(
            sync_electron_framework_digest_slots(&mut framework, &expected_digest).unwrap(),
            0
        );

        // Unused slot (used=0) must fail open and remain untouched!
        let mut unused_fw = build_slot(0, 0, [0x00; 32]);
        assert_eq!(
            sync_electron_framework_digest_slots(&mut unused_fw, &expected_digest).unwrap(),
            0
        );
        assert_eq!(unused_fw[SLOT_OFFSET_USED], 0);
        assert_eq!(
            &unused_fw[SLOT_OFFSET_DIGEST_START..SLOT_OFFSET_DIGEST_END],
            &[0x00; 32]
        );

        // Unknown version (version=2) MUST fail closed!
        let mut v2_fw = build_slot(1, 2, [0x33; 32]);
        assert!(sync_electron_framework_digest_slots(&mut v2_fw, &expected_digest).is_err());
        let mut mixed = build_slot(1, 1, [0x22; 32]);
        mixed.extend_from_slice(&v2_fw);
        let original = mixed.clone();
        assert!(sync_electron_framework_digest_slots(&mut mixed, &expected_digest).is_err());
        assert_eq!(mixed, original);
    }
}
