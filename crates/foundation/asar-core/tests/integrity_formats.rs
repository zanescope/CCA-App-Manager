use asar_core::integrity::{
    parse_macos_plist_asar_integrity, plist_integrity_entries, read_embedded_asar_hash_bytes,
    read_macos_plist_bundle_id, sync_embedded_asar_hash_bytes, sync_macos_plist_asar_hash,
    sync_macos_plist_bytes_asar_integrity,
};
use std::collections::BTreeMap;

fn u16_at(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at..at + 2].copy_from_slice(&value.to_le_bytes())
}
fn u32_at(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes())
}

fn resource_image(records: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0u8; 0x600];
    bytes[..2].copy_from_slice(b"MZ");
    u32_at(&mut bytes, 0x3c, 0x80);
    bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
    u16_at(&mut bytes, 0x84, 0x8664);
    u16_at(&mut bytes, 0x86, 1);
    u16_at(&mut bytes, 0x94, 240);
    let opt = 0x98;
    u16_at(&mut bytes, opt, 0x20b);
    u32_at(&mut bytes, opt + 108, 16);
    u32_at(&mut bytes, opt + 112 + 16, 0x1000);
    u32_at(&mut bytes, opt + 112 + 20, 0x400);
    let section = opt + 240;
    bytes[section..section + 5].copy_from_slice(b".rsrc");
    for (n, v) in [(8, 0x400), (12, 0x1000), (16, 0x400), (20, 0x200)] {
        u32_at(&mut bytes, section + n, v);
    }
    let raw = &mut bytes[0x200..];
    for (base, name, child) in [
        (0, 0x80000090, 0x80000020),
        (0x20, 0x800000b0, 0x80000040),
        (0x40, 1033, 0x60),
    ] {
        u16_at(raw, base + if base == 0x40 { 14 } else { 12 }, 1);
        u32_at(raw, base + 16, name);
        u32_at(raw, base + 20, child);
    }
    for (start, name) in [(0x90, "INTEGRITY"), (0xb0, "ELECTRONASAR")] {
        u16_at(raw, start, name.len() as u16);
        for (i, c) in name.encode_utf16().enumerate() {
            u16_at(raw, start + 2 + i * 2, c);
        }
    }
    u32_at(raw, 0x60, 0x1100);
    u32_at(raw, 0x64, records.len() as u32);
    raw[0x100..0x100 + records.len()].copy_from_slice(records);
    bytes
}

#[test]
fn named_resource_selects_its_own_reordered_json_hash_and_ignores_the_overlay() {
    let old = "a".repeat(64);
    let new = "b".repeat(64);
    let record = format!(
        r#"[{{"value" : "{old}","ignored":"{old}", "alg" : "sha256", "file" : "resources\\app.asar"}}]"#
    );
    let mut image = resource_image(record.as_bytes());
    let decoy = format!(
        r#"{{"file":"resources/app.asar","alg":"SHA256","value":"{}"}}"#,
        "c".repeat(64)
    );
    image.extend(decoy.as_bytes());
    let length = image.len();
    assert_eq!(
        read_embedded_asar_hash_bytes(&image, "app.asar").unwrap(),
        old
    );
    assert!(sync_embedded_asar_hash_bytes(&mut image, "app.asar", &new).unwrap());
    assert_eq!(image.len(), length);
    assert!(image.ends_with(decoy.as_bytes()));
    assert_eq!(
        &image[0x300..0x300 + record.len()],
        record.replacen(&old, &new, 1).as_bytes()
    );
    assert!(!sync_embedded_asar_hash_bytes(&mut image, "app.asar", &new).unwrap());
    // A resource leaf crossing its file-backed section must never fall back to the overlay.
    let mut broken = image;
    u32_at(&mut broken, 0x264, 0x1000);
    let original = broken.clone();
    assert!(sync_embedded_asar_hash_bytes(&mut broken, "app.asar", &old).is_err());
    assert_eq!(broken, original);

    // The empty native language table is also authoritative.
    u16_at(&mut broken, 0x24e, 0);
    let original = broken.clone();
    assert!(sync_embedded_asar_hash_bytes(&mut broken, "app.asar", &old).is_err());
    assert_eq!(broken, original);
}

#[test]
fn legacy_truncated_duplicate_preserves_every_existing_slot() {
    let hash = "1".repeat(64);
    let mut image=format!(r#"{{"file":"resources/app.asar","alg":"SHA256","value":"{hash}"}}{{"file":"resources/app.asar","alg":"SHA256","value":"abc"#).into_bytes();
    let original = image.clone();
    assert!(sync_embedded_asar_hash_bytes(&mut image, "app.asar", &"2".repeat(64)).is_err());
    assert_eq!(image, original);
}

#[test]
fn damaged_native_optional_header_does_not_select_a_legacy_marker() {
    let old = "a".repeat(64);
    let record = format!(r#"{{"file":"resources/app.asar","alg":"SHA256","value":"{old}"}}"#);
    let mut image = resource_image(record.as_bytes());
    u16_at(&mut image, 0x98, 0);
    let original = image.clone();
    assert!(sync_embedded_asar_hash_bytes(&mut image, "app.asar", &"b".repeat(64)).is_err());
    assert_eq!(image, original);
}

#[test]
fn xml_changes_only_the_direct_hash_under_the_root_integrity_dictionary() {
    let old = "a".repeat(64);
    let new = "b".repeat(64);
    let record=format!("<key>Resources/app.asar</key><dict><key>algorithm</key><string>SHA256</string><key>hash</key><string>{old}</string></dict>");
    let unrelated = format!(
        "<key>Example</key><dict><key>ElectronAsarIntegrity</key><dict>{record}</dict></dict>"
    );
    let xml=format!("<plist><dict>{unrelated}<key>ElectronAsarIntegrity</key><dict>{record}</dict></dict></plist>");
    let (changed, did_edit) = sync_macos_plist_asar_hash(&xml, "Resources/app.asar", &new).unwrap();
    assert!(did_edit);
    assert_eq!(changed,format!("<plist><dict>{unrelated}<key>ElectronAsarIntegrity</key><dict>{}</dict></dict></plist>",record.replace(&old,&new)));
}

#[test]
fn plist_integrity_reads_and_updates_the_same_xml_text() {
    let old = "A".repeat(64);
    let new = "b".repeat(64);
    let key = "Resources/app.asar";
    let updates = BTreeMap::from([(key.to_owned(), new.to_uppercase())]);
    let xml = |hash: &str| {
        format!(
        "<plist><dict><key>Electron<!-- keep -->AsarIntegrity</key><dict>\
         <key>Resources/<![CDATA[app]]>.asar</key><dict><key>algorithm</key><string>S<![CDATA[HA]]>256</string>\
         <key>h&#x61;sh</key><string>{hash}</string></dict></dict></dict></plist>"
    )
    };
    for (source, expected) in [
        (
            format!("{}<!-- split -->{}", &old[..20], &old[20..]),
            format!("{}<!-- split -->{}", &new[..20], &new[20..]),
        ),
        (
            format!("{}<!-- split --><![CDATA[A]]>{}", &old[..20], &old[21..]),
            format!("{}<!-- split -->{}", &new[..20], &new[20..]),
        ),
        (
            format!("<![CDATA[{}]]><![CDATA[{}]]>", &old[..17], &old[17..]),
            new.clone(),
        ),
        (
            format!(
                "&#65;<?preserve marker?>A<![CDATA[{}]]><!-- end -->",
                &old[2..]
            ),
            format!("{}<?preserve marker?>{}<!-- end -->", &new[..1], &new[1..]),
        ),
    ] {
        let input = xml(&source);
        let initial = parse_macos_plist_asar_integrity(&input).unwrap();
        assert_eq!(initial[key], ("SHA256".to_owned(), old.clone()));
        assert_eq!(
            plist_integrity_entries(input.as_bytes()).unwrap(),
            Some(initial)
        );
        assert_eq!(
            sync_macos_plist_asar_hash(&input, key, &old.to_lowercase()).unwrap(),
            (input.clone(), false)
        );
        assert_eq!(
            sync_macos_plist_asar_hash(&input, key, &new).unwrap(),
            (xml(&expected), true)
        );
        let (bytes, result) =
            sync_macos_plist_bytes_asar_integrity(input.as_bytes(), &updates).unwrap();
        assert_eq!(bytes, xml(&expected).as_bytes());
        assert_eq!(result[key], ("SHA256".to_owned(), new.clone()));
    }
}

#[test]
fn plist_integrity_distinguishes_absent_empty_and_ambiguous_scopes() {
    let hash = "c".repeat(64);
    let marker = "<key>ElectronAsarIntegrity</key>";
    let path = "<key>Resources/app.asar</key>";
    let doc = |body: &str| format!("<plist><dict>{body}</dict></plist>");
    let fields = format!(
        "<key>algorithm</key><string>SHA256</string><key>hash</key><string>{hash}</string>"
    );
    let valid = format!("{path}<dict>{fields}</dict>");
    let empty = doc(&format!("{marker}<dict/>"));
    assert_eq!(plist_integrity_entries(doc("").as_bytes()).unwrap(), None);
    assert_eq!(
        plist_integrity_entries(empty.as_bytes()).unwrap(),
        Some(BTreeMap::new())
    );
    for invalid in [
        doc(&format!("{marker}<dict/>{marker}<dict>{valid}</dict>")),
        doc(&format!("{marker}<dict>{valid}{valid}</dict>")),
        doc(&format!("{marker}<dict>{path}<dict>{fields}<key>ha<![CDATA[s]]>h</key><string>{hash}</string></dict></dict>")),
        doc(&format!("{marker}<dict>{valid}<key>dangling</key></dict>")),
        format!("<plist><dict/><dict>{marker}<dict>{valid}</dict></dict></plist>"),
    ] {
        assert!(plist_integrity_entries(invalid.as_bytes()).is_err());
        assert!(sync_macos_plist_asar_hash(&invalid, "Resources/app.asar", &hash).is_err());
    }
}

#[test]
fn bundle_id_reads_the_entire_root_string_and_rejects_duplicate_keys() {
    let id = "<key>CFBundle<![CDATA[Iden]]>tifier</key><string>  com.<![CDATA[example]]><!-- keep -->.App  </string>";
    let document = |value: &str| {
        format!("<plist><dict><key>Example</key><dict>{id}</dict>{value}</dict></plist>")
    };
    assert_eq!(
        read_macos_plist_bundle_id(document(id).as_bytes())
            .unwrap()
            .as_deref(),
        Some("com.example.App")
    );
    assert_eq!(
        read_macos_plist_bundle_id(document("").as_bytes()).unwrap(),
        None
    );
    assert_eq!(
        read_macos_plist_bundle_id(
            document("<key>CFBundleIdentifier</key><integer>1</integer>").as_bytes()
        )
        .unwrap(),
        None
    );
    assert!(read_macos_plist_bundle_id(document(&format!("{id}{id}")).as_bytes()).is_err());
}
