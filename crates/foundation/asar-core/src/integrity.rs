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
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(AsarError::InvalidArchive(
            "expected 64-character hex SHA-256 string".into(),
        ));
    }
    Ok(())
}

fn markers_for_filename(asar_filename: &str) -> [String; 3] {
    [
        format!(r#"{{"file":"resources\\{asar_filename}","alg":"SHA256","value":""#),
        format!(r#"{{"file":"resources\/{asar_filename}","alg":"SHA256","value":""#),
        format!(r#"{{"file":"resources/{asar_filename}","alg":"SHA256","value":""#),
    ]
}

/// Read the embedded 64-byte lowercase hex SHA-256 ASAR integrity hash from a Windows PE executable.
pub fn read_embedded_asar_hash_bytes(exe_bytes: &[u8], asar_filename: &str) -> Result<String> {
    let markers = markers_for_filename(asar_filename);
    let mut result: Option<String> = None;
    for marker in &markers {
        let needle = marker.as_bytes();
        for (pos, _) in exe_bytes
            .windows(needle.len())
            .enumerate()
            .filter(|(_, w)| *w == needle)
        {
            let start = pos + needle.len();
            let slot = exe_bytes
                .get(start..)
                .and_then(|remaining| remaining.get(..65))
                .ok_or_else(|| AsarError::InvalidArchive("truncated embedded ASAR hash".into()))?;
            if slot[64] != b'"' {
                return Err(AsarError::InvalidArchive(
                    "invalid embedded hash delimiter".into(),
                ));
            }
            let hash = std::str::from_utf8(&slot[..64])
                .map_err(|_| AsarError::InvalidArchive("non-UTF8 embedded hash".into()))?;
            validate_sha256_hex(hash)?;
            if result
                .as_ref()
                .is_some_and(|prior| !prior.eq_ignore_ascii_case(hash))
            {
                return Err(AsarError::InvalidArchive(format!(
                    "inconsistent ASAR hashes for {asar_filename}"
                )));
            }
            result = Some(hash.to_ascii_lowercase());
        }
    }
    result.ok_or_else(|| AsarError::IntegrityMarkerNotFound(asar_filename.to_owned()))
}

/// Locate Electron's embedded ASAR integrity JSON marker(s) in a Windows executable image
/// and overwrite the 64-byte lowercase hex SHA-256 hash(es) in place without changing file size.
pub fn sync_embedded_asar_hash_bytes(
    exe_bytes: &mut [u8],
    asar_filename: &str,
    new_header_sha256: &str,
) -> Result<bool> {
    validate_sha256_hex(new_header_sha256)?;
    let lower_hash = new_header_sha256.to_ascii_lowercase();
    let new_bytes = lower_hash.as_bytes();
    // Validate every existing slot before changing the first one.
    read_embedded_asar_hash_bytes(exe_bytes, asar_filename)?;
    let markers = markers_for_filename(asar_filename);

    let mut found_any = false;
    let mut changed_any = false;

    for marker in &markers {
        let needle = marker.as_bytes();
        let mut cursor = 0usize;
        while cursor + needle.len() <= exe_bytes.len() {
            let Some(rel_pos) = exe_bytes[cursor..]
                .windows(needle.len())
                .position(|w| w == needle)
            else {
                break;
            };
            let pos = cursor + rel_pos;
            let hash_start = pos + needle.len();
            let hash_end = hash_start + 64;
            if hash_end > exe_bytes.len() {
                return Err(AsarError::InvalidArchive(
                    "integrity hash slot truncated at EOF".into(),
                ));
            }
            found_any = true;
            if &exe_bytes[hash_start..hash_end] != new_bytes {
                exe_bytes[hash_start..hash_end].copy_from_slice(new_bytes);
                changed_any = true;
            }
            cursor = hash_end;
        }
    }

    if !found_any {
        return Err(AsarError::IntegrityMarkerNotFound(
            asar_filename.to_string(),
        ));
    }
    Ok(changed_any)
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

    let mut expected = parse_macos_plist_asar_integrity(plist_xml)?;
    let (_, old) = expected
        .get_mut(asar_rel_path)
        .ok_or_else(|| AsarError::IntegrityMarkerNotFound(asar_rel_path.into()))?;
    if old.eq_ignore_ascii_case(&lower_hash) {
        return Ok((plist_xml.into(), false));
    }
    old.clone_from(&lower_hash);
    let key_tag = format!("<key>{asar_rel_path}</key>");
    let key_pos = plist_xml.find(&key_tag).ok_or_else(|| {
        AsarError::IntegrityMarkerNotFound(format!("Info.plist key {asar_rel_path}"))
    })?;

    let after_key = &plist_xml[key_pos + key_tag.len()..];
    let dict_end_rel = after_key.find("</dict>").ok_or_else(|| {
        AsarError::InvalidArchive("unterminated <dict> in Info.plist ElectronAsarIntegrity".into())
    })?;
    let entry_block = &after_key[..dict_end_rel];

    let hash_key = "<key>hash</key>";
    let hash_key_rel = entry_block
        .find(hash_key)
        .ok_or_else(|| AsarError::IntegrityMarkerNotFound("Info.plist <key>hash</key>".into()))?;
    let after_hash_key = &entry_block[hash_key_rel + hash_key.len()..];
    let str_open_rel = after_hash_key.find("<string>").ok_or_else(|| {
        AsarError::InvalidArchive("missing <string> after <key>hash</key>".into())
    })?;
    let val_start_in_after = str_open_rel + "<string>".len();
    let str_close_rel = after_hash_key[val_start_in_after..]
        .find("</string>")
        .ok_or_else(|| AsarError::InvalidArchive("unterminated <string> in Info.plist".into()))?;

    let abs_val_start =
        key_pos + key_tag.len() + hash_key_rel + hash_key.len() + val_start_in_after;
    let abs_val_end = abs_val_start + str_close_rel;
    let current = &plist_xml[abs_val_start..abs_val_end];

    validate_sha256_hex(current)?;

    let mut updated = String::with_capacity(plist_xml.len());
    updated.push_str(&plist_xml[..abs_val_start]);
    updated.push_str(&lower_hash);
    updated.push_str(&plist_xml[abs_val_end..]);
    if parse_macos_plist_asar_integrity(&updated)? != expected {
        return Err(AsarError::ValidationFailed(
            "plist edit did not update the intended integrity dictionary".into(),
        ));
    }
    Ok((updated, true))
}

/// Read `CFBundleIdentifier` from either an XML or binary (`bplist00`) macOS `Info.plist`.
pub fn read_macos_plist_bundle_id(bytes: &[u8]) -> Result<Option<String>> {
    let plist = plist::Value::from_reader(std::io::Cursor::new(bytes))
        .map_err(|e| AsarError::InvalidArchive(format!("invalid Info.plist: {e}")))?;
    let dict = plist
        .as_dictionary()
        .ok_or_else(|| AsarError::InvalidArchive("Info.plist must be a dictionary".into()))?;
    Ok(dict
        .get("CFBundleIdentifier")
        .and_then(plist::Value::as_string)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string))
}

/// Update one or more `ElectronAsarIntegrity` SHA-256 entries inside either a binary (`bplist00`)
/// or XML macOS `Info.plist`, preserving the original file encoding and returning both the new
/// plist bytes and the updated integrity dictionary (ready for `Electron Framework` digest sync).
pub fn sync_macos_plist_bytes_asar_integrity(
    bytes: &[u8],
    updates: &BTreeMap<String, String>,
) -> Result<(Vec<u8>, BTreeMap<String, (String, String)>)> {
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

/// Read all active (`used == 1`) 66-byte `IntegrityDictionaryDigestSlot` 32-byte digests from a
/// macOS `Electron Framework` binary (across all Mach-O slices). Returns `Ok(None)` when the
/// sentinel is absent or every slot is unused (`used == 0`, fail-open in Electron).
pub fn read_electron_framework_active_digests(
    framework_bytes: &[u8],
) -> Result<Option<Vec<[u8; 32]>>> {
    let sentinel = ELECTRON_37_MACOS_SENTINEL.as_bytes();
    let mut cursor = 0usize;
    let mut active = Vec::new();
    while cursor + sentinel.len() <= framework_bytes.len() {
        let Some(rel_pos) = framework_bytes[cursor..]
            .windows(sentinel.len())
            .position(|w| w == sentinel)
        else {
            break;
        };
        let pos = cursor + rel_pos;
        if pos + ELECTRON_MACOS_DIGEST_SLOT_LEN > framework_bytes.len() {
            return Err(AsarError::InvalidArchive(
                "Electron Framework IntegrityDictionaryDigestSlot truncated at EOF".into(),
            ));
        }
        let used = framework_bytes[pos + SLOT_OFFSET_USED];
        let version = framework_bytes[pos + SLOT_OFFSET_VERSION];
        match used {
            0 => {}
            1 => {
                if version != SUPPORTED_DIGEST_SLOT_VERSION {
                    return Err(AsarError::InvalidArchive(format!(
                        "unsupported Electron IntegrityDictionaryDigestSlot version {version} (expected {SUPPORTED_DIGEST_SLOT_VERSION})"
                    )));
                }
                let mut digest = [0u8; 32];
                digest.copy_from_slice(
                    &framework_bytes[pos + SLOT_OFFSET_DIGEST_START..pos + SLOT_OFFSET_DIGEST_END],
                );
                active.push(digest);
            }
            other => {
                return Err(AsarError::InvalidArchive(format!(
                    "unexpected IntegrityDictionaryDigestSlot.used byte {other:#x}"
                )));
            }
        }
        cursor = pos + ELECTRON_MACOS_DIGEST_SLOT_LEN;
    }
    if active.is_empty() {
        Ok(None)
    } else {
        Ok(Some(active))
    }
}

/// Update Electron's 66-byte `IntegrityDictionaryDigestSlot` inside macOS `Electron Framework`
/// across ALL Mach-O architecture slices (e.g. `arm64` + `x86_64` Universal binary):
///
/// ```c
/// struct IntegrityDictionaryDigestSlot {
///   uint8_t sentinel[32]; // "AGbevlPCksUGKNL8TSn7wGmJEuJsXb2A"
///   uint8_t used;         // 0 = unused (fail open, left untouched), 1 = active
///   uint8_t version;      // must be 1 (fail closed on unknown versions)
///   uint8_t digest[32];   // raw 32-byte SHA-256 of Info.plist ElectronAsarIntegrity dict
/// };
/// ```
///
/// NEVER writes outside bytes `[pos + 34 .. pos + 66]`. Returns the number of active slots updated.
pub fn sync_electron_framework_digest_slots(
    framework_bytes: &mut [u8],
    new_digest: &[u8; 32],
) -> Result<usize> {
    let sentinel = ELECTRON_37_MACOS_SENTINEL.as_bytes();
    assert_eq!(sentinel.len(), 32);

    let mut cursor = 0usize;
    let mut found_slots = 0usize;
    let mut changed_offsets = Vec::new();

    while cursor + sentinel.len() <= framework_bytes.len() {
        let Some(rel_pos) = framework_bytes[cursor..]
            .windows(sentinel.len())
            .position(|w| w == sentinel)
        else {
            break;
        };
        let pos = cursor + rel_pos;
        if pos + ELECTRON_MACOS_DIGEST_SLOT_LEN > framework_bytes.len() {
            return Err(AsarError::InvalidArchive(
                "Electron Framework IntegrityDictionaryDigestSlot truncated at EOF".into(),
            ));
        }
        found_slots += 1;

        let used = framework_bytes[pos + SLOT_OFFSET_USED];
        let version = framework_bytes[pos + SLOT_OFFSET_VERSION];

        match used {
            0 => {
                // Unused slot fails open in Electron (`integrity_digest.mm:46`); leave untouched.
            }
            1 => {
                if version != SUPPORTED_DIGEST_SLOT_VERSION {
                    return Err(AsarError::InvalidArchive(format!(
                        "unsupported Electron IntegrityDictionaryDigestSlot version {version} (expected {SUPPORTED_DIGEST_SLOT_VERSION})"
                    )));
                }
                let digest_slice =
                    &framework_bytes[pos + SLOT_OFFSET_DIGEST_START..pos + SLOT_OFFSET_DIGEST_END];
                if digest_slice != new_digest {
                    changed_offsets.push(pos);
                }
            }
            other => {
                return Err(AsarError::InvalidArchive(format!(
                    "unexpected IntegrityDictionaryDigestSlot.used byte {other:#x}"
                )));
            }
        }

        cursor = pos + ELECTRON_MACOS_DIGEST_SLOT_LEN;
    }

    if found_slots == 0 {
        return Err(AsarError::IntegrityMarkerNotFound(
            "Electron Framework IntegrityDictionaryDigestSlot sentinel".into(),
        ));
    }
    for &pos in &changed_offsets {
        framework_bytes[pos + SLOT_OFFSET_DIGEST_START..pos + SLOT_OFFSET_DIGEST_END]
            .copy_from_slice(new_digest);
    }
    Ok(changed_offsets.len())
}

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
