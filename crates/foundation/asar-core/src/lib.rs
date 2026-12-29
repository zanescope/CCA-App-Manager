//! Pure-Rust Electron ASAR parsing, tree patching, block integrity and executable/plist
//! integrity algorithms. This crate has no installation state, transactions, locks,
//! signature policy or application adapters.
//! SPDX-License-Identifier: AGPL-3.0-only

/// Read a single attribute from the package's one direct Identity element.
/// This parses metadata only. Trust in a manifest still requires package proof.
pub fn appx_identity_attribute(xml: &str, attribute: &str) -> Option<String> {
    let doc = roxmltree::Document::parse(xml.trim_start_matches('\u{feff}')).ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "Package" {
        return None;
    }
    let mut identities = root.children().filter(|node| {
        node.is_element()
            && node.tag_name().name() == "Identity"
            && node.tag_name().namespace() == root.tag_name().namespace()
    });
    let id = identities.next()?;
    if identities.next().is_some() {
        return None;
    }
    let value = id.attribute(attribute)?.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

pub mod fixture;
pub mod integrity;
pub mod parser;
pub mod patcher;
mod pe_signing;

pub use integrity::{
    compute_macos_integrity_dictionary_digest, macos_plist_file_has_bundle_id,
    parse_macos_plist_asar_integrity, plist_integrity_entries,
    read_electron_framework_active_digests, read_embedded_asar_hash_bytes,
    read_framework_digests_file, read_macos_plist_bundle_id, sync_electron_framework_digest_slots,
    sync_embedded_asar_hash_bytes, sync_framework_slots_file, sync_macos_plist_asar_hash,
    sync_macos_plist_bytes_asar_integrity, ELECTRON_37_MACOS_SENTINEL,
    ELECTRON_MACOS_DIGEST_SLOT_LEN,
};
pub use parser::overlay::AsarOverlay;
pub use parser::{
    compute_file_integrity, compute_unpacked_tree_digest, encode_asar_header, file_sha256_hex,
    open_header, parse_asar_bytes, parse_asar_file, sha256_hex, unpacked_sidecar_dir,
    verify_file_against_appx_blockmap, AsarEntryMeta, AsarError, AsarFileIntegrity, AsarSummary,
    ParsedAsar, Result, ASAR_BLOCK_SIZE,
};
pub use patcher::{
    build_asar_from_files, memory_replacement, patch_asar_bytes, patch_asar_to_staged_file,
    patch_asar_with_spec, spooled_replacements, AsarPatchOutcome, AsarPatchSpec, AsarPayload,
    ReplacementSink, StagedAsarOutcome,
};

#[cfg(test)]
mod tests {
    use super::fixture::AsarFixtureBuilder;
    use super::*;
    use std::collections::{BTreeMap, HashMap};

    #[test]
    fn roundtrip_patch_asar_updates_content_offsets_and_integrity() {
        let mut files = BTreeMap::new();
        files.insert("a.js".to_string(), b"console.log('hello');".to_vec());
        files.insert("b.js".to_string(), b"const x = 1;".to_vec());

        let archive = build_asar_from_files(&files).expect("build asar");
        let parsed = parse_asar_bytes(archive.clone()).expect("parse asar");
        assert_eq!(
            parsed.read_entry_bytes("a.js").unwrap(),
            b"console.log('hello');"
        );

        let mut replacements = HashMap::new();
        replacements.insert(
            "a.js".to_string(),
            "console.log('你好');".as_bytes().to_vec(),
        );
        let (patched_bytes, new_header_sha, count) =
            patch_asar_bytes(archive, &replacements).expect("patch asar");
        assert_eq!(count, 1);
        let reparsed = parse_asar_bytes(patched_bytes).unwrap();
        assert_eq!(reparsed.header_sha256(), new_header_sha);
        assert_eq!(
            reparsed.read_entry_utf8("a.js").unwrap(),
            "console.log('你好');"
        );
    }

    #[test]
    fn nested_tree_patch_preserves_unpacked_and_symlinks_and_inserts_new_files() {
        let mut builder = AsarFixtureBuilder::new();
        builder
            .add_text("dist/preload.js", "window.__boot = true;")
            .add_unpacked_file("native/addon.node", vec![1, 2, 3, 4])
            .add_symlink("bin/cli", "../dist/preload.js");
        let (archive, _) = builder.build_bytes().unwrap();

        let mut spec = AsarPatchSpec::new();
        spec.replace(
            "dist/preload.js",
            b"require('./i18n/rt.js');\nwindow.__boot = true;".to_vec(),
        );
        spec.insert("dist/i18n/rt.js", b"exports.ok = true;".to_vec());

        let outcome = patch_asar_with_spec(archive, &spec).unwrap();
        assert_eq!(outcome.replaced_count, 1);
        assert_eq!(outcome.inserted_count, 1);
        let reparsed = parse_asar_bytes(outcome.bytes).unwrap();
        assert_eq!(
            reparsed.read_entry_utf8("dist/i18n/rt.js").unwrap(),
            "exports.ok = true;"
        );
        let entries = reparsed.list_entries().unwrap();
        assert!(entries
            .iter()
            .any(|e| e.relative_path == "native/addon.node" && e.unpacked));
        assert!(entries
            .iter()
            .any(|e| e.relative_path == "bin/cli" && e.is_symlink));
    }

    /// P2-4 regression: replacing a missing, renamed, symlink, directory, or unpacked entry MUST fail loudly.
    #[test]
    fn patcher_rejects_missing_unpacked_symlink_and_directory_replacement_targets() {
        let mut builder = AsarFixtureBuilder::new();
        builder
            .add_text("dist/main.js", "console.log(1);")
            .add_unpacked_file("native/addon.node", vec![1, 2, 3])
            .add_symlink("bin/app", "../dist/main.js");
        let (archive, _) = builder.build_bytes().unwrap();

        let mut missing_spec = AsarPatchSpec::new();
        missing_spec.replace("dist/renamed.js", b"x".to_vec());
        assert!(matches!(
            patch_asar_with_spec(archive.clone(), &missing_spec).unwrap_err(),
            AsarError::EntryNotFound(_)
        ));

        let mut unpacked_spec = AsarPatchSpec::new();
        unpacked_spec.replace("native/addon.node", b"x".to_vec());
        assert!(matches!(
            patch_asar_with_spec(archive.clone(), &unpacked_spec).unwrap_err(),
            AsarError::ValidationFailed(_)
        ));

        let mut symlink_spec = AsarPatchSpec::new();
        symlink_spec.replace("bin/app", b"x".to_vec());
        assert!(matches!(
            patch_asar_with_spec(archive.clone(), &symlink_spec).unwrap_err(),
            AsarError::ValidationFailed(_)
        ));

        let mut dir_spec = AsarPatchSpec::new();
        dir_spec.replace("dist", b"x".to_vec());
        assert!(matches!(
            patch_asar_with_spec(archive, &dir_spec).unwrap_err(),
            AsarError::ValidationFailed(_)
        ));
    }
}
