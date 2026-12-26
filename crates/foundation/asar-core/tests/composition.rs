//! The one-pass recipe must reproduce a materialized reference, including
//! the exact header used by the PE and Mach-O integrity slots.
use asar_core::{
    fixture::AsarFixtureBuilder, parse_asar_bytes, patch_asar_with_spec, AsarOverlay,
    AsarPatchSpec, ASAR_BLOCK_SIZE,
};

#[test]
fn layered_replacements_match_the_materialized_reference_and_its_integrity() {
    let (stock, _) = AsarFixtureBuilder::new()
        .add_text("index.js", "start('Open')")
        .add_text("preload.js", "preload()")
        .add_unpacked_file("native.node", vec![1, 2, 3])
        .add_symlink("link", "index.js")
        .build_bytes()
        .unwrap();
    let mut language = AsarPatchSpec::new();
    language.replace("index.js", b"start('Open translated')".to_vec());
    language.replace("preload.js", vec![32; ASAR_BLOCK_SIZE + 3]);
    let reference_language = patch_asar_with_spec(stock.clone(), &language).unwrap();
    let layered = AsarOverlay::new(parse_asar_bytes(stock.clone()).unwrap())
        .apply(language)
        .unwrap();
    assert_eq!(
        layered.view().header_sha256(),
        reference_language.header_sha256
    );
    assert_eq!(
        layered.view().archive_sha256().unwrap(),
        reference_language.archive_sha256
    );
    let mut portal = AsarPatchSpec::for_archive(layered.view());
    let script = layered.view().read_entry_utf8("index.js").unwrap();
    assert_eq!(script, "start('Open translated')");
    portal.replace("index.js", format!("{script};portal()").into_bytes());
    portal.insert("portal.cjs", b"init()".to_vec());
    let reference = patch_asar_with_spec(reference_language.bytes, &portal).unwrap();
    let combined = layered.apply(portal).unwrap();
    assert_eq!(
        combined.view().read_entry_utf8("portal.cjs").unwrap(),
        "init()"
    );
    assert!(combined.view().entry("native.node").unwrap().unpacked);
    assert!(combined.view().entry("link").unwrap().is_symlink);
    let output = patch_asar_with_spec(stock, &combined.into_spec()).unwrap();
    assert_eq!(output.bytes, reference.bytes);
    assert_eq!(output.archive_sha256, reference.archive_sha256);
    assert_eq!(output.header_sha256, reference.header_sha256);
    parse_asar_bytes(output.bytes)
        .unwrap()
        .verify_integrity()
        .unwrap();
}

#[test]
fn newly_inserted_entry_can_be_updated_but_conflicts_and_wrong_source_are_rejected() {
    let (bytes, _) = AsarFixtureBuilder::new()
        .add_text("main.js", "original")
        .add_unpacked_file("native.node", vec![1])
        .build_bytes()
        .unwrap();
    let stock = parse_asar_bytes(bytes.clone()).unwrap();
    for path in ["native.node", "missing.js", "../main.js"] {
        let mut spec = AsarPatchSpec::new();
        spec.replace(path, Vec::new());
        assert!(AsarOverlay::new(stock.clone()).apply(spec).is_err());
    }
    let mut conflicting = AsarPatchSpec::new();
    conflicting
        .replace("main.js", vec![])
        .insert("main.js", vec![]);
    assert!(AsarOverlay::new(stock.clone()).apply(conflicting).is_err());
    let mut first = AsarPatchSpec::new();
    first.insert("new.js", b"first".to_vec());
    let mut second = AsarPatchSpec::new();
    second.replace("new.js", b"second".to_vec());
    let overlay = AsarOverlay::new(stock)
        .apply(first)
        .unwrap()
        .apply(second)
        .unwrap();
    assert_eq!(overlay.view().read_entry_utf8("new.js").unwrap(), "second");
    let spec = overlay.into_spec();
    assert!(spec.insertions.contains_key("new.js"));
    assert!(!spec.replacements.contains_key("new.js"));
    let mut stale = spec;
    stale.source_archive_sha256 = Some("0".repeat(64));
    assert!(AsarOverlay::new(parse_asar_bytes(bytes).unwrap())
        .apply(stale)
        .is_err());
}
