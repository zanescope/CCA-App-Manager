use super::*;

#[test]
fn exported_claude_connector_serves_the_read_only_catalog_over_loopback() {
    let package = sidebar::export(&flavor(), PortalClient::Claude).unwrap();
    let dir = tempdir().unwrap();
    extract_zip_bytes_safely(&package.bytes, dir.path(), ExtractLimits::default()).unwrap();
    let test =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/claude_connector_http.cjs");
    let out = Command::new("node")
        .arg(test)
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
