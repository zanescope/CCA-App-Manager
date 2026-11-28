use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use asar_core::{
    fixture::AsarFixtureBuilder, open_header, parse_asar_bytes, patch_asar_to_staged_file,
    patch_asar_with_spec, AsarPatchSpec, ASAR_BLOCK_SIZE,
};

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "cca-file-asar-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{e}"),
            }
        }
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn overwrite(path: &Path, pos: u64, byte: u8) {
    let mut file = OpenOptions::new().write(true).open(path).unwrap();
    file.seek(SeekFrom::Start(pos)).unwrap();
    file.write_all(&[byte]).unwrap();
    file.sync_all().unwrap();
}

#[test]
fn lazy_reads_verify_requested_ranges_and_commit_rejects_unmodified_multiblock_tampering() {
    let dir = Directory::new();
    let input = dir.path("app.asar");
    let out = dir.path("output.asar");
    let mut builder = AsarFixtureBuilder::new();
    builder
        .add_text("main.js", "hello")
        .add_file("static.bin", vec![0x55; ASAR_BLOCK_SIZE + 31]);
    builder.write_to_disk(&input).unwrap();
    let pristine = open_header(&input).unwrap();
    let mut spec = AsarPatchSpec::new();
    spec.source_header_sha256 = Some(pristine.header_sha256());
    spec.replace("main.js", b"hola".to_vec());
    let tail = fs::metadata(&input).unwrap().len() - 1;
    overwrite(&input, tail, 0x56);
    let lazy = open_header(&input).expect("opening the header only does not hash the payload");
    assert_eq!(lazy.read_entry_utf8("main.js").unwrap(), "hello");
    assert!(lazy.read_entry_bytes("static.bin").is_err());
    assert!(pristine.verify_integrity().is_err());
    assert!(patch_asar_to_staged_file(&pristine, &spec, &out).is_err());
    assert!(!out.exists());
    overwrite(&input, tail, 0x55);
    patch_asar_to_staged_file(&pristine, &spec, &out).unwrap();
    assert_eq!(
        open_header(&out)
            .unwrap()
            .read_entry_utf8("main.js")
            .unwrap(),
        "hola"
    );
    assert!(patch_asar_to_staged_file(&pristine, &spec, &out).is_err());
    assert_eq!(
        open_header(&out)
            .unwrap()
            .read_entry_utf8("main.js")
            .unwrap(),
        "hola"
    );
}

#[test]
fn in_memory_and_spooled_sources_produce_identical_archives_and_reject_changed_inputs() {
    let dir = Directory::new();
    let input = dir.path("app.asar");
    let out = dir.path("out.asar");
    let replacement = dir.path("replacement.js");
    let mut fixture = AsarFixtureBuilder::new();
    fixture
        .add_text("nested/main.js", "original")
        .add_text("top", "static");
    fixture.write_to_disk(&input).unwrap();
    let archive = open_header(&input).unwrap();
    let new_body = b"new replacement";
    let mut memory = AsarPatchSpec::new();
    memory
        .replace("nested/main.js", new_body.to_vec())
        .insert("new.js", b"xy".to_vec());
    let expected = patch_asar_with_spec(fs::read(&input).unwrap(), &memory).unwrap();
    // Binding an on-disk source is independent of where the caller stores output.
    let mut sandboxed = AsarPatchSpec::for_archive(&archive);
    assert_eq!(
        sandboxed.source_header_sha256,
        Some(archive.header_sha256())
    );
    sandboxed
        .replace_output(
            "nested/main.js",
            b"first".to_vec(),
            &asar_core::memory_replacement,
        )
        .unwrap();
    let refuse = |_| {
        Err(asar_core::AsarError::ValidationFailed(
            "sink unavailable".into(),
        ))
    };
    assert!(sandboxed
        .replace_output("nested/main.js", b"second".to_vec(), &refuse)
        .is_err());
    assert_eq!(
        sandboxed.replacements["nested/main.js"]
            .read_bytes()
            .unwrap(),
        b"first"
    );
    fs::write(&replacement, b"xy").unwrap();
    let mut spooled = AsarPatchSpec::new();
    spooled
        .replace_output(
            "nested/main.js",
            new_body.to_vec(),
            &asar_core::spooled_replacements(&dir.0),
        )
        .unwrap();
    spooled.insert_file("new.js", replacement.clone()).unwrap();
    let clone = spooled.clone();
    drop(spooled);
    let result = patch_asar_to_staged_file(&archive, &clone, &out).unwrap();
    assert_eq!(expected.archive_sha256, result.archive_sha256);
    assert_eq!(expected.bytes, fs::read(&out).unwrap());
    let parsed = parse_asar_bytes(expected.bytes).unwrap();
    assert_eq!(parsed.read_entry_utf8("new.js").unwrap(), "xy");
    fs::write(&replacement, b"yx").unwrap();
    let failed = dir.path("failed.asar");
    assert!(patch_asar_to_staged_file(&archive, &clone, &failed).is_err());
    assert!(!failed.exists());
    drop(clone);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 3);
    let mut mismatch = AsarPatchSpec::new();
    mismatch.source_header_sha256 = Some("invalid".into());
    assert!(patch_asar_to_staged_file(&archive, &mismatch, &failed).is_err());
    overwrite(&input, 16, b'!');
    assert!(patch_asar_to_staged_file(&archive, &memory, &failed).is_err());
    assert!(!failed.exists());
}

#[test]
fn caller_supplied_markers_cross_buffers_and_require_valid_utf8() {
    let dir = Directory::new();
    let mut js = vec![b' '; 64 * 1024 - 2];
    js.extend_from_slice("測試".as_bytes());
    let mut builder = AsarFixtureBuilder::new();
    builder
        .add_file("data.log", "another".as_bytes().to_vec())
        .add_file("main.js", js.clone());
    js.push(0xff);
    builder.add_file("bad.cjs", [b"another".as_slice(), &js].concat());
    let path = dir.path("test.asar");
    builder.write_to_disk(&path).unwrap();
    let archive = open_header(&path).unwrap();
    assert!(archive.contains_patch_markers(&["測試"]).unwrap());
    assert!(!archive.contains_patch_markers(&["another"]).unwrap());
}
