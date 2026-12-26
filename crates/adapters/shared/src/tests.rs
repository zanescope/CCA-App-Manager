use super::*;

#[test]
fn sentinel_edges_are_client_specific_and_preserve_original_bytes() {
    let marker = Sentinel {
        begin: "/*B*/",
        end: "/*E*/",
    };
    let source = "原文\r\n/*B*/\nextra\n/*E*/\n尾部";
    for (style, expected) in [
        (Edges::Leading, "原文\r\n尾部"),
        (Edges::Trailing, "原文\r\n尾部"),
        (Edges::Both, "原文\r尾部"),
    ] {
        assert_eq!(marker.strip(source, style).unwrap(), expected);
    }
    for corrupt in ["/*B*/", "/*E*/", "/*E*//*B*/", "/*B*//*B*//*E*//*E*/"] {
        assert!(marker.strip(corrupt, Edges::Both).is_err());
    }
    assert_eq!(marker.wrap("x", Edges::Leading), "\n/*B*/\nx\n/*E*/");
}

#[test]
fn codex_bootstrap_checks_both_bundled_locations_and_rejects_recursion() {
    let root = tempfile::tempdir().unwrap();
    let resources = root.path().join("resources");
    std::fs::create_dir_all(resources.join("bin")).unwrap();
    let old = resources.join("bin/codex.exe");
    let new = resources.join("codex.exe");
    std::fs::write(&old, b"legacy").unwrap();
    assert_eq!(bundled_codex_cli(root.path()), Some(old));
    std::fs::write(&new, b"modern").unwrap();
    assert_eq!(bundled_codex_cli(root.path()), Some(new));
    for path in [
        "LaunchCodex.exe",
        "app/LaunchCodex.exe",
        "../bad.exe",
        "/absolute.exe",
        "app/not.exe/extra.exe",
    ] {
        assert!(launch_target(path).is_err(), "{path}");
    }
    for path in ["ChatGPT.exe", "app/ChatGPT.exe", "app\\Codex.exe"] {
        assert!(launch_target(path).is_ok());
    }
}
