use super::*;
use std::io::{BufWriter, Cursor};
use std::sync::{Arc, Barrier};

fn history(path: &Path, rows: &[AuditRecord]) {
    let mut file = File::create(path).unwrap();
    for row in rows {
        write_event(&mut file, row).unwrap();
    }
}

fn legacy_records() -> (AuditRecord, AuditRecord, AuditRecord, AuditRecord) {
    let mut full = event();
    full.action = "crash-recovery-rollback".into();
    let mut a = full.clone();
    a.action = "localize-rollback".into();
    a.files.clear();
    a.root_id = None;
    let mut b = a.clone();
    b.target_path.clone_from(&full.files[1].target_path);
    let mut other_root = full.clone();
    other_root.root_id = Some("another-root".into());
    (full, a, b, other_root)
}

#[test]
fn cross_segment_legacy_rollback_is_replaced_and_incomplete_upgrade_is_replayable() {
    for partial in [false, true] {
        let path = temp_log(if partial {
            "interrupted-legacy"
        } else {
            "split-legacy"
        });
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let store = AuditStore::open(path.clone());
        let (full, a, b, other) = legacy_records();
        let mut unrelated = a.clone();
        unrelated.action = "backup".into();
        let first = path.with_file_name("audit-202601-999.jsonl");
        let second = path.with_file_name("audit-202601-1000.jsonl");
        history(&first, &[a, unrelated.clone()]);
        history(&second, &[other.clone(), b]);
        let expected = vec![full.clone(), other, unrelated];
        if partial {
            write_atomic_json(&store.upgrade_path(), &full, "fixture").unwrap();
            rewrite_segment(&first, File::open(&first).unwrap(), &full, false).unwrap();
            assert_eq!(store.list().unwrap(), expected);
            assert!(store.upgrade_path().exists(), "snapshot must be read-only");
        }
        let restarted = AuditStore::open(path.clone());
        for _ in 0..2 {
            restarted.try_push(full.clone()).unwrap();
        }
        assert_eq!(restarted.list().unwrap(), expected);
        assert!(!restarted.upgrade_path().exists());
        for p in [first, second, path.clone()] {
            assert_eq!(fs::read_to_string(p).unwrap().lines().count(), 1);
        }
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}

#[test]
fn display_stops_at_limit_but_full_validation_reads_older_history() {
    let path = temp_log("bounded-display");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let broken = path.with_file_name("audit-202601-001.jsonl");
    fs::write(&broken, b"invalid complete line\n").unwrap();
    let mut out = BufWriter::new(File::create(&path).unwrap());
    for i in 0..=MAX_DISPLAY_RECORDS {
        let mut row = event();
        row.note = format!("record {i}");
        serde_json::to_writer(&mut out, &row).unwrap();
        out.write_all(b"\n").unwrap();
    }
    drop(out);
    let store = AuditStore::open(path.clone());
    let recent = store.list().unwrap();
    assert_eq!(recent.len(), MAX_DISPLAY_RECORDS);
    assert_eq!(recent[0].note, "record 500");
    assert_eq!(recent.last().unwrap().note, "record 1");
    assert!(store.validate_history().is_err());
    assert!(store.export_json(false).is_err());
    assert!(store.try_push(event()).is_err());
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn reverse_reader_stops_before_prefix_and_handles_split_utf8_and_torn_eof() {
    struct Meter {
        inner: Cursor<Vec<u8>>,
        bytes: usize,
    }
    impl Read for Meter {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.inner.read(buf)?;
            self.bytes += n;
            Ok(n)
        }
    }
    impl Seek for Meter {
        fn seek(&mut self, at: SeekFrom) -> io::Result<u64> {
            self.inner.seek(at)
        }
    }
    let mut rec = event();
    rec.note = "中文".repeat(20_000);
    let raw = serde_json::to_vec(&rec).unwrap();
    let mut bytes = vec![b' '; 2 * 1024 * 1024];
    bytes.push(b'\n');
    bytes.extend_from_slice(&raw);
    bytes.extend_from_slice(b"\n{\"note\":\"\xe4\xb8");
    let mut file = Meter {
        inner: Cursor::new(bytes),
        bytes: 0,
    };
    let mut seen = Vec::new();
    segments::recent(&mut file, true, |row| {
        seen.push(row);
        false
    })
    .unwrap();
    assert_eq!(seen, [rec]);
    assert!(file.bytes < raw.len() + 40_000);
}

#[test]
fn diagnostics_tail_spans_archives_and_obeys_exact_byte_budget() {
    let path = temp_log("diagnostic-tail");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let store = AuditStore::open(path.clone());
    let first = path.with_file_name("audit-202601-001.jsonl");
    let second = path.with_file_name("audit-202601-002.jsonl");
    fs::write(first, b"old\nnext\n").unwrap();
    fs::write(second, b"last\n").unwrap();
    fs::write(&path, b"z\n").unwrap();
    let tail = store.tail_bytes(12).unwrap().unwrap();
    assert_eq!(tail.complete_lines_slice().unwrap(), b"next\nlast\nz\n");
    assert_eq!(tail.bytes_read, 12);
    assert!(tail.truncated && tail.starts_on_line_boundary);
    let tail = store.tail_bytes(10).unwrap().unwrap();
    assert_eq!(tail.complete_lines_slice().unwrap(), b"last\nz\n");
    assert!(!tail.starts_on_line_boundary);
    fs::remove_file(&path).unwrap();
    assert_eq!(store.tail_bytes(5).unwrap().unwrap().buf, b"last\n");
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn production_rotation_threshold_and_competing_writers_preserve_all_rows() {
    let path = temp_log("real-threshold");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let store = AuditStore::open(path.clone());
    let mut large = event();
    large.tx_id = None;
    large.note.clear();
    let overhead = serde_json::to_vec(&large).unwrap().len() + 1;
    large.note = "a".repeat(ROTATE_BYTES as usize - overhead);
    store.try_push(large).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().len(), ROTATE_BYTES);
    assert!(segments::archives(&path).unwrap().is_empty());

    // Each writer owns a different AuditStore and opens its own OS lock handle.
    let workers = 4;
    let ready = Arc::new(Barrier::new(workers));
    let writers: Vec<_> = (0..workers)
        .map(|i| {
            let ready = Arc::clone(&ready);
            let path = path.clone();
            std::thread::spawn(move || {
                let store = AuditStore::open(path);
                ready.wait();
                store.try_push(event()).unwrap();
                let mut own = event();
                own.tx_id = Some(format!("writer-{i}"));
                store.try_push(own).unwrap();
            })
        })
        .collect();
    for writer in writers {
        writer.join().unwrap();
    }
    assert_eq!(segments::archives(&path).unwrap().len(), 1);
    let rows = store.list().unwrap();
    assert_eq!(rows.len(), workers + 2);
    assert_eq!(
        rows.iter().filter(|row| row.tx_id == event().tx_id).count(),
        1
    );
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}
