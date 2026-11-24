use asar_core::{
    encode_asar_header, fixture::AsarFixtureBuilder, parse_asar_bytes, patch_asar_with_spec,
    AsarPatchSpec,
};

#[test]
fn archive_rejects_corrupted_data_and_unrepresentable_ranges() {
    let mut builder = AsarFixtureBuilder::new();
    builder.add_text("greeting.txt", "hello");
    let (mut archive, _) = builder.build_bytes().unwrap();
    *archive.last_mut().unwrap() = b'!';
    assert!(parse_asar_bytes(archive).is_err());

    let invalid = serde_json::json!({"files":{"hello":{"size":3,"offset":usize::MAX.to_string()}}});
    assert!(parse_asar_bytes(encode_asar_header(&invalid.to_string())).is_err());
    let body = b"abcd";
    let mut legacy = encode_asar_header(&serde_json::json!({"files":{"legacy":{
        "size":4,"offset":"0","integrity":{"algorithm":"SHA256","blockSize":4,"hash":asar_core::sha256_hex(body),
        "blocks":[asar_core::sha256_hex(body),asar_core::sha256_hex(b"")]}
    }}}).to_string());
    legacy.extend_from_slice(body);
    assert!(parse_asar_bytes(legacy).is_ok());
}

#[test]
fn insertions_cannot_displace_a_directory_link_or_external_file() {
    let mut builder = AsarFixtureBuilder::new();
    builder
        .add_text("assets/index.js", "original")
        .add_symlink("alias", "assets/index.js")
        .add_unpacked_file("native", vec![1]);
    let (archive, _) = builder.build_bytes().unwrap();
    for collision in ["assets", "alias", "native", "alias/index.js"] {
        let mut spec = AsarPatchSpec::new();
        spec.insert(collision, b"new".to_vec());
        assert!(
            patch_asar_with_spec(archive.clone(), &spec).is_err(),
            "{collision}"
        );
    }
}
